use std::collections::HashMap;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Instant;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use bytes::Bytes;
use http::header::{HeaderName, HeaderValue};
use http::{HeaderMap, Method, Request, Response, StatusCode};
use http_body_util::combinators::BoxBody as HttpBoxBody;
use http_body_util::{BodyExt, Full};
use hyper::body::{Body, Frame, Incoming};
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder as AutoServerBuilder;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, ServerName};
use rustls::{ClientConfig, RootCertStore};
use serde_json::json;
use tokio::io::copy_bidirectional;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio_rustls::{TlsAcceptor, TlsConnector};

use crate::ca::{CaError, MitmCa};
use crate::grpc::{
    CapturedGrpcFrame, GRPC_FRAME_HEADER_LEN, GrpcDirection, GrpcFrame, GrpcMockChannel,
    GrpcProtocol, GrpcServerCommand, GrpcStatus, MAX_GRPC_CHANNEL_BUFFER, MAX_GRPC_FRAME_BYTES,
    decode_grpc_frames, detect_grpc_protocol, encode_grpc_frame, encode_grpc_web_response,
    is_grpc_reserved_trailer, parse_grpc_path, percent_encode_grpc_message,
};
use crate::websocket::{
    compute_ws_accept_key, relay_upstream_ws_upgraded, serve_mock_ws_upgraded,
};
use crate::wiremock::{
    CapturedExchange, IncomingRequestView, NetworkMode, WireMockStore,
};

type BoxBody = HttpBoxBody<Bytes, Infallible>;

fn full_body(bytes: Bytes) -> BoxBody {
    Full::new(bytes).boxed()
}

fn empty_body() -> BoxBody {
    Full::new(Bytes::new()).boxed()
}

struct OnceTrailersBody {
    data: Option<Bytes>,
    trailers: Option<HeaderMap>,
}

impl Body for OnceTrailersBody {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        if let Some(d) = self.data.take()
            && !d.is_empty()
        {
            return Poll::Ready(Some(Ok(Frame::data(d))));
        }
        if let Some(t) = self.trailers.take()
            && !t.is_empty()
        {
            return Poll::Ready(Some(Ok(Frame::trailers(t))));
        }
        Poll::Ready(None)
    }
}

fn body_with_trailers(bytes: Bytes, trailers: HeaderMap) -> BoxBody {
    OnceTrailersBody {
        data: if bytes.is_empty() { None } else { Some(bytes) },
        trailers: if trailers.is_empty() {
            None
        } else {
            Some(trailers)
        },
    }
    .boxed()
}

struct ChannelBody {
    rx: mpsc::Receiver<Frame<Bytes>>,
}

impl Body for ChannelBody {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        self.rx.poll_recv(cx).map(|opt| opt.map(Ok))
    }
}

fn trailers_to_header_map(trailers: &[(String, String)]) -> HeaderMap {
    let mut map = HeaderMap::with_capacity(trailers.len());
    for (k, v) in trailers {
        let lower = k.to_ascii_lowercase();
        if let (Ok(name), Ok(val)) = (
            HeaderName::from_bytes(lower.as_bytes()),
            HeaderValue::from_str(v),
        ) {
            if is_grpc_reserved_trailer(&lower) {
                map.insert(name, val);
            } else {
                map.append(name, val);
            }
        }
    }
    map
}

const MAX_PROXY_BODY_BYTES: usize = 32 * 1024 * 1024;
const MAX_GRPC_ERROR_MSG_BYTES: usize = 4 * 1024;

fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fn build_grpc_error_response(
    proto: GrpcProtocol,
    status: GrpcStatus,
    message: &str,
) -> Response<BoxBody> {
    let encoded_msg =
        percent_encode_grpc_message(truncate_utf8_bytes(message, MAX_GRPC_ERROR_MSG_BYTES));
    let trailers = vec![
        ("grpc-status".to_owned(), status.as_header_value().to_owned()),
        ("grpc-message".to_owned(), encoded_msg),
    ];
    if proto.is_grpc_web() {
        let payload = encode_grpc_web_response(&[], &trailers, proto.is_text()).unwrap_or_default();
        Response::builder()
            .status(StatusCode::OK)
            .header("content-type", proto.default_content_type())
            .body(full_body(Bytes::from(payload)))
            .unwrap()
    } else {
        Response::builder()
            .status(StatusCode::OK)
            .header("content-type", proto.default_content_type())
            .body(body_with_trailers(
                Bytes::new(),
                trailers_to_header_map(&trailers),
            ))
            .unwrap()
    }
}

/// Per-device isolated embedded HTTP & HTTPS (`CONNECT` TLS MITM) proxy + WireMock server.
pub struct MitmProxyServer {
    listen_addr: SocketAddr,
    ca: Arc<MitmCa>,
    store: WireMockStore,
    session_epoch: Instant,
    shutdown_tx: Option<oneshot::Sender<()>>,
    accept_task: Option<JoinHandle<()>>,
}

impl MitmProxyServer {
    pub async fn start(
        bind_addr: SocketAddr,
        ca: Arc<MitmCa>,
        store: WireMockStore,
        session_epoch: Instant,
    ) -> Result<Self, CaError> {
        let listener = TcpListener::bind(bind_addr).await?;
        let listen_addr = listener.local_addr()?;
        let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();

        let ca_clone = Arc::clone(&ca);
        let store_clone = store.clone();

        let accept_task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = &mut shutdown_rx => break,
                    accepted = listener.accept() => {
                        let Ok((stream, _peer)) = accepted else { continue; };
                        let _ = stream.set_nodelay(true);
                        let ca_conn = Arc::clone(&ca_clone);
                        let store_conn = store_clone.clone();
                        tokio::spawn(async move {
                            let io = TokioIo::new(stream);
                            let svc = service_fn(move |req: Request<Incoming>| {
                                let ca_req = Arc::clone(&ca_conn);
                                let store_req = store_conn.clone();
                                async move {
                                    Ok::<_, Infallible>(
                                        handle_outer_request(req, ca_req, store_req, session_epoch).await
                                    )
                                }
                            });
                            let _ = AutoServerBuilder::new(TokioExecutor::new())
                                .serve_connection_with_upgrades(io, svc)
                                .await;
                        });
                    }
                }
            }
        });

        Ok(Self {
            listen_addr,
            ca,
            store,
            session_epoch,
            shutdown_tx: Some(shutdown_tx),
            accept_task: Some(accept_task),
        })
    }

    pub fn listen_addr(&self) -> SocketAddr {
        self.listen_addr
    }

    pub fn proxy_url(&self) -> String {
        format!("http://{}", self.listen_addr)
    }

    pub fn ca(&self) -> &Arc<MitmCa> {
        &self.ca
    }

    pub fn store(&self) -> &WireMockStore {
        &self.store
    }

    pub fn mono_ms(&self) -> u64 {
        self.session_epoch.elapsed().as_millis() as u64
    }

    pub async fn shutdown(mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        if let Some(task) = self.accept_task.take() {
            let _ = task.await;
        }
    }
}

impl Drop for MitmProxyServer {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        if let Some(task) = self.accept_task.take() {
            task.abort();
        }
    }
}

async fn handle_outer_request(
    req: Request<Incoming>,
    ca: Arc<MitmCa>,
    store: WireMockStore,
    epoch: Instant,
) -> Response<BoxBody> {
    if req.method() == Method::CONNECT {
        let authority = req
            .uri()
            .authority()
            .map(|a| a.as_str().to_owned())
            .unwrap_or_else(|| "localhost:443".to_owned());

        // Cert-pinned SDK bypass: splice raw TCP bytes directly to upstream without terminating TLS
        if store.is_passthrough_host(&authority) {
            let connect_target = crate::format_connect_addr(&authority, 443);
            let started_mono_ms = epoch.elapsed().as_millis() as u64;
            let started_inst = Instant::now();
            tokio::spawn(async move {
                if let Ok(upgraded) = hyper::upgrade::on(req).await {
                    let mut client_io = TokioIo::new(upgraded);
                    if let Ok(mut upstream_tcp) = TcpStream::connect(&connect_target).await {
                        let _ = upstream_tcp.set_nodelay(true);
                        let _ = copy_bidirectional(&mut client_io, &mut upstream_tcp).await;
                        store.record_exchange(CapturedExchange {
                            started_mono_ms,
                            duration_ms: started_inst.elapsed().as_millis() as u64,
                            method: "CONNECT_PASSTHROUGH".into(),
                            scheme: "tls-tunnel".into(),
                            host: authority,
                            path_and_query: "/".into(),
                            request_headers: HashMap::new(),
                            request_body: String::new(),
                            response_status: 200,
                            response_headers: HashMap::new(),
                            response_body: String::new(),
                            matched_stub_id: Some("__passthrough__".into()),
                        });
                    }
                }
            });

            return Response::builder()
                .status(StatusCode::OK)
                .body(empty_body())
                .unwrap();
        }

        tokio::spawn(async move {
            match hyper::upgrade::on(req).await {
                Ok(upgraded) => {
                    let Ok(server_cfg) = ca.server_config_for_host(&authority) else {
                        return;
                    };
                    let acceptor = TlsAcceptor::from(server_cfg);
                    let tcp_io = TokioIo::new(upgraded);
                    let Ok(tls_stream) = acceptor.accept(tcp_io).await else {
                        return;
                    };
                    let tls_io = TokioIo::new(tls_stream);
                    let authority_arc = Arc::new(authority);
                    let inner_svc = service_fn(move |inner_req: Request<Incoming>| {
                        let store_inner = store.clone();
                        let host_authority = Arc::clone(&authority_arc);
                        async move {
                            Ok::<_, Infallible>(
                                dispatch_http_exchange(
                                    inner_req,
                                    "https",
                                    Some(host_authority.as_str()),
                                    store_inner,
                                    epoch,
                                )
                                .await,
                            )
                        }
                    });
                    let _ = AutoServerBuilder::new(TokioExecutor::new())
                        .serve_connection_with_upgrades(tls_io, inner_svc)
                        .await;
                }
                Err(e) => tracing::debug!("CONNECT upgrade failed: {e}"),
            }
        });

        return Response::builder()
            .status(StatusCode::OK)
            .body(empty_body())
            .unwrap();
    }

    dispatch_http_exchange(req, "http", None, store, epoch).await
}

struct FlightGuard {
    store: WireMockStore,
    id: Option<u64>,
}

impl FlightGuard {
    fn untracked(store: WireMockStore) -> Self {
        Self { store, id: None }
    }

    fn tracked(store: WireMockStore, id: u64) -> Self {
        Self {
            store,
            id: Some(id),
        }
    }

    fn set_stub_id(&self, stub_id: String) {
        if let Some(id) = self.id {
            self.store.set_in_flight_stub(id, stub_id);
        }
    }

    fn release(&mut self) {
        if let Some(id) = self.id.take() {
            self.store.end_in_flight(id);
        }
    }
}

impl Drop for FlightGuard {
    fn drop(&mut self) {
        self.release();
    }
}

fn is_upgrade_request(headers: &HashMap<String, String>) -> bool {
    let has_upgrade = headers
        .iter()
        .any(|(k, v)| k.eq_ignore_ascii_case("upgrade") && !v.trim().is_empty());
    let has_conn_upgrade = headers
        .iter()
        .any(|(k, v)| {
            k.eq_ignore_ascii_case("connection") && v.to_ascii_lowercase().contains("upgrade")
        });
    has_upgrade && has_conn_upgrade
}

fn is_sse_accept(headers: &HashMap<String, String>) -> bool {
    headers.iter().any(|(k, v)| {
        k.eq_ignore_ascii_case("accept") && v.to_ascii_lowercase().contains("text/event-stream")
    })
}

fn is_sse_content_type(headers: &HashMap<String, String>) -> bool {
    headers.iter().any(|(k, v)| {
        k.eq_ignore_ascii_case("content-type")
            && v.to_ascii_lowercase().contains("text/event-stream")
    })
}

async fn dispatch_http_exchange(
    mut req: Request<Incoming>,
    default_scheme: &str,
    tunnel_authority: Option<&str>,
    store: WireMockStore,
    epoch: Instant,
) -> Response<BoxBody> {
    // Check for HTTP/1.1 WebSocket Upgrade (`ws://` on plain proxy, `wss://` inside TLS CONNECT tunnel!)
    let is_ws_upgrade = req
        .headers()
        .get(http::header::UPGRADE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("websocket"));

    if is_ws_upgrade
        && let Some(sec_key) = req
            .headers()
            .get("sec-websocket-key")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
    {
        let ws_scheme = if default_scheme == "https" { "wss" } else { "ws" }.to_owned();
        let host = req
            .uri()
            .authority()
            .map(|a| a.as_str().to_owned())
            .or_else(|| {
                req.headers()
                    .get(http::header::HOST)
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_owned)
            })
            .or_else(|| tunnel_authority.map(str::to_owned))
            .unwrap_or_else(|| "localhost".to_owned());
        let path_and_query = req
            .uri()
            .path_and_query()
            .map_or("/", |pq| pq.as_str())
            .to_owned();

        let mode = store.mode();
        let matched_ch = if mode != NetworkMode::Passthrough {
            store.ws_hub().match_channel(&host, &path_and_query)
        } else {
            None
        };

        if matched_ch.is_none() && mode == NetworkMode::Hermetic {
            let diagnostic = json!({
                "error": "oxium_hermetic_unmocked_websocket",
                "message": format!("Blocked unmocked WebSocket: {}://{}{}", ws_scheme, host, path_and_query),
                "suggested_mock": format!("net.ws({:?})", path_and_query.split_once('?').map_or(path_and_query.as_str(), |(p, _)| p))
            });
            let payload = serde_json::to_vec_pretty(&diagnostic).unwrap_or_default();
            store.record_exchange(CapturedExchange {
                started_mono_ms: epoch.elapsed().as_millis() as u64,
                duration_ms: 0,
                method: "WS_UPGRADE".into(),
                scheme: ws_scheme,
                host,
                path_and_query,
                request_headers: HashMap::new(),
                request_body: String::new(),
                response_status: 599,
                response_headers: HashMap::new(),
                response_body: String::from_utf8_lossy(&payload).into_owned(),
                matched_stub_id: None,
            });
            return Response::builder()
                .status(StatusCode::from_u16(599).unwrap())
                .header("content-type", "application/json")
                .body(full_body(Bytes::from(payload)))
                .unwrap();
        }

        let accept_key = compute_ws_accept_key(&sec_key);
        let hub = store.ws_hub().clone();
        let on_upgrade = hyper::upgrade::on(&mut req);
        tokio::spawn(async move {
            if let Ok(upgraded) = on_upgrade.await {
                if let Some(ch) = matched_ch {
                    serve_mock_ws_upgraded(
                        upgraded,
                        ch,
                        hub,
                        ws_scheme,
                        host,
                        path_and_query,
                        epoch,
                    )
                    .await;
                } else {
                    relay_upstream_ws_upgraded(
                        upgraded,
                        hub,
                        ws_scheme,
                        host,
                        path_and_query,
                        epoch,
                    )
                    .await;
                }
            }
        });

        // Note: returns immediately without incrementing `in_flight` HTTP counter so persistent
        // `ws://` / `wss://` streams never block Oxium's UI-action network quiescence gate!
        return Response::builder()
            .status(StatusCode::SWITCHING_PROTOCOLS)
            .header(http::header::UPGRADE, "websocket")
            .header(http::header::CONNECTION, "Upgrade")
            .header("Sec-WebSocket-Accept", accept_key)
            .body(empty_body())
            .unwrap();
    }

    let (parts, body_incoming) = req.into_parts();
    let req_is_h2 = parts.version == http::Version::HTTP_2;
    let method_str = parts.method.as_str().to_owned();
    let scheme = parts
        .uri
        .scheme_str()
        .unwrap_or(default_scheme)
        .to_owned();

    let host = parts
        .uri
        .authority()
        .map(|a| a.as_str().to_owned())
        .or_else(|| {
            parts
                .headers
                .get(http::header::HOST)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned)
        })
        .or_else(|| tunnel_authority.map(str::to_owned))
        .unwrap_or_else(|| "localhost".to_owned());

    let path_and_query = parts
        .uri
        .path_and_query()
        .map_or("/", |pq| pq.as_str())
        .to_owned();

    let mut req_headers = HashMap::with_capacity(parts.headers.len());
    let mut req_header_pairs = Vec::with_capacity(parts.headers.len());
    for (k, v) in &parts.headers {
        if let Ok(val) = v.to_str() {
            req_header_pairs.push((k.as_str().to_owned(), val.to_owned()));
            req_headers.insert(k.as_str().to_owned(), val.to_owned());
        }
    }
    let raw_req_headers = parts.headers;

    let grpc_proto = detect_grpc_protocol(&req_headers);

    // Check for interactive streaming gRPC mock channel (`GrpcHub`) before buffering the request body!
    // Persistent gRPC streams do NOT increment `in_flight` so they never stall Oxium's quiescence gate.
    if let Some(proto) = grpc_proto
        && !proto.is_grpc_web()
        && store.mode() != NetworkMode::Passthrough
        && let Some((svc, mth)) = parse_grpc_path(&path_and_query)
        && let Some(grpc_ch) = store.grpc_hub().match_channel(&host, &svc, &mth)
    {
        let cond = store.conditions();
        if cond.offline {
            return build_grpc_error_response(
                proto,
                GrpcStatus::Unavailable,
                "simulated offline mode active",
            );
        }
        if store.should_drop_for_packet_loss(cond.packet_loss_percent) {
            return build_grpc_error_response(
                proto,
                GrpcStatus::Unavailable,
                "simulated packet loss",
            );
        }
        if cond.latency_ms > 0 {
            tokio::time::sleep(std::time::Duration::from_millis(cond.latency_ms)).await;
        }
        return serve_mock_grpc_stream(
            body_incoming,
            grpc_ch,
            store.grpc_hub().clone(),
            proto,
            scheme,
            host,
            svc,
            mth,
            epoch,
        );
    }

    let skip_idle_tracking = is_upgrade_request(&req_headers)
        || is_sse_accept(&req_headers)
        || store.is_idle_ignored(&host, &path_and_query);
    let mut _guard = if skip_idle_tracking {
        FlightGuard::untracked(store.clone())
    } else {
        let path_only = path_and_query
            .split_once('?')
            .map_or(path_and_query.as_str(), |(p, _)| p);
        let full_url = format!("{scheme}://{host}{path_and_query}");
        let id = store.begin_in_flight(&method_str, &full_url, path_only);
        FlightGuard::tracked(store.clone(), id)
    };

    let started_mono_ms = epoch.elapsed().as_millis() as u64;
    let started_inst = Instant::now();

    let (req_body_bytes, _req_trailers) = match collect_body_and_trailers(body_incoming).await {
        Ok(res) => res,
        Err(err) if err.kind() == std::io::ErrorKind::InvalidData => {
            if let Some(proto) = grpc_proto {
                return build_grpc_error_response(
                    proto,
                    GrpcStatus::ResourceExhausted,
                    "request body exceeds proxy limit",
                );
            }
            return Response::builder()
                .status(StatusCode::PAYLOAD_TOO_LARGE)
                .body(full_body(Bytes::from_static(
                    b"Oxium proxy: request body exceeds max limit",
                )))
                .unwrap_or_else(|_| Response::new(empty_body()));
        }
        Err(_) => {
            if let Some(proto) = grpc_proto {
                return build_grpc_error_response(
                    proto,
                    GrpcStatus::Internal,
                    "failed to read request body",
                );
            }
            return Response::builder()
                .status(StatusCode::BAD_REQUEST)
                .body(full_body(Bytes::from_static(
                    b"Oxium proxy: failed to read request body",
                )))
                .unwrap_or_else(|_| Response::new(empty_body()));
        }
    };

    let cond = store.conditions();
    if cond.offline {
        if let Some(proto) = grpc_proto {
            return build_grpc_error_response(
                proto,
                GrpcStatus::Unavailable,
                "simulated offline mode active",
            );
        }
        let body = r#"{"error":"oxium_network_offline","message":"simulated offline mode active"}"#;
        return Response::builder()
            .status(StatusCode::SERVICE_UNAVAILABLE)
            .header("content-type", "application/json")
            .header("x-oxium-network-condition", "offline")
            .body(full_body(Bytes::from_static(body.as_bytes())))
            .unwrap();
    }
    if store.should_drop_for_packet_loss(cond.packet_loss_percent) {
        if let Some(proto) = grpc_proto {
            return build_grpc_error_response(
                proto,
                GrpcStatus::Unavailable,
                "simulated packet loss",
            );
        }
        let body = r#"{"error":"oxium_packet_loss","message":"simulated packet loss"}"#;
        return Response::builder()
            .status(StatusCode::SERVICE_UNAVAILABLE)
            .header("content-type", "application/json")
            .header("x-oxium-network-condition", "packet_loss")
            .body(full_body(Bytes::from_static(body.as_bytes())))
            .unwrap();
    }
    let mut throttle_ms = cond.latency_ms;
    if let Some(up_kbps) = cond.upload_kbps.filter(|&k| k > 0) {
        let bytes_per_ms = (u64::from(up_kbps) * 1000 / 8).max(1) / 1000;
        let denom = bytes_per_ms.max(1);
        throttle_ms = throttle_ms.saturating_add((req_body_bytes.len() as u64) / denom);
    }
    if throttle_ms > 0 {
        tokio::time::sleep(std::time::Duration::from_millis(throttle_ms)).await;
    }

    let mode = store.mode();
    if mode != NetworkMode::Passthrough {
        let view = IncomingRequestView {
            method: &method_str,
            host: &host,
            path_and_query: &path_and_query,
            headers: &req_headers,
            body: &req_body_bytes,
        };

        if let Some(mock) = store.match_request_with_header_pairs(&view, &req_header_pairs) {
            _guard.set_stub_id(mock.stub_id.clone());
            if mock.delay_ms > 0 {
                tokio::time::sleep(std::time::Duration::from_millis(mock.delay_ms)).await;
            }
            if let Some(down_kbps) = cond.download_kbps.filter(|&k| k > 0) {
                let bytes_per_ms = (u64::from(down_kbps) * 1000 / 8) / 1000;
                let denom = bytes_per_ms.max(1);
                let dl_ms = (mock.body.len() as u64) / denom;
                if dl_ms > 0 {
                    tokio::time::sleep(std::time::Duration::from_millis(dl_ms)).await;
                }
            }

            let mut builder = Response::builder().status(mock.status);
            let mut resp_headers = mock.headers;

            // gRPC / gRPC-Web stub response framing + real HTTP/2 trailing headers
            if grpc_proto.is_some() || mock.grpc.is_some() {
                let proto = grpc_proto.unwrap_or(GrpcProtocol::Grpc);
                if !resp_headers
                    .keys()
                    .any(|k| k.eq_ignore_ascii_case("content-type"))
                {
                    resp_headers.insert(
                        "content-type".into(),
                        proto.default_content_type().to_owned(),
                    );
                }

                let grpc_def = mock.grpc.clone().unwrap_or_default();
                let raw_payload = if let Some(b64) = &grpc_def.message_base64 {
                    match BASE64.decode(b64) {
                        Ok(bytes) => bytes,
                        Err(e) => {
                            return build_grpc_error_response(
                                proto,
                                GrpcStatus::Internal,
                                &format!("invalid mock messageBase64: {e}"),
                            );
                        }
                    }
                } else {
                    mock.body
                };
                let trailers = grpc_def.build_trailers();
                let framed_bytes = if proto.is_grpc_web() {
                    let frames = if grpc_def.already_framed {
                        match decode_grpc_frames(&raw_payload) {
                            Ok(f) => f,
                            Err(e) => {
                                return build_grpc_error_response(
                                    proto,
                                    GrpcStatus::Internal,
                                    &format!("invalid already_framed gRPC-Web mock body: {e}"),
                                );
                            }
                        }
                    } else if raw_payload.is_empty() && grpc_def.status != 0 {
                        Vec::new()
                    } else {
                        vec![GrpcFrame {
                            compressed: grpc_def.compressed,
                            payload: raw_payload,
                        }]
                    };
                    match encode_grpc_web_response(&frames, &trailers, proto.is_text()) {
                        Ok(b) => b,
                        Err(e) => {
                            return build_grpc_error_response(
                                proto,
                                GrpcStatus::Internal,
                                &format!("failed to encode gRPC-Web response: {e}"),
                            );
                        }
                    }
                } else if grpc_def.already_framed {
                    raw_payload
                } else if raw_payload.is_empty() && grpc_def.status != 0 {
                    Vec::new()
                } else {
                    match encode_grpc_frame(grpc_def.compressed, &raw_payload) {
                        Ok(b) => b,
                        Err(e) => {
                            return build_grpc_error_response(
                                proto,
                                GrpcStatus::Internal,
                                &format!("failed to encode gRPC frame: {e}"),
                            );
                        }
                    }
                };

                // Strip reserved gRPC status headers from initial HEADERS frame when sending trailers
                for (k, v) in &resp_headers {
                    if !proto.is_grpc_web() && is_grpc_reserved_trailer(k) {
                        continue;
                    }
                    builder = builder.header(k.as_str(), v.as_str());
                }
                let mut recorded_headers = resp_headers;
                for (tk, tv) in &trailers {
                    recorded_headers.insert(tk.clone(), tv.clone());
                }
                store.record_exchange(CapturedExchange {
                    started_mono_ms,
                    duration_ms: started_inst.elapsed().as_millis() as u64,
                    method: method_str,
                    scheme,
                    host,
                    path_and_query,
                    request_headers: req_headers,
                    request_body: BASE64.encode(&req_body_bytes),
                    response_status: mock.status,
                    response_headers: recorded_headers,
                    response_body: BASE64.encode(&framed_bytes),
                    matched_stub_id: Some(mock.stub_id),
                });

                let body = if proto.is_grpc_web() {
                    full_body(Bytes::from(framed_bytes))
                } else {
                    body_with_trailers(
                        Bytes::from(framed_bytes),
                        trailers_to_header_map(&trailers),
                    )
                };
                return builder.body(body).unwrap_or_else(|_| {
                    Response::new(full_body(Bytes::from_static(b"invalid mock headers")))
                });
            }

            for (k, v) in &resp_headers {
                builder = builder.header(k.as_str(), v.as_str());
            }

            let resp_body_str = String::from_utf8_lossy(&mock.body).into_owned();
            store.record_exchange(CapturedExchange {
                started_mono_ms,
                duration_ms: started_inst.elapsed().as_millis() as u64,
                method: method_str,
                scheme,
                host,
                path_and_query,
                request_headers: req_headers,
                request_body: String::from_utf8_lossy(&req_body_bytes).into_owned(),
                response_status: mock.status,
                response_headers: resp_headers,
                response_body: resp_body_str,
                matched_stub_id: Some(mock.stub_id),
            });

            return builder
                .body(full_body(Bytes::from(mock.body)))
                .unwrap_or_else(|_| {
                    Response::new(full_body(Bytes::from_static(b"invalid mock headers")))
                });
        }
    }

    if mode == NetworkMode::Hermetic {
        if let Some(proto) = grpc_proto {
            let msg = format!(
                "Blocked unmocked gRPC call: {}://{}{}",
                scheme, host, path_and_query
            );
            store.record_exchange(CapturedExchange {
                started_mono_ms,
                duration_ms: started_inst.elapsed().as_millis() as u64,
                method: method_str,
                scheme,
                host,
                path_and_query,
                request_headers: req_headers,
                request_body: BASE64.encode(&req_body_bytes),
                response_status: 599,
                response_headers: HashMap::from([
                    (
                        "content-type".to_owned(),
                        proto.default_content_type().to_owned(),
                    ),
                    (
                        "grpc-status".to_owned(),
                        GrpcStatus::Unimplemented.as_header_value().to_owned(),
                    ),
                    (
                        "grpc-message".to_owned(),
                        percent_encode_grpc_message(&msg),
                    ),
                ]),
                response_body: String::new(),
                matched_stub_id: None,
            });
            return build_grpc_error_response(proto, GrpcStatus::Unimplemented, &msg);
        }

        let diagnostic = json!({
            "error": "oxium_hermetic_unmocked_request",
            "message": format!("Blocked unmocked request: {} {}://{}{}", method_str, scheme, host, path_and_query),
            "suggested_wiremock_stub": {
                "request": {
                    "method": method_str,
                    "url": path_and_query
                },
                "response": {
                    "status": 200,
                    "jsonBody": {}
                }
            }
        });
        let payload = serde_json::to_vec_pretty(&diagnostic).unwrap_or_default();
        store.record_exchange(CapturedExchange {
            started_mono_ms,
            duration_ms: started_inst.elapsed().as_millis() as u64,
            method: method_str,
            scheme,
            host,
            path_and_query,
            request_headers: req_headers,
            request_body: String::from_utf8_lossy(&req_body_bytes).into_owned(),
            response_status: 599,
            response_headers: HashMap::from([(
                "content-type".to_owned(),
                "application/json".to_owned(),
            )]),
            response_body: String::from_utf8_lossy(&payload).into_owned(),
            matched_stub_id: None,
        });
        return Response::builder()
            .status(StatusCode::from_u16(599).unwrap())
            .header("content-type", "application/json")
            .body(full_body(Bytes::from(payload)))
            .unwrap();
    }

    // Hybrid or Passthrough upstream forwarding (HTTP/1.1, HTTP/2, h2c, & HTTPS TLS ALPN h2/http1.1)
    let prefer_h2 = grpc_proto.is_some_and(|p| !p.is_grpc_web());
    let upstream_res = if scheme == "https" {
        forward_https_upstream(
            &method_str,
            &host,
            &path_and_query,
            &raw_req_headers,
            &req_body_bytes,
            &store.upstream_roots_der(),
            prefer_h2,
        )
        .await
    } else {
        forward_plain_http(
            &method_str,
            &host,
            &path_and_query,
            &raw_req_headers,
            &req_body_bytes,
            prefer_h2,
        )
        .await
    };

    if let Ok((status, resp_header_map, resp_bytes, resp_trailers)) = upstream_res {
        let mut resp_headers_flat = HashMap::with_capacity(resp_header_map.len());
        for (k, v) in &resp_header_map {
            if let Ok(s) = v.to_str() {
                resp_headers_flat.insert(k.as_str().to_owned(), s.to_owned());
            }
        }
        if is_sse_content_type(&resp_headers_flat) {
            _guard.release();
        }
        let mut builder = Response::builder().status(status);
        if let Some(hdrs) = builder.headers_mut() {
            if req_is_h2 {
                copy_h2_headers(&resp_header_map, hdrs);
            } else {
                for (k, v) in &resp_header_map {
                    hdrs.append(k.clone(), v.clone());
                }
            }
        }
        let mut recorded_headers = resp_headers_flat;
        for (k, v) in &resp_trailers {
            if let Ok(s) = v.to_str() {
                recorded_headers.insert(k.as_str().to_owned(), s.to_owned());
            }
        }
        store.record_exchange(CapturedExchange {
            started_mono_ms,
            duration_ms: started_inst.elapsed().as_millis() as u64,
            method: method_str,
            scheme,
            host,
            path_and_query,
            request_headers: req_headers,
            request_body: if grpc_proto.is_some() {
                BASE64.encode(&req_body_bytes)
            } else {
                String::from_utf8_lossy(&req_body_bytes).into_owned()
            },
            response_status: status,
            response_headers: recorded_headers,
            response_body: if grpc_proto.is_some() {
                BASE64.encode(&resp_bytes)
            } else {
                String::from_utf8_lossy(&resp_bytes).into_owned()
            },
            matched_stub_id: None,
        });
        let out_body = if resp_trailers.is_empty() {
            full_body(resp_bytes)
        } else {
            body_with_trailers(resp_bytes, resp_trailers)
        };
        return builder.body(out_body).unwrap_or_else(|_| {
            Response::builder()
                .status(StatusCode::BAD_GATEWAY)
                .body(full_body(Bytes::from_static(
                    b"Oxium proxy: invalid upstream response headers",
                )))
                .unwrap_or_else(|_| Response::new(empty_body()))
        });
    }

    Response::builder()
        .status(StatusCode::BAD_GATEWAY)
        .body(full_body(Bytes::from(format!(
            "Oxium proxy: upstream unreachable for {scheme}://{host}{path_and_query}"
        ))))
        .unwrap()
}

#[allow(clippy::too_many_arguments)]
fn serve_mock_grpc_stream(
    mut req_body: Incoming,
    channel: Arc<GrpcMockChannel>,
    hub: crate::grpc::GrpcHub,
    proto: GrpcProtocol,
    scheme: String,
    host: String,
    service: String,
    method: String,
    epoch: Instant,
) -> Response<BoxBody> {
    let (tx, rx) = mpsc::channel::<Frame<Bytes>>(MAX_GRPC_CHANNEL_BUFFER);
    let (guard, mut cmd_rx, queued) = channel.attach_stream();

    tokio::spawn(async move {
        let _guard = guard;

        // 1. Drain any buffered pre-connect server pushes immediately
        for cmd in queued {
            if send_grpc_server_cmd(
                &tx,
                &hub,
                &channel.id,
                &scheme,
                &host,
                &service,
                &method,
                epoch,
                cmd,
            )
            .await
            {
                return;
            }
        }

        // 2. Multiplex incoming client gRPC frames, live server-push commands, guaranteed close, and disconnect
        let max_buf_bytes = MAX_GRPC_FRAME_BYTES.saturating_add(GRPC_FRAME_HEADER_LEN);
        let close_notify = channel.close_notify();
        let mut buf: Vec<u8> = Vec::new();
        let mut client_done = false;

        loop {
            tokio::select! {
                _ = tx.closed() => return,
                _ = close_notify.notified() => {
                    if let Some(close_cmd) = channel.take_pending_close() {
                        let _ = send_grpc_server_cmd(
                            &tx,
                            &hub,
                            &channel.id,
                            &scheme,
                            &host,
                            &service,
                            &method,
                            epoch,
                            close_cmd,
                        )
                        .await;
                        return;
                    }
                }
                maybe_cmd = cmd_rx.recv() => {
                    let Some(cmd) = maybe_cmd else { return; };
                    if send_grpc_server_cmd(
                        &tx,
                        &hub,
                        &channel.id,
                        &scheme,
                        &host,
                        &service,
                        &method,
                        epoch,
                        cmd,
                    )
                    .await
                    {
                        return;
                    }
                }
                maybe_frame = req_body.frame(), if !client_done => {
                    match maybe_frame {
                        Some(Ok(frame)) => {
                            if let Ok(data) = frame.into_data() {
                                if buf.len().saturating_add(data.len()) > max_buf_bytes {
                                    let _ = tx.send(Frame::trailers(trailers_to_header_map(&[
                                        ("grpc-status".to_owned(), GrpcStatus::ResourceExhausted.as_header_value().to_owned()),
                                        ("grpc-message".to_owned(), percent_encode_grpc_message("gRPC stream buffer exceeds max limit")),
                                    ]))).await;
                                    return;
                                }
                                buf.extend_from_slice(&data);
                                // Incrementally extract complete length-prefixed gRPC frames
                                while buf.len() >= GRPC_FRAME_HEADER_LEN {
                                    let flag = buf[0];
                                    if flag != 0x00 && flag != 0x01 {
                                        let _ = tx.send(Frame::trailers(trailers_to_header_map(&[
                                            ("grpc-status".to_owned(), GrpcStatus::Internal.as_header_value().to_owned()),
                                            ("grpc-message".to_owned(), percent_encode_grpc_message("invalid gRPC frame compressed flag")),
                                        ]))).await;
                                        return;
                                    }
                                    let compressed = flag == 0x01;
                                    let msg_len = u32::from_be_bytes([
                                        buf[1], buf[2], buf[3], buf[4],
                                    ]) as usize;
                                    if msg_len > MAX_GRPC_FRAME_BYTES {
                                        let _ = tx.send(Frame::trailers(trailers_to_header_map(&[
                                            ("grpc-status".to_owned(), GrpcStatus::ResourceExhausted.as_header_value().to_owned()),
                                            ("grpc-message".to_owned(), percent_encode_grpc_message("gRPC frame exceeds max limit")),
                                        ]))).await;
                                        return;
                                    }
                                    let total_len = match GRPC_FRAME_HEADER_LEN.checked_add(msg_len) {
                                        Some(n) => n,
                                        None => return,
                                    };
                                    if buf.len() < total_len {
                                        break;
                                    }
                                    let payload = buf[GRPC_FRAME_HEADER_LEN..total_len].to_vec();
                                    buf.drain(..total_len);

                                    channel.record_received(payload.clone());
                                    hub.record_frame(CapturedGrpcFrame {
                                        mono_ms: epoch.elapsed().as_millis() as u64,
                                        channel_id: Some(channel.id.clone()),
                                        scheme: scheme.clone(),
                                        host: host.clone(),
                                        service: service.clone(),
                                        method: method.clone(),
                                        direction: GrpcDirection::ClientToServer,
                                        compressed,
                                        payload_len: payload.len(),
                                        payload_base64: BASE64.encode(&payload),
                                    });

                                    for reply in channel.matching_auto_replies(&payload) {
                                        if send_grpc_server_cmd(
                                            &tx,
                                            &hub,
                                            &channel.id,
                                            &scheme,
                                            &host,
                                            &service,
                                            &method,
                                            epoch,
                                            GrpcServerCommand::Message(reply),
                                        )
                                        .await
                                        {
                                            return;
                                        }
                                    }
                                }
                            }
                        }
                        Some(Err(_)) => {
                            return;
                        }
                        None => {
                            if !buf.is_empty() {
                                let _ = tx.send(Frame::trailers(trailers_to_header_map(&[
                                    ("grpc-status".to_owned(), GrpcStatus::Internal.as_header_value().to_owned()),
                                    ("grpc-message".to_owned(), percent_encode_grpc_message("truncated gRPC frame at stream EOF")),
                                ]))).await;
                                return;
                            }
                            client_done = true;
                        }
                    }
                }
                else => break,
            }
        }
    });

    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", proto.default_content_type())
        .body(ChannelBody { rx }.boxed())
        .unwrap_or_else(|_| Response::new(empty_body()))
}

/// Sends a server-to-client gRPC command onto the bounded response channel.
/// Returns `true` when the stream should terminate (either close command sent or receiver dropped).
#[allow(clippy::too_many_arguments)]
async fn send_grpc_server_cmd(
    tx: &mpsc::Sender<Frame<Bytes>>,
    hub: &crate::grpc::GrpcHub,
    channel_id: &str,
    scheme: &str,
    host: &str,
    service: &str,
    method: &str,
    epoch: Instant,
    cmd: GrpcServerCommand,
) -> bool {
    match cmd {
        GrpcServerCommand::Message(payload) => {
            let Ok(framed) = encode_grpc_frame(false, &payload) else {
                return true;
            };
            hub.record_frame(CapturedGrpcFrame {
                mono_ms: epoch.elapsed().as_millis() as u64,
                channel_id: Some(channel_id.to_owned()),
                scheme: scheme.to_owned(),
                host: host.to_owned(),
                service: service.to_owned(),
                method: method.to_owned(),
                direction: GrpcDirection::ServerToClient,
                compressed: false,
                payload_len: payload.len(),
                payload_base64: BASE64.encode(&payload),
            });
            tx.send(Frame::data(Bytes::from(framed))).await.is_err()
        }
        GrpcServerCommand::MessageCompressed(payload) => {
            let Ok(framed) = encode_grpc_frame(true, &payload) else {
                return true;
            };
            hub.record_frame(CapturedGrpcFrame {
                mono_ms: epoch.elapsed().as_millis() as u64,
                channel_id: Some(channel_id.to_owned()),
                scheme: scheme.to_owned(),
                host: host.to_owned(),
                service: service.to_owned(),
                method: method.to_owned(),
                direction: GrpcDirection::ServerToClient,
                compressed: true,
                payload_len: payload.len(),
                payload_base64: BASE64.encode(&payload),
            });
            tx.send(Frame::data(Bytes::from(framed))).await.is_err()
        }
        GrpcServerCommand::Close {
            status,
            message,
            trailers,
        } => {
            let mut all = Vec::with_capacity(trailers.len() + 2);
            all.push(("grpc-status".to_owned(), status.as_header_value().to_owned()));
            if let Some(msg) = message {
                all.push(("grpc-message".to_owned(), percent_encode_grpc_message(&msg)));
            }
            for (k, v) in trailers {
                let lower = k.to_ascii_lowercase();
                if !is_grpc_reserved_trailer(&lower) {
                    all.push((lower, v));
                }
            }
            let _ = tx.send(Frame::trailers(trailers_to_header_map(&all))).await;
            true
        }
    }
}

fn connection_nominated_headers(headers: &HeaderMap) -> Vec<String> {
    let mut nominated = Vec::new();
    for val in headers.get_all(http::header::CONNECTION) {
        if let Ok(s) = val.to_str() {
            for token in s.split(',') {
                let t = token.trim().to_ascii_lowercase();
                if !t.is_empty() {
                    nominated.push(t);
                }
            }
        }
    }
    nominated
}

fn is_h2_forbidden_header(name: &str, value: &HeaderValue, nominated: &[String]) -> bool {
    let lower = name.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "connection"
            | "keep-alive"
            | "proxy-connection"
            | "transfer-encoding"
            | "upgrade"
            | "host"
    ) {
        return true;
    }
    // RFC 9113 §8.2.2: `te` is only permitted in HTTP/2 when its value is strictly `trailers`.
    if lower == "te" {
        return !value
            .to_str()
            .is_ok_and(|s| s.trim().eq_ignore_ascii_case("trailers"));
    }
    nominated.iter().any(|n| n == &lower)
}

fn copy_h2_headers(src: &HeaderMap, dst: &mut HeaderMap) {
    let nominated = connection_nominated_headers(src);
    for (k, v) in src {
        if !is_h2_forbidden_header(k.as_str(), v, &nominated) {
            dst.append(k.clone(), v.clone());
        }
    }
}

fn copy_h1_headers(src: &HeaderMap, dst: &mut HeaderMap, default_host: &str) {
    for (k, v) in src {
        if !k.as_str().eq_ignore_ascii_case("proxy-connection") {
            dst.append(k.clone(), v.clone());
        }
    }
    if !dst.contains_key(http::header::HOST)
        && let Ok(hv) = HeaderValue::from_str(default_host)
    {
        dst.insert(http::header::HOST, hv);
    }
}

async fn collect_body_and_trailers(
    mut body: Incoming,
) -> Result<(Bytes, HeaderMap), std::io::Error> {
    let mut out = Vec::new();
    let mut trailers = HeaderMap::new();
    while let Some(frame_res) = body.frame().await {
        let frame = frame_res.map_err(std::io::Error::other)?;
        match frame.into_data() {
            Ok(chunk) => {
                if out.len().saturating_add(chunk.len()) > MAX_PROXY_BODY_BYTES {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "body exceeds MAX_PROXY_BODY_BYTES",
                    ));
                }
                out.extend_from_slice(&chunk);
            }
            Err(frame) => {
                if let Ok(tr) = frame.into_trailers() {
                    for (k, v) in tr {
                        if let Some(name) = k {
                            trailers.append(name, v);
                        }
                    }
                }
            }
        }
    }
    Ok((Bytes::from(out), trailers))
}

async fn forward_plain_http(
    method: &str,
    host: &str,
    path_and_query: &str,
    headers: &HeaderMap,
    body: &[u8],
    use_h2c: bool,
) -> Result<(u16, HeaderMap, Bytes, HeaderMap), std::io::Error> {
    let connect_target = crate::format_connect_addr(host, 80);
    let tcp = TcpStream::connect(&connect_target).await?;
    let _ = tcp.set_nodelay(true);
    let io = TokioIo::new(tcp);

    let resp = if use_h2c {
        let (mut sender, conn) = hyper::client::conn::http2::handshake(TokioExecutor::new(), io)
            .await
            .map_err(std::io::Error::other)?;
        tokio::spawn(async move {
            let _ = conn.await;
        });

        let uri = format!("http://{host}{path_and_query}");
        let mut req_builder = Request::builder().method(method).uri(&uri);
        if let Some(hdrs) = req_builder.headers_mut() {
            copy_h2_headers(headers, hdrs);
        }
        let outbound = req_builder
            .body(Full::new(Bytes::copy_from_slice(body)))
            .map_err(std::io::Error::other)?;
        sender
            .send_request(outbound)
            .await
            .map_err(std::io::Error::other)?
    } else {
        let (mut sender, conn) = hyper::client::conn::http1::handshake(io)
            .await
            .map_err(std::io::Error::other)?;
        tokio::spawn(async move {
            let _ = conn.await;
        });

        let mut req_builder = Request::builder().method(method).uri(path_and_query);
        if let Some(hdrs) = req_builder.headers_mut() {
            copy_h1_headers(headers, hdrs, host);
        }
        let outbound = req_builder
            .body(Full::new(Bytes::copy_from_slice(body)))
            .map_err(std::io::Error::other)?;
        sender
            .send_request(outbound)
            .await
            .map_err(std::io::Error::other)?
    };

    let status = resp.status().as_u16();
    let out_headers = resp.headers().clone();
    let (bytes, trailers) = collect_body_and_trailers(resp.into_body()).await?;
    Ok((status, out_headers, bytes, trailers))
}

pub(crate) fn build_upstream_root_store(extra_der: &[Vec<u8>]) -> RootCertStore {
    let mut roots = RootCertStore::empty();
    for ca_bundle in [
        "/etc/ssl/certs/ca-certificates.crt",
        "/etc/pki/tls/certs/ca-bundle.crt",
        "/etc/ssl/cert.pem",
    ] {
        if std::path::Path::new(ca_bundle).exists()
            && let Ok(iter) = CertificateDer::pem_file_iter(ca_bundle)
        {
            for cert in iter.flatten() {
                let _ = roots.add(cert);
            }
            break;
        }
    }
    for raw in extra_der {
        let _ = roots.add(CertificateDer::from(raw.clone()));
    }
    roots
}

async fn forward_https_upstream(
    method: &str,
    host: &str,
    path_and_query: &str,
    headers: &HeaderMap,
    body: &[u8],
    extra_roots_der: &[Vec<u8>],
    prefer_h2: bool,
) -> Result<(u16, HeaderMap, Bytes, HeaderMap), std::io::Error> {
    let (sni_bare, _) = crate::split_host_and_port(host);
    let (sni_host, connect_target) = (sni_bare.to_owned(), crate::format_connect_addr(host, 443));

    let roots = build_upstream_root_store(extra_roots_der);
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut tls_cfg = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(std::io::Error::other)?
        .with_root_certificates(roots)
        .with_no_client_auth();
    tls_cfg.alpn_protocols = if prefer_h2 {
        vec![b"h2".to_vec(), b"http/1.1".to_vec()]
    } else {
        vec![b"http/1.1".to_vec()]
    };
    let connector = TlsConnector::from(Arc::new(tls_cfg));
    let server_name = ServerName::try_from(sni_host).map_err(std::io::Error::other)?;

    let tcp = TcpStream::connect(&connect_target).await?;
    let _ = tcp.set_nodelay(true);
    let tls = connector
        .connect(server_name, tcp)
        .await
        .map_err(std::io::Error::other)?;
    let negotiated_h2 = tls.get_ref().1.alpn_protocol() == Some(b"h2".as_slice());
    let io = TokioIo::new(tls);

    let resp = if negotiated_h2 {
        let (mut sender, conn) = hyper::client::conn::http2::handshake(TokioExecutor::new(), io)
            .await
            .map_err(std::io::Error::other)?;
        tokio::spawn(async move {
            let _ = conn.await;
        });

        let uri = format!("https://{host}{path_and_query}");
        let mut req_builder = Request::builder().method(method).uri(&uri);
        if let Some(hdrs) = req_builder.headers_mut() {
            copy_h2_headers(headers, hdrs);
        }
        let outbound = req_builder
            .body(Full::new(Bytes::copy_from_slice(body)))
            .map_err(std::io::Error::other)?;
        sender
            .send_request(outbound)
            .await
            .map_err(std::io::Error::other)?
    } else {
        let (mut sender, conn) = hyper::client::conn::http1::handshake(io)
            .await
            .map_err(std::io::Error::other)?;
        tokio::spawn(async move {
            let _ = conn.await;
        });

        let mut req_builder = Request::builder().method(method).uri(path_and_query);
        if let Some(hdrs) = req_builder.headers_mut() {
            copy_h1_headers(headers, hdrs, host);
        }
        let outbound = req_builder
            .body(Full::new(Bytes::copy_from_slice(body)))
            .map_err(std::io::Error::other)?;
        sender
            .send_request(outbound)
            .await
            .map_err(std::io::Error::other)?
    };

    let status = resp.status().as_u16();
    let out_headers = resp.headers().clone();
    let (bytes, trailers) = collect_body_and_trailers(resp.into_body()).await?;
    Ok((status, out_headers, bytes, trailers))
}

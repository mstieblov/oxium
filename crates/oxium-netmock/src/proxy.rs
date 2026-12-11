use std::collections::HashMap;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Instant;

use bytes::Bytes;
use http::{Method, Request, Response, StatusCode};
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder as AutoServerBuilder;
use serde_json::json;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio_rustls::TlsAcceptor;

use crate::ca::{CaError, MitmCa};
use crate::websocket::{
    compute_ws_accept_key, relay_upstream_ws_upgraded, serve_mock_ws_upgraded,
};
use crate::wiremock::{
    CapturedExchange, IncomingRequestView, NetworkMode, WireMockStore,
};

type BoxBody = Full<Bytes>;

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
                            let _ = hyper::server::conn::http1::Builder::new()
                                .preserve_header_case(true)
                                .title_case_headers(true)
                                .serve_connection(io, svc)
                                .with_upgrades()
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
            .body(Full::new(Bytes::new()))
            .unwrap();
    }

    dispatch_http_exchange(req, "http", None, store, epoch).await
}

struct FlightGuard(WireMockStore);
impl Drop for FlightGuard {
    fn drop(&mut self) {
        self.0.dec_in_flight();
    }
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
                .body(Full::new(Bytes::from(payload)))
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
            .body(Full::new(Bytes::new()))
            .unwrap();
    }

    store.inc_in_flight();
    let _guard = FlightGuard(store.clone());

    let started_mono_ms = epoch.elapsed().as_millis() as u64;
    let started_inst = Instant::now();

    let (parts, body_incoming) = req.into_parts();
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
    for (k, v) in &parts.headers {
        if let Ok(val) = v.to_str() {
            req_headers.insert(k.as_str().to_owned(), val.to_owned());
        }
    }

    let req_body_bytes = body_incoming
        .collect()
        .await
        .map(|c| c.to_bytes())
        .unwrap_or_default();

    let mode = store.mode();
    if mode != NetworkMode::Passthrough {
        let view = IncomingRequestView {
            method: &method_str,
            host: &host,
            path_and_query: &path_and_query,
            headers: &req_headers,
            body: &req_body_bytes,
        };

        if let Some(mock) = store.match_request(&view) {
            if mock.delay_ms > 0 {
                tokio::time::sleep(std::time::Duration::from_millis(mock.delay_ms)).await;
            }

            let mut builder = Response::builder().status(mock.status);
            for (k, v) in &mock.headers {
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
                response_headers: mock.headers,
                response_body: resp_body_str,
                matched_stub_id: Some(mock.stub_id),
            });

            return builder
                .body(Full::new(Bytes::from(mock.body)))
                .unwrap_or_else(|_| {
                    Response::new(Full::new(Bytes::from_static(b"invalid mock headers")))
                });
        }
    }

    if mode == NetworkMode::Hermetic {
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
            .body(Full::new(Bytes::from(payload)))
            .unwrap();
    }

    // Hybrid or Passthrough upstream forwarding (HTTP plain upstream for local dev / staging services)
    if scheme == "http"
        && let Ok((status, resp_headers, resp_bytes)) =
            forward_plain_http(&method_str, &host, &path_and_query, &req_headers, &req_body_bytes)
                .await
    {
        let mut builder = Response::builder().status(status);
        for (k, v) in &resp_headers {
            builder = builder.header(k.as_str(), v.as_str());
        }
        store.record_exchange(CapturedExchange {
            started_mono_ms,
            duration_ms: started_inst.elapsed().as_millis() as u64,
            method: method_str,
            scheme,
            host,
            path_and_query,
            request_headers: req_headers,
            request_body: String::from_utf8_lossy(&req_body_bytes).into_owned(),
            response_status: status,
            response_headers: resp_headers,
            response_body: String::from_utf8_lossy(&resp_bytes).into_owned(),
            matched_stub_id: None,
        });
        return builder.body(Full::new(resp_bytes)).unwrap();
    }

    Response::builder()
        .status(StatusCode::BAD_GATEWAY)
        .body(Full::new(Bytes::from(format!(
            "Oxium proxy: upstream unreachable for {scheme}://{host}{path_and_query}"
        ))))
        .unwrap()
}

async fn forward_plain_http(
    method: &str,
    host: &str,
    path_and_query: &str,
    headers: &HashMap<String, String>,
    body: &[u8],
) -> Result<(u16, HashMap<String, String>, Bytes), std::io::Error> {
    let connect_target = if host.contains(':') {
        host.to_owned()
    } else {
        format!("{host}:80")
    };
    let tcp = TcpStream::connect(&connect_target).await?;
    let io = TokioIo::new(tcp);
    let (mut sender, conn) = hyper::client::conn::http1::handshake(io)
        .await
        .map_err(std::io::Error::other)?;
    tokio::spawn(async move {
        let _ = conn.await;
    });

    let mut req_builder = Request::builder().method(method).uri(path_and_query);
    for (k, v) in headers {
        if !k.eq_ignore_ascii_case("proxy-connection") {
            req_builder = req_builder.header(k.as_str(), v.as_str());
        }
    }
    if !headers.keys().any(|k| k.eq_ignore_ascii_case("host")) {
        req_builder = req_builder.header("host", host);
    }
    let outbound = req_builder
        .body(Full::new(Bytes::copy_from_slice(body)))
        .map_err(std::io::Error::other)?;

    let resp = sender
        .send_request(outbound)
        .await
        .map_err(std::io::Error::other)?;
    let status = resp.status().as_u16();
    let mut out_headers = HashMap::new();
    for (k, v) in resp.headers() {
        if let Ok(val) = v.to_str() {
            out_headers.insert(k.as_str().to_owned(), val.to_owned());
        }
    }
    let bytes = resp
        .into_body()
        .collect()
        .await
        .map_err(std::io::Error::other)?
        .to_bytes();
    Ok((status, out_headers, bytes))
}

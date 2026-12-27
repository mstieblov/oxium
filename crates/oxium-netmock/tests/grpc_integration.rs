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
use http::{HeaderMap, HeaderValue, Request, Response, StatusCode};
use http_body_util::{BodyExt, Full};
use hyper::body::{Body, Frame, Incoming};
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo};
use oxium_netmock::{
    GRPC_FRAME_HEADER_LEN, GrpcDirection, GrpcError, GrpcFrame, GrpcMatcher, GrpcProtocol,
    GrpcResponseDef, GrpcServerCommand, GrpcStatus, MAX_GRPC_FRAME_BYTES, MitmCa, MitmProxyServer,
    NetworkMode, ValueMatcher, WireMockMapping, WireMockRequestPattern, WireMockResponseDef,
    WireMockStore, decode_grpc_frames, decode_grpc_web_body, detect_grpc_content_type,
    encode_grpc_frame, encode_grpc_web_response, parse_grpc_path, peek_proto_string_fields,
    percent_decode_grpc_message, percent_encode_grpc_message,
};
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, RootCertStore};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio_rustls::{TlsAcceptor, TlsConnector};

struct TrailerBody {
    data: Option<Bytes>,
    trailers: Option<HeaderMap>,
}

impl Body for TrailerBody {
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

struct MpscBody {
    rx: mpsc::UnboundedReceiver<Frame<Bytes>>,
}

impl Body for MpscBody {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        self.rx.poll_recv(cx).map(|opt| opt.map(Ok))
    }
}

fn encode_proto_string_field(field_number: u32, value: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let tag = (u64::from(field_number) << 3) | 2;
    write_varint(&mut out, tag);
    write_varint(&mut out, value.len() as u64);
    out.extend_from_slice(value.as_bytes());
    out
}

fn write_varint(out: &mut Vec<u8>, mut v: u64) {
    loop {
        let mut b = (v & 0x7F) as u8;
        v >>= 7;
        if v != 0 {
            b |= 0x80;
        }
        out.push(b);
        if v == 0 {
            break;
        }
    }
}

async fn open_mitm_h2_client(
    proxy_addr: SocketAddr,
    ca: &MitmCa,
    host: &str,
) -> hyper::client::conn::http2::SendRequest<Full<Bytes>> {
    let mut tcp = TcpStream::connect(proxy_addr).await.unwrap();
    let connect_req = format!("CONNECT {host}:443 HTTP/1.1\r\nHost: {host}:443\r\n\r\n");
    tcp.write_all(connect_req.as_bytes()).await.unwrap();

    let mut reply = [0u8; 128];
    let n = tcp.read(&mut reply).await.unwrap();
    assert!(
        std::str::from_utf8(&reply[..n])
            .unwrap()
            .starts_with("HTTP/1.1 200")
    );

    let mut roots = RootCertStore::empty();
    roots.add(ca.ca_cert_der()).unwrap();
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut client_cfg = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    client_cfg.alpn_protocols = vec![b"h2".to_vec()];
    let tls = TlsConnector::from(Arc::new(client_cfg))
        .connect(ServerName::try_from(host.to_owned()).unwrap(), tcp)
        .await
        .unwrap();
    assert_eq!(tls.get_ref().1.alpn_protocol(), Some(b"h2".as_slice()));

    let (sender, conn) =
        hyper::client::conn::http2::handshake(TokioExecutor::new(), TokioIo::new(tls))
            .await
            .unwrap();
    tokio::spawn(async move {
        let _ = conn.await;
    });
    sender
}

#[test]
fn grpc_status_codes_and_percent_encoding_roundtrip() {
    for code in 0u8..=16u8 {
        let st = GrpcStatus::from_u8(code).unwrap();
        assert_eq!(st.as_u8(), code);
        assert_eq!(st.as_header_value(), code.to_string());
    }
    assert!(matches!(
        GrpcStatus::from_u8(17),
        Err(GrpcError::InvalidStatusCode(17))
    ));

    let msg = "Payment declined: 100% failed\nretry later — €";
    let encoded = percent_encode_grpc_message(msg);
    assert!(!encoded.contains('\n'));
    assert!(encoded.contains("%25"));
    assert_eq!(percent_decode_grpc_message(&encoded), msg);
}

#[test]
fn grpc_content_type_and_path_parsing() {
    assert_eq!(
        detect_grpc_content_type("application/grpc"),
        Some(GrpcProtocol::Grpc)
    );
    assert_eq!(
        detect_grpc_content_type("application/grpc+proto; charset=utf-8"),
        Some(GrpcProtocol::Grpc)
    );
    assert_eq!(
        detect_grpc_content_type("application/grpc-web+proto"),
        Some(GrpcProtocol::GrpcWeb)
    );
    assert_eq!(
        detect_grpc_content_type("application/grpc-web-text+proto"),
        Some(GrpcProtocol::GrpcWebText)
    );
    assert_eq!(detect_grpc_content_type("application/json"), None);

    assert_eq!(
        parse_grpc_path("/payments.v1.PaymentService/Charge?debug=1"),
        Some(("payments.v1.PaymentService".into(), "Charge".into()))
    );
    assert_eq!(parse_grpc_path("/OnlyService"), None);
    assert_eq!(parse_grpc_path("/a/b/c"), None);
    assert_eq!(parse_grpc_path("/ /m"), None);
}

#[test]
fn grpc_frame_encode_decode_and_bounds_hardening() {
    let f1 = encode_grpc_frame(false, b"hello").unwrap();
    let f2 = encode_grpc_frame(true, b"world!").unwrap();
    let mut combined = f1;
    combined.extend_from_slice(&f2);

    let decoded = decode_grpc_frames(&combined).unwrap();
    assert_eq!(decoded.len(), 2);
    assert!(!decoded[0].compressed);
    assert_eq!(decoded[0].payload, b"hello");
    assert!(decoded[1].compressed);
    assert_eq!(decoded[1].payload, b"world!");

    assert!(matches!(
        decode_grpc_frames(&[0, 0, 1]),
        Err(GrpcError::TruncatedHeader(3))
    ));
    assert!(matches!(
        decode_grpc_frames(&[0, 0, 0, 0, 10, 1, 2]),
        Err(GrpcError::TruncatedPayload {
            expected: 10,
            actual: 2
        })
    ));
    let mut huge = [0u8; GRPC_FRAME_HEADER_LEN];
    huge[1..5].copy_from_slice(&((MAX_GRPC_FRAME_BYTES + 1) as u32).to_be_bytes());
    assert!(matches!(
        decode_grpc_frames(&huge),
        Err(GrpcError::FrameTooLarge { .. })
    ));
}

#[test]
fn grpc_web_binary_and_text_roundtrip_with_trailers() {
    let frames = vec![GrpcFrame {
        compressed: false,
        payload: b"proto-bytes".to_vec(),
    }];
    let trailers = vec![
        ("grpc-status".to_owned(), "0".to_owned()),
        ("x-trace-id".to_owned(), "trace-42".to_owned()),
    ];

    for is_text in [false, true] {
        let encoded = encode_grpc_web_response(&frames, &trailers, is_text).unwrap();
        let (dec_frames, dec_trailers) = decode_grpc_web_body(&encoded, is_text).unwrap();
        assert_eq!(dec_frames, frames);
        assert_eq!(dec_trailers, trailers);
    }
}

#[test]
fn proto_string_field_peeker_and_grpc_matcher_work() {
    let mut payload = encode_proto_string_field(1, "USD");
    payload.extend_from_slice(&encode_proto_string_field(2, "acct_oxium_99"));
    let fields = peek_proto_string_fields(&payload);
    assert_eq!(fields.get(&1).unwrap(), &vec!["USD".to_owned()]);
    assert_eq!(fields.get(&2).unwrap(), &vec!["acct_oxium_99".to_owned()]);

    let framed = encode_grpc_frame(false, &payload).unwrap();
    let headers = HashMap::from([
        ("content-type".into(), "application/grpc+proto".into()),
        ("x-tenant".into(), "acme-mobile".into()),
    ]);

    let matcher = GrpcMatcher {
        service: Some("bank.v1.Ledger".into()),
        method: Some("PostEntry".into()),
        metadata: HashMap::from([(
            "x-tenant".into(),
            ValueMatcher {
                equal_to: Some("acme-mobile".into()),
                ..Default::default()
            },
        )]),
        grpc_web: Some(false),
        proto_string_fields: HashMap::from([(
            2,
            ValueMatcher {
                contains: Some("oxium".into()),
                ..Default::default()
            },
        )]),
        ..Default::default()
    };

    assert!(matcher.matches_http_request("/bank.v1.Ledger/PostEntry", &headers, &framed));
    assert!(!matcher.matches_http_request("/bank.v1.Ledger/Other", &headers, &framed));
}

#[tokio::test]
async fn https_connect_mitm_h2_unary_grpc_stub_and_sequence_with_trailers() {
    let ca = MitmCa::generate().unwrap();
    let store = WireMockStore::new(NetworkMode::Hermetic);

    let reply_payload = encode_proto_string_field(1, "tx_grpc_01");
    let stub_id = store
        .register_dynamic_stub(WireMockMapping {
            id: Some("grpc-charge-retry".into()),
            name: Some("gRPC Charge Retry".into()),
            priority: 1,
            request: WireMockRequestPattern {
                host: Some("grpc.bank.internal".into()),
                grpc: Some(GrpcMatcher {
                    full_method: Some("payments.PaymentService/Charge".into()),
                    proto_string_fields: HashMap::from([(
                        1,
                        ValueMatcher {
                            equal_to: Some("order_42".into()),
                            ..Default::default()
                        },
                    )]),
                    ..Default::default()
                }),
                ..Default::default()
            },
            response: WireMockResponseDef::default(),
            response_sequence: vec![
                WireMockResponseDef {
                    status: 200,
                    grpc: Some(GrpcResponseDef {
                        status: GrpcStatus::Unavailable.as_u8(),
                        message: Some("backend busy, retry".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                WireMockResponseDef {
                    status: 200,
                    grpc: Some(GrpcResponseDef {
                        status: GrpcStatus::Ok.as_u8(),
                        message_base64: Some(BASE64.encode(&reply_payload)),
                        trailers: HashMap::from([("x-oxium-attempt".into(), "2".into())]),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
            ],
        })
        .unwrap();

    let proxy = MitmProxyServer::start(
        "127.0.0.1:0".parse().unwrap(),
        Arc::clone(&ca),
        store.clone(),
        Instant::now(),
    )
    .await
    .unwrap();

    let mut sender = open_mitm_h2_client(proxy.listen_addr(), &ca, "grpc.bank.internal").await;
    let req_bytes = encode_grpc_frame(false, &encode_proto_string_field(1, "order_42")).unwrap();

    let make_req = |path: &str| {
        Request::builder()
            .method("POST")
            .uri(format!("https://grpc.bank.internal{path}"))
            .header("content-type", "application/grpc+proto")
            .header("te", "trailers")
            .body(Full::new(Bytes::from(req_bytes.clone())))
            .unwrap()
    };

    // Call 1 -> UNAVAILABLE (14)
    let r1 = sender
        .send_request(make_req("/payments.PaymentService/Charge"))
        .await
        .unwrap();
    assert_eq!(r1.status(), StatusCode::OK);
    let c1 = r1.into_body().collect().await.unwrap();
    let t1 = c1.trailers().expect("grpc-status trailer required");
    assert_eq!(t1.get("grpc-status").unwrap(), "14");
    assert_eq!(
        percent_decode_grpc_message(t1.get("grpc-message").unwrap().to_str().unwrap()),
        "backend busy, retry"
    );

    // Call 2 -> OK (0) with framed protobuf reply + custom trailer
    let r2 = sender
        .send_request(make_req("/payments.PaymentService/Charge"))
        .await
        .unwrap();
    assert_eq!(r2.status(), StatusCode::OK);
    let c2 = r2.into_body().collect().await.unwrap();
    let t2 = c2.trailers().expect("grpc-status trailer required");
    assert_eq!(t2.get("grpc-status").unwrap(), "0");
    assert_eq!(t2.get("x-oxium-attempt").unwrap(), "2");
    let frames = decode_grpc_frames(&c2.to_bytes()).unwrap();
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].payload, reply_payload);

    // Call 3 -> Unmocked RPC blocked in Hermetic mode with UNIMPLEMENTED (12)
    let r3 = sender
        .send_request(make_req("/payments.PaymentService/Refund"))
        .await
        .unwrap();
    assert_eq!(r3.status(), StatusCode::OK);
    let c3 = r3.into_body().collect().await.unwrap();
    let t3 = c3.trailers().expect("hermetic gRPC error trailer required");
    assert_eq!(t3.get("grpc-status").unwrap(), "12");
    assert_eq!(store.stub_call_count(&stub_id), 2);
    assert_eq!(store.captured_exchanges()[2].response_status, 599);

    proxy.shutdown().await;
}

#[tokio::test]
async fn h2c_cleartext_and_https_h2_upstream_grpc_relay_preserve_trailers() {
    // 1. Real cleartext h2c gRPC upstream server
    let h2c_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let h2c_addr = h2c_listener.local_addr().unwrap();
    let h2c_task = tokio::spawn(async move {
        while let Ok((sock, _)) = h2c_listener.accept().await {
            tokio::spawn(async move {
                let svc = service_fn(|req: Request<Incoming>| async move {
                    let body = req.into_body().collect().await.unwrap().to_bytes();
                    let in_frames = decode_grpc_frames(&body).unwrap();
                    let mut reply = b"echo:".to_vec();
                    reply.extend_from_slice(&in_frames[0].payload);
                    let out_frame = encode_grpc_frame(false, &reply).unwrap();
                    let mut trailers = HeaderMap::new();
                    trailers.insert("grpc-status", HeaderValue::from_static("0"));
                    trailers.insert("x-upstream-proto", HeaderValue::from_static("h2c"));
                    Ok::<_, Infallible>(
                        Response::builder()
                            .status(StatusCode::OK)
                            .header("content-type", "application/grpc")
                            .body(TrailerBody {
                                data: Some(Bytes::from(out_frame)),
                                trailers: Some(trailers),
                            })
                            .unwrap(),
                    )
                });
                let _ = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
                    .serve_connection(TokioIo::new(sock), svc)
                    .await;
            });
        }
    });

    // 2. Real TLS ALPN h2 gRPC upstream server
    let upstream_ca = MitmCa::generate().unwrap();
    let tls_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let tls_addr = tls_listener.local_addr().unwrap();
    let upstream_server_cfg = upstream_ca
        .server_config_for_host(&tls_addr.ip().to_string())
        .unwrap();
    let tls_task = tokio::spawn(async move {
        let acceptor = TlsAcceptor::from(upstream_server_cfg);
        while let Ok((sock, _)) = tls_listener.accept().await {
            let acc = acceptor.clone();
            tokio::spawn(async move {
                if let Ok(tls) = acc.accept(sock).await {
                    let svc = service_fn(|_req: Request<Incoming>| async move {
                        let out_frame = encode_grpc_frame(false, b"tls-h2-ok").unwrap();
                        let mut trailers = HeaderMap::new();
                        trailers.insert("grpc-status", HeaderValue::from_static("0"));
                        trailers.insert("x-upstream-proto", HeaderValue::from_static("h2-tls"));
                        Ok::<_, Infallible>(
                            Response::builder()
                                .status(StatusCode::OK)
                                .header("content-type", "application/grpc")
                                .body(TrailerBody {
                                    data: Some(Bytes::from(out_frame)),
                                    trailers: Some(trailers),
                                })
                                .unwrap(),
                        )
                    });
                    let _ = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
                        .serve_connection(TokioIo::new(tls), svc)
                        .await;
                }
            });
        }
    });

    let oxium_ca = MitmCa::generate().unwrap();
    let store = WireMockStore::new(NetworkMode::Hybrid);
    store.add_upstream_root_der(upstream_ca.ca_cert_der().as_ref().to_vec());
    let proxy = MitmProxyServer::start(
        "127.0.0.1:0".parse().unwrap(),
        Arc::clone(&oxium_ca),
        store.clone(),
        Instant::now(),
    )
    .await
    .unwrap();

    // Test h2c direct through proxy
    let tcp = TcpStream::connect(proxy.listen_addr()).await.unwrap();
    let (mut h2c_sender, h2c_conn) =
        hyper::client::conn::http2::handshake(TokioExecutor::new(), TokioIo::new(tcp))
            .await
            .unwrap();
    tokio::spawn(async move {
        let _ = h2c_conn.await;
    });
    let req_frame = encode_grpc_frame(false, b"ping").unwrap();
    let resp = h2c_sender
        .send_request(
            Request::builder()
                .method("POST")
                .uri(format!("http://{h2c_addr}/echo.EchoService/Say"))
                .header("content-type", "application/grpc")
                .body(Full::new(Bytes::from(req_frame)))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let collected = resp.into_body().collect().await.unwrap();
    assert_eq!(collected.trailers().unwrap().get("grpc-status").unwrap(), "0");
    assert_eq!(
        collected.trailers().unwrap().get("x-upstream-proto").unwrap(),
        "h2c"
    );
    let out_frames = decode_grpc_frames(&collected.to_bytes()).unwrap();
    assert_eq!(out_frames[0].payload, b"echo:ping");

    // Test HTTPS ALPN h2 upstream relay through CONNECT MITM
    let mut tls_sender =
        open_mitm_h2_client(proxy.listen_addr(), &oxium_ca, &tls_addr.ip().to_string()).await;
    let tls_resp = tls_sender
        .send_request(
            Request::builder()
                .method("POST")
                .uri(format!("https://{tls_addr}/health.Health/Check"))
                .header("content-type", "application/grpc")
                .body(Full::new(Bytes::from(encode_grpc_frame(false, b"").unwrap())))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(tls_resp.status(), StatusCode::OK);
    let tls_col = tls_resp.into_body().collect().await.unwrap();
    assert_eq!(tls_col.trailers().unwrap().get("grpc-status").unwrap(), "0");
    assert_eq!(
        tls_col.trailers().unwrap().get("x-upstream-proto").unwrap(),
        "h2-tls"
    );
    assert_eq!(
        decode_grpc_frames(&tls_col.to_bytes()).unwrap()[0].payload,
        b"tls-h2-ok"
    );

    proxy.shutdown().await;
    h2c_task.abort();
    tls_task.abort();
}

#[tokio::test]
async fn grpc_web_binary_and_text_stubs_work_over_http1() {
    let ca = MitmCa::generate().unwrap();
    let store = WireMockStore::new(NetworkMode::Hermetic);
    store
        .register_dynamic_stub(WireMockMapping {
            id: Some("grpc-web-profile".into()),
            name: None,
            priority: 1,
            request: WireMockRequestPattern {
                grpc: Some(GrpcMatcher {
                    service: Some("users.UserService".into()),
                    method: Some("GetProfile".into()),
                    grpc_web: Some(true),
                    ..Default::default()
                }),
                ..Default::default()
            },
            response: WireMockResponseDef {
                status: 200,
                grpc: Some(GrpcResponseDef {
                    status: GrpcStatus::Ok.as_u8(),
                    message_base64: Some(BASE64.encode(b"alice")),
                    trailers: HashMap::from([("x-web-gw".into(), "oxium".into())]),
                    ..Default::default()
                }),
                ..Default::default()
            },
            response_sequence: Vec::new(),
        })
        .unwrap();

    let proxy = MitmProxyServer::start(
        "127.0.0.1:0".parse().unwrap(),
        ca,
        store,
        Instant::now(),
    )
    .await
    .unwrap();

    for (ct, is_text) in [
        ("application/grpc-web+proto", false),
        ("application/grpc-web-text+proto", true),
    ] {
        let tcp = TcpStream::connect(proxy.listen_addr()).await.unwrap();
        let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tcp))
            .await
            .unwrap();
        tokio::spawn(async move {
            let _ = conn.await;
        });

        let req_body = if is_text {
            BASE64
                .encode(encode_grpc_frame(false, b"req").unwrap())
                .into_bytes()
        } else {
            encode_grpc_frame(false, b"req").unwrap()
        };
        let resp = sender
            .send_request(
                Request::builder()
                    .method("POST")
                    .uri("http://api.local/users.UserService/GetProfile")
                    .header("host", "api.local")
                    .header("content-type", ct)
                    .body(Full::new(Bytes::from(req_body)))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let raw = resp.into_body().collect().await.unwrap().to_bytes();
        let (frames, trailers) = decode_grpc_web_body(&raw, is_text).unwrap();
        assert_eq!(frames[0].payload, b"alice");
        assert!(
            trailers
                .iter()
                .any(|(k, v)| k == "grpc-status" && v == "0")
        );
        assert!(
            trailers
                .iter()
                .any(|(k, v)| k == "x-web-gw" && v == "oxium")
        );
    }

    proxy.shutdown().await;
}

#[tokio::test]
async fn grpc_streaming_mock_channel_supports_pre_push_auto_reply_and_close() {
    let ca = MitmCa::generate().unwrap();
    let store = WireMockStore::new(NetworkMode::Hermetic);

    let ch = store.grpc_hub().register_channel(
        "market.Ticker".into(),
        "Subscribe".into(),
        Some("stream.bank.internal".into()),
        true,
    );
    ch.push_command(GrpcServerCommand::Message(b"WELCOME".to_vec()));
    ch.add_auto_reply(b"BTC".to_vec(), b"BTC:100000".to_vec());

    let proxy = MitmProxyServer::start(
        "127.0.0.1:0".parse().unwrap(),
        Arc::clone(&ca),
        store.clone(),
        Instant::now(),
    )
    .await
    .unwrap();

    // Connect with a streaming request body channel over MITM TLS h2
    let mut tcp = TcpStream::connect(proxy.listen_addr()).await.unwrap();
    tcp.write_all(
        b"CONNECT stream.bank.internal:443 HTTP/1.1\r\nHost: stream.bank.internal:443\r\n\r\n",
    )
    .await
    .unwrap();
    let mut buf = [0u8; 128];
    let n = tcp.read(&mut buf).await.unwrap();
    assert!(std::str::from_utf8(&buf[..n]).unwrap().starts_with("HTTP/1.1 200"));

    let mut roots = RootCertStore::empty();
    roots.add(ca.ca_cert_der()).unwrap();
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut client_cfg = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    client_cfg.alpn_protocols = vec![b"h2".to_vec()];
    let tls = TlsConnector::from(Arc::new(client_cfg))
        .connect(
            ServerName::try_from("stream.bank.internal").unwrap(),
            tcp,
        )
        .await
        .unwrap();
    let (mut sender, conn) =
        hyper::client::conn::http2::handshake(TokioExecutor::new(), TokioIo::new(tls))
            .await
            .unwrap();
    tokio::spawn(async move {
        let _ = conn.await;
    });

    let (req_tx, req_rx) = mpsc::unbounded_channel::<Frame<Bytes>>();
    let resp = sender
        .send_request(
            Request::builder()
                .method("POST")
                .uri("https://stream.bank.internal/market.Ticker/Subscribe")
                .header("content-type", "application/grpc")
                .body(MpscBody { rx: req_rx })
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    // Persistent gRPC stream must never pin Oxium's quiescence counter!
    assert_eq!(store.in_flight_count(), 0);

    let mut resp_body = resp.into_body();
    let first = resp_body.frame().await.unwrap().unwrap().into_data().unwrap();
    assert_eq!(decode_grpc_frames(&first).unwrap()[0].payload, b"WELCOME");

    // Client sends bidi message -> triggers auto-reply
    req_tx
        .send(Frame::data(Bytes::from(
            encode_grpc_frame(false, b"SUB:BTC").unwrap(),
        )))
        .unwrap();
    let second = resp_body.frame().await.unwrap().unwrap().into_data().unwrap();
    assert_eq!(
        decode_grpc_frames(&second).unwrap()[0].payload,
        b"BTC:100000"
    );

    // Server pushes live event then closes cleanly with OK status trailer
    ch.push_command(GrpcServerCommand::Message(b"ETH:4200".to_vec()));
    ch.push_command(GrpcServerCommand::Close {
        status: GrpcStatus::Ok,
        message: None,
        trailers: vec![("x-stream-done".into(), "true".into())],
    });
    let third = resp_body.frame().await.unwrap().unwrap().into_data().unwrap();
    assert_eq!(decode_grpc_frames(&third).unwrap()[0].payload, b"ETH:4200");
    let tr = resp_body
        .frame()
        .await
        .unwrap()
        .unwrap()
        .into_trailers()
        .unwrap();
    assert_eq!(tr.get("grpc-status").unwrap(), "0");
    assert_eq!(tr.get("x-stream-done").unwrap(), "true");

    drop(req_tx);
    assert_eq!(ch.received_messages(), vec![b"SUB:BTC".to_vec()]);
    assert!(
        store
            .grpc_hub()
            .captured_frames()
            .iter()
            .any(|f| f.direction == GrpcDirection::ClientToServer)
    );

    store.reset_test_scope();
    assert!(store.grpc_hub().get_channel(&ch.id).is_none());
    assert!(store.grpc_hub().captured_frames().is_empty());

    proxy.shutdown().await;
}

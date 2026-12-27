pub mod ca;
pub mod graphql;
pub mod grpc;
pub mod proxy;
pub mod websocket;
pub mod wiremock;

pub use ca::{CaError, MitmCa};
pub use graphql::{
    GraphQlMatcher, GraphQlOperationType, GraphQlRequestOp, GraphQlWsMessage,
    ParsedGraphQlOperation, build_graphql_ws_complete, build_graphql_ws_error,
    build_graphql_ws_next, extract_graphql_operations, matches_json_path, parse_graphql_document,
    parse_graphql_ws_message,
};
pub use grpc::{
    CapturedGrpcFrame, GRPC_FRAME_HEADER_LEN, GRPC_WEB_TRAILER_FLAG, GrpcDirection, GrpcError,
    GrpcFrame, GrpcHub, GrpcMatcher, GrpcMockChannel, GrpcProtocol, GrpcResponseDef,
    GrpcServerCommand, GrpcStatus, MAX_GRPC_CAPTURED_FRAMES, MAX_GRPC_CHANNEL_BUFFER,
    MAX_GRPC_FRAME_BYTES, MAX_GRPC_FRAMES_PER_MESSAGE, MAX_GRPC_PENDING_COMMANDS,
    MAX_GRPC_RECEIVED_MESSAGES, MAX_GRPC_TRAILER_BYTES, MAX_PROTO_FIELD_NUMBER,
    decode_bin_metadata, decode_grpc_frames, decode_grpc_web_body, detect_grpc_content_type,
    detect_grpc_protocol, detect_grpc_protocol_headers, encode_bin_metadata, encode_grpc_frame,
    encode_grpc_web_response, encode_grpc_web_trailers_frame, is_grpc_reserved_trailer,
    parse_grpc_path, parse_grpc_timeout, peek_proto_string_fields, percent_decode_grpc_message,
    percent_encode_grpc_message,
};
pub use proxy::MitmProxyServer;
pub use websocket::{
    CapturedWsFrame, WsDirection, WsHub, WsMockChannel, WsServerCommand, compute_ws_accept_key,
};
pub use wiremock::{
    CapturedExchange, IncomingRequestView, NetworkConditions, NetworkMode, ResolvedMockResponse,
    ValueMatcher, WireMockError, WireMockMapping, WireMockRequestPattern, WireMockResponseDef,
    WireMockStore,
};

/// Splits an HTTP authority/Host header value into `(bare_host, optional_port)`,
/// handling bracketed IPv6 (`[::1]:8443`, `[::1]`), bare IPv6 (`::1`), IPv4, and DNS names.
pub(crate) fn split_host_and_port(raw_host: &str) -> (&str, Option<&str>) {
    let trimmed = raw_host.trim();
    if let Some(after_open) = trimmed.strip_prefix('[') {
        if let Some((ip, rest)) = after_open.split_once(']') {
            let port = rest.strip_prefix(':').filter(|p| !p.is_empty());
            return (ip, port);
        }
        return (after_open, None);
    }
    if let Some((h, port)) = trimmed.rsplit_once(':')
        && !h.contains(':')
        && !port.is_empty()
        && port.bytes().all(|b| b.is_ascii_digit())
    {
        return (h, Some(port));
    }
    (trimmed, None)
}

/// Formats an authority/Host header into a `TcpStream::connect` target with a default port,
/// bracketing bare IPv6 literals when needed.
pub(crate) fn format_connect_addr(raw_host: &str, default_port: u16) -> String {
    let (host, port) = split_host_and_port(raw_host);
    let port_str = port.map(str::to_owned).unwrap_or_else(|| default_port.to_string());
    if host.contains(':') {
        format!("[{host}]:{port_str}")
    } else {
        format!("{host}:{port_str}")
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::net::SocketAddr;
    use std::sync::Arc;
    use std::time::Instant;

    use bytes::Bytes;
    use http::Request;
    use http_body_util::{BodyExt, Full};
    use hyper_util::rt::TokioIo;
    use rustls::{ClientConfig, RootCertStore};
    use rustls::pki_types::ServerName;
    use serde_json::json;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;
    use tokio_rustls::TlsConnector;

    use super::*;

    #[tokio::test]
    async fn https_connect_mitm_and_stateful_wiremock_sequence_work() {
        let ca = MitmCa::generate().unwrap();
        let store = WireMockStore::new(NetworkMode::Hermetic);

        // Register a stateful sequence stub: First 503 Service Unavailable -> Then 200 OK
        let stub_id = store
            .register_dynamic_stub(WireMockMapping {
                id: Some("checkout-retry".into()),
                name: Some("Payment Retry Sequence".into()),
                priority: 1,
                request: WireMockRequestPattern {
                    method: Some("POST".into()),
                    host: Some("api.bank.internal".into()),
                    url_path: Some("/v2/payments".into()),
                    body_patterns: vec![ValueMatcher {
                        equal_to_json: Some(json!({"amount": 4999, "currency": "USD"})),
                        ..Default::default()
                    }],
                    ..Default::default()
                },
                response: WireMockResponseDef::default(),
                response_sequence: vec![
                    WireMockResponseDef {
                        status: 503,
                        json_body: Some(json!({"retryable": true})),
                        ..Default::default()
                    },
                    WireMockResponseDef {
                        status: 200,
                        json_body: Some(json!({"tx_id": "tx_oxium_01", "status": "CONFIRMED"})),
                        ..Default::default()
                    },
                ],
            })
            .unwrap();

        let server = MitmProxyServer::start(
            "127.0.0.1:0".parse::<SocketAddr>().unwrap(),
            Arc::clone(&ca),
            store.clone(),
            Instant::now(),
        )
        .await
        .unwrap();

        // Connect through HTTP CONNECT tunnel and verify TLS handshake using ONLY Oxium's Root CA!
        let mut tcp = TcpStream::connect(server.listen_addr()).await.unwrap();
        tcp.write_all(
            b"CONNECT api.bank.internal:443 HTTP/1.1\r\nHost: api.bank.internal:443\r\n\r\n",
        )
        .await
        .unwrap();

        let mut resp_buf = [0u8; 128];
        let n = tcp.read(&mut resp_buf).await.unwrap();
        let tunnel_reply = std::str::from_utf8(&resp_buf[..n]).unwrap();
        assert!(tunnel_reply.starts_with("HTTP/1.1 200"));

        let mut root_store = RootCertStore::empty();
        root_store.add(ca.ca_cert_der()).unwrap();
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let client_cfg = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(root_store)
            .with_no_client_auth();
        let connector = TlsConnector::from(Arc::new(client_cfg));
        let server_name = ServerName::try_from("api.bank.internal").unwrap();
        let tls_stream = connector.connect(server_name, tcp).await.unwrap();

        let io = TokioIo::new(tls_stream);
        let (mut sender, conn) = hyper::client::conn::http1::handshake(io).await.unwrap();
        tokio::spawn(async move {
            let _ = conn.await;
        });

        let make_req = || {
            Request::builder()
                .method("POST")
                .uri("/v2/payments?attempt=true")
                .header("host", "api.bank.internal")
                .header("content-type", "application/json")
                .body(Full::new(Bytes::from_static(
                    br#"{"currency":"USD","amount":4999}"#,
                )))
                .unwrap()
        };

        // Call #1 -> 503
        let r1 = sender.send_request(make_req()).await.unwrap();
        assert_eq!(r1.status().as_u16(), 503);
        let _ = r1.into_body().collect().await.unwrap();

        // Call #2 -> 200
        let r2 = sender.send_request(make_req()).await.unwrap();
        assert_eq!(r2.status().as_u16(), 200);
        let b2 = r2.into_body().collect().await.unwrap().to_bytes();
        let j2: serde_json::Value = serde_json::from_slice(&b2).unwrap();
        assert_eq!(j2["status"], "CONFIRMED");

        // Call #3 (Unmocked endpoint in Hermetic mode) -> 599 blocked with stub suggestion!
        let unmocked_req = Request::builder()
            .method("GET")
            .uri("/v2/analytics/leak")
            .header("host", "api.bank.internal")
            .body(Full::new(Bytes::new()))
            .unwrap();
        let r3 = sender.send_request(unmocked_req).await.unwrap();
        assert_eq!(r3.status().as_u16(), 599);

        assert_eq!(store.stub_call_count(&stub_id), 2);
        assert_eq!(store.captured_exchanges().len(), 3);
        assert_eq!(store.in_flight_count(), 0);

        // Verify CapturedExchange -> sanitized WireMock JSON mapping export
        let exported = store.captured_exchanges()[1].to_wiremock_mapping(&["Authorization".into()]);
        assert_eq!(exported.response.status, 200);
        assert!(exported.response.json_body.is_some());

        let _ = HashMap::<String, String>::new();
        server.shutdown().await;
    }

    #[test]
    fn ca_leaf_cache_normalizes_host_and_supports_ip_sans() {
        let ca = MitmCa::generate().unwrap();
        let c1 = ca.server_config_for_host("API.Shop.Internal:443").unwrap();
        let c2 = ca.server_config_for_host("api.shop.internal").unwrap();
        assert!(Arc::ptr_eq(&c1, &c2));

        let ip_cfg = ca.server_config_for_host("127.0.0.1:8443").unwrap();
        assert!(!Arc::ptr_eq(&c1, &ip_cfg));
        assert!(ca.ca_cert_pem().contains("BEGIN CERTIFICATE"));
    }

    #[test]
    fn wiremock_matchers_priority_directory_loader_and_scope_reset() {
        let tmp = std::env::temp_dir().join(format!("oxium-wm-unit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(tmp.join("mappings")).unwrap();
        std::fs::create_dir_all(tmp.join("__files")).unwrap();

        std::fs::write(tmp.join("__files/profile.json"), br#"{"tier":"platinum"}"#).unwrap();
        std::fs::write(
            tmp.join("mappings/static_profile.json"),
            br#"{
                "id": "static-profile",
                "priority": 5,
                "request": {
                    "method": "GET",
                    "urlPathPattern": "^/v1/users/[0-9]+$",
                    "queryParameters": { "expand": { "equalTo": "tier" } },
                    "headers": { "X-Client": { "contains": "oxium" } }
                },
                "response": {
                    "status": 200,
                    "bodyFileName": "profile.json"
                }
            }"#,
        )
        .unwrap();

        let store = WireMockStore::new(NetworkMode::Hybrid);
        assert_eq!(store.load_wiremock_dir(&tmp).unwrap(), 1);

        // Invalid regex must be rejected at registration time
        let bad_re = store.register_dynamic_stub(WireMockMapping {
            id: None,
            name: None,
            priority: 1,
            request: WireMockRequestPattern {
                url_pattern: Some("[unclosed".into()),
                ..Default::default()
            },
            response: WireMockResponseDef::default(),
            response_sequence: Vec::new(),
        });
        assert!(matches!(bad_re, Err(WireMockError::Regex { .. })));

        let headers = HashMap::from([("x-client".into(), "oxium-android/1.0".into())]);
        let req = IncomingRequestView {
            method: "GET",
            host: "api.corp.io",
            path_and_query: "/v1/users/42?expand=tier",
            headers: &headers,
            body: b"",
        };
        let static_hit = store.match_request(&req).unwrap();
        assert_eq!(static_hit.stub_id, "static-profile");
        assert_eq!(static_hit.body, br#"{"tier":"platinum"}"#);

        // Dynamic stub defaults to priority 1 and overrides static priority 5
        let dyn_id = store
            .register_dynamic_stub(WireMockMapping {
                id: Some("dyn-override".into()),
                name: None,
                priority: 5,
                request: WireMockRequestPattern {
                    method: Some("GET".into()),
                    url_path: Some("/v1/users/42".into()),
                    ..Default::default()
                },
                response: WireMockResponseDef {
                    status: 429,
                    body: Some("rate_limited".into()),
                    ..Default::default()
                },
                response_sequence: Vec::new(),
            })
            .unwrap();
        assert_eq!(store.match_request(&req).unwrap().status, 429);
        assert_eq!(store.stub_call_count(&dyn_id), 1);

        // reset_test_scope clears dynamic override & counters while retaining static file mappings
        store.reset_test_scope();
        assert_eq!(store.stub_call_count(&dyn_id), 0);
        assert_eq!(store.match_request(&req).unwrap().status, 200);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn hybrid_mode_forwards_unmocked_plain_http_to_real_upstream() {
        use tokio::net::TcpListener;

        let upstream = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let upstream_addr = upstream.local_addr().unwrap();

        tokio::spawn(async move {
            let (mut sock, _) = upstream.accept().await.unwrap();
            let mut buf = [0u8; 512];
            let _ = sock.read(&mut buf).await.unwrap();
            sock.write_all(
                b"HTTP/1.1 202 Accepted\r\nContent-Type: application/json\r\nContent-Length: 11\r\n\r\n{\"live\":42}",
            )
            .await
            .unwrap();
        });

        let ca = MitmCa::generate().unwrap();
        let store = WireMockStore::new(NetworkMode::Hybrid);
        let proxy = MitmProxyServer::start(
            "127.0.0.1:0".parse().unwrap(),
            ca,
            store.clone(),
            Instant::now(),
        )
        .await
        .unwrap();

        let tcp = TcpStream::connect(proxy.listen_addr()).await.unwrap();
        let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tcp))
            .await
            .unwrap();
        tokio::spawn(async move {
            let _ = conn.await;
        });

        let req = Request::builder()
            .method("GET")
            .uri(format!("http://{upstream_addr}/healthz"))
            .header("host", upstream_addr.to_string())
            .body(Full::new(Bytes::new()))
            .unwrap();
        let resp = sender.send_request(req).await.unwrap();
        assert_eq!(resp.status().as_u16(), 202);
        let body = resp.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(&body[..], br#"{"live":42}"#);
        assert_eq!(store.captured_exchanges()[0].matched_stub_id, None);
        proxy.shutdown().await;
    }

    #[tokio::test]
    async fn wss_connect_mitm_mock_channel_and_ws_upstream_relay_work() {
        use futures_util::{SinkExt, StreamExt};
        use tokio::net::TcpListener;
        use tokio_tungstenite::{accept_async, client_async, tungstenite::protocol::Message};

        let ca = MitmCa::generate().unwrap();
        let store = WireMockStore::new(NetworkMode::Hybrid);

        // 1. Register a mocked `wss://realtime.bank.internal/v1/stream` channel & queue a pre-connect server push!
        let mock_ch = store.ws_hub().register_channel(
            "/v1/stream".into(),
            Some("realtime.bank.internal".into()),
            true,
        );
        mock_ch.push_command(WsServerCommand::Text(r#"{"event":"WELCOME"}"#.into()));
        mock_ch.add_auto_reply("SUBSCRIBE".into(), r#"{"event":"SUBSCRIBED"}"#.into());

        let proxy = MitmProxyServer::start(
            "127.0.0.1:0".parse().unwrap(),
            Arc::clone(&ca),
            store.clone(),
            Instant::now(),
        )
        .await
        .unwrap();

        // Connect through HTTP CONNECT tunnel -> TLS handshake -> WSS Upgrade!
        let mut tcp = TcpStream::connect(proxy.listen_addr()).await.unwrap();
        tcp.write_all(
            b"CONNECT realtime.bank.internal:443 HTTP/1.1\r\nHost: realtime.bank.internal:443\r\n\r\n",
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
        let tls_cfg = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let sni = ServerName::try_from("realtime.bank.internal").unwrap();
        let tls = TlsConnector::from(Arc::new(tls_cfg)).connect(sni, tcp).await.unwrap();

        let (mut wss, _) = client_async("wss://realtime.bank.internal/v1/stream?token=1", tls)
            .await
            .unwrap();

        // Persistent WSS socket must NOT inflate `in_flight_count()`!
        assert_eq!(store.in_flight_count(), 0);

        // Receive buffered pre-connect server push
        let first = wss.next().await.unwrap().unwrap();
        assert_eq!(first.into_text().unwrap().as_str(), r#"{"event":"WELCOME"}"#);

        // Send client frame -> triggers auto-reply + live server push!
        wss.send(Message::Text(r#"{"cmd":"SUBSCRIBE"}"#.into()))
            .await
            .unwrap();
        let auto = wss.next().await.unwrap().unwrap();
        assert_eq!(auto.into_text().unwrap().as_str(), r#"{"event":"SUBSCRIBED"}"#);

        mock_ch.push_command(WsServerCommand::Text(r#"{"price":104.5}"#.into()));
        let pushed = wss.next().await.unwrap().unwrap();
        assert_eq!(pushed.into_text().unwrap().as_str(), r#"{"price":104.5}"#);

        assert_eq!(mock_ch.active_connections(), 1);
        assert_eq!(mock_ch.received_texts(), vec![r#"{"cmd":"SUBSCRIBE"}"#]);
        wss.close(None).await.unwrap();

        // 2. Test Hybrid `ws://` Passthrough Relay to a real upstream WebSocket server!
        let upstream_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let upstream_addr = upstream_listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (sock, _) = upstream_listener.accept().await.unwrap();
            let mut up_ws = accept_async(sock).await.unwrap();
            if let Some(Ok(Message::Text(t))) = up_ws.next().await {
                let _ = up_ws
                    .send(Message::Text(format!("UPSTREAM_ECHO:{t}").into()))
                    .await;
            }
        });

        let relay_tcp = TcpStream::connect(proxy.listen_addr()).await.unwrap();
        let (mut relayed_ws, _) = client_async(
            format!("ws://{upstream_addr}/live-echo"),
            relay_tcp,
        )
        .await
        .unwrap();
        relayed_ws.send(Message::Text("hello-mitm".into())).await.unwrap();
        let echoed = relayed_ws.next().await.unwrap().unwrap();
        assert_eq!(echoed.into_text().unwrap().as_str(), "UPSTREAM_ECHO:hello-mitm");

        // Frames from both mocked `wss://` and relayed `ws://` are recorded on `ws_hub`!
        assert!(store.ws_hub().captured_frames().len() >= 5);
        proxy.shutdown().await;
    }

    #[tokio::test]
    async fn passthrough_hosts_raw_tls_splice_and_hybrid_https_upstream_forwarding_work() {
        use tokio::net::TcpListener;
        use tokio_rustls::TlsAcceptor;

        // Distinct "cert-pinned" upstream CA that is NOT Oxium's MITM CA
        let pinned_ca = MitmCa::generate().unwrap();
        let oxium_ca = MitmCa::generate().unwrap();

        let pinned_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let pinned_addr = pinned_listener.local_addr().unwrap();
        let pinned_server_cfg = pinned_ca
            .server_config_for_host(&pinned_addr.ip().to_string())
            .unwrap();
        tokio::spawn(async move {
            let acceptor = TlsAcceptor::from(pinned_server_cfg);
            while let Ok((sock, _)) = pinned_listener.accept().await {
                let acc = acceptor.clone();
                tokio::spawn(async move {
                    if let Ok(mut tls) = acc.accept(sock).await {
                        let mut req_buf = [0u8; 512];
                        let _ = tls.read(&mut req_buf).await;
                        let _ = tls
                            .write_all(
                                b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 17\r\n\r\n{\"pinned\":\"true\"}",
                            )
                            .await;
                        let _ = tls.shutdown().await;
                    }
                });
            }
        });

        let store = WireMockStore::new(NetworkMode::Hybrid);
        assert!(!store.is_passthrough_host("api.shop.internal:443"));
        store.set_passthrough_hosts(vec![
            "*.googleapis.com".into(),
            pinned_addr.to_string(),
        ]);
        assert!(store.is_passthrough_host("firebaseinstallations.googleapis.com:443"));
        assert!(store.is_passthrough_host(&pinned_addr.to_string()));

        let proxy = MitmProxyServer::start(
            "127.0.0.1:0".parse().unwrap(),
            Arc::clone(&oxium_ca),
            store.clone(),
            Instant::now(),
        )
        .await
        .unwrap();

        // 1. Cert-pinned client trusts ONLY `pinned_ca` (NOT `oxium_ca`) -> succeeds via raw TCP passthrough!
        let mut tcp = TcpStream::connect(proxy.listen_addr()).await.unwrap();
        let connect_req = format!(
            "CONNECT {pinned_addr} HTTP/1.1\r\nHost: {pinned_addr}\r\n\r\n"
        );
        tcp.write_all(connect_req.as_bytes()).await.unwrap();
        let mut reply = [0u8; 128];
        let n = tcp.read(&mut reply).await.unwrap();
        assert!(std::str::from_utf8(&reply[..n]).unwrap().starts_with("HTTP/1.1 200"));

        let mut pinned_roots = RootCertStore::empty();
        pinned_roots.add(pinned_ca.ca_cert_der()).unwrap();
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let pinned_client_cfg = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(pinned_roots)
            .with_no_client_auth();
        let ip_sni = ServerName::try_from(pinned_addr.ip().to_string()).unwrap();
        let mut pinned_tls = TlsConnector::from(Arc::new(pinned_client_cfg))
            .connect(ip_sni, tcp)
            .await
            .unwrap();
        pinned_tls
            .write_all(b"GET /pin-check HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
        let mut raw_out = Vec::new();
        pinned_tls.read_to_end(&mut raw_out).await.unwrap();
        assert!(String::from_utf8_lossy(&raw_out).contains(r#"{"pinned":"true"}"#));

        // 2. Hybrid HTTPS MITM + upstream TLS forwarding (remove passthrough, trust upstream CA in store)
        store.set_passthrough_hosts(Vec::new());
        store.add_upstream_root_der(pinned_ca.ca_cert_der().as_ref().to_vec());

        let mut mitm_tcp = TcpStream::connect(proxy.listen_addr()).await.unwrap();
        mitm_tcp.write_all(connect_req.as_bytes()).await.unwrap();
        let n2 = mitm_tcp.read(&mut reply).await.unwrap();
        assert!(std::str::from_utf8(&reply[..n2]).unwrap().starts_with("HTTP/1.1 200"));

        let mut oxium_roots = RootCertStore::empty();
        oxium_roots.add(oxium_ca.ca_cert_der()).unwrap();
        #[allow(deprecated)]
        let provider2 = Arc::new(rustls::crypto::ring::default_provider());
        let oxium_client_cfg = ClientConfig::builder_with_provider(provider2)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(oxium_roots)
            .with_no_client_auth();
        let sni2 = ServerName::try_from(pinned_addr.ip().to_string()).unwrap();
        let mitm_tls = TlsConnector::from(Arc::new(oxium_client_cfg))
            .connect(sni2, mitm_tcp)
            .await
            .unwrap();
        let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(mitm_tls))
            .await
            .unwrap();
        tokio::spawn(async move {
            let _ = conn.await;
        });
        let req = Request::builder()
            .method("GET")
            .uri("/hybrid-https")
            .header("host", pinned_addr.to_string())
            .body(Full::new(Bytes::new()))
            .unwrap();
        let resp = sender.send_request(req).await.unwrap();
        assert_eq!(resp.status().as_u16(), 200);
        let body = resp.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(&body[..], br#"{"pinned":"true"}"#);

        proxy.shutdown().await;
    }

    #[tokio::test]
    async fn netmock_passthrough_hybrid_and_hermetic_modes_matrix() {
        use http_body_util::Full;
        use hyper::server::conn::http1;
        use hyper::service::service_fn;
        use hyper::{Request, Response, StatusCode};
        use hyper_util::rt::TokioIo;
        use tokio::net::TcpListener;

        // Live local upstream server representing a real backend API
        let upstream_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let upstream_addr = upstream_listener.local_addr().unwrap();
        let upstream = tokio::spawn(async move {
            loop {
                let (stream, _) = upstream_listener.accept().await.unwrap();
                tokio::spawn(async move {
                    let svc = service_fn(|req: Request<hyper::body::Incoming>| async move {
                        let body = format!(r#"{{"live":true,"path":"{}"}}"#, req.uri().path());
                        Ok::<_, std::convert::Infallible>(
                            Response::builder()
                                .status(StatusCode::OK)
                                .header("content-type", "application/json")
                                .body(Full::new(Bytes::from(body)))
                                .unwrap(),
                        )
                    });
                    let _ = http1::Builder::new()
                        .serve_connection(TokioIo::new(stream), svc)
                        .await;
                });
            }
        });

        let ca = Arc::new(MitmCa::generate().unwrap());
        let store = WireMockStore::new(NetworkMode::Passthrough);
        let proxy = MitmProxyServer::start(
            "127.0.0.1:0".parse().unwrap(),
            Arc::clone(&ca),
            store.clone(),
            Instant::now(),
        )
        .await
        .unwrap();

        async fn proxy_http(
            proxy_addr: std::net::SocketAddr,
            method: &str,
            uri: &str,
            host: &str,
        ) -> (u16, String) {
            let tcp = TcpStream::connect(proxy_addr).await.unwrap();
            let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tcp))
                .await
                .unwrap();
            tokio::spawn(async move {
                let _ = conn.await;
            });
            let req = Request::builder()
                .method(method)
                .uri(uri)
                .header("host", host)
                .body(Full::new(Bytes::new()))
                .unwrap();
            let resp = sender.send_request(req).await.unwrap();
            let status = resp.status().as_u16();
            let body = resp.into_body().collect().await.unwrap().to_bytes();
            (status, String::from_utf8_lossy(&body).into_owned())
        }

        let host = upstream_addr.to_string();

        // 1. Passthrough mode (non-netmocked): forwards live traffic untouched
        let (st, body) = proxy_http(
            proxy.listen_addr(),
            "GET",
            &format!("http://{host}/v1/live-only"),
            &host,
        )
        .await;
        assert_eq!(st, 200);
        assert!(body.contains(r#""live":true"#));

        // 2. Hybrid mode: mocked route returns stub, unmocked route hits live upstream
        store.set_mode(NetworkMode::Hybrid);
        let stub_id = store
            .register_dynamic_stub(WireMockMapping {
                id: None,
                name: Some("profile-stub".into()),
                priority: 1,
                request: WireMockRequestPattern {
                    method: Some("GET".into()),
                    url: Some("/v1/profile".into()),
                    ..Default::default()
                },
                response: WireMockResponseDef {
                    status: 200,
                    json_body: Some(serde_json::json!({"mocked": true})),
                    ..Default::default()
                },
                response_sequence: Vec::new(),
            })
            .unwrap();

        let (st_mock, body_mock) = proxy_http(
            proxy.listen_addr(),
            "GET",
            &format!("http://{host}/v1/profile"),
            &host,
        )
        .await;
        assert_eq!(st_mock, 200);
        assert!(body_mock.contains(r#""mocked":true"#));
        assert_eq!(store.stub_call_count(&stub_id), 1);

        let (st_live, body_live) = proxy_http(
            proxy.listen_addr(),
            "GET",
            &format!("http://{host}/v1/unmocked-live"),
            &host,
        )
        .await;
        assert_eq!(st_live, 200);
        assert!(body_live.contains(r#""live":true"#));

        // 3. Hermetic mode (strict netmocked): mocked route succeeds, unmocked route blocked with 599
        store.set_mode(NetworkMode::Hermetic);
        let (st_hermetic_mock, _) = proxy_http(
            proxy.listen_addr(),
            "GET",
            &format!("http://{host}/v1/profile"),
            &host,
        )
        .await;
        assert_eq!(st_hermetic_mock, 200);
        assert_eq!(store.stub_call_count(&stub_id), 2);

        let (st_leak, body_leak) = proxy_http(
            proxy.listen_addr(),
            "GET",
            &format!("http://{host}/v1/unmocked-leak"),
            &host,
        )
        .await;
        assert_eq!(st_leak, 599);
        assert!(body_leak.contains("oxium_hermetic_unmocked_request"));
        assert!(body_leak.contains("/v1/unmocked-leak"));

        proxy.shutdown().await;
        upstream.abort();
    }

    #[test]
    fn later_dynamic_stub_overrides_earlier_stub_of_same_priority() {
        let store = WireMockStore::new(NetworkMode::Hermetic);
        store
            .register_dynamic_stub(WireMockMapping {
                id: Some("login-401".into()),
                name: None,
                priority: 1,
                request: WireMockRequestPattern {
                    method: Some("POST".into()),
                    url_path: Some("/v1/auth/login".into()),
                    ..Default::default()
                },
                response: WireMockResponseDef {
                    status: 401,
                    json_body: Some(json!({"error": "unauthorized"})),
                    ..Default::default()
                },
                response_sequence: Vec::new(),
            })
            .unwrap();

        store
            .register_dynamic_stub(WireMockMapping {
                id: Some("login-200".into()),
                name: None,
                priority: 1,
                request: WireMockRequestPattern {
                    method: Some("POST".into()),
                    url_path: Some("/v1/auth/login".into()),
                    ..Default::default()
                },
                response: WireMockResponseDef {
                    status: 200,
                    json_body: Some(json!({"user": "OverrideQA"})),
                    ..Default::default()
                },
                response_sequence: Vec::new(),
            })
            .unwrap();

        let headers = HashMap::new();
        let view = IncomingRequestView {
            method: "POST",
            host: "api.example.com",
            path_and_query: "/v1/auth/login",
            headers: &headers,
            body: b"{}",
        };
        let resolved = store.match_request(&view).expect("stub must match");
        assert_eq!(resolved.status, 200);
        assert_eq!(resolved.stub_id, "login-200");
    }

    #[test]
    fn idle_ignore_urls_wildcard_and_dynamic_reset() {
        let store = WireMockStore::new(NetworkMode::Hermetic);
        store.set_idle_ignore_urls(vec!["/v1/poll".into(), "*/events/*".into()]);
        assert!(store.is_idle_ignored("api.example.com", "/v1/poll?cursor=12"));
        assert!(store.is_idle_ignored("api.example.com", "/api/events/stream"));
        assert!(!store.is_idle_ignored("api.example.com", "/v1/checkout"));

        store.add_idle_ignore_url("analytics.example.com");
        assert!(store.is_idle_ignored("analytics.example.com", "/track"));
        assert_eq!(store.idle_ignore_urls().len(), 3);

        // Dynamic ignores clear on reset_test_scope; config ignores persist
        store.reset_test_scope();
        assert!(!store.is_idle_ignored("analytics.example.com", "/track"));
        assert!(store.is_idle_ignored("api.example.com", "/v1/poll"));
        assert_eq!(store.idle_ignore_urls().len(), 2);
    }

    #[test]
    fn in_flight_tracking_scoped_by_stub_and_endpoint() {
        let store = WireMockStore::new(NetworkMode::Hermetic);
        let id1 = store.begin_in_flight("GET", "http://api.test/v1/poll?a=1", "/v1/poll");
        let id2 = store.begin_in_flight("POST", "http://api.test/v1/order", "/v1/order");
        store.set_in_flight_stub(id2, "order-stub".into());

        assert_eq!(store.in_flight_count(), 2);
        assert_eq!(store.in_flight_count_for_stub("order-stub"), 1);
        assert_eq!(store.in_flight_count_for_stub("other-stub"), 0);
        assert_eq!(store.in_flight_count_for_endpoint("POST", "/v1/order"), 1);
        assert_eq!(store.in_flight_count_for_endpoint("GET", "/v1/order"), 0);
        assert_eq!(store.in_flight_urls().len(), 2);

        store.end_in_flight(id2);
        // Double end is a safe no-op
        store.end_in_flight(id2);
        assert_eq!(store.in_flight_count(), 1);
        assert_eq!(store.in_flight_count_for_stub("order-stub"), 0);
        assert_eq!(store.in_flight_count_for_endpoint("GET", "/v1/poll"), 1);

        store.end_in_flight(id1);
        assert_eq!(store.in_flight_count(), 0);
        assert!(store.in_flight_urls().is_empty());
    }

    #[tokio::test]
    async fn sse_and_ignored_urls_never_pin_in_flight_counter() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpStream;

        let store = WireMockStore::new(NetworkMode::Hermetic);
        store.add_idle_ignore_url("/v1/long-poll");
        store
            .register_dynamic_stub(WireMockMapping {
                id: Some("slow-poll".into()),
                name: None,
                priority: 1,
                request: WireMockRequestPattern {
                    method: Some("GET".into()),
                    url_path: Some("/v1/long-poll".into()),
                    ..Default::default()
                },
                response: WireMockResponseDef {
                    status: 200,
                    fixed_delay_milliseconds: 80,
                    json_body: Some(json!({"events": []})),
                    ..Default::default()
                },
                response_sequence: Vec::new(),
            })
            .unwrap();
        store
            .register_dynamic_stub(WireMockMapping {
                id: Some("sse-stream".into()),
                name: None,
                priority: 1,
                request: WireMockRequestPattern {
                    method: Some("GET".into()),
                    url_path: Some("/v1/sse".into()),
                    ..Default::default()
                },
                response: WireMockResponseDef {
                    status: 200,
                    fixed_delay_milliseconds: 80,
                    json_body: Some(json!({"ok": true})),
                    ..Default::default()
                },
                response_sequence: Vec::new(),
            })
            .unwrap();

        let ca = MitmCa::generate().unwrap();
        let proxy =
            MitmProxyServer::start("127.0.0.1:0".parse().unwrap(), ca, store.clone(), Instant::now())
                .await
                .unwrap();

        let addr = proxy.listen_addr();
        let poll_task = tokio::spawn(async move {
            let mut s = TcpStream::connect(addr).await.unwrap();
            s.write_all(
                b"GET http://api.test/v1/long-poll HTTP/1.1\r\nHost: api.test\r\nConnection: close\r\n\r\n",
            )
            .await
            .unwrap();
            let mut buf = Vec::new();
            let _ = s.read_to_end(&mut buf).await;
        });
        let sse_task = tokio::spawn(async move {
            let mut s = TcpStream::connect(addr).await.unwrap();
            s.write_all(
                b"GET http://api.test/v1/sse HTTP/1.1\r\nHost: api.test\r\nAccept: text/event-stream\r\nConnection: close\r\n\r\n",
            )
            .await
            .unwrap();
            let mut buf = Vec::new();
            let _ = s.read_to_end(&mut buf).await;
        });

        // Give requests time to enter the proxy handler (while sleeping inside fixed_delay_ms = 80)
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        assert_eq!(store.in_flight_count(), 0);

        poll_task.await.unwrap();
        sse_task.await.unwrap();
        proxy.shutdown().await;
    }

    #[test]
    fn idle_ignore_urls_wildcard_edge_cases_and_dedup() {
        let store = WireMockStore::new(NetworkMode::Hermetic);
        // Empty/whitespace patterns are ignored
        store.add_idle_ignore_url("   ");
        assert!(store.idle_ignore_urls().is_empty());

        store.add_idle_ignore_url("/V1/Poll");
        store.add_idle_ignore_url("/v1/poll"); // case-insensitive dedup
        store.add_idle_ignore_url("api.*.example.com/*/stream*");
        assert_eq!(store.idle_ignore_urls().len(), 2);

        assert!(store.is_idle_ignored("api.test", "/v1/poll?cursor=99"));
        assert!(store.is_idle_ignored("api.prod.example.com", "/v2/stream"));
        assert!(store.is_idle_ignored("API.STAGE.EXAMPLE.COM", "/v3/stream?tail=1"));
        assert!(!store.is_idle_ignored("api.prod.example.com", "/v2/orders"));

        store.set_idle_ignore_urls(vec!["*".into()]);
        assert!(store.is_idle_ignored("anything.test", "/any/path"));
    }

    #[test]
    fn build_upstream_root_store_loads_system_cas_when_present() {
        let has_bundle = [
            "/etc/ssl/certs/ca-certificates.crt",
            "/etc/pki/tls/certs/ca-bundle.crt",
            "/etc/ssl/cert.pem",
        ]
        .iter()
        .any(|p| std::path::Path::new(p).exists());
        let roots = crate::proxy::build_upstream_root_store(&[]);
        if has_bundle {
            assert!(
                !roots.is_empty(),
                "expected system CA bundle to populate upstream RootCertStore for WSS relays"
            );
        }
    }

    #[tokio::test]
    async fn non_ignored_slow_request_tracks_in_flight_while_upgrade_skips() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpStream;

        let store = WireMockStore::new(NetworkMode::Hermetic);
        store
            .register_dynamic_stub(WireMockMapping {
                id: Some("slow-order".into()),
                name: None,
                priority: 1,
                request: WireMockRequestPattern {
                    method: Some("GET".into()),
                    url_path: Some("/v1/slow-order".into()),
                    ..Default::default()
                },
                response: WireMockResponseDef {
                    status: 200,
                    fixed_delay_milliseconds: 120,
                    json_body: Some(json!({"ok": true})),
                    ..Default::default()
                },
                response_sequence: Vec::new(),
            })
            .unwrap();
        store
            .register_dynamic_stub(WireMockMapping {
                id: Some("upgrade-stub".into()),
                name: None,
                priority: 1,
                request: WireMockRequestPattern {
                    method: Some("GET".into()),
                    url_path: Some("/v1/upgrade".into()),
                    ..Default::default()
                },
                response: WireMockResponseDef {
                    status: 200,
                    fixed_delay_milliseconds: 120,
                    json_body: Some(json!({"upgraded": true})),
                    ..Default::default()
                },
                response_sequence: Vec::new(),
            })
            .unwrap();

        let ca = MitmCa::generate().unwrap();
        let proxy =
            MitmProxyServer::start("127.0.0.1:0".parse().unwrap(), ca, store.clone(), Instant::now())
                .await
                .unwrap();
        let addr = proxy.listen_addr();

        let slow_task = tokio::spawn(async move {
            let mut s = TcpStream::connect(addr).await.unwrap();
            s.write_all(
                b"GET http://api.test/v1/slow-order HTTP/1.1\r\nHost: api.test\r\nConnection: close\r\n\r\n",
            )
            .await
            .unwrap();
            let mut buf = Vec::new();
            let _ = s.read_to_end(&mut buf).await;
        });
        let upg_task = tokio::spawn(async move {
            let mut s = TcpStream::connect(addr).await.unwrap();
            s.write_all(
                b"GET http://api.test/v1/upgrade HTTP/1.1\r\nHost: api.test\r\nUpgrade: h2c\r\nConnection: Upgrade, close\r\n\r\n",
            )
            .await
            .unwrap();
            let mut buf = [0u8; 1024];
            let _ = s.read(&mut buf).await;
        });

        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        // Only the regular non-ignored request counts as in-flight; the RFC 9110 Upgrade does not.
        assert_eq!(store.in_flight_count(), 1);
        assert_eq!(store.in_flight_count_for_stub("slow-order"), 1);
        assert_eq!(store.in_flight_count_for_stub("upgrade-stub"), 0);
        assert_eq!(
            store.in_flight_urls(),
            vec!["GET http://api.test/v1/slow-order".to_owned()]
        );

        slow_task.await.unwrap();
        upg_task.await.unwrap();
        assert_eq!(store.in_flight_count(), 0);
        proxy.shutdown().await;
    }

    #[tokio::test]
    async fn sse_response_content_type_releases_in_flight_without_accept_header() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::{TcpListener, TcpStream};

        let upstream = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let up_addr = upstream.local_addr().unwrap();
        let up_task = tokio::spawn(async move {
            let (mut sock, _) = upstream.accept().await.unwrap();
            let mut req_buf = [0u8; 1024];
            let _ = sock.read(&mut req_buf).await;
            let body = "data: hello\n\n";
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            sock.write_all(resp.as_bytes()).await.unwrap();
        });

        let store = WireMockStore::new(NetworkMode::Hybrid);
        let ca = MitmCa::generate().unwrap();
        let proxy =
            MitmProxyServer::start("127.0.0.1:0".parse().unwrap(), ca, store.clone(), Instant::now())
                .await
                .unwrap();

        let mut client = TcpStream::connect(proxy.listen_addr()).await.unwrap();
        let req = format!(
            "GET http://{up_addr}/events HTTP/1.1\r\nHost: {up_addr}\r\nConnection: close\r\n\r\n"
        );
        client.write_all(req.as_bytes()).await.unwrap();
        let mut resp = Vec::new();
        let _ = client.read_to_end(&mut resp).await;
        let resp_str = String::from_utf8_lossy(&resp);
        assert!(resp_str.contains("200 OK"));
        assert!(resp_str.contains("text/event-stream"));
        assert_eq!(store.in_flight_count(), 0);
        assert!(store.in_flight_urls().is_empty());

        up_task.await.unwrap();
        proxy.shutdown().await;
    }

    #[test]
    fn ipv6_host_and_port_parsing_and_ca_leaf_minting() {
        assert_eq!(split_host_and_port("example.com"), ("example.com", None));
        assert_eq!(split_host_and_port("example.com:8443"), ("example.com", Some("8443")));
        assert_eq!(split_host_and_port("127.0.0.1:8080"), ("127.0.0.1", Some("8080")));
        assert_eq!(split_host_and_port("[::1]:8443"), ("::1", Some("8443")));
        assert_eq!(split_host_and_port("[::1]"), ("::1", None));
        assert_eq!(split_host_and_port("::1"), ("::1", None));

        assert_eq!(format_connect_addr("example.com", 443), "example.com:443");
        assert_eq!(format_connect_addr("example.com:8443", 443), "example.com:8443");
        assert_eq!(format_connect_addr("[::1]:8443", 443), "[::1]:8443");
        assert_eq!(format_connect_addr("[::1]", 443), "[::1]:443");
        assert_eq!(format_connect_addr("::1", 80), "[::1]:80");

        let ca = MitmCa::generate().unwrap();
        assert!(ca.server_config_for_host("[::1]:8443").is_ok());
        assert!(ca.server_config_for_host("::1").is_ok());
        assert!(ca.server_config_for_host("127.0.0.1:443").is_ok());
    }

    #[tokio::test]
    async fn https_graphql_and_jsonpath_stubs_coexist_with_hermetic_and_wss() {
        let ca = MitmCa::generate().unwrap();
        let store = WireMockStore::new(NetworkMode::Hermetic);

        let get_user_stub = store
            .register_dynamic_stub(WireMockMapping {
                id: Some("gql-get-user".into()),
                name: Some("GraphQL GetUser".into()),
                priority: 1,
                request: WireMockRequestPattern {
                    method: Some("POST".into()),
                    url_path: Some("/graphql".into()),
                    graphql: Some(GraphQlMatcher {
                        operation_type: Some(GraphQlOperationType::Query),
                        operation_name: Some("GetUser".into()),
                        variables: HashMap::from([("id".into(), json!("42"))]),
                        root_field: Some("user".into()),
                        query_contains: None,
                    }),
                    ..Default::default()
                },
                response: WireMockResponseDef {
                    status: 200,
                    json_body: Some(json!({ "data": { "user": { "id": "42", "name": "Ada" } } })),
                    ..Default::default()
                },
                response_sequence: Vec::new(),
            })
            .unwrap();

        let jsonpath_stub = store
            .register_dynamic_stub(WireMockMapping {
                id: Some("gql-update-name".into()),
                name: Some("GraphQL UpdateName via matchesJsonPath".into()),
                priority: 2,
                request: WireMockRequestPattern {
                    method: Some("POST".into()),
                    url_path: Some("/graphql".into()),
                    body_patterns: vec![ValueMatcher {
                        matches_json_path: Some("$.operationName == 'UpdateName'".into()),
                        ..Default::default()
                    }],
                    ..Default::default()
                },
                response: WireMockResponseDef {
                    status: 200,
                    json_body: Some(json!({ "data": { "updateName": { "ok": true } } })),
                    ..Default::default()
                },
                response_sequence: Vec::new(),
            })
            .unwrap();

        let server = MitmProxyServer::start(
            "127.0.0.1:0".parse::<SocketAddr>().unwrap(),
            Arc::clone(&ca),
            store.clone(),
            Instant::now(),
        )
        .await
        .unwrap();

        let mut tcp = TcpStream::connect(server.listen_addr()).await.unwrap();
        tcp.write_all(
            b"CONNECT gql.example.internal:443 HTTP/1.1\r\nHost: gql.example.internal:443\r\n\r\n",
        )
        .await
        .unwrap();
        let mut buf = [0u8; 128];
        let n = tcp.read(&mut buf).await.unwrap();
        assert!(std::str::from_utf8(&buf[..n]).unwrap().starts_with("HTTP/1.1 200"));

        let mut root_store = RootCertStore::empty();
        root_store.add(ca.ca_cert_der()).unwrap();
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let client_cfg = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(root_store)
            .with_no_client_auth();
        let tls = TlsConnector::from(Arc::new(client_cfg))
            .connect(ServerName::try_from("gql.example.internal").unwrap(), tcp)
            .await
            .unwrap();
        let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tls))
            .await
            .unwrap();
        tokio::spawn(async move {
            let _ = conn.await;
        });

        // 1. Matches GraphQlMatcher (ignores comment & resolves alias `profile: user` -> `user`)
        let r1 = sender
            .send_request(
                Request::builder()
                    .method("POST")
                    .uri("/graphql")
                    .header("host", "gql.example.internal")
                    .header("content-type", "application/json")
                    .body(Full::new(Bytes::from(
                        serde_json::to_vec(&json!({
                            "query": "# comment\nquery GetUser($id: ID!) { profile: user(id: $id) { id name } }",
                            "operationName": "GetUser",
                            "variables": { "id": "42" }
                        }))
                        .unwrap(),
                    )))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r1.status().as_u16(), 200);
        let b1: serde_json::Value =
            serde_json::from_slice(&r1.into_body().collect().await.unwrap().to_bytes()).unwrap();
        assert_eq!(b1["data"]["user"]["name"], "Ada");
        assert_eq!(store.stub_call_count(&get_user_stub), 1);

        // 2. Matches matchesJsonPath stub
        let r2 = sender
            .send_request(
                Request::builder()
                    .method("POST")
                    .uri("/graphql")
                    .header("host", "gql.example.internal")
                    .header("content-type", "application/json")
                    .body(Full::new(Bytes::from(
                        serde_json::to_vec(&json!({
                            "query": "mutation UpdateName { updateName { ok } }",
                            "operationName": "UpdateName"
                        }))
                        .unwrap(),
                    )))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r2.status().as_u16(), 200);
        assert_eq!(store.stub_call_count(&jsonpath_stub), 1);

        // 3. Unmatched GraphQL operation in Hermetic mode -> blocked with 599
        let r3 = sender
            .send_request(
                Request::builder()
                    .method("POST")
                    .uri("/graphql")
                    .header("host", "gql.example.internal")
                    .header("content-type", "application/json")
                    .body(Full::new(Bytes::from(
                        serde_json::to_vec(&json!({
                            "query": "query Unmocked { secret }"
                        }))
                        .unwrap(),
                    )))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r3.status().as_u16(), 599);

        assert_eq!(store.in_flight_count(), 0);
        server.shutdown().await;
    }
}

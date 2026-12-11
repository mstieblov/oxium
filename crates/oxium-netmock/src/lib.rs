pub mod ca;
pub mod proxy;
pub mod websocket;
pub mod wiremock;

pub use ca::{CaError, MitmCa};
pub use proxy::MitmProxyServer;
pub use websocket::{
    CapturedWsFrame, WsDirection, WsHub, WsMockChannel, WsServerCommand, compute_ws_accept_key,
};
pub use wiremock::{
    CapturedExchange, IncomingRequestView, NetworkMode, ResolvedMockResponse, ValueMatcher,
    WireMockError, WireMockMapping, WireMockRequestPattern, WireMockResponseDef, WireMockStore,
};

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
}

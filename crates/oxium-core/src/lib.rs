pub mod config;
pub mod connection;
pub mod pool;
pub mod session;
pub mod virtual_device;

pub use config::{ConfigError, OxiumConfig};
pub use connection::{AgentConnection, TransportError};
pub use oxium_protocol::QuiescenceMode;
pub use pool::{DeviceLease, DevicePool, PoolError};
pub use session::{OxiumError, OxiumSession, TargetDevice};
pub use virtual_device::VirtualDeviceController;

#[cfg(test)]
mod tests {
    use oxium_netmock::{
        NetworkMode, WireMockMapping, WireMockRequestPattern, WireMockResponseDef,
    };
    use oxium_protocol::{AtomicAction, Selector};
    use oxium_recorder::CausalRecorder;
    use serde_json::json;

    use super::*;

    #[tokio::test]
    async fn full_session_quiescence_wiremock_and_causal_recorder_e2e() {
        let mut cfg = OxiumConfig::default();
        cfg.network.mode = NetworkMode::Hermetic;

        let session = OxiumSession::connect(cfg, TargetDevice::VirtualLoopback)
            .await
            .unwrap();
        assert_eq!(session.handshake().screen_width, 1080);

        // Register Login & Stateful Payment (503 -> 200) WireMock stubs
        let login_stub = session
            .store()
            .register_dynamic_stub(WireMockMapping {
                id: Some("auth-login".into()),
                name: None,
                priority: 1,
                request: WireMockRequestPattern {
                    method: Some("POST".into()),
                    url_path: Some("/v1/auth/login".into()),
                    ..Default::default()
                },
                response: WireMockResponseDef {
                    status: 200,
                    json_body: Some(json!({"user": "Elena", "balance": "$9,420.00"})),
                    ..Default::default()
                },
                response_sequence: Vec::new(),
            })
            .unwrap();

        let pay_stub = session
            .store()
            .register_dynamic_stub(WireMockMapping {
                id: Some("pay-retry".into()),
                name: None,
                priority: 1,
                request: WireMockRequestPattern {
                    method: Some("POST".into()),
                    url_path: Some("/v2/payments".into()),
                    ..Default::default()
                },
                response: WireMockResponseDef::default(),
                response_sequence: vec![
                    WireMockResponseDef {
                        status: 503,
                        ..Default::default()
                    },
                    WireMockResponseDef {
                        status: 200,
                        json_body: Some(json!({"message": "Payment confirmed"})),
                        ..Default::default()
                    },
                ],
            })
            .unwrap();

        // Start Causal Recorder while a human/tester taps through Login -> Payment
        session.start_recording().await.unwrap();

        // Wait for initial 2-frame Login layout animation to settle via atomic TypeText
        let typed = session
            .act(
                Selector::test_id("email_input"),
                AtomicAction::TypeText {
                    text: "elena@corp.com".into(),
                    clear_first: true,
                    ime_action: None,
                },
                None,
            )
            .await
            .unwrap();
        assert!(typed.settled_frames >= 3);

        // Human taps Sign In at screen coordinates (540, 880) -> hits `login_submit_btn`
        let vctrl = session.virtual_controller().unwrap();
        vctrl
            .simulate_human_gesture(540, 880, AtomicAction::Tap)
            .await;

        // Human taps Pay Now on Dashboard at (540, 780) -> hits `pay_now_btn` -> triggers 503 then 200!
        vctrl
            .simulate_human_gesture(540, 780, AtomicAction::Tap)
            .await;

        // Verify UI settled on "Payment confirmed"
        let confirm = session
            .act(
                Selector::text("Payment confirmed"),
                AtomicAction::AssertVisible,
                None,
            )
            .await
            .unwrap();
        assert!(confirm.ok);
        assert_eq!(session.store().stub_call_count(&login_stub), 1);
        assert_eq!(session.store().stub_call_count(&pay_stub), 2);

        // Stop recording and verify CausalRecorder merges UI taps + MITM traffic!
        let touches = session.stop_recording().await.unwrap();
        let exchanges = session.store().captured_exchanges();
        assert_eq!(touches.len(), 2);
        assert_eq!(exchanges.len(), 3);

        let recorder = CausalRecorder::default();
        let generated = recorder.correlate_and_generate("checkout_happy_path", touches, exchanges);
        assert!(generated.pytest_spec_code.contains("def test_checkout_happy_path(app, net):"));
        assert!(generated.pytest_spec_code.contains("app.id(\"login_submit_btn\").tap()"));
        assert!(generated.pytest_spec_code.contains("app.id(\"pay_now_btn\").tap()"));
        assert!(
            generated
                .pytest_spec_code
                .contains("expect(net).to_have_called(\"POST\", \"/v1/auth/login\")")
        );
        assert!(
            generated
                .typescript_spec_code
                .contains("await expect(net).toHaveCalled(\"POST\", \"/v1/auth/login\");")
        );
        assert_eq!(generated.wiremock_mappings.len(), 2);
        assert_eq!(generated.wiremock_mappings[1].1.response_sequence.len(), 2);
    }

    #[tokio::test]
    async fn config_validation_and_action_timeout_diagnostics_unit_tests() {
        let bad_toml: Result<OxiumConfig, _> = toml::from_str("[project\nbroken =");
        assert!(bad_toml.is_err());

        let parsed: OxiumConfig = toml::from_str(
            r#"
            [project]
            name = "banking-ci"
            default_timeout_ms = 120
            quiescence_frames = 3
            [reporting]
            screenshots = "never"
            "#,
        )
        .unwrap();
        assert_eq!(parsed.project.name, "banking-ci");
        assert_eq!(parsed.project.default_timeout_ms, 120);

        let session = OxiumSession::connect(parsed, TargetDevice::VirtualLoopback)
            .await
            .unwrap();

        // AssertNotVisible succeeds immediately for nonexistent modal
        let not_vis = session
            .act(
                Selector::test_id("nonexistent_modal"),
                AtomicAction::AssertNotVisible,
                Some(80),
            )
            .await
            .unwrap();
        assert!(not_vis.ok);

        // Missing element timeout returns structured `OxiumError::ActionFailed` listing visible test_ids!
        let err = session
            .act(
                Selector::test_id("missing_checkout_button"),
                AtomicAction::Tap,
                Some(60),
            )
            .await
            .unwrap_err();
        match err {
            OxiumError::ActionFailed { reason, .. } => {
                assert!(reason.contains("login_submit_btn"));
            }
            other => panic!("expected ActionFailed, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn device_pool_parallel_leasing_lazy_scroll_deep_links_and_back_nav_work() {
        use oxium_protocol::{ExpectCondition, PlatformKind};

        // 1. Verify DevicePool leases distinct emulators without collision and reclaims on drop
        let tmp_lease_dir =
            std::env::temp_dir().join(format!("oxium-leases-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp_lease_dir);
        let pool = DevicePool::new(&tmp_lease_dir);
        let candidates = vec!["emulator-5554".to_owned(), "emulator-5556".to_owned()];

        let l1 = pool
            .acquire_any(PlatformKind::Android, &candidates, Some("gw0"), 200)
            .await
            .unwrap();
        let l2 = pool
            .acquire_any(PlatformKind::Android, &candidates, Some("gw1"), 200)
            .await
            .unwrap();
        assert_ne!(l1.device_id(), l2.device_id());
        assert_ne!(l1.android_abstract_socket(), l2.android_abstract_socket());

        // 3rd worker times out cleanly while both devices are leased
        let exhausted = pool
            .acquire_any(PlatformKind::Android, &candidates, Some("gw2"), 60)
            .await;
        assert!(matches!(exhausted, Err(PoolError::Exhausted { .. })));

        // Dropping `l1` immediately frees its slot for `gw2`!
        let freed_id = l1.device_id().to_owned();
        drop(l1);
        let l3 = pool
            .acquire_any(PlatformKind::Android, &candidates, Some("gw2"), 200)
            .await
            .unwrap();
        assert_eq!(l3.device_id(), freed_id);
        drop(l2);
        drop(l3);
        let _ = std::fs::remove_dir_all(&tmp_lease_dir);

        // 2. Verify Expo / custom deep link (`exp://.../--/dashboard`), lazy `ScrollUntilVisible`, and `press_back`
        let session = OxiumSession::connect(OxiumConfig::default(), TargetDevice::VirtualLoopback)
            .await
            .unwrap();
        session
            .open_deep_link("exp://127.0.0.1:8081/--/dashboard?user=ExpoQA")
            .await
            .unwrap();

        let greeting = session
            .act(
                Selector::test_id("dashboard_greeting"),
                AtomicAction::Expect {
                    condition: ExpectCondition::ToHaveText {
                        expected: "Hello, ExpoQA".into(),
                    },
                },
                None,
            )
            .await
            .unwrap();
        assert!(greeting.ok);

        // Item `recent_tx_9` is off-screen on page 0 -> `ScrollUntilVisible` scrolls until materialized!
        let scrolled = session
            .act(
                Selector::test_id("recent_tx_9"),
                AtomicAction::ScrollUntilVisible {
                    max_swipes: 5,
                    dx: 0,
                    dy: -500,
                    duration_ms: 200,
                },
                None,
            )
            .await
            .unwrap();
        assert!(scrolled.ok);
        assert_eq!(scrolled.matched_text.as_deref(), Some("Invoice #904"));

        // `press_back` navigates back to Login screen
        session.press_back(None).await.unwrap();
        let back_on_login = session
            .act(
                Selector::test_id("login_submit_btn"),
                AtomicAction::AssertVisible,
                None,
            )
            .await
            .unwrap();
        assert!(back_on_login.ok);
    }

    #[tokio::test]
    async fn expect_network_exact_times_ignores_unrelated_in_flight_and_zero_cap_returns_immediately() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpStream;

        let mut cfg = OxiumConfig::default();
        cfg.network.mode = oxium_netmock::NetworkMode::Hermetic;
        cfg.network.idle_pre_action_ms = 0;
        cfg.network.idle_post_action_ms = 0;

        let session = OxiumSession::connect(cfg, TargetDevice::VirtualLoopback)
            .await
            .unwrap();
        let store = session.store().clone();
        store
            .register_dynamic_stub(oxium_netmock::WireMockMapping {
                id: Some("order-exact".into()),
                name: None,
                priority: 1,
                request: oxium_netmock::WireMockRequestPattern {
                    method: Some("GET".into()),
                    url_path: Some("/v1/order".into()),
                    ..Default::default()
                },
                response: oxium_netmock::WireMockResponseDef {
                    status: 200,
                    json_body: Some(serde_json::json!({"ok": true})),
                    ..Default::default()
                },
                response_sequence: Vec::new(),
            })
            .unwrap();
        store
            .register_dynamic_stub(oxium_netmock::WireMockMapping {
                id: Some("unrelated-poll".into()),
                name: None,
                priority: 1,
                request: oxium_netmock::WireMockRequestPattern {
                    method: Some("GET".into()),
                    url_path: Some("/v1/unrelated-poll".into()),
                    ..Default::default()
                },
                response: oxium_netmock::WireMockResponseDef {
                    status: 200,
                    fixed_delay_milliseconds: 600,
                    json_body: Some(serde_json::json!({"poll": true})),
                    ..Default::default()
                },
                response_sequence: Vec::new(),
            })
            .unwrap();

        let proxy_addr = session.proxy().proxy_url().trim_start_matches("http://").to_owned();

        // Hit /v1/order once so it finishes cleanly.
        let mut s = TcpStream::connect(&proxy_addr).await.unwrap();
        s.write_all(
            b"GET http://api.test/v1/order HTTP/1.1\r\nHost: api.test\r\nConnection: close\r\n\r\n",
        )
        .await
        .unwrap();
        let mut buf = Vec::new();
        let _ = s.read_to_end(&mut buf).await;

        // Start an unrelated hanging long-poll request (600ms delay).
        let addr_clone = proxy_addr.clone();
        let poll_task = tokio::spawn(async move {
            let mut s = TcpStream::connect(&addr_clone).await.unwrap();
            s.write_all(
                b"GET http://api.test/v1/unrelated-poll HTTP/1.1\r\nHost: api.test\r\nConnection: close\r\n\r\n",
            )
            .await
            .unwrap();
            let mut buf = Vec::new();
            let _ = s.read_to_end(&mut buf).await;
        });
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        assert_eq!(store.in_flight_count(), 1);

        // Zero-cap wait returns immediately even with active in-flight traffic.
        let t0 = std::time::Instant::now();
        session.wait_network_quiescence(0).await;
        assert!(t0.elapsed() < std::time::Duration::from_millis(50));

        // Scoped exact-count assertions pass immediately despite unrelated hanging long-poll.
        let t1 = std::time::Instant::now();
        session
            .expect_network(
                oxium_protocol::NetworkExpectation::StubCalled {
                    stub_id: "order-exact".into(),
                    times: Some(1),
                    min_times: None,
                },
                Some(300),
            )
            .await
            .unwrap();
        session
            .expect_network(
                oxium_protocol::NetworkExpectation::EndpointCalled {
                    method: "GET".into(),
                    url_path: "/v1/order".into(),
                    times: Some(1),
                    status: Some(200),
                },
                Some(300),
            )
            .await
            .unwrap();
        assert!(t1.elapsed() < std::time::Duration::from_millis(200));

        poll_task.await.unwrap();
        assert_eq!(store.in_flight_count(), 0);
    }
}

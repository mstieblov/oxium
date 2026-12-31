pub mod arena;
pub mod frame;
pub mod rpc;
pub mod screenshot;
pub mod selector;

pub use arena::{
    FlatUiNode, NodeBuilder, NONE_IDX, ROI_GRID_SIZE, ROI_LUMA_CELLS, RectI16, StringPool,
    UiArenaSnapshot, UiRole, WindowLayer, compute_roi_bounds, is_roi_luma_settled, node_flags,
};
pub use frame::{
    FrameHeader, MAX_FRAME_PAYLOAD_BYTES, OXIUM_MAGIC, Opcode, PROTOCOL_VERSION, ProtocolError,
    WireFrame, flags, read_frame, write_frame,
};
pub use rpc::{
    AccessibilityEventFilter, AccessibilityEventRecord, ActionRequest, ActionResponse, AppState,
    AtomicAction, ClipboardActionKind, DeviceHandshake, DeviceKey, DeviceOrientation, DisplayInfo,
    DisplayWindowInfo, ElementInfo, ExpectCondition, FocusInfo, FocusKind, FrameStatsRequest,
    FrameStatsResponse, GesturePoint, GlobalActionKind, ImeAction, NetworkExpectation,
    NodeActionKind, PlatformKind, PointerGestureStroke, QuiescenceMode, RecordedTouchEvent,
    RotationCommand, ServiceConfigRequest, WaitForEventRequest, default_visual_settle_cap_ms,
};
pub use selector::{Selector, synthesize_resilient_selector};
pub use screenshot::render_arena_wireframe_png;

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_login_arena() -> UiArenaSnapshot {
        let mut arena = UiArenaSnapshot::new(1_250, 1080, 2400, "com.enterprise.bank");
        let root = arena.push_node(NodeBuilder {
            role: UiRole::Window,
            bounds: RectI16::new(0, 0, 1080, 2400),
            native_class: Some("android.widget.FrameLayout"),
            ..Default::default()
        });
        let _email = arena.push_node(NodeBuilder {
            parent_idx: Some(root),
            role: UiRole::TextInput,
            flags: node_flags::VISIBLE | node_flags::ENABLED | node_flags::EDITABLE,
            bounds: RectI16::new(80, 600, 920, 140),
            test_id: Some("com.enterprise.bank:id/email_input"),
            placeholder: Some("Corporate Email"),
            native_class: Some("android.widget.EditText"),
            ..Default::default()
        });
        let _login_btn = arena.push_node(NodeBuilder {
            parent_idx: Some(root),
            role: UiRole::Button,
            flags: node_flags::VISIBLE | node_flags::ENABLED | node_flags::CLICKABLE,
            bounds: RectI16::new(80, 900, 920, 150),
            test_id: Some("login_submit_btn"),
            label: Some("Sign In"),
            text: Some("Sign In"),
            native_class: Some("com.facebook.react.views.view.ReactViewGroup"),
            ..Default::default()
        });
        arena
    }

    #[test]
    fn exact_wire_sizes_hold() {
        assert_eq!(core::mem::size_of::<FrameHeader>(), 16);
        assert_eq!(core::mem::size_of::<FlatUiNode>(), 48);
        assert_eq!(core::mem::size_of::<RectI16>(), 8);
    }

    #[test]
    fn arena_binary_roundtrip_and_lz4_stream_framing() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        rt.block_on(async {
            let mut arena = sample_login_arena();
            // Add 25 list rows to trigger LZ4 compression (>512 bytes) and verify string deduplication
            for i in 0..25 {
                arena.push_node(NodeBuilder {
                    parent_idx: Some(0),
                    role: UiRole::ListItem,
                    bounds: RectI16::new(40, 1100 + (i * 40), 1000, 38),
                    text: Some(&format!("Transaction #{i}")),
                    native_class: Some("android.widget.TextView"),
                    ..Default::default()
                });
            }

            let raw = arena.to_wire_bytes();
            let frame =
                WireFrame::encode(Opcode::CaptureArena, 77, flags::RESPONSE, &raw).unwrap();
            assert_ne!(frame.header.flags & flags::LZ4_COMPRESSED, 0);
            assert!(frame.payload.len() < raw.len());

            let (mut client, mut server) = tokio::io::duplex(64 * 1024);
            write_frame(&mut server, &frame).await.unwrap();
            let received = read_frame(&mut client).await.unwrap();
            assert_eq!(received.header.request_id, 77);
            assert_eq!(received.header.opcode_enum().unwrap(), Opcode::CaptureArena);

            let decoded_bytes = received.decode_payload().unwrap();
            let decoded_arena = UiArenaSnapshot::from_wire_bytes(&decoded_bytes).unwrap();
            assert_eq!(decoded_arena, arena);
            assert_eq!(
                decoded_arena.structural_quiescence_hash(),
                arena.structural_quiescence_hash()
            );
        });
    }

    #[test]
    fn cross_platform_selectors_and_recorder_hit_test() {
        let arena = sample_login_arena();

        // Android resource-id suffix normalization (`com.pkg:id/email_input` matched by `email_input`)
        assert_eq!(Selector::test_id("email_input").resolve(&arena), vec![1]);
        // React Native bare `testID` match
        assert_eq!(
            Selector::test_id("login_submit_btn").resolve(&arena),
            vec![2]
        );
        assert_eq!(
            Selector::role(UiRole::Button)
                .and(Selector::text("Sign In"))
                .resolve(&arena),
            vec![2]
        );

        // Hit-test inside login button bounds -> synthesizes `app.id("login_submit_btn")`
        let hit = arena.hit_test(540, 960).unwrap();
        assert_eq!(hit, 2);
        let synth = synthesize_resilient_selector(&arena, hit);
        assert_eq!(synth, Selector::test_id("login_submit_btn"));
        assert_eq!(synth.to_python_expr("app"), "app.id(\"login_submit_btn\")");
    }

    #[test]
    fn corrupt_frame_and_oob_node_rejected_without_panic() {
        let mut bad_hdr = FrameHeader::new(Opcode::Ping, 1, 0, 10).to_le_bytes();
        bad_hdr[0] = 0x00;
        assert!(matches!(
            FrameHeader::from_le_bytes(bad_hdr),
            Err(ProtocolError::InvalidMagic(_))
        ));

        let mut arena = sample_login_arena();
        arena.nodes[1].parent_idx = 999; // Invalid OOB parent index
        let bytes = arena.to_wire_bytes();
        assert!(matches!(
            UiArenaSnapshot::from_wire_bytes(&bytes),
            Err(ProtocolError::CorruptArena(_))
        ));
    }

    #[test]
    fn frame_protocol_version_size_and_decompression_bomb_guards() {
        let mut bad_ver = FrameHeader::new(Opcode::Ping, 1, 0, 0).to_le_bytes();
        bad_ver[2] = 99;
        assert!(matches!(
            FrameHeader::from_le_bytes(bad_ver),
            Err(ProtocolError::UnsupportedVersion(99))
        ));

        let mut bad_op = FrameHeader::new(Opcode::Ping, 1, 0, 0).to_le_bytes();
        bad_op[8..10].copy_from_slice(&0xFFFFu16.to_le_bytes());
        assert!(matches!(
            FrameHeader::from_le_bytes(bad_op),
            Err(ProtocolError::UnknownOpcode(0xFFFF))
        ));

        let mut oversize = FrameHeader::new(Opcode::Ping, 1, 0, 0).to_le_bytes();
        oversize[12..16].copy_from_slice(&(MAX_FRAME_PAYLOAD_BYTES + 1).to_le_bytes());
        assert!(matches!(
            FrameHeader::from_le_bytes(oversize),
            Err(ProtocolError::PayloadTooLarge(_))
        ));

        // Simulated LZ4 decompression bomb claiming 64 MiB uncompressed size in 4-byte prefix
        let mut bomb_payload = Vec::new();
        bomb_payload.extend_from_slice(&(64 * 1024 * 1024u32).to_le_bytes());
        bomb_payload.extend_from_slice(&[0u8; 16]);
        let bomb_frame = WireFrame {
            header: FrameHeader::new(
                Opcode::CaptureArena,
                1,
                flags::RESPONSE | flags::LZ4_COMPRESSED,
                bomb_payload.len() as u32,
            ),
            payload: bomb_payload,
        };
        assert!(matches!(
            bomb_frame.decode_payload(),
            Err(ProtocolError::PayloadTooLarge(_))
        ));
    }

    #[test]
    fn string_pool_deduplication_within_selector_and_modal_hit_test_priority() {
        let mut arena = UiArenaSnapshot::new(500, 1080, 2400, "com.app");
        let root = arena.push_node(NodeBuilder {
            role: UiRole::Window,
            bounds: RectI16::new(0, 0, 1080, 2400),
            native_class: Some("android.view.View"),
            ..Default::default()
        });
        let card = arena.push_node(NodeBuilder {
            parent_idx: Some(root),
            role: UiRole::View,
            bounds: RectI16::new(40, 400, 1000, 400),
            test_id: Some("promo_card"),
            native_class: Some("android.view.View"),
            ..Default::default()
        });
        let card_btn = arena.push_node(NodeBuilder {
            parent_idx: Some(card),
            role: UiRole::Button,
            flags: node_flags::VISIBLE | node_flags::ENABLED | node_flags::CLICKABLE,
            bounds: RectI16::new(100, 500, 300, 120),
            text: Some("Apply"),
            native_class: Some("android.view.View"),
            ..Default::default()
        });
        // Outside `promo_card` with identical text "Apply"
        let _other_btn = arena.push_node(NodeBuilder {
            parent_idx: Some(root),
            role: UiRole::Button,
            flags: node_flags::VISIBLE | node_flags::ENABLED | node_flags::CLICKABLE,
            bounds: RectI16::new(100, 1200, 300, 120),
            text: Some("Apply"),
            native_class: Some("android.view.View"),
            ..Default::default()
        });

        // "android.view.View" and "Apply" must be deduplicated in StringPool!
        // Unique strings: "com.app", "android.view.View", "promo_card", "Apply" = 4 strings total
        assert_eq!(arena.strings.len(), 4);

        // Scoped `Within` selector resolves ONLY the button inside `promo_card`
        let scoped = Selector::Within {
            ancestor: Box::new(Selector::test_id("promo_card")),
            target: Box::new(Selector::text("Apply")),
        };
        assert_eq!(scoped.resolve(&arena), vec![card_btn as usize]);

        // SystemAlert modal overlapping (150, 550) MUST win hit-test over underlying `card_btn`
        let alert_btn = arena.push_node(NodeBuilder {
            parent_idx: Some(root),
            role: UiRole::Button,
            window_layer: WindowLayer::SystemAlert,
            flags: node_flags::VISIBLE | node_flags::ENABLED | node_flags::CLICKABLE,
            bounds: RectI16::new(80, 480, 900, 300),
            test_id: Some("permission_allow_btn"),
            ..Default::default()
        });
        assert_eq!(arena.hit_test(150, 550), Some(alert_btn as usize));
    }

    #[test]
    fn wireframe_png_encoder_produces_valid_png_chunks_and_highlight_diff() {
        let arena = sample_login_arena();
        let plain = render_arena_wireframe_png(&arena, None, 4);
        let highlighted =
            render_arena_wireframe_png(&arena, Some(RectI16::new(80, 900, 920, 150)), 4);

        assert_eq!(&plain[0..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(&plain[12..16], b"IHDR");
        let width = u32::from_be_bytes(plain[16..20].try_into().unwrap());
        let height = u32::from_be_bytes(plain[20..24].try_into().unwrap());
        assert_eq!((width, height), (270, 600));
        assert_eq!(&plain[plain.len() - 8..plain.len() - 4], b"IEND");
        assert_ne!(plain, highlighted);
    }

    #[test]
    fn duplicate_library_testid_falls_back_to_unique_accessibility_label() {
        let mut arena = UiArenaSnapshot::new(100, 1080, 2400, "com.wdiodemoapp");
        let root = arena.push_node(NodeBuilder {
            role: UiRole::Window,
            bounds: RectI16::new(0, 0, 1080, 2400),
            ..Default::default()
        });
        // React Native Elements stamps `RNE__Input__text-input` on BOTH inputs, while `label` is unique!
        let email = arena.push_node(NodeBuilder {
            parent_idx: Some(root),
            role: UiRole::TextInput,
            flags: node_flags::VISIBLE | node_flags::ENABLED | node_flags::EDITABLE,
            bounds: RectI16::new(180, 779, 820, 120),
            test_id: Some("RNE__Input__text-input"),
            label: Some("input-email"),
            placeholder: Some("Email"),
            ..Default::default()
        });
        let password = arena.push_node(NodeBuilder {
            parent_idx: Some(root),
            role: UiRole::TextInput,
            flags: node_flags::VISIBLE | node_flags::ENABLED | node_flags::EDITABLE,
            bounds: RectI16::new(180, 1019, 820, 120),
            test_id: Some("RNE__Input__text-input"),
            label: Some("input-password"),
            placeholder: Some("Password"),
            ..Default::default()
        });

        assert_eq!(
            synthesize_resilient_selector(&arena, email as usize),
            Selector::label("input-email")
        );
        assert_eq!(
            synthesize_resilient_selector(&arena, password as usize),
            Selector::label("input-password")
        );
    }

    #[test]
    fn wire_sizes_and_new_semantic_flags() {
        assert_eq!(core::mem::size_of::<FlatUiNode>(), 48);
        assert_eq!(core::mem::size_of::<FrameHeader>(), 16);
        assert_eq!(node_flags::BUSY_LOADING, 1 << 8);
        assert_eq!(node_flags::WEB_CONTENT, 1 << 9);

        let mut arena = UiArenaSnapshot::new(100, 1080, 2400, "com.app");
        let idx = arena.push_node(NodeBuilder {
            role: UiRole::View,
            flags: node_flags::VISIBLE | node_flags::BUSY_LOADING | node_flags::WEB_CONTENT,
            bounds: RectI16::new(0, 0, 1080, 2400),
            ..Default::default()
        }) as usize;
        assert!(arena.nodes[idx].is_busy_loading());
        assert!(arena.nodes[idx].is_web_content());
    }

    #[test]
    fn action_serde_backward_compat() {
        let legacy_req = r#"{
            "selector": {"kind": "test_id", "value": "login_btn"},
            "action": {"op": "tap"},
            "timeout_ms": 5000,
            "quiescence_frames": 3
        }"#;
        let req: ActionRequest = serde_json::from_str(legacy_req).unwrap();
        assert_eq!(req.quiescence_mode, QuiescenceMode::Hybrid);
        assert_eq!(req.visual_settle_cap_ms, 500);

        let legacy_resp = r#"{
            "ok": true,
            "settled_frames": 3,
            "elapsed_ms": 48,
            "matched_bounds": null,
            "matched_text": null,
            "diagnostic": null
        }"#;
        let resp: ActionResponse = serde_json::from_str(legacy_resp).unwrap();
        assert_eq!(resp.visual_settled, None);
    }

    #[test]
    fn device_key_and_rotary_scroll_serde_roundtrip() {
        use crate::rpc::{AtomicAction, DeviceKey};

        for key in [
            DeviceKey::Back,
            DeviceKey::Home,
            DeviceKey::Menu,
            DeviceKey::DpadUp,
            DeviceKey::DpadDown,
            DeviceKey::DpadLeft,
            DeviceKey::DpadRight,
            DeviceKey::DpadCenter,
            DeviceKey::Enter,
            DeviceKey::VolumeUp,
            DeviceKey::VolumeDown,
            DeviceKey::VolumeMute,
            DeviceKey::MediaPlayPause,
            DeviceKey::MediaNext,
            DeviceKey::MediaPrevious,
            DeviceKey::Power,
            DeviceKey::StemPrimary,
            DeviceKey::Stem1,
            DeviceKey::Stem2,
            DeviceKey::Stem3,
            DeviceKey::Wakeup,
            DeviceKey::AppSwitch,
            DeviceKey::Search,
        ] {
            let name = key.as_snake_case();
            assert_eq!(DeviceKey::from_snake_case(name), Some(key));
            let action = AtomicAction::PressKey {
                key,
                duration_ms: None,
            };
            let json = serde_json::to_string(&action).unwrap();
            let decoded: AtomicAction = serde_json::from_str(&json).unwrap();
            assert_eq!(decoded, action);
        }

        // Backward-compat JSON without `duration_ms`
        let short_key: AtomicAction =
            serde_json::from_str(r#"{"op":"press_key","key":"dpad_center"}"#).unwrap();
        assert_eq!(
            short_key,
            AtomicAction::PressKey {
                key: DeviceKey::DpadCenter,
                duration_ms: None
            }
        );

        let long_key = AtomicAction::PressKey {
            key: DeviceKey::Home,
            duration_ms: Some(800),
        };
        let long_json = serde_json::to_string(&long_key).unwrap();
        assert_eq!(
            serde_json::from_str::<AtomicAction>(&long_json).unwrap(),
            long_key
        );

        let rotary = AtomicAction::RotaryScroll { delta: -2 };
        let json = serde_json::to_string(&rotary).unwrap();
        assert_eq!(json, r#"{"op":"rotary_scroll","delta":-2}"#);
        let decoded: AtomicAction = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, rotary);

        let focus = AtomicAction::FocusWithDpad {
            key: DeviceKey::DpadRight,
            max_steps: 10,
        };
        let focus_json = serde_json::to_string(&focus).unwrap();
        assert_eq!(
            serde_json::from_str::<AtomicAction>(&focus_json).unwrap(),
            focus
        );
    }

    #[test]
    fn structural_hash_includes_label_flags_and_isolates_system_chrome() {
        let mut a1 = sample_login_arena();
        let h1 = a1.structural_quiescence_hash();

        a1.nodes[2].flags |= node_flags::BUSY_LOADING;
        assert_ne!(a1.structural_quiescence_hash(), h1);
        a1.nodes[2].flags &= !node_flags::BUSY_LOADING;

        a1.nodes[2].flags |= node_flags::WEB_CONTENT;
        assert_ne!(a1.structural_quiescence_hash(), h1);

        let mut with_label = sample_login_arena();
        let idx = with_label.push_node(NodeBuilder {
            parent_idx: Some(0),
            role: UiRole::Image,
            bounds: RectI16::new(20, 20, 48, 48),
            label: Some("bell_unread"),
            ..Default::default()
        }) as usize;
        let h_label_1 = with_label.structural_quiescence_hash();
        with_label.nodes[idx].label_str = with_label.strings.intern("bell_read");
        assert_ne!(with_label.structural_quiescence_hash(), h_label_1);

        // Passive `com.android.systemui` status-bar churn must NOT alter hash when app nodes exist
        let mut sys_a = sample_login_arena();
        sys_a.push_node(NodeBuilder {
            role: UiRole::Text,
            window_layer: WindowLayer::SystemAlert,
            bounds: RectI16::new(40, 10, 120, 40),
            test_id: Some("com.android.systemui:id/clock"),
            text: Some("12:00"),
            ..Default::default()
        });
        let mut sys_b = sample_login_arena();
        sys_b.push_node(NodeBuilder {
            role: UiRole::Text,
            window_layer: WindowLayer::SystemAlert,
            bounds: RectI16::new(40, 10, 120, 40),
            test_id: Some("com.android.systemui:id/clock"),
            text: Some("12:01"),
            ..Default::default()
        });
        assert_eq!(
            sys_a.structural_quiescence_hash(),
            sys_b.structural_quiescence_hash()
        );
    }

    #[test]
    fn is_target_occluded_cases() {
        let mut arena = sample_login_arena();
        // Login button is index 2: bounds (80, 900, 920, 150), center (540, 975)
        assert_eq!(arena.is_target_occluded(2), None);

        // Non-clickable passive RN/Compose wrapper overlapping target MUST NOT occlude
        arena.push_node(NodeBuilder {
            parent_idx: Some(0),
            role: UiRole::View,
            flags: node_flags::VISIBLE | node_flags::ENABLED,
            bounds: RectI16::new(0, 800, 1080, 400),
            ..Default::default()
        });
        assert_eq!(arena.is_target_occluded(2), None);

        // Clickable descendant of target MUST NOT occlude
        arena.push_node(NodeBuilder {
            parent_idx: Some(2),
            role: UiRole::Text,
            flags: node_flags::VISIBLE | node_flags::ENABLED | node_flags::CLICKABLE,
            bounds: RectI16::new(200, 920, 680, 110),
            text: Some("Sign In"),
            ..Default::default()
        });
        assert_eq!(arena.is_target_occluded(2), None);

        // Same-layer higher-Z clickable scrim overlapping (540, 975) MUST occlude
        let scrim = arena.push_node(NodeBuilder {
            parent_idx: Some(0),
            role: UiRole::View,
            flags: node_flags::VISIBLE | node_flags::ENABLED | node_flags::CLICKABLE,
            bounds: RectI16::new(0, 0, 1080, 2400),
            test_id: Some("loading_scrim"),
            ..Default::default()
        }) as usize;
        assert_eq!(arena.is_target_occluded(2), Some(scrim));

        // Higher-layer Modal / Keyboard covering (540, 975) takes precedence
        let mut modal_arena = sample_login_arena();
        let kb = modal_arena.push_node(NodeBuilder {
            role: UiRole::Keyboard,
            window_layer: WindowLayer::Keyboard,
            flags: node_flags::VISIBLE | node_flags::ENABLED,
            bounds: RectI16::new(0, 900, 1080, 900),
            ..Default::default()
        }) as usize;
        assert_eq!(modal_arena.is_target_occluded(2), Some(kb));

        // Higher-layer container must NOT self-occlude its own lower-layer child
        let mut alert_arena = UiArenaSnapshot::new(100, 1080, 2400, "com.app");
        let alert = alert_arena.push_node(NodeBuilder {
            role: UiRole::Alert,
            window_layer: WindowLayer::SystemAlert,
            flags: node_flags::VISIBLE | node_flags::ENABLED,
            bounds: RectI16::new(100, 800, 880, 500),
            ..Default::default()
        });
        let alert_btn = alert_arena.push_node(NodeBuilder {
            parent_idx: Some(alert),
            role: UiRole::Button,
            window_layer: WindowLayer::App,
            flags: node_flags::VISIBLE | node_flags::ENABLED | node_flags::CLICKABLE,
            bounds: RectI16::new(200, 1000, 300, 120),
            text: Some("OK"),
            ..Default::default()
        }) as usize;
        assert_eq!(alert_arena.is_target_occluded(alert_btn), None);
    }

    #[test]
    fn compute_roi_bounds_and_clamping() {
        // Normal target (+24px margin)
        let normal = compute_roi_bounds(Some(RectI16::new(100, 200, 300, 80)), 1080, 2400, false);
        assert_eq!(normal, Some(RectI16::new(76, 176, 348, 128)));

        // WebView target (+48px margin)
        let web = compute_roi_bounds(Some(RectI16::new(100, 200, 300, 80)), 1080, 2400, true);
        assert_eq!(web, Some(RectI16::new(52, 152, 396, 176)));

        // Negative-origin partially off-screen target clamped strictly inside screen
        let clamped = compute_roi_bounds(Some(RectI16::new(-10, 0, 100, 40)), 200, 300, false);
        assert_eq!(clamped, Some(RectI16::new(0, 0, 114, 64)));

        // No target -> app viewport [0, 0.08*H .. W, 0.92*H]
        let vp = compute_roi_bounds(None, 1000, 2000, false);
        assert_eq!(vp, Some(RectI16::new(0, 160, 1000, 1680)));

        // Zero-size screen -> None (never panics or divides by zero)
        assert_eq!(compute_roi_bounds(Some(RectI16::new(0, 0, 10, 10)), 0, 0, false), None);
        assert_eq!(compute_roi_bounds(None, 0, 100, false), None);
    }

    #[test]
    fn is_roi_luma_settled_cases() {
        let base = [120u8; ROI_LUMA_CELLS];
        assert!(is_roi_luma_settled(&base, &base, false));

        // Subtle noise <= 6 across all cells
        let mut jitter = base;
        for (i, c) in jitter.iter_mut().enumerate() {
            *c = if i % 2 == 0 { 125 } else { 115 };
        }
        assert!(is_roi_luma_settled(&base, &jitter, false));

        // Full alpha fade delta >= 40 -> NOT settled
        let faded = [165u8; ROI_LUMA_CELLS];
        assert!(!is_roi_luma_settled(&base, &faded, false));

        // 4-cell blinking caret (> 32 delta) in TextInput -> settled
        let mut caret = base;
        caret[0] = 200;
        caret[1] = 200;
        caret[2] = 200;
        caret[3] = 200;
        assert!(is_roi_luma_settled(&base, &caret, true));

        // Same 4-cell delta > 32 in non-TextInput (e.g. Button) -> NOT settled
        assert!(!is_roi_luma_settled(&base, &caret, false));

        // 5-cell caret change exceeds 4-cell tolerance even in TextInput -> NOT settled
        caret[4] = 200;
        assert!(!is_roi_luma_settled(&base, &caret, true));
    }

    #[test]
    fn uiautomation_parity_actions_serde_roundtrip_without_tag_collision() {
        let actions = vec![
            AtomicAction::GlobalAction {
                action: GlobalActionKind::QuickSettings,
            },
            AtomicAction::GlobalAction {
                action: GlobalActionKind::DismissNotificationShade,
            },
            AtomicAction::PressKeyCombo {
                key: DeviceKey::Enter,
                meta_state: 4096, // META_CTRL_ON
                duration_ms: Some(100),
            },
            AtomicAction::MultiTouchGesture {
                strokes: vec![PointerGestureStroke {
                    points: vec![
                        GesturePoint { x: 100, y: 200, t_ms: 0 },
                        GesturePoint { x: 300, y: 400, t_ms: 120 },
                    ],
                }],
            },
            AtomicAction::StylusTap {
                x: 240,
                y: 360,
                pressure_percent: Some(75),
            },
            AtomicAction::HoverAt { x: 500, y: 600 },
            AtomicAction::SetSelection { start: 2, end: 8 },
            AtomicAction::ClipboardAction {
                action: ClipboardActionKind::Copy,
            },
            AtomicAction::NodeAction {
                action: NodeActionKind::ScrollForward,
            },
            AtomicAction::CustomAction {
                action_label: "Archive".to_owned(),
            },
        ];

        for action in actions {
            let json = serde_json::to_string(&action).unwrap();
            let decoded: AtomicAction = serde_json::from_str(&json).unwrap();
            assert_eq!(decoded, action, "roundtrip failed for {json}");
        }

        assert_eq!(
            GlobalActionKind::from_name("split_screen"),
            Some(GlobalActionKind::ToggleSplitScreen)
        );
        assert_eq!(
            RotationCommand::from_name("unfreeze"),
            Some(RotationCommand::Unfreeze)
        );
        assert_eq!(FocusKind::from_name("a11y"), Some(FocusKind::Accessibility));
    }

    #[test]
    fn lz4_threshold_incompressible_fallback_and_corrupt_payloads() {
        use crate::frame::LZ4_COMPRESSION_THRESHOLD;

        // Below threshold (511 bytes): never compressed even if trivially compressible.
        let below = vec![b'A'; LZ4_COMPRESSION_THRESHOLD - 1];
        let below_frame = WireFrame::encode(Opcode::CaptureArena, 10, flags::RESPONSE, &below).unwrap();
        assert_eq!(below_frame.header.flags & flags::LZ4_COMPRESSED, 0);
        assert_eq!(below_frame.decode_payload().unwrap(), below);

        // At threshold (512 bytes) compressible: compressed via `lz4_flex::block::*` and roundtrips.
        let at_threshold = vec![b'A'; LZ4_COMPRESSION_THRESHOLD];
        let comp_frame =
            WireFrame::encode(Opcode::CaptureArena, 11, flags::RESPONSE, &at_threshold).unwrap();
        assert_ne!(comp_frame.header.flags & flags::LZ4_COMPRESSED, 0);
        assert!(comp_frame.payload.len() < at_threshold.len());
        assert_eq!(comp_frame.decode_payload().unwrap(), at_threshold);

        // Above threshold but incompressible (high-entropy PRNG): falls back to raw uncompressed.
        let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
        let incompressible: Vec<u8> = (0..1024)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                (x & 0xFF) as u8
            })
            .collect();
        let raw_frame =
            WireFrame::encode(Opcode::CaptureArena, 12, flags::RESPONSE, &incompressible).unwrap();
        assert_eq!(raw_frame.header.flags & flags::LZ4_COMPRESSED, 0);
        assert_eq!(raw_frame.decode_payload().unwrap(), incompressible);

        // Empty / truncated / corrupted LZ4 payloads must return Lz4Decompress without panicking.
        for bad in [
            vec![],
            vec![0x04, 0x00],
            vec![0x04, 0x00, 0x00],
            vec![0x10, 0x00, 0x00, 0x00],
            vec![0x10, 0x00, 0x00, 0x00, 0xFF, 0xFF, 0xFF, 0xFF],
        ] {
            let frame = WireFrame {
                header: FrameHeader::new(
                    Opcode::CaptureArena,
                    13,
                    flags::RESPONSE | flags::LZ4_COMPRESSED,
                    bad.len() as u32,
                ),
                payload: bad,
            };
            assert!(matches!(
                frame.decode_payload(),
                Err(ProtocolError::Lz4Decompress(_))
            ));
        }

        // Exact boundary + 1 rejected on encode as well as decode.
        let mut exact_plus_one = Vec::new();
        exact_plus_one.extend_from_slice(&(MAX_FRAME_PAYLOAD_BYTES + 1).to_le_bytes());
        exact_plus_one.extend_from_slice(&[0u8; 8]);
        let over_frame = WireFrame {
            header: FrameHeader::new(
                Opcode::CaptureArena,
                14,
                flags::RESPONSE | flags::LZ4_COMPRESSED,
                exact_plus_one.len() as u32,
            ),
            payload: exact_plus_one,
        };
        assert!(matches!(
            over_frame.decode_payload(),
            Err(ProtocolError::PayloadTooLarge(_))
        ));
    }
}

pub mod arena;
pub mod frame;
pub mod rpc;
pub mod screenshot;
pub mod selector;

pub use arena::{
    FlatUiNode, NodeBuilder, NONE_IDX, RectI16, StringPool, UiArenaSnapshot, UiRole, WindowLayer,
    node_flags,
};
pub use frame::{
    FrameHeader, MAX_FRAME_PAYLOAD_BYTES, OXIUM_MAGIC, Opcode, PROTOCOL_VERSION, ProtocolError,
    WireFrame, flags, read_frame, write_frame,
};
pub use rpc::{
    ActionRequest, ActionResponse, AtomicAction, DeviceHandshake, ExpectCondition,
    NetworkExpectation, PlatformKind, RecordedTouchEvent,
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
}

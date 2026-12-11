pub mod config;
pub mod exporters;
pub mod flight;
pub mod suite;

pub use config::{ArtifactPolicy, ReporterFormat, ReportingConfig};
pub use exporters::{build_har_1_2_json, build_perfetto_trace_json};
pub use flight::{ActionStepTrace, FlightRecorder, RingFrame, format_arena_hierarchy_tree};
pub use suite::{CompletedTestRecord, ReporterError, SuiteReportManager, TestArtifacts};

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use oxium_netmock::CapturedExchange;
    use oxium_protocol::{AtomicAction, NodeBuilder, RectI16, UiArenaSnapshot, UiRole};

    use super::*;

    #[test]
    fn artifact_policy_truth_table() {
        assert!(!ArtifactPolicy::Never.should_flush(true));
        assert!(!ArtifactPolicy::Never.should_flush(false));

        assert!(!ArtifactPolicy::OnFailure.should_flush(true));
        assert!(ArtifactPolicy::OnFailure.should_flush(false));

        assert!(ArtifactPolicy::Always.should_flush(true));
        assert!(ArtifactPolicy::Always.should_flush(false));
        assert!(ArtifactPolicy::EachStep.should_capture_each_step());
    }

    #[test]
    fn flight_recorder_evicts_frames_outside_time_window_and_frame_cap() {
        // 2-second ring window, max 8 frames
        let mut rec = FlightRecorder::new("test_ring", 0, 2, 8);
        for i in 0..12u64 {
            rec.push_frame(i * 100, format!("f-{i}"), vec![i as u8]);
        }
        // Capped at 8 frames (frames 4..=11 -> 400ms..=1100ms)
        assert_eq!(rec.frames().len(), 8);
        assert_eq!(rec.frames().front().unwrap().captured_mono_ms, 400);

        // Push frame at t=5000ms -> cutoff is 3000ms, evicting all older frames!
        rec.push_frame(5_000, "late-frame", vec![99]);
        assert_eq!(rec.frames().len(), 1);
        assert_eq!(rec.frames()[0].label, "late-frame");
    }

    #[test]
    fn hierarchy_formatter_perfetto_har_and_xml_xss_escaping() {
        let mut arena = UiArenaSnapshot::new(42, 1080, 2400, "com.bank.app");
        let root = arena.push_node(NodeBuilder {
            role: UiRole::Window,
            bounds: RectI16::new(0, 0, 1080, 2400),
            ..Default::default()
        });
        arena.push_node(NodeBuilder {
            parent_idx: Some(root),
            role: UiRole::Button,
            bounds: RectI16::new(20, 40, 200, 80),
            test_id: Some("submit_btn"),
            text: Some("Confirm"),
            ..Default::default()
        });

        let tree_txt = format_arena_hierarchy_tree(&arena);
        assert!(tree_txt.contains("id=\"submit_btn\""));
        assert!(tree_txt.contains("text=\"Confirm\""));

        let steps = vec![ActionStepTrace {
            step_index: 1,
            started_mono_ms: 12,
            duration_ms: 35,
            selector_expr: "app.id(\"submit_btn\")".into(),
            action: AtomicAction::Tap,
            ok: false,
            settled_frames: 2,
            matched_bounds: None,
            error_diagnostic: Some("bad <xml> & </script> payload".into()),
            step_screenshot_b64: None,
        }];
        let exchanges = vec![CapturedExchange {
            started_mono_ms: 20,
            duration_ms: 15,
            method: "POST".into(),
            scheme: "https".into(),
            host: "api.bank.app".into(),
            path_and_query: "/v1/pay".into(),
            request_headers: HashMap::from([("Authorization".into(), "Bearer TOPSECRET".into())]),
            request_body: "{}".into(),
            response_status: 500,
            response_headers: HashMap::new(),
            response_body: "{}".into(),
            matched_stub_id: Some("stub-1".into()),
        }];

        let perfetto = build_perfetto_trace_json("t1", &steps, &exchanges, &[]);
        // 4 metadata events + 1 ui.action + 1 net.mitm = 6 events
        assert_eq!(perfetto["traceEvents"].as_array().unwrap().len(), 6);
        assert_eq!(perfetto["traceEvents"][4]["ts"], 12_000);

        let har = build_har_1_2_json(&exchanges, &["Authorization".into()]);
        assert_eq!(
            har["log"]["entries"][0]["request"]["headers"][0]["value"],
            "[REDACTED]"
        );

        let tmp = std::env::temp_dir().join(format!("oxium-rep-unit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let mut cfg = ReportingConfig::default();
        cfg.output_dir = tmp.to_string_lossy().into_owned();

        let mgr = SuiteReportManager::new(cfg, vec!["Authorization".into()]);
        let mut flight = FlightRecorder::new("test_<escape>&\"quotes\"", 0, 10, 10);
        flight.push_step(steps[0].clone());
        flight.push_frame(25, "frame-1", vec![137, 80, 78, 71, 13, 10, 26, 10]);

        let _ = mgr
            .finalize_test(
                flight,
                "pixel-9",
                false,
                40,
                Some("Failed on <tag> & </script>".into()),
                Some(vec![137, 80, 78, 71, 13, 10, 26, 10]),
                Some(b"FAKE_MP4".to_vec()),
                Some(&arena),
                exchanges,
                Vec::new(),
            )
            .unwrap();

        let paths = mgr.flush_suite_reports().unwrap();
        assert_eq!(paths.len(), 3); // junit.xml, summary.json, index.html

        let junit = std::fs::read_to_string(tmp.join("junit.xml")).unwrap();
        assert!(junit.contains("test_&lt;escape&gt;&amp;&quot;quotes&quot;"));
        assert!(junit.contains("Failed on &lt;tag&gt; &amp; &lt;/script&gt;"));

        let html = std::fs::read_to_string(tmp.join("index.html")).unwrap();
        // Raw `</script>` inside JSON data must be escaped as `<\/script>` so HTML script tag cannot break!
        assert!(html.contains("<\\/script>"));
        let _ = std::fs::remove_dir_all(&tmp);
    }
}

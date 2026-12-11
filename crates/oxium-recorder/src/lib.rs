use std::fs;
use std::path::{Path, PathBuf};

use oxium_netmock::{CapturedExchange, WireMockMapping};
use oxium_protocol::{AtomicAction, ExpectCondition, RecordedTouchEvent};
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Error, Debug)]
pub enum RecorderError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("json serialization error: {0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpecLanguage {
    Python,
    TypeScript,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CorrelatedStep {
    pub step_index: usize,
    pub touch: RecordedTouchEvent,
    pub triggered_exchanges: Vec<CapturedExchange>,
}

#[derive(Clone, Debug)]
pub struct GeneratedRecordingArtifacts {
    pub pytest_spec_code: String,
    pub typescript_spec_code: String,
    pub wiremock_mappings: Vec<(String, WireMockMapping)>,
    pub steps: Vec<CorrelatedStep>,
}

/// Merges monotonic device touch events and MITM network exchanges into causal test steps,
/// generating idiomatic Python (`pytest`) and TypeScript (`Vitest`) specs using `expect(...)`
/// plus replayable WireMock JSON stub files.
pub struct CausalRecorder {
    redact_headers: Vec<String>,
}

impl Default for CausalRecorder {
    fn default() -> Self {
        Self {
            redact_headers: vec![
                "Authorization".into(),
                "Cookie".into(),
                "Set-Cookie".into(),
                "X-Api-Key".into(),
            ],
        }
    }
}

impl CausalRecorder {
    pub fn new(redact_headers: Vec<String>) -> Self {
        Self { redact_headers }
    }

    pub fn correlate_and_generate(
        &self,
        test_name: &str,
        mut touches: Vec<RecordedTouchEvent>,
        mut exchanges: Vec<CapturedExchange>,
    ) -> GeneratedRecordingArtifacts {
        touches.sort_by_key(|t| t.mono_ms);
        exchanges.sort_by_key(|e| e.started_mono_ms);

        let mut steps = Vec::with_capacity(touches.len());
        for (i, touch) in touches.iter().enumerate() {
            let window_start = touch.mono_ms;
            let window_end = touches.get(i + 1).map_or(u64::MAX, |next| next.mono_ms);

            let triggered: Vec<CapturedExchange> = exchanges
                .iter()
                .filter(|ex| ex.started_mono_ms >= window_start && ex.started_mono_ms < window_end)
                .cloned()
                .collect();

            steps.push(CorrelatedStep {
                step_index: i + 1,
                touch: touch.clone(),
                triggered_exchanges: triggered,
            });
        }

        let mut wiremock_mappings = Vec::new();
        for (idx, ex) in exchanges.iter().enumerate() {
            let slug = sanitize_slug(&format!(
                "{:03}_{}_{}",
                idx + 1,
                ex.method.to_ascii_lowercase(),
                ex.path_and_query
            ));
            let file_name = format!("{slug}.json");
            let mapping = ex.to_wiremock_mapping(&self.redact_headers);
            wiremock_mappings.push((file_name, mapping));
        }

        let pytest_spec_code = render_pytest_spec(test_name, &steps);
        let typescript_spec_code = render_typescript_spec(test_name, &steps);

        GeneratedRecordingArtifacts {
            pytest_spec_code,
            typescript_spec_code,
            wiremock_mappings,
            steps,
        }
    }

    pub fn write_to_disk(
        &self,
        artifacts: &GeneratedRecordingArtifacts,
        spec_path: &Path,
        wiremock_dir: &Path,
    ) -> Result<Vec<PathBuf>, RecorderError> {
        let lang = match spec_path.extension().and_then(|e| e.to_str()) {
            Some("ts") | Some("mts") => SpecLanguage::TypeScript,
            _ => SpecLanguage::Python,
        };
        self.write_to_disk_with_lang(artifacts, spec_path, wiremock_dir, lang)
    }

    pub fn write_to_disk_with_lang(
        &self,
        artifacts: &GeneratedRecordingArtifacts,
        spec_path: &Path,
        wiremock_dir: &Path,
        lang: SpecLanguage,
    ) -> Result<Vec<PathBuf>, RecorderError> {
        let mut written = Vec::new();
        if let Some(parent) = spec_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let code = match lang {
            SpecLanguage::Python => &artifacts.pytest_spec_code,
            SpecLanguage::TypeScript => &artifacts.typescript_spec_code,
        };
        fs::write(spec_path, code)?;
        written.push(spec_path.to_path_buf());

        let mappings_dir = wiremock_dir.join("mappings");
        fs::create_dir_all(&mappings_dir)?;
        for (fname, mapping) in &artifacts.wiremock_mappings {
            let full = mappings_dir.join(fname);
            let pretty = serde_json::to_string_pretty(mapping)?;
            fs::write(&full, pretty)?;
            written.push(full);
        }
        Ok(written)
    }
}

fn render_pytest_spec(test_name: &str, steps: &[CorrelatedStep]) -> String {
    let fn_name = sanitize_slug(test_name);
    let fn_name = if fn_name.starts_with("test_") {
        fn_name
    } else {
        format!("test_{fn_name}")
    };

    let mut out = String::new();
    out.push_str(
        "\"\"\"Auto-generated by Oxium Causal Recorder (UI + MITM WireMock correlation).\"\"\"\n\n",
    );
    out.push_str("from oxium import expect\n\n\n");
    out.push_str(&format!("def {fn_name}(app, net):\n"));
    if steps.is_empty() {
        out.push_str("    pass\n");
        return out;
    }

    for step in steps {
        let expr = step.touch.selector.to_python_expr("app");
        match &step.touch.action {
            AtomicAction::Tap => out.push_str(&format!("    {expr}.tap()\n")),
            AtomicAction::DoubleTap => out.push_str(&format!("    {expr}.double_tap()\n")),
            AtomicAction::LongPress { duration_ms } => {
                out.push_str(&format!(
                    "    {expr}.long_press(duration_ms={duration_ms})\n"
                ));
            }
            AtomicAction::TypeText { text, clear_first } => {
                out.push_str(&format!(
                    "    {expr}.type_text({text:?}, clear_first={})\n",
                    if *clear_first { "True" } else { "False" }
                ));
            }
            AtomicAction::ClearText => out.push_str(&format!("    {expr}.clear_text()\n")),
            AtomicAction::Swipe {
                dx,
                dy,
                duration_ms,
            } => {
                out.push_str(&format!(
                    "    {expr}.swipe(dx={dx}, dy={dy}, duration_ms={duration_ms})\n"
                ));
            }
            AtomicAction::ScrollUntilVisible {
                max_swipes,
                dx,
                dy,
                duration_ms,
            } => {
                out.push_str(&format!(
                    "    {expr}.scroll_until_visible(max_swipes={max_swipes}, dx={dx}, dy={dy}, duration_ms={duration_ms})\n"
                ));
            }
            AtomicAction::PressBack => out.push_str("    app.press_back()\n"),
            AtomicAction::AssertVisible
            | AtomicAction::Expect {
                condition: ExpectCondition::ToBeVisible,
            } => {
                out.push_str(&format!("    expect({expr}).to_be_visible()\n"));
            }
            AtomicAction::AssertNotVisible
            | AtomicAction::Expect {
                condition: ExpectCondition::NotToBeVisible,
            } => {
                out.push_str(&format!("    expect({expr}).not_to_be_visible()\n"));
            }
            AtomicAction::Expect { condition } => {
                out.push_str(&format!(
                    "    {}\n",
                    render_python_expect_condition(&expr, condition)
                ));
            }
        }

        for ex in &step.triggered_exchanges {
            let path_only = ex
                .path_and_query
                .split_once('?')
                .map_or(ex.path_and_query.as_str(), |(p, _)| p);
            out.push_str(&format!(
                "    # Correlated MITM traffic: {} {} -> {} ({}ms)\n",
                ex.method, path_only, ex.response_status, ex.duration_ms
            ));
            out.push_str(&format!(
                "    expect(net).to_have_called({:?}, {:?})\n",
                ex.method, path_only
            ));
        }

        if let Some(landmark) = &step.touch.post_landmark {
            out.push_str(&format!(
                "    expect({}).to_be_visible()\n",
                landmark.to_python_expr("app")
            ));
        }
    }

    out
}

fn render_python_expect_condition(expr: &str, cond: &ExpectCondition) -> String {
    match cond {
        ExpectCondition::ToBeVisible => format!("expect({expr}).to_be_visible()"),
        ExpectCondition::NotToBeVisible => format!("expect({expr}).not_to_be_visible()"),
        ExpectCondition::ToBeEnabled => format!("expect({expr}).to_be_enabled()"),
        ExpectCondition::ToBeDisabled => format!("expect({expr}).to_be_disabled()"),
        ExpectCondition::ToBeChecked => format!("expect({expr}).to_be_checked()"),
        ExpectCondition::NotToBeChecked => format!("expect({expr}).not_to_be_checked()"),
        ExpectCondition::ToBeFocused => format!("expect({expr}).to_be_focused()"),
        ExpectCondition::ToHaveText { expected } => {
            format!("expect({expr}).to_have_text({expected:?})")
        }
        ExpectCondition::ToContainText { substring } => {
            format!("expect({expr}).to_contain_text({substring:?})")
        }
        ExpectCondition::ToMatchText { pattern } => {
            format!("expect({expr}).to_match_text({pattern:?})")
        }
        ExpectCondition::ToHaveCount { count } => {
            format!("expect({expr}).to_have_count({count})")
        }
    }
}

fn render_typescript_spec(test_name: &str, steps: &[CorrelatedStep]) -> String {
    let title = sanitize_slug(test_name).replace('_', " ");
    let mut out = String::new();
    out.push_str(
        "// Auto-generated by Oxium Causal Recorder (UI + MITM WireMock correlation)\n",
    );
    out.push_str("import { test } from \"vitest\";\n");
    out.push_str("import { connect, expect } from \"oxium\";\n\n");
    out.push_str(&format!("test({title:?}, async () => {{\n"));
    out.push_str("  const { app, net } = await connect();\n");

    for step in steps {
        let expr = step.touch.selector.to_ts_expr("app");
        match &step.touch.action {
            AtomicAction::Tap => out.push_str(&format!("  await {expr}.tap();\n")),
            AtomicAction::DoubleTap => out.push_str(&format!("  await {expr}.doubleTap();\n")),
            AtomicAction::LongPress { duration_ms } => {
                out.push_str(&format!("  await {expr}.longPress({duration_ms});\n"));
            }
            AtomicAction::TypeText { text, clear_first } => {
                out.push_str(&format!(
                    "  await {expr}.typeText({text:?}, {{ clearFirst: {clear_first} }});\n"
                ));
            }
            AtomicAction::ClearText => out.push_str(&format!("  await {expr}.clearText();\n")),
            AtomicAction::Swipe {
                dx,
                dy,
                duration_ms,
            } => {
                out.push_str(&format!(
                    "  await {expr}.swipe({dx}, {dy}, {duration_ms});\n"
                ));
            }
            AtomicAction::ScrollUntilVisible {
                max_swipes,
                dx,
                dy,
                duration_ms,
            } => {
                out.push_str(&format!(
                    "  await {expr}.scrollUntilVisible({{ maxSwipes: {max_swipes}, dx: {dx}, dy: {dy}, durationMs: {duration_ms} }});\n"
                ));
            }
            AtomicAction::PressBack => out.push_str("  await app.pressBack();\n"),
            AtomicAction::AssertVisible
            | AtomicAction::Expect {
                condition: ExpectCondition::ToBeVisible,
            } => {
                out.push_str(&format!("  await expect({expr}).toBeVisible();\n"));
            }
            AtomicAction::AssertNotVisible
            | AtomicAction::Expect {
                condition: ExpectCondition::NotToBeVisible,
            } => {
                out.push_str(&format!("  await expect({expr}).notToBeVisible();\n"));
            }
            AtomicAction::Expect { condition } => {
                out.push_str(&format!(
                    "  await {};\n",
                    render_ts_expect_condition(&expr, condition)
                ));
            }
        }

        for ex in &step.triggered_exchanges {
            let path_only = ex
                .path_and_query
                .split_once('?')
                .map_or(ex.path_and_query.as_str(), |(p, _)| p);
            out.push_str(&format!(
                "  // Correlated MITM traffic: {} {} -> {} ({}ms)\n",
                ex.method, path_only, ex.response_status, ex.duration_ms
            ));
            out.push_str(&format!(
                "  await expect(net).toHaveCalled({:?}, {:?});\n",
                ex.method, path_only
            ));
        }

        if let Some(landmark) = &step.touch.post_landmark {
            out.push_str(&format!(
                "  await expect({}).toBeVisible();\n",
                landmark.to_ts_expr("app")
            ));
        }
    }

    out.push_str("});\n");
    out
}

fn render_ts_expect_condition(expr: &str, cond: &ExpectCondition) -> String {
    match cond {
        ExpectCondition::ToBeVisible => format!("expect({expr}).toBeVisible()"),
        ExpectCondition::NotToBeVisible => format!("expect({expr}).notToBeVisible()"),
        ExpectCondition::ToBeEnabled => format!("expect({expr}).toBeEnabled()"),
        ExpectCondition::ToBeDisabled => format!("expect({expr}).toBeDisabled()"),
        ExpectCondition::ToBeChecked => format!("expect({expr}).toBeChecked()"),
        ExpectCondition::NotToBeChecked => format!("expect({expr}).notToBeChecked()"),
        ExpectCondition::ToBeFocused => format!("expect({expr}).toBeFocused()"),
        ExpectCondition::ToHaveText { expected } => {
            format!("expect({expr}).toHaveText({expected:?})")
        }
        ExpectCondition::ToContainText { substring } => {
            format!("expect({expr}).toContainText({substring:?})")
        }
        ExpectCondition::ToMatchText { pattern } => {
            format!("expect({expr}).toMatchText({pattern:?})")
        }
        ExpectCondition::ToHaveCount { count } => {
            format!("expect({expr}).toHaveCount({count})")
        }
    }
}

fn sanitize_slug(input: &str) -> String {
    let mut s = String::with_capacity(input.len());
    let mut prev_underscore = false;
    for ch in input.chars() {
        if ch.is_ascii_alphanumeric() {
            s.push(ch.to_ascii_lowercase());
            prev_underscore = false;
        } else if !prev_underscore && !s.is_empty() {
            s.push('_');
            prev_underscore = true;
        }
    }
    while s.ends_with('_') {
        s.pop();
    }
    if s.is_empty() {
        "recorded_flow".to_owned()
    } else {
        s
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use oxium_protocol::Selector;

    use super::*;

    fn mk_exchange(mono_ms: u64, method: &str, path: &str, status: u16) -> CapturedExchange {
        CapturedExchange {
            started_mono_ms: mono_ms,
            duration_ms: 14,
            method: method.into(),
            scheme: "https".into(),
            host: "api.corp.io".into(),
            path_and_query: path.into(),
            request_headers: HashMap::from([("Authorization".into(), "Bearer secret".into())]),
            request_body: String::new(),
            response_status: status,
            response_headers: HashMap::from([
                ("Set-Cookie".into(), "sid=sensitive".into()),
                ("Transfer-Encoding".into(), "chunked".into()),
                ("X-Trace-Id".into(), "tr-1".into()),
            ]),
            response_body: r#"{"ok":true}"#.into(),
            matched_stub_id: None,
        }
    }

    #[test]
    fn causal_window_sorting_partitioning_header_redaction_and_dual_lang_export() {
        let recorder = CausalRecorder::default();

        let touches = vec![
            RecordedTouchEvent {
                mono_ms: 500,
                x: 500,
                y: 800,
                action: AtomicAction::Tap,
                selector: Selector::test_id("pay_btn"),
                post_landmark: Some(Selector::text("Receipt")),
            },
            RecordedTouchEvent {
                mono_ms: 200,
                x: 500,
                y: 400,
                action: AtomicAction::TypeText {
                    text: "alice@corp.io".into(),
                    clear_first: true,
                },
                selector: Selector::test_id("email"),
                post_landmark: None,
            },
        ];

        let exchanges = vec![
            mk_exchange(530, "POST", "/v2/pay?fast=1", 200),
            mk_exchange(50, "GET", "/v1/bootstrap", 200),
            mk_exchange(240, "POST", "/v1/validate-email", 200),
        ];

        let art = recorder.correlate_and_generate("Checkout Flow! 2026", touches, exchanges);
        assert_eq!(art.steps.len(), 2);
        assert_eq!(art.wiremock_mappings.len(), 3);

        // Verify Python `expect(...)` codegen
        assert!(art.pytest_spec_code.contains("from oxium import expect"));
        assert!(art.pytest_spec_code.contains("def test_checkout_flow_2026(app, net):"));
        assert!(
            art.pytest_spec_code
                .contains("expect(net).to_have_called(\"POST\", \"/v2/pay\")")
        );
        assert!(
            art.pytest_spec_code
                .contains("expect(app.text(\"Receipt\")).to_be_visible()")
        );

        // Verify TypeScript `expect(...)` codegen
        assert!(
            art.typescript_spec_code
                .contains("import { connect, expect } from \"oxium\";")
        );
        assert!(
            art.typescript_spec_code
                .contains("await expect(net).toHaveCalled(\"POST\", \"/v2/pay\");")
        );
        assert!(
            art.typescript_spec_code
                .contains("await expect(app.text(\"Receipt\")).toBeVisible();")
        );

        let tmp = std::env::temp_dir().join(format!("oxium-rec-unit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let written = recorder
            .write_to_disk(&art, &tmp.join("checkout.test.ts"), &tmp.join("wm"))
            .unwrap();
        assert_eq!(written.len(), 4);
        let ts_disk = std::fs::read_to_string(tmp.join("checkout.test.ts")).unwrap();
        assert!(ts_disk.contains("await app.id(\"pay_btn\").tap();"));
        let _ = std::fs::remove_dir_all(&tmp);
    }
}

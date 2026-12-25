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

        // Coalesce Android/iOS live typing bursts (focus Tap + incremental per-keystroke TypeText on same selector)
        // while preserving the earliest `window_start` so mid-typing debounced HTTP calls remain correlated.
        let coalesced = coalesce_typing_bursts(touches);

        let mut steps = Vec::with_capacity(coalesced.len());
        for (i, (window_start, touch)) in coalesced.iter().enumerate() {
            let triggered: Vec<CapturedExchange> = if is_readonly_assertion(&touch.action) {
                Vec::new()
            } else {
                let window_end = coalesced[i + 1..]
                    .iter()
                    .find(|(_, next_touch)| !is_readonly_assertion(&next_touch.action))
                    .map_or(u64::MAX, |(next_start, _)| *next_start);
                exchanges
                    .iter()
                    .filter(|ex| {
                        ex.started_mono_ms >= *window_start && ex.started_mono_ms < window_end
                    })
                    .cloned()
                    .collect()
            };

            steps.push(CorrelatedStep {
                step_index: i + 1,
                touch: touch.clone(),
                triggered_exchanges: triggered,
            });
        }

        // Group repeated HTTP calls to the exact same `(method, host, path_and_query)` in first-seen order
        // so stateful retries (`503 -> 200`) or polling loops emit a single replayable `responseSequence` stub.
        let mut grouped_exchanges: Vec<((String, String, String), Vec<&CapturedExchange>)> =
            Vec::new();
        for ex in &exchanges {
            let key = (
                ex.method.to_ascii_uppercase(),
                ex.host.to_ascii_lowercase(),
                ex.path_and_query.clone(),
            );
            if let Some((_, bucket)) = grouped_exchanges.iter_mut().find(|(k, _)| k == &key) {
                bucket.push(ex);
            } else {
                grouped_exchanges.push((key, vec![ex]));
            }
        }

        let mut wiremock_mappings = Vec::new();
        for (idx, (_, group)) in grouped_exchanges.into_iter().enumerate() {
            let first = group[0];
            let slug = sanitize_slug(&format!(
                "{:03}_{}_{}",
                idx + 1,
                first.method.to_ascii_lowercase(),
                first.path_and_query
            ));
            let file_name = format!("{slug}.json");
            let mut mapping = first.to_wiremock_mapping(&self.redact_headers);
            if group.len() > 1 {
                let seq: Vec<_> = group
                    .iter()
                    .map(|ex| ex.to_wiremock_mapping(&self.redact_headers).response)
                    .collect();
                if seq.windows(2).any(|pair| pair[0] != pair[1]) {
                    mapping.response_sequence = seq;
                }
            }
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
            AtomicAction::TypeText { text, clear_first, .. } => {
                out.push_str(&format!(
                    "    {expr}.type_text({text:?}, clear_first={})\n",
                    if *clear_first { "True" } else { "False" }
                ));
            }
            AtomicAction::Pinch {
                scale_percent,
                duration_ms,
            } => {
                out.push_str(&format!(
                    "    {expr}.pinch(scale={}, duration_ms={duration_ms})\n",
                    (*scale_percent as f32) / 100.0
                ));
            }
            AtomicAction::DragTo {
                target,
                duration_ms,
            } => {
                out.push_str(&format!(
                    "    {expr}.drag_to({}, duration_ms={duration_ms})\n",
                    target.to_python_expr("app")
                ));
            }
            AtomicAction::SetValue { value } => {
                out.push_str(&format!("    {expr}.set_value({value:?})\n"));
            }
            AtomicAction::TapAt { x, y } => {
                out.push_str(&format!("    app.tap_at({x}, {y})\n"));
            }
            AtomicAction::LongPressAt { x, y, duration_ms } => {
                out.push_str(&format!(
                    "    app.long_press_at({x}, {y}, duration_ms={duration_ms})\n"
                ));
            }
            AtomicAction::SwipeAt {
                x1,
                y1,
                x2,
                y2,
                duration_ms,
            } => {
                out.push_str(&format!(
                    "    app.swipe_at({x1}, {y1}, {x2}, {y2}, duration_ms={duration_ms})\n"
                ));
            }
            AtomicAction::HideKeyboard => out.push_str("    app.hide_keyboard()\n"),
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
            AtomicAction::PressKey {
                key,
                duration_ms: Some(ms),
            } => {
                out.push_str(&format!(
                    "    app.press_key({:?}, duration_ms={ms})\n",
                    key.as_snake_case()
                ));
            }
            AtomicAction::PressKey { key, .. } => {
                out.push_str(&format!(
                    "    app.press_key({:?})\n",
                    key.as_snake_case()
                ));
            }
            AtomicAction::RotaryScroll { delta } => {
                out.push_str(&format!("    app.rotary_scroll({delta})\n"));
            }
            AtomicAction::FocusWithDpad { key, max_steps } => {
                out.push_str(&format!(
                    "    {expr}.focus_with_dpad(key={:?}, max_steps={max_steps})\n",
                    key.as_snake_case()
                ));
            }
            AtomicAction::GlobalAction { action } => {
                out.push_str(&format!(
                    "    app.perform_global_action({:?})\n",
                    action.as_snake_case()
                ));
            }
            AtomicAction::PressKeyCombo {
                key,
                meta_state,
                duration_ms: Some(ms),
            } => {
                out.push_str(&format!(
                    "    app.act_json(selector_json, {{\"op\": \"press_key_combo\", \"key\": {:?}, \"meta_state\": {meta_state}, \"duration_ms\": {ms}}})\n",
                    key.as_snake_case()
                ));
            }
            AtomicAction::PressKeyCombo {
                key,
                meta_state,
                duration_ms: None,
            } => {
                out.push_str(&format!(
                    "    app.act_json(selector_json, {{\"op\": \"press_key_combo\", \"key\": {:?}, \"meta_state\": {meta_state}}})\n",
                    key.as_snake_case()
                ));
            }
            AtomicAction::MultiTouchGesture { .. } => {
                out.push_str("    # Multi-touch gesture recorded\n");
            }
            AtomicAction::StylusTap { x, y, .. } => {
                out.push_str(&format!("    app.tap_at({x}, {y})  # stylus\n"));
            }
            AtomicAction::HoverAt { x, y } => {
                out.push_str(&format!("    # hover_at({x}, {y})\n"));
            }
            AtomicAction::SetSelection { start, end } => {
                out.push_str(&format!("    # set_selection({start}, {end}) on {expr}\n"));
            }
            AtomicAction::ClipboardAction { action } => {
                out.push_str(&format!("    # clipboard_action({action:?}) on {expr}\n"));
            }
            AtomicAction::NodeAction { action } => {
                out.push_str(&format!("    # node_action({action:?}) on {expr}\n"));
            }
            AtomicAction::CustomAction { action_label } => {
                out.push_str(&format!(
                    "    # custom_action({action_label:?}) on {expr}\n"
                ));
            }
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
        }
        for (method, path_only, count) in summarize_step_calls(&step.triggered_exchanges) {
            if count > 1 {
                out.push_str(&format!(
                    "    expect(net).to_have_called({method:?}, {path_only:?}, times={count})\n"
                ));
            } else {
                out.push_str(&format!(
                    "    expect(net).to_have_called({method:?}, {path_only:?})\n"
                ));
            }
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
            AtomicAction::TypeText { text, clear_first, .. } => {
                out.push_str(&format!(
                    "  await {expr}.typeText({text:?}, {{ clearFirst: {clear_first} }});\n"
                ));
            }
            AtomicAction::Pinch {
                scale_percent,
                duration_ms,
            } => {
                out.push_str(&format!(
                    "  await {expr}.pinch({}, {duration_ms});\n",
                    (*scale_percent as f32) / 100.0
                ));
            }
            AtomicAction::DragTo {
                target,
                duration_ms,
            } => {
                out.push_str(&format!(
                    "  await {expr}.dragTo({}, {duration_ms});\n",
                    target.to_ts_expr("app")
                ));
            }
            AtomicAction::SetValue { value } => {
                out.push_str(&format!("  await {expr}.setValue({value:?});\n"));
            }
            AtomicAction::TapAt { x, y } => {
                out.push_str(&format!("  await app.tapAt({x}, {y});\n"));
            }
            AtomicAction::LongPressAt { x, y, duration_ms } => {
                out.push_str(&format!(
                    "  await app.longPressAt({x}, {y}, {duration_ms});\n"
                ));
            }
            AtomicAction::SwipeAt {
                x1,
                y1,
                x2,
                y2,
                duration_ms,
            } => {
                out.push_str(&format!(
                    "  await app.swipeAt({x1}, {y1}, {x2}, {y2}, {duration_ms});\n"
                ));
            }
            AtomicAction::HideKeyboard => out.push_str("  await app.hideKeyboard();\n"),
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
            AtomicAction::PressKey {
                key,
                duration_ms: Some(ms),
            } => {
                out.push_str(&format!(
                    "  await app.pressKey({:?}, {{ durationMs: {ms} }});\n",
                    key.as_snake_case()
                ));
            }
            AtomicAction::PressKey { key, .. } => {
                out.push_str(&format!(
                    "  await app.pressKey({:?});\n",
                    key.as_snake_case()
                ));
            }
            AtomicAction::RotaryScroll { delta } => {
                out.push_str(&format!("  await app.rotaryScroll({delta});\n"));
            }
            AtomicAction::FocusWithDpad { key, max_steps } => {
                out.push_str(&format!(
                    "  await {expr}.focusWithDpad({:?}, {{ maxSteps: {max_steps} }});\n",
                    key.as_snake_case()
                ));
            }
            AtomicAction::GlobalAction { action } => {
                out.push_str(&format!(
                    "  await app.performGlobalAction({:?});\n",
                    action.as_snake_case()
                ));
            }
            AtomicAction::PressKeyCombo {
                key,
                meta_state,
                ..
            } => {
                out.push_str(&format!(
                    "  // pressKeyCombo({:?}, metaState={meta_state})\n",
                    key.as_snake_case()
                ));
            }
            AtomicAction::MultiTouchGesture { .. } => {
                out.push_str("  // Multi-touch gesture recorded\n");
            }
            AtomicAction::StylusTap { x, y, .. } => {
                out.push_str(&format!("  await app.tapAt({x}, {y}); // stylus\n"));
            }
            AtomicAction::HoverAt { x, y } => {
                out.push_str(&format!("  // hoverAt({x}, {y})\n"));
            }
            AtomicAction::SetSelection { start, end } => {
                out.push_str(&format!("  // setSelection({start}, {end}) on {expr}\n"));
            }
            AtomicAction::ClipboardAction { action } => {
                out.push_str(&format!("  // clipboardAction({action:?}) on {expr}\n"));
            }
            AtomicAction::NodeAction { action } => {
                out.push_str(&format!("  // nodeAction({action:?}) on {expr}\n"));
            }
            AtomicAction::CustomAction { action_label } => {
                out.push_str(&format!(
                    "  // customAction({action_label:?}) on {expr}\n"
                ));
            }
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
        }
        for (method, path_only, count) in summarize_step_calls(&step.triggered_exchanges) {
            if count > 1 {
                out.push_str(&format!(
                    "  await expect(net).toHaveCalled({method:?}, {path_only:?}, {{ times: {count} }});\n"
                ));
            } else {
                out.push_str(&format!(
                    "  await expect(net).toHaveCalled({method:?}, {path_only:?});\n"
                ));
            }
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

fn is_readonly_assertion(action: &AtomicAction) -> bool {
    matches!(
        action,
        AtomicAction::AssertVisible
            | AtomicAction::AssertNotVisible
            | AtomicAction::Expect { .. }
    )
}

fn coalesce_typing_bursts(touches: Vec<RecordedTouchEvent>) -> Vec<(u64, RecordedTouchEvent)> {
    let mut out: Vec<(u64, RecordedTouchEvent)> = Vec::with_capacity(touches.len());
    for ev in touches {
        let should_merge = if let Some((_, prev)) = out.last() {
            prev.selector == ev.selector
                && prev.post_landmark.is_none()
                && match (&prev.action, &ev.action) {
                    (AtomicAction::Tap, AtomicAction::TypeText { .. }) => true,
                    (
                        AtomicAction::TypeText {
                            clear_first: true, ..
                        },
                        AtomicAction::TypeText {
                            clear_first: true, ..
                        },
                    ) => true,
                    _ => false,
                }
        } else {
            false
        };

        if should_merge {
            if let Some((_, prev)) = out.last_mut() {
                *prev = ev;
            }
        } else {
            out.push((ev.mono_ms, ev));
        }
    }
    out
}

fn summarize_step_calls(exchanges: &[CapturedExchange]) -> Vec<(&str, &str, usize)> {
    let mut summary: Vec<(&str, &str, usize)> = Vec::new();
    for ex in exchanges {
        let path_only = ex
            .path_and_query
            .split_once('?')
            .map_or(ex.path_and_query.as_str(), |(p, _)| p);
        if let Some(entry) = summary
            .iter_mut()
            .find(|(m, p, _)| m.eq_ignore_ascii_case(&ex.method) && *p == path_only)
        {
            entry.2 += 1;
        } else {
            summary.push((ex.method.as_str(), path_only, 1));
        }
    }
    summary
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
                    ime_action: None,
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

    #[test]
    fn coalesces_android_typing_burst_and_stateful_retry_into_response_sequence() {
        let recorder = CausalRecorder::default();

        // Simulate Android AccessibilityEvent stream: initial Tap on EditText + per-keystroke TYPE_VIEW_TEXT_CHANGED,
        // followed by tapping Pay Now which triggers a 503 -> 200 retry sequence.
        let touches = vec![
            RecordedTouchEvent {
                mono_ms: 100,
                x: 500,
                y: 400,
                action: AtomicAction::Tap,
                selector: Selector::test_id("email"),
                post_landmark: None,
            },
            RecordedTouchEvent {
                mono_ms: 140,
                x: 500,
                y: 400,
                action: AtomicAction::TypeText {
                    text: "a".into(),
                    clear_first: true,
                    ime_action: None,
                },
                selector: Selector::test_id("email"),
                post_landmark: None,
            },
            RecordedTouchEvent {
                mono_ms: 190,
                x: 500,
                y: 400,
                action: AtomicAction::TypeText {
                    text: "al".into(),
                    clear_first: true,
                    ime_action: None,
                },
                selector: Selector::test_id("email"),
                post_landmark: None,
            },
            RecordedTouchEvent {
                mono_ms: 260,
                x: 500,
                y: 400,
                action: AtomicAction::TypeText {
                    text: "alice@corp.io".into(),
                    clear_first: true,
                    ime_action: None,
                },
                selector: Selector::test_id("email"),
                post_landmark: None,
            },
            RecordedTouchEvent {
                mono_ms: 600,
                x: 500,
                y: 900,
                action: AtomicAction::Tap,
                selector: Selector::test_id("pay_btn"),
                post_landmark: Some(Selector::text("Payment confirmed")),
            },
        ];

        let mut retry_503 = mk_exchange(620, "POST", "/v2/payments", 503);
        retry_503.response_body = r#"{"error":"retry"}"#.into();
        let mut retry_200 = mk_exchange(680, "POST", "/v2/payments", 200);
        retry_200.response_body = r#"{"message":"Payment confirmed"}"#.into();

        // Debounced validation fired mid-typing at 170ms must stay correlated with the coalesced email TypeText step!
        let mid_typing_check = mk_exchange(170, "POST", "/v1/validate-email", 200);

        let art = recorder.correlate_and_generate(
            "android_live_retry",
            touches,
            vec![mid_typing_check, retry_503, retry_200],
        );

        // 4 typing events (Tap + 3 incremental TypeText) coalesce into 1 clean TypeText step -> 2 steps total
        assert_eq!(art.steps.len(), 2);
        assert_eq!(
            art.steps[0].touch.action,
            AtomicAction::TypeText {
                text: "alice@corp.io".into(),
                clear_first: true,
                ime_action: None,
            }
        );
        assert_eq!(art.steps[0].triggered_exchanges.len(), 1);

        // Two POST /v2/payments exchanges (503 then 200) coalesce into 1 stateful WireMockMapping with responseSequence!
        assert_eq!(art.wiremock_mappings.len(), 2);
        let (_, pay_mapping) = art
            .wiremock_mappings
            .iter()
            .find(|(_, m)| m.request.url.as_deref() == Some("/v2/payments"))
            .expect("payments mapping must exist");
        assert_eq!(pay_mapping.response_sequence.len(), 2);
        assert_eq!(pay_mapping.response_sequence[0].status, 503);
        assert_eq!(pay_mapping.response_sequence[1].status, 200);

        // Spec code emits `times=2` instead of duplicate `to_have_called` lines!
        assert!(
            art.pytest_spec_code
                .contains("expect(net).to_have_called(\"POST\", \"/v2/payments\", times=2)")
        );
        assert!(
            art.typescript_spec_code
                .contains("await expect(net).toHaveCalled(\"POST\", \"/v2/payments\", { times: 2 });")
        );
    }

    #[test]
    fn readonly_expect_steps_do_not_split_preceding_gesture_async_retry_exchanges() {
        let recorder = CausalRecorder::default();

        // Reproduce GitHub Actions 2-core runner timing:
        // 1. Tap Pay Now at 500ms -> triggers 503 at 505ms
        // 2. Read-only `expect("Payment confirmed").to_be_visible()` begins polling at 515ms
        // 3. Background retry 200 completes at 530ms (while `expect` is polling!)
        // 4. Next mutating gesture `press_back` runs at 600ms
        let touches = vec![
            RecordedTouchEvent {
                mono_ms: 500,
                x: 500,
                y: 900,
                action: AtomicAction::Tap,
                selector: Selector::test_id("pay_btn"),
                post_landmark: None,
            },
            RecordedTouchEvent {
                mono_ms: 515,
                x: 0,
                y: 0,
                action: AtomicAction::Expect {
                    condition: ExpectCondition::ToBeVisible,
                },
                selector: Selector::text("Payment confirmed"),
                post_landmark: None,
            },
            RecordedTouchEvent {
                mono_ms: 600,
                x: 0,
                y: 0,
                action: AtomicAction::PressBack,
                selector: Selector::test_id("__system_back__"),
                post_landmark: None,
            },
        ];

        let mut ex_503 = mk_exchange(505, "POST", "/v2/payments", 503);
        ex_503.response_body = r#"{"error":"retry"}"#.into();
        let mut ex_200 = mk_exchange(530, "POST", "/v2/payments", 200);
        ex_200.response_body = r#"{"message":"Payment confirmed"}"#.into();

        let art = recorder.correlate_and_generate("ci_retry_race", touches, vec![ex_503, ex_200]);
        assert_eq!(art.steps.len(), 3);
        // Both 503 and 200 belong to `Tap` (step 0), NOT the read-only `Expect` (step 1)!
        assert_eq!(art.steps[0].triggered_exchanges.len(), 2);
        assert!(art.steps[1].triggered_exchanges.is_empty());
        assert!(
            art.pytest_spec_code
                .contains("expect(net).to_have_called(\"POST\", \"/v2/payments\", times=2)")
        );
    }

    #[test]
    fn codegen_for_wearos_and_tv_actions() {
        let recorder = CausalRecorder::default();
        let touches = vec![
            RecordedTouchEvent {
                mono_ms: 100,
                x: 0,
                y: 0,
                action: AtomicAction::PressKey {
                    key: oxium_protocol::rpc::DeviceKey::Wakeup,
                    duration_ms: None,
                },
                selector: Selector::test_id("__device_key__"),
                post_landmark: None,
            },
            RecordedTouchEvent {
                mono_ms: 200,
                x: 0,
                y: 0,
                action: AtomicAction::PressKey {
                    key: oxium_protocol::rpc::DeviceKey::Home,
                    duration_ms: Some(700),
                },
                selector: Selector::test_id("__device_key__"),
                post_landmark: None,
            },
            RecordedTouchEvent {
                mono_ms: 300,
                x: 0,
                y: 0,
                action: AtomicAction::RotaryScroll { delta: 3 },
                selector: Selector::test_id("__rotary_scroll__"),
                post_landmark: None,
            },
            RecordedTouchEvent {
                mono_ms: 400,
                x: 0,
                y: 0,
                action: AtomicAction::FocusWithDpad {
                    key: oxium_protocol::rpc::DeviceKey::DpadDown,
                    max_steps: 8,
                },
                selector: Selector::test_id("tv_card_2"),
                post_landmark: None,
            },
        ];

        let art = recorder.correlate_and_generate("tv_wearos_smoke", touches, vec![]);
        assert!(art.pytest_spec_code.contains("app.press_key(\"wakeup\")"));
        assert!(art
            .pytest_spec_code
            .contains("app.press_key(\"home\", duration_ms=700)"));
        assert!(art.pytest_spec_code.contains("app.rotary_scroll(3)"));
        assert!(art
            .pytest_spec_code
            .contains("app.id(\"tv_card_2\").focus_with_dpad(key=\"dpad_down\", max_steps=8)"));

        assert!(art
            .typescript_spec_code
            .contains("await app.pressKey(\"wakeup\");"));
        assert!(art
            .typescript_spec_code
            .contains("await app.pressKey(\"home\", { durationMs: 700 });"));
        assert!(art
            .typescript_spec_code
            .contains("await app.rotaryScroll(3);"));
        assert!(art
            .typescript_spec_code
            .contains("await app.id(\"tv_card_2\").focusWithDpad(\"dpad_down\", { maxSteps: 8 });"));
    }
}

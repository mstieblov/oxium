use std::fs;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use oxium_netmock::{CapturedExchange, CapturedWsFrame};
use oxium_protocol::UiArenaSnapshot;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::config::{ReporterFormat, ReportingConfig};
use crate::exporters::{build_har_1_2_json, build_perfetto_trace_json};
use crate::flight::{ActionStepTrace, FlightRecorder, format_arena_hierarchy_tree};

#[derive(Error, Debug)]
pub enum ReporterError {
    #[error("reporter io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("reporter json error: {0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TestArtifacts {
    pub screenshot_path: Option<String>,
    pub video_mp4_path: Option<String>,
    pub recording_frames_dir: Option<String>,
    pub recording_frame_count: usize,
    pub perfetto_trace_path: Option<String>,
    pub har_path: Option<String>,
    pub hierarchy_txt_path: Option<String>,
    pub hierarchy_oxui_path: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CompletedTestRecord {
    pub test_name: String,
    pub device_id: String,
    pub passed: bool,
    pub duration_ms: u64,
    pub failure_message: Option<String>,
    pub steps: Vec<ActionStepTrace>,
    pub exchanges: Vec<CapturedExchange>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ws_frames: Vec<CapturedWsFrame>,
    pub artifacts: TestArtifacts,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure_screenshot_b64: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recording_preview_b64: Vec<(u64, String, String)>,
}

/// Manages per-test artifact flushing and suite-level multi-format report generation.
pub struct SuiteReportManager {
    config: ReportingConfig,
    redact_headers: Vec<String>,
    records: Mutex<Vec<CompletedTestRecord>>,
}

impl SuiteReportManager {
    pub fn new(config: ReportingConfig, redact_headers: Vec<String>) -> Self {
        Self {
            config,
            redact_headers,
            records: Mutex::new(Vec::new()),
        }
    }

    pub fn config(&self) -> &ReportingConfig {
        &self.config
    }

    #[allow(clippy::too_many_arguments)]
    pub fn finalize_test(
        &self,
        flight: FlightRecorder,
        device_id: &str,
        passed: bool,
        duration_ms: u64,
        failure_message: Option<String>,
        final_screenshot_png: Option<Vec<u8>>,
        native_video_mp4: Option<Vec<u8>>,
        final_arena: Option<&UiArenaSnapshot>,
        exchanges: Vec<CapturedExchange>,
        ws_frames: Vec<CapturedWsFrame>,
    ) -> Result<CompletedTestRecord, ReporterError> {
        let slug = sanitize_test_slug(&flight.test_name);
        let test_art_dir = Path::new(&self.config.output_dir)
            .join("artifacts")
            .join(&slug);

        let mut artifacts = TestArtifacts::default();
        let mut failure_screenshot_b64 = None;
        let mut recording_preview_b64 = Vec::new();

        // 1. Screenshot Policy
        if self.config.screenshots.should_flush(passed)
            && let Some(png) = final_screenshot_png
        {
            fs::create_dir_all(&test_art_dir)?;
            let fname = if passed { "final.png" } else { "failure.png" };
            let path = test_art_dir.join(fname);
            fs::write(&path, &png)?;
            failure_screenshot_b64 = Some(BASE64.encode(&png));
            artifacts.screenshot_path = Some(path.to_string_lossy().into_owned());
        }

        // 2. Native H.264 `.mp4` + In-RAM Frame Ring-Buffer Policy (Zero disk I/O unless triggered!)
        if self.config.video.should_flush(passed) {
            if let Some(mp4_bytes) = native_video_mp4
                && !mp4_bytes.is_empty()
            {
                fs::create_dir_all(&test_art_dir)?;
                let mp4_path = test_art_dir.join("recording.mp4");
                fs::write(&mp4_path, &mp4_bytes)?;
                artifacts.video_mp4_path = Some(mp4_path.to_string_lossy().into_owned());
            }
            if !flight.frames().is_empty() {
                let frames_dir = test_art_dir.join("recording_frames");
                fs::create_dir_all(&frames_dir)?;
                for (idx, frame) in flight.frames().iter().enumerate() {
                    let fpath = frames_dir.join(format!(
                        "frame_{:04}_{}ms.png",
                        idx + 1,
                        frame.captured_mono_ms
                    ));
                    fs::write(&fpath, &frame.png_bytes)?;
                    // Embed up to 12 frames directly in the offline HTML viewer scrubber
                    if recording_preview_b64.len() < 12 {
                        recording_preview_b64.push((
                            frame.captured_mono_ms,
                            frame.label.clone(),
                            BASE64.encode(&frame.png_bytes),
                        ));
                    }
                }
                artifacts.recording_frame_count = flight.frames().len();
                artifacts.recording_frames_dir = Some(frames_dir.to_string_lossy().into_owned());
            }
        }

        // 3. Perfetto Trace Policy (`trace.perfetto.json`)
        if self.config.trace.should_flush(passed) {
            fs::create_dir_all(&test_art_dir)?;
            let trace_val = build_perfetto_trace_json(
                &flight.test_name,
                &flight.steps,
                &exchanges,
                &ws_frames,
            );
            let path = test_art_dir.join("trace.perfetto.json");
            fs::write(&path, serde_json::to_vec_pretty(&trace_val)?)?;
            artifacts.perfetto_trace_path = Some(path.to_string_lossy().into_owned());
        }

        // 4. HAR 1.2 Network Capture Policy (`network.har`)
        if self.config.network_har.should_flush(passed) && !exchanges.is_empty() {
            fs::create_dir_all(&test_art_dir)?;
            let har_val = build_har_1_2_json(&exchanges, &self.redact_headers);
            let path = test_art_dir.join("network.har");
            fs::write(&path, serde_json::to_vec_pretty(&har_val)?)?;
            artifacts.har_path = Some(path.to_string_lossy().into_owned());
        }

        // 5. UI Hierarchy Dump Policy (`hierarchy.txt` + `hierarchy.oxui`)
        if self.config.hierarchy.should_flush(passed)
            && let Some(arena) = final_arena
        {
            fs::create_dir_all(&test_art_dir)?;
            let txt_path = test_art_dir.join("hierarchy.txt");
            fs::write(&txt_path, format_arena_hierarchy_tree(arena))?;
            artifacts.hierarchy_txt_path = Some(txt_path.to_string_lossy().into_owned());

            let bin_path = test_art_dir.join("hierarchy.oxui");
            fs::write(&bin_path, arena.to_wire_bytes())?;
            artifacts.hierarchy_oxui_path = Some(bin_path.to_string_lossy().into_owned());
        }

        // Emit immediate GitHub Actions workflow error annotation if running in GitHub CI
        if !passed
            && self.config.formats.contains(&ReporterFormat::Github)
            && std::env::var_os("GITHUB_ACTIONS").is_some()
        {
            let msg = failure_message
                .as_deref()
                .unwrap_or("Test failed")
                .replace('\n', " ");
            println!("::error title=Oxium Mobile Failure ({})::{msg}", flight.test_name);
        }

        let record = CompletedTestRecord {
            test_name: flight.test_name,
            device_id: device_id.to_owned(),
            passed,
            duration_ms,
            failure_message,
            steps: flight.steps,
            exchanges,
            ws_frames,
            artifacts,
            failure_screenshot_b64,
            recording_preview_b64,
        };
        self.records.lock().push(record.clone());
        Ok(record)
    }

    pub fn records(&self) -> Vec<CompletedTestRecord> {
        self.records.lock().clone()
    }

    /// Writes all configured suite-level reports (`index.html`, `junit.xml`, `summary.json`, `$GITHUB_STEP_SUMMARY`).
    pub fn flush_suite_reports(&self) -> Result<Vec<PathBuf>, ReporterError> {
        let records = self.records.lock().clone();
        let out_dir = Path::new(&self.config.output_dir);
        fs::create_dir_all(out_dir)?;
        let mut written = Vec::new();

        if self.config.formats.contains(&ReporterFormat::Junit) {
            let junit_path = out_dir.join("junit.xml");
            fs::write(&junit_path, render_junit_xml(&records))?;
            written.push(junit_path);
        }

        if self.config.formats.contains(&ReporterFormat::Json) {
            let json_path = out_dir.join("summary.json");
            let total = records.len();
            let passed_cnt = records.iter().filter(|r| r.passed).count();
            let summary = serde_json::json!({
                "tool": { "name": "oxium", "version": env!("CARGO_PKG_VERSION") },
                "summary": {
                    "tests": total,
                    "passed": passed_cnt,
                    "failed": total - passed_cnt,
                },
                "tests": records,
            });
            fs::write(&json_path, serde_json::to_vec_pretty(&summary)?)?;
            written.push(json_path);
        }

        if self.config.formats.contains(&ReporterFormat::Html) {
            let html_path = out_dir.join("index.html");
            fs::write(&html_path, render_offline_html_viewer(&records))?;
            written.push(html_path);
        }

        if self.config.formats.contains(&ReporterFormat::Github)
            && let Ok(step_summary_path) = std::env::var("GITHUB_STEP_SUMMARY")
            && !step_summary_path.is_empty()
        {
            let md = render_github_markdown_summary(&records);
            let _ = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&step_summary_path)
                .and_then(|mut f| std::io::Write::write_all(&mut f, md.as_bytes()));
        }

        Ok(written)
    }
}

fn render_junit_xml(records: &[CompletedTestRecord]) -> String {
    let total = records.len();
    let failures = records.iter().filter(|r| !r.passed).count();
    let total_secs: f64 = records.iter().map(|r| r.duration_ms as f64 / 1000.0).sum();

    let mut xml = String::new();
    xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    xml.push_str(&format!(
        "<testsuites name=\"oxium\" tests=\"{total}\" failures=\"{failures}\" time=\"{total_secs:.3}\">\n"
    ));
    xml.push_str(&format!(
        "  <testsuite name=\"oxium.mobile\" tests=\"{total}\" failures=\"{failures}\" time=\"{total_secs:.3}\">\n"
    ));

    for rec in records {
        let secs = rec.duration_ms as f64 / 1000.0;
        xml.push_str(&format!(
            "    <testcase name=\"{}\" classname=\"{}\" time=\"{secs:.3}\">\n",
            xml_escape(&rec.test_name),
            xml_escape(&rec.device_id)
        ));
        if !rec.passed {
            let msg = rec
                .failure_message
                .as_deref()
                .unwrap_or("Mobile automation assertion failed");
            xml.push_str(&format!(
                "      <failure message=\"{}\">{}</failure>\n",
                xml_escape(msg.lines().next().unwrap_or(msg)),
                xml_escape(msg)
            ));
        }

        // CI attachment conventions supported natively by GitLab CI, Jenkins JUnit Attachments, and Azure DevOps
        let mut attachments = Vec::new();
        if let Some(p) = &rec.artifacts.screenshot_path {
            attachments.push(p.as_str());
        }
        if let Some(p) = &rec.artifacts.video_mp4_path {
            attachments.push(p.as_str());
        }
        if let Some(p) = &rec.artifacts.perfetto_trace_path {
            attachments.push(p.as_str());
        }
        if let Some(p) = &rec.artifacts.har_path {
            attachments.push(p.as_str());
        }
        if let Some(p) = &rec.artifacts.hierarchy_txt_path {
            attachments.push(p.as_str());
        }
        if !attachments.is_empty() {
            xml.push_str("      <system-out>");
            for att in attachments {
                xml.push_str(&format!("[[ATTACHMENT|{}]]\n", xml_escape(att)));
            }
            xml.push_str("</system-out>\n");
        }
        xml.push_str("    </testcase>\n");
    }

    xml.push_str("  </testsuite>\n</testsuites>\n");
    xml
}

fn render_github_markdown_summary(records: &[CompletedTestRecord]) -> String {
    let total = records.len();
    let passed = records.iter().filter(|r| r.passed).count();
    let mut md = format!(
        "## Oxium Mobile Automation Summary ({passed}/{total} Passed)\n\n\
         | Status | Test | Device | Duration | UI Steps | MITM Calls | Artifacts |\n\
         | :--- | :--- | :--- | :--- | :--- | :--- | :--- |\n"
    );
    for r in records {
        let badge = if r.passed { "PASS" } else { "FAIL" };
        let mut arts = Vec::new();
        if r.artifacts.screenshot_path.is_some() {
            arts.push("screenshot");
        }
        if r.artifacts.recording_frame_count > 0 {
            arts.push("recording");
        }
        if r.artifacts.perfetto_trace_path.is_some() {
            arts.push("perfetto-trace");
        }
        if r.artifacts.har_path.is_some() {
            arts.push("har");
        }
        md.push_str(&format!(
            "| **{badge}** | `{}` | `{}` | `{}ms` | {} | {} | {} |\n",
            r.test_name,
            r.device_id,
            r.duration_ms,
            r.steps.len(),
            r.exchanges.len(),
            if arts.is_empty() {
                "-".to_owned()
            } else {
                arts.join(", ")
            }
        ));
    }
    md
}

/// Generates a 100% self-contained, zero-CDN offline HTML Trace, Screenshot, Frame-Scrubber & MITM Viewer.
fn render_offline_html_viewer(records: &[CompletedTestRecord]) -> String {
    let data_json = serde_json::to_string(records)
        .unwrap_or_else(|_| "[]".into())
        .replace("</script>", "<\\/script>");
    let total = records.len();
    let passed = records.iter().filter(|r| r.passed).count();
    let failed = total - passed;

    format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8"/>
<title>Oxium Trace &amp; Flight Report</title>
<style>
  :root {{ --bg:#0b0f17; --panel:#131a26; --border:#232f42; --text:#e2e8f0; --muted:#94a3b8; --ok:#22c55e; --fail:#ef4444; --accent:#3b82f6; }}
  * {{ box-sizing:border-box; }}
  body {{ margin:0; font-family:ui-sans-serif,system-ui,-apple-system,sans-serif; background:var(--bg); color:var(--text); display:flex; flex-direction:column; height:100vh; }}
  header {{ padding:14px 22px; background:var(--panel); border-bottom:1px solid var(--border); display:flex; align-items:center; justify-content:space-between; }}
  .brand {{ font-weight:700; font-size:16px; letter-spacing:0.4px; }}
  .pills span {{ display:inline-block; padding:4px 10px; border-radius:999px; font-size:12px; font-weight:600; margin-left:8px; }}
  .pill-ok {{ background:rgba(34,197,94,0.15); color:var(--ok); }}
  .pill-fail {{ background:rgba(239,68,68,0.15); color:var(--fail); }}
  main {{ flex:1; display:grid; grid-template-columns:320px 1fr 340px; overflow:hidden; }}
  aside, section {{ overflow-y:auto; border-right:1px solid var(--border); padding:16px; }}
  .test-item {{ padding:10px 12px; border:1px solid var(--border); border-radius:8px; margin-bottom:8px; cursor:pointer; background:#0f1520; }}
  .test-item.active {{ border-color:var(--accent); background:#172235; }}
  .badge {{ font-size:11px; font-weight:700; padding:2px 7px; border-radius:4px; margin-right:6px; }}
  .badge.ok {{ background:rgba(34,197,94,0.2); color:var(--ok); }}
  .badge.fail {{ background:rgba(239,68,68,0.2); color:var(--fail); }}
  .step {{ padding:9px 11px; border-left:3px solid var(--ok); background:#0f1520; margin-bottom:7px; border-radius:4px; font-size:13px; }}
  .step.err {{ border-left-color:var(--fail); background:#1f1218; }}
  .net-row {{ padding:8px 10px; border:1px solid var(--border); border-radius:6px; margin-bottom:6px; font-family:ui-monospace,monospace; font-size:12px; }}
  .screen-box {{ text-align:center; background:#090d14; border:1px solid var(--border); border-radius:10px; padding:12px; }}
  .screen-box img {{ max-width:100%; max-height:480px; border-radius:6px; border:1px solid #2d3b52; }}
  pre {{ background:#090d14; padding:10px; border-radius:6px; border:1px solid var(--border); overflow-x:auto; font-size:12px; color:#fca5a5; white-space:pre-wrap; }}
  h3 {{ margin:14px 0 8px; font-size:13px; text-transform:uppercase; letter-spacing:0.6px; color:var(--muted); }}
  input[type=range] {{ width:100%; margin-top:10px; }}
</style>
</head>
<body>
<header>
  <div class="brand">OXIUM // Enterprise Mobile Flight &amp; Trace Report</div>
  <div class="pills">
    <span class="pill-ok">{passed} Passed</span>
    <span class="pill-fail">{failed} Failed</span>
    <span style="background:#1e293b;color:#cbd5e1">{total} Total</span>
  </div>
</header>
<main>
  <aside id="test-list"></aside>
  <section id="timeline-pane"></section>
  <section id="visual-pane" style="border-right:none"></section>
</main>
<script>
const RECORDS = {data_json};
let activeIdx = Math.max(0, RECORDS.findIndex(r => !r.passed));

function renderList() {{
  const el = document.getElementById('test-list');
  el.innerHTML = '<h3>Test Specs</h3>' + RECORDS.map((r, i) => `
    <div class="test-item ${{i === activeIdx ? 'active' : ''}}" onclick="selectTest(${{i}})">
      <div><span class="badge ${{r.passed ? 'ok' : 'fail'}}">${{r.passed ? 'PASS' : 'FAIL'}}</span>
      <strong>${{esc(r.test_name)}}</strong></div>
      <div style="font-size:12px;color:#94a3b8;margin-top:5px">${{esc(r.device_id)}} &bull; ${{r.duration_ms}}ms &bull; ${{r.steps.length}} steps</div>
    </div>`).join('');
}}

function selectTest(i) {{ activeIdx = i; renderList(); renderDetails(); }}

function renderDetails() {{
  const r = RECORDS[activeIdx];
  const tl = document.getElementById('timeline-pane');
  const vp = document.getElementById('visual-pane');
  if (!r) {{ tl.innerHTML = '<p>No test records captured.</p>'; vp.innerHTML = ''; return; }}

  let html = `<h2>${{esc(r.test_name)}}</h2>`;
  if (r.failure_message) {{
    html += `<h3>Failure Diagnostic</h3><pre>${{esc(r.failure_message)}}</pre>`;
  }}
  html += `<h3>UI Action &amp; Quiescence Timeline (${{r.steps.length}})</h3>`;
  html += r.steps.map(s => `
    <div class="step ${{s.ok ? '' : 'err'}}">
      <div><strong>#${{s.step_index}} ${{esc(s.selector_expr)}}</strong> &rarr; <code>${{esc(s.action.op)}}</code></div>
      <div style="font-size:11px;color:#94a3b8;margin-top:3px">t=${{s.started_mono_ms}}ms &bull; dur=${{s.duration_ms}}ms &bull; settled=${{s.settled_frames}} frames</div>
      ${{s.error_diagnostic ? `<div style="color:#fca5a5;font-size:12px;margin-top:4px">${{esc(s.error_diagnostic)}}</div>` : ''}}
    </div>`).join('') || '<p style="color:#94a3b8;font-size:13px">No UI actions executed.</p>';

  html += `<h3>Correlated MITM Proxy &amp; WireMock Calls (${{r.exchanges.length}})</h3>`;
  html += r.exchanges.map(ex => `
    <div class="net-row">
      <div><strong>${{esc(ex.method)}}</strong> ${{esc(ex.scheme)}}://${{esc(ex.host)}}${{esc(ex.path_and_query)}} &rarr; <strong>${{ex.response_status}}</strong> (${{ex.duration_ms}}ms)</div>
      <div style="color:#94a3b8;margin-top:3px">stub=${{esc(ex.matched_stub_id || 'passthrough/unmocked')}} &bull; t=${{ex.started_mono_ms}}ms</div>
    </div>`).join('') || '<p style="color:#94a3b8;font-size:13px">No HTTP(S) traffic intercepted.</p>';
  tl.innerHTML = html;

  let vhtml = '<h3>Visual Capture &amp; Flight Ring-Buffer</h3>';
  const frames = r.recording_preview_b64 || [];
  if (frames.length > 0) {{
    vhtml += `<div class="screen-box">
      <img id="scrub-img" src="data:image/png;base64,${{frames[frames.length - 1][2]}}"/>
      <div id="scrub-caption" style="font-size:12px;color:#94a3b8;margin-top:6px">Frame ${{frames.length}}/${{frames.length}}: ${{esc(frames[frames.length - 1][1])}} (${{frames[frames.length - 1][0]}}ms)</div>
      <input type="range" min="0" max="${{frames.length - 1}}" value="${{frames.length - 1}}" oninput="scrubFrame(this.value)"/>
    </div>`;
  }} else if (r.failure_screenshot_b64) {{
    vhtml += `<div class="screen-box"><img src="data:image/png;base64,${{r.failure_screenshot_b64}}"/><div style="font-size:12px;color:#94a3b8;margin-top:6px">Captured Screenshot</div></div>`;
  }} else {{
    vhtml += `<p style="color:#94a3b8;font-size:13px">No visual artifacts flushed (test passed under <code>on-failure</code> policy — zero disk I/O).</p>`;
  }}

  const arts = Object.entries(r.artifacts).filter(([k, v]) => v && k !== 'recording_frame_count');
  if (arts.length > 0) {{
    vhtml += '<h3>Flushed CI Artifacts</h3>' + arts.map(([k, v]) => `<div style="font-size:12px;margin-bottom:5px"><strong>${{esc(k)}}:</strong> <code>${{esc(String(v))}}</code></div>`).join('');
  }}
  vp.innerHTML = vhtml;
}}

function scrubFrame(idx) {{
  const frames = RECORDS[activeIdx].recording_preview_b64;
  const f = frames[Number(idx)];
  document.getElementById('scrub-img').src = 'data:image/png;base64,' + f[2];
  document.getElementById('scrub-caption').textContent = `Frame ${{Number(idx)+1}}/${{frames.length}}: ${{f[1]}} (${{f[0]}}ms)`;
}}

function esc(s) {{ return String(s).replace(/[&<>"']/g, c => ({{'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}}[c])); }}
renderList(); renderDetails();
</script>
</body>
</html>"#
    )
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn sanitize_test_slug(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut prev_sep = false;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_sep = false;
        } else if !prev_sep && !out.is_empty() {
            out.push('_');
            prev_sep = true;
        }
    }
    while out.ends_with('_') {
        out.pop();
    }
    if out.is_empty() {
        "unnamed_test".into()
    } else {
        out
    }
}

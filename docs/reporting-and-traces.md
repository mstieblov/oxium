---
title: Flight Recorder, Traces & CI Reporters
description: Configure zero-I/O passing runs, failure screenshots, ring-buffer screen recordings, Google Perfetto traces, HAR 1.2, JUnit XML, and the offline HTML viewer.
---

# Flight Recorder, Traces & CI Reporters

Traditional mobile test runners write gigabytes of video and XML hierarchy dumps on every test, slowing down CI runners. Oxium's `oxium-reporter` crate uses an **in-RAM Flight Recorder** (`FlightRecorder`).

## Zero-I/O Passing Runs

During test execution, Oxium stores step spans and lightweight PNG frame snapshots in a bounded in-memory `VecDeque` capped by `ring_buffer_secs` (default `20s`) and `max_ring_frames` (default `120` frames).

- **If a test passes** under `"on-failure"` policy: the RAM ring buffer is dropped in `<0.01ms` with **zero disk writes**.
- **If a test fails** (or policy is `"always"` / `"each-step"`): Oxium flushes the full failure diagnostic bundle under `reports/artifacts/<test_slug>/`.

---

## Diagnostic Artifacts Flushed on Failure

| File | Format & Tooling Compatibility |
| :--- | :--- |
| `failure.png` | Live device PNG screenshot at failure instant. |
| `recording.mp4` | Native hardware-encoded H.264 `.mp4` video pulled from Android (`screenrecord`) or iOS Simulator (`simctl io recordVideo`) on failure. |
| `recording_frames/frame_*.png` | Pre-failure ring-buffer frames showing the exact UI progression leading up to the error (embedded in the interactive HTML viewer scrubber). |
| `trace.perfetto.json` | Google Trace Event Format (`traceEvents`). Drag directly into **https://ui.perfetto.dev** or `chrome://tracing` to inspect microsecond `UI Action & Quiescence` spans alongside `NetMock Proxy` spans. |
| `network.har` | Standard **HAR 1.2** archive with sensitive headers (`Authorization`, `Cookie`, `X-Api-Key`) automatically scrubbed to `[REDACTED]`. Openable in Chrome DevTools Network panel, Proxyman, or Charles. |
| `hierarchy.txt` & `hierarchy.oxui` | Human-readable indented UI tree showing every visible node's role, bounds, `test_id`, `text`, and `label`, plus the raw binary `OXUI` arena snapshot. |

---

## Suite-Level Reporters (`[reporting].formats`)

1. **`html` (`reports/index.html`):**
   Self-contained, single-file offline HTML Trace & Frame-Scrubber Viewer (zero external CDN requests — opens cleanly inside air-gapped enterprise CI artifact storage).
2. **`junit` (`reports/junit.xml`):**
   Standard JUnit XML including `<system-out>[[ATTACHMENT|...]]</system-out>` markers recognized automatically by GitLab CI, Jenkins JUnit Attachments, and Azure DevOps.
3. **`json` (`reports/summary.json`):**
   Machine-readable JSON report for custom Slack/Teams notifications and flakiness analytics pipelines.
4. **`github`:**
   Emits `::error title=Oxium Mobile Failure::...` annotations on failed workflow lines and appends a Markdown summary table to `$GITHUB_STEP_SUMMARY` when running on GitHub Actions.

---

## Offline HTML Report Viewer

Opening `reports/index.html` in any browser launches Oxium's zero-dependency flight & trace viewer:

![Oxium offline HTML report viewer showing failure diagnostic, unified waterfall timeline, and frame scrubber](../assets/screenshots/report-viewer.jpg)

- **Summary Header & Triage Sidebar:** Displays passed/failed counts, pass rate bar, and total duration alongside search across test names, selectors, endpoints, and WebSocket payloads (`/` to focus), `All / Failed / Passed` status filters, a device filter, and `↑`/`↓` or `j`/`k` keyboard navigation.
- **Unified Waterfall Timeline:** Correlates UI actions, MITM HTTP exchanges, and WebSocket (`ws`/`wss`) frames on a single shared time axis with lane filter pills (`All`, `UI Actions`, `HTTP`, `WebSocket`) and failure diagnostics.
- **Visual & Scrubber Tab:** Displays step snapshots or the failure screenshot alongside the pre-failure ring-buffer frame scrubber with play/pause, step back/forward controls, and matched element bounds.
- **Inspector Tab:** Click any event row to inspect formatted JSON request/response bodies, headers (with `[REDACTED]` values highlighted), matched WireMock stub IDs, WebSocket frame payloads, and a one-click **Copy cURL** button.
- **Artifacts Tab & Responsive Layout:** Lists flushed CI artifact paths with one-click copy buttons, supports a `localStorage`-persisted dark/light theme toggle, and collapses the right pane into a slide-over **Details** drawer below `1120px`.

---
title: CI Advisors & Troubleshooting
description: Diagnose CI failures fast using oxium doctor, hermetic 599 diagnostics, the offline HTML frame-scrubber, Perfetto traces, and platform-specific fixes.
---

# CI Advisors & Troubleshooting

When a mobile test fails in CI, Oxium's diagnostic pipeline tells you *why* without rerunning locally.

## 1. Preflight Environment Advisor (`oxium doctor`)

Always run `oxium doctor` at the start of CI jobs. It checks:

- `oxium.toml` parsing, `[network].mode`, timeout, and passthrough host count.
- ECDSA P-256 NetMock Root CA generation.
- `adb` server connectivity and attached device serials/states.
- `xcrun simctl` simulator availability (on macOS).

## 2. Hermetic `599` Unmocked Request Advisor

In `"hermetic"` mode, any unmocked HTTP/HTTPS request returns status `599` with a structured JSON diagnostic payload containing `error: "oxium_hermetic_unmocked_request"` and a ready-to-use `suggested_wiremock_stub` object:

```json
{
  "error": "oxium_hermetic_unmocked_request",
  "suggested_wiremock_stub": {
    "request": { "method": "POST", "url": "/v1/track" },
    "response": { "status": 200, "jsonBody": {} }
  }
}
```

If the call is a cert-pinned third-party SDK (analytics/crash reporting) you do not want to mock, add its host to `[network].passthrough_hosts` in `oxium.toml`.

## 3. Reading Failure Artifacts (`reports/`)

When a test fails, open `reports/artifacts/<test_slug>/`:

1. **`reports/index.html` (Offline Frame-Scrubber):** Open directly in any browser (zero external CDN calls). Scrub frame-by-frame through the pre-failure RAM ring buffer (`recording_frames/frame_*.png`) alongside UI steps and NetMock HTTP calls.
2. **`trace.perfetto.json`:** Drag into [ui.perfetto.dev](https://ui.perfetto.dev) to see exact microsecond timing of `UI Action & Quiescence` spans vs. `NetMock Proxy` spans—immediately revealing whether a timeout was caused by a slow animation or a slow/missing API response.
3. **`network.har`:** Open in Chrome DevTools Network tab, Proxyman, or Charles to inspect exact request/response headers and bodies (with `redact_headers` scrubbed to `[REDACTED]`).
4. **`hierarchy.txt`:** Inspect the exact visible `FlatUiNode` tree at the moment of failure to see why a locator did not match (e.g., wrong `test_id`, element off-screen needing `scroll_until_visible`, or disabled state).

## 4. Common Platform Pitfalls

| Symptom | Cause | Fix |
| :--- | :--- | :--- |
| HTTPS calls fail TLS handshake on Android 14+ (API 34+) emulator | Conscrypt APEX system CA store | Use a `userdebug` / rooted emulator image so Oxium can mount its tmpfs CA overlay, or configure `oxium android-netsec` for debug builds. |
| Flaky taps during Android transitions | System animations enabled | Set `disable_animations = true` under `[app.android]` in `oxium.toml`. |
| Cert-pinned SDK fails under NetMock proxy | SDK rejects Oxium's dynamic leaf cert | Add host pattern (e.g. `*.googleapis.com`) to `[network].passthrough_hosts` or call `add_passthrough_host` / `addPassthroughHost`. |
| Actions pause ~1.5–2s on screens with long-polling | Non-SSE HTTP long-poll request pins `in_flight` until cap expires | Run with `RUST_LOG=oxium_core=warn` to see the exact pending URL(s), then add them to `[network].idle_ignore_urls` or call `net.ignore_idle_url(...)` (or tune `idle_pre_action_ms` / `idle_post_action_ms`). |
| Element in `FlatList` / `LazyColumn` / `UITableView` not found | Virtualized row not yet rendered | Call `.scroll_until_visible()` / `.scrollUntilVisible()` instead of `.tap()` directly. |
| `oxium mcp` fails JSON-RPC parsing in AI client | Logging routed to stdout | Ensure `RUST_LOG` is kept at `warn` (Oxium routes all tracing logs to `stderr`). |
| Android emulator stays `offline` or hits `goldfish_pipe (Error -5)` | Corrupted or `-gpu`-mismatched quick-boot snapshot (`default_boot`) | Launch with `-no-snapshot -no-window -no-audio -no-boot-anim -gpu swiftshader_indirect` (or delete `~/.android/avd/<avd>.avd/snapshots/default_boot`). Stop emulators gracefully with `adb -s <serial> emu kill` (avoid `pkill -f`). |

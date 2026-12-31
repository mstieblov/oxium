---
title: Crate Architecture & Binary Wire Protocol
description: Internal module documentation for all 13 Rust crates, native Android/iOS micro-daemons, and the OX / OXUI binary memory layout.
---

# Crate Architecture & Binary Wire Protocol

## Module Responsibilities

### 1. `oxium-protocol` (`crates/oxium-protocol`)
Zero-overhead wire framing, UI arena layout, selector evaluation, and dependency-free PNG wireframe rendering.
- **`frame.rs` (`FrameHeader`, `WireFrame`):**
  - Exact **16-byte** Little-Endian header (`magic: 0x4F58` `"OX"`, `version: 1`, `flags`, `request_id: u32`, `opcode: u16`, `reserved: u16`, `payload_len: u32`).
  - Payloads `>= 512` bytes are compressed automatically with LZ4 (`FLAG_LZ4_COMPRESSED`) and guarded against decompression bombs (`MAX_FRAME_PAYLOAD_BYTES = 16 MiB`).
  - `request_id == 0` with `FLAG_STREAM_EVENT` multiplexes unsolicited device touch/crash/accessibility telemetry (`EventTouchCaptured = 0x0100`, `EventViewSettled = 0x0101`, `EventAppCrash = 0x0102`, `EventAccessibility = 0x0103`) over the same socket as active RPC requests.
  - Core RPC opcodes: `Ping (0x0001)`, `DeviceInfo (0x0002)`, `CaptureArena (0x0010)` (optional `{"display_id": <int>}` payload on Android API 30+), `CaptureScreenshot (0x0011)`, `ExecuteAction (0x0020)` (optional `wait_for_animations: bool` on Android API 33+), `GlobalAction (0x0021)`, `ClearCache (0x0022)`, `FindFocus (0x0023)`, `SetServiceConfig (0x0024)`, `WaitForIdle (0x0025)`, `SetRotation (0x0026)`, `FrameStats (0x0027)`, `ExecuteAndWaitEvent (0x0028)`, `ListDisplays (0x0029)`, `GetRotation (0x002A)`, `GetAppState (0x002B)`, `SetAppearance (0x002C)`, `ResetPermission (0x002D)`, and `SetRecordMode (0x0030)`.
- **`arena.rs` (`FlatUiNode`, `StringPool`, `UiArenaSnapshot`):**
  - Exact **48-byte** `#[repr(C)]` node record (`parent_idx`, `first_child_idx`, `next_sibling_idx`, `flags`, `role`, `window_layer`, `opacity_q8`, `bounds: RectI16`, `test_id_str`, `label_str`, `text_str`, `placeholder_str`, `native_class_str`).
  - Strict decode-time validation ensures zero out-of-bounds indices or invalid UTF-8 slices.
  - `structural_quiescence_hash()` computes a fast 64-bit `XXH3` digest over visible node bounds and semantics.
  - `hit_test(x, y)` resolves screen coordinates prioritizing higher `WindowLayer` (`Keyboard` > `SystemAlert` > `Modal` > `App`), interactive flags, and smallest bounding area.
- **`selector.rs` (`Selector`):** Cross-platform selector IR (`TestId`, `Text`, `TextContains`, `Label`, `Placeholder`, `Role`, `All`, `Within`) and `synthesize_resilient_selector` for the recorder and MCP server.
- **`screenshot.rs`:** Pure-Rust RFC-1950/PNG encoder producing valid 24-bit RGB `.png` wireframes with target bounding-box highlights.

### 2. `oxium-netmock` (`crates/oxium-netmock`)
Embedded HTTP/1.1, HTTP/2, and HTTPS `CONNECT` MITM proxy + WireMock stubbing engine.
- **`ca.rs` (`MitmCa`):** Generates an ECDSA P-256 Root CA (`rcgen`) and mints per-hostname/IP leaf `rustls::ServerConfig` instances cached in an `RwLock<HashMap<String, Arc<ServerConfig>>>`.
- **`wiremock.rs` (`WireMockStore`):** Parses standard WireMock `mappings/*.json` and `__files/*`, supports URL/path/regex/query/header/JSON-equality matchers, priority overrides, stateful `responseSequence` lists, atomic call counters, per-stub/per-endpoint in-flight tracking (`in_flight_entries`), and wildcard `idle_ignore_urls` (config + per-test dynamic patterns cleared on `reset_test_scope()`).
- **`websocket.rs` (`WsHub`):** Interactive mock WebSocket channels (`ws://` / `wss://`) and bidirectional upstream relays reusing `proxy::build_upstream_root_store` for system CA trust on public `wss://` endpoints.
- **`grpc.rs` (`GrpcHub`, `GrpcMatcher`, `GrpcResponseDef`):** Native gRPC over HTTP/2 (`h2` & `h2c`), binary gRPC-Web, and chunked gRPC-Web-Text framing, canonical status codes (`0..=16`), `grpc-timeout` parsing, bounded protobuf string-field inspection, RFC 9110 trailer validation, and interactive streaming mock channels (`GrpcMockChannel`).
- **`proxy.rs` (`MitmProxyServer`):** Binds an isolated ephemeral listener (`127.0.0.1:0`) per device session, upgrades `CONNECT` tunnels to TLS, serves matched WireMock stubs, blocks leaks with HTTP `599` + suggested JSON stub in `Hermetic` mode, or forwards upstream in `Hybrid`/`Passthrough` mode. Excludes WebSocket upgrades, RFC 9110 `Upgrade` + `Connection: upgrade` handshakes, SSE (`text/event-stream` request/response), passthrough tunnels, and `idle_ignore_urls` matches from the `in_flight` quiescence counter.

### 3. `oxium-adb` (`crates/oxium-adb`)
Pure-Rust async client speaking the ADB smart-socket TCP wire protocol (`127.0.0.1:5037`) and binary `SYNC` (`STAT`, `SEND`, `RECV`) file-transfer protocol directly: `0ms` warm-check SHA-256 DEX auto-push (`/data/local/tmp/oxium-agent-<hash>.dex`), per-device isolated abstract sockets (`localabstract:oxium_agent_<sanitized_serial>`), background `app_process` (`UID 2000`) auto-spawning with automatic stale-daemon replacement, APK installation (`pm install -r -g`), app lifecycle (`launch_app`, `launch_app_with_args`, `terminate_app`, `clear_app_state`, `open_deep_link`), `IClipboard` RPC support, native H.264 `screenrecord` `.mp4` capture/pull, and `network_security_config.xml` generation. Hardened with POSIX `shell_single_quote` escaping and `..`/NUL rejection in `add_media`, `start_screen_recording`, and `stop_and_pull_screen_recording`.

### 4. `oxium-ios` (`crates/oxium-ios`)
macOS `xcrun simctl` + `xcodebuild test-without-building` manager: Simulator auto-selection and booting, silent Simulator keychain MITM Root CA provisioning (`simctl keychain <udid> add-root-cert`), `SIMCTL_CHILD_HTTP_PROXY` app launch injection, deep-link opening (`simctl openurl`), `recordVideo` `.mp4` capture, and per-simulator TCP transport to the Swift `XCTest` daemon. Hardened with `resolve_container_rel_path` rejecting `..`, absolute roots, NUL bytes, and symlink escapes outside the app data container in `push_file` and `pull_file`.

### 5. `oxium-core` (`crates/oxium-core`) & `oxium-sdk` (`crates/oxium-sdk`)
- **`config.rs`:** Strongly typed `OxiumConfig` (`oxium.toml`) deserializer.
- **`pool.rs` (`DevicePool`, `DeviceLease`):** Cross-process lockfile + in-process RAII device lease coordinator sharding Android serials and iOS Simulators safely across parallel `pytest -n auto` (`pytest-xdist`) and `Vitest` workers, with stale-PID lock recovery.
- **`connection.rs` (`AgentConnection`):** Full-duplex multiplexed frame router pairing requests with `oneshot` channels while buffering unsolicited `EventTouchCaptured` stream frames.
- **`virtual_device.rs`:** High-speed in-memory mobile device speaking bit-exact `OX`/`OXUI` frames and routing real HTTP & WebSocket calls through `MitmProxyServer` for `<1s` CI self-testing.
- **`session.rs` (`OxiumSession`):** Orchestrates device transport, `DevicePool` leases, MITM proxy (`passthrough_hosts` TCP splice + `Hybrid` HTTP/HTTPS forwarding), capped network-quiescence draining (`idle_pre_action_ms` / `idle_post_action_ms` with pending-URL warning diagnostics), stub/endpoint-scoped exact-count `expect_network` checks, per-test `FlightRecorder`, and clean `Drop` teardown.
- **`oxium-sdk`:** Official Rust umbrella crate on `crates.io` re-exporting all Oxium crates.

### 6. `oxium-recorder` (`crates/oxium-recorder`)
Monotonic timeline merger (`CausalRecorder`) sorting and partitioning `RecordedTouchEvent` gestures and `CapturedExchange` HTTP records into causal windows, outputting formatted `pytest` code and sanitized WireMock JSON files.

### 7. `oxium-reporter` (`crates/oxium-reporter`)
Bounded in-RAM `FlightRecorder` ring buffer (`VecDeque<RingFrame>`) and multi-format exporters: single-file offline HTML Trace & Frame-Scrubber Viewer (`index.html`), Google Perfetto `traceEvents` (`trace.perfetto.json`), redacted HAR 1.2 (`network.har`), ASCII/binary UI hierarchy dumps, JUnit XML (`[[ATTACHMENT|...]]`), and GitHub Actions summaries.

### 8. `oxium-mcp` (`crates/oxium-mcp`)
Model Context Protocol JSON-RPC 2.0 `stdio` server exposing **21 tools** (`--profile core`: **13** tools; `--read-only`: **9** non-mutating tools) and **3 read-only resources** for AI-assisted spec authoring and live debugging. Includes `--workspace-root` host path sandboxing, bounded `Content-Length` / body / batch / gesture limits (`16 MiB` frame cap, `16 KiB` secondary header cap, `limit <= 500`, `max_body_bytes <= 1 MiB`), JSON-RPC `-32602` validation, and automatic secret redaction across HTTP headers/bodies, form-urlencoded payloads, URL query parameters, WebSocket `payload_text`, and `agent_logcat_tail`.

### 9. `oxium-cli` (`crates/oxium-cli`)
Unified `oxium` binary (`doctor`, `mock-verify`, `ca-export`, `android-netsec`, `record`, `run`, `report`, `mcp`) with `arg_required_else_help` and built-in usage examples. Diagnostic logs route strictly to `stderr` so `oxium mcp` `stdout` carries pure JSON-RPC 2.0 frames.

### 10. Language Bindings (`oxium-py`, `oxium-node`, `oxium-jvm`)
- **`oxium-py` (`crates/oxium-py`) & `python/oxium`:** Zero-logic `PyO3` `abi3-py310` native extension releasing the Python GIL (`py.detach`) on every blocking Tokio operation, paired with the `pytest11` fixture & failure-reporting plugin.
- **`oxium-node` (`crates/oxium-node`) & `packages/oxium`:** Zero-logic `napi-rs` native addon distributed via per-platform `optionalDependencies` (`linux-*-gnu/musl`, `darwin-arm64/x64`, `@oxium-rs/win32-*-msvc`), paired with the TypeScript / Vitest wrapper.
- **`oxium-jvm` (`crates/oxium-jvm`) & `packages/oxium-jvm*`:** Zero-logic JNI bindings (`liboxium_jvm`) for Java 17+ (`io.github.mstieblov:oxium`) and Kotlin Coroutines DSL / JUnit 5 extensions.

### 11. Native On-Device Micro-Daemons (`agents/*`)
- **`agents/android-daemon` (`Main.kt`):** Runs under ADB `shell` (`UID 2000`) via `app_process`, binds `UiAutomationConnection` across all interactive windows without resigning APKs, serializes `AccessibilityNodeInfo` directly to Little-Endian `OXUI` byte buffers, captures PNG screenshots via `UiAutomation.takeScreenshot()`, and implements full `android.app.UiAutomation` parity (all 10 `GLOBAL_ACTION_*`, `clearCache`, `findFocus`, dynamic `setServiceInfo` + event streaming, `waitForIdle`, `setRotation`, window/animation frame stats, `executeAndWaitForEvent`, `getWindowsOnAllDisplays`, key combos, N-finger multi-touch gestures, stylus/hover input, and `AccessibilityNodeInfo` selection/clipboard/state/custom actions).
- **`agents/ios-daemon` (`OxiumDaemonServer.swift`):** Swift binary frame server embedded in `OxiumRunner.xctest`, implementing `Ping`, `DeviceInfo`, `CaptureArena`, `CaptureScreenshot`, `ExecuteAction` (`tap`, `double_tap`, `long_press`, `swipe`, `pinch`, `drag_to`, `set_value`, `type_text`, `clear_text`, `scroll_until_visible`, `press_back`, `press_key`, `press_key_combo`, `global_action`, `clipboard_action`, `hide_keyboard`, `tap_at`, `long_press_at`, `swipe_at`, `expect`), `GlobalAction (home/back)`, `FindFocus`, `SetRotation` / `GetRotation` (`XCUIDevice.orientation`), `ListDisplays` (`XCUIScreen.screens`), `GetAppState` (`XCUIApplication.state`), `SetAppearance` (`XCUIDevice.appearance`, iOS 15+), `ResetPermission` (`resetAuthorizationStatus(for:)`), and `SetRecordMode`.

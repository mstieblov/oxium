# Changelog

All notable framework changes to **Oxium** are documented here.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.2.3] - 2026-12-16

### Fixed

- **iOS XCTest Micro-Daemon (`agents/ios-daemon`):**
  - Added strict bounds checking and length verification to `decompressLz4SizePrepended` so malformed/truncated LZ4 frames return typed errors instead of trapping.
  - Added `onMainThreadSync` deadlock guard and consistent `resolveMainScreenSize()` usage across `deviceInfo` and arena capture.
  - Separated `editableValue` from `accessibilityLabel`/`placeholderValue` and tapped near the trailing edge before clearing so `type_text` (`clear_first`) and `clear_text` reliably clear existing text without deleting placeholder/label strings.
  - Added `"within"` support inside `"all"` selectors, node bounds checks in `isAncestor`, `SCROLLABLE`/`EDITABLE`/`CLICKABLE` node flags parity, `NWListener` `allowLocalEndpointReuse`, and bounded `lastRecordedTexts` cache.
- **iOS Device & Simulator Lifecycle (`oxium-ios`, `oxium-core`):**
  - Used atomic unique temp filenames in `list_physical_devices()` to eliminate concurrent `devicectl --json-output` races.
  - Unified `xcodebuild test-without-building` spawn & polling into `spawn_and_poll_xctest_daemon` with `try_wait()` early-exit stderr reporting and child cleanup on timeout.
  - Surfaced non-already-booted `simctl boot` failures, created video recording parent directories automatically, prioritized `wired` + `connected` physical devices, sorted Simulator runtimes deterministically (newest iOS first), and preferred iOS 16+ Simulators during session acquisition.
  - Added framework unit and wire-protocol roundtrip tests for `oxium-ios`.

## [0.2.2] - 2026-12-13

### Changed

- Synchronized official release artifacts (`v0.2.2`) across GitHub Releases, `crates.io`, `npm`, and `PyPI`, consolidating all v0.2.1 Android daemon, OEM compatibility, teardown cleanup, and npm native addon packaging fixes.

## [0.2.1] - 2026-12-13

### Fixed

- **Prebuilt Node.js Native Addons (`packages/oxium`):**
  - Bundled stripped platform-specific `oxium.node` binaries (`linux-x64-gnu`, `darwin-arm64`) directly inside the `oxium` npm package and added automatic platform resolution + `OXIUM_NODE_ADDON_PATH` override so `npm install oxium` works out of the box outside the monorepo.
- **Zero-Config Android `app_process` Daemon (`oxium-core`, `oxium-adb`, `agents/android-daemon`):**
  - Bundled `kotlin-stdlib` into `oxium-agent.dex` (`kotlinc -include-runtime`) to eliminate `NoClassDefFoundError: kotlin.jvm.internal.Intrinsics` under `app_process`.
  - Embedded `oxium-agent.dex` directly inside `oxium-core` so isolated Python, Node.js, and Rust installs auto-push the Android daemon with zero configuration.
  - Switched ADB background daemon launch to `setsid env` (with `nohup env` fallback and short detach wait), fixing `nohup: exec CLASSPATH=...` failures and legacy ADB `shell:` PTY `SIGHUP` kills.
  - Handled clean client disconnects (`EOFException` / `IOException`) in `Main.kt` so the on-device daemon stays resident across sessions instead of exiting via `SIGKILL`.
  - Added a `uiAuto.rootInActiveWindow` fallback in `captureLiveSnapshot` for OEM Android ROMs (e.g. OxygenOS / OneUI) that temporarily omit the application window from `uiAuto.windows` after dialog dismissal.
- **Android Teardown & Diagnostics (`oxium-core`, `agents/android-daemon`):**
  - Fixed `OxiumSession::drop` to synchronously clear global `http_proxy` (`:0`) and remove `adb reverse` tunnels (500ms timeout) even when dropped from synchronous Python/Node threads with no active Tokio runtime.
  - Filtered `com.android.systemui` status-bar noise out of Android selector timeout diagnostics so failures report visible application `test_ids` and accessibility labels.

## [0.2.0] - 2026-12-13

### Added

- **Android API 28–36+ Hardening & API 34+ MITM System CA Trust (`oxium-adb`, `agents/android-daemon`):**
  - Enforced `--min-api 28` (Android 9+) floor validation (`ANDROID_MIN_SUPPORTED_API = 28`, `AdbError::UnsupportedApiLevel`, `AdbClient::device_sdk_int`).
  - Added `AdbClient::install_system_mitm_ca` supporting tmpfs system CA overlays on rooted / `userdebug` emulators for both API 28–33 (`/system/etc/security/cacerts`) and API 34+ Conscrypt APEX (`/apex/com.android.conscrypt/cacerts` with `nsenter` mount propagation).
  - Hardened `Main.kt` `UiAutomationConnection` reflection fallbacks and added `DisplayManagerGlobal.getDisplayInfo` lookup on API 31+ ahead of deprecated `Display.getRealSize`.
- **iOS 16+ Physical Device Support (`oxium-ios`):**
  - Added Xcode 15+ CoreDevice (`xcrun devicectl`) support for physical iOS devices: discovery, APK/IPA install, launch, terminate, `iproxy` USB port forwarding, and `ensure_xctest_daemon_running_on_device`, plus `IOS_MIN_SUPPORTED_MAJOR = 16` floor validation.
- **iOS XCTest Daemon Parity (`agents/ios-daemon`):**
  - Implemented `clear_text`, `clear_first` in `type_text`, `press_back` (navigation bar back button with left-edge pop gesture fallback), `OP_SET_RECORD_MODE` touch recording, and `UIWindowScene.screen.bounds` display sizing.

## [0.1.1] - 2026-12-13

### Changed

- **Rust Core & Runtime Floor:**
  - Upgraded Cargo workspace to `resolver = "3"` and `rust-version = "1.100"` across all crates.
  - Upgraded core networking and runtime dependencies (`tokio 1.54.2`, `rustls 0.23.49`, `indexmap 2.15.0`, `mio 1.2.6`, `socket2 0.6.7`).

## [0.1.0] - 2026-12-11

### Added

- **Binary Wire Protocol & Contiguous UI Arena (`oxium-protocol`):**
  - 16-byte Little-Endian multiplexed `FrameHeader` (`0x4F58`) with LZ4 payload compression, 48-byte `FlatUiNode` UI arena (`OXUI`), `XXH3` 64-bit structural quiescence hashing, modal-aware hit-testing, and pure-Rust PNG screenshot rendering.
- **Embedded Rust MITM Proxy, WireMock & WebSocket Engine (`oxium-netmock`):**
  - Dynamic ECDSA P-256 Root CA and cached per-host TLS leaf certificate minting (`rcgen` + `rustls`).
  - HTTP/HTTPS `CONNECT` MITM proxy (`hyper` 1.x) with WireMock `mappings/*.json` + `__files/*` compatibility, stateful response sequences (`503 -> 200`), `passthrough_hosts` raw TCP tunneling, `hybrid` upstream forwarding, and `hermetic` leak blocking (`HTTP 599`).
  - `ws://` and `wss://` WebSocket server-push mock channels (`net.ws(...).push_json(...)`), auto-reply rules, upstream relaying, and auto-retrying `expect(ws)` assertions.
- **Mobile Transports & Native Micro-Daemons (`oxium-adb`, `oxium-ios`, `agents/*`):**
  - Pure-Rust async ADB smart-socket & binary `SYNC` (`STAT`, `SEND`, `RECV`) client, Kotlin `app_process` (`UID 2000`) Android daemon, and Swift `XCTest` iOS daemon supporting atomic gestures (`tap`, `double_tap`, `long_press`, `swipe`, `scroll_until_visible`, `type_text`, `clear_text`, `press_back`), app lifecycle (`install`, `launch`, `terminate`, `clear_state`, `open_deep_link`), and native `.mp4` screen recording.
- **Core Session Engine, Recorder, Flight Recorder & MCP Server (`oxium-core`, `oxium-recorder`, `oxium-reporter`, `oxium-mcp`):**
  - Cross-process `DevicePool` parallel sharding, `oxium.toml` config loader, 3-frame UI quiescence loop, and built-in `VirtualLoopback` target.
  - Causal UI + MITM recorder emitting Python (`pytest`) and TypeScript (`Vitest`) specs + WireMock stubs.
  - In-RAM flight-recorder ring buffer flushing offline HTML Trace & Frame-Scrubber Viewer, Perfetto traces, HAR 1.2, JUnit XML, and PNG/MP4 artifacts on failure.
  - Built-in JSON-RPC 2.0 `stdio` MCP server (`oxium mcp`) for agentic spec authoring.
- **Python & TypeScript SDKs + CLI (`oxium-py`, `oxium-node`, `oxium-cli`):**
  - Zero-logic `PyO3` (`abi3-py310`) Python SDK + `pytest11` plugin, `napi-rs` TypeScript (`Vitest`) SDK, Rust-backed `expect(...)` engine, and `oxium` CLI (`doctor`, `run`, `record`, `mock-verify`, `ca-export`, `android-netsec`, `report`, `mcp`).

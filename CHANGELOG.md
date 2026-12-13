# Changelog

All notable changes to **Oxium** will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.2.2] - 2026-12-13

### Changed

- Synchronized release tag `v0.2.2` across GitHub Releases (Linux & macOS CLI tarballs), `crates.io`, `npm`, and `PyPI` with all v0.2.1 Android bootstrap, OEM `rootInActiveWindow` fallback, teardown cleanup, and npm native addon packaging fixes.

## [0.2.1] - 2026-12-13

### Fixed

- **npm Native Addon Packaging (`packages/oxium`, `.github/workflows/publish-registries.yml`):**
  - Updated `loadNativeAddon()` in `packages/oxium/src/index.ts` to resolve prebuilt platform-specific addons (`native/oxium.<platform>-<arch>.node`) and `OXIUM_NODE_ADDON_PATH` before falling back to local dev build paths.
  - Added `"native"` to `packages/oxium/package.json` `files` and added `packages/oxium/.npmignore` so prebuilt `native/*.node` binaries are included in published npm tarballs despite root `.gitignore`.
  - Added `build-npm-native` (`ubuntu-latest` + `macos-latest`) to `publish-registries.yml` so release publishes automatically build, strip, and stage native Node.js addons into `oxium` on npm.
- **Zero-Config Android `app_process` Daemon Bootstrap (`oxium-core`, `oxium-adb`, `agents/android-daemon`):**
  - Updated `agents/android-daemon/build.sh` to compile with `kotlinc -include-runtime` before `d8` so `oxium-agent.dex` is self-contained and no longer crashes with `NoClassDefFoundError: kotlin.jvm.internal.Intrinsics` under `app_process`.
  - Embedded `crates/oxium-core/assets/oxium-agent.dex` into `oxium-core` as the built-in fallback so isolated `pip install oxium`, `npm install oxium`, and `crates.io` installs auto-push the Android daemon with zero configuration.
  - Fixed `AdbClient::ensure_agent_daemon_running` to detach the daemon using `setsid env` (with `nohup env` fallback) + `sleep 0.3`, resolving both `nohup: exec CLASSPATH=...: No such file or directory` and legacy ADB `shell:` PTY `SIGHUP` termination.
  - Caught `EOFException` and `IOException` in `Main.kt` `handleClient` so clean client disconnects keep the on-device daemon resident across sessions instead of triggering `SIGKILL` via `RuntimeInit`.
  - Fixed `OxiumSession::drop` to synchronously clean up Android `http_proxy` (`:0`) and `adb reverse` tunnels (with a 500ms timeout) when dropped outside an active Tokio runtime (e.g. from synchronous Python/Node tests).
  - Filtered `com.android.systemui` status-bar noise out of Android selector-failure diagnostics so failures report visible app `test_ids` and accessibility labels.
  - Added a `uiAuto.rootInActiveWindow` fallback in `Main.kt` `captureLiveSnapshot` when OEM ROMs (e.g. OxygenOS/OneUI) temporarily return no application window in `uiAuto.windows` after dialog dismissal.

## [0.2.0] - 2026-12-13

### Added

- **Android API 28–36+ Hardening & API 34+ MITM System CA Trust (`oxium-adb`, `agents/android-daemon`):**
  - Enforced `--min-api 28` in `agents/android-daemon/build.sh` and added `ANDROID_MIN_SUPPORTED_API` (`28`), `ANDROID_MAX_TESTED_API` (`36`), `AdbError::UnsupportedApiLevel`, and `AdbClient::device_sdk_int`.
  - Added `AdbClient::install_system_mitm_ca` and `build_system_ca_install_script` supporting tmpfs system CA overlays on rooted / `userdebug` emulators for both API 28–33 (`/system/etc/security/cacerts`) and API 34+ Conscrypt APEX (`/apex/com.android.conscrypt/cacerts` with `nsenter` mount propagation).
  - Hardened `Main.kt` `UiAutomationConnection` reflection with accessibility and constructor/`connect` signature fallbacks, and added `DisplayManagerGlobal.getDisplayInfo` (`logicalWidth`/`logicalHeight`) lookup on API 31+ ahead of deprecated `Display.getRealSize`.
- **iOS 16+ Physical Device Support (`oxium-ios`):**
  - Added Xcode 15+ CoreDevice (`xcrun devicectl`) support: `list_physical_devices`, `resolve_physical_device`, `install_app_on_device`, `launch_app_on_device`, `terminate_app_on_device`, `start_usb_port_forward` (`iproxy` USB tunnel), and `ensure_xctest_daemon_running_on_device` (`-destination platform=iOS,id=<udid>`).
  - Added `IOS_MIN_SUPPORTED_MAJOR` (`16`) and `validate_ios_version` / `parse_ios_major_version` floor validation.
- **iOS XCTest Daemon Parity & Newer SDK Hygiene (`agents/ios-daemon`):**
  - Implemented `clear_text`, `clear_first` in `type_text`, and `press_back` (navigation bar back button with interactive left-edge pop gesture fallback) in `OxiumDaemonServer.swift`.
  - Implemented live `OP_SET_RECORD_MODE` hierarchy-diff polling emitting `OP_EVENT_TOUCH_CAPTURED` (`0x0100`) stream frames over active `NWConnection` clients.
  - Added `UIWindowScene.screen.bounds` lookup before falling back to `UIScreen.main` for newer iOS SDK compatibility.
- **Documentation & Site:**
  - Published the official **Supported Platform Matrix** (Android API 28 floor, CI-tested API 30/33/34/35/36; iOS 16 floor, CI-tested latest 3 major iOS versions) in `README.md`, `docs/overview.md`, and the Astro Starlight landing page (`site/src/pages/index.astro`).
- **Modularized CI & Release Workflows (`.github/actions/*`, `.github/workflows/*`):**
  - Extracted shared composite actions (`setup-rust`, `setup-python`, `setup-node`) with Cargo caching and pinned action SHAs across `ci.yml`, `docs.yml`, `release.yml`, and `publish-registries.yml`.
  - Split monolithic `ci.yml` into parallel jobs (`hygiene`, `rust-core`, `python-sdk`, `node-sdk`, and macOS `ios-daemon` Swift package build) with PR concurrency cancellation, per-job `timeout-minutes`, least-privilege `permissions: {}`, and `persist-credentials: false`.

## [0.1.1] - 2026-12-13

### Changed

- **Rust Core & Workspace Dependencies:**
  - Upgraded Cargo workspace to `resolver = "3"` with `rust-version = "1.100"` across all crates and updated `README.md` / `docs/` badges and prerequisites from `Rust 2024` (`1.85+`) to `Rust 1.100+`.
  - Bumped Rust, Node.js, and CI workflow dependencies (`rustls` `0.23.49`, `tokio` `1.54.2`, `indexmap` `2.15.0`, `mio` `1.2.6`, `socket2` `0.6.7`, `tracing-core` `0.1.37`, `tracing-attributes` `0.1.32`, `postcss` `8.5.35`, Python `3.14`, Node `lts/*`, and pinned GitHub Actions).
- **`crates.io` Registry & Multi-Registry Publishing:**
  - Added `documentation = "https://docs.rs/<crate>"` metadata across all 10 published `oxium-*` crates, live `crates.io` / `docs.rs` / `npm` badges, and `cargo install oxium-cli` / `cargo add oxium-sdk` quickstart instructions.
  - Updated `publish-registries.yml`, `scripts/publish-registries.sh`, and `scripts/check-version.sh` to check exact crate/npm versions (`/api/v1/crates/<crate>/<version>`, `npm view oxium@<version>`) and enforce internal `[workspace.dependencies]` version synchronization.

## [0.1.0] - 2026-12-11

### Added

- **Binary Wire Protocol & Contiguous UI Arena (`oxium-protocol`):**
  - 16-byte Little-Endian multiplexed `FrameHeader` (`0x4F58` `"OX"`) with LZ4 payload compression and 16 MiB payload bounds enforcement.
  - 48-byte `FlatUiNode` cache-line-dense UI snapshot (`OXUI`), interned `StringPool`, `XXH3` 64-bit structural quiescence hashing, modal-aware hit-testing, and pure-Rust wireframe PNG screenshot rendering (`Opcode::CaptureScreenshot`).
- **Embedded Rust MITM Proxy, WireMock & WebSocket Engine (`oxium-netmock`):**
  - Dynamic ECDSA P-256 Root CA and per-host cached TLS leaf certificate generation (`rcgen` + `rustls`).
  - HTTP & HTTPS `CONNECT` MITM proxy (`hyper` 1.x) with WireMock `mappings/*.json` + `__files/*` compatibility, stateful response sequences (`503 -> 200`), per-device port isolation, and Hermetic CI leak blocking (`599`).
  - Full `ws://` and `wss://` (`CONNECT` TLS MITM) WebSocket support: deterministic server-push mock channels (`net.ws(...).push_json(...)`), auto-reply rules, bidirectional upstream relaying, zero HTTP `in_flight` quiescence interference, and auto-retrying `expect(ws)` assertions.
  - Transparent `passthrough_hosts` raw TCP tunneling (`*.domain.tld` wildcard & exact host) for cert-pinned third-party SDKs, plus `Hybrid` HTTPS upstream TLS forwarding.
- **Mobile Transports & Native Micro-Daemons (`oxium-adb`, `oxium-ios`, `agents/*`):**
  - Pure-Rust async ADB smart-socket (`127.0.0.1:5037`) & binary `SYNC` (`STAT`, `SEND`, `RECV`) client with `0ms` warm-check DEX push, auto-spawned `app_process` (`UID 2000`), APK installation (`pm install -r -g`), app lifecycle (`launch`, `terminate`, `clear_state`, `open_deep_link`), native H.264 `screenrecord` `.mp4` pull, clean proxy teardown on `Drop`, and `network_security_config.xml` generation (`oxium android-netsec`).
  - Complete Android Kotlin `app_process` micro-daemon (`Main.kt`) and iOS Swift `XCTest` micro-daemon (`OxiumDaemonServer.swift`) implementing dynamic display resolution, LZ4 size-prepended decompression, `OP_EXECUTE_ACTION` 3-frame quiescence + gesture synthesis (`tap`, `double_tap`, `long_press`, `swipe`, `scroll_until_visible`, `type_text`, `clear_text`, `press_back`, `expect`), and live `AccessibilityEvent` touch recording (`OP_EVENT_TOUCH_CAPTURED`).
  - iOS `simctl` + `xcodebuild test-without-building` manager with silent Simulator keychain Root CA provisioning, `SIMCTL_CHILD_HTTP_PROXY` launch injection, deep links (`openurl`), and `recordVideo` `.mp4` capture.
- **Core Session Engine, Multi-Device Pool & Virtual Loopback (`oxium-core`, `oxium-sdk`):**
  - Cross-process + in-process `DevicePool` lease coordinator (`pytest-xdist` & `Vitest` multi-worker safe) with automatic stale-PID lock reclamation and per-device isolated sockets/ports.
  - Declarative `oxium.toml` configuration loader, multiplexed async `AgentConnection`, 3-frame `XXH3` UI quiescence action state machine, network-idle synchronization, and built-in `VirtualLoopback` mobile target.
- **Causal UI + Network Recorder (`oxium-recorder`):**
  - Monotonic timeline correlator merging raw touch hit-tests with intercepted MITM HTTP(S) exchanges into replayable Python (`pytest`) and TypeScript (`Vitest`) specs (`--lang py|ts`) and sanitized WireMock JSON mappings.
- **Zero-Overhead Flight Recorder & Multi-Reporter (`oxium-reporter`):**
  - Bounded in-RAM frame ring buffer (`0` disk writes when tests pass under `on-failure`) flushing PNG failure screenshots, native `.mp4` video + ring-buffer frames, Google Perfetto traces (`trace.perfetto.json`), redacted HAR 1.2 archives, UI hierarchy dumps, JUnit XML (with CI attachments), GitHub Actions summaries, and a single-file offline HTML Trace & Frame-Scrubber Viewer (`reports/index.html`).
- **Agentic Spec Authoring MCP Server (`oxium-mcp` / `oxium mcp`):**
  - Built-in JSON-RPC 2.0 `stdio` MCP server exposing 10 agentic tools (including `oxium_ws_control` and `oxium_app_lifecycle`) and 3 live resources for zero-hallucination AI test authoring and self-healing.
- **Zero-Logic Python & TypeScript SDKs + Rust `expect(...)` Engine (`oxium-py`, `oxium-node`, `oxium-cli`):**
  - Rust-backed auto-retrying UI, WireMock, and WebSocket `expect(...)` assertions, plus `scroll_until_visible`, `double_tap`, `press_back`, `open_deep_link` (custom URI schemes, Universal/App Links, and Expo `exp://.../--/...`), and `clear_state`.
  - `PyO3` (`abi3-py310`) GIL-detaching Python SDK (`pypi.org/project/oxium`) + `pytest11` plugin (`app` & `net` fixtures).
  - `napi-rs` asynchronous Node.js native addon (`crates/oxium-node`) + strongly typed TypeScript (`Vitest`) SDK (`npmjs.com/package/oxium`).
  - `oxium` CLI (`doctor`, `run --runner auto|pytest|vitest`, `record --lang py|ts`, `mock-verify`, `ca-export`, `android-netsec`, `report`, `mcp`).

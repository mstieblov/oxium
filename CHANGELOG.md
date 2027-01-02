# Changelog

All notable framework changes to **Oxium** are documented here.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [1.4.0] - 2027-01-02

### Added
- **Android Automotive OS (AAOS) support (API 28+):**
  - **Multi-display input routing (`oxium-protocol`, `oxium-core`, `agents/android-daemon`):** Added optional `display_id: Option<i32>` on `ActionRequest`, `OxiumSession::set_active_display` / `active_display`, and reflective `InputEvent.setDisplayId(Int)` (API 29+) in the Kotlin Android daemon, routing all touch, swipe, pinch, key, stylus, hover, and rotary events through `injectEvent`.
  - **Automotive form-factor detection (`agents/android-daemon`):** Emits `"form_factor": "automotive"` in `buildDeviceInfoJson` when `ro.build.characteristics` contains `automotive`.
  - **Car service helpers (`oxium-adb`, `oxium-core`):** Added validated, shell-injection-safe `car_emulate_driving_state` (`parked`, `idling`, `drive`, `moving`, `reverse`), `car_inject_rotary` (clamped `1..=50`), and `car_get_distraction_optimized_activities`.
  - **First-class Kotlin & Java APIs (`oxium-jvm`, `packages/oxium-jvm`, `packages/oxium-kotlin`):** Added `DrivingState`, `onDisplay(displayId) { ... }`, `setDrivingState`, `carRotary`, `rotaryScroll`, `distractionOptimizedActivitiesJson`, plus corresponding Java methods on `AppDriver` / `NativeSession`.
  - **Documentation & site:** Added [Android Automotive OS (AAOS)](docs/device-controls/android-automotive.mdx), updated the Supported Platforms matrix, `platforms.astro`, and `mobile-daemon-internals` skill.

### Fixed
- **Site hero & install version drift (`site/src/pages/index.astro`, `README.md`, `site/src/lib/llms.ts`):** The hero release pill now reads directly from `VERSION` instead of lagging behind `CHANGELOG.md`, and the Java/Kotlin Gradle install snippets dynamically interpolate `VERSION` instead of hardcoding `1.2.0`.

## [1.3.0] - 2026-12-31

### Fixed
- **Windows NetMock CA lock reliability (`oxium-netmock`):** Retried transient Windows `PermissionDenied` errors on the persisted Root CA lock file.

### Added
- **Showcase apps & CI:** Added Android & iOS showcase apps, Page Object Model (POM) suite, CI workflow updates, persisted `MitmCa`, and the `FlatUiNode` deep-dive blog post on `oxium.net`.

## [1.2.0] - 2026-12-31

### Added
- **Expanded MCP server (`oxium-mcp`, `17` → `21` tools; `core` stays lean at `13`, `--read-only` expanded `7` → `9`):**
  - `oxium_list_devices` (read-only) — discovers Android ADB devices, iOS Simulators, physical iOS devices, and virtual loopback.
  - `oxium_network_expect` (read-only) — exposes `OxiumSession::expect_network` (`stub_called`, `endpoint_called`, `no_unmocked_requests`, `ws_connected`, `ws_received_text`, `ws_received_json`, `ws_closed`) and `wait_quiescence`.
  - `oxium_grpc_control` — manages `GrpcHub` channels (`register`, `push_base64`, `status`, `close`, `frames`).
  - `oxium_record_control` — exposes `start_recording`, `stop_recording`, and `take_recorded_touches`.
- **Expanded existing MCP tools:**
  - `oxium_session_connect`: optional Android `abstract_socket` override.
  - `oxium_inspect_ui`: optional `display_id` for multi-display / foldable capture.
  - `oxium_app_lifecycle`: optional `args` array for `launch` (`launch_app_with_args`).
  - `oxium_network_inspect`: `include_grpc`, `in_flight_count`, `in_flight_urls`, and optional `stub_id` call count.
  - `oxium_network_stub`: full `WireMockRequestPattern` / `WireMockResponseDef` support (`url`, `url_pattern`, `url_path_pattern`, `headers`, `query_parameters`, `body_patterns`, `graphql`, `grpc`, `priority`, `body_file_name`, response `headers` and `grpc`).
  - `oxium_ws_control`: `push_binary` (base64), `add_auto_reply`, and `status` (connection counts + redacted received texts).
  - `oxium_network_conditions`: `set_mode`, `add_passthrough_host`, `add_idle_ignore_url`, and sandboxed `load_wiremock_dir`.
  - `oxium_device_control`: Android `agent_logcat_tail` (redacted, capped at 500 lines).

### Security
- **Android shell injection fix (`oxium-adb`):** Added POSIX `shell_single_quote` and rejected `..` / NUL bytes in `add_media`, `start_screen_recording`, and `stop_and_pull_screen_recording`.
- **iOS container traversal fix (`oxium-ios`):** Added `resolve_container_rel_path` rejecting `..`, absolute roots, NUL bytes, and symlink escapes in `push_file` and `pull_file`.
- **MCP framing, bounds, validation & redaction (`oxium-mcp`):** Bounded `Content-Length` secondary header reads, JSON-RPC `-32602` on missing `params.name`, capped `limit` (`<= 500`), `max_body_bytes` (`<= 1 MiB`), `timeout_ms`, stub `sequence` length, and `multi_touch_gesture` strokes/points; validated HTTP `status` (`100..=599`), `set_font_scale`, `set_location`, and `frame_stats` `stats_op`; expanded secret redaction to camelCase/hyphen/underscore normalized keys, URL query parameters, and `application/x-www-form-urlencoded` bodies.

### Fixed
- **`render_single_step_dsl` (`oxium-mcp`):** Preserves selector casing and emits snake_case method names for `ClipboardAction` and `NodeAction`.

## [1.1.1] - 2026-12-28

### Added
- **Agent plugin bundle (`plugins/oxium/`):** Packaged `.claude-plugin/plugin.json`, `.mcp.json`, `skills/oxium-spec-writer/SKILL.md`, and install/pairing docs for Antigravity, Claude Code, and Codex.
- **Android CLI & Device Streaming docs:** Documented targeting `android device remote` ADB-over-SSL serials (`localhost:<port>`) in `docs/platforms.mdx`, pairing Android CLI with `oxium mcp`, fetching `developer.android.com/*.md` docs to save tokens, and protecting `tests/` files with harness hooks in `docs/mcp/security-and-multi-mcp.md` and `.agents/skills/oxium-spec-writer/SKILL.md`.
- **Unit test for remote serial socket sanitization:** Added coverage in `oxium-core` confirming `localhost:<port>` serials sanitize cleanly to `oxium_agent_localhost_<port>`.
- **TODO tracker (`TODO.md`):** Tracked evaluating experimental Android Lightbuild YAML support once it stabilizes.

### Fixed
- **`McpProfile` doc comment (`oxium-mcp`):** Updated stale `15` / `11` tool counts to match the actual `17` / `13` tools.

## [1.1.0] - 2026-12-27

### Added
- **Android launch extras (`oxium-adb`, `oxium-core`, `oxium-py`):** Added `[app.android].launch_args` and optional `args=` parameter on `app.launch(app_id=None, *, args=None)` / `NativeSession.launch_app(...)` (dispatches via `am start -S -W` when args are supplied, keeping `monkey` when empty).
- **Python `oxium.__version__`:** Exposed `__version__` via `importlib.metadata.version("oxium")` (with `"0.0.0"` fallback) and added it to `__all__`.
- **`oxium.toml` unknown-key warnings:** Startup warnings on `stderr` for unrecognized top-level or `[app]` keys, with hints such as `[android]` → `[app.android]` and `[ios]` → `[app.ios]`.
- **Jetpack Compose `Dialog`/`ModalBottomSheet` hint:** When a `TestId` selector times out with `0` matches while visible app labels/IDs are present, appends a hint suggesting `semantics { testTagsAsResourceId = true }`.

### Fixed
- **Android explicit serial socket isolation (`oxium-core`):** Passing `--oxium-device` / `serial_or_addr` now resolves `"oxium_agent"` to `oxium_agent_<sanitized_serial>` (matching auto-discovery) instead of literal `localabstract:oxium_agent`.
- **Android stale daemon replacement:** Always replaces any stale or differently-named `dev.oxium.agent.Main` holding `UiAutomation` when the warm socket probe fails.
- **Connect & timeout diagnostics:** Appends bounded `logcat` lines (`oxium|UiAutomation|AndroidRuntime|adbd`) on bootstrap `closed` timeouts (falling back to `AgentBootstrapTimeout`), and distinguishes `matched 0 nodes (not found)`, `matched 1 node, timed out waiting for quiescence/actionable state`, and `matched N nodes (ambiguous)` across Rust, Android, and iOS.

### Changed
- **Docs & site:** Documented Android per-device socket naming, automatic stale-daemon replacement, expected empty `adb forward --list`, and iOS per-simulator TCP port isolation.

## [1.0.0] - 2026-12-27

### Added
- **gRPC & gRPC-Web mocking (`oxium-netmock`):** Native HTTP/2 (`h2` & `h2c`), binary gRPC-Web, and chunked gRPC-Web-Text framing, canonical status codes (`0..=16`), `grpc-timeout` parsing, bounded protobuf string-field matching, RFC 9110 trailer validation, and interactive streaming via `GrpcHub` / `GrpcMockChannel`.
- **Android clipboard RPCs:** Added `IClipboard` daemon support for `get_clipboard` / `set_clipboard` on Android, plus stateful virtual clipboard fallback.
- **Documentation & site redesign:** Dedicated sidebar guides for **WebSocket Mocking**, **gRPC & gRPC-Web Mocking**, and **GraphQL Mocking**, updated `llms.txt` index, animated **Architecture & Platform Flow** diagram with SDK tier and pulsing `oxium core` mechanism, full-width HTML **Flight & Trace Report** preview, enlarged language icons with official Devicon Java SVG, and mobile drawer layout fix.

### Fixed
- **JVM `SequenceBuilder`:** Emits `responseSequence` properly for multi-step retry mocks (`503 -> 200`).
- **gRPC hardening:** UTF-8-safe `parse_grpc_timeout` and error truncation, bounded body collection, chunked `grpc-web-text` decoding, H2 response hop-by-hop stripping, guaranteed `GrpcMockChannel::Close` delivery, strict RFC 9110 trailer validation, and consistent base64 request body capture.

## [0.11.1] - 2026-12-26

### Added

- **Docker / GHCR multi-arch Alpine CLI image (`ghcr.io/mstieblov/oxium`):**
  - Added [`Dockerfile`](Dockerfile), [`.dockerignore`](.dockerignore), and the `publish-docker` job in `.github/workflows/release.yml` packaging the prebuilt static `musl` `oxium` CLI binaries (`linux/amd64`, `linux/arm64`) with BuildKit OCI provenance and SBOM attestations (`#59`).
  - Updated installation, CI, and registry documentation, plus site links (`Footer`, hero registries, `llms.txt`) and `README.md` CLI help & collapsed NetMock section (`#59`).

## [0.11.0] - 2026-12-26

### Added

- **CLI `help` usage examples (`oxium-cli`):**
  - Enabled `arg_required_else_help = true` so bare `oxium` prints help instead of an error.
  - Added an `Examples:` usage block covering every subcommand in `oxium help` / `oxium --help`, with unit tests verifying all commands appear in help output.
- **GraphQL & `matchesJsonPath` support (`oxium-netmock`):**
  - Added `crates/oxium-netmock/src/graphql.rs` with a bounded, panic-free GraphQL lexer/parser (spec-aligned BOM/whitespace/comma/comment/string/block-string handling, fragments, directives, aliases, shorthand queries, and Section 6.1 unique `GetOperation` selection).
  - Added `GraphQlMatcher` on `WireMockRequestPattern.graphql` supporting `POST` JSON (single & batched), `POST application/graphql`, and `GET` query params, plus `graphql-transport-ws` frame parse/build helpers.
  - Added bounded `matchesJsonPath` on `ValueMatcher` (`$`, dot/bracket keys, array index/wildcard with fan-out cap, existence, `==`/`!=` literal comparisons with strict RHS validation).
  - Documented `graphql` and `matchesJsonPath` matching in `docs/guides/wiremock-matching-reference.md`.
- **Declarative network condition simulations in `oxium.toml` (`oxium-netmock`, `oxium-core`):**
  - Added `[network].conditions_preset` (`normal`, `offline`, `edge`, `slow_3g`, `fast_3g`, `lossy`) and `[network.conditions]` field overrides (`offline`, `latency_ms`, `download_kbps`, `upload_kbps`, `packet_loss_percent` clamped to `0..=100`).
  - Added `WireMockStore::set_default_conditions` so suite-wide baseline conditions persist across `reset_test_scope` while per-test overrides automatically revert after each test.
  - Updated `docs/configuration-and-cli.md` and `docs/device-controls/network-conditions.mdx`.

### Fixed

- **Docs & site layout (`docs/`, `site/`):**
  - Documented missing `oxium.toml` fields (`quiescence_mode`, `visual_settle_cap_ms`, `agent_dex_path`, `xctestrun_path`, `artifacts_on_failure`, `ring_buffer_video_secs`), fixed the `redact_headers` default, added Quiescence/Network mode description tables, and aligned CLI flags (`#57`).
  - Widened the Starlight docs content column (`--sl-content-width: 64rem`) and replaced `overflow: hidden` with `overflow-x: auto` on markdown tables so wide tables no longer clip (`#57`).

## [0.10.1] - 2026-12-26

### Fixed

- **Scoped Windows npm packages (`@oxium-rs/win32-x64-msvc`, `@oxium-rs/win32-arm64-msvc`):**
  - Renamed the two Windows native addon packages from `oxium-win32-*` to `@oxium-rs/win32-*` to bypass npmjs.org's unscoped package-name spam filter (`403 Package name triggered spam detection`).
  - Updated `packages/oxium/src/index.ts`, `packages/oxium/tests/oxium.e2e.test.ts`, `scripts/check-version.sh`, `scripts/publish-registries.sh`, and `.github/workflows/publish-registries.yml` to resolve platform package names dynamically from each manifest.
  - Includes the `cargo-zigbuild` `linux-*-musl` `oxium-node` fix (`#52`) so the `v0.10.1` GitHub Release attaches all 8 CLI archives, 8 `.node` addons, and 8 PyPI wheels.

## [0.10.0] - 2026-12-26

### Added

- **Per-platform npm `optionalDependencies` & README (`packages/oxium`):**
  - Added `packages/oxium/README.md` for npmjs.com documentation.
  - Split prebuilt native `.node` addons into 8 unscoped per-platform packages under `packages/oxium/npm/<triple>/package.json`: `oxium-linux-x64-gnu`, `oxium-linux-arm64-gnu`, `oxium-linux-x64-musl`, `oxium-linux-arm64-musl`, `oxium-darwin-arm64`, `oxium-darwin-x64`, `oxium-win32-x64-msvc`, and `oxium-win32-arm64-msvc`.
  - Removed `native/` from the main `oxium` tarball (**13.9 kB compressed / 74.9 kB unpacked**).
  - Added hardened `isMusl()` detection (`process.report.getReport()` in `try/catch` + `/etc/alpine-release` fallback) and `require("oxium-<triple>")` loading in `packages/oxium/src/index.ts`.
  - Updated `scripts/check-version.sh` to enforce version sync and exact key parity across all 8 platform manifests and `optionalDependencies`.
- **Multi-arch releases & Windows support (Android & virtual devices):**
  - **CLI (8 targets):** Linux `x86_64`/`arm64` (`gnu` + `musl` via `musl-tools`), macOS `arm64`/`x86_64`, Windows `x86_64`/`arm64` (`.zip`).
  - **PyPI wheels (8 targets + sdist):** Linux `x86_64`/`arm64` (`manylinux` + `musllinux` via `maturin --zig`), macOS `arm64`/`x86_64`, Windows `x86_64`/`arm64` (`pyo3/generate-import-lib`).
  - **npm `.node` addons (8 targets):** all 4 OS/arch pairs including `linux-x64-musl` and `linux-arm64-musl` (`RUSTFLAGS="-C target-feature=-crt-static"` with explicit `musl-gcc` linker).
  - Added `#[cfg(windows)]` PID liveness check via strict CSV column matching on `tasklist` (`oxium-core/src/pool.rs`).
  - Added Windows binary resolution for `vitest.cmd` (avoiding `\\?\` verbatim paths), `npx.cmd`, and `.venv/Scripts/pytest.exe` (`oxium-cli/src/main.rs`).
  - Updated `.github/actions/setup-python/action.yml` for `.venv/Scripts/python.exe` on Windows and added a `windows-android` CI job in `.github/workflows/ci.yml`.
- **Docs:** Committed `docs/superpowers/plans/2026-12-20-hybrid-quiescence.md`.

## [0.9.0] - 2026-12-25

### Added

- **iOS `XCTest` Daemon Parity (`agents/ios-daemon`, `oxium-protocol`, `oxium-core`):**
  - Added opcodes `GlobalAction (0x0021)` (`home` / `back`), `FindFocus (0x0023)`, `SetRotation (0x0026)`, `ListDisplays (0x0029)` (`XCUIScreen.screens`), `GetRotation (0x002A)` (`XCUIDevice.orientation`), `GetAppState (0x002B)` (`XCUIApplication.state`), `SetAppearance (0x002C)` (`XCUIDevice.appearance`, iOS 15+), and `ResetPermission (0x002D)` (`XCUIApplication.resetAuthorizationStatus(for:)`).
  - Added `drag_to` (Swift 6 `Sendable`-safe destination resolution), `press_key` (`home`, `volume_up`, `volume_down`, `back`, `enter`), `press_key_combo` (`XCUIElement.typeKey(_:modifierFlags:)`), `clipboard_action` (edit-menu `Copy`/`Cut`/`Paste` with `typeKey` and `UIPasteboard` fallback), and `pickerWheel` matching in `set_value`.
  - Fixed `set_value` slider lookup to match by `target.testId` / `target.label` instead of blindly selecting `app.sliders.firstMatch`.
  - Expanded `hide_keyboard` button matching (`Done`, `return`, `Search`, `Go`, `Send`, `Next`, `Dismiss`, `Hide keyboard`).
  - Wired `OxiumSession::set_orientation`, `get_orientation`, `get_app_state`, `set_appearance`, `reset_permissions`, and `send_to_background` to the iOS daemon RPCs (with Simulator `simctl` fallbacks where applicable).
  - Updated Platform Support Matrix, protocol reference, and device-control docs with verified `XCTest` capabilities and explicit limitations.

- **Android `UiAutomation` Remaining Gaps (`agents/android-daemon`, `oxium-protocol`, `oxium-core`):**
  - Added optional `display_id` targeting to `OP_CAPTURE_ARENA` (`OxiumSession::capture_arena_for_display`) using `UiAutomation.getWindowsOnAllDisplays()` on API 30+.
  - Added `wait_for_animations: bool` (default `false`) to `ActionRequest` and threaded it into `UiAutomation.injectInputEvent(event, sync, waitForAnimations)` (API 33+ reflection fallback) via `ThreadLocal` in `Main.kt`.
  - Rebuilt and synced `crates/oxium-core/assets/oxium-agent.dex`.

## [0.8.1] - 2026-12-25

### Added

- **Release cut including MCP `UiAutomation` parity (`#48`):**
  - Published release tag aligned with `main` containing both `#46` (`UiAutomation` parity across `oxium-protocol`, `agents/android-daemon`, `oxium-core`, `oxium-adb`, `oxium-py`, `python/oxium`) and `#48` (all 9 new `oxium_act` actions, all 12 new `oxium_device_control` ops, and hardened docs/API-level bounds).

## [0.8.0] - 2026-12-25

### Added

- **Full `android.app.UiAutomation` & `AccessibilityNodeInfo` Parity (`oxium-protocol`, `agents/android-daemon`, `oxium-core`, `oxium-adb`, `oxium-py`, `python/oxium`):**
  - Added binary opcodes `GlobalAction (0x0021)`, `ClearCache (0x0022)`, `FindFocus (0x0023)`, `SetServiceConfig (0x0024)`, `WaitForIdle (0x0025)`, `SetRotation (0x0026)`, `FrameStats (0x0027)`, `ExecuteAndWaitEvent (0x0028)`, `ListDisplays (0x0029)`, and unsolicited `EventAccessibility (0x0103)` while keeping `FrameHeader` (`16B`) and `FlatUiNode` (`48B`) layouts unchanged.
  - Added Android daemon support for all 10 `GLOBAL_ACTION_*` constants, `clearCache()` (API 33+), `findFocus`, dynamic `setServiceInfo` + event streaming, `waitForIdle`, `setRotation` (freeze/unfreeze), window animation/content frame stats, `executeAndWaitForEvent` (with timeout & inline error propagation), and `getWindowsOnAllDisplays`.
  - Added `AtomicAction` variants: `GlobalAction`, `PressKeyCombo` (`meta_state`), `MultiTouchGesture`, `StylusTap`, `HoverAt`, `SetSelection`, `ClipboardAction` (`copy`, `cut`, `paste`), `NodeAction` (`expand`, `collapse`, `dismiss`, `select`, `scroll_forward`, `scroll_backward`), and `CustomAction` (by label or numeric ID).
  - Added multi-user / work-profile permission helpers `grant_permission_as_user` and `revoke_permission_as_user` (`pm grant/revoke --user <uid>`).
  - Exposed all new APIs on `NativeSession`, `AppDriver`, `ElementLocator`, `_oxium.pyi`, recorder codegen (`oxium-recorder`), and rebuilt/synced `oxium-agent.dex`.
  - Exposed all 9 new `oxium_act` actions (`global_action`, `press_key_combo`, `multi_touch_gesture`, `stylus_tap`, `hover_at`, `set_selection`, `clipboard_action`, `node_action`, `custom_action`) and all 12 new `oxium_device_control` ops (`perform_global_action`, `clear_cache`, `find_focus`, `set_service_config`, `wait_for_idle`, `set_rotation`, `frame_stats`, `execute_and_wait_for_event`, `take_accessibility_events`, `list_displays`, `grant_permission_as_user`, `revoke_permission_as_user`) in `oxium-mcp`.
  - Updated README, API reference, device-control guides, MCP tools/workflows, Platform Support Matrix, and wire protocol docs with API-level fallbacks and safety bounds.

## [0.7.0] - 2026-12-25

### Added

- **Token-Efficient MCP Server & Batching (`oxium-mcp`, `oxium-cli`):**
  - Added `oxium_act_batch` to execute multiple quiescence-gated `oxium_act` steps in a single tool call, and optional `include_ui: "none" | "diff" | "full"` on both `oxium_act` and `oxium_act_batch` to avoid extra round-trips.
  - Added optional filtering, bounding, and incremental diff parameters to `oxium_inspect_ui`: `only_interactive`, `text_contains`, `limit`, `include_bounds` (default `true`), `since_hash`, and `diff`.
  - Added optional bounding and filtering parameters to `oxium_network_inspect`: `summary_only`, `url_contains`, `method`, `since_mono_ms`, `limit` (default `50`), `max_body_bytes` (default `4096`, `0` = unlimited, UTF-8 safe truncation with explicit `*_truncated` flags), and `include_ws`.
  - Added `oxium mcp --profile <all|core>` (`McpProfile`) so users can expose the 13 core authoring tools (`core`) to reduce per-turn schema overhead while keeping all 17 tools enabled by default (`all`).
  - Added `oxium_session_status` and `oxium_disconnect` tools for inspecting and closing the active session cleanly during manual debugging.
  - Added `--workspace-root <DIR>` host path sandboxing across `config_path`, `write_spec_path`, `write_mocks_dir`, `app_path`, `local_path`, and `baseline_path`.
  - Added `--read-only` mode to expose only the 7 non-mutating session/inspection tools when debugging alongside third-party MCP servers.
  - Added optional `record` (default `true`) on `oxium_act` to skip recording exploratory manual steps.
  - Added `include_code` (defaults to `false` when `write_spec_path` is provided, `true` otherwise) and `include_all_languages` (default `false`) to `oxium_generate_spec` so generated specs written to disk are not redundantly echoed back into LLM context.

### Changed

- **Compact MCP Responses (`oxium-mcp`):**
  - Switched all MCP tool and resource JSON responses from `serde_json::to_string_pretty` to compact `serde_json::to_string`.
  - Omitted `null` string fields, unused `node_idx`, and default booleans (`clickable: false`, `enabled: true`) from `build_compact_llm_ui_digest` while keeping `recommended_selector` and `bounds` intact by default.
  - Removed duplicate enum aliases (`assert_visible`, `assert_not_visible`, `expect_not_checked`) from the `oxium_act` schema while continuing to accept them in `parse_tool_action` for backwards compatibility.
  - Intentionally kept `oxium_screenshot` full-resolution PNG output unchanged to avoid lossy visual regression.

### Fixed

- **MCP Hardening & Redaction (`oxium-mcp`):**
  - Applied `[network].redact_headers` redaction and default bounds to the `oxium://network/exchanges` resource via the shared `format_redacted_exchanges` helper.
  - Redacted sensitive JSON keys (`access_token`, `refresh_token`, `id_token`, `token`, `password`, `passwd`, `secret`, `client_secret`, `api_key`, `apikey`, `authorization`, `cookie`, `set-cookie`, `private_key`, `session_id`, `jwt`, and `_*` suffixes) recursively inside HTTP request/response and WebSocket JSON payloads before truncation.
  - Bounded newline-delimited JSON-RPC frames to `16 MiB`, capped `oxium_act_batch` at `100` steps, ring-buffered `verified_steps` at `500` entries, and eliminated `.unwrap()` calls in non-test code.

## [0.6.0] - 2026-12-24

### Fixed

- **iOS Simulator Swift 6 Build (`agents/ios-daemon`):**
  - Updated `OxiumDaemonServer.onMainThreadSync` to accept `@MainActor () -> T` with `T: Sendable` and `MainActor.assumeIsolated`, marked `resolveMainScreenSize()` `@MainActor`, kept arena builder state inside the main-actor closure, and extracted `Sendable` locals before main-actor dispatch in `performIosGesture`.
  - Resolves Xcode 27.3 / Swift 6 compilation failures (`#RegionIsolation`, `#SendableClosureCaptures`, `sending 'actionObj'`) when building `OxiumIOSDaemon` for iOS Simulator (`arm64` + `x86_64`).
- **IPv6 Host & Port Parsing (`oxium-netmock`):**
  - Added shared `split_host_and_port` and `format_connect_addr` helpers in `oxium-netmock` and reused them across `MitmCa::server_config_for_host`, CONNECT passthrough, HTTP/HTTPS upstream forwarding, and WebSocket matching/relaying so bracketed (`[::1]:8443`) and bare (`::1`) IPv6 authorities are handled correctly.
  - Added regression test `ipv6_host_and_port_parsing_and_ca_leaf_minting`.

### Verified

- End-to-end verification on macOS with **Xcode 27.3 / iOS 27.3 Simulator (`iPhone 18 Pro`)**:
  - Network quiescence matrix across `hermetic`, `hybrid`, and `passthrough` modes (zero-prompt `simctl keychain add-root-cert`, `SIMCTL_CHILD_HTTP_PROXY` injection, SSE/long-poll/WS exclusions, scoped `expect_network`, and live public `wss://echo.websocket.org/` relay using macOS `/etc/ssl/cert.pem`).
  - Live real-app automation against Appium's `UIKitCatalog.app` (`v4.0.5`) via both the Python SDK and `oxium mcp` stdio (`OxiumRunnerUITests.xctest` embedding `OxiumIOSDaemon`: connect, `OXUI` arena inspection with 78 semantic elements, atomic `tap`, `press_back`, `scroll_until_visible`, and PNG screenshots).

## [0.5.3] - 2026-12-24

### Added

- **Network Quiescence Hardening (`oxium-netmock`, `oxium-core`, `oxium-py`):**
  - Added `[network].idle_ignore_urls` (supports `*` wildcards, case-insensitive), `[network].idle_pre_action_ms` (default `1500`), and `[network].idle_post_action_ms` (default `500`) in `oxium.toml`.
  - Added per-test `net.ignore_idle_url(pattern)` (`WireMockStore::add_idle_ignore_url`) cleared automatically on `reset_test_scope()`.
  - Added diagnostic `tracing::warn!` logging listing active in-flight `"METHOD url"` entries when `wait_network_quiescence` hits its cap.

### Fixed

- **Long-Lived Connections & Scoped Network Assertions (`oxium-netmock`, `oxium-core`):**
  - Reused `build_upstream_root_store` in `relay_upstream_ws_upgraded` so real public `wss://` upstreams in `hybrid` and `passthrough` modes load system CA certificates instead of an empty `RootCertStore`, and added `tracing::warn!` diagnostics on upstream WSS TLS/handshake failures.
  - Excluded SSE (`Accept: text/event-stream` and `Content-Type: text/event-stream` responses) and RFC 9110 `Upgrade` + `Connection: upgrade` handshakes from the `in_flight` quiescence counter.
  - Scoped exact-count `expect_network` assertions (`StubCalled { times: Some(n) }` and `EndpointCalled { times: Some(n) }`) to in-flight requests matching that stub/endpoint instead of blocking on unrelated global long-poll requests.

## [0.5.1] - 2026-12-22

### Added

- **MCP v0.5.0 Parity Expansion (`oxium-mcp`, `docs/mcp/tools-and-resources.md`):**
  - Expanded `oxium mcp` from 10 to 14 compact tools: added `oxium_device_control` (permissions, orientation, OS environment, notifications, lock/unlock, battery, connectivity, biometrics, clipboard, keyboard visibility, files/media, and WebView contexts), `oxium_network_conditions` (`offline`, `latency_ms`, `download_kbps`, `upload_kbps`, `packet_loss_percent`), `oxium_query_element`, and `oxium_compare_screenshot`.
  - Extended `oxium_act` with `pinch`, `drag_to`, `set_value`, `tap_at`, `long_press_at`, `swipe_at`, `hide_keyboard`, and optional `ime_action` on `type_text`.
  - Extended `oxium_app_lifecycle` with `uninstall`, `activate`, `send_to_background`, `is_installed`, and `app_state`.
  - Extended `build_compact_llm_ui_digest` to emit `checked`, `focused`, `busy_loading`, and `web_content` flags when `true`.

### Fixed

- **Virtual Loopback No-Element Actions (`oxium-core`):**
  - Added `TapAt`, `LongPressAt`, `SwipeAt`, and `HideKeyboard` to `CandidateEval::SatisfiedNoElement` in `VirtualDeviceController` so coordinate actions and keyboard dismissal succeed without matching a selector.

## [0.5.0] - 2026-12-22

### Added

- **Permissions, Orientation, Files & App Lifecycle (`oxium-protocol`, `oxium-adb`, `oxium-ios`, `oxium-core`, Python & TypeScript SDKs):**
  - Added `[app.android].permissions` and `[app.ios].permissions` in `oxium.toml` (auto-applied on `launch_app` and re-applied after `clear_app_state`).
  - Added `grant_permission`, `revoke_permission`, and `reset_permissions` with cross-platform alias normalization (`camera`, `photos`, `location`, `location_always`, `microphone`, `contacts`, `calendar`, `notifications`).
  - Added `DeviceOrientation` (`set_orientation`, `get_orientation`), `push_file`, `pull_file`, `add_media`, `send_to_background`, `activate`, `uninstall`, `is_installed`, `app_state` (`AppState`), and device metadata getters (`platform`, `os_version`, `screen_width`, `screen_height`, `agent_version`).
- **Hermetic Per-Device Network Conditions (`oxium-netmock`):**
  - Added `NetworkConditions` (`offline`, `latency_ms`, `download_kbps`, `upload_kbps`, `packet_loss_percent`) enforced inside `MitmProxyServer` and automatically cleared on `reset_test_scope()`.
- **OS Environment, Hardware, Biometrics & WebView Discovery:**
  - Added `set_appearance`, `set_font_scale`, `set_locale`, `set_timezone`, `set_location`, `clear_location`, `send_push_notification`, `open_notifications`, `lock`/`unlock`, `set_battery`, `set_connectivity`, `set_biometric_enrolled`, `biometric_match`, `list_contexts` (`@webview_devtools_remote_*`), and `switch_context`.
- **Element Queries, Advanced Gestures, Keyboard, Clipboard & Visual Diff:**
  - Added `query_element` (`info`, `text`, `is_visible`, `is_enabled`, `is_checked`, `count`, `bounds`), `is_keyboard_visible`, `hide_keyboard`, `get_clipboard`, `set_clipboard`, and `compare_screenshot_baseline` (`to_match_screenshot`).
  - Added `ImeAction` and `AtomicAction` variants (`Pinch`, `DragTo`, `SetValue`, `TapAt`, `LongPressAt`, `SwipeAt`, `HideKeyboard`) with full handlers in `agents/android-daemon/src/main/kotlin/dev/oxium/agent/Main.kt` (rebuilt `oxium-agent.dex`), `agents/ios-daemon`, `oxium-recorder`, and `oxium-mcp`.
  - Validated live on `oxium_api34` (Android 14 / API 34, `1080×2400`).
- **Documentation & Site:**
  - Added top-level **Device Controls & Scenarios** sidebar menu in `site/astro.config.mjs` with 8 dedicated submenu pages under `docs/device-controls/`.
  - Documented Android emulator snapshot recovery (`-no-snapshot -gpu swiftshader_indirect`) in `docs/ci/advisors-and-troubleshooting.md` and updated `README.md` platform status (Android battle-tested on Linux, iOS pending).

## [0.4.0] - 2026-12-21

### Added

- **Wear OS & Android TV Input, Navigation & Recording (`oxium-protocol`, `oxium-core`, `agents/android-daemon`, `oxium-recorder`, `oxium-mcp`, Python & TypeScript SDKs):**
  - Added `DeviceKey` (`back`, `home`, `menu`, `dpad_up`, `dpad_down`, `dpad_left`, `dpad_right`, `dpad_center`, `enter`, `volume_up`, `volume_down`, `volume_mute`, `media_play_pause`, `media_next`, `media_previous`, `power`, `stem_primary`, `stem_1`–`3`, `wakeup`, `app_switch`, `search`).
  - Added `AtomicAction::PressKey { key, duration_ms }` with optional long-press support (`FLAG_LONG_PRESS` repeat when `duration_ms >= 450ms`), plus `app.wake_up()` / `await app.wakeUp()` shorthands.
  - Added `AtomicAction::RotaryScroll { delta }` injecting `MotionEvent.ACTION_SCROLL` (`SOURCE_ROTARY_ENCODER`, `AXIS_SCROLL`) using standard Android polarity (`delta > 0` scrolls up / toward top, `delta < 0` scrolls down / toward bottom).
  - Added `AtomicAction::FocusWithDpad { key, max_steps }` (`locator.focus_with_dpad` / `locator.focusWithDpad`) for Android TV D-pad focus navigation.
  - Extended Android `evdev` recorder to capture hardware `EV_KEY` remote/watch buttons and `EV_REL` (`REL_WHEEL`) events without modifying touchscreen `EV_ABS` / `BTN_TOUCH` recording.
  - Added screen-relative default swipe deltas capped at existing mobile defaults (`-600` for `scroll_until_visible`, `-400` for `swipe`), `8%` margin clamping for small Wear OS screens, and `ACTION_FOCUS` fallback after tap in `type_text` for TV fields.
  - Verified live on OnePlus Watch (`OPWWE251`, Wear OS / Android 14, API 34, `466×466`) over wireless ADB (`rotary_scroll`, `scroll_until_visible`, `tap`, `press_key`, `press_back`, `oxium_screenshot`, and `oxium_generate_spec`).

- **Documentation:**
  - Updated `README.md`, `docs/overview.md`, `site/src/pages/index.astro`, `docs/api/app-driver.mdx`, and `docs/api/element-locator.mdx` with Wear OS & Android TV support matrices, API docs, and OnePlus Watch `OPWWE251` live verification results.

## [0.3.0] - 2026-12-20

### Added

- **Two-Tier Hybrid Structural + Target-ROI Visual Quiescence (`oxium-protocol`, `oxium-core`, `agents/android-daemon`, `agents/ios-daemon`):**
  - Added reserved `FlatUiNode.flags` bits `BUSY_LOADING` (`1 << 8`) and `WEB_CONTENT` (`1 << 9`) with zero wire-size change (`FrameHeader::WIRE_SIZE == 16`, `FlatUiNode::WIRE_SIZE == 48`).
  - Added `QuiescenceMode` (`structural` | `hybrid` default | `visual`), `visual_settle_cap_ms` (default `500`), and `ActionResponse.visual_settled: Option<bool>` with backward-compatible `#[serde(default)]` JSON decoding and `[project]` `oxium.toml` configuration support.
  - Added **Tier 1** hardening across Rust, Android `app_process`, and iOS `XCTest`: tap-center occlusion hit-testing (`is_target_occluded`) on `tap`, `double_tap`, `long_press`, `swipe`, and `type_text` against higher window layers and same-layer higher-Z active blockers (ignoring passive RN/Compose wrapper views and container ancestors), bounded `BUSY_LOADING` soft-wait (ignoring completed determinate `ProgressBar` widgets at `100%`), cross-platform structural hash parity (window count/bounds, screen size, `label`, `text`, `value`, `rangeInfo`, `stateDescription`), and passive `com.android.systemui` status-bar churn isolation.
  - Added **Tier 2** in-memory `16×16` quantized luma grid check (`u8[256]`, zero PNG encoding) over the expanded target ROI (`+24px`, `+48px` inside `WEB_CONTENT`, or `[0, 0.08*H .. W, 0.92*H]` viewport for no-element actions) with blinking-caret tolerance for `TextInput`, Tier 1 re-verification on every `24ms` tick, `FLAG_SECURE` null-surface safe fallback, and graceful degradation at `visual_settle_cap_ms` so intentional infinite animations never deadlock.

## [0.2.4] - 2026-12-16

### Fixed

- **Android `oxium run` FFI Runtime & Daemon Hot-Swap (`oxium-core`, `oxium-adb`, `oxium-py`, `oxium-node`):**
  - Fixed a Tokio reactor panic (`there is no reactor running`) in `OxiumSession::begin_test` when launching native Android `screenrecord` from synchronous Python (`pytest`) or Node.js threads by spawning onto the session's captured `tokio::runtime::Handle`.
  - Upgraded Android `app_process` bootstrap (`is_agent_dex_current` + `spawn_agent_daemon` + handshake retry loop) to automatically hot-swap stale on-device daemons when `oxium-agent-<sha256>.dex` changes across Oxium upgrades and recover cleanly if `adbd` closes `localabstract:` streams during ART startup.
  - Centralized `OxiumConfig::load_or_env` (including config-relative `wiremock_dirs` resolution) and `TargetDevice::resolve_or_env` in `oxium-core` so standalone recorded Python and TypeScript (`await connect()`) specs honor `OXIUM_CONFIG`, `OXIUM_TARGET`, `OXIUM_DEVICE`, and `OXIUM_REPORT_DIR`.
- **Android React Native / Compose Input, Selector Uniqueness & Live Evdev Recorder (`agents/android-daemon`, `oxium-protocol`, `oxium-recorder`):**
  - Updated Android `type_text` to acquire real `View` touch focus before typing, inject `KeyCharacterMap.VIRTUAL_KEYBOARD` events for printable ASCII (with `ACTION_SET_TEXT` fallback for non-ASCII Unicode), auto-dismiss soft keyboards (`TYPE_INPUT_METHOD`) opened by typing so bottom tabs/buttons are not occluded, and wait briefly for post-gesture frame reaction.
  - Added kernel `/dev/input/event*` (`getevent`) touchscreen capture alongside `AccessibilityEvent` streaming (`TYPES_ALL_MASK`) in `Main.kt` so `oxium record` captures taps, long-presses, and swipes on React Native `<Pressable>`, Jetpack Compose `Modifier.clickable`, and WebView controls that do not emit `TYPE_VIEW_CLICKED`, while filtering soft-keyboard key taps, non-interactive `TYPE_SYSTEM` overlays, and `com.android.systemui` chrome.
  - Upgraded `synthesize_resilient_selector` (and Android live recording) to prefer candidates that resolve uniquely in the current UI arena, automatically falling back from duplicate component-library `testID`s (e.g. `RNE__Input__text-input`) to unique `accessibilityLabel`s, and suppressed mutated `EditText` text during `TYPE_VIEW_TEXT_CHANGED`.
  - Coalesced Android typing bursts (focus `Tap` + incremental per-keystroke `TypeText`) into a single `type_text` step, coalesced repeated endpoint calls (e.g. `503 -> 200` retries) into replayable WireMock `responseSequence` stubs with `times=N` expectations, and rebased external device touch timestamps onto the host `session_epoch`.
- **MCP Server Hardening (`oxium-mcp`):**
  - Added dual `stdio` framing support for both newline-delimited JSON-RPC 2.0 and `Content-Length:` headers, surfaced previous failed `oxium_session_connect` errors instead of silently falling back to `VirtualLoopback`, and fixed dynamic NetMock stub overrides (`later dynamic stub wins` + ignoring `json_body: null`).
  - Supported `oxium_act(action="press_back")` without dummy selector parameters, recorded `oxium_app_lifecycle(op="press_back")` onto generated specs, added missing `UiRole` (`list_item`, `list`, `scroll_view`, `image`, etc.) and `ExpectCondition` (`expect_not_checked`, `expect_focused`, `expect_match_text`) mappings, exposed `dx`/`dy`/`duration_ms`/`max_swipes`/`pattern` in tool schemas, fixed `python_dsl` syntax, and emitted transition `post_landmark`s only for newly-appeared unique `test_id` or `label` landmarks.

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

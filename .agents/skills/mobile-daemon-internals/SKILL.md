---
name: mobile-daemon-internals
description: >-
  Platform-specific systems rules for Oxium's Android app_process micro-daemon,
  pure-Rust ADB transport, iOS XCTest micro-daemon, and mobile TLS MITM certificate trust.
  Activate whenever working on crates/oxium-adb, crates/oxium-ios, crates/oxium-netmock, or agents/*.
---

# Mobile Micro-Daemon & Transport Internals Skill

## 1. Android `app_process` Shell-Privilege Daemon (`agents/android-daemon`, `oxium-adb`)

1. **Zero-APK Bootstrap & Socket Isolation:**
   - Content-address the compiled DEX payload (`/data/local/tmp/oxium-agent-<sha256_prefix>.dex`). Check existence via `stat` before pushing so warm runs incur `0ms` upload cost.
   - Always isolate per-device abstract socket names via `android_abstract_socket_for_serial(serial)` (`oxium_agent_<sanitized_serial>`). Even when an explicit serial (`--oxium-device` / `serial_or_addr`, including Android Device Streaming `localhost:<port>`) is passed, resolve `"oxium_agent"` to the per-device socket name.
   - Bound abstract socket names to Linux's **107-byte** `sun_path` limit (108 bytes minus leading `\0`) using a deterministic FNV-1a 64-bit hex suffix when overlong.
   - Launch via `CLASSPATH=<dex_path> app_process / dev.oxium.agent.Main --socket <socket_name>`. Running under ADB `shell` (`UID 2000`) grants cross-app `UiAutomation` access without resigning release APKs and survives app restarts, permission dialogs, and Chrome Custom Tabs.
   - When the warm socket probe fails, always replace any stale or differently-named `dev.oxium.agent.Main` holding `UiAutomation`. An empty `adb forward --list` is expected because Oxium streams over `host:transport:<serial>`.
   - On bootstrap `closed` timeouts, append bounded `logcat` lines matching `oxium|UiAutomation|AndroidRuntime|adbd`.
   - Use `am start -S -W` when `[app.android].launch_args` / `args` are supplied; keep `monkey` when empty.
2. **Jetpack Compose, React Native & Multi-Display Compatibility:**
   - Enable `UiAutomation.FLAG_DONT_SUPPRESS_ACCESSIBILITY_SERVICES` only when coexisting services are requested, and request `AccessibilityServiceInfo.FLAG_RETRIEVE_INTERACTIVE_WINDOWS | FLAG_REPORT_VIEW_IDS | FLAG_INCLUDE_NOT_IMPORTANT_VIEWS` so React Native `testID` (`view-id` / `extras`) and Jetpack Compose `testTag` semantics nodes are materialized.
   - Support API-level fallbacks cleanly: `getWindowsOnAllDisplays()` (`display_id` targeting) on API 30+ falling back to `getWindows()` on API 28–29; `clearCache()` on API 33+; `waitForAnimations` reflection on API 33+; `IClipboard` daemon RPCs for `get_clipboard` / `set_clipboard`.
   - For small Wear OS screens, keep screen-relative swipe deltas and `8%` margin clamping; for Android TV, keep `ACTION_FOCUS` fallback after tap in `type_text`.
   - For Android Automotive OS (AAOS), route **all** injected `InputEvent`s through `injectEvent` so `InputEvent.setDisplayId(Int)` (API 29+) applies whenever `ActionRequest.display_id` is set, and always clear `injectDisplayId` / `injectWaitForAnimations` thread-locals in `finally`.
3. **Hybrid UI Quiescence Gate:**
   - Before injecting `MotionEvent` (`DOWN` -> `UP`), verify 3 consecutive tree snapshots (~48ms at 60Hz) produce identical target `RectI16` bounds and structural `XXH3_64` hash over visible interactive windows (with optional target-ROI visual settle cap).

## 2. iOS `XCTest` Micro-Daemon (`agents/ios-daemon`, `oxium-ios`)

1. **Swift 6 Concurrency & Deadlock Prevention:**
   - Keep `OxiumDaemonServer.onMainThreadSync` typed as `@MainActor () -> T` with `T: Sendable` via `MainActor.assumeIsolated`, and extract `Sendable` locals before main-actor dispatch so Xcode 27+ / Swift 6 builds cleanly without region-isolation errors.
   - Bound every `XCUIElementQuery` hierarchy snapshot traversal with an explicit deadline so continuous `UIView` / Lottie / SwiftUI animations cannot hang CI.
2. **Per-Simulator Isolation & Zero-Prompt TLS Trust:**
   - Assign deterministic per-simulator TCP ports (`27951 + slot`) so parallel simulators never collide.
   - Provision Oxium's generated Root CA into booted iOS Simulators via `xcrun simctl keychain <udid> add-root-cert <ca_pem_path>` and inject `SIMCTL_CHILD_HTTP_PROXY` prior to launching the app under test.
3. **RPC Parity:**
   - Maintain daemon handlers for `GlobalAction`, `FindFocus`, `SetRotation`, `ListDisplays`, `GetRotation`, `GetAppState`, `SetAppearance`, and `ResetPermission` (with Simulator `simctl` fallbacks where appropriate).

## 3. MITM Proxy, Quiescence & WireMock Isolation (`oxium-netmock`)

1. **Dynamic Leaf Cert Minting & IPv6 Authorities:**
   - Generate ECDSA P-256 leaf certificates per SNI hostname signed by Oxium's Root CA and cache `Arc<CertifiedKey>` in a bounded cache keyed by DNS name / IP SAN.
   - Always reuse shared `split_host_and_port` / `format_connect_addr` helpers so bracketed (`[::1]:8443`) and bare (`::1`) IPv6 authorities work across TLS minting, CONNECT passthrough, HTTP forwarding, and WebSocket relays.
2. **Upstream TLS, Long-Lived Streams & Quiescence:**
   - Reuse `build_upstream_root_store` in `relay_upstream_ws_upgraded` so public `wss://` upstreams in `hybrid` and `passthrough` modes load system CA certificates instead of an empty store.
   - Exclude SSE (`text/event-stream`) and RFC 9110 `Upgrade` + `Connection: upgrade` handshakes from the `in_flight` quiescence counter, and honor `[network].idle_ignore_urls` / per-test `ignore_idle_url`.
   - Scope exact-count `expect_network` assertions to matching stub/endpoint in-flight requests rather than unrelated global long-poll traffic.
3. **Protocols & Android Reverse Tunnel:**
   - Support HTTP/1.1, HTTP/2 (`h2` / `h2c`), gRPC / gRPC-Web / gRPC-Web-Text, GraphQL (including `graphql-transport-ws`), and `matchesJsonPath` with bounded, panic-free parsers.
   - Route emulator/USB device traffic over `adb reverse tcp:<device_port> tcp:<host_ephemeral_port>` so corporate VPNs, Docker/CI NAT, or host firewalls never block device-to-host proxy traffic.

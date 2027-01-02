---
title: System Overview & Design Principles
description: How Oxium handles fast mobile UI automation and per-device HTTPS mocking for Android, iOS, and React Native apps.
---

# System Overview & Design Principles

Oxium puts the whole mobile test control loop in Rust instead of wrapping a browser WebDriver adapter.

## Core Design Rules

1. **No business logic in language bindings:**
   Selector matching, 3-frame `XXH3` quiescence checks, socket multiplexing, TLS certificate minting, NetMock stub matching, causal recording, and trace reporting all live in Rust crates. The Python `PyO3` (`abi3`) binding releases the GIL (`py.detach`) and calls straight into Tokio.
2. **Flat binary UI snapshots (`OX` / `OXUI`):**
   Appium spends most of its time dumping nested XML strings on every query (`400–1,800ms`). Oxium packs the visible screen into fixed 48-byte `FlatUiNode` structs and a deduplicated UTF-8 `StringPool` (`~15 KB` LZ4-compressed for 1,000 views, captured and scanned in `2–8ms`).
3. **Single-roundtrip atomic actions:**
   Oxium never splits `find_element` and `tap(x, y)` into two host-to-device calls. One `ExecuteAction` RPC waits on-device until the locator matches uniquely and the screen's `XXH3` hash and target bounds stay unchanged for `quiescence_frames` consecutive frames (default `3`, ~48ms at 60Hz).
4. **Per-device NetMock proxy (`oxium-netmock`):**
   Because Rust owns the HTTP/HTTPS/HTTP2 `CONNECT` proxy, Oxium sees in-flight requests from *outside* the app process and natively stubs **HTTP, GraphQL, WebSocket, and gRPC / gRPC-Web**. That gives network-idle awareness even to release APKs and pure Swift/Kotlin apps, and keeps NetMock stubs isolated per parallel CI worker.
5. **No disk writes on passing runs:**
   Pre-failure screen frames stay in a bounded in-RAM `VecDeque` ring buffer. With `on-failure` reporting, passing tests write nothing to disk. Failed tests flush `.png` screenshots, ring-buffer frames, Perfetto traces, redacted HAR 1.2 archives, and UI dumps automatically.

## Native + React Native Unification

React Native (both Legacy Paper and New Architecture / Fabric), Jetpack Compose, Android XML Views, SwiftUI, and UIKit all project their test hooks and semantics into the OS accessibility layer:

| Framework | App Property | Oxium `FlatUiNode` Field | Python Selector |
| :--- | :--- | :--- | :--- |
| **React Native (Android & iOS)** | `testID="login_btn"` | `test_id_str` | `app.id("login_btn")` |
| **Android XML Views** | `android:id="@+id/login_btn"` | `test_id_str` (suffix normalized) | `app.id("login_btn")` |
| **Jetpack Compose** | `Modifier.semantics { testTag = "login_btn" }` (`testTagsAsResourceId = true`) | `test_id_str` | `app.id("login_btn")` |
| **iOS UIKit / SwiftUI** | `.accessibilityIdentifier("login_btn")` | `test_id_str` | `app.id("login_btn")` |
| **Accessibility Labels** | `accessibilityLabel` / `contentDescription` | `label_str` | `app.label("Sign In")` |

## Supported Platform Matrix

Oxium targets modern mobile OS releases where current AndroidX / Jetpack Compose, SwiftUI, and React Native (Fabric) apps actively run:

| Platform | Minimum Floor | Actively Tested in CI | Device Targets & NetMock Trust |
| :--- | :--- | :--- | :--- |
| **Android** | **API 28** (Android 9) | API 30, 33, 34, 35, 36 *(verified on Android 18 Beta 2)* | Emulators & physical USB devices via pure-Rust ADB (`app_process` UID 2000). Debug builds via `network_security_config.xml`; rooted / `userdebug` emulators (including API 34+ Conscrypt APEX) via tmpfs system CA overlay (`install_system_mitm_ca`). |
| **Wear OS** | **API 28** | Verified live on OnePlus Watch (`OPWWE251`, Android 14 / API 34, `466×466`) | Wireless/USB ADB (`app_process` UID 2000). Includes `rotary_scroll` (`SOURCE_ROTARY_ENCODER` / `AXIS_SCROLL`), `press_key` (`stem_primary`, `stem_1`–`3`, `wakeup`), and screen-relative swipe clamping. |
| **Android TV** | **API 28** | Protocol & daemon unit-tested *(live TV hardware verification pending)* | Wireless/USB ADB (`app_process` UID 2000). Includes `press_key` (`dpad_*`, `enter`, `menu`, `home`, `media_*`, `volume_*`, `search`, `app_switch`, optional `duration_ms` long-press) and `focus_with_dpad`. |
| **Android Automotive (AAOS)** | **API 28** | Protocol, ADB & Kotlin DSL unit-tested *(live AAOS emulator verification pending)* | ADB (`app_process` UID 2000). Multi-display capture & input routing (`display_id` / `InputEvent.setDisplayId`), `cmd car_service` driving states (`parked`, `idling`, `drive`, `reverse`), rotary controller (`inject-rotary` + `AXIS_SCROLL`), distraction-optimized activity queries, multi-user permissions, and Kotlin `onDisplay { }` DSL. |
| **iOS** | **iOS 16** | Latest 3 major iOS versions *(verified on Xcode 27.3 / iOS 27.3 Simulator)* | Simulators (`xcrun simctl` + zero-prompt `keychain add-root-cert`) & physical devices via Xcode 15+ CoreDevice (`xcrun devicectl` + `iproxy` USB tunnel + `xcodebuild test-without-building`). |

> **Android 18 Beta 2 note:** Live emulator verification passed on `system-images;android-38.0-beta2;google_apis_ps16k;x86_64` (16 KB page size, reporting `ro.build.version.sdk=37`, `preview_sdk=3802`, `codename=DEV`) covering daemon bootstrap (`app_process` / `UiAutomation`), `OXUI` arena capture, screenshot PNGs, `getevent` recorder mode, `screenrecord`, reverse tunnel + proxy, `am start -W`, and the Conscrypt APEX CA overlay. Existing apps targeting Android 18 should also account for platform-level WebView `content:` URI and global keyboard navigation changes.

> **Wear OS live hardware verification (OnePlus Watch `OPWWE251`):** Verified over wireless ADB on Android 14 (API 34, `466×466` round display, `320 dpi`) against `com.google.android.apps.wearable.settings`:
> - Cold connect & DEX push: `4885ms` · Warm connect (content-addressed DEX cache hit): `750ms`–`893ms`
> - `oxium_inspect_ui`: `38ms`–`47ms` · `oxium_screenshot`: `286ms` (`24,034`-byte live PNG)
> - `press_key("wakeup")`: `ok: true` (`265ms`–`738ms`) · `press_key("stem_primary")`: `ok: true` (`511ms`) · `press_key("dpad_down", duration_ms=650)`: `ok: true` (`1245ms`)
> - `rotary_scroll(6)` / `rotary_scroll(-6)`: verified real scrolling (`hash_changed: true` both ways, `585ms` / `309ms`). **Polarity matches standard Android `AXIS_SCROLL`:** positive `delta` scrolls **up** (toward top), negative `delta` scrolls **down** (toward bottom).
> - `scroll_until_visible("System updates", dy=-200)` → `tap("System updates")` → `press_back()`: `ok: true` (`3131ms` / `630ms` / `414ms`), including bottom-edge tap on the round `466×466` screen and clean `pytest` / `Vitest` spec generation (`1ms`).

> **iOS Simulator live verification (Xcode 27.3 / iOS 27.3, `iPhone 18 Pro`):** Verified Swift 6 compilation of `OxiumIOSDaemon` (`arm64` + `x86_64`) and end-to-end execution across both NetMock and real-app automation:
> - **Network quiescence matrix (`URLSession` / `URLSessionWebSocketTask`):** zero-prompt `simctl keychain add-root-cert` (`249ms`), `SIMCTL_CHILD_HTTP_PROXY` injection, `hermetic` (mocked `200`, unmocked HTTP/WS `599`, open WS `act` `40.3ms`, ignored 2.2s long-poll `act` `20.2ms` / scoped expect `1.2ms`, unignored cap `2028.1ms`), `hybrid` (SSE `act` `20.3ms`, local `ws://` relay `act` `19.6ms`, live `wss://echo.websocket.org/` via `/etc/ssl/cert.pem`), and `passthrough` (`act` `20.3ms`).
> - **Real app (`UIKitCatalog.app` v4.0.5 via `OxiumRunnerUITests.xctest`):** Python SDK connect `544.2ms`, PNG screenshot `159.6ms`, `tap("Buttons")` `settled=3` (`1580.6ms`), `press_back` (`1351.7ms`), `scroll_until_visible("Web View")` (`262.6ms`); `oxium mcp` stdio verified (`oxium_session_connect`, `oxium_inspect_ui` with `78` elements, `oxium_act`).

> **Why not Android < API 28 or iOS < 16?** Pre-API 28 Android and pre-iOS 16 runtimes represent minimal active app share and lack modern emulator/simulator CI images, `UiAutomation` flags, and CoreDevice tooling. Keeping API 28 / iOS 16 as the floor lets Oxium prioritize forward compatibility with the latest Android and iOS SDKs.

---
name: mobile-daemon-internals
description: >-
  Platform-specific systems rules for Oxium's Android app_process micro-daemon,
  pure-Rust ADB transport, iOS XCTest micro-daemon, and mobile TLS MITM certificate trust.
  Activate whenever working on crates/oxium-adb, crates/oxium-ios, crates/oxium-netmock, or agents/*.
---

# Mobile Micro-Daemon & Transport Internals Skill

## 1. Android `app_process` Shell-Privilege Daemon (`agents/android-daemon`, `oxium-adb`)

1. **Zero-APK Bootstrap:**
   - Content-address the compiled DEX payload (`/data/local/tmp/oxium-agent-<sha256_prefix>.dex`). Check existence via `stat` before pushing so warm runs incur `0ms` upload cost.
   - Launch via `CLASSPATH=<dex_path> app_process / dev.oxium.agent.Main --socket oxium_agent_<serial>`.
   - Running under ADB `shell` (`UID 2000`) grants cross-app `UiAutomation` access without resigning release APKs and survives app restarts, permission dialogs, and Chrome Custom Tabs.
2. **Jetpack Compose & React Native Compatibility:**
   - Enable `UiAutomation.FLAG_DONT_SUPPRESS_ACCESSIBILITY_SERVICES` only when coexisting services are requested, and request `AccessibilityServiceInfo.FLAG_RETRIEVE_INTERACTIVE_WINDOWS | FLAG_REPORT_VIEW_IDS | FLAG_INCLUDE_NOT_IMPORTANT_VIEWS` so React Native `testID` (`view-id` / `extras`) and Jetpack Compose `testTag` semantics nodes are always materialized.
3. **UI Quiescence Gate:**
   - Before injecting `MotionEvent` (`DOWN` -> `UP`), verify 3 consecutive tree snapshots (~48ms at 60Hz) produce identical target `RectI16` bounds and structural `XXH3_64` hash over visible interactive windows.

## 2. iOS `XCTest` Micro-Daemon (`agents/ios-daemon`, `oxium-ios`)

1. **Avoid `XCUIElementQuery` Main-Thread Deadlocks:**
   - Bound every hierarchy snapshot traversal with an explicit deadline so continuous `UIView` / Lottie / SwiftUI animations cannot hang the `XCTest` runner indefinitely in CI.
2. **Simulator Zero-Prompt TLS Trust:**
   - Provision Oxium's generated Root CA into booted iOS Simulators via `xcrun simctl keychain <udid> add-root-cert <ca_pem_path>` prior to launching the app under test.

## 3. MITM Proxy & WireMock Isolation (`oxium-netmock`)

1. **Dynamic Leaf Cert Minting:**
   - Generate ECDSA P-256 leaf certificates per SNI hostname signed by Oxium's Root CA and cache `Arc<CertifiedKey>` in a bounded cache keyed by DNS name / IP SAN.
2. **Android Reverse Tunnel:**
   - Route emulator/USB device traffic over `adb reverse tcp:<device_port> tcp:<host_ephemeral_port>` so corporate VPNs, Docker/CI NAT, or host firewall rules never block device-to-host proxy traffic.

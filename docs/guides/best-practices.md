---
title: Best Practices
description: Practical patterns for reliable mobile E2E testing with Oxium—semantic selectors, hermetic CI mode, preflight mock validation, and secret redaction.
---

# Best Practices

## 1. Use Semantic Locators, Never Coordinates

Always target elements via `app.id(...)`, `app.label(...)`, `app.role(...)`, or `app.placeholder(...)`. Coordinate-based taps break across screen densities, Dynamic Type / font scaling, and Android vs. iOS layout differences.

## 2. Never Use `sleep()`

Replace arbitrary sleeps with:

- **UI settling:** Built into every Oxium action (3-frame `XXH3` quiescence).
- **Async state changes:** `expect(locator).to_be_visible()` / `toBeVisible()` or `expect(locator).to_have_text(...)` / `toHaveText(...)`.
- **Network completion:** `expect(stub).to_have_been_called(...)` or `expect(net).to_have_called(...)`.
- **Virtualized scrolling:** `locator.scroll_until_visible()` / `locator.scrollUntilVisible()`.

## 3. Run Pull-Request CI in `"hermetic"` Mode

Use `"hybrid"` during local exploration so unmocked endpoints still reach staging. Switch to `"hermetic"` in CI (or per-test via `net.set_mode("hermetic")` / `net.setMode("hermetic")`) so any unmocked third-party or backend call fails fast with HTTP `599` instead of flaking on external network latency.

## 4. Validate NetMock Stubs Before Running Devices

Run `oxium mock-verify --dir tests/mocks` as a fast (<1s) preflight step in CI before booting Android emulators or iOS simulators. It catches malformed JSON or invalid URL regexes immediately.

## 5. Redact Sensitive Headers

Keep `redact_headers = ["Authorization", "Cookie", "Set-Cookie", "X-Api-Key"]` (plus any custom auth headers) configured in `oxium.toml`. Both `oxium-reporter` (HAR 1.2 exports) and `oxium-recorder` (generated NetMock stubs) scrub these headers automatically before writing to disk.

## 6. Bypass Cert-Pinned Third-Party SDKs

If a third-party SDK (analytics, crash reporting, maps) enforces strict certificate pinning and breaks under the NetMock TLS proxy, add its host pattern to `[network].passthrough_hosts` (e.g., `["127.0.0.1", "localhost", "*.googleapis.com"]`). Oxium splices the TCP stream directly without terminating TLS.

## 7. Disable OS Animations on Android Emulators

Keep `disable_animations = true` under `[app.android]` in `oxium.toml` so Oxium sets window, transition, and animator duration scales to `0.0` via ADB, speeding up quiescence convergence.

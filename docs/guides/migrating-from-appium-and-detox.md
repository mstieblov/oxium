---
title: Migrating from Appium & Detox
description: Compare Appium and Detox architectures with Oxium and migrate selectors, waits, and network mocks step by step.
---

# Migrating from Appium & Detox

Oxium replaces chatty WebDriver XML dumps (Appium) and in-app gray-box JS hooks (Detox) with an out-of-process Rust binary arena (`FlatUiNode`) and embedded NetMock HTTPS proxy (`oxium-netmock`).

## Architecture Comparison

| Capability | Appium (W3C WebDriver) | Detox (Gray-Box) | Oxium (Rust Engine) |
| :--- | :--- | :--- | :--- |
| **UI Inspection** | Full XML hierarchy over HTTP (`400–1,800ms`) | In-app JS/native reflection | 48-byte `FlatUiNode` binary arena (`2–8ms`) |
| **Action Stability** | Manual `WebDriverWait` / `sleep` | In-app thread/timer idling | 3-frame `XXH3` quiescence + external NetMock idle |
| **Unmodified Release Builds** | Yes (slow) | Requires build-time instrumentation | **Yes** — works on unmodified Native & RN apps |
| **API & WebSocket Mocking** | Requires external proxy setup | External mock server | **Built-in** per-device HTTPS NetMock proxy + `ws://` |
| **Failure Diagnostics** | Optional screenshot | Screenshot / video | Zero-I/O RAM ring buffer, Perfetto trace, HAR 1.2, HTML scrubber |

## Migrating Selectors

| Appium / Detox | Oxium (Python) | Oxium (TypeScript) |
| :--- | :--- | :--- |
| `driver.find_element(AppiumBy.ACCESSIBILITY_ID, "btn")` / `by.id("btn")` | `app.id("btn")` | `app.id("btn")` |
| `by.label("Close")` | `app.label("Close")` | `app.label("Close")` |
| `by.text("Pay Now")` | `app.text("Pay Now")` | `app.text("Pay Now")` |
| `//*[@text='Pay Now']` (XPath) | `app.role("button", text="Pay Now")` | `app.role("button", { text: "Pay Now" })` |

## Replacing Explicit Waits

Instead of `WebDriverWait(driver, 10).until(...)` or `waitFor(element(...)).toBeVisible().withTimeout(10000)`:

- **Before tapping or typing:** Just call `app.id("pay_btn").tap()` (`await app.id("pay_btn").tap()`). Oxium's 3-frame `XXH3` quiescence gate waits automatically on-device.
- **For assertions:** Use `expect(app.id("status")).to_be_visible()` / `await expect(app.id("status")).toBeVisible()` with optional `timeout_ms` / `timeoutMs`.
- **For scrolling lists:** Use `.scroll_until_visible()` / `.scrollUntilVisible()` instead of manual swipe-and-poll loops.

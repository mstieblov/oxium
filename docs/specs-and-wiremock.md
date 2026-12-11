---
title: Writing Python Specs & WireMock Stubbing
description: Reference guide for Oxium's synchronous Python pytest fixtures (app, net), cross-platform selectors, stateful sequences, and Hermetic CI mode.
---

# Writing Python Specs & WireMock Stubbing

Oxium registers a `pytest11` plugin automatically when installed. Every test function can request two fixtures:
- **`app` (`AppDriver`)** — Cross-platform mobile UI locator & screenshot interface.
- **`net` (`NetworkController`)** — Per-device isolated MITM proxy & WireMock stub controller.

All `app` and `net` methods are **synchronous in Python** (no `async`/`await` boilerplate) while executing asynchronously on Rust's multi-threaded Tokio runtime with the Python GIL detached.

---

## Cross-Platform Locators (`app`)

```python
def test_navigation(app):
    # 1. By Test ID (React Native testID, Android resource-id, Compose testTag, iOS accessibilityIdentifier)
    app.id("email_input").type_text("user@corp.io")

    # 2. By Accessibility Label (contentDescription / accessibilityLabel)
    app.label("Close Dialog").tap()

    # 3. By Role + Visible Text
    app.role("button", text="Pay Now").tap()

    # 4. By Exact or Substring Text / Input Placeholder
    app.placeholder("Search orders").type_text("INV-2049")
    app.text("Order #INV-2049").assert_visible()
    app.text_contains("INV-2049").assert_visible()
    app.id("loading_spinner").assert_not_visible()

    # 5. Live PNG Screenshot (returns bytes and optionally saves to disk)
    png_bytes = app.screenshot("artifacts/manual_check.png")
```

### Supported Atomic Actions on `ElementLocator`
- `.tap(timeout_ms=None)`
- `.long_press(duration_ms=600, timeout_ms=None)`
- `.type_text(text, clear_first=True, timeout_ms=None)`
- `.clear_text(timeout_ms=None)`
- `.swipe(dx, dy, duration_ms=250, timeout_ms=None)`
- `.assert_visible(timeout_ms=None)`
- `.assert_not_visible(timeout_ms=None)`

---

## WireMock & MITM Network Control (`net`)

### 1. Shared Static WireMock Files (`mappings/*.json` & `__files/*`)
Point `wiremock_dirs = ["tests/mocks"]` in `oxium.toml` to load standard enterprise WireMock JSON mappings automatically at session startup:

```json
{
  "id": "baseline-login",
  "priority": 5,
  "request": {
    "method": "POST",
    "urlPath": "/v1/auth/login"
  },
  "response": {
    "status": 200,
    "jsonBody": {
      "user": "Enterprise QA",
      "balance": "$18,750.00"
    }
  }
}
```

### 2. Per-Test Dynamic Overrides & Stateful Retry Sequences
Dynamic stubs default to `priority = 1` (overriding baseline static mappings of `priority = 5`) and **auto-reset after every test**:

```python
def test_payment_gateway_retry(app, net):
    # First call returns HTTP 503; second call returns HTTP 200
    stub = (
        net.sequence("POST", "/v2/payments")
        .then_respond(503, json_body={"retryable": True}, delay_ms=50)
        .then_respond(200, json_body={"message": "Payment confirmed"})
        .register()
    )

    app.role("button", text="Pay Now").tap()
    app.text("Payment confirmed").assert_visible()

    assert stub.call_count == 2
    net.assert_called("POST", "/v2/payments", times=2)
```

### 3. Hermetic CI Mode (`599` Leak Blocking)
Switch `[network] mode = "hermetic"` in CI (or `net.set_mode("hermetic")` per test). Any unmocked outbound HTTP/HTTPS call is blocked immediately with HTTP `599` and a ready-to-copy WireMock JSON stub template in the response payload and HAR trace.

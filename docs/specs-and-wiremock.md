---
title: Writing Python & TypeScript Specs, expect() & WireMock
description: Reference guide for Oxium's Python (pytest) and TypeScript (Vitest) SDKs, Rust-backed expect() assertions, stateful sequences, and Hermetic CI mode.
---

# Writing Python & TypeScript Specs, `expect()` & WireMock

Oxium provides co-equal zero-logic **Python (`PyO3` + `pytest`)** and **TypeScript (`napi-rs` + `Vitest`)** SDKs backed by the exact same Rust `OxiumSession` and auto-retrying `expect(...)` engine.

---

## Rust-Backed Auto-Retrying `expect(...)` Assertions

Unlike one-shot WebDriver assertions that fail mid-animation, every `expect(...)` call in Oxium polls inside Rust's 3-frame `XXH3` quiescence loop (for UI) or `WireMockStore` (for async network traffic) up to `timeout_ms`:

| Python (`from oxium import expect`) | TypeScript (`import { expect } from "oxium"`) |
| :--- | :--- |
| `expect(loc).to_be_visible()` | `await expect(loc).toBeVisible()` |
| `expect(loc).not_to_be_visible()` | `await expect(loc).notToBeVisible()` |
| `expect(loc).to_be_enabled()` / `.to_be_disabled()` | `await expect(loc).toBeEnabled()` / `.toBeDisabled()` |
| `expect(loc).to_be_checked()` / `.not_to_be_checked()` | `await expect(loc).toBeChecked()` / `.notToBeChecked()` |
| `expect(loc).to_have_text("...")` | `await expect(loc).toHaveText("...")` |
| `expect(loc).to_contain_text("...")` | `await expect(loc).toContainText("...")` |
| `expect(loc).to_match_text(r"^\$\d+")` | `await expect(loc).toMatchText(/^\$\d+/)` |
| `expect(loc).to_have_count(3)` | `await expect(loc).toHaveCount(3)` |
| `expect(stub).to_have_been_called(times=2)` | `await expect(stub).toHaveBeenCalled({ times: 2 })` |
| `expect(net).to_have_called("POST", "/v2/pay", times=2)` | `await expect(net).toHaveCalled("POST", "/v2/pay", { times: 2 })` |
| `expect(net).to_have_no_unmocked_requests()` | `await expect(net).toHaveNoUnmockedRequests()` |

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
- `.tap(timeout_ms=None)` / `.tap({ timeoutMs })`
- `.double_tap(timeout_ms=None)` / `.doubleTap({ timeoutMs })`
- `.long_press(duration_ms=600)` / `.longPress(600)`
- `.type_text(text, clear_first=True)` / `.typeText(text, { clearFirst: true })`
- `.clear_text()` / `.clearText()`
- `.swipe(dx, dy, duration_ms=250)` / `.swipe(dx, dy, 250)`
- `.scroll_until_visible(max_swipes=5, dx=0, dy=-500)` / `.scrollUntilVisible({ maxSwipes: 5, dy: -500 })` — atomically scrolls virtualized lists (`RecyclerView`, `LazyColumn`, `FlatList`, `UITableView`) until the element materializes and settles across 3 frames
- `.assert_visible()` / `.assert_not_visible()` (or `expect(loc).to_be_visible()`)

### App Lifecycle & Deep Links (Native, React Native & Expo)
- `app.install(path)` — installs `.apk` (Android via ADB `SYNC` + `pm install -r -g`) or `.app` (iOS `simctl install`)
- `app.launch(app_id=None)` / `app.terminate(app_id=None)` / `app.clear_state(app_id=None)` (`app.clearState()` in TS)
- `app.open_deep_link(url)` (`app.openDeepLink(url)` in TS) — opens custom URI schemes (`myapp://details`), default package/bundle schemes (`com.example.shop://...`), Universal/App Links (`https://...`), and Expo Go development routes (`exp://127.0.0.1:8081/--/dashboard?user=QA`)
- `app.press_back()` (`app.pressBack()` in TS) — quiescence-gated system Back navigation
- `net.add_passthrough_host("*.googleapis.com")` (`net.addPassthroughHost(...)` in TS) — bypasses TLS MITM certificate termination via raw TCP splicing for hard cert-pinned third-party SDKs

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
Switch `[network] mode = "hermetic"` in CI (or `net.set_mode("hermetic")` per test). Any unmocked outbound HTTP/HTTPS or `ws://`/`wss://` call is blocked immediately with HTTP `599` and a ready-to-copy stub template in the response payload.

### 4. Real-Time WebSocket (`ws://` & `wss://`) Server-Push Mocking

Because Oxium terminates TLS `CONNECT` tunnels prior to HTTP `101 Switching Protocols`, `net.ws(path)` mocks both `ws://` and `wss://` streams seamlessly without stalling UI network-quiescence gates:

**Python (`pytest`):**
```python
def test_live_order_push(app, net):
    ws = net.ws("/v1/orders/stream")
    app.id("track_live_order_btn").tap()
    expect(ws).to_be_connected()

    ws.push_json({"order_id": "ORD-42", "status": "DRIVER_ARRIVED"})
    expect(app.id("live_order_banner")).to_have_text("Order ORD-42: DRIVER_ARRIVED")
    expect(ws).to_have_received_json({"type": "ACK", "order_id": "ORD-42"})
```

**TypeScript (`Vitest`):**
```ts
const ws = net.ws("/v1/orders/stream");
await app.id("track_live_order_btn").tap();
await expect(ws).toBeConnected();

ws.pushJson({ order_id: "ORD-42", status: "DRIVER_ARRIVED" });
await expect(app.id("live_order_banner")).toHaveText("Order ORD-42: DRIVER_ARRIVED");
await expect(ws).toHaveReceivedJson({ type: "ACK", order_id: "ORD-42" });
```

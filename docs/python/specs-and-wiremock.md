---
title: Specs, expect() & WireMock (Python)
description: Reference guide for Oxium's Python (pytest) SDK, synchronous locators, Rust-backed expect() assertions, stateful WireMock sequences, and WebSocket mocks.
---

# Writing Python Specs, `expect()` & WireMock

Oxium's Python SDK (`oxium`) is a thin, synchronous `PyO3` layer over Rust's `OxiumSession`. Every action releases the GIL and runs inside Rust's 3-frame `XXH3` UI quiescence loop and embedded MITM proxy.

---

## Rust-Backed Auto-Retrying `expect(...)` Assertions

Unlike one-shot WebDriver assertions that flake mid-animation, `expect(...)` polls inside Rust up to `timeout_ms`:

```python
from oxium import expect

# UI assertions
expect(app.id("submit_btn")).to_be_visible()
expect(app.id("loading_spinner")).not_to_be_visible()
expect(app.id("submit_btn")).to_be_enabled()
expect(app.id("terms_checkbox")).to_be_checked()
expect(app.id("total_price")).to_have_text("$49.00")
expect(app.id("order_banner")).to_contain_text("INV-")
expect(app.id("total_price")).to_match_text(r"^\$\d+\.\d{2}$")
expect(app.role("listitem")).to_have_count(3)

# Network assertions
expect(stub).to_have_been_called(times=2)
expect(net).to_have_called("POST", "/v2/payments", times=2)
expect(net).to_have_no_unmocked_requests()
```

---

## Cross-Platform Locators (`app`)

Prefer semantic selectors so the same spec runs on Android, iOS, and React Native:

```python
def test_navigation(app):
    # 1. Test ID (RN testID, Android resource-id, Compose testTag, iOS accessibilityIdentifier)
    app.id("email_input").type_text("user@corp.io")

    # 2. Accessibility Label (contentDescription / accessibilityLabel)
    app.label("Close Dialog").tap()

    # 3. Role + Visible Text
    app.role("button", text="Pay Now").tap()

    # 4. Placeholder / Exact Text / Substring Text
    app.placeholder("Search orders").type_text("INV-2049")
    app.text("Order #INV-2049").assert_visible()
    app.text_contains("INV-2049").assert_visible()

    # 5. Live PNG Screenshot (returns bytes and optionally saves to disk)
    png_bytes = app.screenshot("artifacts/manual_check.png")
```

### Supported Atomic Actions on `ElementLocator`

- `.tap(timeout_ms=None)`
- `.double_tap(timeout_ms=None)`
- `.long_press(duration_ms=600)`
- `.type_text(text, clear_first=True)`
- `.clear_text()`
- `.swipe(dx, dy, duration_ms=250)`
- `.scroll_until_visible(max_swipes=5, dx=0, dy=-500)` — atomically scrolls virtualized lists (`RecyclerView`, `LazyColumn`, `FlatList`, `UITableView`) until the element settles across 3 frames
- `.assert_visible()` / `.assert_not_visible()`

### App Lifecycle & Deep Links

- `app.install(path)` — installs `.apk` (Android) or `.app` (iOS Simulator)
- `app.launch(app_id=None)` / `app.terminate(app_id=None)` / `app.clear_state(app_id=None)`
- `app.open_deep_link(url)` — opens custom URI schemes (`myapp://details`), Universal/App Links (`https://...`), and Expo Go routes (`exp://127.0.0.1:8081/--/dashboard?user=QA`)
- `app.press_back()` — quiescence-gated system Back navigation
- `net.add_passthrough_host("*.googleapis.com")` — raw TCP splicing for cert-pinned third-party SDKs

---

## WireMock & MITM Network Control (`net`)

### 1. Shared Static WireMock Files (`mappings/*.json` & `__files/*`)

Point `wiremock_dirs = ["tests/mocks"]` in `oxium.toml` to load baseline WireMock JSON mappings automatically at session startup:

```json
{
  "id": "baseline-login",
  "priority": 5,
  "request": { "method": "POST", "urlPath": "/v1/auth/login" },
  "response": {
    "status": 200,
    "jsonBody": { "user": "Enterprise QA", "balance": "$18,750.00" }
  }
}
```

### 2. Per-Test Dynamic Overrides & Stateful Sequences

Dynamic stubs default to `priority = 1` (overriding baseline static mappings of `priority = 5`) and **auto-reset after every test**:

```python
def test_payment_gateway_retry(app, net):
    stub = (
        net.sequence("POST", "/v2/payments")
        .then_respond(503, json_body={"retryable": True}, delay_ms=50)
        .then_respond(200, json_body={"message": "Payment confirmed"})
        .register()
    )

    app.role("button", text="Pay Now").tap()
    expect(app.text("Payment confirmed")).to_be_visible()
    expect(stub).to_have_been_called(times=2)
```

### 3. Hermetic CI Mode (`599` Leak Blocking)

Set `[network] mode = "hermetic"` in `oxium.toml` (or `net.set_mode("hermetic")` per test). Any unmocked outbound HTTP/HTTPS or `ws://`/`wss://` call is blocked immediately with HTTP `599` and a ready-to-copy stub template.

### 4. Real-Time WebSocket (`ws://` & `wss://`) Server-Push Mocking

```python
def test_live_order_push(app, net):
    ws = net.ws("/v1/orders/stream")
    app.id("track_live_order_btn").tap()
    expect(ws).to_be_connected()

    ws.push_json({"order_id": "ORD-42", "status": "DRIVER_ARRIVED"})
    expect(app.id("live_order_banner")).to_have_text("Order ORD-42: DRIVER_ARRIVED")
    expect(ws).to_have_received_json({"type": "ACK", "order_id": "ORD-42"})
```

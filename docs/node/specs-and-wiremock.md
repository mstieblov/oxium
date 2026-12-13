---
title: Specs, expect() & WireMock (Node.js / TS)
description: Reference guide for Oxium's TypeScript (Vitest / napi-rs) SDK, async locators, Rust-backed expect() assertions, stateful WireMock sequences, and WebSocket mocks.
---

# Writing TypeScript Specs, `expect()` & WireMock

Oxium's Node.js SDK (`oxium`) is a strongly typed `napi-rs` binding over Rust's `OxiumSession`. All UI actions and `expect(...)` assertions return Promises backed by Rust's 3-frame `XXH3` UI quiescence loop and embedded MITM proxy.

---

## Rust-Backed Auto-Retrying `expect(...)` Assertions

Unlike one-shot WebDriver assertions that flake mid-animation, `await expect(...)` polls inside Rust up to `timeoutMs`:

```ts
import { expect } from "oxium";

// UI assertions
await expect(app.id("submit_btn")).toBeVisible();
await expect(app.id("loading_spinner")).notToBeVisible();
await expect(app.id("submit_btn")).toBeEnabled();
await expect(app.id("terms_checkbox")).toBeChecked();
await expect(app.id("total_price")).toHaveText("$49.00");
await expect(app.id("order_banner")).toContainText("INV-");
await expect(app.id("total_price")).toMatchText(/^\$\d+\.\d{2}$/);
await expect(app.role("listitem")).toHaveCount(3);

// Network assertions
await expect(stub).toHaveBeenCalled({ times: 2 });
await expect(net).toHaveCalled("POST", "/v2/payments", { times: 2 });
await expect(net).toHaveNoUnmockedRequests();
```

---

## Cross-Platform Locators (`app`)

Prefer semantic selectors so the same spec runs on Android, iOS, and React Native:

```ts
// 1. Test ID (RN testID, Android resource-id, Compose testTag, iOS accessibilityIdentifier)
await app.id("email_input").typeText("user@corp.io");

// 2. Accessibility Label (contentDescription / accessibilityLabel)
await app.label("Close Dialog").tap();

// 3. Role + Visible Text
await app.role("button", { text: "Pay Now" }).tap();

// 4. Placeholder / Exact Text / Substring Text
await app.placeholder("Search orders").typeText("INV-2049");
await app.text("Order #INV-2049").assertVisible();
await app.textContains("INV-2049").assertVisible();

// 5. Live PNG Screenshot (returns Buffer and optionally saves to disk)
const pngBytes = await app.screenshot("artifacts/manual_check.png");
```

### Supported Atomic Actions on `ElementLocator`

- `.tap({ timeoutMs })`
- `.doubleTap({ timeoutMs })`
- `.longPress(600)`
- `.typeText(text, { clearFirst: true })`
- `.clearText()`
- `.swipe(dx, dy, 250)`
- `.scrollUntilVisible({ maxSwipes: 5, dx: 0, dy: -500 })` — atomically scrolls virtualized lists (`RecyclerView`, `LazyColumn`, `FlatList`, `UITableView`) until the element settles across 3 frames
- `.assertVisible()` / `.assertNotVisible()`

### App Lifecycle & Deep Links

- `await app.install(path)` — installs `.apk` (Android) or `.app` (iOS Simulator)
- `await app.launch(appId?)` / `await app.terminate(appId?)` / `await app.clearState(appId?)`
- `await app.openDeepLink(url)` — opens custom URI schemes (`myapp://details`), Universal/App Links (`https://...`), and Expo Go routes (`exp://127.0.0.1:8081/--/dashboard?user=QA`)
- `await app.pressBack()` — quiescence-gated system Back navigation
- `net.addPassthroughHost("*.googleapis.com")` — raw TCP splicing for cert-pinned third-party SDKs

---

## WireMock & MITM Network Control (`net`)

### 1. Shared Static WireMock Files (`mappings/*.json` & `__files/*`)

Point `wiremock_dirs = ["tests/mocks"]` in `oxium.toml` (or call `net.loadWiremockDir("tests/mocks")`) to load baseline WireMock JSON mappings automatically:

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

Dynamic stubs default to `priority = 1` (overriding baseline static mappings of `priority = 5`):

```ts
const stub = net
  .sequence("POST", "/v2/payments")
  .thenRespond(503, { jsonBody: { retryable: true }, delayMs: 50 })
  .thenRespond(200, { jsonBody: { message: "Payment confirmed" } })
  .register();

await app.role("button", { text: "Pay Now" }).tap();
await expect(app.text("Payment confirmed")).toBeVisible();
await expect(stub).toHaveBeenCalled({ times: 2 });
```

### 3. Hermetic CI Mode (`599` Leak Blocking)

Set `[network] mode = "hermetic"` in `oxium.toml` (or `net.setMode("hermetic")`). Any unmocked outbound HTTP/HTTPS or `ws://`/`wss://` call is blocked immediately with HTTP `599` and a ready-to-copy stub template.

### 4. Real-Time WebSocket (`ws://` & `wss://`) Server-Push Mocking

```ts
const ws = net.ws("/v1/orders/stream");
await app.id("track_live_order_btn").tap();
await expect(ws).toBeConnected();

ws.pushJson({ order_id: "ORD-42", status: "DRIVER_ARRIVED" });
await expect(app.id("live_order_banner")).toHaveText("Order ORD-42: DRIVER_ARRIVED");
await expect(ws).toHaveReceivedJson({ type: "ACK", order_id: "ORD-42" });
```

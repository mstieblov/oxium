---
title: JVM Specs & NetMock
description: Selectors, atomic UI actions, WireMock stubs, WebSocket mocking, device controls, and assertions for Java and Kotlin.
---

The Java (`io.oxium`) and Kotlin (`io.oxium.kotlin`) SDKs provide full parity with Python and TypeScript for atomic UI actions, hybrid quiescence assertions, WireMock stubbing, WebSocket mocking, device controls, and reporting.

## Selectors

Use `app` helpers or construct immutable `Selector` instances directly:

- `app.id("login_submit_btn")` — matches cross-platform `test_id` / `resource-id` / `accessibilityIdentifier`
- `app.text("Payment confirmed")` — exact visible text match
- `app.textContains("confirmed")` — substring match
- `app.label("Close")` — accessibility label match
- `app.placeholder("Email")` — placeholder/hint text match
- `app.role("button", "Pay Now")` — combined `role` + `text` selector
- `app.id("card").text("Buy")` — scoped descendant selector (`within`)

## Atomic UI Actions

Every method executes as a single host-to-device roundtrip with quiescence verification inside Rust:

- `tap()`, `doubleTap()`, `longPress(durationMs)`
- `typeText(text)`, `typeText(text, clearFirst, imeAction, timeoutMs)`, `clearText()`
- `swipe(dx, dy, durationMs)`, `scrollUntilVisible(maxSwipes, dx, dy, durationMs)`
- `pinch(scalePercent, durationMs)`, `setValue(value)`, `dragTo(target, durationMs)`
- `customAction(actionLabel)`, `queryJson()`

## NetMock (WireMock + WebSockets + Shaping)

```java
// Single stub
StubHandle user = net.stub("GET", "/v1/me")
    .status(200)
    .jsonBody(Map.of("id", "u_1", "name", "Enterprise QA"))
    .header("X-Oxium", "jvm")
    .fixedDelayMs(50)
    .register();

// Stateful retry sequence
StubHandle payments = net.sequence("POST", "/v2/payments")
    .thenRespond(503, Map.of("error", "gateway_timeout"))
    .thenRespond(200, Map.of("message", "Payment confirmed"))
    .register();

// Network modes & conditions
net.setMode("hermetic"); // passthrough | hybrid | hermetic
net.setConditions(false, 120, 1000, 500, 2);
net.clearConditions();
net.addPassthroughHost("cdn.example.com");
net.addIdleIgnoreUrl("/telemetry");

// WebSocket channel
NetMock.WsChannel ws = net.ws("/ws/ticker");
ws.addAutoReply("ping", "pong");
ws.pushText("{\"event\":\"connected\"}");
ws.close();
```

### Kotlin DSL

```kotlin
val user = net.stub("GET", "/v1/me") {
    status(200)
    json(mapOf("id" to "u_1", "name" to "Enterprise QA"))
}

val ws = net.wsChannel("/ws/ticker") {
    addAutoReply("ping", "pong")
    pushText("{\"event\":\"connected\"}")
}
ws.close()
```

## Assertions

All assertions are auto-retrying inside Rust's quiescence loop:

- **UI:** `toBeVisible()`, `notToBeVisible()`, `toBeEnabled()`, `toBeDisabled()`, `toBeChecked()`, `notToBeChecked()`, `toBeFocused()`, `toHaveText(expected)`, `toContainText(substring)`, `toMatchText(pattern)`, `toHaveCount(count)`
- **Stub:** `toHaveBeenCalled(times)`, `toHaveBeenCalledAtLeast(minTimes)`
- **Network:** `toHaveNoUnmockedRequests()`, `toHaveCalled(method, urlPath, times)`

## Device Controls & Lifecycle

- Appearance, font scale, locale, timezone, GPS location, battery, connectivity, biometrics, clipboard, keyboard, contexts, orientation, rotation
- App install, launch, terminate, clear state, deep links, permissions, file push/pull, media injection, background/foreground, app state
- UiAutomation parity: `performGlobalAction`, `clearCache`, `findFocusJson`, `setServiceConfigJson`, `waitForIdle`, `frameStatsJson`, `listDisplaysJson`, `takeAccessibilityEventsJson`
- Test lifecycle & reporting: `beginTest(name)`, `finishTest(passed, failureMessage)`, `flushSuiteReports()`

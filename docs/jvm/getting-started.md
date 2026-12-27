---
title: JVM (Java & Kotlin) Getting Started
description: Zero-logic JNI bindings and fluent Java/Kotlin SDKs for running deterministic Oxium mobile E2E tests on the JVM.
---

Oxium ships zero-logic JNI bindings for the JVM via `crates/oxium-jvm` (`liboxium_jvm`), paired with two lightweight packages:

- **`io.oxium:oxium`** (`packages/oxium-jvm`) — Java 17+ core SDK with zero external runtime dependencies.
- **`io.oxium:oxium-kotlin`** (`packages/oxium-kotlin`) — Idiomatic Kotlin DSL layered directly over `io.oxium:oxium`.

All selector matching, quiescence verification, socket multiplexing, MITM TLS interception, WireMock stub evaluation, and causal recording execute inside the shared Rust core.

## Requirements

- **JDK 17+** (tested with OpenJDK 21 LTS)
- **Kotlin 2.1+** (optional, for the Kotlin DSL)
- **Rust 1.100+** (if building `liboxium_jvm` from source)

## Build from source

```sh
cargo build --release -p oxium-jvm
```

Point the JVM at the compiled shared library using either:

- System property: `-Doxium.native.path=/path/to/liboxium_jvm.so` (`.dylib` on macOS, `.dll` on Windows)
- Environment variable: `OXIUM_NATIVE_PATH=/path/to/liboxium_jvm.so`
- Bundled classpath resource under `/native/<os>-<arch>/<libname>`
- Standard `java.library.path` lookup (`System.loadLibrary("oxium_jvm")`)

## Gradle dependencies

```kotlin
dependencies {
    testImplementation("io.github.mstieblov:oxium:0.11.1")
    // Optional Kotlin DSL:
    testImplementation("io.github.mstieblov:oxium-kotlin:0.11.1")
}
```

## Quick start (Java)

```java
import io.oxium.Oxium;
import io.oxium.OxiumSession;
import java.util.Map;
import static io.oxium.OxiumAssertions.expect;

try (OxiumSession oxium = Oxium.connect("android")) {
    var app = oxium.app();
    var net = oxium.net();

    var stub = net.sequence("POST", "/v2/payments")
        .thenRespond(503, Map.of("error", "gateway_timeout"))
        .thenRespond(200, Map.of("message", "Payment confirmed"))
        .register();

    app.id("email_input").typeText("qa@oxium.dev");
    app.id("login_submit_btn").tap();
    expect(app.id("dashboard_greeting")).toHaveText("Hello, Enterprise QA");

    app.role("button", "Pay Now").tap();
    expect(app.text("Payment confirmed")).toBeVisible();
    expect(stub).toHaveBeenCalled(2);
    expect(net).toHaveNoUnmockedRequests();
}
```

## Quick start (Kotlin)

```kotlin
import io.oxium.kotlin.*

oxiumSession(target = "android") {
    val stub = net.sequence("POST", "/v2/payments") {
        respond(503, mapOf("error" to "gateway_timeout"))
        respond(200, mapOf("message" to "Payment confirmed"))
    }

    app.id("email_input").typeText("qa@oxium.dev")
    app.id("login_submit_btn").tap()
    expect(app.id("dashboard_greeting")).toHaveText("Hello, Enterprise QA")

    app.role("button", "Pay Now").tap()
    expect(app.text("Payment confirmed")).toBeVisible()
    expect(stub).toHaveBeenCalled(2)
    expect(net).toHaveNoUnmockedRequests()
}
```

## Error mapping

| Condition | JVM Exception |
| :--- | :--- |
| Invalid selector JSON, network mode, orientation, or argument | `java.lang.IllegalArgumentException` |
| UI action / quiescence / NetMock assertion failure | `io.oxium.OxiumAssertionError` (extends `AssertionError`) |
| Transport, config, or closed-session lifecycle error | `io.oxium.OxiumException` (extends `RuntimeException`) |

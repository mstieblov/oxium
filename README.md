<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/logos/oxium-horizontal-dark.svg" />
  <source media="(prefers-color-scheme: light)" srcset="assets/logos/oxium-horizontal-light.svg" />
  <img src="assets/logos/oxium-horizontal-light.svg" alt="Oxium" width="320" />
</picture>

Mobile UI & network automation engine written in Rust.<br />
Android & iOS · Native & React Native · Python, TypeScript, Java & Kotlin.

<p>
  <a href="https://crates.io/crates/oxium-sdk"><img src="https://img.shields.io/crates/v/oxium-sdk?style=flat-square&logo=rust&logoColor=white&label=crates.io&color=151D32" alt="crates.io" /></a>
  <a href="https://pypi.org/project/oxium/"><img src="https://img.shields.io/pypi/v/oxium?style=flat-square&logo=pypi&logoColor=white&label=pypi&color=151D32" alt="PyPI" /></a>
  <a href="https://www.npmjs.com/package/oxium"><img src="https://img.shields.io/npm/v/oxium?style=flat-square&logo=npm&logoColor=white&label=npm&color=151D32" alt="npm" /></a>
  <a href="https://github.com/mstieblov/oxium/pkgs/container/oxium"><img src="https://img.shields.io/badge/ghcr.io-oxium-151D32?style=flat-square&logo=docker&logoColor=white" alt="GHCR" /></a>
  <a href="https://docs.rs/oxium-sdk"><img src="https://img.shields.io/docsrs/oxium-sdk?style=flat-square&logo=docsdotrs&logoColor=white&color=151D32" alt="docs.rs" /></a>
  <a href="LICENSE-APACHE"><img src="https://img.shields.io/badge/license-Apache--2.0%20%2F%20MIT-151D32?style=flat-square" alt="License: Apache-2.0 OR MIT" /></a>
  <br />
  <a href="https://crates.io/crates/oxium-sdk"><img src="https://img.shields.io/crates/d/oxium-sdk.svg?style=flat-square&logo=rust&logoColor=white&label=crates.io%20downloads&color=151D32" alt="crates.io downloads" /></a>
  <a href="https://www.npmjs.com/package/oxium"><img src="https://img.shields.io/npm/dt/oxium.svg?style=flat-square&logo=npm&logoColor=white&label=npm%20downloads&color=151D32" alt="npm downloads" /></a>
  <a href="https://pepy.tech/projects/oxium"><img src="https://img.shields.io/pepy/dt/oxium.svg?style=flat-square&logo=pypi&logoColor=white&label=PyPI%20downloads&color=151D32" alt="PyPI downloads" /></a>
</p>

[Install](#install) · [Example](#example) · [Comparison](#comparison) · [Benchmarks](#benchmarks) · [CLI](#cli) · [Docs](docs/overview.md) · [Changelog](CHANGELOG.md)

</div>

---

### Why Oxium

<table>
  <tr>
    <td width="50%" valign="top">
      <strong>2–8 ms binary IPC</strong><br />
      <sub>16B <code>FrameHeader</code> + 48B <code>FlatUiNode</code> arena over multiplexed sockets vs <code>400–1800 ms</code> HTTP/XML dumps.</sub>
    </td>
    <td width="50%" valign="top">
      <strong>Hybrid quiescence</strong><br />
      <sub>Two-tier structural (<code>XXH3</code>) + Target-ROI visual quiescence paired with NetMock network-idle gates.</sub>
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <strong>Embedded NetMock</strong><br />
      <sub>Per-device isolated <code>hyper</code> + <code>rustls</code> HTTPS <code>CONNECT</code> and <code>ws://</code>/<code>wss://</code> proxy with JSON stubs and sequences.</sub>
    </td>
    <td width="50%" valign="top">
      <strong>Causal recorder</strong><br />
      <sub>Correlates touches and API traffic into <code>pytest</code> or <code>Vitest</code> specs with sanitized mock mappings.</sub>
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <strong>Zero-I/O on pass</strong><br />
      <sub>In-RAM ring buffer (<code>0</code> disk writes on pass); dumps HTML, Perfetto trace, HAR 1.2, and JUnit XML on failure.</sub>
    </td>
    <td width="50%" valign="top">
      <strong>Built-in MCP</strong><br />
      <sub><code>oxium mcp</code> serves compact semantic UI digests, live stubbing, and full <code>UiAutomation</code> parity actions over stdio.</sub>
    </td>
  </tr>
</table>

### Architecture

```mermaid
flowchart LR
    Specs["pytest / Vitest / JUnit / Kotlin Specs"] -->|"PyO3 / napi-rs / JNI"| Core["Oxium Rust Core (Tokio)"]
    MCP["AI Agent (oxium mcp)"] -->|"stdio"| Core
    Core <-->|"16B Header + 48B FlatUiNode"| Android["Android Daemon (UID 2000)"]
    Core <-->|"16B Header + 48B FlatUiNode"| iOS["iOS XCTest Daemon"]
    App["Mobile App (Native / RN)"] <-->|"HTTPS / WS"| NetMock["Embedded NetMock Proxy"]
    NetMock <--> Core
    Core -->|"on failure"| Reports["HTML · Perfetto · HAR · JUnit"]
```

### Install

```sh
cargo install oxium-cli        # CLI binary
pip install oxium              # Python (pytest · PyO3 abi3)
npm install -D oxium vitest                    # TypeScript (Vitest · napi-rs)
docker pull ghcr.io/mstieblov/oxium:latest     # CLI container (Alpine musl)
cargo build -p oxium-jvm                       # JVM JNI library (Java & Kotlin)
```

> [!TIP]
> Run `oxium doctor` after installing to verify ADB, `simctl`, and the local NetMock Root CA.

### Example

```python
from oxium import expect

def test_payment_retry(app, net):
    stub = (
        net.sequence("POST", "/v2/payments")
        .then_respond(503, json_body={"error": "gateway_timeout"})
        .then_respond(200, json_body={"message": "Payment confirmed"})
        .register()
    )

    app.id("email_input").type_text("qa@oxium.dev")
    app.id("login_submit_btn").tap()
    expect(app.id("dashboard_greeting")).to_have_text("Hello, Enterprise QA")

    app.role("button", text="Pay Now").tap()
    expect(app.text("Payment confirmed")).to_be_visible()
    expect(stub).to_have_been_called(times=2)
    expect(net).to_have_no_unmocked_requests()
```

<details>
<summary><strong>TypeScript (Vitest)</strong></summary>

```ts
import { test } from "vitest";
import { connect, expect } from "oxium";

test("payment retry", async () => {
  const { app, net } = await connect();
  const stub = net
    .sequence("POST", "/v2/payments")
    .thenRespond(503, { jsonBody: { error: "gateway_timeout" } })
    .thenRespond(200, { jsonBody: { message: "Payment confirmed" } })
    .register();

  await app.id("email_input").typeText("rn-dev@oxium.dev");
  await app.id("login_submit_btn").tap();
  await expect(app.id("dashboard_greeting")).toHaveText("Hello, Enterprise QA");

  await app.role("button", { text: "Pay Now" }).tap();
  await expect(app.text("Payment confirmed")).toBeVisible();
  await expect(stub).toHaveBeenCalled({ times: 2 });
  await expect(net).toHaveNoUnmockedRequests();
});
```

</details>

<details>
<summary><strong>Java (JUnit 5)</strong></summary>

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

</details>

<details>
<summary><strong>Kotlin DSL</strong></summary>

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

</details>

### Comparison

| | Appium | Detox | Maestro | **Oxium** |
| :--- | :--- | :--- | :--- | :--- |
| **Runtime** | Node.js + Java | Node.js | JVM | **Rust (`Tokio`)** |
| **Wire protocol** | HTTP/XML (`400–1800 ms`) | WS + RN hooks | gRPC | **16B binary + 48B arena (`2–8 ms`)** |
| **Sync** | Manual waits | RN grey-box | Black-box YAML | **Hybrid `XXH3` + ROI + net idle** |
| **Network mock** | External | None | None | **Embedded HTTPS / WS NetMock** |
| **Test DSL** | Multi-client | JS / TS | YAML | **Python · TypeScript · Java · Kotlin** |
| **Failure traces** | Video / XML | Basic | Cloud | **RAM ring buffer → HTML / Perfetto / HAR** |

### CLI

```sh
oxium doctor                                      # Validate config, CA, ADB, and iOS simulators
oxium run --runner auto                           # Run pytest or Vitest specs with oxium.toml
oxium run --runner pytest -- -k test_login        # Forward extra args to pytest
oxium mock-verify --dir tests/mocks               # Validate WireMock JSON stubs
oxium ca-export --out-dir .oxium-cache/ca         # Export MITM Root CA cert & key
oxium android-netsec --res-dir app/src/debug/res  # Generate Android network security config
oxium record --demo                               # Run self-contained virtual recorder demo
oxium record --target android --out tests/flow.py # Record live UI + network flow to pytest
oxium report --dir reports                        # Inspect suite report summary
oxium mcp --profile core --read-only              # Start stdio MCP server for AI agents
oxium help <COMMAND>                              # Show detailed usage for a command
```

<details>
<summary><strong>Supported platforms</strong></summary>

| Platform | Minimum | Targets & TLS trust |
| :--- | :--- | :--- |
| **Android** | API 28 | **Battle-tested on Linux** — emulators & USB devices (`app_process`, UID 2000), verified through Android 18 Beta 2 (`preview_sdk=3802`, 16 KB pages). Debug `network_security_config.xml` or system CA overlay (API 34+ Conscrypt APEX). |
| **Wear OS** | API 28 | Android watches via USB/wireless ADB — verified live on OnePlus Watch (`OPWWE251`, Android 14 / API 34, `466×466`). Supports `rotary_scroll`, `press_key` (`stem_primary`, `stem_1`–`3`, `wakeup`), and screen-relative swipe clamping. |
| **Android TV** | API 28 | Android TV / Google TV devices & emulators — supports `press_key` (D-pad, remote, media, `search`, `app_switch`, long-press) and `focus_with_dpad`. *(Live TV hardware verification pending.)* |
| **iOS** | iOS 16 | **Verified on macOS (Xcode 27.3 / iOS 27.3 Simulator, `iPhone 18 Pro`)** — Swift 6 `OxiumIOSDaemon` (`arm64` + `x86_64`), zero-prompt `simctl keychain add-root-cert`, `SIMCTL_CHILD_HTTP_PROXY` + NetMock quiescence matrix, and real-app `UIKitCatalog.app` automation via Python SDK & `oxium mcp`. Physical devices use `devicectl` + `iproxy` + `xcodebuild` *(physical device verification pending)*. |

**Prebuilt host targets (CLI, PyPI wheels & npm `optionalDependencies`):** Linux `x86_64`/`arm64` (`gnu` + `musl`), macOS `arm64`/`x86_64`, and Windows `x86_64`/`arm64` *(Windows & Linux cover Android and virtual devices; iOS requires macOS/Xcode)*.

</details>

<details>
<summary><strong>NetMock (HTTP, WebSocket, GraphQL &amp; network conditions)</strong></summary>

Every device worker runs an isolated `hyper` + `rustls` MITM proxy (`oxium-netmock`) with dynamic ECDSA P-256 leaf certificates—zero shared state between parallel tests or devices.

| Protocol | Capabilities |
| :--- | :--- |
| **HTTP / HTTPS** | WireMock-compatible JSON stubs (`mappings/*.json` + `__files/`), retry sequences, stateful scenarios, header/query/body matchers, `matchesJsonPath`, and strict unmocked-request assertions (`expect(net).to_have_no_unmocked_requests()`). |
| **WebSocket (`ws://` / `wss://`)** | Full-duplex proxy interception with scriptable frame matching, server push replies, and `graphql-transport-ws` frame helpers. |
| **GraphQL** | Spec-aligned operation matching via `WireMockRequestPattern.graphql` for `POST` JSON (single & batched), `POST application/graphql`, and `GET` query params—including fragments, directives, aliases, and shorthand queries. |

**Network conditions (per device & declarative in `oxium.toml`):**

```toml
[network]
conditions_preset = "slow_3g" # normal | offline | edge | slow_3g | fast_3g | lossy

[network.conditions]
latency_ms = 320              # optional field override
packet_loss_percent = 5       # 0..=100 (drops with HTTP 503)
```

| Preset | Latency | Download / Upload | Packet Loss | Offline |
| :--- | :--- | :--- | :--- | :--- |
| `normal` | `0 ms` | Uncapped | `0%` | `false` |
| `offline` | — | — | — | `true` |
| `edge` | `400 ms` | `240 / 120 kbps` | `0%` | `false` |
| `slow_3g` | `250 ms` | `500 / 250 kbps` | `2%` | `false` |
| `fast_3g` | `120 ms` | `1,600 / 750 kbps` | `0%` | `false` |
| `lossy` | `150 ms` | Uncapped | `15%` | `false` |

Override per test via `net.set_conditions(...)` / `net.setConditions(...)` (reverts automatically on `reset_test_scope()`). See [Network & NetMock](docs/guides/network-and-wiremock.mdx), [Matching Reference](docs/guides/wiremock-matching-reference.md), and [Network Conditions](docs/device-controls/network-conditions.mdx).

</details>

<details>
<summary><strong>Benchmarks</strong></summary>

Isolated Android API 34 (`oxium_api34`, headless, animations disabled) running the exact same 15-step native app flow (`com.oxium.benchapp`) sequentially with full device daemon cleanup between tools (warm median: 5 runs for Oxium, 3 runs each for Detox/Appium/Maestro).

```text
Total Wall-Clock Time per Run (lower is better)
────────────────────────────────────────────────────────────────────
Oxium   (v1.1.0 .so)   ██████                         6.26 s   1.00×
Detox   (20.51.4)      ██████████                    11.22 s   1.79×
Appium  (UiAutomator2) █████████████                 14.23 s   2.27×
Maestro (2.14.0 CLI)   ████████████████████████████  47.08 s   7.53×
```

| Framework | Version | Startup / Launch | Flow Only | Total (Median) | vs Oxium | Raw Runs (ms) |
| :--- | :--- | ---: | ---: | ---: | ---: | :--- |
| **Oxium** | `v1.1.0` (release `.so`) | **76.0 ms** | **5,903.4 ms** | **6,256.1 ms** | **1.00×** | `6358.4`, `6256.1`, `6213.0`, `6295.7`, `6253.0` |
| **Detox** | `20.51.4` + Jest | 3,992.1 ms | 7,092.0 ms | 11,219.4 ms | **1.79× slower** | `11219.4`, `11084.1`, `11384.3` |
| **Appium** | `UiAutomator2@10.8.8` + WDIO | 3,042.8 ms | 10,625.7 ms | 14,228.9 ms | **2.27× slower** | `14812.1`, `14006.4`, `14228.9` |
| **Maestro** | `2.14.0` CLI | *(bundled)* | *(bundled)* | 47,077.8 ms | **7.53× slower** | `47077.8`, `48172.0`, `46528.2` |

- **Startup overhead:** Oxium's warm daemon connects in **76.0 ms** — **40× faster than Appium** (`3,042.8 ms`) and **53× faster than Detox** (`3,992.1 ms`).
- **Flow execution:** Black-box **Oxium** (`5.90 s`, zero app changes) beats gray-box in-process **Detox** (`7.09 s`) by **1.20×** and beats **Appium** (`10.63 s`) by **1.80×**.
- **Methodology:** Oxium cold warmup was `7.10 s` (`873.9 ms` startup; best warm run `6.21 s`); Maestro cold warmup was `50.30 s`; Appium excludes local HTTP server boot; Detox full 3-run CLI suite including Jest was `35.99 s` (plus `1m 26s` Gradle build, using a 12-line `ReactNativeVersion.java` shim + `okhttp:4.12.0` strictly in `src/androidTest/`).

</details>

<details>
<summary><strong>Workspace crates</strong></summary>

| Crate | Purpose |
| :--- | :--- |
| [`oxium-protocol`](crates/oxium-protocol) | 16B `FrameHeader`, LZ4 framing, 48B `FlatUiNode` arena, `XXH3` hash, selector IR |
| [`oxium-netmock`](crates/oxium-netmock) | `hyper` + `rustls` HTTPS `CONNECT` & `ws://`/`wss://` proxy, JSON stubs |
| [`oxium-adb`](crates/oxium-adb) | Pure-Rust ADB smart-socket & `SYNC` client |
| [`oxium-ios`](crates/oxium-ios) | `simctl` / `devicectl` / `XCTest` lifecycle & socket transport |
| [`oxium-core`](crates/oxium-core) | Session supervisor, parallel `DevicePool`, hybrid quiescence loop |
| [`oxium-recorder`](crates/oxium-recorder) | Causal touch + HTTP correlator → `pytest` / `Vitest` + JSON mocks |
| [`oxium-reporter`](crates/oxium-reporter) | RAM ring buffer, HTML viewer, Perfetto, HAR 1.2, JUnit XML |
| [`oxium-mcp`](crates/oxium-mcp) | JSON-RPC 2.0 stdio MCP server (10 tools, 3 resources) |
| [`oxium-cli`](crates/oxium-cli) / [`oxium-sdk`](crates/oxium-sdk) | CLI binary & Rust umbrella crate |
| [`oxium-py`](crates/oxium-py) / [`oxium-node`](crates/oxium-node) | Zero-logic `PyO3` (`abi3`) & `napi-rs` bindings |

</details>

### Docs

- [Installation](docs/getting-started/installation.mdx) · [Writing Tests](docs/getting-started/writing-tests.mdx) · [API Reference](docs/api/app-driver.mdx)
- [NetMock & WebSockets](docs/guides/network-and-wiremock.mdx) · [POM & Best Practices](docs/guides/page-object-model.mdx) · [CI & Sharding](docs/ci/advisors-and-troubleshooting.md)
- [Architecture & Protocol](docs/modules-and-protocol.md) · [CLI & `oxium.toml`](docs/configuration-and-cli.md) · [Traces & Reporters](docs/reporting-and-traces.md) · [MCP Server](docs/agentic-mcp.md)

### License

Dual-licensed under [Apache-2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT), at your option.

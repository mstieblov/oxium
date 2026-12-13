<p align="center">
  <img src="assets/banners/github-readme-banner.svg" alt="Oxium — Mobile Automation Engine Built with Rust" width="100%" />
</p>

<p align="center">
  <a href="Cargo.toml"><img src="https://img.shields.io/badge/Rust-1.100%2B-CE422B.svg?logo=rust&logoColor=white" alt="Rust 1.100+" /></a>
  <a href="#supported-platform-matrix"><img src="https://img.shields.io/badge/Android-API%2028%2B-34A853.svg?logo=android&logoColor=white" alt="Android API 28+" /></a>
  <a href="#supported-platform-matrix"><img src="https://img.shields.io/badge/iOS-16%2B-007AFF.svg?logo=apple&logoColor=white" alt="iOS 16+" /></a>
  <a href="pyproject.toml"><img src="https://img.shields.io/badge/Python-3.10%2B-3776AB.svg?logo=python&logoColor=white" alt="Python 3.10+" /></a>
  <a href="packages/oxium/package.json"><img src="https://img.shields.io/badge/TypeScript-Node%20%2F%20Vitest-3178C6.svg?logo=typescript&logoColor=white" alt="TypeScript (Node / Vitest)" /></a>
  <a href="LICENSE-APACHE"><img src="https://img.shields.io/badge/License-Apache--2.0%20%2F%20MIT-5C6BC0.svg" alt="License: Apache-2.0 OR MIT" /></a>
  <br />
  <a href="https://crates.io/crates/oxium-sdk"><img src="https://img.shields.io/crates/v/oxium-sdk.svg?label=crates.io&logo=rust&logoColor=white" alt="crates.io: oxium-sdk" /></a>
  <a href="https://docs.rs/oxium-sdk"><img src="https://img.shields.io/docsrs/oxium-sdk?logo=docsdotrs&logoColor=white" alt="docs.rs: oxium-sdk" /></a>
  <a href="https://www.npmjs.com/package/oxium"><img src="https://img.shields.io/npm/v/oxium.svg?logo=npm&logoColor=white" alt="npm: oxium" /></a>
  <a href="https://pypi.org/project/oxium/"><img src="https://img.shields.io/pypi/v/oxium.svg?logo=pypi&logoColor=white" alt="PyPI: oxium" /></a>
  <br />
  <a href="https://crates.io/crates/oxium-sdk"><img src="https://img.shields.io/crates/d/oxium-sdk.svg?label=crates.io%20downloads&logo=rust&logoColor=white" alt="crates.io downloads: oxium-sdk" /></a>
  <a href="https://www.npmjs.com/package/oxium"><img src="https://img.shields.io/npm/dt/oxium.svg?label=npm%20downloads&logo=npm&logoColor=white" alt="npm downloads: oxium" /></a>
  <a href="https://pepy.tech/projects/oxium"><img src="https://img.shields.io/pepy/dt/oxium.svg?label=PyPI%20downloads&logo=pypi&logoColor=white" alt="PyPI downloads: oxium" /></a>
</p>

<h3 align="center">An open-source, Rust-powered mobile automation engine.</h3>

<p align="center">
  <strong>Native speed. Precise control.</strong><br />
  Deterministic mobile UI &amp; network automation for <strong>Native</strong> (Android &amp; iOS) and <strong>React Native</strong>.<br />
  Free to use, modify, and distribute under <a href="LICENSE-APACHE">Apache-2.0</a> or <a href="LICENSE-MIT">MIT</a>.
</p>

**Oxium** is a fully open-source, enterprise-grade, deterministic mobile UI and network automation engine written in **Rust** for **Native** (Android Views / Jetpack Compose, iOS UIKit / SwiftUI) and **React Native** (Paper & Fabric) apps.

It replaces chatty WebDriver HTTP/XML middleware (Appium), brittle framework-internal hooks (Detox), and external JVM/Python proxy processes with a **single Rust engine**, **flat binary memory arenas**, **embedded NetMock HTTPS proxy & stubbing (`oxium-netmock`)**, **zero-I/O flight-recorder traces**, and a **built-in MCP server** for agentic spec authoring.

---

## Why Oxium?

| Capability | Appium | Detox | Maestro | **Oxium** |
| :--- | :--- | :--- | :--- | :--- |
| **Host Runtime** | Node.js + Java drivers | Node.js | JVM | **Single static Rust engine (`Tokio`)** |
| **Device Wire Protocol** | Chatty HTTP JSON + XML dumps (`400–1800ms`) | Custom WS + Grey-box RN hooks | gRPC | **16B Binary Multiplexed Stream + 48B `FlatUiNode` Arena (`2–8ms`)** |
| **Native + React Native** | Black-box (flaky without sleeps) | Tightly coupled to RN internals | Black-box YAML | **Black-box 3-frame `XXH3` UI Quiescence + NetMock Network Idle** |
| **Test Authoring** | Multi-client boilerplate | JS/TS (`await` every line) | YAML only | **Python (`pytest` / `PyO3`) & TypeScript (`Vitest` / `napi-rs`) + Rust `expect()`** |
| **Network Mocking / Proxy** | External tools required | None built-in | None built-in | **Embedded Rust NetMock (`HTTP/HTTPS` + `ws://`/`wss://` proxy & stubs)** |
| **Causal UI + API Recorder** | UI-only inspector | None | UI-only studio | **Monotonic Touch + NetMock Correlator -> `pytest` / `Vitest` + JSON stubs** |
| **CI Flight Recorder** | Heavy video/XML logs always | Basic artifacts | Cloud-centric | **In-RAM Ring Buffer (`0` disk writes on pass) -> HTML, Perfetto, HAR, JUnit** |
| **Agentic AI MCP** | External slow XML wrappers | None | None | **Native `oxium mcp` (`~20x` smaller semantic UI digest + live MITM stubbing)** |

---

## Supported Platform Matrix

| Platform | Minimum Floor | Actively Tested in CI | Targets & NetMock TLS Trust |
| :--- | :--- | :--- | :--- |
| **Android** | **API 28** (Android 9) | API 30, 33, 34, 35, 36 | Emulators & physical USB devices (`app_process` UID 2000, `--min-api 28`). Debug builds via `network_security_config.xml`, plus automated system CA overlay (including API 34+ Conscrypt APEX) on rooted / `userdebug` emulators. |
| **iOS** | **iOS 16** | Latest 3 major iOS versions | iOS Simulators (`xcrun simctl` + zero-prompt keychain CA trust) & physical devices (`xcrun devicectl` + `iproxy` USB tunnel + `xcodebuild`). |

---

## Architecture Overview

```mermaid
flowchart LR
    Specs["Python Specs (pytest: app, net)"] -->|"PyO3 abi3 (GIL Detached)"| Core["Oxium Rust Core (Tokio)"]
    MCP["AI Agent (oxium mcp stdio)"] --> Core
    Core <-->|"16B FrameHeader + 48B FlatUiNode"| Android["Android app_process Daemon (UID 2000)"]
    Core <-->|"16B FrameHeader + 48B FlatUiNode"| IOS["iOS Swift XCTest Daemon"]
    AndroidApp["Mobile App (Native / Compose / SwiftUI / RN)"] <-->|"HTTPS CONNECT"| Proxy["Embedded Rust NetMock Proxy"]
    Proxy <--> Core
    Core --> Reports["Reports: Offline HTML, Perfetto, HAR 1.2, JUnit XML"]
```

---

## Quickstart

### 0. Install from Package Registries (`crates.io`, `PyPI`, & `npm`)

```bash
# Install the `oxium` CLI binary from crates.io
cargo install oxium-cli

# Or embed the official Rust umbrella SDK in your own Cargo project
cargo add oxium-sdk

# Install the Python SDK (`pytest` + `PyO3 abi3`) from PyPI
pip install oxium
# or with uv:
uv add oxium

# Install the TypeScript / Node.js SDK (`Vitest` + `napi-rs`)
npm install -D oxium vitest
```

### 1. Build & Run Diagnostics from Source

```bash
# Run all Rust module unit & integration tests
cargo test -p oxium-protocol -p oxium-netmock -p oxium-adb -p oxium-ios \
           -p oxium-recorder -p oxium-reporter -p oxium-mcp -p oxium-core

# Check environment, NetMock Root CA, Android ADB, and iOS simctl
cargo run -p oxium-cli -- doctor

# Validate static NetMock JSON mappings (WireMock-compatible)
cargo run -p oxium-cli -- mock-verify --dir tests/mocks
```

### 2. Install Python SDK (`PyO3` `abi3`) & Run `pytest` Specs

```bash
uv venv
uv pip install --python .venv/bin/python pytest
VIRTUAL_ENV="$PWD/.venv" maturin develop --uv

# Execute test suite and generate reports/index.html, junit.xml, summary.json
cargo run -p oxium-cli -- run -v
cargo run -p oxium-cli -- report
```

### 3. Author Clean, Deterministic Specs (Python or TypeScript)

**Python (`pytest`):**
```python
from oxium import expect

def test_login_and_payment_retry(app, net):
    payment_stub = (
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

    expect(payment_stub).to_have_been_called(times=2)
    expect(net).to_have_no_unmocked_requests()
```

**TypeScript (`Vitest` / `napi-rs`):**
```ts
import { test } from "vitest";
import { connect, expect } from "oxium";

test("login and payment retry", async () => {
  const { app, net } = await connect();
  const paymentStub = net
    .sequence("POST", "/v2/payments")
    .thenRespond(503, { jsonBody: { error: "gateway_timeout" } })
    .thenRespond(200, { jsonBody: { message: "Payment confirmed" } })
    .register();

  await app.id("email_input").typeText("rn-dev@oxium.dev");
  await app.id("login_submit_btn").tap();

  await expect(app.id("dashboard_greeting")).toHaveText("Hello, Enterprise QA");
  await app.role("button", { text: "Pay Now" }).tap();
  await expect(app.text("Payment confirmed")).toBeVisible();

  await expect(paymentStub).toHaveBeenCalled({ times: 2 });
  await expect(net).toHaveNoUnmockedRequests();
});
```

### 4. Causal UI + NetMock Recorder, Android TLS Helper & Agentic MCP Server

```bash
# Record live Android/iOS or Virtual (`--demo`) UI gestures + NetMock HTTP(S) traffic into Python or TypeScript specs
cargo run -p oxium-cli -- record --demo --lang py \
  --out tests/recorded/test_flow.py \
  --mocks-out tests/recorded/mocks

cargo run -p oxium-cli -- record --demo --lang ts \
  --out tests/recorded/flow.test.ts \
  --mocks-out tests/recorded/mocks

# Run Python (`pytest`) or TypeScript (`Vitest`) test suites
cargo run -p oxium-cli -- run -v
cargo run -p oxium-cli -- run --runner vitest

# Generate Android debug `network_security_config.xml` + `oxium_root_ca.pem` in one step
cargo run -p oxium-cli -- android-netsec --res-dir android/app/src/debug/res

# Start the built-in MCP server over stdio (for Antigravity, Claude Code, Cursor)
cargo run -p oxium-cli -- mcp
```

---

## Documentation

Full documentation lives under [`docs/`](docs/) (pre-configured for [Context7](context7.json) and static documentation sites):

* [**Getting Started: Installation & Writing Tests**](docs/getting-started/installation.mdx)
* [**Guides: Locators, POM, NetMock & Best Practices**](docs/guides/page-object-model.mdx)
* [**Oxium NetMock & WebSocket Mocking**](docs/guides/network-and-wiremock.mdx)
* [**CI, Sharding & Advisors**](docs/ci/advisors-and-troubleshooting.md)
* [**API Reference (`AppDriver`, `ElementLocator`, `NetworkController`, `expect`)**](docs/api/app-driver.mdx)
* [**System Overview & Design Principles**](docs/overview.md)
* [**Configuration & CLI Reference (`oxium.toml`)**](docs/configuration-and-cli.md)
* [**Crate Architecture & Binary Wire Protocol (`OX` / `OXUI`)**](docs/modules-and-protocol.md)
* [**Flight Recorder, Traces (Perfetto / HAR) & CI Reporters**](docs/reporting-and-traces.md)
* [**Agentic Spec Authoring with `oxium mcp`**](docs/agentic-mcp.md)
* [**Package Registries & Trusted Publishing (`crates.io`, `npm`, `PyPI`)**](docs/publishing-and-registries.md)

---

## Workspace Crates & Agents

| Path | Registry | Description |
| :--- | :--- | :--- |
| [`crates/oxium-protocol`](crates/oxium-protocol) | [`crates.io`](https://crates.io/crates/oxium-protocol) | `#[repr(C)]` 16-byte `FrameHeader`, LZ4 stream framing, 48-byte `FlatUiNode` arena, `XXH3` quiescence hash, selector IR, pure-Rust PNG wireframe encoder |
| [`crates/oxium-netmock`](crates/oxium-netmock) | [`crates.io`](https://crates.io/crates/oxium-netmock) | Embedded `hyper` + `rustls` + `rcgen` HTTP/HTTPS `CONNECT` & `ws://`/`wss://` NetMock proxy, `passthrough_hosts` raw TCP bypass for cert-pinned SDKs, WireMock-compatible JSON stubbing, and live WebSocket server-push channels |
| [`crates/oxium-adb`](crates/oxium-adb) | [`crates.io`](https://crates.io/crates/oxium-adb) | Pure-Rust async ADB smart-socket (`127.0.0.1:5037`) & binary `SYNC` (`STAT`/`SEND`/`RECV`) client, auto-pushing SHA-256 `app_process` DEX, app lifecycle, deep links, and `screenrecord` pull |
| [`crates/oxium-ios`](crates/oxium-ios) | [`crates.io`](https://crates.io/crates/oxium-ios) | iOS Simulator (`simctl`) & `xcodebuild` lifecycle, silent keychain Root CA injection, `SIMCTL_CHILD_HTTP_PROXY` app launch, `recordVideo`, and `XCTest` socket transport |
| [`crates/oxium-core`](crates/oxium-core) | [`crates.io`](https://crates.io/crates/oxium-core) | Session supervisor, cross-process `DevicePool` parallel sharding, multiplexed `AgentConnection`, `oxium.toml` config, 3-frame quiescence loop, and `VirtualLoopback` device |
| [`crates/oxium-recorder`](crates/oxium-recorder) | [`crates.io`](https://crates.io/crates/oxium-recorder) | Monotonic causal timeline correlator emitting both Python (`pytest`) and TypeScript (`Vitest`) specs + sanitized NetMock `mappings/*.json` |
| [`crates/oxium-reporter`](crates/oxium-reporter) | [`crates.io`](https://crates.io/crates/oxium-reporter) | In-RAM flight-recorder ring buffer, native `.mp4` + frame scrubber, offline HTML viewer, Perfetto `traceEvents`, HAR 1.2, JUnit XML, GitHub Actions reporter |
| [`crates/oxium-mcp`](crates/oxium-mcp) | [`crates.io`](https://crates.io/crates/oxium-mcp) | JSON-RPC 2.0 `stdio` MCP server (10 tools, 3 resources) for AI-driven mobile exploration, lifecycle control, and spec generation |
| [`crates/oxium-cli`](crates/oxium-cli) | [`crates.io`](https://crates.io/crates/oxium-cli) | `oxium` CLI binary (`doctor`, `run`, `record`, `mock-verify`, `ca-export`, `android-netsec`, `report`, `mcp`) |
| [`crates/oxium-sdk`](crates/oxium-sdk) | [`crates.io`](https://crates.io/crates/oxium-sdk) | Official Rust umbrella SDK crate re-exporting all Oxium engine modules |
| [`crates/oxium-py`](crates/oxium-py) & [`python/oxium`](python/oxium) | `PyO3` wheel | Zero-logic `PyO3` (`abi3-py310`) bindings, `expect()` Python DSL, and `pytest11` plugin |
| [`crates/oxium-node`](crates/oxium-node) & [`packages/oxium`](packages/oxium) | [`npmjs.com`](https://www.npmjs.com/package/oxium) | Zero-logic `napi-rs` Node.js bindings and strongly typed TypeScript (`Vitest`) `expect()` SDK |
| [`agents/android-daemon`](agents/android-daemon) | Bundled DEX | Kotlin `app_process` (`UID 2000`) micro-daemon writing native `AccessibilityNodeInfo` directly to `OXUI` byte buffers |
| [`agents/ios-daemon`](agents/ios-daemon) | SwiftPM | Swift `XCTest` micro-daemon speaking the `OX` / `OXUI` binary frame protocol |
| [`assets`](assets) | Repo | Official Oxium brand kit (SVG logos, avatars, favicons, banners, and [brand guidelines](assets/README.md)) |

---

## Open Source & License

Oxium is **100% open source** — the Rust core, device daemons, Python/TypeScript SDKs, MCP server, and brand assets all live in this repository. Issues, discussions, and pull requests are welcome.

Licensed under either of:

* **Apache License, Version 2.0** ([LICENSE-APACHE](LICENSE-APACHE) or http://www.apache.org/licenses/LICENSE-2.0)
* **MIT License** ([LICENSE-MIT](LICENSE-MIT) or http://opensource.org/licenses/MIT)

at your option.

### Contribution

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in Oxium by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.

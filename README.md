<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/banners/readme-hero-dark.svg" />
  <source media="(prefers-color-scheme: light)" srcset="assets/banners/readme-hero-light.svg" />
  <img src="assets/banners/readme-hero-light.svg" alt="oxium — mobile UI and network testing built in Rust" width="880" />
</picture>

[![crates.io](https://img.shields.io/crates/v/oxium-sdk?style=flat-square&logo=rust&logoColor=white&label=crates.io&color=1f2328)](https://crates.io/crates/oxium-sdk)
[![PyPI](https://img.shields.io/pypi/v/oxium?style=flat-square&logo=pypi&logoColor=white&label=pypi&color=1f2328)](https://pypi.org/project/oxium/)
[![npm](https://img.shields.io/npm/v/oxium?style=flat-square&logo=npm&logoColor=white&label=npm&color=1f2328)](https://www.npmjs.com/package/oxium)
[![Maven Central](https://img.shields.io/maven-central/v/io.github.mstieblov/oxium?style=flat-square&logo=apachemaven&logoColor=white&label=maven&color=1f2328)](https://central.sonatype.com/artifact/io.github.mstieblov/oxium)
[![License](https://img.shields.io/badge/license-Apache--2.0%20%2F%20MIT-1f2328?style=flat-square)](LICENSE-APACHE)
<br />
[![crates.io downloads](https://img.shields.io/crates/d/oxium-sdk.svg?style=flat-square&logo=rust&logoColor=white&label=crates.io%20downloads&color=1f2328)](https://crates.io/crates/oxium-sdk)
[![npm downloads](https://img.shields.io/npm/dt/oxium.svg?style=flat-square&logo=npm&logoColor=white&label=npm%20downloads&color=1f2328)](https://www.npmjs.com/package/oxium)
[![PyPI downloads](https://img.shields.io/pepy/dt/oxium.svg?style=flat-square&logo=pypi&logoColor=white&label=PyPI%20downloads&color=1f2328)](https://pepy.tech/projects/oxium)

Fast, reliable UI and network testing for Android, iOS, and React Native apps, written in Rust.

Oxium avoids slow round-trips and `sleep()` calls. It talks directly to a small daemon on the device, waits for the screen and network to settle before each tap, and gives every device its own built-in proxy so parallel tests don't step on each other. Write tests in **Python**, **TypeScript**, **Java**, or **Kotlin**.

## Install

```sh
# Python (pytest)
uv add --dev oxium pytest          # or: pip install oxium pytest

# TypeScript (Vitest)
npm install -D oxium vitest

# CLI (prebuilt on Linux, macOS, Windows — or via cargo / Docker)
cargo install oxium-cli
docker pull ghcr.io/mstieblov/oxium:latest
```

For **Java (JUnit 5)** and **Kotlin**, add the Maven Central dependency in `build.gradle.kts`:

```kotlin
testImplementation("io.github.mstieblov:oxium:1.4.0")        // Java
testImplementation("io.github.mstieblov:oxium-kotlin:1.4.0") // Kotlin DSL
```

Run `oxium doctor` to check ADB, Xcode simulators, and the local TLS Root CA. You don't need an emulator booted to try it—Oxium ships a `virtual` target for quick local and CI smoke runs.

## Quick example

```python
from oxium import expect

def test_payment_retry(app, net):
    stub = (
        net.sequence("POST", "/v2/payments")
        .then_respond(503, json_body={"error": "gateway_timeout"})
        .then_respond(200, json_body={"message": "Payment confirmed"})
        .register()
    )

    app.id("email_input").type_text("alice@example.com")
    app.id("sign_in_btn").tap()
    expect(app.id("account_email")).to_have_text("alice@example.com")

    app.role("button", text="Pay Now").tap()
    expect(app.text("Payment confirmed")).to_be_visible()
    expect(stub).to_have_been_called(times=2)
    expect(net).to_have_no_unmocked_requests()
```

Same API across the other SDKs: [TypeScript (Vitest)](docs/node/getting-started.md) · [Java & Kotlin (JUnit 5)](docs/jvm/getting-started.md) · [Python guide](docs/python/getting-started.md).

## What makes it nicer to use

- **Fast reads, no waiting games.** UI snapshots come back in 2–8 ms over a binary socket instead of heavy HTTP/XML (Appium) or gRPC (Maestro) round-trips, and actions wait for both the screen and network to stop changing before running.
- **NetMock for mocking and debugging.** Every device gets an isolated proxy covering HTTP/HTTPS, **gRPC / gRPC-Web** (`h2`/`h2c`), WebSockets, and GraphQL. Mock APIs with WireMock-style JSON, test retry flows (`503 → 200`), inspect live traffic while debugging, and simulate `slow_3g`, `edge`, `lossy`, or `offline` networks—without touching your backend.
- **Saves artifacts only when something fails.** Passing runs write nothing to disk. Failing runs save an HTML report, timeline trace, redacted HAR log, and JUnit XML so you can see exactly what happened.
- **Token-efficient MCP for AI agents.** `oxium mcp` sends compact UI diffs, filtered network summaries, and batched actions instead of giant screen dumps or raw payloads, keeping LLM context small and fast. See [MCP docs](docs/agentic-mcp.md) and [token efficiency](docs/mcp/token-efficiency.md).

## Speed

Same 15-step native Android flow (`com.oxium.benchapp`) on an isolated API 34 emulator (headless, animations off). Warm median across 5 runs for Oxium and 3 runs each for the other tools:

| Framework | Startup | Flow | Total (median) | vs Oxium |
| :--- | ---: | ---: | ---: | ---: |
| **Oxium** `v1.1.0` (release `.so`) | **76 ms** | **5.90 s** | **6.26 s** | **1.00×** |
| Detox `20.51.4` + Jest | 3,992 ms | 7.09 s | 11.22 s | 1.79× slower |
| Appium `UiAutomator2@10.8.8` | 3,043 ms | 10.63 s | 14.23 s | 2.27× slower |
| Maestro `2.14.0` CLI | *(bundled)* | *(bundled)* | 47.08 s | 7.53× slower |

*Notes:* Oxium cold warmup was `7.10 s` (`874 ms` startup; `6.21 s` best warm run); Maestro cold warmup was `50.30 s`; Appium excludes local server boot; Detox required a `src/androidTest/` shim and `1m 26s` Gradle build while Oxium ran black-box with zero app changes.

## Platforms

- **Android (API 28+):** Emulators and USB devices on Linux, macOS, and Windows (verified through Android 18 Beta 2, 16 KB pages), plus **Wear OS** (rotary scroll, hardware stem keys), **Android TV** (D-pad / remote keys), and **Android Automotive OS (AAOS)** (multi-display `display_id` input routing, `car_service` driving states, rotary dial, distraction-optimized checks, Kotlin DSL).
- **iOS (iOS 16+, macOS/Xcode):** Simulators via Swift 6 `OxiumIOSDaemon` (`arm64` + `x86_64`) with zero-prompt Root CA trust via `simctl`; physical devices via `devicectl` + `iproxy` + `xcodebuild`.
- **Prebuilt hosts:** Linux `x64`/`arm64` (`glibc` & `musl`), macOS `arm64`/`x64`, and Windows `x64`/`arm64` (CLI, PyPI wheels, npm `optionalDependencies`, and `ghcr.io/mstieblov/oxium`).

## Common commands

```sh
oxium doctor                                       # Check config, Root CA, ADB, and simulators
oxium run --runner auto                            # Run pytest or Vitest specs using oxium.toml
oxium mock-verify --dir tests/mocks                # Validate WireMock JSON stubs
oxium record --target android --out tests/flow.py  # Record live UI + HTTP flow into a spec
oxium report --dir reports                         # Print suite report summary
oxium mcp --profile core --read-only               # Start stdio MCP server for AI agents
```

## Docs

- [System Overview](docs/overview.md) · [Configuration & CLI](docs/configuration-and-cli.md) · [Protocol & Crates](docs/modules-and-protocol.md)
- [NetMock Matching Reference](docs/guides/wiremock-matching-reference.md) · [Reporting & Traces](docs/reporting-and-traces.md) · [MCP Server](docs/agentic-mcp.md)
- [Migrating from Appium & Detox](docs/guides/migrating-from-appium-and-detox.md) · [CI & Sharding](docs/ci/parallelism-and-sharding.md) · [Changelog](CHANGELOG.md)

## Feedback & contributing

Oxium is maintained by one engineer across the Rust core, CLI, Python, TypeScript, and JVM packages. It's heavily tested on Android on Linux; macOS/iOS and cross-package edge cases can occasionally slip through or regress, so feel free to [open an issue](https://github.com/mstieblov/oxium/issues) if you hit anything weird.

[Contributing](CONTRIBUTING.md) · [Security](SECURITY.md) · [Code of Conduct](CODE_OF_CONDUCT.md) · [Issues](https://github.com/mstieblov/oxium/issues)

## License

Dual-licensed under [Apache-2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT), at your option.

---
title: Getting Started (Python)
description: Install Oxium for Python, verify your device environment with oxium doctor, and run your first pytest mobile E2E spec.
---

# Getting Started with Oxium (Python)

Oxium's Python SDK (`oxium`) wraps the Rust engine via a zero-overhead `PyO3` (`abi3`) native extension and ships with an automatic `pytest` plugin (`app` and `net` fixtures).

## 1. Install

**Prerequisites:** Python `3.10+`, plus `adb` (Android) or Xcode Command Line Tools (iOS on macOS) if targeting real devices or simulators. You can also run against Oxium's built-in `virtual` loopback target with zero device setup.

```bash
# With uv (recommended)
uv add --dev oxium pytest

# Or with pip
pip install oxium pytest
```

## 2. Verify Your Environment

Create a minimal `oxium.toml` at your project root (see [Configuration & CLI](/oxium/configuration-and-cli/) for all options), then run:

```bash
oxium doctor
```

`oxium doctor` validates `oxium.toml`, verifies ECDSA P-256 MITM CA generation, lists online ADB devices, and checks iOS `simctl` simulators.

## 3. Write Your First `pytest` Spec

Oxium's `pytest11` plugin injects `app` (UI automation) and `net` (embedded WireMock + MITM proxy) automatically. All calls are **synchronous** and release the Python GIL into Rust's Tokio runtime—never use `async`/`await`.

```python
# tests/test_checkout.py
from oxium import expect


def test_checkout_with_retry(app, net):
    # Override POST /v2/payments with a 503 -> 200 retry sequence
    stub = (
        net.sequence("POST", "/v2/payments")
        .then_respond(503, json_body={"retryable": True}, delay_ms=50)
        .then_respond(200, json_body={"message": "Payment confirmed"})
        .register()
    )

    app.id("email_input").type_text("qa@oxium.dev")
    app.role("button", text="Pay Now").tap()

    expect(app.text("Payment confirmed")).to_be_visible()
    expect(stub).to_have_been_called(times=2)
```

## 4. Run Tests

```bash
# Run via the Oxium CLI (flushes HTML, Perfetto, HAR, and JUnit reports)
oxium run --runner pytest -v

# Or invoke pytest directly
pytest -v
```

When all tests pass under `on-failure` reporting, Oxium keeps **0 disk writes** for screenshots and traces; on failure, it flushes the in-RAM flight recorder to `reports/index.html`.

## Next Steps

- [Writing Specs, `expect()` & WireMock](/oxium/python/specs-and-wiremock/) — Locators, deep links, stateful WireMock, and WebSocket mocks.
- [Configuration & CLI Reference](/oxium/configuration-and-cli/) — Full `oxium.toml` schema, CLI commands, and building from source.
- [Agentic Spec Authoring (MCP)](/oxium/agentic-mcp/) — Connect `oxium mcp` to your AI coding agent.

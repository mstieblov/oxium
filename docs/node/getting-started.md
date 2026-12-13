---
title: Getting Started (Node.js / TypeScript)
description: Install Oxium for Node.js and TypeScript, verify your device environment with oxium doctor, and run your first Vitest mobile E2E spec.
---

# Getting Started with Oxium (Node.js / TypeScript)

Oxium's Node.js SDK (`oxium`) wraps the Rust engine via a strongly typed `napi-rs` native addon and integrates seamlessly with **Vitest**.

## 1. Install

**Prerequisites:** Node.js `20+`, plus `adb` (Android) or Xcode Command Line Tools (iOS on macOS) if targeting real devices or simulators. You can also run against Oxium's built-in `virtual` loopback target with zero device setup.

```bash
npm install -D oxium vitest
```

## 2. Verify Your Environment

Create a minimal `oxium.toml` at your project root (see [Configuration & CLI](../../configuration-and-cli/) for all options), then run:

```bash
npx oxium doctor
```

`oxium doctor` validates `oxium.toml`, verifies ECDSA P-256 NetMock Root CA generation, lists online ADB devices, and checks iOS `simctl` simulators.

## 3. Write Your First `Vitest` Spec

Connect to an Oxium session with `connect()` and use the async `app`, `net`, and `expect` APIs:

```ts
// tests/checkout.test.ts
import { afterAll, describe, it } from "vitest";
import { connect, expect } from "oxium";

describe("Checkout flow", () => {
  it("retries transient 503 responses and confirms payment", async () => {
    const { runTracedTest, session } = await connect({ configPath: "oxium.toml" });

    try {
      await runTracedTest("checkout_retry", async ({ app, net }) => {
        const stub = net
          .sequence("POST", "/v2/payments")
          .thenRespond(503, { jsonBody: { retryable: true }, delayMs: 50 })
          .thenRespond(200, { jsonBody: { message: "Payment confirmed" } })
          .register();

        await app.id("email_input").typeText("ts-engineer@oxium.dev");
        await app.role("button", { text: "Pay Now" }).tap();

        await expect(app.text("Payment confirmed")).toBeVisible();
        await expect(stub).toHaveBeenCalled({ times: 2 });
      });
    } finally {
      session.flushSuiteReports();
    }
  });
});
```

## 4. Run Tests

```bash
# Run via the Oxium CLI (flushes HTML, Perfetto, HAR, and JUnit reports)
npx oxium run --runner vitest

# Or invoke Vitest directly
npx vitest run
```

When all tests pass under `on-failure` reporting, Oxium keeps **0 disk writes** for screenshots and traces; on failure, it flushes the in-RAM flight recorder to `reports/index.html`.

## Next Steps

- [Writing Specs, `expect()` & NetMock](../specs-and-wiremock/) — Locators, deep links, stateful NetMock sequences, and WebSocket mocks.
- [Configuration & CLI Reference](../../configuration-and-cli/) — Full `oxium.toml` schema, CLI commands, and building from source.
- [Agentic Spec Authoring (MCP)](../../agentic-mcp/) — Connect `oxium mcp` to your AI coding agent.

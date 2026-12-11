import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { describe, expect as vitestExpect, it } from "vitest";

import { connect, expect } from "../src/index.ts";

const REPO_ROOT = resolve(import.meta.dirname, "../../..");
const CONFIG_PATH = join(REPO_ROOT, "oxium.toml");

describe("Oxium TypeScript SDK (napi-rs) & Rust expect() Engine", () => {
  it("executes cross-platform UI actions, WireMock sequences, and auto-retrying expect() assertions", async () => {
    const { app, net, session } = await connect({
      target: "virtual",
      configPath: CONFIG_PATH,
    });
    // Ensure static WireMock mappings load relative to repo root
    net.loadWiremockDir(join(REPO_ROOT, "tests/mocks"));

    const paymentStub = net
      .sequence("POST", "/v2/payments")
      .thenRespond(503, { jsonBody: { retryable: true } })
      .thenRespond(200, { jsonBody: { message: "Payment confirmed" } })
      .register();

    await expect(app.id("email_input")).toBeVisible();
    await expect(app.id("email_input")).toBeEnabled();

    const typed = await app
      .id("email_input")
      .typeText("ts-engineer@oxium.dev");
    vitestExpect(typed.settled_frames).toBeGreaterThanOrEqual(3);

    await app.id("login_submit_btn").tap();

    // Rust-backed auto-retrying UI expectations on Dashboard
    await expect(app.id("dashboard_greeting")).toHaveText(
      "Hello, Enterprise QA",
    );
    await expect(app.id("account_balance")).toContainText("18,750");
    await expect(app.id("account_balance")).toMatchText(/^\$[0-9,]+\.\d{2}$/);
    await expect(app.role("list_item")).toHaveCount(3);

    // Switch checked/unchecked expectations
    await expect(app.id("biometric_switch")).notToBeChecked();
    await app.id("biometric_switch").tap();
    await expect(app.id("biometric_switch")).toBeChecked();

    // Stateful payment retry (503 -> 200) + Rust-backed network expectations
    await app.role("button", { text: "Pay Now" }).tap();
    await expect(app.text("Payment confirmed")).toBeVisible();

    await expect(paymentStub).toHaveBeenCalled({ times: 2 });
    await expect(net).toHaveCalled("POST", "/v1/auth/login", {
      times: 1,
      status: 200,
    });
    await expect(net).toHaveCalled("POST", "/v2/payments", { times: 2 });
    await expect(net).toHaveNoUnmockedRequests();

    // Real-time WebSocket (`ws://` / `wss://`) server-push UI update & client ACK assertion!
    const ws = net.ws("/v1/orders/stream");
    await app.id("track_live_order_btn").tap();
    await expect(ws).toBeConnected();

    ws.pushJson({ order_id: "ORD-77", status: "OUT_FOR_DELIVERY" });
    await expect(app.id("live_order_banner")).toHaveText(
      "Order ORD-77: OUT_FOR_DELIVERY",
    );
    await expect(ws).toHaveReceivedJson({ type: "ACK", order_id: "ORD-77" });
    ws.close();
    await expect(ws).toBeClosed();
    vitestExpect(net.wsFrames().length).toBeGreaterThanOrEqual(2);

    const png = await app.screenshot();
    vitestExpect(
      png
        .subarray(0, 8)
        .equals(Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a])),
    ).toBe(true);
    session.resetTestScope();
  });

  it("flushes offline HTML, JUnit XML, Perfetto trace, HAR, and PNG screenshot on failure and generates TS specs", async () => {
    const tmpDir = mkdtempSync(join(tmpdir(), "oxium-ts-reports-"));
    try {
      const { app, net, session } = await connect({
        target: "virtual",
        configPath: CONFIG_PATH,
        reportDir: tmpDir,
      });

      net.stub("POST", "/v1/auth/login", {
        status: 200,
        jsonBody: { user: "TS Recorder", balance: "$320.00" },
      });

      // 1. Causal Recorder outputs valid TypeScript `expect(...)` spec
      await session.startRecording();
      await expect(app.id("login_submit_btn")).toBeVisible();
      await session.simulateVirtualTap(540, 880);
      const recJson = JSON.parse(
        await session.stopAndGenerateRecording("rn_checkout_flow"),
      ) as {
        typescriptSpecCode: string;
        wiremockMappings: [string, unknown][];
      };
      vitestExpect(recJson.typescriptSpecCode).toContain(
        'import { connect, expect } from "oxium";',
      );
      vitestExpect(recJson.typescriptSpecCode).toContain(
        'await app.id("login_submit_btn").tap();',
      );
      vitestExpect(recJson.typescriptSpecCode).toContain(
        'await expect(net).toHaveCalled("POST", "/v1/auth/login");',
      );
      vitestExpect(recJson.wiremockMappings.length).toBe(1);

      // 2. Flight Recorder flushes full bundle when a TS test fails
      session.beginTest("packages/oxium/tests/checkout.test.ts::fails");
      await app.id("pay_now_btn").tap();
      const failedRecord = JSON.parse(
        (await session.finishTest(false, "Expected receipt modal"))!,
      ) as { artifacts: Record<string, string> };

      vitestExpect(failedRecord.artifacts.screenshot_path).toBeTruthy();
      vitestExpect(failedRecord.artifacts.perfetto_trace_path).toBeTruthy();
      const written = session.flushSuiteReports();
      vitestExpect(written.some((p) => p.endsWith("index.html"))).toBe(true);
      const junit = readFileSync(join(tmpDir, "junit.xml"), "utf-8");
      vitestExpect(junit).toContain('failures="1"');
    } finally {
      rmSync(tmpDir, { recursive: true, force: true });
    }
  });

  it("supports Expo & custom deep links, scrollUntilVisible on lazy lists, pressBack, and clearState", async () => {
    const { app, net } = await connect({
      target: "virtual",
      configPath: CONFIG_PATH,
    });
    net.addPassthroughHost("*.apple.com");

    await app.openDeepLink("exp://127.0.0.1:8081/--/dashboard?user=ReactNativeCI");
    await expect(app.id("dashboard_greeting")).toHaveText("Hello, ReactNativeCI");

    const scrolled = await app
      .id("recent_tx_8")
      .scrollUntilVisible({ maxSwipes: 5, dy: -500 });
    vitestExpect(scrolled.ok).toBe(true);
    await expect(app.id("recent_tx_8")).toHaveText("Invoice #804");

    await app.pressBack();
    await expect(app.id("login_submit_btn")).toBeVisible();

    await app.openDeepLink("myapp://dashboard?user=CustomScheme");
    await expect(app.id("dashboard_greeting")).toHaveText("Hello, CustomScheme");
    await app.clearState();
    await expect(app.id("login_submit_btn")).toBeVisible();
  });
});

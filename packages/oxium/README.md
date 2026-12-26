# oxium

TypeScript / Node.js SDK for [Oxium](https://github.com/mstieblov/oxium), a Rust mobile UI and network automation engine for Android and iOS (Native and React Native).

Ships prebuilt `napi-rs` native bindings via per-platform `optionalDependencies` (`linux-x64-gnu`, `linux-arm64-gnu`, `linux-x64-musl`, `linux-arm64-musl`, `darwin-arm64`, `darwin-x64`, `win32-x64-msvc`, `win32-arm64-msvc`). Runs selector matching, UI quiescence detection, device transport, and embedded HTTPS/WebSocket mocking inside the Rust core (`Tokio` + `hyper` + `rustls`).

## Requirements

- Node.js >= 22 (ESM only)
- Linux `x64`/`arm64` (`glibc` or `musl`), macOS `arm64`/`x64`, or Windows `x64`/`arm64` (Android & virtual devices only on Linux/Windows)
- For real devices/emulators: Android SDK (`adb`) or Xcode (`simctl`, macOS only)

## Install

```sh
npm install -D oxium vitest
```

## Quick Start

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

## Core API

- **`connect(opts?)`** — Opens a session (`target`: `"virtual" | "android" | "ios"`, `networkMode`: `"passthrough" | "hybrid" | "hermetic"`) and returns `{ app, net, close }`.
- **`app`** (`AppDriver`) — Locators via `id()`, `text()`, `label()`, `role(name, { text })`; device actions via `swipe()`, `pressKey()`.
- **`ElementLocator`** — Atomic actions: `tap()`, `typeText()`, `text()`.
- **`net`** (`NetworkController`) — Per-session isolated MITM proxy: `stub()`, `sequence()`, `ws()`.
- **`expect(target)`** — Async assertions for locators (`toBeVisible`, `toHaveText`), stubs (`toHaveBeenCalled`), network (`toHaveNoUnmockedRequests`), and WebSocket channels.

## Links

- Repository: https://github.com/mstieblov/oxium
- Docs: https://github.com/mstieblov/oxium/blob/main/docs/overview.md
- Issues: https://github.com/mstieblov/oxium/issues
- Changelog: https://github.com/mstieblov/oxium/blob/main/CHANGELOG.md

## License

Apache-2.0 OR MIT

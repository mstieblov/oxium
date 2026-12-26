# oxium

TypeScript / Node.js SDK for [Oxium](https://github.com/mstieblov/oxium), a Rust mobile UI and network automation engine for Android and iOS (Native and React Native).

Runs selector matching, UI quiescence detection, device transport, and embedded HTTPS/WebSocket mocking inside the Rust core (`Tokio` + `hyper` + `rustls`). Native addons are downloaded automatically per platform on install.

## Requirements

- Node.js >= 22 (ESM only)
- Prebuilt binaries: Linux `x64`/`arm64` (`glibc` & `musl`), macOS `arm64`/`x64`, Windows `x64`/`arm64` *(Android & virtual devices on Linux/Windows)*
- For real devices/emulators: Android SDK (`adb`) or Xcode (`simctl`, macOS only)

## Platform Packages

Installed automatically via `optionalDependencies`—you only need `npm install -D oxium`:

| Platform | Package |
| :--- | :--- |
| Linux `x64` (`glibc`) | `oxium-linux-x64-gnu` |
| Linux `arm64` (`glibc`) | `oxium-linux-arm64-gnu` |
| Linux `x64` (`musl`) | `oxium-linux-x64-musl` |
| Linux `arm64` (`musl`) | `oxium-linux-arm64-musl` |
| macOS `arm64` | `oxium-darwin-arm64` |
| macOS `x64` | `oxium-darwin-x64` |
| Windows `x64` (MSVC) | `@oxium-rs/win32-x64-msvc` |
| Windows `arm64` (MSVC) | `@oxium-rs/win32-arm64-msvc` |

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

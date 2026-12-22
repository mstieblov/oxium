---
title: MCP Tools & Resources
description: Complete parameter reference for all 10 oxium mcp tools and 3 live MCP resources.
---

`oxium mcp` exposes **10 tools** and **3 read-only resources**. Every tool is implemented in `crates/oxium-mcp` and backed by the same Rust session, quiescence gate, and NetMock store used by the Python and TypeScript SDKs.

## Tools Overview

| Tool | What it does |
| :--- | :--- |
| `oxium_session_connect` | Connects to `"virtual"`, `"android"`, or `"ios"` and starts the isolated NetMock proxy. |
| `oxium_inspect_ui` | Captures the `FlatUiNode` arena and returns visible elements with `recommended_selector` hints. |
| `oxium_screenshot` | Returns a live device screenshot as multimodal `image/png` content. |
| `oxium_act` | Runs one 3-frame quiescence-gated action or assertion and appends it to the spec draft. |
| `oxium_app_lifecycle` | Launches, terminates, clears, installs, deep-links, or navigates back in the target app. |
| `oxium_network_inspect` | Lists intercepted HTTP/HTTPS exchanges (auth headers redacted, status, latency, matched stub, bodies). |
| `oxium_network_stub` | Registers or overrides a NetMock HTTP/HTTPS stub or ordered retry sequence. |
| `oxium_ws_control` | Registers a mocked `ws://` / `wss://` channel, pushes server frames, or closes the socket. |
| `oxium_generate_spec` | Writes a Python (`pytest`) or TypeScript (`Vitest`) spec plus sanitized NetMock JSON mappings. |
| `oxium_reset_scope` | Clears dynamic stubs, captured traffic, and recorded steps to start a fresh test draft. |

---

## Session & Inspection

### `oxium_session_connect`

Connects Oxium to a device target and initializes its per-session NetMock HTTPS proxy.

| Parameter | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `target` | `"virtual" \| "android" \| "ios"` | `"virtual"` | Runtime target to connect to. |
| `device` | `string` | optional | Android ADB serial (or host:port) or iOS daemon `host:port`. |
| `network_mode` | `"hybrid" \| "hermetic" \| "passthrough"` | from config | Overrides `[network].mode` for this session. |
| `config_path` | `string` | optional | Path to an `oxium.toml` file. |

### `oxium_inspect_ui`

Takes no parameters. Captures the current `FlatUiNode` binary arena and returns compact visible nodes, each with a pre-computed `recommended_selector` (`app.id("...")`, `app.label("...")`, `app.role("button", text="...")`) plus the current `XXH3` layout hash.

Use this as your primary way to inspect screens. It runs in a few milliseconds and uses a fraction of the tokens a raw XML dump or image costs.

### `oxium_screenshot`

Takes no parameters. Returns a live PNG frame as native MCP `image/png` content. Use it when visual layout matters (overlapping dialogs, custom canvas rendering, clipped text, or color contrast).

---

## Actions & App Lifecycle

### `oxium_act`

Runs a single action or assertion on-device after waiting for the 3-frame `XXH3` quiescence gate. If the call succeeds, the step is added to the current spec draft.

| Parameter | Type | Description |
| :--- | :--- | :--- |
| `action` | `string` (**required**) | One of the supported actions or assertions listed below. |
| `by` | `string` | Selector strategy: `"id"`, `"test_id"`, `"text"`, `"text_contains"`, `"label"`, `"placeholder"`, or `"role"`. |
| `value` | `string` | Selector value (optional for `press_back`, `press_key`, and `rotary_scroll`). |
| `role_text` | `string` | Optional visible-text filter when `by` is `"role"`. |
| `key` | `string` | Device key name for `press_key` or `focus_with_dpad`. |
| `delta` | `integer` | Signed rotary scroll delta for `rotary_scroll` (Android `AXIS_SCROLL`: positive scrolls up, negative scrolls down). |
| `max_steps` | `integer` | Max D-pad presses for `focus_with_dpad` (default `15`). |
| `text` | `string` | Text to type or assert. |
| `pattern` | `string` | Regular expression for `expect_match_text`. |
| `count` | `integer` | Expected node count for `expect_have_count`. |
| `clear_first` | `boolean` | Clears input before `type_text` (default `true`). |
| `dx`, `dy` | `integer` | Swipe delta in pixels for `swipe` and `scroll_until_visible`. |
| `duration_ms` | `integer` | Gesture or long-press duration in milliseconds. |
| `max_swipes` | `integer` | Maximum swipe attempts for `scroll_until_visible`. |
| `timeout_ms` | `integer` | Per-action timeout override in milliseconds. |

**Supported `action` values:**
- Interactions: `tap`, `double_tap`, `type_text`, `clear_text`, `long_press`, `swipe`, `scroll_until_visible`, `press_back`, `press_key`, `rotary_scroll`, `focus_with_dpad`
- Assertions: `assert_visible`, `assert_not_visible`, `expect_visible`, `expect_not_visible`, `expect_enabled`, `expect_disabled`, `expect_checked`, `expect_not_checked`, `expect_focused`, `expect_have_text`, `expect_contain_text`, `expect_match_text`, `expect_have_count`

**Supported `key` names:** `back`, `home`, `menu`, `dpad_up`, `dpad_down`, `dpad_left`, `dpad_right`, `dpad_center`, `enter`, `volume_up`, `volume_down`, `volume_mute`, `media_play_pause`, `media_next`, `media_previous`, `power`, `stem_primary`, `stem_1`, `stem_2`, `stem_3`, `wakeup`, `app_switch`, `search`.

### `oxium_app_lifecycle`

| Parameter | Type | Description |
| :--- | :--- | :--- |
| `op` | `string` (**required**) | `"launch"`, `"terminate"`, `"clear_state"`, `"install"`, `"open_deep_link"`, or `"press_back"`. |
| `app_id` | `string` | Optional Android package name or iOS bundle ID override. |
| `app_path` | `string` | Path to `.apk` or `.app` when `op` is `"install"`. |
| `url` | `string` | Deep link URL when `op` is `"open_deep_link"` (custom schemes, Universal/App Links, or Expo `exp://.../--/...` routes). |
| `timeout_ms` | `integer` | Optional timeout override. |

---

## Network Mocking & WebSockets

### `oxium_network_inspect`

Takes no parameters. Returns every HTTP/HTTPS exchange captured by Oxium's NetMock proxy in the current scope: method, URL, status code, latency, matched stub name, request/response bodies, and redacted headers.

### `oxium_network_stub`

Registers or overrides a NetMock stub live. Newer stubs take priority so you can override an earlier response during exploration.

| Parameter | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `method` | `string` (**required**) | — | HTTP method (`GET`, `POST`, `PUT`, `DELETE`, `ANY`). |
| `url_path` | `string` (**required**) | — | Exact URL path, e.g. `"/v1/auth/login"`. |
| `host` | `string` | optional | Optional host filter. |
| `status` | `integer` | `200` | Response status code. |
| `json_body` | `any` | optional | JSON response payload. |
| `body` | `string` | optional | Raw text response body. |
| `delay_ms` | `integer` | `0` | Artificial response delay in milliseconds. |
| `sequence` | `array<object>` | optional | Ordered responses for retries, e.g. `[{"status": 503}, {"status": 200, "json_body": {"ok": true}}]`. |

### `oxium_ws_control`

Controls mocked `ws://` / `wss://` channels from the MCP session.

| Parameter | Type | Description |
| :--- | :--- | :--- |
| `op` | `string` (**required**) | `"register"`, `"push_json"`, `"push_text"`, or `"close"`. |
| `url_path` | `string` | WebSocket path when `op` is `"register"` (e.g. `"/v1/orders/stream"`). |
| `host` | `string` | Optional host filter when registering. |
| `channel_id` | `string` | Channel ID returned by `"register"`; required for `push_json`, `push_text`, and `close`. |
| `json_body` | `any` | JSON payload to send when `op` is `"push_json"`. |
| `text` | `string` | Text frame to send when `op` is `"push_text"`. |
| `auto_reply_when` | `string` | Optional incoming frame match to trigger an automatic reply. |
| `auto_reply_payload` | `string` | Payload returned when `auto_reply_when` matches. |

---

## Codegen & Scope Control

### `oxium_generate_spec`

Correlates all verified UI actions and captured NetMock exchanges into a ready-to-run spec file and sanitized `mappings/*.json` stubs.

| Parameter | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `test_name` | `string` | `"test_agent_authored_flow"` | Function or test case name. |
| `language` | `"python" \| "typescript"` | `"python"` | Output language (`pytest` or `Vitest`). |
| `write_spec_path` | `string` | optional | File path to write the spec (e.g. `"tests/test_login.py"` or `"tests/login.test.ts"`). |
| `write_mocks_dir` | `string` | optional | Directory for generated NetMock JSON mappings. |

### `oxium_reset_scope`

Takes no parameters. Clears dynamic NetMock stubs, captured HTTP/HTTPS exchanges, and the verified action history so you can start authoring the next test case from a clean slate.

---

## Resources

MCP clients can read these three live JSON resources directly via `resources/read`:

| URI | MIME Type | Contents |
| :--- | :--- | :--- |
| `oxium://config` | `application/json` | Active `oxium.toml` configuration. |
| `oxium://ui/current` | `application/json` | Compact semantic snapshot of the current screen and recommended selectors. |
| `oxium://network/exchanges` | `application/json` | Intercepted HTTP/HTTPS traffic log from NetMock. |

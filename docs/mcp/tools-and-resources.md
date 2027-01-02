---
title: MCP Tools & Resources
description: Complete parameter reference for all 21 oxium mcp tools and 3 live MCP resources.
---

`oxium mcp` exposes **21 tools** (or **13 core tools** with `--profile core`, **9 inspection/session/assertion tools** with `--read-only`) and **3 read-only resources**. Every tool is implemented in `crates/oxium-mcp` and backed by the same Rust session, quiescence gate, and NetMock store used by the Python and TypeScript SDKs. All JSON responses are emitted in compact form to minimize token usage. Pass `--workspace-root <DIR>` to sandbox host file reads/writes when pairing Oxium with third-party MCP servers.

## Tools Overview

| Tool | What it does |
| :--- | :--- |
| `oxium_list_devices` | Lists connected Android ADB devices, iOS Simulators, physical iOS devices, and the virtual loopback target. |
| `oxium_session_connect` | Connects to `"virtual"`, `"android"` (optional `abstract_socket`), or `"ios"` and starts the isolated NetMock proxy. |
| `oxium_session_status` | Reports connection status, device metadata, network mode, active profile, read-only state, and recorded step count. |
| `oxium_disconnect` | Disconnects the active session and clears recorded steps and cached UI snapshots. |
| `oxium_inspect_ui` | Captures the `FlatUiNode` arena and returns visible elements with `recommended_selector` hints. |
| `oxium_query_element` | Queries a single selector against the live arena and returns state flags, text, label, count, and bounds. |
| `oxium_screenshot` | Returns a live device screenshot as multimodal `image/png` content. |
| `oxium_compare_screenshot` | Compares a live screenshot against a baseline PNG path (creates baseline if missing). |
| `oxium_act` | Runs one quiescence-gated action or assertion (including gestures, coordinate actions, and `ime_action`), appends it to the spec draft, and optionally returns a post-action UI diff (`include_ui`). |
| `oxium_act_batch` | Executes an ordered sequence of `oxium_act` steps in a single tool call to reduce LLM round-trips. |
| `oxium_app_lifecycle` | Launches, terminates, clears, installs, uninstalls, activates, backgrounds, queries state, deep-links, or navigates back in the target app. |
| `oxium_device_control` | Controls permissions (incl. multi-user), orientation, rotation, OS environment, notifications, hardware, biometrics, clipboard, keyboard, files/media, WebView contexts, global actions, focus, node cache, frame stats, displays, and accessibility event waiting/streaming. |
| `oxium_network_inspect` | Lists intercepted HTTP/HTTPS exchanges (auth headers redacted, status, latency, matched stub, bodies). |
| `oxium_network_stub` | Registers or overrides a NetMock HTTP/HTTPS stub or ordered retry sequence. |
| `oxium_network_expect` | Asserts an auto-retrying network/WS expectation (`stub_called`, `endpoint_called`, `no_unmocked_requests`, `ws_*`) or waits for network quiescence. |
| `oxium_network_conditions` | Sets, gets, or clears hermetic per-device network throttling, or switches `mode`, adds passthrough hosts / idle-ignore URLs, or loads a WireMock dir. |
| `oxium_ws_control` | Registers a mocked `ws://` / `wss://` channel, pushes text/JSON/binary frames, adds auto-replies, inspects status, or closes the socket. |
| `oxium_grpc_control` | Registers a mocked gRPC / gRPC-Web channel, pushes base64 protobuf frames, inspects status/captured frames, or closes the stream. |
| `oxium_record_control` | Starts, stops, or drains human-in-the-loop touch recording (`start`, `stop`, `take`). |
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

Captures the current `FlatUiNode` binary arena and returns compact visible nodes, each with a pre-computed `recommended_selector` (`app.id("...")`, `app.label("...")`, `app.role("button", text="...")`) plus the current `XXH3` layout hash. Null string fields and default booleans (`clickable: false`, `enabled: true`) are omitted; when set, elements include `clickable`, `enabled: false`, `checked`, `focused`, `busy_loading`, and `web_content`.

Optional parameters:
- `only_interactive` (`boolean`, default `false`): Only return clickable/input/toggle elements.
- `text_contains` (`string`): Case-insensitive filter across `test_id`, `text`, `label`, and `placeholder`.
- `limit` (`integer`): Maximum elements to return (sets `truncated: true` and `total_matching` when capped).
- `include_bounds` (`boolean`, default `true`): Set `false` to omit `[x, y, w, h]` bounds.
- `since_hash` (`string`): Returns `{ "unchanged": true, "quiescence_hash": "..." }` if unchanged.
- `diff` (`boolean`, default `false`): Returns only `added`, `changed`, and `removed` elements since the last snapshot.

Use this as your primary way to inspect screens. It runs in a few milliseconds and uses a fraction of the tokens a raw XML dump or image costs.

### `oxium_query_element`

Resolves a single selector (`by`, `value`, optional `role_text`) against the live binary UI arena and returns `count`, `visible`, `enabled`, `checked`, `focused`, `text`, `label`, and `bounds`.

### `oxium_screenshot`

Takes no parameters. Returns a live PNG frame as native MCP `image/png` content. Use it when visual layout matters (overlapping dialogs, custom canvas rendering, clipped text, or color contrast).

### `oxium_compare_screenshot`

Compares a live screenshot against a baseline PNG path. Writes the baseline automatically on first run if missing; returns `{ ok, baseline_path, diff_ratio, max_diff_ratio }` or fails if the diff ratio exceeds `max_diff_ratio`.

| Parameter | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `baseline_path` | `string` (**required**) | — | Path to the baseline PNG file. |
| `max_diff_ratio` | `number` | `0.0` | Maximum allowed byte-level diff ratio before failing. |

---

## Actions & App Lifecycle

### `oxium_act`

Runs a single action or assertion on-device after waiting for the 3-frame `XXH3` quiescence gate. If the call succeeds, the step is added to the current spec draft.

| Parameter | Type | Description |
| :--- | :--- | :--- |
| `action` | `string` (**required**) | One of the supported actions or assertions listed below. |
| `by` | `string` | Selector strategy: `"id"`, `"test_id"`, `"text"`, `"text_contains"`, `"label"`, `"placeholder"`, or `"role"`. |
| `value` | `string` | Selector value (optional for `press_back`, `press_key`, `press_key_combo`, `rotary_scroll`, `global_action`, `multi_touch_gesture`, `stylus_tap`, `hover_at`, `tap_at`, `long_press_at`, `swipe_at`, `hide_keyboard`). |
| `role_text` | `string` | Optional visible-text filter when `by` is `"role"`. |
| `key` | `string` | Device key name for `press_key`, `press_key_combo`, or `focus_with_dpad`. |
| `meta_state` | `integer` | Android `KeyEvent` `metaState` bitmask for `press_key_combo` (e.g. `4096` = `META_CTRL_ON`). |
| `global_action` | `string` | System action for `global_action`: `"back"`, `"home"`, `"recents"`, `"notifications"`, `"quick_settings"`, `"power_dialog"`, `"toggle_split_screen"`, `"lock_screen"`, `"take_screenshot"`, or `"dismiss_notification_shade"`. |
| `strokes` | `array<object>` | Array of finger strokes (`[{ points: [{ x, y, t_ms }] }]`) for `multi_touch_gesture` (capped at `<= 10` strokes, `<= 500` points/stroke, `t_ms <= 10000`). |
| `pressure_percent` | `integer` | Optional stylus pressure (`1..=100`) for `stylus_tap`. |
| `start`, `end` | `integer` | Selection indices for `set_selection`. |
| `clipboard_op` | `string` | Node clipboard op for `clipboard_action`: `"copy"`, `"cut"`, or `"paste"`. |
| `node_op` | `string` | Node semantic op for `node_action`: `"expand"`, `"collapse"`, `"dismiss"`, `"select"`, `"scroll_forward"`, or `"scroll_backward"`. |
| `action_label` | `string` | Custom `AccessibilityAction` label (exact/case-insensitive) or numeric action ID for `custom_action`. |
| `delta` | `integer` | Signed rotary scroll delta for `rotary_scroll` (Android `AXIS_SCROLL`: positive scrolls up, negative scrolls down). |
| `max_steps` | `integer` | Max D-pad presses for `focus_with_dpad` (default `15`). |
| `text` | `string` | Text to type or assert. |
| `ime_action` | `string` | Optional IME action for `type_text`: `"done"`, `"search"`, `"next"`, `"send"`, or `"go"`. |
| `scale` | `number` | Zoom scale multiplier for `pinch` (e.g. `2.0` zoom in, `0.5` zoom out). |
| `target_by`, `target_value`, `target_role_text` | `string` | Destination selector for `drag_to`. |
| `set_value` | `string` | Native slider/stepper/picker value for `set_value`. |
| `x`, `y` | `integer` | Screen coordinates in pixels for `tap_at` and `long_press_at`. |
| `x1`, `y1`, `x2`, `y2` | `integer` | Start/end coordinates in pixels for `swipe_at`. |
| `pattern` | `string` | Regular expression for `expect_match_text`. |
| `count` | `integer` | Expected node count for `expect_have_count`. |
| `clear_first` | `boolean` | Clears input before `type_text` (default `true`). |
| `dx`, `dy` | `integer` | Swipe delta in pixels for `swipe` and `scroll_until_visible`. |
| `duration_ms` | `integer` | Gesture or long-press duration in milliseconds. |
| `max_swipes` | `integer` | Maximum swipe attempts for `scroll_until_visible`. |
| `timeout_ms` | `integer` | Per-action timeout override in milliseconds. |
| `record` | `boolean` | Set `false` during manual debugging to skip appending to the spec draft (default `true`). |
| `include_ui` | `"none" \| "diff" \| "full"` | Optionally include post-action UI diff or full digest (default `"none"`). |

**Supported `action` values:**
- Interactions: `tap`, `double_tap`, `type_text`, `clear_text`, `long_press`, `swipe`, `scroll_until_visible`, `pinch`, `drag_to`, `set_value`, `tap_at`, `long_press_at`, `swipe_at`, `hide_keyboard`, `press_back`, `press_key`, `press_key_combo`, `rotary_scroll`, `focus_with_dpad`, `global_action`, `multi_touch_gesture`, `stylus_tap`, `hover_at`, `set_selection`, `clipboard_action`, `node_action`, `custom_action`
- Assertions: `assert_visible`, `assert_not_visible`, `expect_visible`, `expect_not_visible`, `expect_enabled`, `expect_disabled`, `expect_checked`, `expect_not_checked`, `expect_focused`, `expect_have_text`, `expect_contain_text`, `expect_match_text`, `expect_have_count`

**Supported `key` names:** `back`, `home`, `menu`, `dpad_up`, `dpad_down`, `dpad_left`, `dpad_right`, `dpad_center`, `enter`, `volume_up`, `volume_down`, `volume_mute`, `media_play_pause`, `media_next`, `media_previous`, `power`, `stem_primary`, `stem_1`, `stem_2`, `stem_3`, `wakeup`, `app_switch`, `search`.

### `oxium_app_lifecycle`

| Parameter | Type | Description |
| :--- | :--- | :--- |
| `op` | `string` (**required**) | `"launch"`, `"terminate"`, `"clear_state"`, `"install"`, `"uninstall"`, `"activate"`, `"send_to_background"`, `"is_installed"`, `"app_state"`, `"open_deep_link"`, or `"press_back"`. |
| `app_id` | `string` | Optional Android package name or iOS bundle ID override. |
| `app_path` | `string` | Path to `.apk` or `.app` when `op` is `"install"`. |
| `url` | `string` | Deep link URL when `op` is `"open_deep_link"` (custom schemes, Universal/App Links, or Expo `exp://.../--/...` routes). |
| `duration_ms` | `integer` | Optional background duration before re-activating (`send_to_background`). |
| `timeout_ms` | `integer` | Optional timeout override. |

### `oxium_device_control`

Single `op`-dispatched tool for device controls and scenario simulation:

- **Permissions:** `grant_permission`, `revoke_permission`, `reset_permissions` (`permission`, `app_id`, `service`)
- **Orientation:** `set_orientation` (`orientation`), `get_orientation`
- **OS environment:** `set_appearance` (`dark`), `set_font_scale` (`scale`), `set_locale` (`locale`), `set_timezone` (`timezone`), `set_location` (`lat`, `lon`), `clear_location`
- **Notifications & hardware:** `send_push_notification` (`payload_json` or `payload`, `app_id`), `open_notifications`, `lock`, `unlock`, `set_battery` (`level`, `charging`), `set_connectivity` (`wifi`, `cellular`, `airplane`), `set_biometric_enrolled` (`enrolled`), `biometric_match` (`success`)
- **Clipboard & keyboard:** `set_clipboard` (`text`), `get_clipboard`, `is_keyboard_visible`, `hide_keyboard`
- **Files & media:** `push_file` (`local_path`, `remote_path`, `app_id`), `pull_file` (`remote_path`, `local_path`, `app_id`), `add_media` (`local_path`, `remote_dir`)
- **WebView contexts:** `list_contexts`, `switch_context` (`context`)
- **`UiAutomation` parity:** `perform_global_action` (`action`), `clear_cache`, `find_focus` (`kind`: `"input" \| "accessibility"`), `set_service_config` (`config`), `wait_for_idle` (`idle_timeout_ms`, `timeout_ms`), `set_rotation` (`rotation`: `"freeze_0" \| "freeze_90" \| "freeze_180" \| "freeze_270" \| "freeze_current" \| "unfreeze"`), `frame_stats` (`stats_op`: `"get_animation" \| "clear_animation" \| "get_content" \| "clear_content"`, optional `window_id`), `execute_and_wait_for_event` (`filter`, `timeout_ms`, optional inline `action_args`), `take_accessibility_events`, `list_displays`, `grant_permission_as_user` (`permission`, `user_id`, optional `app_id`), `revoke_permission_as_user` (`permission`, `user_id`, optional `app_id`).
- **Android Automotive OS (AAOS):** `set_active_display` (`display_id`, negative or `null` resets to default display), `emulate_driving_state` (`state`: `"parked" \| "idling" \| "drive" \| "moving" \| "reverse"`), `car_inject_rotary` (`clockwise`, `steps` `1..=50`), `get_distraction_optimized_activities` (optional `app_id` / `package`).

> **Hardening bounds:** `wait_for_idle` clamps `idle_timeout_ms` to `10..=10_000` and `timeout_ms` to `idle..=60_000`; `execute_and_wait_for_event` clamps `timeout_ms` to `50..=60_000`; `multi_touch_gesture` clamps to `<= 10` strokes, `<= 500` points/stroke, and `t_ms <= 10_000`. Streamed accessibility events (`stream_events: true`) are automatically disabled when the last client disconnects and ring-buffered at `1024` entries on the host.

---

## Network Mocking & WebSockets

### `oxium_act_batch`

Executes a sequence of quiescence-gated `oxium_act` argument objects in a single tool call to reduce LLM round-trips.

| Parameter | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `steps` | `array<object>` (**required**) | — | Ordered list of `oxium_act` argument objects. |
| `stop_on_error` | `boolean` | `true` | Stop executing remaining steps on the first failure. |
| `include_ui` | `"none" \| "diff" \| "full"` | `"none"` | Optionally attach the post-batch UI diff or full digest. |

### `oxium_network_inspect`

Returns HTTP/HTTPS exchanges captured by Oxium's NetMock proxy in the current scope (headers redacted, bodies UTF-8 safely truncated by `max_body_bytes` with explicit `*_truncated` flags).

| Parameter | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `summary_only` | `boolean` | `false` | Omit headers and bodies for a compact listing. |
| `url_contains` | `string` | optional | Case-insensitive URL substring filter. |
| `method` | `string` | optional | Filter by HTTP method. |
| `since_mono_ms` | `integer` | optional | Only return exchanges at or after this monotonic timestamp. |
| `limit` | `integer` | `50` | Maximum most-recent exchanges / WebSocket frames to return. |
| `max_body_bytes` | `integer` | `4096` | Max bytes per request/response body (capped at `1 MiB`; `0` selects the `1 MiB` cap). |
| `include_ws` | `boolean` | `true` | Include captured WebSocket frames. |
| `include_grpc` | `boolean` | `false` | Include captured gRPC / gRPC-Web frames. |
| `stub_id` | `string` | optional | Return the hit count (`stub_call_count`) for a specific stub ID. |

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

### `oxium_network_conditions`

Configures hermetic per-device network throttling inside Oxium's NetMock proxy (automatically reset on `oxium_reset_scope`).

| Parameter | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `op` | `"set" \| "get" \| "clear"` | `"set"` | Operation to perform. |
| `offline` | `boolean` | `false` | Drops all proxied requests while enabled. |
| `latency_ms` | `integer` | `0` | Added per-request latency in milliseconds. |
| `download_kbps` | `integer` | optional | Download bandwidth cap in kbps. |
| `upload_kbps` | `integer` | optional | Upload bandwidth cap in kbps. |
| `packet_loss_percent` | `integer` | `0` | Percentage (`0..=100`) of requests dropped with HTTP `503`. |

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
| `include_code` | `boolean` | auto | Return generated code/mappings inline (defaults to `false` when `write_spec_path` is provided, `true` otherwise). |
| `include_all_languages` | `boolean` | `false` | When `include_code` is `true`, return both Python and TypeScript specs instead of only the requested `language`. |

### `oxium_reset_scope`

Takes no parameters. Clears dynamic NetMock stubs, captured HTTP/HTTPS exchanges, and the verified action history so you can start authoring the next test case from a clean slate.

### `oxium_list_devices`

Read-only target discovery tool. Accepts optional `platform` (`"all" | "android" | "ios"`, default `"all"`) and returns `virtual`, `android` (ADB devices), `ios_simulators`, and `ios_devices` (physical devices on macOS).

### `oxium_network_expect`

Read-only auto-retrying network assertion tool backed by `OxiumSession::expect_network` and `wait_network_quiescence`. Accepts `op` (`"expect" | "wait_quiescence"`), `kind` (`"stub_called"`, `"endpoint_called"`, `"no_unmocked_requests"`, `"ws_connected"`, `"ws_received_text"`, `"ws_received_json"`, `"ws_closed"`), optional nested `expectation`, and `timeout_ms` (capped at `120_000`).

### `oxium_grpc_control`

Controls mocked gRPC / gRPC-Web channels on `GrpcHub`: `op` (`"register" | "push_base64" | "status" | "close" | "frames"`), `service`, `method`, `host`, `channel_id`, `base64`, `compressed`, `message`, and `limit`.

### `oxium_record_control`

Controls human-in-the-loop touch recording on the active device: `op` (`"start" | "stop" | "take"`).

---

## Resources

MCP clients can read these three live JSON resources directly via `resources/read`:

| URI | MIME Type | Contents |
| :--- | :--- | :--- |
| `oxium://config` | `application/json` | Active `oxium.toml` configuration. |
| `oxium://ui/current` | `application/json` | Compact semantic snapshot of the current screen and recommended selectors. |
| `oxium://network/exchanges` | `application/json` | Intercepted HTTP/HTTPS traffic log from NetMock. |

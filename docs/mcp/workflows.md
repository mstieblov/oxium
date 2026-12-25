---
title: MCP Workflows & Recipes
description: Practical patterns for authoring tests, mocking 503 retries, pushing WebSocket events, self-healing selectors, and automating Wear OS or Android TV with oxium mcp.
---

A good MCP session avoids guessing selectors from static source code. Instead, you inspect the live screen, exercise the flow with real quiescence checks, and export a test that you immediately verify in `hermetic` mode.

## 1. The 5-Step Spec Authoring Loop

1. **Connect & reset scope:** Call `oxium_session_connect` (`"android"`, `"ios"`, or `"virtual"`). Use `"hybrid"` while discovering live backend responses, or `"hermetic"` when building offline stubs from scratch. Call `oxium_reset_scope` before each new test.
2. **Read the UI arena first:** Call `oxium_inspect_ui` to get every visible element with its `recommended_selector`. Only call `oxium_screenshot` when you need to check visual alignment, overlapping modals, or canvas rendering.
3. **Register edge-case stubs before tapping:** If you want to test an error banner, empty state, or retry sequence, call `oxium_network_stub` **before** the action that triggers the request.
4. **Drive the flow & inspect traffic:** Step through with `oxium_act` and verify API payloads with `oxium_network_inspect`. Every passing `oxium_act` is appended to the draft spec.
5. **Generate & verify hermetically:** Call `oxium_generate_spec` with `write_spec_path` and `write_mocks_dir`, then run the generated test with `oxium run -v <write_spec_path>` in `hermetic` mode to confirm it passes with zero live backend calls.

## 2. Testing a `503 → 200` Retry Sequence

Register an ordered sequence before tapping the submit button:

```json
{
  "tool": "oxium_network_stub",
  "arguments": {
    "method": "POST",
    "url_path": "/v2/payments",
    "sequence": [
      { "status": 503, "delay_ms": 50, "json_body": { "retryable": true } },
      { "status": 200, "json_body": { "message": "Payment confirmed" } }
    ]
  }
}
```

Then tap the button and assert the final message:

```json
{
  "tool": "oxium_act",
  "arguments": {
    "by": "role",
    "value": "button",
    "role_text": "Pay Now",
    "action": "tap"
  }
}
```

```json
{
  "tool": "oxium_act",
  "arguments": {
    "by": "text",
    "value": "Payment confirmed",
    "action": "expect_visible"
  }
}
```

When you call `oxium_generate_spec`, the sequence and assertions carry over into the generated spec.

## 3. Pushing Live WebSocket Updates

To test order tracking, chat messages, or live tickers:

1. Register a mocked channel:
   ```json
   {
     "tool": "oxium_ws_control",
     "arguments": { "op": "register", "url_path": "/v1/orders/stream" }
   }
   ```
2. Trigger the screen transition in the app so it opens `/v1/orders/stream`.
3. Push a frame using the returned `channel_id`:
   ```json
   {
     "tool": "oxium_ws_control",
     "arguments": {
       "op": "push_json",
       "channel_id": "<channel_id>",
       "json_body": { "order_id": "INV-2049", "status": "delivered" }
     }
   }
   ```
4. Assert the updated text with `oxium_act` (`expect_visible` or `expect_contain_text`), then close the channel if needed (`op: "close"`).

## 4. Wear OS & Android TV Flows

`oxium_act` supports hardware keys, rotary crowns, and D-pad navigation directly:

- **Wake & side button (Wear OS):** `press_key` with `key: "wakeup"` or `key: "stem_primary"`.
- **Rotary crown scroll (Wear OS):** `rotary_scroll` with `delta: -6` to scroll down (toward bottom) or `delta: 6` to scroll up (toward top), matching Android `AXIS_SCROLL` polarity.
- **Long-press remote button (Android TV):** `press_key` with `key: "dpad_down"` and `duration_ms: 650`.
- **Move D-pad focus to a target:** `focus_with_dpad` with `by`, `value`, and optional `max_steps` (defaults to `15`).

## 5. Android `UiAutomation` Parity Flows

Use `oxium_device_control` and `oxium_act` to drive Android system surfaces, accessibility actions, and diagnostics without leaving MCP:

- **Global actions:** `oxium_device_control({ "op": "perform_global_action", "action": "quick_settings" })` or `oxium_act({ "action": "global_action", "global_action": "dismiss_notification_shade" })`.
- **Event-driven waits (toasts / window transitions):**
  ```json
  {
    "tool": "oxium_device_control",
    "arguments": {
      "op": "execute_and_wait_for_event",
      "filter": { "text_contains": "Saved" },
      "timeout_ms": 5000,
      "action_args": { "by": "test_id", "value": "save_btn", "action": "tap" }
    }
  }
  ```
- **Focus, cache & multi-display checks:** `find_focus` (`kind: "input"` or `"accessibility"`), `clear_cache` (API 33+), and `list_displays` (`getWindowsOnAllDisplays`).
- **Frame stats & rotation:** `frame_stats` (`stats_op: "get_animation"` / `"get_content"`) and `set_rotation` (`"freeze_90"` / `"unfreeze"`).
- **Compose/View semantic node actions:** `oxium_act` with `clipboard_action`, `node_action`, `set_selection`, or `custom_action` (`action_label`).

## 6. Self-Healing a Broken Selector

When a CI test fails because a button label or `testID` changed:

1. Connect to the failing screen with `oxium_session_connect` and navigate via `oxium_app_lifecycle` (`launch` or `open_deep_link`).
2. Call `oxium_inspect_ui` to see the live `FlatUiNode` tree and current `recommended_selector`.
3. Confirm the replacement selector works with `oxium_act`.
4. Update the existing test file with the verified selector and re-run `oxium run`.

## Selector Priority

Pick selectors in this order so generated specs stay stable across Android, iOS, and React Native:

1. `app.id("<test_id>")` — React Native `testID`, Android `resource-id`, Compose `testTag`, iOS `accessibilityIdentifier`.
2. `app.label("<accessibility_label>")` — Semantic accessibility label.
3. `app.role("<role>", text="<copy>")` — Role plus visible copy, e.g. `app.role("button", text="Pay Now")`.
4. `app.placeholder("<hint>")` — Input placeholder when no `testID` exists.

## Common Gotchas

- **Dynamic stub overrides:** Calling `oxium_network_stub` twice for the same method and path lets the newer stub take precedence. Call `oxium_reset_scope` between tests so overrides do not carry over.
- **Expo Go deep links:** Pass full `exp://127.0.0.1:8081/--/route` URLs to `oxium_app_lifecycle` with `op: "open_deep_link"`.
- **Manual exploration without recording:** Pass `record: false` to `oxium_act` when poking around a screen manually, or use `oxium_act_batch` with `include_ui: "diff"` to collapse multi-step flows into one turn.
- **Unknown tool calls:** Calling an unsupported tool name returns an MCP error (`isError: true`) without crashing the server session.

## Related

- [Token Efficiency & Batching](../token-efficiency/) — Save LLM turns and tokens with batching, diffs, and `--profile core`.
- [Multi-MCP & Hardening](../security-and-multi-mcp/) — Pair Oxium safely with Figma, Sentry, or GitHub MCP using `--workspace-root` and `--read-only`.

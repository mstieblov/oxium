---
name: oxium-spec-writer
description: >-
  Agentic mobile E2E test authoring and self-healing workflow using Oxium's built-in MCP server
  (`oxium mcp`). Activate whenever asked to write, explore, debug, or heal mobile automation
  tests (`pytest` or `Vitest`) or WireMock/GraphQL/gRPC network stubs for
  Android, iOS, or React Native apps.
---

# Agentic Mobile Spec Authoring with Oxium MCP

Never guess or hallucinate UI selectors (`testID`, `resource-id`, `accessibilityIdentifier`, or labels) from static source code alone. Always verify every step against the live binary UI arena and MITM proxy before committing a test spec.

## Golden 5-Step Workflow

1. **Connect & Reset Scope:**
   - Call `oxium_session_connect` (`target`: `"android"`, `"ios"`, or `"virtual"`; `network_mode`: `"hybrid"` while exploring live backends, or `"hermetic"` when building offline stubs).
   - For Android Device Streaming (`android device remote`), pass the streamed `adbd` serial directly (`device`: `"localhost:<port>"`).
   - Use `oxium_session_status` to inspect active device/proxy state and `oxium_disconnect` to tear down cleanly.
   - Call `oxium_reset_scope` before drafting each independent test function.

2. **Inspect Semantic UI Arena (Token-Efficient First):**
   - Call `oxium_inspect_ui` first. It reads Oxium's 48-byte `FlatUiNode` binary arena in `<5ms` and returns sparse visible elements with exact `recommended_selector` values (`app.id("...")`, `app.label("...")`, `app.role("button", text="...")`).
   - Keep payloads lean on dense screens with `only_interactive: true`, `text_contains`, `limit`, `include_bounds: false`, `since_hash`, or `diff: true`.
   - Call `oxium_screenshot` only for visual layout confirmation (overlapping modals, custom canvas, or final verification).

3. **Stub Edge Cases & Batch Verified Actions:**
   - To test error banners, loading retries (`503 -> 200`), or empty states, register deterministic mocks via `oxium_network_stub` **before** tapping the triggering element (supports REST, `graphql`, `matchesJsonPath`, and `responseSequence`).
   - Use `oxium_network_conditions` for offline/3G/lossy simulation, `oxium_ws_control` for WebSocket frames, and `oxium_device_control` for permissions, orientation, appearance, biometrics, or clipboard.
   - Collapse multi-step flows with `oxium_act_batch` (up to `100` steps, `include_ui: "diff"` to avoid an extra inspect turn). Every step passes Oxium's 3-frame `XXH3` quiescence gate and records to `verified_steps`.
   - Pass `record: false` on exploratory `oxium_act` calls so manual poking does not pollute the generated spec.

4. **Inspect Correlated Backend Traffic (Bounded):**
   - Call `oxium_network_inspect` with `{ "summary_only": true, "include_ws": false }` to browse endpoints cheaply, then drill into one call with `url_contains`, `method`, and `max_body_bytes: 0`.
   - Sensitive headers and recursive JSON secret keys (`access_token`, `password`, `authorization`, `jwt`, etc.) are automatically redacted before truncation.

5. **Synthesize & Verify Hermetically in CI Mode:**
   - Call `oxium_generate_spec` (`test_name`, `write_spec_path`, `write_mocks_dir`, optional `language`: `"python"` or `"typescript"`). When writing to disk, inline code echoes are omitted by default (`include_code: false`).
   - Run `oxium run -v <write_spec_path>` (with `mode = "hermetic"`) to prove the generated spec passes end-to-end with zero live network dependencies!

## Selector Resilience Hierarchy

Always prefer selectors in this order:
1. `app.id("<test_id>")` — React Native `testID`, Jetpack Compose `testTag` / Android `resource-id`, iOS `accessibilityIdentifier` (immune to i18n copy changes).
   - *Compose note:* If a `TestId` inside a `Dialog` or `ModalBottomSheet` returns `0` matches while visible labels exist, ensure the app sets `semantics { testTagsAsResourceId = true }`.
2. `app.label("<accessibility_label>")` — Semantic accessibility label.
3. `app.role("<role>", text="<copy>")` — Role + visible text (e.g., `app.role("button", text="Pay Now")`).
4. `app.placeholder("<hint>")` — Input field placeholder when no `testID` is set.

## MCP Profiles, Hardening & Harness Hygiene

- **Schema trimming:** Use `oxium mcp --profile core` (13 core authoring tools vs 21 in `all`) when running alongside other MCP servers.
- **Safety flags:** Use `--workspace-root <DIR>` to sandbox host file paths and `--read-only` (9 non-mutating tools including `oxium_list_devices` and `oxium_network_expect`) when pairing with untrusted third-party MCP servers (Figma, Sentry, GitHub).
- **Android docs as Markdown:** When checking Android/Compose APIs during debugging, fetch `developer.android.com` URLs with a `.md` suffix (or `Accept: text/markdown`) rather than HTML.
- **Do not weaken failing specs:** When fixing an app bug against an existing Oxium test, fix the app rather than loosening selectors, timeouts, or assertions in `tests/` (pair with a harness hook to enforce this automatically).

---
name: oxium-spec-writer
description: >-
  Agentic mobile E2E test authoring and self-healing workflow using Oxium's built-in MCP server
  (`oxium mcp`). Activate whenever asked to write, explore, debug, or heal mobile automation
  tests (`tests/test_*.py`) or WireMock network stubs for Android, iOS, or React Native apps.
---

# Agentic Mobile Spec Authoring with Oxium MCP

Never guess or hallucinate UI selectors (`testID`, `resource-id`, `accessibilityIdentifier`, or labels) from static source code alone. Always verify every step against the live binary UI arena and MITM proxy before committing a test spec.

## Golden 5-Step Workflow

1. **Connect & Reset Scope:**
   - Call `oxium_session_connect` (`target`: `"android"`, `"ios"`, or `"virtual"`; `network_mode`: `"hybrid"` while exploring live backends, or `"hermetic"` when building offline stubs).
   - Call `oxium_reset_scope` before drafting each independent test function.

2. **Inspect Semantic UI Arena (Prefer `oxium_inspect_ui` over Raw Pixels):**
   - Call `oxium_inspect_ui` first. It reads Oxium's 48-byte `FlatUiNode` binary arena in `<5ms` and returns every visible element along with its **exact `recommended_selector`** (`app.id("...")`, `app.label("...")`, `app.role("button", text="...")`).
   - Call `oxium_screenshot` only when you need visual layout confirmation (e.g., overlapping modals or custom canvas rendering).

3. **Stub Edge Cases & Execute Live Actions:**
   - To test error banners, loading retries (`503 -> 200`), or empty states, register deterministic mocks via `oxium_network_stub` **before** tapping the triggering element.
   - Execute each interaction via `oxium_act`. Every succeeding `oxium_act` call passes Oxium's 3-frame `XXH3` UI quiescence gate and automatically appends to the verified step timeline.

4. **Inspect Correlated Backend Traffic:**
   - Call `oxium_network_inspect` after screen transitions to see the exact HTTP/HTTPS endpoints, status codes, and JSON payloads intercepted by Oxium's MITM proxy (auth headers are automatically redacted).

5. **Synthesize & Verify Hermetically in CI Mode:**
   - Call `oxium_generate_spec` (`test_name`, `write_spec_path`, `write_mocks_dir`) to emit the correlated `pytest` file and sanitized WireMock `mappings/*.json` stubs.
   - Run `oxium run -v <write_spec_path>` (with `mode = "hermetic"`) to prove the generated spec passes end-to-end with zero live network dependencies!

## Selector Resilience Hierarchy

Always prefer selectors in this order:
1. `app.id("<test_id>")` — React Native `testID`, Jetpack Compose `testTag` / Android `resource-id`, iOS `accessibilityIdentifier` (immune to i18n copy changes).
2. `app.label("<accessibility_label>")` — Semantic accessibility label.
3. `app.role("<role>", text="<copy>")` — Role + visible text (e.g., `app.role("button", text="Pay Now")`).
4. `app.placeholder("<hint>")` — Input field placeholder when no `testID` is set.

## Harness & Token Hygiene

- **Android docs as Markdown:** When checking Android/Compose APIs during debugging, fetch `developer.android.com` URLs with a `.md` suffix (or `Accept: text/markdown`) rather than HTML.
- **Do not weaken failing specs:** When fixing an app bug against an existing Oxium test, fix the app rather than loosening selectors, timeouts, or assertions in `tests/` (pair with a harness hook to enforce this automatically).

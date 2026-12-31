---
title: Token Efficiency & Batching
description: Cut LLM token usage and round-trips in oxium mcp using oxium_act_batch, incremental UI diffs, bounded network inspection, and --profile core.
---

Every tool call in an MCP session re-sends the full conversation history and tool schemas. In long mobile authoring or debugging loops, **turn count** and **unbounded JSON payloads** dominate cost. `oxium mcp` (`v0.7.0+`) ships compact defaults and opt-in controls to keep sessions lean without sacrificing selector accuracy or visual fidelity.

## 1. Compact Defaults (Zero Config)

- **Compact JSON:** All tool and resource responses emit minified JSON (no pretty-print indentation or extra newlines).
- **Sparse UI digests:** `build_compact_llm_ui_digest` omits `null` string fields (`test_id`, `text`, `label`, `placeholder`), unused `node_idx`, and default booleans (`clickable: false`, `enabled: true`). `recommended_selector` and `bounds` stay enabled by default so agents do not lose selector quality.
- **No redundant spec echoes:** When `oxium_generate_spec` writes files to disk (`write_spec_path`), inline `pytest_spec_code`, `typescript_spec_code`, and `wiremock_mappings` are omitted unless `include_code: true` is passed. In dry-run mode (no `write_spec_path`), only the requested `language` is returned unless `include_all_languages: true`.
- **Full-resolution screenshots preserved:** `oxium_screenshot` intentionally keeps raw full-resolution PNG output to avoid lossy downscaling and visual regressions. Continue calling `oxium_inspect_ui` first and reserve `oxium_screenshot` for visual verification.

## 2. Collapse Round-Trips with `oxium_act_batch`

Instead of spending 3 separate LLM turns to fill a login form and tap Submit, send one batch call. Every step still executes sequentially through Oxium's 3-frame `XXH3` quiescence gate and records to `verified_steps` (capped at `100` steps per batch):

```json
{
  "tool": "oxium_act_batch",
  "arguments": {
    "include_ui": "diff",
    "stop_on_error": true,
    "steps": [
      { "by": "test_id", "value": "email_input", "action": "type_text", "text": "qa@oxium.dev" },
      { "by": "test_id", "value": "password_input", "action": "type_text", "text": "s3cr3t" },
      { "by": "test_id", "value": "login_submit_btn", "action": "tap" }
    ]
  }
}
```

Passing `include_ui: "diff"` on `oxium_act` or `oxium_act_batch` attaches the post-action UI diff directly to the reply, saving an extra `oxium_inspect_ui` round-trip.

## 3. Incremental UI Inspection

Use `oxium_inspect_ui` options when exploring dense screens or long scrolling lists:

| Option | Effect |
| :--- | :--- |
| `since_hash` | Returns `{ "unchanged": true, "quiescence_hash": "..." }` if the screen matches the previous hash. |
| `diff: true` | Returns only `added`, `changed`, and `removed` elements since the last cached snapshot. |
| `only_interactive: true` | Filters to clickable, input, switch, and checkbox elements. |
| `text_contains` | Case-insensitive substring filter across `test_id`, `text`, `label`, and `placeholder`. |
| `limit` | Caps returned elements and sets `truncated: true` + `total_matching` so truncation is never silent. |
| `include_bounds: false` | Drops `[x, y, w, h]` coordinates when selector-based actions don't need them. |

## 4. Bounded Network Inspection

`oxium_network_inspect` defaults to the 50 most recent exchanges and truncates bodies at `4096` bytes (UTF-8 safe, with `request_body_truncated` / `response_body_truncated` flags).

- **Browse cheaply:** Pass `{ "summary_only": true, "include_ws": false }` to list method, URL, status, duration, and matched stub ID without headers or bodies.
- **Bounded body reads:** `oxium_network_inspect` defaults to `50` exchanges (max `500`) and `4096` bytes per body (`max_body_bytes: 0` caps at `1 MiB` rather than unbounded).

## 5. Trim Per-Turn Schema Overhead with `--profile core`

When an agent only needs UI inspection, actions, mocking, and spec generation — especially when running alongside other MCP servers — start Oxium with `--profile core`:

```json
{
  "mcpServers": {
    "oxium": {
      "command": "oxium",
      "args": ["--config", "oxium.toml", "mcp", "--profile", "core"]
    }
  }
}
```

- `--profile all` (default): Exposes all **21** tools.
- `--profile core`: Exposes the **13** core authoring tools (omits `oxium_device_control`, `oxium_network_conditions`, `oxium_ws_control`, `oxium_compare_screenshot`, `oxium_list_devices`, `oxium_network_expect`, `oxium_grpc_control`, and `oxium_record_control`).

## Related

- [Multi-MCP & Hardening](../security-and-multi-mcp/) — Pairing Oxium with Figma, Sentry, or GitHub MCP safely.
- [Tools & Resources Reference](../tools-and-resources/) — Full parameter tables for all 21 tools.

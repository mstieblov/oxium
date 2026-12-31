---
title: Multi-MCP & Hardening
description: Safely pair oxium mcp with third-party MCP servers like Figma, Sentry, or GitHub using --workspace-root, --read-only, and automatic secret redaction.
---

MCP clients (Claude Code, Cursor, Antigravity, VS Code) orchestrate multiple MCP servers in the same session. You can connect `oxium mcp` directly alongside **Figma MCP**, **Sentry**, **GitHub**, or **Linear** for manual debugging and design-to-device review — no custom connectors are needed inside Oxium.

## Example: Figma + Oxium Design Review Config

```json
{
  "mcpServers": {
    "figma": {
      "url": "https://mcp.figma.com/mcp"
    },
    "oxium": {
      "command": "oxium",
      "args": [
        "--config", "oxium.toml",
        "mcp",
        "--workspace-root", ".",
        "--profile", "all"
      ],
      "env": {
        "RUST_LOG": "warn"
      }
    }
  }
}
```

A typical design-to-device debugging loop:

1. Query Figma MCP for the target frame's layout, copy, and rendered image.
2. Connect to the live app via `oxium_session_connect` (`"android"` or `"ios"`).
3. Inspect real element text, roles, states, and bounds with `oxium_inspect_ui`, and call `oxium_screenshot` for visual comparison.
4. Exercise edge cases with `oxium_network_stub` (empty/error/retry states), `oxium_network_conditions` (slow/offline), and `oxium_device_control` (dark mode, font scale, locale, orientation).
5. Use `record: false` on exploratory `oxium_act` calls so manual poking does not pollute `verified_steps`.

:::note[Comparing screenshots against Figma]
`oxium_compare_screenshot` performs a **byte-level** diff against a local baseline PNG on disk — use it for regression checks across app runs, not directly against Figma exports (font rasterization and anti-aliasing differ across platforms).
:::

## Side-by-Side Android & iOS Sessions

Each `oxium mcp` process holds one active device session. To debug Android and iOS side by side in the same chat, register two entries:

```json
{
  "mcpServers": {
    "oxium-android": {
      "command": "oxium",
      "args": ["--config", "oxium.toml", "mcp", "--workspace-root", "."]
    },
    "oxium-ios": {
      "command": "oxium",
      "args": ["--config", "oxium.toml", "mcp", "--workspace-root", "."]
    }
  }
}
```

Use `oxium_session_status` to check which device, platform, network mode, and profile each server is attached to, and `oxium_disconnect` to cleanly tear down a session without reconnecting.

## Security Hardening Flags

When combining Oxium with third-party MCP servers that read untrusted content (Figma comments, GitHub issues, Sentry stack traces), enable these guardrails:

### 1. Host Path Sandboxing (`--workspace-root <DIR>`)

Restricts all host file reads and writes across:
- `oxium_session_connect` (`config_path`)
- `oxium_generate_spec` (`write_spec_path`, `write_mocks_dir`)
- `oxium_app_lifecycle` (`app_path` for `install`)
- `oxium_device_control` (`local_path` for `push_file`, `pull_file`, `add_media`)
- `oxium_compare_screenshot` (`baseline_path`)

Paths are canonicalized (resolving existing ancestors for output files). NUL bytes and `..` / symlink escapes outside the workspace root are rejected.

### 2. Read-Only Inspection Mode (`--read-only`)

Exposes only the **9** non-mutating session, discovery, inspection, and assertion tools:

`oxium_session_connect`, `oxium_session_status`, `oxium_disconnect`, `oxium_list_devices`, `oxium_inspect_ui`, `oxium_query_element`, `oxium_screenshot`, `oxium_network_inspect`, and `oxium_network_expect`.

All mutating tools (`oxium_act`, `oxium_act_batch`, `oxium_app_lifecycle`, `oxium_device_control`, `oxium_network_stub`, `oxium_network_conditions`, `oxium_ws_control`, `oxium_grpc_control`, `oxium_record_control`, `oxium_compare_screenshot`, `oxium_generate_spec`, `oxium_reset_scope`) are hidden from `tools/list` and rejected if invoked.

### 3. Automatic Secret Redaction

Both `oxium_network_inspect` and the `oxium://network/exchanges` resource:
- Redact request headers listed in `[network].redact_headers`.
- Recursively redact sensitive JSON keys (normalized across camelCase, `snake_case`, and `kebab-case`, including `accessToken`/`access_token`, `refresh_token`, `id_token`, `token`, `password`, `passwd`, `passcode`, `secret`, `client_secret`, `api_key`, `x-api-key`, `authorization`, `auth`, `bearer`, `cookie`, `set-cookie`, `private_key`, `session_id`, `jwt`, `otp`, `pin`, `cvv`) inside HTTP request/response bodies, `application/x-www-form-urlencoded` bodies, URL query parameters, WebSocket `payload_text` frames, and `agent_logcat_tail` output **before** truncation.

### 4. Frame, Path & Device Command Bounds

- Newline-delimited JSON-RPC frames and `Content-Length` frames are both capped at **16 MiB**; secondary `Content-Length` header lines are capped at **16 KiB**.
- Invalid or oversized `Content-Length` headers return a JSON-RPC error and cleanly close the framing loop to prevent stream desync.
- `oxium_network_inspect` clamps `limit` to `<= 500` (negative/non-integer values fall back to `50`) and `max_body_bytes` to `<= 1 MiB` (`0` selects the `1 MiB` cap rather than unlimited).
- `oxium_act_batch` is capped at **100** steps per call; `oxium_network_stub` `sequence` is capped at **64** entries; `multi_touch_gesture` is capped at **10** strokes and **500** points/stroke.
- `verified_steps` is ring-buffered at **500** entries so long manual debugging sessions cannot grow memory unboundedly.
- **Android shell safety (`oxium-adb`)**: `add_media`, `start_screen_recording`, and `stop_and_pull_screen_recording` POSIX single-quote escape paths and reject `..` / NUL bytes.
- **iOS container safety (`oxium-ios`)**: `push_file` and `pull_file` reject `..`, absolute roots, NUL bytes, and symlink escapes outside the Simulator app data container.

## Pairing with Android CLI

Oxium MCP complements the official [Android CLI](https://developer.android.com/tools/agents/android-cli) rather than replacing it:

- Use **Android CLI** (`android`) for SDK setup, `android build`, Jetpack Compose Previews, R8/APK analysis, and provisioning remote physical devices (`android device remote`).
- Use **Oxium MCP** (`oxium mcp`) for binary `FlatUiNode` UI inspection (`oxium_inspect_ui`), atomic `XXH3`-gated interactions (`oxium_act` / `oxium_act_batch`), MITM HTTP/HTTPS/gRPC/WebSocket inspection and stubbing, and compiling verified explorations into deterministic specs (`oxium_generate_spec`).

Because `android device remote` registers streamed devices directly with your local `adbd` server (e.g., `localhost:<port>`), Oxium can target them via `device` (in `oxium_session_connect`) / `--oxium-device` with zero extra proxy setup.

## Agent Harness Hygiene

- **Fetch Markdown docs instead of HTML:** When an agent looks up Android or Compose API references, instruct it to fetch `developer.android.com` pages with a `.md` suffix or `Accept: text/markdown` header (and use Oxium's `/llms.txt` index for framework docs) to reduce token usage.
- **Protect verified test files with hooks:** When asking an agent to fix an app bug against an existing Oxium spec, use a harness hook (pre-edit/pre-commit check) to block edits or deletions under `tests/` so a passing run means the app code was fixed rather than the assertion weakened.

## Related

- [Token Efficiency & Batching](../token-efficiency/) — Reduce schema overhead and turn count in multi-MCP sessions.
- [Tools & Resources Reference](../tools-and-resources/) — Full parameter tables for all 21 tools.

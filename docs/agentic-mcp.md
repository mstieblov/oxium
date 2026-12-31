---
title: MCP Overview & Setup
description: Connect Claude Code, Cursor, Antigravity, or any MCP client to oxium mcp to inspect live mobile screens, mock APIs, and write verified tests.
---

Oxium includes a Model Context Protocol (MCP) server built right into the `oxium` CLI. It speaks JSON-RPC 2.0 over `stdio`, so there is nothing extra to install or run on a side port.

Most mobile MCP wrappers dump raw XML hierarchies that eat 15,000–40,000 tokens per screen and cannot see network traffic. `oxium mcp` reads Oxium's binary `FlatUiNode` arena in under 5ms (roughly 20x fewer tokens) and shares the same NetMock proxy as your test runs. That means an AI agent can inspect real selectors, stub a `503` retry or WebSocket event, tap through the flow, and export a working `pytest` or `Vitest` spec.

## Quick Setup

Add `oxium` to your MCP client configuration (see [`mcp.example.json`](https://github.com/mstieblov/oxium/blob/main/mcp.example.json)):

```json
{
  "mcpServers": {
    "oxium": {
      "command": "oxium",
      "args": ["--config", "oxium.toml", "mcp"],
      "env": {
        "RUST_LOG": "warn"
      }
    }
  }
}
```

### Client Config Locations

| Client | Where to put the config |
| :--- | :--- |
| **Claude Code** | `.mcp.json` in your repo root, or `claude mcp add oxium -- oxium --config oxium.toml mcp` |
| **Cursor** | `.cursor/mcp.json` in your repo root (or Cursor Settings → MCP) |
| **Antigravity** | Add the `oxium` entry to your MCP settings JSON |
| **VS Code (Copilot / MCP)** | `.vscode/mcp.json` under `servers` |

:::note[Clean stdio framing]
All Oxium diagnostic logs go to `stderr`. `stdout` carries only JSON-RPC 2.0 frames, so setting `RUST_LOG=warn` (or `info` when debugging) will not corrupt the MCP connection.
:::

## How Sessions Work

- **Explicit connect:** Call `oxium_session_connect` with `target` set to `"android"`, `"ios"`, or `"virtual"`, and choose `network_mode` (`"hybrid"`, `"hermetic"`, or `"passthrough"`).
- **Lean & hardened CLI flags:** Pass `oxium mcp --profile core` to expose only the 13 core UI/network authoring tools (default `--profile all` exposes all 21 tools). When pairing Oxium with third-party MCP servers (e.g., Figma, GitHub, Sentry), pass `--workspace-root .` to sandbox host file paths and optionally `--read-only` to expose only the 9 non-mutating inspection/session/expectation tools.
- **Auto-connect fallback:** If an agent calls `oxium_inspect_ui` (or reads a resource like `oxium://ui/current`) before connecting, `oxium mcp` automatically starts a `"virtual"` loopback session using `oxium.toml` (if present) or defaults. If a previous explicit `oxium_session_connect` failed, it returns that error instead of silently falling back.
- **Drafting scope:** Every successful `oxium_act` call records a verified step in memory. Call `oxium_reset_scope` when you finish one test and want to start drafting the next.

## A First 60-Second Session

Once connected, ask your agent to run through a flow like this:

1. `oxium_session_connect({ "target": "virtual", "network_mode": "hermetic" })`
2. `oxium_inspect_ui()` — returns visible elements with pre-computed `recommended_selector` strings and an `XXH3` hash.
3. `oxium_act({ "by": "test_id", "value": "email_input", "action": "type_text", "text": "qa@oxium.dev" })`
4. `oxium_act({ "by": "role", "value": "button", "role_text": "Sign In", "action": "tap" })`
5. `oxium_network_inspect()` — shows the intercepted HTTP/HTTPS requests and matched stubs.
6. `oxium_generate_spec({ "test_name": "test_login_flow", "language": "python", "write_spec_path": "tests/test_login.py", "write_mocks_dir": "tests/mocks" })`

## What's Next

- [Tools & Resources Reference](../mcp/tools-and-resources/) — Every parameter for all 21 tools and 3 resources.
- [Workflows & Recipes](../mcp/workflows/) — Copy-paste patterns for retry flows, WebSockets, Wear OS/TV, and self-healing tests.
- [Token Efficiency & Batching](../mcp/token-efficiency/) — Batch actions, incremental UI diffs, bounded network inspection, and `--profile core`.
- [Multi-MCP & Hardening](../mcp/security-and-multi-mcp/) — Pairing Oxium with Figma, Sentry, or GitHub MCP using `--workspace-root` and `--read-only`.

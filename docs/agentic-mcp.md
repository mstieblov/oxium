---
title: Agentic Spec Authoring (MCP)
description: Connect Antigravity, Claude Code, or Cursor to oxium mcp for zero-hallucination mobile test authoring and self-healing.
---

# Agentic Spec Authoring (`oxium mcp`)

Oxium ships a native Rust **Model Context Protocol (MCP)** server (`oxium mcp`) built directly into the single CLI binary over JSON-RPC 2.0 `stdio`.

Unlike XML-based mobile MCP wrappers that consume 15,000–40,000 tokens per screen dump and cannot see network calls, `oxium mcp` reads the binary `FlatUiNode` arena in `<5ms` (~20x smaller token footprint) and exposes live MITM WireMock inspection and stubbing.

## Connecting Your AI Agent

Add `oxium` to your agent's MCP configuration (see [`mcp.example.json`](../mcp.example.json)):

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

*(All diagnostic logs are routed strictly to `stderr` so `stdout` carries pure JSON-RPC 2.0 frames.)*

---

## Available MCP Tools

| Tool | Description |
| :--- | :--- |
| `oxium_session_connect` | Connects to `"android"`, `"ios"`, or `"virtual"` target and initializes the isolated MITM WireMock proxy (`"hybrid"`, `"hermetic"`, or `"passthrough"`). |
| `oxium_inspect_ui` | Captures the `FlatUiNode` arena and returns visible semantic elements with their pre-computed `recommended_selector` (`app.id("...")`, `app.role("button", text="...")`) and `XXH3` quiescence hash. |
| `oxium_screenshot` | Returns a live device PNG screenshot as native MCP multimodal `image/png` content. |
| `oxium_act` | Executes a 3-frame quiescence-gated action (`tap`, `double_tap`, `type_text`, `clear_text`, `long_press`, `swipe`, `scroll_until_visible`, `press_back`, `expect_*`) and records it onto the verified spec draft. |
| `oxium_app_lifecycle` | Controls target app lifecycle (`launch`, `terminate`, `clear_state`, `install`, `open_deep_link` including Expo `exp://.../--/...` schemes, and `press_back`). |
| `oxium_network_inspect` | Lists intercepted HTTP/HTTPS requests and responses (auth headers redacted, status, latency, matched WireMock stub, bodies). |
| `oxium_network_stub` | Registers a dynamic WireMock stub or stateful retry sequence (`[503, 200]`) live during agent exploration. |
| `oxium_ws_control` | Registers a mocked `ws://` / `wss://` channel, pushes real-time server JSON/text frames to the mobile app, or closes the socket. |
| `oxium_generate_spec` | Synthesizes all verified UI actions and MITM traffic into ready-to-run Python (`pytest`) or TypeScript (`Vitest`) specs and sanitized WireMock `mappings/*.json` stubs. |
| `oxium_reset_scope` | Clears dynamic stubs and drafted steps to begin authoring the next test case cleanly. |

## Available MCP Resources

- `oxium://config` — Active `oxium.toml` configuration as JSON.
- `oxium://ui/current` — Live compact semantic UI snapshot.
- `oxium://network/exchanges` — Captured MITM HTTP/HTTPS traffic log.

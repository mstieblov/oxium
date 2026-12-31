# Oxium Agent Plugin

Packages the **`oxium mcp`** server and the **`oxium-spec-writer`** + **`oxium-netmock`** skills (`SKILL.md`) so AI coding agents can explore live Android, iOS, and React Native apps, stub HTTPS/gRPC/WebSocket traffic, and synthesize verified hermetic specs in one step.

## Prerequisites

Install the `oxium` CLI binary (`>= 1.2.0`) so `oxium` is on your `PATH`:

- **Cargo:** `cargo install oxium-cli`
- **npm:** `npm install -D oxium`
- **pip / uv:** `pip install oxium`
- **Docker:** `ghcr.io/mstieblov/oxium:latest`

## Install

### Antigravity / Gemini CLI

Copy or link `plugins/oxium/skills/oxium-spec-writer` and `plugins/oxium/skills/oxium-netmock` into `.agents/skills/` and add `plugins/oxium/.mcp.json` to your MCP server config.

### Claude Code

```bash
/plugin marketplace add mstieblov/oxium
/plugin install oxium@oxium
```

Or load locally during development:

```bash
claude --plugin-dir ./plugins/oxium
```

### Codex / Cursor / VS Code

Register the stdio server from `.mcp.json` (`oxium --config oxium.toml mcp`) and load `skills/oxium-spec-writer/SKILL.md` and `skills/oxium-netmock/SKILL.md`.

## Pairing with Android CLI

Oxium complements the official Android CLI (`android`):

- Use **Android CLI** for SDK setup, `android build`, Compose Previews, R8/APK analysis, and remote physical devices (`android device remote`).
- Use **Oxium MCP** for sub-5ms binary UI inspection (`oxium_inspect_ui`), atomic `XXH3`-gated actions (`oxium_act` / `oxium_act_batch`), MITM traffic inspection/stubbing, and deterministic spec generation (`oxium_generate_spec`).

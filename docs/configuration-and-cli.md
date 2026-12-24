---
title: Configuration, CLI & Building from Source
description: Complete oxium.toml reference, oxium CLI commands, and instructions for building Oxium crates and native extensions from source.
---

# Configuration, CLI & Building from Source

## Complete `oxium.toml` Configuration Reference

Place `oxium.toml` at the root of your repository:

```toml
[project]
name = "enterprise-mobile-suite"
default_timeout_ms = 5000      # Default deadline for atomic UI actions
quiescence_frames = 3          # Consecutive identical XXH3 layout frames required before tap

[app.android]
package = "com.example.shop"
apk = "artifacts/app-qa.apk"
clear_state_each_test = true
disable_animations = true      # Sets window/transition/animator scales to 0.0 via ADB
permissions = [                # Auto-granted on launch and re-applied after clear_state
  "android.permission.CAMERA",
  "android.permission.POST_NOTIFICATIONS",
]

[app.ios]
bundle_id = "com.example.shop"
app_path = "artifacts/Shop.app"
simulator_device = "iPhone 16"
simulator_os = "18.2"
permissions = ["camera", "photos", "location"] # Granted via `simctl privacy grant`

[network]
# "passthrough" = observe only | "hybrid" = NetMock stubs + live fallback | "hermetic" = block unmocked (599)
mode = "hybrid"
wiremock_dirs = ["tests/mocks"]
passthrough_hosts = ["127.0.0.1", "localhost"] # Allows React Native Metro bundler
idle_ignore_urls = []                          # Glob/substring patterns excluded from network-idle wait (e.g. ["/v1/poll", "*/events/*"])
idle_pre_action_ms = 1500                      # Max ms to wait for in-flight HTTP calls before an action (0 disables)
idle_post_action_ms = 500                      # Max ms to wait for in-flight HTTP calls after an action (0 disables)
redact_headers = ["Authorization", "Cookie", "Set-Cookie", "X-Api-Key"]

[reporting]
output_dir = "reports"
formats = ["console", "html", "junit", "json", "github"]
# Policies per channel: "on-failure" | "each-step" | "always" | "never"
screenshots = "on-failure"
video = "on-failure"
trace = "on-failure"
hierarchy = "on-failure"
network_har = "on-failure"
ring_buffer_secs = 20
max_ring_frames = 120

[ci]
parallel_workers = "auto"
```

---

## CLI Command Reference (`oxium`)

| Command | Purpose |
| :--- | :--- |
| `oxium doctor` | Validates `oxium.toml`, tests ECDSA P-256 NetMock CA generation, lists online ADB devices, and checks `simctl` simulators. |
| `oxium run [--runner auto\|pytest\|vitest] [ARGS...]` | Runs Python (`pytest`) or TypeScript (`Vitest`) specs with Oxium configuration and flushes configured reports. |
| `oxium mock-verify --dir tests/mocks` | Parses and validates all NetMock `mappings/*.json` files and URL regexes prior to CI execution. |
| `oxium ca-export --out oxium-ca.pem` | Exports the deterministic ECDSA P-256 Root CA certificate for physical device trust profiles. |
| `oxium android-netsec --out network_security_config.xml` | Generates an Android `network_security_config.xml` trusting user/debug CAs for NetMock TLS inspection. |
| `oxium record [--lang py\|ts] [--out ...]` | Starts an interactive causal UI + NetMock recorder that emits replayable `pytest` or `Vitest` specs and JSON stubs. |
| `oxium report --input reports/summary.json` | Re-renders the offline HTML Trace & Frame-Scrubber Viewer (`reports/index.html`). |
| `oxium mcp` | Starts the JSON-RPC 2.0 `stdio` MCP server for AI coding agents. See [MCP Overview & Setup](../agentic-mcp/). |

---

## Building from Source

```bash
git clone git@github.com:mstieblov/oxium.git
cd oxium

# 1. Build and run all Rust unit & integration tests
cargo test -p oxium-protocol -p oxium-netmock -p oxium-adb -p oxium-ios \
           -p oxium-recorder -p oxium-reporter -p oxium-mcp -p oxium-core

# 2. Python (PyO3) editable extension
uv venv .venv
uv pip install --python .venv/bin/python pytest
VIRTUAL_ENV="$PWD/.venv" maturin develop --uv

# 3. Node.js (napi-rs) native addon
cd packages/oxium && npm install && npm run build
```

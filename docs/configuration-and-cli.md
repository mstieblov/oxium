---
title: Configuration, CLI & Building from Source
description: Complete oxium.toml reference, oxium CLI commands, and instructions for building Oxium crates and native extensions from source.
---

# Configuration, CLI & Building from Source

## Complete `oxium.toml` Configuration Reference

Place `oxium.toml` at the root of your repository. Unknown top-level sections (for example `[android]` instead of `[app.android]`) or unrecognized keys under `[app]` emit a startup warning on `stderr` rather than being silently ignored.

```toml
[project]
name = "enterprise-mobile-suite"
default_timeout_ms = 5000      # Default deadline for atomic UI actions
quiescence_frames = 3          # Consecutive identical XXH3 layout frames required before tap
quiescence_mode = "hybrid"     # "structural" | "hybrid" (default) | "visual"
visual_settle_cap_ms = 500     # Max ms to wait for Tier 2 ROI luma settle before degrading gracefully

[app.android]
package = "com.example.shop"
apk = "artifacts/app-qa.apk"
agent_dex_path = ""            # Optional custom path to oxium-agent.dex (empty uses bundled asset)
clear_state_each_test = true
disable_animations = true      # Sets window/transition/animator scales to 0.0 via ADB
permissions = [                # Auto-granted on launch and re-applied after clear_state
  "android.permission.CAMERA",
  "android.permission.POST_NOTIFICATIONS",
]
launch_args = []               # Optional `am start -S -W` intent extras/flags (e.g. ["--ez", "fake_ads", "true"])

[app.ios]
bundle_id = "com.example.shop"
app_path = "artifacts/Shop.app"
xctestrun_path = ""            # Optional custom path to the iOS .xctestrun bundle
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
redact_headers = ["Authorization", "Cookie", "X-Api-Key"]
# Optional baseline simulation preset: "normal" | "offline" | "edge" | "slow_3g" | "fast_3g" | "lossy"
# conditions_preset = "slow_3g"

# Optional explicit overrides applied on top of conditions_preset:
# [network.conditions]
# offline = false
# latency_ms = 250
# download_kbps = 500
# upload_kbps = 250
# packet_loss_percent = 2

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
artifacts_on_failure = []      # Optional list of artifact names to retain on failure
ring_buffer_video_secs = 0     # Optional ring buffer video duration in seconds (0 = unset)
```

### Quiescence Modes (`[project].quiescence_mode`)

| Mode | Behavior | When to Use |
| :--- | :--- | :--- |
| `structural` | **Tier 1 only:** Waits for `quiescence_frames` consecutive snapshots with an identical `XXH3` structural hash, stable target bounds, no occlusion, and a bounded `BUSY_LOADING` soft-wait. Skips pixel sampling completely. | Fastest mode. Recommended when looping animations (e.g. Rive, Lottie, SwiftUI) overlap interactive controls and you want to avoid the `visual_settle_cap_ms` delay. |
| `hybrid` *(default)* | **Tier 1 + bounded Tier 2:** Runs Tier 1, then checks an in-memory `16×16` quantized luma grid over the target ROI (or viewport for no-element actions) for visual actions and web content assertions. If pixels keep changing past `visual_settle_cap_ms` (default `500ms`), the action still proceeds with `visual_settled = false`. | Best general-purpose default for native, Compose/SwiftUI, React Native, and WebView apps. |
| `visual` | **Strict visual settle:** Runs Tier 1 plus the Tier 2 `16×16` ROI/viewport luma check on **all** actions and assertions (still bounded by `visual_settle_cap_ms` so infinite animations never deadlock). | High-sensitivity visual transition checks where you also want luma settling on pure visibility assertions. |

### Network Modes (`[network].mode`)

| Mode | Behavior | When to Use |
| :--- | :--- | :--- |
| `passthrough` | Proxies all traffic live without blocking or requiring stubs; records requests/responses for traces and HAR artifacts. | Smoke tests against live staging environments or exploratory recording. |
| `hybrid` *(default)* | Serves matching NetMock/WireMock stubs from `wiremock_dirs` and forwards unmatched requests upstream to the real backend. | Local development and incremental migration from live backends to mocked tests. |
| `hermetic` | Serves matching NetMock/WireMock stubs and immediately rejects any unmatched request with HTTP `599` (including a suggested JSON stub snippet). | Deterministic CI suites with zero external network flakiness or data leaks. |

### Network Condition Simulation Presets (`[network].conditions_preset`)

Set a baseline profile for the whole suite in `oxium.toml` (per-test `set_network_conditions` calls override it for that test and automatically revert to the baseline on teardown). You can combine a preset with explicit `[network.conditions]` overrides (`offline`, `latency_ms`, `download_kbps`, `upload_kbps`, `packet_loss_percent`).

| Preset | Latency | Download / Upload | Packet Loss | Offline |
| :--- | :--- | :--- | :--- | :--- |
| `normal` | `0 ms` | Uncapped | `0%` | `false` |
| `offline` | — | — | — | `true` |
| `edge` | `400 ms` | `240 / 120 kbps` | `0%` | `false` |
| `slow_3g` | `250 ms` | `500 / 250 kbps` | `2%` | `false` |
| `fast_3g` | `120 ms` | `1,600 / 750 kbps` | `0%` | `false` |
| `lossy` | `150 ms` | Uncapped | `15%` | `false` |

---

## CLI Command Reference (`oxium`)

Running `oxium` with no arguments or `oxium help` prints the full command list and usage examples. Use `oxium help <COMMAND>` for detailed flags on any subcommand.

| Command | Purpose |
| :--- | :--- |
| `oxium help [COMMAND]` | Displays all CLI commands with usage examples, or detailed help for a specific subcommand. |
| `oxium doctor` | Validates `oxium.toml`, tests ECDSA P-256 NetMock CA generation, lists online ADB devices, and checks `simctl` simulators. |
| `oxium run [--runner auto\|pytest\|vitest\|gradle] [-- <ARGS...>]` | Runs Python (`pytest`), TypeScript (`Vitest`), or JVM (`Gradle`) specs with Oxium configuration and flushes configured reports. |
| `oxium mock-verify [--dir tests/mocks]` | Parses and validates all NetMock `mappings/*.json` files and URL regexes prior to CI execution. |
| `oxium ca-export [--out-dir .oxium-cache/ca]` | Exports the ECDSA P-256 MITM Root CA (`oxium-root-ca.pem` & `oxium-root-ca-key.pem`) for physical device trust profiles. |
| `oxium android-netsec [--res-dir android/app/src/debug/res]` | Generates Android `res/xml/network_security_config.xml` and `res/raw/oxium_root_ca.pem` trusting debug/user CAs for NetMock TLS inspection. |
| `oxium record [--out ...] [--mocks-out ...] [--lang auto\|py\|ts] [--target android\|ios\|virtual] [--device ...] [--duration-secs ...] [--demo]` | Starts an interactive causal UI + NetMock recorder that emits replayable `pytest` or `Vitest` specs and JSON stubs. |
| `oxium report [--dir reports]` | Prints the summary of generated suite reports (`summary.json`, `index.html`, `junit.xml`). |
| `oxium mcp [--profile all\|core] [--workspace-root ...] [--read-only]` | Starts the JSON-RPC 2.0 `stdio` MCP server for AI coding agents. See [MCP Overview & Setup](../agentic-mcp/). |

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

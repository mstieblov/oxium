---
title: Getting Started, Configuration & CLI
description: Install Oxium, configure oxium.toml for local and CI execution, and run the oxium CLI commands.
---

# Getting Started, Configuration & CLI

## Prerequisites

- **Rust:** `1.100+`
- **Python:** `3.10+` (`3.14` recommended; `uv` and `maturin` for local source builds)
- **Node.js (Optional for TypeScript / `Vitest` specs):** `22+` (Active LTS recommended)
- **Android (Optional for VirtualLoopback):** Android SDK `adb` (`adbd` on `127.0.0.1:5037`)
- **iOS (macOS hosts):** Xcode Command Line Tools (`xcrun simctl` / `devicectl`)

## Installing from Package Registries

```bash
# Rust CLI (`oxium` binary) & Rust umbrella SDK (`crates.io`)
cargo install oxium-cli
cargo add oxium-sdk

# TypeScript / Vitest SDK (`npmjs.com`)
npm install -D oxium vitest
```

## Building from Source

```bash
git clone git@github.com:mstieblov/oxium.git
cd oxium

# 1. Build and run all Rust unit & integration tests
cargo test -p oxium-protocol -p oxium-netmock -p oxium-adb -p oxium-ios \
           -p oxium-recorder -p oxium-reporter -p oxium-mcp -p oxium-core

# 2. Set up Python environment & install editable PyO3 abi3 extension
uv venv .venv
uv pip install --python .venv/bin/python pytest
VIRTUAL_ENV="$PWD/.venv" maturin develop --uv

# 3. Verify environment & run E2E suite
cargo run -p oxium-cli -- doctor
cargo run -p oxium-cli -- run -v
```

---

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

[app.ios]
bundle_id = "com.example.shop"
app_path = "artifacts/Shop.app"
simulator_device = "iPhone 16"
simulator_os = "18.2"

[network]
# "passthrough" = observe only | "hybrid" = WireMock stubs + live fallback | "hermetic" = block unmocked (599)
mode = "hybrid"
wiremock_dirs = ["tests/mocks"]
passthrough_hosts = ["127.0.0.1", "localhost"] # Allows React Native Metro bundler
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
| `oxium doctor` | Validates `oxium.toml`, tests ECDSA P-256 MITM CA generation, lists online ADB devices, and checks `simctl` simulators. |
| `oxium run [--runner auto\|pytest\|vitest] [ARGS...]` | Runs Python (`pytest`) or TypeScript (`Vitest`) specs with Oxium configuration and flushes configured reports. |
| `oxium mock-verify --dir tests/mocks` | Parses and validates all WireMock `mappings/*.json` files and URL regexes prior to CI execution. |
| `oxium ca-export --out-dir .oxium-cache/ca` | Exports `oxium-root-ca.pem` and private key for manual inspection or custom emulator images. |
| `oxium android-netsec --res-dir android/app/src/debug/res` | Generates `res/xml/network_security_config.xml` and `res/raw/oxium_root_ca.pem` so Android debug/staging builds trust Oxium's MITM Root CA automatically. |
| `oxium record --lang py\|ts --target android\|ios\|virtual` | Records live device touches (or `--demo` on `VirtualLoopback`) correlated with MITM HTTP(S) exchanges into a `pytest` or `Vitest` spec + WireMock JSON stubs. |
| `oxium report --dir reports` | Displays pass/fail summary and verifies generated `index.html`, `junit.xml`, and `summary.json` files. |
| `oxium mcp` | Starts Oxium's Model Context Protocol JSON-RPC 2.0 server over `stdio` for AI coding agents. |

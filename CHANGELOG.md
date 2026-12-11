# Changelog

All notable changes to **Oxium** will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.1.0] - 2026-12-11

### Added

- **Binary Wire Protocol & Contiguous UI Arena (`oxium-protocol`):**
  - 16-byte Little-Endian multiplexed `FrameHeader` (`0x4F58` `"OX"`) with LZ4 payload compression and 16 MiB payload bounds enforcement.
  - 48-byte `FlatUiNode` cache-line-dense UI snapshot (`OXUI`), interned `StringPool`, `XXH3` 64-bit structural quiescence hashing, modal-aware hit-testing, and pure-Rust wireframe PNG screenshot rendering (`Opcode::CaptureScreenshot`).
- **Embedded Rust MITM Proxy, WireMock & WebSocket Engine (`oxium-netmock`):**
  - Dynamic ECDSA P-256 Root CA and per-host cached TLS leaf certificate generation (`rcgen` + `rustls`).
  - HTTP & HTTPS `CONNECT` MITM proxy (`hyper` 1.x) with WireMock `mappings/*.json` + `__files/*` compatibility, stateful response sequences (`503 -> 200`), per-device port isolation, and Hermetic CI leak blocking (`599`).
  - Full `ws://` and `wss://` (`CONNECT` TLS MITM) WebSocket support: deterministic server-push mock channels (`net.ws(...).push_json(...)`), auto-reply rules, bidirectional upstream relaying, zero HTTP `in_flight` quiescence interference, and auto-retrying `expect(ws)` assertions.
- **Mobile Transports & Native Micro-Daemons (`oxium-adb`, `oxium-ios`, `agents/*`):**
  - Pure-Rust async ADB smart-socket client (`127.0.0.1:5037`) with SHA-256 content-addressed `app_process` (`UID 2000`) bootstrap, reverse proxy tunneling, and animation disabling.
  - Android Kotlin `app_process` micro-daemon (`Main.kt`) and iOS Swift `XCTest` micro-daemon (`OxiumDaemonServer.swift`) speaking the identical `OX` / `OXUI` binary protocol.
  - iOS `simctl` device manager and zero-prompt Simulator keychain Root CA provisioning.
- **Core Session Engine & Virtual Loopback Device (`oxium-core`):**
  - Declarative `oxium.toml` configuration loader, multiplexed async `AgentConnection`, 3-frame `XXH3` UI quiescence action state machine, network-idle synchronization, and built-in `VirtualLoopback` mobile target.
- **Causal UI + Network Recorder (`oxium-recorder`):**
  - Monotonic timeline correlator merging raw touch hit-tests with intercepted MITM HTTP(S) exchanges into replayable `pytest` specs and sanitized WireMock JSON mappings.
- **Zero-Overhead Flight Recorder & Multi-Reporter (`oxium-reporter`):**
  - Bounded in-RAM frame ring buffer (`0` disk writes when tests pass under `on-failure`) flushing PNG failure screenshots, ring-buffer frames, Google Perfetto traces (`trace.perfetto.json`), redacted HAR 1.2 archives, UI hierarchy dumps, JUnit XML (with CI attachments), GitHub Actions summaries, and a single-file offline HTML Trace & Frame-Scrubber Viewer (`reports/index.html`).
- **Agentic Spec Authoring MCP Server (`oxium-mcp` / `oxium mcp`):**
  - Built-in JSON-RPC 2.0 `stdio` MCP server exposing 8 agentic tools and 3 live resources for zero-hallucination AI test authoring and self-healing.
- **Zero-Logic Python & TypeScript SDKs + Rust `expect(...)` Engine (`oxium-py`, `oxium-node`, `oxium-cli`):**
  - Rust-backed auto-retrying UI (`to_be_visible`, `to_be_enabled`, `to_be_checked`, `to_have_text`, `to_contain_text`, `to_match_text`, `to_have_count`) and network (`to_have_been_called`, `to_have_called`, `to_have_no_unmocked_requests`) assertions.
  - `PyO3` (`abi3-py310`) GIL-detaching Python SDK + `pytest11` plugin (`app` & `net` fixtures).
  - `napi-rs` asynchronous Node.js native addon (`crates/oxium-node`) + strongly typed TypeScript (`Vitest`) SDK (`packages/oxium`).
  - `oxium` CLI (`doctor`, `run`, `record`, `mock-verify`, `ca-export`, `report`, `mcp`).

---
name: oxium-netmock
description: >-
  Deterministic mobile network mocking, MITM HTTPS interception, and traffic verification
  with Oxium NetMock (WireMock mappings, GraphQL, matchesJsonPath, gRPC/gRPC-Web, WebSocket,
  and network condition simulation). Activate when writing or debugging offline stubs,
  retry sequences, TLS trust, or network quiescence issues.
---

# Oxium NetMock & WireMock Authoring Skill

Oxium embeds an isolated per-device MITM proxy and WireMock-compatible stub store in Rust (`oxium-netmock`). Every parallel device worker binds its own listener and stub table so stubs never leak across tests or devices.

## 1. Choose the Right Network Mode

Set `[network].mode` in `oxium.toml` (or per-session in `oxium_session_connect`):
- **`hermetic`** (CI default): Unmatched requests fail deterministically instead of hitting live backends. Always verify final specs in `hermetic` mode.
- **`hybrid`** (exploration/authoring): Serves matching stubs locally and forwards unmatched requests upstream so you can stub only the edge cases you need.
- **`passthrough`**: Proxies traffic upstream while recording exchanges for inspection and spec synthesis.

## 2. TLS Trust Setup

- **Android:** Run `oxium android-netsec --res-dir android/app/src/debug/res` to generate `res/xml/network_security_config.xml` and `res/raw/oxium_root_ca.pem` for debug/staging builds (Oxium never re-signs APKs). On rooted API 34+ emulators, a system CA overlay also works.
- **iOS Simulator:** Oxium provisions its Root CA via `xcrun simctl keychain <udid> add-root-cert <ca_pem_path>` and injects `SIMCTL_CHILD_HTTP_PROXY` automatically before launch.

## 3. Stub Patterns & Verification

- **Validate before CI:** Always run `oxium mock-verify --dir tests/mocks` to verify `mappings/*.json` and `__files/` before executing a suite.
- **REST & retries:** Use standard WireMock request matchers (`method`, `urlPath`, `urlPathPattern`, `queryParameters`, `headers`, `bodyPatterns`). Use `responseSequence` for multi-step retry tests (e.g., `503 -> 200`).
- **GraphQL:** Use `graphql` on `WireMockRequestPattern` (supports `POST` JSON single/batched, `POST application/graphql`, `GET` query params, and `graphql-transport-ws` frames).
- **JSON path assertions:** Use `matchesJsonPath` on `ValueMatcher` (`$`, dot/bracket keys, array index/wildcard with bounded fan-out, existence, and `==`/`!=` literal comparisons).
- **gRPC & gRPC-Web:** Supports native HTTP/2 (`h2` & `h2c`), binary gRPC-Web, chunked `grpc-web-text`, canonical status codes (`0..=16`), `grpc-timeout`, and bounded protobuf string-field matching.
- **WebSockets:** Use `oxium_ws_control` (MCP) or `WsServerCommand` / `GrpcMockChannel` for interactive server-pushed frames.

## 4. Network Conditions & Quiescence

- **Suite baselines (`oxium.toml`):** Configure `[network].conditions_preset` (`normal`, `offline`, `edge`, `slow_3g`, `fast_3g`, `lossy`) or `[network.conditions]` (`offline`, `latency_ms`, `download_kbps`, `upload_kbps`, `packet_loss_percent`). Per-test overrides revert automatically on `reset_test_scope`.
- **Ignore noisy background traffic:** Add analytics/long-poll endpoints to `[network].idle_ignore_urls` (wildcard `*`, case-insensitive) or per-test `ignore_idle_url(pattern)` so they do not stall `wait_network_quiescence`.
- **Long-lived streams:** SSE (`text/event-stream`) and RFC 9110 `Upgrade` handshakes are excluded from the `in_flight` quiescence counter automatically.

## 5. Secret Hygiene

- Keep `[network].redact_headers` configured for auth headers. Both `oxium_network_inspect` and `oxium://network/exchanges` recursively redact sensitive JSON keys (`access_token`, `refresh_token`, `id_token`, `token`, `password`, `secret`, `api_key`, `authorization`, `cookie`, `private_key`, `session_id`, `jwt`, and `_*` suffixes) before truncation.
- Never commit unredacted captured bearer tokens or cookies into `tests/mocks/`.

---
title: Parallelism & Sharding
description: Scale Oxium across parallel device workers and CI matrix shards with isolated per-device NetMock proxy listeners and stub state.
---

# Parallelism & Sharding

Oxium is built for **hermetic multi-device parallelism**. Each `OxiumSession` binds its own ephemeral loopback proxy (`127.0.0.1:<port>`) and isolated NetMock stub store on the shared Tokio runtime.

## Per-Device Isolation Guarantee

- Dynamic stubs registered by Worker 1 on `emulator-5554` **never** affect Worker 2 on `emulator-5556`.
- Request counters, captured exchanges, and WebSocket channels are scoped strictly to each session and reset between tests via `reset_test_scope()` / `resetTestScope()`.

## Sharding Strategies

### 1. CI Matrix Sharding by Device / OS

Split Android API levels and iOS versions across parallel CI jobs:

```yaml
strategy:
  fail-fast: false
  matrix:
    api-level: [30, 33, 34, 35, 36]
```

### 2. Spec-Level Sharding with `pytest-xdist` or Vitest Workers

For `virtual` target suites or multi-emulator runners, distribute test files across workers:

- **Python (`pytest-xdist`):** `pytest -n auto` (each worker process connects its own `OxiumSession` and isolated NetMock proxy).
- **TypeScript (`Vitest`):** Vitest runs test files in isolated worker threads/processes by default; each file's `connect()` binds an independent proxy listener.
- **Separate report directories per shard:** Pass `--oxium-report-dir reports/shard-1` (or `OXIUM_REPORT_DIR`) when running multiple shards on the same machine so `summary.json` and `junit.xml` do not overwrite each other.

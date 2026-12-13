---
title: NetMock Mapping Reference
description: Static JSON mapping schema (WireMock-compatible) supported by Oxium's embedded Rust NetMock engine—request matchers, response bodies, delays, priorities, and __files/.
---

# NetMock Mapping Reference

Oxium's `oxium-netmock` crate loads WireMock-compatible JSON mappings from `[network].wiremock_dirs` (e.g., `tests/mocks/mappings/*.json`).

## Directory Structure

```text
tests/mocks/
├── mappings/
│   ├── auth_login.json
│   └── orders_list.json
└── __files/
    └── catalog_payload.json
```

## Mapping JSON Schema

```json
{
  "priority": 5,
  "request": {
    "method": "POST",
    "urlPath": "/v1/auth/login",
    "headers": {
      "Content-Type": { "contains": "application/json" }
    }
  },
  "response": {
    "status": 200,
    "fixedDelayMilliseconds": 25,
    "headers": {
      "Content-Type": "application/json"
    },
    "jsonBody": {
      "token": "mock-jwt-token",
      "user": { "name": "Enterprise QA" }
    }
  }
}
```

## Supported Fields

### `request` Matchers
- `method`: HTTP method (`"GET"`, `"POST"`, `"PUT"`, `"DELETE"`, `"PATCH"`, `"ANY"`).
- `urlPath`: Exact path match (ignoring query string).
- `urlPathPattern`: Regex path match (e.g., `"/v1/orders/[0-9]+"`).
- `url`: Exact path + query string match.
- `host`: Optional hostname filter (useful when mocking multiple backend domains).
- `headers` / `queryParameters`: Key-value matchers (`equalTo`, `contains`, `matches`).

### `response` & `responseSequence`
- `status`: HTTP status code (default `200`).
- `jsonBody`: Inline JSON value (automatically sets `Content-Type: application/json` if omitted).
- `body`: Plain text response body.
- `bodyFileName`: Path relative to `__files/` for large payloads.
- `headers`: Map of response headers.
- `fixedDelayMilliseconds`: Simulated network latency in milliseconds.
- `responseSequence`: Array of response objects served in order on consecutive calls (used for retry sequences like `503 -> 200`).

### `priority`
Lower numeric values take precedence (`priority: 1` overrides `priority: 5`). Dynamic stubs registered via `net.stub(...)` and `net.sequence(...)` default to `priority: 1`, allowing per-test overrides of baseline `mappings/*.json` files.

## Preflight Validation

Run `oxium mock-verify --dir tests/mocks` locally and in CI to validate JSON syntax and regexes before booting devices.

---
title: NetMock Mapping Reference
description: Static JSON mapping schema supported by Oxium's embedded Rust NetMock engine—request matchers, response bodies, delays, priorities, and __files/.
---

# NetMock Mapping Reference

Oxium's `oxium-netmock` crate loads JSON mappings from `[network].wiremock_dirs` (e.g., `tests/mocks/mappings/*.json`). Both single-mapping files and multi-mapping files (`{ "mappings": [ ... ] }`) are supported.

## Directory Structure

```text
tests/mocks/
├── mappings/
│   ├── auth_login.json
│   └── orders_list.json
└── __files/
    └── catalog_payload.json
```

## Full Mapping JSON Example

```json
{
  "id": "auth-login-ok",
  "name": "Login success",
  "priority": 5,
  "request": {
    "method": "POST",
    "urlPath": "/v1/auth/login",
    "headers": {
      "Content-Type": { "contains": "application/json" }
    },
    "queryParameters": {
      "locale": { "equalTo": "en-US" }
    },
    "bodyPatterns": [
      { "equalToJson": { "email": "qa@oxium.dev" } }
    ]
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
- `host`: Optional hostname filter (useful when mocking multiple backend domains).
- `url`: Exact path + query string match (e.g., `"/v1/orders?status=open"`).
- `urlPath`: Exact path match (ignoring query string).
- `urlPattern`: Regex match against full path + query string.
- `urlPathPattern`: Regex match against path only (e.g., `"/v1/orders/[0-9]+"`).
- `headers`: Map of header name → `ValueMatcher` (`equalTo`, `contains`, `matches`, `equalToJson`, `matchesJsonPath`).
- `queryParameters`: Map of query parameter name → `ValueMatcher`.
- `bodyPatterns`: Array of `ValueMatcher` objects (`equalTo`, `contains`, `matches`, `equalToJson`, `matchesJsonPath`) evaluated against the request body.
- `graphql`: Spec-aware GraphQL request matcher (`operationType`, `operationName`, `rootField`, `variables`, `queryContains`). Supports `POST` JSON (single & batched arrays), `POST application/graphql`, and `GET` query params, while safely ignoring comments, commas, BOM, strings, block strings, and resolving field aliases (`alias: realField`).

### GraphQL & `matchesJsonPath` Example
```json
{
  "request": {
    "method": "POST",
    "urlPath": "/graphql",
    "graphql": {
      "operationType": "query",
      "operationName": "GetUser",
      "rootField": "user",
      "variables": { "id": "42" }
    }
  },
  "response": {
    "status": 200,
    "jsonBody": {
      "data": { "user": { "id": "42", "name": "Ada" } }
    }
  }
}
```

For REST or GraphQL payloads where you only need a single field check, use `matchesJsonPath` inside `bodyPatterns`:

```json
"bodyPatterns": [
  { "matchesJsonPath": "$.operationName == 'UpdateName'" },
  { "matchesJsonPath": "$.variables.items[*].sku == 'B2'" }
]
```

### `response` & `responseSequence`
- `status`: HTTP status code (default `200`).
- `jsonBody`: Inline JSON value (automatically sets `Content-Type: application/json` if omitted).
- `body`: Plain text response body.
- `bodyFileName`: Path relative to `__files/` for large payloads.
- `headers`: Map of response headers.
- `fixedDelayMilliseconds`: Simulated network latency in milliseconds.
- `responseSequence`: Array of response objects served in order on consecutive calls (used for retry sequences like `503 -> 200`). Once the sequence reaches its last item, subsequent calls repeat the final response.

### `priority`
Lower numeric values take precedence (`priority: 1` overrides `priority: 5`). Dynamic stubs registered via `net.stub(...)` and `net.sequence(...)` default to `priority: 1`, allowing per-test overrides of baseline `mappings/*.json` files.

## gRPC & gRPC-Web Matching (`request.grpc`)

Attach a `grpc` object inside `request` to match native gRPC over HTTP/2 (`application/grpc`, `application/grpc+proto`), binary gRPC-Web (`application/grpc-web`), or base64 gRPC-Web-Text (`application/grpc-web-text`):

| Field | Type | Description |
| :--- | :--- | :--- |
| `service` | `string` | Protobuf service name (e.g. `"payments.PaymentService"`). |
| `method` | `string` | RPC method name (e.g. `"CreatePayment"`). |
| `fullMethod` | `string` | Full path (`"payments.PaymentService/CreatePayment"` or with leading `/`). |
| `metadata` | `Record<string, ValueMatcher>` | Case-insensitive HTTP/2 metadata header matchers; matches if any repeated value satisfies the matcher. |
| `messageHex` | `string` | Exact hex match against the first decoded request message payload (case-insensitive). |
| `messageBase64` | `string` | Exact base64 match against the first decoded request message payload. |
| `messageContains` | `string` | Substring match against the lossy UTF-8 view of the first decoded request payload. |
| `grpcWeb` | `boolean` | Restrict match to gRPC-Web (`true`) or native HTTP/2 gRPC (`false`). |
| `protoStringFields` | `Record<number, ValueMatcher>` | Matches top-level protobuf length-delimited UTF-8 string fields by field number (up to 256 scanned fields). |

### gRPC Response Definition (`response.grpc`)

| Field | Type | Description |
| :--- | :--- | :--- |
| `status` | `number` | Canonical gRPC status code (`0` = `OK` .. `16` = `UNAUTHENTICATED`). Validated eagerly at stub registration time. |
| `message` | `string` | Optional `grpc-message` trailer (percent-encoded automatically on the wire). |
| `statusDetailsBase64` | `string` | Optional base64-encoded `grpc-status-details-bin` trailer. |
| `messageBase64` | `string` | Optional base64-encoded raw protobuf payload wrapped in a 5-byte gRPC frame (`[compressed][len BE]`). |
| `compressed` | `boolean` | Sets the compression flag byte on the framed response. |
| `alreadyFramed` | `boolean` | When `true`, sends the body as-is (native gRPC) or decodes/re-frames with trailers (gRPC-Web). |
| `trailers` | `Record<string, string>` | Additional trailing metadata headers sent alongside `grpc-status` (validated against RFC 9110). |

```json
{
  "request": {
    "method": "POST",
    "grpc": {
      "service": "payments.PaymentService",
      "method": "CreatePayment",
      "protoStringFields": { "1": { "equalTo": "order_123" } }
    }
  },
  "response": {
    "status": 200,
    "grpc": {
      "status": 0,
      "message": "OK",
      "messageBase64": "CgZvcmRfMQ==",
      "trailers": { "x-trace-id": "ox-1" }
    }
  }
}
```

## Preflight Validation

Run `oxium mock-verify --dir tests/mocks` locally and in CI to validate JSON syntax and regexes before booting devices.

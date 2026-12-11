use oxium_netmock::{CapturedExchange, CapturedWsFrame};
use serde_json::{Value, json};

use crate::flight::ActionStepTrace;

/// Exports UI Action Quiescence spans + MITM HTTP Proxy spans + WebSocket (`ws`/`wss`) frames
/// into Google's Trace Event Format (`trace.perfetto.json`).
pub fn build_perfetto_trace_json(
    test_name: &str,
    steps: &[ActionStepTrace],
    exchanges: &[CapturedExchange],
    ws_frames: &[CapturedWsFrame],
) -> Value {
    let mut events: Vec<Value> = vec![
        json!({
            "name": "process_name",
            "ph": "M",
            "pid": 1,
            "tid": 0,
            "args": { "name": format!("Oxium Test: {test_name}") }
        }),
        json!({
            "name": "thread_name",
            "ph": "M",
            "pid": 1,
            "tid": 1,
            "args": { "name": "1. UI Action & Quiescence State Machine" }
        }),
        json!({
            "name": "thread_name",
            "ph": "M",
            "pid": 1,
            "tid": 2,
            "args": { "name": "2. MITM Proxy & WireMock Engine" }
        }),
        json!({
            "name": "thread_name",
            "ph": "M",
            "pid": 1,
            "tid": 3,
            "args": { "name": "3. WebSocket (ws/wss) Frame Stream" }
        }),
    ];

    for step in steps {
        events.push(json!({
            "name": format!("{:?} {}", step.action, step.selector_expr),
            "cat": "ui.action",
            "ph": "X",
            "pid": 1,
            "tid": 1,
            "ts": step.started_mono_ms.saturating_mul(1_000),
            "dur": step.duration_ms.max(1).saturating_mul(1_000),
            "args": {
                "step_index": step.step_index,
                "selector": step.selector_expr,
                "ok": step.ok,
                "settled_frames": step.settled_frames,
                "error": step.error_diagnostic,
            }
        }));
    }

    for ex in exchanges {
        events.push(json!({
            "name": format!("{} {} -> {}", ex.method, ex.path_and_query, ex.response_status),
            "cat": "net.mitm",
            "ph": "X",
            "pid": 1,
            "tid": 2,
            "ts": ex.started_mono_ms.saturating_mul(1_000),
            "dur": ex.duration_ms.max(1).saturating_mul(1_000),
            "args": {
                "scheme": ex.scheme,
                "host": ex.host,
                "status": ex.response_status,
                "matched_stub_id": ex.matched_stub_id,
            }
        }));
    }

    for wf in ws_frames {
        events.push(json!({
            "name": format!("{:?} {}://{}{}", wf.direction, wf.scheme, wf.host, wf.path_and_query),
            "cat": "net.websocket",
            "ph": "X",
            "pid": 1,
            "tid": 3,
            "ts": wf.mono_ms.saturating_mul(1_000),
            "dur": 500,
            "args": {
                "channel_id": wf.channel_id,
                "direction": wf.direction,
                "payload": wf.payload_text,
                "is_binary": wf.is_binary,
            }
        }));
    }

    json!({
        "traceEvents": events,
        "displayTimeUnit": "ms"
    })
}

/// Exports intercepted MITM HTTP/HTTPS traffic into a standard HAR 1.2 archive
/// openable in Chrome DevTools Network panel, Proxyman, or Charles Proxy.
pub fn build_har_1_2_json(exchanges: &[CapturedExchange], redact_headers: &[String]) -> Value {
    let redact_lower: Vec<String> = redact_headers
        .iter()
        .map(|h| h.to_ascii_lowercase())
        .collect();

    let entries: Vec<Value> = exchanges
        .iter()
        .map(|ex| {
            let req_headers: Vec<Value> = ex
                .request_headers
                .iter()
                .map(|(k, v)| {
                    let val = if redact_lower.contains(&k.to_ascii_lowercase()) {
                        "[REDACTED]"
                    } else {
                        v.as_str()
                    };
                    json!({ "name": k, "value": val })
                })
                .collect();

            let resp_headers: Vec<Value> = ex
                .response_headers
                .iter()
                .map(|(k, v)| {
                    let val = if redact_lower.contains(&k.to_ascii_lowercase()) {
                        "[REDACTED]"
                    } else {
                        v.as_str()
                    };
                    json!({ "name": k, "value": val })
                })
                .collect();

            json!({
                "startedDateTime": "2026-01-01T00:00:00.000Z",
                "time": ex.duration_ms,
                "_oxiumStartedMonoMs": ex.started_mono_ms,
                "_oxiumMatchedStubId": ex.matched_stub_id,
                "request": {
                    "method": ex.method,
                    "url": format!("{}://{}{}", ex.scheme, ex.host, ex.path_and_query),
                    "httpVersion": "HTTP/1.1",
                    "headers": req_headers,
                    "queryString": [],
                    "headersSize": -1,
                    "bodySize": ex.request_body.len(),
                    "postData": {
                        "mimeType": "application/json",
                        "text": ex.request_body,
                    }
                },
                "response": {
                    "status": ex.response_status,
                    "statusText": if ex.response_status < 400 { "OK" } else { "Error" },
                    "httpVersion": "HTTP/1.1",
                    "headers": resp_headers,
                    "content": {
                        "size": ex.response_body.len(),
                        "mimeType": "application/json",
                        "text": ex.response_body,
                    },
                    "redirectURL": "",
                    "headersSize": -1,
                    "bodySize": ex.response_body.len(),
                },
                "cache": {},
                "timings": {
                    "send": 0,
                    "wait": ex.duration_ms,
                    "receive": 0
                }
            })
        })
        .collect();

    json!({
        "log": {
            "version": "1.2",
            "creator": {
                "name": "Oxium MITM Engine",
                "version": env!("CARGO_PKG_VERSION")
            },
            "entries": entries
        }
    })
}

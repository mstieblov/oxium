#![recursion_limit = "256"]

use std::path::{Path, PathBuf};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use oxium_adb::AdbClient;
use oxium_core::{OxiumConfig, OxiumSession, TargetDevice};
use oxium_ios::IosDeviceManager;
use oxium_netmock::{
    GraphQlMatcher, GrpcMatcher, GrpcResponseDef, GrpcServerCommand, NetworkConditions,
    NetworkMode, ValueMatcher, WireMockMapping, WireMockRequestPattern, WireMockResponseDef,
    WsServerCommand,
};
use oxium_protocol::{
    AccessibilityEventFilter, AtomicAction, ClipboardActionKind, DeviceOrientation,
    ExpectCondition, FocusKind, FrameStatsRequest, GlobalActionKind, ImeAction, NONE_IDX,
    NetworkExpectation, NodeActionKind, PointerGestureStroke, RecordedTouchEvent, RotationCommand,
    Selector, ServiceConfigRequest, UiArenaSnapshot, UiRole, WindowLayer,
    synthesize_resilient_selector,
};
use oxium_recorder::{CausalRecorder, SpecLanguage};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{
    AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader,
};

const MCP_PROTOCOL_VERSION: &str = "2024-11-05";
const MAX_RPC_FRAME_BYTES: usize = 16 * 1024 * 1024;
const MAX_HEADER_LINE_BYTES: usize = 16 * 1024;
const MAX_BATCH_STEPS: usize = 100;
const MAX_VERIFIED_STEPS: usize = 500;
const MAX_STUB_SEQUENCE_LEN: usize = 64;
const MAX_GESTURE_STROKES: usize = 10;
const MAX_GESTURE_POINTS_PER_STROKE: usize = 500;
const MAX_TIMEOUT_MS: u64 = 120_000;
const MAX_NETWORK_LIMIT: usize = 500;
const MAX_BODY_BYTES_CAP: usize = 1024 * 1024;
const SENSITIVE_BODY_KEYS: &[&str] = &[
    "accesstoken",
    "refreshtoken",
    "idtoken",
    "token",
    "password",
    "passwd",
    "passcode",
    "secret",
    "clientsecret",
    "apikey",
    "xapikey",
    "authorization",
    "auth",
    "bearer",
    "cookie",
    "setcookie",
    "privatekey",
    "sessionid",
    "jwt",
    "otp",
    "pin",
    "cvv",
];

#[derive(Debug, Deserialize)]
struct JsonRpcRequest {
    #[allow(dead_code)]
    jsonrpc: Option<String>,
    id: Option<Value>,
    method: String,
    #[serde(default)]
    params: Value,
}

#[derive(Debug, Serialize)]
struct JsonRpcResponse {
    jsonrpc: &'static str,
    id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<JsonRpcErrorObj>,
}

#[derive(Debug, Serialize)]
struct JsonRpcErrorObj {
    code: i32,
    message: String,
}

/// Tool exposure profile controlling which tools appear in `tools/list`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum McpProfile {
    /// Expose all 21 MCP tools (default, preserves full parity).
    #[default]
    All,
    /// Expose the 13 core UI/network authoring tools (omits device-control,
    /// network throttling, WebSocket/gRPC mock, device discovery, network expect,
    /// recording control, and visual baseline diff tools to shrink per-turn schema overhead).
    Core,
}

impl McpProfile {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Core => "core",
        }
    }

    pub fn allows_tool(self, name: &str) -> bool {
        match self {
            Self::All => true,
            Self::Core => !matches!(
                name,
                "oxium_device_control"
                    | "oxium_network_conditions"
                    | "oxium_ws_control"
                    | "oxium_compare_screenshot"
                    | "oxium_list_devices"
                    | "oxium_network_expect"
                    | "oxium_grpc_control"
                    | "oxium_record_control"
            ),
        }
    }
}

/// Stateful MCP server allowing AI coding agents (Antigravity, Claude Code, Cursor)
/// to drive live Android/iOS/Virtual apps, inspect token-compact binary UI arenas,
/// inspect/stub MITM HTTP(S) traffic, and synthesize verified hermetic `pytest` specs.
pub struct OxiumMcpServer {
    default_config_path: PathBuf,
    profile: McpProfile,
    read_only: bool,
    workspace_root: Option<PathBuf>,
    session: Option<OxiumSession>,
    last_failed_connect_error: Option<String>,
    verified_steps: Vec<RecordedTouchEvent>,
    last_ui_digest_elements: Option<(String, Vec<Value>)>,
}

impl OxiumMcpServer {
    pub fn new(default_config_path: impl Into<PathBuf>) -> Self {
        Self::with_profile(default_config_path, McpProfile::All)
    }

    pub fn with_profile(default_config_path: impl Into<PathBuf>, profile: McpProfile) -> Self {
        Self {
            default_config_path: default_config_path.into(),
            profile,
            read_only: false,
            workspace_root: None,
            session: None,
            last_failed_connect_error: None,
            verified_steps: Vec::new(),
            last_ui_digest_elements: None,
        }
    }

    pub fn with_read_only(mut self, read_only: bool) -> Self {
        self.read_only = read_only;
        self
    }

    pub fn with_workspace_root(mut self, root: impl Into<PathBuf>) -> Self {
        self.workspace_root = Some(root.into());
        self
    }

    fn tool_allowed(&self, name: &str) -> Result<(), String> {
        if !self.profile.allows_tool(name) {
            return Err(format!(
                "tool '{name}' is disabled in '{}' profile; restart oxium mcp with --profile all",
                self.profile.as_str()
            ));
        }
        if self.read_only && !is_read_only_safe_tool(name) {
            return Err(format!(
                "tool '{name}' is disabled in --read-only mode"
            ));
        }
        Ok(())
    }

    fn resolve_host_path(&self, raw: &str, allow_missing: bool) -> Result<PathBuf, String> {
        resolve_host_path_with_root(self.workspace_root.as_deref(), raw, allow_missing)
    }

    fn push_verified_step(&mut self, event: RecordedTouchEvent) {
        if self.verified_steps.len() >= MAX_VERIFIED_STEPS {
            self.verified_steps.remove(0);
        }
        self.verified_steps.push(event);
    }

    /// Runs the MCP JSON-RPC 2.0 newline-delimited `stdio` transport loop.
    pub async fn serve_stdio(&mut self) -> std::io::Result<()> {
        let stdin = BufReader::new(tokio::io::stdin());
        let stdout = tokio::io::stdout();
        self.serve_stream(stdin, stdout).await
    }

    pub async fn serve_stream<R, W>(&mut self, mut reader: R, mut writer: W) -> std::io::Result<()>
    where
        R: AsyncBufRead + Unpin,
        W: AsyncWrite + Unpin,
    {
        let mut line = String::new();
        loop {
            line.clear();
            let Some(raw_line) = read_bounded_line(&mut reader, MAX_RPC_FRAME_BYTES).await? else {
                break;
            };
            let Some(line_str) = raw_line else {
                let err_reply = JsonRpcResponse {
                    jsonrpc: "2.0",
                    id: Value::Null,
                    result: None,
                    error: Some(JsonRpcErrorObj {
                        code: -32600,
                        message: format!(
                            "Request exceeds maximum frame size ({MAX_RPC_FRAME_BYTES} bytes)"
                        ),
                    }),
                };
                let encoded = serde_json::to_vec(&err_reply)?;
                writer.write_all(&encoded).await?;
                writer.write_all(b"\n").await?;
                writer.flush().await?;
                continue;
            };
            line = line_str;
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }

            // Support both standard MCP newline-delimited JSON-RPC and LSP-style `Content-Length:` header framing
            let mut fatal_framing_error = false;
            let (use_content_length, payload_result): (bool, Result<String, String>) =
                if let Some((hdr_name, hdr_val)) = trimmed.split_once(':')
                    && hdr_name.trim().eq_ignore_ascii_case("content-length")
                {
                    match hdr_val.trim().parse::<usize>() {
                        Ok(content_len) if content_len <= MAX_RPC_FRAME_BYTES => {
                            let mut hdr_ok = true;
                            loop {
                                match read_bounded_line(&mut reader, MAX_HEADER_LINE_BYTES).await? {
                                    Some(Some(hdr_line)) => {
                                        if hdr_line.trim().is_empty() {
                                            break;
                                        }
                                    }
                                    Some(None) => {
                                        hdr_ok = false;
                                        fatal_framing_error = true;
                                        break;
                                    }
                                    None => break,
                                }
                            }
                            if hdr_ok {
                                let mut body = vec![0u8; content_len];
                                reader.read_exact(&mut body).await?;
                                (
                                    true,
                                    String::from_utf8(body)
                                        .map_err(|e| format!("Invalid UTF-8 payload: {e}")),
                                )
                            } else {
                                (
                                    true,
                                    Err(format!(
                                        "Header line exceeds maximum size ({MAX_HEADER_LINE_BYTES} bytes)"
                                    )),
                                )
                            }
                        }
                        _ => {
                            fatal_framing_error = true;
                            (
                                true,
                                Err(format!("Invalid Content-Length header: '{trimmed}'")),
                            )
                        }
                    }
                } else {
                    (false, Ok(trimmed.to_owned()))
                };

            let resp = match payload_result
                .and_then(|raw| serde_json::from_str::<JsonRpcRequest>(&raw).map_err(|e| e.to_string()))
            {
                Ok(req) => self.handle_rpc(req).await,
                Err(e) => Some(JsonRpcResponse {
                    jsonrpc: "2.0",
                    id: Value::Null,
                    result: None,
                    error: Some(JsonRpcErrorObj {
                        code: -32700,
                        message: format!("Invalid JSON-RPC payload: {e}"),
                    }),
                }),
            };

            if let Some(reply) = resp {
                let encoded = serde_json::to_vec(&reply)?;
                if use_content_length {
                    let header = format!("Content-Length: {}\r\n\r\n", encoded.len());
                    writer.write_all(header.as_bytes()).await?;
                    writer.write_all(&encoded).await?;
                } else {
                    writer.write_all(&encoded).await?;
                    writer.write_all(b"\n").await?;
                }
                writer.flush().await?;
            }
            if fatal_framing_error {
                break;
            }
        }
        Ok(())
    }

    async fn handle_rpc(&mut self, req: JsonRpcRequest) -> Option<JsonRpcResponse> {
        // JSON-RPC notifications (e.g. `notifications/initialized`) carry no `id` and expect no reply.
        let id = req.id?;

        let outcome: Result<Value, (i32, String)> = match req.method.as_str() {
            "initialize" => Ok(json!({
                "protocolVersion": MCP_PROTOCOL_VERSION,
                "capabilities": {
                    "tools": { "listChanged": false },
                    "resources": { "listChanged": false }
                },
                "serverInfo": {
                    "name": "oxium-mcp",
                    "version": env!("CARGO_PKG_VERSION")
                },
                "instructions": "Use `oxium_session_connect` (or call `oxium_inspect_ui` directly to auto-connect), inspect live compact UI selectors with `oxium_inspect_ui`, stub or inspect backend calls via `oxium_network_stub` / `oxium_network_inspect`, execute verified actions via `oxium_act`, and emit deterministic pytest + WireMock specs with `oxium_generate_spec`."
            })),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({ "tools": mcp_tool_schemas_for_options(self.profile, self.read_only) })),
            "tools/call" => {
                if !req.params.get("name").is_some_and(|v| v.as_str().is_some_and(|s| !s.is_empty())) {
                    Err((-32602, "tools/call requires non-empty string 'params.name'".to_owned()))
                } else {
                    Ok(self.dispatch_tool_call(&req.params).await)
                }
            }
            "resources/list" => Ok(json!({
                "resources": [
                    {
                        "uri": "oxium://config",
                        "name": "Oxium Project Configuration",
                        "mimeType": "application/json",
                        "description": "Active oxium.toml configuration"
                    },
                    {
                        "uri": "oxium://ui/current",
                        "name": "Live Semantic UI Arena Snapshot",
                        "mimeType": "application/json",
                        "description": "Compact visible elements & recommended cross-platform selectors"
                    },
                    {
                        "uri": "oxium://network/exchanges",
                        "name": "Intercepted MITM HTTP(S) Traffic",
                        "mimeType": "application/json",
                        "description": "Live HTTP/HTTPS exchanges captured by Oxium's MITM proxy"
                    }
                ]
            })),
            "resources/read" => self.dispatch_resource_read(&req.params).await,
            other => Err((-32601, format!("Method not found: {other}"))),
        };

        Some(match outcome {
            Ok(result) => JsonRpcResponse {
                jsonrpc: "2.0",
                id,
                result: Some(result),
                error: None,
            },
            Err((code, message)) => JsonRpcResponse {
                jsonrpc: "2.0",
                id,
                result: None,
                error: Some(JsonRpcErrorObj { code, message }),
            },
        })
    }

    async fn ensure_session(&mut self) -> Result<&OxiumSession, String> {
        if self.session.is_none() {
            if let Some(prev_err) = &self.last_failed_connect_error {
                return Err(format!(
                    "no active mobile session (previous oxium_session_connect failed: {prev_err})"
                ));
            }
            let cfg = if self.default_config_path.exists() {
                OxiumConfig::from_file(&self.default_config_path).map_err(|e| e.to_string())?
            } else {
                OxiumConfig::default()
            };
            let sess = OxiumSession::connect(cfg, TargetDevice::VirtualLoopback)
                .await
                .map_err(|e| e.to_string())?;
            self.session = Some(sess);
        }
        self.session
            .as_ref()
            .ok_or_else(|| "no active mobile session".to_owned())
    }

    async fn dispatch_resource_read(&mut self, params: &Value) -> Result<Value, (i32, String)> {
        let uri = params["uri"]
            .as_str()
            .ok_or_else(|| (-32602, "missing 'uri' parameter".to_owned()))?;

        match uri {
            "oxium://config" => {
                let sess = self.ensure_session().await.map_err(|e| (-32000, e))?;
                let txt = serde_json::to_string(sess.config()).unwrap_or_default();
                Ok(json!({
                    "contents": [{ "uri": uri, "mimeType": "application/json", "text": txt }]
                }))
            }
            "oxium://ui/current" => {
                let sess = self.ensure_session().await.map_err(|e| (-32000, e))?;
                let arena = sess.capture_arena().await.map_err(|e| (-32000, e.to_string()))?;
                let digest = build_compact_llm_ui_digest(&arena);
                Ok(json!({
                    "contents": [{
                        "uri": uri,
                        "mimeType": "application/json",
                        "text": serde_json::to_string(&digest).unwrap_or_default()
                    }]
                }))
            }
            "oxium://network/exchanges" => {
                let sess = self.ensure_session().await.map_err(|e| (-32000, e))?;
                let list = format_redacted_exchanges(
                    sess.store().captured_exchanges(),
                    &sess.config().network.redact_headers,
                    &NetworkInspectOptions::default(),
                );
                Ok(json!({
                    "contents": [{
                        "uri": uri,
                        "mimeType": "application/json",
                        "text": serde_json::to_string(&list).unwrap_or_default()
                    }]
                }))
            }
            _ => Err((-32602, format!("Unknown resource URI: {uri}"))),
        }
    }

    async fn dispatch_tool_call(&mut self, params: &Value) -> Value {
        let name = params["name"].as_str().unwrap_or("");
        let args = &params["arguments"];

        match self.execute_tool(name, args).await {
            Ok(content) => json!({
                "content": content,
                "isError": false
            }),
            Err(err_msg) => json!({
                "content": [{ "type": "text", "text": format!("Oxium MCP Tool Error: {err_msg}") }],
                "isError": true
            }),
        }
    }

    async fn execute_tool(&mut self, name: &str, args: &Value) -> Result<Vec<Value>, String> {
        self.tool_allowed(name)?;
        match name {
            "oxium_session_status" => {
                let mut status = json!({
                    "connected": self.session.is_some(),
                    "verified_step_count": self.verified_steps.len(),
                    "profile": self.profile.as_str(),
                    "read_only": self.read_only,
                });
                if let Some(ref root) = self.workspace_root {
                    status["workspace_root"] = json!(root.to_string_lossy());
                }
                if let Some(ref sess) = self.session {
                    status["device_id"] = json!(sess.handshake().device_id);
                    status["platform"] = json!(sess.handshake().platform);
                    status["os_version"] = json!(sess.handshake().os_version);
                    status["screen"] = json!([
                        sess.handshake().screen_width,
                        sess.handshake().screen_height
                    ]);
                    status["mitm_proxy_url"] = json!(sess.proxy().proxy_url());
                    status["network_mode"] = json!(sess.store().mode());
                } else if let Some(ref err) = self.last_failed_connect_error {
                    status["last_error"] = json!(err);
                }
                Ok(vec![json!({
                    "type": "text",
                    "text": json_text(&status)?
                })])
            }

            "oxium_disconnect" => {
                self.session = None;
                self.last_failed_connect_error = None;
                self.verified_steps.clear();
                self.last_ui_digest_elements = None;
                Ok(vec![json!({
                    "type": "text",
                    "text": "{\"ok\":true,\"connected\":false}"
                })])
            }

            "oxium_session_connect" => {
                let target_str = args["target"].as_str().unwrap_or("virtual");
                let config_path = if let Some(raw_cfg) = args["config_path"].as_str() {
                    self.resolve_host_path(raw_cfg, false)?
                } else {
                    self.default_config_path.clone()
                };
                let mut cfg = if config_path.exists() {
                    OxiumConfig::from_file(&config_path).map_err(|e| e.to_string())?
                } else {
                    OxiumConfig::default()
                };

                if let Some(mode_str) = args["network_mode"].as_str() {
                    cfg.network.mode = match mode_str {
                        "passthrough" => NetworkMode::Passthrough,
                        "hermetic" => NetworkMode::Hermetic,
                        _ => NetworkMode::Hybrid,
                    };
                }

                let target = match target_str {
                    "virtual" | "loopback" => TargetDevice::VirtualLoopback,
                    "android" => TargetDevice::Android {
                        serial: args["device"].as_str().map(str::to_owned),
                        abstract_socket: args["abstract_socket"]
                            .as_str()
                            .filter(|s| !s.is_empty())
                            .unwrap_or("oxium_agent")
                            .to_owned(),
                    },
                    "ios" => {
                        let addr = args["device"]
                            .as_str()
                            .unwrap_or("127.0.0.1:27951")
                            .parse()
                            .map_err(|e| format!("invalid iOS daemon address: {e}"))?;
                        TargetDevice::Ios { daemon_addr: addr }
                    }
                    other => return Err(format!("unsupported target '{other}'")),
                };

                let sess = match OxiumSession::connect(cfg, target).await {
                    Ok(s) => {
                        self.last_failed_connect_error = None;
                        s
                    }
                    Err(e) => {
                        let msg = e.to_string();
                        self.session = None;
                        self.last_failed_connect_error = Some(msg.clone());
                        return Err(msg);
                    }
                };
                let summary = json!({
                    "status": "connected",
                    "device_id": sess.handshake().device_id,
                    "platform": sess.handshake().platform,
                    "os_version": sess.handshake().os_version,
                    "screen": [sess.handshake().screen_width, sess.handshake().screen_height],
                    "mitm_proxy_url": sess.proxy().proxy_url(),
                    "network_mode": sess.store().mode(),
                });
                self.session = Some(sess);
                self.verified_steps.clear();
                self.last_ui_digest_elements = None;
                Ok(vec![json!({
                    "type": "text",
                    "text": json_text(&summary)?
                })])
            }

            "oxium_inspect_ui" => {
                let opts = UiDigestOptions::from_args(args);
                let display_id = args["display_id"]
                    .as_i64()
                    .map(|v| i32::try_from(v).map_err(|_| "display_id must fit in i32".to_owned()))
                    .transpose()?;
                let arena = {
                    let sess = self.ensure_session().await?;
                    if let Some(did) = display_id {
                        sess.capture_arena_for_display(did)
                            .await
                            .map_err(|e| e.to_string())?
                    } else {
                        sess.capture_arena().await.map_err(|e| e.to_string())?
                    }
                };
                let digest = self.build_and_cache_ui_digest(&arena, &opts);
                Ok(vec![json!({
                    "type": "text",
                    "text": json_text(&digest)?
                })])
            }

            "oxium_screenshot" => {
                let sess = self.ensure_session().await?;
                let png = sess.capture_screenshot().await.map_err(|e| e.to_string())?;
                let b64 = BASE64.encode(&png);
                Ok(vec![
                    json!({
                        "type": "text",
                        "text": format!("Captured live {} byte PNG screenshot from {}", png.len(), sess.handshake().device_id)
                    }),
                    json!({
                        "type": "image",
                        "data": b64,
                        "mimeType": "image/png"
                    }),
                ])
            }

            "oxium_act" => {
                let out = self.execute_single_act(args).await?;
                Ok(vec![json!({
                    "type": "text",
                    "text": json_text(&out)?
                })])
            }

            "oxium_act_batch" => {
                let steps = args["steps"]
                    .as_array()
                    .ok_or_else(|| "oxium_act_batch requires a 'steps' array".to_owned())?;
                if steps.is_empty() {
                    return Err("oxium_act_batch 'steps' array must not be empty".to_owned());
                }
                if steps.len() > MAX_BATCH_STEPS {
                    return Err(format!(
                        "oxium_act_batch exceeds maximum of {MAX_BATCH_STEPS} steps (got {})",
                        steps.len()
                    ));
                }
                let stop_on_error = args["stop_on_error"].as_bool().unwrap_or(true);
                let include_ui = args["include_ui"].as_str().unwrap_or("none");

                let mut results = Vec::with_capacity(steps.len());
                let mut all_ok = true;
                for (i, step) in steps.iter().enumerate() {
                    match self.execute_single_act(step).await {
                        Ok(mut r) => {
                            r["step"] = json!(i);
                            results.push(r);
                        }
                        Err(e) => {
                            all_ok = false;
                            results.push(json!({
                                "step": i,
                                "ok": false,
                                "error": e,
                            }));
                            if stop_on_error {
                                break;
                            }
                        }
                    }
                }

                let mut payload = json!({
                    "ok": all_ok,
                    "executed": results.len(),
                    "total": steps.len(),
                    "verified_step_count": self.verified_steps.len(),
                    "results": results,
                });
                if include_ui != "none" {
                    let arena = {
                        let sess = self.ensure_session().await?;
                        sess.capture_arena().await.map_err(|e| e.to_string())?
                    };
                    let opts = UiDigestOptions {
                        diff: include_ui == "diff",
                        ..Default::default()
                    };
                    payload["ui"] = self.build_and_cache_ui_digest(&arena, &opts);
                }
                Ok(vec![json!({
                    "type": "text",
                    "text": json_text(&payload)?
                })])
            }

            "oxium_network_inspect" => {
                let sess = self.ensure_session().await?;
                let opts = NetworkInspectOptions::from_args(args);
                let all_exchanges = sess.store().captured_exchanges();
                let total_exchanges = all_exchanges.len();
                let exchanges = format_redacted_exchanges(
                    all_exchanges,
                    &sess.config().network.redact_headers,
                    &opts,
                );

                let mut payload = json!({
                    "mode": sess.store().mode(),
                    "in_flight_count": sess.store().in_flight_count(),
                    "in_flight_urls": sess.store().in_flight_urls(),
                    "exchange_count": exchanges.len(),
                    "total_exchanges": total_exchanges,
                    "exchanges": exchanges,
                });
                if let Some(stub_id) = args["stub_id"].as_str().filter(|s| !s.is_empty()) {
                    payload["stub_call_count"] = json!(sess.store().stub_call_count(stub_id));
                }
                if opts.include_ws {
                    let all_ws = sess.store().ws_hub().captured_frames();
                    let total_ws = all_ws.len();
                    let ws_frames: Vec<Value> = {
                        let iter = if let Some(limit) = opts.limit {
                            all_ws.into_iter().rev().take(limit).rev().collect::<Vec<_>>()
                        } else {
                            all_ws
                        };
                        iter.into_iter()
                            .map(|mut f| {
                                f.payload_text = redact_body_string(&f.payload_text);
                                serde_json::to_value(f).unwrap_or(Value::Null)
                            })
                            .collect()
                    };
                    payload["ws_frame_count"] = json!(ws_frames.len());
                    payload["total_ws_frames"] = json!(total_ws);
                    payload["ws_frames"] = json!(ws_frames);
                }
                if args["include_grpc"].as_bool().unwrap_or(false) {
                    let all_grpc = sess.store().grpc_hub().captured_frames();
                    let total_grpc = all_grpc.len();
                    let grpc_frames: Vec<Value> = {
                        let iter = if let Some(limit) = opts.limit {
                            all_grpc.into_iter().rev().take(limit).rev().collect::<Vec<_>>()
                        } else {
                            all_grpc
                        };
                        iter.into_iter()
                            .map(|f| serde_json::to_value(f).unwrap_or(Value::Null))
                            .collect()
                    };
                    payload["grpc_frame_count"] = json!(grpc_frames.len());
                    payload["total_grpc_frames"] = json!(total_grpc);
                    payload["grpc_frames"] = json!(grpc_frames);
                }
                Ok(vec![json!({
                    "type": "text",
                    "text": json_text(&payload)?
                })])
            }

            "oxium_ws_control" => {
                let sess = self.ensure_session().await?;
                let op = args["op"].as_str().unwrap_or("register");
                match op {
                    "register" => {
                        let url_path = args["url_path"]
                            .as_str()
                            .ok_or_else(|| "missing 'url_path'".to_owned())?
                            .to_owned();
                        let host = args["host"].as_str().map(str::to_owned);
                        let ch = sess.store().ws_hub().register_channel(url_path, host, true);
                        if let (Some(when_sub), Some(reply_txt)) = (
                            args["auto_reply_when"].as_str(),
                            args["auto_reply_payload"].as_str(),
                        ) {
                            ch.add_auto_reply(when_sub.to_owned(), reply_txt.to_owned());
                        }
                        Ok(vec![json!({
                            "type": "text",
                            "text": json_text(&json!({
                                "channel_id": ch.id,
                                "url_path": ch.url_path,
                            }))?
                        })])
                    }
                    "push_json" | "push_text" => {
                        let cid = args["channel_id"]
                            .as_str()
                            .ok_or_else(|| "missing 'channel_id'".to_owned())?;
                        let ch = sess
                            .store()
                            .ws_hub()
                            .get_channel(cid)
                            .ok_or_else(|| format!("unknown channel_id '{cid}'"))?;
                        let payload = if op == "push_json" {
                            serde_json::to_string(&args["json_body"])
                                .map_err(|e| e.to_string())?
                        } else {
                            args["text"]
                                .as_str()
                                .ok_or_else(|| "missing 'text'".to_owned())?
                                .to_owned()
                        };
                        ch.push_command(WsServerCommand::Text(payload));
                        Ok(vec![json!({
                            "type": "text",
                            "text": "{\"pushed\":true}"
                        })])
                    }
                    "push_binary" => {
                        let cid = args["channel_id"]
                            .as_str()
                            .ok_or_else(|| "missing 'channel_id'".to_owned())?;
                        let ch = sess
                            .store()
                            .ws_hub()
                            .get_channel(cid)
                            .ok_or_else(|| format!("unknown channel_id '{cid}'"))?;
                        let b64 = args["base64"]
                            .as_str()
                            .ok_or_else(|| "push_binary requires 'base64'".to_owned())?;
                        let bytes = BASE64
                            .decode(b64)
                            .map_err(|e| format!("invalid base64 payload: {e}"))?;
                        ch.push_command(WsServerCommand::Binary(bytes));
                        Ok(vec![json!({
                            "type": "text",
                            "text": "{\"pushed\":true}"
                        })])
                    }
                    "add_auto_reply" => {
                        let cid = args["channel_id"]
                            .as_str()
                            .ok_or_else(|| "missing 'channel_id'".to_owned())?;
                        let ch = sess
                            .store()
                            .ws_hub()
                            .get_channel(cid)
                            .ok_or_else(|| format!("unknown channel_id '{cid}'"))?;
                        let when_sub = args["auto_reply_when"]
                            .as_str()
                            .ok_or_else(|| "add_auto_reply requires 'auto_reply_when'".to_owned())?;
                        let reply_txt = args["auto_reply_payload"]
                            .as_str()
                            .ok_or_else(|| "add_auto_reply requires 'auto_reply_payload'".to_owned())?;
                        ch.add_auto_reply(when_sub.to_owned(), reply_txt.to_owned());
                        Ok(vec![json!({
                            "type": "text",
                            "text": "{\"ok\":true}"
                        })])
                    }
                    "status" => {
                        let cid = args["channel_id"]
                            .as_str()
                            .ok_or_else(|| "missing 'channel_id'".to_owned())?;
                        let ch = sess
                            .store()
                            .ws_hub()
                            .get_channel(cid)
                            .ok_or_else(|| format!("unknown channel_id '{cid}'"))?;
                        let received: Vec<String> = ch
                            .received_texts()
                            .into_iter()
                            .map(|t| redact_body_string(&t))
                            .collect();
                        Ok(vec![json!({
                            "type": "text",
                            "text": json_text(&json!({
                                "channel_id": ch.id,
                                "url_path": ch.url_path,
                                "active_connections": ch.active_connections(),
                                "total_connections": ch.total_connections(),
                                "closed_connections": ch.closed_connections(),
                                "received_texts": received,
                            }))?
                        })])
                    }
                    "close" => {
                        let cid = args["channel_id"]
                            .as_str()
                            .ok_or_else(|| "missing 'channel_id'".to_owned())?;
                        let ch = sess
                            .store()
                            .ws_hub()
                            .get_channel(cid)
                            .ok_or_else(|| format!("unknown channel_id '{cid}'"))?;
                        ch.push_command(WsServerCommand::Close);
                        Ok(vec![json!({
                            "type": "text",
                            "text": "{\"closed\":true}"
                        })])
                    }
                    other => Err(format!("unknown oxium_ws_control op '{other}'")),
                }
            }

            "oxium_network_stub" => {
                let sess = self.ensure_session().await?;
                let method = args["method"].as_str().unwrap_or("GET").to_uppercase();
                let url_path = args["url_path"].as_str().map(str::to_owned);
                let url = args["url"].as_str().map(str::to_owned);
                let url_pattern = args["url_pattern"].as_str().map(str::to_owned);
                let url_path_pattern = args["url_path_pattern"].as_str().map(str::to_owned);
                if url_path.is_none()
                    && url.is_none()
                    && url_pattern.is_none()
                    && url_path_pattern.is_none()
                    && args.get("grpc").is_none()
                    && args.get("graphql").is_none()
                {
                    return Err(
                        "oxium_network_stub requires at least one of 'url_path', 'url', 'url_pattern', 'url_path_pattern', 'graphql', or 'grpc'"
                            .to_owned(),
                    );
                }
                let host = args["host"].as_str().map(str::to_owned);
                let priority = args["priority"]
                    .as_u64()
                    .map(|p| u32::try_from(p).map_err(|_| "priority must fit in u32".to_owned()))
                    .transpose()?
                    .unwrap_or(1);

                let parse_status = |val: Option<&Value>| -> Result<u16, String> {
                    let s = val.and_then(Value::as_u64).unwrap_or(200);
                    if !(100..=599).contains(&s) {
                        return Err(format!("HTTP status {s} must be in 100..=599"));
                    }
                    Ok(s as u16)
                };

                let parse_response_def = |obj: &Value| -> Result<WireMockResponseDef, String> {
                    let headers = if let Some(h) = obj.get("headers").filter(|v| !v.is_null()) {
                        serde_json::from_value(h.clone())
                            .map_err(|e| format!("invalid response 'headers': {e}"))?
                    } else {
                        std::collections::HashMap::new()
                    };
                    let grpc: Option<GrpcResponseDef> =
                        if let Some(g) = obj.get("grpc").filter(|v| !v.is_null()) {
                            Some(
                                serde_json::from_value(g.clone())
                                    .map_err(|e| format!("invalid response 'grpc': {e}"))?,
                            )
                        } else {
                            None
                        };
                    Ok(WireMockResponseDef {
                        status: parse_status(obj.get("status"))?,
                        headers,
                        json_body: obj.get("json_body").filter(|v| !v.is_null()).cloned(),
                        body: obj["body"].as_str().map(str::to_owned),
                        body_file_name: obj["body_file_name"].as_str().map(str::to_owned),
                        fixed_delay_milliseconds: obj["delay_ms"]
                            .as_u64()
                            .unwrap_or(0)
                            .min(MAX_TIMEOUT_MS),
                        grpc,
                    })
                };

                let mut sequence = Vec::new();
                if let Some(seq_arr) = args["sequence"].as_array() {
                    if seq_arr.len() > MAX_STUB_SEQUENCE_LEN {
                        return Err(format!(
                            "oxium_network_stub 'sequence' exceeds maximum of {MAX_STUB_SEQUENCE_LEN} entries"
                        ));
                    }
                    for item in seq_arr {
                        sequence.push(parse_response_def(item)?);
                    }
                }

                let primary = if !sequence.is_empty() {
                    sequence[0].clone()
                } else {
                    parse_response_def(args)?
                };

                let headers = if let Some(h) = args.get("headers").filter(|v| !v.is_null()) {
                    serde_json::from_value(h.clone())
                        .map_err(|e| format!("invalid request 'headers' matchers: {e}"))?
                } else {
                    std::collections::HashMap::new()
                };
                let query_parameters =
                    if let Some(q) = args.get("query_parameters").filter(|v| !v.is_null()) {
                        serde_json::from_value(q.clone())
                            .map_err(|e| format!("invalid 'query_parameters' matchers: {e}"))?
                    } else {
                        std::collections::HashMap::new()
                    };
                let body_patterns: Vec<ValueMatcher> =
                    if let Some(bp) = args.get("body_patterns").filter(|v| !v.is_null()) {
                        serde_json::from_value(bp.clone())
                            .map_err(|e| format!("invalid 'body_patterns': {e}"))?
                    } else {
                        Vec::new()
                    };
                let graphql: Option<GraphQlMatcher> =
                    if let Some(gql) = args.get("graphql").filter(|v| !v.is_null()) {
                        Some(
                            serde_json::from_value(gql.clone())
                                .map_err(|e| format!("invalid 'graphql' matcher: {e}"))?,
                        )
                    } else {
                        None
                    };
                let grpc: Option<GrpcMatcher> =
                    if let Some(g) = args.get("grpc").filter(|v| !v.is_null()) {
                        Some(
                            serde_json::from_value(g.clone())
                                .map_err(|e| format!("invalid 'grpc' matcher: {e}"))?,
                        )
                    } else {
                        None
                    };

                let display_path = url_path
                    .clone()
                    .or_else(|| url.clone())
                    .or_else(|| url_path_pattern.clone())
                    .or_else(|| url_pattern.clone())
                    .unwrap_or_else(|| "*".to_owned());

                let stub_id = sess
                    .store()
                    .register_dynamic_stub(WireMockMapping {
                        id: args["id"].as_str().map(str::to_owned),
                        name: Some(format!("MCP Agent Stub {method} {display_path}")),
                        priority,
                        request: WireMockRequestPattern {
                            method: Some(method.clone()),
                            host,
                            url,
                            url_pattern,
                            url_path,
                            url_path_pattern,
                            headers,
                            query_parameters,
                            body_patterns,
                            graphql,
                            grpc,
                        },
                        response: primary,
                        response_sequence: if sequence.len() > 1 {
                            sequence
                        } else {
                            Vec::new()
                        },
                    })
                    .map_err(|e| e.to_string())?;

                Ok(vec![json!({
                    "type": "text",
                    "text": json_text(&json!({
                        "registered_stub_id": stub_id,
                        "method": method,
                        "url_path": display_path
                    }))?
                })])
            }

            "oxium_generate_spec" => {
                let test_name = args["test_name"]
                    .as_str()
                    .unwrap_or("test_agent_authored_flow");
                let lang = match args["language"].as_str() {
                    Some("typescript") | Some("ts") => SpecLanguage::TypeScript,
                    _ => SpecLanguage::Python,
                };
                let out_spec_path = args["write_spec_path"].as_str();
                let out_mocks_dir = args["write_mocks_dir"].as_str();
                let include_code = args["include_code"]
                    .as_bool()
                    .unwrap_or(out_spec_path.is_none());
                let include_all_languages = args["include_all_languages"].as_bool().unwrap_or(false);

                let (exchanges, redact_headers) = {
                    let sess = self.ensure_session().await?;
                    (
                        sess.store().captured_exchanges(),
                        sess.config().network.redact_headers.clone(),
                    )
                };

                let recorder = CausalRecorder::new(redact_headers);
                let artifacts = recorder.correlate_and_generate(
                    test_name,
                    self.verified_steps.clone(),
                    exchanges,
                );

                let mut written_files = Vec::new();
                if let Some(spec_p) = out_spec_path {
                    let safe_spec_p = self.resolve_host_path(spec_p, true)?;
                    let mocks_p = out_mocks_dir.unwrap_or("tests/recorded/mocks");
                    let safe_mocks_p = self.resolve_host_path(mocks_p, true)?;
                    let paths = recorder
                        .write_to_disk_with_lang(
                            &artifacts,
                            &safe_spec_p,
                            &safe_mocks_p,
                            lang,
                        )
                        .map_err(|e| e.to_string())?;
                    written_files = paths
                        .into_iter()
                        .map(|p| p.to_string_lossy().into_owned())
                        .collect();
                }

                let mut resp = json!({
                    "test_name": test_name,
                    "language": lang,
                    "correlated_steps": artifacts.steps.len(),
                    "wiremock_stub_count": artifacts.wiremock_mappings.len(),
                    "written_files": written_files,
                });
                if include_code {
                    if include_all_languages || matches!(lang, SpecLanguage::Python) {
                        resp["pytest_spec_code"] = json!(artifacts.pytest_spec_code);
                    }
                    if include_all_languages || matches!(lang, SpecLanguage::TypeScript) {
                        resp["typescript_spec_code"] = json!(artifacts.typescript_spec_code);
                    }
                    resp["wiremock_mappings"] = json!(artifacts.wiremock_mappings);
                }

                Ok(vec![json!({
                    "type": "text",
                    "text": json_text(&resp)?
                })])
            }

            "oxium_reset_scope" => {
                if let Some(sess) = &self.session {
                    sess.reset_test_scope();
                }
                self.verified_steps.clear();
                self.last_ui_digest_elements = None;
                Ok(vec![json!({
                    "type": "text",
                    "text": "{\"status\":\"reset\",\"verified_steps\":0}"
                })])
            }

            "oxium_app_lifecycle" => {
                let op = args["op"]
                    .as_str()
                    .ok_or_else(|| "missing 'op' parameter".to_owned())?;
                let ws_root = self.workspace_root.clone();
                let sess = self.ensure_session().await?;
                let mut payload = json!({ "ok": true, "op": op });
                match op {
                    "launch" => {
                        if let Some(launch_args_val) = args.get("args").filter(|v| !v.is_null()) {
                            let launch_args: Vec<String> = launch_args_val
                                .as_array()
                                .ok_or_else(|| "launch 'args' must be an array of strings".to_owned())?
                                .iter()
                                .map(|v| {
                                    v.as_str()
                                        .map(str::to_owned)
                                        .ok_or_else(|| "launch 'args' entries must be strings".to_owned())
                                })
                                .collect::<Result<Vec<_>, _>>()?;
                            sess.launch_app_with_args(args["app_id"].as_str(), Some(&launch_args))
                                .await
                                .map_err(|e| e.to_string())?;
                        } else {
                            sess.launch_app(args["app_id"].as_str())
                                .await
                                .map_err(|e| e.to_string())?;
                        }
                    }
                    "terminate" => {
                        sess.terminate_app(args["app_id"].as_str())
                            .await
                            .map_err(|e| e.to_string())?;
                    }
                    "clear_state" => {
                        sess.clear_app_state(args["app_id"].as_str())
                            .await
                            .map_err(|e| e.to_string())?;
                    }
                    "install" => {
                        let p = args["app_path"]
                            .as_str()
                            .ok_or_else(|| "install requires 'app_path'".to_owned())?;
                        let safe_p = resolve_host_path_with_root(ws_root.as_deref(), p, false)?;
                        sess.install_app(&safe_p).await.map_err(|e| e.to_string())?;
                    }
                    "uninstall" => {
                        sess.uninstall_app(args["app_id"].as_str())
                            .await
                            .map_err(|e| e.to_string())?;
                    }
                    "activate" => {
                        sess.activate_app(args["app_id"].as_str())
                            .await
                            .map_err(|e| e.to_string())?;
                    }
                    "send_to_background" => {
                        sess.send_to_background(
                            args["duration_ms"].as_u64(),
                            args["app_id"].as_str(),
                        )
                        .await
                        .map_err(|e| e.to_string())?;
                    }
                    "is_installed" => {
                        let installed = sess
                            .is_app_installed(args["app_id"].as_str())
                            .await
                            .map_err(|e| e.to_string())?;
                        payload["installed"] = json!(installed);
                    }
                    "app_state" => {
                        let state = sess
                            .get_app_state(args["app_id"].as_str())
                            .await
                            .map_err(|e| e.to_string())?;
                        payload["state"] = json!(state.as_snake_case());
                    }
                    "open_deep_link" => {
                        let url = args["url"]
                            .as_str()
                            .ok_or_else(|| "open_deep_link requires 'url'".to_owned())?;
                        sess.open_deep_link(url).await.map_err(|e| e.to_string())?;
                    }
                    "press_back" => {
                        let pre_arena = sess.capture_arena().await.ok();
                        let mono_ms = sess.proxy().mono_ms();
                        let back_sel = Selector::test_id("__system_back__");
                        sess.press_back(args["timeout_ms"].as_u64())
                            .await
                            .map_err(|e| e.to_string())?;
                        let post_landmark = sess.capture_arena().await.ok().and_then(|post| {
                            pick_transition_landmark(pre_arena.as_ref(), &post, &back_sel)
                        });
                        self.push_verified_step(RecordedTouchEvent {
                            mono_ms,
                            x: 0,
                            y: 0,
                            action: AtomicAction::PressBack,
                            selector: back_sel,
                            post_landmark,
                        });
                    }
                    other => return Err(format!("unsupported oxium_app_lifecycle op '{other}'")),
                }
                Ok(vec![json!({
                    "type": "text",
                    "text": json_text(&payload)?
                })])
            }

            "oxium_device_control" => {
                let op = args["op"]
                    .as_str()
                    .ok_or_else(|| "missing 'op' parameter".to_owned())?;
                let ws_root = self.workspace_root.clone();
                let sess = self.ensure_session().await?;
                let mut payload = json!({ "ok": true, "op": op });
                match op {
                    "grant_permission" => {
                        let perm = args["permission"]
                            .as_str()
                            .ok_or_else(|| "grant_permission requires 'permission'".to_owned())?;
                        sess.grant_permission(perm, args["app_id"].as_str())
                            .await
                            .map_err(|e| e.to_string())?;
                    }
                    "revoke_permission" => {
                        let perm = args["permission"]
                            .as_str()
                            .ok_or_else(|| "revoke_permission requires 'permission'".to_owned())?;
                        sess.revoke_permission(perm, args["app_id"].as_str())
                            .await
                            .map_err(|e| e.to_string())?;
                    }
                    "reset_permissions" => {
                        sess.reset_permissions(args["app_id"].as_str(), args["service"].as_str())
                            .await
                            .map_err(|e| e.to_string())?;
                    }
                    "set_orientation" => {
                        let raw = args["orientation"]
                            .as_str()
                            .ok_or_else(|| "set_orientation requires 'orientation'".to_owned())?;
                        let ori = parse_orientation(raw)?;
                        sess.set_orientation(ori)
                            .await
                            .map_err(|e| e.to_string())?;
                    }
                    "get_orientation" => {
                        let ori = sess.get_orientation().await.map_err(|e| e.to_string())?;
                        payload["orientation"] = json!(ori.as_snake_case());
                    }
                    "set_appearance" => {
                        let dark = args["dark"]
                            .as_bool()
                            .ok_or_else(|| "set_appearance requires boolean 'dark'".to_owned())?;
                        sess.set_appearance(dark)
                            .await
                            .map_err(|e| e.to_string())?;
                    }
                    "set_font_scale" => {
                        let scale = args["scale"]
                            .as_f64()
                            .ok_or_else(|| "set_font_scale requires numeric 'scale'".to_owned())?;
                        if !scale.is_finite() || !(0.25..=5.0).contains(&scale) {
                            return Err("set_font_scale 'scale' must be finite and within 0.25..=5.0".to_owned());
                        }
                        sess.set_font_scale(scale as f32)
                            .await
                            .map_err(|e| e.to_string())?;
                    }
                    "set_locale" => {
                        let locale = args["locale"]
                            .as_str()
                            .ok_or_else(|| "set_locale requires 'locale'".to_owned())?;
                        sess.set_locale(locale).await.map_err(|e| e.to_string())?;
                    }
                    "set_timezone" => {
                        let tz = args["timezone"]
                            .as_str()
                            .ok_or_else(|| "set_timezone requires 'timezone'".to_owned())?;
                        sess.set_timezone(tz).await.map_err(|e| e.to_string())?;
                    }
                    "set_location" => {
                        let lat = args["lat"]
                            .as_f64()
                            .ok_or_else(|| "set_location requires numeric 'lat'".to_owned())?;
                        let lon = args["lon"]
                            .as_f64()
                            .ok_or_else(|| "set_location requires numeric 'lon'".to_owned())?;
                        if !lat.is_finite() || !(-90.0..=90.0).contains(&lat) {
                            return Err("set_location 'lat' must be finite and within -90..=90".to_owned());
                        }
                        if !lon.is_finite() || !(-180.0..=180.0).contains(&lon) {
                            return Err("set_location 'lon' must be finite and within -180..=180".to_owned());
                        }
                        sess.set_location(lat, lon)
                            .await
                            .map_err(|e| e.to_string())?;
                    }
                    "clear_location" => {
                        sess.clear_location().await.map_err(|e| e.to_string())?;
                    }
                    "send_push_notification" => {
                        let raw_payload = if let Some(s) = args["payload_json"].as_str() {
                            s.to_owned()
                        } else if let Some(v) = args.get("payload").filter(|v| !v.is_null()) {
                            serde_json::to_string(v).map_err(|e| e.to_string())?
                        } else {
                            return Err(
                                "send_push_notification requires 'payload_json' or 'payload'"
                                    .to_owned(),
                            );
                        };
                        sess.send_push_notification(&raw_payload, args["app_id"].as_str())
                            .await
                            .map_err(|e| e.to_string())?;
                    }
                    "open_notifications" => {
                        sess.open_notifications().await.map_err(|e| e.to_string())?;
                    }
                    "lock" => {
                        sess.lock_device().await.map_err(|e| e.to_string())?;
                    }
                    "unlock" => {
                        sess.unlock_device().await.map_err(|e| e.to_string())?;
                    }
                    "set_battery" => {
                        let level = args["level"]
                            .as_u64()
                            .ok_or_else(|| "set_battery requires integer 'level' (0..=100)".to_owned())?
                            .min(100) as u8;
                        let charging = args["charging"].as_bool().unwrap_or(false);
                        sess.set_battery(level, charging)
                            .await
                            .map_err(|e| e.to_string())?;
                    }
                    "set_connectivity" => {
                        sess.set_connectivity(
                            args["wifi"].as_bool(),
                            args["cellular"].as_bool(),
                            args["airplane"].as_bool(),
                        )
                        .await
                        .map_err(|e| e.to_string())?;
                    }
                    "set_biometric_enrolled" => {
                        let enrolled = args["enrolled"].as_bool().ok_or_else(|| {
                            "set_biometric_enrolled requires boolean 'enrolled'".to_owned()
                        })?;
                        sess.set_biometric_enrolled(enrolled)
                            .await
                            .map_err(|e| e.to_string())?;
                    }
                    "biometric_match" => {
                        let success = args["success"].as_bool().unwrap_or(true);
                        sess.biometric_match(success)
                            .await
                            .map_err(|e| e.to_string())?;
                    }
                    "set_clipboard" => {
                        let text = args["text"]
                            .as_str()
                            .ok_or_else(|| "set_clipboard requires 'text'".to_owned())?;
                        sess.set_clipboard(text).await.map_err(|e| e.to_string())?;
                    }
                    "get_clipboard" => {
                        let text = sess.get_clipboard().await.map_err(|e| e.to_string())?;
                        payload["text"] = json!(text);
                    }
                    "is_keyboard_visible" => {
                        let visible = sess
                            .is_keyboard_visible()
                            .await
                            .map_err(|e| e.to_string())?;
                        payload["visible"] = json!(visible);
                    }
                    "hide_keyboard" => {
                        sess.hide_keyboard().await.map_err(|e| e.to_string())?;
                    }
                    "push_file" => {
                        let local = args["local_path"]
                            .as_str()
                            .ok_or_else(|| "push_file requires 'local_path'".to_owned())?;
                        let remote = args["remote_path"]
                            .as_str()
                            .ok_or_else(|| "push_file requires 'remote_path'".to_owned())?;
                        let safe_local = resolve_host_path_with_root(ws_root.as_deref(), local, false)?;
                        sess.push_file(&safe_local, remote, args["app_id"].as_str())
                            .await
                            .map_err(|e| e.to_string())?;
                    }
                    "pull_file" => {
                        let remote = args["remote_path"]
                            .as_str()
                            .ok_or_else(|| "pull_file requires 'remote_path'".to_owned())?;
                        let local = args["local_path"]
                            .as_str()
                            .ok_or_else(|| "pull_file requires 'local_path'".to_owned())?;
                        let safe_local = resolve_host_path_with_root(ws_root.as_deref(), local, true)?;
                        sess.pull_file(remote, &safe_local, args["app_id"].as_str())
                            .await
                            .map_err(|e| e.to_string())?;
                    }
                    "add_media" => {
                        let local = args["local_path"]
                            .as_str()
                            .ok_or_else(|| "add_media requires 'local_path'".to_owned())?;
                        let safe_local = resolve_host_path_with_root(ws_root.as_deref(), local, false)?;
                        let uri = sess
                            .add_media(&safe_local, args["remote_dir"].as_str())
                            .await
                            .map_err(|e| e.to_string())?;
                        payload["media_uri"] = json!(uri);
                    }
                    "list_contexts" => {
                        let contexts = sess.list_contexts().await.map_err(|e| e.to_string())?;
                        payload["contexts"] = json!(contexts);
                    }
                    "switch_context" => {
                        let ctx = args["context"]
                            .as_str()
                            .ok_or_else(|| "switch_context requires 'context'".to_owned())?;
                        sess.switch_context(ctx).await.map_err(|e| e.to_string())?;
                        payload["context"] = json!(ctx);
                    }
                    "perform_global_action" => {
                        let raw = args["action"]
                            .as_str()
                            .ok_or_else(|| "perform_global_action requires 'action'".to_owned())?;
                        let act = GlobalActionKind::from_name(raw)
                            .ok_or_else(|| format!("unsupported global action '{raw}'"))?;
                        let ok = sess
                            .perform_global_action(act)
                            .await
                            .map_err(|e| e.to_string())?;
                        payload["ok"] = json!(ok);
                        payload["action"] = json!(act.as_snake_case());
                    }
                    "clear_cache" => {
                        let ok = sess.clear_cache().await.map_err(|e| e.to_string())?;
                        payload["ok"] = json!(ok);
                    }
                    "find_focus" => {
                        let raw_kind = args["kind"].as_str().unwrap_or("input");
                        let kind = FocusKind::from_name(raw_kind).ok_or_else(|| {
                            format!("invalid focus kind '{raw_kind}' (use 'input' or 'accessibility')")
                        })?;
                        let info = sess.find_focus(kind).await.map_err(|e| e.to_string())?;
                        payload["focus"] = serde_json::to_value(info).map_err(|e| e.to_string())?;
                    }
                    "set_service_config" => {
                        let cfg: ServiceConfigRequest =
                            serde_json::from_value(args["config"].clone()).map_err(|e| {
                                format!("set_service_config requires valid 'config' object: {e}")
                            })?;
                        let result = sess
                            .set_service_config(&cfg)
                            .await
                            .map_err(|e| e.to_string())?;
                        payload["config"] = result;
                    }
                    "wait_for_idle" => {
                        let idle_ms = args["idle_timeout_ms"].as_u64().unwrap_or(250).min(MAX_TIMEOUT_MS);
                        let timeout_ms = args["timeout_ms"].as_u64().unwrap_or(5_000).min(MAX_TIMEOUT_MS);
                        let ok = sess
                            .wait_for_idle(idle_ms, timeout_ms)
                            .await
                            .map_err(|e| e.to_string())?;
                        payload["ok"] = json!(ok);
                    }
                    "set_rotation" => {
                        let raw = args["rotation"]
                            .as_str()
                            .ok_or_else(|| "set_rotation requires 'rotation'".to_owned())?;
                        let rot = RotationCommand::from_name(raw)
                            .ok_or_else(|| format!("invalid rotation '{raw}'"))?;
                        let ok = sess.set_rotation(rot).await.map_err(|e| e.to_string())?;
                        payload["ok"] = json!(ok);
                        payload["rotation"] = json!(raw);
                    }
                    "frame_stats" => {
                        let stats_op = args["stats_op"]
                            .as_str()
                            .ok_or_else(|| {
                                "frame_stats requires 'stats_op' (get_animation | clear_animation | get_content | clear_content)".to_owned()
                            })?
                            .to_owned();
                        if !matches!(
                            stats_op.as_str(),
                            "get_animation" | "clear_animation" | "get_content" | "clear_content"
                        ) {
                            return Err(format!(
                                "invalid frame_stats 'stats_op' '{stats_op}' (use get_animation | clear_animation | get_content | clear_content)"
                            ));
                        }
                        let window_id = args["window_id"]
                            .as_i64()
                            .map(|v| i32::try_from(v).map_err(|_| "window_id must fit in i32".to_owned()))
                            .transpose()?;
                        let stats = sess
                            .frame_stats(&FrameStatsRequest {
                                op: stats_op,
                                window_id,
                            })
                            .await
                            .map_err(|e| e.to_string())?;
                        payload["stats"] = serde_json::to_value(stats).map_err(|e| e.to_string())?;
                    }
                    "execute_and_wait_for_event" => {
                        let filter: AccessibilityEventFilter = if let Some(f) = args.get("filter") {
                            serde_json::from_value(f.clone())
                                .map_err(|e| format!("invalid 'filter' object: {e}"))?
                        } else {
                            AccessibilityEventFilter::default()
                        };
                        let timeout_ms = args["timeout_ms"].as_u64().unwrap_or(5_000);
                        let action_opt = if let Some(act_args) = args.get("action_args") {
                            let act = parse_tool_action(act_args)?;
                            let sel = match &act {
                                AtomicAction::PressBack if act_args["value"].as_str().is_none() => {
                                    Selector::test_id("__system_back__")
                                }
                                AtomicAction::GlobalAction { .. } if act_args["value"].as_str().is_none() => {
                                    Selector::test_id("__global_action__")
                                }
                                AtomicAction::PressKey { .. } | AtomicAction::PressKeyCombo { .. }
                                    if act_args["value"].as_str().is_none() =>
                                {
                                    Selector::test_id("__device_key__")
                                }
                                _ => parse_tool_selector(act_args)?,
                            };
                            Some((sel, act, Some(timeout_ms)))
                        } else {
                            None
                        };
                        let ev = sess
                            .execute_and_wait_for_event(action_opt, filter, timeout_ms)
                            .await
                            .map_err(|e| e.to_string())?;
                        payload["event"] = serde_json::to_value(ev).map_err(|e| e.to_string())?;
                    }
                    "take_accessibility_events" => {
                        let events = sess.take_accessibility_events();
                        payload["events"] =
                            serde_json::to_value(events).map_err(|e| e.to_string())?;
                    }
                    "list_displays" => {
                        let displays = sess.list_displays().await.map_err(|e| e.to_string())?;
                        payload["displays"] =
                            serde_json::to_value(displays).map_err(|e| e.to_string())?;
                    }
                    "set_active_display" => {
                        let did = if args["display_id"].is_null() {
                            None
                        } else {
                            let raw = args["display_id"].as_i64().ok_or_else(|| {
                                "set_active_display requires integer 'display_id' (or null to reset)"
                                    .to_owned()
                            })?;
                            let id = i32::try_from(raw)
                                .map_err(|_| "display_id must fit in i32".to_owned())?;
                            if id < 0 { None } else { Some(id) }
                        };
                        sess.set_active_display(did);
                        payload["display_id"] = json!(sess.active_display());
                    }
                    "emulate_driving_state" => {
                        let state = args["state"].as_str().ok_or_else(|| {
                            "emulate_driving_state requires 'state' (parked, idling, drive, moving, reverse)".to_owned()
                        })?;
                        sess.emulate_driving_state(state)
                            .await
                            .map_err(|e| e.to_string())?;
                        payload["state"] = json!(state);
                    }
                    "car_inject_rotary" => {
                        let clockwise = args["clockwise"].as_bool().unwrap_or(true);
                        let raw_steps = args["steps"].as_i64().unwrap_or(1);
                        if !(1..=50).contains(&raw_steps) {
                            return Err("car_inject_rotary 'steps' must be in 1..=50".to_owned());
                        }
                        sess.inject_car_rotary(clockwise, raw_steps as u32)
                            .await
                            .map_err(|e| e.to_string())?;
                        payload["clockwise"] = json!(clockwise);
                        payload["steps"] = json!(raw_steps);
                        payload["display_id"] = json!(sess.active_display());
                    }
                    "get_distraction_optimized_activities" => {
                        let pkg = args["app_id"]
                            .as_str()
                            .or_else(|| args["package"].as_str());
                        let activities = sess
                            .get_distraction_optimized_activities(pkg)
                            .await
                            .map_err(|e| e.to_string())?;
                        payload["activities"] = json!(activities);
                    }
                    "grant_permission_as_user" => {
                        let perm = args["permission"]
                            .as_str()
                            .ok_or_else(|| "grant_permission_as_user requires 'permission'".to_owned())?;
                        let uid = args["user_id"]
                            .as_u64()
                            .ok_or_else(|| "grant_permission_as_user requires integer 'user_id'".to_owned())?;
                        let uid = u32::try_from(uid).map_err(|_| "user_id must fit in u32".to_owned())?;
                        sess.grant_permission_as_user(perm, uid, args["app_id"].as_str())
                            .await
                            .map_err(|e| e.to_string())?;
                    }
                    "revoke_permission_as_user" => {
                        let perm = args["permission"]
                            .as_str()
                            .ok_or_else(|| "revoke_permission_as_user requires 'permission'".to_owned())?;
                        let uid = args["user_id"]
                            .as_u64()
                            .ok_or_else(|| "revoke_permission_as_user requires integer 'user_id'".to_owned())?;
                        let uid = u32::try_from(uid).map_err(|_| "user_id must fit in u32".to_owned())?;
                        sess.revoke_permission_as_user(perm, uid, args["app_id"].as_str())
                            .await
                            .map_err(|e| e.to_string())?;
                    }
                    "agent_logcat_tail" => {
                        let serial = args["device"]
                            .as_str()
                            .unwrap_or_else(|| sess.handshake().device_id.as_str())
                            .to_owned();
                        let max_lines = args["max_lines"].as_u64().unwrap_or(50).min(500) as usize;
                        let adb = AdbClient::default();
                        let logs = adb.agent_logcat_tail(&serial, max_lines).await.unwrap_or_default();
                        payload["device"] = json!(serial);
                        payload["logs"] = json!(redact_body_string(&logs));
                    }
                    other => {
                        return Err(format!("unsupported oxium_device_control op '{other}'"));
                    }
                }
                Ok(vec![json!({
                    "type": "text",
                    "text": json_text(&payload)?
                })])
            }

            "oxium_network_conditions" => {
                let op = args["op"].as_str().unwrap_or("set");
                let ws_root = self.workspace_root.clone();
                let sess = self.ensure_session().await?;
                match op {
                    "get" => {
                        let cond = sess.network_conditions();
                        Ok(vec![json!({
                            "type": "text",
                            "text": json_text(&json!({
                                "mode": sess.store().mode(),
                                "conditions": cond,
                                "passthrough_hosts": sess.store().passthrough_hosts(),
                                "idle_ignore_urls": sess.store().idle_ignore_urls(),
                            }))?
                        })])
                    }
                    "clear" => {
                        sess.clear_network_conditions();
                        Ok(vec![json!({
                            "type": "text",
                            "text": json_text(&json!({
                                "ok": true,
                                "op": "clear",
                                "conditions": sess.network_conditions()
                            }))?
                        })])
                    }
                    "set_mode" => {
                        let mode_str = args["mode"]
                            .as_str()
                            .ok_or_else(|| "set_mode requires 'mode' (passthrough|hybrid|hermetic)".to_owned())?;
                        let mode = match mode_str {
                            "passthrough" => NetworkMode::Passthrough,
                            "hybrid" => NetworkMode::Hybrid,
                            "hermetic" => NetworkMode::Hermetic,
                            other => return Err(format!("invalid network mode '{other}'")),
                        };
                        sess.store().set_mode(mode);
                        Ok(vec![json!({
                            "type": "text",
                            "text": json_text(&json!({ "ok": true, "op": "set_mode", "mode": mode }))?
                        })])
                    }
                    "add_passthrough_host" => {
                        let host = args["host"]
                            .as_str()
                            .filter(|s| !s.is_empty())
                            .ok_or_else(|| "add_passthrough_host requires 'host'".to_owned())?;
                        sess.store().add_passthrough_host(host);
                        Ok(vec![json!({
                            "type": "text",
                            "text": json_text(&json!({
                                "ok": true,
                                "op": "add_passthrough_host",
                                "passthrough_hosts": sess.store().passthrough_hosts()
                            }))?
                        })])
                    }
                    "add_idle_ignore_url" => {
                        let pattern = args["pattern"]
                            .as_str()
                            .filter(|s| !s.is_empty())
                            .ok_or_else(|| "add_idle_ignore_url requires 'pattern'".to_owned())?;
                        sess.store().add_idle_ignore_url(pattern);
                        Ok(vec![json!({
                            "type": "text",
                            "text": json_text(&json!({
                                "ok": true,
                                "op": "add_idle_ignore_url",
                                "idle_ignore_urls": sess.store().idle_ignore_urls()
                            }))?
                        })])
                    }
                    "load_wiremock_dir" => {
                        let dir = args["dir"]
                            .as_str()
                            .ok_or_else(|| "load_wiremock_dir requires 'dir'".to_owned())?;
                        let safe_dir = resolve_host_path_with_root(ws_root.as_deref(), dir, false)?;
                        let loaded = sess
                            .store()
                            .load_wiremock_dir(&safe_dir)
                            .map_err(|e| e.to_string())?;
                        Ok(vec![json!({
                            "type": "text",
                            "text": json_text(&json!({
                                "ok": true,
                                "op": "load_wiremock_dir",
                                "loaded_count": loaded
                            }))?
                        })])
                    }
                    "set" => {
                        let cond = NetworkConditions {
                            offline: args["offline"].as_bool().unwrap_or(false),
                            latency_ms: args["latency_ms"].as_u64().unwrap_or(0).min(MAX_TIMEOUT_MS),
                            download_kbps: args["download_kbps"].as_u64().map(|v| v.min(u32::MAX as u64) as u32),
                            upload_kbps: args["upload_kbps"].as_u64().map(|v| v.min(u32::MAX as u64) as u32),
                            packet_loss_percent: args["packet_loss_percent"].as_u64().unwrap_or(0).min(100) as u8,
                        };
                        sess.set_network_conditions(cond.clone());
                        Ok(vec![json!({
                            "type": "text",
                            "text": json_text(&json!({
                                "ok": true,
                                "op": "set",
                                "conditions": cond
                            }))?
                        })])
                    }
                    other => Err(format!(
                        "unsupported oxium_network_conditions op '{other}' (use set, get, clear, set_mode, add_passthrough_host, add_idle_ignore_url, or load_wiremock_dir)"
                    )),
                }
            }

            "oxium_query_element" => {
                let selector = parse_tool_selector(args)?;
                let sess = self.ensure_session().await?;
                let info = sess
                    .query_element(&selector)
                    .await
                    .map_err(|e| e.to_string())?;
                Ok(vec![json!({
                    "type": "text",
                    "text": serde_json::to_string(&info).map_err(|e| e.to_string())?
                })])
            }

            "oxium_compare_screenshot" => {
                let baseline_path = args["baseline_path"]
                    .as_str()
                    .ok_or_else(|| "missing 'baseline_path' parameter".to_owned())?;
                let safe_baseline = self.resolve_host_path(baseline_path, true)?;
                let max_diff_ratio = args["max_diff_ratio"].as_f64().unwrap_or(0.0);
                let sess = self.ensure_session().await?;
                let diff_ratio = sess
                    .compare_screenshot_baseline(&safe_baseline, max_diff_ratio)
                    .await
                    .map_err(|e| e.to_string())?;
                Ok(vec![json!({
                    "type": "text",
                    "text": json_text(&json!({
                        "ok": true,
                        "baseline_path": baseline_path,
                        "diff_ratio": diff_ratio,
                        "max_diff_ratio": max_diff_ratio,
                    }))?
                })])
            }

            "oxium_list_devices" => {
                let platform = args["platform"].as_str().unwrap_or("all");
                let mut payload = json!({
                    "platform_filter": platform,
                    "virtual": [{ "target": "virtual", "device_id": "virtual-loopback" }],
                });
                if matches!(platform, "all" | "android") {
                    let adb = AdbClient::default();
                    match adb.list_devices().await {
                        Ok(devs) => {
                            payload["android"] = json!(devs.into_iter().map(|d| json!({
                                "serial": d.serial,
                                "state": d.state,
                                "model": d.model,
                                "product": d.product,
                            })).collect::<Vec<_>>());
                        }
                        Err(e) => {
                            payload["android"] = json!([]);
                            payload["android_error"] = json!(e.to_string());
                        }
                    }
                }
                if matches!(platform, "all" | "ios") {
                    let ios = IosDeviceManager;
                    if IosDeviceManager::is_host_supported() {
                        match ios.list_simulators().await {
                            Ok(sims) => {
                                payload["ios_simulators"] =
                                    serde_json::to_value(sims).unwrap_or(json!([]));
                            }
                            Err(e) => {
                                payload["ios_simulators"] = json!([]);
                                payload["ios_simulators_error"] = json!(e.to_string());
                            }
                        }
                        match ios.list_physical_devices().await {
                            Ok(devs) => {
                                payload["ios_devices"] =
                                    serde_json::to_value(devs).unwrap_or(json!([]));
                            }
                            Err(e) => {
                                payload["ios_devices"] = json!([]);
                                payload["ios_devices_error"] = json!(e.to_string());
                            }
                        }
                    } else {
                        payload["ios_simulators"] = json!([]);
                        payload["ios_devices"] = json!([]);
                        payload["ios_supported"] = json!(false);
                    }
                }
                Ok(vec![json!({
                    "type": "text",
                    "text": json_text(&payload)?
                })])
            }

            "oxium_network_expect" => {
                let sess = self.ensure_session().await?;
                let timeout_ms = args["timeout_ms"].as_u64().map(|t| t.min(MAX_TIMEOUT_MS));
                if args["op"].as_str() == Some("wait_quiescence")
                    || args["kind"].as_str() == Some("wait_quiescence")
                {
                    let wait_ms = timeout_ms.unwrap_or(3_000);
                    sess.wait_network_quiescence(wait_ms).await;
                    return Ok(vec![json!({
                        "type": "text",
                        "text": json_text(&json!({
                            "ok": true,
                            "op": "wait_quiescence",
                            "in_flight_count": sess.store().in_flight_count(),
                        }))?
                    })]);
                }
                let exp_val = args
                    .get("expectation")
                    .filter(|v| !v.is_null())
                    .cloned()
                    .unwrap_or_else(|| args.clone());
                let expectation: NetworkExpectation = serde_json::from_value(exp_val)
                    .map_err(|e| format!("invalid network expectation: {e}"))?;
                sess.expect_network(expectation, timeout_ms)
                    .await
                    .map_err(|e| e.to_string())?;
                Ok(vec![json!({
                    "type": "text",
                    "text": "{\"ok\":true}"
                })])
            }

            "oxium_grpc_control" => {
                let sess = self.ensure_session().await?;
                let op = args["op"].as_str().unwrap_or("register");
                match op {
                    "register" => {
                        let service = args["service"]
                            .as_str()
                            .ok_or_else(|| "missing 'service'".to_owned())?
                            .to_owned();
                        let method = args["method"]
                            .as_str()
                            .ok_or_else(|| "missing 'method'".to_owned())?
                            .to_owned();
                        let host = args["host"].as_str().map(str::to_owned);
                        let ch = sess.store().grpc_hub().register_channel(service, method, host, true);
                        Ok(vec![json!({
                            "type": "text",
                            "text": json_text(&json!({
                                "channel_id": ch.id,
                                "service": ch.service,
                                "method": ch.method,
                            }))?
                        })])
                    }
                    "push_base64" => {
                        let cid = args["channel_id"]
                            .as_str()
                            .ok_or_else(|| "missing 'channel_id'".to_owned())?;
                        let ch = sess
                            .store()
                            .grpc_hub()
                            .get_channel(cid)
                            .ok_or_else(|| format!("unknown grpc channel_id '{cid}'"))?;
                        let b64 = args["base64"]
                            .as_str()
                            .ok_or_else(|| "push_base64 requires 'base64'".to_owned())?;
                        let bytes = BASE64
                            .decode(b64)
                            .map_err(|e| format!("invalid base64 payload: {e}"))?;
                        let cmd = if args["compressed"].as_bool().unwrap_or(false) {
                            GrpcServerCommand::MessageCompressed(bytes)
                        } else {
                            GrpcServerCommand::Message(bytes)
                        };
                        ch.push_command(cmd);
                        Ok(vec![json!({
                            "type": "text",
                            "text": "{\"pushed\":true}"
                        })])
                    }
                    "status" => {
                        let cid = args["channel_id"]
                            .as_str()
                            .ok_or_else(|| "missing 'channel_id'".to_owned())?;
                        let ch = sess
                            .store()
                            .grpc_hub()
                            .get_channel(cid)
                            .ok_or_else(|| format!("unknown grpc channel_id '{cid}'"))?;
                        Ok(vec![json!({
                            "type": "text",
                            "text": json_text(&json!({
                                "channel_id": ch.id,
                                "service": ch.service,
                                "method": ch.method,
                                "active_connections": ch.active_connections(),
                                "total_connections": ch.total_connections(),
                                "closed_connections": ch.closed_connections(),
                                "received_count": ch.received_messages().len(),
                            }))?
                        })])
                    }
                    "close" => {
                        let cid = args["channel_id"]
                            .as_str()
                            .ok_or_else(|| "missing 'channel_id'".to_owned())?;
                        let ch = sess
                            .store()
                            .grpc_hub()
                            .get_channel(cid)
                            .ok_or_else(|| format!("unknown grpc channel_id '{cid}'"))?;
                        ch.push_command(GrpcServerCommand::Close {
                            status: oxium_netmock::GrpcStatus::Ok,
                            message: args["message"].as_str().map(str::to_owned),
                            trailers: Vec::new(),
                        });
                        Ok(vec![json!({
                            "type": "text",
                            "text": "{\"closed\":true}"
                        })])
                    }
                    "frames" => {
                        let limit = args["limit"]
                            .as_u64()
                            .map(|v| (v as usize).min(MAX_NETWORK_LIMIT))
                            .unwrap_or(50);
                        let all = sess.store().grpc_hub().captured_frames();
                        let total = all.len();
                        let frames: Vec<_> = all.into_iter().rev().take(limit).rev().collect();
                        Ok(vec![json!({
                            "type": "text",
                            "text": json_text(&json!({
                                "total_frames": total,
                                "frame_count": frames.len(),
                                "frames": frames,
                            }))?
                        })])
                    }
                    other => Err(format!("unknown oxium_grpc_control op '{other}'")),
                }
            }

            "oxium_record_control" => {
                let op = args["op"]
                    .as_str()
                    .ok_or_else(|| "missing 'op' parameter (start|stop|take)".to_owned())?;
                let sess = self.ensure_session().await?;
                match op {
                    "start" => {
                        sess.start_recording().await.map_err(|e| e.to_string())?;
                        Ok(vec![json!({
                            "type": "text",
                            "text": "{\"ok\":true,\"op\":\"start\"}"
                        })])
                    }
                    "stop" => {
                        let events = sess.stop_recording().await.map_err(|e| e.to_string())?;
                        Ok(vec![json!({
                            "type": "text",
                            "text": json_text(&json!({
                                "ok": true,
                                "op": "stop",
                                "count": events.len(),
                                "events": events,
                            }))?
                        })])
                    }
                    "take" => {
                        let events = sess.take_recorded_touches();
                        Ok(vec![json!({
                            "type": "text",
                            "text": json_text(&json!({
                                "ok": true,
                                "op": "take",
                                "count": events.len(),
                                "events": events,
                            }))?
                        })])
                    }
                    other => Err(format!("unsupported oxium_record_control op '{other}' (use start, stop, or take)")),
                }
            }

            other => Err(format!("unknown tool '{other}'")),
        }
    }

    async fn execute_single_act(&mut self, args: &Value) -> Result<Value, String> {
        let action = parse_tool_action(args)?;
        let selector = match &action {
            AtomicAction::PressBack if args["value"].as_str().is_none() => {
                Selector::test_id("__system_back__")
            }
            AtomicAction::GlobalAction { .. } if args["value"].as_str().is_none() => {
                Selector::test_id("__global_action__")
            }
            AtomicAction::PressKey { .. } | AtomicAction::PressKeyCombo { .. }
                if args["value"].as_str().is_none() =>
            {
                Selector::test_id("__device_key__")
            }
            AtomicAction::RotaryScroll { .. } if args["value"].as_str().is_none() => {
                Selector::test_id("__rotary_scroll__")
            }
            AtomicAction::TapAt { .. }
            | AtomicAction::LongPressAt { .. }
            | AtomicAction::SwipeAt { .. }
            | AtomicAction::MultiTouchGesture { .. }
            | AtomicAction::StylusTap { .. }
            | AtomicAction::HoverAt { .. }
                if args["value"].as_str().is_none() =>
            {
                Selector::test_id("__coordinate__")
            }
            AtomicAction::HideKeyboard if args["value"].as_str().is_none() => {
                Selector::test_id("__keyboard__")
            }
            _ => parse_tool_selector(args)?,
        };
        let timeout_ms = args["timeout_ms"].as_u64().map(|t| t.min(MAX_TIMEOUT_MS));
        let include_ui = args["include_ui"].as_str().unwrap_or("none");
        let detect_transition = is_navigation_gesture(&action);

        let (resp, mono_ms, post_landmark, post_arena) = {
            let sess = self.ensure_session().await?;
            let pre_arena = if detect_transition {
                sess.capture_arena().await.ok()
            } else {
                None
            };
            let mono_ms = sess.proxy().mono_ms();
            let resp = sess
                .act(selector.clone(), action.clone(), timeout_ms)
                .await
                .map_err(|e| e.to_string())?;
            let captured_post = if detect_transition || include_ui != "none" {
                sess.capture_arena().await.ok()
            } else {
                None
            };
            let post_landmark = if detect_transition {
                captured_post.as_ref().and_then(|post| {
                    pick_transition_landmark(pre_arena.as_ref(), post, &selector)
                })
            } else {
                None
            };
            (resp, mono_ms, post_landmark, captured_post)
        };

        let record = args["record"].as_bool().unwrap_or(true);
        if record {
            let (cx, cy) = resp.matched_bounds.map_or((0, 0), |b| b.center());
            self.push_verified_step(RecordedTouchEvent {
                mono_ms,
                x: cx,
                y: cy,
                action: action.clone(),
                selector: selector.clone(),
                post_landmark,
            });
        }

        let mut out = json!({
            "ok": resp.ok,
            "python_dsl": render_single_step_dsl(&selector, &action),
            "settled_frames": resp.settled_frames,
            "elapsed_ms": resp.elapsed_ms,
            "verified_step_count": self.verified_steps.len(),
        });
        if let Some(bounds) = resp.matched_bounds {
            out["matched_bounds"] = json!(bounds);
        }
        if include_ui != "none"
            && let Some(arena) = post_arena
        {
            let opts = UiDigestOptions {
                diff: include_ui == "diff",
                ..Default::default()
            };
            out["ui"] = self.build_and_cache_ui_digest(&arena, &opts);
        }
        Ok(out)
    }

    fn build_and_cache_ui_digest(&mut self, arena: &UiArenaSnapshot, opts: &UiDigestOptions) -> Value {
        let hash = format!("0x{:016x}", arena.structural_quiescence_hash());
        if opts.since_hash.as_deref() == Some(hash.as_str()) {
            return json!({
                "unchanged": true,
                "quiescence_hash": hash,
            });
        }
        let full_elements = build_semantic_elements(arena, opts);
        let digest = if opts.diff
            && let Some((prev_hash, prev_elems)) = &self.last_ui_digest_elements
        {
            if prev_hash == &hash && opts.text_contains.is_none() && !opts.only_interactive {
                json!({
                    "unchanged": true,
                    "quiescence_hash": hash,
                    "total_semantic_elements": full_elements.len(),
                })
            } else {
                build_diff_digest(arena, &hash, prev_elems, &full_elements, opts.limit)
            }
        } else {
            let total_matching = full_elements.len();
            let (elements, truncated) = apply_limit(full_elements.clone(), opts.limit);
            let mut d = json!({
                "active_package": arena.active_package(),
                "screen": [arena.screen_width, arena.screen_height],
                "quiescence_hash": hash,
                "total_arena_nodes": arena.nodes.len(),
                "semantic_elements": elements,
            });
            if truncated {
                d["truncated"] = json!(true);
                d["total_matching"] = json!(total_matching);
            }
            d
        };
        // Cache unfiltered full snapshot only when not filtered so future diffs stay accurate.
        if opts.text_contains.is_none() && !opts.only_interactive && opts.include_bounds {
            self.last_ui_digest_elements = Some((hash, full_elements));
        }
        digest
    }
}

#[derive(Debug, Default)]
struct UiDigestOptions {
    only_interactive: bool,
    text_contains: Option<String>,
    limit: Option<usize>,
    include_bounds: bool,
    since_hash: Option<String>,
    diff: bool,
}

impl UiDigestOptions {
    fn from_args(args: &Value) -> Self {
        Self {
            only_interactive: args["only_interactive"].as_bool().unwrap_or(false),
            text_contains: args["text_contains"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(|s| s.to_ascii_lowercase()),
            limit: args["limit"].as_u64().map(|v| v as usize),
            include_bounds: args["include_bounds"].as_bool().unwrap_or(true),
            since_hash: args["since_hash"].as_str().map(str::to_owned),
            diff: args["diff"].as_bool().unwrap_or(false),
        }
    }
}

#[derive(Debug)]
struct NetworkInspectOptions {
    summary_only: bool,
    url_contains: Option<String>,
    method: Option<String>,
    since_mono_ms: Option<u64>,
    limit: Option<usize>,
    max_body_bytes: usize,
    include_ws: bool,
}

impl Default for NetworkInspectOptions {
    fn default() -> Self {
        Self {
            summary_only: false,
            url_contains: None,
            method: None,
            since_mono_ms: None,
            limit: Some(50),
            max_body_bytes: 4096,
            include_ws: true,
        }
    }
}

impl NetworkInspectOptions {
    fn from_args(args: &Value) -> Self {
        Self {
            summary_only: args["summary_only"].as_bool().unwrap_or(false),
            url_contains: args["url_contains"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(|s| s.to_ascii_lowercase()),
            method: args["method"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(|s| s.to_ascii_uppercase()),
            since_mono_ms: args["since_mono_ms"].as_u64(),
            limit: match args.get("limit") {
                Some(Value::Number(n)) => n
                    .as_u64()
                    .map(|v| (v as usize).min(MAX_NETWORK_LIMIT))
                    .or(Some(50)),
                Some(Value::Null) | None => Some(50),
                _ => Some(50),
            },
            max_body_bytes: match args.get("max_body_bytes").and_then(Value::as_u64) {
                Some(0) => MAX_BODY_BYTES_CAP,
                Some(n) => (n as usize).min(MAX_BODY_BYTES_CAP),
                None => 4096,
            },
            include_ws: args["include_ws"].as_bool().unwrap_or(true),
        }
    }
}

fn json_text(value: &Value) -> Result<String, String> {
    serde_json::to_string(value).map_err(|e| format!("JSON serialization error: {e}"))
}

fn is_read_only_safe_tool(name: &str) -> bool {
    matches!(
        name,
        "oxium_session_connect"
            | "oxium_session_status"
            | "oxium_disconnect"
            | "oxium_inspect_ui"
            | "oxium_query_element"
            | "oxium_screenshot"
            | "oxium_network_inspect"
            | "oxium_list_devices"
            | "oxium_network_expect"
    )
}

/// Reads a single `\n`-terminated line up to `max_bytes`.
/// Returns:
/// - `Ok(None)` on EOF before any bytes were read.
/// - `Ok(Some(None))` when a line exceeded `max_bytes` (drains through the next `\n`).
/// - `Ok(Some(Some(line)))` on success.
async fn read_bounded_line<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    max_bytes: usize,
) -> std::io::Result<Option<Option<String>>> {
    let mut buf = Vec::new();
    let mut overflow = false;
    loop {
        let avail = reader.fill_buf().await?;
        if avail.is_empty() {
            if buf.is_empty() && !overflow {
                return Ok(None);
            }
            break;
        }
        if let Some(pos) = avail.iter().position(|&b| b == b'\n') {
            let chunk = &avail[..=pos];
            if !overflow && buf.len() + chunk.len() <= max_bytes {
                buf.extend_from_slice(chunk);
            } else {
                overflow = true;
            }
            let consume = pos + 1;
            reader.consume(consume);
            break;
        } else {
            let len = avail.len();
            if !overflow && buf.len() + len <= max_bytes {
                buf.extend_from_slice(avail);
            } else {
                overflow = true;
            }
            reader.consume(len);
        }
    }
    if overflow {
        return Ok(Some(None));
    }
    String::from_utf8(buf)
        .map(|s| Some(Some(s)))
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

fn resolve_host_path_with_root(
    root: Option<&Path>,
    raw: &str,
    allow_missing: bool,
) -> Result<PathBuf, String> {
    if raw.contains('\0') {
        return Err("path must not contain NUL bytes".to_owned());
    }
    let candidate = PathBuf::from(raw);
    let Some(root) = root else {
        return Ok(candidate);
    };
    let canon_root = std::fs::canonicalize(root)
        .map_err(|e| format!("failed to canonicalize workspace root '{}': {e}", root.display()))?;
    let joined = if candidate.is_absolute() {
        candidate
    } else {
        canon_root.join(candidate)
    };
    let resolved = if allow_missing {
        canonicalize_with_missing_tail(&joined)?
    } else {
        std::fs::canonicalize(&joined)
            .map_err(|e| format!("path '{}' cannot be accessed: {e}", raw))?
    };
    if !resolved.starts_with(&canon_root) {
        return Err(format!(
            "path '{}' escapes configured workspace root '{}'",
            raw,
            canon_root.display()
        ));
    }
    Ok(resolved)
}

fn canonicalize_with_missing_tail(path: &Path) -> Result<PathBuf, String> {
    if path.exists() {
        return std::fs::canonicalize(path)
            .map_err(|e| format!("path '{}' cannot be canonicalized: {e}", path.display()));
    }
    let mut missing = Vec::new();
    let mut cur = path;
    loop {
        if let Some(name) = cur.file_name() {
            missing.push(name.to_os_string());
        } else {
            return Err(format!("invalid path '{}'", path.display()));
        }
        let Some(parent) = cur.parent() else {
            return Err(format!(
                "cannot resolve existing ancestor for '{}'",
                path.display()
            ));
        };
        if parent.exists() {
            let mut base = std::fs::canonicalize(parent).map_err(|e| {
                format!(
                    "ancestor '{}' cannot be canonicalized: {e}",
                    parent.display()
                )
            })?;
            for part in missing.into_iter().rev() {
                if part == ".." {
                    base.pop();
                } else if part != "." {
                    base.push(part);
                }
            }
            return Ok(base);
        }
        cur = parent;
    }
}

fn is_sensitive_key(key: &str) -> bool {
    let normalized: String = key
        .chars()
        .filter(|c| *c != '_' && *c != '-')
        .flat_map(char::to_lowercase)
        .collect();
    SENSITIVE_BODY_KEYS
        .iter()
        .any(|s| normalized == *s || normalized.ends_with(s))
}

fn redact_sensitive_json_fields(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (k, v) in map.iter_mut() {
                if is_sensitive_key(k) {
                    *v = Value::String("[REDACTED]".to_owned());
                } else {
                    redact_sensitive_json_fields(v);
                }
            }
        }
        Value::Array(items) => {
            for item in items.iter_mut() {
                redact_sensitive_json_fields(item);
            }
        }
        _ => {}
    }
}

fn redact_kv_pairs(raw: &str) -> String {
    raw.split('&')
        .map(|pair| {
            if let Some((k, _v)) = pair.split_once('=')
                && is_sensitive_key(k)
            {
                format!("{k}=[REDACTED]")
            } else {
                pair.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("&")
}

fn redact_url_query(url: &str) -> String {
    if let Some((base, query)) = url.split_once('?') {
        format!("{base}?{}", redact_kv_pairs(query))
    } else {
        url.to_owned()
    }
}

fn redact_body_string(body: &str) -> String {
    if let Ok(mut parsed) = serde_json::from_str::<Value>(body) {
        redact_sensitive_json_fields(&mut parsed);
        return serde_json::to_string(&parsed).unwrap_or_else(|_| body.to_owned());
    }
    if body.contains('=') && !body.contains('\n') && !body.trim_start().starts_with('<') {
        return redact_kv_pairs(body);
    }
    body.to_owned()
}

fn truncate_body(body: &str, max_bytes: usize) -> (String, bool) {
    if max_bytes == 0 || body.len() <= max_bytes {
        return (body.to_owned(), false);
    }
    let mut end = max_bytes;
    while !body.is_char_boundary(end) {
        end -= 1;
    }
    (
        format!("{}...[truncated, {} bytes total]", &body[..end], body.len()),
        true,
    )
}

fn format_redacted_exchanges(
    exchanges: Vec<oxium_netmock::CapturedExchange>,
    redact_headers: &[String],
    opts: &NetworkInspectOptions,
) -> Vec<Value> {
    let redact: Vec<String> = redact_headers
        .iter()
        .map(|h| h.to_ascii_lowercase())
        .collect();

    let filtered: Vec<_> = exchanges
        .into_iter()
        .filter(|ex| {
            if let Some(since) = opts.since_mono_ms
                && ex.started_mono_ms < since
            {
                return false;
            }
            if let Some(ref m) = opts.method
                && !ex.method.eq_ignore_ascii_case(m)
            {
                return false;
            }
            if let Some(ref needle) = opts.url_contains {
                let url = format!("{}://{}{}", ex.scheme, ex.host, ex.path_and_query);
                if !url.to_ascii_lowercase().contains(needle) {
                    return false;
                }
            }
            true
        })
        .collect();

    let selected: Vec<_> = if let Some(limit) = opts.limit {
        filtered.into_iter().rev().take(limit).rev().collect()
    } else {
        filtered
    };

    selected
        .into_iter()
        .map(|ex| {
            let mut item = json!({
                "started_mono_ms": ex.started_mono_ms,
                "duration_ms": ex.duration_ms,
                "method": ex.method,
                "url": redact_url_query(&format!("{}://{}{}", ex.scheme, ex.host, ex.path_and_query)),
                "status": ex.response_status,
                "matched_stub_id": ex.matched_stub_id,
            });
            if !opts.summary_only {
                let safe_req_headers: std::collections::HashMap<String, String> = ex
                    .request_headers
                    .into_iter()
                    .map(|(k, v)| {
                        if redact.contains(&k.to_ascii_lowercase()) {
                            (k, "[REDACTED]".into())
                        } else {
                            (k, v)
                        }
                    })
                    .collect();
                item["request_headers"] = json!(safe_req_headers);
                let safe_req_body = redact_body_string(&ex.request_body);
                let (req_txt, req_trunc) = truncate_body(&safe_req_body, opts.max_body_bytes);
                item["request_body"] = json!(req_txt);
                if req_trunc {
                    item["request_body_truncated"] = json!(true);
                }
                let safe_resp_body = redact_body_string(&ex.response_body);
                let (resp_txt, resp_trunc) = truncate_body(&safe_resp_body, opts.max_body_bytes);
                item["response_body"] = json!(resp_txt);
                if resp_trunc {
                    item["response_body_truncated"] = json!(true);
                }
            }
            item
        })
        .collect()
}

fn apply_limit(items: Vec<Value>, limit: Option<usize>) -> (Vec<Value>, bool) {
    match limit {
        Some(max) if items.len() > max => (items.into_iter().take(max).collect(), true),
        _ => (items, false),
    }
}

fn build_diff_digest(
    arena: &UiArenaSnapshot,
    hash: &str,
    prev: &[Value],
    curr: &[Value],
    limit: Option<usize>,
) -> Value {
    let key_of = |v: &Value| {
        v["recommended_selector"]
            .as_str()
            .unwrap_or("")
            .to_owned()
    };
    let mut prev_map: std::collections::HashMap<String, &Value> = std::collections::HashMap::new();
    for p in prev {
        prev_map.insert(key_of(p), p);
    }
    let mut curr_keys = std::collections::HashSet::new();
    let mut added = Vec::new();
    let mut changed = Vec::new();
    for c in curr {
        let k = key_of(c);
        curr_keys.insert(k.clone());
        match prev_map.get(&k) {
            None => added.push(c.clone()),
            Some(old) if *old != c => changed.push(c.clone()),
            _ => {}
        }
    }
    let removed: Vec<Value> = prev
        .iter()
        .filter(|p| !curr_keys.contains(&key_of(p)))
        .map(|p| p["recommended_selector"].clone())
        .collect();

    let unchanged = added.is_empty() && changed.is_empty() && removed.is_empty();
    let (added_out, a_trunc) = apply_limit(added, limit);
    let (changed_out, c_trunc) = apply_limit(changed, limit);
    let (removed_out, r_trunc) = apply_limit(removed, limit);
    let mut d = json!({
        "active_package": arena.active_package(),
        "quiescence_hash": hash,
        "unchanged": unchanged,
        "diff": true,
        "total_semantic_elements": curr.len(),
        "added": added_out,
        "changed": changed_out,
        "removed": removed_out,
    });
    if a_trunc || c_trunc || r_trunc {
        d["truncated"] = json!(true);
    }
    d
}

fn build_semantic_elements(arena: &UiArenaSnapshot, opts: &UiDigestOptions) -> Vec<Value> {
    let mut elements = Vec::new();
    for (idx, node) in arena.nodes.iter().enumerate() {
        if !node.is_visible()
            || node.role_enum() == UiRole::Window
            || node.layer_enum() == WindowLayer::Keyboard
        {
            continue;
        }
        if arena
            .node_test_id(idx)
            .is_some_and(|tid| tid.starts_with("com.android.systemui:"))
        {
            continue;
        }
        let has_semantics = node.test_id_str != NONE_IDX
            || node.text_str != NONE_IDX
            || node.label_str != NONE_IDX
            || node.placeholder_str != NONE_IDX
            || node.is_clickable();
        if !has_semantics {
            continue;
        }
        if opts.only_interactive
            && !node.is_clickable()
            && !matches!(
                node.role_enum(),
                UiRole::Button | UiRole::TextInput | UiRole::Switch | UiRole::Checkbox
            )
        {
            continue;
        }
        let test_id = arena.node_test_id(idx);
        let text = arena.node_text(idx);
        let label = arena.node_label(idx);
        let placeholder = arena.node_placeholder(idx);
        if let Some(ref needle) = opts.text_contains {
            let matched = [test_id, text, label, placeholder]
                .into_iter()
                .flatten()
                .any(|s| s.to_ascii_lowercase().contains(needle));
            if !matched {
                continue;
            }
        }

        let synth = synthesize_resilient_selector(arena, idx);
        let mut elem = json!({
            "role": node.role_enum(),
            "recommended_selector": synth.to_python_expr("app"),
        });
        if let Some(v) = test_id {
            elem["test_id"] = json!(v);
        }
        if let Some(v) = text {
            elem["text"] = json!(v);
        }
        if let Some(v) = label {
            elem["label"] = json!(v);
        }
        if let Some(v) = placeholder {
            elem["placeholder"] = json!(v);
        }
        if node.is_clickable() {
            elem["clickable"] = json!(true);
        }
        if !node.is_enabled() {
            elem["enabled"] = json!(false);
        }
        if opts.include_bounds {
            elem["bounds"] = json!([node.bounds.x, node.bounds.y, node.bounds.w, node.bounds.h]);
        }
        if node.is_checked() {
            elem["checked"] = json!(true);
        }
        if node.is_focused() {
            elem["focused"] = json!(true);
        }
        if node.is_busy_loading() {
            elem["busy_loading"] = json!(true);
        }
        if node.is_web_content() {
            elem["web_content"] = json!(true);
        }
        elements.push(elem);
    }
    elements
}

/// Converts a raw `UiArenaSnapshot` into a compact, token-efficient semantic JSON summary
/// (~20x smaller than Appium XML), giving LLM agents exact ready-to-use Python selectors.
/// Null string fields and default booleans (`clickable: false`, `enabled: true`) are omitted.
pub fn build_compact_llm_ui_digest(arena: &UiArenaSnapshot) -> Value {
    let opts = UiDigestOptions {
        include_bounds: true,
        ..Default::default()
    };
    let elements = build_semantic_elements(arena, &opts);

    json!({
        "active_package": arena.active_package(),
        "screen": [arena.screen_width, arena.screen_height],
        "quiescence_hash": format!("0x{:016x}", arena.structural_quiescence_hash()),
        "total_arena_nodes": arena.nodes.len(),
        "semantic_elements": elements,
    })
}

fn parse_orientation(raw: &str) -> Result<DeviceOrientation, String> {
    match raw {
        "portrait" => Ok(DeviceOrientation::Portrait),
        "landscape_left" => Ok(DeviceOrientation::LandscapeLeft),
        "portrait_upside_down" => Ok(DeviceOrientation::PortraitUpsideDown),
        "landscape_right" => Ok(DeviceOrientation::LandscapeRight),
        other => Err(format!(
            "unsupported orientation '{other}' (expected portrait, landscape_left, portrait_upside_down, or landscape_right)"
        )),
    }
}

fn parse_ime_action(raw: &str) -> Result<ImeAction, String> {
    match raw.to_ascii_lowercase().as_str() {
        "done" => Ok(ImeAction::Done),
        "search" => Ok(ImeAction::Search),
        "next" => Ok(ImeAction::Next),
        "send" => Ok(ImeAction::Send),
        "go" => Ok(ImeAction::Go),
        other => Err(format!(
            "unsupported ime_action '{other}' (expected done, search, next, send, or go)"
        )),
    }
}

fn parse_selector_with_prefix(args: &Value, by_key: &str, value_key: &str, role_text_key: &str) -> Result<Selector, String> {
    let by = args[by_key].as_str().unwrap_or("test_id");
    let value = args[value_key]
        .as_str()
        .ok_or_else(|| format!("missing selector '{value_key}' string"))?;

    match by {
        "id" | "test_id" => Ok(Selector::test_id(value)),
        "text" => Ok(Selector::text(value)),
        "text_contains" => Ok(Selector::text_contains(value)),
        "label" => Ok(Selector::label(value)),
        "placeholder" => Ok(Selector::placeholder(value)),
        "role" => {
            let role = match value.to_ascii_lowercase().as_str() {
                "button" => UiRole::Button,
                "text" => UiRole::Text,
                "text_input" | "input" => UiRole::TextInput,
                "image" => UiRole::Image,
                "scroll_view" | "scrollview" => UiRole::ScrollView,
                "switch" => UiRole::Switch,
                "checkbox" => UiRole::Checkbox,
                "list" => UiRole::List,
                "list_item" | "listitem" => UiRole::ListItem,
                "dialog" => UiRole::Dialog,
                "alert" => UiRole::Alert,
                "window" => UiRole::Window,
                "keyboard" => UiRole::Keyboard,
                "view" => UiRole::View,
                "unknown" => UiRole::Unknown,
                other => {
                    return Err(format!(
                        "unsupported role '{other}' (expected button, text, text_input, image, scroll_view, switch, checkbox, list, list_item, dialog, alert, view, window, or keyboard)"
                    ));
                }
            };
            if let Some(txt) = args[role_text_key].as_str() {
                Ok(Selector::role(role).and(Selector::text(txt)))
            } else {
                Ok(Selector::role(role))
            }
        }
        other => Err(format!(
            "unsupported selector '{by_key}': '{other}' (use test_id, text, text_contains, label, placeholder, or role)"
        )),
    }
}

fn parse_tool_selector(args: &Value) -> Result<Selector, String> {
    parse_selector_with_prefix(args, "by", "value", "role_text")
}

fn parse_tool_action(args: &Value) -> Result<AtomicAction, String> {
    let action = args["action"].as_str().unwrap_or("tap");
    match action {
        "tap" => Ok(AtomicAction::Tap),
        "double_tap" => Ok(AtomicAction::DoubleTap),
        "press_back" => Ok(AtomicAction::PressBack),
        "press_key" => {
            let raw_key = args["key"]
                .as_str()
                .ok_or_else(|| "press_key requires 'key' argument (e.g. dpad_down, dpad_center, home, stem_primary, wakeup)".to_owned())?;
            let key = oxium_protocol::rpc::DeviceKey::from_snake_case(raw_key)
                .ok_or_else(|| format!("unsupported device key '{raw_key}'"))?;
            let duration_ms = match args["duration_ms"].as_u64() {
                Some(ms) => Some(u32::try_from(ms).map_err(|_| "press_key 'duration_ms' must fit in u32".to_owned())?),
                None => None,
            };
            Ok(AtomicAction::PressKey { key, duration_ms })
        }
        "focus_with_dpad" => {
            let raw_key = args["key"].as_str().unwrap_or("dpad_down");
            let key = oxium_protocol::rpc::DeviceKey::from_snake_case(raw_key)
                .ok_or_else(|| format!("unsupported device key '{raw_key}'"))?;
            let max_steps = args["max_steps"].as_u64().unwrap_or(15).min(u8::MAX as u64) as u8;
            Ok(AtomicAction::FocusWithDpad { key, max_steps })
        }
        "rotary_scroll" => {
            let delta = args["delta"]
                .as_i64()
                .ok_or_else(|| "rotary_scroll requires integer 'delta' argument".to_owned())?;
            let delta = i16::try_from(delta)
                .map_err(|_| "rotary_scroll 'delta' must fit in i16".to_owned())?;
            Ok(AtomicAction::RotaryScroll { delta })
        }
        "scroll_until_visible" => Ok(AtomicAction::ScrollUntilVisible {
            max_swipes: args["max_swipes"].as_u64().unwrap_or(5) as u8,
            dx: args["dx"].as_i64().unwrap_or(0) as i16,
            // `0` when omitted lets the Android daemon compute a screen-relative watch/phone default.
            dy: args["dy"].as_i64().unwrap_or(0) as i16,
            duration_ms: args["duration_ms"].as_u64().unwrap_or(250) as u32,
        }),
        "long_press" => Ok(AtomicAction::LongPress {
            duration_ms: args["duration_ms"].as_u64().unwrap_or(600) as u32,
        }),
        "type_text" => {
            let text = args["text"]
                .as_str()
                .ok_or_else(|| "type_text requires 'text' argument".to_owned())?;
            let ime_action = match args["ime_action"].as_str() {
                Some(raw) => Some(parse_ime_action(raw)?),
                None => None,
            };
            Ok(AtomicAction::TypeText {
                text: text.to_owned(),
                clear_first: args["clear_first"].as_bool().unwrap_or(true),
                ime_action,
            })
        }
        "pinch" => {
            let scale = args["scale"].as_f64().unwrap_or(2.0);
            let scale_percent = (scale * 100.0).round().clamp(1.0, 1000.0) as u16;
            Ok(AtomicAction::Pinch {
                scale_percent,
                duration_ms: args["duration_ms"].as_u64().unwrap_or(300) as u32,
            })
        }
        "drag_to" => {
            let target = parse_selector_with_prefix(
                args,
                "target_by",
                "target_value",
                "target_role_text",
            )?;
            Ok(AtomicAction::DragTo {
                target,
                duration_ms: args["duration_ms"].as_u64().unwrap_or(400) as u32,
            })
        }
        "set_value" => {
            let val = args["set_value"]
                .as_str()
                .or_else(|| args["text"].as_str())
                .ok_or_else(|| "set_value requires 'set_value' (or 'text') argument".to_owned())?;
            Ok(AtomicAction::SetValue {
                value: val.to_owned(),
            })
        }
        "tap_at" => {
            let x = args["x"]
                .as_i64()
                .ok_or_else(|| "tap_at requires integer 'x'".to_owned())?;
            let y = args["y"]
                .as_i64()
                .ok_or_else(|| "tap_at requires integer 'y'".to_owned())?;
            let x = i16::try_from(x).map_err(|_| "tap_at 'x' must fit in i16".to_owned())?;
            let y = i16::try_from(y).map_err(|_| "tap_at 'y' must fit in i16".to_owned())?;
            Ok(AtomicAction::TapAt { x, y })
        }
        "long_press_at" => {
            let x = args["x"]
                .as_i64()
                .ok_or_else(|| "long_press_at requires integer 'x'".to_owned())?;
            let y = args["y"]
                .as_i64()
                .ok_or_else(|| "long_press_at requires integer 'y'".to_owned())?;
            let x =
                i16::try_from(x).map_err(|_| "long_press_at 'x' must fit in i16".to_owned())?;
            let y =
                i16::try_from(y).map_err(|_| "long_press_at 'y' must fit in i16".to_owned())?;
            Ok(AtomicAction::LongPressAt {
                x,
                y,
                duration_ms: args["duration_ms"].as_u64().unwrap_or(600) as u32,
            })
        }
        "swipe_at" => {
            let x1 = args["x1"]
                .as_i64()
                .ok_or_else(|| "swipe_at requires integer 'x1'".to_owned())?;
            let y1 = args["y1"]
                .as_i64()
                .ok_or_else(|| "swipe_at requires integer 'y1'".to_owned())?;
            let x2 = args["x2"]
                .as_i64()
                .ok_or_else(|| "swipe_at requires integer 'x2'".to_owned())?;
            let y2 = args["y2"]
                .as_i64()
                .ok_or_else(|| "swipe_at requires integer 'y2'".to_owned())?;
            let x1 = i16::try_from(x1).map_err(|_| "swipe_at 'x1' must fit in i16".to_owned())?;
            let y1 = i16::try_from(y1).map_err(|_| "swipe_at 'y1' must fit in i16".to_owned())?;
            let x2 = i16::try_from(x2).map_err(|_| "swipe_at 'x2' must fit in i16".to_owned())?;
            let y2 = i16::try_from(y2).map_err(|_| "swipe_at 'y2' must fit in i16".to_owned())?;
            Ok(AtomicAction::SwipeAt {
                x1,
                y1,
                x2,
                y2,
                duration_ms: args["duration_ms"].as_u64().unwrap_or(250) as u32,
            })
        }
        "hide_keyboard" => Ok(AtomicAction::HideKeyboard),
        "global_action" => {
            let raw = args["global_action"]
                .as_str()
                .or_else(|| args["value"].as_str())
                .ok_or_else(|| "global_action requires 'global_action' (or 'value')".to_owned())?;
            let action = GlobalActionKind::from_name(raw)
                .ok_or_else(|| format!("unsupported global_action '{raw}'"))?;
            Ok(AtomicAction::GlobalAction { action })
        }
        "press_key_combo" => {
            let raw_key = args["key"]
                .as_str()
                .ok_or_else(|| "press_key_combo requires 'key'".to_owned())?;
            let key = oxium_protocol::rpc::DeviceKey::from_snake_case(raw_key)
                .ok_or_else(|| format!("unsupported device key '{raw_key}'"))?;
            let meta_state = args["meta_state"]
                .as_u64()
                .ok_or_else(|| "press_key_combo requires integer 'meta_state'".to_owned())?;
            let meta_state = u32::try_from(meta_state)
                .map_err(|_| "press_key_combo 'meta_state' must fit in u32".to_owned())?;
            let duration_ms = match args["duration_ms"].as_u64() {
                Some(ms) => Some(
                    u32::try_from(ms)
                        .map_err(|_| "press_key_combo 'duration_ms' must fit in u32".to_owned())?,
                ),
                None => None,
            };
            Ok(AtomicAction::PressKeyCombo {
                key,
                meta_state,
                duration_ms,
            })
        }
        "multi_touch_gesture" => {
            let strokes: Vec<PointerGestureStroke> =
                serde_json::from_value(args["strokes"].clone())
                    .map_err(|e| format!("multi_touch_gesture requires valid 'strokes': {e}"))?;
            if strokes.is_empty() || strokes.len() > MAX_GESTURE_STROKES {
                return Err(format!(
                    "multi_touch_gesture 'strokes' count must be in 1..={MAX_GESTURE_STROKES}"
                ));
            }
            if strokes.iter().any(|s| s.points.is_empty() || s.points.len() > MAX_GESTURE_POINTS_PER_STROKE) {
                return Err(format!(
                    "each stroke must contain 1..={MAX_GESTURE_POINTS_PER_STROKE} points"
                ));
            }
            Ok(AtomicAction::MultiTouchGesture { strokes })
        }
        "stylus_tap" => {
            let x = args["x"]
                .as_i64()
                .ok_or_else(|| "stylus_tap requires integer 'x'".to_owned())?;
            let y = args["y"]
                .as_i64()
                .ok_or_else(|| "stylus_tap requires integer 'y'".to_owned())?;
            let x = i16::try_from(x).map_err(|_| "stylus_tap 'x' must fit in i16".to_owned())?;
            let y = i16::try_from(y).map_err(|_| "stylus_tap 'y' must fit in i16".to_owned())?;
            let pressure_percent = args["pressure_percent"]
                .as_u64()
                .map(|p| p.min(100) as u8);
            Ok(AtomicAction::StylusTap {
                x,
                y,
                pressure_percent,
            })
        }
        "hover_at" => {
            let x = args["x"]
                .as_i64()
                .ok_or_else(|| "hover_at requires integer 'x'".to_owned())?;
            let y = args["y"]
                .as_i64()
                .ok_or_else(|| "hover_at requires integer 'y'".to_owned())?;
            let x = i16::try_from(x).map_err(|_| "hover_at 'x' must fit in i16".to_owned())?;
            let y = i16::try_from(y).map_err(|_| "hover_at 'y' must fit in i16".to_owned())?;
            Ok(AtomicAction::HoverAt { x, y })
        }
        "set_selection" => {
            let start = args["start"]
                .as_i64()
                .ok_or_else(|| "set_selection requires integer 'start'".to_owned())?;
            let end = args["end"]
                .as_i64()
                .ok_or_else(|| "set_selection requires integer 'end'".to_owned())?;
            let start =
                i32::try_from(start).map_err(|_| "set_selection 'start' must fit in i32".to_owned())?;
            let end =
                i32::try_from(end).map_err(|_| "set_selection 'end' must fit in i32".to_owned())?;
            Ok(AtomicAction::SetSelection { start, end })
        }
        "clipboard_action" => {
            let raw = args["clipboard_op"]
                .as_str()
                .or_else(|| args["text"].as_str())
                .ok_or_else(|| "clipboard_action requires 'clipboard_op' (copy|cut|paste)".to_owned())?;
            let action = match raw {
                "copy" => ClipboardActionKind::Copy,
                "cut" => ClipboardActionKind::Cut,
                "paste" => ClipboardActionKind::Paste,
                other => return Err(format!("unsupported clipboard_op '{other}'")),
            };
            Ok(AtomicAction::ClipboardAction { action })
        }
        "node_action" => {
            let raw = args["node_op"]
                .as_str()
                .or_else(|| args["text"].as_str())
                .ok_or_else(|| {
                    "node_action requires 'node_op' (expand|collapse|dismiss|select|scroll_forward|scroll_backward)".to_owned()
                })?;
            let action = match raw {
                "expand" => NodeActionKind::Expand,
                "collapse" => NodeActionKind::Collapse,
                "dismiss" => NodeActionKind::Dismiss,
                "select" => NodeActionKind::Select,
                "scroll_forward" => NodeActionKind::ScrollForward,
                "scroll_backward" => NodeActionKind::ScrollBackward,
                other => return Err(format!("unsupported node_op '{other}'")),
            };
            Ok(AtomicAction::NodeAction { action })
        }
        "custom_action" => {
            let label = args["action_label"]
                .as_str()
                .or_else(|| args["text"].as_str())
                .ok_or_else(|| "custom_action requires 'action_label' (or 'text')".to_owned())?;
            Ok(AtomicAction::CustomAction {
                action_label: label.to_owned(),
            })
        }
        "clear_text" => Ok(AtomicAction::ClearText),
        "swipe" => Ok(AtomicAction::Swipe {
            dx: args["dx"].as_i64().unwrap_or(0) as i16,
            dy: args["dy"].as_i64().unwrap_or(-400) as i16,
            duration_ms: args["duration_ms"].as_u64().unwrap_or(250) as u32,
        }),
        "assert_visible" | "expect_visible" => Ok(AtomicAction::Expect {
            condition: ExpectCondition::ToBeVisible,
        }),
        "assert_not_visible" | "expect_not_visible" => Ok(AtomicAction::Expect {
            condition: ExpectCondition::NotToBeVisible,
        }),
        "expect_enabled" => Ok(AtomicAction::Expect {
            condition: ExpectCondition::ToBeEnabled,
        }),
        "expect_disabled" => Ok(AtomicAction::Expect {
            condition: ExpectCondition::ToBeDisabled,
        }),
        "expect_checked" => Ok(AtomicAction::Expect {
            condition: ExpectCondition::ToBeChecked,
        }),
        "expect_not_checked" | "expect_unchecked" => Ok(AtomicAction::Expect {
            condition: ExpectCondition::NotToBeChecked,
        }),
        "expect_focused" => Ok(AtomicAction::Expect {
            condition: ExpectCondition::ToBeFocused,
        }),
        "expect_have_text" => {
            let expected = args["text"]
                .as_str()
                .ok_or_else(|| "expect_have_text requires 'text'".to_owned())?
                .to_owned();
            Ok(AtomicAction::Expect {
                condition: ExpectCondition::ToHaveText { expected },
            })
        }
        "expect_contain_text" => {
            let substring = args["text"]
                .as_str()
                .ok_or_else(|| "expect_contain_text requires 'text'".to_owned())?
                .to_owned();
            Ok(AtomicAction::Expect {
                condition: ExpectCondition::ToContainText { substring },
            })
        }
        "expect_match_text" => {
            let pattern = args["pattern"]
                .as_str()
                .or_else(|| args["text"].as_str())
                .ok_or_else(|| "expect_match_text requires 'pattern' (or 'text')".to_owned())?
                .to_owned();
            Ok(AtomicAction::Expect {
                condition: ExpectCondition::ToMatchText { pattern },
            })
        }
        "expect_have_count" => {
            let count = args["count"]
                .as_u64()
                .ok_or_else(|| "expect_have_count requires integer 'count'".to_owned())?
                as usize;
            Ok(AtomicAction::Expect {
                condition: ExpectCondition::ToHaveCount { count },
            })
        }
        other => Err(format!("unsupported action '{other}'")),
    }
}

fn render_single_step_dsl(selector: &Selector, action: &AtomicAction) -> String {
    let base = selector.to_python_expr("app");
    match action {
        AtomicAction::Tap => format!("{base}.tap()"),
        AtomicAction::DoubleTap => format!("{base}.double_tap()"),
        AtomicAction::PressBack => "app.press_back()".to_owned(),
        AtomicAction::PressKey {
            key,
            duration_ms: Some(ms),
        } => format!("app.press_key({:?}, duration_ms={ms})", key.as_snake_case()),
        AtomicAction::PressKey { key, .. } => format!("app.press_key({:?})", key.as_snake_case()),
        AtomicAction::RotaryScroll { delta } => format!("app.rotary_scroll({delta})"),
        AtomicAction::FocusWithDpad { key, max_steps } => format!(
            "{base}.focus_with_dpad(key={:?}, max_steps={max_steps})",
            key.as_snake_case()
        ),
        AtomicAction::ScrollUntilVisible {
            max_swipes,
            dx,
            dy,
            duration_ms,
        } => format!("{base}.scroll_until_visible(max_swipes={max_swipes}, dx={dx}, dy={dy}, duration_ms={duration_ms})"),
        AtomicAction::TypeText { text, clear_first, .. } => {
            let py_bool = if *clear_first { "True" } else { "False" };
            format!("{base}.type_text({text:?}, clear_first={py_bool})")
        }
        AtomicAction::Pinch {
            scale_percent,
            duration_ms,
        } => format!(
            "{base}.pinch(scale={}, duration_ms={duration_ms})",
            (*scale_percent as f32) / 100.0
        ),
        AtomicAction::DragTo {
            target,
            duration_ms,
        } => format!(
            "{base}.drag_to({}, duration_ms={duration_ms})",
            target.to_python_expr("app")
        ),
        AtomicAction::SetValue { value } => format!("{base}.set_value({value:?})"),
        AtomicAction::TapAt { x, y } => format!("app.tap_at({x}, {y})"),
        AtomicAction::LongPressAt { x, y, duration_ms } => {
            format!("app.long_press_at({x}, {y}, duration_ms={duration_ms})")
        }
        AtomicAction::SwipeAt {
            x1,
            y1,
            x2,
            y2,
            duration_ms,
        } => format!("app.swipe_at({x1}, {y1}, {x2}, {y2}, duration_ms={duration_ms})"),
        AtomicAction::HideKeyboard => "app.hide_keyboard()".to_owned(),
        AtomicAction::ClearText => format!("{base}.clear_text()"),
        AtomicAction::AssertVisible => format!("expect({base}).to_be_visible()"),
        AtomicAction::AssertNotVisible => format!("expect({base}).not_to_be_visible()"),
        AtomicAction::Expect { condition } => match condition {
            ExpectCondition::ToBeVisible => format!("expect({base}).to_be_visible()"),
            ExpectCondition::NotToBeVisible => format!("expect({base}).not_to_be_visible()"),
            ExpectCondition::ToBeEnabled => format!("expect({base}).to_be_enabled()"),
            ExpectCondition::ToBeDisabled => format!("expect({base}).to_be_disabled()"),
            ExpectCondition::ToBeChecked => format!("expect({base}).to_be_checked()"),
            ExpectCondition::NotToBeChecked => format!("expect({base}).not_to_be_checked()"),
            ExpectCondition::ToBeFocused => format!("expect({base}).to_be_focused()"),
            ExpectCondition::ToHaveText { expected } => {
                format!("expect({base}).to_have_text({expected:?})")
            }
            ExpectCondition::ToContainText { substring } => {
                format!("expect({base}).to_contain_text({substring:?})")
            }
            ExpectCondition::ToMatchText { pattern } => {
                format!("expect({base}).to_match_text({pattern:?})")
            }
            ExpectCondition::ToHaveCount { count } => {
                format!("expect({base}).to_have_count({count})")
            }
        },
        AtomicAction::LongPress { duration_ms } => {
            format!("{base}.long_press(duration_ms={duration_ms})")
        }
        AtomicAction::Swipe {
            dx,
            dy,
            duration_ms,
        } => format!("{base}.swipe(dx={dx}, dy={dy}, duration_ms={duration_ms})"),
        AtomicAction::GlobalAction { action } => {
            format!("app.perform_global_action({:?})", action.as_snake_case())
        }
        AtomicAction::PressKeyCombo {
            key,
            meta_state,
            duration_ms: Some(ms),
        } => format!(
            "app.press_key_combo({:?}, {meta_state}, duration_ms={ms})",
            key.as_snake_case()
        ),
        AtomicAction::PressKeyCombo {
            key,
            meta_state,
            duration_ms: None,
        } => format!(
            "app.press_key_combo({:?}, {meta_state})",
            key.as_snake_case()
        ),
        AtomicAction::MultiTouchGesture { .. } => {
            "app.multi_touch_gesture(...)".to_owned()
        }
        AtomicAction::StylusTap { x, y, .. } => format!("app.stylus_tap({x}, {y})"),
        AtomicAction::HoverAt { x, y } => format!("app.hover_at({x}, {y})"),
        AtomicAction::SetSelection { start, end } => {
            format!("{base}.set_selection({start}, {end})")
        }
        AtomicAction::ClipboardAction { action } => {
            let method = match action {
                ClipboardActionKind::Copy => "copy",
                ClipboardActionKind::Cut => "cut",
                ClipboardActionKind::Paste => "paste",
            };
            format!("{base}.{method}()")
        }
        AtomicAction::NodeAction { action } => {
            let method = match action {
                NodeActionKind::Expand => "expand",
                NodeActionKind::Collapse => "collapse",
                NodeActionKind::Dismiss => "dismiss",
                NodeActionKind::Select => "select",
                NodeActionKind::ScrollForward => "scroll_forward",
                NodeActionKind::ScrollBackward => "scroll_backward",
            };
            format!("{base}.{method}()")
        }
        AtomicAction::CustomAction { action_label } => {
            format!("{base}.custom_action({action_label:?})")
        }
    }
}

fn is_navigation_gesture(action: &AtomicAction) -> bool {
    matches!(
        action,
        AtomicAction::Tap
            | AtomicAction::DoubleTap
            | AtomicAction::LongPress { .. }
            | AtomicAction::Swipe { .. }
            | AtomicAction::DragTo { .. }
            | AtomicAction::TapAt { .. }
            | AtomicAction::LongPressAt { .. }
            | AtomicAction::SwipeAt { .. }
            | AtomicAction::PressBack
            | AtomicAction::PressKey { .. }
            | AtomicAction::RotaryScroll { .. }
            | AtomicAction::FocusWithDpad { .. }
    )
}

fn pick_transition_landmark(
    pre_arena: Option<&UiArenaSnapshot>,
    post_arena: &UiArenaSnapshot,
    acted_on: &Selector,
) -> Option<Selector> {
    // First pass: check newly-appeared unique `test_id` landmarks (excluding generic Android root wrappers)
    for idx in 0..post_arena.nodes.len() {
        let node = &post_arena.nodes[idx];
        if !node.is_visible()
            || node.role_enum() == UiRole::Window
            || node.layer_enum() == WindowLayer::Keyboard
        {
            continue;
        }
        if let Some(tid) = post_arena.node_test_id(idx) {
            if tid.starts_with("com.android.systemui:")
                || tid == "android:id/content"
                || tid.ends_with(":id/action_bar_root")
            {
                continue;
            }
            let short = tid.rsplit_once(":id/").map_or(tid, |(_, s)| s);
            let candidate = Selector::test_id(short);
            if &candidate == acted_on {
                continue;
            }
            if candidate.resolve(post_arena).len() == 1
                && pre_arena.is_none_or(|pre| candidate.resolve(pre).is_empty())
            {
                return Some(candidate);
            }
        }
    }
    // Second pass: check newly-appeared unique `label` landmarks (common in React Native `accessibilityLabel`)
    for idx in 0..post_arena.nodes.len() {
        let node = &post_arena.nodes[idx];
        if !node.is_visible()
            || node.role_enum() == UiRole::Window
            || node.layer_enum() == WindowLayer::Keyboard
        {
            continue;
        }
        if let Some(lbl) = post_arena.node_label(idx) {
            let candidate = Selector::label(lbl);
            if &candidate == acted_on {
                continue;
            }
            if candidate.resolve(post_arena).len() == 1
                && pre_arena.is_none_or(|pre| candidate.resolve(pre).is_empty())
            {
                return Some(candidate);
            }
        }
    }
    None
}

fn mcp_tool_schemas_for_options(profile: McpProfile, read_only: bool) -> Vec<Value> {
    mcp_tool_schemas()
        .into_iter()
        .filter(|t| {
            t["name"]
                .as_str()
                .is_some_and(|name| profile.allows_tool(name) && (!read_only || is_read_only_safe_tool(name)))
        })
        .collect()
}

fn mcp_tool_schemas() -> Vec<Value> {
    vec![
        json!({
            "name": "oxium_session_status",
            "description": "Report current session connection status, device metadata, network mode, profile, read-only state, and recorded step count without modifying state.",
            "annotations": {
                "title": "Session Status",
                "readOnlyHint": true,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": false
            },
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "oxium_disconnect",
            "description": "Disconnect the active mobile session and clear recorded steps and cached UI snapshots.",
            "annotations": {
                "title": "Disconnect Session",
                "readOnlyHint": false,
                "destructiveHint": true,
                "idempotentHint": true,
                "openWorldHint": false
            },
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "oxium_session_connect",
            "description": "Connect Oxium to a mobile runtime ('virtual', 'android', or 'ios') and start its isolated MITM WireMock proxy.",
            "annotations": {
                "title": "Connect Session",
                "readOnlyHint": false,
                "destructiveHint": true,
                "idempotentHint": false,
                "openWorldHint": true
            },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "target": { "type": "string", "enum": ["virtual", "android", "ios"], "default": "virtual" },
                    "device": { "type": "string", "description": "Optional Android ADB serial or iOS daemon host:port" },
                    "abstract_socket": { "type": "string", "description": "Optional Android abstract socket name (default: 'oxium_agent')" },
                    "network_mode": { "type": "string", "enum": ["hybrid", "hermetic", "passthrough"] },
                    "config_path": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "oxium_inspect_ui",
            "description": "Capture the binary FlatUiNode arena and return compact semantic UI elements with recommended `app.*` selectors. Null strings and default booleans (`clickable: false`, `enabled: true`) are omitted.",
            "annotations": {
                "title": "Inspect UI",
                "readOnlyHint": true,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "only_interactive": { "type": "boolean", "default": false, "description": "Only return clickable/input/toggle elements" },
                    "text_contains": { "type": "string", "description": "Case-insensitive filter across test_id, text, label, placeholder" },
                    "limit": { "type": "integer", "description": "Maximum elements to return" },
                    "include_bounds": { "type": "boolean", "default": true, "description": "Set false to omit [x,y,w,h] bounds" },
                    "since_hash": { "type": "string", "description": "Return {unchanged:true} if matching current quiescence_hash" },
                    "diff": { "type": "boolean", "default": false, "description": "Return only added/changed/removed elements since last snapshot" },
                    "display_id": { "type": "integer", "description": "Optional display ID for multi-display / foldable / external display capture" }
                }
            }
        }),
        json!({
            "name": "oxium_screenshot",
            "description": "Capture a live PNG screenshot from the mobile device as multimodal image/png content.",
            "annotations": {
                "title": "Capture Screenshot",
                "readOnlyHint": true,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": false
            },
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "oxium_act",
            "description": "Execute a deterministic, 3-frame quiescence-gated mobile UI action and append it to the verified spec draft.",
            "annotations": {
                "title": "Perform UI Action",
                "readOnlyHint": false,
                "destructiveHint": true,
                "idempotentHint": false,
                "openWorldHint": true
            },
            "inputSchema": {
                "type": "object",
                "required": ["action"],
                "properties": {
                    "by": { "type": "string", "enum": ["id", "test_id", "text", "text_contains", "label", "placeholder", "role"] },
                    "value": { "type": "string", "description": "Selector value (e.g. testID 'login_submit_btn', text 'Sign In', or role 'button'; optional for 'press_back', 'press_key', 'rotary_scroll')" },
                    "role_text": { "type": "string", "description": "Optional text filter when `by == 'role'`" },
                    "action": {
                        "type": "string",
                        "enum": [
                            "tap", "double_tap", "type_text", "clear_text", "long_press", "swipe",
                            "scroll_until_visible", "pinch", "drag_to", "set_value",
                            "tap_at", "long_press_at", "swipe_at", "hide_keyboard",
                            "press_back", "press_key", "press_key_combo", "rotary_scroll", "focus_with_dpad",
                            "global_action", "multi_touch_gesture", "stylus_tap", "hover_at",
                            "set_selection", "clipboard_action", "node_action", "custom_action",
                            "expect_visible", "expect_not_visible", "expect_enabled",
                            "expect_disabled", "expect_checked", "expect_unchecked",
                            "expect_focused", "expect_have_text", "expect_contain_text",
                            "expect_match_text", "expect_have_count"
                        ]
                    },
                    "global_action": { "type": "string", "description": "Global accessibility action name for global_action (back, home, recents, notifications, quick_settings, power_dialog, toggle_split_screen, lock_screen, take_screenshot, dismiss_notification_shade)" },
                    "meta_state": { "type": "integer", "description": "Android KeyEvent metaState bitmask for press_key_combo (e.g. 4096 = META_CTRL_ON)" },
                    "strokes": { "type": "array", "description": "Finger strokes array for multi_touch_gesture ([{points:[{x,y,t_ms}]}])", "items": { "type": "object" } },
                    "pressure_percent": { "type": "integer", "description": "Stylus pressure 1..=100 for stylus_tap" },
                    "start": { "type": "integer", "description": "Selection start index for set_selection" },
                    "end": { "type": "integer", "description": "Selection end index for set_selection" },
                    "clipboard_op": { "type": "string", "enum": ["copy", "cut", "paste"], "description": "Node clipboard operation for clipboard_action" },
                    "node_op": { "type": "string", "enum": ["expand", "collapse", "dismiss", "select", "scroll_forward", "scroll_backward"], "description": "AccessibilityNodeInfo action for node_action" },
                    "action_label": { "type": "string", "description": "Custom AccessibilityAction label or numeric ID for custom_action" },
                    "key": { "type": "string", "description": "Device key for press_key/focus_with_dpad (e.g. dpad_down, dpad_center, home, back, enter, stem_primary, wakeup)" },
                    "delta": { "type": "integer", "description": "Signed rotary crown/bezel scroll delta using Android AXIS_SCROLL polarity (>0 scrolls up / toward top, <0 scrolls down / toward bottom)" },
                    "max_steps": { "type": "integer", "description": "Maximum D-pad presses for focus_with_dpad (default 15)" },
                    "text": { "type": "string", "description": "Text to enter or assert" },
                    "ime_action": { "type": "string", "enum": ["done", "search", "next", "send", "go"], "description": "Optional IME action submitted after type_text" },
                    "scale": { "type": "number", "description": "Pinch zoom scale multiplier for pinch (e.g. 2.0 zoom in, 0.5 zoom out)" },
                    "target_by": { "type": "string", "enum": ["id", "test_id", "text", "text_contains", "label", "placeholder", "role"], "description": "Destination selector strategy for drag_to" },
                    "target_value": { "type": "string", "description": "Destination selector value for drag_to" },
                    "target_role_text": { "type": "string", "description": "Optional destination text filter when target_by == 'role'" },
                    "set_value": { "type": "string", "description": "Native slider/stepper/picker value string for set_value" },
                    "x": { "type": "integer", "description": "Screen X coordinate in px for tap_at / long_press_at" },
                    "y": { "type": "integer", "description": "Screen Y coordinate in px for tap_at / long_press_at" },
                    "x1": { "type": "integer", "description": "Start X coordinate in px for swipe_at" },
                    "y1": { "type": "integer", "description": "Start Y coordinate in px for swipe_at" },
                    "x2": { "type": "integer", "description": "End X coordinate in px for swipe_at" },
                    "y2": { "type": "integer", "description": "End Y coordinate in px for swipe_at" },
                    "pattern": { "type": "string", "description": "Regex pattern for expect_match_text" },
                    "count": { "type": "integer", "description": "Expected element count for expect_have_count" },
                    "clear_first": { "type": "boolean", "default": true },
                    "dx": { "type": "integer", "description": "Horizontal swipe delta in px for swipe / scroll_until_visible" },
                    "dy": { "type": "integer", "description": "Vertical swipe delta in px for swipe / scroll_until_visible" },
                    "duration_ms": { "type": "integer", "description": "Gesture duration in ms for long_press / swipe / scroll_until_visible / pinch / drag_to / long_press_at / swipe_at" },
                    "max_swipes": { "type": "integer", "description": "Maximum swipe iterations for scroll_until_visible" },
                    "timeout_ms": { "type": "integer" },
                    "record": { "type": "boolean", "default": true, "description": "Set false during manual debugging to skip appending to the spec draft" },
                    "include_ui": { "type": "string", "enum": ["none", "diff", "full"], "default": "none", "description": "Optionally include post-action UI diff or full digest to save a turn" }
                }
            }
        }),
        json!({
            "name": "oxium_act_batch",
            "description": "Execute a sequence of quiescence-gated `oxium_act` steps in one tool call to reduce LLM round-trips.",
            "annotations": {
                "title": "Batch UI Actions",
                "readOnlyHint": false,
                "destructiveHint": true,
                "idempotentHint": false,
                "openWorldHint": true
            },
            "inputSchema": {
                "type": "object",
                "required": ["steps"],
                "properties": {
                    "steps": {
                        "type": "array",
                        "description": "Ordered array of `oxium_act` argument objects",
                        "items": { "type": "object" }
                    },
                    "stop_on_error": { "type": "boolean", "default": true },
                    "include_ui": { "type": "string", "enum": ["none", "diff", "full"], "default": "none" }
                }
            }
        }),
        json!({
            "name": "oxium_network_inspect",
            "description": "Inspect HTTP/HTTPS API exchanges intercepted by Oxium's MITM proxy (headers redacted, bodies bounded by max_body_bytes).",
            "annotations": {
                "title": "Inspect Network Traffic",
                "readOnlyHint": true,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "summary_only": { "type": "boolean", "default": false, "description": "Omit headers and bodies for a compact listing" },
                    "url_contains": { "type": "string", "description": "Case-insensitive URL substring filter" },
                    "method": { "type": "string", "description": "Filter by HTTP method" },
                    "since_mono_ms": { "type": "integer", "description": "Only return exchanges at or after this monotonic ms" },
                    "limit": { "type": "integer", "default": 50, "description": "Maximum most-recent exchanges/WS frames to return" },
                    "max_body_bytes": { "type": "integer", "default": 4096, "description": "Max bytes per body (capped at 1 MiB; 0 uses 1 MiB cap)" },
                    "include_ws": { "type": "boolean", "default": true, "description": "Include captured WebSocket frames" },
                    "include_grpc": { "type": "boolean", "default": false, "description": "Include captured gRPC / gRPC-Web frames" },
                    "stub_id": { "type": "string", "description": "Optional stub ID to return its call count" }
                }
            }
        }),
        json!({
            "name": "oxium_network_stub",
            "description": "Register or override a WireMock HTTP/HTTPS stub (or stateful sequence such as 503 -> 200) inside Oxium's MITM proxy to test edge cases live.",
            "annotations": {
                "title": "Register Network Stub",
                "readOnlyHint": false,
                "destructiveHint": false,
                "idempotentHint": false,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "required": ["method"],
                "properties": {
                    "id": { "type": "string", "description": "Optional stable stub ID" },
                    "priority": { "type": "integer", "default": 1, "description": "Lower values match first" },
                    "method": { "type": "string", "description": "HTTP method (GET, POST, PUT, DELETE, ANY)" },
                    "url": { "type": "string", "description": "Exact URL including query string" },
                    "url_pattern": { "type": "string", "description": "Regex matching full URL" },
                    "url_path": { "type": "string", "description": "Exact URL path (e.g. '/v1/auth/login')" },
                    "url_path_pattern": { "type": "string", "description": "Regex matching URL path" },
                    "host": { "type": "string" },
                    "headers": { "type": "object", "description": "Request header ValueMatcher map or response headers object" },
                    "query_parameters": { "type": "object", "description": "Query parameter ValueMatcher map" },
                    "body_patterns": { "type": "array", "description": "Array of WireMock ValueMatcher objects (equalTo, contains, matches, equalToJson, matchesJsonPath)", "items": { "type": "object" } },
                    "graphql": { "type": "object", "description": "GraphQL matcher (operationType, operationName, variables, rootField, queryContains)" },
                    "grpc": { "type": "object", "description": "gRPC matcher (service, method, fullMethod, metadata, messageBase64, protoStringFields) or response def" },
                    "status": { "type": "integer", "default": 200 },
                    "json_body": { "description": "JSON response payload" },
                    "body": { "type": "string" },
                    "body_file_name": { "type": "string" },
                    "delay_ms": { "type": "integer", "default": 0 },
                    "sequence": {
                        "type": "array",
                        "description": "Optional ordered sequence of responses (e.g. [{\"status\":503},{\"status\":200,\"json_body\":{...}}])",
                        "items": { "type": "object" }
                    }
                }
            }
        }),
        json!({
            "name": "oxium_ws_control",
            "description": "Register a mocked WebSocket (`ws://` / `wss://`) channel, push real-time server JSON/text frames to the mobile app, or close the stream.",
            "annotations": {
                "title": "Control WebSocket Mock",
                "readOnlyHint": false,
                "destructiveHint": false,
                "idempotentHint": false,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "required": ["op"],
                "properties": {
                    "op": { "type": "string", "enum": ["register", "push_json", "push_text", "push_binary", "add_auto_reply", "status", "close"] },
                    "url_path": { "type": "string", "description": "WebSocket path when op == 'register' (e.g. '/v1/orders/stream')" },
                    "host": { "type": "string" },
                    "channel_id": { "type": "string", "description": "Returned channel_id for push / status / add_auto_reply / close" },
                    "json_body": { "description": "JSON payload to push when op == 'push_json'" },
                    "text": { "type": "string", "description": "Text frame to push when op == 'push_text'" },
                    "base64": { "type": "string", "description": "Base64-encoded binary frame when op == 'push_binary'" },
                    "auto_reply_when": { "type": "string" },
                    "auto_reply_payload": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "oxium_generate_spec",
            "description": "Correlate all verified UI actions and intercepted MITM HTTP(S) exchanges into deterministic Python (`pytest`) and TypeScript (`Vitest`) `expect(...)` test specs and sanitized WireMock JSON mappings.",
            "annotations": {
                "title": "Generate Test Spec",
                "readOnlyHint": false,
                "destructiveHint": true,
                "idempotentHint": true,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "test_name": { "type": "string", "default": "test_agent_authored_flow" },
                    "language": { "type": "string", "enum": ["python", "typescript"], "default": "python" },
                    "write_spec_path": { "type": "string", "description": "Optional path to write the generated spec file (e.g. 'tests/test_login.py' or 'tests/login.test.ts')" },
                    "write_mocks_dir": { "type": "string", "description": "Optional directory to write WireMock mappings/*.json" },
                    "include_code": { "type": "boolean", "description": "Return generated code/mappings inline (defaults to true when write_spec_path is omitted, false when written to disk)" },
                    "include_all_languages": { "type": "boolean", "default": false, "description": "Return both Python and TypeScript code when include_code is true" }
                }
            }
        }),
        json!({
            "name": "oxium_reset_scope",
            "description": "Clear dynamic WireMock stubs, captured MITM traffic, and verified step history to start authoring a new test cleanly.",
            "annotations": {
                "title": "Reset Test Scope",
                "readOnlyHint": false,
                "destructiveHint": true,
                "idempotentHint": true,
                "openWorldHint": false
            },
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "oxium_app_lifecycle",
            "description": "Manage target mobile app lifecycle: launch, terminate, clear_state, install (.apk/.app), uninstall, activate, send_to_background, is_installed, app_state, open_deep_link, or press_back.",
            "annotations": {
                "title": "Manage App Lifecycle",
                "readOnlyHint": false,
                "destructiveHint": true,
                "idempotentHint": false,
                "openWorldHint": true
            },
            "inputSchema": {
                "type": "object",
                "required": ["op"],
                "properties": {
                    "op": {
                        "type": "string",
                        "enum": [
                            "launch", "terminate", "clear_state", "install", "uninstall",
                            "activate", "send_to_background", "is_installed", "app_state",
                            "open_deep_link", "press_back"
                        ]
                    },
                    "app_id": { "type": "string", "description": "Optional Android package or iOS bundleId override" },
                    "app_path": { "type": "string", "description": "Path to .apk or .app when op == 'install'" },
                    "url": { "type": "string", "description": "Deep link URL when op == 'open_deep_link' (e.g. 'myapp://details' or 'exp://127.0.0.1:8081/--/dashboard')" },
                    "duration_ms": { "type": "integer", "description": "Optional background duration before re-activating app (send_to_background)" },
                    "timeout_ms": { "type": "integer" }
                }
            }
        }),
        json!({
            "name": "oxium_device_control",
            "description": "Control device permissions, orientation, OS environment, notifications, hardware, biometrics, clipboard, keyboard, files/media, and WebView contexts.",
            "annotations": {
                "title": "Control Device",
                "readOnlyHint": false,
                "destructiveHint": true,
                "idempotentHint": false,
                "openWorldHint": true
            },
            "inputSchema": {
                "type": "object",
                "required": ["op"],
                "properties": {
                    "op": {
                        "type": "string",
                        "enum": [
                            "grant_permission", "revoke_permission", "reset_permissions",
                            "grant_permission_as_user", "revoke_permission_as_user",
                            "set_orientation", "get_orientation", "set_rotation",
                            "set_appearance", "set_font_scale", "set_locale", "set_timezone",
                            "set_location", "clear_location",
                            "send_push_notification", "open_notifications",
                            "lock", "unlock", "set_battery", "set_connectivity",
                            "set_biometric_enrolled", "biometric_match",
                            "set_clipboard", "get_clipboard",
                            "is_keyboard_visible", "hide_keyboard",
                            "push_file", "pull_file", "add_media",
                            "list_contexts", "switch_context",
                            "perform_global_action", "clear_cache", "find_focus",
                            "set_service_config", "wait_for_idle", "frame_stats",
                            "execute_and_wait_for_event", "take_accessibility_events",
                            "list_displays", "set_active_display",
                            "emulate_driving_state", "car_inject_rotary",
                            "get_distraction_optimized_activities",
                            "agent_logcat_tail"
                        ]
                    },
                    "display_id": { "type": "integer", "description": "Target display ID for set_active_display (negative or null resets to default display)" },
                    "state": { "type": "string", "enum": ["parked", "idling", "drive", "moving", "reverse"], "description": "AAOS driving state for emulate_driving_state" },
                    "clockwise": { "type": "boolean", "description": "Rotary direction for car_inject_rotary (default true)" },
                    "steps": { "type": "integer", "description": "Rotary click count 1..=50 for car_inject_rotary (default 1)" },
                    "package": { "type": "string", "description": "Optional Android package override for get_distraction_optimized_activities" },
                    "device": { "type": "string", "description": "Optional Android serial override for agent_logcat_tail" },
                    "max_lines": { "type": "integer", "description": "Max logcat lines for agent_logcat_tail (default 50, max 500)" },
                    "user_id": { "type": "integer", "description": "Android user/work-profile ID for grant_permission_as_user / revoke_permission_as_user" },
                    "action": { "type": "string", "description": "Global action name for perform_global_action" },
                    "kind": { "type": "string", "enum": ["input", "accessibility"], "description": "Focus type for find_focus" },
                    "config": { "type": "object", "description": "ServiceConfigRequest object for set_service_config" },
                    "idle_timeout_ms": { "type": "integer", "description": "Quiet window duration in ms for wait_for_idle" },
                    "timeout_ms": { "type": "integer", "description": "Global timeout in ms for wait_for_idle / execute_and_wait_for_event" },
                    "rotation": { "type": "string", "enum": ["freeze_0", "freeze_90", "freeze_180", "freeze_270", "freeze_current", "unfreeze"], "description": "Rotation mode for set_rotation" },
                    "stats_op": { "type": "string", "enum": ["get_animation", "clear_animation", "get_content", "clear_content"], "description": "Frame stats operation for frame_stats" },
                    "window_id": { "type": "integer", "description": "Optional window ID for frame_stats content queries" },
                    "filter": { "type": "object", "description": "AccessibilityEventFilter object for execute_and_wait_for_event" },
                    "action_args": { "type": "object", "description": "Optional inline oxium_act arguments for execute_and_wait_for_event" },
                    "permission": { "type": "string", "description": "Permission name or alias (camera, photos, location, location_always, microphone, contacts, calendar, notifications)" },
                    "service": { "type": "string", "description": "Optional iOS service for reset_permissions" },
                    "app_id": { "type": "string", "description": "Optional Android package or iOS bundleId override" },
                    "orientation": { "type": "string", "enum": ["portrait", "landscape_left", "portrait_upside_down", "landscape_right"] },
                    "dark": { "type": "boolean", "description": "Enable dark appearance (set_appearance)" },
                    "scale": { "type": "number", "description": "System font scale multiplier (set_font_scale)" },
                    "locale": { "type": "string", "description": "Device locale tag, e.g. 'fr-FR' (set_locale)" },
                    "timezone": { "type": "string", "description": "IANA timezone, e.g. 'UTC' (set_timezone)" },
                    "lat": { "type": "number", "description": "Latitude (set_location)" },
                    "lon": { "type": "number", "description": "Longitude (set_location)" },
                    "payload_json": { "type": "string", "description": "Raw APNs/push JSON string (send_push_notification)" },
                    "payload": { "description": "JSON push notification object (send_push_notification)" },
                    "level": { "type": "integer", "description": "Battery percentage 0..=100 (set_battery)" },
                    "charging": { "type": "boolean", "description": "Whether device is charging (set_battery)" },
                    "wifi": { "type": "boolean", "description": "Enable/disable Wi-Fi (set_connectivity)" },
                    "cellular": { "type": "boolean", "description": "Enable/disable cellular data (set_connectivity)" },
                    "airplane": { "type": "boolean", "description": "Enable/disable airplane mode (set_connectivity)" },
                    "enrolled": { "type": "boolean", "description": "Enroll/unenroll biometrics (set_biometric_enrolled)" },
                    "success": { "type": "boolean", "description": "Simulate biometric match success/failure (biometric_match)" },
                    "text": { "type": "string", "description": "Clipboard text (set_clipboard)" },
                    "local_path": { "type": "string", "description": "Host file path (push_file / pull_file / add_media)" },
                    "remote_path": { "type": "string", "description": "Device file path (push_file / pull_file)" },
                    "remote_dir": { "type": "string", "description": "Optional device media directory (add_media)" },
                    "context": { "type": "string", "description": "Automation context name, e.g. 'NATIVE' or 'WEBVIEW:...' (switch_context)" }
                }
            }
        }),
        json!({
            "name": "oxium_network_conditions",
            "description": "Configure hermetic per-device network conditions (offline, latency, download/upload kbps, packet loss %) in Oxium's MITM proxy.",
            "annotations": {
                "title": "Configure Network Conditions",
                "readOnlyHint": false,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "op": { "type": "string", "enum": ["set", "get", "clear", "set_mode", "add_passthrough_host", "add_idle_ignore_url", "load_wiremock_dir"], "default": "set" },
                    "mode": { "type": "string", "enum": ["passthrough", "hybrid", "hermetic"], "description": "Network mode for set_mode" },
                    "host": { "type": "string", "description": "Host pattern for add_passthrough_host" },
                    "pattern": { "type": "string", "description": "URL pattern for add_idle_ignore_url" },
                    "dir": { "type": "string", "description": "WireMock mappings directory for load_wiremock_dir" },
                    "offline": { "type": "boolean", "default": false },
                    "latency_ms": { "type": "integer", "default": 0 },
                    "download_kbps": { "type": "integer" },
                    "upload_kbps": { "type": "integer" },
                    "packet_loss_percent": { "type": "integer", "default": 0 }
                }
            }
        }),
        json!({
            "name": "oxium_query_element",
            "description": "Query a single element against the live binary UI arena and return count, visible, enabled, checked, focused, text, label, and bounds.",
            "annotations": {
                "title": "Query UI Element",
                "readOnlyHint": true,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "required": ["value"],
                "properties": {
                    "by": { "type": "string", "enum": ["id", "test_id", "text", "text_contains", "label", "placeholder", "role"], "default": "test_id" },
                    "value": { "type": "string", "description": "Selector value to resolve" },
                    "role_text": { "type": "string", "description": "Optional text filter when by == 'role'" }
                }
            }
        }),
        json!({
            "name": "oxium_compare_screenshot",
            "description": "Compare a live screenshot against a baseline PNG file (writes baseline if missing; fails if byte diff ratio exceeds max_diff_ratio).",
            "annotations": {
                "title": "Compare Screenshot",
                "readOnlyHint": false,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "required": ["baseline_path"],
                "properties": {
                    "baseline_path": { "type": "string", "description": "Path to baseline PNG file" },
                    "max_diff_ratio": { "type": "number", "default": 0.0 }
                }
            }
        }),
        json!({
            "name": "oxium_list_devices",
            "description": "List available Android ADB devices, iOS Simulators, physical iOS devices, and the virtual loopback target.",
            "annotations": {
                "title": "List Devices",
                "readOnlyHint": true,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": true
            },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "platform": { "type": "string", "enum": ["all", "android", "ios"], "default": "all" }
                }
            }
        }),
        json!({
            "name": "oxium_network_expect",
            "description": "Assert an auto-retrying network or WebSocket expectation (stub_called, endpoint_called, no_unmocked_requests, ws_connected, ws_received_text, ws_received_json, ws_closed) or wait for network quiescence.",
            "annotations": {
                "title": "Expect Network Condition",
                "readOnlyHint": true,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "op": { "type": "string", "enum": ["expect", "wait_quiescence"], "default": "expect" },
                    "kind": { "type": "string", "description": "NetworkExpectation kind (stub_called, endpoint_called, no_unmocked_requests, ws_connected, ws_received_text, ws_received_json, ws_closed)" },
                    "expectation": { "type": "object", "description": "Optional nested NetworkExpectation object" },
                    "timeout_ms": { "type": "integer", "description": "Timeout budget in ms (max 120000)" }
                }
            }
        }),
        json!({
            "name": "oxium_grpc_control",
            "description": "Register a mocked gRPC / gRPC-Web channel, push base64 protobuf frames, inspect status/captured frames, or close the stream.",
            "annotations": {
                "title": "Control gRPC Mock",
                "readOnlyHint": false,
                "destructiveHint": false,
                "idempotentHint": false,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "required": ["op"],
                "properties": {
                    "op": { "type": "string", "enum": ["register", "push_base64", "status", "close", "frames"] },
                    "service": { "type": "string", "description": "gRPC service name for register" },
                    "method": { "type": "string", "description": "gRPC method name for register" },
                    "host": { "type": "string" },
                    "channel_id": { "type": "string", "description": "Returned channel_id for push_base64 / status / close" },
                    "base64": { "type": "string", "description": "Base64-encoded protobuf payload for push_base64" },
                    "compressed": { "type": "boolean", "default": false },
                    "message": { "type": "string", "description": "Optional gRPC status message for close" },
                    "limit": { "type": "integer", "default": 50, "description": "Max captured frames for op == 'frames'" }
                }
            }
        }),
        json!({
            "name": "oxium_record_control",
            "description": "Control human-in-the-loop touch recording on the connected device (start, stop, or take captured events).",
            "annotations": {
                "title": "Control Touch Recording",
                "readOnlyHint": false,
                "destructiveHint": false,
                "idempotentHint": false,
                "openWorldHint": true
            },
            "inputSchema": {
                "type": "object",
                "required": ["op"],
                "properties": {
                    "op": { "type": "string", "enum": ["start", "stop", "take"] }
                }
            }
        }),
    ]
}

#[cfg(test)]
mod tests {
    use tokio::io::BufReader;

    use super::*;

    #[tokio::test]
    async fn agentic_mcp_stdio_session_authors_verified_spec_and_wiremock_stubs() {
        let (client_io, server_io) = tokio::io::duplex(256 * 1024);
        let (server_r, server_w) = tokio::io::split(server_io);
        let (client_r, mut client_w) = tokio::io::split(client_io);
        let mut client_lines = BufReader::new(client_r);

        let server_task = tokio::spawn(async move {
            let mut mcp = OxiumMcpServer::new("nonexistent-oxium.toml");
            mcp.serve_stream(BufReader::new(server_r), server_w)
                .await
                .unwrap();
        });

        async fn rpc(
            w: &mut (impl AsyncWrite + Unpin),
            r: &mut (impl AsyncBufRead + Unpin),
            req: Value,
        ) -> Value {
            let mut line = serde_json::to_vec(&req).unwrap();
            line.push(b'\n');
            w.write_all(&line).await.unwrap();
            w.flush().await.unwrap();
            let mut out = String::new();
            r.read_line(&mut out).await.unwrap();
            serde_json::from_str(&out).unwrap()
        }

        // 1. Initialize handshake
        let init = rpc(
            &mut client_w,
            &mut client_lines,
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
        )
        .await;
        assert_eq!(init["result"]["serverInfo"]["name"], "oxium-mcp");

        // Send `notifications/initialized` (no id -> no response blocked)
        client_w
            .write_all(b"{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n")
            .await
            .unwrap();

        // 2. List tools -> 17 agentic tools exposed
        let list = rpc(
            &mut client_w,
            &mut client_lines,
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        )
        .await;
        assert_eq!(list["result"]["tools"].as_array().unwrap().len(), 21);

        // 3. Agent inspects live UI -> discovers `email_input` & `login_submit_btn`
        let ui = rpc(
            &mut client_w,
            &mut client_lines,
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"oxium_inspect_ui","arguments":{}}}),
        )
        .await;
        let ui_txt = ui["result"]["content"][0]["text"].as_str().unwrap();
        assert!(ui_txt.contains("app.id(\\\"email_input\\\")") || ui_txt.contains("email_input"));

        // 4. Agent stubs `POST /v1/auth/login` via `oxium_network_stub`
        let _stub = rpc(
            &mut client_w,
            &mut client_lines,
            json!({
                "jsonrpc":"2.0","id":4,"method":"tools/call",
                "params":{
                    "name":"oxium_network_stub",
                    "arguments":{
                        "method":"POST",
                        "url_path":"/v1/auth/login",
                        "status":200,
                        "json_body":{"user":"Agentic QA","balance":"$77,000.00"}
                    }
                }
            }),
        )
        .await;

        // 5. Agent types email and taps Sign In via `oxium_act`
        let _act1 = rpc(
            &mut client_w,
            &mut client_lines,
            json!({
                "jsonrpc":"2.0","id":5,"method":"tools/call",
                "params":{
                    "name":"oxium_act",
                    "arguments":{"by":"test_id","value":"email_input","action":"type_text","text":"agent@oxium.dev"}
                }
            }),
        )
        .await;
        let act2 = rpc(
            &mut client_w,
            &mut client_lines,
            json!({
                "jsonrpc":"2.0","id":6,"method":"tools/call",
                "params":{
                    "name":"oxium_act",
                    "arguments":{"by":"test_id","value":"login_submit_btn","action":"tap"}
                }
            }),
        )
        .await;
        assert!(!act2["result"]["isError"].as_bool().unwrap());

        // 6. Agent captures multimodal screenshot
        let shot = rpc(
            &mut client_w,
            &mut client_lines,
            json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"oxium_screenshot","arguments":{}}}),
        )
        .await;
        assert_eq!(shot["result"]["content"][1]["mimeType"], "image/png");

        // 7. Agent synthesizes verified pytest spec + sanitized WireMock JSON mappings!
        let generated = rpc(
            &mut client_w,
            &mut client_lines,
            json!({
                "jsonrpc":"2.0","id":8,"method":"tools/call",
                "params":{"name":"oxium_generate_spec","arguments":{"test_name":"agent_login_e2e","include_all_languages":true}}
            }),
        )
        .await;
        let gen_payload: Value = serde_json::from_str(
            generated["result"]["content"][0]["text"].as_str().unwrap(),
        )
        .unwrap();
        let code = gen_payload["pytest_spec_code"].as_str().unwrap();
        assert!(code.contains("def test_agent_login_e2e(app, net):"));
        assert!(code.contains("app.id(\"email_input\").type_text(\"agent@oxium.dev\""));
        assert!(code.contains("app.id(\"login_submit_btn\").tap()"));
        assert!(code.contains("expect(net).to_have_called(\"POST\", \"/v1/auth/login\")"));
        let ts_code = gen_payload["typescript_spec_code"].as_str().unwrap();
        assert!(ts_code.contains("await expect(net).toHaveCalled(\"POST\", \"/v1/auth/login\");"));
        assert_eq!(gen_payload["wiremock_stub_count"], 1);

        client_w.shutdown().await.unwrap();
        drop(client_w);
        drop(client_lines);
        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn mcp_resources_jsonrpc_error_codes_and_scope_reset() {
        let (client_io, server_io) = tokio::io::duplex(128 * 1024);
        let (server_r, server_w) = tokio::io::split(server_io);
        let (client_r, mut client_w) = tokio::io::split(client_io);
        let mut client_lines = BufReader::new(client_r);

        let server_task = tokio::spawn(async move {
            let mut mcp = OxiumMcpServer::new("nonexistent-oxium.toml");
            mcp.serve_stream(BufReader::new(server_r), server_w)
                .await
                .unwrap();
        });

        // 1. Malformed JSON -> JSON-RPC -32700 Parse error
        client_w.write_all(b"{broken-json\n").await.unwrap();
        client_w.flush().await.unwrap();
        let mut line = String::new();
        client_lines.read_line(&mut line).await.unwrap();
        let err_resp: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(err_resp["error"]["code"], -32700);

        // 2. Unknown method -> JSON-RPC -32601 Method not found
        line.clear();
        client_w
            .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"unknown/method\"}\n")
            .await
            .unwrap();
        client_lines.read_line(&mut line).await.unwrap();
        let m_err: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(m_err["error"]["code"], -32601);

        // 3. resources/list & resources/read (`oxium://ui/current`)
        line.clear();
        client_w
            .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"resources/list\"}\n")
            .await
            .unwrap();
        client_lines.read_line(&mut line).await.unwrap();
        let r_list: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(r_list["result"]["resources"].as_array().unwrap().len(), 3);

        line.clear();
        client_w
            .write_all(
                b"{\"jsonrpc\":\"2.0\",\"id\":4,\"method\":\"resources/read\",\"params\":{\"uri\":\"oxium://ui/current\"}}\n",
            )
            .await
            .unwrap();
        client_lines.read_line(&mut line).await.unwrap();
        let r_read: Value = serde_json::from_str(&line).unwrap();
        assert!(
            r_read["result"]["contents"][0]["text"]
                .as_str()
                .unwrap()
                .contains("login_submit_btn")
        );

        // 4. Unknown tool -> graceful MCP `isError: true` (does not crash server!)
        line.clear();
        client_w
            .write_all(
                b"{\"jsonrpc\":\"2.0\",\"id\":5,\"method\":\"tools/call\",\"params\":{\"name\":\"nonexistent_tool\",\"arguments\":{}}}\n",
            )
            .await
            .unwrap();
        client_lines.read_line(&mut line).await.unwrap();
        let t_err: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(t_err["result"]["isError"], true);

        client_w.shutdown().await.unwrap();
        drop(client_w);
        drop(client_lines);
        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn mcp_stub_override_roles_press_back_lifecycle_and_content_length_framing() {
        // 1. Verify `build_compact_llm_ui_digest` strips Android SystemUI & soft keyboard noise while keeping SystemAlert dialogs
        let mut arena = oxium_protocol::UiArenaSnapshot::new(100, 1080, 2400, "com.shop.app");
        let root = arena.push_node(oxium_protocol::NodeBuilder {
            role: UiRole::Window,
            bounds: oxium_protocol::RectI16::new(0, 0, 1080, 2400),
            ..Default::default()
        });
        arena.push_node(oxium_protocol::NodeBuilder {
            parent_idx: Some(root),
            role: UiRole::Text,
            window_layer: oxium_protocol::WindowLayer::SystemAlert,
            flags: oxium_protocol::node_flags::VISIBLE,
            bounds: oxium_protocol::RectI16::new(0, 0, 1080, 80),
            test_id: Some("com.android.systemui:id/status_bar_clock"),
            text: Some("12:00"),
            ..Default::default()
        });
        arena.push_node(oxium_protocol::NodeBuilder {
            parent_idx: Some(root),
            role: UiRole::Button,
            window_layer: oxium_protocol::WindowLayer::Keyboard,
            flags: oxium_protocol::node_flags::VISIBLE | oxium_protocol::node_flags::CLICKABLE,
            bounds: oxium_protocol::RectI16::new(0, 1800, 108, 150),
            text: Some("q"),
            ..Default::default()
        });
        arena.push_node(oxium_protocol::NodeBuilder {
            parent_idx: Some(root),
            role: UiRole::Button,
            window_layer: oxium_protocol::WindowLayer::SystemAlert,
            flags: oxium_protocol::node_flags::VISIBLE | oxium_protocol::node_flags::CLICKABLE,
            bounds: oxium_protocol::RectI16::new(100, 1000, 880, 140),
            test_id: Some("com.android.permissioncontroller:id/permission_allow_button"),
            text: Some("Allow"),
            ..Default::default()
        });
        let digest = build_compact_llm_ui_digest(&arena);
        let elems = digest["semantic_elements"].as_array().unwrap();
        assert_eq!(elems.len(), 1);
        assert_eq!(
            elems[0]["recommended_selector"],
            "app.id(\"permission_allow_button\")"
        );

        // 2. Verify Content-Length LSP/MCP framing + stub override + all roles + press_back without selector
        let (client_io, server_io) = tokio::io::duplex(256 * 1024);
        let (server_r, server_w) = tokio::io::split(server_io);
        let (client_r, mut client_w) = tokio::io::split(client_io);
        let mut client_buf = BufReader::new(client_r);

        let server_task = tokio::spawn(async move {
            let mut mcp = OxiumMcpServer::new("nonexistent-oxium.toml");
            mcp.serve_stream(BufReader::new(server_r), server_w)
                .await
                .unwrap();
        });

        // Send initialize using Content-Length header framing!
        let init_body = br#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#;
        let framed = format!("Content-Length: {}\r\n\r\n", init_body.len());
        client_w.write_all(framed.as_bytes()).await.unwrap();
        client_w.write_all(init_body).await.unwrap();
        client_w.flush().await.unwrap();

        let mut hdr_line = String::new();
        client_buf.read_line(&mut hdr_line).await.unwrap();
        assert!(
            hdr_line.to_ascii_lowercase().starts_with("content-length:"),
            "expected Content-Length reply header, got: {hdr_line}"
        );
        let len: usize = hdr_line
            .split_once(':')
            .unwrap()
            .1
            .trim()
            .parse()
            .unwrap();
        let mut sep = String::new();
        client_buf.read_line(&mut sep).await.unwrap();
        let mut body_bytes = vec![0u8; len];
        tokio::io::AsyncReadExt::read_exact(&mut client_buf, &mut body_bytes)
            .await
            .unwrap();
        let init_val: Value = serde_json::from_slice(&body_bytes).unwrap();
        assert_eq!(init_val["result"]["serverInfo"]["name"], "oxium-mcp");

        async fn rpc_line(
            w: &mut (impl AsyncWrite + Unpin),
            r: &mut (impl AsyncBufRead + Unpin),
            req: Value,
        ) -> Value {
            let mut line = serde_json::to_vec(&req).unwrap();
            line.push(b'\n');
            w.write_all(&line).await.unwrap();
            w.flush().await.unwrap();
            let mut out = String::new();
            r.read_line(&mut out).await.unwrap();
            serde_json::from_str(&out).unwrap()
        }

        // Stub 401 first, then override with 200 (passing `"json_body": null` on a text test or valid json_body)
        rpc_line(
            &mut client_w,
            &mut client_buf,
            json!({
                "jsonrpc":"2.0","id":2,"method":"tools/call",
                "params":{"name":"oxium_network_stub","arguments":{"method":"POST","url_path":"/v1/auth/login","status":401,"json_body":{"error":"denied"}}}
            }),
        )
        .await;
        rpc_line(
            &mut client_w,
            &mut client_buf,
            json!({
                "jsonrpc":"2.0","id":3,"method":"tools/call",
                "params":{"name":"oxium_network_stub","arguments":{"method":"POST","url_path":"/v1/auth/login","status":200,"json_body":{"user":"Override","balance":"$500.00"}}}
            }),
        )
        .await;

        let type_res = rpc_line(
            &mut client_w,
            &mut client_buf,
            json!({
                "jsonrpc":"2.0","id":4,"method":"tools/call",
                "params":{"name":"oxium_act","arguments":{"by":"test_id","value":"email_input","action":"type_text","text":"a@b.io","clear_first":true}}
            }),
        )
        .await;
        let type_json: Value =
            serde_json::from_str(type_res["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        assert!(
            type_json["python_dsl"]
                .as_str()
                .unwrap()
                .contains("clear_first=True")
        );

        rpc_line(
            &mut client_w,
            &mut client_buf,
            json!({
                "jsonrpc":"2.0","id":5,"method":"tools/call",
                "params":{"name":"oxium_act","arguments":{"by":"test_id","value":"login_submit_btn","action":"tap"}}
            }),
        )
        .await;

        // `by="role", value="list_item", action="expect_have_count", count=3` must succeed and emit Python DSL!
        let role_res = rpc_line(
            &mut client_w,
            &mut client_buf,
            json!({
                "jsonrpc":"2.0","id":6,"method":"tools/call",
                "params":{"name":"oxium_act","arguments":{"by":"role","value":"list_item","action":"expect_have_count","count":3}}
            }),
        )
        .await;
        assert_eq!(role_res["result"]["isError"], false);
        let role_json: Value =
            serde_json::from_str(role_res["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        assert_eq!(
            role_json["python_dsl"],
            "expect(app.role(\"list_item\")).to_have_count(3)"
        );

        // `oxium_act(action="press_back")` WITHOUT `by`/`value` must succeed!
        let back_res = rpc_line(
            &mut client_w,
            &mut client_buf,
            json!({
                "jsonrpc":"2.0","id":7,"method":"tools/call",
                "params":{"name":"oxium_act","arguments":{"action":"press_back"}}
            }),
        )
        .await;
        assert_eq!(back_res["result"]["isError"], false);

        // Navigate via deep link, then call `oxium_app_lifecycle(op="press_back")` and ensure `app.press_back()` is recorded!
        rpc_line(
            &mut client_w,
            &mut client_buf,
            json!({
                "jsonrpc":"2.0","id":8,"method":"tools/call",
                "params":{"name":"oxium_app_lifecycle","arguments":{"op":"open_deep_link","url":"oxium://dashboard?user=Deep"}}
            }),
        )
        .await;
        rpc_line(
            &mut client_w,
            &mut client_buf,
            json!({
                "jsonrpc":"2.0","id":9,"method":"tools/call",
                "params":{"name":"oxium_app_lifecycle","arguments":{"op":"press_back"}}
            }),
        )
        .await;

        let gen_res = rpc_line(
            &mut client_w,
            &mut client_buf,
            json!({
                "jsonrpc":"2.0","id":10,"method":"tools/call",
                "params":{"name":"oxium_generate_spec","arguments":{"test_name":"override_and_back"}}
            }),
        )
        .await;
        let gen_val: Value =
            serde_json::from_str(gen_res["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        let py_spec = gen_val["pytest_spec_code"].as_str().unwrap();
        assert_eq!(py_spec.matches("app.press_back()").count(), 2);

        client_w.shutdown().await.unwrap();
        drop(client_w);
        drop(client_buf);
        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn mcp_v05_tools_digest_flags_and_network_conditions() {
        // 1. Verify compact UI digest emits checked/focused/busy_loading/web_content only when true
        let mut arena = oxium_protocol::UiArenaSnapshot::new(101, 1080, 2400, "com.shop.app");
        let root = arena.push_node(oxium_protocol::NodeBuilder {
            role: UiRole::Window,
            bounds: oxium_protocol::RectI16::new(0, 0, 1080, 2400),
            ..Default::default()
        });
        arena.push_node(oxium_protocol::NodeBuilder {
            parent_idx: Some(root),
            role: UiRole::Checkbox,
            flags: oxium_protocol::node_flags::VISIBLE
                | oxium_protocol::node_flags::ENABLED
                | oxium_protocol::node_flags::CHECKED
                | oxium_protocol::node_flags::FOCUSED
                | oxium_protocol::node_flags::BUSY_LOADING
                | oxium_protocol::node_flags::WEB_CONTENT,
            bounds: oxium_protocol::RectI16::new(10, 10, 80, 80),
            test_id: Some("terms_checkbox"),
            ..Default::default()
        });
        arena.push_node(oxium_protocol::NodeBuilder {
            parent_idx: Some(root),
            role: UiRole::Button,
            flags: oxium_protocol::node_flags::VISIBLE | oxium_protocol::node_flags::ENABLED,
            bounds: oxium_protocol::RectI16::new(10, 120, 200, 80),
            test_id: Some("plain_btn"),
            ..Default::default()
        });
        let digest = build_compact_llm_ui_digest(&arena);
        let elems = digest["semantic_elements"].as_array().unwrap();
        assert_eq!(elems.len(), 2);
        assert_eq!(elems[0]["checked"], true);
        assert_eq!(elems[0]["focused"], true);
        assert_eq!(elems[0]["busy_loading"], true);
        assert_eq!(elems[0]["web_content"], true);
        assert!(elems[1].get("checked").is_none());
        assert!(elems[1].get("busy_loading").is_none());

        // 2. Exercise new MCP tools over VirtualLoopback
        let (client_io, server_io) = tokio::io::duplex(256 * 1024);
        let (server_r, server_w) = tokio::io::split(server_io);
        let (client_r, mut client_w) = tokio::io::split(client_io);
        let mut client_lines = BufReader::new(client_r);

        let server_task = tokio::spawn(async move {
            let mut mcp = OxiumMcpServer::new("nonexistent-oxium.toml");
            mcp.serve_stream(BufReader::new(server_r), server_w)
                .await
                .unwrap();
        });

        async fn call(
            w: &mut (impl AsyncWrite + Unpin),
            r: &mut (impl AsyncBufRead + Unpin),
            id: u64,
            name: &str,
            arguments: Value,
        ) -> Value {
            let req = json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/call",
                "params": { "name": name, "arguments": arguments }
            });
            let mut line = serde_json::to_vec(&req).unwrap();
            line.push(b'\n');
            w.write_all(&line).await.unwrap();
            w.flush().await.unwrap();
            let mut out = String::new();
            r.read_line(&mut out).await.unwrap();
            let resp: Value = serde_json::from_str(&out).unwrap();
            assert_eq!(resp["result"]["isError"], false, "tool {name} failed: {resp}");
            serde_json::from_str(resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
        }

        let q = call(
            &mut client_w,
            &mut client_lines,
            1,
            "oxium_query_element",
            json!({"by": "test_id", "value": "login_submit_btn"}),
        )
        .await;
        assert_eq!(q["count"], 1);
        assert_eq!(q["visible"], true);

        let nc = call(
            &mut client_w,
            &mut client_lines,
            2,
            "oxium_network_conditions",
            json!({"op": "set", "offline": false, "latency_ms": 120, "packet_loss_percent": 10}),
        )
        .await;
        assert_eq!(nc["conditions"]["latency_ms"], 120);
        assert_eq!(nc["conditions"]["packet_loss_percent"], 10);

        let nc_cleared = call(
            &mut client_w,
            &mut client_lines,
            3,
            "oxium_network_conditions",
            json!({"op": "clear"}),
        )
        .await;
        assert_eq!(nc_cleared["conditions"]["latency_ms"], 0);

        let perm = call(
            &mut client_w,
            &mut client_lines,
            4,
            "oxium_device_control",
            json!({"op": "grant_permission", "permission": "camera"}),
        )
        .await;
        assert_eq!(perm["ok"], true);

        let ori = call(
            &mut client_w,
            &mut client_lines,
            5,
            "oxium_device_control",
            json!({"op": "set_orientation", "orientation": "landscape_left"}),
        )
        .await;
        assert_eq!(ori["ok"], true);

        let get_ori = call(
            &mut client_w,
            &mut client_lines,
            6,
            "oxium_device_control",
            json!({"op": "get_orientation"}),
        )
        .await;
        assert_eq!(get_ori["orientation"], "landscape_left");

        call(
            &mut client_w,
            &mut client_lines,
            7,
            "oxium_device_control",
            json!({"op": "set_clipboard", "text": "oxium-clipboard"}),
        )
        .await;
        let clip = call(
            &mut client_w,
            &mut client_lines,
            8,
            "oxium_device_control",
            json!({"op": "get_clipboard"}),
        )
        .await;
        assert_eq!(clip["text"], "oxium-clipboard");

        let ctxs = call(
            &mut client_w,
            &mut client_lines,
            9,
            "oxium_device_control",
            json!({"op": "list_contexts"}),
        )
        .await;
        assert!(ctxs["contexts"].as_array().unwrap().iter().any(|c| c == "NATIVE"));

        let state = call(
            &mut client_w,
            &mut client_lines,
            10,
            "oxium_app_lifecycle",
            json!({"op": "app_state"}),
        )
        .await;
        assert!(state["state"].is_string());

        let inst = call(
            &mut client_w,
            &mut client_lines,
            11,
            "oxium_app_lifecycle",
            json!({"op": "is_installed"}),
        )
        .await;
        assert!(inst["installed"].is_boolean());

        let tmp_baseline = std::env::temp_dir().join(format!(
            "oxium-mcp-baseline-{}.png",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&tmp_baseline);
        let cmp = call(
            &mut client_w,
            &mut client_lines,
            12,
            "oxium_compare_screenshot",
            json!({"baseline_path": tmp_baseline.to_string_lossy(), "max_diff_ratio": 0.01}),
        )
        .await;
        assert_eq!(cmp["diff_ratio"], 0.0);
        let _ = std::fs::remove_file(&tmp_baseline);

        // Exercise newly wired oxium_act actions (`tap_at`, `hide_keyboard`)
        let tap_at = call(
            &mut client_w,
            &mut client_lines,
            13,
            "oxium_act",
            json!({"action": "tap_at", "x": 100, "y": 200}),
        )
        .await;
        assert_eq!(tap_at["python_dsl"], "app.tap_at(100, 200)");

        let hide_kb = call(
            &mut client_w,
            &mut client_lines,
            14,
            "oxium_act",
            json!({"action": "hide_keyboard"}),
        )
        .await;
        assert_eq!(hide_kb["python_dsl"], "app.hide_keyboard()");

        client_w.shutdown().await.unwrap();
        drop(client_w);
        drop(client_lines);
        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn mcp_tool_annotations_and_remaining_tools_coverage() {
        // 1. Every tool must declare explicit boolean MCP safety annotations
        let tools = mcp_tool_schemas();
        assert_eq!(tools.len(), 21);
        let read_only_expected = [
            "oxium_session_status",
            "oxium_inspect_ui",
            "oxium_screenshot",
            "oxium_network_inspect",
            "oxium_query_element",
            "oxium_list_devices",
            "oxium_network_expect",
        ];
        for tool in &tools {
            let name = tool["name"].as_str().expect("tool name must be string");
            let ann = tool
                .get("annotations")
                .and_then(Value::as_object)
                .unwrap_or_else(|| panic!("tool {name} missing annotations object"));
            let title = ann
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or_else(|| panic!("tool {name} missing string annotations.title"));
            assert!(!title.is_empty(), "tool {name} has empty annotations.title");
            for hint in [
                "readOnlyHint",
                "destructiveHint",
                "idempotentHint",
                "openWorldHint",
            ] {
                assert!(
                    ann.get(hint).and_then(Value::as_bool).is_some(),
                    "tool {name} missing boolean annotations.{hint}"
                );
            }
            let is_ro = ann["readOnlyHint"].as_bool().unwrap();
            assert_eq!(
                is_ro,
                read_only_expected.contains(&name),
                "unexpected readOnlyHint={is_ro} for tool {name}"
            );
        }

        // 2. Exercise previously untested tools: oxium_session_connect, oxium_network_inspect,
        //    oxium_ws_control, and oxium_reset_scope.
        let (client_io, server_io) = tokio::io::duplex(256 * 1024);
        let (server_r, server_w) = tokio::io::split(server_io);
        let (client_r, mut client_w) = tokio::io::split(client_io);
        let mut client_lines = BufReader::new(client_r);

        let server_task = tokio::spawn(async move {
            let mut mcp = OxiumMcpServer::new("nonexistent-oxium.toml");
            mcp.serve_stream(BufReader::new(server_r), server_w)
                .await
                .unwrap();
        });

        async fn call(
            w: &mut (impl AsyncWrite + Unpin),
            r: &mut (impl AsyncBufRead + Unpin),
            id: u64,
            name: &str,
            arguments: Value,
        ) -> Value {
            let req = json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/call",
                "params": { "name": name, "arguments": arguments }
            });
            let mut line = serde_json::to_vec(&req).unwrap();
            line.push(b'\n');
            w.write_all(&line).await.unwrap();
            w.flush().await.unwrap();
            let mut out = String::new();
            r.read_line(&mut out).await.unwrap();
            let resp: Value = serde_json::from_str(&out).unwrap();
            assert_eq!(resp["result"]["isError"], false, "tool {name} failed: {resp}");
            serde_json::from_str(resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
        }

        let conn = call(
            &mut client_w,
            &mut client_lines,
            1,
            "oxium_session_connect",
            json!({"target": "virtual", "network_mode": "hermetic"}),
        )
        .await;
        assert_eq!(conn["status"], "connected");
        assert_eq!(conn["network_mode"], "hermetic");

        let net = call(
            &mut client_w,
            &mut client_lines,
            2,
            "oxium_network_inspect",
            json!({}),
        )
        .await;
        assert_eq!(net["mode"], "hermetic");
        assert!(net["exchanges"].is_array());
        assert!(net["ws_frames"].is_array());

        let ws_reg = call(
            &mut client_w,
            &mut client_lines,
            3,
            "oxium_ws_control",
            json!({"op": "register", "url_path": "/v1/orders/stream"}),
        )
        .await;
        let channel_id = ws_reg["channel_id"].as_str().unwrap().to_owned();
        assert_eq!(ws_reg["url_path"], "/v1/orders/stream");

        let ws_push = call(
            &mut client_w,
            &mut client_lines,
            4,
            "oxium_ws_control",
            json!({"op": "push_json", "channel_id": channel_id, "json_body": {"status": "filled"}}),
        )
        .await;
        assert_eq!(ws_push["pushed"], true);

        let ws_close = call(
            &mut client_w,
            &mut client_lines,
            5,
            "oxium_ws_control",
            json!({"op": "close", "channel_id": channel_id}),
        )
        .await;
        assert_eq!(ws_close["closed"], true);

        let reset = call(
            &mut client_w,
            &mut client_lines,
            6,
            "oxium_reset_scope",
            json!({}),
        )
        .await;
        assert_eq!(reset["status"], "reset");
        assert_eq!(reset["verified_steps"], 0);

        client_w.shutdown().await.unwrap();
        drop(client_w);
        drop(client_lines);
        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn mcp_token_efficiency_compact_digest_batch_network_bounds_and_core_profile() {
        // 1. Compact UI digest omits null strings, node_idx, clickable:false, and enabled:true
        //    while keeping recommended_selector, bounds, clickable:true, enabled:false.
        let mut arena = oxium_protocol::UiArenaSnapshot::new(200, 1080, 2400, "com.shop.app");
        let root = arena.push_node(oxium_protocol::NodeBuilder {
            role: UiRole::Window,
            bounds: oxium_protocol::RectI16::new(0, 0, 1080, 2400),
            ..Default::default()
        });
        arena.push_node(oxium_protocol::NodeBuilder {
            parent_idx: Some(root),
            role: UiRole::Text,
            flags: oxium_protocol::node_flags::VISIBLE | oxium_protocol::node_flags::ENABLED,
            bounds: oxium_protocol::RectI16::new(10, 10, 200, 40),
            text: Some("Welcome"),
            ..Default::default()
        });
        arena.push_node(oxium_protocol::NodeBuilder {
            parent_idx: Some(root),
            role: UiRole::Button,
            flags: oxium_protocol::node_flags::VISIBLE | oxium_protocol::node_flags::CLICKABLE,
            bounds: oxium_protocol::RectI16::new(10, 60, 200, 80),
            test_id: Some("disabled_cta"),
            ..Default::default()
        });
        let digest = build_compact_llm_ui_digest(&arena);
        let elems = digest["semantic_elements"].as_array().unwrap();
        assert_eq!(elems.len(), 2);
        // Non-clickable enabled text node omits null keys, node_idx, clickable, enabled
        assert!(elems[0].get("node_idx").is_none());
        assert!(elems[0].get("test_id").is_none());
        assert!(elems[0].get("label").is_none());
        assert!(elems[0].get("placeholder").is_none());
        assert!(elems[0].get("clickable").is_none());
        assert!(elems[0].get("enabled").is_none());
        assert!(elems[0].get("bounds").is_some());
        // Disabled clickable button emits both clickable:true and enabled:false
        assert_eq!(elems[1]["clickable"], true);
        assert_eq!(elems[1]["enabled"], false);
        assert_eq!(elems[1]["test_id"], "disabled_cta");

        // 2. UTF-8 safe body truncation
        let (t, was_trunc) = truncate_body("hello world 🌍", 8);
        assert!(was_trunc);
        assert!(t.starts_with("hello wo...[truncated,"));
        let (u, not_trunc) = truncate_body("short", 0);
        assert!(!not_trunc);
        assert_eq!(u, "short");

        // 3. Verify core profile exposes 11 tools and blocks disabled tools cleanly
        let (c_io, s_io) = tokio::io::duplex(256 * 1024);
        let (s_r, s_w) = tokio::io::split(s_io);
        let (c_r, mut c_w) = tokio::io::split(c_io);
        let mut c_lines = BufReader::new(c_r);
        let core_task = tokio::spawn(async move {
            let mut mcp = OxiumMcpServer::with_profile("nonexistent-oxium.toml", McpProfile::Core);
            mcp.serve_stream(BufReader::new(s_r), s_w).await.unwrap();
        });
        async fn rpc(
            w: &mut (impl AsyncWrite + Unpin),
            r: &mut (impl AsyncBufRead + Unpin),
            req: Value,
        ) -> Value {
            let mut line = serde_json::to_vec(&req).unwrap();
            line.push(b'\n');
            w.write_all(&line).await.unwrap();
            w.flush().await.unwrap();
            let mut out = String::new();
            r.read_line(&mut out).await.unwrap();
            serde_json::from_str(&out).unwrap()
        }
        let core_list = rpc(
            &mut c_w,
            &mut c_lines,
            json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
        )
        .await;
        assert_eq!(core_list["result"]["tools"].as_array().unwrap().len(), 13);
        let blocked = rpc(
            &mut c_w,
            &mut c_lines,
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"oxium_device_control","arguments":{"op":"lock"}}}),
        )
        .await;
        assert_eq!(blocked["result"]["isError"], true);
        assert!(
            blocked["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("disabled in 'core' profile")
        );
        c_w.shutdown().await.unwrap();
        drop(c_w);
        drop(c_lines);
        core_task.await.unwrap();

        // 4. Full profile end-to-end checks: compact JSON, UI filter/hash/diff, act_batch,
        //    network summary/redaction/truncation, and generate_spec omitting code when written
        let (client_io, server_io) = tokio::io::duplex(256 * 1024);
        let (server_r, server_w) = tokio::io::split(server_io);
        let (client_r, mut client_w) = tokio::io::split(client_io);
        let mut client_lines = BufReader::new(client_r);
        let server_task = tokio::spawn(async move {
            let mut mcp = OxiumMcpServer::new("nonexistent-oxium.toml");
            mcp.serve_stream(BufReader::new(server_r), server_w)
                .await
                .unwrap();
        });

        let ui1_resp = rpc(
            &mut client_w,
            &mut client_lines,
            json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"oxium_inspect_ui","arguments":{"include_bounds":true}}}),
        )
        .await;
        let ui1_txt = ui1_resp["result"]["content"][0]["text"].as_str().unwrap();
        assert!(!ui1_txt.contains('\n'), "MCP JSON output must be compact");
        let ui1: Value = serde_json::from_str(ui1_txt).unwrap();
        let mut prev_hash = ui1["quiescence_hash"].as_str().unwrap().to_owned();

        // since_hash returns minimal unchanged payload once the virtual screen settles
        let mut saw_unchanged = false;
        for req_id in 2..6 {
            let ui_same_resp = rpc(
                &mut client_w,
                &mut client_lines,
                json!({"jsonrpc":"2.0","id":req_id,"method":"tools/call","params":{"name":"oxium_inspect_ui","arguments":{"since_hash":prev_hash}}}),
            )
            .await;
            let ui_same: Value = serde_json::from_str(
                ui_same_resp["result"]["content"][0]["text"].as_str().unwrap(),
            )
            .unwrap();
            if ui_same["unchanged"] == true {
                assert!(ui_same.get("semantic_elements").is_none());
                saw_unchanged = true;
                break;
            }
            prev_hash = ui_same["quiescence_hash"].as_str().unwrap().to_owned();
        }
        assert!(saw_unchanged, "expected since_hash to report unchanged once settled");

        // filter + limit + include_bounds:false
        let ui_filt_resp = rpc(
            &mut client_w,
            &mut client_lines,
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"oxium_inspect_ui","arguments":{"text_contains":"email","limit":1,"include_bounds":false}}}),
        )
        .await;
        let ui_filt: Value = serde_json::from_str(
            ui_filt_resp["result"]["content"][0]["text"].as_str().unwrap(),
        )
        .unwrap();
        assert_eq!(ui_filt["semantic_elements"].as_array().unwrap().len(), 1);
        assert!(ui_filt["semantic_elements"][0].get("bounds").is_none());

        // oxium_act_batch executes email + tap in ONE round-trip and returns post-action UI diff
        let batch_resp = rpc(
            &mut client_w,
            &mut client_lines,
            json!({
                "jsonrpc":"2.0","id":4,"method":"tools/call",
                "params":{
                    "name":"oxium_act_batch",
                    "arguments":{
                        "include_ui":"diff",
                        "steps":[
                            {"by":"test_id","value":"email_input","action":"type_text","text":"batch@oxium.dev"},
                            {"by":"test_id","value":"login_submit_btn","action":"tap"}
                        ]
                    }
                }
            }),
        )
        .await;
        assert_eq!(batch_resp["result"]["isError"], false);
        let batch: Value = serde_json::from_str(
            batch_resp["result"]["content"][0]["text"].as_str().unwrap(),
        )
        .unwrap();
        assert_eq!(batch["ok"], true);
        assert_eq!(batch["executed"], 2);
        assert_eq!(batch["verified_step_count"], 2);
        assert_eq!(batch["ui"]["diff"], true);

        // oxium_network_inspect summary_only omits headers and bodies
        let net_sum_resp = rpc(
            &mut client_w,
            &mut client_lines,
            json!({
                "jsonrpc":"2.0","id":5,"method":"tools/call",
                "params":{"name":"oxium_network_inspect","arguments":{"summary_only":true,"include_ws":false}}
            }),
        )
        .await;
        let net_sum: Value = serde_json::from_str(
            net_sum_resp["result"]["content"][0]["text"].as_str().unwrap(),
        )
        .unwrap();
        assert!(net_sum.get("ws_frames").is_none());
        if let Some(ex) = net_sum["exchanges"].as_array().and_then(|a| a.first()) {
            assert!(ex.get("request_headers").is_none());
            assert!(ex.get("response_body").is_none());
        }

        // oxium_generate_spec with write_spec_path omits inline code/mappings by default
        let tmp_dir = std::env::temp_dir().join(format!("oxium-mcp-gen-{}", std::process::id()));
        let spec_path = tmp_dir.join("test_batch.py");
        let mocks_dir = tmp_dir.join("mocks");
        let gen_resp = rpc(
            &mut client_w,
            &mut client_lines,
            json!({
                "jsonrpc":"2.0","id":6,"method":"tools/call",
                "params":{
                    "name":"oxium_generate_spec",
                    "arguments":{
                        "test_name":"batch_login",
                        "language":"python",
                        "write_spec_path":spec_path.to_string_lossy(),
                        "write_mocks_dir":mocks_dir.to_string_lossy()
                    }
                }
            }),
        )
        .await;
        let gen_val: Value = serde_json::from_str(
            gen_resp["result"]["content"][0]["text"].as_str().unwrap(),
        )
        .unwrap();
        assert!(gen_val.get("pytest_spec_code").is_none());
        assert!(gen_val.get("typescript_spec_code").is_none());
        assert!(gen_val.get("wiremock_mappings").is_none());
        assert!(!gen_val["written_files"].as_array().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&tmp_dir);

        // Dry-run oxium_generate_spec returns ONLY requested language
        let dry_resp = rpc(
            &mut client_w,
            &mut client_lines,
            json!({
                "jsonrpc":"2.0","id":7,"method":"tools/call",
                "params":{"name":"oxium_generate_spec","arguments":{"test_name":"batch_ts","language":"typescript"}}
            }),
        )
        .await;
        let dry: Value = serde_json::from_str(
            dry_resp["result"]["content"][0]["text"].as_str().unwrap(),
        )
        .unwrap();
        assert!(dry.get("typescript_spec_code").is_some());
        assert!(dry.get("pytest_spec_code").is_none());

        client_w.shutdown().await.unwrap();
        drop(client_w);
        drop(client_lines);
        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn mcp_hardening_sandbox_redaction_readonly_bounds_and_session_tools() {
        // 1. JSON body secret redaction (nested objects + arrays + *_token suffixes)
        let raw_body = r#"{"user":"alice","access_token":"secret123","nested":{"password":"pw","items":[{"api_key":"k1","safe":"ok"}]}}"#;
        let redacted = redact_body_string(raw_body);
        let parsed: Value = serde_json::from_str(&redacted).unwrap();
        assert_eq!(parsed["user"], "alice");
        assert_eq!(parsed["access_token"], "[REDACTED]");
        assert_eq!(parsed["nested"]["password"], "[REDACTED]");
        assert_eq!(parsed["nested"]["items"][0]["api_key"], "[REDACTED]");
        assert_eq!(parsed["nested"]["items"][0]["safe"], "ok");

        // 2. Bounded newline reader rejects oversized lines cleanly without OOM
        let mut big = vec![b'a'; 128];
        big.push(b'\n');
        let mut big_reader = BufReader::new(&big[..]);
        let res = read_bounded_line(&mut big_reader, 64).await.unwrap();
        assert_eq!(res, Some(None));
        let eof = read_bounded_line(&mut big_reader, 64).await.unwrap();
        assert_eq!(eof, None);

        // 3. Workspace root sandboxing blocks path traversal outside configured root
        let ws = std::env::temp_dir().join(format!("oxium-mcp-ws-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(&ws).unwrap();
        let mcp_sandbox = OxiumMcpServer::new("nonexistent-oxium.toml").with_workspace_root(&ws);
        let esc = mcp_sandbox.resolve_host_path("../outside.py", true);
        assert!(esc.is_err());
        assert!(esc.unwrap_err().contains("escapes configured workspace root"));
        let ok_rel = mcp_sandbox.resolve_host_path("tests/test_ok.py", true);
        assert!(ok_rel.is_ok());
        let nul = mcp_sandbox.resolve_host_path("bad\0path", true);
        assert!(nul.is_err());
        let _ = std::fs::remove_dir_all(&ws);

        // 4. --read-only mode filters tools/list to 7 safe tools and blocks mutations
        let (ro_c, ro_s) = tokio::io::duplex(256 * 1024);
        let (ro_sr, ro_sw) = tokio::io::split(ro_s);
        let (ro_cr, mut ro_cw) = tokio::io::split(ro_c);
        let mut ro_lines = BufReader::new(ro_cr);
        let ro_task = tokio::spawn(async move {
            let mut mcp = OxiumMcpServer::new("nonexistent-oxium.toml").with_read_only(true);
            mcp.serve_stream(BufReader::new(ro_sr), ro_sw).await.unwrap();
        });
        async fn rpc(
            w: &mut (impl AsyncWrite + Unpin),
            r: &mut (impl AsyncBufRead + Unpin),
            req: Value,
        ) -> Value {
            let mut line = serde_json::to_vec(&req).unwrap();
            line.push(b'\n');
            w.write_all(&line).await.unwrap();
            w.flush().await.unwrap();
            let mut out = String::new();
            r.read_line(&mut out).await.unwrap();
            serde_json::from_str(&out).unwrap()
        }
        let ro_list = rpc(
            &mut ro_cw,
            &mut ro_lines,
            json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
        )
        .await;
        assert_eq!(ro_list["result"]["tools"].as_array().unwrap().len(), 9);
        let ro_block = rpc(
            &mut ro_cw,
            &mut ro_lines,
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"oxium_act","arguments":{"action":"press_back"}}}),
        )
        .await;
        assert_eq!(ro_block["result"]["isError"], true);
        assert!(
            ro_block["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("--read-only")
        );
        ro_cw.shutdown().await.unwrap();
        drop(ro_cw);
        drop(ro_lines);
        ro_task.await.unwrap();

        // 5. Session status, disconnect, batch cap, and record:false
        let (c_io, s_io) = tokio::io::duplex(256 * 1024);
        let (s_r, s_w) = tokio::io::split(s_io);
        let (c_r, mut c_w) = tokio::io::split(c_io);
        let mut c_lines = BufReader::new(c_r);
        let task = tokio::spawn(async move {
            let mut mcp = OxiumMcpServer::new("nonexistent-oxium.toml");
            mcp.serve_stream(BufReader::new(s_r), s_w).await.unwrap();
        });

        let st0_resp = rpc(
            &mut c_w,
            &mut c_lines,
            json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"oxium_session_status","arguments":{}}}),
        )
        .await;
        let st0: Value = serde_json::from_str(
            st0_resp["result"]["content"][0]["text"].as_str().unwrap(),
        )
        .unwrap();
        assert_eq!(st0["connected"], false);

        // record:false skips adding to verified_steps
        let unrec_resp = rpc(
            &mut c_w,
            &mut c_lines,
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"oxium_act","arguments":{"action":"press_back","record":false}}}),
        )
        .await;
        let unrec: Value = serde_json::from_str(
            unrec_resp["result"]["content"][0]["text"].as_str().unwrap(),
        )
        .unwrap();
        assert_eq!(unrec["verified_step_count"], 0);

        // Oversized oxium_act_batch rejected
        let too_many: Vec<Value> = (0..=MAX_BATCH_STEPS)
            .map(|_| json!({"action":"press_back"}))
            .collect();
        let batch_err = rpc(
            &mut c_w,
            &mut c_lines,
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"oxium_act_batch","arguments":{"steps":too_many}}}),
        )
        .await;
        assert_eq!(batch_err["result"]["isError"], true);
        assert!(
            batch_err["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("exceeds maximum")
        );

        let disc_resp = rpc(
            &mut c_w,
            &mut c_lines,
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"oxium_disconnect","arguments":{}}}),
        )
        .await;
        let disc: Value = serde_json::from_str(
            disc_resp["result"]["content"][0]["text"].as_str().unwrap(),
        )
        .unwrap();
        assert_eq!(disc["connected"], false);

        c_w.shutdown().await.unwrap();
        drop(c_w);
        drop(c_lines);
        task.await.unwrap();
    }

    #[tokio::test]
    async fn mcp_uiautomation_parity_actions_and_controls() {
        // Verify parse_tool_action for all new UiAutomation variants
        assert!(matches!(
            parse_tool_action(&json!({"action":"global_action","global_action":"quick_settings"})),
            Ok(AtomicAction::GlobalAction { action: GlobalActionKind::QuickSettings })
        ));
        assert!(matches!(
            parse_tool_action(&json!({"action":"press_key_combo","key":"enter","meta_state":4096})),
            Ok(AtomicAction::PressKeyCombo { meta_state: 4096, .. })
        ));
        assert!(matches!(
            parse_tool_action(&json!({"action":"multi_touch_gesture","strokes":[{"points":[{"x":10,"y":20,"t_ms":0}]}]})),
            Ok(AtomicAction::MultiTouchGesture { .. })
        ));
        assert!(matches!(
            parse_tool_action(&json!({"action":"stylus_tap","x":100,"y":200,"pressure_percent":80})),
            Ok(AtomicAction::StylusTap { x: 100, y: 200, pressure_percent: Some(80) })
        ));
        assert!(matches!(
            parse_tool_action(&json!({"action":"hover_at","x":50,"y":60})),
            Ok(AtomicAction::HoverAt { x: 50, y: 60 })
        ));
        assert!(matches!(
            parse_tool_action(&json!({"action":"set_selection","start":1,"end":4})),
            Ok(AtomicAction::SetSelection { start: 1, end: 4 })
        ));
        assert!(matches!(
            parse_tool_action(&json!({"action":"clipboard_action","clipboard_op":"copy"})),
            Ok(AtomicAction::ClipboardAction { action: ClipboardActionKind::Copy })
        ));
        assert!(matches!(
            parse_tool_action(&json!({"action":"node_action","node_op":"expand"})),
            Ok(AtomicAction::NodeAction { action: NodeActionKind::Expand })
        ));
        assert!(matches!(
            parse_tool_action(&json!({"action":"custom_action","action_label":"Archive"})),
            Ok(AtomicAction::CustomAction { .. })
        ));

        // Exercise new oxium_device_control ops end-to-end on VirtualLoopback
        let mut srv = OxiumMcpServer::new("nonexistent-oxium.toml");
        let _ = srv
            .execute_tool("oxium_session_connect", &json!({"target":"virtual"}))
            .await
            .unwrap();

        for (op, extra) in [
            ("perform_global_action", json!({"action":"quick_settings"})),
            ("clear_cache", json!({})),
            ("find_focus", json!({"kind":"input"})),
            ("set_service_config", json!({"config":{"stream_events":true}})),
            ("wait_for_idle", json!({"idle_timeout_ms":50,"timeout_ms":500})),
            ("set_rotation", json!({"rotation":"unfreeze"})),
            ("frame_stats", json!({"stats_op":"get_animation"})),
            ("execute_and_wait_for_event", json!({"filter":{},"timeout_ms":500})),
            ("take_accessibility_events", json!({})),
            ("list_displays", json!({})),
            ("set_active_display", json!({"display_id": 2})),
            ("set_active_display", json!({"display_id": -1})),
            ("emulate_driving_state", json!({"state": "parked"})),
            ("emulate_driving_state", json!({"state": "drive"})),
            ("car_inject_rotary", json!({"clockwise": true, "steps": 2})),
            ("get_distraction_optimized_activities", json!({"package": "com.example.carapp"})),
            ("grant_permission_as_user", json!({"permission":"camera","user_id":10})),
            ("revoke_permission_as_user", json!({"permission":"camera","user_id":10})),
        ] {
            let mut args = json!({"op": op});
            if let (Some(a), Some(b)) = (args.as_object_mut(), extra.as_object()) {
                for (k, v) in b {
                    a.insert(k.clone(), v.clone());
                }
            }
            let res = srv
                .execute_tool("oxium_device_control", &args)
                .await
                .unwrap_or_else(|e| panic!("oxium_device_control op '{op}' failed: {e}"));
            let txt = res[0]["text"].as_str().unwrap();
            let parsed: Value = serde_json::from_str(txt).unwrap();
            assert_eq!(parsed["op"], op);
        }

        let act_res = srv
            .execute_tool(
                "oxium_act",
                &json!({"action":"global_action","global_action":"home"}),
            )
            .await
            .unwrap();
        let act_val: Value = serde_json::from_str(act_res[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(act_val["ok"], true);
    }

    #[tokio::test]
    async fn mcp_new_coverage_tools_and_hardening_guards() {
        let mut mcp = OxiumMcpServer::new("nonexistent-oxium.toml");

        // 1. oxium_list_devices (virtual always present even without adb/xcode)
        let list_res = mcp
            .execute_tool("oxium_list_devices", &json!({"platform": "all"}))
            .await
            .unwrap();
        let list_val: Value = serde_json::from_str(list_res[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(list_val["virtual"][0]["target"], "virtual");
        assert!(list_val.get("android").is_some());
        assert!(list_val.get("ios_simulators").is_some());

        // 2. oxium_network_expect (no_unmocked_requests + wait_quiescence)
        mcp.execute_tool(
            "oxium_network_expect",
            &json!({"kind": "no_unmocked_requests", "timeout_ms": 200}),
        )
        .await
        .unwrap();
        mcp.execute_tool(
            "oxium_network_expect",
            &json!({"op": "wait_quiescence", "timeout_ms": 100}),
        )
        .await
        .unwrap();

        // 3. oxium_grpc_control lifecycle
        let reg = mcp
            .execute_tool(
                "oxium_grpc_control",
                &json!({"op": "register", "service": "demo.Echo", "method": "Stream"}),
            )
            .await
            .unwrap();
        let reg_val: Value = serde_json::from_str(reg[0]["text"].as_str().unwrap()).unwrap();
        let cid = reg_val["channel_id"].as_str().unwrap();
        mcp.execute_tool(
            "oxium_grpc_control",
            &json!({"op": "push_base64", "channel_id": cid, "base64": "AQID"}),
        )
        .await
        .unwrap();
        let st = mcp
            .execute_tool("oxium_grpc_control", &json!({"op": "status", "channel_id": cid}))
            .await
            .unwrap();
        let st_val: Value = serde_json::from_str(st[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(st_val["service"], "demo.Echo");
        mcp.execute_tool(
            "oxium_grpc_control",
            &json!({"op": "close", "channel_id": cid, "message": "done"}),
        )
        .await
        .unwrap();
        mcp.execute_tool("oxium_grpc_control", &json!({"op": "frames", "limit": 10}))
            .await
            .unwrap();

        // 4. oxium_record_control start / take / stop
        mcp.execute_tool("oxium_record_control", &json!({"op": "start"}))
            .await
            .unwrap();
        mcp.execute_tool("oxium_record_control", &json!({"op": "take"}))
            .await
            .unwrap();
        mcp.execute_tool("oxium_record_control", &json!({"op": "stop"}))
            .await
            .unwrap();

        // 5. oxium_network_conditions mode / passthrough / idle ignore
        mcp.execute_tool(
            "oxium_network_conditions",
            &json!({"op": "set_mode", "mode": "hermetic"}),
        )
        .await
        .unwrap();
        mcp.execute_tool(
            "oxium_network_conditions",
            &json!({"op": "add_passthrough_host", "host": "pin.example.com"}),
        )
        .await
        .unwrap();
        mcp.execute_tool(
            "oxium_network_conditions",
            &json!({"op": "add_idle_ignore_url", "pattern": "/telemetry"}),
        )
        .await
        .unwrap();

        // 6. Hardening: invalid status, font scale, lat/lon, frame_stats op rejected
        assert!(mcp
            .execute_tool(
                "oxium_network_stub",
                &json!({"method": "GET", "url_path": "/bad", "status": 999}),
            )
            .await
            .is_err());
        assert!(mcp
            .execute_tool(
                "oxium_device_control",
                &json!({"op": "set_font_scale", "scale": 99.0}),
            )
            .await
            .is_err());
        assert!(mcp
            .execute_tool(
                "oxium_device_control",
                &json!({"op": "set_location", "lat": 95.0, "lon": 0.0}),
            )
            .await
            .is_err());
        assert!(mcp
            .execute_tool(
                "oxium_device_control",
                &json!({"op": "frame_stats", "stats_op": "drop_table"}),
            )
            .await
            .is_err());

        // 7. Hardening: NetworkInspectOptions bounds cannot be bypassed by -1 or 0
        let opts_neg = NetworkInspectOptions::from_args(&json!({"limit": -1, "max_body_bytes": 0}));
        assert_eq!(opts_neg.limit, Some(50));
        assert_eq!(opts_neg.max_body_bytes, MAX_BODY_BYTES_CAP);
        let opts_huge = NetworkInspectOptions::from_args(&json!({"limit": 999_999}));
        assert_eq!(opts_huge.limit, Some(MAX_NETWORK_LIMIT));

        // 8. Hardening: expanded secret redaction (camelCase, URL query, form-urlencoded)
        let redacted_json = redact_body_string(r#"{"accessToken":"abc","clientSecret":"xyz","ok":true}"#);
        assert!(redacted_json.contains("[REDACTED]"));
        assert!(!redacted_json.contains("abc"));
        assert!(!redacted_json.contains("xyz"));
        let redacted_url = redact_url_query("https://api.test/cb?code=1&access_token=secret&page=2");
        assert_eq!(
            redacted_url,
            "https://api.test/cb?code=1&access_token=[REDACTED]&page=2"
        );
        let redacted_form = redact_body_string("user=alice&password=hunter2&client_secret=s");
        assert_eq!(redacted_form, "user=alice&password=[REDACTED]&client_secret=[REDACTED]");

        // 9. render_single_step_dsl preserves selector case and snake_case method names
        let dsl_node = render_single_step_dsl(
            &Selector::test_id("MyList"),
            &AtomicAction::NodeAction {
                action: NodeActionKind::ScrollForward,
            },
        );
        assert_eq!(dsl_node, "app.id(\"MyList\").scroll_forward()");
        let dsl_clip = render_single_step_dsl(
            &Selector::test_id("TokenField"),
            &AtomicAction::ClipboardAction {
                action: ClipboardActionKind::Copy,
            },
        );
        assert_eq!(dsl_clip, "app.id(\"TokenField\").copy()");

        // 10. tools/call without params.name returns JSON-RPC -32602
        let resp = mcp
            .handle_rpc(JsonRpcRequest {
                jsonrpc: Some("2.0".into()),
                id: Some(json!(42)),
                method: "tools/call".into(),
                params: json!({}),
            })
            .await
            .unwrap();
        assert_eq!(resp.error.unwrap().code, -32602);
    }
}

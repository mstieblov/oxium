use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use parking_lot::RwLock;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

#[derive(Error, Debug)]
pub enum WireMockError {
    #[error("io error reading wiremock path {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("invalid wiremock json in {path}: {source}")]
    Json {
        path: PathBuf,
        source: serde_json::Error,
    },
    #[error("invalid regex pattern '{pattern}': {source}")]
    Regex {
        pattern: String,
        source: regex::Error,
    },
    #[error("invalid gRPC stub definition: {0}")]
    Grpc(#[from] crate::grpc::GrpcError),
}

/// WireMock-compatible value matcher (`equalTo`, `contains`, `matches`, `equalToJson`, `matchesJsonPath`).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ValueMatcher {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub equal_to: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub contains: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matches: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub equal_to_json: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matches_json_path: Option<String>,
}

impl ValueMatcher {
    pub fn matches_str(&self, candidate: &str) -> bool {
        if let Some(eq) = &self.equal_to
            && candidate != eq
        {
            return false;
        }
        if let Some(sub) = &self.contains
            && !candidate.contains(sub)
        {
            return false;
        }
        if let Some(pat) = &self.matches {
            let Ok(re) = Regex::new(pat) else {
                return false;
            };
            if !re.is_match(candidate) {
                return false;
            }
        }
        if self.equal_to_json.is_some() || self.matches_json_path.is_some() {
            let Ok(actual_json) = serde_json::from_str::<Value>(candidate) else {
                return false;
            };
            if let Some(expected_json) = &self.equal_to_json
                && &actual_json != expected_json
            {
                return false;
            }
            if let Some(path_expr) = &self.matches_json_path
                && !crate::graphql::matches_json_path(&actual_json, path_expr)
            {
                return false;
            }
        }
        true
    }
}

/// Standard WireMock `request` JSON block.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireMockRequestPattern {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url_pattern: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url_path_pattern: Option<String>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub headers: HashMap<String, ValueMatcher>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub query_parameters: HashMap<String, ValueMatcher>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub body_patterns: Vec<ValueMatcher>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub graphql: Option<crate::graphql::GraphQlMatcher>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub grpc: Option<crate::grpc::GrpcMatcher>,
}

/// Standard WireMock `response` JSON block.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireMockResponseDef {
    pub status: u16,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub headers: HashMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub json_body: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body_file_name: Option<String>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub fixed_delay_milliseconds: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub grpc: Option<crate::grpc::GrpcResponseDef>,
}

fn is_zero(v: &u64) -> bool {
    *v == 0
}

impl Default for WireMockResponseDef {
    fn default() -> Self {
        Self {
            status: 200,
            headers: HashMap::new(),
            body: None,
            json_body: None,
            body_file_name: None,
            fixed_delay_milliseconds: 0,
            grpc: None,
        }
    }
}

/// Standard WireMock JSON mapping file (`mappings/*.json`).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireMockMapping {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default = "default_priority")]
    pub priority: u32,
    pub request: WireMockRequestPattern,
    pub response: WireMockResponseDef,
    /// Optional sequential responses for retry testing (`First(503) -> Then(200)`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub response_sequence: Vec<WireMockResponseDef>,
}

fn default_priority() -> u32 {
    5
}

#[derive(Deserialize)]
struct MultiMappingsFile {
    mappings: Vec<WireMockMapping>,
}

#[derive(Clone, Debug)]
pub struct IncomingRequestView<'a> {
    pub method: &'a str,
    pub host: &'a str,
    pub path_and_query: &'a str,
    pub headers: &'a HashMap<String, String>,
    pub body: &'a [u8],
}

#[derive(Clone, Debug)]
pub struct ResolvedMockResponse {
    pub stub_id: String,
    pub status: u16,
    pub headers: HashMap<String, String>,
    pub body: Vec<u8>,
    pub delay_ms: u64,
    pub grpc: Option<crate::grpc::GrpcResponseDef>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CapturedExchange {
    pub started_mono_ms: u64,
    pub duration_ms: u64,
    pub method: String,
    pub scheme: String,
    pub host: String,
    pub path_and_query: String,
    pub request_headers: HashMap<String, String>,
    pub request_body: String,
    pub response_status: u16,
    pub response_headers: HashMap<String, String>,
    pub response_body: String,
    pub matched_stub_id: Option<String>,
}

impl CapturedExchange {
    /// Converts a live recorded HTTP exchange into a sanitized, replayable WireMock JSON mapping.
    pub fn to_wiremock_mapping(&self, redact_headers: &[String]) -> WireMockMapping {
        let path_only = self
            .path_and_query
            .split_once('?')
            .map_or(self.path_and_query.as_str(), |(p, _)| p);

        let mut resp_headers = self.response_headers.clone();
        for h in redact_headers {
            let lower = h.to_ascii_lowercase();
            resp_headers.retain(|k, _| k.to_ascii_lowercase() != lower);
        }
        // Strip hop-by-hop framing headers so hyper re-frames cleanly on replay
        resp_headers.retain(|k, _| {
            !matches!(
                k.to_ascii_lowercase().as_str(),
                "transfer-encoding" | "content-length" | "connection"
            )
        });

        let json_body = serde_json::from_str::<Value>(&self.response_body).ok();
        let body = if json_body.is_some() {
            None
        } else {
            Some(self.response_body.clone())
        };

        WireMockMapping {
            id: None,
            name: Some(format!("Recorded {} {}", self.method, path_only)),
            priority: 5,
            request: WireMockRequestPattern {
                method: Some(self.method.clone()),
                url: Some(self.path_and_query.clone()),
                ..Default::default()
            },
            response: WireMockResponseDef {
                status: self.response_status,
                headers: resp_headers,
                body,
                json_body,
                body_file_name: None,
                fixed_delay_milliseconds: 0,
                grpc: None,
            },
            response_sequence: Vec::new(),
        }
    }
}

struct CompiledStub {
    id: String,
    dynamic: bool,
    mapping: WireMockMapping,
    files_root: Option<PathBuf>,
    calls: AtomicU64,
}

impl CompiledStub {
    fn matches(&self, req: &IncomingRequestView<'_>) -> bool {
        self.matches_with_pairs(req, None)
    }

    fn matches_with_pairs(
        &self,
        req: &IncomingRequestView<'_>,
        header_pairs: Option<&[(String, String)]>,
    ) -> bool {
        let pat = &self.mapping.request;

        if let Some(m) = &pat.method
            && !m.eq_ignore_ascii_case("ANY")
            && !m.eq_ignore_ascii_case(req.method)
        {
            return false;
        }

        if let Some(expected_host) = &pat.host {
            let clean_host = req.host.split_once(':').map_or(req.host, |(h, _)| h);
            if !clean_host.eq_ignore_ascii_case(expected_host)
                && !req.host.eq_ignore_ascii_case(expected_host)
            {
                return false;
            }
        }

        let (path_only, query_str) = req
            .path_and_query
            .split_once('?')
            .unwrap_or((req.path_and_query, ""));

        if let Some(exact_url) = &pat.url
            && req.path_and_query != exact_url
        {
            return false;
        }
        if let Some(exact_path) = &pat.url_path
            && path_only != exact_path
        {
            return false;
        }
        if let Some(url_re) = &pat.url_pattern {
            let Ok(re) = Regex::new(url_re) else {
                return false;
            };
            if !re.is_match(req.path_and_query) {
                return false;
            }
        }
        if let Some(path_re) = &pat.url_path_pattern {
            let Ok(re) = Regex::new(path_re) else {
                return false;
            };
            if !re.is_match(path_only) {
                return false;
            }
        }

        if !pat.query_parameters.is_empty() {
            let parsed_qp = parse_query_map(query_str);
            for (k, matcher) in &pat.query_parameters {
                let Some(val) = parsed_qp.get(k) else {
                    return false;
                };
                if !matcher.matches_str(val) {
                    return false;
                }
            }
        }

        for (hk, matcher) in &pat.headers {
            let lower = hk.to_ascii_lowercase();
            let found = req
                .headers
                .iter()
                .find(|(k, _)| k.to_ascii_lowercase() == lower)
                .map(|(_, v)| v.as_str());
            let Some(val) = found else {
                return false;
            };
            if !matcher.matches_str(val) {
                return false;
            }
        }

        if !pat.body_patterns.is_empty() {
            let body_str = String::from_utf8_lossy(req.body);
            for bm in &pat.body_patterns {
                if !bm.matches_str(&body_str) {
                    return false;
                }
            }
        }

        if let Some(gql) = &pat.graphql
            && !gql.matches_http_request(req.method, query_str, req.headers, req.body)
        {
            return false;
        }

        if let Some(grpc) = &pat.grpc {
            let matched = if let Some(pairs) = header_pairs {
                grpc.matches_header_pairs(req.path_and_query, pairs, req.body)
            } else {
                grpc.matches_http_request(req.path_and_query, req.headers, req.body)
            };
            if !matched {
                return false;
            }
        }

        true
    }

    fn materialize_response(&self, call_idx: u64) -> ResolvedMockResponse {
        let def = if !self.mapping.response_sequence.is_empty() {
            let last_idx = self.mapping.response_sequence.len() - 1;
            let pick = (call_idx as usize).min(last_idx);
            &self.mapping.response_sequence[pick]
        } else {
            &self.mapping.response
        };

        let mut headers = def.headers.clone();
        let body = if let Some(json_val) = &def.json_body {
            if !headers
                .keys()
                .any(|k| k.eq_ignore_ascii_case("content-type"))
            {
                headers.insert("content-type".into(), "application/json".into());
            }
            serde_json::to_vec(json_val).unwrap_or_default()
        } else if let Some(file_name) = &def.body_file_name {
            if let Some(root) = &self.files_root {
                fs::read(root.join(file_name)).unwrap_or_default()
            } else {
                Vec::new()
            }
        } else if let Some(text) = &def.body {
            text.as_bytes().to_vec()
        } else {
            Vec::new()
        };

        ResolvedMockResponse {
            stub_id: self.id.clone(),
            status: def.status,
            headers,
            body,
            delay_ms: def.fixed_delay_milliseconds,
            grpc: def.grpc.clone(),
        }
    }
}

fn extract_host_only(authority: &str) -> &str {
    if let Some(rest) = authority.strip_prefix('[')
        && let Some((ipv6, _)) = rest.split_once(']')
    {
        return ipv6;
    }
    authority.rsplit_once(':').map_or(authority, |(h, _)| h)
}

fn parse_query_map(query: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        map.insert(k.to_owned(), v.to_owned());
    }
    map
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NetworkMode {
    Passthrough,
    Hybrid,
    Hermetic,
}

/// Per-device hermetic network emulation conditions applied inside `MitmProxyServer`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct NetworkConditions {
    #[serde(default)]
    pub offline: bool,
    #[serde(default)]
    pub latency_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub download_kbps: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upload_kbps: Option<u32>,
    /// Percentage (`0..=100`) of requests dropped with HTTP `503` (deterministic cadence).
    #[serde(default)]
    pub packet_loss_percent: u8,
}

use crate::grpc::GrpcHub;
use crate::websocket::WsHub;

/// Metadata for a currently active (in-flight) HTTP/HTTPS request tracked by the quiescence gate.
#[derive(Clone, Debug)]
struct InFlightEntry {
    id: u64,
    method: String,
    url: String,
    path_only: String,
    stub_id: Option<String>,
}

/// Thread-safe, per-device isolated WireMock store + WebSocket hub + network flight recorder.
#[derive(Clone)]
pub struct WireMockStore {
    mode: Arc<RwLock<NetworkMode>>,
    default_conditions: Arc<RwLock<NetworkConditions>>,
    conditions: Arc<RwLock<NetworkConditions>>,
    condition_seq: Arc<AtomicU64>,
    stubs: Arc<RwLock<Vec<Arc<CompiledStub>>>>,
    exchanges: Arc<RwLock<Vec<CapturedExchange>>>,
    passthrough_hosts: Arc<RwLock<Vec<String>>>,
    idle_ignore_urls: Arc<RwLock<Vec<String>>>,
    idle_ignore_urls_dynamic: Arc<RwLock<Vec<String>>>,
    upstream_roots_der: Arc<RwLock<Vec<Vec<u8>>>>,
    ws_hub: WsHub,
    grpc_hub: GrpcHub,
    next_id: Arc<AtomicU64>,
    next_flight_id: Arc<AtomicU64>,
    in_flight: Arc<AtomicU64>,
    in_flight_entries: Arc<RwLock<Vec<InFlightEntry>>>,
}

impl Default for WireMockStore {
    fn default() -> Self {
        Self::new(NetworkMode::Hybrid)
    }
}

impl WireMockStore {
    pub fn new(mode: NetworkMode) -> Self {
        Self {
            mode: Arc::new(RwLock::new(mode)),
            default_conditions: Arc::new(RwLock::new(NetworkConditions::default())),
            conditions: Arc::new(RwLock::new(NetworkConditions::default())),
            condition_seq: Arc::new(AtomicU64::new(0)),
            stubs: Arc::new(RwLock::new(Vec::new())),
            exchanges: Arc::new(RwLock::new(Vec::new())),
            passthrough_hosts: Arc::new(RwLock::new(Vec::new())),
            idle_ignore_urls: Arc::new(RwLock::new(Vec::new())),
            idle_ignore_urls_dynamic: Arc::new(RwLock::new(Vec::new())),
            upstream_roots_der: Arc::new(RwLock::new(Vec::new())),
            ws_hub: WsHub::new(),
            grpc_hub: GrpcHub::new(),
            next_id: Arc::new(AtomicU64::new(1)),
            next_flight_id: Arc::new(AtomicU64::new(1)),
            in_flight: Arc::new(AtomicU64::new(0)),
            in_flight_entries: Arc::new(RwLock::new(Vec::new())),
        }
    }

    /// Sets baseline network conditions loaded from `oxium.toml` and activates them immediately.
    /// Per-test `set_conditions` overrides are restored back to this baseline by `clear_conditions`.
    pub fn set_default_conditions(&self, conditions: NetworkConditions) {
        *self.default_conditions.write() = conditions.clone();
        *self.conditions.write() = conditions;
    }

    /// Configures per-device offline mode, added latency, bandwidth caps, and packet loss.
    pub fn set_conditions(&self, conditions: NetworkConditions) {
        *self.conditions.write() = conditions;
    }

    pub fn conditions(&self) -> NetworkConditions {
        self.conditions.read().clone()
    }

    pub fn clear_conditions(&self) {
        let base = self.default_conditions.read().clone();
        *self.conditions.write() = base;
    }

    /// Returns `true` if this request should be dropped due to configured `packet_loss_percent`.
    pub fn should_drop_for_packet_loss(&self, pct: u8) -> bool {
        if pct == 0 {
            return false;
        }
        if pct >= 100 {
            return true;
        }
        let seq = self.condition_seq.fetch_add(1, Ordering::Relaxed);
        ((seq * 37 + 13) % 100) < u64::from(pct)
    }

    /// Configures hostnames or `*.domain.tld` wildcards that bypass TLS MITM leaf-cert termination
    /// via transparent TCP splicing (used for cert-pinned third-party SDKs).
    pub fn set_passthrough_hosts(&self, hosts: Vec<String>) {
        let normalized: Vec<String> = hosts
            .into_iter()
            .map(|h| h.trim().to_ascii_lowercase())
            .filter(|h| !h.is_empty())
            .collect();
        *self.passthrough_hosts.write() = normalized;
    }

    pub fn add_passthrough_host(&self, host_pattern: impl Into<String>) {
        let pat = host_pattern.into().trim().to_ascii_lowercase();
        if pat.is_empty() {
            return;
        }
        let mut guard = self.passthrough_hosts.write();
        if !guard.contains(&pat) {
            guard.push(pat);
        }
    }

    pub fn passthrough_hosts(&self) -> Vec<String> {
        self.passthrough_hosts.read().clone()
    }

    /// Registers an additional trusted Root CA DER certificate for `Hybrid` / `Passthrough` upstream HTTPS calls.
    pub fn add_upstream_root_der(&self, cert_der: Vec<u8>) {
        self.upstream_roots_der.write().push(cert_der);
    }

    pub fn upstream_roots_der(&self) -> Vec<Vec<u8>> {
        self.upstream_roots_der.read().clone()
    }

    /// Checks whether `authority` (`host` or `host:port`) matches any configured `passthrough_hosts` pattern.
    pub fn is_passthrough_host(&self, authority: &str) -> bool {
        let host_only = extract_host_only(authority).to_ascii_lowercase();
        let guard = self.passthrough_hosts.read();
        for pat in guard.iter() {
            if pat == "*" || pat == &host_only || pat == &authority.to_ascii_lowercase() {
                return true;
            }
            if let Some(suffix) = pat.strip_prefix("*.") {
                if host_only == suffix || host_only.ends_with(&format!(".{suffix}")) {
                    return true;
                }
            } else if let Some(suffix) = pat.strip_prefix('.')
                && (host_only == suffix || host_only.ends_with(&format!(".{suffix}")))
            {
                return true;
            }
        }
        false
    }

    pub fn ws_hub(&self) -> &WsHub {
        &self.ws_hub
    }

    pub fn grpc_hub(&self) -> &GrpcHub {
        &self.grpc_hub
    }

    pub fn mode(&self) -> NetworkMode {
        *self.mode.read()
    }

    pub fn set_mode(&self, mode: NetworkMode) {
        *self.mode.write() = mode;
    }

    /// Configures URL patterns excluded from the network quiescence (`in_flight`) gate.
    /// Patterns are case-insensitive; `*` matches any sequence of characters.
    pub fn set_idle_ignore_urls(&self, patterns: Vec<String>) {
        let normalized: Vec<String> = patterns
            .into_iter()
            .map(|p| p.trim().to_ascii_lowercase())
            .filter(|p| !p.is_empty())
            .collect();
        *self.idle_ignore_urls.write() = normalized;
    }

    /// Adds a per-test URL pattern excluded from the network quiescence (`in_flight`) gate.
    /// Cleared automatically by [`Self::reset_test_scope`].
    pub fn add_idle_ignore_url(&self, pattern: impl Into<String>) {
        let pat = pattern.into().trim().to_ascii_lowercase();
        if pat.is_empty() {
            return;
        }
        let mut guard = self.idle_ignore_urls_dynamic.write();
        if !guard.contains(&pat) {
            guard.push(pat);
        }
    }

    /// Returns all active (config + per-test) URL patterns excluded from network idle checks.
    pub fn idle_ignore_urls(&self) -> Vec<String> {
        let mut out = self.idle_ignore_urls.read().clone();
        for pat in self.idle_ignore_urls_dynamic.read().iter() {
            if !out.contains(pat) {
                out.push(pat.clone());
            }
        }
        out
    }

    /// Returns `true` if `host` / `path_and_query` matches any configured idle-ignore pattern.
    pub fn is_idle_ignored(&self, host: &str, path_and_query: &str) -> bool {
        let cfg = self.idle_ignore_urls.read();
        let dyn_pats = self.idle_ignore_urls_dynamic.read();
        if cfg.is_empty() && dyn_pats.is_empty() {
            return false;
        }
        let path_lower = path_and_query.to_ascii_lowercase();
        let full_lower = format!("{}{}", host.to_ascii_lowercase(), path_lower);
        let matches = |pat: &str| {
            if pat.contains('*') {
                wildcard_match(pat, &path_lower) || wildcard_match(pat, &full_lower)
            } else {
                path_lower.contains(pat) || full_lower.contains(pat)
            }
        };
        cfg.iter().any(|p| matches(p)) || dyn_pats.iter().any(|p| matches(p))
    }

    pub fn in_flight_count(&self) -> u64 {
        self.in_flight.load(Ordering::Acquire)
    }

    /// Returns human-readable `"METHOD url"` descriptions of currently active in-flight requests.
    pub fn in_flight_urls(&self) -> Vec<String> {
        self.in_flight_entries
            .read()
            .iter()
            .map(|e| format!("{} {}", e.method, e.url))
            .collect()
    }

    /// Counts active in-flight requests matched against `stub_id`.
    pub fn in_flight_count_for_stub(&self, stub_id: &str) -> usize {
        self.in_flight_entries
            .read()
            .iter()
            .filter(|e| e.stub_id.as_deref() == Some(stub_id))
            .count()
    }

    /// Counts active in-flight requests matching `method` and exact URL path (without query string).
    pub fn in_flight_count_for_endpoint(&self, method: &str, url_path: &str) -> usize {
        self.in_flight_entries
            .read()
            .iter()
            .filter(|e| e.method.eq_ignore_ascii_case(method) && e.path_only == url_path)
            .count()
    }

    pub(crate) fn begin_in_flight(&self, method: &str, url: &str, path_only: &str) -> u64 {
        let id = self.next_flight_id.fetch_add(1, Ordering::Relaxed);
        self.in_flight_entries.write().push(InFlightEntry {
            id,
            method: method.to_owned(),
            url: url.to_owned(),
            path_only: path_only.to_owned(),
            stub_id: None,
        });
        self.in_flight.fetch_add(1, Ordering::AcqRel);
        id
    }

    pub(crate) fn set_in_flight_stub(&self, id: u64, stub_id: String) {
        let mut guard = self.in_flight_entries.write();
        if let Some(entry) = guard.iter_mut().find(|e| e.id == id) {
            entry.stub_id = Some(stub_id);
        }
    }

    pub(crate) fn end_in_flight(&self, id: u64) {
        let removed = {
            let mut guard = self.in_flight_entries.write();
            if let Some(pos) = guard.iter().position(|e| e.id == id) {
                guard.swap_remove(pos);
                true
            } else {
                false
            }
        };
        if removed {
            self.in_flight.fetch_sub(1, Ordering::AcqRel);
        }
    }

    /// Loads standard WireMock `mappings/*.json` (and `__files/*`) from a directory.
    pub fn load_wiremock_dir(&self, dir: impl AsRef<Path>) -> Result<usize, WireMockError> {
        let dir = dir.as_ref();
        if !dir.exists() {
            return Ok(0);
        }
        let mappings_dir = if dir.join("mappings").is_dir() {
            dir.join("mappings")
        } else {
            dir.to_path_buf()
        };
        let files_root = if dir.join("__files").is_dir() {
            Some(dir.join("__files"))
        } else {
            Some(dir.to_path_buf())
        };

        let raw_entries = fs::read_dir(&mappings_dir).map_err(|source| WireMockError::Io {
            path: mappings_dir.clone(),
            source,
        })?;
        let mut paths = Vec::new();
        for entry in raw_entries {
            let entry = entry.map_err(|source| WireMockError::Io {
                path: mappings_dir.clone(),
                source,
            })?;
            paths.push(entry.path());
        }
        paths.sort();

        let mut loaded = 0usize;
        for path in paths {
            if path.extension().and_then(|s| s.to_str()) != Some("json") {
                continue;
            }
            let raw = fs::read_to_string(&path).map_err(|source| WireMockError::Io {
                path: path.clone(),
                source,
            })?;

            let parsed_list = if let Ok(multi) = serde_json::from_str::<MultiMappingsFile>(&raw) {
                multi.mappings
            } else {
                let single: WireMockMapping =
                    serde_json::from_str(&raw).map_err(|source| WireMockError::Json {
                        path: path.clone(),
                        source,
                    })?;
                vec![single]
            };

            for mapping in parsed_list {
                self.insert_stub(mapping, files_root.clone(), false)?;
                loaded += 1;
            }
        }
        Ok(loaded)
    }

    /// Registers a dynamic per-test stub (automatically cleared by `reset_dynamic_stubs()`).
    pub fn register_dynamic_stub(&self, mut mapping: WireMockMapping) -> Result<String, WireMockError> {
        if mapping.priority == 5 {
            mapping.priority = 1; // Dynamic per-test stubs override baseline static mappings
        }
        self.insert_stub(mapping, None, true)
    }

    fn insert_stub(
        &self,
        mapping: WireMockMapping,
        files_root: Option<PathBuf>,
        dynamic: bool,
    ) -> Result<String, WireMockError> {
        // Validate regex patterns eagerly at registration time
        for pat in [
            mapping.request.url_pattern.as_deref(),
            mapping.request.url_path_pattern.as_deref(),
        ]
        .into_iter()
        .flatten()
        {
            Regex::new(pat).map_err(|source| WireMockError::Regex {
                pattern: pat.to_owned(),
                source,
            })?;
        }

        // Validate gRPC response definitions eagerly at registration time
        if let Some(grpc) = &mapping.response.grpc {
            grpc.validate()?;
        }
        for seq_def in &mapping.response_sequence {
            if let Some(grpc) = &seq_def.grpc {
                grpc.validate()?;
            }
        }

        let id = mapping.id.clone().unwrap_or_else(|| {
            let n = self.next_id.fetch_add(1, Ordering::Relaxed);
            format!("stub-{n}")
        });

        let compiled = Arc::new(CompiledStub {
            id: id.clone(),
            dynamic,
            mapping,
            files_root,
            calls: AtomicU64::new(0),
        });

        let mut guard = self.stubs.write();
        if dynamic {
            // Newer dynamic overrides take precedence over earlier dynamic stubs of the same priority
            guard.insert(0, compiled);
        } else {
            guard.push(compiled);
        }
        guard.sort_by_key(|s| s.mapping.priority);
        Ok(id)
    }

    pub fn match_request(&self, req: &IncomingRequestView<'_>) -> Option<ResolvedMockResponse> {
        let guard = self.stubs.read();
        for stub in guard.iter() {
            if stub.matches(req) {
                let call_idx = stub.calls.fetch_add(1, Ordering::AcqRel);
                return Some(stub.materialize_response(call_idx));
            }
        }
        None
    }

    /// Matches a request using full duplicate-preserving header pairs (for repeated HTTP/2 / gRPC metadata keys).
    pub fn match_request_with_header_pairs(
        &self,
        req: &IncomingRequestView<'_>,
        header_pairs: &[(String, String)],
    ) -> Option<ResolvedMockResponse> {
        let guard = self.stubs.read();
        for stub in guard.iter() {
            if stub.matches_with_pairs(req, Some(header_pairs)) {
                let call_idx = stub.calls.fetch_add(1, Ordering::AcqRel);
                return Some(stub.materialize_response(call_idx));
            }
        }
        None
    }

    pub fn stub_call_count(&self, stub_id: &str) -> u64 {
        let guard = self.stubs.read();
        guard
            .iter()
            .find(|s| s.id == stub_id)
            .map_or(0, |s| s.calls.load(Ordering::Acquire))
    }

    /// Clears dynamic per-test stubs and captured exchange history while keeping static WireMock files.
    pub fn reset_test_scope(&self) {
        {
            let mut guard = self.stubs.write();
            guard.retain(|s| !s.dynamic);
            for s in guard.iter() {
                s.calls.store(0, Ordering::Release);
            }
        }
        self.exchanges.write().clear();
        self.idle_ignore_urls_dynamic.write().clear();
        self.ws_hub.reset_test_scope();
        self.grpc_hub.reset_test_scope();
    }

    pub fn record_exchange(&self, exchange: CapturedExchange) {
        self.exchanges.write().push(exchange);
    }

    pub fn captured_exchanges(&self) -> Vec<CapturedExchange> {
        self.exchanges.read().clone()
    }
}

/// Iterative `*`-wildcard matcher (case already normalized by caller).
fn wildcard_match(pattern: &str, text: &str) -> bool {
    let p = pattern.as_bytes();
    let t = text.as_bytes();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_idx: Option<usize> = None;
    let mut match_idx = 0usize;

    while ti < t.len() {
        if pi < p.len() && p[pi] == t[ti] {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == b'*' {
            star_idx = Some(pi);
            match_idx = ti;
            pi += 1;
        } else if let Some(star) = star_idx {
            pi = star + 1;
            match_idx += 1;
            ti = match_idx;
        } else {
            return false;
        }
    }

    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }
    pi == p.len()
}

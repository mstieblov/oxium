//! gRPC over HTTP/2 and gRPC-Web wire framing, status codes, declarative request matching,
//! bounded protobuf wire-field inspection, and interactive streaming mock hub (`GrpcHub`).
//!
//! All parsing is strictly bounded and panic-free (no `.unwrap()` / `.expect()` on untrusted input).

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::sync::mpsc;

use crate::wiremock::ValueMatcher;

/// Length of the standard gRPC length-prefixed message header: `[compressed: u8][length: u32 BE]`.
pub const GRPC_FRAME_HEADER_LEN: usize = 5;
/// Default maximum single gRPC frame payload size (4 MiB, matching grpc-core default).
pub const MAX_GRPC_FRAME_BYTES: usize = 4 * 1024 * 1024;
/// Maximum number of frames decoded from a single buffered gRPC/gRPC-Web body.
pub const MAX_GRPC_FRAMES_PER_MESSAGE: usize = 4_096;
/// Maximum decoded gRPC-Web trailers frame size (64 KiB).
pub const MAX_GRPC_TRAILER_BYTES: usize = 64 * 1024;
/// Maximum protobuf fields inspected by `peek_proto_string_fields`.
pub const MAX_PROTO_FIELDS_SCANNED: usize = 256;
/// gRPC-Web flag bit marking a frame as the trailing headers block (`0x80`).
pub const GRPC_WEB_TRAILER_FLAG: u8 = 0x80;

/// Errors returned by gRPC framing, decoding, or validation helpers.
#[derive(Error, Debug, Clone, PartialEq, Eq)]
pub enum GrpcError {
    #[error("truncated gRPC frame header: expected 5 bytes, got {0}")]
    TruncatedHeader(usize),
    #[error("truncated gRPC frame payload: expected {expected} bytes, got {actual}")]
    TruncatedPayload { expected: usize, actual: usize },
    #[error("gRPC frame size {size} exceeds max limit {max}")]
    FrameTooLarge { size: usize, max: usize },
    #[error("gRPC message exceeded max frame count {0}")]
    TooManyFrames(usize),
    #[error("invalid gRPC-Web base64 payload: {0}")]
    InvalidBase64(String),
    #[error("invalid UTF-8 in gRPC trailers frame")]
    InvalidUtf8,
    #[error("invalid gRPC status code: {0}")]
    InvalidStatusCode(u8),
}

/// Detected gRPC wire transport variant from HTTP `content-type`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GrpcProtocol {
    /// Native gRPC over HTTP/2 (`application/grpc`, `application/grpc+proto`, etc.).
    Grpc,
    /// Binary gRPC-Web (`application/grpc-web`, `application/grpc-web+proto`, etc.).
    GrpcWeb,
    /// Base64-encoded gRPC-Web (`application/grpc-web-text`, `application/grpc-web-text+proto`, etc.).
    GrpcWebText,
}

impl GrpcProtocol {
    pub fn is_grpc_web(self) -> bool {
        matches!(self, Self::GrpcWeb | Self::GrpcWebText)
    }

    pub fn is_text(self) -> bool {
        matches!(self, Self::GrpcWebText)
    }

    pub fn default_content_type(self) -> &'static str {
        match self {
            Self::Grpc => "application/grpc",
            Self::GrpcWeb => "application/grpc-web+proto",
            Self::GrpcWebText => "application/grpc-web-text+proto",
        }
    }
}

/// Canonical gRPC status codes (0..=16) per https://grpc.github.io/grpc/core/md_doc_statuscodes.html.
#[repr(u8)]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum GrpcStatus {
    Ok = 0,
    Cancelled = 1,
    Unknown = 2,
    InvalidArgument = 3,
    DeadlineExceeded = 4,
    NotFound = 5,
    AlreadyExists = 6,
    PermissionDenied = 7,
    ResourceExhausted = 8,
    FailedPrecondition = 9,
    Aborted = 10,
    OutOfRange = 11,
    Unimplemented = 12,
    Internal = 13,
    Unavailable = 14,
    DataLoss = 15,
    Unauthenticated = 16,
}

impl GrpcStatus {
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    pub fn from_u8(code: u8) -> Result<Self, GrpcError> {
        match code {
            0 => Ok(Self::Ok),
            1 => Ok(Self::Cancelled),
            2 => Ok(Self::Unknown),
            3 => Ok(Self::InvalidArgument),
            4 => Ok(Self::DeadlineExceeded),
            5 => Ok(Self::NotFound),
            6 => Ok(Self::AlreadyExists),
            7 => Ok(Self::PermissionDenied),
            8 => Ok(Self::ResourceExhausted),
            9 => Ok(Self::FailedPrecondition),
            10 => Ok(Self::Aborted),
            11 => Ok(Self::OutOfRange),
            12 => Ok(Self::Unimplemented),
            13 => Ok(Self::Internal),
            14 => Ok(Self::Unavailable),
            15 => Ok(Self::DataLoss),
            16 => Ok(Self::Unauthenticated),
            other => Err(GrpcError::InvalidStatusCode(other)),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "OK",
            Self::Cancelled => "CANCELLED",
            Self::Unknown => "UNKNOWN",
            Self::InvalidArgument => "INVALID_ARGUMENT",
            Self::DeadlineExceeded => "DEADLINE_EXCEEDED",
            Self::NotFound => "NOT_FOUND",
            Self::AlreadyExists => "ALREADY_EXISTS",
            Self::PermissionDenied => "PERMISSION_DENIED",
            Self::ResourceExhausted => "RESOURCE_EXHAUSTED",
            Self::FailedPrecondition => "FAILED_PRECONDITION",
            Self::Aborted => "ABORTED",
            Self::OutOfRange => "OUT_OF_RANGE",
            Self::Unimplemented => "UNIMPLEMENTED",
            Self::Internal => "INTERNAL",
            Self::Unavailable => "UNAVAILABLE",
            Self::DataLoss => "DATA_LOSS",
            Self::Unauthenticated => "UNAUTHENTICATED",
        }
    }

    pub fn as_header_value(self) -> &'static str {
        match self {
            Self::Ok => "0",
            Self::Cancelled => "1",
            Self::Unknown => "2",
            Self::InvalidArgument => "3",
            Self::DeadlineExceeded => "4",
            Self::NotFound => "5",
            Self::AlreadyExists => "6",
            Self::PermissionDenied => "7",
            Self::ResourceExhausted => "8",
            Self::FailedPrecondition => "9",
            Self::Aborted => "10",
            Self::OutOfRange => "11",
            Self::Unimplemented => "12",
            Self::Internal => "13",
            Self::Unavailable => "14",
            Self::DataLoss => "15",
            Self::Unauthenticated => "16",
        }
    }
}

/// Detects gRPC / gRPC-Web / gRPC-Web-Text from a `content-type` header value.
pub fn detect_grpc_content_type(content_type: &str) -> Option<GrpcProtocol> {
    let media_type = content_type
        .split_once(';')
        .map_or(content_type, |(m, _)| m)
        .trim()
        .to_ascii_lowercase();

    if media_type == "application/grpc-web-text"
        || media_type.starts_with("application/grpc-web-text+")
    {
        Some(GrpcProtocol::GrpcWebText)
    } else if media_type == "application/grpc-web"
        || media_type.starts_with("application/grpc-web+")
    {
        Some(GrpcProtocol::GrpcWeb)
    } else if media_type == "application/grpc" || media_type.starts_with("application/grpc+") {
        Some(GrpcProtocol::Grpc)
    } else {
        None
    }
}

/// Detects gRPC protocol from a `HashMap<String, String>` of request headers.
pub fn detect_grpc_protocol(headers: &HashMap<String, String>) -> Option<GrpcProtocol> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
        .and_then(|(_, v)| detect_grpc_content_type(v))
}

/// Detects gRPC protocol from an `http::HeaderMap`.
pub fn detect_grpc_protocol_headers(headers: &http::HeaderMap) -> Option<GrpcProtocol> {
    headers
        .get(http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(detect_grpc_content_type)
}

/// Parses a gRPC request path (`/package.Service/Method` or `/Service/Method`) into `(service, method)`.
/// Query strings (if present) are ignored. Returns `None` for invalid paths.
pub fn parse_grpc_path(path_and_query: &str) -> Option<(String, String)> {
    let path_only = path_and_query
        .split_once('?')
        .map_or(path_and_query, |(p, _)| p);
    let stripped = path_only.strip_prefix('/')?;
    let (service, method) = stripped.split_once('/')?;
    if service.is_empty()
        || method.is_empty()
        || method.contains('/')
        || service.chars().any(char::is_whitespace)
        || method.chars().any(char::is_whitespace)
    {
        return None;
    }
    Some((service.to_owned(), method.to_owned()))
}

/// Percent-encodes `grpc-message` per the gRPC over HTTP/2 specification.
pub fn percent_encode_grpc_message(msg: &str) -> String {
    let mut out = String::with_capacity(msg.len());
    for b in msg.bytes() {
        if (0x20..=0x7E).contains(&b) && b != b'%' {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(nibble_to_upper_hex(b >> 4));
            out.push(nibble_to_upper_hex(b & 0x0F));
        }
    }
    out
}

/// Percent-decodes `grpc-message` per the gRPC over HTTP/2 specification.
pub fn percent_decode_grpc_message(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let (Some(&hi), Some(&lo)) = (bytes.get(i + 1), bytes.get(i + 2))
            && let (Some(h), Some(l)) = (hex_to_nibble(hi), hex_to_nibble(lo))
        {
            out.push((h << 4) | l);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn nibble_to_upper_hex(n: u8) -> char {
    match n {
        0..=9 => (b'0' + n) as char,
        10..=15 => (b'A' + (n - 10)) as char,
        _ => '0',
    }
}

fn hex_to_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// A single decoded gRPC length-prefixed data frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GrpcFrame {
    pub compressed: bool,
    pub payload: Vec<u8>,
}

/// Encodes a single gRPC length-prefixed frame: `[compressed: 0|1][len: u32 BE][payload]`.
pub fn encode_grpc_frame(compressed: bool, payload: &[u8]) -> Result<Vec<u8>, GrpcError> {
    if payload.len() > MAX_GRPC_FRAME_BYTES {
        return Err(GrpcError::FrameTooLarge {
            size: payload.len(),
            max: MAX_GRPC_FRAME_BYTES,
        });
    }
    let len_u32 = u32::try_from(payload.len()).map_err(|_| GrpcError::FrameTooLarge {
        size: payload.len(),
        max: MAX_GRPC_FRAME_BYTES,
    })?;
    let mut out = Vec::with_capacity(GRPC_FRAME_HEADER_LEN + payload.len());
    out.push(u8::from(compressed));
    out.extend_from_slice(&len_u32.to_be_bytes());
    out.extend_from_slice(payload);
    Ok(out)
}

/// Decodes one or more length-prefixed gRPC frames from raw bytes (bounded & panic-free).
pub fn decode_grpc_frames(bytes: &[u8]) -> Result<Vec<GrpcFrame>, GrpcError> {
    let mut frames = Vec::new();
    let mut offset = 0usize;
    while offset < bytes.len() {
        if frames.len() >= MAX_GRPC_FRAMES_PER_MESSAGE {
            return Err(GrpcError::TooManyFrames(MAX_GRPC_FRAMES_PER_MESSAGE));
        }
        let rem = bytes.len() - offset;
        if rem < GRPC_FRAME_HEADER_LEN {
            return Err(GrpcError::TruncatedHeader(rem));
        }
        let flag = bytes[offset];
        let len = u32::from_be_bytes([
            bytes[offset + 1],
            bytes[offset + 2],
            bytes[offset + 3],
            bytes[offset + 4],
        ]) as usize;
        if len > MAX_GRPC_FRAME_BYTES {
            return Err(GrpcError::FrameTooLarge {
                size: len,
                max: MAX_GRPC_FRAME_BYTES,
            });
        }
        let payload_start = offset + GRPC_FRAME_HEADER_LEN;
        let payload_end = payload_start
            .checked_add(len)
            .ok_or(GrpcError::FrameTooLarge {
                size: len,
                max: MAX_GRPC_FRAME_BYTES,
            })?;
        if payload_end > bytes.len() {
            return Err(GrpcError::TruncatedPayload {
                expected: len,
                actual: bytes.len() - payload_start,
            });
        }
        frames.push(GrpcFrame {
            compressed: (flag & 0x01) != 0,
            payload: bytes[payload_start..payload_end].to_vec(),
        });
        offset = payload_end;
    }
    Ok(frames)
}

/// Encodes a gRPC-Web trailers frame (`flag = 0x80`, HTTP/1-style `key: value\r\n` lines).
pub fn encode_grpc_web_trailers_frame(trailers: &[(String, String)]) -> Result<Vec<u8>, GrpcError> {
    let mut body = String::new();
    for (k, v) in trailers {
        body.push_str(&k.to_ascii_lowercase());
        body.push(':');
        body.push(' ');
        body.push_str(v);
        body.push_str("\r\n");
    }
    if body.len() > MAX_GRPC_TRAILER_BYTES {
        return Err(GrpcError::FrameTooLarge {
            size: body.len(),
            max: MAX_GRPC_TRAILER_BYTES,
        });
    }
    let len_u32 = u32::try_from(body.len()).map_err(|_| GrpcError::FrameTooLarge {
        size: body.len(),
        max: MAX_GRPC_TRAILER_BYTES,
    })?;
    let mut out = Vec::with_capacity(GRPC_FRAME_HEADER_LEN + body.len());
    out.push(GRPC_WEB_TRAILER_FLAG);
    out.extend_from_slice(&len_u32.to_be_bytes());
    out.extend_from_slice(body.as_bytes());
    Ok(out)
}

/// Decodes a gRPC-Web (binary or base64 text) body into `(data_frames, trailers)`.
pub fn decode_grpc_web_body(
    bytes: &[u8],
    is_text: bool,
) -> Result<(Vec<GrpcFrame>, Vec<(String, String)>), GrpcError> {
    let raw_storage: Vec<u8>;
    let raw: &[u8] = if is_text {
        let s = std::str::from_utf8(bytes).map_err(|_| GrpcError::InvalidUtf8)?;
        let cleaned: String = s.chars().filter(|c| !c.is_ascii_whitespace()).collect();
        raw_storage = BASE64
            .decode(cleaned)
            .map_err(|e| GrpcError::InvalidBase64(e.to_string()))?;
        &raw_storage
    } else {
        bytes
    };

    let mut frames = Vec::new();
    let mut trailers = Vec::new();
    let mut offset = 0usize;

    while offset < raw.len() {
        if frames.len() >= MAX_GRPC_FRAMES_PER_MESSAGE {
            return Err(GrpcError::TooManyFrames(MAX_GRPC_FRAMES_PER_MESSAGE));
        }
        let rem = raw.len() - offset;
        if rem < GRPC_FRAME_HEADER_LEN {
            return Err(GrpcError::TruncatedHeader(rem));
        }
        let flag = raw[offset];
        let len = u32::from_be_bytes([
            raw[offset + 1],
            raw[offset + 2],
            raw[offset + 3],
            raw[offset + 4],
        ]) as usize;
        let max_allowed = if (flag & GRPC_WEB_TRAILER_FLAG) != 0 {
            MAX_GRPC_TRAILER_BYTES
        } else {
            MAX_GRPC_FRAME_BYTES
        };
        if len > max_allowed {
            return Err(GrpcError::FrameTooLarge {
                size: len,
                max: max_allowed,
            });
        }
        let payload_start = offset + GRPC_FRAME_HEADER_LEN;
        let payload_end = payload_start
            .checked_add(len)
            .ok_or(GrpcError::FrameTooLarge {
                size: len,
                max: max_allowed,
            })?;
        if payload_end > raw.len() {
            return Err(GrpcError::TruncatedPayload {
                expected: len,
                actual: raw.len() - payload_start,
            });
        }
        let slice = &raw[payload_start..payload_end];
        if (flag & GRPC_WEB_TRAILER_FLAG) != 0 {
            let text = std::str::from_utf8(slice).map_err(|_| GrpcError::InvalidUtf8)?;
            for line in text.split('\n') {
                let trimmed = line.trim_end_matches('\r').trim();
                if trimmed.is_empty() {
                    continue;
                }
                if let Some((k, v)) = trimmed.split_once(':') {
                    trailers.push((k.trim().to_ascii_lowercase(), v.trim().to_owned()));
                }
            }
        } else {
            frames.push(GrpcFrame {
                compressed: (flag & 0x01) != 0,
                payload: slice.to_vec(),
            });
        }
        offset = payload_end;
    }

    Ok((frames, trailers))
}

/// Encodes data frames and trailing headers as a gRPC-Web binary or base64 text response body.
pub fn encode_grpc_web_response(
    frames: &[GrpcFrame],
    trailers: &[(String, String)],
    is_text: bool,
) -> Result<Vec<u8>, GrpcError> {
    let mut raw = Vec::new();
    for f in frames {
        raw.extend_from_slice(&encode_grpc_frame(f.compressed, &f.payload)?);
    }
    raw.extend_from_slice(&encode_grpc_web_trailers_frame(trailers)?);
    if is_text {
        Ok(BASE64.encode(&raw).into_bytes())
    } else {
        Ok(raw)
    }
}

/// Best-effort bounded protobuf wire-format scanner that extracts top-level UTF-8
/// length-delimited (wire type 2) fields keyed by field number.
///
/// Enables declarative matching on protobuf messages without requiring `.proto` compilation.
pub fn peek_proto_string_fields(bytes: &[u8]) -> HashMap<u32, Vec<String>> {
    let mut out: HashMap<u32, Vec<String>> = HashMap::new();
    let mut pos = 0usize;
    let mut scanned = 0usize;

    while pos < bytes.len() && scanned < MAX_PROTO_FIELDS_SCANNED {
        let Some((tag, next)) = read_varint(bytes, pos) else {
            break;
        };
        pos = next;
        let field_number = (tag >> 3) as u32;
        let wire_type = (tag & 0x07) as u8;
        if field_number == 0 {
            break;
        }
        scanned += 1;

        match wire_type {
            0 => {
                // Varint
                let Some((_, next)) = read_varint(bytes, pos) else {
                    break;
                };
                pos = next;
            }
            1 => {
                // 64-bit
                let Some(next) = pos.checked_add(8) else {
                    break;
                };
                if next > bytes.len() {
                    break;
                }
                pos = next;
            }
            2 => {
                // Length-delimited (string, bytes, submessage)
                let Some((len, next)) = read_varint(bytes, pos) else {
                    break;
                };
                pos = next;
                let Ok(len_usize) = usize::try_from(len) else {
                    break;
                };
                let Some(end) = pos.checked_add(len_usize) else {
                    break;
                };
                if end > bytes.len() {
                    break;
                }
                if let Ok(s) = std::str::from_utf8(&bytes[pos..end]) {
                    out.entry(field_number).or_default().push(s.to_owned());
                }
                pos = end;
            }
            5 => {
                // 32-bit
                let Some(next) = pos.checked_add(4) else {
                    break;
                };
                if next > bytes.len() {
                    break;
                }
                pos = next;
            }
            _ => break,
        }
    }

    out
}

fn read_varint(bytes: &[u8], start: usize) -> Option<(u64, usize)> {
    let mut result = 0u64;
    let mut shift = 0u32;
    let mut pos = start;
    while pos < bytes.len() && shift < 64 {
        let b = bytes[pos];
        pos += 1;
        result |= u64::from(b & 0x7F) << shift;
        if (b & 0x80) == 0 {
            return Some((result, pos));
        }
        shift += 7;
    }
    None
}

/// Declarative gRPC matcher attached to `WireMockRequestPattern.grpc`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GrpcMatcher {
    /// Protobuf service name (e.g. `payments.PaymentService`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub service: Option<String>,
    /// Protobuf RPC method name (e.g. `CreatePayment`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    /// Full method path (`payments.PaymentService/CreatePayment` or `/payments.PaymentService/CreatePayment`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub full_method: Option<String>,
    /// gRPC metadata (HTTP/2 request header) matchers, case-insensitive keys.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub metadata: HashMap<String, ValueMatcher>,
    /// Exact lowercase/uppercase hex match against the first decoded request message payload.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_hex: Option<String>,
    /// Exact base64 match against the first decoded request message payload.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_base64: Option<String>,
    /// Substring match against the UTF-8 lossy view of the first decoded request message payload.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_contains: Option<String>,
    /// Restrict match to native gRPC (`false`) or gRPC-Web (`true`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub grpc_web: Option<bool>,
    /// Match top-level protobuf length-delimited UTF-8 string fields by field number.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub proto_string_fields: HashMap<u32, ValueMatcher>,
}

impl GrpcMatcher {
    /// Evaluates whether this matcher matches an incoming HTTP/gRPC request.
    pub fn matches_http_request(
        &self,
        path_and_query: &str,
        headers: &HashMap<String, String>,
        body: &[u8],
    ) -> bool {
        let Some(proto) = detect_grpc_protocol(headers) else {
            return false;
        };
        if let Some(expect_web) = self.grpc_web
            && proto.is_grpc_web() != expect_web
        {
            return false;
        }
        let Some((svc, mth)) = parse_grpc_path(path_and_query) else {
            return false;
        };
        if let Some(expected_svc) = &self.service
            && &svc != expected_svc
        {
            return false;
        }
        if let Some(expected_mth) = &self.method
            && &mth != expected_mth
        {
            return false;
        }
        if let Some(expected_full) = &self.full_method {
            let normalized = expected_full.strip_prefix('/').unwrap_or(expected_full);
            if format!("{svc}/{mth}") != normalized {
                return false;
            }
        }
        for (hk, matcher) in &self.metadata {
            let lower = hk.to_ascii_lowercase();
            let found = headers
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

        let needs_payload = self.message_hex.is_some()
            || self.message_base64.is_some()
            || self.message_contains.is_some()
            || !self.proto_string_fields.is_empty();
        if needs_payload {
            let first_payload = if proto.is_grpc_web() {
                decode_grpc_web_body(body, proto.is_text())
                    .ok()
                    .and_then(|(frames, _)| frames.into_iter().next().map(|f| f.payload))
            } else {
                decode_grpc_frames(body)
                    .ok()
                    .and_then(|frames| frames.into_iter().next().map(|f| f.payload))
            };
            let Some(payload) = first_payload else {
                return false;
            };

            if let Some(expected_hex) = &self.message_hex {
                let actual_hex = encode_hex_lower(&payload);
                if !actual_hex.eq_ignore_ascii_case(expected_hex) {
                    return false;
                }
            }
            if let Some(expected_b64) = &self.message_base64
                && BASE64.encode(&payload) != *expected_b64
            {
                return false;
            }
            if let Some(sub) = &self.message_contains {
                let lossy = String::from_utf8_lossy(&payload);
                if !lossy.contains(sub.as_str()) {
                    return false;
                }
            }
            if !self.proto_string_fields.is_empty() {
                let fields = peek_proto_string_fields(&payload);
                for (field_num, matcher) in &self.proto_string_fields {
                    let matched = fields
                        .get(field_num)
                        .is_some_and(|vals| vals.iter().any(|v| matcher.matches_str(v)));
                    if !matched {
                        return false;
                    }
                }
            }
        }

        true
    }
}

fn encode_hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(nibble_to_lower_hex(b >> 4));
        out.push(nibble_to_lower_hex(b & 0x0F));
    }
    out
}

fn nibble_to_lower_hex(n: u8) -> char {
    match n {
        0..=9 => (b'0' + n) as char,
        10..=15 => (b'a' + (n - 10)) as char,
        _ => '0',
    }
}

/// Declarative gRPC response metadata & framing options attached to `WireMockResponseDef.grpc`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GrpcResponseDef {
    /// Numeric gRPC status code (`0` = OK, `14` = UNAVAILABLE, etc.).
    #[serde(default)]
    pub status: u8,
    /// Optional `grpc-message` trailer (percent-encoded automatically on the wire).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// Optional base64-encoded `grpc-status-details-bin` trailer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status_details_base64: Option<String>,
    /// Optional base64-encoded raw protobuf message payload to wrap in a 5-byte gRPC frame.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_base64: Option<String>,
    /// Sets the compression flag byte on the framed gRPC response.
    #[serde(default)]
    pub compressed: bool,
    /// If `true`, send the response body as-is without adding a 5-byte gRPC frame header.
    #[serde(default)]
    pub already_framed: bool,
    /// Additional trailing metadata headers sent with the gRPC status.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub trailers: HashMap<String, String>,
}

impl GrpcResponseDef {
    /// Builds the ordered list of trailing headers (`grpc-status`, `grpc-message`, custom trailers).
    pub fn build_trailers(&self) -> Vec<(String, String)> {
        let mut out = Vec::with_capacity(self.trailers.len() + 3);
        let status_str = GrpcStatus::from_u8(self.status)
            .map_or_else(|_| self.status.to_string(), |s| s.as_header_value().to_owned());
        out.push(("grpc-status".to_owned(), status_str));
        if let Some(msg) = &self.message {
            out.push(("grpc-message".to_owned(), percent_encode_grpc_message(msg)));
        }
        if let Some(details) = &self.status_details_base64 {
            out.push(("grpc-status-details-bin".to_owned(), details.clone()));
        }
        for (k, v) in &self.trailers {
            let lower = k.to_ascii_lowercase();
            if matches!(
                lower.as_str(),
                "grpc-status" | "grpc-message" | "grpc-status-details-bin"
            ) {
                continue;
            }
            out.push((lower, v.clone()));
        }
        out
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GrpcDirection {
    ClientToServer,
    ServerToClient,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CapturedGrpcFrame {
    pub mono_ms: u64,
    pub channel_id: Option<String>,
    pub scheme: String,
    pub host: String,
    pub service: String,
    pub method: String,
    pub direction: GrpcDirection,
    pub compressed: bool,
    pub payload_len: usize,
    pub payload_base64: String,
}

/// Server-to-client command pushed onto an active or buffered `GrpcMockChannel`.
#[derive(Clone, Debug)]
pub enum GrpcServerCommand {
    Message(Vec<u8>),
    MessageCompressed(Vec<u8>),
    Close {
        status: GrpcStatus,
        message: Option<String>,
        trailers: Vec<(String, String)>,
    },
}

/// Interactive streaming mock channel for server-streaming, client-streaming, and bidi gRPC RPCs.
pub struct GrpcMockChannel {
    pub id: String,
    pub service: String,
    pub method: String,
    pub host: Option<String>,
    pub dynamic: bool,
    active_conns: AtomicUsize,
    total_conns: AtomicUsize,
    closed_conns: AtomicUsize,
    pending_outbound: Mutex<VecDeque<GrpcServerCommand>>,
    live_senders: Mutex<Vec<mpsc::UnboundedSender<GrpcServerCommand>>>,
    auto_replies: RwLock<Vec<(Vec<u8>, Vec<u8>)>>,
    received_messages: RwLock<Vec<Vec<u8>>>,
}

impl GrpcMockChannel {
    pub fn new(
        id: String,
        service: String,
        method: String,
        host: Option<String>,
        dynamic: bool,
    ) -> Arc<Self> {
        Arc::new(Self {
            id,
            service,
            method,
            host,
            dynamic,
            active_conns: AtomicUsize::new(0),
            total_conns: AtomicUsize::new(0),
            closed_conns: AtomicUsize::new(0),
            pending_outbound: Mutex::new(VecDeque::new()),
            live_senders: Mutex::new(Vec::new()),
            auto_replies: RwLock::new(Vec::new()),
            received_messages: RwLock::new(Vec::new()),
        })
    }

    pub fn matches(&self, host: &str, service: &str, method: &str) -> bool {
        if self.service != service || self.method != method {
            return false;
        }
        if let Some(expected_host) = &self.host {
            let (clean, _) = crate::split_host_and_port(host);
            if !clean.eq_ignore_ascii_case(expected_host)
                && !host.eq_ignore_ascii_case(expected_host)
            {
                return false;
            }
        }
        true
    }

    /// Pushes a server-to-client gRPC message or close command to live streams, or buffers it
    /// until the client connects.
    pub fn push_command(&self, cmd: GrpcServerCommand) {
        let mut senders = self.live_senders.lock();
        senders.retain(|tx| !tx.is_closed());
        if senders.is_empty() {
            self.pending_outbound.lock().push_back(cmd);
        } else {
            for tx in senders.iter() {
                let _ = tx.send(cmd.clone());
            }
        }
    }

    /// Registers an automatic server reply when a client message contains `match_needle` bytes
    /// (empty needle matches every client message).
    pub fn add_auto_reply(&self, match_needle: Vec<u8>, reply_payload: Vec<u8>) {
        self.auto_replies.write().push((match_needle, reply_payload));
    }

    pub fn matching_auto_replies(&self, client_payload: &[u8]) -> Vec<Vec<u8>> {
        self.auto_replies
            .read()
            .iter()
            .filter(|(needle, _)| {
                needle.is_empty()
                    || client_payload
                        .windows(needle.len())
                        .any(|w| w == needle.as_slice())
            })
            .map(|(_, reply)| reply.clone())
            .collect()
    }

    pub fn record_received(&self, payload: Vec<u8>) {
        self.received_messages.write().push(payload);
    }

    pub fn received_messages(&self) -> Vec<Vec<u8>> {
        self.received_messages.read().clone()
    }

    pub fn active_connections(&self) -> usize {
        self.active_conns.load(Ordering::Acquire)
    }

    pub fn total_connections(&self) -> usize {
        self.total_conns.load(Ordering::Acquire)
    }

    pub fn closed_connections(&self) -> usize {
        self.closed_conns.load(Ordering::Acquire)
    }

    /// Atomically registers a live stream sender and drains any buffered pre-connect commands.
    pub(crate) fn attach_stream(
        self: &Arc<Self>,
    ) -> (
        GrpcActiveConnGuard,
        mpsc::UnboundedReceiver<GrpcServerCommand>,
        Vec<GrpcServerCommand>,
    ) {
        self.total_conns.fetch_add(1, Ordering::AcqRel);
        self.active_conns.fetch_add(1, Ordering::AcqRel);
        let (tx, rx) = mpsc::unbounded_channel();
        let queued = {
            let mut live = self.live_senders.lock();
            live.push(tx);
            let mut pending = self.pending_outbound.lock();
            pending.drain(..).collect()
        };
        (GrpcActiveConnGuard(Arc::clone(self)), rx, queued)
    }
}

pub(crate) struct GrpcActiveConnGuard(Arc<GrpcMockChannel>);
impl Drop for GrpcActiveConnGuard {
    fn drop(&mut self) {
        self.0.active_conns.fetch_sub(1, Ordering::AcqRel);
        self.0.closed_conns.fetch_add(1, Ordering::AcqRel);
    }
}

/// Thread-safe registry of streaming gRPC mock channels and captured gRPC message frames.
#[derive(Clone, Default)]
pub struct GrpcHub {
    channels: Arc<RwLock<Vec<Arc<GrpcMockChannel>>>>,
    frames: Arc<RwLock<Vec<CapturedGrpcFrame>>>,
    next_id: Arc<AtomicU64>,
}

impl GrpcHub {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register_channel(
        &self,
        service: String,
        method: String,
        host: Option<String>,
        dynamic: bool,
    ) -> Arc<GrpcMockChannel> {
        {
            let guard = self.channels.read();
            if let Some(existing) = guard
                .iter()
                .find(|c| c.service == service && c.method == method && c.host == host)
            {
                return Arc::clone(existing);
            }
        }
        let n = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        let id = format!("grpc-{n}");
        let ch = GrpcMockChannel::new(id, service, method, host, dynamic);
        self.channels.write().push(Arc::clone(&ch));
        ch
    }

    pub fn get_channel(&self, channel_id: &str) -> Option<Arc<GrpcMockChannel>> {
        self.channels
            .read()
            .iter()
            .find(|c| c.id == channel_id)
            .cloned()
    }

    pub fn match_channel(
        &self,
        host: &str,
        service: &str,
        method: &str,
    ) -> Option<Arc<GrpcMockChannel>> {
        self.channels
            .read()
            .iter()
            .find(|c| c.matches(host, service, method))
            .cloned()
    }

    pub fn record_frame(&self, frame: CapturedGrpcFrame) {
        self.frames.write().push(frame);
    }

    pub fn captured_frames(&self) -> Vec<CapturedGrpcFrame> {
        self.frames.read().clone()
    }

    pub fn reset_test_scope(&self) {
        self.channels.write().retain(|c| !c.dynamic);
        self.frames.write().clear();
    }
}

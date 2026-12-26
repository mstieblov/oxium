//! Low-level GraphQL (https://spec.graphql.org/) lexer, request parser, declarative matcher,
//! bounded JSONPath evaluator, and `graphql-transport-ws` frame helpers for `oxium-netmock`.
//!
//! All parsing is strictly bounded (size, token count, and nesting depth) and panic-free.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Maximum GraphQL document length inspected by the matcher (256 KiB).
pub const MAX_GRAPHQL_DOC_BYTES: usize = 256 * 1024;
/// Maximum number of tokens scanned per GraphQL document.
pub const MAX_GRAPHQL_TOKENS: usize = 16_384;
/// Maximum brace/selection-set nesting depth permitted during scanning.
pub const MAX_GRAPHQL_DEPTH: usize = 64;
/// Maximum number of operations inspected in a single batched HTTP JSON array.
pub const MAX_GRAPHQL_BATCH_LEN: usize = 64;
/// Maximum JSONPath segments or recursion steps.
pub const MAX_JSON_PATH_STEPS: usize = 64;
/// Maximum intermediate/result node fan-out during JSONPath wildcard evaluation.
pub const MAX_JSON_PATH_MATCHES: usize = 1_024;
/// Maximum raw URL query string length accepted before percent-decoding GET GraphQL requests.
pub const MAX_GRAPHQL_GET_QUERY_BYTES: usize = MAX_GRAPHQL_DOC_BYTES * 3;

/// GraphQL executable operation type per spec Section 2.3.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GraphQlOperationType {
    Query,
    Mutation,
    Subscription,
}

/// Declarative GraphQL matcher attached to `WireMockRequestPattern.graphql`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphQlMatcher {
    /// Matches `query`, `mutation`, or `subscription`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub operation_type: Option<GraphQlOperationType>,
    /// Matches the effective operation name (explicit `operationName` or parsed from document).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub operation_name: Option<String>,
    /// Exact top-level variable assertions (supports nested JSON equality).
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub variables: HashMap<String, Value>,
    /// Requires the selected operation's root selection set to include this field name (aliases resolved).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub root_field: Option<String>,
    /// Optional raw substring check against the extracted GraphQL query document.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub query_contains: Option<String>,
}

/// A parsed executable operation extracted from a GraphQL document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedGraphQlOperation {
    pub operation_type: GraphQlOperationType,
    pub name: Option<String>,
    pub root_fields: Vec<String>,
}

/// A normalized GraphQL-over-HTTP request operation (JSON POST, `application/graphql`, GET, or batch element).
#[derive(Clone, Debug, PartialEq)]
pub struct GraphQlRequestOp {
    pub query: String,
    pub operation_type: GraphQlOperationType,
    pub operation_name: Option<String>,
    pub variables: HashMap<String, Value>,
    pub root_fields: Vec<String>,
}

impl GraphQlMatcher {
    /// Evaluates whether this matcher matches an incoming HTTP request.
    ///
    /// Returns `false` cleanly for non-GraphQL, empty, binary, oversized, or malformed requests.
    pub fn matches_http_request(
        &self,
        method: &str,
        query_str: &str,
        headers: &HashMap<String, String>,
        body: &[u8],
    ) -> bool {
        let ops = extract_graphql_operations(method, query_str, headers, body);
        if ops.is_empty() {
            return false;
        }
        ops.iter().any(|op| self.matches_op(op))
    }

    pub fn matches_op(&self, op: &GraphQlRequestOp) -> bool {
        if let Some(expected_type) = self.operation_type
            && op.operation_type != expected_type
        {
            return false;
        }
        if let Some(expected_name) = &self.operation_name
            && op.operation_name.as_deref() != Some(expected_name.as_str())
        {
            return false;
        }
        if let Some(expected_field) = &self.root_field
            && !op.root_fields.iter().any(|f| f == expected_field)
        {
            return false;
        }
        if let Some(sub) = &self.query_contains
            && !op.query.contains(sub.as_str())
        {
            return false;
        }
        for (k, expected_val) in &self.variables {
            match op.variables.get(k) {
                Some(actual_val) if actual_val == expected_val => {}
                _ => return false,
            }
        }
        true
    }
}

/// Extracts one or more GraphQL operations from an HTTP request following the GraphQL-over-HTTP spec.
pub fn extract_graphql_operations(
    method: &str,
    query_str: &str,
    headers: &HashMap<String, String>,
    body: &[u8],
) -> Vec<GraphQlRequestOp> {
    if method.eq_ignore_ascii_case("GET") {
        return extract_from_get_query(query_str)
            .into_iter()
            .collect();
    }

    if body.is_empty() || body.len() > MAX_GRAPHQL_DOC_BYTES {
        return Vec::new();
    }

    let media_type = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
        .map(|(_, v)| {
            v.split_once(';')
                .map_or(v.as_str(), |(m, _)| m)
                .trim()
                .to_ascii_lowercase()
        })
        .unwrap_or_default();

    let Ok(body_str) = std::str::from_utf8(body) else {
        return Vec::new();
    };

    if media_type == "application/graphql" {
        return build_request_op(body_str, None, HashMap::new())
            .into_iter()
            .collect();
    }

    // Standard JSON POST (single object or batched array).
    let Ok(parsed) = serde_json::from_str::<Value>(body_str) else {
        return Vec::new();
    };

    match parsed {
        Value::Object(map) => extract_from_json_object(&map).into_iter().collect(),
        Value::Array(items) => {
            let mut out = Vec::new();
            for item in items.into_iter().take(MAX_GRAPHQL_BATCH_LEN) {
                if let Value::Object(map) = item
                    && let Some(op) = extract_from_json_object(&map)
                {
                    out.push(op);
                }
            }
            out
        }
        _ => Vec::new(),
    }
}

fn extract_from_get_query(query_str: &str) -> Option<GraphQlRequestOp> {
    if query_str.is_empty() || query_str.len() > MAX_GRAPHQL_GET_QUERY_BYTES {
        return None;
    }
    let mut query: Option<String> = None;
    let mut op_name: Option<String> = None;
    let mut vars: HashMap<String, Value> = HashMap::new();

    for pair in query_str.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (raw_k, raw_v) = pair.split_once('=').unwrap_or((pair, ""));
        let k = percent_decode(raw_k)?;
        let v = percent_decode(raw_v)?;
        match k.as_str() {
            "query" => {
                if v.len() > MAX_GRAPHQL_DOC_BYTES {
                    return None;
                }
                query = Some(v);
            }
            "operationName" => {
                if !v.is_empty() {
                    op_name = Some(v);
                }
            }
            "variables" => {
                match serde_json::from_str::<Value>(&v) {
                    Ok(Value::Object(map)) => vars = map.into_iter().collect(),
                    Ok(Value::Null) => vars = HashMap::new(),
                    _ if v.is_empty() => {}
                    _ => return None,
                }
            }
            _ => {}
        }
    }

    let q = query?;
    build_request_op(&q, op_name, vars)
}

fn extract_from_json_object(map: &serde_json::Map<String, Value>) -> Option<GraphQlRequestOp> {
    let query = map.get("query")?.as_str()?;
    if query.is_empty() || query.len() > MAX_GRAPHQL_DOC_BYTES {
        return None;
    }
    let op_name = match map.get("operationName") {
        Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
        Some(Value::Null) | None => None,
        Some(_) => return None,
    };
    let variables = match map.get("variables") {
        Some(Value::Object(vars_map)) => vars_map.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        Some(Value::Null) | None => HashMap::new(),
        Some(_) => return None,
    };
    build_request_op(query, op_name, variables)
}

fn build_request_op(
    query: &str,
    explicit_op_name: Option<String>,
    variables: HashMap<String, Value>,
) -> Option<GraphQlRequestOp> {
    let doc_ops = parse_graphql_document(query)?;
    if doc_ops.is_empty() {
        return None;
    }
    // Per GraphQL Spec Section 6.1 (GetOperation):
    // If operationName is provided, require a unique matching operation; otherwise require single operation.
    let selected = if let Some(ref target_name) = explicit_op_name {
        let mut matched = doc_ops
            .into_iter()
            .filter(|op| op.name.as_deref() == Some(target_name.as_str()));
        let first = matched.next()?;
        if matched.next().is_some() {
            return None;
        }
        first
    } else if doc_ops.len() == 1 {
        doc_ops.into_iter().next()?
    } else {
        return None;
    };

    Some(GraphQlRequestOp {
        query: query.to_owned(),
        operation_type: selected.operation_type,
        operation_name: explicit_op_name.or(selected.name),
        variables,
        root_fields: selected.root_fields,
    })
}

/// Parses executable operation definitions from a GraphQL document per https://spec.graphql.org/.
///
/// Properly skips ignored tokens (Unicode BOM, whitespace, commas, `#` comments), single-line
/// strings, block strings (`"""..."""`), fragment definitions, arguments, directives, and nested
/// selection sets. Returns `None` on malformed syntax or exceeded bounds.
pub fn parse_graphql_document(src: &str) -> Option<Vec<ParsedGraphQlOperation>> {
    if src.len() > MAX_GRAPHQL_DOC_BYTES {
        return None;
    }
    let tokens = lex_graphql(src)?;
    let mut ops = Vec::new();
    let mut i = 0;

    while i < tokens.len() {
        match &tokens[i] {
            GqlToken::Name(kw) if kw == "fragment" => {
                // fragment FragmentName on TypeCondition Directives? SelectionSet
                // Spec Section 2.8.1: FragmentName cannot be `on`.
                i += 1;
                match tokens.get(i) {
                    Some(GqlToken::Name(name)) if name != "on" => i += 1,
                    _ => return None,
                }
                match tokens.get(i) {
                    Some(GqlToken::Name(on_kw)) if on_kw == "on" => i += 1,
                    _ => return None,
                }
                match tokens.get(i) {
                    Some(GqlToken::Name(_)) => i += 1,
                    _ => return None,
                }
                i = skip_directives(&tokens, i)?;
                i = skip_balanced_braces(&tokens, i)?;
            }
            GqlToken::Name(kw)
                if kw == "query" || kw == "mutation" || kw == "subscription" =>
            {
                let op_type = match kw.as_str() {
                    "query" => GraphQlOperationType::Query,
                    "mutation" => GraphQlOperationType::Mutation,
                    _ => GraphQlOperationType::Subscription,
                };
                i += 1;
                let name = if let Some(GqlToken::Name(n)) = tokens.get(i) {
                    i += 1;
                    Some(n.clone())
                } else {
                    None
                };
                // Skip optional VariableDefinitions `(...)` and Directives `@dir(...)`
                let brace_pos = skip_header_to_lbrace(&tokens, i)?;
                let (root_fields, next_i) = parse_selection_set_root_fields(&tokens, brace_pos)?;
                ops.push(ParsedGraphQlOperation {
                    operation_type: op_type,
                    name,
                    root_fields,
                });
                i = next_i;
            }
            GqlToken::LBrace => {
                // Shorthand query operation (spec Section 2.3.2): `{ ... }`
                let (root_fields, next_i) = parse_selection_set_root_fields(&tokens, i)?;
                ops.push(ParsedGraphQlOperation {
                    operation_type: GraphQlOperationType::Query,
                    name: None,
                    root_fields,
                });
                i = next_i;
            }
            _ => {
                // Unexpected top-level token (e.g. non-executable schema definition or garbage).
                return None;
            }
        }
    }

    Some(ops)
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum GqlToken {
    Name(String),
    LBrace,
    RBrace,
    LParen,
    RParen,
    LBracket,
    RBracket,
    Colon,
    Spread,
    At,
    StringLit,
    Other,
}

fn lex_graphql(src: &str) -> Option<Vec<GqlToken>> {
    let bytes = src.as_bytes();
    let mut i = 0;
    let mut tokens = Vec::new();

    while i < bytes.len() {
        if tokens.len() >= MAX_GRAPHQL_TOKENS {
            return None;
        }
        let b = bytes[i];
        // Ignored tokens per spec Section 2.1.7: BOM, whitespace, commas, comments
        if b == b' ' || b == b'\t' || b == b'\r' || b == b'\n' || b == b',' {
            i += 1;
            continue;
        }
        if b == 0xEF && bytes.get(i + 1) == Some(&0xBB) && bytes.get(i + 2) == Some(&0xBF) {
            i += 3;
            continue;
        }
        if b == b'#' {
            while i < bytes.len() && bytes[i] != b'\n' && bytes[i] != b'\r' {
                i += 1;
            }
            continue;
        }
        // Block string `"""..."""` (spec Section 2.9.4)
        if b == b'"' && bytes.get(i + 1) == Some(&b'"') && bytes.get(i + 2) == Some(&b'"') {
            i += 3;
            let mut closed = false;
            while i < bytes.len() {
                if bytes[i] == b'"'
                    && bytes.get(i + 1) == Some(&b'"')
                    && bytes.get(i + 2) == Some(&b'"')
                {
                    // Check preceding backslash run parity: only escaped if odd count.
                    let mut backslashes = 0usize;
                    let mut j = i;
                    while j > 0 && bytes[j - 1] == b'\\' {
                        backslashes += 1;
                        j -= 1;
                    }
                    if backslashes % 2 == 0 {
                        i += 3;
                        closed = true;
                        break;
                    }
                    i += 3;
                    continue;
                }
                i += 1;
            }
            if !closed {
                return None;
            }
            tokens.push(GqlToken::StringLit);
            continue;
        }
        // Single-line string `"..."` (spec Section 2.9.4: raw or escaped LF/CR disallowed)
        if b == b'"' {
            i += 1;
            let mut closed = false;
            while i < bytes.len() {
                match bytes[i] {
                    b'\\' => {
                        let next = *bytes.get(i + 1)?;
                        if next == b'\n' || next == b'\r' {
                            return None;
                        }
                        i = i.saturating_add(2);
                    }
                    b'"' => {
                        i += 1;
                        closed = true;
                        break;
                    }
                    b'\n' | b'\r' => return None,
                    _ => i += 1,
                }
            }
            if !closed {
                return None;
            }
            tokens.push(GqlToken::StringLit);
            continue;
        }
        // Spread `...`
        if b == b'.' && bytes.get(i + 1) == Some(&b'.') && bytes.get(i + 2) == Some(&b'.') {
            i += 3;
            tokens.push(GqlToken::Spread);
            continue;
        }
        // Punctuators
        match b {
            b'{' => {
                tokens.push(GqlToken::LBrace);
                i += 1;
                continue;
            }
            b'}' => {
                tokens.push(GqlToken::RBrace);
                i += 1;
                continue;
            }
            b'(' => {
                tokens.push(GqlToken::LParen);
                i += 1;
                continue;
            }
            b')' => {
                tokens.push(GqlToken::RParen);
                i += 1;
                continue;
            }
            b'[' => {
                tokens.push(GqlToken::LBracket);
                i += 1;
                continue;
            }
            b']' => {
                tokens.push(GqlToken::RBracket);
                i += 1;
                continue;
            }
            b':' => {
                tokens.push(GqlToken::Colon);
                i += 1;
                continue;
            }
            b'@' => {
                tokens.push(GqlToken::At);
                i += 1;
                continue;
            }
            _ => {}
        }
        // Name: /[_A-Za-z][_0-9A-Za-z]*/
        if b == b'_' || b.is_ascii_alphabetic() {
            let start = i;
            i += 1;
            while i < bytes.len()
                && (bytes[i] == b'_' || bytes[i].is_ascii_alphanumeric())
            {
                i += 1;
            }
            let name = std::str::from_utf8(&bytes[start..i]).ok()?.to_owned();
            tokens.push(GqlToken::Name(name));
            continue;
        }
        // Numbers or other punctuation (`$`, `!`, `=`, `|`, `&`, etc.)
        tokens.push(GqlToken::Other);
        i += 1;
    }

    Some(tokens)
}

fn skip_directives(tokens: &[GqlToken], mut i: usize) -> Option<usize> {
    while matches!(tokens.get(i), Some(GqlToken::At)) {
        i += 1;
        match tokens.get(i) {
            Some(GqlToken::Name(_)) => i += 1,
            _ => return None,
        }
        if matches!(tokens.get(i), Some(GqlToken::LParen)) {
            i = skip_balanced_parens(tokens, i)?;
        }
    }
    Some(i)
}

fn skip_header_to_lbrace(tokens: &[GqlToken], mut i: usize) -> Option<usize> {
    if matches!(tokens.get(i), Some(GqlToken::LParen)) {
        i = skip_balanced_parens(tokens, i)?;
    }
    i = skip_directives(tokens, i)?;
    if matches!(tokens.get(i), Some(GqlToken::LBrace)) {
        Some(i)
    } else {
        None
    }
}

fn skip_balanced_braces(tokens: &[GqlToken], start: usize) -> Option<usize> {
    if !matches!(tokens.get(start), Some(GqlToken::LBrace)) {
        return None;
    }
    let mut depth = 0usize;
    let mut i = start;
    while i < tokens.len() {
        match tokens[i] {
            GqlToken::LBrace => {
                depth += 1;
                if depth > MAX_GRAPHQL_DEPTH {
                    return None;
                }
            }
            GqlToken::RBrace => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(i + 1);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn skip_balanced_parens(tokens: &[GqlToken], start: usize) -> Option<usize> {
    if !matches!(tokens.get(start), Some(GqlToken::LParen)) {
        return None;
    }
    let mut depth = 0usize;
    let mut i = start;
    while i < tokens.len() {
        match tokens[i] {
            GqlToken::LParen => {
                depth += 1;
                if depth > MAX_GRAPHQL_DEPTH {
                    return None;
                }
            }
            GqlToken::RParen => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(i + 1);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// Parses root-level field names from a selection set starting at `{`, resolving aliases
/// (`myAlias: realField` -> `realField`), skipping arguments/directives/nested sets, and
/// skipping `...Fragment` / `... on Type { ... }` spreads.
fn parse_selection_set_root_fields(tokens: &[GqlToken], start: usize) -> Option<(Vec<String>, usize)> {
    if !matches!(tokens.get(start), Some(GqlToken::LBrace)) {
        return None;
    }
    let mut fields = Vec::new();
    let mut i = start + 1;

    while i < tokens.len() {
        match &tokens[i] {
            GqlToken::RBrace => return Some((fields, i + 1)),
            GqlToken::Spread => {
                i += 1;
                if matches!(tokens.get(i), Some(GqlToken::Name(kw)) if kw == "on") {
                    i += 1; // skip `on`
                    match tokens.get(i) {
                        Some(GqlToken::Name(_)) => i += 1, // required NamedType per spec Section 2.8.2
                        _ => return None,
                    }
                } else if matches!(tokens.get(i), Some(GqlToken::Name(_))) {
                    i += 1; // fragment spread name
                }
                i = skip_directives(tokens, i)?;
                if matches!(tokens.get(i), Some(GqlToken::LBrace)) {
                    i = skip_balanced_braces(tokens, i)?;
                }
            }
            GqlToken::Name(first_name) => {
                i += 1;
                let real_name = if matches!(tokens.get(i), Some(GqlToken::Colon)) {
                    i += 1;
                    match tokens.get(i) {
                        Some(GqlToken::Name(aliased_target)) => {
                            i += 1;
                            aliased_target.clone()
                        }
                        _ => return None,
                    }
                } else {
                    first_name.clone()
                };
                fields.push(real_name);

                // Optional arguments `(...)`
                if matches!(tokens.get(i), Some(GqlToken::LParen)) {
                    i = skip_balanced_parens(tokens, i)?;
                }
                // Optional directives `@dir(...)`
                i = skip_directives(tokens, i)?;
                // Optional nested selection set `{ ... }`
                if matches!(tokens.get(i), Some(GqlToken::LBrace)) {
                    i = skip_balanced_braces(tokens, i)?;
                }
            }
            _ => return None,
        }
    }
    None
}

fn percent_decode(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' => {
                let hi = *bytes.get(i + 1)?;
                let lo = *bytes.get(i + 2)?;
                let val = (hex_val(hi)? << 4) | hex_val(lo)?;
                out.push(val);
                i += 3;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Evaluates a bounded WireMock-style JSONPath expression against `root`.
///
/// Supported syntax:
/// - Root `$`, dot keys `$.a.b`, bracket keys `$['a']` / `$["a"]`, array indices `$[0]`, wildcards `$[*]`
/// - Existence check (e.g. `$.variables.id`)
/// - Comparisons: `==` and `!=` against single/double-quoted strings, numbers, booleans, or `null`
///
/// Returns `false` cleanly on invalid path syntax or missing values (never panics).
pub fn matches_json_path(root: &Value, expr: &str) -> bool {
    let trimmed = expr.trim();
    if !trimmed.starts_with('$') {
        return false;
    }

    let Some((path_part, comparison)) = split_json_path_comparison(trimmed) else {
        return false;
    };
    let Some(segments) = parse_json_path_segments(path_part) else {
        return false;
    };
    if segments.len() > MAX_JSON_PATH_STEPS {
        return false;
    }

    let mut current: Vec<&Value> = vec![root];
    for seg in segments {
        let mut next = Vec::new();
        for val in current {
            match (&seg, val) {
                (PathSeg::Key(k), Value::Object(map)) => {
                    if let Some(v) = map.get(k) {
                        next.push(v);
                    }
                }
                (PathSeg::Index(idx), Value::Array(arr)) => {
                    if let Some(v) = arr.get(*idx) {
                        next.push(v);
                    }
                }
                (PathSeg::Wildcard, Value::Array(arr)) => {
                    for v in arr {
                        next.push(v);
                        if next.len() > MAX_JSON_PATH_MATCHES {
                            return false;
                        }
                    }
                }
                (PathSeg::Wildcard, Value::Object(map)) => {
                    for v in map.values() {
                        next.push(v);
                        if next.len() > MAX_JSON_PATH_MATCHES {
                            return false;
                        }
                    }
                }
                _ => {}
            }
            if next.len() > MAX_JSON_PATH_MATCHES {
                return false;
            }
        }
        if next.is_empty() {
            return false;
        }
        current = next;
    }

    match comparison {
        None => true,
        Some((JsonPathOp::Eq, expected)) => current.iter().any(|v| *v == &expected),
        Some((JsonPathOp::Ne, expected)) => current.iter().any(|v| *v != &expected),
    }
}

#[derive(Clone, Debug)]
enum PathSeg {
    Key(String),
    Index(usize),
    Wildcard,
}

#[derive(Copy, Clone, Debug)]
enum JsonPathOp {
    Eq,
    Ne,
}

fn split_json_path_comparison(expr: &str) -> Option<(&str, Option<(JsonPathOp, Value)>)> {
    // Scan outside quotes for `==` or `!=`
    let bytes = expr.as_bytes();
    let mut quote: Option<u8> = None;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == b'\\' {
                i = i.saturating_add(2);
                continue;
            }
            if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        if b == b'\'' || b == b'"' {
            quote = Some(b);
            i += 1;
            continue;
        }
        if b == b'=' && bytes.get(i + 1) == Some(&b'=') {
            let lhs = expr[..i].trim();
            let rhs = expr[i + 2..].trim();
            let val = parse_json_path_literal(rhs)?;
            return Some((lhs, Some((JsonPathOp::Eq, val))));
        }
        if b == b'!' && bytes.get(i + 1) == Some(&b'=') {
            let lhs = expr[..i].trim();
            let rhs = expr[i + 2..].trim();
            let val = parse_json_path_literal(rhs)?;
            return Some((lhs, Some((JsonPathOp::Ne, val))));
        }
        i += 1;
    }
    Some((expr, None))
}

fn parse_json_path_literal(raw: &str) -> Option<Value> {
    if raw.starts_with('\'') && raw.ends_with('\'') && raw.len() >= 2 {
        let inner = &raw[1..raw.len() - 1];
        return Some(Value::String(unescape_quoted(inner)));
    }
    serde_json::from_str::<Value>(raw).ok()
}

fn unescape_quoted(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(next) = chars.next() {
                match next {
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    'b' => out.push('\u{0008}'),
                    'f' => out.push('\u{000C}'),
                    other => out.push(other),
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn parse_json_path_segments(path: &str) -> Option<Vec<PathSeg>> {
    let bytes = path.as_bytes();
    if bytes.first() != Some(&b'$') {
        return None;
    }
    let mut i = 1;
    let mut segs = Vec::new();
    while i < bytes.len() {
        if segs.len() >= MAX_JSON_PATH_STEPS {
            return None;
        }
        match bytes[i] {
            b'.' => {
                i += 1;
                if bytes.get(i) == Some(&b'*') {
                    segs.push(PathSeg::Wildcard);
                    i += 1;
                    continue;
                }
                let start = i;
                while i < bytes.len() && bytes[i] != b'.' && bytes[i] != b'[' {
                    i += 1;
                }
                if i == start {
                    return None;
                }
                let key = std::str::from_utf8(&bytes[start..i]).ok()?.to_owned();
                segs.push(PathSeg::Key(key));
            }
            b'[' => {
                i += 1;
                match bytes.get(i)? {
                    b'*' => {
                        i += 1;
                        if bytes.get(i) != Some(&b']') {
                            return None;
                        }
                        i += 1;
                        segs.push(PathSeg::Wildcard);
                    }
                    q @ (b'\'' | b'"') => {
                        let quote = *q;
                        i += 1;
                        let start = i;
                        while i < bytes.len() {
                            if bytes[i] == b'\\' {
                                i = i.saturating_add(2);
                                continue;
                            }
                            if bytes[i] == quote {
                                break;
                            }
                            i += 1;
                        }
                        if i >= bytes.len() || bytes.get(i + 1) != Some(&b']') {
                            return None;
                        }
                        let raw_key = std::str::from_utf8(&bytes[start..i]).ok()?;
                        segs.push(PathSeg::Key(unescape_quoted(raw_key)));
                        i += 2;
                    }
                    b'0'..=b'9' => {
                        let start = i;
                        while i < bytes.len() && bytes[i].is_ascii_digit() {
                            i += 1;
                        }
                        if bytes.get(i) != Some(&b']') {
                            return None;
                        }
                        let idx = std::str::from_utf8(&bytes[start..i])
                            .ok()?
                            .parse::<usize>()
                            .ok()?;
                        segs.push(PathSeg::Index(idx));
                        i += 1;
                    }
                    _ => return None,
                }
            }
            _ => return None,
        }
    }
    Some(segs)
}

/// Parsed `graphql-transport-ws` protocol message.
#[derive(Clone, Debug, PartialEq)]
pub enum GraphQlWsMessage {
    ConnectionInit { payload: Option<Value> },
    ConnectionAck { payload: Option<Value> },
    Ping { payload: Option<Value> },
    Pong { payload: Option<Value> },
    Subscribe { id: String, operation: GraphQlRequestOp },
    Next { id: String, payload: Value },
    Error { id: String, payload: Value },
    Complete { id: String },
}

/// Parses a `graphql-transport-ws` JSON frame without affecting non-GraphQL WebSocket traffic.
pub fn parse_graphql_ws_message(text: &str) -> Option<GraphQlWsMessage> {
    if text.len() > MAX_GRAPHQL_DOC_BYTES {
        return None;
    }
    let val = serde_json::from_str::<Value>(text).ok()?;
    let obj = val.as_object()?;
    let msg_type = obj.get("type")?.as_str()?;
    match msg_type {
        "connection_init" => Some(GraphQlWsMessage::ConnectionInit {
            payload: obj.get("payload").cloned(),
        }),
        "connection_ack" => Some(GraphQlWsMessage::ConnectionAck {
            payload: obj.get("payload").cloned(),
        }),
        "ping" => Some(GraphQlWsMessage::Ping {
            payload: obj.get("payload").cloned(),
        }),
        "pong" => Some(GraphQlWsMessage::Pong {
            payload: obj.get("payload").cloned(),
        }),
        "subscribe" => {
            let id = obj.get("id")?.as_str()?.to_owned();
            let payload = obj.get("payload")?.as_object()?;
            let operation = extract_from_json_object(payload)?;
            Some(GraphQlWsMessage::Subscribe { id, operation })
        }
        "next" => Some(GraphQlWsMessage::Next {
            id: obj.get("id")?.as_str()?.to_owned(),
            payload: obj.get("payload").cloned()?,
        }),
        "error" => Some(GraphQlWsMessage::Error {
            id: obj.get("id")?.as_str()?.to_owned(),
            payload: obj.get("payload").cloned()?,
        }),
        "complete" => Some(GraphQlWsMessage::Complete {
            id: obj.get("id")?.as_str()?.to_owned(),
        }),
        _ => None,
    }
}

/// Builds a `graphql-transport-ws` `next` server frame.
pub fn build_graphql_ws_next(id: &str, data: Value) -> String {
    serde_json::json!({ "id": id, "type": "next", "payload": data }).to_string()
}

/// Builds a `graphql-transport-ws` `complete` server frame.
pub fn build_graphql_ws_complete(id: &str) -> String {
    serde_json::json!({ "id": id, "type": "complete" }).to_string()
}

/// Builds a `graphql-transport-ws` `error` server frame.
pub fn build_graphql_ws_error(id: &str, errors: Value) -> String {
    serde_json::json!({ "id": id, "type": "error", "payload": errors }).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_shorthand_and_named_operations_with_ignored_tokens() {
        let shorthand = parse_graphql_document("\u{FEFF}# lead comment\n, { viewer, { id } }").unwrap();
        assert_eq!(shorthand.len(), 1);
        assert_eq!(shorthand[0].operation_type, GraphQlOperationType::Query);
        assert_eq!(shorthand[0].name, None);
        assert_eq!(shorthand[0].root_fields, vec!["viewer"]);

        let complex = r#"
            # mutation NotAnOp { boom }
            fragment UserFields on User {
                id
                bio
            }
            mutation UpdateProfile($id: ID!, $bio: String = """mutation Fake { x } \""" still string""") @client(enabled: true) {
                # alias must resolve to real field name
                updated: updateUser(id: $id, note: "query Fake { y }", bio: $bio) @include(if: true) {
                    ...UserFields
                    ... on Admin @skip(if: false) {
                        role
                    }
                }
            }
        "#;
        let ops = parse_graphql_document(complex).unwrap();
        assert_eq!(ops.len(), 1);
        assert_eq!(ops[0].operation_type, GraphQlOperationType::Mutation);
        assert_eq!(ops[0].name.as_deref(), Some("UpdateProfile"));
        assert_eq!(ops[0].root_fields, vec!["updateUser"]);
    }

    #[test]
    fn selects_operation_per_spec_section_6_1() {
        let doc = r#"
            query GetA { a }
            mutation DoB { b }
        "#;
        let headers = HashMap::from([("content-type".into(), "application/json".into())]);

        // Ambiguous without operationName -> must NOT match
        let ambiguous = serde_json::to_vec(&json!({ "query": doc })).unwrap();
        assert!(extract_graphql_operations("POST", "", &headers, &ambiguous).is_empty());

        // Explicit operationName selects DoB
        let body = serde_json::to_vec(&json!({
            "query": doc,
            "operationName": "DoB",
            "variables": { "id": 7, "nested": { "ok": true } }
        }))
        .unwrap();
        let matcher = GraphQlMatcher {
            operation_type: Some(GraphQlOperationType::Mutation),
            operation_name: Some("DoB".into()),
            root_field: Some("b".into()),
            variables: HashMap::from([("nested".into(), json!({ "ok": true }))]),
            query_contains: None,
        };
        assert!(matcher.matches_http_request("POST", "", &headers, &body));

        // Mismatched operationName -> must NOT match
        let wrong = serde_json::to_vec(&json!({ "query": doc, "operationName": "Missing" })).unwrap();
        assert!(extract_graphql_operations("POST", "", &headers, &wrong).is_empty());
    }

    #[test]
    fn supports_application_graphql_get_and_batched_posts() {
        // 1. POST application/graphql
        let raw_headers = HashMap::from([("content-type".into(), "application/graphql; charset=utf-8".into())]);
        let ops = extract_graphql_operations("POST", "", &raw_headers, b"query RawDoc { ping }");
        assert_eq!(ops.len(), 1);
        assert_eq!(ops[0].operation_name.as_deref(), Some("RawDoc"));
        assert_eq!(ops[0].root_fields, vec!["ping"]);

        // 2. GET with percent-encoded query, operationName, variables
        let q = "query=query+GetUser%28%24id%3AID%21%29%7Buser%28id%3A%24id%29%7Bid%7D%7D&operationName=GetUser&variables=%7B%22id%22%3A%2242%22%7D";
        let get_ops = extract_graphql_operations("GET", q, &HashMap::new(), b"");
        assert_eq!(get_ops.len(), 1);
        assert_eq!(get_ops[0].operation_name.as_deref(), Some("GetUser"));
        assert_eq!(get_ops[0].variables.get("id"), Some(&json!("42")));
        assert_eq!(get_ops[0].root_fields, vec!["user"]);

        // 3. Batched POST JSON array
        let json_headers = HashMap::from([("content-type".into(), "application/json".into())]);
        let batch = serde_json::to_vec(&json!([
            { "query": "query First { one }" },
            { "query": "mutation Second { two }", "variables": { "x": 1 } }
        ]))
        .unwrap();
        let matcher = GraphQlMatcher {
            operation_type: Some(GraphQlOperationType::Mutation),
            operation_name: Some("Second".into()),
            variables: HashMap::from([("x".into(), json!(1))]),
            ..Default::default()
        };
        assert!(matcher.matches_http_request("POST", "", &json_headers, &batch));
    }

    #[test]
    fn hardening_rejects_malformed_binary_oversized_and_deep_inputs() {
        let headers = HashMap::from([("content-type".into(), "application/json".into())]);

        // Empty / invalid UTF-8 / non-JSON
        assert!(extract_graphql_operations("POST", "", &headers, b"").is_empty());
        assert!(extract_graphql_operations("POST", "", &headers, &[0xFF, 0xFE, 0xFD]).is_empty());
        assert!(extract_graphql_operations("POST", "", &headers, b"not json").is_empty());

        // Oversized document
        let huge = format!("query Huge {{ {} }}", "a ".repeat(MAX_GRAPHQL_DOC_BYTES / 2));
        assert!(parse_graphql_document(&huge).is_none());

        // Excessive brace nesting depth
        let deep = format!(
            "query Deep {} a {}",
            "{ ".repeat(MAX_GRAPHQL_DEPTH + 5),
            " }".repeat(MAX_GRAPHQL_DEPTH + 5)
        );
        assert!(parse_graphql_document(&deep).is_none());

        // Unterminated strings & block strings
        assert!(parse_graphql_document(r#"query Q { f(a: "unterminated) }"#).is_none());
        assert!(parse_graphql_document(r#"query Q { f(a: """unterminated) }"#).is_none());
        assert!(parse_graphql_document(r#"query Q { f(a: "line\nbreak") }"#).is_some());
        assert!(parse_graphql_document("query Q { f(a: \"raw\nnewline\") }").is_none());

        // Unmatched braces / garbage
        assert!(parse_graphql_document("query Q { a { b }").is_none());
        assert!(parse_graphql_document("type Query { hello: String }").is_none());
        assert!(parse_graphql_document("query Q { 123 }").is_none());
    }

    #[test]
    fn json_path_evaluator_handles_common_and_edge_cases() {
        let doc = json!({
            "operationName": "GetOrder",
            "variables": {
                "order-id": "ord_99",
                "limit": 20,
                "active": true,
                "cursor": null,
                "items": [
                    { "sku": "A1" },
                    { "sku": "B2" }
                ]
            }
        });

        assert!(matches_json_path(&doc, "$.operationName"));
        assert!(matches_json_path(&doc, "$.operationName == 'GetOrder'"));
        assert!(matches_json_path(&doc, "$.operationName == \"GetOrder\""));
        assert!(matches_json_path(&doc, "$.operationName != 'Other'"));
        assert!(!matches_json_path(&doc, "$.operationName == 'Other'"));
        assert!(matches_json_path(&doc, "$.variables['order-id'] == 'ord_99'"));
        assert!(matches_json_path(&doc, "$.variables.limit == 20"));
        assert!(matches_json_path(&doc, "$.variables.active == true"));
        assert!(matches_json_path(&doc, "$.variables.cursor"));
        assert!(matches_json_path(&doc, "$.variables.cursor == null"));
        assert!(!matches_json_path(&doc, "$.variables.missing"));
        assert!(matches_json_path(&doc, "$.variables.items[1].sku == 'B2'"));
        assert!(matches_json_path(&doc, "$.variables.items[*].sku == 'A1'"));
        assert!(!matches_json_path(&doc, "$.variables.items[*].sku == 'Z9'"));

        // Malformed paths never panic
        assert!(!matches_json_path(&doc, "operationName"));
        assert!(!matches_json_path(&doc, "$."));
        assert!(!matches_json_path(&doc, "$['unclosed"));
        assert!(!matches_json_path(&doc, "$[abc]"));
    }

    #[test]
    fn graphql_transport_ws_frame_parse_and_build() {
        assert_eq!(
            parse_graphql_ws_message(r#"{"type":"connection_init","payload":{"auth":"tok"}}"#),
            Some(GraphQlWsMessage::ConnectionInit {
                payload: Some(json!({"auth": "tok"}))
            })
        );
        let sub = parse_graphql_ws_message(
            r#"{"id":"sub-1","type":"subscribe","payload":{"query":"subscription OnTick { priceTick { value } }"}}"#,
        )
        .unwrap();
        match sub {
            GraphQlWsMessage::Subscribe { id, operation } => {
                assert_eq!(id, "sub-1");
                assert_eq!(operation.operation_type, GraphQlOperationType::Subscription);
                assert_eq!(operation.operation_name.as_deref(), Some("OnTick"));
                assert_eq!(operation.root_fields, vec!["priceTick"]);
            }
            other => panic!("unexpected ws message: {other:?}"),
        }

        let next = build_graphql_ws_next("sub-1", json!({ "data": { "priceTick": { "value": 101 } } }));
        assert!(matches!(
            parse_graphql_ws_message(&next),
            Some(GraphQlWsMessage::Next { id, .. }) if id == "sub-1"
        ));
        let err = build_graphql_ws_error("sub-1", json!([{ "message": "boom" }]));
        assert!(matches!(
            parse_graphql_ws_message(&err),
            Some(GraphQlWsMessage::Error { id, .. }) if id == "sub-1"
        ));
        let done = build_graphql_ws_complete("sub-1");
        assert_eq!(
            parse_graphql_ws_message(&done),
            Some(GraphQlWsMessage::Complete { id: "sub-1".into() })
        );

        // Non-GraphQL WS text returns None cleanly
        assert!(parse_graphql_ws_message(r#"{"event":"WELCOME"}"#).is_none());
        assert!(parse_graphql_ws_message("plain text").is_none());
        // Oversized WS payload rejected cleanly
        let huge_ws = "a".repeat(MAX_GRAPHQL_DOC_BYTES + 10);
        assert!(parse_graphql_ws_message(&huge_ws).is_none());
    }

    #[test]
    fn review_regression_tests_for_spec_and_hardening_fixes() {
        // 1. Unparseable RHS in JSONPath comparison must return false, NOT existence check
        let doc = json!({ "operationName": "GetOrder", "note": "a\nb" });
        assert!(!matches_json_path(&doc, "$.operationName == GetOrder"));
        assert!(!matches_json_path(&doc, "$.operationName == 'unclosed"));
        assert!(!matches_json_path(&doc, "$.operationName != GetOrder"));
        // Proper escape handling in single-quoted literals
        assert!(matches_json_path(&doc, r"$.note == 'a\nb'"));

        // 2. Wildcard fan-out cap prevents exponential memory amplification
        let fanout = json!({ "a": vec![vec![vec![0; 12]; 12]; 12] });
        assert!(!matches_json_path(&fanout, "$.a[*][*][*] == 999"));

        // 3. Inline fragment `on` without NamedType must fail
        assert!(parse_graphql_document("query Q { ... on { a } }").is_none());

        // 4. `application/graphql+json` must be parsed as JSON, not raw GraphQL
        let gj_headers = HashMap::from([("content-type".into(), "application/graphql+json; charset=utf-8".into())]);
        let gj_body = serde_json::to_vec(&json!({ "query": "query JsonGraphQl { ping }" })).unwrap();
        let gj_ops = extract_graphql_operations("POST", "", &gj_headers, &gj_body);
        assert_eq!(gj_ops.len(), 1);
        assert_eq!(gj_ops[0].operation_name.as_deref(), Some("JsonGraphQl"));

        // 5. GET variables=null allowed (empty variables map)
        let get_null_vars = extract_graphql_operations(
            "GET",
            "query=%7Bping%7D&variables=null",
            &HashMap::new(),
            b"",
        );
        assert_eq!(get_null_vars.len(), 1);
        assert!(get_null_vars[0].variables.is_empty());

        // 6. Duplicate operation names rejected per spec Section 6.1
        let dup_headers = HashMap::from([("content-type".into(), "application/json".into())]);
        let dup_body = serde_json::to_vec(&json!({
            "query": "query Dup { a } query Dup { b }",
            "operationName": "Dup"
        }))
        .unwrap();
        assert!(extract_graphql_operations("POST", "", &dup_headers, &dup_body).is_empty());

        // 7. Block string ending with escaped backslash closes properly
        let bs = r#"query Q { f(a: """foo\\""") }"#;
        assert!(parse_graphql_document(bs).is_some());

        // 8. Malformed fragment without `on <Type>` rejected
        assert!(parse_graphql_document("fragment on User { id } query Q { id }").is_none());
        assert!(parse_graphql_document("fragment UserFields { id } query Q { id }").is_none());

        // 9. Single-line string escaped newline disallowed per spec Section 2.9.4
        assert!(parse_graphql_document("query Q { f(a: \"bad\\\nline\") }").is_none());

        // 10. Directive without name rejected
        assert!(parse_graphql_document("query Q @(a: 1) { id }").is_none());
        assert!(parse_graphql_document("query Q { id @(a: 1) }").is_none());

        // 11. Unexpected tokens between operation name and `{` rejected
        assert!(parse_graphql_document("query Q garbage { id }").is_none());
    }
}

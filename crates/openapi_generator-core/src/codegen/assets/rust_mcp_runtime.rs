//! Zero-extra-dependency, zero-unsafe Model Context Protocol (MCP) JSON-RPC 2.0 STDIO server
//! runtime built on `serde`, `serde_json`, and `std::net::TcpStream`.
//!
//! Implements newline-delimited JSON-RPC 2.0 over stdin/stdout:
//! - `initialize` (returns protocolVersion `2024-11-05`, tool capabilities, serverInfo)
//! - `notifications/initialized` (notification — no response emitted)
//! - `ping`
//! - `tools/list` (returns all OpenAPI operations with fully resolved JSON Schema `inputSchema`)
//! - `tools/call` (validates arguments, forwards authenticated HTTP/1.1 request to `--base-url`)

use crate::http::{encode_base64, send, urlencode, HttpRequest};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, BufRead, Write};

pub const MCP_PROTOCOL_VERSION: &str = "2024-11-05";

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpToolParamSpec {
    pub arg_name: String,
    pub wire_name: String,
    pub location: String,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub explode: bool,
    #[serde(default)]
    pub delimiter: Option<String>,
    #[serde(default)]
    pub is_file: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpToolDefinition {
    pub name: String,
    pub operation_id: String,
    pub method: String,
    pub path: String,
    pub description: String,
    pub input_schema: Value,
    #[serde(default)]
    pub params: Vec<McpToolParamSpec>,
    #[serde(default)]
    pub content_type: Option<String>,
    #[serde(default)]
    pub body_kind: Option<String>,
    #[serde(default = "default_response_kind")]
    pub response_kind: String,
    #[serde(default)]
    pub security: Vec<String>,
    #[serde(default)]
    pub deprecated: bool,
}

fn default_response_kind() -> String {
    "json".to_string()
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct McpSecuritySchemeSpec {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(rename = "in", default)]
    pub location: Option<String>,
}

#[derive(Debug, Clone)]
pub struct McpServerConfig {
    pub base_url: String,
    pub server_name: String,
    pub server_version: String,
    pub bearer_token: Option<String>,
    pub basic_auth: Option<String>,
    pub api_key: Option<String>,
    pub api_key_header: Option<String>,
    pub default_headers: BTreeMap<String, String>,
    pub timeout_ms: u64,
}

impl McpServerConfig {
    pub fn new(base_url: impl Into<String>, server_name: impl Into<String>, server_version: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into(),
            server_name: server_name.into(),
            server_version: server_version.into(),
            bearer_token: None,
            basic_auth: None,
            api_key: None,
            api_key_header: None,
            default_headers: BTreeMap::new(),
            timeout_ms: 30_000,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpToolDescriptor {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

#[derive(Debug, Clone, Serialize)]
pub struct McpToolContent {
    #[serde(rename = "type")]
    pub kind: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpToolCallResult {
    pub content: Vec<McpToolContent>,
    pub is_error: bool,
}

/// Recursively resolves `#/models/<Name>` references in a tool `inputSchema` with cycle
/// protection and bounded depth so MCP clients receive self-contained JSON Schemas.
pub fn resolve_json_schema(
    schema: &Value,
    defs: &BTreeMap<String, Value>,
    seen: &BTreeSet<String>,
    depth: usize,
) -> Value {
    let Some(obj) = schema.as_object() else {
        return schema.clone();
    };

    if let Some(rf) = obj.get("$ref").and_then(Value::as_str) {
        if let Some(model_name) = rf.strip_prefix("#/models/") {
            if depth >= 6 || seen.contains(model_name) || !defs.contains_key(model_name) {
                let mut fallback = Map::new();
                fallback.insert("type".to_string(), Value::String("object".to_string()));
                let desc = obj
                    .get("description")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("Reference to {model_name}"));
                fallback.insert("description".to_string(), Value::String(desc));
                if obj.get("nullable").and_then(Value::as_bool) == Some(true) {
                    fallback.insert("nullable".to_string(), Value::Bool(true));
                }
                return Value::Object(fallback);
            }
            if let Some(target) = defs.get(model_name) {
                let mut next_seen = seen.clone();
                next_seen.insert(model_name.to_string());
                let mut expanded = resolve_json_schema(target, defs, &next_seen, depth + 1);
                if let Value::Object(ref mut merged) = expanded {
                    if let Some(desc) = obj.get("description") {
                        merged.insert("description".to_string(), desc.clone());
                    }
                    if obj.get("nullable").and_then(Value::as_bool) == Some(true) {
                        merged.insert("nullable".to_string(), Value::Bool(true));
                    }
                }
                return expanded;
            }
        }
    }

    let mut out = Map::new();
    for (k, v) in obj {
        match k.as_str() {
            "properties" => {
                if let Some(props) = v.as_object() {
                    let mut resolved = Map::new();
                    for (pk, pv) in props {
                        resolved.insert(pk.clone(), resolve_json_schema(pv, defs, seen, depth + 1));
                    }
                    out.insert(k.clone(), Value::Object(resolved));
                } else {
                    out.insert(k.clone(), v.clone());
                }
            }
            "items" => {
                out.insert(k.clone(), resolve_json_schema(v, defs, seen, depth + 1));
            }
            "prefixItems" | "oneOf" | "anyOf" => {
                if let Some(arr) = v.as_array() {
                    let resolved: Vec<Value> = arr
                        .iter()
                        .map(|item| resolve_json_schema(item, defs, seen, depth + 1))
                        .collect();
                    out.insert(k.clone(), Value::Array(resolved));
                } else {
                    out.insert(k.clone(), v.clone());
                }
            }
            "additionalProperties" if v.is_object() => {
                out.insert(k.clone(), resolve_json_schema(v, defs, seen, depth + 1));
            }
            _ => {
                out.insert(k.clone(), v.clone());
            }
        }
    }
    Value::Object(out)
}

fn stringify_param(value: &Value, delimiter: &str) -> String {
    match value {
        Value::Null => String::new(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        Value::Array(items) => items
            .iter()
            .map(|item| stringify_param(item, delimiter))
            .collect::<Vec<_>>()
            .join(delimiter),
        Value::Object(_) => serde_json::to_string(value).unwrap_or_default(),
    }
}

fn has_header_ignore_case(headers: &BTreeMap<String, String>, needle: &str) -> bool {
    headers
        .keys()
        .any(|k| k.eq_ignore_ascii_case(needle))
}

pub struct McpServer {
    tools: BTreeMap<String, McpToolDefinition>,
    descriptors: Vec<McpToolDescriptor>,
    security_schemes: BTreeMap<String, McpSecuritySchemeSpec>,
    config: McpServerConfig,
}

impl McpServer {
    pub fn new(
        tools: Vec<McpToolDefinition>,
        model_schemas: BTreeMap<String, Value>,
        security_schemes: BTreeMap<String, McpSecuritySchemeSpec>,
        config: McpServerConfig,
    ) -> Self {
        let mut tool_map = BTreeMap::new();
        let mut descriptors = Vec::with_capacity(tools.len());
        let empty_seen = BTreeSet::new();
        for tool in tools {
            let resolved = resolve_json_schema(&tool.input_schema, &model_schemas, &empty_seen, 0);
            descriptors.push(McpToolDescriptor {
                name: tool.name.clone(),
                description: tool.description.clone(),
                input_schema: resolved,
            });
            tool_map.insert(tool.name.clone(), tool);
        }
        Self {
            tools: tool_map,
            descriptors,
            security_schemes,
            config,
        }
    }

    pub fn list_tools(&self) -> &[McpToolDescriptor] {
        &self.descriptors
    }

    pub fn call_tool(&self, name: &str, raw_args: &Map<String, Value>) -> McpToolCallResult {
        let Some(tool) = self.tools.get(name) else {
            return McpToolCallResult {
                is_error: true,
                content: vec![McpToolContent {
                    kind: "text".to_string(),
                    text: json!({ "error": "Unknown tool", "tool": name }).to_string(),
                }],
            };
        };

        for p in &tool.params {
            if p.required {
                match raw_args.get(&p.arg_name) {
                    None | Some(Value::Null) => {
                        return McpToolCallResult {
                            is_error: true,
                            content: vec![McpToolContent {
                                kind: "text".to_string(),
                                text: json!({
                                    "error": "Missing required argument",
                                    "parameter": p.arg_name,
                                    "tool": tool.name,
                                })
                                .to_string(),
                            }],
                        };
                    }
                    _ => {}
                }
            }
        }

        let mut resolved_path = tool.path.clone();
        let mut query_pairs: Vec<(String, String)> = Vec::new();
        let mut headers: BTreeMap<String, String> = self.config.default_headers.clone();
        let mut cookies: BTreeMap<String, String> = BTreeMap::new();
        let mut body_value: Option<&Value> = None;
        let mut form_values: Vec<(String, String)> = Vec::new();

        for p in &tool.params {
            let Some(val) = raw_args.get(&p.arg_name) else {
                continue;
            };
            if val.is_null() {
                continue;
            }
            match p.location.as_str() {
                "path" => {
                    let encoded = urlencode(&stringify_param(val, ","));
                    let placeholder = format!("{{{}}}", p.wire_name);
                    resolved_path = resolved_path.replace(&placeholder, &encoded);
                }
                "query" => {
                    if let Some(arr) = val.as_array() {
                        if let Some(ref delim) = p.delimiter {
                            query_pairs.push((p.wire_name.clone(), stringify_param(val, delim)));
                        } else {
                            for item in arr {
                                if !item.is_null() {
                                    query_pairs
                                        .push((p.wire_name.clone(), stringify_param(item, ",")));
                                }
                            }
                        }
                    } else {
                        query_pairs.push((p.wire_name.clone(), stringify_param(val, ",")));
                    }
                }
                "header" => {
                    let delim = p.delimiter.as_deref().unwrap_or(",");
                    headers.insert(p.wire_name.clone(), stringify_param(val, delim));
                }
                "cookie" => {
                    cookies.insert(p.wire_name.clone(), stringify_param(val, ","));
                }
                "body" => {
                    body_value = Some(val);
                }
                "form" => {
                    form_values.push((p.wire_name.clone(), stringify_param(val, ",")));
                }
                _ => {}
            }
        }

        self.apply_auth(&tool.security, &mut query_pairs, &mut headers, &mut cookies);

        if !cookies.is_empty() {
            let cookie_str = cookies
                .iter()
                .map(|(k, v)| format!("{k}={}", urlencode(v)))
                .collect::<Vec<_>>()
                .join("; ");
            headers.insert("Cookie".to_string(), cookie_str);
        }

        let body_bytes: Option<Vec<u8>> = if matches!(
            tool.body_kind.as_deref(),
            Some("form") | Some("multipart")
        ) && !form_values.is_empty()
        {
            let encoded = form_values
                .iter()
                .map(|(k, v)| format!("{}={}", urlencode(k), urlencode(v)))
                .collect::<Vec<_>>()
                .join("&");
            if !has_header_ignore_case(&headers, "content-type") {
                headers.insert(
                    "Content-Type".to_string(),
                    "application/x-www-form-urlencoded".to_string(),
                );
            }
            Some(encoded.into_bytes())
        } else if let Some(bv) = body_value {
            match tool.body_kind.as_deref() {
                Some("text") => {
                    if !has_header_ignore_case(&headers, "content-type") {
                        headers.insert(
                            "Content-Type".to_string(),
                            tool.content_type
                                .clone()
                                .unwrap_or_else(|| "text/plain".to_string()),
                        );
                    }
                    Some(stringify_param(bv, ",").into_bytes())
                }
                Some("binary") => {
                    if !has_header_ignore_case(&headers, "content-type") {
                        headers.insert(
                            "Content-Type".to_string(),
                            tool.content_type
                                .clone()
                                .unwrap_or_else(|| "application/octet-stream".to_string()),
                        );
                    }
                    Some(stringify_param(bv, ",").into_bytes())
                }
                _ => {
                    if !has_header_ignore_case(&headers, "content-type") {
                        headers.insert(
                            "Content-Type".to_string(),
                            tool.content_type
                                .clone()
                                .unwrap_or_else(|| "application/json".to_string()),
                        );
                    }
                    match serde_json::to_vec(bv) {
                        Ok(v) => Some(v),
                        Err(e) => {
                            return McpToolCallResult {
                                is_error: true,
                                content: vec![McpToolContent {
                                    kind: "text".to_string(),
                                    text: json!({
                                        "error": "Failed to serialize request body",
                                        "message": e.to_string(),
                                    })
                                    .to_string(),
                                }],
                            };
                        }
                    }
                }
            }
        } else {
            None
        };

        let req = HttpRequest {
            method: tool.method.clone(),
            base_url: self.config.base_url.clone(),
            path: resolved_path,
            query: query_pairs,
            headers,
            body: body_bytes,
            timeout_ms: self.config.timeout_ms,
        };

        let resp = match send(&req) {
            Ok(r) => r,
            Err(e) => {
                return McpToolCallResult {
                    is_error: true,
                    content: vec![McpToolContent {
                        kind: "text".to_string(),
                        text: json!({
                            "error": "HTTP request failed",
                            "tool": tool.name,
                            "method": tool.method,
                            "message": e,
                        })
                        .to_string(),
                    }],
                };
            }
        };

        if resp.status >= 400 {
            let raw_text = String::from_utf8_lossy(&resp.body).to_string();
            let parsed_body: Value = serde_json::from_str(&raw_text)
                .unwrap_or_else(|_| Value::String(raw_text));
            let text = serde_json::to_string_pretty(&json!({
                "error": true,
                "status": resp.status,
                "statusText": resp.reason,
                "body": parsed_body,
            }))
            .unwrap_or_else(|_| format!("{{\"error\":true,\"status\":{}}}", resp.status));
            return McpToolCallResult {
                is_error: true,
                content: vec![McpToolContent {
                    kind: "text".to_string(),
                    text,
                }],
            };
        }

        if tool.response_kind == "empty" || resp.status == 204 {
            return McpToolCallResult {
                is_error: false,
                content: vec![McpToolContent {
                    kind: "text".to_string(),
                    text: json!({ "ok": true, "status": resp.status }).to_string(),
                }],
            };
        }

        if tool.response_kind == "binary" {
            let ct = resp
                .headers
                .get("content-type")
                .cloned()
                .unwrap_or_else(|| "application/octet-stream".to_string());
            return McpToolCallResult {
                is_error: false,
                content: vec![McpToolContent {
                    kind: "text".to_string(),
                    text: json!({
                        "contentType": ct,
                        "bytes": resp.body.len(),
                        "base64": encode_base64(&resp.body),
                    })
                    .to_string(),
                }],
            };
        }

        let raw_text = String::from_utf8_lossy(&resp.body).to_string();
        if tool.response_kind == "text" {
            return McpToolCallResult {
                is_error: false,
                content: vec![McpToolContent {
                    kind: "text".to_string(),
                    text: raw_text,
                }],
            };
        }

        let formatted = match serde_json::from_str::<Value>(&raw_text) {
            Ok(v) => serde_json::to_string_pretty(&v).unwrap_or(raw_text),
            Err(_) => raw_text,
        };
        McpToolCallResult {
            is_error: false,
            content: vec![McpToolContent {
                kind: "text".to_string(),
                text: formatted,
            }],
        }
    }

    fn apply_auth(
        &self,
        tool_security: &[String],
        query_pairs: &mut Vec<(String, String)>,
        headers: &mut BTreeMap<String, String>,
        cookies: &mut BTreeMap<String, String>,
    ) {
        if let Some(ref token) = self.config.bearer_token {
            if !has_header_ignore_case(headers, "authorization") {
                headers.insert("Authorization".to_string(), format!("Bearer {token}"));
            }
        }
        if let Some(ref basic) = self.config.basic_auth {
            if !has_header_ignore_case(headers, "authorization") {
                headers.insert(
                    "Authorization".to_string(),
                    format!("Basic {}", encode_base64(basic.as_bytes())),
                );
            }
        }
        if let Some(ref key) = self.config.api_key {
            let mut applied = false;
            for scheme_name in tool_security {
                if let Some(spec) = self.security_schemes.get(scheme_name) {
                    if spec.kind == "apiKey" {
                        let wire_name = self
                            .config
                            .api_key_header
                            .clone()
                            .or_else(|| spec.name.clone())
                            .unwrap_or_else(|| "X-API-Key".to_string());
                        match spec.location.as_deref() {
                            Some("query") => query_pairs.push((wire_name, key.clone())),
                            Some("cookie") => {
                                cookies.insert(wire_name, key.clone());
                            }
                            _ => {
                                headers.insert(wire_name, key.clone());
                            }
                        }
                        applied = true;
                    }
                }
            }
            if !applied {
                let hdr = self
                    .config
                    .api_key_header
                    .clone()
                    .unwrap_or_else(|| "X-API-Key".to_string());
                headers.insert(hdr, key.clone());
            }
        }
    }

    /// Process a single JSON-RPC 2.0 request line. Returns `None` for notifications (no `id`).
    pub fn handle_json_line(&self, line: &str) -> Option<String> {
        let parsed: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(e) => {
                let err = json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": {
                        "code": -32700,
                        "message": format!("Parse error: {e}"),
                    }
                });
                return Some(err.to_string());
            }
        };

        let Some(obj) = parsed.as_object() else {
            let err = json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": {
                    "code": -32600,
                    "message": "Invalid Request: expected JSON object",
                }
            });
            return Some(err.to_string());
        };

        let id = obj.get("id").cloned();
        let Some(method) = obj.get("method").and_then(Value::as_str) else {
            let err = json!({
                "jsonrpc": "2.0",
                "id": id.unwrap_or(Value::Null),
                "error": {
                    "code": -32600,
                    "message": "Invalid Request: missing string `method`",
                }
            });
            return Some(err.to_string());
        };

        // JSON-RPC 2.0 notifications omit `id` and must not elicit a response.
        let Some(req_id) = id else {
            return None;
        };

        let params = obj.get("params").and_then(Value::as_object);

        let response = match method {
            "initialize" => json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {
                    "protocolVersion": MCP_PROTOCOL_VERSION,
                    "capabilities": {
                        "tools": {
                            "listChanged": false
                        }
                    },
                    "serverInfo": {
                        "name": self.config.server_name,
                        "version": self.config.server_version,
                    }
                }
            }),
            "ping" => json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {}
            }),
            "tools/list" => json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {
                    "tools": self.list_tools(),
                }
            }),
            "tools/call" => {
                let tool_name = params
                    .and_then(|p| p.get("name"))
                    .and_then(Value::as_str);
                match tool_name {
                    Some(name) => {
                        let empty_args = Map::new();
                        let args = params
                            .and_then(|p| p.get("arguments"))
                            .and_then(Value::as_object)
                            .unwrap_or(&empty_args);
                        let res = self.call_tool(name, args);
                        json!({
                            "jsonrpc": "2.0",
                            "id": req_id,
                            "result": res,
                        })
                    }
                    None => json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "error": {
                            "code": -32602,
                            "message": "Invalid params: tools/call requires string `name`",
                        }
                    }),
                }
            }
            other => json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "error": {
                    "code": -32601,
                    "message": format!("Method not found: {other}"),
                }
            }),
        };

        Some(response.to_string())
    }

    /// Run the newline-delimited JSON-RPC 2.0 loop over stdin/stdout until EOF.
    pub fn serve_stdio(&self) -> Result<(), String> {
        let stdin = io::stdin();
        let stdout = io::stdout();
        let mut out = stdout.lock();
        for line_res in stdin.lock().lines() {
            let line = line_res.map_err(|e| format!("stdin read error: {e}"))?;
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some(reply) = self.handle_json_line(trimmed) {
                writeln!(out, "{reply}").map_err(|e| format!("stdout write error: {e}"))?;
                out.flush().map_err(|e| format!("stdout flush error: {e}"))?;
            }
        }
        Ok(())
    }
}

/// Parse CLI flags for the standalone STDIO MCP server binary.
pub fn parse_cli_config(
    args: &[String],
    default_base_url: &str,
    default_name: &str,
    default_version: &str,
) -> Result<(McpServerConfig, bool, bool), String> {
    let mut cfg = McpServerConfig::new(
        std::env::var("OPENAPI_BASE_URL").unwrap_or_else(|_| default_base_url.to_string()),
        default_name,
        default_version,
    );
    cfg.bearer_token = std::env::var("OPENAPI_BEARER_TOKEN").ok();
    cfg.basic_auth = std::env::var("OPENAPI_BASIC_AUTH").ok();
    cfg.api_key = std::env::var("OPENAPI_API_KEY").ok();

    let mut show_help = false;
    let mut list_tools = false;
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        let (flag, inline_val) = match arg.split_once('=') {
            Some((f, v)) => (f, Some(v.to_string())),
            None => (arg.as_str(), None),
        };
        let next_val = |idx: &mut usize, inline: Option<String>, name: &str| -> Result<String, String> {
            if let Some(v) = inline {
                return Ok(v);
            }
            if *idx + 1 < args.len() {
                *idx += 1;
                Ok(args[*idx].clone())
            } else {
                Err(format!("missing value for {name}"))
            }
        };
        match flag {
            "-h" | "--help" => show_help = true,
            "--list-tools" => list_tools = true,
            "--base-url" => {
                cfg.base_url = next_val(&mut i, inline_val, "--base-url")?
                    .trim_end_matches('/')
                    .to_string();
            }
            "--bearer-token" => {
                cfg.bearer_token = Some(next_val(&mut i, inline_val, "--bearer-token")?);
            }
            "--basic-auth" => {
                cfg.basic_auth = Some(next_val(&mut i, inline_val, "--basic-auth")?);
            }
            "--api-key" => {
                cfg.api_key = Some(next_val(&mut i, inline_val, "--api-key")?);
            }
            "--api-key-header" => {
                cfg.api_key_header = Some(next_val(&mut i, inline_val, "--api-key-header")?);
            }
            "--header" => {
                let raw = next_val(&mut i, inline_val, "--header")?;
                let Some((k, v)) = raw.split_once(':') else {
                    return Err(format!("invalid --header `{raw}`: expected `Name: Value`"));
                };
                cfg.default_headers
                    .insert(k.trim().to_string(), v.trim().to_string());
            }
            "--timeout-ms" => {
                let raw = next_val(&mut i, inline_val, "--timeout-ms")?;
                cfg.timeout_ms = raw
                    .parse::<u64>()
                    .map_err(|_| format!("invalid --timeout-ms `{raw}`"))?;
            }
            "--server-name" => {
                cfg.server_name = next_val(&mut i, inline_val, "--server-name")?;
            }
            "--server-version" => {
                cfg.server_version = next_val(&mut i, inline_val, "--server-version")?;
            }
            other => {
                return Err(format!("unknown argument `{other}` (use --help)"));
            }
        }
        i += 1;
    }

    Ok((cfg, show_help, list_tools))
}

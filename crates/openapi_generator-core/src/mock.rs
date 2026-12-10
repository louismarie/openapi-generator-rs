//! Built-in instant-boot OpenAPI 3.0 / 3.1 / Swagger 2.0 mock HTTP server (`openapi-generator-rs mock`).
//!
//! Pure Rust `std::net::TcpListener` implementation (zero `unsafe`, zero `.unwrap()`/`.expect()`,
//! zero async-runtime overhead, < 5 ms startup):
//! - Routes every path and HTTP method in any Swagger 2.0 / OpenAPI 3.0 / 3.1 spec (including
//!   `{pathParam}` templates with static-before-parameterized precedence and automatic `servers`
//!   base-path stripping).
//! - Validates required authentication (Bearer, Basic, API Key in header/query/cookie → HTTP 401),
//!   required query/header/cookie parameters, scalar parameter types, and required request bodies
//!   (→ HTTP 400).
//! - Synthesizes valid typed JSON/text/binary responses directly from `example`/`examples` or
//!   recursively from response `schema` (matching types, formats `uuid`/`date-time`/`date`/`email`/
//!   `uri`/`decimal`, enums, `allOf`, `oneOf`/`anyOf` + discriminators, required fields, and cycle
//!   guards for recursive schemas).
//! - Supports Stoplight Prism-compatible `Prefer: code=404` / `Prefer: code=422, example=foo`
//!   response forcing for deterministic SDK and frontend error-path testing.

use crate::bundle::{load_spec_from_path, LoadOptions};
use crate::error::{GeneratorError, Result};
use crate::ir::{BodyKind, Ir, Operation, ParamLocation, SecurityScheme, TypeKind};
use crate::lower::build_ir;
use crate::pointer::resolve_pointer;
use crate::swagger2::maybe_upgrade_swagger2;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// Normalized HTTP request passed to [`MockEngine::handle`].
#[derive(Debug, Clone, Default)]
pub struct MockRequest {
    pub method: String,
    pub path: String,
    pub query: String,
    /// Lower-cased header names -> values.
    pub headers: BTreeMap<String, String>,
    pub body: String,
}

/// HTTP response produced by [`MockEngine::handle`].
#[derive(Debug, Clone)]
pub struct MockResponse {
    pub status: u16,
    pub content_type: String,
    pub headers: BTreeMap<String, String>,
    pub body: String,
}

impl MockResponse {
    fn json(status: u16, value: &Value) -> Self {
        Self {
            status,
            content_type: "application/json".to_string(),
            headers: BTreeMap::new(),
            body: value.to_string(),
        }
    }

    fn problem(status: u16, code: &str, detail: &str, instance: &str) -> Self {
        Self {
            status,
            content_type: "application/problem+json".to_string(),
            headers: BTreeMap::new(),
            body: json!({
                "type": format!("https://openapi-generator-rs.dev/problems/{code}"),
                "title": reason_phrase(status),
                "status": status,
                "detail": detail,
                "instance": instance,
                "error": code,
                "message": detail
            })
            .to_string(),
        }
    }
}

#[derive(Debug, Clone)]
enum PathSegment {
    Static(String),
    Param(String),
}

#[derive(Debug, Clone)]
struct RouteEntry {
    op: Operation,
    segments: Vec<PathSegment>,
    static_score: usize,
    /// Explicit per-operation security requirements (AND inside each BTreeSet, OR across Vec).
    /// `None` = inherit document-level security; `Some(vec![])` = explicitly public.
    security_requirements: Vec<Vec<String>>,
    /// Raw OpenAPI `responses` object for this operation (after dereferencing `$ref`s at lookup).
    raw_responses: Map<String, Value>,
    /// Raw JSON `requestBody` schema (if present) used for required-field & type validation.
    raw_request_body_schema: Option<Value>,
}

/// Pure, thread-safe OpenAPI mock request engine.
#[derive(Debug, Clone)]
pub struct MockEngine {
    doc: Value,
    ir: Ir,
    base_path_prefix: String,
    routes: Vec<RouteEntry>,
}

impl MockEngine {
    /// Build a mock engine from a parsed OpenAPI 3.0 / 3.1 / Swagger 2.0 JSON value.
    pub fn from_doc(doc: &Value) -> Result<Self> {
        let upgraded = maybe_upgrade_swagger2(doc)?;
        let ir = build_ir(&upgraded)?;
        let base_path_prefix = extract_base_path_prefix(&ir.base_path);
        let root_security = extract_security_requirements(upgraded.get("security"));

        let mut routes = Vec::new();
        for op in &ir.operations {
            if op.is_webhook {
                continue;
            }
            let segments = parse_template_segments(&op.path);
            let static_score = segments
                .iter()
                .filter(|s| matches!(s, PathSegment::Static(_)))
                .count();

            let raw_op = lookup_raw_operation(&upgraded, &op.path, &op.method);
            let security_requirements = match raw_op.and_then(|o| o.get("security")) {
                Some(sec_val) => extract_security_requirements(Some(sec_val)),
                None => root_security.clone(),
            };
            let raw_responses = raw_op
                .and_then(|o| o.get("responses"))
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            let raw_request_body_schema = raw_op
                .and_then(|o| o.get("requestBody"))
                .and_then(|rb| extract_json_request_body_schema(&upgraded, rb));

            routes.push(RouteEntry {
                op: op.clone(),
                segments,
                static_score,
                security_requirements,
                raw_responses,
                raw_request_body_schema,
            });
        }

        // Deterministic precedence: more static segments first, then more total segments, then path/method.
        routes.sort_by(|a, b| {
            b.static_score
                .cmp(&a.static_score)
                .then_with(|| b.segments.len().cmp(&a.segments.len()))
                .then_with(|| a.op.path.cmp(&b.op.path))
                .then_with(|| a.op.method.cmp(&b.op.method))
        });

        Ok(Self {
            doc: upgraded.into_owned(),
            ir,
            base_path_prefix,
            routes,
        })
    }

    /// Load a YAML/JSON spec file (resolving relative multi-file `$ref`s and Swagger 2.0) and
    /// construct a [`MockEngine`].
    pub fn from_path(path: &Path, load_opts: &LoadOptions) -> Result<Self> {
        let doc = load_spec_from_path(path, load_opts)?;
        Self::from_doc(&doc)
    }

    pub fn title(&self) -> &str {
        &self.ir.title
    }

    pub fn version(&self) -> &str {
        &self.ir.version
    }

    pub fn route_count(&self) -> usize {
        self.routes.len()
    }

    /// Route, validate, and synthesize a mock response for `req`.
    pub fn handle(&self, req: &MockRequest) -> MockResponse {
        let method = req.method.trim().to_ascii_uppercase();
        let req_segments = split_request_path(&req.path, &self.base_path_prefix);

        // Find routes matching path
        let mut path_matches: Vec<(&RouteEntry, BTreeMap<String, String>)> = Vec::new();
        for route in &self.routes {
            if let Some(params) = match_segments(&route.segments, &req_segments) {
                path_matches.push((route, params));
            }
        }

        if path_matches.is_empty() {
            if method == "OPTIONS" {
                return MockResponse {
                    status: 204,
                    content_type: "text/plain".to_string(),
                    headers: BTreeMap::new(),
                    body: String::new(),
                };
            }
            return MockResponse::problem(
                404,
                "not_found",
                &format!("No matching OpenAPI route for {} {}", method, req.path),
                &req.path,
            );
        }

        let matched = path_matches.iter().find(|(r, _)| r.op.method == method);
        let Some((route, path_params)) = matched else {
            if method == "OPTIONS" {
                return MockResponse {
                    status: 204,
                    content_type: "text/plain".to_string(),
                    headers: BTreeMap::new(),
                    body: String::new(),
                };
            }
            let allowed: Vec<&str> = path_matches
                .iter()
                .map(|(r, _)| r.op.method.as_str())
                .collect();
            let detail = format!("Method {} not allowed for {}", method, req.path);
            let mut resp = MockResponse {
                status: 405,
                content_type: "application/problem+json".to_string(),
                headers: BTreeMap::new(),
                body: json!({
                    "type": "https://openapi-generator-rs.dev/problems/method_not_allowed",
                    "title": reason_phrase(405),
                    "status": 405,
                    "detail": detail,
                    "instance": req.path,
                    "error": "method_not_allowed",
                    "message": detail,
                    "allowed": allowed
                })
                .to_string(),
            };
            resp.headers.insert("Allow".to_string(), allowed.join(", "));
            return resp;
        };

        let prefer = parse_prefer_header(req.headers.get("prefer").map(String::as_str));
        let query_params = parse_query_params(&req.query);
        let cookies = parse_cookie_header(req.headers.get("cookie").map(String::as_str));

        // 1. Honor `Prefer: code=<NNN>` directly for deterministic error/status testing.
        if let Some(forced_code) = prefer.code {
            return self.build_response_for_status(
                route,
                forced_code,
                prefer.example.as_deref(),
                path_params,
                &req.body,
            );
        }

        // 2. Validate required authentication schemes -> 401 Unauthorized (RFC 7807).
        if !route.security_requirements.is_empty()
            && !self.is_authorized(
                &route.security_requirements,
                &req.headers,
                &query_params,
                &cookies,
            )
        {
            return MockResponse::problem(
                401,
                "unauthorized",
                "Missing or invalid authentication credentials",
                &req.path,
            );
        }

        // 3. Validate required parameters (path, query, header, cookie) + scalar types -> 400 Bad Request (RFC 7807).
        if let Err(msg) =
            validate_parameters(route, path_params, &query_params, &req.headers, &cookies)
        {
            return MockResponse::problem(400, "bad_request", &msg, &req.path);
        }

        // 4. Validate required request body + JSON schema required fields/types -> 400 Bad Request (RFC 7807).
        if let Some(body_spec) = &route.op.body {
            if body_spec.required && req.body.trim().is_empty() {
                return MockResponse::problem(
                    400,
                    "bad_request",
                    "Missing required request body",
                    &req.path,
                );
            }
            if body_spec.kind == BodyKind::Json && !req.body.trim().is_empty() {
                let parsed_body = match serde_json::from_str::<Value>(&req.body) {
                    Ok(v) => v,
                    Err(_) => {
                        return MockResponse::problem(
                            400,
                            "bad_request",
                            "Invalid JSON request body",
                            &req.path,
                        );
                    }
                };
                if let Some(req_schema) = &route.raw_request_body_schema {
                    let mut active_refs = BTreeSet::new();
                    if let Err(msg) =
                        self.validate_json_body(&parsed_body, req_schema, 0, &mut active_refs)
                    {
                        return MockResponse::problem(400, "bad_request", &msg, &req.path);
                    }
                }
            }
        }

        // 5. Select preferred 2xx status and synthesize valid typed response!
        let status = pick_success_status(route);
        self.build_response_for_status(
            route,
            status,
            prefer.example.as_deref(),
            path_params,
            &req.body,
        )
    }

    fn is_authorized(
        &self,
        requirements: &[Vec<String>],
        headers: &BTreeMap<String, String>,
        query: &BTreeMap<String, Vec<String>>,
        cookies: &BTreeMap<String, String>,
    ) -> bool {
        // OR across requirement objects, AND within each requirement object.
        for req_set in requirements {
            if req_set.is_empty() {
                return true;
            }
            let all_ok = req_set.iter().all(|scheme_name| {
                let Some(scheme) = self.ir.security_schemes.get(scheme_name) else {
                    return true;
                };
                match scheme {
                    SecurityScheme::Bearer { .. }
                    | SecurityScheme::OAuth2
                    | SecurityScheme::OpenIdConnect => headers
                        .get("authorization")
                        .is_some_and(|v| !v.trim().is_empty()),
                    SecurityScheme::Basic => headers
                        .get("authorization")
                        .is_some_and(|v| v.to_ascii_lowercase().starts_with("basic ")),
                    SecurityScheme::ApiKey { name, location } => match location {
                        ParamLocation::Header => headers
                            .get(&name.to_ascii_lowercase())
                            .is_some_and(|v| !v.trim().is_empty()),
                        ParamLocation::Query => query
                            .get(name)
                            .is_some_and(|vals| vals.iter().any(|v| !v.trim().is_empty())),
                        ParamLocation::Cookie => {
                            cookies.get(name).is_some_and(|v| !v.trim().is_empty())
                        }
                        ParamLocation::Path => true,
                    },
                }
            });
            if all_ok {
                return true;
            }
        }
        false
    }

    fn validate_json_body(
        &self,
        value: &Value,
        schema: &Value,
        depth: usize,
        active_refs: &mut BTreeSet<String>,
    ) -> std::result::Result<(), String> {
        if depth > 12 {
            return Ok(());
        }

        if let Some(r) = schema.get("$ref").and_then(Value::as_str) {
            if !active_refs.insert(r.to_string()) {
                return Ok(());
            }
            let res = match resolve_pointer(&self.doc, r) {
                Ok(target) => self.validate_json_body(value, target, depth, active_refs),
                Err(_) => Ok(()),
            };
            active_refs.remove(r);
            return res;
        }

        if value.is_null() {
            if is_nullable_schema(schema) || primary_schema_type(schema) == Some("null") {
                return Ok(());
            }
            return Err("expected non-null JSON value".to_string());
        }

        // Validate allOf branches + merge required/properties
        if let Some(all_of) = schema.get("allOf").and_then(Value::as_array) {
            for sub in all_of {
                self.validate_json_body(value, sub, depth + 1, active_refs)?;
            }
        }

        // Validate oneOf / anyOf (accept if any variant validates)
        for key in ["oneOf", "anyOf"] {
            if let Some(variants) = schema.get(key).and_then(Value::as_array) {
                if !variants.is_empty() {
                    let mut first_err: Option<String> = None;
                    let mut matched_any = false;
                    for variant in variants {
                        match self.validate_json_body(value, variant, depth + 1, active_refs) {
                            Ok(()) => {
                                matched_any = true;
                                break;
                            }
                            Err(e) => {
                                if first_err.is_none() {
                                    first_err = Some(e);
                                }
                            }
                        }
                    }
                    if !matched_any {
                        if let Some(err) = first_err {
                            return Err(err);
                        }
                    }
                }
            }
        }

        if let Some(en) = schema.get("enum").and_then(Value::as_array) {
            if !en.is_empty() && !en.iter().any(|allowed| allowed == value) {
                return Err(format!(
                    "value {value} is not one of the allowed enum values"
                ));
            }
        }

        if let Some(c) = schema.get("const") {
            if value != c {
                return Err(format!("value {value} does not match required const {c}"));
            }
        }

        let ty = primary_schema_type(schema);
        match ty {
            Some("object") => self.validate_json_object(value, schema, depth, active_refs),
            Some("array") => {
                let Some(arr) = value.as_array() else {
                    return Err("expected a JSON array".to_string());
                };
                if let Some(items) = schema.get("items") {
                    for (idx, elem) in arr.iter().enumerate() {
                        self.validate_json_body(elem, items, depth + 1, active_refs)
                            .map_err(|e| format!("item [{idx}]: {e}"))?;
                    }
                }
                Ok(())
            }
            Some("string") => {
                if !value.is_string() {
                    return Err("expected a JSON string".to_string());
                }
                Ok(())
            }
            Some("integer") => {
                let is_int = value.as_i64().is_some()
                    || value.as_u64().is_some()
                    || value.as_f64().is_some_and(|f| f.fract() == 0.0);
                if !is_int {
                    return Err("expected a JSON integer".to_string());
                }
                Ok(())
            }
            Some("number") => {
                if !value.is_number() {
                    return Err("expected a JSON number".to_string());
                }
                Ok(())
            }
            Some("boolean") => {
                if !value.is_boolean() {
                    return Err("expected a JSON boolean".to_string());
                }
                Ok(())
            }
            _ => {
                if schema.get("properties").is_some() || schema.get("required").is_some() {
                    self.validate_json_object(value, schema, depth, active_refs)
                } else {
                    Ok(())
                }
            }
        }
    }

    fn validate_json_object(
        &self,
        value: &Value,
        schema: &Value,
        depth: usize,
        active_refs: &mut BTreeSet<String>,
    ) -> std::result::Result<(), String> {
        let Some(obj) = value.as_object() else {
            return Err("request body must be a JSON object".to_string());
        };
        let props = schema.get("properties").and_then(Value::as_object);

        if let Some(required) = schema.get("required").and_then(Value::as_array) {
            for req in required {
                let Some(field) = req.as_str() else {
                    continue;
                };
                let prop_schema = props
                    .and_then(|p| p.get(field))
                    .map(|ps| self.deref_value(ps, 0));
                if prop_schema
                    .and_then(|ps| ps.get("readOnly"))
                    .and_then(Value::as_bool)
                    == Some(true)
                {
                    continue;
                }
                match obj.get(field) {
                    None => {
                        return Err(format!("missing required JSON body field '{field}'"));
                    }
                    Some(Value::Null) => {
                        let nullable = prop_schema.is_some_and(is_nullable_schema);
                        if !nullable {
                            return Err(format!(
                                "required JSON body field '{field}' must not be null"
                            ));
                        }
                    }
                    Some(_) => {}
                }
            }
        }

        if let Some(props) = props {
            for (k, v) in obj {
                if let Some(prop_schema) = props.get(k) {
                    self.validate_json_body(v, prop_schema, depth + 1, active_refs)
                        .map_err(|e| format!("field '{k}': {e}"))?;
                }
            }
        }
        Ok(())
    }

    fn build_response_for_status(
        &self,
        route: &RouteEntry,
        status: u16,
        example_name: Option<&str>,
        path_params: &BTreeMap<String, String>,
        req_body: &str,
    ) -> MockResponse {
        if status == 204 {
            return MockResponse {
                status: 204,
                content_type: "text/plain".to_string(),
                headers: BTreeMap::new(),
                body: String::new(),
            };
        }

        let code_str = status.to_string();
        if let Some(resp_val) = self.find_raw_response(route, &code_str) {
            if let Some((ct, body)) =
                self.synthesize_from_response_obj(resp_val, example_name, path_params, req_body)
            {
                return MockResponse {
                    status,
                    content_type: ct,
                    headers: BTreeMap::new(),
                    body,
                };
            }
            return MockResponse {
                status,
                content_type: "text/plain".to_string(),
                headers: BTreeMap::new(),
                body: String::new(),
            };
        }

        if status >= 400 {
            return MockResponse::problem(
                status,
                &format!("http_{status}"),
                &format!("Mock response for HTTP {status}"),
                &route.op.path,
            );
        }

        MockResponse::json(status, &json!({}))
    }

    fn find_raw_response<'a>(&'a self, route: &'a RouteEntry, code: &str) -> Option<&'a Value> {
        let range_key = code
            .chars()
            .next()
            .map(|c| format!("{c}XX"))
            .unwrap_or_default();
        let raw = route
            .raw_responses
            .get(code)
            .or_else(|| route.raw_responses.get(&range_key))
            .or_else(|| route.raw_responses.get(&range_key.to_ascii_lowercase()))
            .or_else(|| route.raw_responses.get("default"))?;
        Some(self.deref_value(raw, 0))
    }

    fn deref_value<'a>(&'a self, v: &'a Value, depth: usize) -> &'a Value {
        if depth > 16 {
            return v;
        }
        if let Some(r) = v.get("$ref").and_then(Value::as_str) {
            if let Ok(target) = resolve_pointer(&self.doc, r) {
                return self.deref_value(target, depth + 1);
            }
        }
        v
    }

    fn synthesize_from_response_obj(
        &self,
        resp_obj: &Value,
        example_name: Option<&str>,
        path_params: &BTreeMap<String, String>,
        req_body: &str,
    ) -> Option<(String, String)> {
        let content = resp_obj.get("content")?.as_object()?;
        if content.is_empty() {
            return None;
        }
        // Pick media type: prefer application/json, *+json, text/*, application/octet-stream, then first.
        let (ct, media) = content
            .get_key_value("application/json")
            .or_else(|| {
                content
                    .iter()
                    .find(|(k, _)| k.to_ascii_lowercase().contains("json"))
            })
            .or_else(|| {
                content
                    .iter()
                    .find(|(k, _)| k.to_ascii_lowercase().starts_with("text/"))
            })
            .or_else(|| content.iter().next())?;

        // 1. Named example from `Prefer: example=<name>`
        if let Some(name) = example_name {
            if let Some(ex) = media
                .get("examples")
                .and_then(Value::as_object)
                .and_then(|m| m.get(name))
            {
                let resolved = self.deref_value(ex, 0);
                if let Some(val) = resolved.get("value") {
                    return Some((ct.clone(), format_media_value(ct, val)));
                }
            }
        }

        // 2. Direct `example`
        if let Some(ex) = media.get("example") {
            return Some((ct.clone(), format_media_value(ct, ex)));
        }

        // 3. First entry in `examples`
        if let Some(examples) = media.get("examples").and_then(Value::as_object) {
            for ex in examples.values() {
                let resolved = self.deref_value(ex, 0);
                if let Some(val) = resolved.get("value") {
                    return Some((ct.clone(), format_media_value(ct, val)));
                }
            }
        }

        // 4. Recursive schema synthesis
        if let Some(schema) = media.get("schema") {
            let mut active_refs = BTreeSet::new();
            let mut val = self.synthesize_schema(schema, None, 0, &mut active_refs);
            apply_contextual_echo(&mut val, path_params, req_body);
            return Some((ct.clone(), format_media_value(ct, &val)));
        }

        if ct.to_ascii_lowercase().contains("json") {
            Some((ct.clone(), "{}".to_string()))
        } else {
            Some((ct.clone(), "ok".to_string()))
        }
    }

    fn synthesize_schema(
        &self,
        schema: &Value,
        prop_name: Option<&str>,
        depth: usize,
        active_refs: &mut BTreeSet<String>,
    ) -> Value {
        if depth > 12 {
            return Value::Null;
        }

        // Handle $ref with cycle guard (do not burn structural depth on pure pointer indirection)
        if let Some(r) = schema.get("$ref").and_then(Value::as_str) {
            if !active_refs.insert(r.to_string()) {
                return Value::Null;
            }
            let res = match resolve_pointer(&self.doc, r) {
                Ok(target) => self.synthesize_schema(target, prop_name, depth, active_refs),
                Err(_) => json!({}),
            };
            active_refs.remove(r);
            return res;
        }

        // Prefer explicit example / default / const / enum
        if let Some(ex) = schema.get("example") {
            if !ex.is_null() {
                return ex.clone();
            }
        }
        if let Some(exs) = schema.get("examples").and_then(Value::as_array) {
            if let Some(first) = exs.iter().find(|v| !v.is_null()) {
                return first.clone();
            }
        }
        if let Some(c) = schema.get("const") {
            return c.clone();
        }
        if let Some(def) = schema.get("default") {
            if !def.is_null() {
                return def.clone();
            }
        }
        if let Some(en) = schema.get("enum").and_then(Value::as_array) {
            if let Some(first) = en.iter().find(|v| !v.is_null()) {
                return first.clone();
            }
        }

        // allOf composition
        if let Some(all_of) = schema.get("allOf").and_then(Value::as_array) {
            let mut merged = Map::new();
            for sub in all_of {
                if let Value::Object(obj) =
                    self.synthesize_schema(sub, prop_name, depth + 1, active_refs)
                {
                    for (k, v) in obj {
                        merged.insert(k, v);
                    }
                }
            }
            if let Some(props) = schema.get("properties").and_then(Value::as_object) {
                for (k, prop_schema) in props {
                    let v = self.synthesize_schema(prop_schema, Some(k), depth + 1, active_refs);
                    merged.insert(k.clone(), v);
                }
            }
            return Value::Object(merged);
        }

        // oneOf / anyOf composition
        for key in ["oneOf", "anyOf"] {
            if let Some(variants) = schema.get(key).and_then(Value::as_array) {
                if let Some(first) = variants.iter().find(|v| !is_null_schema(v)) {
                    let mut val = self.synthesize_schema(first, prop_name, depth + 1, active_refs);
                    // Ensure discriminator property matches mapping if present
                    if let Some(disc) = schema.get("discriminator").and_then(Value::as_object) {
                        if let Some(disc_prop) = disc.get("propertyName").and_then(Value::as_str) {
                            if let Some(mapping) = disc.get("mapping").and_then(Value::as_object) {
                                if let Some(first_ref) = first.get("$ref").and_then(Value::as_str) {
                                    if let Some((disc_val, _)) = mapping
                                        .iter()
                                        .find(|(_, target)| target.as_str() == Some(first_ref))
                                    {
                                        if let Some(obj) = val.as_object_mut() {
                                            obj.insert(
                                                disc_prop.to_string(),
                                                Value::String(disc_val.clone()),
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    }
                    return val;
                }
            }
        }

        // Determine primary schema type (supports OpenAPI 3.1 type arrays like ["string", "null"])
        let ty = primary_schema_type(schema);
        let format = schema.get("format").and_then(Value::as_str).unwrap_or("");

        match ty {
            Some("object") => self.synthesize_object(schema, depth, active_refs),
            Some("array") => {
                if let Some(prefix_items) = schema.get("prefixItems").and_then(Value::as_array) {
                    if depth >= 10 {
                        return Value::Array(Vec::new());
                    }
                    let elems: Vec<Value> = prefix_items
                        .iter()
                        .map(|it| self.synthesize_schema(it, prop_name, depth + 1, active_refs))
                        .collect();
                    Value::Array(elems)
                } else if let Some(items) = schema.get("items") {
                    if depth >= 10 {
                        return Value::Array(Vec::new());
                    }
                    let item = self.synthesize_schema(items, prop_name, depth + 1, active_refs);
                    if item.is_null() && !is_nullable_schema(items) {
                        Value::Array(Vec::new())
                    } else {
                        Value::Array(vec![item])
                    }
                } else {
                    Value::Array(Vec::new())
                }
            }
            Some("integer") => {
                let min = schema
                    .get("exclusiveMinimum")
                    .and_then(Value::as_i64)
                    .map(|v| v.saturating_add(1))
                    .or_else(|| schema.get("minimum").and_then(Value::as_i64))
                    .unwrap_or(1);
                let val = if min > 0 { min } else { 1 };
                json!(val)
            }
            Some("number") => {
                let min = schema
                    .get("exclusiveMinimum")
                    .and_then(Value::as_f64)
                    .map(|v| v + 0.5)
                    .or_else(|| schema.get("minimum").and_then(Value::as_f64))
                    .unwrap_or(12.5);
                let val = if min > 0.0 { min } else { 12.5 };
                json!(val)
            }
            Some("boolean") => json!(true),
            Some("string") => Value::String(synthesize_string(format, prop_name)),
            Some("null") => Value::Null,
            _ => {
                if schema.get("properties").is_some()
                    || schema.get("additionalProperties").is_some()
                {
                    self.synthesize_object(schema, depth, active_refs)
                } else {
                    Value::String(synthesize_string(format, prop_name))
                }
            }
        }
    }

    fn synthesize_object(
        &self,
        schema: &Value,
        depth: usize,
        active_refs: &mut BTreeSet<String>,
    ) -> Value {
        let mut out = Map::new();
        let required: BTreeSet<String> = schema
            .get("required")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();

        if let Some(props) = schema.get("properties").and_then(Value::as_object) {
            for (k, prop_schema) in props {
                let is_req = required.contains(k);
                // Avoid blowing up recursive optional properties past depth 6
                if !is_req && depth >= 6 && prop_schema.get("$ref").is_some() {
                    continue;
                }
                let val = self.synthesize_schema(prop_schema, Some(k), depth + 1, active_refs);
                if val.is_null() && !is_req && !is_nullable_schema(prop_schema) {
                    continue;
                }
                out.insert(k.clone(), val);
            }
        }

        if out.is_empty() {
            if let Some(ap) = schema.get("additionalProperties") {
                if ap.is_object() {
                    let sample = self.synthesize_schema(ap, Some("key"), depth + 1, active_refs);
                    if !sample.is_null() {
                        out.insert("exampleKey".to_string(), sample);
                    }
                }
            }
        }

        Value::Object(out)
    }
}

/// Handle to a running in-process mock HTTP server (cleanly shuts down on `Drop`).
pub struct MockServerHandle {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl MockServerHandle {
    /// Start serving `engine` on `host:port` (use `port = 0` for an OS-assigned ephemeral port).
    pub fn spawn(engine: MockEngine, host: &str, port: u16, quiet: bool) -> Result<Self> {
        let listener = TcpListener::bind((host, port)).map_err(|e| {
            GeneratorError::Io(format!("failed to bind mock server on {host}:{port}: {e}"))
        })?;
        let addr = listener.local_addr().map_err(|e| {
            GeneratorError::Io(format!("failed to read mock server local_addr: {e}"))
        })?;
        listener
            .set_nonblocking(true)
            .map_err(|e| GeneratorError::Io(format!("set_nonblocking failed: {e}")))?;

        let stop = Arc::new(AtomicBool::new(false));
        let stop_clone = Arc::clone(&stop);
        let engine = Arc::new(engine);

        let handle = thread::spawn(move || {
            while !stop_clone.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _peer)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                        let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
                        let eng = Arc::clone(&engine);
                        handle_tcp_stream(stream, &eng, quiet);
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(_) => break,
                }
            }
        });

        Ok(Self {
            addr,
            stop,
            handle: Some(handle),
        })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn port(&self) -> u16 {
        self.addr.port()
    }

    pub fn base_url(&self) -> String {
        format!("http://{}", self.addr)
    }

    pub fn shutdown(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = TcpStream::connect(self.addr);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for MockServerHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Start a blocking OpenAPI mock HTTP server for CLI usage (`openapi-generator-rs mock`).
pub fn serve_blocking(engine: MockEngine, host: &str, port: u16, quiet: bool) -> Result<()> {
    let t0 = Instant::now();
    let listener = TcpListener::bind((host, port)).map_err(|e| {
        GeneratorError::Io(format!("failed to bind mock server on {host}:{port}: {e}"))
    })?;
    let addr = listener
        .local_addr()
        .map_err(|e| GeneratorError::Io(format!("failed to read local_addr: {e}")))?;
    let boot_ms = t0.elapsed().as_secs_f64() * 1000.0;

    println!(
        "openapi-generator-rs mock server listening on http://{addr} ({} v{}, {} routes, booted in {:.2} ms)",
        engine.title(),
        engine.version(),
        engine.route_count(),
        boot_ms
    );
    let _ = std::io::stdout().flush();

    let engine = Arc::new(engine);
    for incoming in listener.incoming() {
        match incoming {
            Ok(stream) => {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
                let eng = Arc::clone(&engine);
                thread::spawn(move || handle_tcp_stream(stream, &eng, quiet));
            }
            Err(_) => continue,
        }
    }
    Ok(())
}

const MAX_REQUEST_LINE_BYTES: usize = 8 * 1024;
const MAX_HEADER_LINE_BYTES: usize = 8 * 1024;
const MAX_HEADERS_COUNT: usize = 128;
const MAX_HEADERS_TOTAL_BYTES: usize = 64 * 1024;
const MAX_BODY_BYTES: usize = 4 * 1024 * 1024;

enum ReadLineStatus {
    Line(String),
    Eof,
    TooLong,
}

fn read_line_bounded<R: BufRead>(reader: &mut R, max_bytes: usize) -> ReadLineStatus {
    let mut buf: Vec<u8> = Vec::new();
    loop {
        let available = match reader.fill_buf() {
            Ok([]) => {
                if buf.is_empty() {
                    return ReadLineStatus::Eof;
                }
                return ReadLineStatus::Line(String::from_utf8_lossy(&buf).into_owned());
            }
            Ok(chunk) => chunk,
            Err(_) => {
                if buf.is_empty() {
                    return ReadLineStatus::Eof;
                }
                return ReadLineStatus::Line(String::from_utf8_lossy(&buf).into_owned());
            }
        };
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            let take = pos + 1;
            if buf.len().saturating_add(take) > max_bytes {
                reader.consume(take);
                return ReadLineStatus::TooLong;
            }
            if let Some(slice) = available.get(..take) {
                buf.extend_from_slice(slice);
            }
            reader.consume(take);
            return ReadLineStatus::Line(String::from_utf8_lossy(&buf).into_owned());
        }
        let avail_len = available.len();
        if buf.len().saturating_add(avail_len) > max_bytes {
            reader.consume(avail_len);
            return ReadLineStatus::TooLong;
        }
        buf.extend_from_slice(available);
        reader.consume(avail_len);
    }
}

fn sanitize_header_text(s: &str) -> String {
    s.chars()
        .filter(|&c| c != '\r' && c != '\n' && c != '\0')
        .collect()
}

fn write_mock_response(stream: &mut TcpStream, resp: &MockResponse) {
    let reason = reason_phrase(resp.status);
    let bytes = resp.body.as_bytes();
    let safe_ct = sanitize_header_text(&resp.content_type);
    let mut header_block = format!(
        "HTTP/1.1 {} {reason}\r\nContent-Type: {safe_ct}\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Headers: *\r\nAccess-Control-Allow-Methods: GET, POST, PUT, PATCH, DELETE, OPTIONS, HEAD\r\nX-Mock-Server: openapi-generator-rs\r\nConnection: close\r\n",
        resp.status,
        bytes.len()
    );
    for (k, v) in &resp.headers {
        let sk = sanitize_header_text(k);
        let sv = sanitize_header_text(v);
        if !sk.is_empty() {
            header_block.push_str(&format!("{sk}: {sv}\r\n"));
        }
    }
    header_block.push_str("\r\n");

    let _ = stream.write_all(header_block.as_bytes());
    if !bytes.is_empty() {
        let _ = stream.write_all(bytes);
    }
    let _ = stream.flush();
}

fn handle_tcp_stream(mut stream: TcpStream, engine: &MockEngine, quiet: bool) {
    let Ok(cloned) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(cloned);
    let request_line = match read_line_bounded(&mut reader, MAX_REQUEST_LINE_BYTES) {
        ReadLineStatus::Eof => return,
        ReadLineStatus::TooLong => {
            let resp = MockResponse::problem(
                414,
                "uri_too_long",
                "Request line exceeds maximum allowed length",
                "/",
            );
            write_mock_response(&mut stream, &resp);
            return;
        }
        ReadLineStatus::Line(l) => l,
    };
    let parts: Vec<&str> = request_line.split_whitespace().collect();
    let (Some(method_raw), Some(raw_target)) = (parts.first(), parts.get(1)) else {
        let resp = MockResponse::problem(400, "bad_request", "Malformed HTTP request line", "/");
        write_mock_response(&mut stream, &resp);
        return;
    };
    let method = method_raw.to_ascii_uppercase();
    let (path, query) = match raw_target.split_once('?') {
        Some((p, q)) => (p.to_string(), q.to_string()),
        None => ((*raw_target).to_string(), String::new()),
    };

    let mut headers = BTreeMap::new();
    let mut header_count = 0usize;
    let mut total_header_bytes = 0usize;
    loop {
        let line = match read_line_bounded(&mut reader, MAX_HEADER_LINE_BYTES) {
            ReadLineStatus::Eof => break,
            ReadLineStatus::TooLong => {
                let resp = MockResponse::problem(
                    431,
                    "request_header_fields_too_large",
                    "HTTP header line exceeds maximum allowed length",
                    &path,
                );
                write_mock_response(&mut stream, &resp);
                return;
            }
            ReadLineStatus::Line(l) => l,
        };
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        header_count += 1;
        total_header_bytes = total_header_bytes.saturating_add(line.len());
        if header_count > MAX_HEADERS_COUNT || total_header_bytes > MAX_HEADERS_TOTAL_BYTES {
            let resp = MockResponse::problem(
                431,
                "request_header_fields_too_large",
                "HTTP headers exceed maximum allowed size or count",
                &path,
            );
            write_mock_response(&mut stream, &resp);
            return;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    let body = if headers
        .get("transfer-encoding")
        .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"))
    {
        match read_chunked_body(&mut reader) {
            Ok(b) => b,
            Err(status) => {
                let resp = MockResponse::problem(
                    status,
                    if status == 413 {
                        "payload_too_large"
                    } else {
                        "bad_request"
                    },
                    if status == 413 {
                        "Chunked request body exceeds limit"
                    } else {
                        "Malformed chunked request body"
                    },
                    &path,
                );
                write_mock_response(&mut stream, &resp);
                return;
            }
        }
    } else if let Some(raw_len) = headers.get("content-length") {
        let Ok(len) = raw_len.trim().parse::<usize>() else {
            let resp =
                MockResponse::problem(400, "bad_request", "Invalid Content-Length header", &path);
            write_mock_response(&mut stream, &resp);
            return;
        };
        if len > MAX_BODY_BYTES {
            let resp = MockResponse::problem(
                413,
                "payload_too_large",
                &format!("Request body of {len} bytes exceeds {MAX_BODY_BYTES}-byte limit"),
                &path,
            );
            write_mock_response(&mut stream, &resp);
            return;
        }
        let mut buf = Vec::with_capacity(len.min(64 * 1024));
        let mut limited = reader.take(len as u64);
        let _ = limited.read_to_end(&mut buf);
        String::from_utf8_lossy(&buf).to_string()
    } else {
        String::new()
    };

    let req = MockRequest {
        method,
        path,
        query,
        headers,
        body,
    };
    let resp = engine.handle(&req);
    if !quiet {
        eprintln!("[mock] {} {} -> {}", req.method, req.path, resp.status);
    }
    write_mock_response(&mut stream, &resp);
}

fn read_chunked_body(reader: &mut BufReader<TcpStream>) -> std::result::Result<String, u16> {
    let mut out = Vec::new();
    loop {
        let size_line = match read_line_bounded(reader, 256) {
            ReadLineStatus::Eof => break,
            ReadLineStatus::TooLong => return Err(400),
            ReadLineStatus::Line(l) => l,
        };
        let hex = size_line.trim().split(';').next().unwrap_or("");
        let Ok(size) = usize::from_str_radix(hex, 16) else {
            return Err(400);
        };
        if size == 0 {
            break;
        }
        let Some(new_total) = out.len().checked_add(size) else {
            return Err(413);
        };
        if new_total > MAX_BODY_BYTES {
            return Err(413);
        }
        let mut chunk = Vec::with_capacity(size.min(64 * 1024));
        let mut limited = reader.take(size as u64);
        if limited.read_to_end(&mut chunk).is_err() || chunk.len() != size {
            return Err(400);
        }
        out.extend_from_slice(&chunk);
        let mut crlf = [0u8; 2];
        let _ = reader.read_exact(&mut crlf);
    }
    Ok(String::from_utf8_lossy(&out).to_string())
}

fn reason_phrase(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        413 => "Payload Too Large",
        414 => "URI Too Long",
        422 => "Unprocessable Entity",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        _ => "OK",
    }
}

fn extract_base_path_prefix(base_path: &str) -> String {
    let trimmed = base_path.trim();
    if let Some(idx) = trimmed.find("://") {
        let after_scheme = trimmed.get(idx + 3..).unwrap_or("");
        if let Some(slash) = after_scheme.find('/') {
            let p = after_scheme
                .get(slash..)
                .unwrap_or("")
                .trim_end_matches('/');
            return p.to_string();
        }
        return String::new();
    }
    if trimmed.starts_with('/') {
        return trimmed.trim_end_matches('/').to_string();
    }
    String::new()
}

fn parse_template_segments(path: &str) -> Vec<PathSegment> {
    path.trim_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .map(|seg| {
            if let Some(inner) = seg.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
                PathSegment::Param(inner.to_string())
            } else {
                PathSegment::Static(seg.to_string())
            }
        })
        .collect()
}

fn split_request_path(raw_path: &str, base_prefix: &str) -> Vec<String> {
    let trimmed = raw_path.trim_end_matches('/');
    let stripped = if !base_prefix.is_empty() && trimmed.starts_with(base_prefix) {
        let rest = trimmed.get(base_prefix.len()..).unwrap_or("");
        if rest.is_empty() || rest.starts_with('/') {
            rest
        } else {
            trimmed
        }
    } else {
        trimmed
    };
    stripped
        .trim_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .map(percent_decode_path)
        .collect()
}

fn match_segments(template: &[PathSegment], actual: &[String]) -> Option<BTreeMap<String, String>> {
    if template.len() != actual.len() {
        return None;
    }
    let mut params = BTreeMap::new();
    for (seg, val) in template.iter().zip(actual.iter()) {
        match seg {
            PathSegment::Static(s) => {
                if s != val {
                    return None;
                }
            }
            PathSegment::Param(name) => {
                if val.is_empty() {
                    return None;
                }
                params.insert(name.clone(), val.clone());
            }
        }
    }
    Some(params)
}

fn lookup_raw_operation<'a>(doc: &'a Value, path: &str, method: &str) -> Option<&'a Value> {
    let path_item = doc.get("paths")?.get(path)?;
    let resolved_item = if let Some(r) = path_item.get("$ref").and_then(Value::as_str) {
        resolve_pointer(doc, r).ok()?
    } else {
        path_item
    };
    resolved_item.get(method.to_ascii_lowercase())
}

fn extract_json_request_body_schema(doc: &Value, raw_rb: &Value) -> Option<Value> {
    let mut cur = raw_rb;
    for _ in 0..16 {
        if let Some(r) = cur.get("$ref").and_then(Value::as_str) {
            cur = resolve_pointer(doc, r).ok()?;
        } else {
            break;
        }
    }
    let content = cur.get("content")?.as_object()?;
    let media = content.get("application/json").or_else(|| {
        content
            .iter()
            .find(|(k, _)| k.to_ascii_lowercase().contains("json"))
            .map(|(_, v)| v)
    })?;
    media.get("schema").cloned()
}

fn extract_security_requirements(sec: Option<&Value>) -> Vec<Vec<String>> {
    let Some(arr) = sec.and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in arr {
        if let Some(obj) = item.as_object() {
            let names: Vec<String> = obj.keys().cloned().collect();
            out.push(names);
        }
    }
    out
}

#[derive(Default)]
struct PreferDirective {
    code: Option<u16>,
    example: Option<String>,
}

fn parse_prefer_header(header: Option<&str>) -> PreferDirective {
    let mut out = PreferDirective::default();
    let Some(raw) = header else {
        return out;
    };
    for part in raw.split([',', ';']) {
        let trimmed = part.trim();
        if let Some((k, v)) = trimmed.split_once('=') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim().trim_matches('"');
            match key.as_str() {
                "code" | "status" => {
                    if let Ok(c) = val.parse::<u16>() {
                        if (100..=599).contains(&c) {
                            out.code = Some(c);
                        }
                    }
                }
                "example" if !val.is_empty() => {
                    out.example = Some(val.to_string());
                }
                _ => {}
            }
        }
    }
    out
}

fn parse_query_params(query: &str) -> BTreeMap<String, Vec<String>> {
    let mut map: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = match pair.split_once('=') {
            Some((k, v)) => (percent_decode_form(k), percent_decode_form(v)),
            None => (percent_decode_form(pair), String::new()),
        };
        map.entry(k).or_default().push(v);
    }
    map
}

fn parse_cookie_header(header: Option<&str>) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let Some(raw) = header else {
        return map;
    };
    for pair in raw.split(';') {
        if let Some((k, v)) = pair.split_once('=') {
            map.insert(k.trim().to_string(), percent_decode_path(v.trim()));
        }
    }
    map
}

/// RFC 3986 percent-decoding for URL path segments (preserves literal `+` characters).
fn percent_decode_path(input: &str) -> String {
    percent_decode_impl(input, false)
}

/// `application/x-www-form-urlencoded` percent-decoding for query strings (`+` → space).
fn percent_decode_form(input: &str) -> String {
    percent_decode_impl(input, true)
}

fn percent_decode_impl(input: &str, plus_as_space: bool) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        if b == b'%' {
            if let (Some(&b1), Some(&b2)) = (bytes.get(i + 1), bytes.get(i + 2)) {
                if let (Some(hi), Some(lo)) = (hex_val(b1), hex_val(b2)) {
                    out.push((hi << 4) | lo);
                    i += 3;
                    continue;
                }
            }
        } else if plus_as_space && b == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(b);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn validate_parameters(
    route: &RouteEntry,
    path_params: &BTreeMap<String, String>,
    query_params: &BTreeMap<String, Vec<String>>,
    headers: &BTreeMap<String, String>,
    cookies: &BTreeMap<String, String>,
) -> std::result::Result<(), String> {
    for p in &route.op.params {
        match p.location {
            ParamLocation::Path => {
                let Some(val) = path_params.get(&p.name) else {
                    return Err(format!("missing required path parameter '{}'", p.name));
                };
                validate_scalar_param(&p.name, val, &p.ty.kind)?;
            }
            ParamLocation::Query => match query_params.get(&p.name) {
                Some(vals) if !vals.is_empty() => {
                    for v in vals {
                        validate_scalar_param(&p.name, v, &p.ty.kind)?;
                    }
                }
                _ if p.required => {
                    return Err(format!("missing required query parameter '{}'", p.name));
                }
                _ => {}
            },
            ParamLocation::Header => match headers.get(&p.name.to_ascii_lowercase()) {
                Some(val) if !val.trim().is_empty() => {
                    validate_scalar_param(&p.name, val, &p.ty.kind)?;
                }
                _ if p.required => {
                    return Err(format!("missing required header '{}'", p.name));
                }
                _ => {}
            },
            ParamLocation::Cookie => match cookies.get(&p.name) {
                Some(val) if !val.trim().is_empty() => {
                    validate_scalar_param(&p.name, val, &p.ty.kind)?;
                }
                _ if p.required => {
                    return Err(format!("missing required cookie '{}'", p.name));
                }
                _ => {}
            },
        }
    }
    Ok(())
}

fn validate_scalar_param(
    name: &str,
    val: &str,
    kind: &TypeKind,
) -> std::result::Result<(), String> {
    match kind {
        TypeKind::Integer | TypeKind::Long => {
            if val.parse::<i64>().is_err() {
                return Err(format!(
                    "parameter '{name}' expects an integer, got '{val}'"
                ));
            }
        }
        TypeKind::Float | TypeKind::Double | TypeKind::Number => {
            if val.parse::<f64>().is_err() {
                return Err(format!("parameter '{name}' expects a number, got '{val}'"));
            }
        }
        TypeKind::Boolean
            if !matches!(
                val.to_ascii_lowercase().as_str(),
                "true" | "false" | "1" | "0"
            ) =>
        {
            return Err(format!("parameter '{name}' expects a boolean, got '{val}'"));
        }
        _ => {}
    }
    Ok(())
}

fn pick_success_status(route: &RouteEntry) -> u16 {
    let mut best: Option<u16> = None;
    for k in route.raw_responses.keys() {
        if let Ok(code) = k.parse::<u16>() {
            if (200..300).contains(&code) {
                best = Some(best.map_or(code, |cur| cur.min(code)));
            }
        }
    }
    if let Some(c) = best {
        return c;
    }
    if let Some(s) = &route.op.success {
        if let Ok(code) = s.status.parse::<u16>() {
            return code;
        }
    }
    200
}

fn format_media_value(content_type: &str, val: &Value) -> String {
    if content_type.to_ascii_lowercase().contains("json") {
        val.to_string()
    } else {
        match val {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        }
    }
}

fn primary_schema_type(schema: &Value) -> Option<&str> {
    match schema.get("type") {
        Some(Value::String(s)) => Some(s.as_str()),
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(Value::as_str)
            .find(|t| *t != "null")
            .or(Some("null")),
        _ => None,
    }
}

fn is_null_schema(schema: &Value) -> bool {
    matches!(schema.get("type").and_then(Value::as_str), Some("null"))
}

fn is_nullable_schema(schema: &Value) -> bool {
    if schema.get("nullable").and_then(Value::as_bool) == Some(true) {
        return true;
    }
    if let Some(arr) = schema.get("type").and_then(Value::as_array) {
        return arr.iter().any(|v| v.as_str() == Some("null"));
    }
    false
}

fn synthesize_string(format: &str, prop_name: Option<&str>) -> String {
    match format {
        "uuid" => "550e8400-e29b-41d4-a716-446655440000".to_string(),
        "date-time" => "2026-06-15T10:30:00Z".to_string(),
        "date" => "2026-06-15".to_string(),
        "email" | "idn-email" => "user@example.com".to_string(),
        "uri" | "url" | "uri-reference" => "https://example.com/resource".to_string(),
        "hostname" | "idn-hostname" => "api.example.com".to_string(),
        "ipv4" => "192.0.2.1".to_string(),
        "ipv6" => "2001:db8::1".to_string(),
        "decimal" | "money" => "12.34".to_string(),
        "byte" => "aGVsbG8=".to_string(),
        "binary" => "binary-payload".to_string(),
        _ => match prop_name {
            Some(p) if p.to_ascii_lowercase().contains("email") => "user@example.com".to_string(),
            Some(p) if p.to_ascii_lowercase().contains("url") => {
                "https://example.com/resource".to_string()
            }
            Some(p) if p.to_ascii_lowercase().contains("currency") => "USD".to_string(),
            Some(p) if !p.is_empty() => format!("mock_{p}"),
            _ => "string".to_string(),
        },
    }
}

/// Gently echo type-compatible scalar fields from path params or JSON request body into a
/// synthesized JSON object response so CRUD round-trips behave naturally while strictly preserving
/// every response schema type.
fn apply_contextual_echo(val: &mut Value, path_params: &BTreeMap<String, String>, req_body: &str) {
    let Some(obj) = val.as_object_mut() else {
        return;
    };
    if let Ok(Value::Object(body_obj)) = serde_json::from_str::<Value>(req_body) {
        for (k, bv) in body_obj {
            if let Some(target) = obj.get_mut(&k) {
                let same_kind = matches!(
                    (&*target, &bv),
                    (Value::String(_), Value::String(_))
                        | (Value::Number(_), Value::Number(_))
                        | (Value::Bool(_), Value::Bool(_))
                );
                if same_kind {
                    *target = bv;
                }
            }
        }
    }
    for (pk, pv) in path_params {
        let candidate_key = if obj.contains_key(pk) {
            Some(pk.as_str())
        } else if pk.to_ascii_lowercase().ends_with("id") && obj.contains_key("id") {
            Some("id")
        } else {
            None
        };
        if let Some(key) = candidate_key {
            if let Some(target) = obj.get_mut(key) {
                match target {
                    Value::String(_) => *target = Value::String(pv.clone()),
                    Value::Number(_) => {
                        if let Ok(n) = pv.parse::<i64>() {
                            *target = json!(n);
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn petstore_doc() -> Value {
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../parity/fixtures/01_petstore_crud.yaml");
        load_spec_from_path(&path, &LoadOptions::default()).unwrap()
    }

    #[test]
    fn mock_engine_routes_validates_and_synthesizes_petstore() {
        let engine = MockEngine::from_doc(&petstore_doc()).unwrap();
        assert!(engine.route_count() >= 7);

        // GET /pets -> 200 array of valid Pet objects
        let list = engine.handle(&MockRequest {
            method: "GET".into(),
            path: "/pets".into(),
            ..MockRequest::default()
        });
        assert_eq!(list.status, 200);
        let parsed: Value = serde_json::from_str(&list.body).unwrap();
        assert!(parsed.is_array());
        assert!(parsed[0].get("id").is_some());
        assert!(parsed[0].get("name").is_some());

        // GET /pets/42 -> echoes path param 42 into id
        let get_pet = engine.handle(&MockRequest {
            method: "GET".into(),
            path: "/pets/42".into(),
            ..MockRequest::default()
        });
        assert_eq!(get_pet.status, 200);
        let pet: Value = serde_json::from_str(&get_pet.body).unwrap();
        assert_eq!(pet["id"], 42);

        // GET /pets/not-a-number -> 400 Bad Request
        let bad = engine.handle(&MockRequest {
            method: "GET".into(),
            path: "/pets/not-a-number".into(),
            ..MockRequest::default()
        });
        assert_eq!(bad.status, 400);

        // Prefer: code=404 -> forces 404
        let mut headers = BTreeMap::new();
        headers.insert("prefer".into(), "code=404".into());
        let forced = engine.handle(&MockRequest {
            method: "GET".into(),
            path: "/pets/42".into(),
            headers,
            ..MockRequest::default()
        });
        assert_eq!(forced.status, 404);
    }

    #[test]
    fn mock_engine_enforces_required_headers_and_auth() {
        let sec_path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../parity/fixtures/09_security_schemes.json");
        let doc = load_spec_from_path(&sec_path, &LoadOptions::default()).unwrap();
        let engine = MockEngine::from_doc(&doc).unwrap();

        // Unauthenticated GET /secrets -> 401
        let unauth = engine.handle(&MockRequest {
            method: "GET".into(),
            path: "/secrets".into(),
            ..MockRequest::default()
        });
        assert_eq!(unauth.status, 401);

        // Authenticated GET /secrets -> 200
        let mut headers = BTreeMap::new();
        headers.insert("authorization".into(), "Bearer tok123".into());
        let ok = engine.handle(&MockRequest {
            method: "GET".into(),
            path: "/secrets".into(),
            headers,
            ..MockRequest::default()
        });
        assert_eq!(ok.status, 200);

        // Required Idempotency-Key header on Billing finalizeInvoice -> 400 when missing
        let bill_path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../parity/fixtures/02_billing_invoicing.json");
        let bill_doc = load_spec_from_path(&bill_path, &LoadOptions::default()).unwrap();
        let bill_engine = MockEngine::from_doc(&bill_doc).unwrap();
        let missing_hdr = bill_engine.handle(&MockRequest {
            method: "POST".into(),
            path: "/invoices/inv-1/finalize".into(),
            ..MockRequest::default()
        });
        assert_eq!(missing_hdr.status, 400);
        assert_eq!(missing_hdr.content_type, "application/problem+json");
        let prob: Value = serde_json::from_str(&missing_hdr.body).unwrap();
        assert_eq!(prob["status"], 400);
        assert!(prob["type"].as_str().unwrap().contains("bad_request"));
        assert!(prob["detail"].as_str().unwrap().contains("Idempotency-Key"));
    }

    #[test]
    fn mock_engine_validates_required_json_body_fields_and_serves_rfc7807_live_over_tcp() {
        let engine = MockEngine::from_doc(&petstore_doc()).unwrap();

        // Missing required JSON body field `name` on POST /pets -> RFC 7807 400
        let missing_field = engine.handle(&MockRequest {
            method: "POST".into(),
            path: "/pets".into(),
            body: r#"{"status":"available"}"#.into(),
            ..MockRequest::default()
        });
        assert_eq!(missing_field.status, 400);
        assert_eq!(missing_field.content_type, "application/problem+json");
        let p400: Value = serde_json::from_str(&missing_field.body).unwrap();
        assert_eq!(p400["status"], 400);
        assert_eq!(p400["title"], "Bad Request");
        assert!(p400["detail"].as_str().unwrap().contains("name"));

        // Unmatched route -> RFC 7807 404
        let not_found = engine.handle(&MockRequest {
            method: "GET".into(),
            path: "/no-such-endpoint".into(),
            ..MockRequest::default()
        });
        assert_eq!(not_found.status, 404);
        assert_eq!(not_found.content_type, "application/problem+json");
        let p404: Value = serde_json::from_str(&not_found.body).unwrap();
        assert_eq!(p404["status"], 404);
        assert_eq!(p404["title"], "Not Found");
        assert_eq!(p404["instance"], "/no-such-endpoint");

        // Live loopback TCP roundtrip on ephemeral port 0
        let server = MockServerHandle::spawn(engine, "127.0.0.1", 0, true).unwrap();
        let mut stream = TcpStream::connect(server.addr()).unwrap();
        stream
            .write_all(b"POST /pets HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
            .unwrap();
        let mut raw = String::new();
        stream.read_to_string(&mut raw).unwrap();
        assert!(
            raw.starts_with("HTTP/1.1 400 Bad Request\r\n"),
            "unexpected TCP response: {raw}"
        );
        assert!(raw.contains("Content-Type: application/problem+json\r\n"));
        assert!(raw.contains("\"status\":400"));

        let mut stream2 = TcpStream::connect(server.addr()).unwrap();
        let ok_body =
            r#"{"name":"TcpCat","photoUrls":["https://example.com/c.png"],"status":"available"}"#;
        let req2 = format!(
            "POST /pets HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{ok_body}",
            ok_body.len()
        );
        stream2.write_all(req2.as_bytes()).unwrap();
        let mut raw2 = String::new();
        stream2.read_to_string(&mut raw2).unwrap();
        assert!(
            raw2.starts_with("HTTP/1.1 201 Created\r\n"),
            "unexpected 201 TCP response: {raw2}"
        );
        assert!(raw2.contains("\"TcpCat\""));
    }
}

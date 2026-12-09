//! Transparent Swagger 2.0 → OpenAPI 3.0 upgrader.
//!
//! Detects `"swagger": "2.0"` specifications (YAML or JSON) and deterministically transforms
//! them into valid OpenAPI 3.0.3 documents so the rest of the pipeline (`validate`, `build_ir`,
//! `diff`, and all codegen targets) works identically for Swagger 2.0 and OpenAPI 3.0/3.1 specs.
//!
//! Handled conversions:
//! - `host` + `basePath` + `schemes` → `servers`
//! - `definitions` → `components.schemas` (with recursive `$ref` rewriting `#/definitions/X` → `#/components/schemas/X`)
//! - top-level `parameters` / `responses` → `components.parameters` / `components.responses`
//! - operation/path `parameters`: `in: body` → `requestBody`, `in: formData` → `multipart/form-data`
//!   or `application/x-www-form-urlencoded` `requestBody`, `collectionFormat` → `style` + `explode`,
//!   primitive/array fields → `schema`
//! - `consumes` / `produces` (root + operation override) → `content` media types
//! - `securityDefinitions` → `components.securitySchemes` (`basic`, `apiKey`, `oauth2` flows)
//! - `x-nullable: true` → `nullable: true` recursively
//! - `type: file` → `type: string, format: binary`
//! - Swagger 2.0 string `discriminator: "prop"` → OpenAPI 3.0 `discriminator: { propertyName: "prop" }`

use crate::error::{GeneratorError, Result};
use crate::pointer::resolve_pointer;
use serde_json::{Map, Value};
use std::borrow::Cow;

const MAX_DEPTH: usize = 128;

const HTTP_METHODS: &[&str] = &[
    "get", "put", "post", "delete", "options", "head", "patch", "trace",
];

const SCHEMA_PARAM_KEYS: &[&str] = &[
    "type",
    "format",
    "items",
    "enum",
    "default",
    "minimum",
    "maximum",
    "exclusiveMinimum",
    "exclusiveMaximum",
    "minLength",
    "maxLength",
    "pattern",
    "minItems",
    "maxItems",
    "uniqueItems",
    "multipleOf",
    "nullable",
    "x-nullable",
];

/// Returns `true` if `doc` is a Swagger 2.0 document (`"swagger": "2.0"`).
pub fn is_swagger2(doc: &Value) -> bool {
    doc.as_object()
        .and_then(|o| o.get("swagger"))
        .and_then(Value::as_str)
        .is_some_and(|v| v == "2.0" || v.starts_with("2.0."))
}

/// If `doc` is a Swagger 2.0 document, upgrade it to OpenAPI 3.0.3; otherwise borrow `doc` unchanged.
pub fn maybe_upgrade_swagger2(doc: &Value) -> Result<Cow<'_, Value>> {
    if is_swagger2(doc) {
        Ok(Cow::Owned(upgrade_swagger2(doc)?))
    } else {
        Ok(Cow::Borrowed(doc))
    }
}

/// Upgrade a Swagger 2.0 `serde_json::Value` document into an OpenAPI 3.0.3 document.
pub fn upgrade_swagger2(doc: &Value) -> Result<Value> {
    let root = doc
        .as_object()
        .ok_or_else(|| GeneratorError::InvalidSpec("document root must be an object".into()))?;

    let sw_ver = root
        .get("swagger")
        .and_then(Value::as_str)
        .ok_or_else(|| GeneratorError::InvalidSpec("missing `swagger` version field".into()))?;
    if !(sw_ver == "2.0" || sw_ver.starts_with("2.0.")) {
        return Err(GeneratorError::UnsupportedVersion(sw_ver.to_string()));
    }

    let mut out = Map::new();
    out.insert("openapi".to_string(), Value::String("3.0.3".to_string()));

    // Preserve standard top-level metadata and extensions.
    for key in ["info", "tags", "security", "externalDocs"] {
        if let Some(v) = root.get(key) {
            out.insert(key.to_string(), v.clone());
        }
    }
    for (k, v) in root {
        if k.starts_with("x-") {
            out.insert(k.clone(), v.clone());
        }
    }

    // host + basePath + schemes -> servers
    let servers = build_servers(root);
    if !servers.is_empty() {
        out.insert("servers".to_string(), Value::Array(servers));
    }

    let root_consumes = string_array(root.get("consumes"));
    let root_produces = string_array(root.get("produces"));

    // components
    let mut components = Map::new();

    // definitions -> components.schemas
    if let Some(defs) = root.get("definitions").and_then(Value::as_object) {
        let mut schemas = Map::new();
        for (name, schema) in defs {
            schemas.insert(name.clone(), upgrade_schema(schema, 0));
        }
        if !schemas.is_empty() {
            components.insert("schemas".to_string(), Value::Object(schemas));
        }
    }

    // top-level parameters -> components.parameters (excluding body/formData which are inlined as requestBody)
    if let Some(params) = root.get("parameters").and_then(Value::as_object) {
        let mut comp_params = Map::new();
        for (name, param) in params {
            let loc = param.get("in").and_then(Value::as_str).unwrap_or("");
            if loc != "body" && loc != "formData" {
                comp_params.insert(name.clone(), upgrade_non_body_param(param, 0));
            }
        }
        if !comp_params.is_empty() {
            components.insert("parameters".to_string(), Value::Object(comp_params));
        }
    }

    // top-level responses -> components.responses
    if let Some(resps) = root.get("responses").and_then(Value::as_object) {
        let mut comp_resps = Map::new();
        for (name, resp) in resps {
            comp_resps.insert(name.clone(), upgrade_response(resp, &root_produces, 0));
        }
        if !comp_resps.is_empty() {
            components.insert("responses".to_string(), Value::Object(comp_resps));
        }
    }

    // securityDefinitions -> components.securitySchemes
    if let Some(sec_defs) = root.get("securityDefinitions").and_then(Value::as_object) {
        let mut schemes = Map::new();
        for (name, def) in sec_defs {
            schemes.insert(name.clone(), upgrade_security_scheme(def));
        }
        if !schemes.is_empty() {
            components.insert("securitySchemes".to_string(), Value::Object(schemes));
        }
    }

    if !components.is_empty() {
        out.insert("components".to_string(), Value::Object(components));
    }

    // paths
    if let Some(paths) = root.get("paths").and_then(Value::as_object) {
        let mut new_paths = Map::new();
        for (path_key, item) in paths {
            new_paths.insert(
                path_key.clone(),
                upgrade_path_item(doc, item, &root_consumes, &root_produces),
            );
        }
        out.insert("paths".to_string(), Value::Object(new_paths));
    }

    Ok(Value::Object(out))
}

fn string_array(val: Option<&Value>) -> Vec<String> {
    val.and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn build_servers(root: &Map<String, Value>) -> Vec<Value> {
    let host = root
        .get("host")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let raw_bp = root
        .get("basePath")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    let norm_bp = if raw_bp.is_empty() || raw_bp == "/" {
        String::new()
    } else if raw_bp.starts_with('/') {
        raw_bp.trim_end_matches('/').to_string()
    } else {
        format!("/{}", raw_bp.trim_end_matches('/'))
    };
    let schemes = string_array(root.get("schemes"));

    let mut servers = Vec::new();
    if let Some(h) = host {
        let clean_host = h.trim_end_matches('/');
        if schemes.is_empty() {
            let default_scheme =
                if clean_host.starts_with("localhost") || clean_host.starts_with("127.0.0.1") {
                    "http"
                } else {
                    "https"
                };
            let mut s = Map::new();
            s.insert(
                "url".to_string(),
                Value::String(format!("{default_scheme}://{clean_host}{norm_bp}")),
            );
            servers.push(Value::Object(s));
        } else {
            for scheme in schemes {
                let mut s = Map::new();
                s.insert(
                    "url".to_string(),
                    Value::String(format!("{scheme}://{clean_host}{norm_bp}")),
                );
                servers.push(Value::Object(s));
            }
        }
    } else if !norm_bp.is_empty() {
        let mut s = Map::new();
        s.insert("url".to_string(), Value::String(norm_bp));
        servers.push(Value::Object(s));
    }
    servers
}

/// Rewrite Swagger 2.0 same-document `$ref` pointers to OpenAPI 3.0 component locations.
pub fn rewrite_swagger2_ref(raw: &str) -> String {
    if let Some(rest) = raw.strip_prefix("#/definitions/") {
        format!("#/components/schemas/{rest}")
    } else if let Some(rest) = raw.strip_prefix("#/parameters/") {
        format!("#/components/parameters/{rest}")
    } else if let Some(rest) = raw.strip_prefix("#/responses/") {
        format!("#/components/responses/{rest}")
    } else if let Some((file_part, frag)) = raw.split_once('#') {
        let rewritten = rewrite_swagger2_ref(&format!("#{frag}"));
        format!("{file_part}{rewritten}")
    } else {
        raw.to_string()
    }
}

fn upgrade_schema(val: &Value, depth: usize) -> Value {
    if depth > MAX_DEPTH {
        return val.clone();
    }
    match val {
        Value::Array(arr) => Value::Array(
            arr.iter()
                .map(|item| upgrade_schema(item, depth + 1))
                .collect(),
        ),
        Value::Object(map) => {
            let mut out = Map::with_capacity(map.len());
            let mut is_file_type = false;
            let mut has_x_nullable_true = false;

            for (k, v) in map {
                match k.as_str() {
                    "$ref" => {
                        if let Some(r) = v.as_str() {
                            out.insert(k.clone(), Value::String(rewrite_swagger2_ref(r)));
                        } else {
                            out.insert(k.clone(), v.clone());
                        }
                    }
                    "x-nullable" => {
                        if v.as_bool() == Some(true) {
                            has_x_nullable_true = true;
                        }
                    }
                    "type" if v.as_str() == Some("file") => {
                        is_file_type = true;
                        out.insert("type".to_string(), Value::String("string".to_string()));
                        out.insert("format".to_string(), Value::String("binary".to_string()));
                    }
                    "discriminator" => {
                        if let Some(prop_name) = v.as_str() {
                            let mut disc = Map::new();
                            disc.insert(
                                "propertyName".to_string(),
                                Value::String(prop_name.to_string()),
                            );
                            out.insert("discriminator".to_string(), Value::Object(disc));
                        } else if let Some(disc_obj) = v.as_object() {
                            let mut new_disc = Map::new();
                            for (dk, dv) in disc_obj {
                                if dk == "mapping" {
                                    if let Some(m) = dv.as_object() {
                                        let mut new_m = Map::new();
                                        for (mk, mv) in m {
                                            if let Some(s) = mv.as_str() {
                                                new_m.insert(
                                                    mk.clone(),
                                                    Value::String(rewrite_swagger2_ref(s)),
                                                );
                                            } else {
                                                new_m.insert(mk.clone(), mv.clone());
                                            }
                                        }
                                        new_disc.insert(dk.clone(), Value::Object(new_m));
                                    } else {
                                        new_disc.insert(dk.clone(), dv.clone());
                                    }
                                } else {
                                    new_disc.insert(dk.clone(), dv.clone());
                                }
                            }
                            out.insert("discriminator".to_string(), Value::Object(new_disc));
                        }
                    }
                    "properties" => {
                        if let Some(props) = v.as_object() {
                            let mut new_props = Map::with_capacity(props.len());
                            for (pk, pv) in props {
                                new_props.insert(pk.clone(), upgrade_schema(pv, depth + 1));
                            }
                            out.insert(k.clone(), Value::Object(new_props));
                        } else {
                            out.insert(k.clone(), v.clone());
                        }
                    }
                    "items" | "not" => {
                        out.insert(k.clone(), upgrade_schema(v, depth + 1));
                    }
                    "additionalProperties" => {
                        if v.is_object() {
                            out.insert(k.clone(), upgrade_schema(v, depth + 1));
                        } else {
                            out.insert(k.clone(), v.clone());
                        }
                    }
                    "allOf" | "oneOf" | "anyOf" => {
                        out.insert(k.clone(), upgrade_schema(v, depth + 1));
                    }
                    "format" if is_file_type => {
                        // Already set format: binary for type: file
                    }
                    _ => {
                        out.insert(k.clone(), v.clone());
                    }
                }
            }

            if has_x_nullable_true && !out.contains_key("nullable") {
                out.insert("nullable".to_string(), Value::Bool(true));
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

fn upgrade_security_scheme(def: &Value) -> Value {
    let Some(obj) = def.as_object() else {
        return def.clone();
    };
    let kind = obj.get("type").and_then(Value::as_str).unwrap_or("");
    let mut out = Map::new();
    if let Some(desc) = obj.get("description") {
        out.insert("description".to_string(), desc.clone());
    }
    match kind {
        "basic" => {
            out.insert("type".to_string(), Value::String("http".to_string()));
            out.insert("scheme".to_string(), Value::String("basic".to_string()));
        }
        "apiKey" => {
            out.insert("type".to_string(), Value::String("apiKey".to_string()));
            if let Some(name) = obj.get("name") {
                out.insert("name".to_string(), name.clone());
            }
            if let Some(loc) = obj.get("in") {
                out.insert("in".to_string(), loc.clone());
            }
        }
        "oauth2" => {
            out.insert("type".to_string(), Value::String("oauth2".to_string()));
            let flow_name = match obj
                .get("flow")
                .and_then(Value::as_str)
                .unwrap_or("implicit")
            {
                "implicit" => "implicit",
                "password" => "password",
                "application" => "clientCredentials",
                "accessCode" => "authorizationCode",
                other => other,
            };
            let mut flow_obj = Map::new();
            if let Some(auth_url) = obj.get("authorizationUrl") {
                flow_obj.insert("authorizationUrl".to_string(), auth_url.clone());
            }
            if let Some(token_url) = obj.get("tokenUrl") {
                flow_obj.insert("tokenUrl".to_string(), token_url.clone());
            }
            let scopes = obj
                .get("scopes")
                .cloned()
                .unwrap_or_else(|| Value::Object(Map::new()));
            flow_obj.insert("scopes".to_string(), scopes);

            let mut flows = Map::new();
            flows.insert(flow_name.to_string(), Value::Object(flow_obj));
            out.insert("flows".to_string(), Value::Object(flows));
        }
        _ => {
            return def.clone();
        }
    }
    for (k, v) in obj {
        if k.starts_with("x-") {
            out.insert(k.clone(), v.clone());
        }
    }
    Value::Object(out)
}

fn upgrade_non_body_param(param: &Value, depth: usize) -> Value {
    let Some(obj) = param.as_object() else {
        return param.clone();
    };
    if let Some(r) = obj.get("$ref").and_then(Value::as_str) {
        let mut out = Map::new();
        out.insert("$ref".to_string(), Value::String(rewrite_swagger2_ref(r)));
        return Value::Object(out);
    }

    let mut out = Map::new();
    let mut schema = Map::new();
    let loc = obj.get("in").and_then(Value::as_str).unwrap_or("");

    for (k, v) in obj {
        if SCHEMA_PARAM_KEYS.contains(&k.as_str()) {
            schema.insert(k.clone(), v.clone());
        } else if k == "collectionFormat" {
            if let Some(cf) = v.as_str() {
                apply_collection_format(&mut out, loc, cf);
            }
        } else if k == "schema" {
            out.insert("schema".to_string(), upgrade_schema(v, depth + 1));
        } else if k != "allowEmptyValue" || loc == "query" {
            out.insert(k.clone(), v.clone());
        }
    }

    if !schema.is_empty() && !out.contains_key("schema") {
        let upgraded = upgrade_schema(&Value::Object(schema), depth + 1);
        out.insert("schema".to_string(), upgraded);
    }
    Value::Object(out)
}

fn apply_collection_format(param_out: &mut Map<String, Value>, loc: &str, cf: &str) {
    let (style, explode) = match cf {
        "csv" => (
            if loc == "query" || loc == "cookie" {
                Some("form")
            } else {
                Some("simple")
            },
            false,
        ),
        "ssv" => (Some("spaceDelimited"), false),
        "pipes" => (Some("pipeDelimited"), false),
        "multi" => (Some("form"), true),
        "tsv" => (Some("tabDelimited"), false),
        _ => (None, false),
    };
    if let Some(s) = style {
        param_out.insert("style".to_string(), Value::String(s.to_string()));
    }
    param_out.insert("explode".to_string(), Value::Bool(explode));
}

fn resolve_param_for_inspection<'a>(root: &'a Value, param: &'a Value) -> &'a Value {
    if let Some(r) = param.get("$ref").and_then(Value::as_str) {
        if let Ok(resolved) = resolve_pointer(root, r) {
            return resolved;
        }
    }
    param
}

fn upgrade_path_item(
    root: &Value,
    item: &Value,
    root_consumes: &[String],
    root_produces: &[String],
) -> Value {
    let Some(obj) = item.as_object() else {
        return item.clone();
    };
    let mut out = Map::new();

    // Separate path-level non-body parameters from any path-level body/formData parameters.
    let mut path_level_non_body = Vec::new();
    let mut path_level_body_or_form = Vec::new();
    if let Some(params) = obj.get("parameters").and_then(Value::as_array) {
        for p in params {
            let resolved = resolve_param_for_inspection(root, p);
            let loc = resolved.get("in").and_then(Value::as_str).unwrap_or("");
            if loc == "body" || loc == "formData" {
                path_level_body_or_form.push(resolved);
            } else {
                path_level_non_body.push(upgrade_non_body_param(p, 0));
            }
        }
    }
    if !path_level_non_body.is_empty() {
        out.insert("parameters".to_string(), Value::Array(path_level_non_body));
    }

    for (k, v) in obj {
        if k == "parameters" {
            continue;
        }
        if HTTP_METHODS.contains(&k.as_str()) {
            out.insert(
                k.clone(),
                upgrade_operation(
                    root,
                    v,
                    &path_level_body_or_form,
                    root_consumes,
                    root_produces,
                ),
            );
        } else if k == "$ref" {
            if let Some(r) = v.as_str() {
                out.insert(k.clone(), Value::String(rewrite_swagger2_ref(r)));
            } else {
                out.insert(k.clone(), v.clone());
            }
        } else {
            out.insert(k.clone(), v.clone());
        }
    }

    Value::Object(out)
}

fn upgrade_operation(
    root: &Value,
    op: &Value,
    inherited_body_or_form: &[&Value],
    root_consumes: &[String],
    root_produces: &[String],
) -> Value {
    let Some(obj) = op.as_object() else {
        return op.clone();
    };

    let op_consumes = string_array(obj.get("consumes"));
    let consumes: Vec<String> = if !op_consumes.is_empty() {
        op_consumes
    } else if !root_consumes.is_empty() {
        root_consumes.to_vec()
    } else {
        vec!["application/json".to_string()]
    };

    let op_produces = string_array(obj.get("produces"));
    let produces: Vec<String> = if !op_produces.is_empty() {
        op_produces
    } else if !root_produces.is_empty() {
        root_produces.to_vec()
    } else {
        vec!["application/json".to_string()]
    };

    let mut out = Map::new();
    for (k, v) in obj {
        match k.as_str() {
            "consumes" | "produces" | "schemes" | "parameters" | "responses" => {}
            _ => {
                out.insert(k.clone(), v.clone());
            }
        }
    }

    // Partition operation parameters into non-body params, body param, and formData params.
    let mut non_body_params = Vec::new();
    let mut body_param: Option<&Value> = None;
    let mut form_params: Vec<&Value> = Vec::new();

    for inherited in inherited_body_or_form {
        match inherited.get("in").and_then(Value::as_str) {
            Some("body") => body_param = Some(*inherited),
            Some("formData") => form_params.push(*inherited),
            _ => {}
        }
    }

    if let Some(params) = obj.get("parameters").and_then(Value::as_array) {
        for p in params {
            let resolved = resolve_param_for_inspection(root, p);
            match resolved.get("in").and_then(Value::as_str) {
                Some("body") => {
                    body_param = Some(resolved);
                }
                Some("formData") => {
                    form_params.push(resolved);
                }
                _ => {
                    non_body_params.push(upgrade_non_body_param(p, 0));
                }
            }
        }
    }

    if !non_body_params.is_empty() {
        out.insert("parameters".to_string(), Value::Array(non_body_params));
    }

    if let Some(bp) = body_param {
        if let Some(rb) = build_body_request_body(bp, &consumes) {
            out.insert("requestBody".to_string(), rb);
        }
    } else if !form_params.is_empty() {
        if let Some(rb) = build_form_request_body(&form_params, &consumes) {
            out.insert("requestBody".to_string(), rb);
        }
    }

    if let Some(resps) = obj.get("responses").and_then(Value::as_object) {
        let mut new_resps = Map::new();
        for (code, resp) in resps {
            if code.starts_with("x-") {
                new_resps.insert(code.clone(), resp.clone());
            } else {
                new_resps.insert(code.clone(), upgrade_response(resp, &produces, 0));
            }
        }
        out.insert("responses".to_string(), Value::Object(new_resps));
    }

    Value::Object(out)
}

fn build_body_request_body(bp: &Value, consumes: &[String]) -> Option<Value> {
    let obj = bp.as_object()?;
    let schema = obj
        .get("schema")
        .map(|s| upgrade_schema(s, 0))
        .unwrap_or_else(|| Value::Object(Map::new()));

    let mut content = Map::new();
    for ct in consumes {
        let mut media = Map::new();
        media.insert("schema".to_string(), schema.clone());
        content.insert(ct.clone(), Value::Object(media));
    }

    let mut rb = Map::new();
    if let Some(desc) = obj.get("description") {
        rb.insert("description".to_string(), desc.clone());
    }
    if obj.get("required").and_then(Value::as_bool) == Some(true) {
        rb.insert("required".to_string(), Value::Bool(true));
    }
    rb.insert("content".to_string(), Value::Object(content));
    Some(Value::Object(rb))
}

fn build_form_request_body(form_params: &[&Value], consumes: &[String]) -> Option<Value> {
    if form_params.is_empty() {
        return None;
    }
    let mut properties = Map::new();
    let mut required_names = Vec::new();
    let mut has_file = false;

    for fp in form_params {
        let Some(obj) = fp.as_object() else {
            continue;
        };
        let Some(name) = obj.get("name").and_then(Value::as_str) else {
            continue;
        };
        if obj.get("type").and_then(Value::as_str) == Some("file")
            || obj
                .get("items")
                .and_then(|i| i.get("type"))
                .and_then(Value::as_str)
                == Some("file")
        {
            has_file = true;
        }
        let mut prop_schema = Map::new();
        for (k, v) in obj {
            if SCHEMA_PARAM_KEYS.contains(&k.as_str()) || k == "description" {
                prop_schema.insert(k.clone(), v.clone());
            }
        }
        let upgraded_prop = upgrade_schema(&Value::Object(prop_schema), 0);
        properties.insert(name.to_string(), upgraded_prop);
        if obj.get("required").and_then(Value::as_bool) == Some(true) {
            required_names.push(Value::String(name.to_string()));
        }
    }

    let mut schema = Map::new();
    schema.insert("type".to_string(), Value::String("object".to_string()));
    schema.insert("properties".to_string(), Value::Object(properties));
    if !required_names.is_empty() {
        schema.insert("required".to_string(), Value::Array(required_names.clone()));
    }

    let media_types: Vec<String> = if has_file {
        vec!["multipart/form-data".to_string()]
    } else {
        let form_cts: Vec<String> = consumes
            .iter()
            .filter(|ct| {
                let lc = ct.to_ascii_lowercase();
                lc.starts_with("multipart/form-data")
                    || lc.starts_with("application/x-www-form-urlencoded")
            })
            .cloned()
            .collect();
        if form_cts.is_empty() {
            vec!["application/x-www-form-urlencoded".to_string()]
        } else {
            form_cts
        }
    };

    let mut content = Map::new();
    for ct in media_types {
        let mut media = Map::new();
        media.insert("schema".to_string(), Value::Object(schema.clone()));
        content.insert(ct, Value::Object(media));
    }

    let mut rb = Map::new();
    if !required_names.is_empty() {
        rb.insert("required".to_string(), Value::Bool(true));
    }
    rb.insert("content".to_string(), Value::Object(content));
    Some(Value::Object(rb))
}

fn upgrade_response(resp: &Value, produces: &[String], depth: usize) -> Value {
    let Some(obj) = resp.as_object() else {
        return resp.clone();
    };
    if let Some(r) = obj.get("$ref").and_then(Value::as_str) {
        let mut out = Map::new();
        out.insert("$ref".to_string(), Value::String(rewrite_swagger2_ref(r)));
        return Value::Object(out);
    }

    let mut out = Map::new();
    let description = obj
        .get("description")
        .cloned()
        .unwrap_or_else(|| Value::String(String::new()));
    out.insert("description".to_string(), description);

    if let Some(headers) = obj.get("headers").and_then(Value::as_object) {
        let mut new_headers = Map::new();
        for (hk, hv) in headers {
            new_headers.insert(hk.clone(), upgrade_response_header(hv, depth + 1));
        }
        out.insert("headers".to_string(), Value::Object(new_headers));
    }

    if let Some(raw_schema) = obj.get("schema") {
        let raw_is_file = raw_schema.get("type").and_then(Value::as_str) == Some("file");
        let upgraded = upgrade_schema(raw_schema, depth + 1);
        let media_types: Vec<String> = if raw_is_file
            && produces.len() == 1
            && produces.first().is_some_and(|ct| ct == "application/json")
        {
            vec!["application/octet-stream".to_string()]
        } else if produces.is_empty() {
            vec!["application/json".to_string()]
        } else {
            produces.to_vec()
        };
        let mut content = Map::new();
        for ct in media_types {
            let mut media = Map::new();
            media.insert("schema".to_string(), upgraded.clone());
            content.insert(ct, Value::Object(media));
        }
        out.insert("content".to_string(), Value::Object(content));
    }

    for (k, v) in obj {
        if k.starts_with("x-") {
            out.insert(k.clone(), v.clone());
        }
    }

    Value::Object(out)
}

fn upgrade_response_header(hdr: &Value, depth: usize) -> Value {
    let Some(obj) = hdr.as_object() else {
        return hdr.clone();
    };
    let mut out = Map::new();
    let mut schema = Map::new();
    for (k, v) in obj {
        if SCHEMA_PARAM_KEYS.contains(&k.as_str()) {
            schema.insert(k.clone(), v.clone());
        } else if k == "collectionFormat" {
            if let Some(cf) = v.as_str() {
                apply_collection_format(&mut out, "header", cf);
            }
        } else {
            out.insert(k.clone(), v.clone());
        }
    }
    if !schema.is_empty() {
        out.insert(
            "schema".to_string(),
            upgrade_schema(&Value::Object(schema), depth + 1),
        );
    }
    Value::Object(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{build_ir, generate, validate, GeneratorOptions, Target};
    use serde_json::json;

    #[test]
    fn upgrades_servers_definitions_body_query_nullable_and_security() {
        let sw2 = json!({
            "swagger": "2.0",
            "info": { "title": "Legacy Petstore", "version": "1.0.0" },
            "host": "api.petstore.io",
            "basePath": "/v2",
            "schemes": ["https", "http"],
            "consumes": ["application/json"],
            "produces": ["application/json"],
            "securityDefinitions": {
                "api_key": { "type": "apiKey", "name": "X-API-Key", "in": "header" },
                "basic_auth": { "type": "basic" },
                "petstore_oauth": {
                    "type": "oauth2",
                    "flow": "accessCode",
                    "authorizationUrl": "https://auth.petstore.io/authorize",
                    "tokenUrl": "https://auth.petstore.io/token",
                    "scopes": { "write:pets": "modify pets", "read:pets": "read pets" }
                }
            },
            "definitions": {
                "Pet": {
                    "type": "object",
                    "required": ["id", "name"],
                    "properties": {
                        "id": { "type": "integer", "format": "int64" },
                        "name": { "type": "string" },
                        "nickname": { "type": "string", "x-nullable": true },
                        "owner": { "$ref": "#/definitions/Owner" }
                    }
                },
                "Owner": {
                    "type": "object",
                    "properties": { "email": { "type": "string" } }
                }
            },
            "paths": {
                "/pets": {
                    "get": {
                        "operationId": "listPets",
                        "tags": ["pets"],
                        "parameters": [
                            {
                                "name": "tags",
                                "in": "query",
                                "type": "array",
                                "items": { "type": "string" },
                                "collectionFormat": "csv"
                            },
                            {
                                "name": "status",
                                "in": "query",
                                "type": "array",
                                "items": { "type": "string" },
                                "collectionFormat": "multi"
                            }
                        ],
                        "responses": {
                            "200": {
                                "description": "ok",
                                "schema": {
                                    "type": "array",
                                    "items": { "$ref": "#/definitions/Pet" }
                                }
                            }
                        }
                    },
                    "post": {
                        "operationId": "createPet",
                        "tags": ["pets"],
                        "security": [{ "api_key": [] }],
                        "parameters": [
                            {
                                "name": "body",
                                "in": "body",
                                "required": true,
                                "schema": { "$ref": "#/definitions/Pet" }
                            }
                        ],
                        "responses": {
                            "201": {
                                "description": "created",
                                "schema": { "$ref": "#/definitions/Pet" }
                            }
                        }
                    }
                }
            }
        });

        assert!(is_swagger2(&sw2));
        let oas3 = upgrade_swagger2(&sw2).unwrap();
        assert_eq!(oas3["openapi"], "3.0.3");
        assert_eq!(oas3["servers"][0]["url"], "https://api.petstore.io/v2");
        assert_eq!(oas3["servers"][1]["url"], "http://api.petstore.io/v2");
        assert_eq!(
            oas3["components"]["schemas"]["Pet"]["properties"]["nickname"]["nullable"],
            true
        );
        assert_eq!(
            oas3["components"]["schemas"]["Pet"]["properties"]["owner"]["$ref"],
            "#/components/schemas/Owner"
        );
        assert_eq!(
            oas3["components"]["securitySchemes"]["basic_auth"]["type"],
            "http"
        );
        assert_eq!(
            oas3["components"]["securitySchemes"]["basic_auth"]["scheme"],
            "basic"
        );
        assert!(
            oas3["components"]["securitySchemes"]["petstore_oauth"]["flows"]["authorizationCode"]
                .is_object()
        );

        let report = validate(&sw2);
        assert!(report.is_valid(), "errors: {:?}", report.errors);

        let ir = build_ir(&sw2).unwrap();
        assert_eq!(ir.base_path, "https://api.petstore.io/v2");
        assert!(ir.models.contains_key("Pet"));
        assert!(ir.models.contains_key("Owner"));
        let list_op = ir
            .operations
            .iter()
            .find(|o| o.operation_id == "listPets")
            .unwrap();
        let tags_p = list_op.params.iter().find(|p| p.name == "tags").unwrap();
        assert!(
            !tags_p.explode,
            "collectionFormat: csv must set explode=false"
        );
        let status_p = list_op.params.iter().find(|p| p.name == "status").unwrap();
        assert!(
            status_p.explode,
            "collectionFormat: multi must set explode=true"
        );

        let sdk = generate(&sw2, Target::TypescriptFetch, &GeneratorOptions::default()).unwrap();
        assert!(!sdk.files.is_empty());
    }

    #[test]
    fn upgrades_form_data_multipart_and_urlencoded() {
        let sw2 = json!({
            "swagger": "2.0",
            "info": { "title": "Upload API", "version": "1.0.0" },
            "paths": {
                "/upload": {
                    "post": {
                        "operationId": "uploadFile",
                        "consumes": ["multipart/form-data"],
                        "parameters": [
                            { "name": "file", "in": "formData", "type": "file", "required": true },
                            { "name": "caption", "in": "formData", "type": "string" }
                        ],
                        "responses": { "204": { "description": "ok" } }
                    }
                },
                "/token": {
                    "post": {
                        "operationId": "issueToken",
                        "consumes": ["application/x-www-form-urlencoded"],
                        "parameters": [
                            { "name": "grant_type", "in": "formData", "type": "string", "required": true }
                        ],
                        "responses": { "200": { "description": "ok", "schema": { "type": "string" } } }
                    }
                }
            }
        });
        let ir = build_ir(&sw2).unwrap();
        let up = ir
            .operations
            .iter()
            .find(|o| o.operation_id == "uploadFile")
            .unwrap();
        let rb = up.body.as_ref().unwrap();
        assert_eq!(rb.kind, crate::ir::BodyKind::Multipart);
        assert_eq!(rb.form_fields.len(), 2);
        assert!(rb.form_fields.iter().any(|f| f.name == "file" && f.is_file));

        let tok = ir
            .operations
            .iter()
            .find(|o| o.operation_id == "issueToken")
            .unwrap();
        let tok_rb = tok.body.as_ref().unwrap();
        assert_eq!(tok_rb.kind, crate::ir::BodyKind::FormUrlEncoded);
    }

    #[test]
    fn upgrades_string_discriminator_and_top_level_param_refs() {
        let sw2 = json!({
            "swagger": "2.0",
            "info": { "title": "Poly", "version": "1.0.0" },
            "parameters": {
                "LimitParam": {
                    "name": "limit",
                    "in": "query",
                    "type": "integer",
                    "format": "int32"
                },
                "BodyPayload": {
                    "name": "payload",
                    "in": "body",
                    "required": true,
                    "schema": { "$ref": "#/definitions/Shape" }
                }
            },
            "definitions": {
                "Shape": {
                    "type": "object",
                    "discriminator": "kind",
                    "required": ["kind"],
                    "properties": { "kind": { "type": "string" } }
                }
            },
            "paths": {
                "/shapes": {
                    "post": {
                        "operationId": "createShape",
                        "parameters": [
                            { "$ref": "#/parameters/LimitParam" },
                            { "$ref": "#/parameters/BodyPayload" }
                        ],
                        "responses": {
                            "200": { "description": "ok", "schema": { "$ref": "#/definitions/Shape" } }
                        }
                    }
                }
            }
        });
        let report = validate(&sw2);
        assert!(report.is_valid(), "errors: {:?}", report.errors);
        let ir = build_ir(&sw2).unwrap();
        let op = &ir.operations[0];
        assert_eq!(op.params.len(), 1);
        assert_eq!(op.params[0].name, "limit");
        assert!(op.body.is_some());
    }
}

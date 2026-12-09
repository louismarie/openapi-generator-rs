//! `validate` subcommand: structural OpenAPI 3.0/3.1 checks plus full `$ref` resolution.

use crate::lower::build_ir;
use crate::pointer::{collect_refs_with_paths, resolve_pointer};
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

const VALID_JSON_SCHEMA_TYPES: &[&str] = &[
    "string", "number", "integer", "boolean", "array", "object", "null",
];

fn normalize_route_template(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    let mut in_brace = false;
    for ch in path.chars() {
        if ch == '{' {
            in_brace = true;
            out.push_str("{}");
        } else if ch == '}' {
            in_brace = false;
        } else if !in_brace {
            out.push(ch);
        }
    }
    out
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ValidationReport {
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

impl ValidationReport {
    pub fn is_valid(&self) -> bool {
        self.errors.is_empty()
    }
}

const METHODS: &[&str] = &[
    "get", "put", "post", "delete", "options", "head", "patch", "trace",
];

fn path_template_params(path: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut rest = path;
    while let Some(start) = rest.find('{') {
        let Some(after) = rest.get(start + 1..) else {
            break;
        };
        match after.find('}') {
            Some(end) => {
                if let Some(name) = after.get(..end) {
                    out.insert(name.to_string());
                }
                rest = after.get(end + 1..).unwrap_or("");
            }
            None => break,
        }
    }
    out
}

/// Validate a parsed document (Swagger 2.0 or OpenAPI 3.0/3.1). Never panics; every problem becomes an error or warning line.
pub fn validate(doc: &Value) -> ValidationReport {
    let mut r = ValidationReport::default();
    let doc_cow = match crate::swagger2::maybe_upgrade_swagger2(doc) {
        Ok(c) => c,
        Err(e) => {
            r.errors.push(e.to_string());
            return r;
        }
    };
    let doc = doc_cow.as_ref();
    let Some(root) = doc.as_object() else {
        r.errors
            .push("document root must be a JSON/YAML object".into());
        return r;
    };
    match root.get("openapi").and_then(Value::as_str) {
        Some(v) if v.starts_with("3.0.") || v.starts_with("3.1.") || v == "3.0" || v == "3.1" => {}
        Some(v) => r.errors.push(format!(
            "attribute openapi `{v}` is not a supported 3.0.x / 3.1.x version"
        )),
        None => {
            if let Some(sw) = root.get("swagger") {
                r.errors.push(format!(
                    "unsupported Swagger version `{}` (only Swagger 2.0 and OpenAPI 3.0/3.1 are supported)",
                    sw.as_str().unwrap_or("unknown")
                ));
            } else {
                r.errors.push("attribute openapi is missing".into());
            }
        }
    }
    let is_31 = root
        .get("openapi")
        .and_then(Value::as_str)
        .is_some_and(|v| v.starts_with("3.1"));
    match root.get("info").and_then(Value::as_object) {
        Some(info) => {
            if !info.get("title").is_some_and(Value::is_string) {
                r.errors.push("attribute info.title is missing".into());
            }
            if !info.get("version").is_some_and(Value::is_string) {
                r.errors
                    .push("attribute info.version is missing or not a string".into());
            }
        }
        None => r.errors.push("attribute info is missing".into()),
    }
    let has_paths = root.get("paths").is_some_and(Value::is_object);
    if !has_paths {
        if !is_31 {
            r.errors.push("attribute paths is missing".into());
        } else if !root.contains_key("webhooks") && !root.contains_key("components") {
            r.errors
                .push("an OpenAPI 3.1 document needs paths, webhooks or components".into());
        }
    }

    if let Some(dialect) = root.get("jsonSchemaDialect") {
        match dialect.as_str() {
            Some(s) if !s.trim().is_empty() => {
                if !is_31 {
                    r.warnings.push(
                        "at #/jsonSchemaDialect: `jsonSchemaDialect` is an OpenAPI 3.1 keyword"
                            .into(),
                    );
                }
            }
            _ => r.errors.push(
                "at #/jsonSchemaDialect: `jsonSchemaDialect` must be a non-empty URI string".into(),
            ),
        }
    }

    // $ref resolution with exact locations
    let mut seen_refs = BTreeSet::new();
    for (loc, reference) in collect_refs_with_paths(doc) {
        if !seen_refs.insert((loc.clone(), reference.clone())) {
            continue;
        }
        if !reference.starts_with('#') {
            r.errors.push(format!(
                "at {loc}: external $ref `{reference}` is not supported (bundle first or use same-document refs)"
            ));
            continue;
        }
        if resolve_pointer(doc, &reference).is_err() {
            r.errors
                .push(format!("at {loc}: $ref `{reference}` cannot be resolved"));
        }
    }

    // Declared security schemes (for checking unknown scheme references)
    let declared_schemes: BTreeSet<String> = root
        .get("components")
        .and_then(|c| c.get("securitySchemes"))
        .and_then(Value::as_object)
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default();
    if let Some(root_sec) = root.get("security") {
        check_security_reqs(root_sec, &declared_schemes, "#/security", &mut r);
    }

    // Strict schema linting on components.schemas and root $defs
    if let Some(schemas) = root
        .get("components")
        .and_then(|c| c.get("schemas"))
        .and_then(Value::as_object)
    {
        for (name, schema) in schemas {
            lint_schema(
                schema,
                &format!("#/components/schemas/{name}"),
                is_31,
                0,
                &mut r,
            );
        }
    }
    if let Some(defs) = root.get("$defs").and_then(Value::as_object) {
        for (name, schema) in defs {
            lint_schema(schema, &format!("#/$defs/{name}"), is_31, 0, &mut r);
        }
    }

    // paths & operations (with duplicate route + duplicate operationId detection)
    let mut op_ids: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut routes: BTreeMap<(String, String), String> = BTreeMap::new();
    if let Some(paths) = root.get("paths").and_then(Value::as_object) {
        for (path, item) in paths {
            if !path.starts_with('/') {
                r.errors.push(format!(
                    "at #/paths/{path}: path `{path}` must start with `/`"
                ));
            }
            let item = match item.get("$ref").and_then(Value::as_str) {
                Some(rf) => match resolve_pointer(doc, rf) {
                    Ok(v) => v,
                    Err(_) => continue,
                },
                None => item,
            };
            let template = path_template_params(path);
            let level_params = declared_path_params(doc, item.get("parameters"));
            let norm_path = normalize_route_template(path);
            for method in METHODS {
                let Some(op) = item.get(*method) else {
                    continue;
                };
                let upper = method.to_ascii_uppercase();
                let label = format!("{upper} {path}");
                let loc = format!("#/paths/{path}/{method}");
                if let Some(prev_path) = routes.get(&(upper.clone(), norm_path.clone())) {
                    if prev_path != path {
                        r.errors.push(format!(
                            "at {loc}: duplicate route `{upper} {path}` conflicts with `{upper} {prev_path}`"
                        ));
                    }
                } else {
                    routes.insert((upper.clone(), norm_path.clone()), path.clone());
                }
                if let Some(id_val) = op.get("operationId") {
                    match id_val.as_str() {
                        Some(id) if !id.trim().is_empty() => {
                            op_ids.entry(id.to_string()).or_default().push(loc.clone());
                        }
                        _ => r.errors.push(format!(
                            "at {loc}/operationId: operationId must be a non-empty string"
                        )),
                    }
                }
                if !op.get("responses").is_some_and(Value::is_object) && !is_31 {
                    r.errors
                        .push(format!("at {loc}: {label}: attribute responses is missing"));
                }
                if let Some(sec) = op.get("security") {
                    check_security_reqs(sec, &declared_schemes, &format!("{loc}/security"), &mut r);
                }
                let mut declared = level_params.clone();
                declared.extend(declared_path_params(doc, op.get("parameters")));
                for t in &template {
                    if !declared.contains(t) {
                        r.errors.push(format!(
                            "at {loc}: {label}: path parameter `{t}` is used in the template but not declared"
                        ));
                    }
                }
                for d in &declared {
                    if !template.contains(d) {
                        r.warnings.push(format!(
                            "at {loc}: {label}: path parameter `{d}` is declared but not in the template"
                        ));
                    }
                }
                check_params(doc, op.get("parameters"), &label, is_31, &mut r);
                lint_op_schemas(doc, op, &loc, is_31, &mut r);
            }
            check_params(doc, item.get("parameters"), path, is_31, &mut r);
        }
    }
    if let Some(webhooks) = root.get("webhooks").and_then(Value::as_object) {
        for (name, item) in webhooks {
            let item = match item.get("$ref").and_then(Value::as_str) {
                Some(rf) => match resolve_pointer(doc, rf) {
                    Ok(v) => v,
                    Err(_) => continue,
                },
                None => item,
            };
            for method in METHODS {
                let Some(op) = item.get(*method) else {
                    continue;
                };
                let label = format!("WEBHOOK {} {name}", method.to_ascii_uppercase());
                let loc = format!("#/webhooks/{name}/{method}");
                if let Some(id_val) = op.get("operationId") {
                    match id_val.as_str() {
                        Some(id) if !id.trim().is_empty() => {
                            op_ids.entry(id.to_string()).or_default().push(loc.clone());
                        }
                        _ => r.errors.push(format!(
                            "at {loc}/operationId: operationId must be a non-empty string"
                        )),
                    }
                }
                check_params(doc, op.get("parameters"), &label, is_31, &mut r);
                lint_op_schemas(doc, op, &loc, is_31, &mut r);
            }
            check_params(doc, item.get("parameters"), name, is_31, &mut r);
        }
    }
    for (id, locs) in op_ids {
        if locs.len() > 1 {
            r.errors.push(format!(
                "operationId `{id}` is not unique ({} occurrences at {})",
                locs.len(),
                locs.join(", ")
            ));
        }
    }

    // Finally, the full lowering must succeed (catches cycles / unsupported constructs).
    if r.errors.is_empty() {
        match build_ir(doc) {
            Ok(ir) => r.warnings.extend(ir.warnings),
            Err(e) => r.errors.push(e.to_string()),
        }
    }
    r
}

fn deref<'a>(doc: &'a Value, v: &'a Value) -> Option<&'a Value> {
    match v.get("$ref").and_then(Value::as_str) {
        Some(rf) => crate::pointer::deref_chain(doc, v)
            .ok()
            .or_else(|| resolve_pointer(doc, rf).ok()),
        None => Some(v),
    }
}

fn declared_path_params(doc: &Value, params: Option<&Value>) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    if let Some(list) = params.and_then(Value::as_array) {
        for p in list {
            if let Some(p) = deref(doc, p) {
                if p.get("in").and_then(Value::as_str) == Some("path") {
                    if let Some(n) = p.get("name").and_then(Value::as_str) {
                        out.insert(n.to_string());
                    }
                }
            }
        }
    }
    out
}

fn check_params(
    doc: &Value,
    params: Option<&Value>,
    label: &str,
    is_31: bool,
    r: &mut ValidationReport,
) {
    let Some(list) = params.and_then(Value::as_array) else {
        return;
    };
    for p in list {
        let Some(p) = deref(doc, p) else {
            continue;
        };
        let name = p.get("name").and_then(Value::as_str).unwrap_or("<unnamed>");
        match p.get("in").and_then(Value::as_str) {
            Some("path") => {
                if p.get("required").and_then(Value::as_bool) != Some(true) {
                    r.errors.push(format!(
                        "{label}: path parameter `{name}` must declare `required: true`"
                    ));
                }
            }
            Some("query") | Some("header") | Some("cookie") => {}
            other => r.errors.push(format!(
                "{label}: parameter `{name}` has invalid location {other:?}"
            )),
        }
        if let Some(schema) = p.get("schema") {
            lint_schema(
                schema,
                &format!("{label}/parameters/{name}/schema"),
                is_31,
                0,
                r,
            );
        } else if p.get("content").is_none() {
            r.warnings
                .push(format!("{label}: parameter `{name}` has no schema"));
        }
    }
}

fn check_security_reqs(
    sec: &Value,
    declared: &BTreeSet<String>,
    loc: &str,
    r: &mut ValidationReport,
) {
    let Some(list) = sec.as_array() else {
        r.errors
            .push(format!("at {loc}: `security` must be an array"));
        return;
    };
    for (idx, item) in list.iter().enumerate() {
        let Some(obj) = item.as_object() else {
            r.errors.push(format!(
                "at {loc}/{idx}: security requirement entry must be an object"
            ));
            continue;
        };
        for scheme in obj.keys() {
            if !declared.contains(scheme) {
                r.warnings.push(format!(
                    "at {loc}/{idx}: security scheme `{scheme}` is not declared in components.securitySchemes"
                ));
            }
        }
    }
}

fn lint_op_schemas(doc: &Value, op: &Value, loc: &str, is_31: bool, r: &mut ValidationReport) {
    if let Some(rb) = op.get("requestBody").and_then(|v| deref(doc, v)) {
        if let Some(content) = rb.get("content").and_then(Value::as_object) {
            for (ct, media) in content {
                if let Some(schema) = media.get("schema") {
                    lint_schema(
                        schema,
                        &format!("{loc}/requestBody/content/{ct}/schema"),
                        is_31,
                        0,
                        r,
                    );
                }
            }
        }
    }
    if let Some(resps) = op.get("responses").and_then(Value::as_object) {
        for (code, raw) in resps {
            if let Some(resp) = deref(doc, raw) {
                if let Some(content) = resp.get("content").and_then(Value::as_object) {
                    for (ct, media) in content {
                        if let Some(schema) = media.get("schema") {
                            lint_schema(
                                schema,
                                &format!("{loc}/responses/{code}/content/{ct}/schema"),
                                is_31,
                                0,
                                r,
                            );
                        }
                    }
                }
            }
        }
    }
}

fn lint_schema(schema: &Value, loc: &str, is_31: bool, depth: usize, r: &mut ValidationReport) {
    if depth > 48 {
        return;
    }
    let Some(obj) = schema.as_object() else {
        return;
    };
    if let Some(ty) = obj.get("type") {
        match ty {
            Value::String(s) => {
                if !VALID_JSON_SCHEMA_TYPES.contains(&s.as_str()) {
                    r.errors
                        .push(format!("at {loc}/type: invalid JSON Schema type `{s}`"));
                }
            }
            Value::Array(arr) => {
                if arr.is_empty() {
                    r.errors
                        .push(format!("at {loc}/type: type array must not be empty"));
                }
                for (i, item) in arr.iter().enumerate() {
                    match item.as_str() {
                        Some(s) if VALID_JSON_SCHEMA_TYPES.contains(&s) => {}
                        _ => r.errors.push(format!(
                            "at {loc}/type/{i}: invalid JSON Schema type entry {item}"
                        )),
                    }
                }
                if !is_31 {
                    r.warnings.push(format!(
                        "at {loc}/type: type arrays require OpenAPI 3.1 (use `nullable: true` in 3.0)"
                    ));
                }
            }
            _ => {
                r.errors.push(format!(
                    "at {loc}/type: `type` must be a string (or array of strings in OpenAPI 3.1)"
                ));
            }
        }
    }
    if let (Some(min_l), Some(max_l)) = (
        obj.get("minLength").and_then(Value::as_u64),
        obj.get("maxLength").and_then(Value::as_u64),
    ) {
        if min_l > max_l {
            r.errors.push(format!(
                "at {loc}: minLength ({min_l}) cannot exceed maxLength ({max_l})"
            ));
        }
    }
    if let (Some(min_i), Some(max_i)) = (
        obj.get("minItems").and_then(Value::as_u64),
        obj.get("maxItems").and_then(Value::as_u64),
    ) {
        if min_i > max_i {
            r.errors.push(format!(
                "at {loc}: minItems ({min_i}) cannot exceed maxItems ({max_i})"
            ));
        }
    }
    if let (Some(min_v), Some(max_v)) = (
        obj.get("minimum").and_then(Value::as_f64),
        obj.get("maximum").and_then(Value::as_f64),
    ) {
        if min_v > max_v {
            r.errors.push(format!(
                "at {loc}: minimum ({min_v}) cannot exceed maximum ({max_v})"
            ));
        }
    }
    if let Some(req) = obj.get("required") {
        match req.as_array() {
            Some(arr) => {
                if arr.iter().any(|v| !v.is_string()) {
                    r.errors
                        .push(format!("at {loc}/required: all entries must be strings"));
                }
            }
            None => {
                r.errors
                    .push(format!("at {loc}/required: `required` must be an array"));
            }
        }
    }
    if let Some(props) = obj.get("properties").and_then(Value::as_object) {
        for (k, v) in props {
            lint_schema(v, &format!("{loc}/properties/{k}"), is_31, depth + 1, r);
        }
    }
    if let Some(defs) = obj.get("$defs").and_then(Value::as_object) {
        for (k, v) in defs {
            lint_schema(v, &format!("{loc}/$defs/{k}"), is_31, depth + 1, r);
        }
    }
    if let Some(items) = obj.get("items") {
        lint_schema(items, &format!("{loc}/items"), is_31, depth + 1, r);
    }
    if let Some(pitems) = obj.get("prefixItems") {
        match pitems.as_array() {
            Some(arr) => {
                for (i, v) in arr.iter().enumerate() {
                    lint_schema(v, &format!("{loc}/prefixItems/{i}"), is_31, depth + 1, r);
                }
            }
            None => r.errors.push(format!(
                "at {loc}/prefixItems: `prefixItems` must be an array of schemas"
            )),
        }
    }
    if let Some(ap) = obj.get("additionalProperties") {
        if ap.is_object() {
            lint_schema(
                ap,
                &format!("{loc}/additionalProperties"),
                is_31,
                depth + 1,
                r,
            );
        }
    }
    for kw in ["allOf", "oneOf", "anyOf"] {
        if let Some(arr) = obj.get(kw).and_then(Value::as_array) {
            for (i, v) in arr.iter().enumerate() {
                lint_schema(v, &format!("{loc}/{kw}/{i}"), is_31, depth + 1, r);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn valid_minimal_spec() {
        let doc = json!({"openapi": "3.0.3", "info": {"title": "t", "version": "1"}, "paths": {}});
        assert!(validate(&doc).is_valid());
    }

    #[test]
    fn reports_dangling_ref_and_missing_path_param() {
        let doc = json!({"openapi": "3.0.3", "info": {"title": "t", "version": "1"}, "paths": {
            "/a/{id}": {"get": {"responses": {"200": {"description": "x", "content": {
                "application/json": {"schema": {"$ref": "#/components/schemas/Nope"}}}}}}}}});
        let r = validate(&doc);
        assert!(r.errors.iter().any(|e| e.contains("cannot be resolved")));
        assert!(r.errors.iter().any(|e| e.contains("`id`")));
    }

    #[test]
    fn duplicate_operation_ids() {
        let doc = json!({"openapi": "3.0.3", "info": {"title": "t", "version": "1"}, "paths": {
            "/a": {"get": {"operationId": "x", "responses": {}}},
            "/b": {"get": {"operationId": "x", "responses": {}}}}});
        assert!(validate(&doc)
            .errors
            .iter()
            .any(|e| e.contains("not unique")));
    }
}

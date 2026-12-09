//! `validate` subcommand: structural OpenAPI 3.0/3.1 checks plus full `$ref` resolution.

use crate::lower::build_ir;
use crate::pointer::{collect_refs, resolve_pointer};
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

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

    // $ref resolution
    let mut seen = BTreeSet::new();
    for reference in collect_refs(doc) {
        if !seen.insert(reference.clone()) {
            continue;
        }
        if !reference.starts_with('#') {
            r.errors.push(format!(
                "external $ref `{reference}` is not supported (same-document refs only)"
            ));
            continue;
        }
        if resolve_pointer(doc, &reference).is_err() {
            r.errors
                .push(format!("$ref `{reference}` cannot be resolved"));
        }
    }

    // paths & operations
    let mut op_ids: BTreeMap<String, usize> = BTreeMap::new();
    if let Some(paths) = root.get("paths").and_then(Value::as_object) {
        for (path, item) in paths {
            if !path.starts_with('/') {
                r.errors.push(format!("path `{path}` must start with `/`"));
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
            for method in METHODS {
                let Some(op) = item.get(*method) else {
                    continue;
                };
                let label = format!("{} {path}", method.to_ascii_uppercase());
                if let Some(id) = op.get("operationId").and_then(Value::as_str) {
                    *op_ids.entry(id.to_string()).or_default() += 1;
                }
                if !op.get("responses").is_some_and(Value::is_object) && !is_31 {
                    r.errors
                        .push(format!("{label}: attribute responses is missing"));
                }
                let mut declared = level_params.clone();
                declared.extend(declared_path_params(doc, op.get("parameters")));
                for t in &template {
                    if !declared.contains(t) {
                        r.errors.push(format!(
                            "{label}: path parameter `{t}` is used in the template but not declared"
                        ));
                    }
                }
                for d in &declared {
                    if !template.contains(d) {
                        r.warnings.push(format!(
                            "{label}: path parameter `{d}` is declared but not in the template"
                        ));
                    }
                }
                check_params(doc, op.get("parameters"), &label, &mut r);
            }
            check_params(doc, item.get("parameters"), path, &mut r);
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
                if let Some(id) = op.get("operationId").and_then(Value::as_str) {
                    *op_ids.entry(id.to_string()).or_default() += 1;
                }
                check_params(doc, op.get("parameters"), &label, &mut r);
            }
            check_params(doc, item.get("parameters"), name, &mut r);
        }
    }
    for (id, count) in op_ids {
        if count > 1 {
            r.errors.push(format!(
                "operationId `{id}` is not unique ({count} occurrences)"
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

fn check_params(doc: &Value, params: Option<&Value>, label: &str, r: &mut ValidationReport) {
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
        if p.get("schema").is_none() && p.get("content").is_none() {
            r.warnings
                .push(format!("{label}: parameter `{name}` has no schema"));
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

//! OpenAPI API governance engine: Spectral-style linter with OASIS SARIF 2.1.0 output
//! (`openapi-generator-rs lint <spec> [--format text|json|sarif]`) and SARIF 2.1.0 +
//! security-requirement tightening analysis for `openapi-generator-rs diff <old> <new> --format sarif`.
//!
//! Pure Rust, `#![forbid(unsafe_code)]`, panic-free on malformed input, byte-for-byte
//! deterministic (`BTreeMap`/`BTreeSet`).

use crate::bundle::{load_spec_from_path, LoadOptions};
use crate::diff::{ApiChange, ChangeSeverity, DiffReport};
use crate::error::Result;
use crate::naming::pascal_case;
use crate::pointer::resolve_pointer;
use crate::swagger2::maybe_upgrade_swagger2;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::Path;

pub const SARIF_SCHEMA_URI: &str = "https://json.schemastore.org/sarif-2.1.0.json";
pub const SARIF_VERSION: &str = "2.1.0";
pub const TOOL_NAME: &str = "openapi-generator-rs";
pub const TOOL_INFO_URI: &str = "https://github.com/louismarie/openapi-generator-rs";

const HTTP_METHODS: &[&str] = &[
    "get", "put", "post", "delete", "options", "head", "patch", "trace",
];

const MUTATING_METHODS: &[&str] = &["post", "put", "patch", "delete"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum LintSeverity {
    Error,
    Warning,
    Note,
}

impl LintSeverity {
    pub fn as_sarif_level(self) -> &'static str {
        match self {
            LintSeverity::Error => "error",
            LintSeverity::Warning => "warning",
            LintSeverity::Note => "note",
        }
    }

    pub fn as_label(self) -> &'static str {
        match self {
            LintSeverity::Error => "ERROR",
            LintSeverity::Warning => "WARNING",
            LintSeverity::Note => "NOTE",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "error" | "err" => Some(LintSeverity::Error),
            "warning" | "warn" => Some(LintSeverity::Warning),
            "note" | "info" => Some(LintSeverity::Note),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LintFinding {
    pub rule_id: String,
    pub severity: LintSeverity,
    pub location: String,
    pub kind: String,
    pub message: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct LintReport {
    pub spec_uri: String,
    pub findings: Vec<LintFinding>,
}

impl LintReport {
    pub fn has_errors(&self) -> bool {
        self.findings
            .iter()
            .any(|f| f.severity == LintSeverity::Error)
    }

    pub fn has_warnings(&self) -> bool {
        self.findings
            .iter()
            .any(|f| f.severity == LintSeverity::Warning)
    }

    pub fn has_at_least(&self, min_severity: LintSeverity) -> bool {
        self.findings.iter().any(|f| f.severity <= min_severity)
    }

    pub fn count_severity(&self, severity: LintSeverity) -> usize {
        self.findings
            .iter()
            .filter(|f| f.severity == severity)
            .count()
    }

    fn push(
        &mut self,
        rule_id: &str,
        severity: LintSeverity,
        location: impl Into<String>,
        kind: &str,
        message: impl Into<String>,
    ) {
        self.findings.push(LintFinding {
            rule_id: rule_id.to_string(),
            severity,
            location: location.into(),
            kind: kind.to_string(),
            message: message.into(),
        });
    }

    pub fn format_text(&self) -> String {
        if self.findings.is_empty() {
            return format!(
                "Lint passed for `{}` (0 errors, 0 warnings, 0 notes).\n",
                self.spec_uri
            );
        }
        let mut out = format!(
            "Lint findings for `{}` ({} error(s), {} warning(s), {} note(s)):\n",
            self.spec_uri,
            self.count_severity(LintSeverity::Error),
            self.count_severity(LintSeverity::Warning),
            self.count_severity(LintSeverity::Note),
        );
        for f in &self.findings {
            out.push_str(&format!(
                "  [{}] [{}] {}: {}\n",
                f.severity.as_label(),
                f.rule_id,
                f.location,
                f.message
            ));
        }
        out
    }

    pub fn to_sarif(&self) -> Value {
        lint_report_to_sarif(self)
    }
}

struct RuleMeta {
    id: &'static str,
    name: &'static str,
    short_description: &'static str,
    full_description: &'static str,
    default_level: &'static str,
    tags: &'static [&'static str],
}

const LINT_RULES: &[RuleMeta] = &[
    RuleMeta {
        id: "operation-operation-id",
        name: "OperationOperationId",
        short_description: "Every operation must define a non-empty operationId",
        full_description: "OpenAPI operations should define a unique, non-empty operationId so generated SDK methods, CLI subcommands, and MCP tool names remain stable.",
        default_level: "error",
        tags: &["openapi", "governance", "codegen"],
    },
    RuleMeta {
        id: "operation-error-responses",
        name: "OperationErrorResponses",
        short_description: "Operations should define 4xx/5xx error responses",
        full_description: "Every API operation should document explicit 4xx and/or 5xx (or default) error responses so clients handle failures deterministically.",
        default_level: "warning",
        tags: &["openapi", "governance", "reliability"],
    },
    RuleMeta {
        id: "operation-unauthenticated-mutation",
        name: "OperationUnauthenticatedMutation",
        short_description: "Mutating endpoints (POST/PUT/PATCH/DELETE) must require authentication",
        full_description: "State-mutating HTTP operations must declare a non-empty security requirement (either locally or inherited from top-level security).",
        default_level: "error",
        tags: &["openapi", "security", "governance"],
    },
    RuleMeta {
        id: "oas3-unused-component",
        name: "Oas3UnusedComponent",
        short_description: "Declared components.schemas entry is never referenced",
        full_description: "Schemas defined under components.schemas that are not transitively referenced from paths or webhooks represent dead API contract surface.",
        default_level: "warning",
        tags: &["openapi", "governance", "hygiene"],
    },
    RuleMeta {
        id: "schema-example-type",
        name: "SchemaExampleType",
        short_description: "Example value does not match declared schema type or constraints",
        full_description: "OpenAPI example and JSON Schema 2020-12 examples values must conform to the declared schema type, nullability, enum, and const constraints.",
        default_level: "error",
        tags: &["openapi", "schema", "correctness"],
    },
];

fn escape_pointer_token(token: &str) -> String {
    token.replace('~', "~0").replace('/', "~1")
}

/// Lint an OpenAPI/Swagger specification on disk (supports multi-file `$ref` bundling).
pub fn lint_path(path: &Path, load_opts: &LoadOptions) -> Result<LintReport> {
    let doc = load_spec_from_path(path, load_opts)?;
    let uri = path.to_string_lossy().to_string();
    Ok(lint_doc(&doc, &uri))
}

/// Run Spectral-style governance rules on a parsed Swagger 2.0 / OpenAPI 3.0 / 3.1.x document.
pub fn lint_doc(doc: &Value, spec_uri: &str) -> LintReport {
    let mut report = LintReport {
        spec_uri: spec_uri.to_string(),
        findings: Vec::new(),
    };

    let upgraded = match maybe_upgrade_swagger2(doc) {
        Ok(cow) => cow,
        Err(_) => return report,
    };
    let doc = upgraded.as_ref();
    let Some(root) = doc.as_object() else {
        return report;
    };

    let root_security = root.get("security");

    // 1–3. Path operation checks: operationId, 4xx/5xx error responses, unauthenticated mutations.
    if let Some(paths) = root.get("paths").and_then(Value::as_object) {
        for (path_key, raw_item) in paths {
            let item = resolve_local_ref(doc, raw_item).unwrap_or(raw_item);
            let Some(item_obj) = item.as_object() else {
                continue;
            };
            let path_ptr = format!("#/paths/{}", escape_pointer_token(path_key));

            if let Some(params) = item_obj.get("parameters").and_then(Value::as_array) {
                lint_parameters_examples(
                    doc,
                    params,
                    &format!("{path_ptr}/parameters"),
                    &mut report,
                );
            }

            for method in HTTP_METHODS {
                let Some(op) = item_obj.get(*method).and_then(Value::as_object) else {
                    continue;
                };
                let upper = method.to_ascii_uppercase();
                let op_ptr = format!("{path_ptr}/{method}");

                // Rule 1: missing operationId
                let has_op_id = op
                    .get("operationId")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.trim().is_empty());
                if !has_op_id {
                    report.push(
                        "operation-operation-id",
                        LintSeverity::Error,
                        &op_ptr,
                        "operation",
                        format!(
                            "operation `{upper} {path_key}` is missing a non-empty `operationId`"
                        ),
                    );
                }

                // Rule 2: missing 4xx/5xx error responses
                let has_error_response = op
                    .get("responses")
                    .and_then(Value::as_object)
                    .is_some_and(|resps| {
                        resps.keys().any(|code| {
                            let c = code.trim();
                            c.eq_ignore_ascii_case("default")
                                || c.starts_with('4')
                                || c.starts_with('5')
                        })
                    });
                if !has_error_response {
                    report.push(
                        "operation-error-responses",
                        LintSeverity::Warning,
                        &op_ptr,
                        "operation",
                        format!(
                            "operation `{upper} {path_key}` defines no 4xx/5xx (or default) error responses"
                        ),
                    );
                }

                // Rule 3: unauthenticated mutating endpoints
                if MUTATING_METHODS.contains(method) {
                    let effective_sec = op.get("security").or(root_security);
                    if !is_authenticated_security(effective_sec) {
                        report.push(
                            "operation-unauthenticated-mutation",
                            LintSeverity::Error,
                            &op_ptr,
                            "security",
                            format!(
                                "mutating endpoint `{upper} {path_key}` does not require authentication"
                            ),
                        );
                    }
                }

                // Rule 5 (operation-local parameters, requestBody, responses examples)
                if let Some(params) = op.get("parameters").and_then(Value::as_array) {
                    lint_parameters_examples(
                        doc,
                        params,
                        &format!("{op_ptr}/parameters"),
                        &mut report,
                    );
                }
                if let Some(rb) = op.get("requestBody") {
                    lint_request_body_examples(
                        doc,
                        rb,
                        &format!("{op_ptr}/requestBody"),
                        &mut report,
                    );
                }
                if let Some(resps) = op.get("responses").and_then(Value::as_object) {
                    for (code, resp) in resps {
                        lint_response_examples(
                            doc,
                            resp,
                            &format!("{op_ptr}/responses/{}", escape_pointer_token(code)),
                            &mut report,
                        );
                    }
                }
            }
        }
    }

    // Also inspect webhooks for missing operationId & example type mismatches
    if let Some(webhooks) = root.get("webhooks").and_then(Value::as_object) {
        for (wh_key, raw_item) in webhooks {
            let item = resolve_local_ref(doc, raw_item).unwrap_or(raw_item);
            let Some(item_obj) = item.as_object() else {
                continue;
            };
            let wh_ptr = format!("#/webhooks/{}", escape_pointer_token(wh_key));
            for method in HTTP_METHODS {
                let Some(op) = item_obj.get(*method).and_then(Value::as_object) else {
                    continue;
                };
                let op_ptr = format!("{wh_ptr}/{method}");
                let has_op_id = op
                    .get("operationId")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.trim().is_empty());
                if !has_op_id {
                    report.push(
                        "operation-operation-id",
                        LintSeverity::Error,
                        &op_ptr,
                        "operation",
                        format!(
                            "webhook `{} {wh_key}` is missing a non-empty `operationId`",
                            method.to_ascii_uppercase()
                        ),
                    );
                }
                if let Some(rb) = op.get("requestBody") {
                    lint_request_body_examples(
                        doc,
                        rb,
                        &format!("{op_ptr}/requestBody"),
                        &mut report,
                    );
                }
                if let Some(resps) = op.get("responses").and_then(Value::as_object) {
                    for (code, resp) in resps {
                        lint_response_examples(
                            doc,
                            resp,
                            &format!("{op_ptr}/responses/{}", escape_pointer_token(code)),
                            &mut report,
                        );
                    }
                }
            }
        }
    }

    // Rule 4: unused components.schemas
    lint_unused_component_schemas(doc, &mut report);

    // Rule 5: invalid example types in components.schemas, $defs, and reusable components
    if let Some(schemas) = root
        .get("components")
        .and_then(|c| c.get("schemas"))
        .and_then(Value::as_object)
    {
        for (name, schema) in schemas {
            lint_schema_examples(
                doc,
                schema,
                &format!("#/components/schemas/{}", escape_pointer_token(name)),
                0,
                &mut report,
            );
        }
    }
    if let Some(defs) = root.get("$defs").and_then(Value::as_object) {
        for (name, schema) in defs {
            lint_schema_examples(
                doc,
                schema,
                &format!("#/$defs/{}", escape_pointer_token(name)),
                0,
                &mut report,
            );
        }
    }
    if let Some(comp_params) = root
        .get("components")
        .and_then(|c| c.get("parameters"))
        .and_then(Value::as_object)
    {
        for (name, param) in comp_params {
            lint_parameter_examples(
                doc,
                param,
                &format!("#/components/parameters/{}", escape_pointer_token(name)),
                &mut report,
            );
        }
    }
    if let Some(comp_rbs) = root
        .get("components")
        .and_then(|c| c.get("requestBodies"))
        .and_then(Value::as_object)
    {
        for (name, rb) in comp_rbs {
            lint_request_body_examples(
                doc,
                rb,
                &format!("#/components/requestBodies/{}", escape_pointer_token(name)),
                &mut report,
            );
        }
    }
    if let Some(comp_resps) = root
        .get("components")
        .and_then(|c| c.get("responses"))
        .and_then(Value::as_object)
    {
        for (name, resp) in comp_resps {
            lint_response_examples(
                doc,
                resp,
                &format!("#/components/responses/{}", escape_pointer_token(name)),
                &mut report,
            );
        }
    }

    report
}

fn is_authenticated_security(sec: Option<&Value>) -> bool {
    let Some(arr) = sec.and_then(Value::as_array) else {
        return false;
    };
    if arr.is_empty() {
        return false;
    }
    // Every alternative must require at least one scheme (an empty `{}` allows anonymous access).
    arr.iter()
        .all(|item| item.as_object().is_some_and(|obj| !obj.is_empty()))
}

fn resolve_local_ref<'a>(doc: &'a Value, val: &'a Value) -> Option<&'a Value> {
    let mut cur = val;
    let mut seen = BTreeSet::new();
    for _ in 0..32 {
        let Some(rf) = cur.get("$ref").and_then(Value::as_str) else {
            return Some(cur);
        };
        if !rf.starts_with('#') || !seen.insert(rf.to_string()) {
            return None;
        }
        cur = resolve_pointer(doc, rf).ok()?;
    }
    None
}

fn collect_local_refs(val: &Value, out: &mut BTreeSet<String>) {
    match val {
        Value::Object(obj) => {
            if let Some(rf) = obj.get("$ref").and_then(Value::as_str) {
                if rf.starts_with('#') {
                    out.insert(rf.to_string());
                }
            }
            if let Some(mapping) = obj
                .get("discriminator")
                .and_then(|d| d.get("mapping"))
                .and_then(Value::as_object)
            {
                for target in mapping.values().filter_map(Value::as_str) {
                    if target.starts_with('#') {
                        out.insert(target.to_string());
                    } else if !target.contains('/') {
                        out.insert(format!("#/components/schemas/{target}"));
                    }
                }
            }
            for v in obj.values() {
                collect_local_refs(v, out);
            }
        }
        Value::Array(arr) => {
            for item in arr {
                collect_local_refs(item, out);
            }
        }
        _ => {}
    }
}

fn lint_unused_component_schemas(doc: &Value, report: &mut LintReport) {
    let Some(schemas) = doc
        .get("components")
        .and_then(|c| c.get("schemas"))
        .and_then(Value::as_object)
    else {
        return;
    };
    if schemas.is_empty() {
        return;
    }

    let mut queue: VecDeque<String> = VecDeque::new();
    let mut visited: BTreeSet<String> = BTreeSet::new();

    if let Some(root) = doc.as_object() {
        for (k, v) in root {
            if k == "components" || k == "$defs" {
                continue;
            }
            let mut seeds = BTreeSet::new();
            collect_local_refs(v, &mut seeds);
            for rf in seeds {
                if visited.insert(rf.clone()) {
                    queue.push_back(rf);
                }
            }
        }
    }

    while let Some(rf) = queue.pop_front() {
        if let Ok(target) = resolve_pointer(doc, &rf) {
            let mut next_refs = BTreeSet::new();
            collect_local_refs(target, &mut next_refs);
            for nrf in next_refs {
                if visited.insert(nrf.clone()) {
                    queue.push_back(nrf);
                }
            }
        }
    }

    for name in schemas.keys() {
        let ptr = format!("#/components/schemas/{}", escape_pointer_token(name));
        let raw_ptr = format!("#/components/schemas/{name}");
        if !visited.contains(&ptr) && !visited.contains(&raw_ptr) {
            report.push(
                "oas3-unused-component",
                LintSeverity::Warning,
                ptr,
                "schema",
                format!("schema `components.schemas.{name}` is declared but never referenced"),
            );
        }
    }
}

fn lint_parameters_examples(
    doc: &Value,
    params: &[Value],
    base_ptr: &str,
    report: &mut LintReport,
) {
    for (idx, param) in params.iter().enumerate() {
        lint_parameter_examples(doc, param, &format!("{base_ptr}/{idx}"), report);
    }
}

fn lint_parameter_examples(doc: &Value, param: &Value, ptr: &str, report: &mut LintReport) {
    let resolved = resolve_local_ref(doc, param).unwrap_or(param);
    let Some(obj) = resolved.as_object() else {
        return;
    };
    if let Some(schema) = obj.get("schema") {
        lint_schema_examples(doc, schema, &format!("{ptr}/schema"), 0, report);
        if let Some(ex) = obj.get("example") {
            check_example_against_schema(doc, schema, ex, &format!("{ptr}/example"), 0, report);
        }
        if let Some(examples) = obj.get("examples").and_then(Value::as_object) {
            for (ename, ex_obj) in examples {
                let ex_resolved = resolve_local_ref(doc, ex_obj).unwrap_or(ex_obj);
                if let Some(val) = ex_resolved.get("value") {
                    check_example_against_schema(
                        doc,
                        schema,
                        val,
                        &format!("{ptr}/examples/{}/value", escape_pointer_token(ename)),
                        0,
                        report,
                    );
                }
            }
        }
    }
    if let Some(content) = obj.get("content").and_then(Value::as_object) {
        lint_content_examples(doc, content, &format!("{ptr}/content"), report);
    }
}

fn lint_request_body_examples(doc: &Value, rb: &Value, ptr: &str, report: &mut LintReport) {
    let resolved = resolve_local_ref(doc, rb).unwrap_or(rb);
    if let Some(content) = resolved.get("content").and_then(Value::as_object) {
        lint_content_examples(doc, content, &format!("{ptr}/content"), report);
    }
}

fn lint_response_examples(doc: &Value, resp: &Value, ptr: &str, report: &mut LintReport) {
    let resolved = resolve_local_ref(doc, resp).unwrap_or(resp);
    if let Some(content) = resolved.get("content").and_then(Value::as_object) {
        lint_content_examples(doc, content, &format!("{ptr}/content"), report);
    }
    if let Some(headers) = resolved.get("headers").and_then(Value::as_object) {
        for (hname, hobj) in headers {
            lint_parameter_examples(
                doc,
                hobj,
                &format!("{ptr}/headers/{}", escape_pointer_token(hname)),
                report,
            );
        }
    }
}

fn lint_content_examples(
    doc: &Value,
    content: &serde_json::Map<String, Value>,
    ptr: &str,
    report: &mut LintReport,
) {
    for (media, media_obj) in content {
        let Some(mobj) = media_obj.as_object() else {
            continue;
        };
        let mptr = format!("{ptr}/{}", escape_pointer_token(media));
        if let Some(schema) = mobj.get("schema") {
            lint_schema_examples(doc, schema, &format!("{mptr}/schema"), 0, report);
            if let Some(ex) = mobj.get("example") {
                check_example_against_schema(
                    doc,
                    schema,
                    ex,
                    &format!("{mptr}/example"),
                    0,
                    report,
                );
            }
            if let Some(examples) = mobj.get("examples").and_then(Value::as_object) {
                for (ename, ex_obj) in examples {
                    let ex_resolved = resolve_local_ref(doc, ex_obj).unwrap_or(ex_obj);
                    if let Some(val) = ex_resolved.get("value") {
                        check_example_against_schema(
                            doc,
                            schema,
                            val,
                            &format!("{mptr}/examples/{}/value", escape_pointer_token(ename)),
                            0,
                            report,
                        );
                    }
                }
            }
        }
    }
}

fn lint_schema_examples(
    doc: &Value,
    schema: &Value,
    ptr: &str,
    depth: usize,
    report: &mut LintReport,
) {
    if depth > 48 {
        return;
    }
    let Some(obj) = schema.as_object() else {
        return;
    };

    if let Some(ex) = obj.get("example") {
        check_example_against_schema(doc, schema, ex, &format!("{ptr}/example"), 0, report);
    }
    if let Some(examples) = obj.get("examples").and_then(Value::as_array) {
        for (idx, ex) in examples.iter().enumerate() {
            check_example_against_schema(
                doc,
                schema,
                ex,
                &format!("{ptr}/examples/{idx}"),
                0,
                report,
            );
        }
    }

    if let Some(props) = obj.get("properties").and_then(Value::as_object) {
        for (pname, pschema) in props {
            lint_schema_examples(
                doc,
                pschema,
                &format!("{ptr}/properties/{}", escape_pointer_token(pname)),
                depth + 1,
                report,
            );
        }
    }
    if let Some(items) = obj.get("items") {
        lint_schema_examples(doc, items, &format!("{ptr}/items"), depth + 1, report);
    }
    if let Some(prefix_items) = obj.get("prefixItems").and_then(Value::as_array) {
        for (idx, pschema) in prefix_items.iter().enumerate() {
            lint_schema_examples(
                doc,
                pschema,
                &format!("{ptr}/prefixItems/{idx}"),
                depth + 1,
                report,
            );
        }
    }
    if let Some(ap) = obj.get("additionalProperties") {
        if ap.is_object() {
            lint_schema_examples(
                doc,
                ap,
                &format!("{ptr}/additionalProperties"),
                depth + 1,
                report,
            );
        }
    }
    for key in ["allOf", "oneOf", "anyOf"] {
        if let Some(arr) = obj.get(key).and_then(Value::as_array) {
            for (idx, sub) in arr.iter().enumerate() {
                lint_schema_examples(doc, sub, &format!("{ptr}/{key}/{idx}"), depth + 1, report);
            }
        }
    }
    if let Some(defs) = obj.get("$defs").and_then(Value::as_object) {
        for (dname, dschema) in defs {
            lint_schema_examples(
                doc,
                dschema,
                &format!("{ptr}/$defs/{}", escape_pointer_token(dname)),
                depth + 1,
                report,
            );
        }
    }
}

fn json_value_type_name(val: &Value) -> &'static str {
    match val {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(n) => {
            if n.is_i64() || n.is_u64() {
                "integer"
            } else {
                "number"
            }
        }
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn value_matches_json_type(val: &Value, expected: &str) -> bool {
    match expected {
        "string" => val.is_string(),
        "integer" => val.as_number().is_some_and(|n| n.is_i64() || n.is_u64()),
        "number" => val.is_number(),
        "boolean" => val.is_boolean(),
        "array" => val.is_array(),
        "object" => val.is_object(),
        "null" => val.is_null(),
        _ => true,
    }
}

fn example_matches_schema_bool(doc: &Value, schema: &Value, example: &Value, depth: usize) -> bool {
    if depth > 24 {
        return true;
    }
    let resolved = resolve_local_ref(doc, schema).unwrap_or(schema);
    let Some(obj) = resolved.as_object() else {
        return true;
    };

    let nullable = obj
        .get("nullable")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        || obj
            .get("x-nullable")
            .and_then(Value::as_bool)
            .unwrap_or(false);
    if example.is_null() && nullable {
        return true;
    }

    if let Some(cval) = obj.get("const") {
        if example != cval {
            return false;
        }
    }

    if let Some(enum_arr) = obj.get("enum").and_then(Value::as_array) {
        if !enum_arr.contains(example) {
            return false;
        }
    }

    if let Some(ty) = obj.get("type") {
        match ty {
            Value::String(t) => {
                if !value_matches_json_type(example, t) {
                    return false;
                }
            }
            Value::Array(ts) => {
                let allowed: Vec<&str> = ts.iter().filter_map(Value::as_str).collect();
                if !allowed.is_empty()
                    && !allowed.iter().any(|t| value_matches_json_type(example, t))
                {
                    return false;
                }
            }
            _ => {}
        }
    }

    if let Some(all_of) = obj.get("allOf").and_then(Value::as_array) {
        if !all_of
            .iter()
            .all(|sub| example_matches_schema_bool(doc, sub, example, depth + 1))
        {
            return false;
        }
    }
    for key in ["oneOf", "anyOf"] {
        if let Some(variants) = obj.get(key).and_then(Value::as_array) {
            if !variants.is_empty()
                && !variants
                    .iter()
                    .any(|sub| example_matches_schema_bool(doc, sub, example, depth + 1))
            {
                return false;
            }
        }
    }

    if let Value::Array(items_val) = example {
        if let Some(item_schema) = obj.get("items") {
            if !items_val
                .iter()
                .all(|el| example_matches_schema_bool(doc, item_schema, el, depth + 1))
            {
                return false;
            }
        }
    }

    if let Value::Object(map) = example {
        if let Some(props) = obj.get("properties").and_then(Value::as_object) {
            for (k, v) in map {
                if let Some(pschema) = props.get(k) {
                    if !example_matches_schema_bool(doc, pschema, v, depth + 1) {
                        return false;
                    }
                }
            }
        }
    }

    true
}

fn check_example_against_schema(
    doc: &Value,
    schema: &Value,
    example: &Value,
    ptr: &str,
    depth: usize,
    report: &mut LintReport,
) {
    if depth > 24 {
        return;
    }
    let resolved = resolve_local_ref(doc, schema).unwrap_or(schema);
    let Some(obj) = resolved.as_object() else {
        return;
    };

    let nullable = obj
        .get("nullable")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        || obj
            .get("x-nullable")
            .and_then(Value::as_bool)
            .unwrap_or(false);
    if example.is_null() && nullable {
        return;
    }

    if let Some(cval) = obj.get("const") {
        if example != cval {
            report.push(
                "schema-example-type",
                LintSeverity::Error,
                ptr,
                "schema",
                format!("example `{example}` does not match schema `const` `{cval}`"),
            );
            return;
        }
    }

    if let Some(ty) = obj.get("type") {
        let actual = json_value_type_name(example);
        match ty {
            Value::String(expected) => {
                if !value_matches_json_type(example, expected) {
                    report.push(
                        "schema-example-type",
                        LintSeverity::Error,
                        ptr,
                        "schema",
                        format!("example `{example}` has type `{actual}`, expected `{expected}`"),
                    );
                    return;
                }
            }
            Value::Array(expected_list) => {
                let allowed: Vec<&str> = expected_list.iter().filter_map(Value::as_str).collect();
                if !allowed.is_empty()
                    && !allowed.iter().any(|t| value_matches_json_type(example, t))
                {
                    report.push(
                        "schema-example-type",
                        LintSeverity::Error,
                        ptr,
                        "schema",
                        format!(
                            "example `{example}` has type `{actual}`, expected one of [{}]",
                            allowed.join(", ")
                        ),
                    );
                    return;
                }
            }
            _ => {}
        }
    }

    if let Some(enum_arr) = obj.get("enum").and_then(Value::as_array) {
        if !enum_arr.contains(example) {
            report.push(
                "schema-example-type",
                LintSeverity::Error,
                ptr,
                "schema",
                format!("example `{example}` is not a valid member of declared `enum`"),
            );
            return;
        }
    }

    if let Some(all_of) = obj.get("allOf").and_then(Value::as_array) {
        for sub in all_of {
            check_example_against_schema(doc, sub, example, ptr, depth + 1, report);
        }
    }
    for key in ["oneOf", "anyOf"] {
        if let Some(variants) = obj.get(key).and_then(Value::as_array) {
            if !variants.is_empty()
                && !variants
                    .iter()
                    .any(|sub| example_matches_schema_bool(doc, sub, example, depth + 1))
            {
                report.push(
                    "schema-example-type",
                    LintSeverity::Error,
                    ptr,
                    "schema",
                    format!("example `{example}` does not match any variant of `{key}` schema"),
                );
                return;
            }
        }
    }

    if let Value::Array(items_val) = example {
        if let Some(item_schema) = obj.get("items") {
            for (idx, el) in items_val.iter().enumerate() {
                check_example_against_schema(
                    doc,
                    item_schema,
                    el,
                    &format!("{ptr}/{idx}"),
                    depth + 1,
                    report,
                );
            }
        }
    }

    if let Value::Object(map) = example {
        if let Some(props) = obj.get("properties").and_then(Value::as_object) {
            for (k, v) in map {
                if let Some(pschema) = props.get(k) {
                    check_example_against_schema(
                        doc,
                        pschema,
                        v,
                        &format!("{ptr}/{}", escape_pointer_token(k)),
                        depth + 1,
                        report,
                    );
                }
            }
        }
    }
}

/// Convert a `LintReport` into an OASIS SARIF 2.1.0 JSON document.
pub fn lint_report_to_sarif(report: &LintReport) -> Value {
    let rules: Vec<Value> = LINT_RULES
        .iter()
        .map(|r| {
            json!({
                "id": r.id,
                "name": r.name,
                "shortDescription": { "text": r.short_description },
                "fullDescription": { "text": r.full_description },
                "defaultConfiguration": { "level": r.default_level },
                "properties": { "tags": r.tags },
            })
        })
        .collect();

    let results: Vec<Value> = report
        .findings
        .iter()
        .map(|f| {
            json!({
                "ruleId": f.rule_id,
                "level": f.severity.as_sarif_level(),
                "message": { "text": f.message },
                "locations": [
                    {
                        "physicalLocation": {
                            "artifactLocation": {
                                "uri": report.spec_uri
                            }
                        },
                        "logicalLocations": [
                            {
                                "fullyQualifiedName": f.location,
                                "kind": f.kind
                            }
                        ]
                    }
                ]
            })
        })
        .collect();

    json!({
        "$schema": SARIF_SCHEMA_URI,
        "version": SARIF_VERSION,
        "runs": [
            {
                "tool": {
                    "driver": {
                        "name": TOOL_NAME,
                        "version": env!("CARGO_PKG_VERSION"),
                        "informationUri": TOOL_INFO_URI,
                        "rules": rules
                    }
                },
                "results": results
            }
        ]
    })
}

/// Convert an OpenAPI breaking-change `DiffReport` into an OASIS SARIF 2.1.0 JSON document.
pub fn diff_report_to_sarif(report: &DiffReport, artifact_uri: &str) -> Value {
    let mut rule_map: BTreeMap<String, (&'static str, String)> = BTreeMap::new();
    let mut results: Vec<Value> = Vec::new();

    let mut push_change = |c: &ApiChange| {
        let level = match c.severity {
            ChangeSeverity::Breaking => "error",
            ChangeSeverity::NonBreaking => "note",
        };
        rule_map
            .entry(c.code.clone())
            .or_insert_with(|| (level, diff_rule_description(&c.code)));
        results.push(json!({
            "ruleId": c.code,
            "level": level,
            "message": { "text": format!("{}: {}", c.location, c.message) },
            "locations": [
                {
                    "physicalLocation": {
                        "artifactLocation": {
                            "uri": artifact_uri
                        }
                    },
                    "logicalLocations": [
                        {
                            "fullyQualifiedName": c.location,
                            "kind": infer_diff_location_kind(&c.location)
                        }
                    ]
                }
            ]
        }));
    };

    for c in &report.breaking {
        push_change(c);
    }
    for c in &report.non_breaking {
        push_change(c);
    }

    let rules: Vec<Value> = rule_map
        .into_iter()
        .map(|(id, (level, desc))| {
            let name = pascal_case(&id);
            json!({
                "id": id,
                "name": if name.is_empty() { id.clone() } else { name },
                "shortDescription": { "text": desc },
                "defaultConfiguration": { "level": level },
                "properties": { "tags": ["openapi", "breaking-change", "diff"] }
            })
        })
        .collect();

    json!({
        "$schema": SARIF_SCHEMA_URI,
        "version": SARIF_VERSION,
        "runs": [
            {
                "tool": {
                    "driver": {
                        "name": TOOL_NAME,
                        "version": env!("CARGO_PKG_VERSION"),
                        "informationUri": TOOL_INFO_URI,
                        "rules": rules
                    }
                },
                "results": results
            }
        ]
    })
}

fn infer_diff_location_kind(location: &str) -> &'static str {
    if location.starts_with("model ") {
        "schema"
    } else if location.starts_with("securityScheme ") {
        "security"
    } else if location.contains(" param ") {
        "parameter"
    } else if location.contains(" response") {
        "response"
    } else if location.contains(" requestBody") {
        "requestBody"
    } else {
        "operation"
    }
}

fn diff_rule_description(code: &str) -> String {
    match code {
        "endpoint-removed" => "API endpoint was removed".to_string(),
        "endpoint-added" => "New API endpoint was added".to_string(),
        "operation-id-changed" => "Operation operationId changed".to_string(),
        "param-removed" => "Operation parameter was removed".to_string(),
        "param-required-added" => "New required operation parameter added".to_string(),
        "param-optional-added" => "New optional operation parameter added".to_string(),
        "param-became-required" => "Optional parameter became required".to_string(),
        "param-made-optional" => "Required parameter became optional".to_string(),
        "param-type-changed" => "Parameter type changed".to_string(),
        "param-nullability-changed" => "Parameter nullability changed".to_string(),
        "param-serialization-changed" => "Array parameter serialization changed".to_string(),
        "body-required-added" => "New required request body added".to_string(),
        "body-optional-added" => "New optional request body added".to_string(),
        "body-removed" => "Request body was removed".to_string(),
        "body-became-required" => "Optional request body became required".to_string(),
        "body-made-optional" => "Required request body became optional".to_string(),
        "body-content-type-changed" => "Request body content type changed".to_string(),
        "body-type-changed" => "Request body schema type changed".to_string(),
        "response-removed" => "Success response was removed".to_string(),
        "response-added" => "Success response was added".to_string(),
        "response-status-changed" => "Success response HTTP status changed".to_string(),
        "response-type-changed" => "Success response payload schema changed".to_string(),
        "model-removed" => "Schema model was removed".to_string(),
        "model-added" => "New schema model added".to_string(),
        "model-kind-changed" => "Schema model kind changed".to_string(),
        "required-field-removed" => "Required schema property was removed".to_string(),
        "field-removed" => "Schema property was removed".to_string(),
        "required-field-added" => "New required schema property added".to_string(),
        "optional-field-added" => "New optional schema property added".to_string(),
        "field-became-required" => "Optional schema property became required".to_string(),
        "required-field-made-optional" => "Required schema property became optional".to_string(),
        "field-type-changed" => "Schema property type changed".to_string(),
        "field-nullability-changed" => "Schema property nullability changed".to_string(),
        "enum-value-removed" => "Enum value was removed (narrowed enum)".to_string(),
        "enum-value-added" => "New enum value added".to_string(),
        "enum-base-type-changed" => "Enum base scalar type changed".to_string(),
        "union-variant-removed" => "Union variant was removed".to_string(),
        "union-variant-added" => "New union variant added".to_string(),
        "constraint-narrowed" => "Schema validation constraint was tightened".to_string(),
        "constraint-widened" => "Schema validation constraint was relaxed".to_string(),
        "security-required-added" => "Authentication became required on endpoint".to_string(),
        "security-requirement-tightened" => {
            "Endpoint security requirement or OAuth2 scopes were tightened".to_string()
        }
        "security-requirement-relaxed" => "Endpoint security requirement was relaxed".to_string(),
        "security-scheme-removed" => "Security scheme definition was removed".to_string(),
        "security-scheme-changed" => "Security scheme definition changed".to_string(),
        "security-scheme-added" => "New security scheme definition added".to_string(),
        other => format!("OpenAPI contract diff rule `{other}`"),
    }
}

/// Compare raw security requirement arrays (including OR branches, AND combinations, and OAuth2 scopes)
/// between two OpenAPI documents and append tightened/relaxed security findings to `report`.
pub(crate) fn diff_raw_security_requirements(
    old_doc: &Value,
    new_doc: &Value,
    report: &mut DiffReport,
) {
    let Ok(old_cow) = maybe_upgrade_swagger2(old_doc) else {
        return;
    };
    let Ok(new_cow) = maybe_upgrade_swagger2(new_doc) else {
        return;
    };
    let old_root = old_cow.as_ref();
    let new_root = new_cow.as_ref();

    let old_global = parse_security_reqs(old_root.get("security"));
    let new_global = parse_security_reqs(new_root.get("security"));

    let Some(old_paths) = old_root.get("paths").and_then(Value::as_object) else {
        return;
    };
    let Some(new_paths) = new_root.get("paths").and_then(Value::as_object) else {
        return;
    };

    let already_added: BTreeSet<String> = report
        .breaking
        .iter()
        .filter(|c| c.code == "security-required-added")
        .map(|c| c.location.clone())
        .collect();

    for (path_key, old_item_raw) in old_paths {
        let Some(new_item_raw) = new_paths.get(path_key) else {
            continue;
        };
        let old_item = resolve_local_ref(old_root, old_item_raw).unwrap_or(old_item_raw);
        let new_item = resolve_local_ref(new_root, new_item_raw).unwrap_or(new_item_raw);
        let (Some(old_obj), Some(new_obj)) = (old_item.as_object(), new_item.as_object()) else {
            continue;
        };
        for method in HTTP_METHODS {
            let (Some(old_op), Some(new_op)) = (
                old_obj.get(*method).and_then(Value::as_object),
                new_obj.get(*method).and_then(Value::as_object),
            ) else {
                continue;
            };
            let loc = format!("{} {}", method.to_ascii_uppercase(), path_key);
            let old_reqs = match old_op.get("security") {
                Some(v) => parse_security_reqs(Some(v)),
                None => old_global.clone(),
            };
            let new_reqs = match new_op.get("security") {
                Some(v) => parse_security_reqs(Some(v)),
                None => new_global.clone(),
            };

            if old_reqs == new_reqs {
                continue;
            }

            let old_allows_anon = old_reqs.is_empty() || old_reqs.iter().any(BTreeMap::is_empty);
            let new_allows_anon = new_reqs.is_empty() || new_reqs.iter().any(BTreeMap::is_empty);

            if old_allows_anon && !new_allows_anon {
                if !already_added.contains(&loc) {
                    report.breaking.push(ApiChange {
                        severity: ChangeSeverity::Breaking,
                        code: "security-required-added".to_string(),
                        location: loc,
                        message: format!(
                            "authentication became required (new requirements: {})",
                            format_sec_reqs(&new_reqs)
                        ),
                    });
                }
                continue;
            }

            if !old_allows_anon && new_allows_anon {
                report.non_breaking.push(ApiChange {
                    severity: ChangeSeverity::NonBreaking,
                    code: "security-requirement-relaxed".to_string(),
                    location: loc,
                    message: "authentication requirement was removed (endpoint now allows anonymous access)".to_string(),
                });
                continue;
            }

            // Both require auth: check whether every previously accepted alternative still satisfies
            // at least one new alternative (same schemes, no additional required schemes or scopes).
            let mut tightened = Vec::new();
            for old_alt in &old_reqs {
                if old_alt.is_empty() {
                    continue;
                }
                let still_accepted = new_reqs
                    .iter()
                    .any(|new_alt| alt_satisfies(old_alt, new_alt));
                if !still_accepted {
                    tightened.push(format_sec_alt(old_alt));
                }
            }
            if !tightened.is_empty() {
                report.breaking.push(ApiChange {
                    severity: ChangeSeverity::Breaking,
                    code: "security-requirement-tightened".to_string(),
                    location: loc,
                    message: format!(
                        "security requirement was tightened: previously accepted [{}] no longer satisfies [{}]",
                        tightened.join(" | "),
                        format_sec_reqs(&new_reqs)
                    ),
                });
            } else {
                // Every old alternative still works, and requirements changed => relaxed (e.g. added OR scheme or dropped scope)
                report.non_breaking.push(ApiChange {
                    severity: ChangeSeverity::NonBreaking,
                    code: "security-requirement-relaxed".to_string(),
                    location: loc,
                    message: format!(
                        "security requirement was relaxed from [{}] to [{}]",
                        format_sec_reqs(&old_reqs),
                        format_sec_reqs(&new_reqs)
                    ),
                });
            }
        }
    }
}

type SecurityAlt = BTreeMap<String, BTreeSet<String>>;

fn parse_security_reqs(raw: Option<&Value>) -> Vec<SecurityAlt> {
    let Some(arr) = raw.and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in arr {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let mut alt = BTreeMap::new();
        for (scheme, scopes_val) in obj {
            let scopes: BTreeSet<String> = scopes_val
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            alt.insert(scheme.clone(), scopes);
        }
        out.push(alt);
    }
    out
}

/// Returns true if a caller presenting credentials satisfying `old_alt` also satisfies `new_alt`.
fn alt_satisfies(old_alt: &SecurityAlt, new_alt: &SecurityAlt) -> bool {
    for (scheme, new_scopes) in new_alt {
        let Some(old_scopes) = old_alt.get(scheme) else {
            return false;
        };
        if !new_scopes.is_subset(old_scopes) {
            return false;
        }
    }
    true
}

fn format_sec_alt(alt: &SecurityAlt) -> String {
    if alt.is_empty() {
        return "anonymous".to_string();
    }
    alt.iter()
        .map(|(scheme, scopes)| {
            if scopes.is_empty() {
                scheme.clone()
            } else {
                let s: Vec<&str> = scopes.iter().map(String::as_str).collect();
                format!("{scheme}[{}]", s.join(","))
            }
        })
        .collect::<Vec<_>>()
        .join(" + ")
}

fn format_sec_reqs(reqs: &[SecurityAlt]) -> String {
    if reqs.is_empty() {
        return "none".to_string();
    }
    reqs.iter()
        .map(format_sec_alt)
        .collect::<Vec<_>>()
        .join(" OR ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::diff_docs;

    #[test]
    fn lint_catches_all_five_governance_rules_and_emits_sarif_210() {
        let doc = json!({
            "openapi": "3.1.1",
            "info": { "title": "Flawed API", "version": "1.0.0" },
            "components": {
                "securitySchemes": {
                    "bearerAuth": { "type": "http", "scheme": "bearer" }
                },
                "schemas": {
                    "Widget": {
                        "type": "object",
                        "properties": {
                            "count": { "type": "integer", "example": "not-an-int" },
                            "status": { "type": "string", "enum": ["active", "archived"], "example": "deleted" }
                        }
                    },
                    "OrphanModel": {
                        "type": "object",
                        "properties": { "id": { "type": "string" } }
                    }
                }
            },
            "paths": {
                "/widgets": {
                    "post": {
                        "requestBody": {
                            "required": true,
                            "content": {
                                "application/json": {
                                    "schema": { "$ref": "#/components/schemas/Widget" }
                                }
                            }
                        },
                        "responses": {
                            "201": {
                                "description": "created",
                                "content": {
                                    "application/json": {
                                        "schema": { "$ref": "#/components/schemas/Widget" }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        });

        let report = lint_doc(&doc, "flawed.yaml");
        let rules: BTreeSet<&str> = report.findings.iter().map(|f| f.rule_id.as_str()).collect();
        assert!(rules.contains("operation-operation-id"), "rules: {rules:?}");
        assert!(
            rules.contains("operation-error-responses"),
            "rules: {rules:?}"
        );
        assert!(
            rules.contains("operation-unauthenticated-mutation"),
            "rules: {rules:?}"
        );
        assert!(rules.contains("oas3-unused-component"), "rules: {rules:?}");
        assert!(rules.contains("schema-example-type"), "rules: {rules:?}");

        let sarif = report.to_sarif();
        assert_eq!(sarif["version"], "2.1.0");
        assert_eq!(sarif["$schema"], SARIF_SCHEMA_URI);
        assert_eq!(sarif["runs"][0]["tool"]["driver"]["name"], TOOL_NAME);
        assert!(sarif["runs"][0]["results"].as_array().unwrap().len() >= 5);
    }

    #[test]
    fn lint_passes_clean_openapi_311_spec() {
        let doc = json!({
            "openapi": "3.1.1",
            "info": { "title": "Clean API", "version": "1.0.0" },
            "security": [{ "bearerAuth": [] }],
            "components": {
                "securitySchemes": {
                    "bearerAuth": { "type": "http", "scheme": "bearer" }
                },
                "schemas": {
                    "Item": {
                        "type": "object",
                        "required": ["id"],
                        "properties": {
                            "id": { "type": "string", "example": "item_123" },
                            "count": { "type": ["integer", "null"], "examples": [42, null] }
                        }
                    },
                    "Problem": {
                        "type": "object",
                        "properties": { "title": { "type": "string", "example": "Not Found" } }
                    }
                }
            },
            "paths": {
                "/items": {
                    "post": {
                        "operationId": "createItem",
                        "requestBody": {
                            "required": true,
                            "content": {
                                "application/json": {
                                    "schema": { "$ref": "#/components/schemas/Item" }
                                }
                            }
                        },
                        "responses": {
                            "201": {
                                "description": "created",
                                "content": {
                                    "application/json": {
                                        "schema": { "$ref": "#/components/schemas/Item" }
                                    }
                                }
                            },
                            "400": {
                                "description": "bad request",
                                "content": {
                                    "application/problem+json": {
                                        "schema": { "$ref": "#/components/schemas/Problem" }
                                    }
                                }
                            },
                            "500": {
                                "description": "server error",
                                "content": {
                                    "application/problem+json": {
                                        "schema": { "$ref": "#/components/schemas/Problem" }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        });

        let report = lint_doc(&doc, "clean.yaml");
        assert!(
            report.findings.is_empty(),
            "expected zero findings, got: {:?}",
            report.findings
        );
    }

    #[test]
    fn diff_detects_tightened_security_scopes_and_emits_sarif() {
        let old = json!({
            "openapi": "3.1.0",
            "info": { "title": "Sec", "version": "1.0.0" },
            "components": {
                "securitySchemes": {
                    "oauth": {
                        "type": "oauth2",
                        "flows": {
                            "clientCredentials": {
                                "tokenUrl": "https://auth.example.com/token",
                                "scopes": { "read": "Read", "write": "Write" }
                            }
                        }
                    }
                }
            },
            "paths": {
                "/records": {
                    "get": {
                        "operationId": "listRecords",
                        "security": [{ "oauth": ["read"] }],
                        "responses": { "200": { "description": "ok" } }
                    }
                }
            }
        });
        let mut new = old.clone();
        new["paths"]["/records"]["get"]["security"] = json!([{ "oauth": ["read", "write"] }]);

        let report = diff_docs(&old, &new).unwrap();
        assert!(report.has_breaking());
        assert!(
            report
                .breaking
                .iter()
                .any(|c| c.code == "security-requirement-tightened"),
            "breaking: {:?}",
            report.breaking
        );

        let sarif = diff_report_to_sarif(&report, "new.yaml");
        assert_eq!(sarif["version"], "2.1.0");
        assert_eq!(
            sarif["runs"][0]["results"][0]["ruleId"],
            "security-requirement-tightened"
        );
        assert_eq!(sarif["runs"][0]["results"][0]["level"], "error");
    }
}

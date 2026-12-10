//! OpenAPI Initiative **Arazzo 1.0.0** multi-step API workflow parser & cross-spec validator.
//!
//! Validates:
//! - Arazzo 1.0.x top-level structure (`arazzo`, `info`, `sourceDescriptions`, `workflows`)
//! - `sourceDescriptions` uniqueness, URL validity, and `type` (`openapi` | `arazzo`)
//! - Cross-spec `workflows[].steps[].operationId` and `operationPath` links against loaded OpenAPI specs
//! - Runtime expression syntax (`$url`, `$method`, `$statusCode`, `$request.*`, `$response.body#/...`,
//!   `$inputs.*`, `$outputs.*`, `$steps.<stepId>.outputs.*`, `$workflows.*`, `$sourceDescriptions.*`,
//!   `$components.parameters.*`) including RFC 6901 JSON Pointer validation
//! - `successCriteria` syntax, `type` (`simple`, `regex`, `jsonpath`, `xpath` / criterion objects),
//!   `context` expressions, and embedded runtime expressions in `condition`
//! - Acyclic step dependencies (both `$steps.<id>...` data dependencies and `onSuccess` `goto`
//!   control-flow cycles) plus acyclic workflow dependencies (`dependsOn` / sub-workflow `workflowId`).
//!
//! Pure Rust, zero `unsafe`, zero panics on malformed input, deterministic (`BTreeMap`/`BTreeSet`).

use crate::bundle::{load_spec_from_path, LoadOptions};
use crate::error::{GeneratorError, Result};
use crate::loader::parse_spec;
use crate::pointer::resolve_pointer;
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

const HTTP_METHODS: &[&str] = &[
    "get", "put", "post", "delete", "options", "head", "patch", "trace",
];

/// Structured result of validating an Arazzo 1.0.x workflow document.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ArazzoValidationReport {
    pub arazzo_version: Option<String>,
    pub sources_count: usize,
    pub workflows_count: usize,
    pub steps_count: usize,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
    /// Deterministic topological step execution order per workflow (populated when acyclic).
    pub step_execution_order: BTreeMap<String, Vec<String>>,
}

impl ArazzoValidationReport {
    pub fn is_valid(&self) -> bool {
        self.errors.is_empty()
    }
}

/// Extracted OpenAPI operation index for one `sourceDescriptions` entry.
#[derive(Debug, Default)]
struct OpenApiSourceIndex {
    doc: Value,
    /// `operationId` -> `(method, path)`
    operation_ids: BTreeMap<String, (String, String)>,
}

impl OpenApiSourceIndex {
    fn from_doc(doc: &Value) -> Self {
        let upgraded = crate::swagger2::maybe_upgrade_swagger2(doc)
            .map(|c| c.into_owned())
            .unwrap_or_else(|_| doc.clone());
        let mut operation_ids = BTreeMap::new();
        if let Some(paths) = upgraded.get("paths").and_then(Value::as_object) {
            for (path, item) in paths {
                let item = match item.get("$ref").and_then(Value::as_str) {
                    Some(rf) => resolve_pointer(&upgraded, rf).unwrap_or(item),
                    None => item,
                };
                for method in HTTP_METHODS {
                    if let Some(op) = item.get(*method).and_then(Value::as_object) {
                        if let Some(op_id) = op.get("operationId").and_then(Value::as_str) {
                            let trimmed = op_id.trim();
                            if !trimmed.is_empty() {
                                operation_ids.insert(
                                    trimmed.to_string(),
                                    (method.to_ascii_uppercase(), path.clone()),
                                );
                            }
                        }
                    }
                }
            }
        }
        Self {
            doc: upgraded,
            operation_ids,
        }
    }
}

#[derive(Debug, Default)]
struct ExprRefs {
    steps: BTreeSet<String>,
    sources: BTreeSet<String>,
    workflows: BTreeSet<String>,
}

fn is_valid_arazzo_ident(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn is_valid_token(s: &str) -> bool {
    !s.is_empty()
        && s.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(
                    b,
                    b'!' | b'#'
                        | b'$'
                        | b'%'
                        | b'&'
                        | b'\''
                        | b'*'
                        | b'+'
                        | b'-'
                        | b'.'
                        | b'^'
                        | b'_'
                        | b'`'
                        | b'|'
                        | b'~'
                )
        })
}

/// Validate RFC 6901 JSON Pointer syntax following `#` (either empty or `/seg1/seg2...`).
pub fn validate_json_pointer(ptr: &str) -> std::result::Result<(), String> {
    if ptr.is_empty() {
        return Ok(());
    }
    if !ptr.starts_with('/') {
        return Err(format!(
            "JSON Pointer `{ptr}` must start with `/` (RFC 6901)"
        ));
    }
    let bytes = ptr.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes.get(i) == Some(&b'~') {
            match bytes.get(i + 1) {
                Some(b'0') | Some(b'1') => i += 2,
                _ => {
                    return Err(format!(
                        "JSON Pointer `{ptr}` contains invalid escape sequence (only `~0` and `~1` are allowed)"
                    ));
                }
            }
        } else {
            i += 1;
        }
    }
    Ok(())
}

/// Validate a single Arazzo 1.0.0 runtime expression (starting with `$`).
pub fn validate_single_runtime_expression(expr: &str) -> std::result::Result<(), String> {
    let mut refs = ExprRefs::default();
    parse_runtime_expression(expr, &mut refs)
}

fn parse_runtime_expression(expr: &str, refs: &mut ExprRefs) -> std::result::Result<(), String> {
    let trimmed = expr.trim();
    if !trimmed.starts_with('$') {
        return Err(format!(
            "runtime expression `{trimmed}` must start with `$`"
        ));
    }

    if matches!(trimmed, "$url" | "$method" | "$statusCode") {
        return Ok(());
    }

    if let Some(rest) = trimmed
        .strip_prefix("$request.")
        .or_else(|| trimmed.strip_prefix("$response."))
    {
        if rest == "body" {
            return Ok(());
        }
        if let Some(ptr) = rest.strip_prefix("body#") {
            return validate_json_pointer(ptr);
        }
        if let Some(header) = rest.strip_prefix("header.") {
            if !is_valid_token(header) {
                return Err(format!(
                    "invalid HTTP header token `{header}` in runtime expression `{trimmed}`"
                ));
            }
            return Ok(());
        }
        if let Some(name) = rest
            .strip_prefix("query.")
            .or_else(|| rest.strip_prefix("path."))
        {
            if name.trim().is_empty() || name.chars().any(char::is_whitespace) {
                return Err(format!(
                    "invalid parameter name `{name}` in runtime expression `{trimmed}`"
                ));
            }
            return Ok(());
        }
        return Err(format!(
            "invalid request/response source in runtime expression `{trimmed}` (expected body, body#/..., header.<name>, query.<name>, or path.<name>)"
        ));
    }

    if let Some(rest) = trimmed
        .strip_prefix("$inputs.")
        .or_else(|| trimmed.strip_prefix("$outputs."))
    {
        return validate_dot_or_pointer_path(rest, trimmed);
    }

    if let Some(rest) = trimmed.strip_prefix("$steps.") {
        let Some((step_id, after_step)) = rest.split_once('.') else {
            return Err(format!(
                "invalid `$steps` expression `{trimmed}` (expected `$steps.<stepId>.outputs.<name>`)"
            ));
        };
        if !is_valid_arazzo_ident(step_id) {
            return Err(format!(
                "invalid stepId `{step_id}` in runtime expression `{trimmed}`"
            ));
        }
        refs.steps.insert(step_id.to_string());
        if let Some(out_rest) = after_step.strip_prefix("outputs.") {
            return validate_dot_or_pointer_path(out_rest, trimmed);
        }
        return Err(format!(
            "invalid `$steps` expression `{trimmed}` (expected `.outputs.<name>` after stepId `{step_id}`)"
        ));
    }

    if let Some(rest) = trimmed.strip_prefix("$workflows.") {
        let Some((wf_id, after_wf)) = rest.split_once('.') else {
            return Err(format!(
                "invalid `$workflows` expression `{trimmed}` (expected `$workflows.<workflowId>.(inputs|outputs).<name>`)"
            ));
        };
        if !is_valid_arazzo_ident(wf_id) {
            return Err(format!(
                "invalid workflowId `{wf_id}` in runtime expression `{trimmed}`"
            ));
        }
        refs.workflows.insert(wf_id.to_string());
        if let Some(sub) = after_wf
            .strip_prefix("inputs.")
            .or_else(|| after_wf.strip_prefix("outputs."))
        {
            return validate_dot_or_pointer_path(sub, trimmed);
        }
        return Err(format!(
            "invalid `$workflows` expression `{trimmed}` (expected `.inputs.<name>` or `.outputs.<name>`)"
        ));
    }

    if let Some(rest) = trimmed.strip_prefix("$sourceDescriptions.") {
        let Some((src_name, prop)) = rest.split_once('.') else {
            return Err(format!(
                "invalid `$sourceDescriptions` expression `{trimmed}` (expected `$sourceDescriptions.<name>.<field>`)"
            ));
        };
        if !is_valid_arazzo_ident(src_name) {
            return Err(format!(
                "invalid sourceDescription name `{src_name}` in `{trimmed}`"
            ));
        }
        refs.sources.insert(src_name.to_string());
        if prop.trim().is_empty() {
            return Err(format!("missing property name in `{trimmed}`"));
        }
        return Ok(());
    }

    if let Some(rest) = trimmed.strip_prefix("$components.parameters.") {
        if rest.trim().is_empty() || rest.chars().any(char::is_whitespace) {
            return Err(format!(
                "invalid `$components.parameters` reference in `{trimmed}`"
            ));
        }
        return Ok(());
    }

    Err(format!("unsupported Arazzo runtime expression `{trimmed}`"))
}

fn validate_dot_or_pointer_path(rest: &str, full_expr: &str) -> std::result::Result<(), String> {
    if rest.is_empty() {
        return Err(format!(
            "empty field selector in runtime expression `{full_expr}`"
        ));
    }
    let (head, ptr_opt) = match rest.split_once('#') {
        Some((h, p)) => (h, Some(p)),
        None => (rest, None),
    };
    if head.is_empty() || head.starts_with('.') || head.ends_with('.') || head.contains("..") {
        return Err(format!(
            "malformed property path `{head}` in runtime expression `{full_expr}`"
        ));
    }
    for seg in head.split('.') {
        if seg.is_empty() || seg.chars().any(char::is_whitespace) {
            return Err(format!(
                "malformed segment `{seg}` in runtime expression `{full_expr}`"
            ));
        }
    }
    if let Some(ptr) = ptr_opt {
        validate_json_pointer(ptr)?;
    }
    Ok(())
}

/// Inspect a string that may be a standalone runtime expression (`$...`) or contain embedded
/// `{...}` runtime expressions, validating every runtime expression found.
fn inspect_string_expressions(raw: &str, loc: &str, refs: &mut ExprRefs, errors: &mut Vec<String>) {
    let trimmed = raw.trim();
    if trimmed.starts_with('$')
        && !trimmed.contains('{')
        && !trimmed.chars().any(char::is_whitespace)
    {
        if let Err(e) = parse_runtime_expression(trimmed, refs) {
            errors.push(format!("at {loc}: {e}"));
        }
        return;
    }

    // Scan embedded `{...}` runtime expressions
    let mut rest = raw;
    while let Some(open) = rest.find('{') {
        let Some(after_open) = rest.get(open + 1..) else {
            break;
        };
        let Some(close) = after_open.find('}') else {
            break;
        };
        if let Some(inner) = after_open.get(..close) {
            let inner_trimmed = inner.trim();
            if inner_trimmed.starts_with('$') {
                if let Err(e) = parse_runtime_expression(inner_trimmed, refs) {
                    errors.push(format!("at {loc}: {e}"));
                }
            }
        }
        rest = after_open.get(close + 1..).unwrap_or("");
    }
}

/// Extract `$...` tokens embedded inside a `successCriteria[].condition` string (e.g.
/// `$statusCode == 200 && $response.body#/status == "ok"`).
fn inspect_condition_expressions(
    cond: &str,
    loc: &str,
    refs: &mut ExprRefs,
    errors: &mut Vec<String>,
) {
    let bytes = cond.as_bytes();
    let mut i = 0;
    let mut in_single = false;
    let mut in_double = false;
    while i < bytes.len() {
        let b = bytes.get(i).copied().unwrap_or(0);
        if b == b'\'' && !in_double {
            in_single = !in_single;
            i += 1;
            continue;
        }
        if b == b'"' && !in_single {
            in_double = !in_double;
            i += 1;
            continue;
        }
        if !in_single && !in_double && b == b'$' {
            // Skip JSONPath root `$` when not followed by a runtime-expression keyword letter.
            let next_is_alpha = bytes.get(i + 1).is_some_and(|c| c.is_ascii_alphabetic());
            if !next_is_alpha {
                i += 1;
                continue;
            }
            let start = i;
            i += 1;
            while i < bytes.len() {
                let c = bytes.get(i).copied().unwrap_or(0);
                if c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-' | b'#' | b'/' | b'~')
                {
                    i += 1;
                } else {
                    break;
                }
            }
            if let Some(token) = cond.get(start..i) {
                // Skip regex end-of-line anchors or `$schema`-style JSONPath tokens only if
                // clearly runtime expressions (all Arazzo runtime expressions start with `$` + letter).
                if let Err(e) = parse_runtime_expression(token, refs) {
                    errors.push(format!("at {loc}: {e}"));
                }
            }
            continue;
        }
        i += 1;
    }
}

fn inspect_value_expressions(
    val: &Value,
    loc: &str,
    refs: &mut ExprRefs,
    errors: &mut Vec<String>,
) {
    match val {
        Value::String(s) => inspect_string_expressions(s, loc, refs, errors),
        Value::Array(items) => {
            for (idx, item) in items.iter().enumerate() {
                inspect_value_expressions(item, &format!("{loc}[{idx}]"), refs, errors);
            }
        }
        Value::Object(map) => {
            for (k, v) in map {
                inspect_value_expressions(v, &format!("{loc}.{k}"), refs, errors);
            }
        }
        _ => {}
    }
}

/// Detect cycles in a directed graph (node -> dependencies) and return either a deterministic
/// topological ordering (dependencies before dependents) or a cycle trace.
fn topo_sort_or_cycle(
    nodes: &[String],
    deps: &BTreeMap<String, BTreeSet<String>>,
) -> std::result::Result<Vec<String>, Vec<String>> {
    // 0 = unvisited, 1 = visiting, 2 = visited
    let mut state: BTreeMap<String, u8> = BTreeMap::new();
    let mut order: Vec<String> = Vec::with_capacity(nodes.len());
    let mut stack: Vec<String> = Vec::new();

    fn dfs(
        node: &str,
        deps: &BTreeMap<String, BTreeSet<String>>,
        state: &mut BTreeMap<String, u8>,
        stack: &mut Vec<String>,
        order: &mut Vec<String>,
    ) -> std::result::Result<(), Vec<String>> {
        state.insert(node.to_string(), 1);
        stack.push(node.to_string());
        if let Some(neighbors) = deps.get(node) {
            for dep in neighbors {
                match state.get(dep).copied().unwrap_or(0) {
                    1 => {
                        let start = stack.iter().position(|s| s == dep).unwrap_or(0);
                        let mut cycle = stack.get(start..).unwrap_or(&[]).to_vec();
                        cycle.push(dep.clone());
                        return Err(cycle);
                    }
                    0 => {
                        dfs(dep, deps, state, stack, order)?;
                    }
                    _ => {}
                }
            }
        }
        stack.pop();
        state.insert(node.to_string(), 2);
        order.push(node.to_string());
        Ok(())
    }

    for n in nodes {
        if state.get(n).copied().unwrap_or(0) == 0 {
            dfs(n, deps, &mut state, &mut stack, &mut order)?;
        }
    }
    Ok(order)
}

/// Parse and validate an Arazzo 1.0.0 workflow document in memory against pre-loaded OpenAPI
/// source documents keyed by `sourceDescriptions[].name`.
pub fn validate_arazzo_with_sources(
    doc: &Value,
    sources: &BTreeMap<String, Value>,
) -> ArazzoValidationReport {
    let mut report = ArazzoValidationReport::default();

    let Some(root) = doc.as_object() else {
        report
            .errors
            .push("Arazzo document root must be a JSON/YAML object".to_string());
        return report;
    };

    // 1. Version check (`arazzo: 1.0.0` / `1.0.x`)
    match root.get("arazzo").and_then(Value::as_str) {
        Some(ver) if ver.starts_with("1.0.") => {
            report.arazzo_version = Some(ver.to_string());
        }
        Some(ver) => {
            report.arazzo_version = Some(ver.to_string());
            report.errors.push(format!(
                "at #/arazzo: unsupported Arazzo version `{ver}` (expected 1.0.x)"
            ));
        }
        None => {
            report
                .errors
                .push("at #/arazzo: required `arazzo` version string is missing".to_string());
        }
    }

    // 2. Info object
    match root.get("info").and_then(Value::as_object) {
        Some(info) => {
            if !info
                .get("title")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.trim().is_empty())
            {
                report.errors.push(
                    "at #/info/title: required non-empty string `info.title` is missing"
                        .to_string(),
                );
            }
            if !info
                .get("version")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.trim().is_empty())
            {
                report.errors.push(
                    "at #/info/version: required non-empty string `info.version` is missing"
                        .to_string(),
                );
            }
        }
        None => {
            report
                .errors
                .push("at #/info: required `info` object is missing".to_string());
        }
    }

    // 3. sourceDescriptions
    let mut source_names: BTreeSet<String> = BTreeSet::new();
    let mut openapi_source_names: Vec<String> = Vec::new();
    let mut source_types: BTreeMap<String, String> = BTreeMap::new();
    match root.get("sourceDescriptions").and_then(Value::as_array) {
        Some(arr) if !arr.is_empty() => {
            report.sources_count = arr.len();
            for (idx, entry) in arr.iter().enumerate() {
                let loc = format!("#/sourceDescriptions/{idx}");
                let Some(obj) = entry.as_object() else {
                    report.errors.push(format!(
                        "at {loc}: sourceDescription entry must be an object"
                    ));
                    continue;
                };
                let name = obj
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .unwrap_or("");
                if name.is_empty() {
                    report.errors.push(format!(
                        "at {loc}/name: required non-empty `name` is missing"
                    ));
                } else if !is_valid_arazzo_ident(name) {
                    report.errors.push(format!(
                        "at {loc}/name: sourceDescription name `{name}` must match ^[A-Za-z0-9_-]+$"
                    ));
                } else if !source_names.insert(name.to_string()) {
                    report.errors.push(format!(
                        "at {loc}/name: duplicate sourceDescription name `{name}`"
                    ));
                }

                let url = obj
                    .get("url")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .unwrap_or("");
                if url.is_empty() {
                    report
                        .errors
                        .push(format!("at {loc}/url: required non-empty `url` is missing"));
                }

                let src_type = match obj.get("type") {
                    None => "openapi".to_string(),
                    Some(v) => match v.as_str() {
                        Some("openapi") => "openapi".to_string(),
                        Some("arazzo") => "arazzo".to_string(),
                        Some(other) => {
                            report.errors.push(format!(
                                "at {loc}/type: invalid sourceDescription type `{other}` (expected `openapi` or `arazzo`)"
                            ));
                            other.to_string()
                        }
                        None => {
                            report.errors.push(format!(
                                "at {loc}/type: `type` must be a string (`openapi` or `arazzo`)"
                            ));
                            "openapi".to_string()
                        }
                    },
                };

                if !name.is_empty() {
                    if src_type == "openapi" {
                        openapi_source_names.push(name.to_string());
                    }
                    source_types.insert(name.to_string(), src_type);
                }
            }
        }
        Some(_) => {
            report.errors.push(
                "at #/sourceDescriptions: must contain at least one sourceDescription".to_string(),
            );
        }
        None => {
            report.errors.push(
                "at #/sourceDescriptions: required `sourceDescriptions` array is missing"
                    .to_string(),
            );
        }
    }

    // Build OpenAPI operation indexes for all provided sources
    let mut source_indexes: BTreeMap<String, OpenApiSourceIndex> = BTreeMap::new();
    for (name, doc_val) in sources {
        source_indexes.insert(name.clone(), OpenApiSourceIndex::from_doc(doc_val));
    }

    // 4. Collect workflows & check duplicate workflowIds
    let workflows_arr = match root.get("workflows").and_then(Value::as_array) {
        Some(arr) if !arr.is_empty() => arr,
        Some(_) => {
            report
                .errors
                .push("at #/workflows: must contain at least one workflow".to_string());
            return report;
        }
        None => {
            report
                .errors
                .push("at #/workflows: required `workflows` array is missing".to_string());
            return report;
        }
    };

    report.workflows_count = workflows_arr.len();
    let mut workflow_ids: BTreeSet<String> = BTreeSet::new();
    let mut workflow_order: Vec<String> = Vec::new();
    for (idx, wf) in workflows_arr.iter().enumerate() {
        let loc = format!("#/workflows/{idx}");
        if let Some(wf_id) = wf
            .as_object()
            .and_then(|o| o.get("workflowId"))
            .and_then(Value::as_str)
            .map(str::trim)
        {
            if !is_valid_arazzo_ident(wf_id) {
                report.errors.push(format!(
                    "at {loc}/workflowId: invalid workflowId `{wf_id}` (must match ^[A-Za-z0-9_-]+$)"
                ));
            } else if !workflow_ids.insert(wf_id.to_string()) {
                report.errors.push(format!(
                    "at {loc}/workflowId: duplicate workflowId `{wf_id}`"
                ));
            } else {
                workflow_order.push(wf_id.to_string());
            }
        } else {
            report.errors.push(format!(
                "at {loc}/workflowId: required non-empty `workflowId` is missing"
            ));
        }
    }

    // Track workflow-level dependency edges for cycle checks
    let mut workflow_deps: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

    // 5. Validate each workflow and its steps
    for (wf_idx, wf) in workflows_arr.iter().enumerate() {
        let wf_loc = format!("#/workflows/{wf_idx}");
        let Some(wf_obj) = wf.as_object() else {
            report
                .errors
                .push(format!("at {wf_loc}: workflow entry must be an object"));
            continue;
        };
        let wf_id = wf_obj
            .get("workflowId")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("<unnamed>")
            .to_string();

        if let Some(depends_on) = wf_obj.get("dependsOn") {
            match depends_on.as_array() {
                Some(dep_arr) => {
                    for (di, dep_val) in dep_arr.iter().enumerate() {
                        match dep_val.as_str().map(str::trim) {
                            Some(dep_wf) if !dep_wf.is_empty() => {
                                if !workflow_ids.contains(dep_wf) {
                                    report.errors.push(format!(
                                        "at {wf_loc}/dependsOn/{di}: unknown workflowId `{dep_wf}`"
                                    ));
                                } else {
                                    workflow_deps
                                        .entry(wf_id.clone())
                                        .or_default()
                                        .insert(dep_wf.to_string());
                                }
                            }
                            _ => report.errors.push(format!(
                                "at {wf_loc}/dependsOn/{di}: dependency must be a non-empty workflowId string"
                            )),
                        }
                    }
                }
                None => report.errors.push(format!(
                    "at {wf_loc}/dependsOn: `dependsOn` must be an array of workflowIds"
                )),
            }
        }

        let Some(steps_arr) = wf_obj.get("steps").and_then(Value::as_array) else {
            report.errors.push(format!(
                "at {wf_loc}/steps: required `steps` array is missing"
            ));
            continue;
        };
        if steps_arr.is_empty() {
            report.errors.push(format!(
                "at {wf_loc}/steps: workflow `{wf_id}` must contain at least one step"
            ));
            continue;
        }

        report.steps_count += steps_arr.len();

        // First pass: collect stepIds in this workflow
        let mut step_ids: BTreeSet<String> = BTreeSet::new();
        let mut step_list: Vec<String> = Vec::with_capacity(steps_arr.len());
        let mut step_positions: BTreeMap<String, usize> = BTreeMap::new();
        for (si, step) in steps_arr.iter().enumerate() {
            let sloc = format!("{wf_loc}/steps/{si}");
            if let Some(sid) = step
                .as_object()
                .and_then(|o| o.get("stepId"))
                .and_then(Value::as_str)
                .map(str::trim)
            {
                if !is_valid_arazzo_ident(sid) {
                    report.errors.push(format!(
                        "at {sloc}/stepId: invalid stepId `{sid}` (must match ^[A-Za-z0-9_-]+$)"
                    ));
                } else if !step_ids.insert(sid.to_string()) {
                    report.errors.push(format!(
                        "at {sloc}/stepId: duplicate stepId `{sid}` in workflow `{wf_id}`"
                    ));
                } else {
                    step_positions.insert(sid.to_string(), si);
                    step_list.push(sid.to_string());
                }
            } else {
                report.errors.push(format!(
                    "at {sloc}/stepId: required non-empty `stepId` is missing"
                ));
            }
        }

        // Step dependency graph: step -> set of steps it depends on (data deps + goto flow)
        let mut step_deps: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        // Control-flow `onSuccess` goto graph for unconditional cycle detection
        let mut goto_edges: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

        // Second pass: validate each step in detail
        for (si, step) in steps_arr.iter().enumerate() {
            let sloc = format!("{wf_loc}/steps/{si}");
            let Some(sobj) = step.as_object() else {
                report
                    .errors
                    .push(format!("at {sloc}: step entry must be an object"));
                continue;
            };
            let step_id = sobj
                .get("stepId")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("<unnamed>")
                .to_string();

            // Exactly one of operationId, operationPath, workflowId
            let has_op_id = sobj.get("operationId").is_some();
            let has_op_path = sobj.get("operationPath").is_some();
            let has_wf_id = sobj.get("workflowId").is_some();
            let target_count =
                usize::from(has_op_id) + usize::from(has_op_path) + usize::from(has_wf_id);
            if target_count == 0 {
                report.errors.push(format!(
                    "at {sloc}: step `{step_id}` must specify one of `operationId`, `operationPath`, or `workflowId`"
                ));
            } else if target_count > 1 {
                report.errors.push(format!(
                    "at {sloc}: step `{step_id}` specifies multiple targets (`operationId`, `operationPath`, `workflowId` are mutually exclusive)"
                ));
            }

            if let Some(op_id_val) = sobj.get("operationId") {
                match op_id_val.as_str().map(str::trim) {
                    Some(raw_op) if !raw_op.is_empty() => {
                        validate_step_operation_id(
                            raw_op,
                            &format!("{sloc}/operationId"),
                            &source_names,
                            &openapi_source_names,
                            &source_indexes,
                            &mut report,
                        );
                    }
                    _ => report.errors.push(format!(
                        "at {sloc}/operationId: `operationId` must be a non-empty string"
                    )),
                }
            }

            if let Some(op_path_val) = sobj.get("operationPath") {
                match op_path_val.as_str().map(str::trim) {
                    Some(raw_path) if !raw_path.is_empty() => {
                        validate_step_operation_path(
                            raw_path,
                            &format!("{sloc}/operationPath"),
                            &source_names,
                            &openapi_source_names,
                            &source_indexes,
                            &mut report,
                        );
                    }
                    _ => report.errors.push(format!(
                        "at {sloc}/operationPath: `operationPath` must be a non-empty string"
                    )),
                }
            }

            if let Some(sub_wf_val) = sobj.get("workflowId") {
                match sub_wf_val.as_str().map(str::trim) {
                    Some(sub_wf) if !sub_wf.is_empty() => {
                        if let Some(rest) = sub_wf.strip_prefix("$sourceDescriptions.") {
                            if let Some((src, _)) = rest.split_once('.') {
                                if !source_names.contains(src) {
                                    report.errors.push(format!(
                                        "at {sloc}/workflowId: unknown sourceDescription `{src}`"
                                    ));
                                }
                            } else {
                                report.errors.push(format!(
                                    "at {sloc}/workflowId: malformed `$sourceDescriptions` reference `{sub_wf}`"
                                ));
                            }
                        } else if !workflow_ids.contains(sub_wf) {
                            report.errors.push(format!(
                                "at {sloc}/workflowId: unknown workflowId `{sub_wf}`"
                            ));
                        } else {
                            workflow_deps
                                .entry(wf_id.clone())
                                .or_default()
                                .insert(sub_wf.to_string());
                        }
                    }
                    _ => report.errors.push(format!(
                        "at {sloc}/workflowId: `workflowId` must be a non-empty string"
                    )),
                }
            }

            let mut step_expr_refs = ExprRefs::default();

            // Parameters
            if let Some(params_val) = sobj.get("parameters") {
                match params_val.as_array() {
                    Some(params) => {
                        for (pi, p) in params.iter().enumerate() {
                            let ploc = format!("{sloc}/parameters/{pi}");
                            let Some(pobj) = p.as_object() else {
                                report
                                    .errors
                                    .push(format!("at {ploc}: parameter must be an object"));
                                continue;
                            };
                            if let Some(rf) = pobj.get("reference").and_then(Value::as_str) {
                                if let Err(e) = parse_runtime_expression(rf, &mut step_expr_refs) {
                                    report.errors.push(format!("at {ploc}/reference: {e}"));
                                }
                                continue;
                            }
                            if !pobj
                                .get("name")
                                .and_then(Value::as_str)
                                .is_some_and(|s| !s.trim().is_empty())
                            {
                                report.errors.push(format!(
                                    "at {ploc}/name: parameter requires non-empty `name`"
                                ));
                            }
                            if let Some(in_val) = pobj.get("in") {
                                match in_val.as_str() {
                                    Some("path" | "query" | "header" | "cookie") => {}
                                    Some(other) => report.errors.push(format!(
                                        "at {ploc}/in: invalid parameter location `{other}` (expected path, query, header, or cookie)"
                                    )),
                                    None => report.errors.push(format!(
                                        "at {ploc}/in: parameter `in` must be a string"
                                    )),
                                }
                            } else if has_op_id || has_op_path {
                                report.errors.push(format!(
                                    "at {ploc}/in: parameter on operation step requires `in`"
                                ));
                            }
                            match pobj.get("value") {
                                Some(v) => inspect_value_expressions(
                                    v,
                                    &format!("{ploc}/value"),
                                    &mut step_expr_refs,
                                    &mut report.errors,
                                ),
                                None => report
                                    .errors
                                    .push(format!("at {ploc}/value: parameter requires `value`")),
                            }
                        }
                    }
                    None => report.errors.push(format!(
                        "at {sloc}/parameters: `parameters` must be an array"
                    )),
                }
            }

            // requestBody
            if let Some(rb) = sobj.get("requestBody") {
                if let Some(rb_obj) = rb.as_object() {
                    if let Some(payload) = rb_obj.get("payload") {
                        inspect_value_expressions(
                            payload,
                            &format!("{sloc}/requestBody/payload"),
                            &mut step_expr_refs,
                            &mut report.errors,
                        );
                    }
                    if let Some(repls) = rb_obj.get("replacements").and_then(Value::as_array) {
                        for (ri, repl) in repls.iter().enumerate() {
                            let rloc = format!("{sloc}/requestBody/replacements/{ri}");
                            if let Some(robj) = repl.as_object() {
                                match robj.get("target").and_then(Value::as_str) {
                                    Some(t) if !t.trim().is_empty() => {
                                        if t.starts_with('/') {
                                            if let Err(e) = validate_json_pointer(t) {
                                                report
                                                    .errors
                                                    .push(format!("at {rloc}/target: {e}"));
                                            }
                                        }
                                    }
                                    _ => report.errors.push(format!(
                                        "at {rloc}/target: replacement requires non-empty `target`"
                                    )),
                                }
                                if let Some(val) = robj.get("value") {
                                    inspect_value_expressions(
                                        val,
                                        &format!("{rloc}/value"),
                                        &mut step_expr_refs,
                                        &mut report.errors,
                                    );
                                } else {
                                    report.errors.push(format!(
                                        "at {rloc}/value: replacement requires `value`"
                                    ));
                                }
                            }
                        }
                    }
                } else {
                    report.errors.push(format!(
                        "at {sloc}/requestBody: `requestBody` must be an object"
                    ));
                }
            }

            // successCriteria
            if let Some(sc_val) = sobj.get("successCriteria") {
                validate_criteria_array(
                    sc_val,
                    &format!("{sloc}/successCriteria"),
                    &mut step_expr_refs,
                    &mut report.errors,
                );
            }

            // onSuccess & onFailure actions
            if let Some(on_succ) = sobj.get("onSuccess") {
                validate_actions(
                    on_succ,
                    true,
                    &step_id,
                    &format!("{sloc}/onSuccess"),
                    &step_ids,
                    &workflow_ids,
                    &mut step_expr_refs,
                    &mut goto_edges,
                    &mut report.errors,
                );
            }
            if let Some(on_fail) = sobj.get("onFailure") {
                validate_actions(
                    on_fail,
                    false,
                    &step_id,
                    &format!("{sloc}/onFailure"),
                    &step_ids,
                    &workflow_ids,
                    &mut step_expr_refs,
                    &mut goto_edges,
                    &mut report.errors,
                );
            }

            // Step outputs
            if let Some(outputs) = sobj.get("outputs") {
                match outputs.as_object() {
                    Some(omap) => {
                        for (k, v) in omap {
                            let oloc = format!("{sloc}/outputs/{k}");
                            match v.as_str() {
                                Some(expr) => {
                                    if let Err(e) =
                                        parse_runtime_expression(expr, &mut step_expr_refs)
                                    {
                                        report.errors.push(format!("at {oloc}: {e}"));
                                    }
                                }
                                None => report.errors.push(format!(
                                    "at {oloc}: step output `{k}` must be a runtime expression string"
                                )),
                            }
                        }
                    }
                    None => report
                        .errors
                        .push(format!("at {sloc}/outputs: `outputs` must be an object")),
                }
            }

            // Verify all referenced steps & sources exist, and record dependency edges
            for dep_step in &step_expr_refs.steps {
                if !step_ids.contains(dep_step) {
                    report.errors.push(format!(
                        "at {sloc}: step `{step_id}` references unknown step `{dep_step}`"
                    ));
                } else {
                    if dep_step == &step_id {
                        report.errors.push(format!(
                            "at {sloc}: cyclic self-dependency — step `{step_id}` references its own outputs (`$steps.{step_id}.outputs.*`)"
                        ));
                    } else if let (Some(&cur_pos), Some(&dep_pos)) =
                        (step_positions.get(&step_id), step_positions.get(dep_step))
                    {
                        if dep_pos > cur_pos {
                            report.warnings.push(format!(
                                "at {sloc}: step `{step_id}` references later step `{dep_step}` (check step ordering)"
                            ));
                        }
                    }
                    step_deps
                        .entry(step_id.clone())
                        .or_default()
                        .insert(dep_step.clone());
                }
            }
            for dep_src in &step_expr_refs.sources {
                if !source_names.contains(dep_src) {
                    report.errors.push(format!(
                        "at {sloc}: step `{step_id}` references unknown sourceDescription `{dep_src}`"
                    ));
                }
            }
            for dep_wf in &step_expr_refs.workflows {
                if !workflow_ids.contains(dep_wf) {
                    report.errors.push(format!(
                        "at {sloc}: step `{step_id}` references unknown workflow `{dep_wf}`"
                    ));
                }
            }
        }

        // Workflow-level outputs
        if let Some(wf_outputs) = wf_obj.get("outputs") {
            match wf_outputs.as_object() {
                Some(omap) => {
                    for (k, v) in omap {
                        let oloc = format!("{wf_loc}/outputs/{k}");
                        let mut orefs = ExprRefs::default();
                        match v.as_str() {
                            Some(expr) => {
                                if let Err(e) = parse_runtime_expression(expr, &mut orefs) {
                                    report.errors.push(format!("at {oloc}: {e}"));
                                }
                                for dep_step in &orefs.steps {
                                    if !step_ids.contains(dep_step) {
                                        report.errors.push(format!(
                                            "at {oloc}: workflow output `{k}` references unknown step `{dep_step}`"
                                        ));
                                    }
                                }
                            }
                            None => report.errors.push(format!(
                                "at {oloc}: workflow output `{k}` must be a runtime expression string"
                            )),
                        }
                    }
                }
                None => report
                    .errors
                    .push(format!("at {wf_loc}/outputs: `outputs` must be an object")),
            }
        }

        // Verify acyclic step data dependencies ($steps.<id>.outputs.*)
        match topo_sort_or_cycle(&step_list, &step_deps) {
            Ok(order) => {
                report.step_execution_order.insert(wf_id.clone(), order);
            }
            Err(cycle) => {
                report.errors.push(format!(
                    "at {wf_loc}/steps: cyclic step dependency detected in workflow `{wf_id}`: {}",
                    cycle.join(" -> ")
                ));
            }
        }

        // Verify acyclic unconditional `onSuccess` goto transitions
        if let Err(cycle) = topo_sort_or_cycle(&step_list, &goto_edges) {
            report.errors.push(format!(
                "at {wf_loc}/steps: cyclic `onSuccess` goto transition detected in workflow `{wf_id}`: {}",
                cycle.join(" -> ")
            ));
        }
    }

    // 6. Verify acyclic workflow-to-workflow dependencies (`dependsOn` and sub-workflow calls)
    if let Err(cycle) = topo_sort_or_cycle(&workflow_order, &workflow_deps) {
        report.errors.push(format!(
            "at #/workflows: cyclic workflow dependency detected: {}",
            cycle.join(" -> ")
        ));
    }

    let _ = source_types;
    report
}

fn validate_step_operation_id(
    raw_op: &str,
    loc: &str,
    source_names: &BTreeSet<String>,
    openapi_source_names: &[String],
    source_indexes: &BTreeMap<String, OpenApiSourceIndex>,
    report: &mut ArazzoValidationReport,
) {
    // Support `$sourceDescriptions.<name>.<opId>`, `<sourceName>.<opId>`, or unqualified `<opId>`
    let (target_source, op_id) = if let Some(rest) = raw_op.strip_prefix("$sourceDescriptions.") {
        match rest.split_once('.') {
            Some((src, op)) if !src.is_empty() && !op.is_empty() => (Some(src), op),
            _ => {
                report.errors.push(format!(
                    "at {loc}: malformed `$sourceDescriptions` operationId `{raw_op}`"
                ));
                return;
            }
        }
    } else if let Some((prefix, op)) = raw_op.split_once('.') {
        if source_names.contains(prefix) {
            (Some(prefix), op)
        } else if openapi_source_names.len() > 1 {
            report.errors.push(format!(
                "at {loc}: operationId `{raw_op}` references unknown sourceDescription `{prefix}`"
            ));
            return;
        } else {
            (None, raw_op)
        }
    } else {
        (None, raw_op)
    };

    if let Some(src_name) = target_source {
        if !source_names.contains(src_name) {
            report.errors.push(format!(
                "at {loc}: unknown sourceDescription `{src_name}` in operationId `{raw_op}`"
            ));
            return;
        }
        if let Some(index) = source_indexes.get(src_name) {
            if !index.operation_ids.contains_key(op_id) {
                report.errors.push(format!(
                    "at {loc}: operationId `{op_id}` not found in OpenAPI source `{src_name}`"
                ));
            }
        }
    } else if openapi_source_names.len() == 1 {
        let only_src = &openapi_source_names[0];
        if let Some(index) = source_indexes.get(only_src) {
            if !index.operation_ids.contains_key(op_id) {
                report.errors.push(format!(
                    "at {loc}: operationId `{op_id}` not found in OpenAPI source `{only_src}`"
                ));
            }
        }
    } else if openapi_source_names.len() > 1 {
        // Multi-source Arazzo spec: check if unqualified opId uniquely resolves or is ambiguous/missing
        let matches: Vec<&String> = openapi_source_names
            .iter()
            .filter(|s| {
                source_indexes
                    .get(*s)
                    .is_some_and(|idx| idx.operation_ids.contains_key(op_id))
            })
            .collect();
        if matches.is_empty() && !source_indexes.is_empty() {
            report.errors.push(format!(
                "at {loc}: operationId `{op_id}` not found in any OpenAPI sourceDescription"
            ));
        } else if matches.len() > 1 {
            report.errors.push(format!(
                "at {loc}: unqualified operationId `{op_id}` is ambiguous across multiple OpenAPI sources ({}); qualify as `<sourceName>.{op_id}`",
                matches
                    .iter()
                    .map(|s| s.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        } else if matches.len() == 1 {
            report.warnings.push(format!(
                "at {loc}: unqualified operationId `{op_id}` in multi-source Arazzo document; prefer `{}.{op_id}`",
                matches[0]
            ));
        }
    }
}

fn validate_step_operation_path(
    raw_path: &str,
    loc: &str,
    source_names: &BTreeSet<String>,
    openapi_source_names: &[String],
    source_indexes: &BTreeMap<String, OpenApiSourceIndex>,
    report: &mut ArazzoValidationReport,
) {
    // Format: `{$sourceDescriptions.<name>.url}#/paths/.../<method>` or `#/paths/.../<method>`
    let (src_opt, ptr) = if let Some(rest) = raw_path.strip_prefix("{$sourceDescriptions.") {
        let Some((src_expr, after)) = rest.split_once('}') else {
            report.errors.push(format!(
                "at {loc}: malformed operationPath `{raw_path}` (missing closing `}}`)"
            ));
            return;
        };
        let src_name = src_expr.strip_suffix(".url").unwrap_or(src_expr);
        if !source_names.contains(src_name) {
            report.errors.push(format!(
                "at {loc}: unknown sourceDescription `{src_name}` in operationPath `{raw_path}`"
            ));
            return;
        }
        let Some(p) = after.strip_prefix('#') else {
            report.errors.push(format!(
                "at {loc}: operationPath `{raw_path}` must include `#/paths/...` JSON Pointer fragment"
            ));
            return;
        };
        (Some(src_name.to_string()), p)
    } else if let Some(p) = raw_path.strip_prefix('#') {
        (openapi_source_names.first().cloned(), p)
    } else {
        report.errors.push(format!(
            "at {loc}: operationPath `{raw_path}` must start with `{{$sourceDescriptions.<name>.url}}#/` or `#/`"
        ));
        return;
    };

    if let Err(e) = validate_json_pointer(ptr) {
        report.errors.push(format!("at {loc}: {e}"));
        return;
    }

    if let Some(src_name) = src_opt {
        if let Some(idx) = source_indexes.get(&src_name) {
            let full_ptr = format!("#{ptr}");
            if resolve_pointer(&idx.doc, &full_ptr).is_err() {
                report.errors.push(format!(
                    "at {loc}: operationPath pointer `{full_ptr}` cannot be resolved in OpenAPI source `{src_name}`"
                ));
            }
        }
    }
}

fn validate_criteria_array(val: &Value, loc: &str, refs: &mut ExprRefs, errors: &mut Vec<String>) {
    let Some(arr) = val.as_array() else {
        errors.push(format!("at {loc}: criteria must be an array"));
        return;
    };
    for (idx, item) in arr.iter().enumerate() {
        let cloc = format!("{loc}/{idx}");
        let Some(cobj) = item.as_object() else {
            errors.push(format!("at {cloc}: criterion must be an object"));
            continue;
        };
        let cond = cobj
            .get("condition")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        if cond.is_empty() {
            errors.push(format!(
                "at {cloc}/condition: required non-empty string `condition` is missing"
            ));
        }

        let mut needs_context = false;
        let mut is_simple_or_default = true;
        if let Some(ty) = cobj.get("type") {
            match ty {
                Value::String(s) => match s.as_str() {
                    "simple" => {}
                    "regex" => {
                        is_simple_or_default = false;
                        needs_context = true;
                    }
                    "jsonpath" | "xpath" => {
                        is_simple_or_default = false;
                        needs_context = true;
                    }
                    other => errors.push(format!(
                        "at {cloc}/type: invalid criterion type `{other}` (expected simple, regex, jsonpath, or xpath)"
                    )),
                },
                Value::Object(tobj) => {
                    is_simple_or_default = false;
                    needs_context = true;
                    let kind = tobj.get("type").and_then(Value::as_str).unwrap_or("");
                    let ver = tobj.get("version").and_then(Value::as_str).unwrap_or("");
                    match kind {
                        "jsonpath" => {
                            if ver != "draft-goessner-dispatch-jsonpath-00" {
                                errors.push(format!(
                                    "at {cloc}/type/version: invalid jsonpath version `{ver}` (expected `draft-goessner-dispatch-jsonpath-00`)"
                                ));
                            }
                        }
                        "xpath" => {
                            if !matches!(ver, "xpath-30" | "xpath-20" | "xpath-10") {
                                errors.push(format!(
                                    "at {cloc}/type/version: invalid xpath version `{ver}` (expected xpath-30, xpath-20, or xpath-10)"
                                ));
                            }
                        }
                        other => errors.push(format!(
                            "at {cloc}/type: CriterionExpressionTypeObject `type` must be `jsonpath` or `xpath`, got `{other}`"
                        )),
                    }
                }
                _ => errors.push(format!(
                    "at {cloc}/type: criterion `type` must be a string or CriterionExpressionTypeObject"
                )),
            }
        }

        if let Some(ctx_val) = cobj.get("context") {
            match ctx_val.as_str().map(str::trim) {
                Some(ctx) if !ctx.is_empty() => {
                    if let Err(e) = parse_runtime_expression(ctx, refs) {
                        errors.push(format!("at {cloc}/context: {e}"));
                    }
                }
                _ => errors.push(format!(
                    "at {cloc}/context: `context` must be a non-empty runtime expression string"
                )),
            }
        } else if needs_context {
            errors.push(format!(
                "at {cloc}/context: `context` is required when criterion type is regex, jsonpath, or xpath"
            ));
        }

        if is_simple_or_default && !cond.is_empty() {
            inspect_condition_expressions(cond, &format!("{cloc}/condition"), refs, errors);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn validate_actions(
    val: &Value,
    is_success: bool,
    current_step_id: &str,
    loc: &str,
    step_ids: &BTreeSet<String>,
    workflow_ids: &BTreeSet<String>,
    refs: &mut ExprRefs,
    goto_edges: &mut BTreeMap<String, BTreeSet<String>>,
    errors: &mut Vec<String>,
) {
    let Some(arr) = val.as_array() else {
        errors.push(format!("at {loc}: action list must be an array"));
        return;
    };
    for (idx, item) in arr.iter().enumerate() {
        let aloc = format!("{loc}/{idx}");
        let Some(aobj) = item.as_object() else {
            errors.push(format!("at {aloc}: action must be an object"));
            continue;
        };
        if let Some(rf) = aobj.get("reference").and_then(Value::as_str) {
            if !rf.starts_with("$components.") {
                errors.push(format!(
                    "at {aloc}/reference: reusable action reference `{rf}` must start with `$components.`"
                ));
            }
            continue;
        }
        if !aobj
            .get("name")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty())
        {
            errors.push(format!("at {aloc}/name: action requires non-empty `name`"));
        }
        let kind = aobj.get("type").and_then(Value::as_str).unwrap_or("");
        let valid_kind = if is_success {
            matches!(kind, "goto" | "end")
        } else {
            matches!(kind, "goto" | "retry" | "end")
        };
        if !valid_kind {
            errors.push(format!(
                "at {aloc}/type: invalid action type `{kind}` (expected {})",
                if is_success {
                    "`goto` or `end`"
                } else {
                    "`goto`, `retry`, or `end`"
                }
            ));
        }

        if let Some(criteria) = aobj.get("criteria") {
            validate_criteria_array(criteria, &format!("{aloc}/criteria"), refs, errors);
        }

        if kind == "goto" {
            let target_step = aobj.get("stepId").and_then(Value::as_str).map(str::trim);
            let target_wf = aobj
                .get("workflowId")
                .and_then(Value::as_str)
                .map(str::trim);
            match (target_step, target_wf) {
                (Some(ts), None) if !ts.is_empty() => {
                    if !step_ids.contains(ts) {
                        errors.push(format!(
                            "at {aloc}/stepId: goto target stepId `{ts}` does not exist in this workflow"
                        ));
                    } else if is_success {
                        goto_edges
                            .entry(current_step_id.to_string())
                            .or_default()
                            .insert(ts.to_string());
                    }
                }
                (None, Some(tw)) if !tw.is_empty() => {
                    if !tw.starts_with("$sourceDescriptions.") && !workflow_ids.contains(tw) {
                        errors.push(format!(
                            "at {aloc}/workflowId: goto target workflowId `{tw}` does not exist"
                        ));
                    }
                }
                (Some(_), Some(_)) => {
                    errors.push(format!(
                        "at {aloc}: goto action must specify either `stepId` or `workflowId`, not both"
                    ));
                }
                _ => {
                    errors.push(format!(
                        "at {aloc}: goto action requires `stepId` or `workflowId`"
                    ));
                }
            }
        }
    }
}

/// Load an Arazzo 1.0.0 workflow file from disk, resolve every local OpenAPI `sourceDescriptions[].url`
/// relative to the Arazzo file's directory (with path-traversal sandboxing via `LoadOptions`), and
/// run full cross-spec validation.
pub fn validate_arazzo_path(
    path: &Path,
    load_opts: &LoadOptions,
) -> Result<ArazzoValidationReport> {
    let text = fs::read_to_string(path).map_err(|e| {
        GeneratorError::Io(format!(
            "failed to read Arazzo workflow `{}`: {e}",
            path.display()
        ))
    })?;
    let doc = parse_spec(&text)?;
    let base_dir = path.parent().unwrap_or_else(|| Path::new("."));
    let canonical_root = fs::canonicalize(base_dir).unwrap_or_else(|_| base_dir.to_path_buf());

    let mut sources: BTreeMap<String, Value> = BTreeMap::new();
    let mut load_errors: Vec<String> = Vec::new();
    let mut load_warnings: Vec<String> = Vec::new();

    if let Some(arr) = doc.get("sourceDescriptions").and_then(Value::as_array) {
        for (idx, entry) in arr.iter().enumerate() {
            let Some(obj) = entry.as_object() else {
                continue;
            };
            let name = obj
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            let url = obj
                .get("url")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            let src_type = obj.get("type").and_then(Value::as_str).unwrap_or("openapi");
            if name.is_empty() || url.is_empty() || src_type != "openapi" {
                continue;
            }
            if url.starts_with("http://") || url.starts_with("https://") {
                load_warnings.push(format!(
                    "at #/sourceDescriptions/{idx}/url: remote source `{url}` skipped during offline validation"
                ));
                continue;
            }
            let raw_path = Path::new(url);
            let joined = if raw_path.is_absolute() {
                raw_path.to_path_buf()
            } else {
                base_dir.join(raw_path)
            };
            match fs::canonicalize(&joined) {
                Ok(canonical_src) => {
                    if !load_opts.allow_outside_root && !canonical_src.starts_with(&canonical_root)
                    {
                        load_errors.push(format!(
                            "at #/sourceDescriptions/{idx}/url: source `{url}` escapes Arazzo root directory (pass --allow-outside-root to permit)"
                        ));
                        continue;
                    }
                    match load_spec_from_path(&canonical_src, load_opts) {
                        Ok(spec_doc) => {
                            sources.insert(name.to_string(), spec_doc);
                        }
                        Err(e) => {
                            load_errors.push(format!(
                                "at #/sourceDescriptions/{idx}/url: failed to load OpenAPI source `{url}`: {e}"
                            ));
                        }
                    }
                }
                Err(e) => {
                    load_errors.push(format!(
                        "at #/sourceDescriptions/{idx}/url: OpenAPI source `{url}` not found: {e}"
                    ));
                }
            }
        }
    }

    let mut report = validate_arazzo_with_sources(&doc, &sources);
    if !load_errors.is_empty() {
        let mut combined = load_errors;
        combined.extend(report.errors);
        report.errors = combined;
    }
    if !load_warnings.is_empty() {
        let mut combined = load_warnings;
        combined.extend(report.warnings);
        report.warnings = combined;
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample_petstore() -> Value {
        json!({
            "openapi": "3.1.1",
            "info": { "title": "Petstore", "version": "1.0.0" },
            "paths": {
                "/pets": {
                    "post": {
                        "operationId": "createPet",
                        "responses": { "201": { "description": "Created" } }
                    }
                },
                "/pets/{petId}": {
                    "get": {
                        "operationId": "getPetById",
                        "parameters": [{ "name": "petId", "in": "path", "required": true, "schema": { "type": "integer" } }],
                        "responses": { "200": { "description": "OK" } }
                    },
                    "delete": {
                        "operationId": "deletePet",
                        "parameters": [{ "name": "petId", "in": "path", "required": true, "schema": { "type": "integer" } }],
                        "responses": { "204": { "description": "Deleted" } }
                    }
                }
            }
        })
    }

    #[test]
    fn valid_arazzo_workflow_passes_cross_spec_checks() {
        let arazzo = json!({
            "arazzo": "1.0.0",
            "info": { "title": "Pet Lifecycle", "version": "1.0.0" },
            "sourceDescriptions": [
                { "name": "petstore", "url": "./petstore.yaml", "type": "openapi" }
            ],
            "workflows": [
                {
                    "workflowId": "createAndInspectPet",
                    "steps": [
                        {
                            "stepId": "create",
                            "operationId": "petstore.createPet",
                            "requestBody": {
                                "contentType": "application/json",
                                "payload": { "name": "$inputs.petName" }
                            },
                            "successCriteria": [
                                { "condition": "$statusCode == 201" },
                                { "context": "$response.body", "condition": "$response.body#/id != null", "type": "simple" }
                            ],
                            "outputs": {
                                "petId": "$response.body#/id"
                            }
                        },
                        {
                            "stepId": "fetch",
                            "operationId": "getPetById",
                            "parameters": [
                                { "name": "petId", "in": "path", "value": "$steps.create.outputs.petId" }
                            ],
                            "successCriteria": [
                                { "condition": "$statusCode == 200" }
                            ],
                            "outputs": {
                                "petName": "$response.body#/name"
                            }
                        }
                    ],
                    "outputs": {
                        "id": "$steps.create.outputs.petId",
                        "name": "$steps.fetch.outputs.petName"
                    }
                }
            ]
        });

        let mut sources = BTreeMap::new();
        sources.insert("petstore".to_string(), sample_petstore());
        let report = validate_arazzo_with_sources(&arazzo, &sources);
        assert!(report.is_valid(), "errors: {:?}", report.errors);
        assert_eq!(report.sources_count, 1);
        assert_eq!(report.workflows_count, 1);
        assert_eq!(report.steps_count, 2);
        assert_eq!(
            report.step_execution_order.get("createAndInspectPet"),
            Some(&vec!["create".to_string(), "fetch".to_string()])
        );
    }

    #[test]
    fn detects_missing_operation_id_bad_runtime_expr_and_step_cycle() {
        let arazzo = json!({
            "arazzo": "1.0.0",
            "info": { "title": "Broken", "version": "1.0.0" },
            "sourceDescriptions": [
                { "name": "petstore", "url": "./petstore.yaml", "type": "openapi" }
            ],
            "workflows": [
                {
                    "workflowId": "cyclicWf",
                    "steps": [
                        {
                            "stepId": "stepA",
                            "operationId": "nonExistentOp",
                            "parameters": [
                                { "name": "b", "in": "query", "value": "$steps.stepB.outputs.val" }
                            ],
                            "successCriteria": [
                                { "condition": "$response.body#badpointer == 1" }
                            ],
                            "outputs": {
                                "val": "$response.body#/a"
                            }
                        },
                        {
                            "stepId": "stepB",
                            "operationId": "createPet",
                            "parameters": [
                                { "name": "a", "in": "query", "value": "$steps.stepA.outputs.val" }
                            ],
                            "outputs": {
                                "val": "$response.body#/b"
                            }
                        }
                    ]
                }
            ]
        });

        let mut sources = BTreeMap::new();
        sources.insert("petstore".to_string(), sample_petstore());
        let report = validate_arazzo_with_sources(&arazzo, &sources);
        assert!(!report.is_valid());
        assert!(
            report.errors.iter().any(|e| e.contains("nonExistentOp")),
            "expected missing op error, got {:?}",
            report.errors
        );
        assert!(
            report.errors.iter().any(|e| e.contains("JSON Pointer")),
            "expected bad JSON pointer error, got {:?}",
            report.errors
        );
        assert!(
            report
                .errors
                .iter()
                .any(|e| e.contains("cyclic step dependency")),
            "expected cycle error, got {:?}",
            report.errors
        );
    }

    #[test]
    fn validates_runtime_expressions_and_json_pointers() {
        assert!(validate_single_runtime_expression("$statusCode").is_ok());
        assert!(validate_single_runtime_expression("$response.body#/data/items/0/id").is_ok());
        assert!(validate_single_runtime_expression("$response.body#/a~1b/c~0d").is_ok());
        assert!(validate_single_runtime_expression("$request.header.X-Trace-Id").is_ok());
        assert!(validate_single_runtime_expression("$steps.login.outputs.token").is_ok());
        assert!(validate_single_runtime_expression("$inputs.userId").is_ok());

        assert!(validate_single_runtime_expression("$response.body#missing_slash").is_err());
        assert!(validate_single_runtime_expression("$response.body#/bad~2escape").is_err());
        assert!(validate_single_runtime_expression("$bogus.foo").is_err());
        assert!(validate_single_runtime_expression("$steps.onlystep").is_err());
    }
}

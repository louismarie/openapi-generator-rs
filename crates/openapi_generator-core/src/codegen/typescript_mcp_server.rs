//! `typescript-mcp-server` generator: zero-dependency TypeScript Model Context Protocol (MCP)
//! JSON-RPC 2.0 tool server generated from any OpenAPI 3.0 / 3.1 / Swagger 2.0 specification.
//!
//! Exposes every OpenAPI operation as an MCP tool with full JSON Schema `inputSchema`
//! (`properties`, `required`, path/query/header/cookie/form/body parameters, descriptions, and
//! validation constraints). Implements `initialize`, `ping`, `tools/list`, and `tools/call`
//! forwarding authenticated requests via standard `fetch` to the target REST API and returning
//! structured MCP `content: [{ type: "text", text: ... }]` results with error handling.
//!
//! Verified with `tsc --noEmit --strict` (zero ambient dependencies) and live MCP <-> HTTP
//! runtime interop tests.

use super::typescript_fetch::{api_class_name, Ts};
use super::Code;
use crate::error::Result;
use crate::ir::*;
use crate::naming::{
    comment_text, dedupe, pascal_case, starts_with_digit, ts_property_name, ts_string,
};
use crate::{GeneratedSdk, GeneratorOptions};
use serde_json::{Map, Number, Value};
use std::collections::{BTreeMap, BTreeSet};

const MCP_SERVER_RUNTIME_TS: &str = include_str!("assets/mcp_server_runtime.ts");

/// Symbols exported by `runtime.ts`, `schemas.ts`, and `server.ts`; models and API tool modules
/// must not collide with these names so `index.ts` `export *` stays unambiguous.
const MCP_SERVER_EXPORTS: &[&str] = &[
    "ALL_MCP_TOOLS",
    "BASE_PATH",
    "JsonRpcError",
    "JsonRpcId",
    "JsonRpcRequest",
    "JsonRpcResponse",
    "JsonSchema",
    "MCP_PROTOCOL_VERSION",
    "MODEL_SCHEMAS",
    "McpBasicAuth",
    "McpFetchFn",
    "McpSecuritySchemeSpec",
    "McpServer",
    "McpServerConfig",
    "McpStdioTransport",
    "McpToolCallResult",
    "McpToolContent",
    "McpToolDefinition",
    "McpToolDescriptor",
    "McpToolParamSpec",
    "SECURITY_SCHEMES",
    "createMcpServer",
    "mapValues",
    "resolveJsonSchema",
    "startMcpStdioServer",
];

pub fn generate(ir: &Ir, opts: &GeneratorOptions) -> Result<GeneratedSdk> {
    let ctx = Ts::new_with_options(ir, "../runtime", false, false, MCP_SERVER_EXPORTS);
    let mut files = BTreeMap::new();
    let banner = ctx.banner();

    files.insert(
        "runtime.ts".to_string(),
        MCP_SERVER_RUNTIME_TS
            .replace("{{BANNER}}", &banner)
            .replace("{{BASE_PATH}}", &format!("{:?}", ir.base_path)),
    );

    // Typed TypeScript model interfaces & FromJSON/ToJSON helpers
    let mut model_index = Code::new("    ");
    model_index.line("/* tslint:disable */");
    model_index.line("/* eslint-disable */");
    for (ir_name, model) in &ir.models {
        let ts_name = ctx.model_name(ir_name);
        let content = ctx.model_file(&ts_name, model);
        files.insert(format!("models/{ts_name}.ts"), content);
    }
    let mut ts_names: Vec<&String> = ctx.names.values().collect();
    ts_names.sort();
    for n in ts_names {
        model_index.line(format!("export * from './{n}';"));
    }
    if !ir.models.is_empty() {
        files.insert("models/index.ts".to_string(), model_index.finish());
    }

    // schemas.ts: JSON Schema definitions for all IR models + security schemes
    files.insert("schemas.ts".to_string(), emit_schemas_file(ir, &banner));

    // Per-tag MCP tool modules under `apis/*Tools.ts`
    let groups = ir.operations_by_tag();
    let mut used_top_symbols: BTreeSet<String> = ctx
        .names
        .values()
        .cloned()
        .chain(ctx.enum_owner.keys().cloned())
        .chain(MCP_SERVER_EXPORTS.iter().map(|s| (*s).to_string()))
        .collect();

    let mut used_tool_names: BTreeSet<String> = BTreeSet::new();
    let mut operations: BTreeMap<String, String> = BTreeMap::new();
    let mut module_exports: Vec<(String, String)> = Vec::new();

    let mut api_index = Code::new("    ");
    api_index.line("/* tslint:disable */");
    api_index.line("/* eslint-disable */");

    for (tag, ops) in &groups {
        let base_api = api_class_name(tag);
        let module_base = dedupe(&format!("{base_api}Tools"), &mut used_top_symbols);
        let export_const = dedupe(
            &format!("{}Tools", ts_property_name(&base_api)),
            &mut used_top_symbols,
        );

        let (content, op_map) =
            emit_tag_tools_file(ir, &banner, tag, &export_const, ops, &mut used_tool_names);
        for (op_id, tool_name) in op_map {
            operations.insert(op_id, tool_name);
        }
        files.insert(format!("apis/{module_base}.ts"), content);
        api_index.line(format!("export * from './{module_base}';"));
        module_exports.push((module_base, export_const));
    }
    if !groups.is_empty() {
        files.insert("apis/index.ts".to_string(), api_index.finish());
    }

    // server.ts: aggregates all tools & exposes `createMcpServer` + `startMcpStdioServer`
    files.insert(
        "server.ts".to_string(),
        emit_server_file(ir, &banner, &module_exports),
    );

    // index.ts
    let mut index = Code::new("    ");
    index.line("/* tslint:disable */");
    index.line("/* eslint-disable */");
    index.line("export * from './runtime';");
    index.line("export * from './schemas';");
    index.line("export * from './server';");
    if !groups.is_empty() {
        index.line("export * from './apis/index';");
    }
    if !ir.models.is_empty() {
        index.line("export * from './models/index';");
    }
    files.insert("index.ts".to_string(), index.finish());

    files.insert("package.json".to_string(), package_json(ir, opts));
    files.insert("tsconfig.json".to_string(), tsconfig_json());
    files.insert(
        "README.md".to_string(),
        readme_file(ir, &operations, &ctx.names),
    );

    Ok(GeneratedSdk {
        target: "typescript-mcp-server".to_string(),
        files,
        models: ctx.names.clone(),
        operations,
        warnings: Vec::new(),
    })
}

/// Sanitize an OpenAPI `operationId` into a valid MCP tool name matching `^[a-zA-Z0-9_-]{1,64}$`.
pub(crate) fn mcp_tool_name(operation_id: &str, used: &mut BTreeSet<String>) -> String {
    let mut clean = String::with_capacity(operation_id.len());
    let mut prev_sep = false;
    for ch in operation_id.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            clean.push(ch);
            prev_sep = false;
        } else if !prev_sep && !clean.is_empty() {
            clean.push('_');
            prev_sep = true;
        }
    }
    while clean.ends_with('_') || clean.ends_with('-') {
        clean.pop();
    }
    if clean.is_empty() {
        clean = "tool_operation".to_string();
    } else if starts_with_digit(&clean) || clean.starts_with('-') {
        clean = format!("op_{clean}");
    }
    if clean.len() > 56 {
        clean.truncate(56);
        while clean.ends_with('_') || clean.ends_with('-') {
            clean.pop();
        }
        if clean.is_empty() {
            clean = "tool_operation".to_string();
        }
    }
    dedupe(&clean, used)
}

fn emit_schemas_file(ir: &Ir, banner: &str) -> String {
    let mut c = Code::new("    ");
    c.line("/* tslint:disable */");
    c.line("/* eslint-disable */");
    c.line("/**");
    c.raw(banner);
    c.line("");
    c.line(" */");
    c.blank();
    c.line("import type { JsonSchema, McpSecuritySchemeSpec } from './runtime';");
    c.blank();

    let mut model_map = Map::new();
    for (ir_name, model) in &ir.models {
        model_map.insert(ir_name.clone(), model_to_json_schema(model));
    }
    let models_json =
        serde_json::to_string_pretty(&Value::Object(model_map)).unwrap_or_else(|_| "{}".into());
    c.line("export const MODEL_SCHEMAS: Record<string, JsonSchema> = ");
    c.raw(&models_json);
    c.line(";");
    c.blank();

    let mut sec_map = Map::new();
    for (name, scheme) in &ir.security_schemes {
        let mut entry = Map::new();
        match scheme {
            SecurityScheme::Bearer { .. } => {
                entry.insert("type".to_string(), Value::String("bearer".to_string()));
            }
            SecurityScheme::Basic => {
                entry.insert("type".to_string(), Value::String("basic".to_string()));
            }
            SecurityScheme::ApiKey {
                name: wire_name,
                location,
            } => {
                entry.insert("type".to_string(), Value::String("apiKey".to_string()));
                entry.insert("name".to_string(), Value::String(wire_name.clone()));
                let loc = match location {
                    ParamLocation::Query => "query",
                    ParamLocation::Cookie => "cookie",
                    _ => "header",
                };
                entry.insert("in".to_string(), Value::String(loc.to_string()));
            }
            SecurityScheme::OAuth2 => {
                entry.insert("type".to_string(), Value::String("oauth2".to_string()));
            }
            SecurityScheme::OpenIdConnect => {
                entry.insert(
                    "type".to_string(),
                    Value::String("openIdConnect".to_string()),
                );
            }
        }
        sec_map.insert(name.clone(), Value::Object(entry));
    }
    let sec_json =
        serde_json::to_string_pretty(&Value::Object(sec_map)).unwrap_or_else(|_| "{}".into());
    c.line("export const SECURITY_SCHEMES: Record<string, McpSecuritySchemeSpec> = ");
    c.raw(&sec_json);
    c.line(";");

    c.finish()
}

fn emit_tag_tools_file(
    _ir: &Ir,
    banner: &str,
    tag: &str,
    export_const: &str,
    ops: &[&Operation],
    used_tool_names: &mut BTreeSet<String>,
) -> (String, Vec<(String, String)>) {
    let mut c = Code::new("    ");
    c.line("/* tslint:disable */");
    c.line("/* eslint-disable */");
    c.line("/**");
    c.raw(banner);
    c.line("");
    c.line(" */");
    c.blank();
    c.line("import type { McpToolDefinition } from '../runtime';");
    c.blank();
    c.line(format!(
        "/** MCP tool definitions for tag `{}`. */",
        comment_text(tag)
    ));

    let mut op_map = Vec::with_capacity(ops.len());
    let mut tool_values = Vec::with_capacity(ops.len());

    for op in ops {
        let tool_name = mcp_tool_name(&op.operation_id, used_tool_names);
        op_map.push((op.operation_id.clone(), tool_name.clone()));
        tool_values.push(operation_to_tool_json(op, &tool_name));
    }

    let tools_json =
        serde_json::to_string_pretty(&Value::Array(tool_values)).unwrap_or_else(|_| "[]".into());
    c.line(format!(
        "export const {export_const}: ReadonlyArray<McpToolDefinition> = "
    ));
    c.raw(&tools_json);
    c.line(";");

    (c.finish(), op_map)
}

pub(crate) fn operation_to_tool_json(op: &Operation, tool_name: &str) -> Value {
    let mut used_args = BTreeSet::new();
    let mut schema_props = Map::new();
    let mut required_args: Vec<Value> = Vec::new();
    let mut param_specs: Vec<Value> = Vec::new();

    for p in &op.params {
        let arg_name = dedupe(&ts_property_name(&p.name), &mut used_args);
        let mut p_schema = typeref_to_json_schema(&p.ty);
        let desc = match &p.description {
            Some(d) if !d.trim().is_empty() => {
                format!("{} ({} parameter)", d.trim(), p.location.as_str())
            }
            _ => format!("{} parameter '{}'", p.location.as_str(), p.name),
        };
        if let Value::Object(ref mut obj) = p_schema {
            obj.insert("description".to_string(), Value::String(desc));
        }
        schema_props.insert(arg_name.clone(), p_schema);
        if p.required {
            required_args.push(Value::String(arg_name.clone()));
        }

        let mut spec = Map::new();
        spec.insert("argName".to_string(), Value::String(arg_name));
        spec.insert("wireName".to_string(), Value::String(p.name.clone()));
        spec.insert(
            "location".to_string(),
            Value::String(p.location.as_str().to_string()),
        );
        spec.insert("required".to_string(), Value::Bool(p.required));
        spec.insert("explode".to_string(), Value::Bool(p.explode));
        if let Some(delim) = p.delimiter() {
            spec.insert("delimiter".to_string(), Value::String(delim.to_string()));
        }
        param_specs.push(Value::Object(spec));
    }

    let mut body_kind_str: Option<&'static str> = None;
    let mut content_type_str: Option<String> = None;

    if let Some(b) = &op.body {
        content_type_str = Some(b.content_type.clone());
        match b.kind {
            BodyKind::Multipart | BodyKind::FormUrlEncoded => {
                body_kind_str = Some(if b.kind == BodyKind::Multipart {
                    "multipart"
                } else {
                    "form"
                });
                for f in &b.form_fields {
                    let arg_name = dedupe(&ts_property_name(&f.name), &mut used_args);
                    let mut f_schema = typeref_to_json_schema(&f.ty);
                    let desc = match &f.description {
                        Some(d) if !d.trim().is_empty() => {
                            format!("{} (form field)", d.trim())
                        }
                        _ => format!("form field '{}'", f.name),
                    };
                    if let Value::Object(ref mut obj) = f_schema {
                        obj.insert("description".to_string(), Value::String(desc));
                    }
                    schema_props.insert(arg_name.clone(), f_schema);
                    if f.required {
                        required_args.push(Value::String(arg_name.clone()));
                    }

                    let mut spec = Map::new();
                    spec.insert("argName".to_string(), Value::String(arg_name));
                    spec.insert("wireName".to_string(), Value::String(f.name.clone()));
                    spec.insert("location".to_string(), Value::String("form".to_string()));
                    spec.insert("required".to_string(), Value::Bool(f.required));
                    if f.is_file {
                        spec.insert("isFile".to_string(), Value::Bool(true));
                    }
                    param_specs.push(Value::Object(spec));
                }
            }
            BodyKind::Json | BodyKind::Binary | BodyKind::Text => {
                body_kind_str = Some(match b.kind {
                    BodyKind::Json => "json",
                    BodyKind::Binary => "binary",
                    BodyKind::Text => "text",
                    BodyKind::Multipart | BodyKind::FormUrlEncoded => "form",
                });
                let base_name = if b.param_name.is_empty() {
                    "body"
                } else {
                    &b.param_name
                };
                let arg_name = dedupe(&ts_property_name(base_name), &mut used_args);
                let ty = b.ty.clone().unwrap_or_else(TypeRef::any);
                let mut b_schema = typeref_to_json_schema(&ty);
                let desc = match &b.description {
                    Some(d) if !d.trim().is_empty() => d.trim().to_string(),
                    _ => format!("Request body ({})", b.content_type),
                };
                if let Value::Object(ref mut obj) = b_schema {
                    obj.insert("description".to_string(), Value::String(desc));
                }
                schema_props.insert(arg_name.clone(), b_schema);
                if b.required {
                    required_args.push(Value::String(arg_name.clone()));
                }

                let mut spec = Map::new();
                spec.insert("argName".to_string(), Value::String(arg_name));
                spec.insert("wireName".to_string(), Value::String(base_name.to_string()));
                spec.insert("location".to_string(), Value::String("body".to_string()));
                spec.insert("required".to_string(), Value::Bool(b.required));
                param_specs.push(Value::Object(spec));
            }
        }
    }

    let mut input_schema = Map::new();
    input_schema.insert("type".to_string(), Value::String("object".to_string()));
    input_schema.insert("properties".to_string(), Value::Object(schema_props));
    if !required_args.is_empty() {
        input_schema.insert("required".to_string(), Value::Array(required_args));
    }
    input_schema.insert("additionalProperties".to_string(), Value::Bool(false));

    let description = build_tool_description(op);
    let response_kind = match op.success.as_ref().map(|s| s.kind) {
        Some(ResponseKind::Json) => "json",
        Some(ResponseKind::Binary) => "binary",
        Some(ResponseKind::Text) => "text",
        Some(ResponseKind::Empty) | None => "empty",
    };

    let mut tool = Map::new();
    tool.insert("name".to_string(), Value::String(tool_name.to_string()));
    tool.insert(
        "operationId".to_string(),
        Value::String(op.operation_id.clone()),
    );
    tool.insert("method".to_string(), Value::String(op.method.clone()));
    tool.insert("path".to_string(), Value::String(route_path(op)));
    tool.insert("description".to_string(), Value::String(description));
    tool.insert("inputSchema".to_string(), Value::Object(input_schema));
    tool.insert("params".to_string(), Value::Array(param_specs));
    if let Some(ct) = content_type_str {
        tool.insert("contentType".to_string(), Value::String(ct));
    }
    if let Some(bk) = body_kind_str {
        tool.insert("bodyKind".to_string(), Value::String(bk.to_string()));
    }
    tool.insert(
        "responseKind".to_string(),
        Value::String(response_kind.to_string()),
    );
    tool.insert(
        "security".to_string(),
        Value::Array(op.security.iter().cloned().map(Value::String).collect()),
    );
    if op.deprecated {
        tool.insert("deprecated".to_string(), Value::Bool(true));
    }
    Value::Object(tool)
}

fn route_path(op: &Operation) -> String {
    let mut p = op.path.trim().to_string();
    if !p.starts_with('/') {
        p.insert(0, '/');
    }
    if op.is_webhook && !p.starts_with("/webhooks/") && p != "/webhooks" {
        format!("/webhooks{p}")
    } else {
        p
    }
}

fn build_tool_description(op: &Operation) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(s) = &op.summary {
        let t = s.trim();
        if !t.is_empty() {
            parts.push(t.to_string());
        }
    }
    if let Some(d) = &op.description {
        let t = d.trim();
        if !t.is_empty() && parts.first().map(String::as_str) != Some(t) {
            parts.push(t.to_string());
        }
    }
    if parts.is_empty() {
        format!("{} {}", op.method, op.path)
    } else {
        format!("{} ({} {})", parts.join(" — "), op.method, op.path)
    }
}

pub(crate) fn model_to_json_schema(model: &Model) -> Value {
    let mut obj = Map::new();
    if let Some(d) = &model.description {
        let trimmed = d.trim();
        if !trimmed.is_empty() {
            obj.insert(
                "description".to_string(),
                Value::String(trimmed.to_string()),
            );
        }
    }
    match &model.kind {
        ModelKind::Object(o) => {
            obj.insert("type".to_string(), Value::String("object".to_string()));
            let mut props = Map::new();
            let mut req = Vec::new();
            for p in &o.properties {
                let mut p_val = typeref_to_json_schema(&p.ty);
                if let Some(desc) = &p.description {
                    let trimmed = desc.trim();
                    if !trimmed.is_empty() {
                        if let Value::Object(ref mut pm) = p_val {
                            pm.insert(
                                "description".to_string(),
                                Value::String(trimmed.to_string()),
                            );
                        }
                    }
                }
                props.insert(p.name.clone(), p_val);
                if p.required {
                    req.push(Value::String(p.name.clone()));
                }
            }
            if !props.is_empty() {
                obj.insert("properties".to_string(), Value::Object(props));
            }
            if !req.is_empty() {
                obj.insert("required".to_string(), Value::Array(req));
            }
            if let Some(ap) = &o.additional_properties {
                obj.insert(
                    "additionalProperties".to_string(),
                    typeref_to_json_schema(ap),
                );
            }
        }
        ModelKind::Enum(e) => {
            let base = enum_base_type(e.base);
            obj.insert("type".to_string(), Value::String(base.to_string()));
            obj.insert(
                "enum".to_string(),
                Value::Array(e.values.iter().map(enum_literal_to_json).collect()),
            );
        }
        ModelKind::Union(u) => {
            let key = match u.kind {
                UnionKind::OneOf => "oneOf",
                UnionKind::AnyOf => "anyOf",
            };
            obj.insert(
                key.to_string(),
                Value::Array(u.variants.iter().map(typeref_to_json_schema).collect()),
            );
        }
    }
    Value::Object(obj)
}

fn typeref_to_json_schema(t: &TypeRef) -> Value {
    let mut obj = Map::new();
    match &t.kind {
        TypeKind::String => {
            obj.insert("type".to_string(), Value::String("string".to_string()));
        }
        TypeKind::Integer => {
            obj.insert("type".to_string(), Value::String("integer".to_string()));
            obj.insert("format".to_string(), Value::String("int32".to_string()));
        }
        TypeKind::Long => {
            obj.insert("type".to_string(), Value::String("integer".to_string()));
            obj.insert("format".to_string(), Value::String("int64".to_string()));
        }
        TypeKind::Float => {
            obj.insert("type".to_string(), Value::String("number".to_string()));
            obj.insert("format".to_string(), Value::String("float".to_string()));
        }
        TypeKind::Double => {
            obj.insert("type".to_string(), Value::String("number".to_string()));
            obj.insert("format".to_string(), Value::String("double".to_string()));
        }
        TypeKind::Number => {
            obj.insert("type".to_string(), Value::String("number".to_string()));
        }
        TypeKind::Boolean => {
            obj.insert("type".to_string(), Value::String("boolean".to_string()));
        }
        TypeKind::Date => {
            obj.insert("type".to_string(), Value::String("string".to_string()));
            obj.insert("format".to_string(), Value::String("date".to_string()));
        }
        TypeKind::DateTime => {
            obj.insert("type".to_string(), Value::String("string".to_string()));
            obj.insert("format".to_string(), Value::String("date-time".to_string()));
        }
        TypeKind::Uuid => {
            obj.insert("type".to_string(), Value::String("string".to_string()));
            obj.insert("format".to_string(), Value::String("uuid".to_string()));
        }
        TypeKind::Decimal => {
            obj.insert("type".to_string(), Value::String("string".to_string()));
            obj.insert("format".to_string(), Value::String("decimal".to_string()));
        }
        TypeKind::Binary => {
            obj.insert("type".to_string(), Value::String("string".to_string()));
            obj.insert("format".to_string(), Value::String("binary".to_string()));
        }
        TypeKind::Any => {}
        TypeKind::FreeFormObject => {
            obj.insert("type".to_string(), Value::String("object".to_string()));
            obj.insert("additionalProperties".to_string(), Value::Bool(true));
        }
        TypeKind::Array(inner) => {
            obj.insert("type".to_string(), Value::String("array".to_string()));
            obj.insert("items".to_string(), typeref_to_json_schema(inner));
        }
        TypeKind::Tuple(items) => {
            obj.insert("type".to_string(), Value::String("array".to_string()));
            obj.insert(
                "prefixItems".to_string(),
                Value::Array(items.iter().map(typeref_to_json_schema).collect()),
            );
        }
        TypeKind::Map(inner) => {
            obj.insert("type".to_string(), Value::String("object".to_string()));
            obj.insert(
                "additionalProperties".to_string(),
                typeref_to_json_schema(inner),
            );
        }
        TypeKind::Model(name) => {
            obj.insert(
                "$ref".to_string(),
                Value::String(format!("#/models/{name}")),
            );
        }
        TypeKind::Enum(e) => {
            obj.insert(
                "type".to_string(),
                Value::String(enum_base_type(e.values.base).to_string()),
            );
            obj.insert(
                "enum".to_string(),
                Value::Array(e.values.values.iter().map(enum_literal_to_json).collect()),
            );
        }
        TypeKind::Const(lit) => {
            obj.insert("const".to_string(), enum_literal_to_json(lit));
        }
    }

    if t.nullable {
        obj.insert("nullable".to_string(), Value::Bool(true));
    }

    if let Some(cs) = t.constraints_ref() {
        if let Some(v) = cs.min_length {
            obj.insert("minLength".to_string(), Value::Number(Number::from(v)));
        }
        if let Some(v) = cs.max_length {
            obj.insert("maxLength".to_string(), Value::Number(Number::from(v)));
        }
        if let Some(ref pat) = cs.pattern {
            obj.insert("pattern".to_string(), Value::String(pat.clone()));
        }
        if let Some(ref v) = cs.minimum {
            if let Some(num) = parse_json_number(v) {
                obj.insert("minimum".to_string(), Value::Number(num));
            }
        }
        if let Some(ref v) = cs.maximum {
            if let Some(num) = parse_json_number(v) {
                obj.insert("maximum".to_string(), Value::Number(num));
            }
        }
        if let Some(ref v) = cs.exclusive_minimum {
            if let Some(num) = parse_json_number(v) {
                obj.insert("exclusiveMinimum".to_string(), Value::Number(num));
            }
        }
        if let Some(ref v) = cs.exclusive_maximum {
            if let Some(num) = parse_json_number(v) {
                obj.insert("exclusiveMaximum".to_string(), Value::Number(num));
            }
        }
        if let Some(v) = cs.min_items {
            obj.insert("minItems".to_string(), Value::Number(Number::from(v)));
        }
        if let Some(v) = cs.max_items {
            obj.insert("maxItems".to_string(), Value::Number(Number::from(v)));
        }
        if cs.unique_items {
            obj.insert("uniqueItems".to_string(), Value::Bool(true));
        }
        if let Some(ref fmt) = cs.format {
            if !obj.contains_key("format") {
                obj.insert("format".to_string(), Value::String(fmt.clone()));
            }
        }
    }

    Value::Object(obj)
}

fn enum_base_type(base: EnumBase) -> &'static str {
    match base {
        EnumBase::String => "string",
        EnumBase::Integer => "integer",
        EnumBase::Number => "number",
        EnumBase::Boolean => "boolean",
    }
}

fn enum_literal_to_json(lit: &EnumLiteral) -> Value {
    match lit {
        EnumLiteral::Str(s) => Value::String(s.clone()),
        EnumLiteral::Int(i) => Value::Number(Number::from(*i)),
        EnumLiteral::Num(n) => parse_json_number(n)
            .map(Value::Number)
            .unwrap_or_else(|| Value::String(n.clone())),
        EnumLiteral::Bool(b) => Value::Bool(*b),
    }
}

fn parse_json_number(raw: &str) -> Option<Number> {
    if let Ok(i) = raw.parse::<i64>() {
        return Some(Number::from(i));
    }
    if let Ok(f) = raw.parse::<f64>() {
        if f.is_finite() {
            return Number::from_f64(f);
        }
    }
    None
}

fn emit_server_file(ir: &Ir, banner: &str, module_exports: &[(String, String)]) -> String {
    let mut c = Code::new("    ");
    c.line("/* tslint:disable */");
    c.line("/* eslint-disable */");
    c.line("/**");
    c.raw(banner);
    c.line("");
    c.line(" */");
    c.blank();
    c.line("import { McpServer } from './runtime';");
    c.line("import type { McpServerConfig, McpToolDefinition } from './runtime';");
    c.line("import { MODEL_SCHEMAS, SECURITY_SCHEMES } from './schemas';");
    for (mod_file, export_const) in module_exports {
        c.line(format!(
            "import {{ {export_const} }} from './apis/{mod_file}';"
        ));
    }
    c.blank();

    if module_exports.is_empty() {
        c.line("export const ALL_MCP_TOOLS: ReadonlyArray<McpToolDefinition> = [];");
    } else {
        c.line("export const ALL_MCP_TOOLS: ReadonlyArray<McpToolDefinition> = [");
        c.indent();
        for (_, export_const) in module_exports {
            c.line(format!("...{export_const},"));
        }
        c.dedent();
        c.line("];");
    }
    c.blank();

    let default_name = sanitize_server_name(&ir.title);
    c.line("/** Creates a configured Model Context Protocol (MCP) JSON-RPC 2.0 tool server. */");
    c.line("export function createMcpServer(config: McpServerConfig = {}): McpServer {");
    c.indent();
    c.line("return new McpServer(ALL_MCP_TOOLS, MODEL_SCHEMAS, SECURITY_SCHEMES, {");
    c.indent();
    c.line(format!("serverName: {},", ts_string(&default_name)));
    c.line(format!("serverVersion: {},", ts_string(&ir.version)));
    c.line("...config,");
    c.dedent();
    c.line("});");
    c.dedent();
    c.line("}");
    c.blank();

    c.line("/** Creates an MCP server and attaches it to newline-delimited JSON-RPC 2.0 stdio. */");
    c.line("export function startMcpStdioServer(config: McpServerConfig = {}): McpServer {");
    c.indent();
    c.line("const server = createMcpServer(config);");
    c.line("server.startStdio();");
    c.line("return server;");
    c.dedent();
    c.line("}");

    c.finish()
}

fn sanitize_server_name(title: &str) -> String {
    let p = pascal_case(title);
    if p.is_empty() {
        "openapi-mcp-server".to_string()
    } else {
        let mut out = String::new();
        for (i, ch) in p.chars().enumerate() {
            if ch.is_ascii_uppercase() && i > 0 {
                out.push('-');
            }
            out.push(ch.to_ascii_lowercase());
        }
        format!("{out}-mcp")
    }
}

fn package_json(ir: &Ir, opts: &GeneratorOptions) -> String {
    let raw_pkg = opts
        .package_name
        .as_deref()
        .or_else(|| opts.get("npmName"))
        .or_else(|| opts.get("packageName"))
        .unwrap_or("openapi-mcp-server");
    let pkg_name: String = raw_pkg
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/' | '@') {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let pkg_name = if pkg_name.is_empty() {
        "openapi-mcp-server".to_string()
    } else {
        pkg_name
    };
    let version = if ir.version.trim().is_empty() {
        "1.0.0"
    } else {
        ir.version.trim()
    };
    let obj = serde_json::json!({
        "name": pkg_name,
        "version": version,
        "description": format!("{} — Zero-dependency TypeScript MCP JSON-RPC 2.0 Tool Server", ir.title),
        "main": "dist/index.js",
        "types": "dist/index.d.ts",
        "scripts": {
            "build": "tsc",
            "typecheck": "tsc --noEmit --strict"
        },
        "engines": {
            "node": ">=18.0.0"
        },
        "keywords": ["openapi", "mcp", "model-context-protocol", "json-rpc", "typescript"]
    });
    serde_json::to_string_pretty(&obj).unwrap_or_else(|_| "{}".to_string()) + "\n"
}

fn tsconfig_json() -> String {
    let obj = serde_json::json!({
        "compilerOptions": {
            "target": "ES2022",
            "module": "ESNext",
            "moduleResolution": "bundler",
            "lib": ["ES2022", "DOM"],
            "strict": true,
            "esModuleInterop": true,
            "declaration": true,
            "outDir": "dist",
            "skipLibCheck": true
        },
        "include": ["**/*.ts"],
        "exclude": ["dist", "node_modules"]
    });
    serde_json::to_string_pretty(&obj).unwrap_or_else(|_| "{}".to_string()) + "\n"
}

fn readme_file(
    ir: &Ir,
    operations: &BTreeMap<String, String>,
    models: &BTreeMap<String, String>,
) -> String {
    let mut s = format!(
        "# {} — TypeScript MCP JSON-RPC 2.0 Tool Server\n\nGenerated by [openapi-generator-rs](https://github.com/louismarie/openapi-generator-rs) from OpenAPI document version `{}`.\n\n",
        ir.title, ir.version
    );
    s.push_str("Zero runtime dependencies. Exposes every OpenAPI operation as a Model Context Protocol (MCP) JSON-RPC 2.0 tool (`initialize`, `tools/list`, `tools/call`) forwarding authenticated `fetch` calls to the target REST API.\n\n");
    s.push_str("```ts\nimport { createMcpServer } from './index';\n\n");
    s.push_str(&format!(
        "const mcp = createMcpServer({{\n    baseUrl: {},\n    bearerToken: process.env.API_TOKEN,\n}});\n\n",
        ts_string(&ir.base_path)
    ));
    s.push_str(
        "const init = await mcp.handleRequest({ jsonrpc: '2.0', id: 1, method: 'initialize' });\n",
    );
    s.push_str(
        "const tools = await mcp.handleRequest({ jsonrpc: '2.0', id: 2, method: 'tools/list' });\n",
    );
    if let Some((_, first_tool)) = operations.iter().next() {
        s.push_str(&format!(
            "const res = await mcp.handleRequest({{ jsonrpc: '2.0', id: 3, method: 'tools/call', params: {{ name: {}, arguments: {{}} }} }});\n",
            ts_string(first_tool)
        ));
    }
    s.push_str("```\n\n## MCP Tools\n\n");
    for (op_id, tool_name) in operations {
        s.push_str(&format!("- `{tool_name}` (operationId: `{op_id}`)\n"));
    }
    if !models.is_empty() {
        s.push_str("\n## Models\n\n");
        for sym in models.values() {
            s.push_str(&format!("- `{sym}`\n"));
        }
    }
    s
}

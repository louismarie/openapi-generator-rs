//! `rust-mcp-server` generator: standalone, zero-extra-dependency Rust Model Context Protocol
//! (MCP) JSON-RPC 2.0 STDIO server crate for any OpenAPI 3.0 / 3.1 / Swagger 2.0 specification.
//!
//! Uses ONLY `serde`, `serde_json`, and the Rust standard library (`std::net::TcpStream` HTTP/1.1
//! transport + newline-delimited stdin/stdout JSON-RPC 2.0 loop) — compiles 100% offline with
//! `cargo check --offline -D warnings` and `#![forbid(unsafe_code)]`.
//!
//! Maps every OpenAPI operation to a strongly typed MCP tool with full resolved JSON Schema
//! `inputSchema`, implementing `initialize`, `ping`, `tools/list`, and `tools/call` forwarding
//! authenticated HTTP requests live to `--base-url`.

use super::rust_client::{api_mod_name, rs_mod_name, sanitize_semver, Rs};
use super::typescript_mcp_server::{mcp_tool_name, model_to_json_schema, operation_to_tool_json};
use super::Code;
use crate::error::Result;
use crate::ir::*;
use crate::naming::{comment_text, dedupe, snake_case, starts_with_digit};
use crate::{GeneratedSdk, GeneratorOptions};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

const HTTP_RS: &str = include_str!("assets/rust_cli_http.rs");
const MCP_RUNTIME_RS: &str = include_str!("assets/rust_mcp_runtime.rs");

const RUST_KEYWORDS: &[&str] = &[
    "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern",
    "false", "fn", "for", "gen", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut",
    "pub", "ref", "return", "self", "Self", "static", "struct", "super", "trait", "true", "type",
    "unsafe", "use", "where", "while", "abstract", "become", "box", "do", "final", "macro",
    "override", "priv", "try", "typeof", "unsized", "virtual", "yield",
];

fn rs_lit(s: &str) -> String {
    format!("{s:?}")
}

fn package_name(opts: &GeneratorOptions) -> String {
    let raw = opts
        .package_name
        .as_deref()
        .or_else(|| opts.get("packageName"))
        .unwrap_or("openapi_mcp_server");
    let mut name = snake_case(raw);
    if name.is_empty() {
        name = "openapi_mcp_server".to_string();
    }
    if starts_with_digit(&name) || RUST_KEYWORDS.contains(&name.as_str()) {
        name = format!("mcp_{name}");
    }
    name
}

pub fn generate(ir: &Ir, opts: &GeneratorOptions) -> Result<GeneratedSdk> {
    let pkg = package_name(opts);
    let rs = Rs::new(ir, &pkg, false);
    let mut files = BTreeMap::new();

    files.insert("Cargo.toml".to_string(), cargo_toml(ir, &pkg));

    // Models (shared typed Rust wire models)
    let mut models_mod = Code::new("    ");
    rs.doc_header(&mut models_mod);
    let mut used_model_mods = BTreeSet::new();
    used_model_mods.insert("mod".to_string());
    let mut model_mod_names: BTreeMap<String, String> = BTreeMap::new();
    for ir_name in ir.models.keys() {
        let sym = rs.model_name(ir_name);
        let mname = dedupe(&rs_mod_name(&sym), &mut used_model_mods);
        model_mod_names.insert(ir_name.clone(), mname);
    }

    for (ir_name, model) in &ir.models {
        let sym = rs.model_name(ir_name);
        let mname = model_mod_names
            .get(ir_name)
            .cloned()
            .unwrap_or_else(|| rs_mod_name(&sym));
        let content = rs.model_file(&sym, model);
        files.insert(format!("src/models/{mname}.rs"), content);
        models_mod.line(format!("pub mod {mname};"));
        models_mod.line(format!("pub use self::{mname}::{sym};"));
        for (owner, rs_ename, _) in rs.enum_owner.values() {
            if owner == ir_name {
                models_mod.line(format!("pub use self::{mname}::{rs_ename};"));
            }
        }
    }
    files.insert("src/models/mod.rs".to_string(), models_mod.finish());

    // Zero-extra-dependency HTTP/1.1 transport & MCP JSON-RPC 2.0 STDIO runtime
    files.insert("src/http.rs".to_string(), HTTP_RS.to_string());
    files.insert("src/mcp.rs".to_string(), MCP_RUNTIME_RS.to_string());

    // Model JSON Schemas + Security Schemes registry
    files.insert("src/schemas.rs".to_string(), emit_schemas_file(ir, &rs));

    // Per-tag MCP tool modules under `src/apis/`
    let groups = ir.operations_by_tag();
    let mut used_api_mods = BTreeSet::new();
    used_api_mods.insert("mod".to_string());
    let mut used_tool_names = BTreeSet::new();
    let mut operations = BTreeMap::new();
    let mut tag_mods: Vec<String> = Vec::new();

    let mut apis_mod = Code::new("    ");
    rs.doc_header(&mut apis_mod);

    for (tag, ops) in &groups {
        let mod_name = dedupe(&api_mod_name(tag), &mut used_api_mods);
        let (api_src, op_map) = emit_tag_tools_file(&rs, tag, ops, &mut used_tool_names);
        for (op_id, tool_name) in op_map {
            operations.insert(op_id, tool_name);
        }
        files.insert(format!("src/apis/{mod_name}.rs"), api_src);
        apis_mod.line(format!("pub mod {mod_name};"));
        tag_mods.push(mod_name);
    }
    files.insert("src/apis/mod.rs".to_string(), apis_mod.finish());

    // Server wiring & CLI entrypoint
    files.insert(
        "src/server.rs".to_string(),
        emit_server_file(ir, &rs, &pkg, &tag_mods),
    );

    // src/lib.rs
    let mut lib = Code::new("    ");
    lib.line("#![forbid(unsafe_code)]");
    lib.line("#![allow(unused_imports, dead_code, unused_variables, unused_mut, non_camel_case_types, clippy::all)]");
    lib.blank();
    rs.doc_header(&mut lib);
    lib.line("pub mod apis;");
    lib.line("pub mod http;");
    lib.line("pub mod mcp;");
    lib.line("pub mod models;");
    lib.line("pub mod schemas;");
    lib.line("pub mod server;");
    files.insert("src/lib.rs".to_string(), lib.finish());

    // src/main.rs
    let mut main_rs = Code::new("    ");
    main_rs.line("#![forbid(unsafe_code)]");
    main_rs.blank();
    rs.doc_header(&mut main_rs);
    main_rs.line("fn main() {");
    main_rs.indent();
    main_rs.line(format!("let code = {pkg}::server::run_env();"));
    main_rs.line("std::process::exit(code);");
    main_rs.dedent();
    main_rs.line("}");
    files.insert("src/main.rs".to_string(), main_rs.finish());

    files.insert("README.md".to_string(), readme_file(ir, &pkg, &operations));

    Ok(GeneratedSdk {
        target: "rust-mcp-server".to_string(),
        files,
        models: rs.names.clone(),
        operations,
        warnings: Vec::new(),
    })
}

fn cargo_toml(ir: &Ir, pkg: &str) -> String {
    let ver = sanitize_semver(&ir.version);
    format!(
        "[package]\nname = {}\nversion = {}\nedition = \"2021\"\ndescription = {}\n\n[lib]\nname = {}\npath = \"src/lib.rs\"\n\n[[bin]]\nname = {}\npath = \"src/main.rs\"\n\n[dependencies]\nserde = {{ version = \"1\", features = [\"derive\"] }}\nserde_json = \"1\"\n",
        rs_lit(pkg),
        rs_lit(&ver),
        rs_lit(&ir.title),
        rs_lit(pkg),
        rs_lit(pkg),
    )
}

fn emit_schemas_file(ir: &Ir, rs: &Rs<'_>) -> String {
    let mut c = Code::new("    ");
    rs.doc_header(&mut c);
    c.line("//! JSON Schema definitions for all OpenAPI models and security schemes.");
    c.blank();
    c.line("use crate::mcp::McpSecuritySchemeSpec;");
    c.line("use serde_json::Value;");
    c.line("use std::collections::BTreeMap;");
    c.blank();

    let mut model_map = Map::new();
    for (ir_name, model) in &ir.models {
        model_map.insert(ir_name.clone(), model_to_json_schema(model));
    }
    let models_json =
        serde_json::to_string(&Value::Object(model_map)).unwrap_or_else(|_| "{}".to_string());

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
        serde_json::to_string(&Value::Object(sec_map)).unwrap_or_else(|_| "{}".to_string());

    c.line(format!(
        "pub const MODEL_SCHEMAS_JSON: &str = {};",
        rs_lit(&models_json)
    ));
    c.line(format!(
        "pub const SECURITY_SCHEMES_JSON: &str = {};",
        rs_lit(&sec_json)
    ));
    c.blank();

    c.line("pub fn model_schemas() -> BTreeMap<String, Value> {");
    c.indent();
    c.line("serde_json::from_str(MODEL_SCHEMAS_JSON).unwrap_or_default()");
    c.dedent();
    c.line("}");
    c.blank();

    c.line("pub fn security_schemes() -> BTreeMap<String, McpSecuritySchemeSpec> {");
    c.indent();
    c.line("serde_json::from_str(SECURITY_SCHEMES_JSON).unwrap_or_default()");
    c.dedent();
    c.line("}");

    c.finish()
}

fn emit_tag_tools_file(
    rs: &Rs<'_>,
    tag: &str,
    ops: &[&Operation],
    used_tool_names: &mut BTreeSet<String>,
) -> (String, Vec<(String, String)>) {
    let mut c = Code::new("    ");
    rs.doc_header(&mut c);
    c.line(format!(
        "//! MCP tool definitions for tag `{}`.",
        comment_text(tag)
    ));
    c.blank();
    c.line("use crate::mcp::McpToolDefinition;");
    c.blank();

    let mut op_map = Vec::with_capacity(ops.len());
    let mut tool_values = Vec::with_capacity(ops.len());
    for op in ops {
        let tool_name = mcp_tool_name(&op.operation_id, used_tool_names);
        op_map.push((op.operation_id.clone(), tool_name.clone()));
        tool_values.push(operation_to_tool_json(op, &tool_name));
    }

    let tools_json =
        serde_json::to_string(&Value::Array(tool_values)).unwrap_or_else(|_| "[]".to_string());

    c.line(format!(
        "pub const TOOLS_JSON: &str = {};",
        rs_lit(&tools_json)
    ));
    c.blank();
    c.line("pub fn tools() -> Vec<McpToolDefinition> {");
    c.indent();
    c.line("serde_json::from_str(TOOLS_JSON).unwrap_or_default()");
    c.dedent();
    c.line("}");

    (c.finish(), op_map)
}

fn emit_server_file(ir: &Ir, rs: &Rs<'_>, pkg: &str, tag_mods: &[String]) -> String {
    let mut c = Code::new("    ");
    rs.doc_header(&mut c);
    c.line("//! Aggregated MCP tool server builder and STDIO binary entrypoint.");
    c.blank();
    c.line("use crate::mcp::{parse_cli_config, McpServer, McpServerConfig, McpToolDefinition};");
    c.line("use crate::schemas::{model_schemas, security_schemes};");
    c.blank();

    let default_base = if ir.base_path.trim().is_empty() {
        "http://127.0.0.1:8080"
    } else {
        ir.base_path.trim().trim_end_matches('/')
    };
    c.line(format!(
        "pub const DEFAULT_BASE_URL: &str = {};",
        rs_lit(default_base)
    ));
    c.line(format!("pub const SERVER_NAME: &str = {};", rs_lit(pkg)));
    c.line(format!(
        "pub const SERVER_VERSION: &str = {};",
        rs_lit(&sanitize_semver(&ir.version))
    ));
    c.blank();

    c.line("pub fn all_tools() -> Vec<McpToolDefinition> {");
    c.indent();
    c.line("let mut tools = Vec::new();");
    for m in tag_mods {
        c.line(format!("tools.extend(crate::apis::{m}::tools());"));
    }
    c.line("tools");
    c.dedent();
    c.line("}");
    c.blank();

    c.line("pub fn create_server(config: McpServerConfig) -> McpServer {");
    c.indent();
    c.line("McpServer::new(all_tools(), model_schemas(), security_schemes(), config)");
    c.dedent();
    c.line("}");
    c.blank();

    c.line("pub fn print_help() {");
    c.indent();
    let help = format!(
        "{} ({}) — Model Context Protocol (MCP) JSON-RPC 2.0 STDIO Server\n\n\
         USAGE:\n  {pkg} [OPTIONS]\n\n\
         OPTIONS:\n  \
           --base-url <URL>          Target HTTP API base URL (default: {default_base}, env: OPENAPI_BASE_URL)\n  \
           --bearer-token <TOKEN>    Bearer auth token (env: OPENAPI_BEARER_TOKEN)\n  \
           --api-key <KEY>           API key value (env: OPENAPI_API_KEY)\n  \
           --api-key-header <NAME>   Override API key header name (default: per-operation or X-API-Key)\n  \
           --basic-auth <USER:PASS>  HTTP Basic credentials (env: OPENAPI_BASIC_AUTH)\n  \
           --header <Name: Value>    Extra default HTTP header (repeatable)\n  \
           --timeout-ms <MS>         HTTP request timeout in milliseconds (default: 30000)\n  \
           --server-name <NAME>      Override MCP serverInfo.name\n  \
           --server-version <VER>    Override MCP serverInfo.version\n  \
           --list-tools              Print all MCP tool descriptors as JSON and exit\n  \
           -h, --help                Print this help message",
        comment_text(&ir.title),
        comment_text(&ir.version),
    );
    c.line(format!("println!(\"{{}}\", {});", rs_lit(&help)));
    c.dedent();
    c.line("}");
    c.blank();

    c.line("pub fn run_env() -> i32 {");
    c.indent();
    c.line("let args: Vec<String> = std::env::args().skip(1).collect();");
    c.line("let (cfg, show_help, list_tools) = match parse_cli_config(&args, DEFAULT_BASE_URL, SERVER_NAME, SERVER_VERSION) {");
    c.indent();
    c.line("Ok(v) => v,");
    c.line("Err(e) => {");
    c.indent();
    c.line("eprintln!(\"error: {e}\");");
    c.line("return 2;");
    c.dedent();
    c.line("}");
    c.dedent();
    c.line("};");
    c.line("if show_help {");
    c.indent();
    c.line("print_help();");
    c.line("return 0;");
    c.dedent();
    c.line("}");
    c.line("let server = create_server(cfg);");
    c.line("if list_tools {");
    c.indent();
    c.line("let out = serde_json::to_string_pretty(server.list_tools()).unwrap_or_else(|_| \"[]\".to_string());");
    c.line("println!(\"{out}\");");
    c.line("return 0;");
    c.dedent();
    c.line("}");
    c.line("match server.serve_stdio() {");
    c.indent();
    c.line("Ok(()) => 0,");
    c.line("Err(e) => {");
    c.indent();
    c.line("eprintln!(\"mcp server error: {e}\");");
    c.line("1");
    c.dedent();
    c.line("}");
    c.dedent();
    c.line("}");
    c.dedent();
    c.line("}");

    c.finish()
}

fn readme_file(ir: &Ir, pkg: &str, operations: &BTreeMap<String, String>) -> String {
    let mut md = String::new();
    md.push_str(&format!(
        "# {} — Rust STDIO MCP Server (`{pkg}`)\n\n",
        ir.title
    ));
    md.push_str(&format!(
        "Zero-extra-dependency Rust Model Context Protocol (MCP) JSON-RPC 2.0 STDIO server generated from OpenAPI `{}`.\n\n",
        ir.version
    ));
    md.push_str("## Build & Run\n\n```bash\ncargo build --release\n./target/release/");
    md.push_str(pkg);
    md.push_str(" --base-url http://127.0.0.1:8080\n```\n\n");
    md.push_str(&format!(
        "## Registered MCP Tools ({})\n\n",
        operations.len()
    ));
    for (op_id, tool_name) in operations {
        md.push_str(&format!("- `{tool_name}` (operationId: `{op_id}`)\n"));
    }
    md
}

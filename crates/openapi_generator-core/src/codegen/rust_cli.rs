//! `rust-cli` generator: standalone, zero-extra-dependency runnable Rust CLI crate for any
//! OpenAPI 3.0 / 3.1 / Swagger 2.0 specification.
//!
//! Uses ONLY `serde`, `serde_json`, and the Rust standard library (`std::net::TcpStream` HTTP/1.1
//! transport) — compiles 100% offline with `cargo check --offline -D warnings`, `#![forbid(unsafe_code)]`,
//! and emits one subcommand per OpenAPI `operationId` with `--base-url`, `--bearer-token`,
//! `--api-key`, `--path-*`, `--query-*`, `--header-*`, `--cookie-*`, `--body-json`, pretty JSON
//! stdout, and non-zero exit codes on 4xx/5xx responses.

use super::rust_client::{api_mod_name, method_name, rs_mod_name, sanitize_semver, Rs};
use super::Code;
use crate::error::Result;
use crate::ir::*;
use crate::naming::{comment_text, dedupe, snake_case, starts_with_digit};
use crate::{GeneratedSdk, GeneratorOptions};
use std::collections::{BTreeMap, BTreeSet};

const HTTP_RS: &str = include_str!("assets/rust_cli_http.rs");

const RUST_KEYWORDS: &[&str] = &[
    "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern",
    "false", "fn", "for", "gen", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut",
    "pub", "ref", "return", "self", "Self", "static", "struct", "super", "trait", "true", "type",
    "unsafe", "use", "where", "while", "abstract", "become", "box", "do", "final", "macro",
    "override", "priv", "try", "typeof", "unsized", "virtual", "yield",
];

/// Format any string safely as a Rust string literal (handles arbitrary Unicode & escapes).
fn rs_lit(s: &str) -> String {
    format!("{s:?}")
}

fn kebab_case(s: &str) -> String {
    let sc = snake_case(s);
    if sc.is_empty() {
        "op".to_string()
    } else {
        sc.replace('_', "-")
    }
}

fn package_name(opts: &GeneratorOptions) -> String {
    let raw = opts
        .package_name
        .as_deref()
        .or_else(|| opts.get("packageName"))
        .unwrap_or("openapi_cli");
    let mut name = snake_case(raw);
    if name.is_empty() {
        name = "openapi_cli".to_string();
    }
    if starts_with_digit(&name) || RUST_KEYWORDS.contains(&name.as_str()) {
        name = format!("cli_{name}");
    }
    name
}

struct CliParamPlan {
    wire_name: String,
    flag_name: String,
    location: ParamLocation,
    required: bool,
    is_array: bool,
    delimiter: Option<&'static str>,
}

struct CliFormPlan {
    wire_name: String,
    flag_name: String,
    required: bool,
}

struct CliOpPlan {
    subcommand: String,
    aliases: Vec<String>,
    fn_name: String,
    method: String,
    path: String,
    summary: String,
    params: Vec<CliParamPlan>,
    body_kind: Option<BodyKind>,
    body_content_type: Option<String>,
    body_required: bool,
    form_fields: Vec<CliFormPlan>,
    api_key_schemes: Vec<(String, ParamLocation)>,
}

struct TagCmdGroup {
    mod_name: String,
    ops: Vec<CliOpPlan>,
}

pub fn generate(ir: &Ir, opts: &GeneratorOptions) -> Result<GeneratedSdk> {
    let pkg = package_name(opts);
    let rs = Rs::new(ir, &pkg, false);
    let mut files = BTreeMap::new();

    files.insert("Cargo.toml".to_string(), cargo_toml(ir, &pkg));

    // Models (shared wire definitions with `rust` and `rust-axum`)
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

    // Zero-dependency stdlib TCP HTTP/1.1 transport
    files.insert("src/http.rs".to_string(), HTTP_RS.to_string());

    // Per-tag CLI command handlers under `src/apis/`
    let groups = ir.operations_by_tag();
    let mut used_api_mods = BTreeSet::new();
    used_api_mods.insert("mod".to_string());
    let mut used_subcommands = BTreeSet::new();
    used_subcommands.insert("help".to_string());
    used_subcommands.insert("version".to_string());
    used_subcommands.insert("list-commands".to_string());

    let mut operations = BTreeMap::new();
    let mut tag_groups: Vec<TagCmdGroup> = Vec::new();
    let mut apis_mod = Code::new("    ");
    rs.doc_header(&mut apis_mod);

    for (tag, ops) in &groups {
        let mod_name = dedupe(&api_mod_name(tag), &mut used_api_mods);
        let mut used_fns = BTreeSet::new();
        let mut op_plans = Vec::new();

        for op in ops {
            let fn_name = dedupe(&method_name(&op.operation_id), &mut used_fns);
            let subcmd = dedupe(&kebab_case(&op.operation_id), &mut used_subcommands);
            operations.insert(op.operation_id.clone(), subcmd.clone());

            let mut aliases = Vec::new();
            let raw_id = op.operation_id.trim();
            if !raw_id.is_empty()
                && !raw_id.starts_with('-')
                && !raw_id.chars().any(char::is_whitespace)
                && used_subcommands.insert(raw_id.to_string())
            {
                aliases.push(raw_id.to_string());
            }
            let snake_id = snake_case(&op.operation_id);
            if !snake_id.is_empty() && used_subcommands.insert(snake_id.clone()) {
                aliases.push(snake_id);
            }

            let mut used_flags = BTreeSet::new();
            let mut param_plans = Vec::new();
            for p in &op.params {
                let prefix = match p.location {
                    ParamLocation::Path => "path",
                    ParamLocation::Query => "query",
                    ParamLocation::Header => "header",
                    ParamLocation::Cookie => "cookie",
                };
                let base_flag = format!("--{prefix}-{}", kebab_case(&p.name));
                let flag_name = dedupe(&base_flag, &mut used_flags);
                param_plans.push(CliParamPlan {
                    wire_name: p.name.clone(),
                    flag_name,
                    location: p.location,
                    required: p.required,
                    is_array: matches!(p.ty.kind, TypeKind::Array(_)),
                    delimiter: p.delimiter(),
                });
            }

            let mut form_fields = Vec::new();
            let (body_kind, body_content_type, body_required) = match &op.body {
                Some(b) => {
                    for f in &b.form_fields {
                        let base_flag = format!("--form-{}", kebab_case(&f.name));
                        let flag_name = dedupe(&base_flag, &mut used_flags);
                        form_fields.push(CliFormPlan {
                            wire_name: f.name.clone(),
                            flag_name,
                            required: f.required,
                        });
                    }
                    (Some(b.kind), Some(b.content_type.clone()), b.required)
                }
                None => (None, None, false),
            };

            let mut api_key_schemes = Vec::new();
            for sname in &op.security {
                if let Some(SecurityScheme::ApiKey { name, location }) =
                    ir.security_schemes.get(sname)
                {
                    api_key_schemes.push((name.clone(), *location));
                }
            }

            let summary = op
                .summary
                .as_deref()
                .map(comment_text)
                .unwrap_or_else(|| format!("{} {}", op.method, op.path));

            op_plans.push(CliOpPlan {
                subcommand: subcmd,
                aliases,
                fn_name,
                method: op.method.clone(),
                path: op.path.clone(),
                summary,
                params: param_plans,
                body_kind,
                body_content_type,
                body_required,
                form_fields,
                api_key_schemes,
            });
        }

        let api_src = emit_tag_commands_file(&rs, tag, &op_plans);
        files.insert(format!("src/apis/{mod_name}.rs"), api_src);
        apis_mod.line(format!("pub mod {mod_name};"));

        tag_groups.push(TagCmdGroup {
            mod_name,
            ops: op_plans,
        });
    }
    files.insert("src/apis/mod.rs".to_string(), apis_mod.finish());

    // CLI dispatcher & argument parser
    files.insert(
        "src/cli.rs".to_string(),
        emit_cli_file(ir, &pkg, &tag_groups),
    );

    // src/lib.rs
    let mut lib = Code::new("    ");
    lib.line("#![forbid(unsafe_code)]");
    lib.line("#![allow(unused_imports, dead_code, unused_variables, unused_mut, non_camel_case_types, clippy::all)]");
    lib.blank();
    rs.doc_header(&mut lib);
    lib.line("pub mod apis;");
    lib.line("pub mod cli;");
    lib.line("pub mod http;");
    lib.line("pub mod models;");
    files.insert("src/lib.rs".to_string(), lib.finish());

    // src/main.rs
    let mut main_rs = Code::new("    ");
    main_rs.line("#![forbid(unsafe_code)]");
    main_rs.blank();
    rs.doc_header(&mut main_rs);
    main_rs.line("fn main() {");
    main_rs.indent();
    main_rs.line(format!("let code = {pkg}::cli::run_env();"));
    main_rs.line("std::process::exit(code);");
    main_rs.dedent();
    main_rs.line("}");
    files.insert("src/main.rs".to_string(), main_rs.finish());

    files.insert("README.md".to_string(), readme_file(ir, &pkg, &tag_groups));

    Ok(GeneratedSdk {
        target: "rust-cli".to_string(),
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

fn emit_tag_commands_file(rs: &Rs<'_>, tag: &str, ops: &[CliOpPlan]) -> String {
    let mut c = Code::new("    ");
    rs.doc_header(&mut c);
    c.line(format!("//! CLI commands for tag `{}`.", comment_text(tag)));
    c.blank();
    c.line("use crate::cli::{CliOptions, CommandArgs, CommandResult};");
    c.line("use crate::http::{encode_base64, send, urlencode, HttpRequest};");
    c.line("use std::collections::BTreeMap;");
    c.blank();

    for op in ops {
        c.line(format!(
            "/// `{}` -> `{} {}`",
            op.subcommand, op.method, op.path
        ));
        c.line(format!(
            "pub fn {}(opts: &CliOptions, cmd: &CommandArgs) -> CommandResult {{",
            op.fn_name
        ));
        c.indent();

        // Help flag for this subcommand
        c.line("if cmd.help {");
        c.indent();
        let header_msg = format!(
            "Subcommand: {} ({} {})\n  {}",
            op.subcommand, op.method, op.path, op.summary
        );
        c.line(format!("println!(\"{{}}\", {});", rs_lit(&header_msg)));
        for p in &op.params {
            let req = if p.required { "required" } else { "optional" };
            let line_msg = format!("  {} <VALUE> ({req}, wire: {})", p.flag_name, p.wire_name);
            c.line(format!("println!(\"{{}}\", {});", rs_lit(&line_msg)));
        }
        if op.body_kind.is_some() {
            let req = if op.body_required {
                "required"
            } else {
                "optional"
            };
            c.line(format!(
                "println!(\"  --body-json <JSON|-> / --body-file <PATH> ({req})\");"
            ));
        }
        for f in &op.form_fields {
            let req = if f.required { "required" } else { "optional" };
            let line_msg = format!(
                "  {} <VALUE> ({req}, form field: {})",
                f.flag_name, f.wire_name
            );
            c.line(format!("println!(\"{{}}\", {});", rs_lit(&line_msg)));
        }
        c.line("return CommandResult::OkExit;");
        c.dedent();
        c.line("}");
        c.blank();

        // Path construction
        c.line(format!("let mut path = {}.to_string();", rs_lit(&op.path)));
        c.line("let mut query: Vec<(String, String)> = Vec::new();");
        c.line("let mut headers: BTreeMap<String, String> = opts.extra_headers.clone();");
        c.line("let mut cookies: Vec<String> = Vec::new();");

        for p in &op.params {
            match p.location {
                ParamLocation::Path => {
                    c.line(format!(
                        "let _val = match cmd.first({}) {{",
                        rs_lit(&p.flag_name)
                    ));
                    c.indent();
                    c.line("Some(v) => v,");
                    c.line(format!(
                        "None => return CommandResult::UsageError(format!(\"missing required path parameter {}\")),",
                        p.flag_name
                    ));
                    c.dedent();
                    c.line("};");
                    let placeholder = format!("{{{}}}", p.wire_name);
                    c.line(format!(
                        "path = path.replace({}, &urlencode(_val));",
                        rs_lit(&placeholder)
                    ));
                }
                ParamLocation::Query => {
                    c.line(format!("let _vals = cmd.all({});", rs_lit(&p.flag_name)));
                    if p.required {
                        c.line("if _vals.is_empty() {");
                        c.indent();
                        c.line(format!(
                            "return CommandResult::UsageError(\"missing required query parameter {}\".to_string());",
                            p.flag_name
                        ));
                        c.dedent();
                        c.line("}");
                    }
                    if p.is_array {
                        if let Some(delim) = p.delimiter {
                            c.line("if !_vals.is_empty() {");
                            c.indent();
                            c.line(format!(
                                "query.push(({}.to_string(), _vals.join({})));",
                                rs_lit(&p.wire_name),
                                rs_lit(delim)
                            ));
                            c.dedent();
                            c.line("}");
                        } else {
                            c.line("for _v in _vals {");
                            c.indent();
                            c.line(format!(
                                "query.push(({}.to_string(), _v));",
                                rs_lit(&p.wire_name)
                            ));
                            c.dedent();
                            c.line("}");
                        }
                    } else {
                        c.line("if let Some(_v) = _vals.into_iter().next() {");
                        c.indent();
                        c.line(format!(
                            "query.push(({}.to_string(), _v));",
                            rs_lit(&p.wire_name)
                        ));
                        c.dedent();
                        c.line("}");
                    }
                }
                ParamLocation::Header => {
                    c.line(format!(
                        "if let Some(_v) = cmd.first({}) {{",
                        rs_lit(&p.flag_name)
                    ));
                    c.indent();
                    c.line(format!(
                        "headers.insert({}.to_string(), _v.to_string());",
                        rs_lit(&p.wire_name)
                    ));
                    c.dedent();
                    if p.required {
                        c.line("} else {");
                        c.indent();
                        c.line(format!(
                            "return CommandResult::UsageError(\"missing required header parameter {}\".to_string());",
                            p.flag_name
                        ));
                        c.dedent();
                        c.line("}");
                    } else {
                        c.line("}");
                    }
                }
                ParamLocation::Cookie => {
                    c.line(format!(
                        "if let Some(_v) = cmd.first({}) {{",
                        rs_lit(&p.flag_name)
                    ));
                    c.indent();
                    c.line(format!(
                        "cookies.push(format!(\"{{}}={{}}\", {}, urlencode(_v)));",
                        rs_lit(&p.wire_name)
                    ));
                    c.dedent();
                    if p.required {
                        c.line("} else {");
                        c.indent();
                        c.line(format!(
                            "return CommandResult::UsageError(\"missing required cookie parameter {}\".to_string());",
                            p.flag_name
                        ));
                        c.dedent();
                        c.line("}");
                    } else {
                        c.line("}");
                    }
                }
            }
        }

        // Auth wiring from global CLI flags
        c.line("if let Some(ref token) = opts.bearer_token {");
        c.indent();
        c.line("headers.insert(\"Authorization\".to_string(), format!(\"Bearer {token}\"));");
        c.dedent();
        c.line("}");
        c.line("if let Some(ref basic) = opts.basic_auth {");
        c.indent();
        c.line("headers.insert(\"Authorization\".to_string(), format!(\"Basic {}\", encode_base64(basic.as_bytes())));");
        c.dedent();
        c.line("}");
        c.line("if let Some(ref key) = opts.api_key {");
        c.indent();
        if !op.api_key_schemes.is_empty() {
            for (kname, loc) in &op.api_key_schemes {
                match loc {
                    ParamLocation::Query => {
                        c.line(format!(
                            "query.push(({}.to_string(), key.clone()));",
                            rs_lit(kname)
                        ));
                    }
                    ParamLocation::Cookie => {
                        c.line(format!(
                            "cookies.push(format!(\"{{}}={{}}\", {}, urlencode(key)));",
                            rs_lit(kname)
                        ));
                    }
                    _ => {
                        c.line(format!(
                            "let _hdr = opts.api_key_header.as_deref().unwrap_or({});",
                            rs_lit(kname)
                        ));
                        c.line("headers.insert(_hdr.to_string(), key.clone());");
                    }
                }
            }
        } else {
            c.line("let _hdr = opts.api_key_header.as_deref().unwrap_or(\"X-API-Key\");");
            c.line("headers.insert(_hdr.to_string(), key.clone());");
        }
        c.dedent();
        c.line("}");

        c.line("if !cookies.is_empty() {");
        c.indent();
        c.line("headers.insert(\"Cookie\".to_string(), cookies.join(\"; \"));");
        c.dedent();
        c.line("}");

        // Request body construction
        c.line("let _loaded_body = match cmd.load_body() {");
        c.indent();
        c.line("Ok(b) => b,");
        c.line("Err(e) => return CommandResult::UsageError(e),");
        c.dedent();
        c.line("};");
        match op.body_kind {
            None => {
                c.line("let body: Option<Vec<u8>> = match _loaded_body {");
                c.indent();
                c.line("Some(raw) => {");
                c.indent();
                c.line("headers.entry(\"Content-Type\".to_string()).or_insert_with(|| \"application/json\".to_string());");
                c.line("Some(raw)");
                c.dedent();
                c.line("}");
                c.line("None => None,");
                c.dedent();
                c.line("};");
            }
            Some(BodyKind::Json) => {
                let ct = op
                    .body_content_type
                    .as_deref()
                    .unwrap_or("application/json");
                c.line("let body: Option<Vec<u8>> = match _loaded_body {");
                c.indent();
                c.line("Some(raw) => {");
                c.indent();
                c.line("let parsed: serde_json::Value = match serde_json::from_slice(&raw) {");
                c.indent();
                c.line("Ok(v) => v,");
                c.line("Err(e) => return CommandResult::UsageError(format!(\"invalid --body-json payload: {e}\")),");
                c.dedent();
                c.line("};");
                c.line("let encoded = match serde_json::to_vec(&parsed) {");
                c.indent();
                c.line("Ok(v) => v,");
                c.line("Err(e) => return CommandResult::UsageError(format!(\"failed to encode JSON body: {e}\")),");
                c.dedent();
                c.line("};");
                c.line(format!(
                    "headers.entry(\"Content-Type\".to_string()).or_insert_with(|| {}.to_string());",
                    rs_lit(ct)
                ));
                c.line("Some(encoded)");
                c.dedent();
                c.line("}");
                if op.body_required {
                    c.line("None => return CommandResult::UsageError(\"missing required JSON request body (pass --body-json <JSON> or --body-file <PATH>)\".to_string()),");
                } else {
                    c.line("None => None,");
                }
                c.dedent();
                c.line("};");
            }
            Some(BodyKind::Text) | Some(BodyKind::Binary) => {
                let ct = op
                    .body_content_type
                    .as_deref()
                    .unwrap_or("application/octet-stream");
                c.line("let body: Option<Vec<u8>> = match _loaded_body {");
                c.indent();
                c.line("Some(raw) => {");
                c.indent();
                c.line(format!(
                    "headers.entry(\"Content-Type\".to_string()).or_insert_with(|| {}.to_string());",
                    rs_lit(ct)
                ));
                c.line("Some(raw)");
                c.dedent();
                c.line("}");
                if op.body_required {
                    c.line("None => return CommandResult::UsageError(\"missing required request body (pass --body-json or --body-file)\".to_string()),");
                } else {
                    c.line("None => None,");
                }
                c.dedent();
                c.line("};");
            }
            Some(BodyKind::FormUrlEncoded) | Some(BodyKind::Multipart) => {
                c.line("let body: Option<Vec<u8>> = if let Some(raw) = _loaded_body {");
                c.indent();
                let ct = op
                    .body_content_type
                    .as_deref()
                    .unwrap_or("application/x-www-form-urlencoded");
                c.line(format!(
                    "headers.entry(\"Content-Type\".to_string()).or_insert_with(|| {}.to_string());",
                    rs_lit(ct)
                ));
                c.line("Some(raw)");
                c.dedent();
                c.line("} else {");
                c.indent();
                c.line("let mut pairs: Vec<String> = Vec::new();");
                for f in &op.form_fields {
                    c.line(format!(
                        "if let Some(_v) = cmd.first({}) {{",
                        rs_lit(&f.flag_name)
                    ));
                    c.indent();
                    c.line(format!(
                        "pairs.push(format!(\"{{}}={{}}\", {}, urlencode(_v)));",
                        rs_lit(&f.wire_name)
                    ));
                    c.dedent();
                    if f.required {
                        c.line("} else {");
                        c.indent();
                        c.line(format!(
                            "return CommandResult::UsageError(\"missing required form field {}\".to_string());",
                            f.flag_name
                        ));
                        c.dedent();
                        c.line("}");
                    } else {
                        c.line("}");
                    }
                }
                c.line("if pairs.is_empty() {");
                c.indent();
                c.line("None");
                c.dedent();
                c.line("} else {");
                c.indent();
                c.line("headers.entry(\"Content-Type\".to_string()).or_insert_with(|| \"application/x-www-form-urlencoded\".to_string());");
                c.line("Some(pairs.join(\"&\").into_bytes())");
                c.dedent();
                c.line("}");
                c.dedent();
                c.line("};");
            }
        }

        c.line(format!(
            "let req = HttpRequest {{ method: {}.to_string(), base_url: opts.base_url.clone(), path, query, headers, body, timeout_ms: opts.timeout_ms }};",
            rs_lit(&op.method)
        ));
        c.line("if opts.verbose {");
        c.indent();
        c.line("eprintln!(\"> {} {}{}\", req.method, req.base_url, req.path);");
        c.dedent();
        c.line("}");
        c.line("match send(&req) {");
        c.indent();
        c.line("Ok(resp) => CommandResult::Response(resp),");
        c.line("Err(e) => CommandResult::TransportError(e),");
        c.dedent();
        c.line("}");

        c.dedent();
        c.line("}");
        c.blank();
    }

    c.finish()
}

fn emit_cli_file(ir: &Ir, pkg: &str, tag_groups: &[TagCmdGroup]) -> String {
    let mut c = Code::new("    ");
    c.line("//! Zero-dependency CLI argument parser, subcommand dispatcher, and output formatter.");
    c.blank();
    c.line("use crate::http::HttpResponse;");
    c.line("use std::collections::BTreeMap;");
    c.line("use std::io::Read;");
    c.blank();

    c.line(format!(
        "pub const DEFAULT_BASE_URL: &str = {};",
        rs_lit(&ir.base_path)
    ));
    c.line(format!(
        "pub const SPEC_TITLE: &str = {};",
        rs_lit(&ir.title)
    ));
    c.line(format!(
        "pub const SPEC_VERSION: &str = {};",
        rs_lit(&ir.version)
    ));
    c.line(format!("pub const BIN_NAME: &str = {};", rs_lit(pkg)));
    c.blank();

    c.line("#[derive(Debug, Clone)]");
    c.line("pub struct CliOptions {");
    c.indent();
    c.line("pub base_url: String,");
    c.line("pub bearer_token: Option<String>,");
    c.line("pub api_key: Option<String>,");
    c.line("pub api_key_header: Option<String>,");
    c.line("pub basic_auth: Option<String>,");
    c.line("pub extra_headers: BTreeMap<String, String>,");
    c.line("pub timeout_ms: u64,");
    c.line("pub raw: bool,");
    c.line("pub verbose: bool,");
    c.dedent();
    c.line("}");
    c.blank();

    c.line("impl Default for CliOptions {");
    c.indent();
    c.line("fn default() -> Self {");
    c.indent();
    c.line("CliOptions {");
    c.indent();
    c.line("base_url: std::env::var(\"OPENAPI_BASE_URL\").unwrap_or_else(|_| DEFAULT_BASE_URL.to_string()),");
    c.line("bearer_token: std::env::var(\"OPENAPI_BEARER_TOKEN\").ok(),");
    c.line("api_key: std::env::var(\"OPENAPI_API_KEY\").ok(),");
    c.line("api_key_header: std::env::var(\"OPENAPI_API_KEY_HEADER\").ok(),");
    c.line("basic_auth: None,");
    c.line("extra_headers: BTreeMap::new(),");
    c.line("timeout_ms: 30_000,");
    c.line("raw: false,");
    c.line("verbose: false,");
    c.dedent();
    c.line("}");
    c.dedent();
    c.line("}");
    c.dedent();
    c.line("}");
    c.blank();

    c.line("#[derive(Debug, Clone, Default)]");
    c.line("pub struct CommandArgs {");
    c.indent();
    c.line("pub flags: BTreeMap<String, Vec<String>>,");
    c.line("pub body_json: Option<String>,");
    c.line("pub body_file: Option<String>,");
    c.line("pub help: bool,");
    c.dedent();
    c.line("}");
    c.blank();

    c.line("impl CommandArgs {");
    c.indent();
    c.line("pub fn first(&self, flag: &str) -> Option<&str> {");
    c.indent();
    c.line("self.flags.get(flag).and_then(|v| v.first()).map(String::as_str)");
    c.dedent();
    c.line("}");
    c.blank();
    c.line("pub fn all(&self, flag: &str) -> Vec<String> {");
    c.indent();
    c.line("self.flags.get(flag).cloned().unwrap_or_default()");
    c.dedent();
    c.line("}");
    c.blank();
    c.line("pub fn load_body(&self) -> Result<Option<Vec<u8>>, String> {");
    c.indent();
    c.line("if let Some(ref inline) = self.body_json {");
    c.indent();
    c.line("if inline == \"-\" {");
    c.indent();
    c.line("let mut buf = Vec::new();");
    c.line("if let Err(e) = std::io::stdin().read_to_end(&mut buf) {");
    c.indent();
    c.line("return Err(format!(\"failed to read stdin: {e}\"));");
    c.dedent();
    c.line("}");
    c.line("return Ok(Some(buf));");
    c.dedent();
    c.line("}");
    c.line("return Ok(Some(inline.as_bytes().to_vec()));");
    c.dedent();
    c.line("}");
    c.line("if let Some(ref path) = self.body_file {");
    c.indent();
    c.line("match std::fs::read(path) {");
    c.indent();
    c.line("Ok(bytes) => return Ok(Some(bytes)),");
    c.line("Err(e) => return Err(format!(\"failed to read --body-file `{path}`: {e}\")),");
    c.dedent();
    c.line("}");
    c.dedent();
    c.line("}");
    c.line("Ok(None)");
    c.dedent();
    c.line("}");
    c.dedent();
    c.line("}");
    c.blank();

    c.line("pub enum CommandResult {");
    c.indent();
    c.line("OkExit,");
    c.line("Response(HttpResponse),");
    c.line("UsageError(String),");
    c.line("TransportError(String),");
    c.dedent();
    c.line("}");
    c.blank();

    c.line("pub fn print_global_help() {");
    c.indent();
    c.line("println!(\"{SPEC_TITLE} CLI (OpenAPI {SPEC_VERSION})\");");
    c.line("println!(\"Usage: {BIN_NAME} [GLOBAL OPTIONS] <SUBCOMMAND> [COMMAND OPTIONS]\");");
    c.line("println!();");
    c.line("println!(\"Global Options:\");");
    c.line("println!(\"  --base-url <URL>          Base URL (default: {DEFAULT_BASE_URL})\");");
    c.line("println!(\"  --bearer-token <TOKEN>    Bearer auth token\");");
    c.line("println!(\"  --api-key <KEY>           API key credential\");");
    c.line("println!(\"  --api-key-header <NAME>   Override API key header name\");");
    c.line("println!(\"  --basic-auth <USER:PASS>  HTTP Basic credentials\");");
    c.line("println!(\"  --header <Key:Value>      Extra request header (repeatable)\");");
    c.line("println!(\"  --timeout-ms <MS>         Socket timeout in milliseconds\");");
    c.line("println!(\"  --raw                     Print raw response body without JSON pretty-printing\");");
    c.line("println!(\"  -v, --verbose             Log HTTP method, URL, and status to stderr\");");
    c.line("println!(\"  -h, --help                Show help\");");
    c.line("println!(\"  -V, --version             Show version\");");
    c.line("println!();");
    c.line("println!(\"Subcommands:\");");
    let mut total_ops = 0usize;
    for tg in tag_groups {
        for op in &tg.ops {
            total_ops += 1;
            let row = format!("  {:<28} {} {}", op.subcommand, op.method, op.path);
            c.line(format!("println!(\"{{}}\", {});", rs_lit(&row)));
        }
    }
    if total_ops == 0 {
        c.line("println!(\"  (no operations defined in OpenAPI specification)\");");
    }
    c.dedent();
    c.line("}");
    c.blank();

    c.line("fn next_val<'a>(args: &'a [String], i: &mut usize, inline: Option<&'a str>, flag: &str) -> Result<String, String> {");
    c.indent();
    c.line("if let Some(v) = inline { return Ok(v.to_string()); }");
    c.line("*i += 1;");
    c.line("match args.get(*i) {");
    c.indent();
    c.line("Some(v) => Ok(v.clone()),");
    c.line("None => Err(format!(\"flag `{flag}` requires a value\")),");
    c.dedent();
    c.line("}");
    c.dedent();
    c.line("}");
    c.blank();

    c.line("pub fn run_env() -> i32 {");
    c.indent();
    c.line("let args: Vec<String> = std::env::args().skip(1).collect();");
    c.line("run_from_args(&args)");
    c.dedent();
    c.line("}");
    c.blank();

    c.line("pub fn run_from_args(args: &[String]) -> i32 {");
    c.indent();
    c.line("let mut opts = CliOptions::default();");
    c.line("let mut cmd = CommandArgs::default();");
    c.line("let mut subcommand: Option<String> = None;");
    c.line("let mut show_version = false;");
    c.line("let mut i = 0usize;");
    c.line("while i < args.len() {");
    c.indent();
    c.line("let arg = &args[i];");
    c.line("if arg == \"-h\" || arg == \"--help\" {");
    c.indent();
    c.line("cmd.help = true;");
    c.line("i += 1;");
    c.line("continue;");
    c.dedent();
    c.line("}");
    c.line("if arg == \"-V\" || arg == \"--version\" {");
    c.indent();
    c.line("show_version = true;");
    c.line("i += 1;");
    c.line("continue;");
    c.dedent();
    c.line("}");
    c.line("if arg == \"--raw\" {");
    c.indent();
    c.line("opts.raw = true;");
    c.line("i += 1;");
    c.line("continue;");
    c.dedent();
    c.line("}");
    c.line("if arg == \"-v\" || arg == \"--verbose\" {");
    c.indent();
    c.line("opts.verbose = true;");
    c.line("i += 1;");
    c.line("continue;");
    c.dedent();
    c.line("}");
    c.line("if arg.starts_with(\"--\") {");
    c.indent();
    c.line("let (flag, inline) = match arg.split_once('=') {");
    c.indent();
    c.line("Some((f, v)) => (f, Some(v)),");
    c.line("None => (arg.as_str(), None),");
    c.dedent();
    c.line("};");
    c.line("match flag {");
    c.indent();
    c.line("\"--base-url\" => match next_val(args, &mut i, inline, flag) { Ok(v) => opts.base_url = v, Err(e) => { eprintln!(\"error: {e}\"); return 2; } },");
    c.line("\"--bearer-token\" => match next_val(args, &mut i, inline, flag) { Ok(v) => opts.bearer_token = Some(v), Err(e) => { eprintln!(\"error: {e}\"); return 2; } },");
    c.line("\"--api-key\" => match next_val(args, &mut i, inline, flag) { Ok(v) => opts.api_key = Some(v), Err(e) => { eprintln!(\"error: {e}\"); return 2; } },");
    c.line("\"--api-key-header\" => match next_val(args, &mut i, inline, flag) { Ok(v) => opts.api_key_header = Some(v), Err(e) => { eprintln!(\"error: {e}\"); return 2; } },");
    c.line("\"--basic-auth\" => match next_val(args, &mut i, inline, flag) { Ok(v) => opts.basic_auth = Some(v), Err(e) => { eprintln!(\"error: {e}\"); return 2; } },");
    c.line("\"--timeout-ms\" => match next_val(args, &mut i, inline, flag) {");
    c.indent();
    c.line("Ok(v) => match v.parse::<u64>() { Ok(ms) => opts.timeout_ms = ms, Err(_) => { eprintln!(\"error: invalid --timeout-ms `{v}`\"); return 2; } },");
    c.line("Err(e) => { eprintln!(\"error: {e}\"); return 2; }");
    c.dedent();
    c.line("},");
    c.line("\"--header\" => match next_val(args, &mut i, inline, flag) {");
    c.indent();
    c.line("Ok(v) => match v.split_once(':') {");
    c.indent();
    c.line("Some((hk, hv)) => { opts.extra_headers.insert(hk.trim().to_string(), hv.trim().to_string()); }");
    c.line("None => { eprintln!(\"error: --header expects `Key:Value`, got `{v}`\"); return 2; }");
    c.dedent();
    c.line("},");
    c.line("Err(e) => { eprintln!(\"error: {e}\"); return 2; }");
    c.dedent();
    c.line("},");
    c.line("\"--body-json\" => match next_val(args, &mut i, inline, flag) { Ok(v) => cmd.body_json = Some(v), Err(e) => { eprintln!(\"error: {e}\"); return 2; } },");
    c.line("\"--body-file\" => match next_val(args, &mut i, inline, flag) { Ok(v) => cmd.body_file = Some(v), Err(e) => { eprintln!(\"error: {e}\"); return 2; } },");
    c.line("other => match next_val(args, &mut i, inline, other) {");
    c.indent();
    c.line("Ok(v) => { cmd.flags.entry(other.to_string()).or_default().push(v); }");
    c.line("Err(e) => { eprintln!(\"error: {e}\"); return 2; }");
    c.dedent();
    c.line("},");
    c.dedent();
    c.line("}");
    c.line("i += 1;");
    c.line("continue;");
    c.dedent();
    c.line("}");
    c.line("if subcommand.is_none() {");
    c.indent();
    c.line("subcommand = Some(arg.clone());");
    c.dedent();
    c.line("} else {");
    c.indent();
    c.line("eprintln!(\"error: unexpected positional argument `{arg}`\");");
    c.line("return 2;");
    c.dedent();
    c.line("}");
    c.line("i += 1;");
    c.dedent();
    c.line("}");
    c.blank();

    c.line("if show_version {");
    c.indent();
    c.line("println!(\"{BIN_NAME} {SPEC_VERSION}\");");
    c.line("return 0;");
    c.dedent();
    c.line("}");
    c.line("let Some(sub) = subcommand else {");
    c.indent();
    c.line("print_global_help();");
    c.line("return if cmd.help { 0 } else { 2 };");
    c.dedent();
    c.line("};");
    c.line("if sub == \"help\" {");
    c.indent();
    c.line("print_global_help();");
    c.line("return 0;");
    c.dedent();
    c.line("}");
    c.blank();

    c.line("let result = match sub.as_str() {");
    c.indent();
    for tg in tag_groups {
        for op in &tg.ops {
            let mut patterns = vec![rs_lit(&op.subcommand)];
            for a in &op.aliases {
                patterns.push(rs_lit(a));
            }
            c.line(format!(
                "{} => crate::apis::{}::{}(&opts, &cmd),",
                patterns.join(" | "),
                tg.mod_name,
                op.fn_name
            ));
        }
    }
    c.line("other => CommandResult::UsageError(format!(\"unknown subcommand `{other}` (run with --help to list commands)\")),");
    c.dedent();
    c.line("};");
    c.blank();

    c.line("match result {");
    c.indent();
    c.line("CommandResult::OkExit => 0,");
    c.line("CommandResult::UsageError(msg) => {");
    c.indent();
    c.line("eprintln!(\"error: {msg}\");");
    c.line("2");
    c.dedent();
    c.line("}");
    c.line("CommandResult::TransportError(msg) => {");
    c.indent();
    c.line("eprintln!(\"transport error: {msg}\");");
    c.line("3");
    c.dedent();
    c.line("}");
    c.line("CommandResult::Response(resp) => {");
    c.indent();
    c.line("if opts.verbose {");
    c.indent();
    c.line("eprintln!(\"< {} {}\", resp.status, resp.reason);");
    c.dedent();
    c.line("}");
    c.line("let formatted = if resp.body.is_empty() {");
    c.indent();
    c.line("String::new()");
    c.dedent();
    c.line("} else if opts.raw {");
    c.indent();
    c.line("String::from_utf8_lossy(&resp.body).to_string()");
    c.dedent();
    c.line("} else if let Ok(val) = serde_json::from_slice::<serde_json::Value>(&resp.body) {");
    c.indent();
    c.line("serde_json::to_string_pretty(&val).unwrap_or_else(|_| String::from_utf8_lossy(&resp.body).to_string())");
    c.dedent();
    c.line("} else {");
    c.indent();
    c.line("String::from_utf8_lossy(&resp.body).to_string()");
    c.dedent();
    c.line("};");
    c.line("if (200..300).contains(&resp.status) {");
    c.indent();
    c.line("if !formatted.is_empty() { println!(\"{formatted}\"); }");
    c.line("0");
    c.dedent();
    c.line("} else {");
    c.indent();
    c.line("eprintln!(\"HTTP {} {}\", resp.status, resp.reason);");
    c.line("if !formatted.is_empty() { eprintln!(\"{formatted}\"); }");
    c.line(
        "if (400..500).contains(&resp.status) { 4 } else if resp.status >= 500 { 5 } else { 1 }",
    );
    c.dedent();
    c.line("}");
    c.dedent();
    c.line("}");
    c.dedent();
    c.line("}");
    c.dedent();
    c.line("}");

    c.finish()
}

fn readme_file(ir: &Ir, pkg: &str, tag_groups: &[TagCmdGroup]) -> String {
    let mut s = format!(
        "# {} — Zero-Extra-Dep Rust CLI\n\nGenerated by [openapi-generator-rs](https://github.com/louismarie/openapi-generator-rs) from OpenAPI document version `{}`.\n\nCompiles 100% offline using only `serde`, `serde_json`, and the Rust standard library.\n\n## Build & Run\n\n```bash\ncargo build --release\n./target/release/{pkg} --help\n```\n\n## Subcommands\n\n",
        ir.title, ir.version
    );
    for tg in tag_groups {
        for op in &tg.ops {
            s.push_str(&format!(
                "- `{}` — `{} {}` ({})\n",
                op.subcommand, op.method, op.path, op.summary
            ));
        }
    }
    s
}

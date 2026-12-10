//! `typescript-node-cli` generator: zero-external-dependency strict TypeScript / Node 22/24 CLI
//! client (`cli.ts`, `runtime.ts`, `commands.ts`, `apis/*Commands.ts`, `package.json`) for any
//! OpenAPI 3.0 / 3.1 / Swagger 2.0 specification.
//!
//! Emits subcommands per `operationId` using built-in Node `fetch`, with typed `--base-url`,
//! `--bearer-token`, `--api-key`, `--basic-auth`, `--path-*`, `--query-*`, `--header-*`,
//! `--cookie-*`, `--form-*`, and `--body-json`, pretty-printed JSON stdout, and non-zero exit
//! codes on HTTP 4xx/5xx.
//!
//! Verified with `tsc --noEmit --strict` (zero npm packages or `@types/node` needed) and live
//! `typescript-node-cli <-> typescript-node-server` Node execution tests.

use super::typescript_fetch::api_class_name;
use super::{banner_lines, Code};
use crate::error::Result;
use crate::ir::*;
use crate::naming::{comment_text, dedupe, pascal_case, snake_case, ts_property_name, ts_string};
use crate::{GeneratedSdk, GeneratorOptions};
use std::collections::{BTreeMap, BTreeSet};

const TS_NODE_CLI_RUNTIME: &str = include_str!("assets/ts_node_cli_runtime.ts");

const TS_NODE_CLI_EXPORTS: &[&str] = &[
    "ALL_COMMANDS",
    "ApiKeyScheme",
    "BodyKind",
    "CLI_CONFIG",
    "CliConfig",
    "CliIo",
    "CommandSpec",
    "GlobalOptions",
    "ParamLocation",
    "ParamSpec",
    "ParamValueType",
    "createNodeCliIo",
    "formatBody",
    "runCli",
    "runCliAndExit",
];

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
        .or_else(|| opts.get("npmName"))
        .or_else(|| opts.get("packageName"))
        .unwrap_or("openapi-node-cli");
    let mut clean: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    while clean.contains("--") {
        clean = clean.replace("--", "-");
    }
    clean = clean.trim_matches(|c| c == '-' || c == '_').to_string();
    if clean.is_empty() {
        "openapi-node-cli".to_string()
    } else {
        clean
    }
}

fn value_type_str(ty: &TypeRef) -> &'static str {
    match &ty.kind {
        TypeKind::Integer | TypeKind::Long => "integer",
        TypeKind::Float | TypeKind::Double | TypeKind::Number => "number",
        TypeKind::Boolean => "boolean",
        TypeKind::Array(inner) => value_type_str(inner),
        _ => "string",
    }
}

struct TsParamPlan {
    wire_name: String,
    flag_name: String,
    location: &'static str,
    value_type: &'static str,
    required: bool,
    is_array: bool,
    delimiter: &'static str,
}

struct TsCmdPlan {
    subcommand: String,
    aliases: Vec<String>,
    method: String,
    path: String,
    summary: String,
    params: Vec<TsParamPlan>,
    body_kind: &'static str,
    body_content_type: String,
    body_required: bool,
    api_key_schemes: Vec<(String, &'static str)>,
}

fn banner_block(ir: &Ir) -> String {
    banner_lines(ir)
        .into_iter()
        .map(|l| {
            if l.is_empty() {
                " *".to_string()
            } else {
                format!(" * {}", l.replace("*/", "* /"))
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn generate(ir: &Ir, opts: &GeneratorOptions) -> Result<GeneratedSdk> {
    let pkg = package_name(opts);
    let banner = banner_block(ir);
    let mut files = BTreeMap::new();

    files.insert(
        "runtime.ts".to_string(),
        TS_NODE_CLI_RUNTIME.replace("{{BANNER}}", &banner),
    );

    let groups = ir.operations_by_tag();
    let mut used_top_symbols: BTreeSet<String> = TS_NODE_CLI_EXPORTS
        .iter()
        .map(|s| (*s).to_string())
        .collect();
    let mut used_subcommands: BTreeSet<String> = [
        "help".to_string(),
        "version".to_string(),
        "list-commands".to_string(),
    ]
    .into_iter()
    .collect();

    let mut operations = BTreeMap::new();
    let mut tag_modules: Vec<(String, String)> = Vec::new();

    let mut api_index = Code::new("    ");
    api_index.line("/* tslint:disable */");
    api_index.line("/* eslint-disable */");

    for (tag, ops) in &groups {
        let base_api = api_class_name(tag);
        let module_base = dedupe(&format!("{base_api}Commands"), &mut used_top_symbols);
        let export_const = dedupe(
            &format!("{}Commands", ts_property_name(&base_api)),
            &mut used_top_symbols,
        );

        let mut plans = Vec::with_capacity(ops.len());
        for op in ops {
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
                let loc = p.location.as_str();
                let base_flag = format!("--{loc}-{}", kebab_case(&p.name));
                let flag_name = dedupe(&base_flag, &mut used_flags);
                param_plans.push(TsParamPlan {
                    wire_name: p.name.clone(),
                    flag_name,
                    location: loc,
                    value_type: value_type_str(&p.ty),
                    required: p.required,
                    is_array: matches!(p.ty.kind, TypeKind::Array(_)),
                    delimiter: p.delimiter().unwrap_or(""),
                });
            }

            let (body_kind, body_content_type, body_required) = match &op.body {
                Some(b) => {
                    for f in &b.form_fields {
                        let base_flag = format!("--form-{}", kebab_case(&f.name));
                        let flag_name = dedupe(&base_flag, &mut used_flags);
                        param_plans.push(TsParamPlan {
                            wire_name: f.name.clone(),
                            flag_name,
                            location: "form",
                            value_type: value_type_str(&f.ty),
                            required: f.required,
                            is_array: matches!(f.ty.kind, TypeKind::Array(_)),
                            delimiter: "",
                        });
                    }
                    let bk = match b.kind {
                        BodyKind::Json => "json",
                        BodyKind::Text => "text",
                        BodyKind::Binary => "binary",
                        BodyKind::FormUrlEncoded => "form",
                        BodyKind::Multipart => "multipart",
                    };
                    (bk, b.content_type.clone(), b.required)
                }
                None => ("", String::new(), false),
            };

            let mut api_key_schemes = Vec::new();
            for sname in &op.security {
                if let Some(SecurityScheme::ApiKey { name, location }) =
                    ir.security_schemes.get(sname)
                {
                    api_key_schemes.push((name.clone(), location.as_str()));
                }
            }

            let summary = op
                .summary
                .as_deref()
                .map(comment_text)
                .unwrap_or_else(|| format!("{} {}", op.method, op.path));

            plans.push(TsCmdPlan {
                subcommand: subcmd,
                aliases,
                method: op.method.clone(),
                path: op.path.clone(),
                summary,
                params: param_plans,
                body_kind,
                body_content_type,
                body_required,
                api_key_schemes,
            });
        }

        let cmd_src = emit_tag_commands_file(&banner, tag, &export_const, &plans);
        files.insert(format!("apis/{module_base}.ts"), cmd_src);
        api_index.line(format!("export * from './{module_base}';"));
        tag_modules.push((module_base, export_const));
    }

    if !groups.is_empty() {
        files.insert("apis/index.ts".to_string(), api_index.finish());
    }

    files.insert(
        "commands.ts".to_string(),
        emit_commands_file(ir, &banner, &pkg, &tag_modules),
    );
    files.insert("cli.ts".to_string(), emit_cli_entry(&banner));
    files.insert("index.ts".to_string(), emit_index_file(!groups.is_empty()));
    files.insert("package.json".to_string(), package_json(ir, &pkg));
    files.insert("tsconfig.json".to_string(), tsconfig_json());
    files.insert("README.md".to_string(), readme_file(ir, &pkg, &operations));

    // Record IR model names deterministically for SDK metadata.
    let mut models = BTreeMap::new();
    for ir_name in ir.models.keys() {
        let m = pascal_case(ir_name);
        models.insert(
            ir_name.clone(),
            if m.is_empty() { "Model".into() } else { m },
        );
    }

    Ok(GeneratedSdk {
        target: "typescript-node-cli".to_string(),
        files,
        models,
        operations,
        warnings: Vec::new(),
    })
}

fn emit_tag_commands_file(
    banner: &str,
    tag: &str,
    export_const: &str,
    plans: &[TsCmdPlan],
) -> String {
    let mut c = Code::new("    ");
    c.line("/* tslint:disable */");
    c.line("/* eslint-disable */");
    c.line("/**");
    for line in banner.lines() {
        c.line(line);
    }
    c.line(" */");
    c.blank();
    c.line("import type { CommandSpec } from '../runtime';");
    c.blank();
    c.line(format!(
        "/** Generated CLI command specs for tag `{}`. */",
        comment_text(tag)
    ));
    c.line(format!(
        "export const {export_const}: ReadonlyArray<CommandSpec> = ["
    ));
    c.indent();
    for op in plans {
        c.line("{");
        c.indent();
        c.line(format!("name: {},", ts_string(&op.subcommand)));
        let aliases = op
            .aliases
            .iter()
            .map(|a| ts_string(a))
            .collect::<Vec<_>>()
            .join(", ");
        c.line(format!("aliases: [{aliases}],"));
        c.line(format!("method: {},", ts_string(&op.method)));
        c.line(format!("path: {},", ts_string(&op.path)));
        c.line(format!("summary: {},", ts_string(&op.summary)));
        if op.params.is_empty() {
            c.line("params: [],");
        } else {
            c.line("params: [");
            c.indent();
            for p in &op.params {
                c.line(format!(
                    "{{ wireName: {}, flagName: {}, location: {}, valueType: {}, required: {}, isArray: {}, delimiter: {} }},",
                    ts_string(&p.wire_name),
                    ts_string(&p.flag_name),
                    ts_string(p.location),
                    ts_string(p.value_type),
                    p.required,
                    p.is_array,
                    ts_string(p.delimiter),
                ));
            }
            c.dedent();
            c.line("],");
        }
        c.line(format!("bodyKind: {},", ts_string(op.body_kind)));
        c.line(format!(
            "bodyContentType: {},",
            ts_string(&op.body_content_type)
        ));
        c.line(format!("bodyRequired: {},", op.body_required));
        if op.api_key_schemes.is_empty() {
            c.line("apiKeySchemes: [],");
        } else {
            c.line("apiKeySchemes: [");
            c.indent();
            for (name, loc) in &op.api_key_schemes {
                c.line(format!(
                    "{{ name: {}, location: {} }},",
                    ts_string(name),
                    ts_string(loc),
                ));
            }
            c.dedent();
            c.line("],");
        }
        c.dedent();
        c.line("},");
    }
    c.dedent();
    c.line("];");
    c.finish()
}

fn emit_commands_file(
    ir: &Ir,
    banner: &str,
    pkg: &str,
    tag_modules: &[(String, String)],
) -> String {
    let mut c = Code::new("    ");
    c.line("/* tslint:disable */");
    c.line("/* eslint-disable */");
    c.line("/**");
    for line in banner.lines() {
        c.line(line);
    }
    c.line(" */");
    c.blank();
    c.line("import type { CliConfig, CommandSpec } from './runtime';");
    for (module_base, export_const) in tag_modules {
        c.line(format!(
            "import {{ {export_const} }} from './apis/{module_base}';"
        ));
    }
    c.blank();
    let default_base = if ir.base_path.trim().is_empty() {
        "http://127.0.0.1:8080"
    } else {
        ir.base_path.trim().trim_end_matches('/')
    };
    if tag_modules.is_empty() {
        c.line("export const ALL_COMMANDS: ReadonlyArray<CommandSpec> = [];");
    } else {
        c.line("export const ALL_COMMANDS: ReadonlyArray<CommandSpec> = [");
        c.indent();
        for (_, export_const) in tag_modules {
            c.line(format!("...{export_const},"));
        }
        c.dedent();
        c.line("];");
    }
    c.blank();
    c.line("export const CLI_CONFIG: CliConfig = {");
    c.indent();
    c.line(format!("binName: {},", ts_string(pkg)));
    c.line(format!("apiTitle: {},", ts_string(&ir.title)));
    c.line(format!("apiVersion: {},", ts_string(&ir.version)));
    c.line(format!("defaultBaseUrl: {},", ts_string(default_base)));
    c.line("commands: ALL_COMMANDS,");
    c.dedent();
    c.line("};");
    c.finish()
}

fn emit_cli_entry(banner: &str) -> String {
    let mut c = Code::new("    ");
    c.line("#!/usr/bin/env node");
    c.line("/* tslint:disable */");
    c.line("/* eslint-disable */");
    c.line("/**");
    for line in banner.lines() {
        c.line(line);
    }
    c.line(" */");
    c.blank();
    c.line("import { CLI_CONFIG } from './commands';");
    c.line("import { runCliAndExit } from './runtime';");
    c.blank();
    c.line("void runCliAndExit(CLI_CONFIG);");
    c.finish()
}

fn emit_index_file(has_apis: bool) -> String {
    let mut c = Code::new("    ");
    c.line("/* tslint:disable */");
    c.line("/* eslint-disable */");
    c.line("export * from './runtime';");
    c.line("export * from './commands';");
    if has_apis {
        c.line("export * from './apis/index';");
    }
    c.finish()
}

fn package_json(ir: &Ir, pkg: &str) -> String {
    let version = if ir.version.chars().filter(|c| *c == '.').count() == 2
        && ir
            .version
            .split('.')
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
    {
        ir.version.clone()
    } else {
        "0.1.0".to_string()
    };
    let manifest = serde_json::json!({
        "name": pkg,
        "version": version,
        "description": format!("Zero-dependency TypeScript / Node CLI client for {}", ir.title),
        "main": "./dist/index.js",
        "bin": {
            pkg: "./dist/cli.js"
        },
        "scripts": {
            "build": "tsc -p tsconfig.json",
            "start": "node dist/cli.js"
        },
        "engines": {
            "node": ">=22.0.0"
        },
        "dependencies": {}
    });
    serde_json::to_string_pretty(&manifest).unwrap_or_else(|_| "{}".to_string()) + "\n"
}

fn tsconfig_json() -> String {
    let cfg = serde_json::json!({
        "compilerOptions": {
            "target": "ES2022",
            "module": "CommonJS",
            "lib": ["ES2022", "DOM"],
            "strict": true,
            "esModuleInterop": true,
            "skipLibCheck": true,
            "outDir": "./dist"
        },
        "include": ["**/*.ts"]
    });
    serde_json::to_string_pretty(&cfg).unwrap_or_else(|_| "{}".to_string()) + "\n"
}

fn readme_file(ir: &Ir, pkg: &str, operations: &BTreeMap<String, String>) -> String {
    let mut md = String::new();
    md.push_str(&format!(
        "# {} — TypeScript / Node CLI Client (`{pkg}`)\n\n",
        ir.title
    ));
    md.push_str(&format!(
        "Zero-external-dependency strict TypeScript / Node 22/24 CLI client generated from OpenAPI `{}` (uses built-in Node `fetch`).\n\n",
        ir.version
    ));
    md.push_str("## Build & Run\n\n```bash\n");
    md.push_str("npx tsc -p tsconfig.json\n");
    md.push_str("node dist/cli.js --help\n```\n\n");
    md.push_str(&format!("## Subcommands ({})\n\n", operations.len()));
    for (op_id, subcmd) in operations {
        md.push_str(&format!("- `{subcmd}` (operationId: `{op_id}`)\n"));
    }
    md
}

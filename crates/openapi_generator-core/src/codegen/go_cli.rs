//! `go-cli` generator: zero-external-dependency Go 1.22+ CLI package (`cmd/<pkg>/main.go`,
//! `go.mod`, `internal/cli/*`) for any OpenAPI 3.0 / 3.1 / Swagger 2.0 specification.
//!
//! Emits subcommands per `operationId` with typed `--base-url`, `--bearer-token`, `--api-key`,
//! `--basic-auth`, `--path-*`, `--query-*`, `--header-*`, `--cookie-*`, `--form-*`, and
//! `--body-json`, pretty-printed JSON stdout, and non-zero exit codes on HTTP 4xx/5xx.

use super::{banner_lines, Code};
use crate::error::Result;
use crate::ir::*;
use crate::naming::{
    comment_text, dedupe, dq_string, go_exported, snake_case, starts_with_digit, GO_KEYWORDS,
};
use crate::{GeneratedSdk, GeneratorOptions};
use std::collections::{BTreeMap, BTreeSet};

const GO_CLI_RUNTIME: &str = include_str!("assets/go_cli_runtime.go");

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
        .unwrap_or("openapicli");
    let mut clean: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
        .map(|c| c.to_ascii_lowercase())
        .collect();
    if clean.is_empty() {
        clean = "openapicli".to_string();
    }
    if starts_with_digit(&clean) || GO_KEYWORDS.contains(&clean.as_str()) {
        clean = format!("cli{clean}");
    }
    clean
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

struct GoParamPlan {
    wire_name: String,
    flag_name: String,
    location: &'static str,
    value_type: &'static str,
    required: bool,
    is_array: bool,
    delimiter: &'static str,
}

struct GoCmdPlan {
    subcommand: String,
    aliases: Vec<String>,
    method: String,
    path: String,
    summary: String,
    params: Vec<GoParamPlan>,
    body_kind: &'static str,
    body_content_type: String,
    body_required: bool,
    api_key_schemes: Vec<(String, &'static str)>,
}

pub fn generate(ir: &Ir, opts: &GeneratorOptions) -> Result<GeneratedSdk> {
    let pkg = package_name(opts);
    let module_path = opts
        .get("moduleName")
        .or_else(|| opts.get("gitRepoId"))
        .map(str::to_string)
        .unwrap_or_else(|| format!("github.com/openapi-generator-rs/{pkg}"));

    let mut files = BTreeMap::new();
    files.insert(
        "go.mod".to_string(),
        format!("module {module_path}\n\ngo 1.22\n"),
    );

    // Zero-external-dependency Go stdlib CLI runtime
    let mut rt_buf = String::new();
    rt_buf.push_str("/*\n");
    for line in banner_lines(ir) {
        rt_buf.push_str(&line);
        rt_buf.push('\n');
    }
    rt_buf.push_str("*/\n\n");
    rt_buf.push_str(GO_CLI_RUNTIME);
    files.insert("internal/cli/runtime.go".to_string(), rt_buf);

    // Per-tag CLI command specification files under `internal/cli/`
    let groups = ir.operations_by_tag();
    let mut used_files: BTreeSet<String> = ["runtime".to_string(), "dispatch".to_string()]
        .into_iter()
        .collect();
    let mut used_funcs: BTreeSet<String> = [
        "Run".to_string(),
        "AllCommands".to_string(),
        "parseArgs".to_string(),
        "executeCommand".to_string(),
        "runDispatcher".to_string(),
    ]
    .into_iter()
    .collect();
    let mut used_subcommands: BTreeSet<String> = [
        "help".to_string(),
        "version".to_string(),
        "list-commands".to_string(),
    ]
    .into_iter()
    .collect();

    let mut operations = BTreeMap::new();
    let mut tag_fns: Vec<String> = Vec::new();

    for (tag, ops) in &groups {
        let tag_snake = snake_case(tag);
        let mut fbase = if tag_snake.is_empty() {
            "commands_default".to_string()
        } else {
            format!("commands_{tag_snake}")
        };
        if fbase.ends_with("_test") {
            fbase.push_str("_cmd");
        }
        let file_base = dedupe(&fbase, &mut used_files);
        let fn_name = dedupe(
            &format!(
                "commandsFor{}",
                go_exported(if tag.is_empty() { "default" } else { tag })
            ),
            &mut used_funcs,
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
                param_plans.push(GoParamPlan {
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
                        param_plans.push(GoParamPlan {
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

            plans.push(GoCmdPlan {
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

        let cmd_src = emit_tag_commands_file(ir, tag, &fn_name, &plans);
        files.insert(format!("internal/cli/{file_base}.go"), cmd_src);
        tag_fns.push(fn_name);
    }

    files.insert(
        "internal/cli/dispatch.go".to_string(),
        emit_dispatch_file(ir, &pkg, &tag_fns),
    );
    files.insert(
        format!("cmd/{pkg}/main.go"),
        emit_main_file(ir, &module_path),
    );
    files.insert("README.md".to_string(), readme_file(ir, &pkg, &operations));

    // Record IR model names so metadata remains deterministic and complete.
    let mut models = BTreeMap::new();
    for ir_name in ir.models.keys() {
        models.insert(ir_name.clone(), go_exported(ir_name));
    }

    Ok(GeneratedSdk {
        target: "go-cli".to_string(),
        files,
        models,
        operations,
        warnings: Vec::new(),
    })
}

fn emit_header(ir: &Ir, pkg: &str, c: &mut Code) {
    c.line("/*");
    for line in banner_lines(ir) {
        c.line(line);
    }
    c.line("*/");
    c.blank();
    c.line(format!("package {pkg}"));
    c.blank();
}

fn emit_tag_commands_file(ir: &Ir, tag: &str, fn_name: &str, plans: &[GoCmdPlan]) -> String {
    let mut c = Code::new("\t");
    emit_header(ir, "cli", &mut c);
    c.line(format!(
        "// {fn_name} returns CLI command specs for tag `{}`.",
        comment_text(tag)
    ));
    c.line(format!("func {fn_name}() []CommandSpec {{"));
    c.indent();
    c.line("return []CommandSpec{");
    c.indent();
    for op in plans {
        c.line("{");
        c.indent();
        c.line(format!("Name:            {},", dq_string(&op.subcommand)));
        if !op.aliases.is_empty() {
            let alias_list = op
                .aliases
                .iter()
                .map(|a| dq_string(a))
                .collect::<Vec<_>>()
                .join(", ");
            c.line(format!("Aliases:         []string{{{alias_list}}},"));
        }
        c.line(format!("Method:          {},", dq_string(&op.method)));
        c.line(format!("Path:            {},", dq_string(&op.path)));
        c.line(format!("Summary:         {},", dq_string(&op.summary)));
        if !op.body_kind.is_empty() {
            c.line(format!("BodyKind:        {},", dq_string(op.body_kind)));
            c.line(format!(
                "BodyContentType: {},",
                dq_string(&op.body_content_type)
            ));
            c.line(format!("BodyRequired:    {},", op.body_required));
        }
        if !op.params.is_empty() {
            c.line("Params: []ParamSpec{");
            c.indent();
            for p in &op.params {
                c.line(format!(
                    "{{WireName: {}, FlagName: {}, Location: {}, ValueType: {}, Required: {}, IsArray: {}, Delimiter: {}}},",
                    dq_string(&p.wire_name),
                    dq_string(&p.flag_name),
                    dq_string(p.location),
                    dq_string(p.value_type),
                    p.required,
                    p.is_array,
                    dq_string(p.delimiter),
                ));
            }
            c.dedent();
            c.line("},");
        }
        if !op.api_key_schemes.is_empty() {
            c.line("APIKeySchemes: []APIKeyScheme{");
            c.indent();
            for (name, loc) in &op.api_key_schemes {
                c.line(format!(
                    "{{Name: {}, Location: {}}},",
                    dq_string(name),
                    dq_string(loc),
                ));
            }
            c.dedent();
            c.line("},");
        }
        c.dedent();
        c.line("},");
    }
    c.dedent();
    c.line("}");
    c.dedent();
    c.line("}");
    c.finish()
}

fn emit_dispatch_file(ir: &Ir, pkg: &str, tag_fns: &[String]) -> String {
    let mut c = Code::new("\t");
    emit_header(ir, "cli", &mut c);
    let default_base = if ir.base_path.trim().is_empty() {
        "http://127.0.0.1:8080"
    } else {
        ir.base_path.trim().trim_end_matches('/')
    };

    c.line(format!(
        "const defaultBaseURL = {}",
        dq_string(default_base)
    ));
    c.line(format!("const binName = {}", dq_string(pkg)));
    c.line(format!("const apiTitle = {}", dq_string(&ir.title)));
    c.line(format!("const apiVersion = {}", dq_string(&ir.version)));
    c.blank();

    c.line("// AllCommands returns every generated CLI subcommand across all OpenAPI tags.");
    c.line("func AllCommands() []CommandSpec {");
    c.indent();
    c.line("var cmds []CommandSpec");
    for f in tag_fns {
        c.line(format!("cmds = append(cmds, {f}()...)"));
    }
    c.line("return cmds");
    c.dedent();
    c.line("}");
    c.blank();

    c.line(
        "// Run executes the generated CLI with the provided arguments and returns an exit code.",
    );
    c.line("func Run(args []string) int {");
    c.indent();
    c.line(
        "return runDispatcher(binName, apiTitle, apiVersion, defaultBaseURL, AllCommands(), args)",
    );
    c.dedent();
    c.line("}");
    c.finish()
}

fn emit_main_file(ir: &Ir, module_path: &str) -> String {
    let mut c = Code::new("\t");
    emit_header(ir, "main", &mut c);
    c.line("import (");
    c.indent();
    c.line("\"os\"");
    c.blank();
    c.line(dq_string(&format!("{module_path}/internal/cli")));
    c.dedent();
    c.line(")");
    c.blank();
    c.line("func main() {");
    c.indent();
    c.line("os.Exit(cli.Run(os.Args[1:]))");
    c.dedent();
    c.line("}");
    c.finish()
}

fn readme_file(ir: &Ir, pkg: &str, operations: &BTreeMap<String, String>) -> String {
    let mut md = String::new();
    md.push_str(&format!("# {} — Go CLI Client (`{pkg}`)\n\n", ir.title));
    md.push_str(&format!(
        "Zero-external-dependency Go 1.22+ CLI client generated from OpenAPI `{}`.\n\n",
        ir.version
    ));
    md.push_str("## Build & Run\n\n```bash\n");
    md.push_str(&format!("go build -o {pkg} ./cmd/{pkg}\n"));
    md.push_str(&format!("./{pkg} --help\n```\n\n"));
    md.push_str(&format!("## Subcommands ({})\n\n", operations.len()));
    for (op_id, subcmd) in operations {
        md.push_str(&format!("- `{subcmd}` (operationId: `{op_id}`)\n"));
    }
    md
}

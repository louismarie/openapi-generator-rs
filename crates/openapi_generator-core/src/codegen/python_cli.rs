//! `python-cli` generator: idiomatic zero-dependency Python 3.12+ CLI client (`cli.py`,
//! `<pkg>/runtime.py`, `<pkg>/commands.py`, `<pkg>/apis/*_commands.py`, `pyproject.toml`) using
//! stdlib `argparse` + `urllib.request` (zero external pip packages!).
//!
//! Emits subcommands per `operationId` with typed `--base-url`, `--bearer-token`, `--api-key`,
//! `--basic-auth`, `--path-*`, `--query-*`, `--header-*`, `--cookie-*`, `--form-*`, and
//! `--body-json`, pretty-printed JSON stdout, and non-zero exit codes on HTTP 4xx/5xx.
//!
//! Verified with `python3 -m py_compile` + runtime CLI check across all fixtures and live
//! `python-cli <-> python-stdlib-server` tests.

use super::{banner_lines, Code};
use crate::error::Result;
use crate::ir::*;
use crate::naming::{
    comment_text, dedupe, dq_string, pascal_case, py_identifier, snake_case, starts_with_digit,
    PY_KEYWORDS,
};
use crate::{GeneratedSdk, GeneratorOptions};
use std::collections::{BTreeMap, BTreeSet};

const PYTHON_CLI_RUNTIME: &str = include_str!("assets/python_cli_runtime.py");

const GLOBAL_FLAGS: &[&str] = &[
    "--help",
    "--base-url",
    "--bearer-token",
    "--basic-auth",
    "--api-key",
    "--api-key-header",
    "--header",
    "--timeout-ms",
    "--body-json",
    "--body-file",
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
        .or_else(|| opts.get("packageName"))
        .unwrap_or("openapi_cli");
    let mut name = py_identifier(raw);
    if name.is_empty() || starts_with_digit(&name) || PY_KEYWORDS.contains(&name.as_str()) {
        name = "openapi_cli".to_string();
    }
    name
}

fn tag_module_name(tag: &str) -> String {
    let mut base = snake_case(tag);
    if base.is_empty() {
        base = "default".to_string();
    }
    if starts_with_digit(&base) {
        base = format!("api_{base}");
    }
    format!("{base}_commands")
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

struct PyParamPlan {
    wire_name: String,
    flag_name: String,
    location: &'static str,
    value_type: &'static str,
    required: bool,
    is_array: bool,
    delimiter: &'static str,
}

struct PyCmdPlan {
    subcommand: String,
    aliases: Vec<String>,
    method: String,
    path: String,
    summary: String,
    params: Vec<PyParamPlan>,
    body_kind: &'static str,
    body_content_type: String,
    body_required: bool,
    api_key_schemes: Vec<(String, &'static str)>,
}

fn banner_block(ir: &Ir) -> String {
    banner_lines(ir)
        .into_iter()
        .map(|l| format!("    {}", comment_text(&l)))
        .collect::<Vec<_>>()
        .join("\n")
}

fn emit_py_header(c: &mut Code, banner: &str) {
    c.line("# coding: utf-8");
    c.blank();
    c.line("\"\"\"");
    for line in banner.lines() {
        c.line(line);
    }
    c.line("\"\"\"");
    c.blank();
    c.line("from __future__ import annotations");
    c.blank();
}

pub fn generate(ir: &Ir, opts: &GeneratorOptions) -> Result<GeneratedSdk> {
    let pkg = package_name(opts);
    let banner = banner_block(ir);
    let mut files = BTreeMap::new();

    files.insert(
        format!("{pkg}/runtime.py"),
        PYTHON_CLI_RUNTIME.replace("{{BANNER}}", &banner),
    );

    let groups = ir.operations_by_tag();
    let mut used_modules: BTreeSet<String> = [
        "__init__".to_string(),
        "runtime".to_string(),
        "commands".to_string(),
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
    let mut tag_modules: Vec<String> = Vec::new();

    for (tag, ops) in &groups {
        let module_name = dedupe(&tag_module_name(tag), &mut used_modules);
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

            let mut used_flags: BTreeSet<String> =
                GLOBAL_FLAGS.iter().map(|s| (*s).to_string()).collect();
            let mut param_plans = Vec::new();
            for p in &op.params {
                let loc = p.location.as_str();
                let base_flag = format!("--{loc}-{}", kebab_case(&p.name));
                let flag_name = dedupe(&base_flag, &mut used_flags);
                param_plans.push(PyParamPlan {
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
                        param_plans.push(PyParamPlan {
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

            plans.push(PyCmdPlan {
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

        let cmd_src = emit_tag_commands_file(&pkg, &banner, tag, &plans);
        files.insert(format!("{pkg}/apis/{module_name}.py"), cmd_src);
        tag_modules.push(module_name);
    }

    files.insert(
        format!("{pkg}/apis/__init__.py"),
        emit_apis_init(&banner, &tag_modules),
    );
    files.insert(
        format!("{pkg}/commands.py"),
        emit_commands_file(ir, &pkg, &banner, &tag_modules),
    );
    files.insert(format!("{pkg}/__init__.py"), emit_pkg_init(&pkg, &banner));
    files.insert("cli.py".to_string(), emit_cli_entry(&pkg, &banner));
    files.insert("pyproject.toml".to_string(), pyproject_toml(ir, &pkg));
    files.insert("README.md".to_string(), readme_file(ir, &pkg, &operations));

    let mut models = BTreeMap::new();
    for ir_name in ir.models.keys() {
        let m = pascal_case(ir_name);
        models.insert(
            ir_name.clone(),
            if m.is_empty() { "Model".into() } else { m },
        );
    }

    Ok(GeneratedSdk {
        target: "python-cli".to_string(),
        files,
        models,
        operations,
        warnings: Vec::new(),
    })
}

fn emit_tag_commands_file(pkg: &str, banner: &str, tag: &str, plans: &[PyCmdPlan]) -> String {
    let mut c = Code::new("    ");
    emit_py_header(&mut c, banner);
    c.line(format!(
        "from {pkg}.runtime import ApiKeyScheme, CommandSpec, ParamSpec"
    ));
    c.blank();
    c.line(format!(
        "# Generated CLI command specs for tag `{}`.",
        comment_text(tag)
    ));
    c.line("COMMANDS: tuple[CommandSpec, ...] = (");
    c.indent();
    for op in plans {
        c.line("CommandSpec(");
        c.indent();
        c.line(format!("name={},", dq_string(&op.subcommand)));
        if op.aliases.is_empty() {
            c.line("aliases=(),");
        } else {
            let aliases = op
                .aliases
                .iter()
                .map(|a| dq_string(a))
                .collect::<Vec<_>>()
                .join(", ");
            c.line(format!("aliases=({aliases},),"));
        }
        c.line(format!("method={},", dq_string(&op.method)));
        c.line(format!("path={},", dq_string(&op.path)));
        c.line(format!("summary={},", dq_string(&op.summary)));
        if op.params.is_empty() {
            c.line("params=(),");
        } else {
            c.line("params=(");
            c.indent();
            for p in &op.params {
                c.line(format!(
                    "ParamSpec(wire_name={}, flag_name={}, location={}, value_type={}, required={}, is_array={}, delimiter={}),",
                    dq_string(&p.wire_name),
                    dq_string(&p.flag_name),
                    dq_string(p.location),
                    dq_string(p.value_type),
                    if p.required { "True" } else { "False" },
                    if p.is_array { "True" } else { "False" },
                    dq_string(p.delimiter),
                ));
            }
            c.dedent();
            c.line("),");
        }
        c.line(format!("body_kind={},", dq_string(op.body_kind)));
        c.line(format!(
            "body_content_type={},",
            dq_string(&op.body_content_type)
        ));
        c.line(format!(
            "body_required={},",
            if op.body_required { "True" } else { "False" }
        ));
        if op.api_key_schemes.is_empty() {
            c.line("api_key_schemes=(),");
        } else {
            c.line("api_key_schemes=(");
            c.indent();
            for (name, loc) in &op.api_key_schemes {
                c.line(format!(
                    "ApiKeyScheme(name={}, location={}),",
                    dq_string(name),
                    dq_string(loc),
                ));
            }
            c.dedent();
            c.line("),");
        }
        c.dedent();
        c.line("),");
    }
    c.dedent();
    c.line(")");
    c.finish()
}

fn emit_apis_init(banner: &str, tag_modules: &[String]) -> String {
    let mut c = Code::new("    ");
    emit_py_header(&mut c, banner);
    if tag_modules.is_empty() {
        c.line("__all__: list[str] = []");
    } else {
        for m in tag_modules {
            c.line(format!("from . import {m}"));
        }
        c.blank();
        c.line("__all__ = [");
        c.indent();
        for m in tag_modules {
            c.line(format!("{},", dq_string(m)));
        }
        c.dedent();
        c.line("]");
    }
    c.finish()
}

fn emit_commands_file(ir: &Ir, pkg: &str, banner: &str, tag_modules: &[String]) -> String {
    let mut c = Code::new("    ");
    emit_py_header(&mut c, banner);
    c.line("from typing import Sequence");
    c.line(format!(
        "from {pkg}.runtime import CliConfig, CommandSpec, run_cli"
    ));
    for m in tag_modules {
        c.line(format!("from {pkg}.apis.{m} import COMMANDS as _{m}"));
    }
    c.blank();
    let default_base = if ir.base_path.trim().is_empty() {
        "http://127.0.0.1:8080"
    } else {
        ir.base_path.trim().trim_end_matches('/')
    };
    if tag_modules.is_empty() {
        c.line("ALL_COMMANDS: tuple[CommandSpec, ...] = ()");
    } else {
        c.line("ALL_COMMANDS: tuple[CommandSpec, ...] = (");
        c.indent();
        for m in tag_modules {
            c.line(format!("*_{m},"));
        }
        c.dedent();
        c.line(")");
    }
    c.blank();
    c.line("CLI_CONFIG = CliConfig(");
    c.indent();
    c.line("bin_name=\"cli.py\",");
    c.line(format!("api_title={},", dq_string(&ir.title)));
    c.line(format!("api_version={},", dq_string(&ir.version)));
    c.line(format!("default_base_url={},", dq_string(default_base)));
    c.line("commands=ALL_COMMANDS,");
    c.dedent();
    c.line(")");
    c.blank();
    c.line("def main(argv: Sequence[str] | None = None) -> int:");
    c.indent();
    c.line("return run_cli(CLI_CONFIG, argv)");
    c.dedent();
    c.finish()
}

fn emit_pkg_init(pkg: &str, banner: &str) -> String {
    let mut c = Code::new("    ");
    emit_py_header(&mut c, banner);
    c.line(format!(
        "from {pkg}.commands import ALL_COMMANDS, CLI_CONFIG, main"
    ));
    c.line(format!(
        "from {pkg}.runtime import ApiKeyScheme, CliConfig, CommandSpec, ParamSpec, format_body, run_cli"
    ));
    c.blank();
    c.line("__all__ = [");
    c.indent();
    for sym in [
        "ALL_COMMANDS",
        "ApiKeyScheme",
        "CLI_CONFIG",
        "CliConfig",
        "CommandSpec",
        "ParamSpec",
        "format_body",
        "main",
        "run_cli",
    ] {
        c.line(format!("{},", dq_string(sym)));
    }
    c.dedent();
    c.line("]");
    c.finish()
}

fn emit_cli_entry(pkg: &str, banner: &str) -> String {
    let mut c = Code::new("    ");
    c.line("#!/usr/bin/env python3");
    emit_py_header(&mut c, banner);
    c.line("from pathlib import Path");
    c.line("import sys");
    c.blank();
    c.line("_ROOT = str(Path(__file__).resolve().parent)");
    c.line("if _ROOT not in sys.path:");
    c.indent();
    c.line("sys.path.insert(0, _ROOT)");
    c.dedent();
    c.blank();
    c.line(format!("from {pkg}.commands import main"));
    c.blank();
    c.line("if __name__ == \"__main__\":");
    c.indent();
    c.line("raise SystemExit(main())");
    c.dedent();
    c.finish()
}

fn pyproject_toml(ir: &Ir, pkg: &str) -> String {
    let script_name = pkg.replace('_', "-");
    format!(
        "[build-system]\nrequires = [\"setuptools>=61.0\"]\nbuild-backend = \"setuptools.build_meta\"\n\n[project]\nname = {}\nversion = {}\ndescription = {}\nrequires-python = \">=3.12\"\ndependencies = []\n\n[project.scripts]\n{} = {}\n\n[tool.setuptools.packages.find]\ninclude = [{}]\n",
        dq_string(&script_name),
        dq_string(&ir.version),
        dq_string(&format!("Zero-dependency Python 3.12+ CLI client for {}", ir.title)),
        dq_string(&script_name),
        dq_string(&format!("{pkg}.commands:main")),
        dq_string(&format!("{pkg}*")),
    )
}

fn readme_file(ir: &Ir, pkg: &str, operations: &BTreeMap<String, String>) -> String {
    let mut md = String::new();
    md.push_str(&format!(
        "# {} — Python 3.12+ CLI Client (`{pkg}`)\n\n",
        ir.title
    ));
    md.push_str(&format!(
        "Zero-dependency Python 3.12+ CLI client generated from OpenAPI `{}` (uses stdlib `argparse` + `urllib.request`; zero external pip dependencies).\n\n",
        ir.version
    ));
    md.push_str("## Run\n\n```bash\n");
    md.push_str("python3 cli.py --help\n```\n\n");
    md.push_str(&format!("## Subcommands ({})\n\n", operations.len()));
    for (op_id, subcmd) in operations {
        md.push_str(&format!("- `{subcmd}` (operationId: `{op_id}`)\n"));
    }
    md
}

//! `php-cli` generator: zero-dependency strict PHP 8.3 (`declare(strict_types=1);`) CLI client
//! (`cli.php`, `lib/CliRuntime.php`, `lib/CommandRegistry.php`, `lib/Api/*Commands.php`,
//! `lib/autoload.php`, `composer.json`) using built-in `stream_context_create` / `file_get_contents`
//! (zero Composer or `ext-curl` dependencies!).
//!
//! Emits subcommands per `operationId` with typed `--base-url`, `--bearer-token`, `--api-key`,
//! `--basic-auth`, `--path-*`, `--query-*`, `--header-*`, `--cookie-*`, `--form-*`, and
//! `--body-json`, pretty-printed JSON stdout, and non-zero exit codes on HTTP 4xx/5xx.
//!
//! Verified with `php -l` (PHP 8.3) and live `php-cli <-> php-server` (`php -S`) tests.

use super::php::{api_class_name, dedupe_ci, php_string, resolve_namespace_with_default};
use super::{banner_lines, Code};
use crate::error::Result;
use crate::ir::*;
use crate::naming::{comment_text, dedupe, pascal_case, snake_case};
use crate::{GeneratedSdk, GeneratorOptions};
use std::collections::{BTreeMap, BTreeSet};

const PHP_CLI_RUNTIME: &str = include_str!("assets/php_cli_runtime.php");

fn kebab_case(s: &str) -> String {
    let sc = snake_case(s);
    if sc.is_empty() {
        "op".to_string()
    } else {
        sc.replace('_', "-")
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

struct PhpParamPlan {
    wire_name: String,
    flag_name: String,
    location: &'static str,
    value_type: &'static str,
    required: bool,
    is_array: bool,
    delimiter: &'static str,
}

struct PhpCmdPlan {
    subcommand: String,
    aliases: Vec<String>,
    method: String,
    path: String,
    summary: String,
    params: Vec<PhpParamPlan>,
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
    let root_ns = resolve_namespace_with_default(opts, "OpenAPI\\Cli");
    let banner = banner_block(ir);
    let mut files = BTreeMap::new();

    files.insert("composer.json".to_string(), composer_json(ir, &root_ns));
    files.insert(
        "lib/autoload.php".to_string(),
        autoload_php(&root_ns, &banner),
    );
    files.insert(
        "lib/CliRuntime.php".to_string(),
        PHP_CLI_RUNTIME
            .replace("{{BANNER}}", &banner)
            .replace("{{ROOT_NS}}", &root_ns),
    );

    let groups = ir.operations_by_tag();
    let mut used_classes_lower: BTreeSet<String> = [
        "cliruntime".to_string(),
        "commandregistry".to_string(),
        "autoload".to_string(),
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
    let mut command_classes: Vec<String> = Vec::new();

    for (tag, ops) in &groups {
        let base_cls = api_class_name(tag);
        let cls_name = dedupe_ci(&format!("{base_cls}Commands"), &mut used_classes_lower);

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
                param_plans.push(PhpParamPlan {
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
                        param_plans.push(PhpParamPlan {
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

            plans.push(PhpCmdPlan {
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

        let cmd_src = emit_tag_commands_file(&root_ns, &banner, tag, &cls_name, &plans);
        files.insert(format!("lib/Api/{cls_name}.php"), cmd_src);
        command_classes.push(cls_name);
    }

    files.insert(
        "lib/CommandRegistry.php".to_string(),
        emit_registry_file(ir, &root_ns, &banner, &command_classes),
    );
    files.insert("cli.php".to_string(), emit_cli_entry(&root_ns, &banner));
    files.insert(
        "README.md".to_string(),
        readme_file(ir, &root_ns, &operations),
    );

    let mut models = BTreeMap::new();
    for ir_name in ir.models.keys() {
        let m = pascal_case(ir_name);
        models.insert(
            ir_name.clone(),
            if m.is_empty() { "Model".into() } else { m },
        );
    }

    Ok(GeneratedSdk {
        target: "php-cli".to_string(),
        files,
        models,
        operations,
        warnings: Vec::new(),
    })
}

fn emit_php_header(c: &mut Code, ns: &str, banner: &str) {
    c.line("<?php");
    c.line("declare(strict_types=1);");
    c.blank();
    c.line("/**");
    for line in banner.lines() {
        c.line(line);
    }
    c.line(" */");
    c.blank();
    c.line(format!("namespace {ns};"));
    c.blank();
}

fn emit_tag_commands_file(
    root_ns: &str,
    banner: &str,
    tag: &str,
    cls_name: &str,
    plans: &[PhpCmdPlan],
) -> String {
    let api_ns = format!("{root_ns}\\Api");
    let mut c = Code::new("    ");
    emit_php_header(&mut c, &api_ns, banner);
    c.line(format!(
        "/** Generated CLI command specs for tag `{}`. */",
        comment_text(tag)
    ));
    c.line(format!("final class {cls_name}"));
    c.line("{");
    c.indent();
    c.line("/** @return list<array<string, mixed>> */");
    c.line("public static function commands(): array");
    c.line("{");
    c.indent();
    c.line("return [");
    c.indent();
    for op in plans {
        c.line("[");
        c.indent();
        c.line(format!("'name' => {},", php_string(&op.subcommand)));
        let aliases = op
            .aliases
            .iter()
            .map(|a| php_string(a))
            .collect::<Vec<_>>()
            .join(", ");
        c.line(format!("'aliases' => [{aliases}],"));
        c.line(format!("'method' => {},", php_string(&op.method)));
        c.line(format!("'path' => {},", php_string(&op.path)));
        c.line(format!("'summary' => {},", php_string(&op.summary)));
        if op.params.is_empty() {
            c.line("'params' => [],");
        } else {
            c.line("'params' => [");
            c.indent();
            for p in &op.params {
                c.line(format!(
                    "['wireName' => {}, 'flagName' => {}, 'location' => {}, 'valueType' => {}, 'required' => {}, 'isArray' => {}, 'delimiter' => {}],",
                    php_string(&p.wire_name),
                    php_string(&p.flag_name),
                    php_string(p.location),
                    php_string(p.value_type),
                    if p.required { "true" } else { "false" },
                    if p.is_array { "true" } else { "false" },
                    php_string(p.delimiter),
                ));
            }
            c.dedent();
            c.line("],");
        }
        c.line(format!("'bodyKind' => {},", php_string(op.body_kind)));
        c.line(format!(
            "'bodyContentType' => {},",
            php_string(&op.body_content_type)
        ));
        c.line(format!(
            "'bodyRequired' => {},",
            if op.body_required { "true" } else { "false" }
        ));
        if op.api_key_schemes.is_empty() {
            c.line("'apiKeySchemes' => [],");
        } else {
            c.line("'apiKeySchemes' => [");
            c.indent();
            for (name, loc) in &op.api_key_schemes {
                c.line(format!(
                    "['name' => {}, 'location' => {}],",
                    php_string(name),
                    php_string(loc),
                ));
            }
            c.dedent();
            c.line("],");
        }
        c.dedent();
        c.line("],");
    }
    c.dedent();
    c.line("];");
    c.dedent();
    c.line("}");
    c.dedent();
    c.line("}");
    c.finish()
}

fn emit_registry_file(ir: &Ir, root_ns: &str, banner: &str, command_classes: &[String]) -> String {
    let mut c = Code::new("    ");
    emit_php_header(&mut c, root_ns, banner);
    let default_base = if ir.base_path.trim().is_empty() {
        "http://127.0.0.1:8080"
    } else {
        ir.base_path.trim().trim_end_matches('/')
    };
    c.line("final class CommandRegistry");
    c.line("{");
    c.indent();
    c.line(format!(
        "public const DEFAULT_BASE_URL = {};",
        php_string(default_base)
    ));
    c.line(format!(
        "public const API_TITLE = {};",
        php_string(&ir.title)
    ));
    c.line(format!(
        "public const API_VERSION = {};",
        php_string(&ir.version)
    ));
    c.blank();
    c.line("/** @return list<array<string, mixed>> */");
    c.line("public static function all(): array");
    c.line("{");
    c.indent();
    if command_classes.is_empty() {
        c.line("return [];");
    } else {
        c.line("$commands = [];");
        for cls in command_classes {
            c.line(format!(
                "foreach (\\{root_ns}\\Api\\{cls}::commands() as $cmd) {{"
            ));
            c.indent();
            c.line("$commands[] = $cmd;");
            c.dedent();
            c.line("}");
        }
        c.line("return $commands;");
    }
    c.dedent();
    c.line("}");
    c.blank();
    c.line("/** @param list<string> $args */");
    c.line("public static function run(array $args, string $binName = 'cli.php'): int");
    c.line("{");
    c.indent();
    c.line("return CliRuntime::run(");
    c.indent();
    c.line("$binName,");
    c.line("self::API_TITLE,");
    c.line("self::API_VERSION,");
    c.line("self::DEFAULT_BASE_URL,");
    c.line("self::all(),");
    c.line("$args,");
    c.dedent();
    c.line(");");
    c.dedent();
    c.line("}");
    c.dedent();
    c.line("}");
    c.finish()
}

fn emit_cli_entry(root_ns: &str, banner: &str) -> String {
    let mut c = Code::new("    ");
    emit_php_header(&mut c, root_ns, banner);
    c.line("require_once __DIR__ . '/lib/autoload.php';");
    c.blank();
    c.line("/** @var list<string> $rawArgv */");
    c.line("$rawArgv = isset($argv) && is_array($argv) ? array_values(array_map(static fn (mixed $v): string => (string) $v, $argv)) : [];");
    c.line("$binName = $rawArgv[0] ?? 'cli.php';");
    c.line("$cliArgs = array_slice($rawArgv, 1);");
    c.line("exit(CommandRegistry::run($cliArgs, basename($binName)));");
    c.finish()
}

fn autoload_php(root_ns: &str, banner: &str) -> String {
    let mut c = Code::new("    ");
    emit_php_header(&mut c, root_ns, banner);
    let prefix = format!("{root_ns}\\");
    c.line("spl_autoload_register(static function (string $class): void {");
    c.indent();
    c.line(format!("$prefix = {};", php_string(&prefix)));
    c.line("if (!str_starts_with($class, $prefix)) {");
    c.indent();
    c.line("return;");
    c.dedent();
    c.line("}");
    c.line("$relative = substr($class, strlen($prefix));");
    c.line("$file = __DIR__ . '/' . str_replace('\\\\', '/', $relative) . '.php';");
    c.line("if (is_file($file)) {");
    c.indent();
    c.line("require_once $file;");
    c.dedent();
    c.line("}");
    c.dedent();
    c.line("});");
    c.finish()
}

fn composer_json(ir: &Ir, root_ns: &str) -> String {
    let pkg_slug: String = root_ns
        .to_ascii_lowercase()
        .replace('\\', "-")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect();
    let pkg_name = format!(
        "openapi/{}",
        if pkg_slug.is_empty() {
            "cli"
        } else {
            pkg_slug.trim_matches('-')
        }
    );
    let psr4_key = format!("{root_ns}\\");
    let manifest = serde_json::json!({
        "name": pkg_name,
        "description": format!("Zero-dependency PHP 8.3 strict CLI client for {}", ir.title),
        "type": "project",
        "license": "MIT",
        "bin": ["cli.php"],
        "require": {
            "php": ">=8.2"
        },
        "autoload": {
            "psr-4": {
                psr4_key: "lib/"
            }
        }
    });
    serde_json::to_string_pretty(&manifest).unwrap_or_else(|_| "{}".to_string()) + "\n"
}

fn readme_file(ir: &Ir, root_ns: &str, operations: &BTreeMap<String, String>) -> String {
    let mut md = String::new();
    md.push_str(&format!(
        "# {} — PHP 8.3 CLI Client (`{root_ns}`)\n\n",
        ir.title
    ));
    md.push_str(&format!(
        "Zero-dependency strict PHP 8.3 (`declare(strict_types=1);`) CLI client generated from OpenAPI `{}` (uses built-in `stream_context_create` / `file_get_contents`; zero Composer or `ext-curl` dependencies).\n\n",
        ir.version
    ));
    md.push_str("## Run\n\n```bash\n");
    md.push_str("php cli.php --help\n```\n\n");
    md.push_str(&format!("## Subcommands ({})\n\n", operations.len()));
    for (op_id, subcmd) in operations {
        md.push_str(&format!("- `{subcmd}` (operationId: `{op_id}`)\n"));
    }
    md
}

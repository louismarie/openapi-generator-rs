//! `java-cli` generator: zero-dependency JDK 21 CLI client (`Main.java`, `CliRuntime.java`,
//! `CommandRegistry.java`, `api/*Commands.java`, `pom.xml`) using stdlib
//! `java.net.http.HttpClient` (zero Maven/Gradle external JARs!).
//!
//! Emits subcommands per `operationId` with typed `--base-url`, `--bearer-token`, `--api-key`,
//! `--basic-auth`, `--path-*`, `--query-*`, `--header-*`, `--cookie-*`, `--form-*`, and
//! `--body-json`, pretty-printed JSON stdout, and non-zero exit codes on HTTP 4xx/5xx.
//!
//! Verified with `javac` (JDK 21) across all fixtures and live `java-cli <-> java-server` tests.

use super::java::{api_class_name, resolve_package_with_default};
use super::{banner_lines, Code};
use crate::error::Result;
use crate::ir::*;
use crate::naming::{comment_text, dedupe, pascal_case, snake_case};
use crate::{GeneratedSdk, GeneratorOptions};
use std::collections::{BTreeMap, BTreeSet};

const JAVA_CLI_RUNTIME: &str = include_str!("assets/java_cli_runtime.java");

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

const RESERVED_JAVA_CLASSES: &[&str] = &[
    "Main",
    "CliRuntime",
    "CommandRegistry",
    "Object",
    "String",
    "System",
    "Runtime",
    "Process",
    "Thread",
    "Class",
    "Enum",
    "Record",
    "Error",
    "Exception",
    "Math",
    "Number",
    "Boolean",
    "Integer",
    "Long",
    "Float",
    "Double",
    "Byte",
    "Short",
    "Character",
    "Void",
    "List",
    "Map",
    "Set",
];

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

/// Escape a string as a valid Java 21 double-quoted string literal (UTF-16 `\uXXXX` escapes
/// for non-ASCII / surrogate pairs, never Python-only `\UXXXXXXXX`).
fn java_string(s: &str) -> String {
    let unbalanced_braces = s.matches('{').count() != s.matches('}').count();
    let mut out = String::from("\"");
    let mut utf16_buf = [0u16; 2];
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '{' if unbalanced_braces => out.push_str("\\u007b"),
            '}' if unbalanced_braces => out.push_str("\\u007d"),
            c if (c as u32) < 0x20 || (c as u32) == 0x7f => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c if (c as u32) > 0x7f => {
                for unit in c.encode_utf16(&mut utf16_buf) {
                    out.push_str(&format!("\\u{unit:04x}"));
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn safe_java_comment_line(s: &str) -> String {
    let cleaned = comment_text(s).replace("*/", "* /");
    if cleaned.matches('{').count() != cleaned.matches('}').count() {
        cleaned.replace('{', "(").replace('}', ")")
    } else {
        cleaned
    }
}

fn banner_block(ir: &Ir) -> String {
    banner_lines(ir)
        .into_iter()
        .map(|l| {
            if l.is_empty() {
                " *".to_string()
            } else {
                format!(" * {}", safe_java_comment_line(&l))
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

struct JavaParamPlan {
    wire_name: String,
    flag_name: String,
    location: &'static str,
    value_type: &'static str,
    required: bool,
    is_array: bool,
    delimiter: &'static str,
}

struct JavaCmdPlan {
    subcommand: String,
    aliases: Vec<String>,
    method: String,
    path: String,
    summary: String,
    params: Vec<JavaParamPlan>,
    body_kind: &'static str,
    body_content_type: String,
    body_required: bool,
    api_key_schemes: Vec<(String, &'static str)>,
}

pub fn generate(ir: &Ir, opts: &GeneratorOptions) -> Result<GeneratedSdk> {
    let base_pkg = resolve_package_with_default(opts, "org.openapitools.cli");
    let api_pkg = format!("{base_pkg}.api");
    let pkg_dir = format!("src/main/java/{}", base_pkg.replace('.', "/"));
    let banner = banner_block(ir);

    let mut files = BTreeMap::new();

    files.insert("pom.xml".to_string(), pom_xml(ir, &base_pkg));
    files.insert(
        format!("{pkg_dir}/CliRuntime.java"),
        JAVA_CLI_RUNTIME
            .replace("{{BANNER}}", &banner)
            .replace("{{BASE_PKG}}", &base_pkg),
    );

    let groups = ir.operations_by_tag();
    let mut used_classes: BTreeSet<String> = RESERVED_JAVA_CLASSES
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
    let mut command_classes: Vec<String> = Vec::new();

    for (tag, ops) in &groups {
        let base_cls = api_class_name(tag);
        let cls_name = dedupe(&format!("{base_cls}Commands"), &mut used_classes);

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
                param_plans.push(JavaParamPlan {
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
                        param_plans.push(JavaParamPlan {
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

            plans.push(JavaCmdPlan {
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

        let cmd_src = emit_tag_commands_file(&base_pkg, &api_pkg, &banner, tag, &cls_name, &plans);
        files.insert(format!("{pkg_dir}/api/{cls_name}.java"), cmd_src);
        command_classes.push(cls_name);
    }

    files.insert(
        format!("{pkg_dir}/CommandRegistry.java"),
        emit_registry_file(ir, &base_pkg, &api_pkg, &banner, &command_classes),
    );
    files.insert(
        format!("{pkg_dir}/Main.java"),
        emit_main_file(&base_pkg, &banner),
    );
    files.insert(
        "README.md".to_string(),
        readme_file(ir, &base_pkg, &operations),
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
        target: "java-cli".to_string(),
        files,
        models,
        operations,
        warnings: Vec::new(),
    })
}

fn emit_java_header(c: &mut Code, pkg: &str, banner: &str) {
    c.line("/*");
    for line in banner.lines() {
        c.line(line);
    }
    c.line(" */");
    c.blank();
    c.line(format!("package {pkg};"));
    c.blank();
}

fn emit_cmd_spec_expr(c: &mut Code, op: &JavaCmdPlan) {
    c.line("new CommandSpec(");
    c.indent();
    c.line(format!("{},", java_string(&op.subcommand)));
    if op.aliases.is_empty() {
        c.line("List.of(),");
    } else {
        let aliases = op
            .aliases
            .iter()
            .map(|a| java_string(a))
            .collect::<Vec<_>>()
            .join(", ");
        c.line(format!("List.of({aliases}),"));
    }
    c.line(format!("{},", java_string(&op.method)));
    c.line(format!("{},", java_string(&op.path)));
    c.line(format!("{},", java_string(&op.summary)));
    if op.params.is_empty() {
        c.line("List.of(),");
    } else {
        c.line("List.of(");
        c.indent();
        for (idx, p) in op.params.iter().enumerate() {
            let comma = if idx + 1 < op.params.len() { "," } else { "" };
            c.line(format!(
                "new ParamSpec({}, {}, {}, {}, {}, {}, {}){comma}",
                java_string(&p.wire_name),
                java_string(&p.flag_name),
                java_string(p.location),
                java_string(p.value_type),
                if p.required { "true" } else { "false" },
                if p.is_array { "true" } else { "false" },
                java_string(p.delimiter),
            ));
        }
        c.dedent();
        c.line("),");
    }
    c.line(format!("{},", java_string(op.body_kind)));
    c.line(format!("{},", java_string(&op.body_content_type)));
    c.line(format!(
        "{},",
        if op.body_required { "true" } else { "false" }
    ));
    if op.api_key_schemes.is_empty() {
        c.line("List.of()");
    } else {
        c.line("List.of(");
        c.indent();
        for (idx, (name, loc)) in op.api_key_schemes.iter().enumerate() {
            let comma = if idx + 1 < op.api_key_schemes.len() {
                ","
            } else {
                ""
            };
            c.line(format!(
                "new ApiKeyScheme({}, {}){comma}",
                java_string(name),
                java_string(loc),
            ));
        }
        c.dedent();
        c.line(")");
    }
    c.dedent();
    c.line(")");
}

fn emit_tag_commands_file(
    base_pkg: &str,
    api_pkg: &str,
    banner: &str,
    tag: &str,
    cls_name: &str,
    plans: &[JavaCmdPlan],
) -> String {
    let mut c = Code::new("    ");
    emit_java_header(&mut c, api_pkg, banner);
    c.line("import java.util.ArrayList;");
    c.line("import java.util.List;");
    c.line(format!("import {base_pkg}.CliRuntime.ApiKeyScheme;"));
    c.line(format!("import {base_pkg}.CliRuntime.CommandSpec;"));
    c.line(format!("import {base_pkg}.CliRuntime.ParamSpec;"));
    c.blank();
    c.line(format!(
        "/** Generated CLI command specs for tag `{}`. */",
        safe_java_comment_line(tag)
    ));
    c.line(format!("public final class {cls_name} {{"));
    c.indent();
    c.line(format!("private {cls_name}() {{}}"));
    c.blank();

    const CHUNK_SIZE: usize = 40;
    let chunks: Vec<&[JavaCmdPlan]> = plans.chunks(CHUNK_SIZE).collect();

    c.line("public static List<CommandSpec> commands() {");
    c.indent();
    if chunks.is_empty() {
        c.line("return List.of();");
    } else {
        c.line("List<CommandSpec> out = new ArrayList<>();");
        for idx in 0..chunks.len() {
            c.line(format!("addChunk{idx}(out);"));
        }
        c.line("return List.copyOf(out);");
    }
    c.dedent();
    c.line("}");

    for (idx, chunk) in chunks.iter().enumerate() {
        c.blank();
        c.line(format!(
            "private static void addChunk{idx}(List<CommandSpec> out) {{"
        ));
        c.indent();
        for op in *chunk {
            c.line("out.add(");
            c.indent();
            emit_cmd_spec_expr(&mut c, op);
            c.dedent();
            c.line(");");
        }
        c.dedent();
        c.line("}");
    }

    c.dedent();
    c.line("}");
    c.finish()
}

fn emit_registry_file(
    ir: &Ir,
    base_pkg: &str,
    api_pkg: &str,
    banner: &str,
    command_classes: &[String],
) -> String {
    let mut c = Code::new("    ");
    emit_java_header(&mut c, base_pkg, banner);
    c.line("import java.util.ArrayList;");
    c.line("import java.util.List;");
    c.line(format!("import {base_pkg}.CliRuntime.CommandSpec;"));
    for cls in command_classes {
        c.line(format!("import {api_pkg}.{cls};"));
    }
    c.blank();
    let default_base = if ir.base_path.trim().is_empty() {
        "http://127.0.0.1:8080"
    } else {
        ir.base_path.trim().trim_end_matches('/')
    };
    c.line("public final class CommandRegistry {");
    c.indent();
    c.line(format!(
        "public static final String DEFAULT_BASE_URL = {};",
        java_string(default_base)
    ));
    c.line(format!(
        "public static final String API_TITLE = {};",
        java_string(&ir.title)
    ));
    c.line(format!(
        "public static final String API_VERSION = {};",
        java_string(&ir.version)
    ));
    c.line(format!(
        "public static final String MAIN_CLASS = {};",
        java_string(&format!("{base_pkg}.Main"))
    ));
    c.blank();
    c.line("private CommandRegistry() {}");
    c.blank();
    c.line("public static List<CommandSpec> all() {");
    c.indent();
    if command_classes.is_empty() {
        c.line("return List.of();");
    } else {
        c.line("List<CommandSpec> commands = new ArrayList<>();");
        for cls in command_classes {
            c.line(format!("commands.addAll({cls}.commands());"));
        }
        c.line("return List.copyOf(commands);");
    }
    c.dedent();
    c.line("}");
    c.blank();
    c.line("public static int run(String[] args) {");
    c.indent();
    c.line(
        "return CliRuntime.run(MAIN_CLASS, API_TITLE, API_VERSION, DEFAULT_BASE_URL, all(), args);",
    );
    c.dedent();
    c.line("}");
    c.dedent();
    c.line("}");
    c.finish()
}

fn emit_main_file(base_pkg: &str, banner: &str) -> String {
    let mut c = Code::new("    ");
    emit_java_header(&mut c, base_pkg, banner);
    c.line("public final class Main {");
    c.indent();
    c.line("private Main() {}");
    c.blank();
    c.line("public static void main(String[] args) {");
    c.indent();
    c.line("System.exit(CommandRegistry.run(args));");
    c.dedent();
    c.line("}");
    c.dedent();
    c.line("}");
    c.finish()
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn pom_xml(ir: &Ir, base_pkg: &str) -> String {
    let artifact_id = base_pkg
        .rsplit('.')
        .next()
        .unwrap_or("openapi-cli")
        .replace('_', "-");
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<project xmlns="http://maven.apache.org/POM/4.0.0"
         xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"
         xsi:schemaLocation="http://maven.apache.org/POM/4.0.0 http://maven.apache.org/xsd/maven-4.0.0.xsd">
    <modelVersion>4.0.0</modelVersion>
    <groupId>{group}</groupId>
    <artifactId>{artifact}</artifactId>
    <version>{version}</version>
    <name>{name}</name>
    <description>Zero-dependency JDK 21 CLI client generated by openapi-generator-rs</description>
    <properties>
        <project.build.sourceEncoding>UTF-8</project.build.sourceEncoding>
        <maven.compiler.release>21</maven.compiler.release>
    </properties>
    <dependencies/>
</project>
"#,
        group = xml_escape(base_pkg),
        artifact = xml_escape(&artifact_id),
        version = xml_escape(&ir.version),
        name = xml_escape(&ir.title),
    )
}

fn readme_file(ir: &Ir, base_pkg: &str, operations: &BTreeMap<String, String>) -> String {
    let mut md = String::new();
    md.push_str(&format!(
        "# {} — JDK 21 CLI Client (`{base_pkg}`)\n\n",
        ir.title
    ));
    md.push_str(&format!(
        "Zero-dependency JDK 21 CLI client generated from OpenAPI `{}` (uses stdlib `java.net.http.HttpClient`; zero Maven/Gradle external JARs).\n\n",
        ir.version
    ));
    md.push_str("## Build & Run\n\n```bash\n");
    md.push_str("mkdir -p classes\n");
    md.push_str("find src/main/java -name '*.java' | sort > sources.txt\n");
    md.push_str("javac -d classes @sources.txt\n");
    md.push_str(&format!("java -cp classes {base_pkg}.Main --help\n```\n\n"));
    md.push_str(&format!("## Subcommands ({})\n\n", operations.len()));
    for (op_id, subcmd) in operations {
        md.push_str(&format!("- `{subcmd}` (operationId: `{op_id}`)\n"));
    }
    md
}

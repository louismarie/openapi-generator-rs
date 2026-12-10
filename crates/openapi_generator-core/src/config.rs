//! Upstream drop-in configuration (`openapitools.json`, `-c config.yaml|json`,
//! `--additional-properties`, `--global-property`) and lightweight custom template overrides
//! (`-t <template_dir>`).
//!
//! All parsing is pure Rust, deterministic (`BTreeMap`), and panic-free on malformed input.

use crate::error::{GeneratorError, Result};
use crate::ir::Ir;
use crate::loader::parse_spec;
use crate::{GeneratedSdk, GeneratorOptions, Target};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Component, Path, PathBuf};

/// Lightweight custom template overrides loaded from `-t <template_dir>`.
///
/// Supported hook files inside `<template_dir>`:
/// - `license_header.txt` / `header.txt` / `license.mustache`: prepended as a language-native
///   comment block to every generated source file.
/// - `model_preamble.txt` / `model_preamble.mustache`: injected at the top of generated model files.
/// - `api_preamble.txt` / `api_preamble.mustache`: injected at the top of generated API files.
/// - `README.md` / `README.mustache`: replaces the generated `README.md` with placeholder rendering.
/// - `files/**`: optional extra files rendered into the output directory (trailing `.mustache` stripped).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemplateOverrides {
    #[serde(default)]
    pub header: Option<String>,
    #[serde(default)]
    pub model_preamble: Option<String>,
    #[serde(default)]
    pub api_preamble: Option<String>,
    #[serde(default)]
    pub readme: Option<String>,
    #[serde(default)]
    pub extra_files: BTreeMap<String, String>,
}

impl TemplateOverrides {
    pub fn is_empty(&self) -> bool {
        self.header.is_none()
            && self.model_preamble.is_none()
            && self.api_preamble.is_none()
            && self.readme.is_none()
            && self.extra_files.is_empty()
    }

    /// Load template overrides from a directory on disk (`-t <template_dir>`).
    pub fn from_dir(dir: &Path) -> Result<Self> {
        if !dir.is_dir() {
            return Err(GeneratorError::Io(format!(
                "template directory `{}` does not exist or is not a directory",
                dir.display()
            )));
        }

        let read_first = |candidates: &[&str]| -> Result<Option<String>> {
            for name in candidates {
                let p = dir.join(name);
                if p.is_file() {
                    let content = fs::read_to_string(&p).map_err(|e| {
                        GeneratorError::Io(format!("failed to read `{}`: {e}", p.display()))
                    })?;
                    return Ok(Some(content));
                }
            }
            Ok(None)
        };

        let header = read_first(&["license_header.txt", "header.txt", "license.mustache"])?;
        let model_preamble = read_first(&["model_preamble.txt", "model_preamble.mustache"])?;
        let api_preamble = read_first(&["api_preamble.txt", "api_preamble.mustache"])?;
        let readme = read_first(&["README.md", "README.mustache"])?;

        let mut extra_files = BTreeMap::new();
        let files_dir = dir.join("files");
        if files_dir.is_dir() {
            let canonical_files = fs::canonicalize(&files_dir).map_err(|e| {
                GeneratorError::Io(format!("failed to access `{}`: {e}", files_dir.display()))
            })?;
            collect_template_files(&canonical_files, &canonical_files, &mut extra_files)?;
        }

        Ok(TemplateOverrides {
            header,
            model_preamble,
            api_preamble,
            readme,
            extra_files,
        })
    }
}

fn collect_template_files(
    root: &Path,
    current: &Path,
    out: &mut BTreeMap<String, String>,
) -> Result<()> {
    let entries = fs::read_dir(current)
        .map_err(|e| GeneratorError::Io(format!("failed to read `{}`: {e}", current.display())))?;
    let mut paths: Vec<PathBuf> = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| GeneratorError::Io(e.to_string()))?;
        paths.push(entry.path());
    }
    paths.sort();

    for path in paths {
        let canonical = fs::canonicalize(&path).map_err(|e| {
            GeneratorError::Io(format!("failed to access `{}`: {e}", path.display()))
        })?;
        if !canonical.starts_with(root) {
            return Err(GeneratorError::PathTraversal(path.display().to_string()));
        }
        if canonical.is_dir() {
            collect_template_files(root, &canonical, out)?;
        } else if canonical.is_file() {
            let rel = path.strip_prefix(root).map_err(|e| {
                GeneratorError::Io(format!(
                    "failed to strip prefix on `{}`: {e}",
                    path.display()
                ))
            })?;
            for comp in rel.components() {
                if !matches!(comp, Component::Normal(_)) {
                    return Err(GeneratorError::PathTraversal(rel.display().to_string()));
                }
            }
            let mut rel_str = rel
                .components()
                .filter_map(|c| match c {
                    Component::Normal(s) => s.to_str(),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("/");
            if let Some(stripped) = rel_str.strip_suffix(".mustache") {
                rel_str = stripped.to_string();
            }
            if rel_str.is_empty() {
                continue;
            }
            let content = fs::read_to_string(&path).map_err(|e| {
                GeneratorError::Io(format!("failed to read `{}`: {e}", path.display()))
            })?;
            out.insert(rel_str, content);
        }
    }
    Ok(())
}

/// Parsed single-generator config file (`-c config.yaml|json`).
/// Supports both flat `key: value` additional-properties files and upstream structured configs
/// (`additionalProperties`, `packageName`, `globalProperty`, `templateDir`, `inputSpec`,
/// `generatorName`, `outputDir`, `skipValidateSpec`, `allowOutsideRoot`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GeneratorFileConfig {
    pub generator_name: Option<String>,
    pub input_spec: Option<PathBuf>,
    pub output: Option<PathBuf>,
    pub package_name: Option<String>,
    pub additional_properties: BTreeMap<String, String>,
    pub global_properties: BTreeMap<String, String>,
    pub template_dir: Option<PathBuf>,
    pub skip_validate_spec: Option<bool>,
    pub allow_outside_root: Option<bool>,
}

/// Single entry inside `openapitools.json` -> `generator-cli.generators.<name>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatchGeneratorEntry {
    pub name: String,
    pub generator_name: String,
    pub input_spec: PathBuf,
    pub output: PathBuf,
    pub package_name: Option<String>,
    pub additional_properties: BTreeMap<String, String>,
    pub global_properties: BTreeMap<String, String>,
    pub template_dir: Option<PathBuf>,
    pub config_file: Option<PathBuf>,
    pub skip_validate_spec: bool,
    pub allow_outside_root: bool,
}

/// Parsed `openapitools.json` batch configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenApiToolsConfig {
    pub version: Option<String>,
    pub generators: BTreeMap<String, BatchGeneratorEntry>,
}

/// Parse comma-separated / repeatable `key=value` entries (used by `-p` and `--global-property`).
pub fn parse_key_value_list(items: &[String]) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for entry in items {
        for pair in entry.split(',') {
            let trimmed = pair.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some((k, v)) = trimmed.split_once('=') {
                let key = k.trim();
                if !key.is_empty() {
                    map.insert(key.to_string(), v.trim().to_string());
                }
            } else {
                map.insert(trimmed.to_string(), String::new());
            }
        }
    }
    map
}

fn value_to_prop_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn parse_prop_value(v: &Value) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    match v {
        Value::Object(obj) => {
            for (k, val) in obj {
                out.insert(k.clone(), value_to_prop_string(val));
            }
        }
        Value::String(s) => {
            out = parse_key_value_list(std::slice::from_ref(s));
        }
        Value::Array(arr) => {
            let items: Vec<String> = arr
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect();
            out = parse_key_value_list(&items);
        }
        _ => {}
    }
    out
}

fn resolve_rel(base_dir: &Path, raw: &str) -> PathBuf {
    let p = PathBuf::from(raw);
    if p.is_absolute() || base_dir.as_os_str().is_empty() {
        p
    } else {
        base_dir.join(p)
    }
}

fn first_str<'a>(obj: &'a serde_json::Map<String, Value>, keys: &[&str]) -> Option<&'a str> {
    for k in keys {
        if let Some(s) = obj.get(*k).and_then(Value::as_str) {
            if !s.trim().is_empty() {
                return Some(s);
            }
        }
    }
    None
}

fn first_bool(obj: &serde_json::Map<String, Value>, keys: &[&str]) -> Option<bool> {
    for k in keys {
        if let Some(b) = obj.get(*k).and_then(Value::as_bool) {
            return Some(b);
        }
    }
    None
}

/// Parse a `-c <config.yaml|json>` configuration file.
pub fn parse_generator_config_str(text: &str, base_dir: &Path) -> Result<GeneratorFileConfig> {
    let val = parse_spec(text)?;
    let obj = val.as_object().ok_or_else(|| {
        GeneratorError::InvalidSpec("generator config file must contain a JSON/YAML object".into())
    })?;

    let mut cfg = GeneratorFileConfig::default();

    const META_KEYS: &[&str] = &[
        "generatorName",
        "generator-name",
        "inputSpec",
        "input-spec",
        "output",
        "outputDir",
        "output-dir",
        "packageName",
        "package-name",
        "additionalProperties",
        "additional-properties",
        "globalProperty",
        "global-property",
        "globalProperties",
        "global-properties",
        "templateDir",
        "template-dir",
        "skipValidateSpec",
        "skip-validate-spec",
        "allowOutsideRoot",
        "allow-outside-root",
    ];

    cfg.generator_name = first_str(obj, &["generatorName", "generator-name"]).map(str::to_string);
    cfg.input_spec = first_str(obj, &["inputSpec", "input-spec"]).map(|s| resolve_rel(base_dir, s));
    cfg.output =
        first_str(obj, &["output", "outputDir", "output-dir"]).map(|s| resolve_rel(base_dir, s));
    cfg.package_name = first_str(obj, &["packageName", "package-name"]).map(str::to_string);
    cfg.template_dir =
        first_str(obj, &["templateDir", "template-dir"]).map(|s| resolve_rel(base_dir, s));
    cfg.skip_validate_spec = first_bool(obj, &["skipValidateSpec", "skip-validate-spec"]);
    cfg.allow_outside_root = first_bool(obj, &["allowOutsideRoot", "allow-outside-root"]);

    // Top-level flat properties (classic upstream `-c` JSON/YAML map of additionalProperties)
    for (k, v) in obj {
        if META_KEYS.contains(&k.as_str()) {
            continue;
        }
        cfg.additional_properties
            .insert(k.clone(), value_to_prop_string(v));
    }

    // Nested `additionalProperties` overrides flat keys if both exist
    for k in ["additionalProperties", "additional-properties"] {
        if let Some(ap) = obj.get(k) {
            for (pk, pv) in parse_prop_value(ap) {
                cfg.additional_properties.insert(pk, pv);
            }
        }
    }

    // Also allow `packageName` inside additionalProperties to populate package_name if unset
    if cfg.package_name.is_none() {
        cfg.package_name = cfg.additional_properties.get("packageName").cloned();
    }

    for k in [
        "globalProperty",
        "global-property",
        "globalProperties",
        "global-properties",
    ] {
        if let Some(gp) = obj.get(k) {
            for (gk, gv) in parse_prop_value(gp) {
                cfg.global_properties.insert(gk, gv);
            }
        }
    }

    Ok(cfg)
}

/// Load a `-c <config.yaml|json>` configuration file from disk.
pub fn load_generator_config(path: &Path) -> Result<GeneratorFileConfig> {
    let text = fs::read_to_string(path)
        .map_err(|e| GeneratorError::Io(format!("failed to read `{}`: {e}", path.display())))?;
    let base_dir = path.parent().unwrap_or_else(|| Path::new(""));
    parse_generator_config_str(&text, base_dir)
}

/// Parse an `openapitools.json` (or YAML equivalent) batch configuration.
pub fn parse_openapitools_config(text: &str, base_dir: &Path) -> Result<OpenApiToolsConfig> {
    let val = parse_spec(text)?;
    let root = val.as_object().ok_or_else(|| {
        GeneratorError::InvalidSpec("openapitools.json root must be a JSON/YAML object".into())
    })?;
    let cli_obj = root
        .get("generator-cli")
        .and_then(Value::as_object)
        .ok_or_else(|| {
            GeneratorError::InvalidSpec(
                "openapitools.json is missing required `generator-cli` object".into(),
            )
        })?;
    let version = cli_obj
        .get("version")
        .and_then(Value::as_str)
        .map(str::to_string);
    let gens_obj = cli_obj
        .get("generators")
        .and_then(Value::as_object)
        .ok_or_else(|| {
            GeneratorError::InvalidSpec(
                "openapitools.json is missing `generator-cli.generators` map".into(),
            )
        })?;
    if gens_obj.is_empty() {
        return Err(GeneratorError::InvalidSpec(
            "openapitools.json `generator-cli.generators` map is empty".into(),
        ));
    }

    let mut generators = BTreeMap::new();
    for (name, raw_entry) in gens_obj {
        let obj = raw_entry.as_object().ok_or_else(|| {
            GeneratorError::InvalidSpec(format!(
                "openapitools.json generator `{name}` must be an object"
            ))
        })?;
        let generator_name = first_str(obj, &["generatorName", "generator-name"])
            .ok_or_else(|| {
                GeneratorError::InvalidSpec(format!(
                    "openapitools.json generator `{name}` is missing `generatorName`"
                ))
            })?
            .to_string();
        let input_spec_raw = first_str(obj, &["inputSpec", "input-spec"]).ok_or_else(|| {
            GeneratorError::InvalidSpec(format!(
                "openapitools.json generator `{name}` is missing `inputSpec`"
            ))
        })?;
        let output_raw =
            first_str(obj, &["output", "outputDir", "output-dir"]).ok_or_else(|| {
                GeneratorError::InvalidSpec(format!(
                    "openapitools.json generator `{name}` is missing `output`"
                ))
            })?;

        let mut additional_properties = BTreeMap::new();
        for k in ["additionalProperties", "additional-properties"] {
            if let Some(ap) = obj.get(k) {
                for (pk, pv) in parse_prop_value(ap) {
                    additional_properties.insert(pk, pv);
                }
            }
        }

        let mut global_properties = BTreeMap::new();
        for k in [
            "globalProperty",
            "global-property",
            "globalProperties",
            "global-properties",
        ] {
            if let Some(gp) = obj.get(k) {
                for (gk, gv) in parse_prop_value(gp) {
                    global_properties.insert(gk, gv);
                }
            }
        }

        let package_name = first_str(obj, &["packageName", "package-name"])
            .map(str::to_string)
            .or_else(|| additional_properties.get("packageName").cloned());
        let template_dir =
            first_str(obj, &["templateDir", "template-dir"]).map(|s| resolve_rel(base_dir, s));
        let config_file = first_str(obj, &["config"]).map(|s| resolve_rel(base_dir, s));
        let skip_validate_spec =
            first_bool(obj, &["skipValidateSpec", "skip-validate-spec"]).unwrap_or(false);
        let allow_outside_root =
            first_bool(obj, &["allowOutsideRoot", "allow-outside-root"]).unwrap_or(false);

        generators.insert(
            name.clone(),
            BatchGeneratorEntry {
                name: name.clone(),
                generator_name,
                input_spec: resolve_rel(base_dir, input_spec_raw),
                output: resolve_rel(base_dir, output_raw),
                package_name,
                additional_properties,
                global_properties,
                template_dir,
                config_file,
                skip_validate_spec,
                allow_outside_root,
            },
        );
    }

    Ok(OpenApiToolsConfig {
        version,
        generators,
    })
}

/// Load an `openapitools.json` batch configuration from disk.
pub fn load_openapitools_config(path: &Path) -> Result<OpenApiToolsConfig> {
    let text = fs::read_to_string(path)
        .map_err(|e| GeneratorError::Io(format!("failed to read `{}`: {e}", path.display())))?;
    let base_dir = path.parent().unwrap_or_else(|| Path::new(""));
    parse_openapitools_config(&text, base_dir)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FileKind {
    Model,
    ModelIndex,
    Api,
    ApiIndex,
    Readme,
    Supporting,
}

fn classify_sdk_file(target: Target, rel: &str) -> FileKind {
    if rel == "README.md" {
        return FileKind::Readme;
    }
    match target {
        Target::TypescriptFetch
        | Target::TypescriptAxios
        | Target::TypescriptTanstackQuery
        | Target::TypescriptZod
        | Target::TypescriptNodeServer
        | Target::TypescriptNodeCli
        | Target::TypescriptMcpServer => {
            if rel == "models/index.ts" {
                FileKind::ModelIndex
            } else if rel.starts_with("models/") && rel.ends_with(".ts") {
                FileKind::Model
            } else if rel == "apis/index.ts" {
                FileKind::ApiIndex
            } else if rel.starts_with("apis/") && rel.ends_with(".ts") {
                FileKind::Api
            } else {
                FileKind::Supporting
            }
        }
        Target::Python
        | Target::PythonHttpx
        | Target::PythonStdlibServer
        | Target::PythonCli
        | Target::PythonFastapi => {
            if rel.ends_with("/models/__init__.py") {
                FileKind::ModelIndex
            } else if rel.contains("/models/") && rel.ends_with(".py") {
                FileKind::Model
            } else if rel.ends_with("/apis/__init__.py") {
                FileKind::ApiIndex
            } else if rel.contains("/apis/") && rel.ends_with(".py") {
                FileKind::Api
            } else {
                FileKind::Supporting
            }
        }
        Target::Go | Target::GoServer => {
            if rel.starts_with("model_") && rel.ends_with(".go") {
                FileKind::Model
            } else if rel.starts_with("api_") && rel.ends_with(".go") {
                FileKind::Api
            } else {
                FileKind::Supporting
            }
        }
        Target::GoCli => {
            if rel.starts_with("internal/cli/commands_") && rel.ends_with(".go") {
                FileKind::Api
            } else {
                FileKind::Supporting
            }
        }
        Target::Rust | Target::RustAxum | Target::RustCli | Target::RustMcpServer => {
            if rel == "src/models/mod.rs" {
                FileKind::ModelIndex
            } else if rel.starts_with("src/models/") && rel.ends_with(".rs") {
                FileKind::Model
            } else if rel == "src/apis/mod.rs" {
                FileKind::ApiIndex
            } else if rel.starts_with("src/apis/")
                && rel.ends_with(".rs")
                && rel != "src/apis/configuration.rs"
            {
                FileKind::Api
            } else {
                FileKind::Supporting
            }
        }
        Target::Java | Target::JavaHttpClient | Target::JavaServer | Target::JavaCli => {
            if rel.contains("/model/") && rel.ends_with(".java") {
                FileKind::Model
            } else if rel.contains("/api/") && rel.ends_with(".java") {
                FileKind::Api
            } else {
                FileKind::Supporting
            }
        }
        Target::Php | Target::PhpServer | Target::PhpCli => {
            if rel.starts_with("lib/Model/") && rel.ends_with(".php") {
                FileKind::Model
            } else if rel.starts_with("lib/Api/") && rel.ends_with(".php") {
                FileKind::Api
            } else {
                FileKind::Supporting
            }
        }
    }
}

fn is_source_file(rel: &str) -> bool {
    rel.ends_with(".ts")
        || rel.ends_with(".py")
        || rel.ends_with(".go")
        || rel.ends_with(".rs")
        || rel.ends_with(".java")
        || rel.ends_with(".php")
}

fn render_template(
    template: &str,
    ir: &Ir,
    target: Target,
    sdk: &GeneratedSdk,
    opts: &GeneratorOptions,
) -> String {
    let pkg = opts
        .package_name
        .as_deref()
        .or_else(|| opts.get("packageName"))
        .unwrap_or("openapi_client");
    let model_list = sdk
        .models
        .values()
        .map(|m| format!("- `{m}`"))
        .collect::<Vec<_>>()
        .join("\n");
    let op_list = sdk
        .operations
        .iter()
        .map(|(id, m)| format!("- `{id}` (`{m}`)"))
        .collect::<Vec<_>>()
        .join("\n");

    template
        .replace("{{title}}", &ir.title)
        .replace("{{version}}", &ir.version)
        .replace("{{description}}", ir.description.as_deref().unwrap_or(""))
        .replace("{{basePath}}", &ir.base_path)
        .replace("{{packageName}}", pkg)
        .replace("{{target}}", target.name())
        .replace("{{generatorVersion}}", env!("CARGO_PKG_VERSION"))
        .replace("{{modelCount}}", &sdk.models.len().to_string())
        .replace("{{operationCount}}", &sdk.operations.len().to_string())
        .replace("{{models}}", &model_list)
        .replace("{{operations}}", &op_list)
}

fn format_header_comment(raw: &str, target: Target) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let already_commented =
        trimmed.starts_with("/*") || trimmed.starts_with("//") || trimmed.starts_with('#');
    if already_commented {
        return format!("{trimmed}\n\n");
    }
    match target {
        Target::TypescriptFetch
        | Target::TypescriptAxios
        | Target::TypescriptTanstackQuery
        | Target::TypescriptZod
        | Target::TypescriptNodeServer
        | Target::TypescriptNodeCli
        | Target::TypescriptMcpServer
        | Target::Go
        | Target::GoServer
        | Target::GoCli
        | Target::Java
        | Target::JavaHttpClient
        | Target::JavaServer
        | Target::JavaCli
        | Target::Php
        | Target::PhpServer
        | Target::PhpCli => {
            let mut out = String::from("/*\n");
            for line in trimmed.lines() {
                if line.is_empty() {
                    out.push_str(" *\n");
                } else {
                    out.push_str(" * ");
                    out.push_str(&line.replace("*/", "* /"));
                    out.push('\n');
                }
            }
            out.push_str(" */\n\n");
            out
        }
        Target::Python
        | Target::PythonHttpx
        | Target::PythonStdlibServer
        | Target::PythonCli
        | Target::PythonFastapi => {
            let mut out = String::new();
            for line in trimmed.lines() {
                if line.is_empty() {
                    out.push_str("#\n");
                } else {
                    out.push_str("# ");
                    out.push_str(line);
                    out.push('\n');
                }
            }
            out.push('\n');
            out
        }
        Target::Rust | Target::RustAxum | Target::RustCli | Target::RustMcpServer => {
            let mut out = String::new();
            for line in trimmed.lines() {
                if line.is_empty() {
                    out.push_str("//\n");
                } else {
                    out.push_str("// ");
                    out.push_str(line);
                    out.push('\n');
                }
            }
            out.push('\n');
            out
        }
    }
}

fn inject_preamble(content: &str, preamble: &str, target: Target) -> String {
    let trimmed = preamble.trim_end();
    if trimmed.is_empty() {
        return content.to_string();
    }
    let block = format!("{trimmed}\n");
    match target {
        Target::Go | Target::GoServer | Target::GoCli => {
            if trimmed.starts_with("//go:build") || trimmed.starts_with("// +build") {
                return format!("{block}\n{content}");
            }
            if let Some(pos) = content.find("\npackage ") {
                if let Some(eol) = content[pos + 1..].find('\n') {
                    let insert_at = pos + 1 + eol + 1;
                    let mut out = String::with_capacity(content.len() + block.len() + 1);
                    out.push_str(&content[..insert_at]);
                    out.push('\n');
                    out.push_str(&block);
                    out.push_str(&content[insert_at..]);
                    return out;
                }
            }
            format!("{block}\n{content}")
        }
        Target::Python
        | Target::PythonHttpx
        | Target::PythonStdlibServer
        | Target::PythonCli
        | Target::PythonFastapi => {
            const FUTURE: &str = "from __future__ import annotations\n";
            if let Some(pos) = content.find(FUTURE) {
                let insert_at = pos + FUTURE.len();
                let mut out = String::with_capacity(content.len() + block.len() + 1);
                out.push_str(&content[..insert_at]);
                out.push_str(&block);
                out.push_str(&content[insert_at..]);
                return out;
            }
            format!("{block}\n{content}")
        }
        Target::TypescriptFetch
        | Target::TypescriptAxios
        | Target::TypescriptTanstackQuery
        | Target::TypescriptZod
        | Target::TypescriptNodeServer
        | Target::TypescriptNodeCli
        | Target::TypescriptMcpServer
        | Target::Rust
        | Target::RustAxum
        | Target::RustCli
        | Target::RustMcpServer
        | Target::Java
        | Target::JavaHttpClient
        | Target::JavaServer
        | Target::JavaCli => {
            format!("{block}\n{content}")
        }
        Target::Php | Target::PhpServer | Target::PhpCli => {
            const STRICT_TAG: &str = "<?php\ndeclare(strict_types=1);\n";
            if let Some(rest) = content.strip_prefix(STRICT_TAG) {
                format!("{STRICT_TAG}\n{block}\n{rest}")
            } else {
                format!("{block}\n{content}")
            }
        }
    }
}

/// Apply `--template-dir` overrides (custom license header, model/API preamble, custom README,
/// and optional extra rendered template files) onto a generated SDK.
pub(crate) fn apply_template_overrides(
    sdk: &mut GeneratedSdk,
    ir: &Ir,
    target: Target,
    opts: &GeneratorOptions,
) -> Result<()> {
    let overrides = &opts.template_overrides;
    if overrides.is_empty() {
        return Ok(());
    }

    let rendered_header = overrides
        .header
        .as_deref()
        .map(|h| format_header_comment(&render_template(h, ir, target, sdk, opts), target));
    let rendered_model_preamble = overrides
        .model_preamble
        .as_deref()
        .map(|p| render_template(p, ir, target, sdk, opts));
    let rendered_api_preamble = overrides
        .api_preamble
        .as_deref()
        .map(|p| render_template(p, ir, target, sdk, opts));
    let rendered_readme = overrides
        .readme
        .as_deref()
        .map(|r| render_template(r, ir, target, sdk, opts));

    let extra_rendered: Vec<(String, String)> = overrides
        .extra_files
        .iter()
        .map(|(k, v)| (k.clone(), render_template(v, ir, target, sdk, opts)))
        .collect();

    for (rel, content) in sdk.files.iter_mut() {
        let kind = classify_sdk_file(target, rel);
        if kind == FileKind::Readme {
            if let Some(ref custom) = rendered_readme {
                *content = custom.clone();
            }
            continue;
        }
        if !is_source_file(rel) {
            continue;
        }
        if kind == FileKind::Model {
            if let Some(ref pre) = rendered_model_preamble {
                *content = inject_preamble(content, pre, target);
            }
        } else if kind == FileKind::Api {
            if let Some(ref pre) = rendered_api_preamble {
                *content = inject_preamble(content, pre, target);
            }
        }
        if let Some(ref hdr) = rendered_header {
            if !hdr.is_empty() {
                if matches!(target, Target::Php | Target::PhpServer | Target::PhpCli) {
                    const PHP_PREFIX: &str = "<?php\ndeclare(strict_types=1);\n";
                    if let Some(rest) = content.strip_prefix(PHP_PREFIX) {
                        *content = format!("{PHP_PREFIX}\n{hdr}{rest}");
                    } else {
                        *content = format!("{hdr}{content}");
                    }
                } else if content.starts_with("#!") {
                    if let Some((shebang, rest)) = content.split_once('\n') {
                        *content = format!("{shebang}\n{hdr}{rest}");
                    } else {
                        *content = format!("{hdr}{content}");
                    }
                } else {
                    let mut updated = String::with_capacity(hdr.len() + content.len());
                    updated.push_str(hdr);
                    updated.push_str(content);
                    *content = updated;
                }
            }
        }
    }

    for (rel, content) in extra_rendered {
        crate::validate_output_rel_path(&rel)?;
        sdk.files.insert(rel, content);
    }
    Ok(())
}

fn norm_global_key(k: &str) -> String {
    k.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

fn is_disabled(val: &str) -> bool {
    matches!(
        val.trim().to_ascii_lowercase().as_str(),
        "false" | "0" | "no"
    )
}

fn parse_filter_names(val: &str) -> Option<Vec<String>> {
    let trimmed = val.trim();
    if trimmed.is_empty()
        || matches!(
            trimmed.to_ascii_lowercase().as_str(),
            "true" | "false" | "1" | "0" | "yes" | "no"
        )
    {
        return None;
    }
    let names: Vec<String> = trimmed
        .split(':')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(norm_global_key)
        .collect();
    if names.is_empty() {
        None
    } else {
        Some(names)
    }
}

fn file_matches_filter(rel: &str, filters: &[String]) -> bool {
    let stem = Path::new(rel)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(rel);
    let norm_stem = norm_global_key(stem);
    let stripped = norm_stem
        .strip_prefix("model")
        .or_else(|| norm_stem.strip_prefix("api"))
        .unwrap_or(&norm_stem);
    let stripped_api = stripped.strip_suffix("api").unwrap_or(stripped);
    filters
        .iter()
        .any(|f| norm_stem == *f || stripped == *f || stripped_api == *f)
}

/// Filter emitted SDK files according to upstream `--global-property` semantics
/// (e.g. `models`, `apis`, `models,apis`, `models=Pet:Category`, `supportingFiles=false`).
pub(crate) fn apply_global_properties(
    sdk: &mut GeneratedSdk,
    target: Target,
    opts: &GeneratorOptions,
) {
    if opts.global_properties.is_empty() {
        return;
    }

    let mut norm: BTreeMap<String, String> = BTreeMap::new();
    for (k, v) in &opts.global_properties {
        norm.insert(norm_global_key(k), v.clone());
    }

    let models_entry = norm.get("models");
    let apis_entry = norm.get("apis");
    let supporting_entry = norm.get("supportingfiles");

    let has_positive_selector = [models_entry, apis_entry, supporting_entry]
        .iter()
        .any(|opt| opt.is_some_and(|v| !is_disabled(v)));

    let include_models = match models_entry {
        Some(v) => !is_disabled(v),
        None => !has_positive_selector,
    };
    let include_apis = match apis_entry {
        Some(v) => !is_disabled(v),
        None => !has_positive_selector,
    };
    let include_supporting = match supporting_entry {
        Some(v) => !is_disabled(v),
        None => !has_positive_selector,
    };

    let model_filter = models_entry.and_then(|v| parse_filter_names(v));
    let api_filter = apis_entry.and_then(|v| parse_filter_names(v));

    sdk.files
        .retain(|rel, _| match classify_sdk_file(target, rel) {
            FileKind::Model => {
                include_models
                    && model_filter
                        .as_ref()
                        .map_or(true, |f| file_matches_filter(rel, f))
            }
            FileKind::ModelIndex => include_models,
            FileKind::Api => {
                include_apis
                    && api_filter
                        .as_ref()
                        .map_or(true, |f| file_matches_filter(rel, f))
            }
            FileKind::ApiIndex => include_apis,
            FileKind::Supporting | FileKind::Readme => include_supporting,
        });

    if !include_models {
        sdk.models.clear();
    } else if let Some(ref filters) = model_filter {
        sdk.models.retain(|ir_name, sym| {
            let n1 = norm_global_key(ir_name);
            let n2 = norm_global_key(sym);
            filters.iter().any(|f| n1 == *f || n2 == *f)
        });
    }
    if !include_apis {
        sdk.operations.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_openapitools_json_batch() {
        let json = r#"{
          "$schema": "node_modules/@openapitools/openapi-generator-cli/config.schema.json",
          "generator-cli": {
            "version": "7.10.0",
            "generators": {
              "ts": {
                "generatorName": "typescript-fetch",
                "inputSpec": "spec.yaml",
                "output": "out/ts",
                "globalProperty": "models,apis",
                "additionalProperties": { "supportsES6": true }
              },
              "py": {
                "generatorName": "python",
                "inputSpec": "spec.yaml",
                "output": "out/py",
                "additionalProperties": "packageName=my_sdk,library=pydantic-v2",
                "skipValidateSpec": true
              }
            }
          }
        }"#;
        let cfg = parse_openapitools_config(json, Path::new("/proj")).unwrap();
        assert_eq!(cfg.version.as_deref(), Some("7.10.0"));
        assert_eq!(cfg.generators.len(), 2);
        let ts = &cfg.generators["ts"];
        assert_eq!(ts.generator_name, "typescript-fetch");
        assert_eq!(ts.input_spec, PathBuf::from("/proj/spec.yaml"));
        assert_eq!(ts.output, PathBuf::from("/proj/out/ts"));
        assert!(ts.global_properties.contains_key("models"));
        assert!(ts.global_properties.contains_key("apis"));
        assert_eq!(
            ts.additional_properties
                .get("supportsES6")
                .map(String::as_str),
            Some("true")
        );

        let py = &cfg.generators["py"];
        assert_eq!(py.package_name.as_deref(), Some("my_sdk"));
        assert!(py.skip_validate_spec);
        assert_eq!(
            py.additional_properties.get("library").map(String::as_str),
            Some("pydantic-v2")
        );
    }

    #[test]
    fn parse_flat_and_structured_generator_config() {
        let flat = r#"{"packageName": "acme_sdk", "library": "pydantic-v2"}"#;
        let cfg = parse_generator_config_str(flat, Path::new("/work")).unwrap();
        assert_eq!(cfg.package_name.as_deref(), Some("acme_sdk"));
        assert_eq!(
            cfg.additional_properties.get("library").map(String::as_str),
            Some("pydantic-v2")
        );

        let structured = r#"
generatorName: rust
inputSpec: api.yaml
outputDir: sdk/rust
additionalProperties:
  packageName: billing_rs
  library: reqwest
globalProperty: models,apis
"#;
        let cfg2 = parse_generator_config_str(structured, Path::new("/work")).unwrap();
        assert_eq!(cfg2.generator_name.as_deref(), Some("rust"));
        assert_eq!(cfg2.input_spec, Some(PathBuf::from("/work/api.yaml")));
        assert_eq!(cfg2.output, Some(PathBuf::from("/work/sdk/rust")));
        assert_eq!(cfg2.package_name.as_deref(), Some("billing_rs"));
        assert!(cfg2.global_properties.contains_key("models"));
    }

    #[test]
    fn malformed_openapitools_returns_typed_error_never_panics() {
        assert!(parse_openapitools_config("{}", Path::new(".")).is_err());
        assert!(parse_openapitools_config(
            r#"{"generator-cli": {"generators": {}}}"#,
            Path::new(".")
        )
        .is_err());
        assert!(parse_openapitools_config(
            r#"{"generator-cli": {"generators": {"a": {}}}}"#,
            Path::new(".")
        )
        .is_err());
    }
}

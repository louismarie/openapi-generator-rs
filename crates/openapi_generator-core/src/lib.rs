#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]
//! # openapi_generator-core
//!
//! Pure Rust OpenAPI 3.0 / 3.1.1 / Swagger 2.0 & Arazzo 1.0.0 engine: YAML/JSON loading,
//! multi-file and JSON-Pointer `$ref` resolution with cycle detection and path-traversal
//! sandboxing, a language-neutral IR, OpenAPI & Arazzo validation, breaking-change diffing,
//! built-in OpenAPI mock server, Spectral-style SARIF 2.1.0 governance linting, and twenty-six
//! production SDK, CLI, MCP & server generators (`typescript-fetch`, `typescript-axios`,
//! `typescript-tanstack-query`, `typescript-zod`, `typescript-node-server`,
//! `typescript-node-cli`, `typescript-mcp-server`, `python`, `python-httpx`,
//! `python-stdlib-server`, `python-cli`, `go`, `go-server`, `go-cli`, `rust`, `rust-axum`,
//! `rust-cli`, `rust-mcp-server`, `python-fastapi`, `java`, `java-httpclient`, `java-server`,
//! `java-cli`, `php`, `php-server`, `php-cli`).
//!
//! Library code never panics on malformed input, contains no `unsafe`, and emits byte-for-byte
//! deterministic output (all maps are `BTreeMap`/`BTreeSet`).

pub mod arazzo;
pub mod bundle;
pub mod codegen;
pub mod config;
pub mod diff;
pub mod error;
pub mod governance;
pub mod ir;
pub mod loader;
pub mod lower;
pub mod mock;
pub mod naming;
pub mod pointer;
pub mod swagger2;
pub mod validate;

pub use arazzo::{
    validate_arazzo_path, validate_arazzo_with_sources, validate_json_pointer,
    validate_single_runtime_expression, ArazzoValidationReport,
};
pub use bundle::{load_spec_from_path, LoadOptions};
pub use config::{
    load_generator_config, load_openapitools_config, parse_generator_config_str,
    parse_key_value_list, parse_openapitools_config, BatchGeneratorEntry, GeneratorFileConfig,
    OpenApiToolsConfig, TemplateOverrides,
};
pub use diff::{diff_docs, diff_ir, diff_paths, ApiChange, ChangeSeverity, DiffReport};
pub use error::{GeneratorError, Result};
pub use governance::{
    diff_report_to_sarif, lint_doc, lint_path, lint_report_to_sarif, LintFinding, LintReport,
    LintSeverity,
};
pub use ir::Ir;
pub use loader::parse_spec;
pub use lower::build_ir;
pub use mock::{serve_blocking, MockEngine, MockRequest, MockResponse, MockServerHandle};
pub use swagger2::{is_swagger2, maybe_upgrade_swagger2, upgrade_swagger2};
pub use validate::{validate, ValidationReport};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Component, Path, PathBuf};

/// Supported generator targets (names match upstream `-g` values).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Target {
    TypescriptFetch,
    TypescriptAxios,
    TypescriptTanstackQuery,
    TypescriptZod,
    TypescriptNodeServer,
    TypescriptNodeCli,
    TypescriptMcpServer,
    Python,
    PythonHttpx,
    PythonStdlibServer,
    PythonCli,
    Go,
    GoServer,
    GoCli,
    Rust,
    RustAxum,
    RustCli,
    RustMcpServer,
    PythonFastapi,
    Java,
    JavaHttpClient,
    JavaServer,
    JavaCli,
    Php,
    PhpServer,
    PhpCli,
}

impl Target {
    pub const ALL: [Target; 26] = [
        Target::TypescriptFetch,
        Target::TypescriptAxios,
        Target::TypescriptTanstackQuery,
        Target::TypescriptZod,
        Target::TypescriptNodeServer,
        Target::TypescriptNodeCli,
        Target::TypescriptMcpServer,
        Target::Python,
        Target::PythonHttpx,
        Target::PythonStdlibServer,
        Target::PythonCli,
        Target::Go,
        Target::GoServer,
        Target::GoCli,
        Target::Rust,
        Target::RustAxum,
        Target::RustCli,
        Target::RustMcpServer,
        Target::PythonFastapi,
        Target::Java,
        Target::JavaHttpClient,
        Target::JavaServer,
        Target::JavaCli,
        Target::Php,
        Target::PhpServer,
        Target::PhpCli,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Target::TypescriptFetch => "typescript-fetch",
            Target::TypescriptAxios => "typescript-axios",
            Target::TypescriptTanstackQuery => "typescript-tanstack-query",
            Target::TypescriptZod => "typescript-zod",
            Target::TypescriptNodeServer => "typescript-node-server",
            Target::TypescriptNodeCli => "typescript-node-cli",
            Target::TypescriptMcpServer => "typescript-mcp-server",
            Target::Python => "python",
            Target::PythonHttpx => "python-httpx",
            Target::PythonStdlibServer => "python-stdlib-server",
            Target::PythonCli => "python-cli",
            Target::Go => "go",
            Target::GoServer => "go-server",
            Target::GoCli => "go-cli",
            Target::Rust => "rust",
            Target::RustAxum => "rust-axum",
            Target::RustCli => "rust-cli",
            Target::RustMcpServer => "rust-mcp-server",
            Target::PythonFastapi => "python-fastapi",
            Target::Java => "java",
            Target::JavaHttpClient => "java-httpclient",
            Target::JavaServer => "java-server",
            Target::JavaCli => "java-cli",
            Target::Php => "php",
            Target::PhpServer => "php-server",
            Target::PhpCli => "php-cli",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Target::TypescriptFetch => {
                "TypeScript client using the Fetch API (interfaces, FromJSON/ToJSON, typed APIs)"
            }
            Target::TypescriptAxios => {
                "TypeScript client with Axios-compatible typed APIs (Promise<{ data: T }>, FromJSON/ToJSON)"
            }
            Target::TypescriptTanstackQuery => {
                "TypeScript TanStack Query v5 hooks (use*Query, use*Mutation, deterministic queryKeys) layered on typescript-fetch"
            }
            Target::TypescriptZod => {
                "TypeScript Zod v3/v4 runtime validation schemas (z.object/z.enum/z.union/z.tuple/z.lazy) + inferred types"
            }
            Target::TypescriptNodeServer => {
                "Zero-dependency Node 22/24 TypeScript HTTP server stub built on node:http (handler interfaces, typed router, param extraction, JSON validation & createServer)"
            }
            Target::TypescriptNodeCli => {
                "Zero-dependency strict TypeScript / Node 22/24 CLI client using built-in fetch (cli.ts + package.json, subcommand per operationId, auth/param/body flags, pretty JSON stdout & non-zero 4xx/5xx exits)"
            }
            Target::TypescriptMcpServer => {
                "Zero-dependency TypeScript Model Context Protocol (MCP) JSON-RPC 2.0 AI tool server (initialize, tools/list with JSON Schema inputSchema, tools/call via fetch)"
            }
            Target::Python => {
                "Python 3 client with @dataclass or Pydantic v2 models and a stdlib urllib transport"
            }
            Target::PythonHttpx => {
                "Modern Python 3.10+ async SDK (async def, httpx.AsyncClient + offline asyncio fallback, PEP 484/604 hints, Pydantic-v2/dataclass+TypedDict models)"
            }
            Target::PythonStdlibServer => {
                "Zero-dependency Python 3.12+ typed HTTP server stub (ThreadingHTTPServer, regex route dispatcher, @dataclass + TypedDict models, JSON request validation & error responder)"
            }
            Target::PythonCli => {
                "Zero-dependency Python 3.12+ CLI client using stdlib argparse + urllib.request (cli.py, subcommand per operationId, auth/param/body flags, pretty JSON stdout & non-zero 4xx/5xx exits)"
            }
            Target::Go => "Go client with typed structs, enum constants and a net/http transport",
            Target::GoServer => {
                "Go 1.22+ net/http server with pattern ServeMux router, servicer interfaces, JSON decoder/validator & typed errors"
            }
            Target::GoCli => {
                "Zero-external-dependency Go 1.22+ CLI client (cmd/<pkg>/main.go, subcommand per operationId, --base-url/--bearer-token/--api-key/--path-*/--query-*/--body-json, formatted JSON stdout, non-zero exit on 4xx/5xx)"
            }
            Target::Rust => {
                "Rust client with serde models, typed API structs and reqwest-compatible transport"
            }
            Target::RustAxum => {
                "Rust Axum-compatible server stubs with typed traits, extractors, router and zero-unsafe HTTP runtime"
            }
            Target::RustCli => {
                "Standalone zero-extra-dep Rust CLI client for any OpenAPI spec (subcommand per operationId, --base-url/--bearer-token/--api-key/--path-*/--query-*/--body-json, pretty JSON stdout, non-zero exit on 4xx/5xx)"
            }
            Target::RustMcpServer => {
                "Standalone zero-extra-dep Rust STDIO Model Context Protocol (MCP) JSON-RPC 2.0 server (initialize, tools/list with resolved JSON Schema inputSchema, tools/call forwarding live over stdlib TCP HTTP)"
            }
            Target::PythonFastapi => {
                "Python FastAPI server stubs with Pydantic v2 models, APIRouter endpoints and abstract service interfaces"
            }
            Target::Java => {
                "Java 21 client using stdlib java.net.http.HttpClient, record models, enums and zero-dependency JSON codec"
            }
            Target::JavaHttpClient => {
                "Modern zero-dependency JDK 21 java.net.http.HttpClient async/sync SDK (CompletableFuture<T>, fluent builder, virtual threads, record/POJO models, bearer/apiKey/basic auth)"
            }
            Target::JavaServer => {
                "Java 21 HTTP server stub using stdlib com.sun.net.httpserver.HttpServer, virtual threads, service interfaces, router & zero-dependency JSON codec"
            }
            Target::JavaCli => {
                "Zero-dependency JDK 21 CLI client using stdlib java.net.http.HttpClient (Main.java, subcommand per operationId, auth/param/body flags, pretty JSON stdout & non-zero 4xx/5xx exits)"
            }
            Target::Php => {
                "Strict PHP 8.2+ client (declare(strict_types=1)), readonly DTOs, backed enums and typed API clients"
            }
            Target::PhpServer => {
                "Zero-dependency strict PHP 8.3 HTTP server router, per-tag handler interfaces, readonly DTOs (fromArray/toArray) and JSON response writer"
            }
            Target::PhpCli => {
                "Zero-dependency strict PHP 8.3 CLI client using stream_context_create / file_get_contents (cli.php, subcommand per operationId, auth/param/body flags, JSON stdout & non-zero 4xx/5xx exits)"
            }
        }
    }

    pub fn from_name(name: &str) -> Result<Target> {
        match name.trim().to_ascii_lowercase().as_str() {
            "typescript-fetch" | "ts-fetch" | "typescript" => Ok(Target::TypescriptFetch),
            "typescript-axios" | "ts-axios" | "axios" => Ok(Target::TypescriptAxios),
            "typescript-tanstack-query"
            | "tanstack-query"
            | "react-query"
            | "ts-tanstack-query" => Ok(Target::TypescriptTanstackQuery),
            "typescript-zod" | "ts-zod" | "zod" => Ok(Target::TypescriptZod),
            "typescript-node-server" | "ts-node-server" | "node-server" | "typescript-server" => {
                Ok(Target::TypescriptNodeServer)
            }
            "typescript-node-cli" | "ts-node-cli" | "node-cli" | "ts-cli" | "cli-ts" => {
                Ok(Target::TypescriptNodeCli)
            }
            "typescript-mcp-server" | "ts-mcp-server" | "mcp-server" | "typescript-mcp" | "mcp" => {
                Ok(Target::TypescriptMcpServer)
            }
            "python" | "py" => Ok(Target::Python),
            "python-httpx" | "py-httpx" | "httpx" | "python-async" => Ok(Target::PythonHttpx),
            "python-stdlib-server"
            | "py-stdlib-server"
            | "python-server"
            | "python-http-server" => Ok(Target::PythonStdlibServer),
            "python-cli" | "py-cli" | "cli-python" | "cli-py" => Ok(Target::PythonCli),
            "go" | "golang" => Ok(Target::Go),
            "go-server" | "golang-server" | "go-http-server" => Ok(Target::GoServer),
            "go-cli" | "golang-cli" | "cli-go" => Ok(Target::GoCli),
            "rust" | "rs" => Ok(Target::Rust),
            "rust-axum" | "axum" => Ok(Target::RustAxum),
            "rust-cli" | "rs-cli" | "cli-rust" => Ok(Target::RustCli),
            "rust-mcp-server" | "rs-mcp-server" | "rust-mcp" | "mcp-rust" => {
                Ok(Target::RustMcpServer)
            }
            "python-fastapi" | "fastapi" => Ok(Target::PythonFastapi),
            "java" | "java21" => Ok(Target::Java),
            "java-httpclient" | "java-native" | "java21-httpclient" | "java-async" => {
                Ok(Target::JavaHttpClient)
            }
            "java-server" | "java21-server" | "java-http-server" => Ok(Target::JavaServer),
            "java-cli" | "java21-cli" | "cli-java" => Ok(Target::JavaCli),
            "php" | "php8" => Ok(Target::Php),
            "php-server" | "php8-server" | "php-http-server" => Ok(Target::PhpServer),
            "php-cli" | "php8-cli" | "cli-php" => Ok(Target::PhpCli),
            other => Err(GeneratorError::UnknownGenerator(other.to_string())),
        }
    }
}

impl std::fmt::Display for Target {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// Generator options (`--package-name`, `--additional-properties k=v`,
/// `--global-property models,apis`, `--template-dir <dir>`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GeneratorOptions {
    pub package_name: Option<String>,
    #[serde(default)]
    pub additional_properties: BTreeMap<String, String>,
    #[serde(default)]
    pub global_properties: BTreeMap<String, String>,
    #[serde(default)]
    pub template_overrides: TemplateOverrides,
}

impl GeneratorOptions {
    pub fn get(&self, key: &str) -> Option<&str> {
        self.additional_properties.get(key).map(String::as_str)
    }
}

/// A generated SDK: relative file path → file contents, plus contract metadata.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GeneratedSdk {
    pub target: String,
    pub files: BTreeMap<String, String>,
    /// IR model name → generated symbol name in the target language.
    pub models: BTreeMap<String, String>,
    /// Operation id → generated method name in the target language.
    pub operations: BTreeMap<String, String>,
    pub warnings: Vec<String>,
}

/// Validate that a relative output path cannot escape an output root directory.
/// Rejects empty paths, leading/trailing/double slashes, backslashes, NUL bytes,
/// absolute/prefix components, `.`, and `..`.
pub fn validate_output_rel_path(rel: &str) -> Result<PathBuf> {
    if rel.is_empty()
        || rel.contains('\0')
        || rel.contains('\\')
        || rel.starts_with('/')
        || rel.ends_with('/')
    {
        return Err(GeneratorError::PathTraversal(rel.to_string()));
    }
    let rel_path = Path::new(rel);
    if rel_path.is_absolute() {
        return Err(GeneratorError::PathTraversal(rel.to_string()));
    }
    let mut clean = PathBuf::new();
    let mut count = 0usize;
    for comp in rel_path.components() {
        match comp {
            Component::Normal(seg) => {
                let s = seg.to_string_lossy();
                if s.is_empty() || s == "." || s == ".." {
                    return Err(GeneratorError::PathTraversal(rel.to_string()));
                }
                clean.push(seg);
                count += 1;
            }
            _ => return Err(GeneratorError::PathTraversal(rel.to_string())),
        }
    }
    if count == 0 {
        return Err(GeneratorError::PathTraversal(rel.to_string()));
    }
    Ok(clean)
}

impl GeneratedSdk {
    /// Verify every emitted file path is strictly confined within an output root.
    pub fn validate_paths(&self) -> Result<()> {
        for rel in self.files.keys() {
            validate_output_rel_path(rel)?;
        }
        Ok(())
    }

    /// Write every generated file safely into `out_dir`, enforcing strict canonicalized
    /// output-path confinement (rejecting `..`, absolute paths, backslashes, NUL bytes,
    /// and symlinks escaping `out_dir`).
    pub fn write_to_dir(&self, out_dir: &Path) -> Result<()> {
        self.validate_paths()?;
        fs::create_dir_all(out_dir).map_err(|e| {
            GeneratorError::Io(format!(
                "failed to create output directory `{}`: {e}",
                out_dir.display()
            ))
        })?;
        let canonical_root = fs::canonicalize(out_dir).map_err(|e| {
            GeneratorError::Io(format!(
                "failed to canonicalize output directory `{}`: {e}",
                out_dir.display()
            ))
        })?;

        for (rel, content) in &self.files {
            let clean_rel = validate_output_rel_path(rel)?;
            let dest = canonical_root.join(&clean_rel);
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent).map_err(|e| {
                    GeneratorError::Io(format!(
                        "failed to create directory `{}`: {e}",
                        parent.display()
                    ))
                })?;
                let canonical_parent = fs::canonicalize(parent).map_err(|e| {
                    GeneratorError::Io(format!(
                        "failed to canonicalize directory `{}`: {e}",
                        parent.display()
                    ))
                })?;
                if !canonical_parent.starts_with(&canonical_root) {
                    return Err(GeneratorError::PathTraversal(rel.clone()));
                }
            }
            // Reject writing through an existing symlink that escapes `out_dir`.
            if let Ok(meta) = fs::symlink_metadata(&dest) {
                if meta.file_type().is_symlink() {
                    let target = fs::canonicalize(&dest)
                        .map_err(|_| GeneratorError::PathTraversal(rel.clone()))?;
                    if !target.starts_with(&canonical_root) {
                        return Err(GeneratorError::PathTraversal(rel.clone()));
                    }
                }
            }
            fs::write(&dest, content).map_err(|e| {
                GeneratorError::Io(format!("failed to write `{}`: {e}", dest.display()))
            })?;
        }
        Ok(())
    }
}

/// Generate an SDK from an already-lowered IR.
pub fn generate_ir(ir: &Ir, target: Target, opts: &GeneratorOptions) -> Result<GeneratedSdk> {
    let mut sdk = match target {
        Target::TypescriptFetch => codegen::typescript_fetch::generate(ir, opts),
        Target::TypescriptAxios => codegen::typescript_axios::generate(ir, opts),
        Target::TypescriptTanstackQuery => codegen::typescript_tanstack_query::generate(ir, opts),
        Target::TypescriptZod => codegen::typescript_zod::generate(ir, opts),
        Target::TypescriptNodeServer => codegen::typescript_node_server::generate(ir, opts),
        Target::TypescriptNodeCli => codegen::typescript_node_cli::generate(ir, opts),
        Target::TypescriptMcpServer => codegen::typescript_mcp_server::generate(ir, opts),
        Target::Python => codegen::python::generate(ir, opts),
        Target::PythonHttpx => codegen::python_httpx::generate(ir, opts),
        Target::PythonStdlibServer => codegen::python_stdlib_server::generate(ir, opts),
        Target::PythonCli => codegen::python_cli::generate(ir, opts),
        Target::Go => codegen::go::generate(ir, opts),
        Target::GoServer => codegen::go_server::generate(ir, opts),
        Target::GoCli => codegen::go_cli::generate(ir, opts),
        Target::Rust => codegen::rust_client::generate(ir, opts),
        Target::RustAxum => codegen::rust_axum::generate(ir, opts),
        Target::RustCli => codegen::rust_cli::generate(ir, opts),
        Target::RustMcpServer => codegen::rust_mcp_server::generate(ir, opts),
        Target::PythonFastapi => codegen::python_fastapi::generate(ir, opts),
        Target::Java => codegen::java::generate(ir, opts),
        Target::JavaHttpClient => codegen::java_httpclient::generate(ir, opts),
        Target::JavaServer => codegen::java_server::generate(ir, opts),
        Target::JavaCli => codegen::java_cli::generate(ir, opts),
        Target::Php => codegen::php::generate(ir, opts),
        Target::PhpServer => codegen::php_server::generate(ir, opts),
        Target::PhpCli => codegen::php_cli::generate(ir, opts),
    }?;
    config::apply_template_overrides(&mut sdk, ir, target, opts)?;
    config::apply_global_properties(&mut sdk, target, opts);
    sdk.validate_paths()?;
    sdk.warnings.extend(ir.warnings.iter().cloned());
    Ok(sdk)
}

/// Generate an SDK from a parsed OpenAPI document.
pub fn generate(doc: &Value, target: Target, opts: &GeneratorOptions) -> Result<GeneratedSdk> {
    let ir = build_ir(doc)?;
    generate_ir(&ir, target, opts)
}

/// Generate an SDK from YAML or JSON text.
pub fn generate_from_str(
    text: &str,
    target: Target,
    opts: &GeneratorOptions,
) -> Result<GeneratedSdk> {
    let doc = parse_spec(text)?;
    generate(&doc, target, opts)
}

/// Generate an SDK from an OpenAPI file on disk, resolving relative multi-file `$ref`s.
pub fn generate_from_path(
    path: &Path,
    target: Target,
    opts: &GeneratorOptions,
    load_opts: &LoadOptions,
) -> Result<GeneratedSdk> {
    let doc = load_spec_from_path(path, load_opts)?;
    generate(&doc, target, opts)
}

/// Validate an OpenAPI file on disk, resolving relative multi-file `$ref`s.
pub fn validate_path(path: &Path, load_opts: &LoadOptions) -> Result<ValidationReport> {
    let doc = load_spec_from_path(path, load_opts)?;
    Ok(validate(&doc))
}

/// Backwards-compatible helper used by early versions of the parity harness.
pub fn generate_typescript_fetch(spec: &Value) -> Result<GeneratedSdk> {
    generate(spec, Target::TypescriptFetch, &GeneratorOptions::default())
}

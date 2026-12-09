#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]
//! # openapi_generator-core
//!
//! Pure Rust OpenAPI 3.0 / 3.1 / Swagger 2.0 engine: YAML/JSON loading, multi-file and
//! JSON-Pointer `$ref` resolution with cycle detection and path-traversal sandboxing, a
//! language-neutral IR, validation, breaking-change diffing, built-in OpenAPI mock server, and
//! ten production SDK & server generators (`typescript-fetch`, `typescript-axios`,
//! `typescript-tanstack-query`, `python`, `go`, `rust`, `rust-axum`, `python-fastapi`, `java`,
//! `php`).
//!
//! Library code never panics on malformed input, contains no `unsafe`, and emits byte-for-byte
//! deterministic output (all maps are `BTreeMap`/`BTreeSet`).

pub mod bundle;
pub mod codegen;
pub mod config;
pub mod diff;
pub mod error;
pub mod ir;
pub mod loader;
pub mod lower;
pub mod mock;
pub mod naming;
pub mod pointer;
pub mod swagger2;
pub mod validate;

pub use bundle::{load_spec_from_path, LoadOptions};
pub use config::{
    load_generator_config, load_openapitools_config, parse_generator_config_str,
    parse_key_value_list, parse_openapitools_config, BatchGeneratorEntry, GeneratorFileConfig,
    OpenApiToolsConfig, TemplateOverrides,
};
pub use diff::{diff_docs, diff_ir, diff_paths, ApiChange, ChangeSeverity, DiffReport};
pub use error::{GeneratorError, Result};
pub use ir::Ir;
pub use loader::parse_spec;
pub use lower::build_ir;
pub use mock::{serve_blocking, MockEngine, MockRequest, MockResponse, MockServerHandle};
pub use swagger2::{is_swagger2, maybe_upgrade_swagger2, upgrade_swagger2};
pub use validate::{validate, ValidationReport};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;

/// Supported generator targets (names match upstream `-g` values).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Target {
    TypescriptFetch,
    TypescriptAxios,
    TypescriptTanstackQuery,
    Python,
    Go,
    Rust,
    RustAxum,
    PythonFastapi,
    Java,
    Php,
}

impl Target {
    pub const ALL: [Target; 10] = [
        Target::TypescriptFetch,
        Target::TypescriptAxios,
        Target::TypescriptTanstackQuery,
        Target::Python,
        Target::Go,
        Target::Rust,
        Target::RustAxum,
        Target::PythonFastapi,
        Target::Java,
        Target::Php,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Target::TypescriptFetch => "typescript-fetch",
            Target::TypescriptAxios => "typescript-axios",
            Target::TypescriptTanstackQuery => "typescript-tanstack-query",
            Target::Python => "python",
            Target::Go => "go",
            Target::Rust => "rust",
            Target::RustAxum => "rust-axum",
            Target::PythonFastapi => "python-fastapi",
            Target::Java => "java",
            Target::Php => "php",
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
            Target::Python => {
                "Python 3 client with @dataclass or Pydantic v2 models and a stdlib urllib transport"
            }
            Target::Go => "Go client with typed structs, enum constants and a net/http transport",
            Target::Rust => {
                "Rust client with serde models, typed API structs and reqwest-compatible transport"
            }
            Target::RustAxum => {
                "Rust Axum-compatible server stubs with typed traits, extractors, router and zero-unsafe HTTP runtime"
            }
            Target::PythonFastapi => {
                "Python FastAPI server stubs with Pydantic v2 models, APIRouter endpoints and abstract service interfaces"
            }
            Target::Java => {
                "Java 21 client using stdlib java.net.http.HttpClient, record models, enums and zero-dependency JSON codec"
            }
            Target::Php => {
                "Strict PHP 8.2+ client (declare(strict_types=1)), readonly DTOs, backed enums and typed API clients"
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
            "python" | "py" => Ok(Target::Python),
            "go" | "golang" => Ok(Target::Go),
            "rust" | "rs" => Ok(Target::Rust),
            "rust-axum" | "axum" => Ok(Target::RustAxum),
            "python-fastapi" | "fastapi" => Ok(Target::PythonFastapi),
            "java" | "java21" => Ok(Target::Java),
            "php" | "php8" => Ok(Target::Php),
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

/// Generate an SDK from an already-lowered IR.
pub fn generate_ir(ir: &Ir, target: Target, opts: &GeneratorOptions) -> Result<GeneratedSdk> {
    let mut sdk = match target {
        Target::TypescriptFetch => codegen::typescript_fetch::generate(ir, opts),
        Target::TypescriptAxios => codegen::typescript_axios::generate(ir, opts),
        Target::TypescriptTanstackQuery => codegen::typescript_tanstack_query::generate(ir, opts),
        Target::Python => codegen::python::generate(ir, opts),
        Target::Go => codegen::go::generate(ir, opts),
        Target::Rust => codegen::rust_client::generate(ir, opts),
        Target::RustAxum => codegen::rust_axum::generate(ir, opts),
        Target::PythonFastapi => codegen::python_fastapi::generate(ir, opts),
        Target::Java => codegen::java::generate(ir, opts),
        Target::Php => codegen::php::generate(ir, opts),
    }?;
    config::apply_template_overrides(&mut sdk, ir, target, opts);
    config::apply_global_properties(&mut sdk, target, opts);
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

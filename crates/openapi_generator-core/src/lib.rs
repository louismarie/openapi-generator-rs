#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]
//! # openapi_generator-core
//!
//! Pure Rust OpenAPI 3.0 / 3.1 engine: YAML/JSON loading, JSON-Pointer `$ref` resolution with
//! cycle detection, a language-neutral IR, validation, and three production SDK generators
//! (`typescript-fetch`, `python`, `go`).
//!
//! Library code never panics on malformed input, contains no `unsafe`, and emits byte-for-byte
//! deterministic output (all maps are `BTreeMap`/`BTreeSet`).

pub mod codegen;
pub mod error;
pub mod ir;
pub mod loader;
pub mod lower;
pub mod naming;
pub mod pointer;
pub mod validate;

pub use error::{GeneratorError, Result};
pub use ir::Ir;
pub use loader::parse_spec;
pub use lower::build_ir;
pub use validate::{validate, ValidationReport};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// Supported generator targets (names match upstream `-g` values).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Target {
    TypescriptFetch,
    Python,
    Go,
}

impl Target {
    pub const ALL: [Target; 3] = [Target::TypescriptFetch, Target::Python, Target::Go];

    pub fn name(self) -> &'static str {
        match self {
            Target::TypescriptFetch => "typescript-fetch",
            Target::Python => "python",
            Target::Go => "go",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Target::TypescriptFetch => {
                "TypeScript client using the Fetch API (interfaces, FromJSON/ToJSON, typed APIs)"
            }
            Target::Python => {
                "Python 3 client with @dataclass models and a zero-dependency urllib transport"
            }
            Target::Go => "Go client with typed structs, enum constants and a net/http transport",
        }
    }

    pub fn from_name(name: &str) -> Result<Target> {
        match name.trim().to_ascii_lowercase().as_str() {
            "typescript-fetch" | "ts-fetch" | "typescript" => Ok(Target::TypescriptFetch),
            "python" | "py" => Ok(Target::Python),
            "go" | "golang" => Ok(Target::Go),
            other => Err(GeneratorError::UnknownGenerator(other.to_string())),
        }
    }
}

impl std::fmt::Display for Target {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// Generator options (`--package-name`, `--additional-properties k=v`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GeneratorOptions {
    pub package_name: Option<String>,
    pub additional_properties: BTreeMap<String, String>,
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
        Target::Python => codegen::python::generate(ir, opts),
        Target::Go => codegen::go::generate(ir, opts),
    }?;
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

/// Backwards-compatible helper used by early versions of the parity harness.
pub fn generate_typescript_fetch(spec: &Value) -> Result<GeneratedSdk> {
    generate(spec, Target::TypescriptFetch, &GeneratorOptions::default())
}

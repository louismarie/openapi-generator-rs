#![forbid(unsafe_code)]

mod runtime_test;

use clap::{Parser, Subcommand};
use openapi_generator_core::{
    build_ir, generate_ir, load_openapitools_config, load_spec_from_path, validate, GeneratedSdk,
    GeneratorOptions, LoadOptions, Target, TemplateOverrides,
};
use runtime_test::{run_runtime_contract_suite, RuntimeTestResult};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

#[derive(Debug, Parser)]
#[command(name = "openapi_generator-parity")]
struct Cli {
    #[command(subcommand)]
    command: SubCmd,
}

#[derive(Debug, Subcommand)]
enum SubCmd {
    Verify {
        #[arg(long)]
        strict: bool,
        #[arg(long)]
        live_oracle: bool,
        /// Skip the live mock HTTP runtime contract tests.
        #[arg(long)]
        skip_runtime: bool,
    },
    Bench {
        /// Skip Docker JVM comparison even if Docker is installed.
        #[arg(long)]
        rust_only: bool,
    },
}

#[derive(Debug, Deserialize)]
struct Manifest {
    repo: String,
    upstream: String,
    cases: Vec<ManifestCase>,
}

#[derive(Debug, Deserialize)]
struct ManifestCase {
    id: String,
    #[serde(default)]
    category: String,
    description: String,
    fixture: String,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
struct TargetResult {
    target: String,
    passed: bool,
    deterministic: bool,
    elapsed_us: u128,
    files: usize,
    models: usize,
    operations: usize,
    compiler_check: String,
    detail: String,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
struct CaseReport {
    id: String,
    category: String,
    description: String,
    passed: bool,
    models: usize,
    operations: usize,
    targets: Vec<TargetResult>,
    detail: String,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
struct OracleComparison {
    fixture_id: String,
    target: String,
    passed: bool,
    rust_ms: f64,
    jvm_ms: f64,
    speedup: f64,
    rust_rss_mb: Option<f64>,
    jvm_rss_mb: Option<f64>,
    rust_models: usize,
    jvm_models: usize,
    rust_apis: usize,
    jvm_apis: usize,
    rust_ops: usize,
    jvm_ops: usize,
    rust_fields: usize,
    jvm_fields: usize,
    detail: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct ParityReport {
    repo: String,
    upstream: String,
    passed_cells: usize,
    total_cells: usize,
    passed_cases: usize,
    total_cases: usize,
    pass_rate_pct: f64,
    live_oracle: bool,
    tsc_version: Option<String>,
    node_version: Option<String>,
    python_version: Option<String>,
    go_check_mode: String,
    java_check_mode: String,
    php_check_mode: String,
    rustc_version: Option<String>,
    cases: Vec<CaseReport>,
    runtime_tests: Vec<RuntimeTestResult>,
    oracle_comparisons: Vec<OracleComparison>,
}

fn find_tsc() -> Option<PathBuf> {
    let local = PathBuf::from("oracle/node_modules/.bin/tsc");
    if local.is_file() {
        return Some(fs::canonicalize(&local).unwrap_or(local));
    }
    let probe = Command::new("tsc").arg("--version").output();
    if probe.is_ok_and(|o| o.status.success()) {
        return Some(PathBuf::from("tsc"));
    }
    None
}

fn tool_version(bin: &Path, arg: &str) -> Option<String> {
    let out = Command::new(bin).arg(arg).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text.lines().next().unwrap_or("").trim();
    if line.is_empty() {
        let err = String::from_utf8_lossy(&out.stderr);
        let eline = err.lines().next().unwrap_or("").trim();
        if eline.is_empty() {
            None
        } else {
            Some(eline.to_string())
        }
    } else {
        Some(line.to_string())
    }
}

fn has_go_on_path() -> bool {
    Command::new("go")
        .arg("version")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn detect_docker_go_image() -> Option<String> {
    for img in ["golang:1.26-bookworm", "golang:1.23-alpine"] {
        let ok = Command::new("docker")
            .args(["image", "inspect", img])
            .output()
            .is_ok_and(|o| o.status.success());
        if ok {
            return Some(img.to_string());
        }
    }
    None
}

fn has_javac_on_path() -> bool {
    Command::new("javac")
        .arg("-version")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn detect_docker_java_image() -> Option<String> {
    for img in ["eclipse-temurin:21-jdk-alpine", "eclipse-temurin:21-jdk"] {
        let ok = Command::new("docker")
            .args(["image", "inspect", img])
            .output()
            .is_ok_and(|o| o.status.success());
        if ok {
            return Some(img.to_string());
        }
    }
    None
}

fn has_php_on_path() -> bool {
    Command::new("php")
        .arg("-v")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn detect_docker_php_image() -> Option<String> {
    for img in ["php:8.3-cli-alpine", "php:8.2-cli-alpine", "php:cli-alpine"] {
        let ok = Command::new("docker")
            .args(["image", "inspect", img])
            .output()
            .is_ok_and(|o| o.status.success());
        if ok {
            return Some(img.to_string());
        }
    }
    None
}

fn has_oracle_docker_image() -> bool {
    Command::new("docker")
        .args([
            "image",
            "inspect",
            "openapitools/openapi-generator-cli:latest",
        ])
        .output()
        .is_ok_and(|o| o.status.success())
}

fn current_uid_gid() -> String {
    let uid = Command::new("id")
        .arg("-u")
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_else(|| "1000".to_string());
    let gid = Command::new("id")
        .arg("-g")
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_else(|| "1000".to_string());
    format!("{uid}:{gid}")
}

fn write_sdk(dir: &Path, sdk: &GeneratedSdk) -> Result<(), Box<dyn std::error::Error>> {
    if dir.exists() {
        fs::remove_dir_all(dir)?;
    }
    sdk.write_to_dir(dir)?;
    Ok(())
}

const AMBIENT_ZOD_DTS: &str = r#"declare module 'zod' {
    export namespace z {
        export interface ZodType<Output = unknown, Def = unknown, Input = Output> {
            readonly _output: Output;
            readonly _def: Def;
            readonly _input: Input;
            optional(): ZodOptional<this>;
            nullable(): ZodNullable<this>;
            parse(data: unknown): Output;
            safeParse(data: unknown): { success: true; data: Output } | { success: false; error: unknown };
        }
        export type ZodTypeAny = ZodType<any, any, any>;
        export type TypeOf<T extends ZodTypeAny> = T extends ZodType<infer O, any, any> ? O : never;
        export { TypeOf as infer };

        export interface ZodOptional<T extends ZodTypeAny> extends ZodType<TypeOf<T> | undefined> {
            readonly _optional: true;
        }
        export interface ZodNullable<T extends ZodTypeAny> extends ZodType<TypeOf<T> | null> {
            readonly _nullable: true;
        }

        export interface ZodString extends ZodType<string> {
            min(n: number): this;
            max(n: number): this;
            regex(re: RegExp): this;
            email(): this;
            url(): this;
            uuid(): this;
            datetime(): this;
            date(): this;
        }
        export interface ZodNumber extends ZodType<number> {
            int(): this;
            min(n: number): this;
            max(n: number): this;
            gt(n: number): this;
            lt(n: number): this;
            gte(n: number): this;
            lte(n: number): this;
        }
        export interface ZodBoolean extends ZodType<boolean> {}
        export interface ZodUnknown extends ZodType<unknown> {}
        export interface ZodVoid extends ZodType<void> {}
        export interface ZodLiteral<T extends string | number | boolean> extends ZodType<T> {}
        export interface ZodEnum<T extends readonly [string, ...string[]]> extends ZodType<T[number]> {}
        export interface ZodArray<T extends ZodTypeAny> extends ZodType<Array<TypeOf<T>>> {
            min(n: number): this;
            max(n: number): this;
        }
        export type TupleOutput<T extends readonly ZodTypeAny[]> = {
            -readonly [K in keyof T]: T[K] extends ZodTypeAny ? TypeOf<T[K]> : never;
        };
        export interface ZodTuple<T extends readonly ZodTypeAny[]> extends ZodType<TupleOutput<T>> {}
        export interface ZodRecord<V extends ZodTypeAny> extends ZodType<Record<string, TypeOf<V>>> {}

        type OptionalKeys<T extends Record<string, ZodTypeAny>> = {
            [K in keyof T]: T[K] extends ZodOptional<any> ? K : never;
        }[keyof T];
        type RequiredKeys<T extends Record<string, ZodTypeAny>> = Exclude<keyof T, OptionalKeys<T>>;
        export type ObjectOutput<T extends Record<string, ZodTypeAny>> =
            { [K in RequiredKeys<T>]: TypeOf<T[K]> } &
            { [K in OptionalKeys<T>]?: TypeOf<T[K]> };

        export interface ZodObject<T extends Record<string, ZodTypeAny>> extends ZodType<ObjectOutput<T>> {
            passthrough(): ZodType<ObjectOutput<T> & Record<string, unknown>>;
            catchall<C extends ZodTypeAny>(schema: C): ZodType<ObjectOutput<T> & Record<string, unknown>>;
        }
        export interface ZodUnion<T extends readonly [ZodTypeAny, ZodTypeAny, ...ZodTypeAny[]]>
            extends ZodType<TypeOf<T[number]>> {}
        export interface ZodLazy<T extends ZodTypeAny> extends ZodType<TypeOf<T>> {}

        export function string(): ZodString;
        export function number(): ZodNumber;
        export function boolean(): ZodBoolean;
        export function unknown(): ZodUnknown;
        export function any(): ZodType<any>;
        export function void_(): ZodVoid;
        export { void_ as void };
        export function literal<T extends string | number | boolean>(val: T): ZodLiteral<T>;
        export function enum_<U extends string, T extends readonly [U, ...U[]]>(values: T): ZodEnum<T>;
        export { enum_ as enum };
        export function array<T extends ZodTypeAny>(schema: T): ZodArray<T>;
        export function tuple<T extends [] | [ZodTypeAny, ...ZodTypeAny[]]>(items: T): ZodTuple<T>;
        export function record<V extends ZodTypeAny>(key: ZodType<string>, value: V): ZodRecord<V>;
        export function object<T extends Record<string, ZodTypeAny>>(shape: T): ZodObject<T>;
        export function union<T extends readonly [ZodTypeAny, ZodTypeAny, ...ZodTypeAny[]]>(
            options: T,
        ): ZodUnion<T>;
        export function lazy<T extends ZodTypeAny>(getter: () => T): ZodLazy<T>;
        export function instanceof_<T extends new (...args: any[]) => any>(cls: T): ZodType<InstanceType<T>>;
        export { instanceof_ as instanceof };
    }
    export { z };
    export default z;
}
"#;

const AMBIENT_NODE_HTTP_DTS: &str = r#"declare module 'node:http' {
    export interface IncomingHttpHeaders {
        [header: string]: string | string[] | undefined;
    }
    export interface IncomingMessage {
        method?: string;
        url?: string;
        headers: IncomingHttpHeaders;
        on(event: 'data', listener: (chunk: Uint8Array | string) => void): this;
        on(event: 'end', listener: () => void): this;
        on(event: 'error', listener: (err: Error) => void): this;
        on(event: string, listener: (...args: any[]) => void): this;
    }
    export interface ServerResponse {
        writeHead(statusCode: number, headers?: Record<string, string | string[] | number>): this;
        end(chunk?: Uint8Array | string, cb?: () => void): this;
    }
    export interface AddressInfo {
        address: string;
        family: string;
        port: number;
    }
    export interface Server {
        listen(port?: number, hostname?: string, listeningListener?: () => void): this;
        address(): AddressInfo | string | null;
        close(callback?: (err?: Error) => void): this;
    }
    export function createServer(
        requestListener?: (req: IncomingMessage, res: ServerResponse) => void,
    ): Server;
}
"#;

fn check_typescript_zod(dir: &Path, tsc_bin: &Path) -> Result<(), String> {
    // Provide offline ambient `zod` type defs for strict verification without network fetches.
    fs::write(dir.join("__ambient_zod.d.ts"), AMBIENT_ZOD_DTS).map_err(|e| e.to_string())?;
    check_typescript(dir, tsc_bin)
}

fn check_typescript_node_server(dir: &Path, tsc_bin: &Path) -> Result<(), String> {
    // Provide offline ambient `node:http` type defs so strict verification needs zero network/npm.
    fs::write(dir.join("__ambient_node_http.d.ts"), AMBIENT_NODE_HTTP_DTS)
        .map_err(|e| e.to_string())?;
    check_typescript(dir, tsc_bin)
}

fn check_typescript(dir: &Path, tsc_bin: &Path) -> Result<(), String> {
    let tsconfig = serde_json::json!({
        "compilerOptions": {
            "target": "ES2022",
            "module": "ESNext",
            "moduleResolution": "bundler",
            "lib": ["ES2022", "DOM"],
            "strict": true,
            "noEmit": true,
            "skipLibCheck": true
        },
        "include": ["**/*.ts"]
    });
    fs::write(
        dir.join("tsconfig.json"),
        serde_json::to_string_pretty(&tsconfig).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;

    let out = Command::new(tsc_bin)
        .arg("-p")
        .arg(dir.join("tsconfig.json"))
        .arg("--noEmit")
        .arg("--strict")
        .output()
        .map_err(|e| format!("failed to run tsc: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let stdout = String::from_utf8_lossy(&out.stdout);
        let combined = format!("{stdout}\n{stderr}");
        let snippet: String = combined.lines().take(12).collect::<Vec<_>>().join(" | ");
        Err(format!("tsc failed: {snippet}"))
    }
}

fn collect_files_with_ext(dir: &Path, ext: &str, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            if path.file_name().and_then(|n| n.to_str()) == Some("__pycache__") {
                continue;
            }
            collect_files_with_ext(&path, ext, out)?;
        } else if path.extension().and_then(|e| e.to_str()) == Some(ext) {
            out.push(path);
        }
    }
    Ok(())
}

fn check_python(dir: &Path, ir: &openapi_generator_core::Ir) -> Result<(), String> {
    let mut py_files = Vec::new();
    collect_files_with_ext(dir, "py", &mut py_files).map_err(|e| e.to_string())?;
    py_files.sort();
    if py_files.is_empty() {
        return Err("no .py files emitted".to_string());
    }
    let out = Command::new("python3")
        .arg("-m")
        .arg("py_compile")
        .args(&py_files)
        .output()
        .map_err(|e| format!("failed to run python3 -m py_compile: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(format!("py_compile failed: {}", stderr.trim()));
    }
    // Verify runtime import (catches circular imports & dataclass field ordering issues).
    let import_script = "import sys; sys.path.insert(0, sys.argv[1]); import openapi_client";
    let imp = Command::new("python3")
        .arg("-c")
        .arg(import_script)
        .arg(dir)
        .output()
        .map_err(|e| format!("failed to import generated python package: {e}"))?;
    if !imp.status.success() {
        let stderr = String::from_utf8_lossy(&imp.stderr);
        return Err(format!("python import failed: {}", stderr.trim()));
    }

    // Also verify `--additional-properties library=pydantic-v2` compiles cleanly with py_compile.
    let mut pydantic_props = BTreeMap::new();
    pydantic_props.insert("library".to_string(), "pydantic-v2".to_string());
    let pydantic_opts = GeneratorOptions {
        additional_properties: pydantic_props,
        ..GeneratorOptions::default()
    };
    let pydantic_sdk = generate_ir(ir, Target::Python, &pydantic_opts)
        .map_err(|e| format!("pydantic-v2 codegen failed: {e}"))?;
    let pydantic_dir = dir.with_file_name("python-pydantic-v2");
    write_sdk(&pydantic_dir, &pydantic_sdk).map_err(|e| e.to_string())?;
    let mut pydantic_files = Vec::new();
    collect_files_with_ext(&pydantic_dir, "py", &mut pydantic_files).map_err(|e| e.to_string())?;
    pydantic_files.sort();
    let pout = Command::new("python3")
        .arg("-m")
        .arg("py_compile")
        .args(&pydantic_files)
        .output()
        .map_err(|e| format!("failed to py_compile pydantic-v2: {e}"))?;
    if !pout.status.success() {
        let stderr = String::from_utf8_lossy(&pout.stderr);
        return Err(format!("pydantic-v2 py_compile failed: {}", stderr.trim()));
    }
    Ok(())
}

fn check_python_httpx(dir: &Path, ir: &openapi_generator_core::Ir) -> Result<(), String> {
    let mut py_files = Vec::new();
    collect_files_with_ext(dir, "py", &mut py_files).map_err(|e| e.to_string())?;
    py_files.sort();
    if py_files.is_empty() {
        return Err("no .py files emitted for python-httpx".to_string());
    }
    let out = Command::new("python3")
        .arg("-m")
        .arg("py_compile")
        .args(&py_files)
        .output()
        .map_err(|e| format!("failed to run python3 -m py_compile: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(format!("python-httpx py_compile failed: {}", stderr.trim()));
    }
    // Verify runtime import (catches circular imports, dataclass field ordering & exports).
    let import_script = concat!(
        "import sys; sys.path.insert(0, sys.argv[1]); ",
        "import openapi_client as m; ",
        "assert hasattr(m, 'AsyncApiClient'); ",
        "assert hasattr(m, 'BearerAuth'); ",
        "assert hasattr(m, 'ApiKeyAuth'); ",
        "assert hasattr(m, 'BasicAuth'); ",
        "assert hasattr(m, 'StdlibAsyncTransport'); ",
        "assert hasattr(m, 'HttpxTransport')"
    );
    let imp = Command::new("python3")
        .arg("-c")
        .arg(import_script)
        .arg(dir)
        .output()
        .map_err(|e| format!("failed to import generated python-httpx package: {e}"))?;
    if !imp.status.success() {
        let stderr = String::from_utf8_lossy(&imp.stderr);
        return Err(format!("python-httpx import failed: {}", stderr.trim()));
    }

    // Also verify `--additional-properties library=pydantic-v2` compiles cleanly with py_compile.
    let mut pydantic_props = BTreeMap::new();
    pydantic_props.insert("library".to_string(), "pydantic-v2".to_string());
    let pydantic_opts = GeneratorOptions {
        additional_properties: pydantic_props,
        ..GeneratorOptions::default()
    };
    let pydantic_sdk = generate_ir(ir, Target::PythonHttpx, &pydantic_opts)
        .map_err(|e| format!("python-httpx pydantic-v2 codegen failed: {e}"))?;
    let pydantic_dir = dir.with_file_name("python-httpx-pydantic-v2");
    write_sdk(&pydantic_dir, &pydantic_sdk).map_err(|e| e.to_string())?;
    let mut pydantic_files = Vec::new();
    collect_files_with_ext(&pydantic_dir, "py", &mut pydantic_files).map_err(|e| e.to_string())?;
    pydantic_files.sort();
    let pout = Command::new("python3")
        .arg("-m")
        .arg("py_compile")
        .args(&pydantic_files)
        .output()
        .map_err(|e| format!("failed to py_compile python-httpx pydantic-v2: {e}"))?;
    if !pout.status.success() {
        let stderr = String::from_utf8_lossy(&pout.stderr);
        return Err(format!(
            "python-httpx pydantic-v2 py_compile failed: {}",
            stderr.trim()
        ));
    }
    Ok(())
}

fn check_python_stdlib_server(dir: &Path) -> Result<(), String> {
    let mut py_files = Vec::new();
    collect_files_with_ext(dir, "py", &mut py_files).map_err(|e| e.to_string())?;
    py_files.sort();
    if py_files.is_empty() {
        return Err("no .py files emitted for python-stdlib-server".to_string());
    }
    let out = Command::new("python3")
        .arg("-m")
        .arg("py_compile")
        .args(&py_files)
        .output()
        .map_err(|e| format!("failed to run python3 -m py_compile: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(format!(
            "python-stdlib-server py_compile failed: {}",
            stderr.trim()
        ));
    }
    // Verify zero-dependency runtime import and regex router construction across every fixture.
    let import_script = concat!(
        "import sys; sys.path.insert(0, sys.argv[1]); ",
        "import openapi_server as m; ",
        "assert hasattr(m, 'OpenApiServer'); ",
        "assert hasattr(m, 'Router'); ",
        "assert hasattr(m, 'Request'); ",
        "assert hasattr(m, 'Response'); ",
        "assert hasattr(m, 'ValidationError'); ",
        "r = m.build_router(); ",
        "assert isinstance(r, m.Router)"
    );
    let imp = Command::new("python3")
        .arg("-c")
        .arg(import_script)
        .arg(dir)
        .output()
        .map_err(|e| format!("failed to import generated python-stdlib-server package: {e}"))?;
    if !imp.status.success() {
        let stderr = String::from_utf8_lossy(&imp.stderr);
        return Err(format!(
            "python-stdlib-server import failed: {}",
            stderr.trim()
        ));
    }
    Ok(())
}

fn check_python_cli(dir: &Path) -> Result<(), String> {
    let abs_dir = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let mut py_files = Vec::new();
    collect_files_with_ext(&abs_dir, "py", &mut py_files).map_err(|e| e.to_string())?;
    py_files.sort();
    if py_files.is_empty() {
        return Err("no .py files emitted for python-cli".to_string());
    }
    let out = Command::new("python3")
        .arg("-m")
        .arg("py_compile")
        .args(&py_files)
        .output()
        .map_err(|e| format!("failed to run python3 -m py_compile: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(format!("python-cli py_compile failed: {}", stderr.trim()));
    }
    let cli_py = abs_dir.join("cli.py");
    if !cli_py.is_file() {
        return Err("missing cli.py in generated python-cli".to_string());
    }
    let run_list = Command::new("python3")
        .arg(&cli_py)
        .arg("list-commands")
        .output()
        .map_err(|e| format!("failed to execute generated python-cli list-commands: {e}"))?;
    if !run_list.status.success() {
        let stderr = String::from_utf8_lossy(&run_list.stderr);
        return Err(format!(
            "python-cli list-commands failed: {}",
            stderr.trim()
        ));
    }
    Ok(())
}

fn check_python_fastapi(dir: &Path) -> Result<(), String> {
    let mut py_files = Vec::new();
    collect_files_with_ext(dir, "py", &mut py_files).map_err(|e| e.to_string())?;
    py_files.sort();
    if py_files.is_empty() {
        return Err("no .py files emitted for python-fastapi".to_string());
    }
    let out = Command::new("python3")
        .arg("-m")
        .arg("py_compile")
        .args(&py_files)
        .output()
        .map_err(|e| format!("failed to run python3 -m py_compile: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(format!("fastapi py_compile failed: {}", stderr.trim()));
    }

    // AST + import graph verification (injects minimal fastapi/pydantic shims when not installed
    // so we prove zero circular imports, zero syntax errors, and valid APIRouter + Base*Api structure).
    let verify_script = r#"
import ast, pathlib, sys, types

root = pathlib.Path(sys.argv[1])
src_dir = root / "src"
assert src_dir.is_dir(), f"missing src/ in {root}"

py_files = sorted(src_dir.rglob("*.py"))
assert py_files, "no python files under src/"
for p in py_files:
    ast.parse(p.read_text(encoding="utf-8"), filename=str(p))

# Provide minimal shims for fastapi & pydantic if absent in the environment so imports execute.
if "pydantic" not in sys.modules:
    try:
        import pydantic  # noqa: F401
    except ImportError:
        pyd = types.ModuleType("pydantic")
        class BaseModel:
            def __init__(self, **kwargs):
                for k, v in kwargs.items():
                    setattr(self, k, v)
            @classmethod
            def model_validate(cls, obj):
                return cls(**obj) if isinstance(obj, dict) else obj
            @classmethod
            def model_validate_json(cls, s):
                import json
                return cls.model_validate(json.loads(s))
            def model_dump(self, **_kw):
                return dict(self.__dict__)
            def model_dump_json(self, **_kw):
                import json
                return json.dumps(self.model_dump())
        def ConfigDict(**kw): return kw
        def Field(*a, **kw): return kw.get("default", None)
        pyd.BaseModel = BaseModel
        pyd.ConfigDict = ConfigDict
        pyd.Field = Field
        sys.modules["pydantic"] = pyd

if "fastapi" not in sys.modules:
    try:
        import fastapi  # noqa: F401
    except ImportError:
        fa = types.ModuleType("fastapi")
        class APIRouter:
            def __init__(self): self.routes = []
            def _dec(self, method):
                def register(path, **kw):
                    def wrap(fn):
                        self.routes.append((method, path, fn.__name__))
                        return fn
                    return wrap
                return register
            def get(self, path, **kw): return self._dec("GET")(path, **kw)
            def post(self, path, **kw): return self._dec("POST")(path, **kw)
            def put(self, path, **kw): return self._dec("PUT")(path, **kw)
            def patch(self, path, **kw): return self._dec("PATCH")(path, **kw)
            def delete(self, path, **kw): return self._dec("DELETE")(path, **kw)
            def options(self, path, **kw): return self._dec("OPTIONS")(path, **kw)
            def head(self, path, **kw): return self._dec("HEAD")(path, **kw)
            def trace(self, path, **kw): return self._dec("TRACE")(path, **kw)
        class FastAPI:
            def __init__(self, **kw): self.routers = []
            def include_router(self, r): self.routers.append(r)
        class HTTPException(Exception):
            def __init__(self, status_code=500, detail=""): self.status_code = status_code; self.detail = detail
        class Response: pass
        class UploadFile: pass
        def _param(*a, **kw): return None
        fa.APIRouter = APIRouter
        fa.FastAPI = FastAPI
        fa.HTTPException = HTTPException
        fa.Response = Response
        fa.UploadFile = UploadFile
        fa.Path = fa.Query = fa.Header = fa.Cookie = fa.Body = fa.Form = fa.File = fa.Depends = fa.Security = _param
        fa.status = types.SimpleNamespace()
        sys.modules["fastapi"] = fa
        fsec = types.ModuleType("fastapi.security")
        class _Sec:
            def __init__(self, *a, **kw): pass
        for nm in ("APIKeyCookie", "APIKeyHeader", "APIKeyQuery", "HTTPAuthorizationCredentials",
                   "HTTPBasic", "HTTPBasicCredentials", "HTTPBearer", "OAuth2PasswordBearer"):
            setattr(fsec, nm, _Sec)
        sys.modules["fastapi.security"] = fsec
        fsec_ak = types.ModuleType("fastapi.security.api_key")
        fsec_ak.APIKeyBase = _Sec
        sys.modules["fastapi.security.api_key"] = fsec_ak

sys.path.insert(0, str(src_dir))
import openapi_server
import openapi_server.main
import openapi_server.models
import openapi_server.apis
assert openapi_server.app is openapi_server.main.app
"#;

    let imp = Command::new("python3")
        .arg("-c")
        .arg(verify_script)
        .arg(dir)
        .output()
        .map_err(|e| format!("failed to run fastapi AST/import check: {e}"))?;
    if !imp.status.success() {
        let stderr = String::from_utf8_lossy(&imp.stderr);
        return Err(format!("fastapi AST/import failed: {}", stderr.trim()));
    }
    Ok(())
}

fn check_go_local(dir: &Path) -> Result<(), String> {
    let build = Command::new("go")
        .args(["build", "./..."])
        .current_dir(dir)
        .output()
        .map_err(|e| format!("failed to run go build: {e}"))?;
    if !build.status.success() {
        let stderr = String::from_utf8_lossy(&build.stderr);
        return Err(format!("go build failed: {}", stderr.trim()));
    }
    let vet = Command::new("go")
        .args(["vet", "./..."])
        .current_dir(dir)
        .output()
        .map_err(|e| format!("failed to run go vet: {e}"))?;
    if !vet.status.success() {
        let stderr = String::from_utf8_lossy(&vet.stderr);
        return Err(format!("go vet failed: {}", stderr.trim()));
    }
    Ok(())
}

fn check_go_structural(dir: &Path) -> Result<(), String> {
    let mut go_files = Vec::new();
    collect_files_with_ext(dir, "go", &mut go_files).map_err(|e| e.to_string())?;
    if go_files.is_empty() {
        return Err("no .go files emitted".to_string());
    }
    if !dir.join("go.mod").is_file() {
        return Err("missing go.mod".to_string());
    }
    for path in &go_files {
        let src = fs::read_to_string(path).map_err(|e| e.to_string())?;
        if !src.contains("package ") {
            return Err(format!("{} missing package declaration", path.display()));
        }
    }
    Ok(())
}

fn check_go_batch_docker(
    tmp_root: &Path,
    go_entries: &[(String, String)], // (case_id, target_name)
    image: &str,
) -> BTreeMap<(String, String), Result<(), String>> {
    let mut results = BTreeMap::new();
    let abs_root = match fs::canonicalize(tmp_root) {
        Ok(p) => p,
        Err(e) => {
            for entry in go_entries {
                results.insert(entry.clone(), Err(format!("canonicalize failed: {e}")));
            }
            return results;
        }
    };
    let script = r#"
for key in "$@"; do
  id="${key%%::*}"
  tgt="${key#*::}"
  if out=$(cd "/work/$id/$tgt" && go build ./... 2>&1 && go vet ./... 2>&1); then
    echo "===OK:$key==="
  else
    echo "===FAIL:$key==="
    printf '%s\n' "$out" | head -n 12 | sed "s/^/ERR:$key: /"
  fi
done
"#;
    let mut cmd = Command::new("docker");
    cmd.args([
        "run",
        "--rm",
        "--network",
        "none",
        "-e",
        "GOCACHE=/tmp/go-build",
        "-e",
        "GOPATH=/tmp/go",
        "-v",
        &format!("{}:/work:ro", abs_root.display()),
        image,
        "sh",
        "-c",
        script,
        "--",
    ]);
    for (id, tgt) in go_entries {
        cmd.arg(format!("{id}::{tgt}"));
    }
    match cmd.output() {
        Ok(out) => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            let mut ok_set = BTreeSet::new();
            let mut errs: BTreeMap<String, Vec<String>> = BTreeMap::new();
            for line in stdout.lines() {
                if let Some(key) = line
                    .strip_prefix("===OK:")
                    .and_then(|s| s.strip_suffix("==="))
                {
                    ok_set.insert(key.to_string());
                } else if let Some(rest) = line.strip_prefix("ERR:") {
                    if let Some((key, msg)) = rest.split_once(": ") {
                        errs.entry(key.to_string())
                            .or_default()
                            .push(msg.to_string());
                    }
                }
            }
            for (id, tgt) in go_entries {
                let key = format!("{id}::{tgt}");
                if ok_set.contains(&key) {
                    results.insert((id.clone(), tgt.clone()), Ok(()));
                } else {
                    let snippet = errs
                        .get(&key)
                        .map(|lines| lines.join(" | "))
                        .unwrap_or_else(|| "go build/vet failed".to_string());
                    results.insert((id.clone(), tgt.clone()), Err(snippet));
                }
            }
        }
        Err(e) => {
            for entry in go_entries {
                results.insert(entry.clone(), Err(format!("docker go failed: {e}")));
            }
        }
    }
    results
}

fn check_java_structural(dir: &Path) -> Result<(), String> {
    let mut java_files = Vec::new();
    collect_files_with_ext(dir, "java", &mut java_files).map_err(|e| e.to_string())?;
    if java_files.is_empty() {
        return Err("no .java files emitted".to_string());
    }
    if !dir.join("pom.xml").is_file() {
        return Err("missing pom.xml".to_string());
    }
    for path in &java_files {
        let src = fs::read_to_string(path).map_err(|e| e.to_string())?;
        if !src.contains("package ") {
            return Err(format!("{} missing package declaration", path.display()));
        }
        let open_b = src.matches('{').count();
        let close_b = src.matches('}').count();
        if open_b == 0 || open_b != close_b {
            return Err(format!(
                "{} unbalanced braces ({open_b} vs {close_b})",
                path.display()
            ));
        }
    }
    Ok(())
}

fn check_java_local(dir: &Path) -> Result<(), String> {
    let mut java_files = Vec::new();
    collect_files_with_ext(dir, "java", &mut java_files).map_err(|e| e.to_string())?;
    java_files.sort();
    if java_files.is_empty() {
        return Err("no .java files emitted".to_string());
    }
    let out_classes = dir.join(".classes");
    let _ = fs::create_dir_all(&out_classes);
    let out = Command::new("javac")
        .args(["-d"])
        .arg(&out_classes)
        .args(&java_files)
        .output()
        .map_err(|e| format!("failed to run javac: {e}"))?;
    let _ = fs::remove_dir_all(&out_classes);
    if out.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let snippet: String = stderr.lines().take(10).collect::<Vec<_>>().join(" | ");
        Err(format!("javac failed: {snippet}"))
    }
}

fn check_java_batch_docker(
    tmp_root: &Path,
    entries: &[(String, String)],
    image: &str,
) -> BTreeMap<(String, String), Result<(), String>> {
    let mut results = BTreeMap::new();
    let abs_root = match fs::canonicalize(tmp_root) {
        Ok(p) => p,
        Err(e) => {
            for entry in entries {
                results.insert(entry.clone(), Err(format!("canonicalize failed: {e}")));
            }
            return results;
        }
    };
    let script = r#"
batch=0
for spec in "$@"; do
  id="${spec%%:*}"
  tgt="${spec#*:}"
  (
    cdir="/tmp/jc_${id}_${tgt}"
    sfile="/tmp/js_${id}_${tgt}.txt"
    lfile="/tmp/jl_${id}_${tgt}.log"
    rm -rf "$cdir" && mkdir -p "$cdir"
    find "/work/$id/$tgt/src" -name '*.java' | sort > "$sfile"
    if out=$(javac -d "$cdir" "@$sfile" 2>&1); then
      echo "===OK:$spec===" > "$lfile"
    else
      {
        echo "===FAIL:$spec==="
        printf '%s\n' "$out" | head -n 12 | sed "s/^/ERR:$spec: /"
      } > "$lfile"
    fi
    rm -rf "$cdir" "$sfile"
  ) &
  batch=$((batch + 1))
  if [ "$batch" -ge 4 ]; then
    wait
    batch=0
  fi
done
wait
for spec in "$@"; do
  id="${spec%%:*}"
  tgt="${spec#*:}"
  cat "/tmp/jl_${id}_${tgt}.log"
done
"#;
    let uid_gid = current_uid_gid();
    let mut cmd = Command::new("docker");
    cmd.args([
        "run",
        "--rm",
        "--network",
        "none",
        "--user",
        &uid_gid,
        "-v",
        &format!("{}:/work:ro", abs_root.display()),
        image,
        "sh",
        "-c",
        script,
        "--",
    ]);
    for (id, tgt) in entries {
        cmd.arg(format!("{id}:{tgt}"));
    }
    match cmd.output() {
        Ok(out) => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            let mut ok_set = BTreeSet::new();
            let mut errs: BTreeMap<String, Vec<String>> = BTreeMap::new();
            for line in stdout.lines() {
                if let Some(spec) = line
                    .strip_prefix("===OK:")
                    .and_then(|s| s.strip_suffix("==="))
                {
                    ok_set.insert(spec.to_string());
                } else if let Some(rest) = line.strip_prefix("ERR:") {
                    if let Some((spec, msg)) = rest.split_once(": ") {
                        errs.entry(spec.to_string())
                            .or_default()
                            .push(msg.to_string());
                    }
                }
            }
            for entry in entries {
                let spec = format!("{}:{}", entry.0, entry.1);
                if ok_set.contains(&spec) {
                    results.insert(entry.clone(), Ok(()));
                } else {
                    let snippet = errs
                        .get(&spec)
                        .map(|lines| lines.join(" | "))
                        .unwrap_or_else(|| "javac failed".to_string());
                    results.insert(entry.clone(), Err(snippet));
                }
            }
        }
        Err(e) => {
            for entry in entries {
                results.insert(entry.clone(), Err(format!("docker javac failed: {e}")));
            }
        }
    }
    results
}

fn check_php_structural(dir: &Path) -> Result<(), String> {
    let mut php_files = Vec::new();
    collect_files_with_ext(dir, "php", &mut php_files).map_err(|e| e.to_string())?;
    if php_files.is_empty() {
        return Err("no .php files emitted".to_string());
    }
    if !dir.join("composer.json").is_file() {
        return Err("missing composer.json".to_string());
    }
    for path in &php_files {
        let src = fs::read_to_string(path).map_err(|e| e.to_string())?;
        if !src.starts_with("<?php") || !src.contains("declare(strict_types=1);") {
            return Err(format!(
                "{} missing <?php + declare(strict_types=1);",
                path.display()
            ));
        }
        if !src.contains("namespace ") {
            return Err(format!("{} missing namespace declaration", path.display()));
        }
    }
    Ok(())
}

fn check_php_local(dir: &Path) -> Result<(), String> {
    let mut php_files = Vec::new();
    collect_files_with_ext(dir, "php", &mut php_files).map_err(|e| e.to_string())?;
    php_files.sort();
    if php_files.is_empty() {
        return Err("no .php files emitted".to_string());
    }
    for p in &php_files {
        let out = Command::new("php")
            .args(["-l"])
            .arg(p)
            .output()
            .map_err(|e| format!("failed to run php -l: {e}"))?;
        if !out.status.success() {
            let combined = format!(
                "{} {}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            return Err(format!(
                "php -l failed on {}: {}",
                p.display(),
                combined.trim()
            ));
        }
    }
    Ok(())
}

fn check_php_batch_docker(
    tmp_root: &Path,
    entries: &[(String, String)],
    image: &str,
) -> BTreeMap<(String, String), Result<(), String>> {
    let mut results = BTreeMap::new();
    let abs_root = match fs::canonicalize(tmp_root) {
        Ok(p) => p,
        Err(e) => {
            for entry in entries {
                results.insert(entry.clone(), Err(format!("canonicalize failed: {e}")));
            }
            return results;
        }
    };
    let script = r#"
for key in "$@"; do
  id="${key%%::*}"
  tgt="${key#*::}"
  dir="/work/$id/$tgt"
  if [ ! -d "$dir" ] || [ -z "$(find "$dir" -name '*.php' -print -quit)" ]; then
    echo "===FAIL:$key==="
    echo "ERR:$key: no php files"
    continue
  fi
  if out=$(find "$dir" -name '*.php' | sort | xargs php -l 2>&1); then
    echo "===OK:$key==="
  else
    echo "===FAIL:$key==="
    printf '%s\n' "$out" | grep -v '^No syntax errors detected' | head -n 12 | sed "s/^/ERR:$key: /"
  fi
done
"#;
    let uid_gid = current_uid_gid();
    let mut cmd = Command::new("docker");
    cmd.args([
        "run",
        "--rm",
        "--network",
        "none",
        "--user",
        &uid_gid,
        "-v",
        &format!("{}:/work:ro", abs_root.display()),
        image,
        "sh",
        "-c",
        script,
        "--",
    ]);
    for (id, tgt) in entries {
        cmd.arg(format!("{id}::{tgt}"));
    }
    match cmd.output() {
        Ok(out) => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            let mut ok_set = BTreeSet::new();
            let mut errs: BTreeMap<String, Vec<String>> = BTreeMap::new();
            for line in stdout.lines() {
                if let Some(key) = line
                    .strip_prefix("===OK:")
                    .and_then(|s| s.strip_suffix("==="))
                {
                    ok_set.insert(key.to_string());
                } else if let Some(rest) = line.strip_prefix("ERR:") {
                    if let Some((key, msg)) = rest.split_once(": ") {
                        errs.entry(key.to_string())
                            .or_default()
                            .push(msg.to_string());
                    }
                }
            }
            for entry in entries {
                let key = format!("{}::{}", entry.0, entry.1);
                if ok_set.contains(&key) {
                    results.insert(entry.clone(), Ok(()));
                } else {
                    let snippet = errs
                        .get(&key)
                        .map(|lines| lines.join(" | "))
                        .unwrap_or_else(|| "php -l failed".to_string());
                    results.insert(entry.clone(), Err(snippet));
                }
            }
        }
        Err(e) => {
            for entry in entries {
                results.insert(entry.clone(), Err(format!("docker php -l failed: {e}")));
            }
        }
    }
    results
}

/// Compile-check ALL generated Rust crates (`rust` clients + `rust-axum` servers) in a single
/// offline Cargo workspace (zero network, compiles `serde` + `serde_json` once across all fixtures).
fn check_rust_batch_workspace(
    tmp_root: &Path,
    crate_entries: &[(String, String, String)], // (case_id, target_name, pkg_name)
) -> BTreeMap<(String, String), Result<(), String>> {
    let mut results = BTreeMap::new();
    let ws_members: Vec<String> = crate_entries
        .iter()
        .map(|(id, target, _)| format!("    \"{id}/{target}\","))
        .collect();
    let ws_toml = format!(
        "[workspace]\nresolver = \"2\"\nmembers = [\n{}\n]\n",
        ws_members.join("\n")
    );
    if let Err(e) = fs::write(tmp_root.join("Cargo.toml"), ws_toml) {
        for (id, target, _) in crate_entries {
            results.insert(
                (id.clone(), target.clone()),
                Err(format!("write workspace Cargo.toml: {e}")),
            );
        }
        return results;
    }
    // Reuse root Cargo.lock so `serde` and `serde_json` resolve offline with zero network calls.
    let _ = fs::copy("Cargo.lock", tmp_root.join("Cargo.lock"));
    let target_dir = PathBuf::from("parity/tmp/rust-check-target");
    let _ = fs::create_dir_all(&target_dir);
    let abs_target = fs::canonicalize(&target_dir).unwrap_or(target_dir);

    let out = Command::new("cargo")
        .args(["check", "--workspace", "--offline"])
        .current_dir(tmp_root)
        .env("CARGO_TARGET_DIR", &abs_target)
        .env("RUSTFLAGS", "-D warnings")
        .output();

    match out {
        Ok(o) if o.status.success() => {
            for (id, target, _) in crate_entries {
                results.insert((id.clone(), target.clone()), Ok(()));
            }
        }
        Ok(o) => {
            // Fall back to per-crate checks to isolate which fixture(s) failed.
            let ws_err = String::from_utf8_lossy(&o.stderr).to_string();
            for (id, target, pkg) in crate_entries {
                let one = Command::new("cargo")
                    .args(["check", "-p", pkg, "--offline"])
                    .current_dir(tmp_root)
                    .env("CARGO_TARGET_DIR", &abs_target)
                    .env("RUSTFLAGS", "-D warnings")
                    .output();
                match one {
                    Ok(res) if res.status.success() => {
                        results.insert((id.clone(), target.clone()), Ok(()));
                    }
                    Ok(res) => {
                        let stderr = String::from_utf8_lossy(&res.stderr);
                        let snippet: String = stderr
                            .lines()
                            .filter(|l| l.contains("error") || l.contains("-->"))
                            .take(8)
                            .collect::<Vec<_>>()
                            .join(" | ");
                        let msg = if snippet.is_empty() {
                            ws_err.lines().take(6).collect::<Vec<_>>().join(" | ")
                        } else {
                            snippet
                        };
                        results.insert(
                            (id.clone(), target.clone()),
                            Err(format!("cargo check failed: {msg}")),
                        );
                    }
                    Err(e) => {
                        results.insert(
                            (id.clone(), target.clone()),
                            Err(format!("cargo check failed: {e}")),
                        );
                    }
                }
            }
        }
        Err(e) => {
            for (id, target, _) in crate_entries {
                results.insert(
                    (id.clone(), target.clone()),
                    Err(format!("failed to invoke cargo: {e}")),
                );
            }
        }
    }
    results
}

fn check_expect_contract(
    fixture_path: &Path,
    ir: &openapi_generator_core::Ir,
) -> Result<(), String> {
    let expect_path = fixture_path.with_extension("expect.json");
    if !expect_path.is_file() {
        return Ok(());
    }
    let text = fs::read_to_string(&expect_path).map_err(|e| e.to_string())?;
    let expect: serde_json::Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    if let Some(models) = expect.get("models").and_then(|v| v.as_array()) {
        for m in models.iter().filter_map(|v| v.as_str()) {
            if !ir.models.contains_key(m) {
                return Err(format!("expected model `{m}` missing from IR"));
            }
        }
    }
    if let Some(ops) = expect.get("operations").and_then(|v| v.as_object()) {
        for (op_id, expected_route) in ops {
            let Some(op) = ir.operations.iter().find(|o| &o.operation_id == op_id) else {
                return Err(format!("expected operation `{op_id}` missing from IR"));
            };
            let actual = format!("{} {}", op.method, op.path);
            if expected_route.as_str() != Some(actual.as_str()) {
                return Err(format!(
                    "operation `{op_id}` route mismatch: got `{actual}`, expected {expected_route}"
                ));
            }
        }
    }
    Ok(())
}

struct ExtractedSurface {
    models: BTreeSet<String>,
    apis: BTreeSet<String>,
    ops: BTreeSet<String>,
    fields: BTreeSet<(String, String)>,
}

fn norm_ident(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

fn extract_ts_interface_fields(src: &str, model_stem: &str, out: &mut BTreeSet<(String, String)>) {
    let mut in_iface = false;
    for line in src.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("export interface ") && trimmed.ends_with('{') {
            in_iface = true;
            continue;
        }
        if in_iface {
            if trimmed == "}" {
                in_iface = false;
                continue;
            }
            if trimmed.is_empty()
                || trimmed.starts_with('*')
                || trimmed.starts_with("/*")
                || trimmed.starts_with("//")
                || trimmed.starts_with('[')
            {
                continue;
            }
            let rest = trimmed.strip_prefix("readonly ").unwrap_or(trimmed).trim();
            if let Some((lhs, _)) = rest.split_once(':') {
                let raw = lhs
                    .trim()
                    .trim_end_matches('?')
                    .trim_matches(|c| c == '\'' || c == '"');
                let n = norm_ident(raw);
                if !n.is_empty() {
                    out.insert((norm_ident(model_stem), n));
                }
            }
        }
    }
}

fn extract_ts_fetch_ops(src: &str, out: &mut BTreeSet<String>) {
    let mut in_class = false;
    for line in src.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("export class ") && trimmed.contains("Api ") {
            in_class = true;
            continue;
        }
        if !in_class {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("async ") {
            if let Some((name, _)) = rest.split_once('(') {
                let name = name.trim();
                if !name.is_empty() && !name.ends_with("Raw") && !name.ends_with("RequestOpts") {
                    out.insert(norm_ident(name));
                }
            }
        }
    }
}

fn extract_ts_axios_ops(src: &str, out: &mut BTreeSet<String>) {
    let mut in_class = false;
    for line in src.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("export class ") && trimmed.contains("Api ") {
            in_class = true;
            continue;
        }
        if !in_class {
            continue;
        }
        let rest = trimmed
            .strip_prefix("public async ")
            .or_else(|| trimmed.strip_prefix("public "));
        if let Some(rest) = rest {
            if let Some((name, _)) = rest.split_once('(') {
                let name = name.trim();
                if !name.is_empty() && name != "constructor" {
                    out.insert(norm_ident(name));
                }
            }
        }
    }
}

fn extract_py_model_fields(src: &str, model_stem: &str, out: &mut BTreeSet<(String, String)>) {
    let mut in_class = false;
    let mut is_enum = false;
    for line in src.lines() {
        if let Some(rest) = line.strip_prefix("class ") {
            in_class = true;
            is_enum = rest.contains("Enum");
            continue;
        }
        if !in_class || is_enum {
            continue;
        }
        if !line.starts_with("    ") && !line.trim().is_empty() {
            in_class = false;
            continue;
        }
        let trimmed = line.trim();
        if trimmed.starts_with("def ") || trimmed.starts_with('@') {
            in_class = false;
            continue;
        }
        if trimmed.is_empty()
            || trimmed.starts_with('#')
            || trimmed.starts_with('"')
            || trimmed.starts_with('\'')
            || trimmed.starts_with("model_config")
            || trimmed.starts_with("__")
        {
            continue;
        }
        if line.starts_with("    ") && !line.starts_with("        ") {
            if let Some((lhs, _)) = trimmed.split_once(':') {
                let field = lhs.trim();
                if !field.is_empty()
                    && field != "additional_properties"
                    && field.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                {
                    out.insert((norm_ident(model_stem), norm_ident(field)));
                }
            }
        }
    }
}

fn extract_py_ops(src: &str, out: &mut BTreeSet<String>) {
    for line in src.lines() {
        if let Some(rest) = line.strip_prefix("    def ") {
            if let Some((name, _)) = rest.split_once('(') {
                let name = name.trim();
                if !name.is_empty()
                    && !name.starts_with('_')
                    && !name.ends_with("_with_http_info")
                    && !name.ends_with("_without_preload_content")
                {
                    out.insert(norm_ident(name));
                }
            }
        }
    }
}

fn extract_go_model_fields(src: &str, model_stem: &str, out: &mut BTreeSet<(String, String)>) {
    let mut in_struct = false;
    for line in src.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("type ") && trimmed.ends_with(" struct {") {
            in_struct = true;
            continue;
        }
        if in_struct {
            if trimmed == "}" {
                in_struct = false;
                continue;
            }
            if let Some(idx) = trimmed.find("json:\"") {
                let after = &trimmed[idx + 6..];
                if let Some(end) = after.find('"') {
                    let wire = after[..end].split(',').next().unwrap_or("");
                    if !wire.is_empty() && wire != "-" {
                        out.insert((norm_ident(model_stem), norm_ident(wire)));
                    }
                }
            }
        }
    }
}

fn extract_go_ops(src: &str, out: &mut BTreeSet<String>) {
    for line in src.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("func (a *") {
            if let Some((_, after_recv)) = rest.split_once(") ") {
                if let Some((name, _)) = after_recv.split_once('(') {
                    let name = name.trim();
                    if !name.is_empty() && !name.ends_with("Execute") {
                        out.insert(norm_ident(name));
                    }
                }
            }
        }
    }
}

fn extract_rust_model_fields(src: &str, model_stem: &str, out: &mut BTreeSet<(String, String)>) {
    let mut in_struct = false;
    for line in src.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("pub struct ") && trimmed.ends_with('{') {
            in_struct = true;
            continue;
        }
        if in_struct {
            if trimmed == "}" {
                in_struct = false;
                continue;
            }
            if let Some(rest) = trimmed.strip_prefix("pub ") {
                if let Some((name, _)) = rest.split_once(':') {
                    let name = name.trim().trim_start_matches("r#");
                    if !name.is_empty() && name != "additional_properties" {
                        out.insert((norm_ident(model_stem), norm_ident(name)));
                    }
                }
            }
        }
    }
}

fn extract_rust_ops(src: &str, out: &mut BTreeSet<String>) {
    for line in src.lines() {
        let trimmed = line.trim();
        let rest = trimmed
            .strip_prefix("pub async fn ")
            .or_else(|| trimmed.strip_prefix("pub fn "));
        if let Some(rest) = rest {
            if let Some((name, _)) = rest.split_once('(') {
                let name = name.trim();
                if !name.is_empty() && name != "new" {
                    out.insert(norm_ident(name));
                }
            }
        }
    }
}

fn extract_rust_axum_single_models_file(
    src: &str,
    models: &mut BTreeSet<String>,
    fields: &mut BTreeSet<(String, String)>,
) {
    let mut current_struct: Option<String> = None;
    for line in src.lines() {
        // Top-level schema models in upstream rust-axum `src/models.rs` start at column 0.
        if let Some(rest) = line.strip_prefix("pub struct ") {
            if let Some((name, _)) =
                rest.split_once(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            {
                if !name.is_empty()
                    && !name.ends_with("PathParams")
                    && !name.ends_with("QueryParams")
                    && !name.ends_with("HeaderParams")
                    && !name.ends_with("CookieParams")
                {
                    let norm = norm_ident(name);
                    models.insert(norm.clone());
                    current_struct = Some(norm);
                    continue;
                }
            }
        } else if let Some(rest) = line.strip_prefix("pub enum ") {
            if let Some((name, _)) =
                rest.split_once(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            {
                if !name.is_empty() {
                    models.insert(norm_ident(name));
                    current_struct = None;
                    continue;
                }
            }
        }
        if let Some(ref model_norm) = current_struct {
            let trimmed = line.trim();
            if trimmed == "}" {
                current_struct = None;
                continue;
            }
            if let Some(rest) = trimmed.strip_prefix("pub ") {
                if let Some((fname, _)) = rest.split_once(':') {
                    let fname = fname.trim().trim_start_matches("r#");
                    if !fname.is_empty() && fname != "additional_properties" {
                        fields.insert((model_norm.clone(), norm_ident(fname)));
                    }
                }
            }
        }
    }
}

fn extract_rust_trait_ops(src: &str, out: &mut BTreeSet<String>) {
    let mut in_trait = false;
    for line in src.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("pub trait ") {
            in_trait = true;
            continue;
        }
        if in_trait && line.starts_with('}') {
            in_trait = false;
            continue;
        }
        if !in_trait {
            continue;
        }
        let rest = trimmed
            .strip_prefix("async fn ")
            .or_else(|| trimmed.strip_prefix("fn "));
        if let Some(rest) = rest {
            if let Some((name, _)) = rest.split_once('(') {
                let name = name.trim();
                if !name.is_empty() && name != "new" {
                    out.insert(norm_ident(name));
                }
            }
        }
    }
}

fn extract_fastapi_ops(src: &str, out: &mut BTreeSet<String>) {
    for line in src.lines() {
        if let Some(rest) = line
            .strip_prefix("async def ")
            .or_else(|| line.strip_prefix("def "))
        {
            if let Some((name, _)) = rest.split_once('(') {
                let name = name.trim();
                if !name.is_empty() && !name.starts_with('_') {
                    out.insert(norm_ident(name));
                }
            }
        }
    }
}

fn extract_java_model_fields(src: &str, model_stem: &str, out: &mut BTreeSet<(String, String)>) {
    for line in src.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("public static final String SERIALIZED_NAME_") {
            if let Some((_, rhs)) = trimmed.split_once('=') {
                let wire = rhs.trim().trim_end_matches(';').trim().trim_matches('"');
                let n = norm_ident(wire);
                if !n.is_empty() {
                    out.insert((norm_ident(model_stem), n));
                }
            }
        }
    }
}

fn extract_java_ops(src: &str, out: &mut BTreeSet<String>) {
    for line in src.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with("public ") || trimmed.contains(" class ") || !trimmed.contains('(')
        {
            continue;
        }
        let Some((before_paren, _)) = trimmed.split_once('(') else {
            continue;
        };
        let tokens: Vec<&str> = before_paren.split_whitespace().collect();
        // Need at least `public <ReturnType> <methodName>` (3 tokens); constructors have 2 tokens.
        if tokens.len() < 3 {
            continue;
        }
        let Some(&name) = tokens.last() else {
            continue;
        };
        if matches!(
            name,
            "getApiClient"
                | "setApiClient"
                | "getHostIndex"
                | "setHostIndex"
                | "getCustomBaseUrl"
                | "setCustomBaseUrl"
                | "buildCall"
        ) || name.ends_with("Call")
            || name.ends_with("WithHttpInfo")
            || name.ends_with("Async")
            || name.ends_with("ValidateBeforeCall")
        {
            continue;
        }
        out.insert(norm_ident(name));
    }
}

fn extract_php_model_fields(src: &str, model_stem: &str, out: &mut BTreeSet<(String, String)>) {
    let mut in_map = false;
    for line in src.lines() {
        let trimmed = line.trim();
        if trimmed.contains("ATTRIBUTE_MAP = [") || trimmed.contains("$attributeMap = [") {
            in_map = true;
            continue;
        }
        if in_map {
            if trimmed.starts_with("];") {
                in_map = false;
                continue;
            }
            if let Some((_, rhs)) = trimmed.split_once("=>") {
                let wire = rhs
                    .trim()
                    .trim_end_matches(',')
                    .trim()
                    .trim_matches(|c| c == '\'' || c == '"');
                let n = norm_ident(wire);
                if !n.is_empty() {
                    out.insert((norm_ident(model_stem), n));
                }
            }
        }
    }
}

fn extract_php_ops(src: &str, out: &mut BTreeSet<String>) {
    for line in src.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("public function ") {
            if let Some((name, _)) = rest.split_once('(') {
                let name = name.trim();
                if matches!(
                    name,
                    "__construct" | "setHostIndex" | "getHostIndex" | "getConfig" | "getApiClient"
                ) || name.ends_with("WithHttpInfo")
                    || name.ends_with("Async")
                    || name.ends_with("AsyncWithHttpInfo")
                    || name.ends_with("Request")
                {
                    continue;
                }
                out.insert(norm_ident(name));
            }
        }
    }
}

fn extract_surface_from_dir(out_dir: &Path, target: Target) -> ExtractedSurface {
    let mut surface = ExtractedSurface {
        models: BTreeSet::new(),
        apis: BTreeSet::new(),
        ops: BTreeSet::new(),
        fields: BTreeSet::new(),
    };
    match target {
        Target::TypescriptFetch
        | Target::TypescriptAxios
        | Target::TypescriptTanstackQuery
        | Target::TypescriptZod
        | Target::TypescriptNodeServer
        | Target::TypescriptNodeCli
        | Target::TypescriptMcpServer => {
            if let Ok(rd) = fs::read_dir(out_dir.join("models")) {
                for e in rd.flatten() {
                    if let Some(name) = e.file_name().to_str() {
                        if let Some(stem) = name.strip_suffix(".ts") {
                            if stem != "index" {
                                surface.models.insert(stem.to_string());
                                if let Ok(src) = fs::read_to_string(e.path()) {
                                    extract_ts_interface_fields(&src, stem, &mut surface.fields);
                                }
                            }
                        }
                    }
                }
            }
            if let Ok(rd) = fs::read_dir(out_dir.join("apis")) {
                for e in rd.flatten() {
                    if let Some(name) = e.file_name().to_str() {
                        if let Some(stem) = name.strip_suffix(".ts") {
                            if stem != "index" {
                                surface.apis.insert(stem.to_string());
                                if let Ok(src) = fs::read_to_string(e.path()) {
                                    if target == Target::TypescriptAxios {
                                        extract_ts_axios_ops(&src, &mut surface.ops);
                                    } else {
                                        extract_ts_fetch_ops(&src, &mut surface.ops);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        Target::Python | Target::PythonHttpx | Target::PythonStdlibServer | Target::PythonCli => {
            let root_pkg = match target {
                Target::PythonStdlibServer => "openapi_server",
                Target::PythonCli => "openapi_cli",
                _ => "openapi_client",
            };
            if let Ok(rd) = fs::read_dir(out_dir.join(format!("{root_pkg}/models"))) {
                for e in rd.flatten() {
                    if let Some(name) = e.file_name().to_str() {
                        if let Some(stem) = name.strip_suffix(".py") {
                            if stem != "__init__" {
                                surface.models.insert(stem.to_string());
                                if let Ok(src) = fs::read_to_string(e.path()) {
                                    extract_py_model_fields(&src, stem, &mut surface.fields);
                                }
                            }
                        }
                    }
                }
            }
            for sub in [format!("{root_pkg}/api"), format!("{root_pkg}/apis")] {
                if let Ok(rd) = fs::read_dir(out_dir.join(sub)) {
                    for e in rd.flatten() {
                        if let Some(name) = e.file_name().to_str() {
                            if let Some(stem) = name.strip_suffix(".py") {
                                if stem != "__init__" {
                                    surface.apis.insert(stem.to_string());
                                    if let Ok(src) = fs::read_to_string(e.path()) {
                                        extract_py_ops(&src, &mut surface.ops);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        Target::Go | Target::GoServer | Target::GoCli => {
            if let Ok(rd) = fs::read_dir(out_dir) {
                for e in rd.flatten() {
                    if let Some(name) = e.file_name().to_str() {
                        if let Some(stem) = name.strip_suffix(".go") {
                            if let Some(m) = stem.strip_prefix("model_") {
                                surface.models.insert(m.to_string());
                                if let Ok(src) = fs::read_to_string(e.path()) {
                                    extract_go_model_fields(&src, m, &mut surface.fields);
                                }
                            } else if let Some(a) = stem.strip_prefix("api_") {
                                surface.apis.insert(a.to_string());
                                if let Ok(src) = fs::read_to_string(e.path()) {
                                    extract_go_ops(&src, &mut surface.ops);
                                }
                            }
                        }
                    }
                }
            }
        }
        Target::Rust | Target::RustCli | Target::RustMcpServer => {
            if let Ok(rd) = fs::read_dir(out_dir.join("src/models")) {
                for e in rd.flatten() {
                    if let Some(name) = e.file_name().to_str() {
                        if let Some(stem) = name.strip_suffix(".rs") {
                            if stem != "mod" {
                                surface.models.insert(stem.to_string());
                                if let Ok(src) = fs::read_to_string(e.path()) {
                                    extract_rust_model_fields(&src, stem, &mut surface.fields);
                                }
                            }
                        }
                    }
                }
            }
            if let Ok(rd) = fs::read_dir(out_dir.join("src/apis")) {
                for e in rd.flatten() {
                    if let Some(name) = e.file_name().to_str() {
                        if let Some(stem) = name.strip_suffix(".rs") {
                            if stem != "mod" && stem != "configuration" {
                                surface.apis.insert(stem.to_string());
                                if let Ok(src) = fs::read_to_string(e.path()) {
                                    extract_rust_ops(&src, &mut surface.ops);
                                }
                            }
                        }
                    }
                }
            }
        }
        Target::RustAxum => {
            let models_dir = out_dir.join("src/models");
            let single_models = out_dir.join("src/models.rs");
            if models_dir.is_dir() {
                if let Ok(rd) = fs::read_dir(models_dir) {
                    for e in rd.flatten() {
                        if let Some(name) = e.file_name().to_str() {
                            if let Some(stem) = name.strip_suffix(".rs") {
                                if stem != "mod" {
                                    surface.models.insert(norm_ident(stem));
                                    if let Ok(src) = fs::read_to_string(e.path()) {
                                        extract_rust_model_fields(&src, stem, &mut surface.fields);
                                    }
                                }
                            }
                        }
                    }
                }
            } else if single_models.is_file() {
                if let Ok(src) = fs::read_to_string(single_models) {
                    extract_rust_axum_single_models_file(
                        &src,
                        &mut surface.models,
                        &mut surface.fields,
                    );
                }
            }
            if let Ok(rd) = fs::read_dir(out_dir.join("src/apis")) {
                for e in rd.flatten() {
                    if let Some(name) = e.file_name().to_str() {
                        if let Some(stem) = name.strip_suffix(".rs") {
                            if stem != "mod" {
                                let norm_api = stem.strip_suffix("_api").unwrap_or(stem);
                                surface.apis.insert(norm_ident(norm_api));
                                if let Ok(src) = fs::read_to_string(e.path()) {
                                    extract_rust_trait_ops(&src, &mut surface.ops);
                                }
                            }
                        }
                    }
                }
            }
        }
        Target::PythonFastapi => {
            if let Ok(rd) = fs::read_dir(out_dir.join("src/openapi_server/models")) {
                for e in rd.flatten() {
                    if let Some(name) = e.file_name().to_str() {
                        if let Some(stem) = name.strip_suffix(".py") {
                            if stem != "__init__" && stem != "extra_models" {
                                surface.models.insert(stem.to_string());
                                if let Ok(src) = fs::read_to_string(e.path()) {
                                    extract_py_model_fields(&src, stem, &mut surface.fields);
                                }
                            }
                        }
                    }
                }
            }
            if let Ok(rd) = fs::read_dir(out_dir.join("src/openapi_server/apis")) {
                for e in rd.flatten() {
                    if let Some(name) = e.file_name().to_str() {
                        if let Some(stem) = name.strip_suffix(".py") {
                            if stem != "__init__" && !stem.ends_with("_base") {
                                surface.apis.insert(stem.to_string());
                                if let Ok(src) = fs::read_to_string(e.path()) {
                                    extract_fastapi_ops(&src, &mut surface.ops);
                                }
                            }
                        }
                    }
                }
            }
        }
        Target::Java | Target::JavaHttpClient | Target::JavaServer | Target::JavaCli => {
            let sub_pkg = match target {
                Target::JavaServer => "server",
                Target::JavaHttpClient => "httpclient",
                Target::JavaCli => "cli",
                _ => "client",
            };
            let model_dir = out_dir.join(format!("src/main/java/org/openapitools/{sub_pkg}/model"));
            if let Ok(rd) = fs::read_dir(model_dir) {
                for e in rd.flatten() {
                    if let Some(name) = e.file_name().to_str() {
                        if let Some(stem) = name.strip_suffix(".java") {
                            if stem != "AbstractOpenApiSchema" {
                                surface.models.insert(stem.to_string());
                                if let Ok(src) = fs::read_to_string(e.path()) {
                                    extract_java_model_fields(&src, stem, &mut surface.fields);
                                }
                            }
                        }
                    }
                }
            }
            let api_dir = out_dir.join(format!("src/main/java/org/openapitools/{sub_pkg}/api"));
            if let Ok(rd) = fs::read_dir(api_dir) {
                for e in rd.flatten() {
                    if let Some(name) = e.file_name().to_str() {
                        if let Some(stem) = name.strip_suffix(".java") {
                            surface.apis.insert(stem.to_string());
                            if let Ok(src) = fs::read_to_string(e.path()) {
                                extract_java_ops(&src, &mut surface.ops);
                            }
                        }
                    }
                }
            }
        }
        Target::Php | Target::PhpServer | Target::PhpCli => {
            if let Ok(rd) = fs::read_dir(out_dir.join("lib/Model")) {
                for e in rd.flatten() {
                    if let Some(name) = e.file_name().to_str() {
                        if let Some(stem) = name.strip_suffix(".php") {
                            if stem != "ModelInterface" && stem != "ObjectSerializer" {
                                surface.models.insert(stem.to_string());
                                if let Ok(src) = fs::read_to_string(e.path()) {
                                    extract_php_model_fields(&src, stem, &mut surface.fields);
                                }
                            }
                        }
                    }
                }
            }
            if let Ok(rd) = fs::read_dir(out_dir.join("lib/Api")) {
                for e in rd.flatten() {
                    if let Some(name) = e.file_name().to_str() {
                        if let Some(stem) = name.strip_suffix(".php") {
                            surface.apis.insert(stem.to_string());
                            if let Ok(src) = fs::read_to_string(e.path()) {
                                extract_php_ops(&src, &mut surface.ops);
                            }
                        }
                    }
                }
            }
        }
    }
    surface
}

fn measure_rust_cli_rss_mb(spec_path: &Path, target: Target, out_dir: &Path) -> Option<f64> {
    let bin = Path::new("./target/release/openapi-generator-rs");
    let time_bin = Path::new("/usr/bin/time");
    if !bin.is_file() || !time_bin.is_file() {
        return read_self_vmhwm_mb();
    }
    let out = Command::new(time_bin)
        .args(["-f", "RSS_KB=%M"])
        .arg(bin)
        .args(["generate", "-i"])
        .arg(spec_path)
        .args(["-g", target.name(), "-o"])
        .arg(out_dir)
        .output()
        .ok()?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    for line in stderr.lines() {
        if let Some(kb) = line.trim().strip_prefix("RSS_KB=") {
            if let Ok(v) = kb.parse::<f64>() {
                return Some(v / 1024.0);
            }
        }
    }
    read_self_vmhwm_mb()
}

fn read_self_vmhwm_mb() -> Option<f64> {
    let status = fs::read_to_string("/proc/self/status").ok()?;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmHWM:") {
            let kb: f64 = rest.split_whitespace().next()?.parse().ok()?;
            return Some(kb / 1024.0);
        }
    }
    None
}

fn run_single_live_oracle(
    fixture_id: &str,
    fixture_rel: &str,
    target: Target,
    opts: &GeneratorOptions,
    uid_gid: &str,
) -> Result<OracleComparison, Box<dyn std::error::Error>> {
    let fixtures_abs = fs::canonicalize("parity/fixtures")?;
    let fixture_file = Path::new(fixture_rel)
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or("invalid fixture filename")?;
    let spec_path = fixtures_abs.join(fixture_file);

    // Measure Rust end-to-end (load + parse + IR + codegen + disk write) for apples-to-apples comparison.
    let rust_out = PathBuf::from("parity/tmp/oracle-rust")
        .join(fixture_id)
        .join(target.name());
    let t_rust = Instant::now();
    let doc = load_spec_from_path(&spec_path, &LoadOptions::default())?;
    let ir = build_ir(&doc)?;
    let sdk = generate_ir(&ir, target, opts)?;
    write_sdk(&rust_out, &sdk)?;
    let rust_ms = t_rust.elapsed().as_secs_f64() * 1000.0;
    let rust_rss_mb = measure_rust_cli_rss_mb(&spec_path, target, &rust_out);

    // Measure upstream JVM Docker container (--network none) + exact cgroup memory.peak.
    let jvm_out = PathBuf::from("parity/tmp/oracle-jvm")
        .join(fixture_id)
        .join(target.name());
    if jvm_out.exists() {
        fs::remove_dir_all(&jvm_out)?;
    }
    fs::create_dir_all(&jvm_out)?;
    let jvm_out_abs = fs::canonicalize(&jvm_out)?;

    let extra_props = if target == Target::TypescriptAxios {
        " -p withSeparateModelsAndApi=true,modelPackage=models,apiPackage=apis"
    } else {
        ""
    };
    let shell_cmd = format!(
        "/usr/local/bin/docker-entrypoint.sh generate -i /specs/{fixture_file} -g {} -o /out{extra_props}; RC=$?; echo \"PEAK_BYTES=$(cat /sys/fs/cgroup/memory.peak 2>/dev/null || echo 0)\" >&2; exit $RC",
        target.name()
    );

    let t_jvm = Instant::now();
    let output = Command::new("docker")
        .args([
            "run",
            "--rm",
            "--network",
            "none",
            "--user",
            uid_gid,
            "-v",
            &format!("{}:/specs:ro", fixtures_abs.display()),
            "-v",
            &format!("{}:/out", jvm_out_abs.display()),
            "--entrypoint",
            "sh",
            "openapitools/openapi-generator-cli:latest",
            "-c",
            &shell_cmd,
        ])
        .output()?;
    let jvm_ms = t_jvm.elapsed().as_secs_f64() * 1000.0;

    let stderr_str = String::from_utf8_lossy(&output.stderr);
    let jvm_rss_mb = stderr_str.lines().find_map(|l| {
        let bytes: f64 = l.trim().strip_prefix("PEAK_BYTES=")?.parse().ok()?;
        if bytes > 0.0 {
            Some(bytes / (1024.0 * 1024.0))
        } else {
            None
        }
    });

    if !output.status.success() {
        let snippet: String = stderr_str.lines().take(5).collect::<Vec<_>>().join(" | ");
        return Ok(OracleComparison {
            fixture_id: fixture_id.to_string(),
            target: target.name().to_string(),
            passed: false,
            rust_ms,
            jvm_ms,
            speedup: if rust_ms > 0.0 { jvm_ms / rust_ms } else { 0.0 },
            rust_rss_mb,
            jvm_rss_mb,
            rust_models: sdk.models.len(),
            jvm_models: 0,
            rust_apis: 0,
            jvm_apis: 0,
            rust_ops: sdk.operations.len(),
            jvm_ops: 0,
            rust_fields: 0,
            jvm_fields: 0,
            detail: format!("upstream oracle exited non-zero: {snippet}"),
        });
    }

    let rust_surface = extract_surface_from_dir(&rust_out, target);
    let jvm_surface = extract_surface_from_dir(&jvm_out_abs, target);
    let models_match = rust_surface.models == jvm_surface.models;
    let apis_match = rust_surface.apis == jvm_surface.apis;
    let ops_match = rust_surface.ops == jvm_surface.ops;
    let fields_match = rust_surface.fields == jvm_surface.fields;
    let passed = models_match && apis_match && ops_match && fields_match;
    let speedup = if rust_ms > 0.0 { jvm_ms / rust_ms } else { 0.0 };
    let rss_note = match (rust_rss_mb, jvm_rss_mb) {
        (Some(r), Some(j)) => format!("; RSS {r:.1} MB vs {j:.0} MB"),
        _ => String::new(),
    };
    let detail = if passed {
        format!(
            "exact models ({}), APIs ({}), ops ({}), fields ({}) parity; {:.0}x faster ({:.2} ms vs {:.0} ms{rss_note})",
            rust_surface.models.len(),
            rust_surface.apis.len(),
            rust_surface.ops.len(),
            rust_surface.fields.len(),
            speedup,
            rust_ms,
            jvm_ms
        )
    } else {
        let missing_m: Vec<&String> = jvm_surface
            .models
            .difference(&rust_surface.models)
            .collect();
        let extra_m: Vec<&String> = rust_surface
            .models
            .difference(&jvm_surface.models)
            .collect();
        let missing_a: Vec<&String> = jvm_surface.apis.difference(&rust_surface.apis).collect();
        let extra_a: Vec<&String> = rust_surface.apis.difference(&jvm_surface.apis).collect();
        let missing_o: Vec<&String> = jvm_surface.ops.difference(&rust_surface.ops).collect();
        let extra_o: Vec<&String> = rust_surface.ops.difference(&jvm_surface.ops).collect();
        let missing_f: Vec<&(String, String)> = jvm_surface
            .fields
            .difference(&rust_surface.fields)
            .take(5)
            .collect();
        let extra_f: Vec<&(String, String)> = rust_surface
            .fields
            .difference(&jvm_surface.fields)
            .take(5)
            .collect();
        format!(
            "diff models(-{missing_m:?},+{extra_m:?}) apis(-{missing_a:?},+{extra_a:?}) ops(-{missing_o:?},+{extra_o:?}) fields(-{missing_f:?},+{extra_f:?})"
        )
    };

    Ok(OracleComparison {
        fixture_id: fixture_id.to_string(),
        target: target.name().to_string(),
        passed,
        rust_ms,
        jvm_ms,
        speedup,
        rust_rss_mb,
        jvm_rss_mb,
        rust_models: rust_surface.models.len(),
        jvm_models: jvm_surface.models.len(),
        rust_apis: rust_surface.apis.len(),
        jvm_apis: jvm_surface.apis.len(),
        rust_ops: rust_surface.ops.len(),
        jvm_ops: jvm_surface.ops.len(),
        rust_fields: rust_surface.fields.len(),
        jvm_fields: jvm_surface.fields.len(),
        detail,
    })
}

fn render_parity_md(report: &ParityReport) -> String {
    let mut md = String::new();
    md.push_str(&format!("# Parity Scoreboard — {}\n\n", report.repo));
    md.push_str(&format!("Upstream target: `{}`\n\n", report.upstream));
    md.push_str(&format!(
        "**Corpus Matrix Score:** `{}/{}` cells ({:.1}%) — `{}/{}` fixtures passing across all {} targets (`typescript-fetch`, `typescript-axios`, `typescript-tanstack-query`, `typescript-zod`, `typescript-node-server`, `typescript-node-cli`, `typescript-mcp-server`, `python`, `python-httpx`, `python-stdlib-server`, `python-cli`, `go`, `go-server`, `go-cli`, `rust`, `rust-axum`, `rust-cli`, `rust-mcp-server`, `python-fastapi`, `java`, `java-httpclient`, `java-server`, `java-cli`, `php`, `php-server`, `php-cli`)\n\n",
        report.passed_cells,
        report.total_cells,
        report.pass_rate_pct,
        report.passed_cases,
        report.total_cases,
        Target::ALL.len(),
    ));
    md.push_str("### Compiler & Runtime Verification Gates\n\n");
    md.push_str(&format!(
        "- **TypeScript (`typescript-fetch` + `typescript-axios` + `typescript-tanstack-query` + `typescript-zod` + `typescript-node-server` + `typescript-node-cli` + `typescript-mcp-server`, `tsc --noEmit --strict`):** {}\n",
        report.tsc_version.as_deref().unwrap_or("unavailable")
    ));
    md.push_str(&format!(
        "- **Node.js (live mock HTTP, `typescript-node-server` live HTTP server, `typescript-node-cli` live CLI client, `typescript-mcp-server` live MCP JSON-RPC 2.0 tool server, client<->server & built-in OpenAPI mock runtime execution):** {}\n",
        report.node_version.as_deref().unwrap_or("unavailable")
    ));
    md.push_str(&format!(
        "- **Python (`python` + `python-httpx` + `python-stdlib-server` + `python-cli` + `python-fastapi`, `py_compile` + AST/import + `library=pydantic-v2` + live sync, async, `ThreadingHTTPServer` & `argparse`/`urllib` CLI runtime):** {}\n",
        report.python_version.as_deref().unwrap_or("unavailable")
    ));
    md.push_str(&format!(
        "- **Go (`go` + `go-server` + `go-cli`, Go 1.22+ `net/http`):** {}\n",
        report.go_check_mode
    ));
    md.push_str(&format!(
        "- **Java 21 (`java` + `java-httpclient` + `java-server` + `java-cli`, JDK 21 `HttpClient` async/sync + `HttpServer` + CLI):** {}\n",
        report.java_check_mode
    ));
    md.push_str(&format!(
        "- **PHP 8.3 (`php` + `php-server` + `php-cli`, `php -l` + live `php -S` HTTP server + live PHP CLI):** {}\n",
        report.php_check_mode
    ));
    md.push_str(&format!(
        "- **Rust (`rust` + `rust-axum` + `rust-cli` + `rust-mcp-server`, `cargo check --workspace --offline`, `RUSTFLAGS=\"-D warnings\"`, `#![forbid(unsafe_code)]`):** {}\n\n",
        report.rustc_version.as_deref().unwrap_or("unavailable")
    ));

    md.push_str(
        "| # | Fixture | Category | Models | Ops | `typescript-fetch` | `typescript-axios` | `typescript-tanstack-query` | `typescript-zod` | `typescript-node-server` | `typescript-node-cli` | `typescript-mcp-server` | `python` | `python-httpx` | `python-stdlib-server` | `python-cli` | `go` | `go-server` | `go-cli` | `rust` | `rust-axum` | `rust-cli` | `rust-mcp-server` | `python-fastapi` | `java` | `java-httpclient` | `java-server` | `java-cli` | `php` | `php-server` | `php-cli` |\n",
    );
    md.push_str(
        "|---|---|---|---:|---:|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|\n",
    );
    for (idx, c) in report.cases.iter().enumerate() {
        let cell = |name: &str| -> String {
            match c.targets.iter().find(|t| t.target == name) {
                Some(t) if t.passed => {
                    format!(
                        "PASS ({:.2} ms, {})",
                        t.elapsed_us as f64 / 1000.0,
                        t.compiler_check
                    )
                }
                Some(t) => format!("FAIL ({})", t.detail.replace('|', "\\|")),
                None => "N/A".to_string(),
            }
        };
        md.push_str(&format!(
            "| {} | `{}` | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |\n",
            idx + 1,
            c.id,
            c.category,
            c.models,
            c.operations,
            cell("typescript-fetch"),
            cell("typescript-axios"),
            cell("typescript-tanstack-query"),
            cell("typescript-zod"),
            cell("typescript-node-server"),
            cell("typescript-node-cli"),
            cell("typescript-mcp-server"),
            cell("python"),
            cell("python-httpx"),
            cell("python-stdlib-server"),
            cell("python-cli"),
            cell("go"),
            cell("go-server"),
            cell("go-cli"),
            cell("rust"),
            cell("rust-axum"),
            cell("rust-cli"),
            cell("rust-mcp-server"),
            cell("python-fastapi"),
            cell("java"),
            cell("java-httpclient"),
            cell("java-server"),
            cell("java-cli"),
            cell("php"),
            cell("php-server"),
            cell("php-cli"),
        ));
    }

    if !report.runtime_tests.is_empty() {
        md.push_str(&format!(
            "\n## Live End-to-End Runtime HTTP/MCP/CLI/STDIO Contract & Client<->Server Interop Tests ({}/{} Suites)\n\n",
            report.runtime_tests.iter().filter(|r| r.passed).count(),
            report.runtime_tests.len(),
        ));
        md.push_str("All primary generated client targets (`typescript-fetch`, `typescript-axios`, `typescript-node-cli`, `python`, `python-httpx` async, `python-cli` zero-dep argparse+urllib CLI, `go`, `go-cli` standalone binary, `rust`, `java-httpclient` JDK 21 async/sync, `java-cli` zero-dep JDK 21 HttpClient CLI, `rust-cli` standalone binary, `php-cli` zero-dep PHP 8.3 CLI) are compiled and executed against an in-process Rust `TcpListener` mock HTTP server or live generated servers; live generated `rust-axum`, `go-server` (Go 1.22+ `net/http`), `java-server` (JDK 21 `com.sun.net.httpserver.HttpServer`), `typescript-node-server` (zero-dependency Node `node:http`), `php-server` (PHP 8.3 built-in HTTP server), and `python-stdlib-server` (zero-dependency Python 3.12+ `ThreadingHTTPServer`) servers are driven end-to-end by generated cross-language clients; BOTH generated `typescript-mcp-server` and standalone `rust-mcp-server` STDIO MCP JSON-RPC 2.0 AI tool servers (`initialize`, `tools/list`, `tools/call`) are driven live against the generated `rust-axum` server; generated `rust-cli` <-> `rust-axum`, `go-cli` <-> `go-server`, `typescript-node-cli` <-> `typescript-node-server`, `php-cli` <-> `php-server`, `python-cli` <-> `python-stdlib-server`, AND `java-cli` <-> `java-server` complete Client+Server+CLI live wire verification across all 6 languages; **and** the built-in `openapi-generator-rs mock` server (Petstore + Billing) is driven end-to-end by generated `typescript-fetch`, `typescript-tanstack-query`, `python`, and `rust` SDKs.\n\n");
        md.push_str("| Target | Suite | Verdict | Requests Verified | Elapsed (ms) | Detail |\n");
        md.push_str("|---|---|---|---:|---:|---|\n");
        for rt in &report.runtime_tests {
            md.push_str(&format!(
                "| `{}` | `{}` | {} | {} | {:.0} | {} |\n",
                rt.target,
                rt.suite,
                if rt.passed { "PASS" } else { "FAIL" },
                rt.requests_verified,
                rt.elapsed_ms,
                rt.detail.replace('|', "\\|"),
            ));
        }
    }

    if !report.oracle_comparisons.is_empty() {
        md.push_str("\n## Live Docker Oracle Parity, Latency & Peak RSS Comparison\n\n");
        md.push_str(
            "Measured side-by-side against `openapitools/openapi-generator-cli:latest` (`docker run --rm --network none`) on the same specs.\n\n",
        );
        md.push_str(
            "| Fixture | Target | Parity | Rust (ms) | Upstream JVM (ms) | Speedup | Rust RSS (MB) | JVM Peak Mem (MB) | Models | APIs | Ops | Fields |\n",
        );
        md.push_str("|---|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|\n");
        for cmp in &report.oracle_comparisons {
            let status = if cmp.passed { "PASS" } else { "DIFF" };
            let r_rss = cmp
                .rust_rss_mb
                .map(|v| format!("{v:.1}"))
                .unwrap_or_else(|| "—".to_string());
            let j_rss = cmp
                .jvm_rss_mb
                .map(|v| format!("{v:.0}"))
                .unwrap_or_else(|| "—".to_string());
            md.push_str(&format!(
                "| `{}` | `{}` | {} | {:.2} | {:.0} | **{:.0}x** | {} | {} | {} / {} | {} / {} | {} / {} | {} / {} |\n",
                cmp.fixture_id,
                cmp.target,
                status,
                cmp.rust_ms,
                cmp.jvm_ms,
                cmp.speedup,
                r_rss,
                j_rss,
                cmp.rust_models,
                cmp.jvm_models,
                cmp.rust_apis,
                cmp.jvm_apis,
                cmp.rust_ops,
                cmp.jvm_ops,
                cmp.rust_fields,
                cmp.jvm_fields
            ));
        }
    }

    md
}

fn verify_openapitools_batch_fixture() -> Result<(), Box<dyn std::error::Error>> {
    let ot_path = PathBuf::from("parity/fixtures/24_openapitools_batch_config/openapitools.json");
    if !ot_path.is_file() {
        return Ok(());
    }
    let cfg = load_openapitools_config(&ot_path)?;
    if cfg.generators.len() != 5 {
        return Err(format!(
            "expected 5 generators in `{}`, got {}",
            ot_path.display(),
            cfg.generators.len()
        )
        .into());
    }
    for entry in cfg.generators.values() {
        let target = Target::from_name(&entry.generator_name)?;
        let doc = load_spec_from_path(&entry.input_spec, &LoadOptions::default())?;
        let ir = build_ir(&doc)?;
        let template_overrides = match &entry.template_dir {
            Some(dir) => TemplateOverrides::from_dir(dir)?,
            None => TemplateOverrides::default(),
        };
        let opts = GeneratorOptions {
            package_name: entry.package_name.clone(),
            additional_properties: entry.additional_properties.clone(),
            global_properties: entry.global_properties.clone(),
            template_overrides,
        };
        let sdk = generate_ir(&ir, target, &opts)?;
        let readme = sdk
            .files
            .get("README.md")
            .ok_or("missing custom README.md from openapitools.json templateDir")?;
        if !readme.contains("Custom README generated from `openapitools.json`") {
            return Err(format!("template README override missing for `{}`", entry.name).into());
        }
        let has_license = sdk
            .files
            .values()
            .any(|content| content.contains("SPDX-License-Identifier: MIT"));
        if !has_license {
            return Err(format!("template license header missing for `{}`", entry.name).into());
        }
        write_sdk(&entry.output, &sdk)?;
    }
    println!(
        "Verified `openapitools.json` multi-generator batch ({} targets + custom template overrides).",
        cfg.generators.len()
    );
    Ok(())
}

fn run_verify(
    strict: bool,
    live_oracle: bool,
    skip_runtime: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let manifest_path = PathBuf::from("parity/manifest.json");
    let manifest: Manifest = serde_json::from_str(&fs::read_to_string(&manifest_path)?)?;
    let opts = GeneratorOptions::default();

    let tsc_bin = find_tsc();
    let tsc_version = tsc_bin
        .as_deref()
        .and_then(|b| tool_version(b, "--version"));
    let node_version = tool_version(Path::new("node"), "--version");
    let python_version = tool_version(Path::new("python3"), "--version");
    let rustc_version = tool_version(Path::new("rustc"), "--version");
    let local_go = has_go_on_path();
    let docker_go_img = if !local_go {
        detect_docker_go_image()
    } else {
        None
    };
    let go_check_mode = if local_go {
        let v = tool_version(Path::new("go"), "version").unwrap_or_else(|| "go".into());
        format!("`go build ./... && go vet ./...` ({v})")
    } else if let Some(ref img) = docker_go_img {
        format!("`go build ./... && go vet ./...` via Docker (`{img}`, `--network none`)")
    } else {
        "structural syntax checks (`go` not installed)".to_string()
    };

    let local_javac = has_javac_on_path();
    let docker_java_img = if !local_javac {
        detect_docker_java_image()
    } else {
        None
    };
    let java_check_mode = if local_javac {
        let v = tool_version(Path::new("javac"), "-version").unwrap_or_else(|| "javac".into());
        format!("`javac` ({v})")
    } else if let Some(ref img) = docker_java_img {
        format!("`javac` (Java 21) via Docker (`{img}`, `--network none`)")
    } else {
        "strict structural Java 21 checks (`javac` not installed)".to_string()
    };

    let local_php = has_php_on_path();
    let docker_php_img = if !local_php {
        detect_docker_php_image()
    } else {
        None
    };
    let php_check_mode = if local_php {
        let v = tool_version(Path::new("php"), "-v").unwrap_or_else(|| "php".into());
        format!("`php -l` ({v})")
    } else if let Some(ref img) = docker_php_img {
        format!("`php -l` (PHP 8.3) via Docker (`{img}`, `--network none`)")
    } else {
        "strict structural PHP 8.2+ checks (`php` not installed)".to_string()
    };

    let tmp_root = PathBuf::from("parity/tmp/verify");
    if tmp_root.exists() {
        fs::remove_dir_all(&tmp_root)?;
    }
    fs::create_dir_all(&tmp_root)?;

    let mut cases = Vec::new();
    let mut go_entries: Vec<(String, String)> = Vec::new();
    let mut java_entries: Vec<(String, String)> = Vec::new();
    let mut php_entries: Vec<(String, String)> = Vec::new();
    let mut rust_crate_entries: Vec<(String, String, String)> = Vec::new();

    for c in &manifest.cases {
        let fixture_path = PathBuf::from("parity").join(&c.fixture);
        let doc = load_spec_from_path(&fixture_path, &LoadOptions::default())?;
        let validation = validate(&doc);
        if !validation.is_valid() {
            cases.push(CaseReport {
                id: c.id.clone(),
                category: c.category.clone(),
                description: c.description.clone(),
                passed: false,
                models: 0,
                operations: 0,
                targets: Vec::new(),
                detail: format!("validation errors: {:?}", validation.errors),
            });
            continue;
        }
        let ir = build_ir(&doc)?;
        if let Err(err) = check_expect_contract(&fixture_path, &ir) {
            cases.push(CaseReport {
                id: c.id.clone(),
                category: c.category.clone(),
                description: c.description.clone(),
                passed: false,
                models: ir.models.len(),
                operations: ir.operations.len(),
                targets: Vec::new(),
                detail: err,
            });
            continue;
        }

        let mut target_results = Vec::new();
        for target in Target::ALL {
            let target_opts = match target {
                Target::Rust => GeneratorOptions {
                    package_name: Some(format!("sdk_{}", c.id)),
                    ..GeneratorOptions::default()
                },
                Target::RustAxum => GeneratorOptions {
                    package_name: Some(format!("axum_{}", c.id)),
                    ..GeneratorOptions::default()
                },
                Target::RustCli => GeneratorOptions {
                    package_name: Some(format!("cli_{}", c.id)),
                    ..GeneratorOptions::default()
                },
                Target::RustMcpServer => GeneratorOptions {
                    package_name: Some(format!("mcp_{}", c.id)),
                    ..GeneratorOptions::default()
                },
                _ => opts.clone(),
            };
            let t0 = Instant::now();
            let sdk1 = generate_ir(&ir, target, &target_opts)?;
            let elapsed_us = t0.elapsed().as_micros();
            let sdk2 = generate_ir(&ir, target, &target_opts)?;
            let deterministic = sdk1 == sdk2;

            let out_dir = tmp_root.join(&c.id).join(target.name());
            write_sdk(&out_dir, &sdk1)?;

            let (compiler_ok, compiler_check, compiler_detail) = match target {
                Target::TypescriptFetch
                | Target::TypescriptAxios
                | Target::TypescriptTanstackQuery
                | Target::TypescriptNodeCli
                | Target::TypescriptMcpServer => match tsc_bin.as_deref() {
                    Some(bin) => match check_typescript(&out_dir, bin) {
                        Ok(()) => (true, "tsc ✓".to_string(), "ok".to_string()),
                        Err(e) => (false, "tsc ✗".to_string(), e),
                    },
                    None => (
                        false,
                        "tsc missing".to_string(),
                        "tsc not found (install in oracle/node_modules or PATH)".to_string(),
                    ),
                },
                Target::TypescriptZod => match tsc_bin.as_deref() {
                    Some(bin) => match check_typescript_zod(&out_dir, bin) {
                        Ok(()) => (true, "tsc ✓".to_string(), "ok".to_string()),
                        Err(e) => (false, "tsc ✗".to_string(), e),
                    },
                    None => (
                        false,
                        "tsc missing".to_string(),
                        "tsc not found (install in oracle/node_modules or PATH)".to_string(),
                    ),
                },
                Target::TypescriptNodeServer => match tsc_bin.as_deref() {
                    Some(bin) => match check_typescript_node_server(&out_dir, bin) {
                        Ok(()) => (true, "tsc ✓".to_string(), "ok".to_string()),
                        Err(e) => (false, "tsc ✗".to_string(), e),
                    },
                    None => (
                        false,
                        "tsc missing".to_string(),
                        "tsc not found (install in oracle/node_modules or PATH)".to_string(),
                    ),
                },
                Target::Python => match check_python(&out_dir, &ir) {
                    Ok(()) => (
                        true,
                        "py_compile + import + pydantic ✓".to_string(),
                        "ok".to_string(),
                    ),
                    Err(e) => (false, "py_compile ✗".to_string(), e),
                },
                Target::PythonHttpx => match check_python_httpx(&out_dir, &ir) {
                    Ok(()) => (
                        true,
                        "py_compile + import + pydantic ✓".to_string(),
                        "ok".to_string(),
                    ),
                    Err(e) => (false, "python-httpx ✗".to_string(), e),
                },
                Target::PythonStdlibServer => match check_python_stdlib_server(&out_dir) {
                    Ok(()) => (
                        true,
                        "py_compile + import + router ✓".to_string(),
                        "ok".to_string(),
                    ),
                    Err(e) => (false, "python-stdlib-server ✗".to_string(), e),
                },
                Target::PythonCli => match check_python_cli(&out_dir) {
                    Ok(()) => (
                        true,
                        "py_compile + argparse ✓".to_string(),
                        "ok".to_string(),
                    ),
                    Err(e) => (false, "python-cli ✗".to_string(), e),
                },
                Target::PythonFastapi => match check_python_fastapi(&out_dir) {
                    Ok(()) => (
                        true,
                        "py_compile + AST/import ✓".to_string(),
                        "ok".to_string(),
                    ),
                    Err(e) => (false, "fastapi ✗".to_string(), e),
                },
                Target::Go | Target::GoServer | Target::GoCli => {
                    if local_go {
                        match check_go_local(&out_dir) {
                            Ok(()) => (true, "go build+vet ✓".to_string(), "ok".to_string()),
                            Err(e) => (false, "go build+vet ✗".to_string(), e),
                        }
                    } else {
                        match check_go_structural(&out_dir) {
                            Ok(()) => {
                                go_entries.push((c.id.clone(), target.name().to_string()));
                                (true, "go structural ✓".to_string(), "ok".to_string())
                            }
                            Err(e) => (false, "go ✗".to_string(), e),
                        }
                    }
                }
                Target::Java | Target::JavaHttpClient | Target::JavaServer | Target::JavaCli => {
                    if local_javac {
                        match check_java_local(&out_dir) {
                            Ok(()) => (true, "javac ✓".to_string(), "ok".to_string()),
                            Err(e) => (false, "javac ✗".to_string(), e),
                        }
                    } else {
                        match check_java_structural(&out_dir) {
                            Ok(()) => {
                                java_entries.push((c.id.clone(), target.name().to_string()));
                                (true, "java structural ✓".to_string(), "ok".to_string())
                            }
                            Err(e) => (false, "java ✗".to_string(), e),
                        }
                    }
                }
                Target::Php | Target::PhpServer | Target::PhpCli => {
                    if local_php {
                        match check_php_local(&out_dir) {
                            Ok(()) => (true, "php -l ✓".to_string(), "ok".to_string()),
                            Err(e) => (false, "php -l ✗".to_string(), e),
                        }
                    } else {
                        match check_php_structural(&out_dir) {
                            Ok(()) => {
                                php_entries.push((c.id.clone(), target.name().to_string()));
                                (true, "php structural ✓".to_string(), "ok".to_string())
                            }
                            Err(e) => (false, "php ✗".to_string(), e),
                        }
                    }
                }
                Target::Rust => {
                    rust_crate_entries.push((
                        c.id.clone(),
                        "rust".to_string(),
                        format!("sdk_{}", c.id),
                    ));
                    (
                        true,
                        "cargo check pending".to_string(),
                        "pending".to_string(),
                    )
                }
                Target::RustAxum => {
                    rust_crate_entries.push((
                        c.id.clone(),
                        "rust-axum".to_string(),
                        format!("axum_{}", c.id),
                    ));
                    (
                        true,
                        "cargo check pending".to_string(),
                        "pending".to_string(),
                    )
                }
                Target::RustCli => {
                    rust_crate_entries.push((
                        c.id.clone(),
                        "rust-cli".to_string(),
                        format!("cli_{}", c.id),
                    ));
                    (
                        true,
                        "cargo check pending".to_string(),
                        "pending".to_string(),
                    )
                }
                Target::RustMcpServer => {
                    rust_crate_entries.push((
                        c.id.clone(),
                        "rust-mcp-server".to_string(),
                        format!("mcp_{}", c.id),
                    ));
                    (
                        true,
                        "cargo check pending".to_string(),
                        "pending".to_string(),
                    )
                }
            };

            let passed = deterministic && compiler_ok && !sdk1.files.is_empty();
            let detail = if !deterministic {
                "non-deterministic output".to_string()
            } else {
                compiler_detail
            };

            target_results.push(TargetResult {
                target: target.name().to_string(),
                passed,
                deterministic,
                elapsed_us,
                files: sdk1.files.len(),
                models: sdk1.models.len(),
                operations: sdk1.operations.len(),
                compiler_check,
                detail,
            });
        }

        let case_passed = target_results.iter().all(|t| t.passed);
        cases.push(CaseReport {
            id: c.id.clone(),
            category: c.category.clone(),
            description: c.description.clone(),
            passed: case_passed,
            models: ir.models.len(),
            operations: ir.operations.len(),
            targets: target_results,
            detail: format!("{} models, {} ops", ir.models.len(), ir.operations.len()),
        });
    }

    // Batch Docker Go build+vet check across all fixtures (both `go` + `go-server`) when local `go` is absent.
    if !local_go {
        if let Some(ref img) = docker_go_img {
            if !go_entries.is_empty() {
                println!(
                    "Running batch `go build ./... && go vet ./...` across {} Go packages (go + go-server + go-cli) via Docker ({img})...",
                    go_entries.len()
                );
                let docker_go = check_go_batch_docker(&tmp_root, &go_entries, img);
                for case in &mut cases {
                    for tgt in ["go", "go-server", "go-cli"] {
                        if let Some(go_res) = case.targets.iter_mut().find(|t| t.target == tgt) {
                            if let Some(verdict) =
                                docker_go.get(&(case.id.clone(), tgt.to_string()))
                            {
                                match verdict {
                                    Ok(()) => {
                                        go_res.compiler_check = "go build+vet ✓".to_string();
                                        go_res.detail = "ok".to_string();
                                    }
                                    Err(e) => {
                                        go_res.passed = false;
                                        go_res.compiler_check = "go build+vet ✗".to_string();
                                        go_res.detail = e.clone();
                                    }
                                }
                            }
                        }
                    }
                    case.passed = case.targets.iter().all(|t| t.passed);
                }
            }
        }
    }

    // Batch Docker Java 21 `javac` check across all fixtures (`java`, `java-httpclient`, `java-server`, `java-cli`) when local `javac` is absent.
    if !local_javac {
        if let Some(ref img) = docker_java_img {
            if !java_entries.is_empty() {
                println!(
                    "Running batch `javac` across {} Java 21 packages (java + java-httpclient + java-server + java-cli) via Docker ({img})...",
                    java_entries.len()
                );
                let docker_java = check_java_batch_docker(&tmp_root, &java_entries, img);
                for case in &mut cases {
                    for tgt in ["java", "java-httpclient", "java-server", "java-cli"] {
                        if let Some(j_res) = case.targets.iter_mut().find(|t| t.target == tgt) {
                            if let Some(verdict) =
                                docker_java.get(&(case.id.clone(), tgt.to_string()))
                            {
                                match verdict {
                                    Ok(()) => {
                                        j_res.compiler_check = "javac ✓".to_string();
                                        j_res.detail = "ok".to_string();
                                    }
                                    Err(e) => {
                                        j_res.passed = false;
                                        j_res.compiler_check = "javac ✗".to_string();
                                        j_res.detail = e.clone();
                                    }
                                }
                            }
                        }
                    }
                    case.passed = case.targets.iter().all(|t| t.passed);
                }
            }
        }
    }

    // Batch Docker PHP 8.3 `php -l` check across all fixtures (`php` + `php-server` + `php-cli`) when local `php` is absent.
    if !local_php {
        if let Some(ref img) = docker_php_img {
            if !php_entries.is_empty() {
                println!(
                    "Running batch `php -l` across {} PHP 8.3 packages (php + php-server + php-cli) via Docker ({img})...",
                    php_entries.len()
                );
                let docker_php = check_php_batch_docker(&tmp_root, &php_entries, img);
                for case in &mut cases {
                    for tgt in ["php", "php-server", "php-cli"] {
                        if let Some(p_res) = case.targets.iter_mut().find(|t| t.target == tgt) {
                            if let Some(verdict) =
                                docker_php.get(&(case.id.clone(), tgt.to_string()))
                            {
                                match verdict {
                                    Ok(()) => {
                                        p_res.compiler_check = "php -l ✓".to_string();
                                        p_res.detail = "ok".to_string();
                                    }
                                    Err(e) => {
                                        p_res.passed = false;
                                        p_res.compiler_check = "php -l ✗".to_string();
                                        p_res.detail = e.clone();
                                    }
                                }
                            }
                        }
                    }
                    case.passed = case.targets.iter().all(|t| t.passed);
                }
            }
        }
    }

    // Batch offline `cargo check` across all generated Rust client + rust-axum server + rust-cli + rust-mcp-server crates!
    if !rust_crate_entries.is_empty() {
        println!(
            "Running batch `cargo check --workspace --offline` across {} generated Rust crates (rust + rust-axum + rust-cli + rust-mcp-server)...",
            rust_crate_entries.len()
        );
        let rust_checks = check_rust_batch_workspace(&tmp_root, &rust_crate_entries);
        for case in &mut cases {
            for target_name in ["rust", "rust-axum", "rust-cli", "rust-mcp-server"] {
                if let Some(rs_res) = case.targets.iter_mut().find(|t| t.target == target_name) {
                    if let Some(verdict) =
                        rust_checks.get(&(case.id.clone(), target_name.to_string()))
                    {
                        match verdict {
                            Ok(()) => {
                                rs_res.compiler_check = "cargo check ✓".to_string();
                                rs_res.detail = "ok".to_string();
                            }
                            Err(e) => {
                                rs_res.passed = false;
                                rs_res.compiler_check = "cargo check ✗".to_string();
                                rs_res.detail = e.clone();
                            }
                        }
                    }
                }
            }
            case.passed = case.targets.iter().all(|t| t.passed);
        }
    }

    // Verify `openapitools.json` batch config + template overrides on fixture 24
    verify_openapitools_batch_fixture()?;

    // Live mock HTTP server + generated client<->server runtime contract tests
    let runtime_tests = if skip_runtime {
        Vec::new()
    } else {
        println!("Running live runtime contract & client<->server interop tests (21 suites: TS-fetch, TS-axios, Python+python-httpx, Go, Rust, rust-axum<->TS+Python, mock<->SDKs, go-server<->TS+Python, java-server<->TS+Python-httpx+Go, typescript-node-server<->Python-httpx+Go+Rust, php-server<->TS+Python-httpx, typescript-mcp-server<->rust-axum, java-httpclient<->java-server+go-server, python-stdlib-server<->java-httpclient+TS+Go, rust-cli<->rust-axum, rust-mcp-server<->rust-axum, go-cli<->go-server, typescript-node-cli<->typescript-node-server, php-cli<->php-server, python-cli<->python-stdlib-server, java-cli<->java-server)...");
        let res = run_runtime_contract_suite(
            tsc_bin.as_deref(),
            local_go,
            docker_go_img.as_deref(),
            local_javac,
            docker_java_img.as_deref(),
            local_php,
            docker_php_img.as_deref(),
        );
        for rt in &res {
            println!(
                "  -> [{}] {} ({}): {}",
                if rt.passed { "PASS" } else { "FAIL" },
                rt.target,
                rt.suite,
                rt.detail
            );
        }
        res
    };

    // Live Docker Oracle comparison across all 7 targets on Petstore + Swagger 2.0 + 200-endpoint stress spec
    let mut oracle_comparisons = Vec::new();
    if live_oracle {
        if !has_oracle_docker_image() {
            return Err(
                "Docker image `openapitools/openapi-generator-cli:latest` not found".into(),
            );
        }
        let uid_gid = current_uid_gid();
        let live_targets: &[(&str, &str)] = &[
            ("01_petstore_crud", "fixtures/01_petstore_crud.yaml"),
            ("25_swagger2_petstore", "fixtures/25_swagger2_petstore.yaml"),
            (
                "30_stress_200_endpoints",
                "fixtures/30_stress_200_endpoints.json",
            ),
        ];
        for (fid, rel) in live_targets {
            for target in Target::ALL {
                // Native openapi-generator-rs targets (`typescript-tanstack-query`, `typescript-zod`,
                // `typescript-node-server`, `typescript-mcp-server`, `python-httpx`,
                // `python-stdlib-server`, `go-server`, `rust-cli`, `java-httpclient`,
                // `java-server`, `php-server`) have no 1:1 upstream JVM generator surface match.
                if matches!(
                    target,
                    Target::TypescriptTanstackQuery
                        | Target::TypescriptZod
                        | Target::TypescriptNodeServer
                        | Target::TypescriptNodeCli
                        | Target::TypescriptMcpServer
                        | Target::PythonHttpx
                        | Target::PythonStdlibServer
                        | Target::PythonCli
                        | Target::GoServer
                        | Target::GoCli
                        | Target::RustCli
                        | Target::RustMcpServer
                        | Target::JavaHttpClient
                        | Target::JavaServer
                        | Target::JavaCli
                        | Target::PhpServer
                        | Target::PhpCli
                ) {
                    continue;
                }
                println!("Live oracle comparing `{fid}` ({target})...");
                let cmp = run_single_live_oracle(fid, rel, target, &opts, &uid_gid)?;
                println!(
                    "  -> {} | {}",
                    if cmp.passed { "PASS" } else { "DIFF" },
                    cmp.detail
                );
                oracle_comparisons.push(cmp);
            }
        }
    }

    let total_cases = cases.len();
    let passed_cases = cases.iter().filter(|c| c.passed).count();
    let total_cells: usize = cases.iter().map(|c| c.targets.len()).sum();
    let passed_cells: usize = cases
        .iter()
        .flat_map(|c| c.targets.iter())
        .filter(|t| t.passed)
        .count();
    let pass_rate_pct = if total_cells == 0 {
        100.0
    } else {
        (passed_cells as f64) * 100.0 / (total_cells as f64)
    };

    let report = ParityReport {
        repo: manifest.repo,
        upstream: manifest.upstream,
        passed_cells,
        total_cells,
        passed_cases,
        total_cases,
        pass_rate_pct,
        live_oracle,
        tsc_version,
        node_version,
        python_version,
        go_check_mode,
        java_check_mode,
        php_check_mode,
        rustc_version,
        cases,
        runtime_tests,
        oracle_comparisons,
    };

    fs::write(
        "parity/parity-report.json",
        serde_json::to_string_pretty(&report)?,
    )?;
    fs::write("PARITY.md", render_parity_md(&report))?;

    println!(
        "Parity: {}/{} cells ({:.1}%), {}/{} fixtures passing, {}/{} live runtime suites passing",
        report.passed_cells,
        report.total_cells,
        report.pass_rate_pct,
        report.passed_cases,
        report.total_cases,
        report.runtime_tests.iter().filter(|r| r.passed).count(),
        report.runtime_tests.len(),
    );

    let runtime_ok = report.runtime_tests.iter().all(|r| r.passed);
    let oracle_ok = report.oracle_comparisons.iter().all(|c| c.passed);
    if strict && (passed_cells != total_cells || !runtime_ok || !oracle_ok) {
        for c in &report.cases {
            if !c.passed {
                eprintln!("FAIL fixture `{}`: {}", c.id, c.detail);
                for t in &c.targets {
                    if !t.passed {
                        eprintln!("  - {}: {}", t.target, t.detail);
                    }
                }
            }
        }
        for rt in &report.runtime_tests {
            if !rt.passed {
                eprintln!("FAIL runtime `{}` ({}): {}", rt.target, rt.suite, rt.detail);
            }
        }
        for cmp in &report.oracle_comparisons {
            if !cmp.passed {
                eprintln!(
                    "FAIL live-oracle `{}` ({}): {}",
                    cmp.fixture_id, cmp.target, cmp.detail
                );
            }
        }
        return Err(format!(
            "parity gate failed: {passed_cells}/{total_cells} cells, runtime_ok={runtime_ok}, oracle_ok={oracle_ok}"
        )
        .into());
    }
    Ok(())
}

fn run_bench(rust_only: bool) -> Result<(), Box<dyn std::error::Error>> {
    let manifest: Manifest = serde_json::from_str(&fs::read_to_string("parity/manifest.json")?)?;
    let opts = GeneratorOptions::default();

    // Preload all specs (including multi-file refs) to measure pure in-memory corpus throughput.
    let mut specs = Vec::new();
    for c in &manifest.cases {
        let path = PathBuf::from("parity").join(&c.fixture);
        let doc = load_spec_from_path(&path, &LoadOptions::default())?;
        specs.push((c.id.clone(), c.fixture.clone(), doc));
    }

    let iters = 10usize;
    let t0 = Instant::now();
    let mut total_files = 0usize;
    for _ in 0..iters {
        for (_, _, doc) in &specs {
            let ir = build_ir(doc)?;
            for target in Target::ALL {
                let sdk = generate_ir(&ir, target, &opts)?;
                total_files += sdk.files.len();
            }
        }
    }
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
    println!(
        "Corpus benchmark: {iters} iterations x {} fixtures x {} targets ({total_files} files) in {:.2} ms ({:.2} ms/corpus)",
        specs.len(),
        Target::ALL.len(),
        elapsed_ms,
        elapsed_ms / (iters as f64)
    );

    if !rust_only && has_oracle_docker_image() {
        println!("\n==> Live JVM vs Rust end-to-end wall-clock & peak RSS benchmark (parse + IR + codegen + disk write)");
        let uid_gid = current_uid_gid();
        let targets: &[(&str, &str)] = &[
            ("01_petstore_crud", "fixtures/01_petstore_crud.yaml"),
            ("25_swagger2_petstore", "fixtures/25_swagger2_petstore.yaml"),
            (
                "30_stress_200_endpoints",
                "fixtures/30_stress_200_endpoints.json",
            ),
        ];
        println!(
            "{:<24} {:<18} {:>10} {:>10} {:>9} {:>12} {:>12}",
            "Fixture", "Target", "Rust (ms)", "JVM (ms)", "Speedup", "Rust RSS MB", "JVM Mem MB"
        );
        for (fid, rel) in targets {
            for target in Target::ALL {
                if matches!(
                    target,
                    Target::TypescriptTanstackQuery
                        | Target::TypescriptZod
                        | Target::TypescriptNodeServer
                        | Target::TypescriptNodeCli
                        | Target::TypescriptMcpServer
                        | Target::PythonHttpx
                        | Target::PythonStdlibServer
                        | Target::PythonCli
                        | Target::GoServer
                        | Target::GoCli
                        | Target::RustCli
                        | Target::RustMcpServer
                        | Target::JavaHttpClient
                        | Target::JavaServer
                        | Target::JavaCli
                        | Target::PhpServer
                        | Target::PhpCli
                ) {
                    continue;
                }
                let cmp = run_single_live_oracle(fid, rel, target, &opts, &uid_gid)?;
                let r_rss = cmp
                    .rust_rss_mb
                    .map(|v| format!("{v:.1}"))
                    .unwrap_or_else(|| "—".to_string());
                let j_rss = cmp
                    .jvm_rss_mb
                    .map(|v| format!("{v:.0}"))
                    .unwrap_or_else(|| "—".to_string());
                println!(
                    "{:<24} {:<18} {:>10.2} {:>10.0} {:>8.0}x {:>12} {:>12}",
                    cmp.fixture_id, cmp.target, cmp.rust_ms, cmp.jvm_ms, cmp.speedup, r_rss, j_rss
                );
            }
        }
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::parse();
    match cli.command {
        SubCmd::Verify {
            strict,
            live_oracle,
            skip_runtime,
        } => run_verify(strict, live_oracle, skip_runtime),
        SubCmd::Bench { rust_only } => run_bench(rust_only),
    }
}

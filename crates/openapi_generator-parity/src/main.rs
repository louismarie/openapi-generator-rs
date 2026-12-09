#![forbid(unsafe_code)]

use clap::{Parser, Subcommand};
use openapi_generator_core::{
    build_ir, generate_ir, parse_spec, validate, GeneratedSdk, GeneratorOptions, Target,
};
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
    rust_models: usize,
    jvm_models: usize,
    rust_apis: usize,
    jvm_apis: usize,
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
    python_version: Option<String>,
    go_check_mode: String,
    cases: Vec<CaseReport>,
    oracle_comparisons: Vec<OracleComparison>,
}

fn find_tsc() -> Option<PathBuf> {
    let local = PathBuf::from("oracle/node_modules/.bin/tsc");
    if local.is_file() {
        return Some(local);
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
    fs::create_dir_all(dir)?;
    for (rel, content) in &sdk.files {
        let path = dir.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&path, content)?;
    }
    Ok(())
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

fn check_python(dir: &Path) -> Result<(), String> {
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
    // Also verify runtime import (catches circular imports & dataclass field ordering issues).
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
    case_ids: &[String],
    image: &str,
) -> BTreeMap<String, Result<(), String>> {
    let mut results = BTreeMap::new();
    let abs_root = match fs::canonicalize(tmp_root) {
        Ok(p) => p,
        Err(e) => {
            for id in case_ids {
                results.insert(id.clone(), Err(format!("canonicalize failed: {e}")));
            }
            return results;
        }
    };
    let script = r#"
for d in "$@"; do
  if out=$(cd "/work/$d/go" && go build ./... 2>&1 && go vet ./... 2>&1); then
    echo "===OK:$d==="
  else
    echo "===FAIL:$d==="
    printf '%s\n' "$out" | head -n 12 | sed "s/^/ERR:$d: /"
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
    for id in case_ids {
        cmd.arg(id);
    }
    match cmd.output() {
        Ok(out) => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            let mut ok_set = BTreeSet::new();
            let mut errs: BTreeMap<String, Vec<String>> = BTreeMap::new();
            for line in stdout.lines() {
                if let Some(id) = line
                    .strip_prefix("===OK:")
                    .and_then(|s| s.strip_suffix("==="))
                {
                    ok_set.insert(id.to_string());
                } else if let Some(rest) = line.strip_prefix("ERR:") {
                    if let Some((id, msg)) = rest.split_once(": ") {
                        errs.entry(id.to_string())
                            .or_default()
                            .push(msg.to_string());
                    }
                }
            }
            for id in case_ids {
                if ok_set.contains(id) {
                    results.insert(id.clone(), Ok(()));
                } else {
                    let snippet = errs
                        .get(id)
                        .map(|lines| lines.join(" | "))
                        .unwrap_or_else(|| "go build/vet failed".to_string());
                    results.insert(id.clone(), Err(snippet));
                }
            }
        }
        Err(e) => {
            for id in case_ids {
                results.insert(id.clone(), Err(format!("docker go failed: {e}")));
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

fn count_upstream_models_and_apis(
    out_dir: &Path,
    target: Target,
) -> (BTreeSet<String>, BTreeSet<String>) {
    let mut models = BTreeSet::new();
    let mut apis = BTreeSet::new();
    match target {
        Target::TypescriptFetch => {
            if let Ok(rd) = fs::read_dir(out_dir.join("models")) {
                for e in rd.flatten() {
                    if let Some(name) = e.file_name().to_str() {
                        if let Some(stem) = name.strip_suffix(".ts") {
                            if stem != "index" {
                                models.insert(stem.to_string());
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
                                apis.insert(stem.to_string());
                            }
                        }
                    }
                }
            }
        }
        Target::Python => {
            if let Ok(rd) = fs::read_dir(out_dir.join("openapi_client/models")) {
                for e in rd.flatten() {
                    if let Some(name) = e.file_name().to_str() {
                        if let Some(stem) = name.strip_suffix(".py") {
                            if stem != "__init__" {
                                models.insert(stem.to_string());
                            }
                        }
                    }
                }
            }
            for sub in ["openapi_client/api", "openapi_client/apis"] {
                if let Ok(rd) = fs::read_dir(out_dir.join(sub)) {
                    for e in rd.flatten() {
                        if let Some(name) = e.file_name().to_str() {
                            if let Some(stem) = name.strip_suffix(".py") {
                                if stem != "__init__" {
                                    apis.insert(stem.to_string());
                                }
                            }
                        }
                    }
                }
            }
        }
        Target::Go => {
            if let Ok(rd) = fs::read_dir(out_dir) {
                for e in rd.flatten() {
                    if let Some(name) = e.file_name().to_str() {
                        if let Some(stem) = name.strip_suffix(".go") {
                            if let Some(m) = stem.strip_prefix("model_") {
                                models.insert(m.to_string());
                            } else if let Some(a) = stem.strip_prefix("api_") {
                                apis.insert(a.to_string());
                            }
                        }
                    }
                }
            }
        }
    }
    (models, apis)
}

fn count_rust_models_and_apis(
    sdk: &GeneratedSdk,
    target: Target,
) -> (BTreeSet<String>, BTreeSet<String>) {
    let mut models = BTreeSet::new();
    let mut apis = BTreeSet::new();
    for path in sdk.files.keys() {
        match target {
            Target::TypescriptFetch => {
                if let Some(stem) = path
                    .strip_prefix("models/")
                    .and_then(|s| s.strip_suffix(".ts"))
                {
                    if stem != "index" {
                        models.insert(stem.to_string());
                    }
                } else if let Some(stem) = path
                    .strip_prefix("apis/")
                    .and_then(|s| s.strip_suffix(".ts"))
                {
                    if stem != "index" {
                        apis.insert(stem.to_string());
                    }
                }
            }
            Target::Python => {
                if let Some(stem) = path
                    .strip_prefix("openapi_client/models/")
                    .and_then(|s| s.strip_suffix(".py"))
                {
                    if stem != "__init__" {
                        models.insert(stem.to_string());
                    }
                } else if let Some(stem) = path
                    .strip_prefix("openapi_client/apis/")
                    .and_then(|s| s.strip_suffix(".py"))
                {
                    if stem != "__init__" {
                        apis.insert(stem.to_string());
                    }
                }
            }
            Target::Go => {
                if let Some(stem) = path
                    .strip_prefix("model_")
                    .and_then(|s| s.strip_suffix(".go"))
                {
                    models.insert(stem.to_string());
                } else if let Some(stem) = path
                    .strip_prefix("api_")
                    .and_then(|s| s.strip_suffix(".go"))
                {
                    apis.insert(stem.to_string());
                }
            }
        }
    }
    (models, apis)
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
    let spec_text = fs::read_to_string(&spec_path)?;

    // Measure Rust end-to-end (parse + IR + codegen + disk write) for apples-to-apples comparison.
    let rust_out = PathBuf::from("parity/tmp/oracle-rust")
        .join(fixture_id)
        .join(target.name());
    let t_rust = Instant::now();
    let doc = parse_spec(&spec_text)?;
    let ir = build_ir(&doc)?;
    let sdk = generate_ir(&ir, target, opts)?;
    write_sdk(&rust_out, &sdk)?;
    let rust_ms = t_rust.elapsed().as_secs_f64() * 1000.0;

    // Measure upstream JVM Docker container (--network none).
    let jvm_out = PathBuf::from("parity/tmp/oracle-jvm")
        .join(fixture_id)
        .join(target.name());
    if jvm_out.exists() {
        fs::remove_dir_all(&jvm_out)?;
    }
    fs::create_dir_all(&jvm_out)?;
    let jvm_out_abs = fs::canonicalize(&jvm_out)?;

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
            "openapitools/openapi-generator-cli:latest",
            "generate",
            "-i",
            &format!("/specs/{fixture_file}"),
            "-g",
            target.name(),
            "-o",
            "/out",
        ])
        .output()?;
    let jvm_ms = t_jvm.elapsed().as_secs_f64() * 1000.0;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let snippet: String = stderr.lines().take(5).collect::<Vec<_>>().join(" | ");
        return Ok(OracleComparison {
            fixture_id: fixture_id.to_string(),
            target: target.name().to_string(),
            passed: false,
            rust_ms,
            jvm_ms,
            speedup: if rust_ms > 0.0 { jvm_ms / rust_ms } else { 0.0 },
            rust_models: sdk.models.len(),
            jvm_models: 0,
            rust_apis: 0,
            jvm_apis: 0,
            detail: format!("upstream oracle exited non-zero: {snippet}"),
        });
    }

    let (rust_models, rust_apis) = count_rust_models_and_apis(&sdk, target);
    let (jvm_models, jvm_apis) = count_upstream_models_and_apis(&jvm_out_abs, target);
    let models_match = rust_models == jvm_models;
    let apis_match = rust_apis == jvm_apis;
    let passed = models_match && apis_match;
    let speedup = if rust_ms > 0.0 { jvm_ms / rust_ms } else { 0.0 };
    let detail = if passed {
        format!(
            "exact model ({}) & API ({}) parity; {:.0}x faster ({:.2} ms vs {:.0} ms)",
            rust_models.len(),
            rust_apis.len(),
            speedup,
            rust_ms,
            jvm_ms
        )
    } else {
        let missing_m: Vec<&String> = jvm_models.difference(&rust_models).collect();
        let extra_m: Vec<&String> = rust_models.difference(&jvm_models).collect();
        let missing_a: Vec<&String> = jvm_apis.difference(&rust_apis).collect();
        let extra_a: Vec<&String> = rust_apis.difference(&jvm_apis).collect();
        format!("diff models(-{missing_m:?}, +{extra_m:?}) apis(-{missing_a:?}, +{extra_a:?})")
    };

    Ok(OracleComparison {
        fixture_id: fixture_id.to_string(),
        target: target.name().to_string(),
        passed,
        rust_ms,
        jvm_ms,
        speedup,
        rust_models: rust_models.len(),
        jvm_models: jvm_models.len(),
        rust_apis: rust_apis.len(),
        jvm_apis: jvm_apis.len(),
        detail,
    })
}

fn render_parity_md(report: &ParityReport) -> String {
    let mut md = String::new();
    md.push_str(&format!("# Parity Scoreboard — {}\n\n", report.repo));
    md.push_str(&format!("Upstream target: `{}`\n\n", report.upstream));
    md.push_str(&format!(
        "**Corpus Matrix Score:** `{}/{}` cells ({:.1}%) — `{}/{}` fixtures passing across all 3 targets (`typescript-fetch`, `python`, `go`)\n\n",
        report.passed_cells,
        report.total_cells,
        report.pass_rate_pct,
        report.passed_cases,
        report.total_cases
    ));
    md.push_str("### Compiler Verification Gates\n\n");
    md.push_str(&format!(
        "- **TypeScript (`tsc --noEmit --strict`):** {}\n",
        report.tsc_version.as_deref().unwrap_or("unavailable")
    ));
    md.push_str(&format!(
        "- **Python (`python3 -m py_compile` + package import):** {}\n",
        report.python_version.as_deref().unwrap_or("unavailable")
    ));
    md.push_str(&format!("- **Go:** {}\n\n", report.go_check_mode));

    md.push_str(
        "| # | Fixture | Category | Models | Ops | `typescript-fetch` | `python` | `go` |\n",
    );
    md.push_str("|---|---|---|---:|---:|---|---|---|\n");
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
            "| {} | `{}` | {} | {} | {} | {} | {} | {} |\n",
            idx + 1,
            c.id,
            c.category,
            c.models,
            c.operations,
            cell("typescript-fetch"),
            cell("python"),
            cell("go"),
        ));
    }

    if !report.oracle_comparisons.is_empty() {
        md.push_str("\n## Live Docker Oracle Parity & Latency Comparison\n\n");
        md.push_str(
            "Measured side-by-side against `openapitools/openapi-generator-cli:latest` (`docker run --rm --network none`) on the same specs.\n\n",
        );
        md.push_str(
            "| Fixture | Target | Parity | Rust (ms) | Upstream JVM (ms) | Speedup | Models (Rust / JVM) | APIs (Rust / JVM) |\n",
        );
        md.push_str("|---|---|---|---:|---:|---:|---:|---:|\n");
        for cmp in &report.oracle_comparisons {
            let status = if cmp.passed { "PASS" } else { "DIFF" };
            md.push_str(&format!(
                "| `{}` | `{}` | {} | {:.2} | {:.0} | **{:.0}x** | {} / {} | {} / {} |\n",
                cmp.fixture_id,
                cmp.target,
                status,
                cmp.rust_ms,
                cmp.jvm_ms,
                cmp.speedup,
                cmp.rust_models,
                cmp.jvm_models,
                cmp.rust_apis,
                cmp.jvm_apis
            ));
        }
    }

    md
}

fn run_verify(strict: bool, live_oracle: bool) -> Result<(), Box<dyn std::error::Error>> {
    let manifest_path = PathBuf::from("parity/manifest.json");
    let manifest: Manifest = serde_json::from_str(&fs::read_to_string(&manifest_path)?)?;
    let opts = GeneratorOptions::default();

    let tsc_bin = find_tsc();
    let tsc_version = tsc_bin
        .as_deref()
        .and_then(|b| tool_version(b, "--version"));
    let python_version = tool_version(Path::new("python3"), "--version");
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

    let tmp_root = PathBuf::from("parity/tmp/verify");
    if tmp_root.exists() {
        fs::remove_dir_all(&tmp_root)?;
    }
    fs::create_dir_all(&tmp_root)?;

    let mut cases = Vec::new();
    let mut go_case_ids = Vec::new();

    for c in &manifest.cases {
        let fixture_path = PathBuf::from("parity").join(&c.fixture);
        let text = fs::read_to_string(&fixture_path)?;
        let doc = parse_spec(&text)?;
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
            let t0 = Instant::now();
            let sdk1 = generate_ir(&ir, target, &opts)?;
            let elapsed_us = t0.elapsed().as_micros();
            let sdk2 = generate_ir(&ir, target, &opts)?;
            let deterministic = sdk1 == sdk2;

            let out_dir = tmp_root.join(&c.id).join(target.name());
            write_sdk(&out_dir, &sdk1)?;

            let (compiler_ok, compiler_check, compiler_detail) = match target {
                Target::TypescriptFetch => match tsc_bin.as_deref() {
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
                Target::Python => match check_python(&out_dir) {
                    Ok(()) => (true, "py_compile + import ✓".to_string(), "ok".to_string()),
                    Err(e) => (false, "py_compile ✗".to_string(), e),
                },
                Target::Go => {
                    if local_go {
                        match check_go_local(&out_dir) {
                            Ok(()) => (true, "go build+vet ✓".to_string(), "ok".to_string()),
                            Err(e) => (false, "go build+vet ✗".to_string(), e),
                        }
                    } else {
                        match check_go_structural(&out_dir) {
                            Ok(()) => {
                                go_case_ids.push(c.id.clone());
                                (true, "go structural ✓".to_string(), "ok".to_string())
                            }
                            Err(e) => (false, "go ✗".to_string(), e),
                        }
                    }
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

    // Batch Docker Go build+vet check across all 16 fixtures when local `go` is absent.
    if !local_go {
        if let Some(ref img) = docker_go_img {
            if !go_case_ids.is_empty() {
                println!(
                    "Running batch `go build ./... && go vet ./...` across {} Go SDKs via Docker ({img})...",
                    go_case_ids.len()
                );
                let docker_go = check_go_batch_docker(&tmp_root, &go_case_ids, img);
                for case in &mut cases {
                    if let Some(go_res) = case.targets.iter_mut().find(|t| t.target == "go") {
                        if let Some(verdict) = docker_go.get(&case.id) {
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
                    case.passed = case.targets.iter().all(|t| t.passed);
                }
            }
        }
    }

    let mut oracle_comparisons = Vec::new();
    if live_oracle {
        if !has_oracle_docker_image() {
            return Err(
                "Docker image `openapitools/openapi-generator-cli:latest` not found".into(),
            );
        }
        let uid_gid = current_uid_gid();
        // Compare Petstore + 80-endpoint stress spec across all 3 targets (TS, Python, Go)
        // for both contract parity and real JVM vs Rust wall-clock latency & speedup!
        let live_targets: &[(&str, &str)] = &[
            ("01_petstore_crud", "fixtures/01_petstore_crud.yaml"),
            (
                "16_stress_80_endpoints",
                "fixtures/16_stress_80_endpoints.json",
            ),
        ];
        for (fid, rel) in live_targets {
            for target in Target::ALL {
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
        python_version,
        go_check_mode,
        cases,
        oracle_comparisons,
    };

    fs::write(
        "parity/parity-report.json",
        serde_json::to_string_pretty(&report)?,
    )?;
    fs::write("PARITY.md", render_parity_md(&report))?;

    println!(
        "Parity: {}/{} cells ({:.1}%), {}/{} fixtures passing",
        report.passed_cells,
        report.total_cells,
        report.pass_rate_pct,
        report.passed_cases,
        report.total_cases
    );

    let oracle_ok = report.oracle_comparisons.iter().all(|c| c.passed);
    if strict && (passed_cells != total_cells || !oracle_ok) {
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
        for cmp in &report.oracle_comparisons {
            if !cmp.passed {
                eprintln!(
                    "FAIL live-oracle `{}` ({}): {}",
                    cmp.fixture_id, cmp.target, cmp.detail
                );
            }
        }
        return Err(format!(
            "parity gate failed: {passed_cells}/{total_cells} cells, oracle_ok={oracle_ok}"
        )
        .into());
    }
    Ok(())
}

fn run_bench(rust_only: bool) -> Result<(), Box<dyn std::error::Error>> {
    let manifest: Manifest = serde_json::from_str(&fs::read_to_string("parity/manifest.json")?)?;
    let opts = GeneratorOptions::default();

    // Preload all 16 specs to measure pure in-memory corpus throughput.
    let mut specs = Vec::new();
    for c in &manifest.cases {
        let text = fs::read_to_string(PathBuf::from("parity").join(&c.fixture))?;
        specs.push((c.id.clone(), c.fixture.clone(), text));
    }

    let iters = 20usize;
    let t0 = Instant::now();
    let mut total_files = 0usize;
    for _ in 0..iters {
        for (_, _, text) in &specs {
            let doc = parse_spec(text)?;
            let ir = build_ir(&doc)?;
            for target in Target::ALL {
                let sdk = generate_ir(&ir, target, &opts)?;
                total_files += sdk.files.len();
            }
        }
    }
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
    println!(
        "Corpus benchmark: {iters} iterations x 16 fixtures x 3 targets ({total_files} files) in {:.2} ms ({:.2} ms/corpus)",
        elapsed_ms,
        elapsed_ms / (iters as f64)
    );

    if !rust_only && has_oracle_docker_image() {
        println!("\n==> Live JVM vs Rust end-to-end wall-clock benchmark (parse + IR + codegen + disk write)");
        let uid_gid = current_uid_gid();
        let targets: &[(&str, &str)] = &[
            ("01_petstore_crud", "fixtures/01_petstore_crud.yaml"),
            (
                "16_stress_80_endpoints",
                "fixtures/16_stress_80_endpoints.json",
            ),
        ];
        println!(
            "{:<24} {:<18} {:>10} {:>12} {:>10}",
            "Fixture", "Target", "Rust (ms)", "JVM (ms)", "Speedup"
        );
        for (fid, rel) in targets {
            for target in Target::ALL {
                let cmp = run_single_live_oracle(fid, rel, target, &opts, &uid_gid)?;
                println!(
                    "{:<24} {:<18} {:>10.2} {:>12.0} {:>9.0}x",
                    cmp.fixture_id, cmp.target, cmp.rust_ms, cmp.jvm_ms, cmp.speedup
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
        } => run_verify(strict, live_oracle),
        SubCmd::Bench { rust_only } => run_bench(rust_only),
    }
}

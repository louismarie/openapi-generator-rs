#![forbid(unsafe_code)]

use clap::{Parser, Subcommand};
use openapi_generator_core::{
    diff_paths, generate, lint_path, load_generator_config, load_openapitools_config,
    load_spec_from_path, parse_key_value_list, parse_spec, serve_blocking, validate,
    validate_arazzo_path, BatchGeneratorEntry, GeneratorOptions, LintSeverity, LoadOptions,
    MockEngine, Target, TemplateOverrides,
};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

#[derive(Debug, Parser)]
#[command(
    name = "openapi-generator-rs",
    version,
    about = "Single-binary multi-language Swagger 2.0 & OpenAPI 3.0/3.1 client/server generator written in Rust."
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Generate client SDK files from an OpenAPI 3.0 / 3.1 specification (or `openapitools.json` batch config).
    Generate {
        /// Path to the OpenAPI specification file (YAML or JSON). Optional when using `openapitools.json` or `-c`.
        #[arg(short = 'i', long = "input-spec")]
        input: Option<PathBuf>,

        /// Generator to use (`typescript-fetch`, `typescript-axios`, `typescript-tanstack-query`, `typescript-zod`, `typescript-node-server`, `typescript-node-cli`, `typescript-mcp-server`, `python`, `python-httpx`, `python-stdlib-server`, `python-cli`, `go`, `go-server`, `go-cli`, `rust`, `rust-axum`, `rust-cli`, `rust-mcp-server`, `python-fastapi`, `java`, `java-httpclient`, `java-server`, `java-cli`, `php`, `php-server`, `php-cli`).
        #[arg(short = 'g', long = "generator-name")]
        generator: Option<String>,

        /// Output directory where generated files will be written.
        #[arg(short = 'o', long = "output")]
        output: Option<PathBuf>,

        /// Override the generated package name (Python / Go / Rust).
        #[arg(long = "package-name")]
        package_name: Option<String>,

        /// Additional generator properties (`key=value`, comma-separated or repeatable).
        #[arg(short = 'p', long = "additional-properties")]
        additional_properties: Vec<String>,

        /// Global properties (`models`, `apis`, `supportingFiles`, `models=Pet:Order`, comma-separated or repeatable).
        #[arg(long = "global-property", visible_alias = "global-properties")]
        global_property: Vec<String>,

        /// Path to a JSON or YAML generator config file (or an `openapitools.json` batch config).
        #[arg(short = 'c', long = "config")]
        config: Option<PathBuf>,

        /// Path to an `openapitools.json` batch config file (`generator-cli.generators.<name>`).
        #[arg(long = "openapitools")]
        openapitools: Option<PathBuf>,

        /// Run only specific generator key(s) from `openapitools.json` (repeatable).
        #[arg(long = "generator-key")]
        generator_key: Vec<String>,

        /// Path to custom template override directory (`license_header.txt`, `model_preamble.txt`, `api_preamble.txt`, `README.mustache`).
        #[arg(short = 't', long = "template-dir")]
        template_dir: Option<PathBuf>,

        /// Skip pre-generation spec validation.
        #[arg(long = "skip-validate-spec")]
        skip_validate: bool,

        /// Allow relative `$ref` files outside the entry specification's directory.
        #[arg(long = "allow-outside-root")]
        allow_outside_root: bool,

        /// Run generation in memory and print emitted file paths without writing to disk.
        #[arg(long = "dry-run")]
        dry_run: bool,
    },

    /// Execute a multi-generator batch defined in an `openapitools.json` file.
    Batch {
        /// Path to `openapitools.json` (defaults to `./openapitools.json`).
        #[arg(default_value = "openapitools.json")]
        config: PathBuf,

        /// Run only specific generator key(s) from `openapitools.json` (repeatable).
        #[arg(long = "generator-key")]
        generator_key: Vec<String>,

        /// Additional generator properties merged on top of every batch entry.
        #[arg(short = 'p', long = "additional-properties")]
        additional_properties: Vec<String>,

        /// Global properties merged on top of every batch entry.
        #[arg(long = "global-property", visible_alias = "global-properties")]
        global_property: Vec<String>,

        /// Custom template override directory applied when an entry does not set `templateDir`.
        #[arg(short = 't', long = "template-dir")]
        template_dir: Option<PathBuf>,

        /// Skip pre-generation spec validation for all entries.
        #[arg(long = "skip-validate-spec")]
        skip_validate: bool,

        /// Allow relative `$ref` files outside each spec's directory.
        #[arg(long = "allow-outside-root")]
        allow_outside_root: bool,

        /// Run generation in memory and print emitted file paths without writing to disk.
        #[arg(long = "dry-run")]
        dry_run: bool,
    },

    /// List available generators.
    List {
        /// Only output generator names (one per line).
        #[arg(short = 's', long = "short")]
        short: bool,
    },

    /// Bundle a multi-file OpenAPI 3.0 / 3.1 / Swagger 2.0 specification into a single self-contained YAML or JSON file (strict path confinement blocks `../` escapes by default).
    Bundle {
        /// Path to the entry OpenAPI specification file (positional).
        #[arg(value_name = "SPEC")]
        spec: Option<PathBuf>,

        /// Path to the entry OpenAPI specification file (`-i` / `--input-spec`).
        #[arg(short = 'i', long = "input-spec")]
        input: Option<PathBuf>,

        /// Output file path (`.yaml`, `.yml`, or `.json`). Prints to stdout if omitted.
        #[arg(short = 'o', long = "output")]
        output: Option<PathBuf>,

        /// Output format override (`yaml` or `json`). Inferred from `-o` extension when omitted.
        #[arg(long)]
        format: Option<String>,

        /// Allow relative `$ref` files outside the entry specification's directory.
        #[arg(long = "allow-outside-root")]
        allow_outside_root: bool,
    },

    /// Validate an OpenAPI 3.0 / 3.1 specification (strict schema, operationId, $ref & duplicate-route linter).
    Validate {
        /// Path to the OpenAPI specification file (positional).
        #[arg(value_name = "SPEC")]
        spec: Option<PathBuf>,

        /// Path to the OpenAPI specification file (`-i` / `--input-spec`).
        #[arg(short = 'i', long = "input-spec")]
        input: Option<PathBuf>,

        /// Allow relative `$ref` files outside the entry specification's directory.
        #[arg(long = "allow-outside-root")]
        allow_outside_root: bool,

        /// Compatibility flag (prints recommendations/warnings).
        #[arg(long)]
        recommend: bool,
    },

    /// Validate an OpenAPI Initiative Arazzo 1.0.0 multi-step API workflow specification and cross-spec operation links.
    ValidateArazzo {
        /// Path to the Arazzo 1.0.0 workflow specification file (positional).
        #[arg(value_name = "WORKFLOW")]
        workflow: Option<PathBuf>,

        /// Path to the Arazzo 1.0.0 workflow specification file (`-i` / `--input-spec`).
        #[arg(short = 'i', long = "input-spec")]
        input: Option<PathBuf>,

        /// Output format (`text` or `json`).
        #[arg(long, default_value = "text")]
        format: String,

        /// Allow relative OpenAPI `sourceDescriptions` outside the workflow's directory.
        #[arg(long = "allow-outside-root")]
        allow_outside_root: bool,
    },

    /// Detect breaking API changes between two Swagger 2.0 / OpenAPI 3.0 / 3.1 specifications (exits 1 on breaking changes).
    Diff {
        /// Path to the baseline (old) OpenAPI specification.
        old_spec: PathBuf,

        /// Path to the candidate (new) OpenAPI specification.
        new_spec: PathBuf,

        /// Output format (`text`, `json`, or `sarif` for OASIS SARIF 2.1.0).
        #[arg(long, default_value = "text")]
        format: String,

        /// Allow relative `$ref` files outside each specification's directory.
        #[arg(long = "allow-outside-root")]
        allow_outside_root: bool,
    },

    /// Spectral-style API governance linter emitting human text, JSON, or OASIS SARIF 2.1.0 (missing operationId, missing 4xx/5xx error responses, unauthenticated mutations, unused components.schemas, invalid example types).
    Lint {
        /// Path to the OpenAPI specification file (positional).
        #[arg(value_name = "SPEC")]
        spec: Option<PathBuf>,

        /// Path to the OpenAPI specification file (`-i` / `--input-spec`).
        #[arg(short = 'i', long = "input-spec")]
        input: Option<PathBuf>,

        /// Output format (`text`, `json`, or `sarif` for OASIS SARIF 2.1.0).
        #[arg(long, default_value = "text")]
        format: String,

        /// Minimum finding severity that triggers a non-zero exit code (`error`, `warning`, or `note`).
        #[arg(long = "fail-severity", default_value = "error")]
        fail_severity: String,

        /// Allow relative `$ref` files outside the entry specification's directory.
        #[arg(long = "allow-outside-root")]
        allow_outside_root: bool,
    },

    /// Instant-boot schema-driven OpenAPI mock & request-validation HTTP server (`mock <spec.yaml> --port 0`, RFC 7807 `400`/`401`/`404`, `Prefer: code=NNN`).
    Mock {
        /// Path to the OpenAPI specification file (positional; YAML or JSON; supports Swagger 2.0, OpenAPI 3.0 & 3.1).
        #[arg(value_name = "SPEC")]
        spec: Option<PathBuf>,

        /// Path to the OpenAPI specification file (`-i` / `--input-spec`).
        #[arg(short = 'i', long = "input-spec")]
        input: Option<PathBuf>,

        /// Host interface to bind (defaults to 127.0.0.1).
        #[arg(long, default_value = "127.0.0.1")]
        host: String,

        /// Port to listen on (defaults to 8080; use 0 for an ephemeral port).
        #[arg(short = 'p', long, default_value_t = 8080)]
        port: u16,

        /// Allow relative `$ref` files outside the entry specification's directory.
        #[arg(long = "allow-outside-root")]
        allow_outside_root: bool,

        /// Suppress per-request stderr log output.
        #[arg(short = 'q', long)]
        quiet: bool,
    },

    /// Print version and upstream compatibility information.
    Version,
}

struct GenerationJob {
    label: Option<String>,
    input: PathBuf,
    generator: String,
    output: PathBuf,
    package_name: Option<String>,
    additional_properties: BTreeMap<String, String>,
    global_properties: BTreeMap<String, String>,
    template_dir: Option<PathBuf>,
    skip_validate: bool,
    allow_outside_root: bool,
    dry_run: bool,
}

fn is_openapitools_batch_file(path: &Path) -> bool {
    let Ok(text) = fs::read_to_string(path) else {
        return false;
    };
    let Ok(val) = parse_spec(&text) else {
        return false;
    };
    val.get("generator-cli").is_some()
}

fn execute_job(job: &GenerationJob) -> Result<(), String> {
    let target = Target::from_name(&job.generator).map_err(|e| e.to_string())?;
    let load_opts = LoadOptions {
        allow_outside_root: job.allow_outside_root,
        ..LoadOptions::default()
    };
    let doc = load_spec_from_path(&job.input, &load_opts).map_err(|e| e.to_string())?;
    if !job.skip_validate {
        let report = validate(&doc);
        if !report.is_valid() {
            let mut msg = format!(
                "specification `{}` failed validation ({} error(s)):",
                job.input.display(),
                report.errors.len()
            );
            for err in &report.errors {
                msg.push_str(&format!("\n  - {err}"));
            }
            return Err(msg);
        }
    }

    let template_overrides = match &job.template_dir {
        Some(dir) => TemplateOverrides::from_dir(dir).map_err(|e| e.to_string())?,
        None => TemplateOverrides::default(),
    };

    let opts = GeneratorOptions {
        package_name: job.package_name.clone(),
        additional_properties: job.additional_properties.clone(),
        global_properties: job.global_properties.clone(),
        template_overrides,
    };
    let sdk = generate(&doc, target, &opts).map_err(|e| e.to_string())?;

    if job.dry_run {
        for rel in sdk.files.keys() {
            if let Some(ref lbl) = job.label {
                println!("[{lbl}] {rel}");
            } else {
                println!("{rel}");
            }
        }
    } else {
        sdk.write_to_dir(&job.output).map_err(|e| e.to_string())?;
    }

    for w in &sdk.warnings {
        eprintln!("warning: {w}");
    }
    let prefix = job
        .label
        .as_deref()
        .map(|l| format!("[{l}] "))
        .unwrap_or_default();
    println!(
        "{prefix}Generated {} files ({} models, {} operations) for `{}` into {}",
        sdk.files.len(),
        sdk.models.len(),
        sdk.operations.len(),
        sdk.target,
        job.output.display()
    );
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn run_openapitools_batch(
    path: &Path,
    selected_keys: &[String],
    cli_additional_props: &[String],
    cli_global_props: &[String],
    cli_template_dir: Option<&Path>,
    cli_skip_validate: bool,
    cli_allow_outside_root: bool,
    dry_run: bool,
) -> Result<ExitCode, String> {
    let cfg = load_openapitools_config(path).map_err(|e| e.to_string())?;
    let extra_props = parse_key_value_list(cli_additional_props);
    let extra_global = parse_key_value_list(cli_global_props);

    let entries: Vec<&BatchGeneratorEntry> = if selected_keys.is_empty() {
        cfg.generators.values().collect()
    } else {
        let mut out = Vec::new();
        for key in selected_keys {
            let entry = cfg.generators.get(key).ok_or_else(|| {
                let available: Vec<&str> = cfg.generators.keys().map(String::as_str).collect();
                format!(
                    "generator key `{key}` not found in `{}` (available: {})",
                    path.display(),
                    available.join(", ")
                )
            })?;
            out.push(entry);
        }
        out
    };

    for entry in entries {
        let mut additional_properties = BTreeMap::new();
        let mut global_properties = BTreeMap::new();
        let mut package_name = entry.package_name.clone();
        let mut template_dir = entry.template_dir.clone();
        let mut skip_validate = entry.skip_validate_spec;
        let mut allow_outside_root = entry.allow_outside_root;

        if let Some(ref cfg_file) = entry.config_file {
            let fcfg = load_generator_config(cfg_file).map_err(|e| e.to_string())?;
            additional_properties.extend(fcfg.additional_properties);
            global_properties.extend(fcfg.global_properties);
            if package_name.is_none() {
                package_name = fcfg.package_name;
            }
            if template_dir.is_none() {
                template_dir = fcfg.template_dir;
            }
            if let Some(sv) = fcfg.skip_validate_spec {
                skip_validate = skip_validate || sv;
            }
            if let Some(ao) = fcfg.allow_outside_root {
                allow_outside_root = allow_outside_root || ao;
            }
        }

        additional_properties.extend(entry.additional_properties.clone());
        additional_properties.extend(extra_props.clone());
        global_properties.extend(entry.global_properties.clone());
        global_properties.extend(extra_global.clone());
        if let Some(cli_tpl) = cli_template_dir {
            template_dir = Some(cli_tpl.to_path_buf());
        }
        skip_validate = skip_validate || cli_skip_validate;
        allow_outside_root = allow_outside_root || cli_allow_outside_root;

        let job = GenerationJob {
            label: Some(entry.name.clone()),
            input: entry.input_spec.clone(),
            generator: entry.generator_name.clone(),
            output: entry.output.clone(),
            package_name,
            additional_properties,
            global_properties,
            template_dir,
            skip_validate,
            allow_outside_root,
            dry_run,
        };
        execute_job(&job)?;
    }

    Ok(ExitCode::SUCCESS)
}

fn run(cli: Cli) -> Result<ExitCode, String> {
    match cli.command {
        Command::List { short } => {
            if short {
                for t in Target::ALL {
                    println!("{}", t.name());
                }
            } else {
                println!("Available generators:");
                for t in Target::ALL {
                    println!("  - {:<18} {}", t.name(), t.description());
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::Version => {
            let targets = Target::ALL
                .iter()
                .map(|t| t.name())
                .collect::<Vec<_>>()
                .join(", ");
            println!(
                "openapi-generator-rs {} (Swagger 2.0 + OpenAPI 3.0/3.1; targets: {targets})",
                env!("CARGO_PKG_VERSION")
            );
            Ok(ExitCode::SUCCESS)
        }
        Command::Bundle {
            spec,
            input,
            output,
            format,
            allow_outside_root,
        } => {
            let entry = input.or(spec).ok_or_else(|| {
                "missing input specification — pass `bundle <spec> -o <out.yaml|json>` or `-i <spec>`".to_string()
            })?;
            let load_opts = LoadOptions {
                allow_outside_root,
                ..LoadOptions::default()
            };
            let bundled = load_spec_from_path(&entry, &load_opts).map_err(|e| e.to_string())?;
            let fmt = match format.as_deref() {
                Some(f) => f.trim().to_ascii_lowercase(),
                None => match output
                    .as_deref()
                    .and_then(|p| p.extension())
                    .and_then(|e| e.to_str())
                    .map(str::to_ascii_lowercase)
                    .as_deref()
                {
                    Some("json") => "json".to_string(),
                    Some("yaml") | Some("yml") => "yaml".to_string(),
                    _ => match entry
                        .extension()
                        .and_then(|e| e.to_str())
                        .map(str::to_ascii_lowercase)
                        .as_deref()
                    {
                        Some("json") => "json".to_string(),
                        _ => "yaml".to_string(),
                    },
                },
            };
            let rendered = match fmt.as_str() {
                "json" => {
                    serde_json::to_string_pretty(&bundled)
                        .map_err(|e| format!("failed to serialize bundled JSON: {e}"))?
                        + "\n"
                }
                "yaml" | "yml" => serde_yaml::to_string(&bundled)
                    .map_err(|e| format!("failed to serialize bundled YAML: {e}"))?,
                other => {
                    return Err(format!(
                        "unsupported --format `{other}` (expected `yaml` or `json`)"
                    ));
                }
            };
            if let Some(out_path) = output {
                if let Some(parent) = out_path.parent() {
                    if !parent.as_os_str().is_empty() {
                        fs::create_dir_all(parent).map_err(|e| {
                            format!("failed to create directory `{}`: {e}", parent.display())
                        })?;
                    }
                }
                fs::write(&out_path, rendered)
                    .map_err(|e| format!("failed to write `{}`: {e}", out_path.display()))?;
                println!(
                    "Bundled `{}` -> `{}` ({fmt}).",
                    entry.display(),
                    out_path.display()
                );
            } else {
                print!("{rendered}");
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::Mock {
            spec,
            input,
            host,
            port,
            allow_outside_root,
            quiet,
        } => {
            let entry = input.or(spec).ok_or_else(|| {
                "missing input specification — pass `mock <spec> --port 0` or `mock -i <spec>`"
                    .to_string()
            })?;
            let load_opts = LoadOptions {
                allow_outside_root,
                ..LoadOptions::default()
            };
            let engine = MockEngine::from_path(&entry, &load_opts).map_err(|e| e.to_string())?;
            serve_blocking(engine, &host, port, quiet).map_err(|e| e.to_string())?;
            Ok(ExitCode::SUCCESS)
        }
        Command::Diff {
            old_spec,
            new_spec,
            format,
            allow_outside_root,
        } => {
            let load_opts = LoadOptions {
                allow_outside_root,
                ..LoadOptions::default()
            };
            let report = diff_paths(&old_spec, &new_spec, &load_opts).map_err(|e| e.to_string())?;
            match format.trim().to_ascii_lowercase().as_str() {
                "json" => {
                    let json = serde_json::to_string_pretty(&report)
                        .map_err(|e| format!("failed to serialize diff report: {e}"))?;
                    println!("{json}");
                }
                "sarif" => {
                    let sarif = report.to_sarif(&new_spec.to_string_lossy());
                    let json = serde_json::to_string_pretty(&sarif)
                        .map_err(|e| format!("failed to serialize SARIF diff report: {e}"))?;
                    println!("{json}");
                }
                "text" => {
                    print!("{}", report.format_text());
                }
                other => {
                    return Err(format!(
                        "unsupported --format `{other}` (expected `text`, `json`, or `sarif`)"
                    ));
                }
            }
            if report.has_breaking() {
                Ok(ExitCode::from(1))
            } else {
                Ok(ExitCode::SUCCESS)
            }
        }
        Command::Lint {
            spec,
            input,
            format,
            fail_severity,
            allow_outside_root,
        } => {
            let entry = input.or(spec).ok_or_else(|| {
                "missing input specification — pass `lint <spec>` or `lint -i <spec>`".to_string()
            })?;
            let threshold = LintSeverity::parse(&fail_severity).ok_or_else(|| {
                format!(
                    "unsupported --fail-severity `{fail_severity}` (expected `error`, `warning`, or `note`)"
                )
            })?;
            let load_opts = LoadOptions {
                allow_outside_root,
                ..LoadOptions::default()
            };
            let report = lint_path(&entry, &load_opts).map_err(|e| e.to_string())?;
            match format.trim().to_ascii_lowercase().as_str() {
                "json" => {
                    let json = serde_json::to_string_pretty(&report)
                        .map_err(|e| format!("failed to serialize lint report: {e}"))?;
                    println!("{json}");
                }
                "sarif" => {
                    let sarif = report.to_sarif();
                    let json = serde_json::to_string_pretty(&sarif)
                        .map_err(|e| format!("failed to serialize SARIF lint report: {e}"))?;
                    println!("{json}");
                }
                "text" => {
                    print!("{}", report.format_text());
                }
                other => {
                    return Err(format!(
                        "unsupported --format `{other}` (expected `text`, `json`, or `sarif`)"
                    ));
                }
            }
            if report.has_at_least(threshold) {
                Ok(ExitCode::from(1))
            } else {
                Ok(ExitCode::SUCCESS)
            }
        }
        Command::Validate {
            spec,
            input,
            allow_outside_root,
            recommend,
        } => {
            let input = input.or(spec).ok_or_else(|| {
                "missing input specification — pass `validate <spec>` or `validate -i <spec>`"
                    .to_string()
            })?;
            let load_opts = LoadOptions {
                allow_outside_root,
                ..LoadOptions::default()
            };
            let doc = load_spec_from_path(&input, &load_opts).map_err(|e| e.to_string())?;
            let report = validate(&doc);
            println!("Validating spec ({})", input.display());
            if !report.errors.is_empty() {
                println!("Errors:");
                for err in &report.errors {
                    println!("  - {err}");
                }
            }
            if !report.warnings.is_empty() {
                let heading = if recommend {
                    "Warnings / Recommendations:"
                } else {
                    "Warnings:"
                };
                println!("{heading}");
                for warn in &report.warnings {
                    println!("  - {warn}");
                }
            }
            if report.is_valid() {
                println!(
                    "No validation issues detected ({} warning(s)).",
                    report.warnings.len()
                );
                Ok(ExitCode::SUCCESS)
            } else {
                println!("Validation failed with {} error(s).", report.errors.len());
                Ok(ExitCode::from(1))
            }
        }
        Command::ValidateArazzo {
            workflow,
            input,
            format,
            allow_outside_root,
        } => {
            let path = input.or(workflow).ok_or_else(|| {
                "missing Arazzo workflow path (pass <WORKFLOW> or -i <WORKFLOW>)".to_string()
            })?;
            let load_opts = LoadOptions {
                allow_outside_root,
                ..LoadOptions::default()
            };
            let report = validate_arazzo_path(&path, &load_opts).map_err(|e| e.to_string())?;
            if format.eq_ignore_ascii_case("json") {
                let json = serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?;
                println!("{json}");
            } else {
                for w in &report.warnings {
                    eprintln!("warning: {w}");
                }
                if report.is_valid() {
                    println!(
                        "Valid Arazzo {} workflow `{}` ({} source(s), {} workflow(s), {} step(s), {} warning(s)).",
                        report.arazzo_version.as_deref().unwrap_or("1.0.0"),
                        path.display(),
                        report.sources_count,
                        report.workflows_count,
                        report.steps_count,
                        report.warnings.len(),
                    );
                } else {
                    eprintln!(
                        "Invalid Arazzo workflow `{}` ({} error(s), {} warning(s)):",
                        path.display(),
                        report.errors.len(),
                        report.warnings.len(),
                    );
                    for err in &report.errors {
                        eprintln!("  - {err}");
                    }
                }
            }
            if report.is_valid() {
                Ok(ExitCode::SUCCESS)
            } else {
                Ok(ExitCode::from(1))
            }
        }
        Command::Batch {
            config,
            generator_key,
            additional_properties,
            global_property,
            template_dir,
            skip_validate,
            allow_outside_root,
            dry_run,
        } => run_openapitools_batch(
            &config,
            &generator_key,
            &additional_properties,
            &global_property,
            template_dir.as_deref(),
            skip_validate,
            allow_outside_root,
            dry_run,
        ),
        Command::Generate {
            input,
            generator,
            output,
            package_name,
            additional_properties,
            global_property,
            config,
            openapitools,
            generator_key,
            template_dir,
            skip_validate,
            allow_outside_root,
            dry_run,
        } => {
            // 1. Explicit `--openapitools <path>` batch mode
            if let Some(ref ot_path) = openapitools {
                return run_openapitools_batch(
                    ot_path,
                    &generator_key,
                    &additional_properties,
                    &global_property,
                    template_dir.as_deref(),
                    skip_validate,
                    allow_outside_root,
                    dry_run,
                );
            }

            // 2. `-c openapitools.json` when no `-i`/`-g` passed and file contains `generator-cli`
            if input.is_none() && generator.is_none() {
                if let Some(ref cfg_path) = config {
                    if is_openapitools_batch_file(cfg_path) {
                        return run_openapitools_batch(
                            cfg_path,
                            &generator_key,
                            &additional_properties,
                            &global_property,
                            template_dir.as_deref(),
                            skip_validate,
                            allow_outside_root,
                            dry_run,
                        );
                    }
                } else {
                    // 3. Upstream drop-in default: `openapi-generator-rs generate` with no args reads `./openapitools.json`
                    let default_ot = PathBuf::from("openapitools.json");
                    if default_ot.is_file() {
                        return run_openapitools_batch(
                            &default_ot,
                            &generator_key,
                            &additional_properties,
                            &global_property,
                            template_dir.as_deref(),
                            skip_validate,
                            allow_outside_root,
                            dry_run,
                        );
                    }
                }
            }

            // Single-generator mode (optionally backed by `-c config.yaml|json`)
            let file_cfg = match config.as_deref() {
                Some(path) => Some(load_generator_config(path).map_err(|e| e.to_string())?),
                None => None,
            };

            let resolved_input = input
                .or_else(|| file_cfg.as_ref().and_then(|c| c.input_spec.clone()))
                .ok_or_else(|| {
                    "missing required `--input-spec` (`-i`) — pass `-i <spec>`, `-c <config>`, or provide `openapitools.json`"
                        .to_string()
                })?;
            let resolved_generator = generator
                .or_else(|| file_cfg.as_ref().and_then(|c| c.generator_name.clone()))
                .ok_or_else(|| {
                    "missing required `--generator-name` (`-g`) — pass `-g <target>` or set `generatorName` in config"
                        .to_string()
                })?;
            let resolved_output = output
                .or_else(|| file_cfg.as_ref().and_then(|c| c.output.clone()))
                .unwrap_or_else(|| PathBuf::from("."));

            let mut props = file_cfg
                .as_ref()
                .map(|c| c.additional_properties.clone())
                .unwrap_or_default();
            props.extend(parse_key_value_list(&additional_properties));

            let mut globals = file_cfg
                .as_ref()
                .map(|c| c.global_properties.clone())
                .unwrap_or_default();
            globals.extend(parse_key_value_list(&global_property));

            let resolved_pkg =
                package_name.or_else(|| file_cfg.as_ref().and_then(|c| c.package_name.clone()));
            let resolved_tpl =
                template_dir.or_else(|| file_cfg.as_ref().and_then(|c| c.template_dir.clone()));
            let resolved_skip = skip_validate
                || file_cfg
                    .as_ref()
                    .and_then(|c| c.skip_validate_spec)
                    .unwrap_or(false);
            let resolved_allow_outside = allow_outside_root
                || file_cfg
                    .as_ref()
                    .and_then(|c| c.allow_outside_root)
                    .unwrap_or(false);

            let job = GenerationJob {
                label: None,
                input: resolved_input,
                generator: resolved_generator,
                output: resolved_output,
                package_name: resolved_pkg,
                additional_properties: props,
                global_properties: globals,
                template_dir: resolved_tpl,
                skip_validate: resolved_skip,
                allow_outside_root: resolved_allow_outside,
                dry_run,
            };
            execute_job(&job)?;
            Ok(ExitCode::SUCCESS)
        }
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(code) => code,
        Err(msg) => {
            eprintln!("error: {msg}");
            ExitCode::from(1)
        }
    }
}

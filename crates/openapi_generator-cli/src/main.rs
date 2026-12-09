#![forbid(unsafe_code)]

use clap::{Parser, Subcommand};
use openapi_generator_core::{
    generate, load_spec_from_path, parse_spec, validate, GeneratorOptions, LoadOptions, Target,
};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::ExitCode;

#[derive(Debug, Parser)]
#[command(
    name = "openapi-generator-rs",
    version,
    about = "Single-binary multi-language OpenAPI 3.0/3.1 client and model generator written in Rust."
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Generate client SDK files from an OpenAPI 3.0 / 3.1 specification.
    Generate {
        /// Path to the OpenAPI specification file (YAML or JSON).
        #[arg(short = 'i', long = "input-spec")]
        input: PathBuf,

        /// Generator to use (`typescript-fetch`, `typescript-axios`, `python`, `go`, `rust`).
        #[arg(short = 'g', long = "generator-name")]
        generator: String,

        /// Output directory where generated files will be written.
        #[arg(short = 'o', long = "output")]
        output: PathBuf,

        /// Override the generated package name (Python / Go / Rust).
        #[arg(long = "package-name")]
        package_name: Option<String>,

        /// Additional generator properties (`key=value`, comma-separated or repeatable).
        #[arg(short = 'p', long = "additional-properties")]
        additional_properties: Vec<String>,

        /// Path to a JSON or YAML configuration file of additional properties.
        #[arg(short = 'c', long = "config")]
        config: Option<PathBuf>,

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

    /// List available generators.
    List {
        /// Only output generator names (one per line).
        #[arg(short = 's', long = "short")]
        short: bool,
    },

    /// Validate an OpenAPI 3.0 / 3.1 specification.
    Validate {
        /// Path to the OpenAPI specification file (YAML or JSON).
        #[arg(short = 'i', long = "input-spec")]
        input: PathBuf,

        /// Allow relative `$ref` files outside the entry specification's directory.
        #[arg(long = "allow-outside-root")]
        allow_outside_root: bool,

        /// Compatibility flag (prints recommendations/warnings).
        #[arg(long)]
        recommend: bool,
    },

    /// Print version and upstream compatibility information.
    Version,
}

fn parse_additional_props(
    raw_items: &[String],
    config_path: Option<&Path>,
) -> Result<BTreeMap<String, String>, String> {
    let mut map = BTreeMap::new();
    if let Some(path) = config_path {
        let text = fs::read_to_string(path)
            .map_err(|e| format!("failed to read config `{}`: {e}", path.display()))?;
        let val = parse_spec(&text)
            .map_err(|e| format!("failed to parse config `{}`: {e}", path.display()))?;
        if let Some(obj) = val.as_object() {
            for (k, v) in obj {
                let s = match v {
                    serde_json::Value::String(s) => s.clone(),
                    other => other.to_string(),
                };
                map.insert(k.clone(), s);
            }
        } else {
            return Err(format!(
                "config file `{}` must contain a JSON/YAML object",
                path.display()
            ));
        }
    }
    for entry in raw_items {
        for pair in entry.split(',') {
            let trimmed = pair.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some((k, v)) = trimmed.split_once('=') {
                map.insert(k.trim().to_string(), v.trim().to_string());
            } else {
                map.insert(trimmed.to_string(), "true".to_string());
            }
        }
    }
    Ok(map)
}

fn safe_join(base: &Path, rel: &str) -> Result<PathBuf, String> {
    let rel_path = Path::new(rel);
    for comp in rel_path.components() {
        if !matches!(comp, Component::Normal(_)) {
            return Err(format!("refusing to write unsafe relative path `{rel}`"));
        }
    }
    Ok(base.join(rel_path))
}

fn run(cli: Cli) -> Result<ExitCode, String> {
    match cli.command {
        Command::List { short } => {
            if short {
                for t in Target::ALL {
                    println!("{}", t.name());
                }
            } else {
                println!("Available client generators:");
                for t in Target::ALL {
                    println!("  - {:<18} {}", t.name(), t.description());
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::Version => {
            println!(
                "openapi-generator-rs {} (OpenAPI 3.0/3.1; targets: typescript-fetch, typescript-axios, python, go, rust)",
                env!("CARGO_PKG_VERSION")
            );
            Ok(ExitCode::SUCCESS)
        }
        Command::Validate {
            input,
            allow_outside_root,
            recommend,
        } => {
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
        Command::Generate {
            input,
            generator,
            output,
            package_name,
            additional_properties,
            config,
            skip_validate,
            allow_outside_root,
            dry_run,
        } => {
            let target = Target::from_name(&generator).map_err(|e| e.to_string())?;
            let load_opts = LoadOptions {
                allow_outside_root,
                ..LoadOptions::default()
            };
            let doc = load_spec_from_path(&input, &load_opts).map_err(|e| e.to_string())?;
            if !skip_validate {
                let report = validate(&doc);
                if !report.is_valid() {
                    let mut msg = format!(
                        "specification `{}` failed validation ({} error(s)):",
                        input.display(),
                        report.errors.len()
                    );
                    for err in &report.errors {
                        msg.push_str(&format!("\n  - {err}"));
                    }
                    return Err(msg);
                }
            }
            let props = parse_additional_props(&additional_properties, config.as_deref())?;
            let opts = GeneratorOptions {
                package_name,
                additional_properties: props,
            };
            let sdk = generate(&doc, target, &opts).map_err(|e| e.to_string())?;

            if dry_run {
                for rel in sdk.files.keys() {
                    println!("{rel}");
                }
            } else {
                fs::create_dir_all(&output).map_err(|e| {
                    format!(
                        "failed to create output directory `{}`: {e}",
                        output.display()
                    )
                })?;
                for (rel, content) in &sdk.files {
                    let dest = safe_join(&output, rel)?;
                    if let Some(parent) = dest.parent() {
                        fs::create_dir_all(parent).map_err(|e| {
                            format!("failed to create directory `{}`: {e}", parent.display())
                        })?;
                    }
                    fs::write(&dest, content)
                        .map_err(|e| format!("failed to write `{}`: {e}", dest.display()))?;
                }
            }

            for w in &sdk.warnings {
                eprintln!("warning: {w}");
            }
            println!(
                "Generated {} files ({} models, {} operations) for `{}` into {}",
                sdk.files.len(),
                sdk.models.len(),
                sdk.operations.len(),
                sdk.target,
                output.display()
            );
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

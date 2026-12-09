#![forbid(unsafe_code)]

use clap::Parser;

#[derive(Debug, Parser)]
#[command(
    name = "openapi-generator-rs",
    version,
    about = "Single-binary multi-language OpenAPI 3.0/3.1 client and model generator written in Rust."
)]
struct Cli {
    /// Print target upstream compatibility info
    #[arg(long)]
    info: bool,
}

fn main() {
    let cli = Cli::parse();
    if cli.info {
        println!("openapi-generator-rs targeting compatibility with OpenAPITools/openapi-generator (Java/JVM)");
    } else {
        println!("openapi-generator-rs v0.1.0 — run `cargo run -p openapi_generator-parity -- verify` for the differential parity harness.");
    }
}

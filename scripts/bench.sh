#!/usr/bin/env bash
set -euo pipefail

cargo build --release -p openapi_generator-cli -p openapi_generator-parity
BIN="./target/release/openapi-generator-rs"

echo "==> Benchmarking $BIN on parity fixtures"
"$BIN" version
cargo run --release -p openapi_generator-parity -- bench "$@"

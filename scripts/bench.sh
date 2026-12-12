#!/usr/bin/env bash
set -euo pipefail

cargo build --locked --release -p openapi_generator-cli -p openapi_generator-parity
BIN="${CARGO_TARGET_DIR:-target}/release/openapi-generator-rs"

echo "==> Benchmarking $BIN on parity fixtures"
"$BIN" version
"${CARGO_TARGET_DIR:-target}/release/openapi_generator-parity" bench "$@"

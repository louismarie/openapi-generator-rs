#!/usr/bin/env bash
set -euo pipefail

if ! command -v tsc >/dev/null 2>&1 && [ ! -x "./oracle/node_modules/.bin/tsc" ]; then
  echo "==> Installing TypeScript compiler into gitignored oracle/node_modules"
  mkdir -p oracle
  npm --prefix oracle install --no-save typescript
fi

echo "==> [1/5] cargo fmt --check"
cargo fmt --all -- --check

echo "==> [2/5] cargo clippy (strict)"
cargo clippy --workspace --all-targets -- -D warnings

echo "==> [3/5] cargo test --workspace (unit + CLI + proptest stability)"
cargo test --workspace

echo "==> [4/5] differential parity harness (72 fixtures x 26 targets = 1,872 cells + compilers + 21/21 live HTTP/MCP/CLI/STDIO, client<->server & built-in mock SDK tests)"
cargo run -p openapi_generator-parity -- verify --strict "$@"

echo "==> [5/5] release binary check"
cargo build --release -p openapi_generator-cli

echo "ALL GATES PASSED."

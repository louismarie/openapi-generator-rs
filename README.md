# openapi-generator-rs — OpenAPI client SDK and server generator in Rust

[![CI and parity checks](https://github.com/louismarie/openapi-generator-rs/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/louismarie/openapi-generator-rs/actions/workflows/ci.yml) · [CLI reference](REFERENCE.md) · [Compatibility report](PARITY.md) · [MIT license](LICENSE)

Generate API clients and server stubs from Swagger 2.0 and OpenAPI 3.0 or 3.1 documents. Start with a TypeScript Fetch client, then check breaking changes or generate another target from the same spec.

**Generate a TypeScript client for 1,000 endpoints in 8.67 ms** on a GitHub Actions runner. Median of nine runs with the release binary.

[![OpenAPI to TypeScript Fetch benchmark. 10 endpoints in 0.97 ms, 100 endpoints in 1.63 ms, 1,000 endpoints in 8.67 ms.](benchmarks/latency.svg)](benchmarks/samples.json)

## Generate a Petstore client

With stable Rust and Cargo installed, run these commands in a POSIX shell.

```sh
git clone https://github.com/louismarie/openapi-generator-rs.git
cd openapi-generator-rs
cargo build --locked --release --bin openapi-generator-rs
./target/release/openapi-generator-rs generate -i parity/fixtures/01_petstore_crud.yaml -g typescript-fetch -o target/petstore
```

Inspect the generated TypeScript files in `target/petstore`. Run `./target/release/openapi-generator-rs list` to see the other targets.

[Test inputs](parity/fixtures/) · [More commands and examples](REFERENCE.md)

## Performance benchmark

Each synthetic GET endpoint has a unique path and a simple success response. The check finds every path in the generated TypeScript. Compilation and network calls are excluded.

| Input | Median | Min–max |
|:---|---:|---:|
| 10 endpoints | 0.97 ms | 0.91–1.40 ms |
| 100 endpoints | 1.63 ms | 1.59–1.71 ms |
| 1,000 endpoints | 8.67 ms | 8.59–9.01 ms |

[GitHub Actions run](https://github.com/louismarie/openapi-generator-rs/actions/runs/49000207381) · [Raw timings](benchmarks/samples.json) · [Benchmark script](scripts/benchmark.py) · [Source at measurement](https://github.com/louismarie/openapi-generator-rs/tree/b86f744f497bbfd50d8d06a1abfd75adea278302)

Measured on 2026-12-12 with Intel(R) Xeon(R) 6975P-C, Linux x86_64 and Rust 1.100.1. Each size gets one warm-up and nine timed processes. Elapsed time includes CLI startup, file I/O and output. Compilation, input generation and result checks happen outside the timer. Runner load and filesystem caching can affect results.

To repeat after building, use Python 3.9+ or [run the workflow](https://github.com/louismarie/openapi-generator-rs/actions/workflows/benchmark.yml).

```sh
python3 scripts/benchmark.py
```

The script saves `samples.json` and `latency.svg` under `target/benchmark/`.

## Compatibility and limits

The matrix covers 72 specifications across 26 targets, or 1,872 combinations. Compiler and runtime checks vary by target. Custom Java templates and third-party generators require separate migration tests.

[Browse test cases](parity/manifest.json) · [Read the results](PARITY.md) · [Verification script](scripts/verify-parity.sh)

This independent project has no affiliation with the upstream developers or trademark owners.

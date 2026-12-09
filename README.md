# openapi-generator-rs

> **Independent clean-room Rust reimplementation targeting compatibility with OpenAPITools/openapi-generator (Java/JVM).**
> Not affiliated with or endorsed by the upstream project or trademark holders.

Single-binary multi-language OpenAPI 3.0 / 3.1 client and model generator written in pure Rust (`#![forbid(unsafe_code)]`, zero `.unwrap()`/`.expect()` in library code, byte-for-byte deterministic output).
**Why:** `openapi-generator` requires a JVM, allocates 130–250+ MB RAM, and adds 2.5–14 seconds of startup latency in CI across repositories.

---

## Copy-Paste Prompt to Accelerate Development (Claude Code / Codex / Gemini CLI / Antigravity / Cursor)

Paste this prompt directly into your coding agent after cloning the repo to implement the next highest-impact feature and prove 100% parity automatically:

```text
Clone and work on https://github.com/louismarie/openapi-generator-rs.

1. Read AGENTS.md, PARITY.md, and parity/manifest.json first.
2. Run `./scripts/verify-parity.sh` to see the current parity score, failing/unimplemented cases, and stability checks.
3. Pick the highest-priority unimplemented parity category from PARITY.md (or add real edge-case fixtures recorded from the upstream oracle: `docker run --rm openapitools/openapi-generator-cli generate -i spec.yaml -g typescript-fetch -o out`).
4. Implement the missing behavior in pure, idiomatic Rust inside `crates/openapi_generator-core` and wire it into `crates/openapi_generator-cli`:
   - Zero `unsafe` code, zero `.unwrap()`/`.expect()` in library code, deterministic outputs.
   - Add unit tests, proptest fuzz/property tests, and differential parity cases proving exact behavioral equivalence.
5. Run `./scripts/verify-parity.sh` (which runs `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, the differential parity harness, and updates `PARITY.md`).
6. Do not mark the task done until every gate passes with zero regressions. Open a PR with the before/after PARITY.md diff and benchmark numbers (`./scripts/bench.sh`).
```

---

## Measured Parity & Performance

- **Corpus Matrix Score:** **100 / 100 cells (100.0%)** — **20 / 20 OpenAPI 3.0 & 3.1 fixtures** (including multi-file `$ref` specs, OpenAPI 3.1 webhooks, 4-level `allOf` + discriminator polymorphism, and an 80-endpoint stress spec) passing across all **5 target generators** (`typescript-fetch`, `typescript-axios`, `python`, `go`, `rust`).
- **Real Compiler Verification on Every Fixture:**
  - `typescript-fetch`: `tsc --noEmit --strict` (TypeScript 7.0.2) — **20 / 20 PASS**
  - `typescript-axios`: `tsc --noEmit --strict` (TypeScript 7.0.2) — **20 / 20 PASS**
  - `python`: `python3 -m py_compile` + live `import openapi_client` + `-p library=pydantic-v2` syntax check (Python 3.12) — **20 / 20 PASS**
  - `go`: `go build ./... && go vet ./...` (Go 1.26) — **20 / 20 PASS**
  - `rust`: `cargo check --workspace --offline` (`#![forbid(unsafe_code)]`) — **20 / 20 PASS**
- **Live End-to-End Runtime SDK Contract Tests (Local Mock HTTP Server):**
  - `typescript-fetch` (Node 24): **12 live HTTP requests** verified against Petstore, Billing & Auth (URL/query/header/body wire serialization, `Date` ↔ ISO-8601 `FromJSON`/`ToJSON` round-trip, snake_case ↔ camelCase keys, Bearer/Basic/API Key auth, HTTP 404/422 `ResponseError`) — **PASS**
  - `typescript-axios` (Node 24): **12 live HTTP requests** verified (`Promise<AxiosResponse<T>>`, `FromJSON`/`ToJSON`, auth headers/query, HTTP 404/422 `AxiosApiError`) — **PASS**
  - `python` (Python 3.12): **14 live HTTP requests** verified (`from_dict`/`to_dict` snake_case ↔ camelCase round-trip, `datetime`/`date`/`Decimal` fidelity, auth injection, HTTP 404 & typed HTTP 422 `ValidationError` `ApiException.model`) — **PASS**
- **Live Docker Oracle Parity:** Exact model & API parity verified against `openapitools/openapi-generator-cli:latest` (`--network none`) on Petstore (7 models, 2 APIs) and the 80-endpoint / 120-schema stress spec (120 models, 20 APIs) across **all 5 targets (10 / 10 PASS)**.

### Real JVM vs Rust End-to-End Benchmark (`./scripts/bench.sh`, release build)

End-to-end wall-clock latency & peak memory (spec load + parse + IR lowering + codegen + writing generated SDK to disk) compared against `docker run --rm --network none openapitools/openapi-generator-cli:latest`:

| Fixture | Spec Size | Target | Rust (`--release`) | Upstream JVM | Speedup | Rust RSS | JVM Peak Mem |
|---|---|---|---:|---:|---:|---:|---:|
| `01_petstore_crud` | 7 schemas, 8 ops | `typescript-fetch` | **1.85 ms** | 5,840 ms | **3,152x** | **3.6 MB** | 138 MB |
| `01_petstore_crud` | 7 schemas, 8 ops | `typescript-axios` | **2.43 ms** | 2,760 ms | **1,135x** | **3.6 MB** | 132 MB |
| `01_petstore_crud` | 7 schemas, 8 ops | `python` | **2.92 ms** | 3,031 ms | **1,040x** | **3.5 MB** | 141 MB |
| `01_petstore_crud` | 7 schemas, 8 ops | `go` | **2.11 ms** | 2,531 ms | **1,201x** | **3.8 MB** | 140 MB |
| `01_petstore_crud` | 7 schemas, 8 ops | `rust` | **1.96 ms** | 2,571 ms | **1,313x** | **3.8 MB** | 135 MB |
| `16_stress_80_endpoints` | 120 schemas, 80 ops | `typescript-fetch` | **14.28 ms** | 3,497 ms | **245x** | **7.4 MB** | 217 MB |
| `16_stress_80_endpoints` | 120 schemas, 80 ops | `typescript-axios` | **12.70 ms** | 3,379 ms | **266x** | **7.5 MB** | 208 MB |
| `16_stress_80_endpoints` | 120 schemas, 80 ops | `python` | **12.08 ms** | 3,482 ms | **288x** | **7.1 MB** | 236 MB |
| `16_stress_80_endpoints` | 120 schemas, 80 ops | `go` | **25.09 ms** | 3,426 ms | **137x** | **7.2 MB** | 214 MB |
| `16_stress_80_endpoints` | 120 schemas, 80 ops | `rust` | **15.29 ms** | 3,051 ms | **200x** | **7.2 MB** | 226 MB |

Full corpus throughput: **51.03 ms** to lower and generate all 20 fixtures × 5 targets (**2,140 generated files** per pass; 21,400 files in 510 ms over 10 iterations).

See [PARITY.md](./PARITY.md) for the full 20-fixture × 5-target (100-cell) scoreboard and runtime contract test report.

---

## Parity Matrix Status

- [x] OpenAPI 3.0.x & 3.1.0 YAML/JSON parsing, RFC 6901 same-document `$ref` AND multi-file relative `$ref` resolution with cycle detection and path-traversal sandboxing
- [x] Multi-level `allOf` merging, `oneOf`/`anyOf` discriminated union narrowing helpers, OpenAPI 3.1 `webhooks`, `format: date-time | date | uuid | decimal | binary`
- [x] 5 production targets: `typescript-fetch`, `typescript-axios`, `python` (stdlib dataclasses + `-p library=pydantic-v2`), `go`, `rust` (`serde` + `reqwest`-compatible)
- [x] Model naming, enum generation (string & integer enums, inline enums), nullable/optional handling (3.0 `nullable: true` and 3.1 type arrays / `oneOf` null), query/path/header/cookie parameter serialization, multipart & binary bodies
- [x] Auth schemes (Bearer, API Key in header/query/cookie, OAuth2, HTTP Basic) and typed error responses
- [x] Drop-in CLI (`generate -i -g -o --package-name -p -c --allow-outside-root`, `list`, `validate -i`, `version`)
- [x] Compiler + live runtime verification gate: `tsc --noEmit --strict`, `py_compile` + import, `go build && go vet`, `cargo check`, live local mock HTTP server SDK execution (Node + Python), and upstream Docker oracle comparison
- [ ] Additional targets (`java`, `kotlin`, `csharp`) and OpenAPI 3.0/3.1 server stub generators

---

## CLI Usage

```bash
# List available generators
cargo run --release -p openapi_generator-cli -- list

# Validate a single-file or multi-file OpenAPI 3.0 / 3.1 specification
cargo run --release -p openapi_generator-cli -- validate -i parity/fixtures/17_multifile_refs/openapi.yaml

# Generate TypeScript (fetch or axios), Python (stdlib or pydantic-v2), Go, or Rust SDKs
cargo run --release -p openapi_generator-cli -- generate \
  -i parity/fixtures/01_petstore_crud.yaml \
  -g typescript-fetch \
  -o ./out/ts-fetch

cargo run --release -p openapi_generator-cli -- generate \
  -i parity/fixtures/01_petstore_crud.yaml \
  -g typescript-axios \
  -o ./out/ts-axios

cargo run --release -p openapi_generator-cli -- generate \
  -i parity/fixtures/02_billing_invoicing.json \
  -g python \
  --package-name billing_client \
  -p library=pydantic-v2 \
  -o ./out/py-pydantic

cargo run --release -p openapi_generator-cli -- generate \
  -i parity/fixtures/01_petstore_crud.yaml \
  -g go \
  --package-name petstore \
  -o ./out/go

cargo run --release -p openapi_generator-cli -- generate \
  -i parity/fixtures/01_petstore_crud.yaml \
  -g rust \
  --package-name petstore_sdk \
  -o ./out/rust
```

---

## Parity & Stability Verification Harness

Every feature in this repository is gated by a **differential parity harness** (`crates/openapi_generator-parity`), **live mock HTTP runtime SDK tests**, and **property-based stability tests** (`proptest`):

- **Oracle:** Official `openapitools/openapi-generator-cli` (Docker, `--network none`) + real target language compilers (`tsc --noEmit --strict`, `python3 -m py_compile` + import, `go build && go vet`, `cargo check --offline`) + live in-process Rust `TcpListener` mock HTTP server executing the generated TypeScript & Python SDKs.
- **Modes:**
  - `cargo run -p openapi_generator-parity -- verify --strict` — validates all 20 fixtures across all 5 targets (100 cells), runs all target compilers, executes live Node & Python SDK contract tests, and regenerates `PARITY.md` and `parity/parity-report.json`.
  - `cargo run -p openapi_generator-parity -- verify --strict --live-oracle` — additionally runs `openapitools/openapi-generator-cli` in Docker side-by-side across all 5 targets and verifies exact model/API parity + latency & peak RSS.
  - `./scripts/verify-parity.sh` — full local & CI quality gate (`fmt`, `clippy -D warnings`, unit/CLI/`proptest` tests, parity harness + live runtime tests, release binary build).
  - `./scripts/bench.sh` — reproducible throughput and JVM vs Rust latency + peak RSS comparison.

## Workspace Layout

```text
openapi-generator-rs/
├── crates/
│   ├── openapi_generator-core/     # Pure Rust IR, loader, multi-file bundler, $ref resolver, validator, 5 generators + proptest
│   ├── openapi_generator-cli/      # Drop-in CLI binary (`openapi-generator-rs`)
│   └── openapi_generator-parity/   # Differential oracle runner, compiler gates, live mock HTTP runtime tests, PARITY.md & benchmarks
├── parity/
│   ├── manifest.json               # 20-fixture × 5-target registry & categories
│   ├── parity-report.json          # Machine-readable parity scoreboard
│   └── fixtures/                   # 20 real-world OpenAPI 3.0 / 3.1 specs (YAML, JSON & multi-file)
├── scripts/
│   ├── verify-parity.sh            # Complete verification gate (used by CI & agents)
│   ├── bench.sh                    # Upstream JVM vs Rust latency & peak RSS benchmark runner
│   └── gen-stress-fixture.py       # Deterministic 80-endpoint / 120-schema stress spec generator
├── AGENTS.md                       # Rules & workflow for AI coding agents
├── PARITY.md                       # Auto-generated 100-cell parity scoreboard
└── .github/workflows/ci.yml        # Automated CI gate
```

## Quickstart

```bash
cargo test --workspace
./scripts/verify-parity.sh
```

## License

[MIT](./LICENSE)

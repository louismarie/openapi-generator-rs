# openapi-generator-rs

> **Independent clean-room Rust reimplementation targeting compatibility with OpenAPITools/openapi-generator (Java/JVM).**
> Not affiliated with or endorsed by the upstream project or trademark holders.

Single-binary multi-language OpenAPI 3.0 / 3.1 client and model generator written in pure Rust (`#![forbid(unsafe_code)]`, zero `.unwrap()`/`.expect()` in library code, byte-for-byte deterministic output).
**Why:** `openapi-generator` requires a JVM, allocates 130–240+ MB RAM, and adds 3–9+ seconds of startup latency in CI across repositories.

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

- **Corpus Matrix Score:** **120 / 120 cells (100.0%)** — **24 / 24 OpenAPI 3.0 & 3.1 fixtures** (including Stripe-style payments, GitHub-style REST, OAuth2 + cookie multi-security OR/AND, multi-file `$ref` specs, OpenAPI 3.1 webhooks, 4-level `allOf` + discriminator polymorphism, `openapitools.json` batch generation, and an 80-endpoint stress spec) passing across all **5 target generators** (`typescript-fetch`, `typescript-axios`, `python`, `go`, `rust`).
- **Real Compiler Verification on Every Fixture (24 / 24 PASS per target):**
  - `typescript-fetch`: `tsc --noEmit --strict` — **24 / 24 PASS**
  - `typescript-axios`: `tsc --noEmit --strict` — **24 / 24 PASS**
  - `python`: `python3 -m py_compile` + live `import openapi_client` + `-p library=pydantic-v2` syntax check — **24 / 24 PASS**
  - `go`: `go build ./... && go vet ./...` (Go 1.26) — **24 / 24 PASS**
  - `rust`: `cargo check --workspace --offline` under `RUSTFLAGS="-D warnings"` (`#![forbid(unsafe_code)]`, zero warnings) — **24 / 24 PASS**
- **Live Docker Oracle Parity (Models + APIs + Operations + Fields):** Exact parity verified against `openapitools/openapi-generator-cli:latest` (`--network none`) across **all 5 targets (10 / 10 PASS)**:
  - `01_petstore_crud`: **7 / 7 models, 2 / 2 APIs, 8 / 8 ops, 25 / 25 fields**
  - `16_stress_80_endpoints`: **120 / 120 models, 20 / 20 APIs, 80 / 80 ops, 520 / 520 fields**

### 5 / 5 Live End-to-End Runtime HTTP SDK Contract Tests

Every generated target language is compiled and executed end-to-end against an in-process Rust `TcpListener` mock HTTP server (**64 live HTTP requests verified across all 5 languages**):

| Target | Runtime Harness | Suites Verified | Live HTTP Requests | Contract Coverage | Status |
|---|---|---|---:|---|---|
| `typescript-fetch` | Node 24 (`tsc` CJS build) | Petstore + Billing + Auth | **12** | Query/path/header/body wire serialization, `Date` ↔ ISO-8601 `FromJSON`/`ToJSON`, Bearer/Basic/APIKey auth, HTTP 404/422 `ResponseError` | **PASS** |
| `typescript-axios` | Node 24 (`tsc` CJS build) | Petstore + Billing + Auth | **12** | `Promise<AxiosResponse<T>>`, `FromJSON`/`ToJSON`, auth headers/query/Basic, HTTP 404/422 `AxiosApiError` | **PASS** |
| `python` | Python 3.12 (`urllib`) | Petstore + Billing + Auth + Formats | **14** | `from_dict`/`to_dict` round-trip, `datetime`/`date`/`Decimal` fidelity, auth injection, HTTP 404 & typed HTTP 422 `ValidationError` `ApiException.model` | **PASS** |
| `go` | Go 1.26 (`go test` / `net/http`) | Petstore + Billing + Auth | **12** | Fluent `Api<Op>Request` builders, `time.Time` RFC3339, `ContextAccessToken`/`ContextAPIKeys`/`ContextBasicAuth`, `*GenericOpenAPIError` 404/422 | **PASS** |
| `rust` | `cargo test --offline` (`-D warnings`) | Petstore + Billing + Auth + Formats | **14** | Real `std::net::TcpStream` HTTP/1.1 `HttpTransport`, `serde` JSON wire keys, Bearer/Basic/APIKey auth, `ApiError::ResponseError` 404/422 JSON entities | **PASS** |

### Real JVM vs Rust End-to-End Benchmark (`./scripts/bench.sh`, release build)

End-to-end wall-clock latency & peak memory (spec load + parse + IR lowering + codegen + writing generated SDK to disk) compared against `docker run --rm --network none openapitools/openapi-generator-cli:latest`:

| Fixture | Spec Size | Target | Rust (`--release`) | Upstream JVM | Speedup | Rust RSS | JVM Peak Mem |
|---|---|---|---:|---:|---:|---:|---:|
| `01_petstore_crud` | 7 schemas, 8 ops | `typescript-fetch` | **2.53 ms** | 3,646 ms | **1,441x** | **3.8 MB** | 136 MB |
| `01_petstore_crud` | 7 schemas, 8 ops | `typescript-axios` | **2.26 ms** | 4,488 ms | **1,987x** | **3.9 MB** | 132 MB |
| `01_petstore_crud` | 7 schemas, 8 ops | `python` | **7.11 ms** | 9,213 ms | **1,296x** | **3.8 MB** | 141 MB |
| `01_petstore_crud` | 7 schemas, 8 ops | `go` | **8.89 ms** | 9,244 ms | **1,040x** | **3.6 MB** | 144 MB |
| `01_petstore_crud` | 7 schemas, 8 ops | `rust` | **1.95 ms** | 3,524 ms | **1,807x** | **3.8 MB** | 136 MB |
| `16_stress_80_endpoints` | 120 schemas, 80 ops | `typescript-fetch` | **16.03 ms** | 5,045 ms | **315x** | **7.5 MB** | 206 MB |
| `16_stress_80_endpoints` | 120 schemas, 80 ops | `typescript-axios` | **15.70 ms** | 8,066 ms | **514x** | **7.4 MB** | 197 MB |
| `16_stress_80_endpoints` | 120 schemas, 80 ops | `python` | **22.96 ms** | 6,708 ms | **292x** | **7.4 MB** | 241 MB |
| `16_stress_80_endpoints` | 120 schemas, 80 ops | `go` | **41.84 ms** | 5,254 ms | **126x** | **7.1 MB** | 213 MB |
| `16_stress_80_endpoints` | 120 schemas, 80 ops | `rust` | **42.53 ms** | 4,220 ms | **99x** | **7.4 MB** | 215 MB |

Full corpus throughput: **54.33 ms** to lower and generate all 24 fixtures × 5 targets (**2,533 generated files** per pass; 25,330 files in 543 ms over 10 iterations).

See [PARITY.md](./PARITY.md) for the full 24-fixture × 5-target (120-cell) scoreboard, 5/5 live HTTP runtime test report, and live Docker oracle diff table.

---

## Drop-In Migration from `openapi-generator-cli` / `openapitools.json`

Replace `openapi-generator-cli` (Java/npm/Docker) directly with the single `openapi-generator-rs` binary — no JVM required:

### 1. Existing `openapitools.json` Repositories (Zero Config Changes)

If your repo already has an `openapitools.json` (`generator-cli.generators.<name>`):

```bash
# Auto-detects ./openapitools.json and runs every configured generator
openapi-generator-rs generate

# Or point at an explicit openapitools.json and filter to one generator key
openapi-generator-rs generate --openapitools ./openapitools.json --generator-key ts-fetch

# Preview emitted files without writing to disk
openapi-generator-rs batch ./openapitools.json --dry-run
```

Example `openapitools.json`:

```json
{
  "$schema": "node_modules/@openapitools/openapi-generator-cli/config.schema.json",
  "generator-cli": {
    "version": "7.10.0",
    "generators": {
      "ts-fetch": {
        "generatorName": "typescript-fetch",
        "inputSpec": "./openapi.yaml",
        "output": "./sdk/ts-fetch",
        "templateDir": "./templates"
      },
      "python": {
        "generatorName": "python",
        "inputSpec": "./openapi.yaml",
        "output": "./sdk/python",
        "additionalProperties": {
          "packageName": "my_api_client",
          "library": "pydantic-v2"
        }
      },
      "rust": {
        "generatorName": "rust",
        "inputSpec": "./openapi.yaml",
        "output": "./sdk/rust",
        "packageName": "my_api_rs"
      }
    }
  }
}
```

### 2. Single-Target CLI Flags (Upstream-Compatible)

```bash
# List available generators
openapi-generator-rs list

# Validate a single-file or multi-file OpenAPI 3.0 / 3.1 specification
openapi-generator-rs validate -i parity/fixtures/17_multifile_refs/openapi.yaml

# Generate with -c config file, -p additional properties, --global-property, -t custom templates
openapi-generator-rs generate \
  -i openapi.yaml \
  -g python \
  -o ./out/py \
  -c ./generator-config.yaml \
  -p packageName=billing_client,library=pydantic-v2 \
  --global-property models,apis \
  -t ./custom-templates \
  --skip-validate-spec
```

### 3. Lightweight Custom Template Overrides (`-t <template_dir>`)

Drop any of these optional hook files into `-t ./templates` (supports `{{title}}`, `{{version}}`, `{{description}}`, `{{basePath}}`, `{{packageName}}`, `{{target}}`, `{{generatorVersion}}`, `{{modelCount}}`, `{{operationCount}}`):

- `license_header.txt` / `header.txt` / `license.mustache` — prepended as a language-native comment header to every generated source file
- `model_preamble.txt` / `model_preamble.mustache` — injected at the top of generated model files
- `api_preamble.txt` / `api_preamble.mustache` — injected at the top of generated API files
- `README.md` / `README.mustache` — custom generated SDK README
- `files/**` — extra template files rendered directly into the generated SDK directory

---

## Parity Matrix Status

- [x] OpenAPI 3.0.x & 3.1.0 YAML/JSON parsing, RFC 6901 same-document `$ref` AND multi-file relative `$ref` resolution with cycle detection and path-traversal sandboxing
- [x] Multi-level `allOf` merging, `oneOf`/`anyOf` discriminated union narrowing helpers, expandable `$ref` unions, OpenAPI 3.1 `webhooks`, `format: date-time | date | uuid | decimal | binary`
- [x] 5 production targets: `typescript-fetch`, `typescript-axios`, `python` (stdlib dataclasses + `-p library=pydantic-v2`), `go`, `rust` (`serde` + `reqwest`-compatible, zero warnings under `RUSTFLAGS="-D warnings"`)
- [x] Model naming, enum generation (string & integer enums, inline enums), nullable/optional handling (3.0 `nullable: true` and 3.1 type arrays / `oneOf` null), query/path/header/cookie parameter serialization (`explode=true|false`), `204`/`304` responses, multipart & binary bodies
- [x] Auth schemes (Bearer, API Key in header/query/cookie, OAuth2 authorizationCode/clientCredentials, HTTP Basic, multi-security OR/AND combinations) and typed error responses
- [x] Drop-in CLI & enterprise config: `openapitools.json` batch mode (`generate` / `batch`), `-c <config.yaml|json>`, `-p k1=v1,k2=v2`, `--global-property models,apis`, `-t <template_dir>` template overrides, `--skip-validate-spec`, `--dry-run`, `--allow-outside-root`
- [x] Compiler + 5/5 live HTTP runtime verification gate: `tsc --noEmit --strict`, `py_compile` + import, `go build && go vet`, `cargo check -D warnings`, live local mock HTTP server execution across all 5 targets (64 requests), and upstream Docker oracle diffing (models + APIs + ops + fields)
- [ ] Additional targets (`java`, `kotlin`, `csharp`) and OpenAPI 3.0/3.1 server stub generators

---

## Parity & Stability Verification Harness

Every feature in this repository is gated by a **differential parity harness** (`crates/openapi_generator-parity`), **5/5 live mock HTTP runtime SDK tests**, and **property-based stability tests** (`proptest`):

- **Oracle:** Official `openapitools/openapi-generator-cli` (Docker, `--network none`) + real target language compilers (`tsc --noEmit --strict`, `python3 -m py_compile` + import, `go build && go vet`, `cargo check --offline` with `-D warnings`) + live in-process Rust `TcpListener` mock HTTP server executing all 5 generated SDK languages.
- **Modes:**
  - `cargo run -p openapi_generator-parity -- verify --strict` — validates all 24 fixtures across all 5 targets (120 cells), runs all target compilers, verifies `openapitools.json` batch mode, executes all 5/5 live HTTP runtime SDK contract tests, and regenerates `PARITY.md` and `parity/parity-report.json`.
  - `cargo run -p openapi_generator-parity -- verify --strict --live-oracle` — additionally runs `openapitools/openapi-generator-cli` in Docker side-by-side across all 5 targets and verifies exact model, API, operation, and model-field parity + latency & peak RSS.
  - `./scripts/verify-parity.sh` — full local & CI quality gate (`fmt`, `clippy -D warnings`, unit/CLI/`proptest` tests, parity harness + 5/5 live runtime tests, release binary build).
  - `./scripts/bench.sh` — reproducible throughput and JVM vs Rust latency + peak RSS comparison.

## Workspace Layout

```text
openapi-generator-rs/
├── crates/
│   ├── openapi_generator-core/     # Pure Rust IR, loader, multi-file bundler, $ref resolver, validator, config/templates, 5 generators + proptest
│   ├── openapi_generator-cli/      # Drop-in CLI binary (`openapi-generator-rs`, `openapitools.json` batch, `-c`, `-p`, `--global-property`, `-t`)
│   └── openapi_generator-parity/   # Differential oracle runner, compiler gates, 5/5 live HTTP runtime tests, PARITY.md & benchmarks
├── parity/
│   ├── manifest.json               # 24-fixture × 5-target (120-cell) registry & categories
│   ├── parity-report.json          # Machine-readable parity scoreboard
│   └── fixtures/                   # 24 real-world OpenAPI 3.0 / 3.1 specs (YAML, JSON, multi-file & openapitools.json batch)
├── scripts/
│   ├── verify-parity.sh            # Complete verification gate (used by CI & agents)
│   ├── bench.sh                    # Upstream JVM vs Rust latency & peak RSS benchmark runner
│   └── gen-stress-fixture.py       # Deterministic 80-endpoint / 120-schema stress spec generator
├── AGENTS.md                       # Rules & workflow for AI coding agents
├── PARITY.md                       # Auto-generated 120-cell parity scoreboard
└── .github/workflows/
    ├── ci.yml                      # Automated CI gate (RUSTFLAGS="-D warnings", 120 cells, 5/5 live HTTP tests)
    └── release.yml                 # Cross-platform release binaries (Linux, macOS, Windows + SHA256SUMS)
```

## Quickstart

```bash
cargo test --workspace
./scripts/verify-parity.sh
```

## License

[MIT](./LICENSE)

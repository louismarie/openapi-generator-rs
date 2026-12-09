# openapi-generator-rs

> **Independent clean-room Rust reimplementation targeting compatibility with OpenAPITools/openapi-generator (Java/JVM).**
> Not affiliated with or endorsed by the upstream project or trademark holders.

Single-binary multi-language OpenAPI 3.0 / 3.1 client and model generator written in pure Rust (`#![forbid(unsafe_code)]`, zero `.unwrap()`/`.expect()` in library code, byte-for-byte deterministic output).
**Why:** `openapi-generator` requires a JVM, allocates 1+ GB RAM, and adds 4–6 seconds of startup latency in CI across repositories.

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

- **Corpus Matrix Score:** **48 / 48 cells (100.0%)** — **16 / 16 OpenAPI 3.0 & 3.1 fixtures** passing across all 3 target generators (`typescript-fetch`, `python`, `go`).
- **Real Compiler Verification on Every Fixture:**
  - `typescript-fetch`: `tsc --noEmit --strict` (TypeScript 7.0.2) — **16 / 16 PASS**
  - `python`: `python3 -m py_compile` + live `import openapi_client` (Python 3.12) — **16 / 16 PASS**
  - `go`: `go build ./... && go vet ./...` (Go 1.26) — **16 / 16 PASS**
- **Live Docker Oracle Parity:** Exact model & API parity verified against `openapitools/openapi-generator-cli:latest` (`--network none`) on Petstore (7 models, 2 APIs) and the 80-endpoint / 120-schema stress spec (120 models, 20 APIs) across all 3 languages.

### Real JVM vs Rust End-to-End Benchmark (`./scripts/bench.sh`, release build)

End-to-end wall-clock latency (spec parse + IR lowering + codegen + writing generated SDK to disk) compared against `docker run --rm --network none openapitools/openapi-generator-cli:latest`:

| Fixture | Spec Size | Target | Rust (`--release`) | Upstream JVM | Speedup |
|---|---|---|---:|---:|---:|
| `01_petstore_crud` | 7 schemas, 8 ops | `typescript-fetch` | **2.55 ms** | 5,281 ms | **2,067x** |
| `01_petstore_crud` | 7 schemas, 8 ops | `python` | **2.98 ms** | 4,164 ms | **1,400x** |
| `01_petstore_crud` | 7 schemas, 8 ops | `go` | **1.81 ms** | 4,328 ms | **2,389x** |
| `16_stress_80_endpoints` | 120 schemas, 80 ops | `typescript-fetch` | **19.64 ms** | 5,686 ms | **290x** |
| `16_stress_80_endpoints` | 120 schemas, 80 ops | `python` | **17.77 ms** | 6,146 ms | **346x** |
| `16_stress_80_endpoints` | 120 schemas, 80 ops | `go` | **14.94 ms** | 5,515 ms | **369x** |

Full corpus throughput: **38.27 ms** to parse, lower, and generate all 16 fixtures × 3 languages (**1,087 generated files** per pass; 21,740 files in 765 ms over 20 iterations).

See [PARITY.md](./PARITY.md) for the full 16-fixture × 3-target scoreboard.

---

## Parity Matrix Status

- [x] OpenAPI 3.0.x & 3.1.0 YAML/JSON parsing, RFC 6901 same-document `$ref` resolution with cycle detection, `allOf`/`oneOf`/`anyOf`, discriminators
- [x] Target generators: `typescript-fetch`, `python`, `go`
- [x] Model naming, enum generation (string & integer enums, inline enums), nullable/optional handling (3.0 `nullable: true` and 3.1 type arrays / `oneOf` null), query/path/header/cookie parameter serialization, multipart & binary bodies
- [x] Auth schemes (Bearer, API Key in header/query/cookie, OAuth2, HTTP Basic) and typed error responses
- [x] Drop-in CLI (`generate -i -g -o --package-name -p -c`, `list`, `validate -i`, `version`)
- [x] Validation gate: generated SDKs compile/type-check in each target language (`tsc --noEmit --strict`, `python3 -m py_compile` + import, `go build` + `go vet`) and match upstream Docker oracle contracts
- [ ] Additional targets (`typescript-axios`, `rust`) and external multi-file `$ref` loading

---

## CLI Usage

```bash
# List available generators
cargo run --release -p openapi_generator-cli -- list

# Validate an OpenAPI 3.0 / 3.1 specification (YAML or JSON)
cargo run --release -p openapi_generator-cli -- validate -i parity/fixtures/01_petstore_crud.yaml

# Generate a TypeScript (fetch), Python, or Go client SDK
cargo run --release -p openapi_generator-cli -- generate \
  -i parity/fixtures/01_petstore_crud.yaml \
  -g typescript-fetch \
  -o ./out/ts

cargo run --release -p openapi_generator-cli -- generate \
  -i parity/fixtures/01_petstore_crud.yaml \
  -g python \
  --package-name petstore_client \
  -o ./out/py

cargo run --release -p openapi_generator-cli -- generate \
  -i parity/fixtures/01_petstore_crud.yaml \
  -g go \
  --package-name petstore \
  -o ./out/go
```

---

## Parity & Stability Verification Harness

Every feature in this repository is gated by a **differential parity harness** (`crates/openapi_generator-parity`) and **property-based stability tests** (`proptest`):

- **Oracle:** Official `openapitools/openapi-generator-cli` (Docker, `--network none`) + real target language compilers (`tsc --noEmit --strict`, `python3 -m py_compile` + import, `go build` + `go vet`)
- **Modes:**
  - `cargo run -p openapi_generator-parity -- verify --strict` — validates all 16 fixtures across all 3 targets, runs target compilers, and regenerates `PARITY.md` and `parity/parity-report.json`.
  - `cargo run -p openapi_generator-parity -- verify --strict --live-oracle` — additionally runs `openapitools/openapi-generator-cli` in Docker side-by-side and verifies exact model/API parity + wall-clock speedup.
  - `./scripts/verify-parity.sh` — full local & CI quality gate (`fmt`, `clippy -D warnings`, unit/CLI/`proptest` tests, parity harness, release binary build).
  - `./scripts/bench.sh` — reproducible throughput and JVM vs Rust latency comparison.

## Workspace Layout

```text
openapi-generator-rs/
├── crates/
│   ├── openapi_generator-core/     # Pure Rust IR, loader, $ref resolver, validator, TS/Python/Go codegen + proptest
│   ├── openapi_generator-cli/      # Drop-in CLI binary (`openapi-generator-rs`)
│   └── openapi_generator-parity/   # Differential oracle runner, compiler gates, PARITY.md generator, benchmarks
├── parity/
│   ├── manifest.json               # 16-fixture registry & categories
│   ├── parity-report.json          # Machine-readable parity scoreboard
│   └── fixtures/                   # 16 real-world OpenAPI 3.0 / 3.1 specs (YAML & JSON)
├── scripts/
│   ├── verify-parity.sh            # Complete verification gate (used by CI & agents)
│   ├── bench.sh                    # Upstream JVM vs Rust benchmark runner
│   └── gen-stress-fixture.py       # Deterministic 80-endpoint / 120-schema stress spec generator
├── AGENTS.md                       # Rules & workflow for AI coding agents
├── PARITY.md                       # Auto-generated parity scoreboard
└── .github/workflows/ci.yml        # Automated CI gate
```

## Quickstart

```bash
cargo test --workspace
./scripts/verify-parity.sh
```

## License

[MIT](./LICENSE)

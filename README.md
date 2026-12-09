# openapi-generator-rs

> **Independent clean-room Rust reimplementation targeting compatibility with OpenAPITools/openapi-generator (Java/JVM).**
> Not affiliated with or endorsed by the upstream project or trademark holders.

Single-binary multi-language **Swagger 2.0 + OpenAPI 3.0 / 3.1** client SDK & server stub generator written in pure Rust (`#![forbid(unsafe_code)]`, zero `.unwrap()`/`.expect()` in library code, byte-for-byte deterministic output).
**Why:** `openapi-generator` requires a JVM, allocates 130–930+ MB RAM, and adds 3–9+ seconds of startup latency in CI across repositories.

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

- **Corpus Matrix Score:** **350 / 350 cells (100.0%)** — **35 / 35 Swagger 2.0 + OpenAPI 3.0 & 3.1 fixtures** (including transparent Swagger 2.0 specs, Kubernetes CRDs with `x-kubernetes-preserve-unknown-fields` & merge/json patches, GraphQL REST bridge with NDJSON/SSE streaming, Stripe-style payments, GitHub-style REST, OAuth2 + cookie multi-security, multi-file `$ref` specs, OpenAPI 3.1 webhooks, 4-level `allOf` + discriminator polymorphism, `openapitools.json` batch generation, a 200-endpoint / 250-schema enterprise stress spec, **and 5 adversarial torture fixtures** covering hostile keywords/leading-digit identifiers, path-traversal confinement, circular `$ref` chains & diamond `allOf`, empty `paths`/`components` + `204`/`text/plain`, and Swagger 2.0 `basePath: "/"` / `collectionFormat` quirks) passing across all **10 verified targets** (**8 client SDKs + 2 server stub generators**: `typescript-fetch`, `typescript-axios`, `typescript-tanstack-query`, `python`, `go`, `rust`, `rust-axum`, `python-fastapi`, `java`, `php`).
- **Real Compiler Verification on Every Fixture (35 / 35 PASS per target):**
  - `typescript-fetch`: `tsc --noEmit --strict` — **35 / 35 PASS**
  - `typescript-axios`: `tsc --noEmit --strict` — **35 / 35 PASS**
  - `typescript-tanstack-query`: `tsc --noEmit --strict` (TanStack Query v5 hooks + query key factories) — **35 / 35 PASS**
  - `python`: `python3 -m py_compile` + live `import openapi_client` + `-p library=pydantic-v2` syntax check — **35 / 35 PASS**
  - `go`: `go build ./... && go vet ./...` (Go 1.26) — **35 / 35 PASS**
  - `rust`: `cargo check --workspace --offline` under `RUSTFLAGS="-D warnings"` (`#![forbid(unsafe_code)]`, zero warnings) — **35 / 35 PASS**
  - `rust-axum`: `cargo check --workspace --offline` under `RUSTFLAGS="-D warnings"` (`#![forbid(unsafe_code)]`, typed traits + extractors + router) — **35 / 35 PASS**
  - `python-fastapi`: `python3 -m py_compile` + AST & live import-graph verification (`APIRouter`, `Base<Tag>Api`, Pydantic v2 models) — **35 / 35 PASS**
  - `java`: `javac` (Java 21) — **35 / 35 PASS**
  - `php`: `php -l` (PHP 8.3) — **35 / 35 PASS**
- **Live Docker Oracle Parity (Models + APIs + Operations + Fields):** Exact parity verified against `openapitools/openapi-generator-cli:latest` (`--network none`) across **all 9 upstream-matched targets (27 / 27 PASS)**:
  - `01_petstore_crud` (OpenAPI 3.0): **7 / 7 models, 2 / 2 APIs, 8 / 8 ops, 25 / 25 fields**
  - `25_swagger2_petstore` (Swagger 2.0 auto-upgraded): **6 / 6 models, 1 / 1 APIs, 4 / 4 ops, 18 / 18 fields**
  - `30_stress_200_endpoints` (200-endpoint enterprise spec): **250 / 250 models, 50 / 50 APIs, 200 / 200 ops, 1,000 / 1,000 fields**

### 7 / 7 Live End-to-End Runtime HTTP, Mock Server & Client↔Server Wire Interoperability Tests

Every primary generated client target is compiled and executed against an in-process Rust `TcpListener` mock HTTP server, a live generated `rust-axum` server binary is compiled, launched, and driven end-to-end by both our generated `typescript-fetch` and `python` clients, **and** the built-in `openapi-generator-rs mock` server is driven live by generated `typescript-fetch`, `typescript-tanstack-query`, `python`, and `rust` SDKs (**95 live HTTP requests verified across 7 suites**):

| Target | Runtime Harness | Suites Verified | Live HTTP Requests | Contract Coverage | Status |
|---|---|---|---:|---|---|
| `typescript-fetch` | Node 24 (`tsc` CJS build) | Petstore + Billing + Auth | **12** | Query/path/header/body wire serialization, `Date` ↔ ISO-8601 `FromJSON`/`ToJSON`, Bearer/Basic/APIKey auth, HTTP 404/422 `ResponseError` | **PASS** |
| `typescript-axios` | Node 24 (`tsc` CJS build) | Petstore + Billing + Auth | **12** | `Promise<AxiosResponse<T>>`, `FromJSON`/`ToJSON`, auth headers/query/Basic, HTTP 404/422 `AxiosApiError` | **PASS** |
| `python` | Python 3.12 (`urllib`) | Petstore + Billing + Auth + Formats | **14** | `from_dict`/`to_dict` round-trip, `datetime`/`date`/`Decimal` fidelity, auth injection, HTTP 404 & typed HTTP 422 `ValidationError` `ApiException.model` | **PASS** |
| `go` | Go 1.26 (`go test` / `net/http`) | Petstore + Billing + Auth | **12** | Fluent `Api<Op>Request` builders, `time.Time` RFC3339, `ContextAccessToken`/`ContextAPIKeys`/`ContextBasicAuth`, `*GenericOpenAPIError` 404/422 | **PASS** |
| `rust` | `cargo test --offline` (`-D warnings`) | Petstore + Billing + Auth + Formats | **14** | Real `std::net::TcpStream` HTTP/1.1 `HttpTransport`, `serde` JSON wire keys, Bearer/Basic/APIKey auth, `ApiError::ResponseError` 404/422 JSON entities | **PASS** |
| `rust-axum <-> ts+py` | Live generated `rust-axum` binary ↔ Node `typescript-fetch` + Python 3 `python` clients | Petstore Server ↔ Clients | **12** | **End-to-end generated server ↔ generated client wire interop**: TS `POST`/`GET`/`PATCH`/`StoreApi` → Python reads TS-mutated state, `POST`/`GET` enum filter/`PUT`/`DELETE`/404 | **PASS** |
| `mock <-> ts+py+rs` | Built-in `openapi-generator-rs mock` ↔ `typescript-fetch`, `typescript-tanstack-query`, `python`, `rust` SDKs | Petstore + Billing Auto-Mock | **19** | Auto-synthesized schema responses, RFC 3986 path decoding, required header enforcement, `Prefer: code=404/422`, bounded HTTP parsing (`400`/`413`/`414`/`431`) | **PASS** |

### Real JVM vs Rust End-to-End Benchmark (`./scripts/bench.sh`, release build)

End-to-end wall-clock latency & peak memory (spec load + Swagger 2.0 upgrade / parse + IR lowering + codegen + writing generated files to disk) compared against `docker run --rm --network none openapitools/openapi-generator-cli:latest`:

| Fixture | Spec Size | Target | Rust (`--release`) | Upstream JVM | Speedup | Rust RSS | JVM Peak Mem |
|---|---|---|---:|---:|---:|---:|---:|
| `01_petstore_crud` | 7 schemas, 8 ops | `typescript-fetch` | **2.83 ms** | 3,826 ms | **1,352x** | **4.1 MB** | 136 MB |
| `01_petstore_crud` | 7 schemas, 8 ops | `typescript-axios` | **3.58 ms** | 3,782 ms | **1,057x** | **4.1 MB** | 133 MB |
| `01_petstore_crud` | 7 schemas, 8 ops | `python` | **3.77 ms** | 3,752 ms | **996x** | **4.0 MB** | 144 MB |
| `01_petstore_crud` | 7 schemas, 8 ops | `go` | **3.39 ms** | 3,887 ms | **1,148x** | **4.0 MB** | 147 MB |
| `01_petstore_crud` | 7 schemas, 8 ops | `rust` | **2.42 ms** | 3,456 ms | **1,430x** | **3.9 MB** | 133 MB |
| `01_petstore_crud` | 7 schemas, 8 ops | `rust-axum` | **2.00 ms** | 3,444 ms | **1,725x** | **3.9 MB** | 190 MB |
| `01_petstore_crud` | 7 schemas, 8 ops | `python-fastapi` | **2.85 ms** | 3,295 ms | **1,158x** | **4.0 MB** | 139 MB |
| `25_swagger2_petstore` | 6 schemas, 4 ops (Swagger 2.0) | `typescript-fetch` | **1.64 ms** | 2,410 ms | **1,468x** | **4.1 MB** | 140 MB |
| `25_swagger2_petstore` | 6 schemas, 4 ops (Swagger 2.0) | `typescript-axios` | **2.07 ms** | 2,568 ms | **1,241x** | **4.1 MB** | 133 MB |
| `25_swagger2_petstore` | 6 schemas, 4 ops (Swagger 2.0) | `python` | **1.59 ms** | 2,589 ms | **1,629x** | **3.9 MB** | 138 MB |
| `25_swagger2_petstore` | 6 schemas, 4 ops (Swagger 2.0) | `go` | **1.89 ms** | 2,970 ms | **1,570x** | **4.0 MB** | 143 MB |
| `25_swagger2_petstore` | 6 schemas, 4 ops (Swagger 2.0) | `rust` | **3.64 ms** | 3,243 ms | **892x** | **4.0 MB** | 136 MB |
| `25_swagger2_petstore` | 6 schemas, 4 ops (Swagger 2.0) | `rust-axum` | **1.67 ms** | 3,239 ms | **1,943x** | **4.0 MB** | 187 MB |
| `25_swagger2_petstore` | 6 schemas, 4 ops (Swagger 2.0) | `python-fastapi` | **1.59 ms** | 2,829 ms | **1,785x** | **4.0 MB** | 137 MB |
| `30_stress_200_endpoints` | 250 schemas, 200 ops | `typescript-fetch` | **29.81 ms** | 4,113 ms | **138x** | **11.5 MB** | 233 MB |
| `30_stress_200_endpoints` | 250 schemas, 200 ops | `typescript-axios` | **30.96 ms** | 5,464 ms | **176x** | **11.5 MB** | 211 MB |
| `30_stress_200_endpoints` | 250 schemas, 200 ops | `python` | **33.89 ms** | 3,927 ms | **116x** | **11.3 MB** | 252 MB |
| `30_stress_200_endpoints` | 250 schemas, 200 ops | `go` | **31.39 ms** | 4,120 ms | **131x** | **11.3 MB** | 251 MB |
| `30_stress_200_endpoints` | 250 schemas, 200 ops | `rust` | **25.64 ms** | 3,823 ms | **149x** | **11.5 MB** | 232 MB |
| `30_stress_200_endpoints` | 250 schemas, 200 ops | `rust-axum` | **38.85 ms** | 5,515 ms | **142x** | **11.3 MB** | **931 MB** |
| `30_stress_200_endpoints` | 250 schemas, 200 ops | `python-fastapi` | **28.11 ms** | 4,002 ms | **142x** | **11.5 MB** | 254 MB |

Full corpus throughput: **143.06 ms** to lower and generate all 30 fixtures × 7 targets (**6,446 generated files** per pass; 64,460 files in 1.43 s over 10 iterations).

See [PARITY.md](./PARITY.md) for the full 35-fixture × 10-target (350-cell) scoreboard, 7/7 live HTTP, mock & client↔server interop report, and 27/27 live Docker oracle diff table.

---

## Automatic Swagger 2.0 → OpenAPI 3.0 Compatibility

Pass any Swagger 2.0 YAML or JSON spec directly to `generate`, `validate`, `batch`, or `diff` — `openapi-generator-rs` transparently upgrades it to OpenAPI 3.0.3 in memory before validation and lowering:

- `host` + `basePath` + `schemes` → `servers`
- `definitions` → `components.schemas` (recursively rewriting `#/definitions/X` → `#/components/schemas/X`, `#/parameters/X` → `#/components/parameters/X`, `#/responses/X` → `#/components/responses/X`)
- `parameters`: `in: body` → `requestBody`, `in: formData` (`type: file` / urlencoded) → `multipart/form-data` or `application/x-www-form-urlencoded`, `collectionFormat` (`csv`/`ssv`/`pipes`/`multi`) → `style` + `explode`
- `consumes` / `produces` (root + per-operation override) → `content` media types
- `securityDefinitions` (`basic`, `apiKey`, `oauth2` flows) → `components.securitySchemes`
- `x-nullable: true` → `nullable: true` recursively, plus Swagger 2.0 string `discriminator` → OpenAPI 3.0 object discriminator

---

## Breaking-Change API Diff (`diff`)

Gate pull requests in CI against breaking API contract regressions (works across Swagger 2.0, OpenAPI 3.0, OpenAPI 3.1, and multi-file `$ref` specs):

```bash
# Exits 0 on compatible/additive changes, exits 1 when breaking changes are detected
openapi-generator-rs diff openapi-main.yaml openapi-pr.yaml

# Machine-readable JSON output for CI annotations
openapi-generator-rs diff openapi-main.yaml openapi-pr.yaml --format json
```

Detects removed endpoints, changed `operationId`, removed/required-added/retyped parameters, required/retyped request bodies, removed or renamed fields, field type/nullability changes, narrowed enum values, removed union variants, changed response payloads, and newly required authentication.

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

### 2. Single-Target CLI Flags (Clients & Server Stubs)

```bash
# List all 10 available generators (8 clients + 2 servers)
openapi-generator-rs list

# Start a zero-dependency live mock HTTP server directly from any spec
openapi-generator-rs mock -i parity/fixtures/01_petstore_crud.yaml --port 4010

# Validate a Swagger 2.0 or single/multi-file OpenAPI 3.0 / 3.1 specification
openapi-generator-rs validate -i parity/fixtures/25_swagger2_petstore.yaml

# Generate typed Rust Axum server stubs
openapi-generator-rs generate -i openapi.yaml -g rust-axum -o ./server-rs --package-name my_api_server

# Generate typed Python FastAPI server stubs (Pydantic v2 + APIRouter + Base<Tag>Api)
openapi-generator-rs generate -i openapi.yaml -g python-fastapi -o ./server-py --package-name my_fastapi_server

# Generate client SDK with -c config, -p properties, --global-property, -t custom templates
openapi-generator-rs generate \
  -i openapi.yaml \
  -g python \
  -o ./out/py \
  -c ./generator-config.yaml \
  -p packageName=billing_client,library=pydantic-v2 \
  --global-property models,apis \
  -t ./custom-templates
```

### 3. JS/TS Wrapper (`npm/`)

See [`npm/package.json`](./npm/package.json) and [`npm/bin/openapi-generator-rs.js`](./npm/bin/openapi-generator-rs.js) for invoking `openapi-generator-rs` cleanly from Node/npm `package.json` scripts.

### 4. Lightweight Custom Template Overrides (`-t <template_dir>`)

Drop any of these optional hook files into `-t ./templates` (supports `{{title}}`, `{{version}}`, `{{description}}`, `{{basePath}}`, `{{packageName}}`, `{{target}}`, `{{generatorVersion}}`, `{{modelCount}}`, `{{operationCount}}`):

- `license_header.txt` / `header.txt` / `license.mustache` — prepended as a language-native comment header to every generated source file
- `model_preamble.txt` / `model_preamble.mustache` — injected at the top of generated model files
- `api_preamble.txt` / `api_preamble.mustache` — injected at the top of generated API files
- `README.md` / `README.mustache` — custom generated SDK README
- `files/**` — extra template files rendered directly into the generated SDK directory

---

## Parity Matrix Status

- [x] **Swagger 2.0 + OpenAPI 3.0.x & 3.1.0** YAML/JSON parsing, transparent Swagger 2.0 → 3.0 upgrader (`basePath: "/"` normalization, `collectionFormat: multi|csv|pipes|ssv|tsv`, multipart file arrays), RFC 6901 same-document `$ref` AND multi-file relative `$ref` resolution with cycle detection and strict path-traversal & output-directory confinement (rejecting `..`, backslash/NUL injection, and symlink escapes)
- [x] **10 production targets (8 clients + 2 servers):** `typescript-fetch`, `typescript-axios`, **`typescript-tanstack-query`** (TanStack Query v5 hooks + query key factories), `python` (stdlib dataclasses + `-p library=pydantic-v2`), `go`, `rust`, **`rust-axum`** (server stubs + typed router/extractors), **`python-fastapi`** (Pydantic v2 + `APIRouter` + abstract service interfaces), **`java`** (Java 21), **`php`** (PHP 8.2+)
- [x] Multi-level & diamond `allOf` merging (preserving concrete types & `readOnly`/`writeOnly` metadata), `oneOf`/`anyOf` discriminated union narrowing helpers & inline enums, cyclic `$ref` chains (`Box<T>`/`Vec<T>` in Rust, pointer indirection in Go), Kubernetes CRD `x-kubernetes-preserve-unknown-fields` & merge/json patches, streaming NDJSON/SSE responses, OpenAPI 3.1 `webhooks`, `format: date-time | date | uuid | decimal | binary`
- [x] Adversarial naming & keyword escaping across all 10 targets (leading digits, hyphens, spaces, dots, `$`, language keywords, Go/Python/Java/Rust/TS stdlib & built-in shadowing, cross-tag deduplication), nullable/optional handling (Swagger 2.0 `x-nullable`, 3.0 `nullable: true`, 3.1 type arrays / `oneOf` null), query/path/header/cookie parameter serialization (`collectionFormat`/`style`/`explode`), empty `paths`/`components`, `204`/`304`/`text/plain` responses, multipart & binary bodies
- [x] Auth schemes (Bearer, API Key in header/query/cookie, OAuth2 flows, HTTP Basic, multi-security OR/AND combinations) and typed error responses
- [x] Hardened built-in OpenAPI mock server (`openapi-generator-rs mock`) with bounded HTTP line/header/body parsing (`400`/`413`/`414`/`431`), RFC 3986 path percent-decoding (`%2F`/`%20`/`+`), and header CRLF sanitization
- [x] Breaking-change contract diff (`openapi-generator-rs diff <old> <new> [--format json]`) with CI exit code `1` on breaking changes, optional↔required transitions, inline/array/map enum additions vs removals, and query `collectionFormat` changes
- [x] Drop-in CLI & enterprise config: `openapitools.json` batch mode (`generate` / `batch`), `-c <config.yaml|json>`, `-p k1=v1,k2=v2`, `--global-property models,apis`, `-t <template_dir>` template overrides (symlink-confined), `--skip-validate-spec`, `--dry-run`, `--allow-outside-root`, plus `npm/` wrapper scaffolding
- [x] Compiler + **7/7 live HTTP, mock & client↔server interop** verification gate: `tsc --noEmit --strict`, `py_compile` + AST/import, `go build && go vet`, `cargo check -D warnings` (70 Rust crates), `javac` (Java 21), `php -l` (PHP 8.3), live generated `rust-axum` server ↔ generated `typescript-fetch` + `python` clients, built-in `mock` ↔ generated SDKs (95 total live requests), and 27/27 live Docker oracle diffs

---

## Workspace Layout

```text
openapi-generator-rs/
├── crates/
│   ├── openapi_generator-core/     # Pure Rust IR, Swagger 2.0 upgrader, bundler, validator, diff engine, mock server, config/templates, 10 generators + proptest
│   ├── openapi_generator-cli/      # Drop-in CLI binary (`generate`, `batch`, `validate`, `diff`, `mock`, `list`, `version`)
│   └── openapi_generator-parity/   # Differential oracle runner, compiler gates, 7/7 live HTTP/mock/client<->server interop tests, PARITY.md & benchmarks
├── npm/                            # Node.js / npm CLI wrapper scaffolding (`package.json`, `bin/openapi-generator-rs.js`)
├── parity/
│   ├── manifest.json               # 35-fixture × 10-target (350-cell) registry & categories
│   ├── parity-report.json          # Machine-readable parity scoreboard
│   └── fixtures/                   # 35 real-world + adversarial Swagger 2.0 & OpenAPI 3.0 / 3.1 specs (including 200-endpoint stress spec)
├── scripts/
│   ├── verify-parity.sh            # Complete verification gate (used by CI & agents)
│   ├── bench.sh                    # Upstream JVM vs Rust latency & peak RSS benchmark runner
│   ├── gen-stress-fixture.py       # Deterministic 80-endpoint / 120-schema stress spec generator
│   └── gen-stress-200-fixture.py   # Deterministic 200-endpoint / 250-schema enterprise stress spec generator
├── AGENTS.md                       # Rules & workflow for AI coding agents
├── PARITY.md                       # Auto-generated 350-cell parity scoreboard
└── .github/workflows/
    ├── ci.yml                      # Automated CI gate (RUSTFLAGS="-D warnings", 350 cells, 7/7 live HTTP/mock/client<->server interop)
    └── release.yml                 # Cross-platform release binaries (Linux, macOS, Windows + SHA256SUMS)
```

## Quickstart

```bash
cargo test --workspace
./scripts/verify-parity.sh
```

## License

[MIT](./LICENSE)

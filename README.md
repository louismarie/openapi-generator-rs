# openapi-generator-rs

> **Independent clean-room Rust reimplementation targeting compatibility with OpenAPITools/openapi-generator (Java/JVM).**
> Not affiliated with or endorsed by the upstream project or trademark holders.

Single-binary multi-language **Swagger 2.0 + OpenAPI 3.0 / 3.1.0 (JSON Schema 2020-12)** client SDK & server stub generator written in pure Rust (`#![forbid(unsafe_code)]`, zero `.unwrap()`/`.expect()` in library code, byte-for-byte deterministic output).
**Why:** `openapi-generator` requires a JVM, allocates 130–1,090+ MB RAM, and adds 3–9+ seconds of startup latency in CI across repositories.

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

- **Corpus Matrix Score:** **630 / 630 cells (100.0%)** — **45 / 45 Swagger 2.0 + OpenAPI 3.0 & 3.1.0 fixtures** (including transparent Swagger 2.0 specs, full OpenAPI 3.1.0 / JSON Schema 2020-12 with `type: ["T", "null"]` & multi-type arrays, `const`, `prefixItems` tuples, `$defs`, numeric `exclusiveMinimum`/`exclusiveMaximum`, `contentMediaType`/`contentEncoding`, `jsonSchemaDialect` & webhooks, cursor/offset pagination + RFC 8288 `Link` headers + RFC 7807 `application/problem+json` error hierarchies, Stripe/GitHub-style deep polymorphic discriminated webhook catalogs, GraphQL-over-HTTP / JSON-RPC 2.0 / `application/x-ndjson` batch endpoints, multi-flow OAuth2 PKCE + `clientCredentials` + header/query/cookie API key matrix + `security: []` opt-out, multipart uploads & `text/event-stream` SSE streaming, multi-file `$ref` bundling, Kubernetes CRDs with `x-kubernetes-preserve-unknown-fields` & merge/json patches, massive 8-domain 58-schema / 43-op microservices mesh, 4-level `allOf` + discriminator polymorphism, `openapitools.json` batch generation, a 200-endpoint / 250-schema enterprise stress spec, and 5 adversarial torture fixtures) passing across all **14 verified targets** (**10 client SDKs + 4 server stub generators**: `typescript-fetch`, `typescript-axios`, `typescript-tanstack-query`, `typescript-zod`, `python`, `python-httpx`, `go`, `go-server`, `rust`, `rust-axum`, `python-fastapi`, `java`, `java-server`, `php`).
- **Real Compiler Verification on Every Fixture (45 / 45 PASS per target):**
  - `typescript-fetch`: `tsc --noEmit --strict` — **45 / 45 PASS**
  - `typescript-axios`: `tsc --noEmit --strict` — **45 / 45 PASS**
  - `typescript-tanstack-query`: `tsc --noEmit --strict` (TanStack Query v5 hooks + query key factories) — **45 / 45 PASS**
  - `typescript-zod`: `tsc --noEmit --strict` (Zod v3/v4 schemas, `z.infer<typeof ...>`, recursive `z.lazy`, endpoint request/response schemas & auth helpers) — **45 / 45 PASS**
  - `python`: `python3 -m py_compile` + live `import openapi_client` + `-p library=pydantic-v2` syntax check — **45 / 45 PASS**
  - `python-httpx`: `python3 -m py_compile` + live `import openapi_client` + `-p library=pydantic-v2` syntax check (Python 3.10+ `async def`, `httpx.AsyncClient` + offline `asyncio` fallback, PEP 484/604 hints, Pydantic-v2-compatible dataclass + `TypedDict` models, auth helpers) — **45 / 45 PASS**
  - `go`: `go build ./... && go vet ./...` (Go 1.26) — **45 / 45 PASS**
  - `go-server`: `go build ./... && go vet ./...` (zero-dependency Go 1.22+ `net/http` `http.ServeMux` router, `*APIServicer` interfaces, `*APIController` adapters, `Validate() error` & security extractors) — **45 / 45 PASS**
  - `rust`: `cargo check --workspace --offline` under `RUSTFLAGS="-D warnings"` (`#![forbid(unsafe_code)]`, zero warnings) — **45 / 45 PASS**
  - `rust-axum`: `cargo check --workspace --offline` under `RUSTFLAGS="-D warnings"` (`#![forbid(unsafe_code)]`, typed traits + extractors + router) — **45 / 45 PASS**
  - `python-fastapi`: `python3 -m py_compile` + AST & live import-graph verification (`APIRouter`, `Base<Tag>Api`, Pydantic v2 models) — **45 / 45 PASS**
  - `java`: `javac` (Java 21) — **45 / 45 PASS**
  - `java-server`: `javac` (Java 21 — zero-dependency `com.sun.net.httpserver.HttpServer`, JDK 21 virtual threads, `*ApiService` interfaces, `*ApiController` + `ApiRouter` dispatcher & `JsonSupport`) — **45 / 45 PASS**
  - `php`: `php -l` (PHP 8.3) — **45 / 45 PASS**
- **Live Docker Oracle Parity (Models + APIs + Operations + Fields):** Exact parity verified against `openapitools/openapi-generator-cli:latest` (`--network none`) across **all 9 upstream-matched targets (27 / 27 PASS)**:
  - `01_petstore_crud` (OpenAPI 3.0): **7 / 7 models, 2 / 2 APIs, 8 / 8 ops, 25 / 25 fields**
  - `25_swagger2_petstore` (Swagger 2.0 auto-upgraded): **6 / 6 models, 1 / 1 APIs, 4 / 4 ops, 18 / 18 fields**
  - `30_stress_200_endpoints` (200-endpoint enterprise spec): **250 / 250 models, 50 / 50 APIs, 200 / 200 ops, 1,000 / 1,000 fields**

### 9 / 9 Live End-to-End Runtime HTTP, Mock Server & Client↔Server Wire Interoperability Tests

Every primary generated client target is compiled and executed against an in-process Rust `TcpListener` mock HTTP server, live generated **`rust-axum`**, **`go-server`** (Go 1.22+ `net/http`), AND **`java-server`** (JDK 21 `com.sun.net.httpserver.HttpServer` + virtual threads) servers are compiled, launched, and driven end-to-end by generated cross-language clients (`typescript-fetch`, `python`, async `python-httpx`, and `go`), **and** the built-in `openapi-generator-rs mock` server is driven live by generated `typescript-fetch`, `typescript-tanstack-query`, `python`, and `rust` SDKs (**137 live HTTP requests verified across 9 suites**):

| Target | Runtime Harness | Suites Verified | Live HTTP Requests | Contract Coverage | Status |
|---|---|---|---:|---|---|
| `typescript-fetch` | Node 24 (`tsc` CJS build) | Petstore + Billing + Auth | **12** | Query/path/header/body wire serialization, `Date` ↔ ISO-8601 `FromJSON`/`ToJSON`, Bearer/Basic/APIKey auth, HTTP 404/422 `ResponseError` | **PASS** |
| `typescript-axios` | Node 24 (`tsc` CJS build) | Petstore + Billing + Auth | **12** | `Promise<AxiosResponse<T>>`, `FromJSON`/`ToJSON`, auth headers/query/Basic, HTTP 404/422 `AxiosApiError` | **PASS** |
| `python+python-httpx` | Python 3.12 (`urllib` sync + `asyncio` async `AsyncApiClient`) | Petstore + Billing + Auth + Formats | **28** | 14 sync `python` + 14 async `python-httpx` requests: `from_dict`/`to_dict`/`model_validate`/`model_dump`, `datetime`/`date`/`Decimal` fidelity, auth injection, HTTP 404 & typed HTTP 422 `ValidationError` | **PASS** |
| `go` | Go 1.26 (`go test` / `net/http`) | Petstore + Billing + Auth | **12** | Fluent `Api<Op>Request` builders, `time.Time` RFC3339, `ContextAccessToken`/`ContextAPIKeys`/`ContextBasicAuth`, `*GenericOpenAPIError` 404/422 | **PASS** |
| `rust` | `cargo test --offline` (`-D warnings`) | Petstore + Billing + Auth + Formats | **14** | Real `std::net::TcpStream` HTTP/1.1 `HttpTransport`, `serde` JSON wire keys, Bearer/Basic/APIKey auth, `ApiError::ResponseError` 404/422 JSON entities | **PASS** |
| `rust-axum <-> ts+py` | Live generated `rust-axum` binary ↔ Node `typescript-fetch` + Python 3 `python` clients | Petstore Server ↔ Clients | **12** | **End-to-end generated server ↔ generated client wire interop**: TS `POST`/`GET`/`PATCH`/`StoreApi` → Python reads TS-mutated state, `POST`/`GET` enum filter/`PUT`/`DELETE`/404 | **PASS** |
| `mock <-> ts+py+rs` | Built-in `openapi-generator-rs mock` ↔ `typescript-fetch`, `typescript-tanstack-query`, `python`, `rust` SDKs | Petstore + Billing Auto-Mock | **19** | Auto-synthesized schema responses, RFC 3986 path decoding, required header enforcement, `Prefer: code=404/422`, bounded HTTP parsing (`400`/`413`/`414`/`431`) | **PASS** |
| `go-server <-> ts+py` | Live generated Go 1.22 `net/http` `go-server` binary ↔ Node `typescript-fetch` + Python 3 `python` clients | Petstore Go Server ↔ Clients | **12** | **End-to-end generated Go 1.22 `http.ServeMux` `{petId}` server ↔ generated clients**: TS `POST`/`GET`/`PATCH`/`StoreApi` → Python reads TS-mutated state, `POST`/`GET` enum filter/`PUT`/`DELETE`/404 | **PASS** |
| `java-server <-> ts+py-httpx+go` | Live generated JDK 21 `java-server` (`HttpServer` + virtual threads) ↔ Node `typescript-fetch` + async `python-httpx` + Go `go` clients | Petstore Java Server ↔ Clients | **16** | **End-to-end 4-language wire interop**: TS creates & patches Pet #1 → async `python-httpx` reads TS state, creates/filters/replaces/deletes Pet #2 & checks 404 → Go reads Pet #1, creates Pet #3, verifies inventory & deletes | **PASS** |

### Real JVM vs Rust End-to-End Benchmark (`./scripts/bench.sh`, release build)

End-to-end wall-clock latency & peak memory (spec load + Swagger 2.0 upgrade / parse + IR lowering + codegen + writing generated files to disk) compared against `docker run --rm --network none openapitools/openapi-generator-cli:latest`:

| Fixture | Spec Size | Target | Rust (`--release`) | Upstream JVM | Speedup | Rust RSS | JVM Peak Mem |
|---|---|---|---:|---:|---:|---:|---:|
| `01_petstore_crud` | 7 schemas, 8 ops | `typescript-fetch` | **2.89 ms** | 3,628 ms | **1,257x** | **4.6 MB** | 134 MB |
| `01_petstore_crud` | 7 schemas, 8 ops | `typescript-axios` | **3.02 ms** | 3,322 ms | **1,098x** | **4.5 MB** | 134 MB |
| `01_petstore_crud` | 7 schemas, 8 ops | `python` | **2.79 ms** | 2,980 ms | **1,070x** | **4.8 MB** | 144 MB |
| `01_petstore_crud` | 7 schemas, 8 ops | `go` | **2.60 ms** | 2,693 ms | **1,038x** | **4.4 MB** | 142 MB |
| `01_petstore_crud` | 7 schemas, 8 ops | `rust` | **2.20 ms** | 2,747 ms | **1,248x** | **4.4 MB** | 134 MB |
| `01_petstore_crud` | 7 schemas, 8 ops | `rust-axum` | **5.90 ms** | 2,851 ms | **483x** | **4.2 MB** | 194 MB |
| `01_petstore_crud` | 7 schemas, 8 ops | `python-fastapi` | **2.92 ms** | 2,674 ms | **916x** | **4.6 MB** | 140 MB |
| `01_petstore_crud` | 7 schemas, 8 ops | `java` | **4.54 ms** | 2,914 ms | **641x** | **4.5 MB** | 158 MB |
| `01_petstore_crud` | 7 schemas, 8 ops | `php` | **2.69 ms** | 2,772 ms | **1,030x** | **4.4 MB** | 138 MB |
| `25_swagger2_petstore` | 6 schemas, 4 ops (Swagger 2.0) | `typescript-fetch` | **2.55 ms** | 2,947 ms | **1,157x** | **4.5 MB** | 141 MB |
| `25_swagger2_petstore` | 6 schemas, 4 ops (Swagger 2.0) | `typescript-axios` | **1.82 ms** | 2,584 ms | **1,422x** | **4.6 MB** | 133 MB |
| `25_swagger2_petstore` | 6 schemas, 4 ops (Swagger 2.0) | `python` | **2.78 ms** | 3,284 ms | **1,180x** | **4.5 MB** | 142 MB |
| `25_swagger2_petstore` | 6 schemas, 4 ops (Swagger 2.0) | `go` | **1.88 ms** | 2,869 ms | **1,526x** | **4.4 MB** | 142 MB |
| `25_swagger2_petstore` | 6 schemas, 4 ops (Swagger 2.0) | `rust` | **2.58 ms** | 3,114 ms | **1,208x** | **4.2 MB** | 137 MB |
| `25_swagger2_petstore` | 6 schemas, 4 ops (Swagger 2.0) | `rust-axum` | **2.06 ms** | 3,192 ms | **1,549x** | **4.5 MB** | 196 MB |
| `25_swagger2_petstore` | 6 schemas, 4 ops (Swagger 2.0) | `python-fastapi` | **3.01 ms** | 3,410 ms | **1,132x** | **4.6 MB** | 139 MB |
| `25_swagger2_petstore` | 6 schemas, 4 ops (Swagger 2.0) | `java` | **3.23 ms** | 2,788 ms | **864x** | **4.6 MB** | 154 MB |
| `25_swagger2_petstore` | 6 schemas, 4 ops (Swagger 2.0) | `php` | **2.06 ms** | 2,721 ms | **1,320x** | **4.5 MB** | 137 MB |
| `30_stress_200_endpoints` | 250 schemas, 200 ops | `typescript-fetch` | **37.93 ms** | 3,814 ms | **101x** | **12.0 MB** | 213 MB |
| `30_stress_200_endpoints` | 250 schemas, 200 ops | `typescript-axios` | **53.93 ms** | 3,595 ms | **67x** | **12.0 MB** | 217 MB |
| `30_stress_200_endpoints` | 250 schemas, 200 ops | `python` | **33.19 ms** | 4,691 ms | **141x** | **12.0 MB** | 242 MB |
| `30_stress_200_endpoints` | 250 schemas, 200 ops | `go` | **35.08 ms** | 4,033 ms | **115x** | **12.0 MB** | 225 MB |
| `30_stress_200_endpoints` | 250 schemas, 200 ops | `rust` | **46.73 ms** | 5,004 ms | **107x** | **11.9 MB** | 233 MB |
| `30_stress_200_endpoints` | 250 schemas, 200 ops | `rust-axum` | **51.95 ms** | 5,489 ms | **106x** | **12.1 MB** | **923 MB** |
| `30_stress_200_endpoints` | 250 schemas, 200 ops | `python-fastapi` | **53.62 ms** | 4,359 ms | **81x** | **12.1 MB** | 253 MB |
| `30_stress_200_endpoints` | 250 schemas, 200 ops | `java` | **41.02 ms** | 5,146 ms | **125x** | **12.0 MB** | 335 MB |
| `30_stress_200_endpoints` | 250 schemas, 200 ops | `php` | **33.67 ms** | 4,489 ms | **133x** | **12.0 MB** | 245 MB |

Full corpus throughput: **376.30 ms** to lower and generate all 45 fixtures × 14 targets (**17,848 generated files** per pass; 178,480 files in 3.76 s over 10 iterations).

See [PARITY.md](./PARITY.md) for the full 45-fixture × 14-target (630-cell) scoreboard, 9/9 live HTTP, mock & client↔server interop report, and 27/27 live Docker oracle diff table.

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
# List all 14 available generators (10 clients + 4 servers)
openapi-generator-rs list

# Generate modern async Python 3.10+ SDK (`httpx.AsyncClient` + offline asyncio adapter)
openapi-generator-rs generate -i openapi.yaml -g python-httpx -o ./sdk-py-httpx

# Generate zero-dependency JDK 21 HTTP server stubs (`HttpServer` + virtual threads + `ApiRouter`)
openapi-generator-rs generate -i openapi.yaml -g java-server -o ./server-java --package-name com.example.server

# Bundle a multi-file OpenAPI 3.0 / 3.1 / Swagger 2.0 spec into a single self-contained file
openapi-generator-rs bundle parity/fixtures/39_multifile_openapi31_bundle/openapi.yaml -o bundled.yaml

# Validate & lint a Swagger 2.0 or single/multi-file OpenAPI 3.0 / 3.1 specification
openapi-generator-rs validate parity/fixtures/36_openapi31_json_schema_2020_12.yaml --recommend

# Start a zero-dependency live mock HTTP server directly from any spec
openapi-generator-rs mock -i parity/fixtures/01_petstore_crud.yaml --port 4010

# Generate TypeScript Zod runtime validation schemas + z.infer types + endpoint schemas
openapi-generator-rs generate -i openapi.yaml -g typescript-zod -o ./sdk-zod

# Generate zero-dependency Go 1.22+ net/http server stubs (ServeMux + Servicer + Controller)
openapi-generator-rs generate -i openapi.yaml -g go-server -o ./server-go --package-name petstore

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

- [x] **Swagger 2.0 + OpenAPI 3.0.x & 3.1.0 (JSON Schema 2020-12)** YAML/JSON parsing, transparent Swagger 2.0 → 3.0 upgrader (`basePath: "/"` normalization, `collectionFormat: multi|csv|pipes|ssv|tsv`, multipart file arrays), full JSON Schema 2020-12 (`type: ["T", "null"]` & multi-type unions, `const`, `prefixItems` tuples, `$defs` root/nested/recursive, numeric `exclusiveMinimum`/`exclusiveMaximum`, `contentMediaType`/`contentEncoding`, `jsonSchemaDialect`), RFC 6901 same-document `$ref` AND multi-file relative `$ref` resolution (`openapi-generator-rs bundle`) with cycle detection and strict path-traversal & output-directory confinement (rejecting `..`, backslash/NUL injection, and symlink escapes)
- [x] **14 production targets (10 clients + 4 servers):** `typescript-fetch`, `typescript-axios`, **`typescript-tanstack-query`** (TanStack Query v5 hooks + query key factories), **`typescript-zod`** (Zod v3/v4 runtime validation schemas + `z.infer` types + endpoint schemas), `python` (stdlib dataclasses + `-p library=pydantic-v2`), **`python-httpx`** (Python 3.10+ `async def`, `httpx.AsyncClient` + offline `asyncio` fallback, PEP 484/604 hints, Pydantic-v2-compatible dataclass + `TypedDict` models & auth helpers), `go`, **`go-server`** (zero-dependency Go 1.22+ `net/http` `http.ServeMux` router, `*APIServicer`, `*APIController`, `Validate() error` & security extractors), `rust`, **`rust-axum`** (server stubs + typed router/extractors), **`python-fastapi`** (Pydantic v2 + `APIRouter` + abstract service interfaces), **`java`** (Java 21), **`java-server`** (zero-dependency JDK 21 `com.sun.net.httpserver.HttpServer` + virtual threads, `*ApiService` interfaces, `ApiRouter` & `JsonSupport`), **`php`** (PHP 8.2+)
- [x] Multi-level & diamond `allOf` merging (preserving concrete types & `readOnly`/`writeOnly` metadata), `oneOf`/`anyOf` discriminated union narrowing helpers & inline enums, cyclic `$ref` chains (`Box<T>`/`Vec<T>` in Rust, pointer indirection in Go, `z.lazy` in Zod), Kubernetes CRD `x-kubernetes-preserve-unknown-fields` & merge/json patches, streaming NDJSON/`text/event-stream` SSE responses, OpenAPI 3.1 `webhooks`, `format: date-time | date | uuid | decimal | binary`
- [x] Adversarial naming & keyword escaping across all 14 targets (leading digits, hyphens, spaces, dots, `$`, language keywords, Go/Python/Java/Rust/TS stdlib & built-in shadowing, cross-tag deduplication), nullable/optional handling (Swagger 2.0 `x-nullable`, 3.0 `nullable: true`, 3.1 type arrays / `oneOf` null), query/path/header/cookie parameter serialization (`collectionFormat`/`style`/`explode`), empty `paths`/`components`, `204`/`304`/`text/plain` responses, multipart & binary bodies
- [x] Auth schemes (Bearer, API Key in header/query/cookie, OAuth2 flows, HTTP Basic, multi-security OR/AND combinations, per-operation `security: []` opt-out) and typed error responses
- [x] Hardened built-in OpenAPI mock server (`openapi-generator-rs mock`) with bounded HTTP line/header/body parsing (`400`/`413`/`414`/`431`), RFC 3986 path percent-decoding (`%2F`/`%20`/`+`), and header CRLF sanitization
- [x] Multi-file bundler (`openapi-generator-rs bundle`), strict validator/linter (`openapi-generator-rs validate`), and breaking-change contract diff (`openapi-generator-rs diff <old> <new> [--format json]`) with CI exit code `1` on breaking changes, optional↔required transitions, inline/array/map enum additions vs removals, and query `collectionFormat` changes
- [x] Drop-in CLI & enterprise config: `openapitools.json` batch mode (`generate` / `batch`), `-c <config.yaml|json>`, `-p k1=v1,k2=v2`, `--global-property models,apis`, `-t <template_dir>` template overrides (symlink-confined), `--skip-validate-spec`, `--dry-run`, `--allow-outside-root`, plus `npm/` wrapper scaffolding
- [x] Compiler + **9/9 live HTTP, mock & client↔server interop** verification gate: `tsc --noEmit --strict` (180 TS SDKs), `py_compile` + AST/import (135 Python SDKs/servers), `go build && go vet` (90 Go packages), `cargo check -D warnings` (90 Rust crates), `javac` (90 Java 21 packages), `php -l` (45 PHP 8.2+ SDKs), live generated `rust-axum`, `go-server`, AND `java-server` servers ↔ generated `typescript-fetch`, `python`, async `python-httpx`, and `go` clients, built-in `mock` ↔ generated SDKs (**137 total live requests**), and **27/27 live Docker oracle diffs**

---

## Workspace Layout

```text
openapi-generator-rs/
├── crates/
│   ├── openapi_generator-core/     # Pure Rust IR, Swagger 2.0 upgrader, OpenAPI 3.1/2020-12 lowering, bundler, validator, diff engine, mock server, config/templates, 14 generators + proptest
│   ├── openapi_generator-cli/      # Drop-in CLI binary (`generate`, `batch`, `bundle`, `validate`, `diff`, `mock`, `list`, `version`)
│   └── openapi_generator-parity/   # Differential oracle runner, compiler gates, 9/9 live HTTP/mock/client<->server interop tests, PARITY.md & benchmarks
├── npm/                            # Node.js / npm CLI wrapper scaffolding (`package.json`, `bin/openapi-generator-rs.js`)
├── parity/
│   ├── manifest.json               # 45-fixture × 14-target (630-cell) registry & categories
│   ├── parity-report.json          # Machine-readable parity scoreboard
│   └── fixtures/                   # 45 real-world + adversarial Swagger 2.0 & OpenAPI 3.0 / 3.1.0 specs (including 200-endpoint stress spec)
├── scripts/
│   ├── verify-parity.sh            # Complete verification gate (used by CI & agents)
│   ├── bench.sh                    # Upstream JVM vs Rust latency & peak RSS benchmark runner
│   ├── gen-stress-fixture.py       # Deterministic 80-endpoint / 120-schema stress spec generator
│   └── gen-stress-200-fixture.py   # Deterministic 200-endpoint / 250-schema enterprise stress spec generator
├── AGENTS.md                       # Rules & workflow for AI coding agents
├── PARITY.md                       # Auto-generated 630-cell parity scoreboard
└── .github/workflows/
    ├── ci.yml                      # Automated CI gate (RUSTFLAGS="-D warnings", 630 cells, 9/9 live HTTP/mock/client<->server interop)
    └── release.yml                 # Cross-platform release binaries (Linux, macOS, Windows + SHA256SUMS)
```

## Quickstart

```bash
cargo test --workspace
./scripts/verify-parity.sh
```

## License

[MIT](./LICENSE)

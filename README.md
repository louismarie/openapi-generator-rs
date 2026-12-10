# openapi-generator-rs

> **Independent clean-room Rust reimplementation targeting compatibility with OpenAPITools/openapi-generator (Java/JVM).**
> Not affiliated with or endorsed by the upstream project or trademark holders.

Single-binary multi-language **Swagger 2.0 + OpenAPI 3.0 / 3.1.0 (JSON Schema 2020-12)** client SDK & server stub generator written in pure Rust (`#![forbid(unsafe_code)]`, zero `.unwrap()`/`.expect()` in library code, byte-for-byte deterministic output).
**Why:** `openapi-generator` requires a JVM, allocates 130–1,130+ MB RAM, and adds 2.5–47+ seconds of latency in CI across repositories.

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

- **Corpus Matrix Score:** **1,200 / 1,200 cells (100.0%)** — **60 / 60 Swagger 2.0 + OpenAPI 3.0 & 3.1.0 fixtures** (including transparent Swagger 2.0 specs, full OpenAPI 3.1.0 / JSON Schema 2020-12 with `type: ["T", "null"]` & multi-type arrays, `const`, `prefixItems` tuples, `$defs`, numeric `exclusiveMinimum`/`exclusiveMaximum`, `contentMediaType`/`contentEncoding`, `jsonSchemaDialect` & webhooks, cursor/offset pagination + RFC 8288 `Link` headers + RFC 7807 `application/problem+json` error hierarchies, Stripe/GitHub-style deep polymorphic discriminated webhook catalogs, GraphQL-over-HTTP / JSON-RPC 2.0 / `application/x-ndjson` batch endpoints, multi-flow OAuth2 PKCE + `clientCredentials` + header/query/cookie API key matrix + `security: []` opt-out, multipart uploads & `text/event-stream` SSE streaming, multi-file `$ref` bundling, Kubernetes CRDs with `x-kubernetes-preserve-unknown-fields` & merge/json patches, massive 8-domain 66-schema / 43-op microservices mesh, financial payments & double-entry idempotency ledger, IoT telemetry & device-twin sensor unions, deeply recursive FHIR-style clinical documents, multi-tenant SaaS IAM/RBAC, 58-schema workflow automation DAG platform, AI/LLM chat completions & tool calling (`51_`), OTLP distributed tracing & observability (`52_`), multi-currency e-commerce cart/checkout/fulfillment (`53_`), OpenFinance PSD2 banking (`54_`), cloud container orchestration control-plane (`55_`), collaborative CRDT docs & comments (`56_`), autonomous fleet telemetry with GeoJSON `prefixItems` & `const`-discriminated vehicles (`57_`), CI/CD pipelines & artifacts with multipart/SSE/RFC 7807 (`58_`), multi-currency SaaS billing & proration (`59_`), knowledge graph & semantic vector search with recursive filter AST (`60_`), 4-level `allOf` + discriminator polymorphism, `openapitools.json` batch generation, a 200-endpoint / 250-schema enterprise stress spec, and 5 adversarial torture fixtures) passing across all **20 verified targets** (**12 client / CLI SDKs + 8 server / MCP tool server generators**: `typescript-fetch`, `typescript-axios`, `typescript-tanstack-query`, `typescript-zod`, `typescript-node-server`, `typescript-mcp-server`, `python`, `python-httpx`, `python-stdlib-server`, `go`, `go-server`, `rust`, `rust-axum`, `rust-cli`, `python-fastapi`, `java`, `java-httpclient`, `java-server`, `php`, `php-server`).
- **Real Compiler Verification on Every Fixture (60 / 60 PASS per target):**
  - `typescript-fetch`: `tsc --noEmit --strict` — **60 / 60 PASS**
  - `typescript-axios`: `tsc --noEmit --strict` — **60 / 60 PASS**
  - `typescript-tanstack-query`: `tsc --noEmit --strict` (TanStack Query v5 hooks + query key factories) — **60 / 60 PASS**
  - `typescript-zod`: `tsc --noEmit --strict` (Zod v3/v4 schemas, `z.infer<typeof ...>`, recursive `z.lazy`, endpoint request/response schemas & auth helpers) — **60 / 60 PASS**
  - `typescript-node-server`: `tsc --noEmit --strict` (zero-dependency Node 22/24 `node:http` `ApiRouter`, typed `*ApiHandler` interfaces, `createRouter`/`createServer`, typed param/body extractors & `HttpError`) — **60 / 60 PASS**
  - `typescript-mcp-server`: `tsc --noEmit --strict` (zero-dependency TypeScript Model Context Protocol JSON-RPC 2.0 AI tool server: `initialize`, `ping`, `tools/list` with expanded JSON Schema `inputSchema`, `tools/call` forwarding via `fetch`, auth injection & stdio framing) — **60 / 60 PASS**
  - `python`: `python3 -m py_compile` + live `import openapi_client` + `-p library=pydantic-v2` syntax check — **60 / 60 PASS**
  - `python-httpx`: `python3 -m py_compile` + live `import openapi_client` + `-p library=pydantic-v2` syntax check (Python 3.10+ `async def`, `httpx.AsyncClient` + offline `asyncio` fallback, PEP 484/604 hints, Pydantic-v2-compatible dataclass + `TypedDict` models, auth helpers) — **60 / 60 PASS**
  - `python-stdlib-server`: `python3 -m py_compile` + live import & router verification (zero-dependency Python 3.12+ `http.server.ThreadingHTTPServer`, regex route dispatcher, typed `@dataclass` + `TypedDict` models, JSON request validation & structured `HttpError`) — **60 / 60 PASS**
  - `go`: `go build ./... && go vet ./...` (Go 1.26) — **60 / 60 PASS**
  - `go-server`: `go build ./... && go vet ./...` (zero-dependency Go 1.22+ `net/http` `http.ServeMux` router, `*APIServicer` interfaces, `*APIController` adapters, `Validate() error` & security extractors) — **60 / 60 PASS**
  - `rust`: `cargo check --workspace --offline` under `RUSTFLAGS="-D warnings"` (`#![forbid(unsafe_code)]`, zero warnings) — **60 / 60 PASS**
  - `rust-axum`: `cargo check --workspace --offline` under `RUSTFLAGS="-D warnings"` (`#![forbid(unsafe_code)]`, typed traits + extractors + router) — **60 / 60 PASS**
  - `rust-cli`: `cargo check --workspace --offline` under `RUSTFLAGS="-D warnings"` (`#![forbid(unsafe_code)]`, standalone runnable Rust CLI crate using only `serde`, `serde_json` & `std::net::TcpStream`, one subcommand per `operationId`, auth/param flags, JSON stdout & non-zero 4xx/5xx exits) — **60 / 60 PASS**
  - `python-fastapi`: `python3 -m py_compile` + AST & live import-graph verification (`APIRouter`, `Base<Tag>Api`, Pydantic v2 models) — **60 / 60 PASS**
  - `java`: `javac` (Java 21) — **60 / 60 PASS**
  - `java-httpclient`: `javac` (Java 21 — zero-dependency JDK 21 `java.net.http.HttpClient` async `CompletableFuture<T>` + sync client SDK, fluent `ApiClient.builder()`, virtual-thread executor option, Java 21 `record` models & built-in RFC 8259 `JsonSupport`) — **60 / 60 PASS**
  - `java-server`: `javac` (Java 21 — zero-dependency `com.sun.net.httpserver.HttpServer`, JDK 21 virtual threads, `*ApiService` interfaces, `*ApiController` + `ApiRouter` dispatcher & `JsonSupport`) — **60 / 60 PASS**
  - `php`: `php -l` (PHP 8.3) — **60 / 60 PASS**
  - `php-server`: `php -l` (PHP 8.3 — zero-dependency strict `declare(strict_types=1)` `Router`, `*ApiHandlerInterface` + `*ApiController`, `ServerRequest`/`ServerResponse`, `ApiServerException` & `public/index.php`) — **60 / 60 PASS**
- **Live Docker Oracle Parity (Models + APIs + Operations + Fields):** Exact parity verified against `openapitools/openapi-generator-cli:latest` (`--network none`) across **all 9 upstream-matched targets (27 / 27 PASS)**:
  - `01_petstore_crud` (OpenAPI 3.0): **7 / 7 models, 2 / 2 APIs, 8 / 8 ops, 25 / 25 fields**
  - `25_swagger2_petstore` (Swagger 2.0 auto-upgraded): **6 / 6 models, 1 / 1 APIs, 4 / 4 ops, 18 / 18 fields**
  - `30_stress_200_endpoints` (200-endpoint enterprise spec): **250 / 250 models, 50 / 50 APIs, 200 / 200 ops, 1,000 / 1,000 fields**

### 15 / 15 Live End-to-End Runtime HTTP/MCP/CLI, Mock Server & Client↔Server Wire Interoperability Tests

Every primary generated client target is compiled and executed against an in-process Rust `TcpListener` mock HTTP server or live generated servers; live generated **`rust-axum`**, **`go-server`** (Go 1.22+ `net/http`), **`java-server`** (JDK 21 `com.sun.net.httpserver.HttpServer` + virtual threads), **`typescript-node-server`** (zero-dependency Node `node:http`), **`php-server`** (PHP 8.3 built-in HTTP server `php -S`), AND **`python-stdlib-server`** (zero-dependency Python 3.12+ `ThreadingHTTPServer`) servers are compiled, launched, and driven end-to-end by generated cross-language clients (`typescript-fetch`, `python`, async `python-httpx`, `go`, `rust`, and JDK 21 async/sync `java-httpclient`); the generated **`typescript-mcp-server`** JSON-RPC 2.0 AI tool server and standalone compiled **`rust-cli`** binary are driven live against `rust-axum`; **and** the built-in `openapi-generator-rs mock` server is driven live by generated `typescript-fetch`, `typescript-tanstack-query`, `python`, and `rust` SDKs (**220 live HTTP/MCP/CLI requests verified across 15 suites**):

| Target | Runtime Harness | Suites Verified | Live Requests | Contract Coverage | Status |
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
| `typescript-node-server <-> py-httpx+go+rs` | Live generated zero-dependency Node `node:http` `typescript-node-server` ↔ async `python-httpx` + Go `go` + Rust `rust` clients | Petstore Node TS Server ↔ Clients | **16** | **End-to-end 4-language wire interop**: async `python-httpx` creates & patches Pet #1 + places order → Go reads Pet #1, creates/filters/replaces Pet #2 & checks inventory → Rust reads Pet #1, creates/filters/deletes Pet #3 & verifies 404 | **PASS** |
| `php-server <-> ts+py-httpx` | Live generated PHP 8.3 `php-server` (`php -S`) ↔ Node `typescript-fetch` + async `python-httpx` clients | Petstore PHP Server ↔ Clients | **12** | **End-to-end 3-language wire interop**: TS creates & patches Pet #1 + places order → async `python-httpx` reads TS state, creates Pet #2, verifies repeated `?status=` query params, replaces, deletes & verifies 404 | **PASS** |
| `typescript-mcp-server <-> rust-axum` | Live generated `typescript-mcp-server` JSON-RPC 2.0 tool server ↔ live generated `rust-axum` binary | Petstore MCP Server ↔ Rust Server | **11** | **End-to-end MCP ↔ HTTP interop**: `initialize`, `ping`, `tools/list` with expanded JSON Schema `inputSchema`, `tools/call` (`POST`/`GET`/`PATCH`/`PUT`/`DELETE`/404), validation errors, JSON-RPC error codes & stdio framing | **PASS** |
| `java-httpclient <-> java-server+go-server` | Live generated JDK 21 `java-httpclient` (`HttpClient` + virtual threads) ↔ live generated `java-server` + `go-server` | Petstore Java Async/Sync Client ↔ Dual Servers | **20** | **End-to-end dual-server interop (10 vs `java-server` + 10 vs `go-server`)**: async `CompletableFuture.allOf` parallel calls, sync `PATCH`/`PUT`/`DELETE`, `ApiResponse<T>`, Bearer/APIKey/Basic auth & async 404 `ApiException` | **PASS** |
| `python-stdlib-server <-> java-httpclient+ts+go` | Live generated zero-dep Python 3.12+ `python-stdlib-server` (`ThreadingHTTPServer`) ↔ JDK 21 `java-httpclient` + Node `typescript-fetch` + Go `go` clients | Petstore Python Stdlib Server ↔ Clients | **16** | **End-to-end 4-language wire interop**: regex routing + `@dataclass`/`TypedDict` validation + 400/404 structured errors driven by JDK 21 `java-httpclient`, `typescript-fetch` & `go` clients over shared state | **PASS** |
| `rust-cli <-> rust-axum` | Standalone compiled `rust-cli` binary ↔ live generated `rust-axum` binary | Petstore Rust CLI ↔ Rust Server | **8** | **End-to-end CLI → HTTP wire interop**: real subprocess invocations (`--help`, `create-pet` ×2, `list-pets`, filtered `list-pets`, `get-pet-by-id`, `update-pet-status`, `delete-pet`, 404 non-zero exit) | **PASS** |

### Real JVM vs Rust End-to-End Benchmark (`./scripts/bench.sh`, release build)

End-to-end wall-clock latency & peak memory (spec load + Swagger 2.0 upgrade / parse + IR lowering + codegen + writing generated files to disk) compared against `docker run --rm --network none openapitools/openapi-generator-cli:latest`:

| Fixture | Spec Size | Target | Rust (`--release`) | Upstream JVM | Speedup | Rust RSS | JVM Peak Mem |
|---|---|---|---:|---:|---:|---:|---:|
| `01_petstore_crud` | 7 schemas, 8 ops | `typescript-fetch` | **2.32 ms** | 2,735 ms | **1,179x** | **4.9 MB** | 136 MB |
| `01_petstore_crud` | 7 schemas, 8 ops | `typescript-axios` | **2.28 ms** | 2,561 ms | **1,123x** | **4.9 MB** | 135 MB |
| `01_petstore_crud` | 7 schemas, 8 ops | `python` | **2.57 ms** | 2,459 ms | **956x** | **4.9 MB** | 141 MB |
| `01_petstore_crud` | 7 schemas, 8 ops | `go` | **2.82 ms** | 2,595 ms | **921x** | **4.8 MB** | 150 MB |
| `01_petstore_crud` | 7 schemas, 8 ops | `rust` | **2.28 ms** | 2,380 ms | **1,042x** | **4.5 MB** | 134 MB |
| `01_petstore_crud` | 7 schemas, 8 ops | `rust-axum` | **2.71 ms** | 2,472 ms | **911x** | **4.6 MB** | 190 MB |
| `01_petstore_crud` | 7 schemas, 8 ops | `python-fastapi` | **2.83 ms** | 2,527 ms | **894x** | **4.8 MB** | 141 MB |
| `01_petstore_crud` | 7 schemas, 8 ops | `java` | **3.43 ms** | 2,642 ms | **771x** | **4.6 MB** | 157 MB |
| `01_petstore_crud` | 7 schemas, 8 ops | `php` | **2.89 ms** | 2,436 ms | **842x** | **4.4 MB** | 138 MB |
| `25_swagger2_petstore` | 6 schemas, 4 ops (Swagger 2.0) | `typescript-fetch` | **1.74 ms** | 2,514 ms | **1,446x** | **4.8 MB** | 139 MB |
| `25_swagger2_petstore` | 6 schemas, 4 ops (Swagger 2.0) | `typescript-axios` | **2.13 ms** | 3,363 ms | **1,579x** | **4.8 MB** | 135 MB |
| `25_swagger2_petstore` | 6 schemas, 4 ops (Swagger 2.0) | `python` | **2.60 ms** | 3,392 ms | **1,303x** | **4.5 MB** | 137 MB |
| `25_swagger2_petstore` | 6 schemas, 4 ops (Swagger 2.0) | `go` | **2.46 ms** | 3,568 ms | **1,449x** | **4.2 MB** | 143 MB |
| `25_swagger2_petstore` | 6 schemas, 4 ops (Swagger 2.0) | `rust` | **2.65 ms** | 2,767 ms | **1,046x** | **4.4 MB** | 133 MB |
| `25_swagger2_petstore` | 6 schemas, 4 ops (Swagger 2.0) | `rust-axum` | **2.36 ms** | 2,847 ms | **1,207x** | **4.4 MB** | 191 MB |
| `25_swagger2_petstore` | 6 schemas, 4 ops (Swagger 2.0) | `python-fastapi` | **3.00 ms** | 2,529 ms | **844x** | **4.6 MB** | 138 MB |
| `25_swagger2_petstore` | 6 schemas, 4 ops (Swagger 2.0) | `java` | **2.94 ms** | 3,012 ms | **1,026x** | **4.6 MB** | 153 MB |
| `25_swagger2_petstore` | 6 schemas, 4 ops (Swagger 2.0) | `php` | **2.58 ms** | 3,058 ms | **1,183x** | **4.6 MB** | 136 MB |
| `30_stress_200_endpoints` | 250 schemas, 200 ops | `typescript-fetch` | **49.75 ms** | 5,344 ms | **107x** | **12.2 MB** | 215 MB |
| `30_stress_200_endpoints` | 250 schemas, 200 ops | `typescript-axios` | **41.76 ms** | 6,170 ms | **148x** | **12.1 MB** | 217 MB |
| `30_stress_200_endpoints` | 250 schemas, 200 ops | `python` | **48.92 ms** | 8,370 ms | **171x** | **12.2 MB** | 262 MB |
| `30_stress_200_endpoints` | 250 schemas, 200 ops | `go` | **58.55 ms** | 15,979 ms | **273x** | **12.0 MB** | 227 MB |
| `30_stress_200_endpoints` | 250 schemas, 200 ops | `rust` | **34.92 ms** | 20,922 ms | **599x** | **12.0 MB** | 231 MB |
| `30_stress_200_endpoints` | 250 schemas, 200 ops | `rust-axum` | **40.86 ms** | 6,921 ms | **169x** | **12.1 MB** | **1,132 MB** |
| `30_stress_200_endpoints` | 250 schemas, 200 ops | `python-fastapi` | **44.90 ms** | 9,903 ms | **221x** | **12.1 MB** | 248 MB |
| `30_stress_200_endpoints` | 250 schemas, 200 ops | `java` | **45.54 ms** | 27,604 ms | **606x** | **12.0 MB** | 281 MB |
| `30_stress_200_endpoints` | 250 schemas, 200 ops | `php` | **48.82 ms** | 47,662 ms | **976x** | **12.0 MB** | 246 MB |

Full corpus throughput: **618.56 ms** to lower and generate all 60 fixtures × 20 targets (**35,068 generated files** per pass; 350,680 files in 6.19 s over 10 iterations).

See [PARITY.md](./PARITY.md) for the full 60-fixture × 20-target (1,200-cell) scoreboard, 15/15 live HTTP/MCP/CLI, mock & client↔server interop report, and 27/27 live Docker oracle diff table.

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

### 2. Single-Target CLI Flags (Clients, CLIs, Servers & MCP Tool Servers)

```bash
# List all 20 available generators (12 clients/CLI + 8 servers/MCP)
openapi-generator-rs list

# Generate standalone zero-extra-dependency Rust CLI binary (one subcommand per operationId)
openapi-generator-rs generate -i openapi.yaml -g rust-cli -o ./cli-rs --package-name my_api_cli

# Generate zero-dependency Python 3.12+ HTTP server stubs (`ThreadingHTTPServer` + regex router + dataclass/TypedDict)
openapi-generator-rs generate -i openapi.yaml -g python-stdlib-server -o ./server-py-stdlib --package-name my_stdlib_server

# Generate zero-dependency TypeScript MCP JSON-RPC 2.0 AI tool server (`tools/list`, `tools/call`, stdio)
openapi-generator-rs generate -i openapi.yaml -g typescript-mcp-server -o ./mcp-server

# Generate zero-dependency JDK 21 async/sync `java.net.http.HttpClient` SDK (`CompletableFuture` + virtual threads)
openapi-generator-rs generate -i openapi.yaml -g java-httpclient -o ./sdk-java-httpclient --package-name com.example.client

# Generate zero-dependency Node.js TypeScript HTTP server stubs (`node:http` + typed handlers + router)
openapi-generator-rs generate -i openapi.yaml -g typescript-node-server -o ./server-node-ts

# Generate zero-dependency PHP 8.3 strict HTTP server stubs (`Router` + `*ApiHandlerInterface` + `public/index.php`)
openapi-generator-rs generate -i openapi.yaml -g php-server -o ./server-php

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
- [x] **20 production targets (12 clients/CLI + 8 servers/MCP):** `typescript-fetch`, `typescript-axios`, **`typescript-tanstack-query`** (TanStack Query v5 hooks + query key factories), **`typescript-zod`** (Zod v3/v4 runtime validation schemas + `z.infer` types + endpoint schemas), **`typescript-node-server`** (zero-dependency Node 22/24 `node:http` `ApiRouter`, typed `*ApiHandler` interfaces, `createRouter`/`createServer` & JSON/param extractors), **`typescript-mcp-server`** (zero-dependency TypeScript Model Context Protocol JSON-RPC 2.0 AI tool server with `initialize`, `ping`, `tools/list` expanded JSON Schemas, `tools/call` authenticated `fetch` proxy & stdio transport), `python` (stdlib dataclasses + `-p library=pydantic-v2`), **`python-httpx`** (Python 3.10+ `async def`, `httpx.AsyncClient` + offline `asyncio` fallback, PEP 484/604 hints, Pydantic-v2-compatible dataclass + `TypedDict` models & auth helpers), **`python-stdlib-server`** (zero-dependency Python 3.12+ `http.server.ThreadingHTTPServer`, regex route dispatcher, typed `@dataclass` + `TypedDict` models, JSON validation & structured `HttpError`), `go`, **`go-server`** (zero-dependency Go 1.22+ `net/http` `http.ServeMux` router, `*APIServicer`, `*APIController`, `Validate() error` & security extractors), `rust`, **`rust-axum`** (server stubs + typed router/extractors), **`rust-cli`** (standalone zero-extra-dependency runnable Rust CLI crate using only `serde`, `serde_json` & `std::net::TcpStream`, one subcommand per `operationId`, auth/param flags, JSON stdout & non-zero 4xx/5xx exits), **`python-fastapi`** (Pydantic v2 + `APIRouter` + abstract service interfaces), **`java`** (Java 21), **`java-httpclient`** (zero-dependency JDK 21 `java.net.http.HttpClient` async `CompletableFuture<T>` + sync SDK, fluent `ApiClient.builder()`, virtual-thread executor option & `JsonSupport`), **`java-server`** (zero-dependency JDK 21 `com.sun.net.httpserver.HttpServer` + virtual threads, `*ApiService` interfaces, `ApiRouter` & `JsonSupport`), **`php`** (PHP 8.2+), **`php-server`** (zero-dependency strict PHP 8.3 `Router`, `*ApiHandlerInterface` + `*ApiController`, `ServerRequest`/`ServerResponse` & `public/index.php`)
- [x] Multi-level & diamond `allOf` merging (preserving concrete types & `readOnly`/`writeOnly` metadata), `oneOf`/`anyOf` discriminated union narrowing helpers & inline enums, cyclic `$ref` chains (`Box<T>`/`Vec<T>` in Rust, pointer indirection in Go, `z.lazy` in Zod), Kubernetes CRD `x-kubernetes-preserve-unknown-fields` & merge/json patches, streaming NDJSON/`text/event-stream` SSE responses, OpenAPI 3.1 `webhooks`, `format: date-time | date | uuid | decimal | binary`
- [x] Adversarial naming & keyword escaping across all 20 targets (leading digits, hyphens, spaces, dots, `$`, language keywords, Go/Python/Java/Rust/TS/PHP stdlib & built-in shadowing, cross-tag deduplication), nullable/optional handling (Swagger 2.0 `x-nullable`, 3.0 `nullable: true`, 3.1 type arrays / `oneOf` null), query/path/header/cookie parameter serialization (`collectionFormat`/`style`/`explode`), empty `paths`/`components`, `204`/`304`/`text/plain` responses, multipart & binary bodies
- [x] Auth schemes (Bearer, API Key in header/query/cookie, OAuth2 flows, HTTP Basic, multi-security OR/AND combinations, per-operation `security: []` opt-out) and typed error responses
- [x] Hardened built-in OpenAPI mock server (`openapi-generator-rs mock`) with bounded HTTP line/header/body parsing (`400`/`413`/`414`/`431`), RFC 3986 path percent-decoding (`%2F`/`%20`/`+`), and header CRLF sanitization
- [x] Multi-file bundler (`openapi-generator-rs bundle`), strict validator/linter (`openapi-generator-rs validate`), and breaking-change contract diff (`openapi-generator-rs diff <old> <new> [--format json]`) with CI exit code `1` on breaking changes, optional↔required transitions, inline/array/map enum additions vs removals, and query `collectionFormat` changes
- [x] Drop-in CLI & enterprise config: `openapitools.json` batch mode (`generate` / `batch`), `-c <config.yaml|json>`, `-p k1=v1,k2=v2`, `--global-property models,apis`, `-t <template_dir>` template overrides (symlink-confined), `--skip-validate-spec`, `--dry-run`, `--allow-outside-root`, plus `npm/` wrapper scaffolding
- [x] Compiler + **15/15 live HTTP/MCP/CLI, mock & client↔server interop** verification gate: `tsc --noEmit --strict` (360 TS SDKs/servers/MCP), `py_compile` + AST/import (240 Python SDKs/servers), `go build && go vet` (120 Go packages), `cargo check -D warnings` (180 Rust crates), `javac` (180 Java 21 packages), `php -l` (120 PHP 8.3 packages), live generated `rust-axum`, `go-server`, `java-server`, `typescript-node-server`, `php-server`, `python-stdlib-server`, AND `typescript-mcp-server` servers ↔ generated `typescript-fetch`, `python`, async `python-httpx`, `go`, `rust`, JDK 21 `java-httpclient`, AND `rust-cli` clients/binaries, built-in `mock` ↔ generated SDKs (**220 total live requests**), and **27/27 live Docker oracle diffs**

---

## Workspace Layout

```text
openapi-generator-rs/
├── crates/
│   ├── openapi_generator-core/     # Pure Rust IR, Swagger 2.0 upgrader, OpenAPI 3.1/2020-12 lowering, bundler, validator, diff engine, mock server, config/templates, 20 generators + proptest
│   ├── openapi_generator-cli/      # Drop-in CLI binary (`generate`, `batch`, `bundle`, `validate`, `diff`, `mock`, `list`, `version`)
│   └── openapi_generator-parity/   # Differential oracle runner, compiler gates, 15/15 live HTTP/MCP/CLI/mock/client<->server interop tests, PARITY.md & benchmarks
├── npm/                            # Node.js / npm CLI wrapper scaffolding (`package.json`, `bin/openapi-generator-rs.js`)
├── parity/
│   ├── manifest.json               # 60-fixture × 20-target (1,200-cell) registry & categories
│   ├── parity-report.json          # Machine-readable parity scoreboard
│   └── fixtures/                   # 60 real-world + adversarial Swagger 2.0 & OpenAPI 3.0 / 3.1.0 specs (including 200-endpoint stress spec)
├── scripts/
│   ├── verify-parity.sh            # Complete verification gate (used by CI & agents)
│   ├── bench.sh                    # Upstream JVM vs Rust latency & peak RSS benchmark runner
│   ├── gen-stress-fixture.py       # Deterministic 80-endpoint / 120-schema stress spec generator
│   └── gen-stress-200-fixture.py   # Deterministic 200-endpoint / 250-schema enterprise stress spec generator
├── AGENTS.md                       # Rules & workflow for AI coding agents
├── PARITY.md                       # Auto-generated 1,200-cell parity scoreboard
└── .github/workflows/
    ├── ci.yml                      # Automated CI gate (RUSTFLAGS="-D warnings", 1,200 cells, 15/15 live HTTP/MCP/CLI/mock/client<->server interop)
    └── release.yml                 # Cross-platform release binaries (Linux, macOS, Windows + SHA256SUMS)
```

## Quickstart

```bash
cargo test --workspace
./scripts/verify-parity.sh
```

## License

[MIT](./LICENSE)

# openapi-generator-rs

> **Independent clean-room Rust reimplementation targeting compatibility with OpenAPITools/openapi-generator (Java/JVM).**
> Not affiliated with or endorsed by the upstream project or trademark holders.

Single-binary multi-language **Swagger 2.0 + OpenAPI 3.0 / 3.1.x (JSON Schema 2020-12) + Arazzo 1.0.0** client SDK, CLI, MCP AI tool server & HTTP server stub generator written in pure Rust (`#![forbid(unsafe_code)]`, zero `.unwrap()`/`.expect()` in library code, byte-for-byte deterministic output).
**Why:** `openapi-generator` requires a JVM, allocates 130–970+ MB RAM, and adds 4.3–25+ seconds of latency in CI across repositories.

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

- **Corpus Matrix Score:** **1,408 / 1,408 cells (100.0%)** — **64 / 64 Swagger 2.0 + OpenAPI 3.0 & 3.1.x fixtures** (including transparent Swagger 2.0 specs, full OpenAPI 3.1.0/3.1.1 / JSON Schema 2020-12 with `type: ["T", "null"]` & multi-type arrays, `const`, `prefixItems` tuples, `$defs`, numeric `exclusiveMinimum`/`exclusiveMaximum`, `contentMediaType`/`contentEncoding`, `jsonSchemaDialect` & webhooks, cursor/offset pagination + RFC 8288 `Link` headers + RFC 7807 `application/problem+json` error hierarchies, Stripe/GitHub-style deep polymorphic discriminated webhook catalogs, GraphQL-over-HTTP / JSON-RPC 2.0 / `application/x-ndjson` batch endpoints, multi-flow OAuth2 PKCE + `clientCredentials` + header/query/cookie API key matrix + `security: []` opt-out, multipart uploads & `text/event-stream` SSE streaming, multi-file `$ref` bundling, Kubernetes CRDs with `x-kubernetes-preserve-unknown-fields` & merge/json patches, massive 8-domain 66-schema / 43-op microservices mesh, financial payments & double-entry idempotency ledger, IoT telemetry & device-twin sensor unions, deeply recursive FHIR-style clinical documents, multi-tenant SaaS IAM/RBAC, 58-schema workflow automation DAG platform, AI/LLM chat completions & tool calling (`51_`), OTLP distributed tracing & observability (`52_`), multi-currency e-commerce cart/checkout/fulfillment (`53_`), OpenFinance PSD2 banking (`54_`), cloud container orchestration control-plane (`55_`), collaborative CRDT docs & comments (`56_`), autonomous fleet telemetry with GeoJSON `prefixItems` & `const`-discriminated vehicles (`57_`), CI/CD pipelines & artifacts with multipart/SSE/RFC 7807 (`58_`), multi-currency SaaS billing & proration (`59_`), knowledge graph & semantic vector search with recursive filter AST (`60_`), OpenAPI 3.1.1 energy-grid smart metering & dynamic tariffs (`61_`), clinical trials eCRF & 21 CFR Part 11 hash-chained audit logs (`62_`), cloud KMS envelope encryption & key rotation (`63_`), OpenAPI 3.1.1 multi-tenant event bus & HMAC webhook delivery (`64_`), 4-level `allOf` + discriminator polymorphism, `openapitools.json` batch generation, a 200-endpoint / 250-schema enterprise stress spec, and 5 adversarial torture fixtures) passing across all **22 verified targets** (**13 client / CLI SDKs + 9 server / MCP tool server generators**: `typescript-fetch`, `typescript-axios`, `typescript-tanstack-query`, `typescript-zod`, `typescript-node-server`, `typescript-mcp-server`, `python`, `python-httpx`, `python-stdlib-server`, `go`, `go-server`, `go-cli`, `rust`, `rust-axum`, `rust-cli`, `rust-mcp-server`, `python-fastapi`, `java`, `java-httpclient`, `java-server`, `php`, `php-server`).
- **Real Compiler Verification on Every Fixture (64 / 64 PASS per target):**
  - `typescript-fetch`: `tsc --noEmit --strict` — **64 / 64 PASS**
  - `typescript-axios`: `tsc --noEmit --strict` — **64 / 64 PASS**
  - `typescript-tanstack-query`: `tsc --noEmit --strict` (TanStack Query v5 hooks + query key factories) — **64 / 64 PASS**
  - `typescript-zod`: `tsc --noEmit --strict` (Zod v3/v4 schemas, `z.infer<typeof ...>`, recursive `z.lazy`, endpoint request/response schemas & auth helpers) — **64 / 64 PASS**
  - `typescript-node-server`: `tsc --noEmit --strict` (zero-dependency Node 22/24 `node:http` `ApiRouter`, typed `*ApiHandler` interfaces, `createRouter`/`createServer`, typed param/body extractors & `HttpError`) — **64 / 64 PASS**
  - `typescript-mcp-server`: `tsc --noEmit --strict` (zero-dependency TypeScript Model Context Protocol JSON-RPC 2.0 AI tool server: `initialize`, `ping`, `tools/list` with expanded JSON Schema `inputSchema`, `tools/call` forwarding via `fetch`, auth injection & stdio framing) — **64 / 64 PASS**
  - `python`: `python3 -m py_compile` + live `import openapi_client` + `-p library=pydantic-v2` syntax check — **64 / 64 PASS**
  - `python-httpx`: `python3 -m py_compile` + live `import openapi_client` + `-p library=pydantic-v2` syntax check (Python 3.10+ `async def`, `httpx.AsyncClient` + offline `asyncio` fallback, PEP 484/604 hints, Pydantic-v2-compatible dataclass + `TypedDict` models, auth helpers) — **64 / 64 PASS**
  - `python-stdlib-server`: `python3 -m py_compile` + live import & router verification (zero-dependency Python 3.12+ `http.server.ThreadingHTTPServer`, regex route dispatcher, typed `@dataclass` + `TypedDict` models, JSON request validation & structured `HttpError`) — **64 / 64 PASS**
  - `go`: `go build ./... && go vet ./...` (Go 1.26) — **64 / 64 PASS**
  - `go-server`: `go build ./... && go vet ./...` (zero-dependency Go 1.22+ `net/http` `http.ServeMux` router, `*APIServicer` interfaces, `*APIController` adapters, `Validate() error` & security extractors) — **64 / 64 PASS**
  - `go-cli`: `go build ./... && go vet ./...` (zero-external-dependency Go 1.22+ standalone CLI package `cmd/<pkg>/main.go` + `internal/cli/*`, one subcommand per `operationId`, auth/param/body flags, pretty JSON stdout & non-zero 4xx/5xx exits) — **64 / 64 PASS**
  - `rust`: `cargo check --workspace --offline` under `RUSTFLAGS="-D warnings"` (`#![forbid(unsafe_code)]`, zero warnings) — **64 / 64 PASS**
  - `rust-axum`: `cargo check --workspace --offline` under `RUSTFLAGS="-D warnings"` (`#![forbid(unsafe_code)]`, typed traits + extractors + router) — **64 / 64 PASS**
  - `rust-cli`: `cargo check --workspace --offline` under `RUSTFLAGS="-D warnings"` (`#![forbid(unsafe_code)]`, standalone runnable Rust CLI crate using only `serde`, `serde_json` & `std::net::TcpStream`, one subcommand per `operationId`, auth/param flags, JSON stdout & non-zero 4xx/5xx exits) — **64 / 64 PASS**
  - `rust-mcp-server`: `cargo check --workspace --offline` under `RUSTFLAGS="-D warnings"` (`#![forbid(unsafe_code)]`, standalone zero-extra-dependency Rust Model Context Protocol JSON-RPC 2.0 STDIO AI tool server crate using only `serde`, `serde_json` & `std::net::TcpStream`: `initialize`, `ping`, `tools/list` with resolved JSON Schema `inputSchema`, `tools/call` live HTTP proxy & auth injection) — **64 / 64 PASS**
  - `python-fastapi`: `python3 -m py_compile` + AST & live import-graph verification (`APIRouter`, `Base<Tag>Api`, Pydantic v2 models) — **64 / 64 PASS**
  - `java`: `javac` (Java 21) — **64 / 64 PASS**
  - `java-httpclient`: `javac` (Java 21 — zero-dependency JDK 21 `java.net.http.HttpClient` async `CompletableFuture<T>` + sync client SDK, fluent `ApiClient.builder()`, virtual-thread executor option, Java 21 `record` models & built-in RFC 8259 `JsonSupport`) — **64 / 64 PASS**
  - `java-server`: `javac` (Java 21 — zero-dependency `com.sun.net.httpserver.HttpServer`, JDK 21 virtual threads, `*ApiService` interfaces, `*ApiController` + `ApiRouter` dispatcher & `JsonSupport`) — **64 / 64 PASS**
  - `php`: `php -l` (PHP 8.3) — **64 / 64 PASS**
  - `php-server`: `php -l` (PHP 8.3 — zero-dependency strict `declare(strict_types=1)` `Router`, `*ApiHandlerInterface` + `*ApiController`, `ServerRequest`/`ServerResponse`, `ApiServerException` & `public/index.php`) — **64 / 64 PASS**
- **Live Docker Oracle Parity (Models + APIs + Operations + Fields):** Exact parity verified against `openapitools/openapi-generator-cli:latest` (`--network none`) across **all 9 upstream-matched targets (27 / 27 PASS)**:
  - `01_petstore_crud` (OpenAPI 3.0): **7 / 7 models, 2 / 2 APIs, 8 / 8 ops, 25 / 25 fields**
  - `25_swagger2_petstore` (Swagger 2.0 auto-upgraded): **6 / 6 models, 1 / 1 APIs, 4 / 4 ops, 18 / 18 fields**
  - `30_stress_200_endpoints` (200-endpoint enterprise spec): **250 / 250 models, 50 / 50 APIs, 200 / 200 ops, 1,000 / 1,000 fields**

### 17 / 17 Live End-to-End Runtime HTTP/MCP/CLI/STDIO, Mock Server & Client↔Server Wire Interoperability Tests

Every primary generated client target is compiled and executed against an in-process Rust `TcpListener` mock HTTP server or live generated servers; live generated **`rust-axum`**, **`go-server`** (Go 1.22+ `net/http`), **`java-server`** (JDK 21 `com.sun.net.httpserver.HttpServer` + virtual threads), **`typescript-node-server`** (zero-dependency Node `node:http`), **`php-server`** (PHP 8.3 built-in HTTP server `php -S`), AND **`python-stdlib-server`** (zero-dependency Python 3.12+ `ThreadingHTTPServer`) servers are compiled, launched, and driven end-to-end by generated cross-language clients (`typescript-fetch`, `python`, async `python-httpx`, `go`, `rust`, and JDK 21 async/sync `java-httpclient`); BOTH generated **`typescript-mcp-server`** and standalone compiled **`rust-mcp-server`** JSON-RPC 2.0 STDIO AI tool servers are driven live against `rust-axum`; standalone compiled **`rust-cli`** (↔ `rust-axum`) AND **`go-cli`** (↔ `go-server`) binaries execute full CRUD + 404 non-zero exit flows live; **and** the built-in `openapi-generator-rs mock` server is driven live by generated `typescript-fetch`, `typescript-tanstack-query`, `python`, and `rust` SDKs (**238 live HTTP/MCP/CLI/STDIO requests verified across 17 suites**):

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
| `rust-mcp-server <-> rust-axum` | Standalone compiled `rust-mcp-server` STDIO binary ↔ live generated `rust-axum` binary | Petstore Rust MCP Server ↔ Rust Server | **10** | **End-to-end STDIO JSON-RPC 2.0 → HTTP interop**: `initialize`, `notifications/initialized`, `ping`, `tools/list` with resolved `inputSchema`, `tools/call` (`createPet` ×2, filtered `listPets`, `getPetById`, `updatePetStatus`, `deletePet`, 404 `isError`) | **PASS** |
| `go-cli <-> go-server` | Standalone compiled `go-cli` binary ↔ live generated `go-server` (Go 1.22+ `net/http`) | Petstore Go CLI ↔ Go Server | **8** | **End-to-end CLI → HTTP wire interop**: real subprocess invocations (`--help`, `create-pet` ×2, `list-pets`, filtered `list-pets`, `get-pet-by-id`, `update-pet-status`, `delete-pet`, 404 non-zero exit) | **PASS** |

### Real JVM vs Rust End-to-End Benchmark (`./scripts/bench.sh`, release build)

End-to-end wall-clock latency & peak memory (spec load + Swagger 2.0 upgrade / parse + IR lowering + codegen + writing generated files to disk) compared against `docker run --rm --network none openapitools/openapi-generator-cli:latest`:

| Fixture | Spec Size | Target | Rust (`--release`) | Upstream JVM | Speedup | Rust RSS | JVM Peak Mem |
|---|---|---|---:|---:|---:|---:|---:|
| `01_petstore_crud` | 7 schemas, 8 ops | `typescript-fetch` | **3.72 ms** | 5,033 ms | **1,353x** | **4.9 MB** | 138 MB |
| `01_petstore_crud` | 7 schemas, 8 ops | `typescript-axios` | **7.02 ms** | 5,670 ms | **807x** | **4.9 MB** | 133 MB |
| `01_petstore_crud` | 7 schemas, 8 ops | `python` | **3.35 ms** | 5,110 ms | **1,526x** | **4.9 MB** | 138 MB |
| `01_petstore_crud` | 7 schemas, 8 ops | `go` | **4.40 ms** | 7,065 ms | **1,606x** | **4.5 MB** | 142 MB |
| `01_petstore_crud` | 7 schemas, 8 ops | `rust` | **7.09 ms** | 5,680 ms | **801x** | **4.6 MB** | 132 MB |
| `01_petstore_crud` | 7 schemas, 8 ops | `rust-axum` | **4.91 ms** | 14,688 ms | **2,991x** | **4.9 MB** | 250 MB |
| `01_petstore_crud` | 7 schemas, 8 ops | `python-fastapi` | **3.53 ms** | 12,748 ms | **3,611x** | **4.9 MB** | 143 MB |
| `01_petstore_crud` | 7 schemas, 8 ops | `java` | **7.12 ms** | 24,485 ms | **3,441x** | **4.9 MB** | 154 MB |
| `01_petstore_crud` | 7 schemas, 8 ops | `php` | **10.33 ms** | 25,725 ms | **2,491x** | **4.5 MB** | 139 MB |
| `25_swagger2_petstore` | 6 schemas, 4 ops (Swagger 2.0) | `typescript-fetch` | **4.48 ms** | 4,783 ms | **1,068x** | **4.8 MB** | 138 MB |
| `25_swagger2_petstore` | 6 schemas, 4 ops (Swagger 2.0) | `typescript-axios` | **9.46 ms** | 5,471 ms | **578x** | **4.9 MB** | 134 MB |
| `25_swagger2_petstore` | 6 schemas, 4 ops (Swagger 2.0) | `python` | **3.45 ms** | 6,023 ms | **1,745x** | **4.8 MB** | 142 MB |
| `25_swagger2_petstore` | 6 schemas, 4 ops (Swagger 2.0) | `go` | **15.37 ms** | 6,124 ms | **398x** | **4.6 MB** | 140 MB |
| `25_swagger2_petstore` | 6 schemas, 4 ops (Swagger 2.0) | `rust` | **2.48 ms** | 6,297 ms | **2,537x** | **4.6 MB** | 136 MB |
| `25_swagger2_petstore` | 6 schemas, 4 ops (Swagger 2.0) | `rust-axum` | **5.92 ms** | 16,045 ms | **2,710x** | **4.6 MB** | 180 MB |
| `25_swagger2_petstore` | 6 schemas, 4 ops (Swagger 2.0) | `python-fastapi` | **6.51 ms** | 4,582 ms | **703x** | **4.9 MB** | 139 MB |
| `25_swagger2_petstore` | 6 schemas, 4 ops (Swagger 2.0) | `java` | **4.19 ms** | 4,684 ms | **1,117x** | **4.8 MB** | 152 MB |
| `25_swagger2_petstore` | 6 schemas, 4 ops (Swagger 2.0) | `php` | **2.90 ms** | 4,321 ms | **1,492x** | **4.8 MB** | 139 MB |
| `30_stress_200_endpoints` | 250 schemas, 200 ops | `typescript-fetch` | **49.70 ms** | 6,931 ms | **139x** | **12.2 MB** | 215 MB |
| `30_stress_200_endpoints` | 250 schemas, 200 ops | `typescript-axios` | **51.05 ms** | 6,354 ms | **124x** | **12.2 MB** | 217 MB |
| `30_stress_200_endpoints` | 250 schemas, 200 ops | `python` | **47.04 ms** | 8,386 ms | **178x** | **12.1 MB** | 219 MB |
| `30_stress_200_endpoints` | 250 schemas, 200 ops | `go` | **65.80 ms** | 9,122 ms | **139x** | **11.9 MB** | 235 MB |
| `30_stress_200_endpoints` | 250 schemas, 200 ops | `rust` | **46.02 ms** | 4,896 ms | **106x** | **11.9 MB** | 223 MB |
| `30_stress_200_endpoints` | 250 schemas, 200 ops | `rust-axum` | **48.93 ms** | 5,923 ms | **121x** | **12.1 MB** | **970 MB** |
| `30_stress_200_endpoints` | 250 schemas, 200 ops | `python-fastapi` | **55.41 ms** | 5,570 ms | **101x** | **12.2 MB** | 250 MB |
| `30_stress_200_endpoints` | 250 schemas, 200 ops | `java` | **66.80 ms** | 11,466 ms | **172x** | **12.1 MB** | 274 MB |
| `30_stress_200_endpoints` | 250 schemas, 200 ops | `php` | **41.47 ms** | 5,913 ms | **143x** | **12.2 MB** | 248 MB |

Full corpus throughput: **890.59 ms** to lower and generate all 64 fixtures × 22 targets (**39,925 generated files** per pass; 399,250 files in 8.91 s over 10 iterations).

See [PARITY.md](./PARITY.md) for the full 64-fixture × 22-target (1,408-cell) scoreboard, 17/17 live HTTP/MCP/CLI/STDIO, mock & client↔server interop report, and 27/27 live Docker oracle diff table.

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

### 2. Single-Target CLI Flags (Clients, CLIs, Servers, MCP Tool Servers & Arazzo 1.0)

```bash
# List all 22 available generators (13 clients/CLIs + 9 servers/MCP)
openapi-generator-rs list

# Generate standalone zero-extra-dependency Rust MCP JSON-RPC 2.0 STDIO AI tool server
openapi-generator-rs generate -i openapi.yaml -g rust-mcp-server -o ./mcp-server-rs --package-name my_api_mcp

# Generate zero-external-dependency Go 1.22+ standalone CLI (one subcommand per operationId)
openapi-generator-rs generate -i openapi.yaml -g go-cli -o ./cli-go --package-name myapicli

# Validate an OpenAPI Initiative Arazzo 1.0.0 multi-step workflow + cross-spec operation links
openapi-generator-rs validate-arazzo parity/fixtures/arazzo_petstore_workflow.yaml --format json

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

- [x] **Swagger 2.0 + OpenAPI 3.0.x & 3.1.x (JSON Schema 2020-12)** YAML/JSON parsing, transparent Swagger 2.0 → 3.0 upgrader (`basePath: "/"` normalization, `collectionFormat: multi|csv|pipes|ssv|tsv`, multipart file arrays), full JSON Schema 2020-12 (`type: ["T", "null"]` & multi-type unions, `const`, `prefixItems` tuples, `$defs` root/nested/recursive, numeric `exclusiveMinimum`/`exclusiveMaximum`, `contentMediaType`/`contentEncoding`, `jsonSchemaDialect`), RFC 6901 same-document `$ref` AND multi-file relative `$ref` resolution (`openapi-generator-rs bundle`) with cycle detection and strict path-traversal & output-directory confinement (rejecting `..`, backslash/NUL injection, and symlink escapes)
- [x] **22 production targets (13 clients/CLIs + 9 servers/MCP):** `typescript-fetch`, `typescript-axios`, **`typescript-tanstack-query`** (TanStack Query v5 hooks + query key factories), **`typescript-zod`** (Zod v3/v4 runtime validation schemas + `z.infer` types + endpoint schemas), **`typescript-node-server`** (zero-dependency Node 22/24 `node:http` `ApiRouter`, typed `*ApiHandler` interfaces, `createRouter`/`createServer` & JSON/param extractors), **`typescript-mcp-server`** (zero-dependency TypeScript Model Context Protocol JSON-RPC 2.0 AI tool server with `initialize`, `ping`, `tools/list` expanded JSON Schemas, `tools/call` authenticated `fetch` proxy & stdio transport), `python` (stdlib dataclasses + `-p library=pydantic-v2`), **`python-httpx`** (Python 3.10+ `async def`, `httpx.AsyncClient` + offline `asyncio` fallback, PEP 484/604 hints, Pydantic-v2-compatible dataclass + `TypedDict` models & auth helpers), **`python-stdlib-server`** (zero-dependency Python 3.12+ `http.server.ThreadingHTTPServer`, regex route dispatcher, typed `@dataclass` + `TypedDict` models, JSON validation & structured `HttpError`), `go`, **`go-server`** (zero-dependency Go 1.22+ `net/http` `http.ServeMux` router, `*APIServicer`, `*APIController`, `Validate() error` & security extractors), **`go-cli`** (zero-external-dependency Go 1.22+ standalone CLI package `cmd/<pkg>/main.go` + `internal/cli/*`, one subcommand per `operationId`, auth/param/body flags, pretty JSON stdout & non-zero 4xx/5xx exits), `rust`, **`rust-axum`** (server stubs + typed router/extractors), **`rust-cli`** (standalone zero-extra-dependency runnable Rust CLI crate using only `serde`, `serde_json` & `std::net::TcpStream`, one subcommand per `operationId`, auth/param flags, JSON stdout & non-zero 4xx/5xx exits), **`rust-mcp-server`** (standalone zero-extra-dependency Rust Model Context Protocol JSON-RPC 2.0 STDIO AI tool server crate using only `serde`, `serde_json` & `std::net::TcpStream`, `#![forbid(unsafe_code)]`, resolved JSON Schema `inputSchema` & authenticated `tools/call` HTTP forwarding), **`python-fastapi`** (Pydantic v2 + `APIRouter` + abstract service interfaces), **`java`** (Java 21), **`java-httpclient`** (zero-dependency JDK 21 `java.net.http.HttpClient` async `CompletableFuture<T>` + sync SDK, fluent `ApiClient.builder()`, virtual-thread executor option & `JsonSupport`), **`java-server`** (zero-dependency JDK 21 `com.sun.net.httpserver.HttpServer` + virtual threads, `*ApiService` interfaces, `ApiRouter` & `JsonSupport`), **`php`** (PHP 8.2+), **`php-server`** (zero-dependency strict PHP 8.3 `Router`, `*ApiHandlerInterface` + `*ApiController`, `ServerRequest`/`ServerResponse` & `public/index.php`)
- [x] Multi-level & diamond `allOf` merging (preserving concrete types & `readOnly`/`writeOnly` metadata), `oneOf`/`anyOf` discriminated union narrowing helpers & inline enums, cyclic `$ref` chains (`Box<T>`/`Vec<T>` in Rust, pointer indirection in Go, `z.lazy` in Zod), Kubernetes CRD `x-kubernetes-preserve-unknown-fields` & merge/json patches, streaming NDJSON/`text/event-stream` SSE responses, OpenAPI 3.1 `webhooks`, `format: date-time | date | uuid | decimal | binary`
- [x] Adversarial naming & keyword escaping across all 22 targets (leading digits, hyphens, spaces, dots, `$`, language keywords, Go/Python/Java/Rust/TS/PHP stdlib & built-in shadowing, cross-tag deduplication), nullable/optional handling (Swagger 2.0 `x-nullable`, 3.0 `nullable: true`, 3.1 type arrays / `oneOf` null), query/path/header/cookie parameter serialization (`collectionFormat`/`style`/`explode`), empty `paths`/`components`, `204`/`304`/`text/plain` responses, multipart & binary bodies
- [x] Auth schemes (Bearer, API Key in header/query/cookie, OAuth2 flows, HTTP Basic, multi-security OR/AND combinations, per-operation `security: []` opt-out) and typed error responses
- [x] Hardened built-in OpenAPI mock server (`openapi-generator-rs mock`) with bounded HTTP line/header/body parsing (`400`/`413`/`414`/`431`), RFC 3986 path percent-decoding (`%2F`/`%20`/`+`), and header CRLF sanitization
- [x] Multi-file bundler (`openapi-generator-rs bundle`), strict validator/linter (`openapi-generator-rs validate`), **Arazzo 1.0.0 multi-step workflow validator** (`openapi-generator-rs validate-arazzo [--format json]`: cross-spec `operationId`/`operationPath` verification, runtime expression & RFC 6901 pointer validation, `successCriteria`, acyclic step/workflow DAG checks), and breaking-change contract diff (`openapi-generator-rs diff <old> <new> [--format json]`) with CI exit code `1` on breaking changes, optional↔required transitions, inline/array/map enum additions vs removals, and query `collectionFormat` changes
- [x] Drop-in CLI & enterprise config: `openapitools.json` batch mode (`generate` / `batch`), `-c <config.yaml|json>`, `-p k1=v1,k2=v2`, `--global-property models,apis`, `-t <template_dir>` template overrides (symlink-confined), `--skip-validate-spec`, `--dry-run`, `--allow-outside-root`, plus `npm/` wrapper scaffolding
- [x] Compiler + **17/17 live HTTP/MCP/CLI/STDIO, mock & client↔server interop** verification gate: `tsc --noEmit --strict` (384 TS SDKs/servers/MCP), `py_compile` + AST/import (256 Python SDKs/servers), `go build && go vet` (192 Go packages), `cargo check -D warnings` (256 Rust crates), `javac` (192 Java 21 packages), `php -l` (128 PHP 8.3 packages), live generated `rust-axum`, `go-server`, `java-server`, `typescript-node-server`, `php-server`, `python-stdlib-server`, `typescript-mcp-server`, AND `rust-mcp-server` servers ↔ generated `typescript-fetch`, `python`, async `python-httpx`, `go`, `rust`, JDK 21 `java-httpclient`, `rust-cli`, AND `go-cli` clients/binaries, built-in `mock` ↔ generated SDKs (**238 total live requests**), and **27/27 live Docker oracle diffs**

---

## Workspace Layout

```text
openapi-generator-rs/
├── crates/
│   ├── openapi_generator-core/     # Pure Rust IR, Swagger 2.0 upgrader, OpenAPI 3.1/2020-12 lowering, Arazzo 1.0.0 validator, bundler, validator, diff engine, mock server, config/templates, 22 generators + proptest
│   ├── openapi_generator-cli/      # Drop-in CLI binary (`generate`, `batch`, `bundle`, `validate`, `validate-arazzo`, `diff`, `mock`, `list`, `version`)
│   └── openapi_generator-parity/   # Differential oracle runner, compiler gates, 17/17 live HTTP/MCP/CLI/STDIO/mock/client<->server interop tests, PARITY.md & benchmarks
├── npm/                            # Node.js / npm CLI wrapper scaffolding (`package.json`, `bin/openapi-generator-rs.js`)
├── parity/
│   ├── manifest.json               # 64-fixture × 22-target (1,408-cell) registry & categories
│   ├── parity-report.json          # Machine-readable parity scoreboard
│   └── fixtures/                   # 64 real-world + adversarial Swagger 2.0 & OpenAPI 3.0 / 3.1.x specs (+ Arazzo 1.0 workflow & 200-endpoint stress spec)
├── scripts/
│   ├── verify-parity.sh            # Complete verification gate (used by CI & agents)
│   ├── bench.sh                    # Upstream JVM vs Rust latency & peak RSS benchmark runner
│   ├── gen-stress-fixture.py       # Deterministic 80-endpoint / 120-schema stress spec generator
│   └── gen-stress-200-fixture.py   # Deterministic 200-endpoint / 250-schema enterprise stress spec generator
├── AGENTS.md                       # Rules & workflow for AI coding agents
├── PARITY.md                       # Auto-generated 1,408-cell parity scoreboard
└── .github/workflows/
    ├── ci.yml                      # Automated CI gate (RUSTFLAGS="-D warnings", 1,408 cells, 17/17 live HTTP/MCP/CLI/STDIO/mock/client<->server interop)
    └── release.yml                 # Cross-platform release binaries (Linux, macOS, Windows + SHA256SUMS)
```

## Quickstart

```bash
cargo test --workspace
./scripts/verify-parity.sh
```

## License

[MIT](./LICENSE)

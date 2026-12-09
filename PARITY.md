# Parity Scoreboard — openapi-generator-rs

Upstream target: `OpenAPITools/openapi-generator (Java/JVM)`

**Corpus Matrix Score:** `210/210` cells (100.0%) — `30/30` fixtures passing across all 7 targets (`typescript-fetch`, `typescript-axios`, `python`, `go`, `rust`, `rust-axum`, `python-fastapi`)

### Compiler & Runtime Verification Gates

- **TypeScript (`typescript-fetch` + `typescript-axios`, `tsc --noEmit --strict`):** Version 7.0.2
- **Node.js (live mock HTTP & client<->server runtime execution):** v24.22.3
- **Python (`python` + `python-fastapi`, `py_compile` + AST/import + `library=pydantic-v2` + live runtime):** Python 3.12.3
- **Go:** `go build ./... && go vet ./...` via Docker (`golang:1.26-bookworm`, `--network none`)
- **Rust (`rust` + `rust-axum`, `cargo check --workspace --offline`, `RUSTFLAGS="-D warnings"`, `#![forbid(unsafe_code)]`):** rustc 1.100.1 (20ddd0171 2026-11-25)

| # | Fixture | Category | Models | Ops | `typescript-fetch` | `typescript-axios` | `python` | `go` | `rust` | `rust-axum` | `python-fastapi` |
|---|---|---|---:|---:|---|---|---|---|---|---|---|
| 1 | `01_petstore_crud` | CRUD & Enums | 7 | 8 | PASS (0.28 ms, tsc ✓) | PASS (0.27 ms, tsc ✓) | PASS (0.23 ms, py_compile + import + pydantic ✓) | PASS (0.33 ms, go build+vet ✓) | PASS (0.19 ms, cargo check ✓) | PASS (0.25 ms, cargo check ✓) | PASS (0.17 ms, py_compile + AST/import ✓) |
| 2 | `02_billing_invoicing` | Nested Refs & Pagination | 11 | 5 | PASS (0.32 ms, tsc ✓) | PASS (0.31 ms, tsc ✓) | PASS (0.50 ms, py_compile + import + pydantic ✓) | PASS (0.60 ms, go build+vet ✓) | PASS (0.28 ms, cargo check ✓) | PASS (0.32 ms, cargo check ✓) | PASS (0.29 ms, py_compile + AST/import ✓) |
| 3 | `03_allof_inheritance` | allOf Composition | 6 | 3 | PASS (0.21 ms, tsc ✓) | PASS (0.23 ms, tsc ✓) | PASS (0.31 ms, py_compile + import + pydantic ✓) | PASS (0.50 ms, go build+vet ✓) | PASS (0.15 ms, cargo check ✓) | PASS (0.16 ms, cargo check ✓) | PASS (0.14 ms, py_compile + AST/import ✓) |
| 4 | `04_oneof_anyof_discriminator` | Polymorphism | 12 | 4 | PASS (0.32 ms, tsc ✓) | PASS (0.43 ms, tsc ✓) | PASS (0.23 ms, py_compile + import + pydantic ✓) | PASS (0.53 ms, go build+vet ✓) | PASS (0.32 ms, cargo check ✓) | PASS (0.34 ms, cargo check ✓) | PASS (0.33 ms, py_compile + AST/import ✓) |
| 5 | `05_nullable_openapi31` | OpenAPI 3.1 Nullability | 4 | 2 | PASS (0.24 ms, tsc ✓) | PASS (0.23 ms, tsc ✓) | PASS (0.21 ms, py_compile + import + pydantic ✓) | PASS (0.32 ms, go build+vet ✓) | PASS (0.17 ms, cargo check ✓) | PASS (0.17 ms, cargo check ✓) | PASS (0.15 ms, py_compile + AST/import ✓) |
| 6 | `06_nullable_openapi30` | OpenAPI 3.0 Nullability | 4 | 2 | PASS (0.77 ms, tsc ✓) | PASS (0.23 ms, tsc ✓) | PASS (0.19 ms, py_compile + import + pydantic ✓) | PASS (0.55 ms, go build+vet ✓) | PASS (0.15 ms, cargo check ✓) | PASS (0.17 ms, cargo check ✓) | PASS (0.15 ms, py_compile + AST/import ✓) |
| 7 | `07_recursive_refs` | Recursive Graphs | 5 | 4 | PASS (0.37 ms, tsc ✓) | PASS (0.32 ms, tsc ✓) | PASS (0.24 ms, py_compile + import + pydantic ✓) | PASS (0.38 ms, go build+vet ✓) | PASS (0.21 ms, cargo check ✓) | PASS (0.26 ms, cargo check ✓) | PASS (0.23 ms, py_compile + AST/import ✓) |
| 8 | `08_additional_properties` | Typed Dictionaries | 4 | 3 | PASS (0.25 ms, tsc ✓) | PASS (0.23 ms, tsc ✓) | PASS (0.33 ms, py_compile + import + pydantic ✓) | PASS (0.33 ms, go build+vet ✓) | PASS (0.18 ms, cargo check ✓) | PASS (0.19 ms, cargo check ✓) | PASS (0.18 ms, py_compile + AST/import ✓) |
| 9 | `09_security_schemes` | Security Schemes | 3 | 5 | PASS (0.26 ms, tsc ✓) | PASS (0.29 ms, tsc ✓) | PASS (0.18 ms, py_compile + import + pydantic ✓) | PASS (0.24 ms, go build+vet ✓) | PASS (0.13 ms, cargo check ✓) | PASS (0.13 ms, cargo check ✓) | PASS (0.16 ms, py_compile + AST/import ✓) |
| 10 | `10_multipart_binary` | Multipart & Binary | 2 | 7 | PASS (0.24 ms, tsc ✓) | PASS (0.24 ms, tsc ✓) | PASS (0.23 ms, py_compile + import + pydantic ✓) | PASS (0.39 ms, go build+vet ✓) | PASS (0.23 ms, cargo check ✓) | PASS (0.28 ms, cargo check ✓) | PASS (0.24 ms, py_compile + AST/import ✓) |
| 11 | `11_error_responses` | Error Typing | 7 | 3 | PASS (0.28 ms, tsc ✓) | PASS (0.40 ms, tsc ✓) | PASS (0.30 ms, py_compile + import + pydantic ✓) | PASS (0.50 ms, go build+vet ✓) | PASS (0.23 ms, cargo check ✓) | PASS (0.28 ms, cargo check ✓) | PASS (0.25 ms, py_compile + AST/import ✓) |
| 12 | `12_reserved_keywords` | Keyword Escaping | 2 | 3 | PASS (0.27 ms, tsc ✓) | PASS (0.30 ms, tsc ✓) | PASS (0.22 ms, py_compile + import + pydantic ✓) | PASS (3.68 ms, go build+vet ✓) | PASS (0.23 ms, cargo check ✓) | PASS (0.88 ms, cargo check ✓) | PASS (0.29 ms, py_compile + AST/import ✓) |
| 13 | `13_issue_tracker` | Reusable Components | 8 | 6 | PASS (0.95 ms, tsc ✓) | PASS (0.48 ms, tsc ✓) | PASS (0.49 ms, py_compile + import + pydantic ✓) | PASS (0.71 ms, go build+vet ✓) | PASS (0.33 ms, cargo check ✓) | PASS (0.40 ms, cargo check ✓) | PASS (0.35 ms, py_compile + AST/import ✓) |
| 14 | `14_ecommerce_inline_models` | Inline Hoisting | 9 | 4 | PASS (0.42 ms, tsc ✓) | PASS (0.61 ms, tsc ✓) | PASS (0.29 ms, py_compile + import + pydantic ✓) | PASS (0.61 ms, go build+vet ✓) | PASS (1.01 ms, cargo check ✓) | PASS (0.45 ms, cargo check ✓) | PASS (0.34 ms, py_compile + AST/import ✓) |
| 15 | `15_events_webhooks_31` | Webhooks & Int Enums | 6 | 4 | PASS (0.37 ms, tsc ✓) | PASS (0.31 ms, tsc ✓) | PASS (0.16 ms, py_compile + import + pydantic ✓) | PASS (0.45 ms, go build+vet ✓) | PASS (0.20 ms, cargo check ✓) | PASS (0.26 ms, cargo check ✓) | PASS (0.23 ms, py_compile + AST/import ✓) |
| 16 | `16_stress_80_endpoints` | Scale & Stress | 120 | 80 | PASS (7.79 ms, tsc ✓) | PASS (5.34 ms, tsc ✓) | PASS (4.09 ms, py_compile + import + pydantic ✓) | PASS (10.94 ms, go build+vet ✓) | PASS (5.51 ms, cargo check ✓) | PASS (7.04 ms, cargo check ✓) | PASS (4.39 ms, py_compile + AST/import ✓) |
| 17 | `17_multifile_refs` | Multi-File $ref | 9 | 3 | PASS (0.36 ms, tsc ✓) | PASS (0.39 ms, tsc ✓) | PASS (0.31 ms, py_compile + import + pydantic ✓) | PASS (0.60 ms, go build+vet ✓) | PASS (0.27 ms, cargo check ✓) | PASS (0.33 ms, cargo check ✓) | PASS (0.29 ms, py_compile + AST/import ✓) |
| 18 | `18_webhooks_31` | OpenAPI 3.1 Webhooks | 7 | 6 | PASS (0.43 ms, tsc ✓) | PASS (0.44 ms, tsc ✓) | PASS (0.39 ms, py_compile + import + pydantic ✓) | PASS (0.52 ms, go build+vet ✓) | PASS (0.25 ms, cargo check ✓) | PASS (0.27 ms, cargo check ✓) | PASS (0.28 ms, py_compile + AST/import ✓) |
| 19 | `19_deep_polymorphism` | Deep Polymorphism | 12 | 3 | PASS (0.63 ms, tsc ✓) | PASS (0.76 ms, tsc ✓) | PASS (0.29 ms, py_compile + import + pydantic ✓) | PASS (0.81 ms, go build+vet ✓) | PASS (0.25 ms, cargo check ✓) | PASS (0.46 ms, cargo check ✓) | PASS (0.44 ms, py_compile + AST/import ✓) |
| 20 | `20_formats_and_edge_cases` | Formats & 422 Errors | 5 | 3 | PASS (0.17 ms, tsc ✓) | PASS (0.25 ms, tsc ✓) | PASS (0.23 ms, py_compile + import + pydantic ✓) | PASS (0.37 ms, go build+vet ✓) | PASS (0.18 ms, cargo check ✓) | PASS (0.20 ms, cargo check ✓) | PASS (0.20 ms, py_compile + AST/import ✓) |
| 21 | `21_stripe_style_payments` | Enterprise Payments | 16 | 5 | PASS (0.69 ms, tsc ✓) | PASS (0.73 ms, tsc ✓) | PASS (0.70 ms, py_compile + import + pydantic ✓) | PASS (0.88 ms, go build+vet ✓) | PASS (0.51 ms, cargo check ✓) | PASS (0.54 ms, cargo check ✓) | PASS (0.54 ms, py_compile + AST/import ✓) |
| 22 | `22_github_style_rest` | Enterprise REST | 13 | 5 | PASS (0.79 ms, tsc ✓) | PASS (0.73 ms, tsc ✓) | PASS (0.60 ms, py_compile + import + pydantic ✓) | PASS (0.56 ms, go build+vet ✓) | PASS (0.28 ms, cargo check ✓) | PASS (0.45 ms, cargo check ✓) | PASS (0.38 ms, py_compile + AST/import ✓) |
| 23 | `23_oauth2_and_cookie_auth` | OAuth2 & Cookies | 7 | 5 | PASS (0.38 ms, tsc ✓) | PASS (0.34 ms, tsc ✓) | PASS (0.32 ms, py_compile + import + pydantic ✓) | PASS (0.45 ms, go build+vet ✓) | PASS (0.23 ms, cargo check ✓) | PASS (0.23 ms, cargo check ✓) | PASS (0.20 ms, py_compile + AST/import ✓) |
| 24 | `24_openapitools_batch_config` | openapitools.json Batch | 6 | 4 | PASS (0.29 ms, tsc ✓) | PASS (0.32 ms, tsc ✓) | PASS (0.26 ms, py_compile + import + pydantic ✓) | PASS (0.26 ms, go build+vet ✓) | PASS (0.13 ms, cargo check ✓) | PASS (0.14 ms, cargo check ✓) | PASS (0.14 ms, py_compile + AST/import ✓) |
| 25 | `25_swagger2_petstore` | Swagger 2.0 | 6 | 4 | PASS (0.38 ms, tsc ✓) | PASS (0.28 ms, tsc ✓) | PASS (0.18 ms, py_compile + import + pydantic ✓) | PASS (0.52 ms, go build+vet ✓) | PASS (0.28 ms, cargo check ✓) | PASS (0.29 ms, cargo check ✓) | PASS (0.32 ms, py_compile + AST/import ✓) |
| 26 | `26_swagger2_form_and_auth` | Swagger 2.0 Forms & Auth | 3 | 4 | PASS (0.24 ms, tsc ✓) | PASS (0.23 ms, tsc ✓) | PASS (0.19 ms, py_compile + import + pydantic ✓) | PASS (0.34 ms, go build+vet ✓) | PASS (0.20 ms, cargo check ✓) | PASS (0.29 ms, cargo check ✓) | PASS (0.26 ms, py_compile + AST/import ✓) |
| 27 | `27_swagger2_nested_definitions` | Swagger 2.0 Nested Refs | 4 | 3 | PASS (0.22 ms, tsc ✓) | PASS (0.21 ms, tsc ✓) | PASS (0.27 ms, py_compile + import + pydantic ✓) | PASS (0.40 ms, go build+vet ✓) | PASS (0.18 ms, cargo check ✓) | PASS (0.20 ms, cargo check ✓) | PASS (0.19 ms, py_compile + AST/import ✓) |
| 28 | `28_kubernetes_crd_style` | Kubernetes CRD | 12 | 5 | PASS (0.72 ms, tsc ✓) | PASS (0.66 ms, tsc ✓) | PASS (0.34 ms, py_compile + import + pydantic ✓) | PASS (0.58 ms, go build+vet ✓) | PASS (0.24 ms, cargo check ✓) | PASS (0.29 ms, cargo check ✓) | PASS (0.27 ms, py_compile + AST/import ✓) |
| 29 | `29_graphql_gateway_rest_bridge` | GraphQL REST Bridge | 8 | 4 | PASS (0.71 ms, tsc ✓) | PASS (0.45 ms, tsc ✓) | PASS (0.33 ms, py_compile + import + pydantic ✓) | PASS (0.58 ms, go build+vet ✓) | PASS (0.31 ms, cargo check ✓) | PASS (0.37 ms, cargo check ✓) | PASS (0.40 ms, py_compile + AST/import ✓) |
| 30 | `30_stress_200_endpoints` | Enterprise Scale (200 Ops) | 250 | 200 | PASS (23.50 ms, tsc ✓) | PASS (68.95 ms, tsc ✓) | PASS (20.04 ms, py_compile + import + pydantic ✓) | PASS (46.40 ms, go build+vet ✓) | PASS (6.24 ms, cargo check ✓) | PASS (7.27 ms, cargo check ✓) | PASS (6.93 ms, py_compile + AST/import ✓) |

## Live End-to-End Runtime HTTP Contract & Client<->Server Interop Tests (6/6 Suites)

All 5 generated client targets (`typescript-fetch`, `typescript-axios`, `python`, `go`, `rust`) are compiled and executed against an in-process Rust `TcpListener` mock HTTP server, **plus** a live generated `rust-axum` server binary is compiled, launched, and driven end-to-end by both generated `typescript-fetch` and `python` clients.

| Target | Suite | Verdict | Requests Verified | Elapsed (ms) | Detail |
|---|---|---|---:|---:|---|
| `typescript-fetch` | `petstore+billing+auth` | PASS | 12 | 780 | 12 live HTTP requests & FromJSON/ToJSON/auth/404/422 verified |
| `typescript-axios` | `petstore+billing+auth` | PASS | 12 | 714 | 12 live HTTP requests & AxiosResponse<T>/auth/404/422 verified |
| `python` | `petstore+billing+auth+formats` | PASS | 14 | 343 | 14 live HTTP requests & from_dict/to_dict/Decimal/auth/typed-422 verified |
| `go` | `petstore+billing+auth` | PASS | 12 | 29680 | 12 live HTTP requests & net/http/JSON/auth/GenericOpenAPIError 404/422 verified |
| `rust` | `petstore+billing+auth+formats` | PASS | 14 | 640 | 14 live HTTP requests & serde/HttpTransport/auth/ApiError 404/422 verified (-D warnings) |
| `rust-axum<->ts+py` | `petstore-server<->clients` | PASS | 12 | 1079 | 12 live cross-language requests verified: generated rust-axum server <-> generated typescript-fetch + python clients (POST/GET/PATCH/PUT/DELETE/404, shared state) |

## Live Docker Oracle Parity, Latency & Peak RSS Comparison

Measured side-by-side against `openapitools/openapi-generator-cli:latest` (`docker run --rm --network none`) on the same specs.

| Fixture | Target | Parity | Rust (ms) | Upstream JVM (ms) | Speedup | Rust RSS (MB) | JVM Peak Mem (MB) | Models | APIs | Ops | Fields |
|---|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `01_petstore_crud` | `typescript-fetch` | PASS | 2.42 | 5299 | **2191x** | 4.0 | 137 | 7 / 7 | 2 / 2 | 8 / 8 | 25 / 25 |
| `01_petstore_crud` | `typescript-axios` | PASS | 2.68 | 3856 | **1439x** | 4.1 | 132 | 7 / 7 | 2 / 2 | 8 / 8 | 25 / 25 |
| `01_petstore_crud` | `python` | PASS | 2.58 | 4437 | **1720x** | 4.0 | 140 | 7 / 7 | 2 / 2 | 8 / 8 | 25 / 25 |
| `01_petstore_crud` | `go` | PASS | 2.47 | 5582 | **2265x** | 4.0 | 142 | 7 / 7 | 2 / 2 | 8 / 8 | 25 / 25 |
| `01_petstore_crud` | `rust` | PASS | 3.18 | 3923 | **1233x** | 3.9 | 134 | 7 / 7 | 2 / 2 | 8 / 8 | 25 / 25 |
| `01_petstore_crud` | `rust-axum` | PASS | 2.71 | 3817 | **1410x** | 3.9 | 254 | 7 / 7 | 2 / 2 | 8 / 8 | 25 / 25 |
| `01_petstore_crud` | `python-fastapi` | PASS | 2.45 | 3607 | **1473x** | 3.9 | 139 | 7 / 7 | 2 / 2 | 8 / 8 | 25 / 25 |
| `25_swagger2_petstore` | `typescript-fetch` | PASS | 2.23 | 3047 | **1363x** | 4.0 | 141 | 6 / 6 | 1 / 1 | 4 / 4 | 18 / 18 |
| `25_swagger2_petstore` | `typescript-axios` | PASS | 1.70 | 2989 | **1759x** | 4.1 | 132 | 6 / 6 | 1 / 1 | 4 / 4 | 18 / 18 |
| `25_swagger2_petstore` | `python` | PASS | 1.88 | 2919 | **1554x** | 3.9 | 140 | 6 / 6 | 1 / 1 | 4 / 4 | 18 / 18 |
| `25_swagger2_petstore` | `go` | PASS | 1.62 | 2958 | **1827x** | 4.1 | 139 | 6 / 6 | 1 / 1 | 4 / 4 | 18 / 18 |
| `25_swagger2_petstore` | `rust` | PASS | 1.80 | 2762 | **1531x** | 3.9 | 135 | 6 / 6 | 1 / 1 | 4 / 4 | 18 / 18 |
| `25_swagger2_petstore` | `rust-axum` | PASS | 2.07 | 3268 | **1576x** | 3.9 | 193 | 6 / 6 | 1 / 1 | 4 / 4 | 18 / 18 |
| `25_swagger2_petstore` | `python-fastapi` | PASS | 2.16 | 2798 | **1296x** | 4.0 | 139 | 6 / 6 | 1 / 1 | 4 / 4 | 18 / 18 |
| `30_stress_200_endpoints` | `typescript-fetch` | PASS | 49.24 | 5760 | **117x** | 11.5 | 213 | 250 / 250 | 50 / 50 | 200 / 200 | 1000 / 1000 |
| `30_stress_200_endpoints` | `typescript-axios` | PASS | 28.33 | 6469 | **228x** | 11.5 | 215 | 250 / 250 | 50 / 50 | 200 / 200 | 1000 / 1000 |
| `30_stress_200_endpoints` | `python` | PASS | 59.96 | 7375 | **123x** | 11.2 | 242 | 250 / 250 | 50 / 50 | 200 / 200 | 1000 / 1000 |
| `30_stress_200_endpoints` | `go` | PASS | 33.17 | 6979 | **210x** | 11.3 | 229 | 250 / 250 | 50 / 50 | 200 / 200 | 1000 / 1000 |
| `30_stress_200_endpoints` | `rust` | PASS | 28.19 | 7437 | **264x** | 11.5 | 242 | 250 / 250 | 50 / 50 | 200 / 200 | 1000 / 1000 |
| `30_stress_200_endpoints` | `rust-axum` | PASS | 40.82 | 9081 | **222x** | 11.5 | 1035 | 250 / 250 | 50 / 50 | 200 / 200 | 1000 / 1000 |
| `30_stress_200_endpoints` | `python-fastapi` | PASS | 44.36 | 6820 | **154x** | 11.5 | 226 | 250 / 250 | 50 / 50 | 200 / 200 | 1000 / 1000 |

# Parity Scoreboard — openapi-generator-rs

Upstream target: `OpenAPITools/openapi-generator (Java/JVM)`

**Corpus Matrix Score:** `100/100` cells (100.0%) — `20/20` fixtures passing across all 5 targets (`typescript-fetch`, `typescript-axios`, `python`, `go`, `rust`)

### Compiler & Runtime Verification Gates

- **TypeScript (`typescript-fetch` + `typescript-axios`, `tsc --noEmit --strict`):** Version 7.0.2
- **Node.js (live mock HTTP runtime execution):** v24.22.3
- **Python (`py_compile` + package import + `library=pydantic-v2` syntax + live runtime execution):** Python 3.12.3
- **Go:** `go build ./... && go vet ./...` via Docker (`golang:1.26-bookworm`, `--network none`)
- **Rust (`cargo check --workspace --offline`, `#![forbid(unsafe_code)]`):** rustc 1.100.1 (20ddd0171 2026-11-25)

| # | Fixture | Category | Models | Ops | `typescript-fetch` | `typescript-axios` | `python` | `go` | `rust` |
|---|---|---|---:|---:|---|---|---|---|---|
| 1 | `01_petstore_crud` | CRUD & Enums | 7 | 8 | PASS (0.41 ms, tsc ✓) | PASS (0.40 ms, tsc ✓) | PASS (0.21 ms, py_compile + import + pydantic ✓) | PASS (0.35 ms, go build+vet ✓) | PASS (0.17 ms, cargo check ✓) |
| 2 | `02_billing_invoicing` | Nested Refs & Pagination | 11 | 5 | PASS (0.30 ms, tsc ✓) | PASS (0.34 ms, tsc ✓) | PASS (0.28 ms, py_compile + import + pydantic ✓) | PASS (0.40 ms, go build+vet ✓) | PASS (0.35 ms, cargo check ✓) |
| 3 | `03_allof_inheritance` | allOf Composition | 6 | 3 | PASS (0.21 ms, tsc ✓) | PASS (0.35 ms, tsc ✓) | PASS (0.18 ms, py_compile + import + pydantic ✓) | PASS (0.34 ms, go build+vet ✓) | PASS (0.15 ms, cargo check ✓) |
| 4 | `04_oneof_anyof_discriminator` | Polymorphism | 12 | 4 | PASS (0.25 ms, tsc ✓) | PASS (0.24 ms, tsc ✓) | PASS (0.23 ms, py_compile + import + pydantic ✓) | PASS (0.31 ms, go build+vet ✓) | PASS (0.35 ms, cargo check ✓) |
| 5 | `05_nullable_openapi31` | OpenAPI 3.1 Nullability | 4 | 2 | PASS (0.14 ms, tsc ✓) | PASS (0.15 ms, tsc ✓) | PASS (0.19 ms, py_compile + import + pydantic ✓) | PASS (0.21 ms, go build+vet ✓) | PASS (0.10 ms, cargo check ✓) |
| 6 | `06_nullable_openapi30` | OpenAPI 3.0 Nullability | 4 | 2 | PASS (0.15 ms, tsc ✓) | PASS (0.15 ms, tsc ✓) | PASS (0.18 ms, py_compile + import + pydantic ✓) | PASS (0.19 ms, go build+vet ✓) | PASS (0.12 ms, cargo check ✓) |
| 7 | `07_recursive_refs` | Recursive Graphs | 5 | 4 | PASS (0.20 ms, tsc ✓) | PASS (0.24 ms, tsc ✓) | PASS (0.16 ms, py_compile + import + pydantic ✓) | PASS (0.28 ms, go build+vet ✓) | PASS (0.19 ms, cargo check ✓) |
| 8 | `08_additional_properties` | Typed Dictionaries | 4 | 3 | PASS (0.22 ms, tsc ✓) | PASS (0.22 ms, tsc ✓) | PASS (0.19 ms, py_compile + import + pydantic ✓) | PASS (0.19 ms, go build+vet ✓) | PASS (0.10 ms, cargo check ✓) |
| 9 | `09_security_schemes` | Security Schemes | 3 | 5 | PASS (0.13 ms, tsc ✓) | PASS (0.21 ms, tsc ✓) | PASS (0.13 ms, py_compile + import + pydantic ✓) | PASS (0.32 ms, go build+vet ✓) | PASS (0.11 ms, cargo check ✓) |
| 10 | `10_multipart_binary` | Multipart & Binary | 2 | 7 | PASS (0.16 ms, tsc ✓) | PASS (0.19 ms, tsc ✓) | PASS (0.15 ms, py_compile + import + pydantic ✓) | PASS (0.20 ms, go build+vet ✓) | PASS (0.11 ms, cargo check ✓) |
| 11 | `11_error_responses` | Error Typing | 7 | 3 | PASS (0.16 ms, tsc ✓) | PASS (0.17 ms, tsc ✓) | PASS (0.26 ms, py_compile + import + pydantic ✓) | PASS (0.26 ms, go build+vet ✓) | PASS (0.19 ms, cargo check ✓) |
| 12 | `12_reserved_keywords` | Keyword Escaping | 2 | 3 | PASS (0.23 ms, tsc ✓) | PASS (0.16 ms, tsc ✓) | PASS (0.13 ms, py_compile + import + pydantic ✓) | PASS (0.24 ms, go build+vet ✓) | PASS (0.11 ms, cargo check ✓) |
| 13 | `13_issue_tracker` | Reusable Components | 8 | 6 | PASS (0.32 ms, tsc ✓) | PASS (0.42 ms, tsc ✓) | PASS (0.40 ms, py_compile + import + pydantic ✓) | PASS (0.57 ms, go build+vet ✓) | PASS (0.31 ms, cargo check ✓) |
| 14 | `14_ecommerce_inline_models` | Inline Hoisting | 9 | 4 | PASS (0.79 ms, tsc ✓) | PASS (0.60 ms, tsc ✓) | PASS (0.38 ms, py_compile + import + pydantic ✓) | PASS (0.50 ms, go build+vet ✓) | PASS (0.30 ms, cargo check ✓) |
| 15 | `15_events_webhooks_31` | Webhooks & Int Enums | 6 | 4 | PASS (0.36 ms, tsc ✓) | PASS (0.19 ms, tsc ✓) | PASS (0.17 ms, py_compile + import + pydantic ✓) | PASS (0.25 ms, go build+vet ✓) | PASS (0.13 ms, cargo check ✓) |
| 16 | `16_stress_80_endpoints` | Scale & Stress | 120 | 80 | PASS (3.08 ms, tsc ✓) | PASS (3.55 ms, tsc ✓) | PASS (2.30 ms, py_compile + import + pydantic ✓) | PASS (3.88 ms, go build+vet ✓) | PASS (1.66 ms, cargo check ✓) |
| 17 | `17_multifile_refs` | Multi-File $ref | 9 | 3 | PASS (0.19 ms, tsc ✓) | PASS (0.36 ms, tsc ✓) | PASS (0.21 ms, py_compile + import + pydantic ✓) | PASS (0.28 ms, go build+vet ✓) | PASS (0.14 ms, cargo check ✓) |
| 18 | `18_webhooks_31` | OpenAPI 3.1 Webhooks | 7 | 6 | PASS (0.25 ms, tsc ✓) | PASS (0.23 ms, tsc ✓) | PASS (0.20 ms, py_compile + import + pydantic ✓) | PASS (0.32 ms, go build+vet ✓) | PASS (0.24 ms, cargo check ✓) |
| 19 | `19_deep_polymorphism` | Deep Polymorphism | 12 | 3 | PASS (0.65 ms, tsc ✓) | PASS (0.32 ms, tsc ✓) | PASS (0.26 ms, py_compile + import + pydantic ✓) | PASS (0.76 ms, go build+vet ✓) | PASS (0.28 ms, cargo check ✓) |
| 20 | `20_formats_and_edge_cases` | Formats & 422 Errors | 5 | 3 | PASS (0.16 ms, tsc ✓) | PASS (0.18 ms, tsc ✓) | PASS (0.21 ms, py_compile + import + pydantic ✓) | PASS (0.41 ms, go build+vet ✓) | PASS (0.18 ms, cargo check ✓) |

## Live End-to-End Runtime SDK Contract Tests (Local Mock HTTP Server)

Generated SDKs are compiled and executed against an in-process Rust `TcpListener` mock HTTP server verifying real URL/query/header/body wire serialization, `FromJSON`/`ToJSON` & `from_dict`/`to_dict` round-trips, `Date`/`Decimal` fidelity, auth injection (Bearer/Basic/API Key), and HTTP 401/404/422 typed errors.

| Target | Suite | Verdict | Requests Verified | Elapsed (ms) | Detail |
|---|---|---|---:|---:|---|
| `typescript-fetch` | `petstore+billing+auth` | PASS | 12 | 538 | 12 live HTTP requests & FromJSON/ToJSON/auth/404/422 verified |
| `typescript-axios` | `petstore+billing+auth` | PASS | 12 | 909 | 12 live HTTP requests & AxiosResponse<T>/auth/404/422 verified |
| `python` | `petstore+billing+auth+formats` | PASS | 14 | 404 | 14 live HTTP requests & from_dict/to_dict/Decimal/auth/typed-422 verified |

## Live Docker Oracle Parity, Latency & Peak RSS Comparison

Measured side-by-side against `openapitools/openapi-generator-cli:latest` (`docker run --rm --network none`) on the same specs.

| Fixture | Target | Parity | Rust (ms) | Upstream JVM (ms) | Speedup | Rust RSS (MB) | JVM Peak Mem (MB) | Models (Rust / JVM) | APIs (Rust / JVM) |
|---|---|---|---:|---:|---:|---:|---:|---:|---:|
| `01_petstore_crud` | `typescript-fetch` | PASS | 1.85 | 5840 | **3152x** | 3.6 | 138 | 7 / 7 | 2 / 2 |
| `01_petstore_crud` | `typescript-axios` | PASS | 2.43 | 2760 | **1135x** | 3.6 | 132 | 7 / 7 | 2 / 2 |
| `01_petstore_crud` | `python` | PASS | 2.92 | 3031 | **1040x** | 3.5 | 141 | 7 / 7 | 2 / 2 |
| `01_petstore_crud` | `go` | PASS | 2.11 | 2531 | **1201x** | 3.8 | 140 | 7 / 7 | 2 / 2 |
| `01_petstore_crud` | `rust` | PASS | 1.96 | 2571 | **1313x** | 3.8 | 135 | 7 / 7 | 2 / 2 |
| `16_stress_80_endpoints` | `typescript-fetch` | PASS | 14.28 | 3497 | **245x** | 7.4 | 217 | 120 / 120 | 20 / 20 |
| `16_stress_80_endpoints` | `typescript-axios` | PASS | 12.70 | 3379 | **266x** | 7.5 | 208 | 120 / 120 | 20 / 20 |
| `16_stress_80_endpoints` | `python` | PASS | 12.08 | 3482 | **288x** | 7.1 | 236 | 120 / 120 | 20 / 20 |
| `16_stress_80_endpoints` | `go` | PASS | 25.09 | 3426 | **137x** | 7.2 | 214 | 120 / 120 | 20 / 20 |
| `16_stress_80_endpoints` | `rust` | PASS | 15.29 | 3051 | **200x** | 7.2 | 226 | 120 / 120 | 20 / 20 |

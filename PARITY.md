# Parity Scoreboard — openapi-generator-rs

Upstream target: `OpenAPITools/openapi-generator (Java/JVM)`

**Corpus Matrix Score:** `48/48` cells (100.0%) — `16/16` fixtures passing across all 3 targets (`typescript-fetch`, `python`, `go`)

### Compiler Verification Gates

- **TypeScript (`tsc --noEmit --strict`):** Version 7.0.2
- **Python (`python3 -m py_compile` + package import):** Python 3.12.3
- **Go:** `go build ./... && go vet ./...` via Docker (`golang:1.26-bookworm`, `--network none`)

| # | Fixture | Category | Models | Ops | `typescript-fetch` | `python` | `go` |
|---|---|---|---:|---:|---|---|---|
| 1 | `01_petstore_crud` | CRUD & Enums | 7 | 8 | PASS (0.75 ms, tsc ✓) | PASS (0.37 ms, py_compile + import ✓) | PASS (0.31 ms, go build+vet ✓) |
| 2 | `02_billing_invoicing` | Nested Refs & Pagination | 11 | 5 | PASS (0.35 ms, tsc ✓) | PASS (0.32 ms, py_compile + import ✓) | PASS (0.40 ms, go build+vet ✓) |
| 3 | `03_allof_inheritance` | allOf Composition | 6 | 3 | PASS (0.21 ms, tsc ✓) | PASS (0.17 ms, py_compile + import ✓) | PASS (0.40 ms, go build+vet ✓) |
| 4 | `04_oneof_anyof_discriminator` | Polymorphism | 12 | 4 | PASS (0.22 ms, tsc ✓) | PASS (0.32 ms, py_compile + import ✓) | PASS (0.28 ms, go build+vet ✓) |
| 5 | `05_nullable_openapi31` | OpenAPI 3.1 Nullability | 4 | 2 | PASS (0.14 ms, tsc ✓) | PASS (0.19 ms, py_compile + import ✓) | PASS (0.20 ms, go build+vet ✓) |
| 6 | `06_nullable_openapi30` | OpenAPI 3.0 Nullability | 4 | 2 | PASS (0.13 ms, tsc ✓) | PASS (0.17 ms, py_compile + import ✓) | PASS (0.30 ms, go build+vet ✓) |
| 7 | `07_recursive_refs` | Recursive Graphs | 5 | 4 | PASS (0.28 ms, tsc ✓) | PASS (0.24 ms, py_compile + import ✓) | PASS (0.35 ms, go build+vet ✓) |
| 8 | `08_additional_properties` | Typed Dictionaries | 4 | 3 | PASS (0.22 ms, tsc ✓) | PASS (0.21 ms, py_compile + import ✓) | PASS (0.29 ms, go build+vet ✓) |
| 9 | `09_security_schemes` | Security Schemes | 3 | 5 | PASS (0.21 ms, tsc ✓) | PASS (0.19 ms, py_compile + import ✓) | PASS (0.41 ms, go build+vet ✓) |
| 10 | `10_multipart_binary` | Multipart & Binary | 2 | 7 | PASS (0.31 ms, tsc ✓) | PASS (0.13 ms, py_compile + import ✓) | PASS (0.20 ms, go build+vet ✓) |
| 11 | `11_error_responses` | Error Typing | 7 | 3 | PASS (0.17 ms, tsc ✓) | PASS (0.16 ms, py_compile + import ✓) | PASS (0.28 ms, go build+vet ✓) |
| 12 | `12_reserved_keywords` | Keyword Escaping | 2 | 3 | PASS (0.20 ms, tsc ✓) | PASS (0.20 ms, py_compile + import ✓) | PASS (0.30 ms, go build+vet ✓) |
| 13 | `13_issue_tracker` | Reusable Components | 8 | 6 | PASS (0.42 ms, tsc ✓) | PASS (0.27 ms, py_compile + import ✓) | PASS (0.80 ms, go build+vet ✓) |
| 14 | `14_ecommerce_inline_models` | Inline Hoisting | 9 | 4 | PASS (0.46 ms, tsc ✓) | PASS (0.35 ms, py_compile + import ✓) | PASS (0.36 ms, go build+vet ✓) |
| 15 | `15_events_webhooks_31` | Webhooks & Int Enums | 6 | 4 | PASS (0.18 ms, tsc ✓) | PASS (0.16 ms, py_compile + import ✓) | PASS (0.28 ms, go build+vet ✓) |
| 16 | `16_stress_80_endpoints` | Scale & Stress | 120 | 80 | PASS (3.45 ms, tsc ✓) | PASS (4.28 ms, py_compile + import ✓) | PASS (3.58 ms, go build+vet ✓) |

## Live Docker Oracle Parity & Latency Comparison

Measured side-by-side against `openapitools/openapi-generator-cli:latest` (`docker run --rm --network none`) on the same specs.

| Fixture | Target | Parity | Rust (ms) | Upstream JVM (ms) | Speedup | Models (Rust / JVM) | APIs (Rust / JVM) |
|---|---|---|---:|---:|---:|---:|---:|
| `01_petstore_crud` | `typescript-fetch` | PASS | 1.97 | 3650 | **1854x** | 7 / 7 | 2 / 2 |
| `01_petstore_crud` | `python` | PASS | 2.28 | 3882 | **1704x** | 7 / 7 | 2 / 2 |
| `01_petstore_crud` | `go` | PASS | 2.08 | 3177 | **1529x** | 7 / 7 | 2 / 2 |
| `16_stress_80_endpoints` | `typescript-fetch` | PASS | 14.35 | 4196 | **292x** | 120 / 120 | 20 / 20 |
| `16_stress_80_endpoints` | `python` | PASS | 29.44 | 4258 | **145x** | 120 / 120 | 20 / 20 |
| `16_stress_80_endpoints` | `go` | PASS | 66.67 | 4506 | **68x** | 120 / 120 | 20 / 20 |

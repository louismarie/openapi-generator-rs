    # openapi-generator-rs

    > **Independent clean-room Rust reimplementation targeting compatibility with OpenAPITools/openapi-generator (Java/JVM).**
    > Not affiliated with or endorsed by the upstream project or trademark holders.

    Single-binary multi-language OpenAPI 3.0/3.1 client and model generator written in Rust.
    **Why:** openapi-generator requires a JVM, allocates 1+ GB RAM, and adds multi-second startup latency in CI across thousands of repositories.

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

    ## Parity & Stability Verification Harness

    Every feature in this repository is gated by a **differential parity harness** (`crates/openapi_generator-parity`) and **property-based stability tests** (`proptest`):

    - **Oracle:** Official `openapitools/openapi-generator-cli` (Docker) + target language syntax/type compilers (`tsc`, `python -m py_compile`, `go vet`, `cargo check`)
    - **Modes:**
      - `cargo run -p openapi_generator-parity -- verify` — runs the Rust engine against all recorded fixtures & invariants, regenerates `PARITY.md` and `parity/parity-report.json`.
      - `cargo run -p openapi_generator-parity -- verify --live-oracle` — runs both the upstream oracle and the Rust binary side-by-side and diffs outputs/side-effects directly.
      - `./scripts/verify-parity.sh` — full local & CI quality gate (`fmt`, `clippy -D warnings`, unit tests, `proptest` fuzzing, parity harness).
      - `./scripts/bench.sh` — reproducible latency and peak-RSS comparison against upstream.

    ### Parity Matrix Targets

    - [ ] OpenAPI 3.0.x & 3.1.0 YAML/JSON parsing, `$ref` resolution (internal + external), `allOf`/`oneOf`/`anyOf`, discriminators
- [ ] Target generators: `typescript-fetch`, `typescript-axios`, `python`, `go`, `rust`
- [ ] Model naming, enum generation, nullable/optional handling, query/path/header/cookie parameter serialization
- [ ] Auth schemes (Bearer, API Key, OAuth2, Basic) and error response typing
- [ ] CLI flags compatibility (`-i`, `-g`, `-o`, `--additional-properties`, `-c`)
- [ ] Validation gate: generated SDKs compile/type-check in each target language and match upstream contract tests

    See [PARITY.md](./PARITY.md) for the live auto-generated scoreboard.

    ## Workspace Layout

    ```text
    openapi-generator-rs/
    ├── crates/
    │   ├── openapi_generator-core/     # Pure Rust engine + unit tests + proptest fuzzing
    │   ├── openapi_generator-cli/      # Drop-in CLI binary (`openapi-generator-rs`)
    │   └── openapi_generator-parity/   # Differential oracle runner, normalizers, PARITY.md generator
    ├── parity/
    │   ├── manifest.json          # Fixture registry, categories, tolerances
    │   └── fixtures/              # Real inputs & golden oracle outputs
    ├── scripts/
    │   ├── verify-parity.sh       # Complete verification gate (used by CI & agents)
    │   └── bench.sh               # Upstream vs Rust performance & RSS benchmark
    ├── AGENTS.md                  # Rules & workflow for AI coding agents
    ├── PARITY.md                  # Auto-generated parity scoreboard
    └── .github/workflows/ci.yml   # Automated CI gate
    ```

    ## Quickstart

    ```bash
    cargo test --workspace
    ./scripts/verify-parity.sh
    ```

    ## License

    [MIT](./LICENSE)

# `openapi-generator-rs` (npm wrapper)

Lightweight Node.js CLI wrapper around the native `openapi-generator-rs` Rust binary so JavaScript/TypeScript repositories can run OpenAPI code generation and breaking-change checks directly from `package.json` scripts with zero JVM overhead.

## Usage

```json
{
  "scripts": {
    "api:gen": "openapi-generator-rs generate -i openapi.yaml -g typescript-fetch -o src/api",
    "api:diff": "openapi-generator-rs diff openapi.prev.yaml openapi.yaml"
  }
}
```

Set `OPENAPI_GENERATOR_RS_BIN` to point at a custom binary path, or place `openapi-generator-rs` on your `PATH`.

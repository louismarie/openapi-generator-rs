use thiserror::Error;

/// Every failure the engine can report. Library code never panics: malformed input always
/// surfaces as one of these variants.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum GeneratorError {
    #[error("failed to parse specification: {0}")]
    Parse(String),
    #[error("invalid openapi specification: {0}")]
    InvalidSpec(String),
    #[error("unsupported openapi version `{0}` (expected Swagger 2.0 or OpenAPI 3.0.x / 3.1.x)")]
    UnsupportedVersion(String),
    #[error("unresolvable $ref `{0}`")]
    UnresolvedRef(String),
    #[error("external $ref `{0}` is not supported (only same-document and relative file refs are resolved)")]
    ExternalRef(String),
    #[error("path traversal outside spec root rejected for $ref `{0}`")]
    PathTraversal(String),
    #[error("cyclic $ref chain detected: {0}")]
    RefCycle(String),
    #[error("unknown generator `{0}` (run `openapi-generator-rs list`)")]
    UnknownGenerator(String),
    #[error("io error: {0}")]
    Io(String),
}

pub type Result<T> = std::result::Result<T, GeneratorError>;

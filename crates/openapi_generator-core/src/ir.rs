//! Language-neutral intermediate representation of an OpenAPI document.

use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Ir {
    pub openapi: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub json_schema_dialect: Option<String>,
    pub title: String,
    pub version: String,
    pub description: Option<String>,
    pub base_path: String,
    pub models: BTreeMap<String, Model>,
    pub operations: Vec<Operation>,
    pub security_schemes: BTreeMap<String, SecurityScheme>,
    pub warnings: Vec<String>,
}

impl Ir {
    pub fn model(&self, name: &str) -> Option<&Model> {
        self.models.get(name)
    }

    /// Operations grouped by tag (deterministic order).
    pub fn operations_by_tag(&self) -> BTreeMap<String, Vec<&Operation>> {
        let mut out: BTreeMap<String, Vec<&Operation>> = BTreeMap::new();
        for op in &self.operations {
            out.entry(op.tag.clone()).or_default().push(op);
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Model {
    /// Language-neutral PascalCase model name.
    pub name: String,
    /// Original component key, or a synthesized path for hoisted inline schemas.
    pub source: String,
    pub description: Option<String>,
    pub deprecated: bool,
    pub kind: ModelKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum ModelKind {
    Object(ObjectModel),
    Enum(EnumModel),
    Union(UnionModel),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Default)]
pub struct ObjectModel {
    pub properties: Vec<Property>,
    pub additional_properties: Option<TypeRef>,
    /// Models this one inherits from through `allOf` (properties are already flattened).
    pub parents: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Property {
    /// JSON property name exactly as written in the spec.
    pub name: String,
    pub ty: TypeRef,
    pub required: bool,
    pub read_only: bool,
    pub write_only: bool,
    pub deprecated: bool,
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum EnumLiteral {
    Str(String),
    Int(i64),
    /// Non-integer numbers are kept in their textual form to stay `Eq`/`Ord`.
    Num(String),
    Bool(bool),
}

impl EnumLiteral {
    pub fn as_text(&self) -> String {
        match self {
            EnumLiteral::Str(s) | EnumLiteral::Num(s) => s.clone(),
            EnumLiteral::Int(i) => i.to_string(),
            EnumLiteral::Bool(b) => b.to_string(),
        }
    }

    pub fn is_numeric(&self) -> bool {
        matches!(self, EnumLiteral::Int(_) | EnumLiteral::Num(_))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum EnumBase {
    String,
    Integer,
    Number,
    Boolean,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct EnumModel {
    pub base: EnumBase,
    pub values: Vec<EnumLiteral>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum UnionKind {
    OneOf,
    AnyOf,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UnionModel {
    pub kind: UnionKind,
    pub variants: Vec<TypeRef>,
    pub discriminator: Option<Discriminator>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Discriminator {
    pub property: String,
    /// (discriminator value, model name), in deterministic order.
    pub mapping: Vec<(String, String)>,
}

/// JSON Schema 2020-12 / OpenAPI 3.0 & 3.1 validation and content metadata attached to a type.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct SchemaConstraints {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_length: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_length: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pattern: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minimum: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maximum: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exclusive_minimum: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exclusive_maximum: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_items: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_items: Option<u64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unique_items: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_media_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_encoding: Option<String>,
}

impl SchemaConstraints {
    pub fn is_empty(&self) -> bool {
        self.min_length.is_none()
            && self.max_length.is_none()
            && self.pattern.is_none()
            && self.minimum.is_none()
            && self.maximum.is_none()
            && self.exclusive_minimum.is_none()
            && self.exclusive_maximum.is_none()
            && self.min_items.is_none()
            && self.max_items.is_none()
            && !self.unique_items
            && self.format.is_none()
            && self.content_media_type.is_none()
            && self.content_encoding.is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct TypeRef {
    pub kind: TypeKind,
    pub nullable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub constraints: Option<Box<SchemaConstraints>>,
}

impl TypeRef {
    pub fn new(kind: TypeKind) -> Self {
        TypeRef {
            kind,
            nullable: false,
            constraints: None,
        }
    }

    pub fn nullable(mut self, nullable: bool) -> Self {
        self.nullable = self.nullable || nullable;
        self
    }

    pub fn with_constraints(mut self, constraints: SchemaConstraints) -> Self {
        if !constraints.is_empty() {
            self.constraints = Some(Box::new(constraints));
        }
        self
    }

    pub fn constraints_ref(&self) -> Option<&SchemaConstraints> {
        self.constraints.as_deref()
    }

    pub fn any() -> Self {
        TypeRef::new(TypeKind::Any)
    }

    pub fn model_name(&self) -> Option<&str> {
        match &self.kind {
            TypeKind::Model(n) => Some(n),
            _ => None,
        }
    }

    pub fn is_binary(&self) -> bool {
        match &self.kind {
            TypeKind::Binary => true,
            TypeKind::Array(inner) => inner.is_binary(),
            _ => false,
        }
    }

    /// Visit every inline enum reachable from this type (arrays/maps/tuples included).
    pub fn inline_enums<'a>(&'a self, out: &mut Vec<&'a InlineEnum>) {
        match &self.kind {
            TypeKind::Enum(e) => out.push(e),
            TypeKind::Array(inner) | TypeKind::Map(inner) => inner.inline_enums(out),
            TypeKind::Tuple(items) => {
                for item in items {
                    item.inline_enums(out);
                }
            }
            _ => {}
        }
    }

    /// Visit every model name reachable from this type.
    pub fn model_refs<'a>(&'a self, out: &mut Vec<&'a str>) {
        match &self.kind {
            TypeKind::Model(n) => out.push(n),
            TypeKind::Array(inner) | TypeKind::Map(inner) => inner.model_refs(out),
            TypeKind::Tuple(items) => {
                for item in items {
                    item.model_refs(out);
                }
            }
            _ => {}
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum TypeKind {
    String,
    /// int32 (or unspecified) integer
    Integer,
    /// int64 integer
    Long,
    Float,
    Double,
    /// number without a format
    Number,
    Boolean,
    Date,
    DateTime,
    Uuid,
    Decimal,
    Binary,
    /// Untyped value.
    Any,
    /// Free-form JSON object (`type: object` without properties).
    FreeFormObject,
    Array(Box<TypeRef>),
    /// Fixed-length tuple (`prefixItems` in JSON Schema 2020-12 / OpenAPI 3.1).
    Tuple(Vec<TypeRef>),
    /// `additionalProperties`-typed dictionary keyed by string.
    Map(Box<TypeRef>),
    /// Reference to a generated model.
    Model(String),
    /// Enum declared inline on a property / parameter.
    Enum(Box<InlineEnum>),
    /// Constant literal value (`const` in JSON Schema 2020-12 / OpenAPI 3.1).
    Const(EnumLiteral),
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct InlineEnum {
    pub name: String,
    pub values: EnumModel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum ParamLocation {
    Path,
    Query,
    Header,
    Cookie,
}

impl ParamLocation {
    pub fn as_str(self) -> &'static str {
        match self {
            ParamLocation::Path => "path",
            ParamLocation::Query => "query",
            ParamLocation::Header => "header",
            ParamLocation::Cookie => "cookie",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Parameter {
    pub name: String,
    pub location: ParamLocation,
    pub required: bool,
    pub ty: TypeRef,
    pub description: Option<String>,
    pub deprecated: bool,
    /// `explode` for arrays (form style default true → repeated keys; false → delimited).
    pub explode: bool,
    /// OpenAPI 3 `style` (`form`, `pipeDelimited`, `spaceDelimited`, `tabDelimited`, `simple`, …).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<String>,
}

impl Parameter {
    /// Effective array serialization format name (`multi`, `csv`, `pipes`, `ssv`, `tsv`).
    pub fn collection_format(&self) -> &'static str {
        if self.explode {
            return "multi";
        }
        match self.style.as_deref() {
            Some("pipeDelimited") | Some("pipes") => "pipes",
            Some("spaceDelimited") | Some("ssv") => "ssv",
            Some("tabDelimited") | Some("tsv") => "tsv",
            _ => "csv",
        }
    }

    /// Delimiter for non-exploded array query/header parameters (`None` when exploded / `multi`).
    pub fn delimiter(&self) -> Option<&'static str> {
        match self.collection_format() {
            "pipes" => Some("|"),
            "ssv" => Some(" "),
            "tsv" => Some("\t"),
            "csv" => Some(","),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum BodyKind {
    Json,
    Multipart,
    FormUrlEncoded,
    Binary,
    Text,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FormField {
    pub name: String,
    pub ty: TypeRef,
    pub required: bool,
    pub is_file: bool,
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RequestBody {
    pub kind: BodyKind,
    pub content_type: String,
    pub required: bool,
    /// Body type for JSON / binary / text bodies.
    pub ty: Option<TypeRef>,
    /// Flattened fields for multipart / urlencoded bodies.
    pub form_fields: Vec<FormField>,
    /// Suggested parameter name (camelCase JSON-ish name, e.g. `newPet`).
    pub param_name: String,
    pub description: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum ResponseKind {
    Json,
    Binary,
    Text,
    Empty,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ResponseInfo {
    /// Status code (`"200"`, `"4XX"`) or `"default"`.
    pub status: String,
    pub description: Option<String>,
    pub kind: ResponseKind,
    pub content_type: Option<String>,
    pub ty: Option<TypeRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Operation {
    /// Unique operation id (as written, or generated upstream-style from path + method).
    pub operation_id: String,
    /// Upper-case HTTP method.
    pub method: String,
    pub path: String,
    pub tag: String,
    pub summary: Option<String>,
    pub description: Option<String>,
    pub deprecated: bool,
    pub params: Vec<Parameter>,
    pub body: Option<RequestBody>,
    pub success: Option<ResponseInfo>,
    pub errors: Vec<ResponseInfo>,
    /// Security scheme names that apply (in order of declaration).
    pub security: Vec<String>,
    pub is_webhook: bool,
}

impl Operation {
    pub fn required_params(&self) -> impl Iterator<Item = &Parameter> {
        self.params.iter().filter(|p| p.required)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum SecurityScheme {
    Bearer {
        format: Option<String>,
    },
    Basic,
    ApiKey {
        name: String,
        location: ParamLocation,
    },
    OAuth2,
    OpenIdConnect,
}

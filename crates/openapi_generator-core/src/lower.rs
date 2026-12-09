//! Lowering: OpenAPI document (`serde_json::Value`) → [`Ir`].
//!
//! Mirrors upstream semantics that affect the generated contract:
//! * primitive / array / map / free-form component schemas are *aliases* and get inlined
//!   (upstream `generateAliasAsModel=false`);
//! * inline object / composed schemas are hoisted into named models
//!   (`{Model}{Prop}`, `{Model}{Prop}Inner`, `{OperationId}Request`, `{OperationId}{Code}Response`);
//! * `allOf` is flattened into the child model;
//! * `oneOf`/`anyOf` with a single non-null branch collapse to a nullable type.
//!
//! Every recursive walk is depth-limited and every `$ref` chase is cycle-guarded, so arbitrary
//! (even adversarial) input terminates without panicking.

use crate::error::{GeneratorError, Result};
use crate::ir::*;
use crate::naming::{camel_case, dedupe, pascal_case};
use crate::pointer::{deref_chain, resolve_pointer, schema_component_name};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

const MAX_DEPTH: usize = 48;
const HTTP_METHODS: &[&str] = &[
    "get", "put", "post", "delete", "options", "head", "patch", "trace",
];

/// Naming hints for inline schemas found at a given position.
#[derive(Clone)]
struct Hint {
    object: String,
    enumeration: String,
}

impl Hint {
    fn new(base: &str) -> Self {
        Hint {
            object: base.to_string(),
            enumeration: format!("{base}Enum"),
        }
    }
}

pub fn build_ir(doc: &Value) -> Result<Ir> {
    let upgraded = crate::swagger2::maybe_upgrade_swagger2(doc)?;
    let doc = upgraded.as_ref();
    let root = doc
        .as_object()
        .ok_or_else(|| GeneratorError::InvalidSpec("document root must be an object".into()))?;
    let openapi = match root.get("openapi") {
        Some(Value::String(v)) => v.clone(),
        Some(_) => {
            return Err(GeneratorError::InvalidSpec(
                "`openapi` must be a string".into(),
            ))
        }
        None => {
            if let Some(sw) = root.get("swagger") {
                return Err(GeneratorError::UnsupportedVersion(
                    sw.as_str().unwrap_or("unknown").to_string(),
                ));
            }
            return Err(GeneratorError::InvalidSpec(
                "missing `openapi` version field".into(),
            ));
        }
    };
    if !(openapi.starts_with("3.0") || openapi.starts_with("3.1")) {
        return Err(GeneratorError::UnsupportedVersion(openapi));
    }

    let info = root.get("info").and_then(Value::as_object);
    let title = info
        .and_then(|i| i.get("title"))
        .and_then(Value::as_str)
        .unwrap_or("OpenAPI")
        .to_string();
    let version = info
        .and_then(|i| i.get("version"))
        .map(|v| match v {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        })
        .unwrap_or_else(|| "1.0.0".to_string());
    let description = info
        .and_then(|i| i.get("description"))
        .and_then(Value::as_str)
        .map(str::to_string);

    let json_schema_dialect = root
        .get("jsonSchemaDialect")
        .and_then(Value::as_str)
        .map(str::to_string);

    let mut lower = Lower::new(doc);
    lower.register_components();
    lower.build_component_models()?;
    let security_schemes = lower.security_schemes();
    let operations = lower.operations(&security_schemes)?;

    Ok(Ir {
        openapi,
        json_schema_dialect,
        title,
        version,
        description,
        base_path: base_path(doc),
        models: lower.models,
        operations,
        security_schemes,
        warnings: lower.warnings,
    })
}

fn base_path(doc: &Value) -> String {
    let Some(server) = doc
        .get("servers")
        .and_then(Value::as_array)
        .and_then(|a| a.first())
    else {
        return "http://localhost".to_string();
    };
    let mut url = server
        .get("url")
        .and_then(Value::as_str)
        .unwrap_or("http://localhost")
        .to_string();
    if let Some(vars) = server.get("variables").and_then(Value::as_object) {
        for (k, v) in vars {
            if let Some(d) = v.get("default").and_then(Value::as_str) {
                url = url.replace(&format!("{{{k}}}"), d);
            }
        }
    }
    if url.starts_with('/') {
        url = format!("http://localhost{url}");
    }
    url.trim_end_matches('/').to_string()
}

struct Lower<'a> {
    root: &'a Value,
    schemas: BTreeMap<String, &'a Value>,
    root_defs: BTreeMap<String, &'a Value>,
    /// component key → model name, only for model-worthy components
    component_model: BTreeMap<String, String>,
    /// JSON pointer for `$defs` (root `#/$defs/...` or nested `.../$defs/...`) → model name
    defs_models: BTreeMap<String, String>,
    /// model name → component key (for implicit discriminator mappings)
    model_source: BTreeMap<String, String>,
    models: BTreeMap<String, Model>,
    taken: BTreeSet<String>,
    building: BTreeSet<String>,
    ref_stack: Vec<String>,
    warnings: Vec<String>,
}

fn str_field<'v>(v: &'v Value, key: &str) -> Option<&'v str> {
    v.get(key).and_then(Value::as_str)
}

fn bool_field(v: &Value, key: &str) -> bool {
    v.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn non_empty_array<'v>(v: &'v Value, key: &str) -> Option<&'v Vec<Value>> {
    v.get(key)
        .and_then(Value::as_array)
        .filter(|a| !a.is_empty())
}

fn non_empty_object<'v>(v: &'v Value, key: &str) -> Option<&'v Map<String, Value>> {
    v.get(key)
        .and_then(Value::as_object)
        .filter(|m| !m.is_empty())
}

/// Is this schema exclusively the JSON `null` type?
fn is_null_schema(v: &Value) -> bool {
    if v.get("const").is_some_and(Value::is_null) {
        return true;
    }
    match v.get("type") {
        Some(Value::String(t)) => t == "null",
        Some(Value::Array(a)) => !a.is_empty() && a.iter().all(|t| t.as_str() == Some("null")),
        _ => v
            .get("enum")
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty() && a.iter().all(Value::is_null)),
    }
}

fn value_to_enum_literal(v: &Value) -> EnumLiteral {
    match v {
        Value::String(s) => EnumLiteral::Str(s.clone()),
        Value::Bool(b) => EnumLiteral::Bool(*b),
        Value::Number(n) => match n.as_i64() {
            Some(i) => EnumLiteral::Int(i),
            None => EnumLiteral::Num(n.to_string()),
        },
        other => EnumLiteral::Str(other.to_string()),
    }
}

fn extract_constraints(schema: &Value) -> SchemaConstraints {
    let Some(obj) = schema.as_object() else {
        return SchemaConstraints::default();
    };
    let mut c = SchemaConstraints {
        min_length: obj.get("minLength").and_then(Value::as_u64),
        max_length: obj.get("maxLength").and_then(Value::as_u64),
        pattern: obj
            .get("pattern")
            .and_then(Value::as_str)
            .map(str::to_string),
        minimum: None,
        maximum: None,
        exclusive_minimum: None,
        exclusive_maximum: None,
        min_items: obj.get("minItems").and_then(Value::as_u64),
        max_items: obj.get("maxItems").and_then(Value::as_u64),
        unique_items: bool_field(schema, "uniqueItems"),
        format: obj
            .get("format")
            .and_then(Value::as_str)
            .map(str::to_string),
        content_media_type: obj
            .get("contentMediaType")
            .and_then(Value::as_str)
            .map(str::to_string),
        content_encoding: obj
            .get("contentEncoding")
            .and_then(Value::as_str)
            .map(str::to_string),
    };
    // OpenAPI 3.1 / JSON Schema 2020-12: exclusiveMinimum/Maximum are numbers;
    // OpenAPI 3.0: exclusiveMinimum/Maximum are booleans modifying minimum/maximum.
    let raw_min = obj
        .get("minimum")
        .and_then(Value::as_number)
        .map(|n| n.to_string());
    match obj.get("exclusiveMinimum") {
        Some(Value::Number(n)) => {
            c.exclusive_minimum = Some(n.to_string());
            c.minimum = raw_min;
        }
        Some(Value::Bool(true)) => {
            c.exclusive_minimum = raw_min;
        }
        _ => {
            c.minimum = raw_min;
        }
    }
    let raw_max = obj
        .get("maximum")
        .and_then(Value::as_number)
        .map(|n| n.to_string());
    match obj.get("exclusiveMaximum") {
        Some(Value::Number(n)) => {
            c.exclusive_maximum = Some(n.to_string());
            c.maximum = raw_max;
        }
        Some(Value::Bool(true)) => {
            c.exclusive_maximum = raw_max;
        }
        _ => {
            c.maximum = raw_max;
        }
    }
    c
}

fn is_binary_content_media(media_type: Option<&str>, encoding: Option<&str>) -> bool {
    if encoding.is_some_and(|e| e.eq_ignore_ascii_case("binary")) {
        return true;
    }
    if encoding.is_some() {
        // e.g. contentEncoding: base64 -> stays a JSON string wire type
        return false;
    }
    let Some(mt) = media_type else {
        return false;
    };
    let lc = mt.to_ascii_lowercase();
    let base = lc.split(';').next().unwrap_or("").trim();
    base == "application/octet-stream"
        || base.starts_with("image/")
        || base.starts_with("audio/")
        || base.starts_with("video/")
        || base == "application/pdf"
        || base == "application/zip"
}

/// Declared type list (without "null") plus nullability from 3.0 `nullable` / 3.1 type arrays.
fn declared_types(v: &Value) -> (Vec<String>, bool) {
    let mut nullable = bool_field(v, "nullable");
    let mut types = Vec::new();
    match v.get("type") {
        Some(Value::String(t)) => {
            if t == "null" {
                nullable = true;
            } else {
                types.push(t.clone());
            }
        }
        Some(Value::Array(a)) => {
            for t in a.iter().filter_map(Value::as_str) {
                if t == "null" {
                    nullable = true;
                } else if !types.iter().any(|x| x == t) {
                    types.push(t.to_string());
                }
            }
        }
        _ => {}
    }
    (types, nullable)
}

fn enum_literals(values: &[Value]) -> (Vec<EnumLiteral>, bool) {
    let mut out = Vec::new();
    let mut nullable = false;
    for v in values {
        let lit = match v {
            Value::Null => {
                nullable = true;
                continue;
            }
            Value::String(s) => EnumLiteral::Str(s.clone()),
            Value::Bool(b) => EnumLiteral::Bool(*b),
            Value::Number(n) => match n.as_i64() {
                Some(i) => EnumLiteral::Int(i),
                None => EnumLiteral::Num(n.to_string()),
            },
            other => EnumLiteral::Str(other.to_string()),
        };
        if !out.contains(&lit) {
            out.push(lit);
        }
    }
    (out, nullable)
}

fn enum_base(schema: &Value, values: &[EnumLiteral]) -> EnumBase {
    let (types, _) = declared_types(schema);
    match types.first().map(String::as_str) {
        Some("integer") => EnumBase::Integer,
        Some("number") => EnumBase::Number,
        Some("boolean") => EnumBase::Boolean,
        Some(_) => EnumBase::String,
        None => {
            if !values.is_empty() && values.iter().all(|v| matches!(v, EnumLiteral::Int(_))) {
                EnumBase::Integer
            } else if !values.is_empty() && values.iter().all(EnumLiteral::is_numeric) {
                EnumBase::Number
            } else if !values.is_empty() && values.iter().all(|v| matches!(v, EnumLiteral::Bool(_)))
            {
                EnumBase::Boolean
            } else {
                EnumBase::String
            }
        }
    }
}

impl<'a> Lower<'a> {
    fn new(root: &'a Value) -> Self {
        let mut schemas = BTreeMap::new();
        if let Some(m) = root
            .get("components")
            .and_then(|c| c.get("schemas"))
            .and_then(Value::as_object)
        {
            for (k, v) in m {
                schemas.insert(k.clone(), v);
            }
        }
        let mut root_defs = BTreeMap::new();
        if let Some(m) = root.get("$defs").and_then(Value::as_object) {
            for (k, v) in m {
                root_defs.insert(k.clone(), v);
            }
        }
        Lower {
            root,
            schemas,
            root_defs,
            component_model: BTreeMap::new(),
            defs_models: BTreeMap::new(),
            model_source: BTreeMap::new(),
            models: BTreeMap::new(),
            taken: BTreeSet::new(),
            building: BTreeSet::new(),
            ref_stack: Vec::new(),
            warnings: Vec::new(),
        }
    }

    fn warn(&mut self, msg: String) {
        if !self.warnings.contains(&msg) {
            self.warnings.push(msg);
        }
    }

    /// Does this component schema become a standalone model (vs. an inlined alias)?
    fn is_model_worthy(schema: &Value) -> bool {
        if !schema.is_object() || schema.get("$ref").is_some() {
            return false;
        }
        if let Some(values) = non_empty_array(schema, "enum") {
            return values.iter().any(|v| !v.is_null());
        }
        if non_empty_array(schema, "allOf").is_some() {
            return true;
        }
        for key in ["oneOf", "anyOf"] {
            if let Some(variants) = non_empty_array(schema, key) {
                let non_null = variants.iter().filter(|v| !is_null_schema(v)).count();
                if non_null > 1 {
                    return true;
                }
            }
        }
        if declared_types(schema).0.len() > 1 {
            return true;
        }
        non_empty_object(schema, "properties").is_some()
    }

    fn register_components(&mut self) {
        let keys: Vec<(String, bool)> = self
            .schemas
            .iter()
            .map(|(k, v)| (k.clone(), Self::is_model_worthy(v)))
            .collect();
        for (key, worthy) in keys {
            if !worthy {
                continue;
            }
            let mut base = pascal_case(&key);
            if base.is_empty() {
                base = "Model".to_string();
            }
            if base.chars().next().is_some_and(|c| c.is_ascii_digit()) {
                base = format!("Model{base}");
            }
            let name = dedupe(&base, &mut self.taken);
            self.model_source.insert(name.clone(), key.clone());
            self.component_model.insert(key, name);
        }
        let def_keys: Vec<(String, bool)> = self
            .root_defs
            .iter()
            .map(|(k, v)| (k.clone(), Self::is_model_worthy(v)))
            .collect();
        for (key, worthy) in def_keys {
            if !worthy {
                continue;
            }
            let mut base = pascal_case(&key);
            if base.is_empty() {
                base = "DefModel".to_string();
            }
            if base.chars().next().is_some_and(|c| c.is_ascii_digit()) {
                base = format!("Model{base}");
            }
            let name = dedupe(&base, &mut self.taken);
            let ptr = format!("#/$defs/{key}");
            self.model_source.insert(name.clone(), key);
            self.defs_models.insert(ptr, name);
        }
    }

    fn build_component_models(&mut self) -> Result<()> {
        let comps: Vec<(String, String)> = self
            .component_model
            .iter()
            .map(|(k, n)| (k.clone(), n.clone()))
            .collect();
        for (key, name) in comps {
            let Some(schema) = self.schemas.get(&key).copied() else {
                continue;
            };
            let model = self.model_from_schema(&name, &key, schema, 0)?;
            self.models.insert(name, model);
        }
        let root_def_list: Vec<(String, String)> = self
            .defs_models
            .iter()
            .map(|(ptr, n)| (ptr.clone(), n.clone()))
            .collect();
        for (ptr, name) in root_def_list {
            let key = ptr.strip_prefix("#/$defs/").unwrap_or(&ptr);
            let Some(schema) = self.root_defs.get(key).copied() else {
                continue;
            };
            let model = self.model_from_schema(&name, &ptr, schema, 0)?;
            self.models.insert(name, model);
        }
        Ok(())
    }

    fn model_from_schema(
        &mut self,
        name: &str,
        source: &str,
        schema: &'a Value,
        depth: usize,
    ) -> Result<Model> {
        let description = str_field(schema, "description").map(str::to_string);
        let deprecated = bool_field(schema, "deprecated");
        let kind = if let Some(values) = non_empty_array(schema, "enum") {
            let (vals, _) = enum_literals(values);
            ModelKind::Enum(EnumModel {
                base: enum_base(schema, &vals),
                values: vals,
            })
        } else if non_empty_array(schema, "allOf").is_none()
            && non_empty_object(schema, "properties").is_none()
            && (non_empty_array(schema, "oneOf").is_some()
                || non_empty_array(schema, "anyOf").is_some()
                || declared_types(schema).0.len() > 1)
        {
            ModelKind::Union(self.union_model(name, schema, depth)?)
        } else {
            ModelKind::Object(self.object_model(name, schema, depth)?)
        };
        Ok(Model {
            name: name.to_string(),
            source: source.to_string(),
            description,
            deprecated,
            kind,
        })
    }

    fn union_model(&mut self, name: &str, schema: &'a Value, depth: usize) -> Result<UnionModel> {
        let has_one_of = non_empty_array(schema, "oneOf").is_some();
        let has_any_of = non_empty_array(schema, "anyOf").is_some();
        if !has_one_of && !has_any_of {
            // OpenAPI 3.1 multi-type array, e.g. `type: ["string", "integer"]`
            let (types, _) = declared_types(schema);
            let constraints = extract_constraints(schema);
            let mut variants = Vec::new();
            for (idx, t_str) in types.iter().enumerate() {
                let hint = Hint::new(&format!("{name}Variant{idx}"));
                let kind = self.single_type_kind(t_str, schema, &hint, depth + 1)?;
                let tref = TypeRef::new(kind).with_constraints(constraints.clone());
                if !variants.contains(&tref) {
                    variants.push(tref);
                }
            }
            return Ok(UnionModel {
                kind: UnionKind::AnyOf,
                variants,
                discriminator: None,
            });
        }
        let (kind, key, label) = if has_one_of {
            (UnionKind::OneOf, "oneOf", "OneOf")
        } else {
            (UnionKind::AnyOf, "anyOf", "AnyOf")
        };
        let mut variants = Vec::new();
        if let Some(list) = schema.get(key).and_then(Value::as_array) {
            let mut inline_index = 0usize;
            for v in list {
                if is_null_schema(v) {
                    continue;
                }
                let hint = if inline_index == 0 {
                    Hint::new(&format!("{name}{label}"))
                } else {
                    Hint::new(&format!("{name}{label}{inline_index}"))
                };
                if v.get("$ref").is_none() {
                    inline_index += 1;
                }
                let t = self.schema_type(v, &hint, depth + 1)?;
                if !variants.contains(&t) {
                    variants.push(t);
                }
            }
        }
        let discriminator = schema.get("discriminator").and_then(|d| {
            str_field(d, "propertyName").map(|prop| self.discriminator(prop, d, &variants))
        });
        Ok(UnionModel {
            kind,
            variants,
            discriminator,
        })
    }

    fn discriminator(&mut self, prop: &str, d: &Value, variants: &[TypeRef]) -> Discriminator {
        let mut mapping: Vec<(String, String)> = Vec::new();
        if let Some(m) = d.get("mapping").and_then(Value::as_object) {
            for (value, target) in m {
                let Some(target) = target.as_str() else {
                    continue;
                };
                let comp = schema_component_name(target).unwrap_or_else(|| target.to_string());
                match self.component_model.get(&comp) {
                    Some(model) => mapping.push((value.clone(), model.clone())),
                    None => self.warn(format!(
                        "discriminator mapping `{value}` targets unknown schema `{target}`"
                    )),
                }
            }
        }
        if mapping.is_empty() {
            for v in variants {
                if let Some(model) = v.model_name() {
                    let source = self
                        .model_source
                        .get(model)
                        .cloned()
                        .unwrap_or_else(|| model.to_string());
                    mapping.push((source, model.to_string()));
                }
            }
        }
        Discriminator {
            property: prop.to_string(),
            mapping,
        }
    }

    fn object_model(&mut self, name: &str, schema: &'a Value, depth: usize) -> Result<ObjectModel> {
        let mut acc = PropAcc::default();
        let mut visited = BTreeSet::new();
        self.collect_props(name, schema, &mut acc, &mut visited, depth, true)?;
        let mut properties = Vec::new();
        for (prop_name, (ty, meta)) in acc.order.iter().filter_map(|n| {
            acc.props
                .get(n)
                .map(|(t, m)| (n.clone(), (t.clone(), m.clone())))
        }) {
            properties.push(Property {
                required: acc.required.contains(&prop_name),
                name: prop_name,
                ty,
                read_only: meta.read_only,
                write_only: meta.write_only,
                deprecated: meta.deprecated,
                description: meta.description,
            });
        }
        Ok(ObjectModel {
            properties,
            additional_properties: acc.additional,
            parents: acc.parents,
        })
    }

    /// Gather (flattened) properties of a schema, following `allOf` and its `$ref`s.
    fn collect_props(
        &mut self,
        model_name: &str,
        schema: &'a Value,
        acc: &mut PropAcc,
        visited: &mut BTreeSet<String>,
        depth: usize,
        top: bool,
    ) -> Result<()> {
        if depth > MAX_DEPTH {
            self.warn(format!("schema nesting too deep in `{model_name}`"));
            return Ok(());
        }
        if let Some(r) = str_field(schema, "$ref") {
            if visited.insert(r.to_string()) {
                let target = resolve_pointer(self.root, r)?;
                if let Some(comp) = schema_component_name(r) {
                    if let Some(parent) = self.component_model.get(&comp).cloned() {
                        if !top && !acc.parents.contains(&parent) {
                            acc.parents.push(parent);
                        }
                    }
                }
                self.collect_props(model_name, target, acc, visited, depth + 1, false)?;
            }
        }
        if let Some(parts) = schema.get("allOf").and_then(Value::as_array) {
            for part in parts {
                self.collect_props(model_name, part, acc, visited, depth + 1, false)?;
            }
        }
        if let Some(props) = schema.get("properties").and_then(Value::as_object) {
            for (pname, pschema) in props {
                let base = format!("{model_name}{}", pascal_case(pname));
                let ty = self.schema_type(pschema, &Hint::new(&base), depth + 1)?;
                let meta = PropMeta {
                    read_only: bool_field(pschema, "readOnly"),
                    write_only: bool_field(pschema, "writeOnly"),
                    deprecated: bool_field(pschema, "deprecated"),
                    description: str_field(pschema, "description").map(str::to_string),
                };
                let has_explicit_type = pschema.as_object().is_some_and(|o| {
                    o.contains_key("$ref")
                        || o.contains_key("type")
                        || o.contains_key("const")
                        || o.contains_key("properties")
                        || o.contains_key("additionalProperties")
                        || o.contains_key("items")
                        || o.contains_key("prefixItems")
                        || o.contains_key("contentMediaType")
                        || o.contains_key("enum")
                        || o.contains_key("allOf")
                        || o.contains_key("oneOf")
                        || o.contains_key("anyOf")
                });
                if let Some((prev_ty, prev_meta)) = acc.props.get(pname).cloned() {
                    let merged_ty = if !has_explicit_type && matches!(ty.kind, TypeKind::Any) {
                        prev_ty.nullable(ty.nullable)
                    } else {
                        ty
                    };
                    let merged_meta = PropMeta {
                        read_only: prev_meta.read_only || meta.read_only,
                        write_only: prev_meta.write_only || meta.write_only,
                        deprecated: prev_meta.deprecated || meta.deprecated,
                        description: meta.description.or(prev_meta.description),
                    };
                    acc.props.insert(pname.clone(), (merged_ty, merged_meta));
                } else {
                    acc.order.push(pname.clone());
                    acc.props.insert(pname.clone(), (ty, meta));
                }
            }
        }
        if let Some(req) = schema.get("required").and_then(Value::as_array) {
            for r in req.iter().filter_map(Value::as_str) {
                acc.required.insert(r.to_string());
            }
        }
        if let Some(ap) = schema.get("additionalProperties") {
            if ap.is_object() && ap.as_object().is_some_and(|m| !m.is_empty()) {
                let hint = Hint::new(&format!("{model_name}Value"));
                acc.additional = Some(self.schema_type(ap, &hint, depth + 1)?);
            } else if ap.as_bool() == Some(true) || ap.as_object().is_some_and(Map::is_empty) {
                acc.additional = Some(TypeRef::any());
            }
        } else if acc.additional.is_none()
            && bool_field(schema, "x-kubernetes-preserve-unknown-fields")
        {
            acc.additional = Some(TypeRef::any());
        }
        Ok(())
    }

    fn hoist(&mut self, base: &str, schema: &'a Value, depth: usize) -> Result<String> {
        let mut base = pascal_case(base);
        if base.is_empty() {
            base = "InlineModel".to_string();
        }
        if base.chars().next().is_some_and(|c| c.is_ascii_digit()) {
            base = format!("Model{base}");
        }
        let name = dedupe(&base, &mut self.taken);
        if !self.building.insert(name.clone()) {
            return Ok(name);
        }
        let model = self.model_from_schema(&name, &format!("inline:{name}"), schema, depth)?;
        self.building.remove(&name);
        self.models.insert(name.clone(), model);
        Ok(name)
    }

    /// Compute the type of a schema at some position, hoisting inline models as needed.
    fn schema_type(&mut self, schema: &'a Value, hint: &Hint, depth: usize) -> Result<TypeRef> {
        if depth > MAX_DEPTH {
            self.warn(format!(
                "schema nesting too deep near `{}`; using untyped value",
                hint.object
            ));
            return Ok(TypeRef::any());
        }
        let Some(obj) = schema.as_object() else {
            // `true` / `{}` schema → any
            return Ok(TypeRef::any());
        };
        let (types, mut nullable) = declared_types(schema);
        let constraints = extract_constraints(schema);

        if let Some(r) = obj.get("$ref").and_then(Value::as_str) {
            let mut resolved = self.ref_type(r, hint, depth, nullable)?;
            if !constraints.is_empty() && resolved.constraints.is_none() {
                resolved = resolved.with_constraints(constraints);
            }
            return Ok(resolved);
        }

        if let Some(const_val) = obj.get("const") {
            if const_val.is_null() {
                return Ok(TypeRef::any().nullable(true).with_constraints(constraints));
            }
            let lit = value_to_enum_literal(const_val);
            return Ok(TypeRef::new(TypeKind::Const(lit))
                .nullable(nullable)
                .with_constraints(constraints));
        }

        if let Some(parts) = non_empty_array(schema, "allOf") {
            let only_ref = parts.len() == 1 && non_empty_object(schema, "properties").is_none();
            if only_ref {
                if let Some(first) = parts.first() {
                    let mut t = self.schema_type(first, hint, depth + 1)?.nullable(nullable);
                    if !constraints.is_empty() && t.constraints.is_none() {
                        t = t.with_constraints(constraints);
                    }
                    return Ok(t);
                }
            }
            let name = self.hoist(&hint.object, schema, depth + 1)?;
            return Ok(TypeRef::new(TypeKind::Model(name))
                .nullable(nullable)
                .with_constraints(constraints));
        }

        for key in ["oneOf", "anyOf"] {
            if let Some(variants) = non_empty_array(schema, key) {
                let non_null: Vec<&Value> =
                    variants.iter().filter(|v| !is_null_schema(v)).collect();
                if non_null.len() != variants.len() {
                    nullable = true;
                }
                return match non_null.as_slice() {
                    [] => Ok(TypeRef::any().nullable(true).with_constraints(constraints)),
                    [single] => {
                        let mut t = self
                            .schema_type(single, hint, depth + 1)?
                            .nullable(nullable);
                        if !constraints.is_empty() && t.constraints.is_none() {
                            t = t.with_constraints(constraints);
                        }
                        Ok(t)
                    }
                    _ => {
                        let name = self.hoist(&hint.object, schema, depth + 1)?;
                        Ok(TypeRef::new(TypeKind::Model(name))
                            .nullable(nullable)
                            .with_constraints(constraints))
                    }
                };
            }
        }

        if let Some(values) = non_empty_array(schema, "enum") {
            let (vals, has_null) = enum_literals(values);
            if !vals.is_empty() {
                let mut ename = pascal_case(&hint.enumeration);
                if ename.is_empty() {
                    ename = "InlineEnum".to_string();
                } else if ename.chars().next().is_some_and(|c| c.is_ascii_digit()) {
                    ename = format!("Enum{ename}");
                }
                let e = InlineEnum {
                    name: ename,
                    values: EnumModel {
                        base: enum_base(schema, &vals),
                        values: vals,
                    },
                };
                return Ok(TypeRef::new(TypeKind::Enum(Box::new(e)))
                    .nullable(nullable || has_null)
                    .with_constraints(constraints));
            }
            return Ok(TypeRef::any().nullable(true).with_constraints(constraints));
        }

        if types.len() > 1 {
            let name = self.hoist(&hint.object, schema, depth + 1)?;
            return Ok(TypeRef::new(TypeKind::Model(name))
                .nullable(nullable)
                .with_constraints(constraints));
        }
        let ty = match types.first().map(String::as_str) {
            Some(t) => t.to_string(),
            None => {
                if obj.contains_key("properties") || obj.contains_key("additionalProperties") {
                    "object".to_string()
                } else if obj.contains_key("items") || obj.contains_key("prefixItems") {
                    "array".to_string()
                } else if obj.contains_key("contentMediaType")
                    || obj.contains_key("contentEncoding")
                {
                    "string".to_string()
                } else {
                    String::new()
                }
            }
        };
        let kind = self.single_type_kind(&ty, schema, hint, depth)?;
        Ok(TypeRef::new(kind)
            .nullable(nullable)
            .with_constraints(constraints))
    }

    fn single_type_kind(
        &mut self,
        ty: &str,
        schema: &'a Value,
        hint: &Hint,
        depth: usize,
    ) -> Result<TypeKind> {
        let Some(obj) = schema.as_object() else {
            return Ok(TypeKind::Any);
        };
        let format = str_field(schema, "format").unwrap_or("");
        let kind = match ty {
            "string" => {
                let cm = str_field(schema, "contentMediaType");
                let ce = str_field(schema, "contentEncoding");
                match format {
                    "date" => TypeKind::Date,
                    "date-time" => TypeKind::DateTime,
                    "uuid" => TypeKind::Uuid,
                    "decimal" => TypeKind::Decimal,
                    "binary" => TypeKind::Binary,
                    _ if is_binary_content_media(cm, ce) => TypeKind::Binary,
                    _ => TypeKind::String,
                }
            }
            "integer" => match format {
                "int64" => TypeKind::Long,
                _ => TypeKind::Integer,
            },
            "number" => match format {
                "float" => TypeKind::Float,
                "double" => TypeKind::Double,
                "int32" => TypeKind::Integer,
                "int64" => TypeKind::Long,
                _ => TypeKind::Number,
            },
            "boolean" => TypeKind::Boolean,
            "array" => {
                if let Some(prefix_items) = non_empty_array(schema, "prefixItems") {
                    let mut elems = Vec::with_capacity(prefix_items.len());
                    for (idx, item) in prefix_items.iter().enumerate() {
                        let h = Hint {
                            object: format!("{}Item{idx}", hint.object),
                            enumeration: format!("{}Item{idx}Enum", hint.object),
                        };
                        elems.push(self.schema_type(item, &h, depth + 1)?);
                    }
                    TypeKind::Tuple(elems)
                } else {
                    let inner = match obj.get("items") {
                        Some(items) => {
                            let h = Hint {
                                object: format!("{}Inner", hint.object),
                                enumeration: hint.enumeration.clone(),
                            };
                            self.schema_type(items, &h, depth + 1)?
                        }
                        None => TypeRef::any(),
                    };
                    TypeKind::Array(Box::new(inner))
                }
            }
            "object" => {
                if non_empty_object(schema, "properties").is_some() {
                    let name = self.hoist(&hint.object, schema, depth + 1)?;
                    TypeKind::Model(name)
                } else {
                    match obj.get("additionalProperties") {
                        Some(ap) if ap.as_object().is_some_and(|m| !m.is_empty()) => {
                            let h = Hint {
                                object: format!("{}Value", hint.object),
                                enumeration: hint.enumeration.clone(),
                            };
                            TypeKind::Map(Box::new(self.schema_type(ap, &h, depth + 1)?))
                        }
                        _ => TypeKind::FreeFormObject,
                    }
                }
            }
            _ => TypeKind::Any,
        };
        Ok(kind)
    }

    fn ref_type(&mut self, r: &str, hint: &Hint, depth: usize, nullable: bool) -> Result<TypeRef> {
        if let Some(comp) = schema_component_name(r) {
            if let Some(model) = self.component_model.get(&comp) {
                return Ok(TypeRef::new(TypeKind::Model(model.clone())).nullable(nullable));
            }
            if !self.schemas.contains_key(&comp) {
                return Err(GeneratorError::UnresolvedRef(r.to_string()));
            }
        }
        if let Some(model) = self.defs_models.get(r) {
            return Ok(TypeRef::new(TypeKind::Model(model.clone())).nullable(nullable));
        }
        // Nested `$defs` (e.g. `#/components/schemas/Order/$defs/LineItem`): hoist model-worthy defs
        // so recursive local `$defs` compile cleanly as named models.
        if let Some(def_seg) = r.rsplit_once("/$defs/").map(|(_, name)| name) {
            if !def_seg.is_empty() && !def_seg.contains('/') {
                let target = resolve_pointer(self.root, r)?;
                if Self::is_model_worthy(target) {
                    let mut base = pascal_case(def_seg);
                    if base.is_empty() {
                        base = "DefModel".to_string();
                    }
                    if base.chars().next().is_some_and(|c| c.is_ascii_digit()) {
                        base = format!("Model{base}");
                    }
                    let name = dedupe(&base, &mut self.taken);
                    self.defs_models.insert(r.to_string(), name.clone());
                    self.model_source.insert(name.clone(), def_seg.to_string());
                    let model = self.model_from_schema(&name, r, target, depth + 1)?;
                    self.models.insert(name.clone(), model);
                    return Ok(TypeRef::new(TypeKind::Model(name)).nullable(nullable));
                }
            }
        }
        // Alias (or non-component pointer): inline the target, guarding against cycles.
        if self.ref_stack.iter().any(|x| x == r) {
            self.warn(format!(
                "recursive alias `{r}` cannot be inlined; using untyped value"
            ));
            return Ok(TypeRef::any().nullable(nullable));
        }
        let target = resolve_pointer(self.root, r)?;
        self.ref_stack.push(r.to_string());
        let alias_hint = match schema_component_name(r) {
            Some(comp) => Hint::new(&pascal_case(&comp)),
            None => hint.clone(),
        };
        let res = self.schema_type(target, &alias_hint, depth + 1);
        self.ref_stack.pop();
        Ok(res?.nullable(nullable))
    }

    fn security_schemes(&mut self) -> BTreeMap<String, SecurityScheme> {
        let mut out = BTreeMap::new();
        let Some(m) = self
            .root
            .get("components")
            .and_then(|c| c.get("securitySchemes"))
            .and_then(Value::as_object)
        else {
            return out;
        };
        for (name, raw) in m {
            let Ok(s) = deref_chain(self.root, raw) else {
                self.warn(format!("security scheme `{name}` could not be resolved"));
                continue;
            };
            let scheme = match str_field(s, "type") {
                Some("http") => match str_field(s, "scheme").map(str::to_ascii_lowercase) {
                    Some(ref b) if b == "basic" => SecurityScheme::Basic,
                    _ => SecurityScheme::Bearer {
                        format: str_field(s, "bearerFormat").map(str::to_string),
                    },
                },
                Some("apiKey") => SecurityScheme::ApiKey {
                    name: str_field(s, "name").unwrap_or(name).to_string(),
                    location: match str_field(s, "in") {
                        Some("query") => ParamLocation::Query,
                        Some("cookie") => ParamLocation::Cookie,
                        _ => ParamLocation::Header,
                    },
                },
                Some("oauth2") => SecurityScheme::OAuth2,
                Some("openIdConnect") => SecurityScheme::OpenIdConnect,
                other => {
                    self.warn(format!(
                        "security scheme `{name}` has unsupported type {other:?}"
                    ));
                    continue;
                }
            };
            out.insert(name.clone(), scheme);
        }
        out
    }

    fn operations(&mut self, schemes: &BTreeMap<String, SecurityScheme>) -> Result<Vec<Operation>> {
        let mut ops = Vec::new();
        let mut used_ids = BTreeSet::new();
        let root = self.root;
        let mut sources: Vec<(String, &'a Value, bool)> = Vec::new();
        if let Some(paths) = root.get("paths").and_then(Value::as_object) {
            for (p, item) in paths {
                sources.push((p.clone(), item, false));
            }
        }
        if let Some(hooks) = root.get("webhooks").and_then(Value::as_object) {
            for (name, item) in hooks {
                let path = if name.starts_with('/') {
                    name.clone()
                } else {
                    format!("/{name}")
                };
                sources.push((path, item, true));
            }
        }
        for (path, raw_item, is_webhook) in sources {
            let item = deref_chain(root, raw_item)?;
            let path_params: Vec<&'a Value> = item
                .get("parameters")
                .and_then(Value::as_array)
                .map(|a| a.iter().collect())
                .unwrap_or_default();
            for method in HTTP_METHODS {
                let Some(op) = item.get(*method) else {
                    continue;
                };
                if !op.is_object() {
                    continue;
                }
                let lowered = self.operation(
                    &path,
                    method,
                    op,
                    &path_params,
                    is_webhook,
                    schemes,
                    &mut used_ids,
                )?;
                ops.push(lowered);
            }
        }
        Ok(ops)
    }

    #[allow(clippy::too_many_arguments)]
    fn operation(
        &mut self,
        path: &str,
        method: &str,
        op: &'a Value,
        path_params: &[&'a Value],
        is_webhook: bool,
        schemes: &BTreeMap<String, SecurityScheme>,
        used_ids: &mut BTreeSet<String>,
    ) -> Result<Operation> {
        let raw_id = match str_field(op, "operationId") {
            Some(id) if !id.trim().is_empty() => id.to_string(),
            _ => generate_operation_id(path, method),
        };
        let operation_id = if used_ids.insert(raw_id.clone()) {
            raw_id
        } else {
            let mut i = 0usize;
            loop {
                let c = format!("{raw_id}_{i}");
                if used_ids.insert(c.clone()) {
                    break c;
                }
                i += 1;
            }
        };
        let op_pascal = pascal_case(&operation_id);
        let tag = op
            .get("tags")
            .and_then(Value::as_array)
            .and_then(|t| t.first())
            .and_then(Value::as_str)
            .unwrap_or("default")
            .to_string();

        // Parameters: path-level first, operation-level overrides by (name, in).
        let mut raw_params: Vec<&'a Value> = Vec::new();
        for p in path_params {
            raw_params.push(deref_chain(self.root, p)?);
        }
        if let Some(list) = op.get("parameters").and_then(Value::as_array) {
            for p in list {
                let p = deref_chain(self.root, p)?;
                let key = (str_field(p, "name"), str_field(p, "in"));
                if let Some(slot) = raw_params
                    .iter_mut()
                    .find(|x| (str_field(x, "name"), str_field(x, "in")) == key)
                {
                    *slot = p;
                } else {
                    raw_params.push(p);
                }
            }
        }
        let mut params = Vec::new();
        for p in raw_params {
            let Some(name) = str_field(p, "name") else {
                self.warn(format!("{operation_id}: parameter without a name skipped"));
                continue;
            };
            let location = match str_field(p, "in") {
                Some("path") => ParamLocation::Path,
                Some("query") => ParamLocation::Query,
                Some("header") => ParamLocation::Header,
                Some("cookie") => ParamLocation::Cookie,
                other => {
                    self.warn(format!(
                        "{operation_id}: parameter `{name}` has invalid location {other:?}"
                    ));
                    continue;
                }
            };
            let schema = p.get("schema").or_else(|| {
                p.get("content")
                    .and_then(Value::as_object)
                    .and_then(|c| c.values().next())
                    .and_then(|m| m.get("schema"))
            });
            let hint = Hint::new(&format!("{op_pascal}{}", pascal_case(name)));
            let ty = match schema {
                Some(s) => self.schema_type(s, &hint, 1)?,
                None => TypeRef::new(TypeKind::String),
            };
            let style = str_field(p, "style").map(str::to_string);
            let explode = p
                .get("explode")
                .and_then(Value::as_bool)
                .unwrap_or(!matches!(style.as_deref(), Some(s) if s != "form"));
            params.push(Parameter {
                name: name.to_string(),
                location,
                required: location == ParamLocation::Path || bool_field(p, "required"),
                ty,
                description: str_field(p, "description").map(str::to_string),
                deprecated: bool_field(p, "deprecated"),
                explode,
                style,
            });
        }

        let body = match op.get("requestBody") {
            Some(rb) => {
                let rb = deref_chain(self.root, rb)?;
                self.request_body(rb, &op_pascal)?
            }
            None => None,
        };

        let mut responses: Vec<ResponseInfo> = Vec::new();
        if let Some(rs) = op.get("responses").and_then(Value::as_object) {
            for (code, raw) in rs {
                if code.starts_with("x-") {
                    continue;
                }
                let r = deref_chain(self.root, raw)?;
                responses.push(self.response(code, r, &op_pascal)?);
            }
        }
        let success_idx = responses
            .iter()
            .position(|r| r.status.starts_with('2'))
            .or_else(|| responses.iter().position(|r| r.status == "default"));
        let success = success_idx.and_then(|i| responses.get(i).cloned());
        let errors: Vec<ResponseInfo> = responses
            .iter()
            .enumerate()
            .filter(|(i, r)| Some(*i) != success_idx && !r.status.starts_with('2'))
            .map(|(_, r)| r.clone())
            .collect();

        let security_value = op.get("security").or_else(|| self.root.get("security"));
        let mut security = Vec::new();
        if let Some(reqs) = security_value.and_then(Value::as_array) {
            for req in reqs {
                if let Some(m) = req.as_object() {
                    for name in m.keys() {
                        if !schemes.contains_key(name) {
                            self.warn(format!("{operation_id}: unknown security scheme `{name}`"));
                            continue;
                        }
                        if !security.contains(name) {
                            security.push(name.clone());
                        }
                    }
                }
            }
        }

        Ok(Operation {
            operation_id,
            method: method.to_ascii_uppercase(),
            path: path.to_string(),
            tag,
            summary: str_field(op, "summary").map(str::to_string),
            description: str_field(op, "description").map(str::to_string),
            deprecated: bool_field(op, "deprecated"),
            params,
            body,
            success,
            errors,
            security,
            is_webhook,
        })
    }

    fn request_body(&mut self, rb: &'a Value, op_pascal: &str) -> Result<Option<RequestBody>> {
        let Some(content) = rb.get("content").and_then(Value::as_object) else {
            return Ok(None);
        };
        let Some((ct, media)) = pick_media(content, true) else {
            return Ok(None);
        };
        let required = bool_field(rb, "required");
        let description = str_field(rb, "description").map(str::to_string);
        let schema = media.get("schema");
        let kind = classify_body(&ct, schema);
        let explicit_name = str_field(rb, "x-codegen-request-body-name").map(str::to_string);
        match kind {
            BodyKind::Multipart | BodyKind::FormUrlEncoded => {
                let mut fields = Vec::new();
                if let Some(s) = schema {
                    let mut acc = PropAcc::default();
                    let mut visited = BTreeSet::new();
                    let base = format!("{op_pascal}Request");
                    self.collect_props(&base, s, &mut acc, &mut visited, 1, true)?;
                    for n in &acc.order {
                        if let Some((ty, meta)) = acc.props.get(n) {
                            fields.push(FormField {
                                name: n.clone(),
                                is_file: ty.is_binary(),
                                ty: ty.clone(),
                                required: acc.required.contains(n),
                                description: meta.description.clone(),
                            });
                        }
                    }
                }
                Ok(Some(RequestBody {
                    kind,
                    content_type: ct,
                    required,
                    ty: None,
                    form_fields: fields,
                    param_name: explicit_name.unwrap_or_else(|| "body".to_string()),
                    description,
                }))
            }
            BodyKind::Json => {
                let hint = Hint::new(&format!("{op_pascal}Request"));
                let ty = match schema {
                    Some(s) => self.schema_type(s, &hint, 1)?,
                    None => TypeRef::any(),
                };
                let param_name = explicit_name.unwrap_or_else(|| match ty.model_name() {
                    Some(m) => camel_case(m),
                    None => "body".to_string(),
                });
                Ok(Some(RequestBody {
                    kind,
                    content_type: ct,
                    required,
                    ty: Some(ty),
                    form_fields: Vec::new(),
                    param_name,
                    description,
                }))
            }
            BodyKind::Binary | BodyKind::Text => Ok(Some(RequestBody {
                kind,
                content_type: ct,
                required,
                ty: Some(TypeRef::new(if kind == BodyKind::Binary {
                    TypeKind::Binary
                } else {
                    TypeKind::String
                })),
                form_fields: Vec::new(),
                param_name: explicit_name.unwrap_or_else(|| "body".to_string()),
                description,
            })),
        }
    }

    fn response(&mut self, code: &str, r: &'a Value, op_pascal: &str) -> Result<ResponseInfo> {
        let description = str_field(r, "description").map(str::to_string);
        let picked = r
            .get("content")
            .and_then(Value::as_object)
            .and_then(|c| pick_media(c, false));
        let Some((ct, media)) = picked else {
            return Ok(ResponseInfo {
                status: code.to_string(),
                description,
                kind: ResponseKind::Empty,
                content_type: None,
                ty: None,
            });
        };
        let schema = media.get("schema");
        let kind = match classify_body(&ct, schema) {
            BodyKind::Binary => ResponseKind::Binary,
            BodyKind::Text => ResponseKind::Text,
            _ => ResponseKind::Json,
        };
        let ty = match (kind, schema) {
            (ResponseKind::Json, Some(s)) => {
                let label = if code == "default" {
                    "Default".to_string()
                } else {
                    code.to_string()
                };
                let hint = Hint::new(&format!("{op_pascal}{label}Response"));
                Some(self.schema_type(s, &hint, 1)?)
            }
            (ResponseKind::Json, None) => Some(TypeRef::any()),
            (ResponseKind::Binary, _) => Some(TypeRef::new(TypeKind::Binary)),
            (ResponseKind::Text, _) => Some(TypeRef::new(TypeKind::String)),
            (ResponseKind::Empty, _) => None,
        };
        Ok(ResponseInfo {
            status: code.to_string(),
            description,
            kind,
            content_type: Some(ct),
            ty,
        })
    }
}

#[derive(Clone, Default)]
struct PropMeta {
    read_only: bool,
    write_only: bool,
    deprecated: bool,
    description: Option<String>,
}

#[derive(Default)]
struct PropAcc {
    order: Vec<String>,
    props: BTreeMap<String, (TypeRef, PropMeta)>,
    required: BTreeSet<String>,
    additional: Option<TypeRef>,
    parents: Vec<String>,
}

fn is_json_mime(ct: &str) -> bool {
    let ct = ct.to_ascii_lowercase();
    let base = ct.split(';').next().unwrap_or("").trim();
    base == "application/json"
        || base.ends_with("+json")
        || base == "*/*"
        || base == "application/*"
}

fn classify_body(ct: &str, schema: Option<&Value>) -> BodyKind {
    let lc = ct.to_ascii_lowercase();
    let base = lc.split(';').next().unwrap_or("").trim().to_string();
    if is_json_mime(&base) {
        return BodyKind::Json;
    }
    if base == "multipart/form-data" || base.starts_with("multipart/") {
        return BodyKind::Multipart;
    }
    if base == "application/x-www-form-urlencoded" {
        return BodyKind::FormUrlEncoded;
    }
    let schema_binary = schema
        .map(|s| {
            str_field(s, "format") == Some("binary")
                || is_binary_content_media(
                    str_field(s, "contentMediaType"),
                    str_field(s, "contentEncoding"),
                )
        })
        .unwrap_or(false);
    if base.starts_with("text/") && !schema_binary {
        return BodyKind::Text;
    }
    if base == "application/octet-stream"
        || base.starts_with("image/")
        || base.starts_with("audio/")
        || base.starts_with("video/")
        || base == "application/pdf"
        || base == "application/zip"
        || schema_binary
    {
        return BodyKind::Binary;
    }
    if base == "application/x-ndjson" || base == "application/ndjson" {
        if schema
            .and_then(|s| str_field(s, "type"))
            .is_some_and(|t| t == "string")
            || schema.is_none()
        {
            return BodyKind::Text;
        }
        return BodyKind::Json;
    }
    if base.ends_with("/xml") || base.ends_with("+xml") {
        return BodyKind::Text;
    }
    BodyKind::Json
}

/// Pick the preferred media type: JSON first, then form encodings (request) / binary / text.
fn pick_media(content: &Map<String, Value>, request: bool) -> Option<(String, &Value)> {
    let rank = |ct: &str| -> u8 {
        let lc = ct.to_ascii_lowercase();
        if lc.starts_with("application/json") {
            0
        } else if is_json_mime(&lc) {
            1
        } else if request && lc.starts_with("multipart/form-data") {
            2
        } else if request && lc.starts_with("application/x-www-form-urlencoded") {
            3
        } else {
            4
        }
    };
    content
        .iter()
        .min_by_key(|(ct, _)| rank(ct))
        .map(|(ct, m)| (ct.clone(), m))
}

/// Upstream `getOrGenerateOperationId`: `/pets/{petId}` + `get` → `petsPetIdGet`.
pub fn generate_operation_id(path: &str, method: &str) -> String {
    let tmp = path.replace(['{', '}'], "");
    let mut out = String::new();
    if tmp == "/" || tmp.is_empty() {
        out.push_str("root");
    }
    let combined = format!("{tmp}/{method}");
    for part in combined.split('/').filter(|p| !p.is_empty()) {
        if out.is_empty() {
            let mut chars = part.chars();
            if let Some(f) = chars.next() {
                out.push(f.to_ascii_lowercase());
                out.push_str(chars.as_str());
            }
        } else {
            out.push_str(&pascal_case(part));
        }
    }
    let sanitized: String = out
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    if sanitized.is_empty() {
        "operation".to_string()
    } else {
        sanitized
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn spec(schemas: Value) -> Value {
        json!({"openapi": "3.0.3", "info": {"title": "t", "version": "1"}, "paths": {},
               "components": {"schemas": schemas}})
    }

    #[test]
    fn generated_operation_ids_match_upstream() {
        assert_eq!(
            generate_operation_id("/pets/{petId}", "get"),
            "petsPetIdGet"
        );
        assert_eq!(
            generate_operation_id("/repos/{owner}/{repo}/labels", "get"),
            "reposOwnerRepoLabelsGet"
        );
        assert_eq!(generate_operation_id("/", "get"), "rootGet");
        assert_eq!(
            generate_operation_id("/eventDelivered", "post"),
            "eventDeliveredPost"
        );
    }

    #[test]
    fn self_recursive_schema_terminates() {
        let doc = spec(json!({"Node": {"type": "object", "properties": {
            "children": {"type": "array", "items": {"$ref": "#/components/schemas/Node"}},
            "parent": {"$ref": "#/components/schemas/Node"}}}}));
        let ir = build_ir(&doc).unwrap();
        assert_eq!(ir.models.len(), 1);
    }

    #[test]
    fn recursive_alias_terminates() {
        let doc = spec(json!({
            "A": {"type": "array", "items": {"$ref": "#/components/schemas/B"}},
            "B": {"type": "array", "items": {"$ref": "#/components/schemas/A"}},
            "Holder": {"type": "object", "properties": {"a": {"$ref": "#/components/schemas/A"}}}
        }));
        let ir = build_ir(&doc).unwrap();
        assert!(ir.models.contains_key("Holder"));
        assert!(!ir.warnings.is_empty());
    }

    #[test]
    fn mutual_allof_cycle_terminates() {
        let doc = spec(json!({
            "A": {"allOf": [{"$ref": "#/components/schemas/B"}], "properties": {"a": {"type": "string"}}},
            "B": {"allOf": [{"$ref": "#/components/schemas/A"}], "properties": {"b": {"type": "string"}}}
        }));
        let ir = build_ir(&doc).unwrap();
        assert_eq!(ir.models.len(), 2);
    }

    #[test]
    fn nullable_forms() {
        let doc = json!({"openapi": "3.1.0", "info": {"title": "t", "version": "1"}, "paths": {},
            "components": {"schemas": {"P": {"type": "object", "properties": {
                "a": {"type": ["string", "null"]},
                "b": {"oneOf": [{"$ref": "#/components/schemas/Q"}, {"type": "null"}]},
                "c": {"type": "integer", "nullable": true}}},
                "Q": {"type": "object", "properties": {"x": {"type": "string"}}}}}});
        let ir = build_ir(&doc).unwrap();
        let Some(ModelKind::Object(o)) = ir.models.get("P").map(|m| &m.kind) else {
            panic!("P must be an object");
        };
        assert!(o.properties.iter().all(|p| p.ty.nullable));
        assert_eq!(
            o.properties.iter().find(|p| p.name == "b").unwrap().ty.kind,
            TypeKind::Model("Q".into())
        );
    }

    #[test]
    fn aliases_are_inlined() {
        let doc = spec(json!({
            "Tags": {"type": "array", "items": {"type": "string"}},
            "Labels": {"type": "object", "additionalProperties": {"type": "string"}},
            "Item": {"type": "object", "properties": {"tags": {"$ref": "#/components/schemas/Tags"},
                                                       "labels": {"$ref": "#/components/schemas/Labels"}}}
        }));
        let ir = build_ir(&doc).unwrap();
        assert_eq!(ir.models.keys().collect::<Vec<_>>(), vec!["Item"]);
    }

    #[test]
    fn swagger_1_2_is_rejected_and_swagger_2_0_upgrades() {
        let legacy = json!({"swagger": "1.2"});
        assert!(matches!(
            build_ir(&legacy),
            Err(GeneratorError::UnsupportedVersion(_))
        ));
        let sw2 = json!({
            "swagger": "2.0",
            "info": {"title": "SW2", "version": "1.0"},
            "paths": {}
        });
        let ir = build_ir(&sw2).unwrap();
        assert_eq!(ir.title, "SW2");
    }
}

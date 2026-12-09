//! Multi-file relative `$ref` bundler with cycle detection and path traversal sandboxing.
//!
//! Resolves relative file `$ref`s (e.g. `./common.yaml#/components/schemas/Money`,
//! `./paths/orders.yaml`) into a single self-contained `serde_json::Value` document while:
//! * enforcing a filesystem sandbox rooted at the entry spec's directory (rejecting `..` or
//!   symlink escapes unless `allow_outside_root` is explicitly enabled);
//! * rejecting remote URLs (`http://`, `https://`, etc.) so loading never touches the network;
//! * hoisting external schema components into `#/components/schemas/<Name>` with deterministic
//!   deduplication so recursive cross-file schemas terminate cleanly;
//! * detecting non-schema cross-file `$ref` cycles and reporting [`GeneratorError::RefCycle`].

use crate::error::{GeneratorError, Result};
use crate::loader::parse_spec;
use crate::naming::{dedupe, pascal_case};
use crate::pointer::{resolve_pointer, schema_component_name};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};

/// Options controlling multi-file OpenAPI spec loading and `$ref` bundling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadOptions {
    /// Allow relative `$ref` paths that resolve outside the entry specification's directory.
    /// Defaults to `false` (strict path traversal sandboxing).
    pub allow_outside_root: bool,
    /// Maximum cross-file `$ref` nesting depth.
    pub max_depth: usize,
}

impl Default for LoadOptions {
    fn default() -> Self {
        Self {
            allow_outside_root: false,
            max_depth: 64,
        }
    }
}

/// Load an OpenAPI YAML/JSON file from `path`, recursively resolving any relative file `$ref`s
/// into a single bundled [`Value`].
pub fn load_spec_from_path(path: &Path, opts: &LoadOptions) -> Result<Value> {
    let canonical_entry = fs::canonicalize(path)
        .map_err(|e| GeneratorError::Io(format!("failed to access `{}`: {e}", path.display())))?;
    let sandbox_root = canonical_entry
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));

    let text = fs::read_to_string(&canonical_entry).map_err(|e| {
        GeneratorError::Io(format!(
            "failed to read `{}`: {e}",
            canonical_entry.display()
        ))
    })?;
    let root_doc = parse_spec(&text)?;

    let mut bundler = Bundler::new(canonical_entry.clone(), sandbox_root, opts.clone());
    bundler
        .cache
        .insert(canonical_entry.clone(), root_doc.clone());

    // Pre-populate root component schema & `$defs` names so hoisted external schemas never collide.
    if let Some(schemas) = root_doc
        .get("components")
        .and_then(|c| c.get("schemas"))
        .and_then(Value::as_object)
        .or_else(|| root_doc.get("definitions").and_then(Value::as_object))
    {
        for k in schemas.keys() {
            bundler.used_schema_names.insert(k.clone());
        }
    }
    if let Some(defs) = root_doc.get("$defs").and_then(Value::as_object) {
        for k in defs.keys() {
            bundler.used_schema_names.insert(k.clone());
        }
    }

    let mut bundled = bundler.bundle_value(&root_doc, &canonical_entry, Ctx::General, 0)?;

    // Merge newly hoisted external schemas into `components.schemas`.
    if !bundler.hoisted_bodies.is_empty() {
        if let Some(root_obj) = bundled.as_object_mut() {
            let comps = root_obj
                .entry("components".to_string())
                .or_insert_with(|| Value::Object(Map::new()));
            if let Some(comps_obj) = comps.as_object_mut() {
                let schemas = comps_obj
                    .entry("schemas".to_string())
                    .or_insert_with(|| Value::Object(Map::new()));
                if let Some(schemas_obj) = schemas.as_object_mut() {
                    for (name, schema_val) in bundler.hoisted_bodies {
                        schemas_obj.insert(name, schema_val);
                    }
                }
            }
        }
    }

    if crate::swagger2::is_swagger2(&bundled) {
        bundled = crate::swagger2::upgrade_swagger2(&bundled)?;
    }

    Ok(bundled)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ctx {
    General,
    Schema,
    DiscriminatorMapping,
}

struct Bundler {
    entry_file: PathBuf,
    sandbox_root: PathBuf,
    opts: LoadOptions,
    cache: BTreeMap<PathBuf, Value>,
    used_schema_names: BTreeSet<String>,
    /// (canonical_file, pointer) -> hoisted schema component name in root.
    hoisted_map: BTreeMap<(PathBuf, String), String>,
    /// hoisted schema component name -> bundled schema Value.
    hoisted_bodies: BTreeMap<String, Value>,
    /// Active non-schema resolution stack for cycle detection.
    active_stack: Vec<(PathBuf, String)>,
}

impl Bundler {
    fn new(entry_file: PathBuf, sandbox_root: PathBuf, opts: LoadOptions) -> Self {
        Self {
            entry_file,
            sandbox_root,
            opts,
            cache: BTreeMap::new(),
            used_schema_names: BTreeSet::new(),
            hoisted_map: BTreeMap::new(),
            hoisted_bodies: BTreeMap::new(),
            active_stack: Vec::new(),
        }
    }

    fn load_file(&mut self, canonical: &Path) -> Result<Value> {
        if let Some(v) = self.cache.get(canonical) {
            return Ok(v.clone());
        }
        let text = fs::read_to_string(canonical).map_err(|e| {
            GeneratorError::Io(format!("failed to read `{}`: {e}", canonical.display()))
        })?;
        let parsed = parse_spec(&text)?;
        self.cache.insert(canonical.to_path_buf(), parsed.clone());
        Ok(parsed)
    }

    fn resolve_target_path(
        &self,
        current_file: &Path,
        raw_ref: &str,
        file_part: &str,
    ) -> Result<PathBuf> {
        if file_part.is_empty() {
            return Ok(current_file.to_path_buf());
        }
        if is_remote_uri(file_part) {
            return Err(GeneratorError::ExternalRef(raw_ref.to_string()));
        }
        if file_part.contains('\0') || file_part.contains('\\') {
            return Err(GeneratorError::PathTraversal(raw_ref.to_string()));
        }
        let candidate_path = Path::new(file_part);
        if candidate_path.is_absolute() && !self.opts.allow_outside_root {
            return Err(GeneratorError::PathTraversal(raw_ref.to_string()));
        }
        let base_dir = current_file.parent().unwrap_or_else(|| Path::new("."));
        let joined = if candidate_path.is_absolute() {
            candidate_path.to_path_buf()
        } else {
            base_dir.join(candidate_path)
        };
        let normalized = normalize_lexical(&joined);
        if !self.opts.allow_outside_root && !normalized.starts_with(&self.sandbox_root) {
            return Err(GeneratorError::PathTraversal(raw_ref.to_string()));
        }
        let canonical = fs::canonicalize(&normalized).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                GeneratorError::UnresolvedRef(raw_ref.to_string())
            } else {
                GeneratorError::Io(format!("failed to resolve `{raw_ref}`: {e}"))
            }
        })?;
        if !self.opts.allow_outside_root && !canonical.starts_with(&self.sandbox_root) {
            return Err(GeneratorError::PathTraversal(raw_ref.to_string()));
        }
        Ok(canonical)
    }

    fn bundle_value(
        &mut self,
        value: &Value,
        current_file: &Path,
        ctx: Ctx,
        depth: usize,
    ) -> Result<Value> {
        if depth > self.opts.max_depth {
            return Err(GeneratorError::RefCycle(
                "external $ref resolution exceeded depth limit".into(),
            ));
        }
        match value {
            Value::Array(items) => {
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    out.push(self.bundle_value(item, current_file, ctx, depth)?);
                }
                Ok(Value::Array(out))
            }
            Value::Object(map) => {
                if let Some(raw_ref) = map.get("$ref").and_then(Value::as_str) {
                    return self.bundle_ref_object(map, raw_ref, current_file, ctx, depth);
                }
                let mut out = Map::with_capacity(map.len());
                for (k, v) in map {
                    let child_ctx = next_context(ctx, k);
                    if ctx == Ctx::DiscriminatorMapping {
                        if let Some(target_str) = v.as_str() {
                            if let Some(rewritten) =
                                self.rewrite_discriminator_target(target_str, current_file, depth)?
                            {
                                out.insert(k.clone(), Value::String(rewritten));
                                continue;
                            }
                        }
                    }
                    out.insert(
                        k.clone(),
                        self.bundle_value(v, current_file, child_ctx, depth)?,
                    );
                }
                Ok(Value::Object(out))
            }
            other => Ok(other.clone()),
        }
    }

    fn rewrite_discriminator_target(
        &mut self,
        target: &str,
        current_file: &Path,
        depth: usize,
    ) -> Result<Option<String>> {
        let (file_part, fragment) = split_ref(target);
        let is_same_root = file_part.is_empty() && current_file == self.entry_file;
        if is_same_root {
            return Ok(None);
        }
        // Bare component name (no `#` and no path separator or extension) — leave to lowerer.
        if fragment.is_none()
            && !file_part.contains('/')
            && !file_part.contains('\\')
            && !file_part.ends_with(".yaml")
            && !file_part.ends_with(".yml")
            && !file_part.ends_with(".json")
        {
            return Ok(None);
        }
        let target_file = self.resolve_target_path(current_file, target, file_part)?;
        let pointer = fragment.unwrap_or("").to_string();
        if target_file == self.entry_file {
            return Ok(Some(format!("#{pointer}")));
        }
        let name = self.hoist_external_schema(&target_file, &pointer, target, depth + 1)?;
        Ok(Some(format!("#/components/schemas/{name}")))
    }

    fn bundle_ref_object(
        &mut self,
        map: &Map<String, Value>,
        raw_ref: &str,
        current_file: &Path,
        ctx: Ctx,
        depth: usize,
    ) -> Result<Value> {
        let (file_part, fragment) = split_ref(raw_ref);
        let pointer = fragment.unwrap_or("").to_string();
        let target_file = self.resolve_target_path(current_file, raw_ref, file_part)?;

        // If the ref targets the entry file itself, rewrite as same-document `#...` ref.
        if target_file == self.entry_file {
            let mut out = Map::with_capacity(map.len());
            out.insert("$ref".to_string(), Value::String(format!("#{pointer}")));
            for (k, v) in map {
                if k == "$ref" {
                    continue;
                }
                out.insert(
                    k.clone(),
                    self.bundle_value(v, current_file, next_context(ctx, k), depth)?,
                );
            }
            return Ok(Value::Object(out));
        }

        // External file target: check if it should be hoisted as a named component schema.
        let target_doc = self.load_file(&target_file)?;
        let target_val = lookup_fragment(&target_doc, &pointer, raw_ref)?.clone();
        let is_schema_pointer = schema_component_name(&format!("#{pointer}")).is_some();
        let hoist_as_schema =
            is_schema_pointer || (ctx == Ctx::Schema && looks_like_hoistable_schema(&target_val));

        if hoist_as_schema {
            let name = self.hoist_external_schema(&target_file, &pointer, raw_ref, depth + 1)?;
            let mut out = Map::with_capacity(map.len());
            out.insert(
                "$ref".to_string(),
                Value::String(format!("#/components/schemas/{name}")),
            );
            // Preserve OpenAPI 3.1 sibling keywords (e.g. description, nullable).
            for (k, v) in map {
                if k == "$ref" {
                    continue;
                }
                out.insert(
                    k.clone(),
                    self.bundle_value(v, current_file, next_context(ctx, k), depth)?,
                );
            }
            return Ok(Value::Object(out));
        }

        // Non-schema external ref (path item, parameter, requestBody, response, alias, etc.):
        // inline it while checking for cross-file cycles.
        let key = (target_file.clone(), pointer.clone());
        if self.active_stack.iter().any(|k| k == &key) {
            return Err(GeneratorError::RefCycle(format!(
                "{raw_ref} (cyclic external $ref)"
            )));
        }
        self.active_stack.push(key);
        let resolved = self.bundle_value(&target_val, &target_file, ctx, depth + 1);
        self.active_stack.pop();
        let mut resolved = resolved?;

        // Merge any sibling properties from the referencing object (except `$ref`).
        if map.len() > 1 {
            if let Some(res_obj) = resolved.as_object_mut() {
                for (k, v) in map {
                    if k == "$ref" {
                        continue;
                    }
                    let bundled_sibling =
                        self.bundle_value(v, current_file, next_context(ctx, k), depth)?;
                    res_obj.insert(k.clone(), bundled_sibling);
                }
            }
        }
        Ok(resolved)
    }

    fn hoist_external_schema(
        &mut self,
        target_file: &Path,
        pointer: &str,
        raw_ref: &str,
        depth: usize,
    ) -> Result<String> {
        let key = (target_file.to_path_buf(), pointer.to_string());
        if let Some(existing) = self.hoisted_map.get(&key) {
            return Ok(existing.clone());
        }
        let target_doc = self.load_file(target_file)?;
        let target_val = lookup_fragment(&target_doc, pointer, raw_ref)?.clone();

        // If the target itself is purely another `$ref`, chase it through bundling while
        // guarding against direct ref-to-ref cycles.
        if let Some(inner_ref) = target_val.get("$ref").and_then(Value::as_str) {
            if target_val.as_object().is_some_and(|m| m.len() == 1) {
                if self.active_stack.iter().any(|k| k == &key) {
                    return Err(GeneratorError::RefCycle(format!(
                        "{raw_ref} (cyclic schema $ref)"
                    )));
                }
                self.active_stack.push(key);
                let (fp, frag) = split_ref(inner_ref);
                let next_file = self.resolve_target_path(target_file, inner_ref, fp)?;
                let next_ptr = frag.unwrap_or("").to_string();
                let res = if next_file == self.entry_file {
                    schema_component_name(&format!("#{next_ptr}"))
                        .ok_or_else(|| GeneratorError::UnresolvedRef(inner_ref.to_string()))
                } else {
                    self.hoist_external_schema(&next_file, &next_ptr, inner_ref, depth + 1)
                };
                self.active_stack.pop();
                return res;
            }
        }

        let desired = derive_schema_name(target_file, pointer);
        let name = dedupe(&desired, &mut self.used_schema_names);
        // Register BEFORE recursing into target_val so mutual cross-file recursion terminates!
        self.hoisted_map.insert(key, name.clone());

        let bundled = self.bundle_value(&target_val, target_file, Ctx::Schema, depth)?;
        self.hoisted_bodies.insert(name.clone(), bundled);
        Ok(name)
    }
}

fn split_ref(reference: &str) -> (&str, Option<&str>) {
    match reference.split_once('#') {
        Some((file_part, frag)) => (file_part, Some(frag)),
        None => (reference, None),
    }
}

fn is_remote_uri(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("ftp://")
        || lower.starts_with("file://")
        || lower.contains("://")
}

fn lookup_fragment<'a>(doc: &'a Value, pointer: &str, raw_ref: &str) -> Result<&'a Value> {
    if pointer.is_empty() {
        return Ok(doc);
    }
    resolve_pointer(doc, &format!("#{pointer}"))
        .map_err(|_| GeneratorError::UnresolvedRef(raw_ref.to_string()))
}

fn looks_like_hoistable_schema(v: &Value) -> bool {
    let Some(obj) = v.as_object() else {
        return false;
    };
    obj.get("properties").is_some_and(Value::is_object)
        || obj.get("allOf").is_some_and(Value::is_array)
        || obj.get("oneOf").is_some_and(Value::is_array)
        || obj.get("anyOf").is_some_and(Value::is_array)
        || obj.get("enum").is_some_and(Value::is_array)
}

fn derive_schema_name(file: &Path, pointer: &str) -> String {
    if let Some(comp) = schema_component_name(&format!("#{pointer}")) {
        return comp;
    }
    if let Some(last) = pointer.split('/').rev().find(|seg| !seg.is_empty()) {
        let p = pascal_case(last);
        if !p.is_empty() {
            return p;
        }
    }
    if let Some(stem) = file.file_stem().and_then(|s| s.to_str()) {
        let p = pascal_case(stem);
        if !p.is_empty() {
            return p;
        }
    }
    "ExternalModel".to_string()
}

fn next_context(cur: Ctx, key: &str) -> Ctx {
    match key {
        "schema"
        | "schemas"
        | "$defs"
        | "items"
        | "prefixItems"
        | "additionalProperties"
        | "allOf"
        | "oneOf"
        | "anyOf"
        | "properties" => Ctx::Schema,
        "mapping" => Ctx::DiscriminatorMapping,
        "paths" | "webhooks" | "parameters" | "requestBody" | "requestBodies" | "responses"
        | "headers" | "securitySchemes" => Ctx::General,
        _ => cur,
    }
}

/// Lexically normalize `.` and `..` components without touching the filesystem.
fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    let mut is_abs = false;
    for comp in path.components() {
        match comp {
            Component::Prefix(_) | Component::RootDir => {
                is_abs = true;
                out.push(comp);
            }
            Component::CurDir => {}
            Component::ParentDir => {
                let can_pop = matches!(out.components().next_back(), Some(Component::Normal(_)));
                if can_pop {
                    out.pop();
                } else if !is_abs {
                    out.push(comp);
                }
            }
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{build_ir, validate};

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "openapi-generator-rs-bundle-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn resolves_multifile_schemas_and_paths() {
        let dir = temp_dir("basic");
        fs::create_dir_all(dir.join("schemas")).unwrap();
        fs::create_dir_all(dir.join("paths")).unwrap();

        fs::write(
            dir.join("schemas/common.yaml"),
            r#"
components:
  schemas:
    Currency:
      type: string
      enum: [EUR, USD]
    Money:
      type: object
      required: [amount, currency]
      properties:
        amount:
          type: string
          format: decimal
        currency:
          $ref: '#/components/schemas/Currency'
"#,
        )
        .unwrap();

        fs::write(
            dir.join("paths/orders.yaml"),
            r#"
get:
  operationId: listOrders
  tags: [orders]
  responses:
    '200':
      description: OK
      content:
        application/json:
          schema:
            type: array
            items:
              $ref: '../schemas/common.yaml#/components/schemas/Money'
"#,
        )
        .unwrap();

        let entry = dir.join("openapi.yaml");
        fs::write(
            &entry,
            r#"
openapi: 3.1.0
info:
  title: MultiFile
  version: 1.0.0
paths:
  /orders:
    $ref: './paths/orders.yaml'
"#,
        )
        .unwrap();

        let doc = load_spec_from_path(&entry, &LoadOptions::default()).unwrap();
        let report = validate(&doc);
        assert!(report.is_valid(), "errors: {:?}", report.errors);
        let ir = build_ir(&doc).unwrap();
        assert!(ir.models.contains_key("Money"));
        assert!(ir.models.contains_key("Currency"));
        assert_eq!(ir.operations.len(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_path_traversal_by_default_and_allows_when_opted_in() {
        let root = temp_dir("traversal");
        let sub = root.join("spec");
        fs::create_dir_all(&sub).unwrap();
        fs::write(
            root.join("secret.yaml"),
            "components:\n  schemas:\n    Secret:\n      type: object\n      properties:\n        val:\n          type: string\n",
        )
        .unwrap();
        let entry = sub.join("openapi.yaml");
        fs::write(
            &entry,
            r#"
openapi: 3.0.3
info:
  title: Traversal
  version: 1.0.0
paths: {}
components:
  schemas:
    Wrapper:
      type: object
      properties:
        s:
          $ref: '../secret.yaml#/components/schemas/Secret'
"#,
        )
        .unwrap();

        let err = load_spec_from_path(&entry, &LoadOptions::default()).unwrap_err();
        assert!(
            matches!(err, GeneratorError::PathTraversal(_)),
            "expected PathTraversal, got {err:?}"
        );

        let allowed = load_spec_from_path(
            &entry,
            &LoadOptions {
                allow_outside_root: true,
                ..LoadOptions::default()
            },
        )
        .unwrap();
        assert!(validate(&allowed).is_valid());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn detects_cross_file_non_schema_ref_cycle() {
        let dir = temp_dir("cycle");
        fs::write(dir.join("a.yaml"), "$ref: './b.yaml'\n").unwrap();
        fs::write(dir.join("b.yaml"), "$ref: './a.yaml'\n").unwrap();
        let entry = dir.join("openapi.yaml");
        fs::write(
            &entry,
            "openapi: 3.0.3\ninfo:\n  title: Cycle\n  version: 1.0.0\npaths:\n  /x:\n    $ref: './a.yaml'\n",
        )
        .unwrap();

        let err = load_spec_from_path(&entry, &LoadOptions::default()).unwrap_err();
        assert!(
            matches!(err, GeneratorError::RefCycle(_)),
            "expected RefCycle, got {err:?}"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn handles_mutually_recursive_cross_file_schemas() {
        let dir = temp_dir("recursive");
        fs::write(
            dir.join("node_a.yaml"),
            r#"
type: object
properties:
  id:
    type: string
  b:
    $ref: './node_b.yaml'
"#,
        )
        .unwrap();
        fs::write(
            dir.join("node_b.yaml"),
            r#"
type: object
properties:
  name:
    type: string
  a:
    $ref: './node_a.yaml'
"#,
        )
        .unwrap();
        let entry = dir.join("openapi.yaml");
        fs::write(
            &entry,
            r#"
openapi: 3.0.3
info:
  title: Recursive
  version: 1.0.0
paths:
  /a:
    get:
      operationId: getA
      responses:
        '200':
          description: ok
          content:
            application/json:
              schema:
                $ref: './node_a.yaml'
"#,
        )
        .unwrap();

        let doc = load_spec_from_path(&entry, &LoadOptions::default()).unwrap();
        let ir = build_ir(&doc).unwrap();
        assert!(ir.models.contains_key("NodeA"));
        assert!(ir.models.contains_key("NodeB"));
        let _ = fs::remove_dir_all(&dir);
    }
}

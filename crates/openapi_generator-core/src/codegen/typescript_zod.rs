//! `typescript-zod` generator: idiomatic Zod v3/v4-compatible runtime validation schemas
//! (`z.object(...)`, `z.enum(...)`, `z.union(...)`, `z.tuple(...)`, `z.literal(...)`,
//! `z.array(...)`, `z.record(...)`, `.nullable()`, `.optional()`, `.min()`/`.max()`/`.gt()`/
//! `.lt()`/`.regex()`/`.email()`/`.url()`/`.uuid()`/`.datetime()`, plus `z.infer<typeof ...>`
//! TypeScript types and recursive `z.lazy(() => ...)` for circular `$ref`s), typed endpoint
//! request/response schemas, and security scheme helpers — verified offline under
//! `tsc --noEmit --strict`.

use super::{banner_lines, model_inline_enums, Code};
use crate::error::Result;
use crate::ir::*;
use crate::naming::{
    camel_case, comment_text, dedupe, pascal_case, starts_with_digit, ts_key, ts_string,
};
use crate::{GeneratedSdk, GeneratorOptions};
use std::collections::{BTreeMap, BTreeSet};

const ZOD_RESERVED_SYMBOLS: &[&str] = &[
    "Array",
    "AuthConfig",
    "AuthConfigSchema",
    "BasicAuthConfig",
    "BasicAuthConfigSchema",
    "BearerAuthConfig",
    "BearerAuthConfigSchema",
    "Blob",
    "Boolean",
    "Date",
    "EndpointSecurityScheme",
    "Error",
    "FormData",
    "Headers",
    "Map",
    "Number",
    "OAuth2AuthConfig",
    "OAuth2AuthConfigSchema",
    "Object",
    "Promise",
    "Record",
    "RegExp",
    "Request",
    "Response",
    "SECURITY_SCHEMES",
    "Set",
    "String",
    "URL",
    "URLSearchParams",
    "ZodType",
    "applyOperationAuth",
    "createApiKeyAuth",
    "createBasicAuthHeaders",
    "createBearerAuthHeaders",
    "createOAuth2Headers",
    "encodeBasicAuth",
    "z",
];

pub fn generate(ir: &Ir, opts: &GeneratorOptions) -> Result<GeneratedSdk> {
    let ctx = ZodGen::new(ir);
    let mut files = BTreeMap::new();

    files.insert("auth.ts".to_string(), ctx.auth_file());

    // Models
    let mut model_index = Code::new("    ");
    model_index.line("/* tslint:disable */");
    model_index.line("/* eslint-disable */");
    let mut model_stems = Vec::new();
    for (ir_name, model) in &ir.models {
        let ts_name = ctx.model_name(ir_name);
        let content = ctx.model_file(ir_name, &ts_name, model);
        files.insert(format!("models/{ts_name}.ts"), content);
        model_stems.push(ts_name);
    }
    model_stems.sort();
    for stem in &model_stems {
        model_index.line(format!("export * from './{stem}';"));
    }
    if !ir.models.is_empty() {
        files.insert("models/index.ts".to_string(), model_index.finish());
    }

    // APIs / Endpoints
    let groups = ir.operations_by_tag();
    let api_names = plan_api_names(&groups, &ctx.used_symbols);
    let api_enum_owner = ctx.api_enum_owners(&groups, &api_names);

    let mut operations = BTreeMap::new();
    let mut api_index = Code::new("    ");
    api_index.line("/* tslint:disable */");
    api_index.line("/* eslint-disable */");
    let mut api_stems = Vec::new();
    let mut used_api_exports = ctx.used_symbols.clone();
    for (_, ty_sym, sc_sym, _) in api_enum_owner.values() {
        used_api_exports.insert(ty_sym.clone());
        used_api_exports.insert(sc_sym.clone());
    }
    for (tag, ops) in &groups {
        let api_name = api_names
            .get(tag)
            .cloned()
            .unwrap_or_else(|| "DefaultApi".to_string());
        let (content, op_map) =
            ctx.api_file(&api_name, ops, &api_enum_owner, &mut used_api_exports);
        for (op_id, sym) in op_map {
            operations.insert(op_id, sym);
        }
        files.insert(format!("apis/{api_name}.ts"), content);
        api_stems.push(api_name);
    }
    api_stems.sort();
    for stem in &api_stems {
        api_index.line(format!("export * from './{stem}';"));
    }
    if !groups.is_empty() {
        files.insert("apis/index.ts".to_string(), api_index.finish());
    }

    // Root index.ts
    let mut index = Code::new("    ");
    index.line("/* tslint:disable */");
    index.line("/* eslint-disable */");
    index.line("export * from './auth';");
    if !ir.models.is_empty() {
        index.line("export * from './models/index';");
    }
    if !groups.is_empty() {
        index.line("export * from './apis/index';");
    }
    files.insert("index.ts".to_string(), index.finish());

    files.insert("package.json".to_string(), package_json(ir, opts));
    files.insert("README.md".to_string(), ctx.readme_file(&api_stems));

    Ok(GeneratedSdk {
        target: "typescript-zod".to_string(),
        files,
        models: ctx.names.clone(),
        operations,
        warnings: Vec::new(),
    })
}

fn package_json(ir: &Ir, opts: &GeneratorOptions) -> String {
    let raw = opts
        .package_name
        .as_deref()
        .or_else(|| opts.get("npmName"))
        .or_else(|| opts.get("packageName"))
        .unwrap_or("openapi-zod-schemas");
    let pkg_name: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '@' | '/' | '.') {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let pkg_name = if pkg_name.is_empty() {
        "openapi-zod-schemas".to_string()
    } else {
        pkg_name
    };
    let val = serde_json::json!({
        "name": pkg_name,
        "version": ir.version,
        "description": ir.description.as_deref().unwrap_or(&ir.title),
        "type": "module",
        "main": "./dist/index.js",
        "types": "./dist/index.d.ts",
        "dependencies": {
            "zod": "^3.23.0 || ^4.0.0"
        },
        "devDependencies": {
            "typescript": "^5.0.0"
        }
    });
    serde_json::to_string_pretty(&val).unwrap_or_else(|_| "{}".to_string()) + "\n"
}

const TS_RESERVED_WORDS: &[&str] = &[
    "break",
    "case",
    "catch",
    "class",
    "const",
    "continue",
    "debugger",
    "default",
    "delete",
    "do",
    "else",
    "enum",
    "export",
    "extends",
    "false",
    "finally",
    "for",
    "function",
    "if",
    "import",
    "in",
    "instanceof",
    "new",
    "null",
    "return",
    "super",
    "switch",
    "this",
    "throw",
    "true",
    "try",
    "typeof",
    "var",
    "void",
    "while",
    "with",
    "yield",
    "let",
    "static",
    "implements",
    "interface",
    "package",
    "private",
    "protected",
    "public",
    "await",
    "type",
    "namespace",
];

fn model_symbol(ir_name: &str) -> String {
    let mut base = pascal_case(ir_name);
    if base.is_empty() {
        base = "Model".to_string();
    }
    if starts_with_digit(&base)
        || ZOD_RESERVED_SYMBOLS.contains(&base.as_str())
        || TS_RESERVED_WORDS.contains(&base.as_str())
    {
        format!("Model{base}")
    } else {
        base
    }
}

fn api_base_name(tag: &str) -> String {
    let p = pascal_case(tag);
    if p.is_empty() {
        "DefaultApi".to_string()
    } else if starts_with_digit(&p) {
        format!("Api{p}Api")
    } else {
        format!("{p}Api")
    }
}

fn plan_api_names(
    groups: &BTreeMap<String, Vec<&Operation>>,
    reserved: &BTreeSet<String>,
) -> BTreeMap<String, String> {
    let mut used = reserved.clone();
    let mut out = BTreeMap::new();
    for tag in groups.keys() {
        let base = api_base_name(tag);
        let name = dedupe(&base, &mut used);
        out.insert(tag.clone(), name);
    }
    out
}

fn ts_object_key(raw: &str) -> String {
    ts_key(raw)
}

fn ts_const_ident(raw: &str) -> String {
    let mut s = camel_case(raw);
    if s.is_empty() {
        s = "operation".to_string();
    }
    if starts_with_digit(&s) || TS_RESERVED_WORDS.contains(&s.as_str()) {
        s = format!("op{s}");
    }
    s
}

struct ZodGen<'a> {
    ir: &'a Ir,
    /// IR model name -> TS type symbol (e.g. `Pet`)
    names: BTreeMap<String, String>,
    /// IR model name -> Zod schema const symbol (e.g. `PetSchema`)
    schema_names: BTreeMap<String, String>,
    /// Inline enum IR name -> (owner IR model name, TS type name, Zod schema name, def)
    enum_owner: BTreeMap<String, (String, String, String, InlineEnum)>,
    /// Models participating in any reference cycle (need explicit TS type + `z.lazy(() => ...)`).
    cyclic_models: BTreeSet<String>,
    used_symbols: BTreeSet<String>,
}

impl<'a> ZodGen<'a> {
    fn new(ir: &'a Ir) -> Self {
        let mut used_symbols: BTreeSet<String> =
            ZOD_RESERVED_SYMBOLS.iter().map(|s| s.to_string()).collect();
        let mut names = BTreeMap::new();
        for ir_name in ir.models.keys() {
            let sym = dedupe(&model_symbol(ir_name), &mut used_symbols);
            names.insert(ir_name.clone(), sym);
        }
        let mut schema_names = BTreeMap::new();
        for (ir_name, ts_name) in &names {
            let schema_sym = dedupe(&format!("{ts_name}Schema"), &mut used_symbols);
            schema_names.insert(ir_name.clone(), schema_sym);
        }
        let mut enum_owner = BTreeMap::new();
        for (ename, (owner, def)) in model_inline_enums(ir) {
            let ty_sym = dedupe(&model_symbol(&ename), &mut used_symbols);
            let sc_sym = dedupe(&format!("{ty_sym}Schema"), &mut used_symbols);
            enum_owner.insert(ename, (owner, ty_sym, sc_sym, def));
        }
        let cyclic_models = detect_all_cycles(ir);
        ZodGen {
            ir,
            names,
            schema_names,
            enum_owner,
            cyclic_models,
            used_symbols,
        }
    }

    fn header(&self, c: &mut Code) {
        c.line("/* tslint:disable */");
        c.line("/* eslint-disable */");
        c.line("/**");
        for l in banner_lines(self.ir) {
            if l.is_empty() {
                c.line(" *");
            } else {
                c.line(format!(" * {l}"));
            }
        }
        c.line(" */");
        c.blank();
    }

    fn model_name(&self, ir_name: &str) -> String {
        self.names
            .get(ir_name)
            .cloned()
            .unwrap_or_else(|| model_symbol(ir_name))
    }

    fn schema_name(&self, ir_name: &str) -> String {
        self.schema_names
            .get(ir_name)
            .cloned()
            .unwrap_or_else(|| format!("{}Schema", model_symbol(ir_name)))
    }

    fn api_enum_owners(
        &self,
        groups: &BTreeMap<String, Vec<&Operation>>,
        api_names: &BTreeMap<String, String>,
    ) -> BTreeMap<String, (String, String, String, InlineEnum)> {
        let mut used = self.used_symbols.clone();
        let mut out = BTreeMap::new();
        for (tag, ops) in groups {
            let owner = api_names
                .get(tag)
                .cloned()
                .unwrap_or_else(|| "DefaultApi".to_string());
            for op in ops {
                let mut found = Vec::new();
                for p in &op.params {
                    p.ty.inline_enums(&mut found);
                }
                if let Some(b) = &op.body {
                    if let Some(ty) = &b.ty {
                        ty.inline_enums(&mut found);
                    }
                    for f in &b.form_fields {
                        f.ty.inline_enums(&mut found);
                    }
                }
                if let Some(s) = &op.success {
                    if let Some(ty) = &s.ty {
                        ty.inline_enums(&mut found);
                    }
                }
                for e in found {
                    if self.enum_owner.contains_key(&e.name) || out.contains_key(&e.name) {
                        continue;
                    }
                    let ty_sym = dedupe(&model_symbol(&e.name), &mut used);
                    let sc_sym = dedupe(&format!("{ty_sym}Schema"), &mut used);
                    out.insert(e.name.clone(), (owner.clone(), ty_sym, sc_sym, e.clone()));
                }
            }
        }
        out
    }

    /// TypeScript type expression used for explicit cyclic type declarations (`interface` / `type`).
    fn ts_type(
        &self,
        t: &TypeRef,
        api_enums: &BTreeMap<String, (String, String, String, InlineEnum)>,
    ) -> String {
        let base = match &t.kind {
            TypeKind::String
            | TypeKind::Date
            | TypeKind::DateTime
            | TypeKind::Uuid
            | TypeKind::Decimal => "string".to_string(),
            TypeKind::Integer
            | TypeKind::Long
            | TypeKind::Float
            | TypeKind::Double
            | TypeKind::Number => "number".to_string(),
            TypeKind::Boolean => "boolean".to_string(),
            TypeKind::Binary => "Blob".to_string(),
            TypeKind::Any => "unknown".to_string(),
            TypeKind::FreeFormObject => "Record<string, unknown>".to_string(),
            TypeKind::Array(inner) => format!("Array<{}>", self.ts_type(inner, api_enums)),
            TypeKind::Tuple(items) => {
                let parts: Vec<String> = items.iter().map(|i| self.ts_type(i, api_enums)).collect();
                format!("[{}]", parts.join(", "))
            }
            TypeKind::Map(inner) => format!("Record<string, {}>", self.ts_type(inner, api_enums)),
            TypeKind::Model(n) => self.model_name(n),
            TypeKind::Enum(e) => {
                if let Some((_, ty_sym, _, _)) = self.enum_owner.get(&e.name) {
                    ty_sym.clone()
                } else if let Some((_, ty_sym, _, _)) = api_enums.get(&e.name) {
                    ty_sym.clone()
                } else {
                    model_symbol(&e.name)
                }
            }
            TypeKind::Const(lit) => ts_literal(lit),
        };
        if t.nullable && !matches!(t.kind, TypeKind::Any) {
            format!("{base} | null")
        } else {
            base
        }
    }

    /// Zod schema expression for a `TypeRef`, applying all JSON Schema 2020-12 / OpenAPI 3.1 constraints
    /// BEFORE `.nullable()` so Zod method chaining is strictly well-typed.
    fn zod_expr(
        &self,
        t: &TypeRef,
        self_ir_name: Option<&str>,
        api_enums: &BTreeMap<String, (String, String, String, InlineEnum)>,
    ) -> String {
        let cs = t.constraints_ref();
        let mut expr = match &t.kind {
            TypeKind::String => {
                let mut s = String::from("z.string()");
                if let Some(c) = cs {
                    apply_string_format(&mut s, c.format.as_deref());
                    apply_string_constraints(&mut s, c);
                }
                s
            }
            TypeKind::Uuid => {
                let mut s = String::from("z.string().uuid()");
                if let Some(c) = cs {
                    apply_string_constraints(&mut s, c);
                }
                s
            }
            TypeKind::Date => {
                let mut s = String::from("z.string().date()");
                if let Some(c) = cs {
                    apply_string_constraints(&mut s, c);
                }
                s
            }
            TypeKind::DateTime => {
                let mut s = String::from("z.string().datetime()");
                if let Some(c) = cs {
                    apply_string_constraints(&mut s, c);
                }
                s
            }
            TypeKind::Decimal => {
                let mut s = String::from("z.string()");
                if let Some(c) = cs {
                    apply_string_constraints(&mut s, c);
                }
                s
            }
            TypeKind::Integer | TypeKind::Long => {
                let mut s = String::from("z.number().int()");
                if let Some(c) = cs {
                    apply_number_constraints(&mut s, c);
                }
                s
            }
            TypeKind::Float | TypeKind::Double | TypeKind::Number => {
                let mut s = String::from("z.number()");
                if let Some(c) = cs {
                    apply_number_constraints(&mut s, c);
                }
                s
            }
            TypeKind::Boolean => "z.boolean()".to_string(),
            TypeKind::Binary => "z.instanceof(Blob)".to_string(),
            TypeKind::Any => "z.unknown()".to_string(),
            TypeKind::FreeFormObject => "z.record(z.string(), z.unknown())".to_string(),
            TypeKind::Array(inner) => {
                let mut s = format!("z.array({})", self.zod_expr(inner, self_ir_name, api_enums));
                if let Some(c) = cs {
                    if let Some(min) = c.min_items {
                        s.push_str(&format!(".min({min})"));
                    }
                    if let Some(max) = c.max_items {
                        s.push_str(&format!(".max({max})"));
                    }
                }
                s
            }
            TypeKind::Tuple(items) => {
                let parts: Vec<String> = items
                    .iter()
                    .map(|it| self.zod_expr(it, self_ir_name, api_enums))
                    .collect();
                format!("z.tuple([{}])", parts.join(", "))
            }
            TypeKind::Map(inner) => {
                format!(
                    "z.record(z.string(), {})",
                    self.zod_expr(inner, self_ir_name, api_enums)
                )
            }
            TypeKind::Model(n) => {
                let sc = self.schema_name(n);
                if self_ir_name == Some(n.as_str()) || self.cyclic_models.contains(n) {
                    format!("z.lazy(() => {sc})")
                } else {
                    sc
                }
            }
            TypeKind::Enum(e) => {
                if let Some((_, _, sc_sym, _)) = self.enum_owner.get(&e.name) {
                    sc_sym.clone()
                } else if let Some((_, _, sc_sym, _)) = api_enums.get(&e.name) {
                    sc_sym.clone()
                } else {
                    zod_enum_expr(&e.values)
                }
            }
            TypeKind::Const(lit) => format!("z.literal({})", ts_literal(lit)),
        };

        if t.nullable && !matches!(t.kind, TypeKind::Any) {
            expr.push_str(".nullable()");
        }
        expr
    }

    fn model_file(&self, ir_name: &str, ts_name: &str, model: &Model) -> String {
        let empty_api_enums = BTreeMap::new();
        let sc_name = self.schema_name(ir_name);
        let is_cyclic = self.cyclic_models.contains(ir_name);

        let mut c = Code::new("    ");
        self.header(&mut c);
        c.line("import { z } from 'zod';");

        // Gather model & foreign inline enum imports
        let mut model_refs = BTreeSet::new();
        let mut inline_enums = Vec::new();
        match &model.kind {
            ModelKind::Object(o) => {
                for p in &o.properties {
                    let mut r = Vec::new();
                    p.ty.model_refs(&mut r);
                    model_refs.extend(r.into_iter().map(str::to_string));
                    p.ty.inline_enums(&mut inline_enums);
                }
                if let Some(ap) = &o.additional_properties {
                    let mut r = Vec::new();
                    ap.model_refs(&mut r);
                    model_refs.extend(r.into_iter().map(str::to_string));
                    ap.inline_enums(&mut inline_enums);
                }
            }
            ModelKind::Union(u) => {
                for v in &u.variants {
                    let mut r = Vec::new();
                    v.model_refs(&mut r);
                    model_refs.extend(r.into_iter().map(str::to_string));
                    v.inline_enums(&mut inline_enums);
                }
            }
            ModelKind::Enum(_) => {}
        }
        model_refs.remove(ir_name);

        let mut foreign_enums: BTreeMap<String, BTreeSet<(String, String)>> = BTreeMap::new();
        let mut owned_enums: Vec<(String, String, InlineEnum)> = Vec::new();
        let mut seen_owned = BTreeSet::new();
        for e in inline_enums {
            if let Some((owner_ir, ty_sym, sc_sym, def)) = self.enum_owner.get(&e.name) {
                if owner_ir == ir_name {
                    if seen_owned.insert(e.name.clone()) {
                        owned_enums.push((ty_sym.clone(), sc_sym.clone(), def.clone()));
                    }
                } else {
                    foreign_enums
                        .entry(self.model_name(owner_ir))
                        .or_default()
                        .insert((ty_sym.clone(), sc_sym.clone()));
                }
            }
        }

        for ref_ir in &model_refs {
            let ref_ts = self.model_name(ref_ir);
            let ref_sc = self.schema_name(ref_ir);
            if is_cyclic {
                c.line(format!(
                    "import {{ {ref_sc}, type {ref_ts} }} from './{ref_ts}';"
                ));
            } else {
                c.line(format!("import {{ {ref_sc} }} from './{ref_ts}';"));
            }
        }
        for (owner_ts, syms) in &foreign_enums {
            let list: Vec<String> = syms
                .iter()
                .map(|(ty_sym, sc_sym)| {
                    if is_cyclic {
                        format!("{sc_sym}, type {ty_sym}")
                    } else {
                        sc_sym.clone()
                    }
                })
                .collect();
            c.line(format!(
                "import {{ {} }} from './{owner_ts}';",
                list.join(", ")
            ));
        }
        c.blank();

        // Owned inline enums declared before the owning model schema
        for (ty_sym, sc_sym, def) in &owned_enums {
            c.line(format!(
                "export const {sc_sym} = {};",
                zod_enum_expr(&def.values)
            ));
            c.line(format!("export type {ty_sym} = z.infer<typeof {sc_sym}>;"));
            c.blank();
        }

        if let Some(d) = &model.description {
            c.line("/**");
            c.line(format!(" * {}", comment_text(d)));
            if model.deprecated {
                c.line(" * @deprecated");
            }
            c.line(" */");
        } else if model.deprecated {
            c.line("/** @deprecated */");
        }

        match &model.kind {
            ModelKind::Enum(e) => {
                c.line(format!("export const {sc_name} = {};", zod_enum_expr(e)));
                c.line(format!(
                    "export type {ts_name} = z.infer<typeof {sc_name}>;"
                ));
            }
            ModelKind::Object(o) => {
                if is_cyclic {
                    c.line(format!("export interface {ts_name} {{"));
                    c.indent();
                    if o.additional_properties.is_some() {
                        c.line("[key: string]: unknown;");
                    }
                    for p in &o.properties {
                        let key = ts_object_key(&p.name);
                        let opt = if p.required { "" } else { "?" };
                        let ty = self.ts_type(&p.ty, &empty_api_enums);
                        c.line(format!("{key}{opt}: {ty};"));
                    }
                    c.dedent();
                    c.line("}");
                    c.blank();
                    c.line(format!(
                        "export const {sc_name}: z.ZodType<{ts_name}> = z.lazy(() =>"
                    ));
                    c.indent();
                    self.emit_object_schema(&mut c, o, Some(ir_name), &empty_api_enums, "");
                    c.dedent();
                    c.line(");");
                } else {
                    c.raw(&format!("export const {sc_name} = "));
                    self.emit_object_schema(&mut c, o, Some(ir_name), &empty_api_enums, ";");
                    c.line(format!(
                        "export type {ts_name} = z.infer<typeof {sc_name}>;"
                    ));
                }
            }
            ModelKind::Union(u) => {
                if is_cyclic {
                    let variants_ts: Vec<String> = u
                        .variants
                        .iter()
                        .map(|v| self.ts_type(v, &empty_api_enums))
                        .collect();
                    let union_ts = if variants_ts.is_empty() {
                        "unknown".to_string()
                    } else {
                        variants_ts.join(" | ")
                    };
                    c.line(format!("export type {ts_name} = {union_ts};"));
                    c.blank();
                    let body = self.zod_union_expr(u, Some(ir_name), &empty_api_enums);
                    c.line(format!(
                        "export const {sc_name}: z.ZodType<{ts_name}> = z.lazy(() => {body});"
                    ));
                } else {
                    let body = self.zod_union_expr(u, Some(ir_name), &empty_api_enums);
                    c.line(format!("export const {sc_name} = {body};"));
                    c.line(format!(
                        "export type {ts_name} = z.infer<typeof {sc_name}>;"
                    ));
                }
            }
        }
        c.finish()
    }

    fn emit_object_schema(
        &self,
        c: &mut Code,
        o: &ObjectModel,
        self_ir_name: Option<&str>,
        api_enums: &BTreeMap<String, (String, String, String, InlineEnum)>,
        suffix: &str,
    ) {
        if o.properties.is_empty() {
            match &o.additional_properties {
                Some(ap) => {
                    c.line(format!(
                        "z.record(z.string(), {}){suffix}",
                        self.zod_expr(ap, self_ir_name, api_enums)
                    ));
                }
                None => {
                    c.line(format!("z.object({{}}){suffix}"));
                }
            }
            return;
        }
        c.line("z.object({");
        c.indent();
        for p in &o.properties {
            let key = ts_object_key(&p.name);
            let mut val = self.zod_expr(&p.ty, self_ir_name, api_enums);
            if !p.required {
                val.push_str(".optional()");
            }
            c.line(format!("{key}: {val},"));
        }
        c.dedent();
        match &o.additional_properties {
            Some(ap) if matches!(ap.kind, TypeKind::Any) => {
                c.line(format!("}}).passthrough(){suffix}"));
            }
            Some(ap) => {
                let ap_expr = self.zod_expr(ap, self_ir_name, api_enums);
                c.line(format!("}}).catchall({ap_expr}){suffix}"));
            }
            None => {
                c.line(format!("}}){suffix}"));
            }
        }
    }

    fn zod_union_expr(
        &self,
        u: &UnionModel,
        self_ir_name: Option<&str>,
        api_enums: &BTreeMap<String, (String, String, String, InlineEnum)>,
    ) -> String {
        let mut parts: Vec<String> = Vec::new();
        for v in &u.variants {
            let expr = self.zod_expr(v, self_ir_name, api_enums);
            if !parts.contains(&expr) {
                parts.push(expr);
            }
        }
        match parts.as_slice() {
            [] => "z.unknown()".to_string(),
            [single] => single.clone(),
            many => format!("z.union([{}])", many.join(", ")),
        }
    }

    fn api_file(
        &self,
        api_name: &str,
        ops: &[&Operation],
        api_enum_owner: &BTreeMap<String, (String, String, String, InlineEnum)>,
        used_local: &mut BTreeSet<String>,
    ) -> (String, BTreeMap<String, String>) {
        let mut c = Code::new("    ");
        self.header(&mut c);
        c.line("import { z } from 'zod';");

        // Gather referenced models & inline enums across operations in this tag
        let mut model_refs = BTreeSet::new();
        let mut inline_enums = Vec::new();
        for op in ops {
            for p in &op.params {
                let mut r = Vec::new();
                p.ty.model_refs(&mut r);
                model_refs.extend(r.into_iter().map(str::to_string));
                p.ty.inline_enums(&mut inline_enums);
            }
            if let Some(b) = &op.body {
                if let Some(ty) = &b.ty {
                    let mut r = Vec::new();
                    ty.model_refs(&mut r);
                    model_refs.extend(r.into_iter().map(str::to_string));
                    ty.inline_enums(&mut inline_enums);
                }
                for f in &b.form_fields {
                    let mut r = Vec::new();
                    f.ty.model_refs(&mut r);
                    model_refs.extend(r.into_iter().map(str::to_string));
                    f.ty.inline_enums(&mut inline_enums);
                }
            }
            if let Some(s) = &op.success {
                if let Some(ty) = &s.ty {
                    let mut r = Vec::new();
                    ty.model_refs(&mut r);
                    model_refs.extend(r.into_iter().map(str::to_string));
                    ty.inline_enums(&mut inline_enums);
                }
            }
        }

        for ref_ir in &model_refs {
            let ref_ts = self.model_name(ref_ir);
            let ref_sc = self.schema_name(ref_ir);
            c.line(format!("import {{ {ref_sc} }} from '../models/{ref_ts}';"));
        }

        let mut foreign_model_enums: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut foreign_api_enums: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut owned_api_enums: Vec<(String, String, InlineEnum)> = Vec::new();
        let mut seen_owned = BTreeSet::new();
        for e in inline_enums {
            if let Some((owner_ir, _, sc_sym, _)) = self.enum_owner.get(&e.name) {
                foreign_model_enums
                    .entry(self.model_name(owner_ir))
                    .or_default()
                    .insert(sc_sym.clone());
            } else if let Some((owner_api, ty_sym, sc_sym, def)) = api_enum_owner.get(&e.name) {
                if owner_api == api_name {
                    if seen_owned.insert(e.name.clone()) {
                        owned_api_enums.push((ty_sym.clone(), sc_sym.clone(), def.clone()));
                    }
                } else {
                    foreign_api_enums
                        .entry(owner_api.clone())
                        .or_default()
                        .insert(sc_sym.clone());
                }
            }
        }
        for (owner_ts, syms) in &foreign_model_enums {
            let list: Vec<&str> = syms.iter().map(String::as_str).collect();
            c.line(format!(
                "import {{ {} }} from '../models/{owner_ts}';",
                list.join(", ")
            ));
        }
        for (owner_api, syms) in &foreign_api_enums {
            let list: Vec<&str> = syms.iter().map(String::as_str).collect();
            c.line(format!(
                "import {{ {} }} from './{owner_api}';",
                list.join(", ")
            ));
        }
        c.blank();

        for (ty_sym, sc_sym, def) in &owned_api_enums {
            c.line(format!(
                "export const {sc_sym} = {};",
                zod_enum_expr(&def.values)
            ));
            c.line(format!("export type {ty_sym} = z.infer<typeof {sc_sym}>;"));
            c.blank();
        }

        let mut op_map = BTreeMap::new();
        let mut endpoint_entries = Vec::new();

        for op in ops {
            let base = ts_const_ident(&op.operation_id);
            let op_sym = dedupe(&base, used_local);
            let op_pascal = pascal_case(&op_sym);
            op_map.insert(op.operation_id.clone(), op_sym.clone());

            let params_schema = if !op.params.is_empty() {
                let sc = dedupe(&format!("{op_sym}ParamsSchema"), used_local);
                let ty = dedupe(&format!("{op_pascal}Params"), used_local);
                c.line(format!("export const {sc} = z.object({{"));
                c.indent();
                let mut seen_keys = BTreeSet::new();
                for p in &op.params {
                    let key = ts_object_key(&p.name);
                    if !seen_keys.insert(key.clone()) {
                        continue;
                    }
                    let mut expr = self.zod_expr(&p.ty, None, api_enum_owner);
                    if !p.required {
                        expr.push_str(".optional()");
                    }
                    c.line(format!("{key}: {expr},"));
                }
                c.dedent();
                c.line("});");
                c.line(format!("export type {ty} = z.infer<typeof {sc}>;"));
                c.blank();
                Some(sc)
            } else {
                None
            };

            let body_schema = if let Some(b) = &op.body {
                let sc = dedupe(&format!("{op_sym}BodySchema"), used_local);
                let ty = dedupe(&format!("{op_pascal}Body"), used_local);
                match b.kind {
                    BodyKind::Multipart | BodyKind::FormUrlEncoded => {
                        c.line(format!("export const {sc} = z.object({{"));
                        c.indent();
                        let mut seen_keys = BTreeSet::new();
                        for f in &b.form_fields {
                            let key = ts_object_key(&f.name);
                            if !seen_keys.insert(key.clone()) {
                                continue;
                            }
                            let mut expr = self.zod_expr(&f.ty, None, api_enum_owner);
                            if !f.required {
                                expr.push_str(".optional()");
                            }
                            c.line(format!("{key}: {expr},"));
                        }
                        c.dedent();
                        c.line("});");
                    }
                    _ => {
                        let expr = match &b.ty {
                            Some(t) => self.zod_expr(t, None, api_enum_owner),
                            None => "z.unknown()".to_string(),
                        };
                        c.line(format!("export const {sc} = {expr};"));
                    }
                }
                c.line(format!("export type {ty} = z.infer<typeof {sc}>;"));
                c.blank();
                Some(sc)
            } else {
                None
            };

            let response_schema = if let Some(s) = &op.success {
                let sc = dedupe(&format!("{op_sym}ResponseSchema"), used_local);
                let ty = dedupe(&format!("{op_pascal}Response"), used_local);
                let expr = match (&s.kind, &s.ty) {
                    (ResponseKind::Empty, _) => "z.void()".to_string(),
                    (_, Some(t)) => self.zod_expr(t, None, api_enum_owner),
                    (ResponseKind::Text, None) => "z.string()".to_string(),
                    (ResponseKind::Binary, None) => "z.instanceof(Blob)".to_string(),
                    (ResponseKind::Json, None) => "z.unknown()".to_string(),
                };
                c.line(format!("export const {sc} = {expr};"));
                c.line(format!("export type {ty} = z.infer<typeof {sc}>;"));
                c.blank();
                Some(sc)
            } else {
                None
            };

            let ep_sym = dedupe(&format!("{op_sym}Endpoint"), used_local);
            let sec_list: Vec<String> = op.security.iter().map(|s| ts_string(s)).collect();
            c.line(format!("export const {ep_sym} = {{"));
            c.indent();
            c.line(format!("operationId: {},", ts_string(&op.operation_id)));
            c.line(format!("method: {},", ts_string(&op.method)));
            c.line(format!("path: {},", ts_string(&op.path)));
            c.line(format!("isWebhook: {},", op.is_webhook));
            c.line(format!("security: [{}],", sec_list.join(", ")));
            if let Some(ps) = params_schema {
                c.line(format!("params: {ps},"));
            }
            if let Some(bs) = body_schema {
                c.line(format!("body: {bs},"));
            }
            if let Some(rs) = response_schema {
                c.line(format!("response: {rs},"));
            }
            c.dedent();
            c.line("} as const;");
            c.blank();
            endpoint_entries.push((op_sym, ep_sym));
        }

        let group_sym = dedupe(&format!("{api_name}Endpoints"), used_local);
        c.line(format!("export const {group_sym} = {{"));
        c.indent();
        for (op_sym, ep_sym) in endpoint_entries {
            c.line(format!("{op_sym}: {ep_sym},"));
        }
        c.dedent();
        c.line("} as const;");

        (c.finish(), op_map)
    }

    fn auth_file(&self) -> String {
        let mut c = Code::new("    ");
        self.header(&mut c);
        c.line("import { z } from 'zod';");
        c.blank();
        c.line("export const BearerAuthConfigSchema = z.object({ token: z.string().min(1) });");
        c.line("export type BearerAuthConfig = z.infer<typeof BearerAuthConfigSchema>;");
        c.blank();
        c.line("export const BasicAuthConfigSchema = z.object({ username: z.string(), password: z.string() });");
        c.line("export type BasicAuthConfig = z.infer<typeof BasicAuthConfigSchema>;");
        c.blank();
        c.line(
            "export const OAuth2AuthConfigSchema = z.object({ accessToken: z.string().min(1) });",
        );
        c.line("export type OAuth2AuthConfig = z.infer<typeof OAuth2AuthConfigSchema>;");
        c.blank();
        c.line("export const AuthConfigSchema = z.object({");
        c.indent();
        c.line("bearerToken: z.string().optional(),");
        c.line("oauth2Token: z.string().optional(),");
        c.line("basic: BasicAuthConfigSchema.optional(),");
        c.line("apiKeys: z.record(z.string(), z.string()).optional(),");
        c.dedent();
        c.line("});");
        c.line("export type AuthConfig = z.infer<typeof AuthConfigSchema>;");
        c.blank();
        c.line("export interface EndpointSecurityScheme {");
        c.indent();
        c.line("readonly type: 'bearer' | 'basic' | 'apiKey' | 'oauth2' | 'openIdConnect';");
        c.line("readonly name?: string;");
        c.line("readonly in?: 'header' | 'query' | 'cookie';");
        c.dedent();
        c.line("}");
        c.blank();
        c.line(
            "export const SECURITY_SCHEMES: Readonly<Record<string, EndpointSecurityScheme>> = {",
        );
        c.indent();
        for (name, scheme) in &self.ir.security_schemes {
            let key = ts_object_key(name);
            let val = match scheme {
                SecurityScheme::Bearer { .. } => "{ type: 'bearer' }".to_string(),
                SecurityScheme::Basic => "{ type: 'basic' }".to_string(),
                SecurityScheme::ApiKey { name: kn, location } => format!(
                    "{{ type: 'apiKey', name: {}, in: {} }}",
                    ts_string(kn),
                    ts_string(location.as_str())
                ),
                SecurityScheme::OAuth2 => "{ type: 'oauth2' }".to_string(),
                SecurityScheme::OpenIdConnect => "{ type: 'openIdConnect' }".to_string(),
            };
            c.line(format!("{key}: {val},"));
        }
        c.dedent();
        c.line("};");
        c.blank();
        c.line("export function encodeBasicAuth(username: string, password: string): string {");
        c.indent();
        c.line("const raw = `${username}:${password}`;");
        c.line("if (typeof btoa === 'function') {");
        c.line("    return btoa(raw);");
        c.line("}");
        c.line(
            "const alphabet = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/';",
        );
        c.line("const bytes = new TextEncoder().encode(raw);");
        c.line("let out = '';");
        c.line("for (let i = 0; i < bytes.length; i += 3) {");
        c.line("    const b0 = bytes[i] ?? 0;");
        c.line("    const b1 = bytes[i + 1] ?? 0;");
        c.line("    const b2 = bytes[i + 2] ?? 0;");
        c.line("    const n = (b0 << 16) | (b1 << 8) | b2;");
        c.line("    out += alphabet[(n >> 18) & 63] + alphabet[(n >> 12) & 63]");
        c.line("        + (i + 1 < bytes.length ? alphabet[(n >> 6) & 63] : '=')");
        c.line("        + (i + 2 < bytes.length ? alphabet[n & 63] : '=');");
        c.line("}");
        c.line("return out;");
        c.dedent();
        c.line("}");
        c.blank();
        c.line("export function createBearerAuthHeaders(token: string): Record<string, string> {");
        c.line("    return { Authorization: token.startsWith('Bearer ') ? token : `Bearer ${token}` };");
        c.line("}");
        c.blank();
        c.line("export function createBasicAuthHeaders(username: string, password: string): Record<string, string> {");
        c.line("    return { Authorization: `Basic ${encodeBasicAuth(username, password)}` };");
        c.line("}");
        c.blank();
        c.line("export function createOAuth2Headers(token: string): Record<string, string> {");
        c.line("    return createBearerAuthHeaders(token);");
        c.line("}");
        c.blank();
        c.line("export function createApiKeyAuth(name: string, location: 'header' | 'query' | 'cookie', value: string): { headers: Record<string, string>; query: Record<string, string> } {");
        c.indent();
        c.line("if (location === 'query') { return { headers: {}, query: { [name]: value } }; }");
        c.line("if (location === 'cookie') { return { headers: { Cookie: `${name}=${value}` }, query: {} }; }");
        c.line("return { headers: { [name]: value }, query: {} };");
        c.dedent();
        c.line("}");
        c.blank();
        c.line("/** Apply auth headers/query for an operation's security list (respects `security: []` opt-out). */");
        c.line("export function applyOperationAuth(security: readonly string[], auth?: AuthConfig): { headers: Record<string, string>; query: Record<string, string> } {");
        c.indent();
        c.line("const headers: Record<string, string> = {};");
        c.line("const query: Record<string, string> = {};");
        c.line("if (!auth || security.length === 0) { return { headers, query }; }");
        c.line("for (const schemeName of security) {");
        c.indent();
        c.line("const scheme = SECURITY_SCHEMES[schemeName];");
        c.line("if (!scheme) { continue; }");
        c.line("if (scheme.type === 'bearer' && auth.bearerToken) {");
        c.line("    Object.assign(headers, createBearerAuthHeaders(auth.bearerToken));");
        c.line("} else if ((scheme.type === 'oauth2' || scheme.type === 'openIdConnect') && (auth.oauth2Token || auth.bearerToken)) {");
        c.line("    Object.assign(headers, createOAuth2Headers(auth.oauth2Token ?? auth.bearerToken ?? ''));");
        c.line("} else if (scheme.type === 'basic' && auth.basic) {");
        c.line("    Object.assign(headers, createBasicAuthHeaders(auth.basic.username, auth.basic.password));");
        c.line("} else if (scheme.type === 'apiKey' && scheme.name && auth.apiKeys) {");
        c.line("    const val = auth.apiKeys[schemeName] ?? auth.apiKeys[scheme.name];");
        c.line("    if (val) {");
        c.line("        const res = createApiKeyAuth(scheme.name, scheme.in ?? 'header', val);");
        c.line("        Object.assign(query, res.query);");
        c.line("        if (res.headers['Cookie'] && headers['Cookie']) {");
        c.line("            headers['Cookie'] = `${headers['Cookie']}; ${res.headers['Cookie']}`;");
        c.line("        } else {");
        c.line("            Object.assign(headers, res.headers);");
        c.line("        }");
        c.line("    }");
        c.line("}");
        c.dedent();
        c.line("}");
        c.line("return { headers, query };");
        c.dedent();
        c.line("}");
        c.finish()
    }

    fn readme_file(&self, api_stems: &[String]) -> String {
        let mut c = Code::new("    ");
        c.line(format!("# {} (TypeScript + Zod Schemas)", self.ir.title));
        c.blank();
        if let Some(d) = &self.ir.description {
            c.line(d);
            c.blank();
        }
        c.line(format!(
            "Generated by `openapi-generator-rs` {} (`typescript-zod`, Zod v3/v4 compatible).",
            env!("CARGO_PKG_VERSION")
        ));
        c.blank();
        c.line("## Usage");
        c.blank();
        c.line("```ts");
        c.line("import * as schemas from './index';");
        if let Some(first_model) = self.names.values().next() {
            c.line(format!(
                "const parsed: schemas.{first_model} = schemas.{first_model}Schema.parse(rawPayload);"
            ));
        }
        c.line("```");
        if !api_stems.is_empty() {
            c.blank();
            c.line("## Endpoint Modules");
            c.blank();
            for s in api_stems {
                c.line(format!("- `apis/{s}.ts`"));
            }
        }
        c.finish()
    }
}

fn ts_literal(lit: &EnumLiteral) -> String {
    match lit {
        EnumLiteral::Str(s) => ts_string(s),
        EnumLiteral::Int(i) => i.to_string(),
        EnumLiteral::Num(n) => n.clone(),
        EnumLiteral::Bool(true) => "true".to_string(),
        EnumLiteral::Bool(false) => "false".to_string(),
    }
}

fn zod_enum_expr(e: &EnumModel) -> String {
    if e.values.is_empty() {
        return match e.base {
            EnumBase::Integer => "z.number().int()".to_string(),
            EnumBase::Number => "z.number()".to_string(),
            EnumBase::Boolean => "z.boolean()".to_string(),
            EnumBase::String => "z.string()".to_string(),
        };
    }
    if e.base == EnumBase::String && e.values.iter().all(|v| matches!(v, EnumLiteral::Str(_))) {
        let lits: Vec<String> = e.values.iter().map(ts_literal).collect();
        return format!("z.enum([{}])", lits.join(", "));
    }
    let lits: Vec<String> = e
        .values
        .iter()
        .map(|v| format!("z.literal({})", ts_literal(v)))
        .collect();
    match lits.as_slice() {
        [single] => single.clone(),
        many => format!("z.union([{}])", many.join(", ")),
    }
}

fn apply_string_format(s: &mut String, fmt: Option<&str>) {
    match fmt {
        Some("email") => s.push_str(".email()"),
        Some("uri") | Some("url") => s.push_str(".url()"),
        Some("uuid") => s.push_str(".uuid()"),
        Some("date-time") => s.push_str(".datetime()"),
        Some("date") => s.push_str(".date()"),
        _ => {}
    }
}

fn apply_string_constraints(s: &mut String, c: &SchemaConstraints) {
    if let Some(min) = c.min_length {
        s.push_str(&format!(".min({min})"));
    }
    if let Some(max) = c.max_length {
        s.push_str(&format!(".max({max})"));
    }
    if let Some(ref pat) = c.pattern {
        s.push_str(&format!(".regex(new RegExp({}))", ts_string(pat)));
    }
}

fn apply_number_constraints(s: &mut String, c: &SchemaConstraints) {
    if let Some(ref min) = c.minimum {
        s.push_str(&format!(".min({min})"));
    }
    if let Some(ref max) = c.maximum {
        s.push_str(&format!(".max({max})"));
    }
    if let Some(ref gt) = c.exclusive_minimum {
        s.push_str(&format!(".gt({gt})"));
    }
    if let Some(ref lt) = c.exclusive_maximum {
        s.push_str(&format!(".lt({lt})"));
    }
}

/// Detect every model that participates in a directed reference cycle (self or mutual)
/// across properties, additionalProperties, arrays, maps, tuples, and unions.
fn detect_all_cycles(ir: &Ir) -> BTreeSet<String> {
    let mut adj: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (name, model) in &ir.models {
        let mut refs = Vec::new();
        match &model.kind {
            ModelKind::Object(o) => {
                for p in &o.properties {
                    p.ty.model_refs(&mut refs);
                }
                if let Some(ap) = &o.additional_properties {
                    ap.model_refs(&mut refs);
                }
            }
            ModelKind::Union(u) => {
                for v in &u.variants {
                    v.model_refs(&mut refs);
                }
            }
            ModelKind::Enum(_) => {}
        }
        let set: BTreeSet<String> = refs
            .into_iter()
            .filter(|r| ir.models.contains_key(*r))
            .map(str::to_string)
            .collect();
        adj.insert(name.clone(), set);
    }

    let mut cyclic = BTreeSet::new();
    for start in ir.models.keys() {
        let mut stack: Vec<String> = adj
            .get(start)
            .map(|s| s.iter().cloned().collect())
            .unwrap_or_default();
        let mut visited = BTreeSet::new();
        while let Some(cur) = stack.pop() {
            if &cur == start {
                cyclic.insert(start.clone());
                break;
            }
            if !visited.insert(cur.clone()) {
                continue;
            }
            if let Some(nexts) = adj.get(&cur) {
                for n in nexts {
                    stack.push(n.clone());
                }
            }
        }
    }
    cyclic
}

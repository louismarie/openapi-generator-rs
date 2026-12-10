//! `typescript-fetch` generator: mirrors upstream's layout (`runtime.ts`, `models/*.ts` with
//! `FromJSON`/`ToJSON` mappers, `apis/*Api.ts` with `*RequestOpts`/`*Raw`/public methods) and is
//! verified with `tsc --noEmit --strict`.

use super::{banner_lines, model_inline_enums, Code};
use crate::error::Result;
use crate::ir::*;
use crate::naming::{
    camel_case, comment_text, dedupe, enum_member_pascal, pascal_case, starts_with_digit, ts_key,
    ts_property_name, ts_string, TS_PRIMITIVE_MODEL_NAMES, TS_RESERVED,
};
use crate::{GeneratedSdk, GeneratorOptions};
use std::collections::{BTreeMap, BTreeSet};

const RUNTIME_TS: &str = include_str!("assets/runtime.ts");

/// Names exported by `runtime.ts`; models with these names would make `export *` ambiguous.
const RUNTIME_EXPORTS: &[&str] = &[
    "ApiResponse",
    "BASE_PATH",
    "BaseAPI",
    "BlobApiResponse",
    "COLLECTION_FORMATS",
    "Configuration",
    "ConfigurationParameters",
    "DefaultConfig",
    "ErrorContext",
    "FetchAPI",
    "FetchError",
    "FetchParams",
    "HTTPBody",
    "HTTPHeaders",
    "HTTPMethod",
    "HTTPQuery",
    "HTTPQueryValue",
    "HTTPRequestInit",
    "InitOverrideFunction",
    "JSONApiResponse",
    "Json",
    "Middleware",
    "RequestContext",
    "RequestOpts",
    "RequiredError",
    "ResponseContext",
    "ResponseError",
    "ResponseTransformer",
    "TextApiResponse",
    "VoidApiResponse",
    "AxiosApiError",
    "AxiosInstance",
    "AxiosRequestConfig",
    "AxiosResponse",
    "RawAxiosRequestConfig",
    "RequestArgs",
    "defaultAxiosInstance",
];

pub fn generate(ir: &Ir, _opts: &GeneratorOptions) -> Result<GeneratedSdk> {
    let ctx = Ts::new(ir, "../runtime", false);
    let mut files = BTreeMap::new();
    let banner = ctx.banner();

    files.insert(
        "runtime.ts".to_string(),
        RUNTIME_TS
            .replace("{{BANNER}}", &banner)
            .replace("{{BASE_PATH}}", &format!("{:?}", ir.base_path)),
    );

    // models
    let mut model_index = Code::new("    ");
    model_index.line("/* tslint:disable */");
    model_index.line("/* eslint-disable */");
    for (ir_name, model) in &ir.models {
        let ts_name = ctx.model_name(ir_name);
        let content = ctx.model_file(&ts_name, model);
        files.insert(format!("models/{ts_name}.ts"), content);
    }
    let mut ts_names: Vec<&String> = ctx.names.values().collect();
    ts_names.sort();
    for n in ts_names {
        model_index.line(format!("export * from './{n}';"));
    }
    if !ir.models.is_empty() {
        files.insert("models/index.ts".to_string(), model_index.finish());
    }

    // apis
    let mut operations = BTreeMap::new();
    let mut api_index = Code::new("    ");
    api_index.line("/* tslint:disable */");
    api_index.line("/* eslint-disable */");
    let groups = ir.operations_by_tag();
    let api_names = plan_api_names(&groups, &ctx.names);
    let api_enum_owner = ctx.api_enum_owners(&groups, &api_names);
    let all_plans = ctx.plan_all_api_operations(&groups, &api_names, &api_enum_owner);
    for (tag, ops) in &groups {
        let class = api_names
            .get(tag)
            .cloned()
            .unwrap_or_else(|| "DefaultApi".into());
        let tag_plans = all_plans.get(tag).map(Vec::as_slice).unwrap_or(&[]);
        let (content, methods) = ctx.api_file(&class, ops, tag_plans, &api_enum_owner);
        for (op_id, m) in methods {
            operations.insert(op_id, m);
        }
        files.insert(format!("apis/{class}.ts"), content);
        api_index.line(format!("export * from './{class}';"));
    }
    if !groups.is_empty() {
        files.insert("apis/index.ts".to_string(), api_index.finish());
    }

    let mut index = Code::new("    ");
    index.line("/* tslint:disable */");
    index.line("/* eslint-disable */");
    index.line("export * from './runtime';");
    if !groups.is_empty() {
        index.line("export * from './apis/index';");
    }
    if !ir.models.is_empty() {
        index.line("export * from './models/index';");
    }
    files.insert("index.ts".to_string(), index.finish());
    files.insert("README.md".to_string(), ctx.readme());

    Ok(GeneratedSdk {
        target: "typescript-fetch".to_string(),
        files,
        models: ctx.names.clone(),
        operations,
        warnings: Vec::new(),
    })
}

/// Upstream `toApiName`: camelize(tag) + "Api".
pub fn api_class_name(tag: &str) -> String {
    let p = pascal_case(tag);
    if p.is_empty() {
        "DefaultApi".to_string()
    } else if starts_with_digit(&p) {
        format!("Api{p}Api")
    } else {
        format!("{p}Api")
    }
}

/// Deterministic deduplicated mapping from tag -> API class name (avoiding collisions across
/// tags and with generated model or runtime exports).
pub(crate) fn plan_api_names(
    groups: &BTreeMap<String, Vec<&Operation>>,
    model_names: &BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    let mut used: BTreeSet<String> = model_names
        .values()
        .cloned()
        .chain(RUNTIME_EXPORTS.iter().map(|s| s.to_string()))
        .collect();
    let mut out = BTreeMap::new();
    for tag in groups.keys() {
        let sym = dedupe(&api_class_name(tag), &mut used);
        out.insert(tag.clone(), sym);
    }
    out
}

/// Upstream method naming: camelize(operationId, lower) with reserved-word escaping.
pub fn method_name(operation_id: &str) -> String {
    let mut m = camel_case(operation_id);
    if m.is_empty() {
        m = "operation".into();
    }
    if starts_with_digit(&m) {
        m = format!("call{m}");
    }
    if TS_RESERVED.contains(&m.as_str()) {
        m = format!("_{m}");
    }
    m
}

/// TypeScript model name for an IR model name (`Error` → `ModelError`, upstream behavior).
pub fn model_symbol(ir_name: &str) -> String {
    if TS_PRIMITIVE_MODEL_NAMES.contains(&ir_name) || RUNTIME_EXPORTS.contains(&ir_name) {
        format!("Model{ir_name}")
    } else {
        ir_name.to_string()
    }
}

pub(crate) struct Ts<'a> {
    pub(crate) ir: &'a Ir,
    pub(crate) runtime_module: &'static str,
    pub(crate) kebab_filenames: bool,
    pub(crate) include_read_only_in_to_json: bool,
    pub(crate) names: BTreeMap<String, String>,
    /// inline enum name → (owner TS model name, enum)
    pub(crate) enum_owner: BTreeMap<String, (String, InlineEnum)>,
}

pub(crate) enum Slot<'a> {
    Param(&'a Parameter),
    Body,
    Form(&'a FormField),
}

pub(crate) struct TsParam<'a> {
    pub(crate) name: String,
    pub(crate) required: bool,
    pub(crate) ty: TypeRef,
    pub(crate) slot: Slot<'a>,
    pub(crate) description: Option<String>,
}

impl<'a> Ts<'a> {
    pub(crate) fn new(ir: &'a Ir, runtime_module: &'static str, kebab_filenames: bool) -> Self {
        Self::new_with_options(ir, runtime_module, kebab_filenames, false, &[])
    }

    pub(crate) fn new_with_options(
        ir: &'a Ir,
        runtime_module: &'static str,
        kebab_filenames: bool,
        include_read_only_in_to_json: bool,
        extra_reserved: &[&str],
    ) -> Self {
        let mut used: BTreeSet<String> = extra_reserved.iter().map(|s| (*s).to_string()).collect();
        let mut names = BTreeMap::new();
        for n in ir.models.keys() {
            let base = if extra_reserved.contains(&n.as_str()) {
                format!("Model{n}")
            } else {
                model_symbol(n)
            };
            let sym = dedupe(&base, &mut used);
            names.insert(n.clone(), sym);
        }
        let enum_owner = model_inline_enums(ir)
            .into_iter()
            .map(|(e, (owner, def))| {
                let ts_owner = names.get(&owner).cloned().unwrap_or(owner);
                (e, (ts_owner, def))
            })
            .collect();
        Ts {
            ir,
            runtime_module,
            kebab_filenames,
            include_read_only_in_to_json,
            names,
            enum_owner,
        }
    }

    pub(crate) fn file_stem(&self, sym: &str) -> String {
        if self.kebab_filenames {
            crate::naming::snake_case(sym).replace('_', "-")
        } else {
            sym.to_string()
        }
    }

    pub(crate) fn banner(&self) -> String {
        banner_lines(self.ir)
            .iter()
            .map(|l| {
                if l.is_empty() {
                    " *".to_string()
                } else {
                    format!(" * {l}")
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub(crate) fn header(&self, c: &mut Code) {
        c.line("/* tslint:disable */");
        c.line("/* eslint-disable */");
        c.line("/**");
        c.raw(&self.banner());
        c.raw("\n");
        c.line(" */");
        c.blank();
    }

    pub(crate) fn model_name(&self, ir_name: &str) -> String {
        self.names
            .get(ir_name)
            .cloned()
            .unwrap_or_else(|| model_symbol(ir_name))
    }

    pub(crate) fn ts_type(&self, t: &TypeRef) -> String {
        let base = match &t.kind {
            TypeKind::String | TypeKind::Uuid | TypeKind::Decimal => "string".to_string(),
            TypeKind::Integer
            | TypeKind::Long
            | TypeKind::Float
            | TypeKind::Double
            | TypeKind::Number => "number".to_string(),
            TypeKind::Boolean => "boolean".to_string(),
            TypeKind::Date | TypeKind::DateTime => "Date".to_string(),
            TypeKind::Binary => "Blob".to_string(),
            TypeKind::Any => "any".to_string(),
            TypeKind::FreeFormObject => "{ [key: string]: any; }".to_string(),
            TypeKind::Array(inner) => format!("Array<{}>", self.ts_type(inner)),
            TypeKind::Tuple(items) => {
                let parts: Vec<String> = items.iter().map(|i| self.ts_type(i)).collect();
                format!("[{}]", parts.join(", "))
            }
            TypeKind::Map(inner) => format!("{{ [key: string]: {}; }}", self.ts_type(inner)),
            TypeKind::Model(n) => self.model_name(n),
            TypeKind::Enum(e) => e.name.clone(),
            TypeKind::Const(lit) => match lit {
                EnumLiteral::Str(s) => ts_string(s),
                EnumLiteral::Int(i) => i.to_string(),
                EnumLiteral::Num(n) => n.clone(),
                EnumLiteral::Bool(b) => b.to_string(),
            },
        };
        if t.nullable && !matches!(t.kind, TypeKind::Any) {
            format!("{base} | null")
        } else {
            base
        }
    }

    pub(crate) fn needs_conv(&self, t: &TypeRef) -> bool {
        match &t.kind {
            TypeKind::Date | TypeKind::DateTime | TypeKind::Model(_) => true,
            TypeKind::Array(i) | TypeKind::Map(i) => self.needs_conv(i),
            TypeKind::Tuple(items) => items.iter().any(|i| self.needs_conv(i)),
            _ => false,
        }
    }

    /// JSON → TS conversion expression.
    #[allow(clippy::wrong_self_convention)]
    pub(crate) fn from_json(&self, t: &TypeRef, expr: &str, depth: usize) -> String {
        let inner = match &t.kind {
            TypeKind::Date | TypeKind::DateTime => {
                format!("({expr} instanceof Date ? {expr} : new Date({expr}))")
            }
            TypeKind::Model(n) => format!("{}FromJSON({expr})", self.model_name(n)),
            TypeKind::Array(i) if self.needs_conv(i) => {
                let v = format!("item{depth}");
                format!(
                    "(({expr} as Array<any>).map(({v}: any) => {}))",
                    self.from_json(i, &v, depth + 1)
                )
            }
            TypeKind::Tuple(items) if items.iter().any(|i| self.needs_conv(i)) => {
                let parts: Vec<String> = items
                    .iter()
                    .enumerate()
                    .map(|(idx, item)| {
                        let slot = format!("({expr} as Array<any>)[{idx}]");
                        self.from_json(item, &slot, depth + 1)
                    })
                    .collect();
                format!("[{}] as {}", parts.join(", "), self.ts_type(t))
            }
            TypeKind::Map(i) if self.needs_conv(i) => {
                let v = format!("item{depth}");
                format!(
                    "(mapValues({expr}, ({v}: any) => {}))",
                    self.from_json(i, &v, depth + 1)
                )
            }
            _ => return expr.to_string(),
        };
        if t.nullable && depth > 0 {
            format!("({expr} == null ? {expr} : {inner})")
        } else {
            inner
        }
    }

    /// TS → JSON conversion expression.
    pub(crate) fn to_json(&self, t: &TypeRef, expr: &str, depth: usize) -> String {
        let inner = match &t.kind {
            TypeKind::Date => {
                format!("(({expr} as any) instanceof Date ? ({expr} as Date).toISOString().substring(0, 10) : {expr})")
            }
            TypeKind::DateTime => {
                format!(
                    "(({expr} as any) instanceof Date ? ({expr} as Date).toISOString() : {expr})"
                )
            }
            TypeKind::Model(n) => format!("{}ToJSON({expr})", self.model_name(n)),
            TypeKind::Array(i) if self.needs_conv(i) => {
                let v = format!("item{depth}");
                format!(
                    "({expr} as Array<any>).map(({v}: any) => {})",
                    self.to_json(i, &v, depth + 1)
                )
            }
            TypeKind::Tuple(items) if items.iter().any(|i| self.needs_conv(i)) => {
                let parts: Vec<String> = items
                    .iter()
                    .enumerate()
                    .map(|(idx, item)| {
                        let slot = format!("({expr} as Array<any>)[{idx}]");
                        self.to_json(item, &slot, depth + 1)
                    })
                    .collect();
                format!("[{}]", parts.join(", "))
            }
            TypeKind::Map(i) if self.needs_conv(i) => {
                let v = format!("item{depth}");
                format!(
                    "mapValues({expr}, ({v}: any) => {})",
                    self.to_json(i, &v, depth + 1)
                )
            }
            _ => return expr.to_string(),
        };
        if t.nullable && depth > 0 {
            format!("({expr} == null ? {expr} : {inner})")
        } else {
            inner
        }
    }

    pub(crate) fn uses_map_values(&self, t: &TypeRef) -> bool {
        match &t.kind {
            TypeKind::Map(i) => self.needs_conv(i) || self.uses_map_values(i),
            TypeKind::Array(i) => self.uses_map_values(i),
            TypeKind::Tuple(items) => items.iter().any(|i| self.uses_map_values(i)),
            _ => false,
        }
    }

    pub(crate) fn model_file(&self, ts_name: &str, model: &Model) -> String {
        match &model.kind {
            ModelKind::Object(o) => self.object_file(ts_name, model, o),
            ModelKind::Enum(e) => self.enum_file(ts_name, model, e),
            ModelKind::Union(u) => match u.kind {
                // Discriminated anyOf renders as a discriminated union with narrowing helpers;
                // undiscriminated anyOf renders as a merged interface like upstream typescript-fetch.
                UnionKind::AnyOf => {
                    if u.discriminator
                        .as_ref()
                        .is_some_and(|d| !d.mapping.is_empty())
                    {
                        self.union_file(ts_name, model, u)
                    } else {
                        let merged = self.merge_variants(u);
                        if merged.properties.is_empty() {
                            self.union_file(ts_name, model, u)
                        } else {
                            self.object_file(ts_name, model, &merged)
                        }
                    }
                }
                UnionKind::OneOf => self.union_file(ts_name, model, u),
            },
        }
    }

    fn merge_variants(&self, u: &UnionModel) -> ObjectModel {
        let mut out = ObjectModel::default();
        for v in &u.variants {
            let Some(ModelKind::Object(o)) = v
                .model_name()
                .and_then(|n| self.ir.model(n))
                .map(|m| &m.kind)
            else {
                continue;
            };
            for p in &o.properties {
                match out.properties.iter_mut().find(|x| x.name == p.name) {
                    Some(existing) => existing.required = existing.required || p.required,
                    None => out.properties.push(p.clone()),
                }
            }
        }
        out
    }

    fn import_models(
        &self,
        c: &mut Code,
        refs: &BTreeSet<String>,
        self_name: &str,
        with_instance: &BTreeSet<String>,
    ) {
        for r in refs {
            let ts = self.model_name(r);
            if ts == self_name {
                continue;
            }
            let stem = self.file_stem(&ts);
            c.line(format!("import type {{ {ts} }} from './{stem}';"));
            let mut syms = vec![
                format!("{ts}FromJSON"),
                format!("{ts}FromJSONTyped"),
                format!("{ts}ToJSON"),
            ];
            if with_instance.contains(r) {
                syms.insert(0, format!("instanceOf{ts}"));
            }
            c.line("import {");
            c.indent();
            for s in syms {
                c.line(format!("{s},"));
            }
            c.dedent();
            c.line(format!("}} from './{stem}';"));
        }
    }

    pub(crate) fn enum_decl(
        &self,
        c: &mut Code,
        name: &str,
        e: &EnumModel,
        description: Option<&str>,
    ) {
        c.line("/**");
        if let Some(d) = description {
            c.line(format!(" * {}", comment_text(d)));
        }
        c.line(" * @export");
        c.line(" */");
        c.line(format!("export const {name} = {{"));
        c.indent();
        let mut used = BTreeSet::new();
        for v in &e.values {
            let member = dedupe(&enum_member_pascal(&v.as_text(), v.is_numeric()), &mut used);
            c.line(format!("{}: {},", ts_key(&member), ts_literal(v)));
        }
        c.dedent();
        c.line("} as const;");
        c.line(format!(
            "export type {name} = typeof {name}[keyof typeof {name}];"
        ));
        c.blank();
    }

    fn enum_file(&self, ts_name: &str, model: &Model, e: &EnumModel) -> String {
        let mut c = Code::new("    ");
        self.header(&mut c);
        c.blank();
        self.enum_decl(&mut c, ts_name, e, model.description.as_deref());
        c.blank();
        c.line(format!(
            "export function instanceOf{ts_name}(value: any): boolean {{"
        ));
        c.indent();
        c.line(format!("for (const key in {ts_name}) {{"));
        c.indent();
        c.line(format!(
            "if (Object.prototype.hasOwnProperty.call({ts_name}, key)) {{"
        ));
        c.indent();
        c.line(format!(
            "if ({ts_name}[key as keyof typeof {ts_name}] === value) {{"
        ));
        c.indent();
        c.line("return true;");
        c.dedent();
        c.line("}");
        c.dedent();
        c.line("}");
        c.dedent();
        c.line("}");
        c.line("return false;");
        c.dedent();
        c.line("}");
        c.blank();
        c.line(format!(
            "export function {ts_name}FromJSON(json: any): {ts_name} {{"
        ));
        c.line(format!("    return {ts_name}FromJSONTyped(json, false);"));
        c.line("}");
        c.blank();
        c.line(format!(
            "export function {ts_name}FromJSONTyped(json: any, ignoreDiscriminator: boolean): {ts_name} {{"
        ));
        c.line(format!("    return json as {ts_name};"));
        c.line("}");
        c.blank();
        c.line(format!(
            "export function {ts_name}ToJSON(value?: {ts_name} | null): any {{"
        ));
        c.line("    return value as any;");
        c.line("}");
        c.blank();
        c.line(format!(
            "export function {ts_name}ToJSONTyped(value: any, ignoreDiscriminator: boolean): {ts_name} {{"
        ));
        c.line(format!("    return value as {ts_name};"));
        c.line("}");
        c.blank();
        c.finish()
    }

    fn object_file(&self, ts_name: &str, model: &Model, o: &ObjectModel) -> String {
        let mut c = Code::new("    ");
        self.header(&mut c);

        // property naming
        let mut used = BTreeSet::new();
        let props: Vec<(String, &Property)> = o
            .properties
            .iter()
            .map(|p| (dedupe(&ts_property_name(&p.name), &mut used), p))
            .collect();

        let mut refs = BTreeSet::new();
        let mut uses_map = false;
        let mut enums: Vec<&InlineEnum> = Vec::new();
        let mut all_types: Vec<&TypeRef> = props.iter().map(|(_, p)| &p.ty).collect();
        if let Some(ap) = &o.additional_properties {
            all_types.push(ap);
        }
        for t in &all_types {
            let mut r = Vec::new();
            t.model_refs(&mut r);
            refs.extend(r.into_iter().map(str::to_string));
            uses_map = uses_map || self.uses_map_values(t);
            t.inline_enums(&mut enums);
        }
        if uses_map {
            c.line(format!(
                "import {{ mapValues }} from '{}';",
                self.runtime_module
            ));
        }
        // inline enums owned by other models
        let mut foreign: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut own: BTreeMap<String, &InlineEnum> = BTreeMap::new();
        for e in enums {
            match self.enum_owner.get(&e.name) {
                Some((owner, _)) if owner != ts_name => {
                    foreign
                        .entry(owner.clone())
                        .or_default()
                        .insert(e.name.clone());
                }
                _ => {
                    own.insert(e.name.clone(), e);
                }
            }
        }
        for (owner, names) in &foreign {
            let list: Vec<&str> = names.iter().map(String::as_str).collect();
            let owner_stem = self.file_stem(owner);
            c.line(format!(
                "import {{ {} }} from './{owner_stem}';",
                list.join(", ")
            ));
        }
        self.import_models(&mut c, &refs, ts_name, &BTreeSet::new());
        c.blank();

        // interface
        c.line("/**");
        c.line(format!(
            " * {}",
            model
                .description
                .as_deref()
                .map(comment_text)
                .unwrap_or_default()
        ));
        c.line(" * @export");
        c.line(format!(" * @interface {ts_name}"));
        c.line(" */");
        c.line(format!("export interface {ts_name} {{"));
        c.indent();
        if o.additional_properties.is_some() {
            c.line("[key: string]: any;");
        }
        for (name, p) in &props {
            c.line("/**");
            c.line(format!(
                " * {}",
                p.description
                    .as_deref()
                    .map(comment_text)
                    .unwrap_or_default()
            ));
            c.line(format!(
                " * @type {{{}}}",
                self.ts_type(&p.ty).replace(['{', '}'], "")
            ));
            c.line(format!(" * @memberof {ts_name}"));
            if p.deprecated {
                c.line(" * @deprecated");
            }
            c.line(" */");
            let ro = if p.read_only { "readonly " } else { "" };
            let opt = if p.required { "" } else { "?" };
            c.line(format!(
                "{ro}{}{opt}: {};",
                ts_key(name),
                self.ts_type(&p.ty)
            ));
        }
        c.dedent();
        c.line("}");
        c.blank();

        for (name, e) in &own {
            c.blank();
            self.enum_decl(&mut c, name, &e.values, None);
        }

        // instanceOf
        c.line("/**");
        c.line(format!(
            " * Check if a given object implements the {ts_name} interface."
        ));
        c.line(" */");
        c.line(format!(
            "export function instanceOf{ts_name}(value: object): value is {ts_name} {{"
        ));
        c.indent();
        c.line("if (value == null || typeof value !== 'object') return false;");
        for (name, p) in &props {
            if p.required {
                let k = ts_string(name);
                c.line(format!(
                    "if (!({k} in value) || value[{k}] === undefined) return false;"
                ));
            }
        }
        c.line("return true;");
        c.dedent();
        c.line("}");
        c.blank();

        // FromJSON
        c.line(format!(
            "export function {ts_name}FromJSON(json: any): {ts_name} {{"
        ));
        c.line(format!("    return {ts_name}FromJSONTyped(json, false);"));
        c.line("}");
        c.blank();
        c.line(format!(
            "export function {ts_name}FromJSONTyped(json: any, ignoreDiscriminator: boolean): {ts_name} {{"
        ));
        c.indent();
        c.line("if (json == null) {");
        c.line("    return json;");
        c.line("}");
        c.line("return {");
        c.indent();
        if o.additional_properties.is_some() {
            c.line("...json,");
        }
        for (name, p) in &props {
            let src = format!("json[{}]", ts_string(&p.name));
            let conv = self.from_json(&TypeRef::new(p.ty.kind.clone()), &src, 0);
            let value = if p.required && !p.ty.nullable {
                conv
            } else if p.required {
                format!("{src} == null ? null : {conv}")
            } else if p.ty.nullable {
                format!("{src} === undefined ? undefined : {src} === null ? null : {conv}")
            } else {
                format!("{src} == null ? undefined : {conv}")
            };
            c.line(format!("{}: {value},", ts_string(name)));
        }
        c.dedent();
        c.line("};");
        c.dedent();
        c.line("}");
        c.blank();

        // ToJSON
        c.line(format!(
            "export function {ts_name}ToJSON(json: any): any {{"
        ));
        c.line(format!("    return {ts_name}ToJSONTyped(json, false);"));
        c.line("}");
        c.blank();
        c.line(format!(
            "export function {ts_name}ToJSONTyped(value?: {ts_name} | null, ignoreDiscriminator: boolean = false): any {{"
        ));
        c.indent();
        c.line("if (value == null) {");
        c.line("    return value;");
        c.line("}");
        c.blank();
        c.line("return {");
        c.indent();
        if o.additional_properties.is_some() {
            c.line("...value,");
        }
        for (name, p) in &props {
            if p.read_only && !self.include_read_only_in_to_json {
                continue;
            }
            let src = format!("value[{}]", ts_string(name));
            let conv = self.to_json(&TypeRef::new(p.ty.kind.clone()), &format!("{src}!"), 0);
            let value = if !self.needs_conv(&p.ty) {
                src.clone()
            } else if p.required && !p.ty.nullable {
                self.to_json(&TypeRef::new(p.ty.kind.clone()), &src, 0)
            } else {
                format!("{src} == null ? {src} : {conv}")
            };
            c.line(format!("{}: {value},", ts_string(&p.name)));
        }
        c.dedent();
        c.line("};");
        c.dedent();
        c.line("}");
        c.blank();
        c.finish()
    }

    fn union_file(&self, ts_name: &str, model: &Model, u: &UnionModel) -> String {
        let mut c = Code::new("    ");
        self.header(&mut c);
        let mut refs = BTreeSet::new();
        let mut uses_map = false;
        let mut enums: Vec<&InlineEnum> = Vec::new();
        for v in &u.variants {
            let mut r = Vec::new();
            v.model_refs(&mut r);
            refs.extend(r.into_iter().map(str::to_string));
            uses_map = uses_map || self.uses_map_values(v);
            v.inline_enums(&mut enums);
        }
        if let Some(d) = &u.discriminator {
            refs.extend(d.mapping.iter().map(|(_, m)| m.clone()));
        }
        let object_variants: BTreeSet<String> = u
            .variants
            .iter()
            .filter_map(|v| v.model_name())
            .filter(|n| {
                matches!(
                    self.ir.model(n).map(|m| &m.kind),
                    Some(ModelKind::Object(_))
                )
            })
            .map(str::to_string)
            .collect();
        if uses_map {
            c.line(format!(
                "import {{ mapValues }} from '{}';",
                self.runtime_module
            ));
        }
        let mut foreign: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut own: BTreeMap<String, &InlineEnum> = BTreeMap::new();
        for e in enums {
            match self.enum_owner.get(&e.name) {
                Some((owner, _)) if owner != ts_name => {
                    foreign
                        .entry(owner.clone())
                        .or_default()
                        .insert(e.name.clone());
                }
                _ => {
                    own.insert(e.name.clone(), e);
                }
            }
        }
        for (owner, names) in &foreign {
            let list: Vec<&str> = names.iter().map(String::as_str).collect();
            let owner_stem = self.file_stem(owner);
            c.line(format!(
                "import {{ {} }} from './{owner_stem}';",
                list.join(", ")
            ));
        }
        self.import_models(&mut c, &refs, ts_name, &object_variants);
        c.blank();
        c.line("/**");
        c.line(format!(
            " * @type {ts_name}{}",
            model
                .description
                .as_deref()
                .map(|d| format!(" - {}", comment_text(d)))
                .unwrap_or_default()
        ));
        c.line(" * @export");
        c.line(" */");

        let discriminated = u.discriminator.as_ref().filter(|d| !d.mapping.is_empty());
        match discriminated {
            Some(d) => {
                let key = ts_key(&ts_property_name(&d.property));
                let mut seen_parts = BTreeSet::new();
                let mut parts: Vec<String> = Vec::new();
                for (value, m) in &d.mapping {
                    let part =
                        format!("{{ {key}: {} }} & {}", ts_string(value), self.model_name(m));
                    if seen_parts.insert(part.clone()) {
                        parts.push(part);
                    }
                }
                for v in &u.variants {
                    if v.model_name().is_none() {
                        let part = self.ts_type(v);
                        if seen_parts.insert(part.clone()) {
                            parts.push(part);
                        }
                    }
                }
                c.line(format!("export type {ts_name} = {};", parts.join(" | ")));
                c.blank();
                // Discriminated union narrowing type-guard helpers
                let prop_ident = ts_property_name(&d.property);
                let mut used_guards = BTreeSet::new();
                for (value, m) in &d.mapping {
                    let variant_ts = self.model_name(m);
                    let suffix = {
                        let p = pascal_case(value);
                        if p.is_empty() {
                            variant_ts.clone()
                        } else {
                            p
                        }
                    };
                    let guard_name = dedupe(&format!("is{ts_name}{suffix}"), &mut used_guards);
                    c.line(format!(
                        "export function {guard_name}(value: {ts_name}): value is ({{ {key}: {} }} & {variant_ts}) {{",
                        ts_string(value)
                    ));
                    c.indent();
                    c.line(format!(
                        "return value != null && typeof value === 'object' && (value as any)[{}] === {};",
                        ts_string(&prop_ident),
                        ts_string(value)
                    ));
                    c.dedent();
                    c.line("}");
                    c.blank();
                }
                c.line(format!(
                    "export function instanceOf{ts_name}(value: unknown): value is {ts_name} {{"
                ));
                c.indent();
                c.line("if (value == null || typeof value !== 'object') return false;");
                let vals: Vec<String> = d.mapping.iter().map(|(v, _)| ts_string(v)).collect();
                c.line(format!(
                    "return [{}].includes((value as any)[{}]);",
                    vals.join(", "),
                    ts_string(&prop_ident)
                ));
                c.dedent();
                c.line("}");
            }
            None => {
                let mut seen_parts = BTreeSet::new();
                let mut parts: Vec<String> = Vec::new();
                for v in &u.variants {
                    let part = self.ts_type(v);
                    if seen_parts.insert(part.clone()) {
                        parts.push(part);
                    }
                }
                if parts.is_empty() {
                    parts.push("any".into());
                }
                c.line(format!("export type {ts_name} = {};", parts.join(" | ")));
            }
        }
        for (ename, e) in &own {
            c.blank();
            self.enum_decl(&mut c, ename, &e.values, None);
        }
        c.blank();
        c.line(format!(
            "export function {ts_name}FromJSON(json: any): {ts_name} {{"
        ));
        c.line(format!("    return {ts_name}FromJSONTyped(json, false);"));
        c.line("}");
        c.blank();
        c.line(format!(
            "export function {ts_name}FromJSONTyped(json: any, ignoreDiscriminator: boolean): {ts_name} {{"
        ));
        c.indent();
        c.line("if (json == null) {");
        c.line("    return json;");
        c.line("}");
        match discriminated {
            Some(d) => {
                let key = ts_key(&ts_property_name(&d.property));
                c.line(format!("switch (json[{}]) {{", ts_string(&d.property)));
                c.indent();
                for (value, m) in &d.mapping {
                    let ts = self.model_name(m);
                    c.line(format!("case {}:", ts_string(value)));
                    c.line(format!(
                        "    return Object.assign({{}}, {ts}FromJSONTyped(json, true), {{ {key}: {} }} as const);",
                        ts_string(value)
                    ));
                }
                c.line("default:");
                c.line("    return json;");
                c.dedent();
                c.line("}");
            }
            None => {
                c.line("if (typeof json !== 'object') {");
                c.line("    return json;");
                c.line("}");
                for v in &object_variants {
                    let ts = self.model_name(v);
                    c.line(format!("if (instanceOf{ts}(json)) {{"));
                    c.line(format!("    return {ts}FromJSONTyped(json, true);"));
                    c.line("}");
                }
                c.line("return json;");
            }
        }
        c.dedent();
        c.line("}");
        c.blank();
        c.line(format!(
            "export function {ts_name}ToJSON(json: any): any {{"
        ));
        c.line(format!("    return {ts_name}ToJSONTyped(json, false);"));
        c.line("}");
        c.blank();
        c.line(format!(
            "export function {ts_name}ToJSONTyped(value?: {ts_name} | null, ignoreDiscriminator: boolean = false): any {{"
        ));
        c.indent();
        c.line("if (value == null) {");
        c.line("    return value;");
        c.line("}");
        match discriminated {
            Some(d) => {
                let key = ts_key(&ts_property_name(&d.property));
                let access = if crate::naming::is_identifier(&key) {
                    format!("(value as any).{key}")
                } else {
                    format!("(value as any)[{key}]")
                };
                c.line("if (typeof value !== 'object') {");
                c.line("    return value;");
                c.line("}");
                c.line(format!("switch ({access}) {{"));
                c.indent();
                for (value, m) in &d.mapping {
                    let ts = self.model_name(m);
                    c.line(format!("case {}:", ts_string(value)));
                    c.line(format!(
                        "    return Object.assign({{}}, {ts}ToJSON(value), {{ {}: {} }} as const);",
                        ts_string(&d.property),
                        ts_string(value)
                    ));
                }
                c.line("default:");
                c.line("    return value;");
                c.dedent();
                c.line("}");
            }
            None => {
                c.line("if (typeof value !== 'object') {");
                c.line("    return value;");
                c.line("}");
                for v in &object_variants {
                    let ts = self.model_name(v);
                    c.line(format!("if (instanceOf{ts}(value)) {{"));
                    c.line(format!("    return {ts}ToJSON(value as {ts});"));
                    c.line("}");
                }
                c.line("return value;");
            }
        }
        c.dedent();
        c.line("}");
        c.blank();
        c.finish()
    }

    /// Inline enums used by operation parameters that no model declares: the first API class
    /// (sorted) that uses one declares it, the others import it.
    pub(crate) fn api_enum_owners(
        &self,
        groups: &BTreeMap<String, Vec<&Operation>>,
        api_names: &BTreeMap<String, String>,
    ) -> BTreeMap<String, (String, InlineEnum)> {
        let mut out: BTreeMap<String, (String, InlineEnum)> = BTreeMap::new();
        for (tag, ops) in groups {
            let class = api_names.get(tag).cloned().unwrap_or_default();
            for op in ops {
                let mut found = Vec::new();
                for p in &op.params {
                    p.ty.inline_enums(&mut found);
                }
                if let Some(b) = &op.body {
                    if let Some(t) = &b.ty {
                        t.inline_enums(&mut found);
                    }
                    for f in &b.form_fields {
                        f.ty.inline_enums(&mut found);
                    }
                }
                if let Some(t) = op.success.as_ref().and_then(|s| s.ty.as_ref()) {
                    t.inline_enums(&mut found);
                }
                for e in found {
                    if self.enum_owner.contains_key(&e.name) {
                        continue;
                    }
                    out.entry(e.name.clone())
                        .or_insert_with(|| (class.clone(), e.clone()));
                }
            }
        }
        out
    }

    pub(crate) fn op_params(&self, op: &'a Operation) -> Vec<TsParam<'a>> {
        let mut used = BTreeSet::new();
        let mut out = Vec::new();
        for p in &op.params {
            out.push(TsParam {
                name: dedupe(&ts_property_name(&p.name), &mut used),
                required: p.required,
                ty: p.ty.clone(),
                slot: Slot::Param(p),
                description: p.description.clone(),
            });
        }
        if let Some(b) = &op.body {
            match b.kind {
                BodyKind::Multipart | BodyKind::FormUrlEncoded => {
                    for f in &b.form_fields {
                        out.push(TsParam {
                            name: dedupe(&ts_property_name(&f.name), &mut used),
                            required: f.required,
                            ty: f.ty.clone(),
                            slot: Slot::Form(f),
                            description: f.description.clone(),
                        });
                    }
                }
                _ => out.push(TsParam {
                    name: dedupe(&ts_property_name(&b.param_name), &mut used),
                    required: b.required,
                    ty: b.ty.clone().unwrap_or_else(TypeRef::any),
                    slot: Slot::Body,
                    description: b.description.clone(),
                }),
            }
        }
        out
    }

    pub(crate) fn return_type(&self, op: &Operation) -> String {
        match &op.success {
            Some(s) => match s.kind {
                ResponseKind::Json => {
                    s.ty.as_ref()
                        .map(|t| self.ts_type(t))
                        .unwrap_or_else(|| "any".into())
                }
                ResponseKind::Binary => "Blob".into(),
                ResponseKind::Text => "string".into(),
                ResponseKind::Empty => "void".into(),
            },
            None => "void".into(),
        }
    }

    /// Compute the exact per-operation method name, request interface name (if the op takes
    /// parameters), and whether any parameter is required, matching `api_file` byte-for-byte.
    #[allow(clippy::type_complexity)]
    pub(crate) fn plan_all_api_operations(
        &self,
        groups: &BTreeMap<String, Vec<&'a Operation>>,
        api_names: &BTreeMap<String, String>,
        api_enum_owner: &BTreeMap<String, (String, InlineEnum)>,
    ) -> BTreeMap<String, Vec<(&'a Operation, String, Option<(String, bool)>)>> {
        let mut used_ifaces: BTreeSet<String> = self
            .names
            .values()
            .cloned()
            .chain(api_names.values().cloned())
            .chain(self.enum_owner.keys().cloned())
            .chain(api_enum_owner.keys().cloned())
            .chain(RUNTIME_EXPORTS.iter().map(|s| s.to_string()))
            .collect();
        let mut out = BTreeMap::new();
        for (tag, ops) in groups {
            let mut used_methods = BTreeSet::new();
            let mut tag_plans = Vec::with_capacity(ops.len());
            for op in ops {
                let method = dedupe(&method_name(&op.operation_id), &mut used_methods);
                let params = self.op_params(op);
                let req_info = if params.is_empty() {
                    None
                } else {
                    let mut pascal = pascal_case(&op.operation_id);
                    if pascal.is_empty() {
                        pascal = "Operation".to_string();
                    } else if starts_with_digit(&pascal) {
                        pascal = format!("Op{pascal}");
                    }
                    let base_iface = if used_ifaces.contains(&format!("{pascal}Request")) {
                        format!("{pascal}OperationRequest")
                    } else {
                        format!("{pascal}Request")
                    };
                    let iface = dedupe(&base_iface, &mut used_ifaces);
                    let has_required = params.iter().any(|p| p.required);
                    Some((iface, has_required))
                };
                tag_plans.push((*op, method, req_info));
            }
            out.insert(tag.clone(), tag_plans);
        }
        out
    }

    #[allow(clippy::type_complexity)]
    fn api_file(
        &self,
        class: &str,
        ops: &[&'a Operation],
        op_plans: &[(&'a Operation, String, Option<(String, bool)>)],
        api_enum_owner: &BTreeMap<String, (String, InlineEnum)>,
    ) -> (String, Vec<(String, String)>) {
        let mut c = Code::new("    ");
        self.header(&mut c);
        c.blank();
        c.line("import * as runtime from '../runtime';");

        // imports of models & enums
        let mut refs = BTreeSet::new();
        let mut enums: Vec<InlineEnum> = Vec::new();
        for op in ops {
            let mut types: Vec<&TypeRef> = op.params.iter().map(|p| &p.ty).collect();
            if let Some(b) = &op.body {
                if let Some(t) = &b.ty {
                    types.push(t);
                }
                types.extend(b.form_fields.iter().map(|f| &f.ty));
            }
            if let Some(t) = op.success.as_ref().and_then(|s| s.ty.as_ref()) {
                types.push(t);
            }
            for t in types {
                let mut r = Vec::new();
                t.model_refs(&mut r);
                refs.extend(r.into_iter().map(str::to_string));
                let mut e = Vec::new();
                t.inline_enums(&mut e);
                enums.extend(e.into_iter().cloned());
            }
        }
        let mut model_enum_imports: BTreeSet<String> = BTreeSet::new();
        let mut api_enum_imports: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut own_enums: BTreeMap<String, InlineEnum> = BTreeMap::new();
        for e in enums {
            if self.enum_owner.contains_key(&e.name) {
                model_enum_imports.insert(e.name.clone());
            } else if let Some((owner, _)) = api_enum_owner.get(&e.name) {
                if owner == class {
                    own_enums.insert(e.name.clone(), e);
                } else {
                    api_enum_imports
                        .entry(owner.clone())
                        .or_default()
                        .insert(e.name.clone());
                }
            }
        }
        if !refs.is_empty() || !model_enum_imports.is_empty() {
            c.line("import {");
            c.indent();
            for r in &refs {
                let ts = self.model_name(r);
                c.line(format!("type {ts},"));
                c.line(format!("{ts}FromJSON,"));
                c.line(format!("{ts}ToJSON,"));
            }
            for e in &model_enum_imports {
                c.line(format!("{e},"));
            }
            c.dedent();
            c.line("} from '../models/index';");
        }
        for (owner, names) in &api_enum_imports {
            let list: Vec<&str> = names.iter().map(String::as_str).collect();
            c.line(format!(
                "import {{ {} }} from './{owner}';",
                list.join(", ")
            ));
        }
        if ops.iter().any(|op| {
            op.params.iter().any(|p| self.uses_map_values(&p.ty))
                || op
                    .body
                    .as_ref()
                    .and_then(|b| b.ty.as_ref())
                    .is_some_and(|t| self.uses_map_values(t))
                || op
                    .success
                    .as_ref()
                    .and_then(|s| s.ty.as_ref())
                    .is_some_and(|t| self.uses_map_values(t))
        }) {
            c.line("import { mapValues } from '../runtime';");
        }
        c.blank();

        // request interfaces
        let mut plans = Vec::with_capacity(op_plans.len());
        for (op, method, req_info) in op_plans {
            let params = self.op_params(op);
            let iface = req_info
                .as_ref()
                .map(|(name, _)| name.clone())
                .unwrap_or_default();
            if !params.is_empty() {
                c.line(format!("export interface {iface} {{"));
                c.indent();
                for p in &params {
                    if let Some(d) = &p.description {
                        c.line(format!("/** {} */", comment_text(d)));
                    }
                    let opt = if p.required { "" } else { "?" };
                    c.line(format!(
                        "{}{opt}: {};",
                        ts_key(&p.name),
                        self.ts_type(&p.ty)
                    ));
                }
                c.dedent();
                c.line("}");
                c.blank();
            }
            plans.push((*op, method.clone(), iface, params));
        }

        c.line("/**");
        c.line(format!(" * {class} - operations"));
        c.line(" */");
        c.line(format!("export class {class} extends runtime.BaseAPI {{"));
        c.indent();
        let mut methods = Vec::new();
        for (op, method, iface, params) in &plans {
            c.blank();
            self.operation(&mut c, op, method, iface, params);
            methods.push((op.operation_id.clone(), method.clone()));
        }
        c.dedent();
        c.line("}");
        c.blank();

        for (name, e) in &own_enums {
            self.enum_decl(&mut c, name, &e.values, None);
        }
        (c.finish(), methods)
    }

    fn operation(
        &self,
        c: &mut Code,
        op: &Operation,
        method: &str,
        iface: &str,
        params: &[TsParam],
    ) {
        let has_params = !params.is_empty();
        let all_optional = params.iter().all(|p| !p.required);
        let sig_params = if has_params {
            format!("requestParameters: {iface}")
        } else {
            String::new()
        };
        let ret = self.return_type(op);
        let rp = |name: &str| format!("requestParameters[{}]", ts_string(name));

        // ---- RequestOpts
        c.line("/**");
        c.line(format!(
            " * Creates request options for {method} without sending the request"
        ));
        c.line(" */");
        c.line(format!(
            "async {method}RequestOpts({sig_params}): Promise<runtime.RequestOpts> {{"
        ));
        c.indent();
        for p in params.iter().filter(|p| p.required) {
            c.line(format!("if ({} == null) {{", rp(&p.name)));
            c.indent();
            c.line("throw new runtime.RequiredError(");
            c.line(format!("    {},", ts_string(&p.name)));
            c.line(format!(
                "    {}",
                ts_string(&format!(
                    "Required parameter \"{}\" was null or undefined when calling {method}().",
                    p.name
                ))
            ));
            c.line(");");
            c.dedent();
            c.line("}");
            c.blank();
        }
        c.line("const queryParameters: any = {};");
        c.blank();
        for p in params {
            let Slot::Param(raw) = p.slot else { continue };
            if raw.location != ParamLocation::Query {
                continue;
            }
            let value = query_value(&p.ty, &rp(&p.name), raw.collection_format());
            c.line(format!("if ({} != null) {{", rp(&p.name)));
            c.line(format!(
                "    queryParameters[{}] = {value};",
                ts_string(&raw.name)
            ));
            c.line("}");
            c.blank();
        }
        c.line("const headerParameters: runtime.HTTPHeaders = {};");
        c.blank();
        let body = op.body.as_ref();
        match body.map(|b| b.kind) {
            Some(BodyKind::Json)
            | Some(BodyKind::Binary)
            | Some(BodyKind::Text)
            | Some(BodyKind::FormUrlEncoded) => {
                if let Some(b) = body {
                    c.line(format!(
                        "headerParameters['Content-Type'] = {};",
                        ts_string(&b.content_type)
                    ));
                    c.blank();
                }
            }
            _ => {}
        }
        let mut cookies = Vec::new();
        for p in params {
            let Slot::Param(raw) = p.slot else { continue };
            match raw.location {
                ParamLocation::Header => {
                    let v = if matches!(p.ty.kind, TypeKind::Array(_)) {
                        format!("{}!.join(runtime.COLLECTION_FORMATS[\"csv\"])", rp(&p.name))
                    } else {
                        format!("String({})", rp(&p.name))
                    };
                    c.line(format!("if ({} != null) {{", rp(&p.name)));
                    c.line(format!(
                        "    headerParameters[{}] = {v};",
                        ts_string(&raw.name)
                    ));
                    c.line("}");
                    c.blank();
                }
                ParamLocation::Cookie => cookies.push((raw.name.clone(), p.name.clone())),
                _ => {}
            }
        }
        if !cookies.is_empty() {
            c.line("const cookieParts: string[] = [];");
            for (raw, name) in &cookies {
                c.line(format!("if ({} != null) {{", rp(name)));
                c.line(format!(
                    "    cookieParts.push({} + '=' + encodeURIComponent(String({})));",
                    ts_string(raw),
                    rp(name)
                ));
                c.line("}");
            }
            c.line("if (cookieParts.length > 0) {");
            c.line("    headerParameters['Cookie'] = cookieParts.join('; ');");
            c.line("}");
            c.blank();
        }
        for scheme_name in &op.security {
            let Some(scheme) = self.ir.security_schemes.get(scheme_name) else {
                continue;
            };
            match scheme {
                SecurityScheme::Bearer { .. } => {
                    c.line("if (this.configuration && this.configuration.accessToken) {");
                    c.indent();
                    c.line("const token = this.configuration.accessToken;");
                    c.line(format!(
                        "const tokenString = await token({}, []);",
                        ts_string(scheme_name)
                    ));
                    c.blank();
                    c.line("if (tokenString) {");
                    c.line("    headerParameters[\"Authorization\"] = `Bearer ${tokenString}`;");
                    c.line("}");
                    c.dedent();
                    c.line("}");
                }
                SecurityScheme::OAuth2 | SecurityScheme::OpenIdConnect => {
                    c.line("if (this.configuration && this.configuration.accessToken) {");
                    c.indent();
                    c.line(format!(
                        "const tokenString = await this.configuration.accessToken({}, []);",
                        ts_string(scheme_name)
                    ));
                    c.line("if (tokenString) {");
                    c.line("    headerParameters[\"Authorization\"] = tokenString.startsWith('Bearer ') ? tokenString : `Bearer ${tokenString}`;");
                    c.line("}");
                    c.dedent();
                    c.line("}");
                }
                SecurityScheme::Basic => {
                    c.line("if (this.configuration && (this.configuration.username !== undefined || this.configuration.password !== undefined)) {");
                    c.line("    headerParameters[\"Authorization\"] = \"Basic \" + runtime.encodeBasicAuth(this.configuration.username || '', this.configuration.password || '');");
                    c.line("}");
                }
                SecurityScheme::ApiKey { name, location } => {
                    c.line("if (this.configuration && this.configuration.apiKey) {");
                    c.indent();
                    c.line(format!(
                        "const apiKeyValue = await this.configuration.apiKey({}); // {} authentication",
                        ts_string(name),
                        comment_text(scheme_name)
                    ));
                    c.line("if (apiKeyValue) {");
                    c.indent();
                    let target = match location {
                        ParamLocation::Query => "queryParameters",
                        _ => "headerParameters",
                    };
                    if *location == ParamLocation::Cookie {
                        c.line(format!(
                            "headerParameters['Cookie'] = (headerParameters['Cookie'] ? headerParameters['Cookie'] + '; ' : '') + {} + '=' + apiKeyValue;",
                            ts_string(name)
                        ));
                    } else {
                        c.line(format!("{target}[{}] = apiKeyValue;", ts_string(name)));
                    }
                    c.dedent();
                    c.line("}");
                    c.dedent();
                    c.line("}");
                }
            }
        }
        c.blank();

        // form bodies
        let mut body_expr: Option<String> = None;
        if let Some(b) = body {
            match b.kind {
                BodyKind::Multipart | BodyKind::FormUrlEncoded => {
                    let ctor = if b.kind == BodyKind::Multipart {
                        "new FormData()"
                    } else {
                        "new URLSearchParams()"
                    };
                    c.line(format!("const formParams = {ctor};"));
                    for p in params {
                        let Slot::Form(f) = p.slot else { continue };
                        let src = rp(&p.name);
                        c.line(format!("if ({src} != null) {{"));
                        c.indent();
                        let multipart = b.kind == BodyKind::Multipart;
                        match &p.ty.kind {
                            TypeKind::Array(inner) => {
                                let v = form_value(self, inner, "element", multipart);
                                c.line(format!("{src}!.forEach((element) => {{"));
                                c.line(format!(
                                    "    formParams.append({}, {v});",
                                    ts_string(&f.name)
                                ));
                                c.line("});");
                            }
                            _ => {
                                let v = form_value(self, &p.ty, &format!("{src}!"), multipart);
                                c.line(format!("formParams.append({}, {v});", ts_string(&f.name)));
                            }
                        }
                        c.dedent();
                        c.line("}");
                    }
                    c.blank();
                    body_expr = Some("formParams".into());
                }
                BodyKind::Json => {
                    if let Some(p) = params.iter().find(|p| matches!(p.slot, Slot::Body)) {
                        let src = rp(&p.name);
                        body_expr = Some(if self.needs_conv(&p.ty) {
                            let conv = self.to_json(
                                &TypeRef::new(p.ty.kind.clone()),
                                &format!("{src}!"),
                                0,
                            );
                            if p.required && !p.ty.nullable {
                                conv
                            } else {
                                format!("{src} == null ? {src} : {conv}")
                            }
                        } else {
                            format!("{src} as any")
                        });
                    }
                }
                BodyKind::Binary | BodyKind::Text => {
                    if let Some(p) = params.iter().find(|p| matches!(p.slot, Slot::Body)) {
                        body_expr = Some(format!("{} as any", rp(&p.name)));
                    }
                }
            }
        }

        c.line(format!(
            "let urlPath = `{}`;",
            op.path.replace('`', "\\`").replace("${", "\\${")
        ));
        for p in params {
            let Slot::Param(raw) = p.slot else { continue };
            if raw.location != ParamLocation::Path {
                continue;
            }
            c.line(format!(
                "urlPath = urlPath.replace({}, encodeURIComponent(String({})));",
                ts_string(&format!("{{{}}}", raw.name)),
                rp(&p.name)
            ));
        }
        c.blank();
        c.line("return {");
        c.indent();
        c.line("path: urlPath,");
        c.line(format!("method: {},", ts_string(&op.method)));
        c.line("headers: headerParameters,");
        c.line("query: queryParameters,");
        if let Some(b) = body_expr {
            c.line(format!("body: {b},"));
        }
        c.dedent();
        c.line("};");
        c.dedent();
        c.line("}");
        c.blank();

        // ---- Raw
        let doc = |c: &mut Code| {
            c.line("/**");
            if let Some(d) = &op.description {
                c.line(format!(" * {}", comment_text(d)));
            }
            if let Some(s) = &op.summary {
                c.line(format!(" * {}", comment_text(s)));
            }
            if op.deprecated {
                c.line(" * @deprecated");
            }
            c.line(" */");
        };
        doc(c);
        let raw_sig = if has_params {
            format!("requestParameters: {iface}, ")
        } else {
            String::new()
        };
        let call_args = if has_params { "requestParameters" } else { "" };
        c.line(format!(
            "async {method}Raw({raw_sig}initOverrides?: RequestInit | runtime.InitOverrideFunction): Promise<runtime.ApiResponse<{ret}>> {{"
        ));
        c.indent();
        c.line(format!(
            "const requestOptions = await this.{method}RequestOpts({call_args});"
        ));
        c.line("const response = await this.request(requestOptions, initOverrides);");
        c.blank();
        match op.success.as_ref().map(|s| (s.kind, s.ty.as_ref())) {
            Some((ResponseKind::Json, Some(t))) if self.needs_conv(t) => {
                let conv = self.from_json(t, "jsonValue", 0);
                let body = if t.nullable {
                    format!("jsonValue == null ? jsonValue : {conv}")
                } else {
                    conv
                };
                c.line(format!(
                    "return new runtime.JSONApiResponse(response, (jsonValue) => {body});"
                ));
            }
            Some((ResponseKind::Json, _)) => {
                c.line(format!(
                    "return new runtime.JSONApiResponse<{ret}>(response);"
                ));
            }
            Some((ResponseKind::Binary, _)) => {
                c.line("return new runtime.BlobApiResponse(response);")
            }
            Some((ResponseKind::Text, _)) => {
                c.line("return new runtime.TextApiResponse(response);")
            }
            _ => c.line("return new runtime.VoidApiResponse(response);"),
        }
        c.dedent();
        c.line("}");
        c.blank();

        // ---- public
        doc(c);
        let pub_sig = if has_params {
            if all_optional {
                format!("requestParameters: {iface} = {{}}, ")
            } else {
                format!("requestParameters: {iface}, ")
            }
        } else {
            String::new()
        };
        c.line(format!(
            "async {method}({pub_sig}initOverrides?: RequestInit | runtime.InitOverrideFunction): Promise<{ret}> {{"
        ));
        let args = if has_params {
            "requestParameters, initOverrides"
        } else {
            "initOverrides"
        };
        if ret == "void" {
            c.line(format!("    await this.{method}Raw({args});"));
        } else {
            c.line(format!(
                "    const response = await this.{method}Raw({args});"
            ));
            c.line("    return await response.value();");
        }
        c.line("}");
    }

    fn readme(&self) -> String {
        let mut s = format!(
            "# {} — TypeScript (fetch) client\n\nGenerated by [openapi-generator-rs](https://github.com/louismarie/openapi-generator-rs) from OpenAPI document version `{}`.\n\n",
            self.ir.title, self.ir.version
        );
        s.push_str("```ts\nimport { Configuration } from './runtime';\n");
        if let Some((tag, _)) = self.ir.operations_by_tag().into_iter().next() {
            let class = api_class_name(&tag);
            s.push_str(&format!(
                "import {{ {class} }} from './apis/index';\n\nconst api = new {class}(new Configuration({{ basePath: '{}' }}));\n",
                self.ir.base_path
            ));
        }
        s.push_str("```\n\n## Models\n\n");
        for n in self.names.values() {
            s.push_str(&format!("- `{n}`\n"));
        }
        s
    }
}

fn ts_literal(v: &EnumLiteral) -> String {
    match v {
        EnumLiteral::Str(s) => ts_string(s),
        EnumLiteral::Int(i) => i.to_string(),
        EnumLiteral::Num(n) => n.clone(),
        EnumLiteral::Bool(b) => b.to_string(),
    }
}

fn query_value(t: &TypeRef, src: &str, collection_format: &str) -> String {
    match &t.kind {
        TypeKind::DateTime => format!("({src} as any).toISOString()"),
        TypeKind::Date => format!("({src} as any).toISOString().substring(0, 10)"),
        TypeKind::Array(_) if collection_format != "multi" => {
            format!(
                "{src}!.join(runtime.COLLECTION_FORMATS[{}])",
                ts_string(collection_format)
            )
        }
        _ => src.to_string(),
    }
}

fn form_value(ts: &Ts, t: &TypeRef, src: &str, multipart: bool) -> String {
    match &t.kind {
        TypeKind::Binary => {
            if multipart {
                format!("{src} as any")
            } else {
                format!("String({src})")
            }
        }
        TypeKind::DateTime => format!("{src}.toISOString()"),
        TypeKind::Date => format!("{src}.toISOString().substring(0, 10)"),
        TypeKind::Model(_) | TypeKind::Map(_) | TypeKind::FreeFormObject | TypeKind::Any => {
            let json = ts.to_json(&TypeRef::new(t.kind.clone()), src, 0);
            if multipart {
                format!("new Blob([JSON.stringify({json})], {{ type: \"application/json\" }})")
            } else {
                format!("JSON.stringify({json})")
            }
        }
        _ => format!("String({src})"),
    }
}

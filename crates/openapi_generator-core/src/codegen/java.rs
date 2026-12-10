//! `java` generator: clean Java 21 typed client using stdlib `java.net.http.HttpClient`,
//! Java 21 `record` models (with POJO fallback for very wide schemas), typed enums, sealed/wrapper
//! union models, and a zero-dependency pure-Java JSON codec (`JsonSupport`).
//!
//! Zero external runtime dependencies are required to compile (`javac`) or execute.

use super::{banner_lines, model_inline_enums, Code};
use crate::error::Result;
use crate::ir::*;
use crate::naming::{
    camel_case, comment_text, dedupe, dq_string, enum_member_screaming, pascal_case,
    screaming_snake_case, starts_with_digit,
};
use crate::{GeneratedSdk, GeneratorOptions};
use std::collections::{BTreeMap, BTreeSet};

const JAVA_KEYWORDS: &[&str] = &[
    "abstract",
    "assert",
    "boolean",
    "break",
    "byte",
    "case",
    "catch",
    "char",
    "class",
    "const",
    "continue",
    "default",
    "do",
    "double",
    "else",
    "enum",
    "extends",
    "false",
    "final",
    "finally",
    "float",
    "for",
    "goto",
    "if",
    "implements",
    "import",
    "instanceof",
    "int",
    "interface",
    "long",
    "native",
    "new",
    "null",
    "package",
    "permits",
    "private",
    "protected",
    "public",
    "record",
    "return",
    "sealed",
    "short",
    "static",
    "strictfp",
    "super",
    "switch",
    "synchronized",
    "this",
    "throw",
    "throws",
    "transient",
    "true",
    "try",
    "var",
    "void",
    "volatile",
    "while",
    "yield",
    "_",
];

/// Names disallowed as Java `record` component names (collide with `java.lang.Object` or our
/// generated instance helpers).
const JAVA_RECORD_FORBIDDEN: &[&str] = &[
    "clone",
    "equals",
    "finalize",
    "getClass",
    "hashCode",
    "notify",
    "notifyAll",
    "toJson",
    "toString",
    "wait",
];

const JAVA_MODEL_CONFLICTS: &[&str] = &[
    "ApiClient",
    "ApiException",
    "ApiResponse",
    "Boolean",
    "Byte",
    "Character",
    "Class",
    "Double",
    "Enum",
    "Exception",
    "Float",
    "IllegalArgumentException",
    "Integer",
    "JsonSupport",
    "List",
    "LocalDate",
    "Long",
    "Map",
    "Math",
    "Number",
    "Object",
    "OffsetDateTime",
    "Override",
    "Record",
    "RuntimeException",
    "Set",
    "Short",
    "String",
    "System",
    "Throwable",
    "UUID",
    "Void",
    "BigDecimal",
];

pub fn generate(ir: &Ir, opts: &GeneratorOptions) -> Result<GeneratedSdk> {
    let base_pkg = resolve_package(opts);
    let model_pkg = format!("{base_pkg}.model");
    let api_pkg = format!("{base_pkg}.api");
    let pkg_dir = format!("src/main/java/{}", base_pkg.replace('.', "/"));

    let ctx = JavaCtx::new(ir, &base_pkg, &model_pkg, &api_pkg);
    let mut files = BTreeMap::new();

    files.insert("pom.xml".to_string(), pom_xml(ir, &base_pkg));
    files.insert("README.md".to_string(), readme_file(ir, &base_pkg, &ctx));
    files.insert(
        format!("{pkg_dir}/ApiException.java"),
        api_exception_java(&ctx),
    );
    files.insert(
        format!("{pkg_dir}/ApiResponse.java"),
        api_response_java(&ctx),
    );
    files.insert(
        format!("{pkg_dir}/JsonSupport.java"),
        json_support_java(&ctx),
    );
    files.insert(
        format!("{pkg_dir}/ApiClient.java"),
        api_client_java(&ctx, ir),
    );

    for (ir_name, model) in &ir.models {
        let jname = ctx.model_name(ir_name);
        let content = ctx.model_file(&jname, model);
        files.insert(format!("{pkg_dir}/model/{jname}.java"), content);
    }

    let groups = ir.operations_by_tag();
    let mut used_api_classes: BTreeSet<String> = ctx.names.values().cloned().collect();
    let mut api_names: BTreeMap<String, String> = BTreeMap::new();
    for tag in groups.keys() {
        let cls = dedupe(&api_class_name(tag), &mut used_api_classes);
        api_names.insert(tag.clone(), cls);
    }
    let api_enum_owners = ctx.api_enum_owners(&groups, &api_names);

    let mut operations = BTreeMap::new();
    for (tag, ops) in &groups {
        let class_name = api_names
            .get(tag)
            .cloned()
            .unwrap_or_else(|| "DefaultApi".to_string());
        let (content, methods) = ctx.api_file(&class_name, ops, &api_enum_owners);
        for (op_id, m) in methods {
            operations.insert(op_id, m);
        }
        files.insert(format!("{pkg_dir}/api/{class_name}.java"), content);
    }

    Ok(GeneratedSdk {
        target: "java".to_string(),
        files,
        models: ctx.names.clone(),
        operations,
        warnings: Vec::new(),
    })
}

pub(crate) fn resolve_package_with_default(opts: &GeneratorOptions, default_pkg: &str) -> String {
    let raw = opts
        .package_name
        .as_deref()
        .or_else(|| opts.get("invokerPackage"))
        .or_else(|| opts.get("packageName"))
        .unwrap_or(default_pkg);
    let parts: Vec<String> = raw
        .split('.')
        .filter(|s| !s.is_empty())
        .map(|seg| {
            let mut clean: String = seg
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || c == '_' {
                        c.to_ascii_lowercase()
                    } else {
                        '_'
                    }
                })
                .collect();
            if clean.is_empty()
                || starts_with_digit(&clean)
                || JAVA_KEYWORDS.contains(&clean.as_str())
            {
                clean = format!("pkg_{clean}");
            }
            clean
        })
        .collect();
    if parts.is_empty() {
        default_pkg.to_string()
    } else {
        parts.join(".")
    }
}

fn resolve_package(opts: &GeneratorOptions) -> String {
    resolve_package_with_default(opts, "org.openapitools.client")
}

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

fn java_model_symbol(ir_name: &str) -> String {
    let mut name = pascal_case(ir_name);
    if name.is_empty() {
        name = "Model".to_string();
    }
    if starts_with_digit(&name)
        || JAVA_KEYWORDS.contains(&name.as_str())
        || JAVA_MODEL_CONFLICTS.contains(&name.as_str())
    {
        name = format!("Model{name}");
    }
    name
}

pub(crate) fn java_ident(raw: &str) -> String {
    let mut name = camel_case(raw);
    if name.is_empty() {
        name = "value".to_string();
    }
    if starts_with_digit(&name) {
        name = format!("_{name}");
    } else if JAVA_KEYWORDS.contains(&name.as_str())
        || JAVA_RECORD_FORBIDDEN.contains(&name.as_str())
    {
        name = format!("{name}_");
    }
    name
}

pub(crate) fn java_method_name(operation_id: &str) -> String {
    let mut name = camel_case(operation_id);
    if name.is_empty() {
        name = "callOperation".to_string();
    }
    if starts_with_digit(&name) {
        name = format!("call{name}");
    } else if JAVA_KEYWORDS.contains(&name.as_str())
        || JAVA_RECORD_FORBIDDEN.contains(&name.as_str())
        || matches!(name.as_str(), "getApiClient" | "setApiClient")
    {
        name = format!("{name}_");
    }
    name
}

fn java_const_name(raw: &str) -> String {
    let s = screaming_snake_case(raw);
    if s.is_empty() {
        "EMPTY".to_string()
    } else if starts_with_digit(&s) || JAVA_KEYWORDS.contains(&s.as_str()) {
        format!("VALUE_{s}")
    } else {
        s
    }
}

fn java_enum_variant(lit: &EnumLiteral, used: &mut BTreeSet<String>) -> String {
    let base = enum_member_screaming(&lit.as_text(), lit.is_numeric());
    let safe = if JAVA_KEYWORDS.contains(&base.as_str())
        || JAVA_KEYWORDS.contains(&base.to_ascii_lowercase().as_str())
        || starts_with_digit(&base)
    {
        format!("VALUE_{base}")
    } else {
        base
    };
    dedupe(&safe, used)
}

fn java_inline_enum_type(name: &str) -> String {
    let mut p = pascal_case(name);
    if p.is_empty() {
        p = "InlineEnum".to_string();
    }
    if starts_with_digit(&p)
        || JAVA_KEYWORDS.contains(&p.as_str())
        || JAVA_MODEL_CONFLICTS.contains(&p.as_str())
    {
        p = format!("Enum{p}");
    }
    p
}

pub(crate) struct JavaCtx<'a> {
    pub(crate) ir: &'a Ir,
    pub(crate) base_pkg: String,
    pub(crate) model_pkg: String,
    pub(crate) api_pkg: String,
    pub(crate) names: BTreeMap<String, String>,
    /// inline enum ir name -> (owner java model class name, sanitized nested enum name, InlineEnum)
    pub(crate) enum_owner: BTreeMap<String, (String, String, InlineEnum)>,
}

impl<'a> JavaCtx<'a> {
    pub(crate) fn new(ir: &'a Ir, base_pkg: &str, model_pkg: &str, api_pkg: &str) -> Self {
        let mut used = BTreeSet::new();
        let mut names = BTreeMap::new();
        for k in ir.models.keys() {
            let sym = dedupe(&java_model_symbol(k), &mut used);
            names.insert(k.clone(), sym);
        }
        let mut per_owner_used: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut enum_owner = BTreeMap::new();
        for (ename, (owner_ir, def)) in model_inline_enums(ir) {
            let owner_java = names.get(&owner_ir).cloned().unwrap_or(owner_ir);
            let used_set = per_owner_used.entry(owner_java.clone()).or_default();
            used_set.insert(owner_java.clone());
            let mut nested = java_inline_enum_type(&ename);
            if nested == owner_java {
                nested = format!("{nested}Enum");
            }
            let nested = dedupe(&nested, used_set);
            enum_owner.insert(ename, (owner_java, nested, def));
        }
        Self {
            ir,
            base_pkg: base_pkg.to_string(),
            model_pkg: model_pkg.to_string(),
            api_pkg: api_pkg.to_string(),
            names,
            enum_owner,
        }
    }

    pub(crate) fn model_name(&self, ir_name: &str) -> String {
        self.names
            .get(ir_name)
            .cloned()
            .unwrap_or_else(|| java_model_symbol(ir_name))
    }

    pub(crate) fn header(&self, c: &mut Code) {
        c.line("/*");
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

    pub(crate) fn api_enum_owners(
        &self,
        groups: &BTreeMap<String, Vec<&Operation>>,
        api_names: &BTreeMap<String, String>,
    ) -> BTreeMap<String, (String, String, InlineEnum)> {
        let mut out: BTreeMap<String, (String, String, InlineEnum)> = BTreeMap::new();
        let mut per_api_used: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for (tag, ops) in groups {
            let class_name = api_names.get(tag).cloned().unwrap_or_default();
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
                    if self.enum_owner.contains_key(&e.name) || out.contains_key(&e.name) {
                        continue;
                    }
                    let used_set = per_api_used.entry(class_name.clone()).or_default();
                    used_set.insert(class_name.clone());
                    let mut nested = java_inline_enum_type(&e.name);
                    if nested == class_name {
                        nested = format!("{nested}Enum");
                    }
                    let nested = dedupe(&nested, used_set);
                    out.insert(e.name.clone(), (class_name.clone(), nested, e.clone()));
                }
            }
        }
        out
    }

    /// Java type string in `model` or `api` context.
    pub(crate) fn java_type(
        &self,
        t: &TypeRef,
        in_api: bool,
        api_enum_owners: Option<&BTreeMap<String, (String, String, InlineEnum)>>,
    ) -> String {
        match &t.kind {
            TypeKind::String => "String".to_string(),
            TypeKind::Integer => "Integer".to_string(),
            TypeKind::Long => "Long".to_string(),
            TypeKind::Float => "Float".to_string(),
            TypeKind::Double | TypeKind::Number => "Double".to_string(),
            TypeKind::Boolean => "Boolean".to_string(),
            TypeKind::Date => "java.time.LocalDate".to_string(),
            TypeKind::DateTime => "java.time.OffsetDateTime".to_string(),
            TypeKind::Uuid => "java.util.UUID".to_string(),
            TypeKind::Decimal => "java.math.BigDecimal".to_string(),
            TypeKind::Binary => "byte[]".to_string(),
            TypeKind::Any => "Object".to_string(),
            TypeKind::FreeFormObject => "java.util.Map<String, Object>".to_string(),
            TypeKind::Array(inner) => format!(
                "java.util.List<{}>",
                self.java_type(inner, in_api, api_enum_owners)
            ),
            TypeKind::Tuple(_) => "java.util.List<Object>".to_string(),
            TypeKind::Map(inner) => format!(
                "java.util.Map<String, {}>",
                self.java_type(inner, in_api, api_enum_owners)
            ),
            TypeKind::Model(m) => {
                let sym = self.model_name(m);
                if in_api {
                    format!("{}.{sym}", self.model_pkg)
                } else {
                    sym
                }
            }
            TypeKind::Enum(e) => {
                if let Some((owner, nested, _)) = self.enum_owner.get(&e.name) {
                    if in_api {
                        format!("{}.{owner}.{nested}", self.model_pkg)
                    } else {
                        format!("{owner}.{nested}")
                    }
                } else if let Some(map) = api_enum_owners {
                    if let Some((owner, nested, _)) = map.get(&e.name) {
                        format!("{owner}.{nested}")
                    } else {
                        "String".to_string()
                    }
                } else {
                    "String".to_string()
                }
            }
            TypeKind::Const(lit) => match lit {
                EnumLiteral::Str(_) => "String".to_string(),
                EnumLiteral::Int(_) => "Long".to_string(),
                EnumLiteral::Num(_) => "Double".to_string(),
                EnumLiteral::Bool(_) => "Boolean".to_string(),
            },
        }
    }

    pub(crate) fn decode_json_expr(
        &self,
        t: &TypeRef,
        expr: &str,
        in_api: bool,
        api_enum_owners: Option<&BTreeMap<String, (String, String, InlineEnum)>>,
        depth: usize,
    ) -> String {
        let js = format!("{}.JsonSupport", self.base_pkg);
        let item_var = format!("item{depth}");
        match &t.kind {
            TypeKind::String => format!("{js}.asString({expr})"),
            TypeKind::Integer => format!("{js}.asInteger({expr})"),
            TypeKind::Long => format!("{js}.asLong({expr})"),
            TypeKind::Float => format!("{js}.asFloat({expr})"),
            TypeKind::Double | TypeKind::Number => format!("{js}.asDouble({expr})"),
            TypeKind::Boolean => format!("{js}.asBoolean({expr})"),
            TypeKind::Date => format!("{js}.asLocalDate({expr})"),
            TypeKind::DateTime => format!("{js}.asOffsetDateTime({expr})"),
            TypeKind::Uuid => format!("{js}.asUuid({expr})"),
            TypeKind::Decimal => format!("{js}.asBigDecimal({expr})"),
            TypeKind::Binary => format!("{js}.asBytes({expr})"),
            TypeKind::Any => expr.to_string(),
            TypeKind::FreeFormObject => format!("{js}.asMap({expr})"),
            TypeKind::Model(m) => {
                let ty = if in_api {
                    format!("{}.{}", self.model_pkg, self.model_name(m))
                } else {
                    self.model_name(m)
                };
                format!("{ty}.fromJson({expr})")
            }
            TypeKind::Enum(e) => {
                if let Some((owner, nested, _)) = self.enum_owner.get(&e.name) {
                    let ty = if in_api {
                        format!("{}.{owner}.{nested}", self.model_pkg)
                    } else {
                        format!("{owner}.{nested}")
                    };
                    format!("{ty}.fromValue({expr})")
                } else if let Some(map) = api_enum_owners {
                    if let Some((owner, nested, _)) = map.get(&e.name) {
                        format!("{owner}.{nested}.fromValue({expr})")
                    } else {
                        format!("{js}.asString({expr})")
                    }
                } else {
                    format!("{js}.asString({expr})")
                }
            }
            TypeKind::Array(inner) => {
                let inner_conv =
                    self.decode_json_expr(inner, &item_var, in_api, api_enum_owners, depth + 1);
                format!("{js}.asTypedList({expr}, {item_var} -> {inner_conv})")
            }
            TypeKind::Tuple(_) => format!("{js}.asTypedList({expr}, {item_var} -> {item_var})"),
            TypeKind::Map(inner) => {
                let inner_conv =
                    self.decode_json_expr(inner, &item_var, in_api, api_enum_owners, depth + 1);
                format!("{js}.asTypedMap({expr}, {item_var} -> {inner_conv})")
            }
            TypeKind::Const(lit) => match lit {
                EnumLiteral::Str(_) => format!("{js}.asString({expr})"),
                EnumLiteral::Int(_) => format!("{js}.asLong({expr})"),
                EnumLiteral::Num(_) => format!("{js}.asDouble({expr})"),
                EnumLiteral::Bool(_) => format!("{js}.asBoolean({expr})"),
            },
        }
    }

    pub(crate) fn model_file(&self, jname: &str, model: &Model) -> String {
        let mut c = Code::new("    ");
        self.header(&mut c);
        c.line(format!("package {};", self.model_pkg));
        c.blank();
        c.line(format!("import {}.JsonSupport;", self.base_pkg));
        c.blank();

        if let Some(d) = &model.description {
            c.line("/**");
            c.line(format!(" * {}", comment_text(d)));
            c.line(" */");
        }
        if model.deprecated {
            c.line("@Deprecated");
        }

        // Owned inline enums for this model
        let own_enums: Vec<(String, InlineEnum)> = self
            .enum_owner
            .values()
            .filter(|(owner, _, _)| owner == jname)
            .map(|(_, nested, def)| (nested.clone(), def.clone()))
            .collect();

        match &model.kind {
            ModelKind::Enum(e) => {
                self.emit_enum(&mut c, jname, e);
            }
            ModelKind::Object(o) => {
                self.emit_object(&mut c, jname, o, &own_enums);
            }
            ModelKind::Union(u) => {
                self.emit_union(&mut c, jname, u, &own_enums);
            }
        }
        c.finish()
    }

    pub(crate) fn emit_enum(&self, c: &mut Code, name: &str, e: &EnumModel) {
        let (val_type, cast_expr) = match e.base {
            EnumBase::String => ("String", "JsonSupport.asString(raw)"),
            EnumBase::Integer => ("Integer", "JsonSupport.asInteger(raw)"),
            EnumBase::Number => ("Double", "JsonSupport.asDouble(raw)"),
            EnumBase::Boolean => ("Boolean", "JsonSupport.asBoolean(raw)"),
        };
        c.line(format!("public enum {name} {{"));
        c.indent();

        let mut used = BTreeSet::new();
        if e.values.is_empty() {
            let default_lit = match e.base {
                EnumBase::String => "\"\"".to_string(),
                EnumBase::Integer => "0".to_string(),
                EnumBase::Number => "0.0".to_string(),
                EnumBase::Boolean => "false".to_string(),
            };
            c.line(format!("UNKNOWN({default_lit});"));
        } else {
            for (idx, v) in e.values.iter().enumerate() {
                let vname = java_enum_variant(v, &mut used);
                let lit = java_enum_literal(e.base, v);
                let sep = if idx + 1 == e.values.len() { ";" } else { "," };
                c.line(format!("{vname}({lit}){sep}"));
            }
        }
        c.blank();
        c.line(format!("private final {val_type} value;"));
        c.blank();
        c.line(format!("{name}({val_type} value) {{"));
        c.indent();
        c.line("this.value = value;");
        c.dedent();
        c.line("}");
        c.blank();
        c.line(format!("public {val_type} getValue() {{"));
        c.indent();
        c.line("return this.value;");
        c.dedent();
        c.line("}");
        c.blank();
        c.line("public Object toJson() {");
        c.indent();
        c.line("return this.value;");
        c.dedent();
        c.line("}");
        c.blank();
        c.line("@Override");
        c.line("public String toString() {");
        c.indent();
        c.line("return String.valueOf(this.value);");
        c.dedent();
        c.line("}");
        c.blank();
        c.line(format!("public static {name} fromValue(Object raw) {{"));
        c.indent();
        c.line("if (raw == null) {");
        c.line("    return null;");
        c.line("}");
        c.line(format!("if (raw instanceof {name} existing) {{"));
        c.line("    return existing;");
        c.line("}");
        c.line(format!("{val_type} target = {cast_expr};"));
        c.line("if (target != null) {");
        c.indent();
        c.line(format!("for ({name} item : {name}.values()) {{"));
        c.indent();
        c.line("if (java.util.Objects.equals(item.value, target)) {");
        c.line("    return item;");
        c.line("}");
        c.dedent();
        c.line("}");
        c.dedent();
        c.line("}");
        c.line("String text = String.valueOf(raw);");
        c.line(format!("for ({name} item : {name}.values()) {{"));
        c.indent();
        c.line(
            "if (String.valueOf(item.value).equals(text) || item.name().equalsIgnoreCase(text)) {",
        );
        c.line("    return item;");
        c.line("}");
        c.dedent();
        c.line("}");
        c.line(format!(
            "throw new IllegalArgumentException(\"Unexpected value '\" + raw + \"' for {name}\");"
        ));
        c.dedent();
        c.line("}");
        c.blank();
        c.line(format!("public static {name} fromJson(Object raw) {{"));
        c.line("    return fromValue(raw);");
        c.line("}");
        c.dedent();
        c.line("}");
    }

    fn emit_object(
        &self,
        c: &mut Code,
        jname: &str,
        o: &ObjectModel,
        own_enums: &[(String, InlineEnum)],
    ) {
        let mut used_fields = BTreeSet::new();
        let mut fields: Vec<(String, String, &Property)> = Vec::new();
        for p in &o.properties {
            let fname = dedupe(&java_ident(&p.name), &mut used_fields);
            let ftype = self.java_type(&p.ty, false, None);
            fields.push((fname, ftype, p));
        }
        let addl_field: Option<(String, String, &TypeRef)> =
            o.additional_properties.as_ref().map(|ap| {
                let fname = dedupe("additionalProperties", &mut used_fields);
                let ftype = format!("java.util.Map<String, {}>", self.java_type(ap, false, None));
                (fname, ftype, ap)
            });

        let total_components = fields.len() + usize::from(addl_field.is_some());
        // JVM record canonical constructor limit is 255 parameter slots; stay safely below.
        let use_record = total_components <= 120;

        if use_record {
            if total_components == 0 {
                c.line(format!("public record {jname}() {{"));
            } else {
                c.line(format!("public record {jname}("));
                c.indent();
                for (idx, (fname, ftype, _)) in fields.iter().enumerate() {
                    let is_last = idx + 1 == fields.len() && addl_field.is_none();
                    let comma = if is_last { "" } else { "," };
                    c.line(format!("{ftype} {fname}{comma}"));
                }
                if let Some((ref afname, ref aftype, _)) = addl_field {
                    c.line(format!("{aftype} {afname}"));
                }
                c.dedent();
                c.line(") {");
            }
            c.indent();
        } else {
            c.line(format!("public final class {jname} {{"));
            c.indent();
            for (fname, ftype, _) in &fields {
                c.line(format!("private final {ftype} {fname};"));
            }
            if let Some((ref afname, ref aftype, _)) = addl_field {
                c.line(format!("private final {aftype} {afname};"));
            }
            c.blank();
            c.line(format!(
                "private {jname}(java.util.Map<String, Object> map) {{"
            ));
            c.indent();
            for (fname, _, p) in &fields {
                let expr = self.decode_json_expr(
                    &p.ty,
                    &format!("map.get({})", dq_string(&p.name)),
                    false,
                    None,
                    0,
                );
                c.line(format!("this.{fname} = {expr};"));
            }
            if let Some((ref afname, _, ap)) = addl_field {
                let conv = self.decode_json_expr(ap, "entry.getValue()", false, None, 1);
                c.line(format!(
                    "java.util.Map<String, {}> extra = new java.util.LinkedHashMap<>();",
                    self.java_type(ap, false, None)
                ));
                c.line("for (java.util.Map.Entry<String, Object> entry : map.entrySet()) {");
                c.indent();
                c.line("if (!KNOWN_PROPERTIES.contains(entry.getKey())) {");
                c.line(format!("    extra.put(entry.getKey(), {conv});"));
                c.line("}");
                c.dedent();
                c.line("}");
                c.line(format!("this.{afname} = extra;"));
            }
            c.dedent();
            c.line("}");
            c.blank();
            for (fname, ftype, _) in &fields {
                c.line(format!(
                    "public {ftype} {fname}() {{ return this.{fname}; }}"
                ));
            }
            if let Some((ref afname, ref aftype, _)) = addl_field {
                c.line(format!(
                    "public {aftype} {afname}() {{ return this.{afname}; }}"
                ));
            }
            c.blank();
        }

        // Emit SERIALIZED_NAME_* constants (upstream parity)
        let mut used_consts = BTreeSet::new();
        used_consts.insert("KNOWN_PROPERTIES".to_string());
        for (_, _, p) in &fields {
            let cname = dedupe(
                &format!("SERIALIZED_NAME_{}", java_const_name(&p.name)),
                &mut used_consts,
            );
            c.line(format!(
                "public static final String {cname} = {};",
                dq_string(&p.name)
            ));
        }

        if addl_field.is_some() {
            let known: Vec<String> = fields.iter().map(|(_, _, p)| dq_string(&p.name)).collect();
            c.line(format!(
                "private static final java.util.Set<String> KNOWN_PROPERTIES = java.util.Set.of({});",
                known.join(", ")
            ));
        }
        c.blank();

        // toJson()
        c.line("public java.util.Map<String, Object> toJson() {");
        c.indent();
        c.line("java.util.Map<String, Object> out = new java.util.LinkedHashMap<>();");
        for (fname, _, p) in &fields {
            let wire = dq_string(&p.name);
            if p.required && !p.ty.nullable {
                c.line(format!(
                    "out.put({wire}, JsonSupport.toJsonValue(this.{fname}));"
                ));
            } else {
                c.line(format!("if (this.{fname} != null) {{"));
                c.line(format!(
                    "    out.put({wire}, JsonSupport.toJsonValue(this.{fname}));"
                ));
                c.line("}");
            }
        }
        if let Some((ref afname, _, _)) = addl_field {
            c.line(format!("if (this.{afname} != null) {{"));
            c.indent();
            c.line(format!(
                "for (java.util.Map.Entry<String, ?> entry : this.{afname}.entrySet()) {{"
            ));
            c.line("    if (!KNOWN_PROPERTIES.contains(entry.getKey())) {");
            c.line("        out.put(entry.getKey(), JsonSupport.toJsonValue(entry.getValue()));");
            c.line("    }");
            c.line("}");
            c.dedent();
            c.line("}");
        }
        c.line("return out;");
        c.dedent();
        c.line("}");
        c.blank();

        // fromJson(Object raw)
        c.line(format!("public static {jname} fromJson(Object raw) {{"));
        c.indent();
        c.line("if (raw == null) {");
        c.line("    return null;");
        c.line("}");
        c.line(format!("if (raw instanceof {jname} existing) {{"));
        c.line("    return existing;");
        c.line("}");
        c.line("java.util.Map<String, Object> map = JsonSupport.asMap(raw);");
        c.line("if (map == null) {");
        c.line("    return null;");
        c.line("}");
        if use_record {
            if let Some((ref afname, _, ap)) = addl_field {
                let conv = self.decode_json_expr(ap, "entry.getValue()", false, None, 1);
                c.line(format!(
                    "java.util.Map<String, {}> {afname} = new java.util.LinkedHashMap<>();",
                    self.java_type(ap, false, None)
                ));
                c.line("for (java.util.Map.Entry<String, Object> entry : map.entrySet()) {");
                c.indent();
                c.line("if (!KNOWN_PROPERTIES.contains(entry.getKey())) {");
                c.line(format!("    {afname}.put(entry.getKey(), {conv});"));
                c.line("}");
                c.dedent();
                c.line("}");
            }
            if total_components == 0 {
                c.line(format!("return new {jname}();"));
            } else {
                c.line(format!("return new {jname}("));
                c.indent();
                for (idx, (_, _, p)) in fields.iter().enumerate() {
                    let expr = self.decode_json_expr(
                        &p.ty,
                        &format!("map.get({})", dq_string(&p.name)),
                        false,
                        None,
                        0,
                    );
                    let is_last = idx + 1 == fields.len() && addl_field.is_none();
                    let comma = if is_last { "" } else { "," };
                    c.line(format!("{expr}{comma}"));
                }
                if let Some((ref afname, _, _)) = addl_field {
                    c.line(afname.clone());
                }
                c.dedent();
                c.line(");");
            }
        } else {
            c.line(format!("return new {jname}(map);"));
        }
        c.dedent();
        c.line("}");

        for (ename, def) in own_enums {
            c.blank();
            self.emit_enum(c, ename, &def.values);
        }

        c.dedent();
        c.line("}");
    }

    fn emit_union(
        &self,
        c: &mut Code,
        jname: &str,
        u: &UnionModel,
        own_enums: &[(String, InlineEnum)],
    ) {
        c.line(format!("public record {jname}(Object value) {{"));
        c.indent();

        // Factory + accessor helpers for each distinct model variant
        let mut used_methods = BTreeSet::new();
        used_methods.insert("value".to_string());
        used_methods.insert("toJson".to_string());
        used_methods.insert("fromJson".to_string());

        let mut model_variants: Vec<String> = Vec::new();
        for v in &u.variants {
            if let TypeKind::Model(m) = &v.kind {
                let m_sym = self.model_name(m);
                if !model_variants.contains(&m_sym) {
                    model_variants.push(m_sym);
                }
            }
        }
        for m_sym in &model_variants {
            let of_m = dedupe(&format!("of{m_sym}"), &mut used_methods);
            let is_m = dedupe(&format!("is{m_sym}"), &mut used_methods);
            let as_m = dedupe(&format!("as{m_sym}"), &mut used_methods);
            c.line(format!(
                "public static {jname} {of_m}({m_sym} v) {{ return new {jname}(v); }}"
            ));
            c.line(format!(
                "public boolean {is_m}() {{ return this.value instanceof {m_sym}; }}"
            ));
            c.line(format!(
                "public {m_sym} {as_m}() {{ return this.value instanceof {m_sym} v ? v : null; }}"
            ));
        }
        c.blank();

        c.line("public Object toJson() {");
        c.indent();
        c.line("return JsonSupport.toJsonValue(this.value);");
        c.dedent();
        c.line("}");
        c.blank();

        c.line(format!("public static {jname} fromJson(Object raw) {{"));
        c.indent();
        c.line("if (raw == null) {");
        c.line("    return null;");
        c.line("}");
        c.line(format!("if (raw instanceof {jname} existing) {{"));
        c.line("    return existing;");
        c.line("}");
        if let Some(d) = &u.discriminator {
            c.line("java.util.Map<String, Object> map = JsonSupport.asMap(raw);");
            c.line("if (map != null) {");
            c.indent();
            c.line(format!(
                "String disc = JsonSupport.asString(map.get({}));",
                dq_string(&d.property)
            ));
            c.line("if (disc != null) {");
            c.indent();
            c.line("switch (disc) {");
            c.indent();
            let mut seen_disc = BTreeSet::new();
            for (val, target_model) in &d.mapping {
                if !seen_disc.insert(val.clone()) {
                    continue;
                }
                let m_sym = self.model_name(target_model);
                c.line(format!(
                    "case {} -> {{ return new {jname}({m_sym}.fromJson(raw)); }}",
                    dq_string(val)
                ));
            }
            c.line("default -> {}");
            c.dedent();
            c.line("}");
            c.dedent();
            c.line("}");
            c.dedent();
            c.line("}");
        }
        c.line(format!("return new {jname}(raw);"));
        c.dedent();
        c.line("}");

        for (ename, def) in own_enums {
            c.blank();
            self.emit_enum(c, ename, &def.values);
        }

        c.dedent();
        c.line("}");
    }

    fn api_file(
        &self,
        class_name: &str,
        ops: &[&Operation],
        api_enum_owners: &BTreeMap<String, (String, String, InlineEnum)>,
    ) -> (String, Vec<(String, String)>) {
        let mut c = Code::new("    ");
        self.header(&mut c);
        c.line(format!("package {};", self.api_pkg));
        c.blank();
        c.line(format!("import {}.ApiClient;", self.base_pkg));
        c.line(format!("import {}.ApiException;", self.base_pkg));
        c.line(format!("import {}.ApiResponse;", self.base_pkg));
        c.line(format!("import {}.JsonSupport;", self.base_pkg));
        c.blank();

        c.line(format!("public class {class_name} {{"));
        c.indent();
        c.line("private ApiClient apiClient;");
        c.blank();
        c.line(format!("public {class_name}() {{"));
        c.line("    this(new ApiClient());");
        c.line("}");
        c.blank();
        c.line(format!("public {class_name}(ApiClient apiClient) {{"));
        c.line("    this.apiClient = apiClient;");
        c.line("}");
        c.blank();
        c.line("public ApiClient getApiClient() {");
        c.line("    return this.apiClient;");
        c.line("}");
        c.blank();
        c.line("public void setApiClient(ApiClient apiClient) {");
        c.line("    this.apiClient = apiClient;");
        c.line("}");

        let mut used_methods = BTreeSet::new();
        let mut methods = Vec::new();
        for op in ops {
            let mname = dedupe(&java_method_name(&op.operation_id), &mut used_methods);
            c.blank();
            self.emit_operation(&mut c, op, &mname, api_enum_owners);
            methods.push((op.operation_id.clone(), mname));
        }

        // Owned API-level inline enums
        for (owner, nested, def) in api_enum_owners.values() {
            if owner == class_name {
                c.blank();
                self.emit_enum(&mut c, nested, &def.values);
            }
        }

        c.dedent();
        c.line("}");
        (c.finish(), methods)
    }

    fn emit_operation(
        &self,
        c: &mut Code,
        op: &Operation,
        mname: &str,
        api_enum_owners: &BTreeMap<String, (String, String, InlineEnum)>,
    ) {
        let mut used_params = BTreeSet::new();
        used_params.insert("localVarPath".to_string());
        used_params.insert("localVarQueryParams".to_string());
        used_params.insert("localVarHeaderParams".to_string());
        used_params.insert("localVarCookieParams".to_string());
        used_params.insert("localVarBody".to_string());
        used_params.insert("localVarContentType".to_string());
        used_params.insert("localVarAuthNames".to_string());
        used_params.insert("localVarForm".to_string());
        used_params.insert("localVarResponse".to_string());
        used_params.insert("rawBody".to_string());
        used_params.insert("parsed".to_string());

        struct JParam<'a> {
            name: String,
            jtype: String,
            required: bool,
            slot: JSlot<'a>,
        }
        enum JSlot<'a> {
            Param(&'a Parameter),
            Body,
            Form(&'a FormField),
        }

        let mut jparams: Vec<JParam> = Vec::new();
        for p in &op.params {
            let pname = dedupe(&java_ident(&p.name), &mut used_params);
            let jtype = self.java_type(&p.ty, true, Some(api_enum_owners));
            jparams.push(JParam {
                name: pname,
                jtype,
                required: p.required,
                slot: JSlot::Param(p),
            });
        }
        if let Some(b) = &op.body {
            match b.kind {
                BodyKind::Multipart | BodyKind::FormUrlEncoded => {
                    for f in &b.form_fields {
                        let pname = dedupe(&java_ident(&f.name), &mut used_params);
                        let jtype = self.java_type(&f.ty, true, Some(api_enum_owners));
                        jparams.push(JParam {
                            name: pname,
                            jtype,
                            required: f.required,
                            slot: JSlot::Form(f),
                        });
                    }
                }
                _ => {
                    let pname = dedupe(&java_ident(&b.param_name), &mut used_params);
                    let ty = b.ty.clone().unwrap_or_else(TypeRef::any);
                    let jtype = self.java_type(&ty, true, Some(api_enum_owners));
                    jparams.push(JParam {
                        name: pname,
                        jtype,
                        required: b.required,
                        slot: JSlot::Body,
                    });
                }
            }
        }

        let ret_type = match &op.success {
            Some(s) => match s.kind {
                ResponseKind::Json => {
                    s.ty.as_ref()
                        .map(|t| self.java_type(t, true, Some(api_enum_owners)))
                        .unwrap_or_else(|| "Object".to_string())
                }
                ResponseKind::Binary => "byte[]".to_string(),
                ResponseKind::Text => "String".to_string(),
                ResponseKind::Empty => "void".to_string(),
            },
            None => "void".to_string(),
        };

        let sig_args: Vec<String> = jparams
            .iter()
            .map(|p| format!("{} {}", p.jtype, p.name))
            .collect();

        c.line("/**");
        if let Some(s) = &op.summary {
            c.line(format!(" * {}", comment_text(s)));
        }
        if let Some(d) = &op.description {
            c.line(format!(" * {}", comment_text(d)));
        }
        c.line(" */");
        if op.deprecated {
            c.line("@Deprecated");
        }
        c.line(format!(
            "public {ret_type} {mname}({}) throws ApiException {{",
            sig_args.join(", ")
        ));
        c.indent();

        // Required checks
        for p in &jparams {
            if p.required {
                c.line(format!("if ({} == null) {{", p.name));
                c.line(format!(
                    "    throw new ApiException(400, {});",
                    dq_string(&format!(
                        "Missing required parameter '{}' when calling {}",
                        p.name, mname
                    ))
                ));
                c.line("}");
            }
        }

        c.line(format!("String localVarPath = {};", dq_string(&op.path)));
        for p in &jparams {
            if let JSlot::Param(raw) = p.slot {
                if raw.location == ParamLocation::Path {
                    c.line(format!(
                        "localVarPath = localVarPath.replace({}, ApiClient.urlEncode(ApiClient.paramToString({})));",
                        dq_string(&format!("{{{}}}", raw.name)),
                        p.name
                    ));
                }
            }
        }

        c.line("java.util.Map<String, java.util.List<String>> localVarQueryParams = new java.util.LinkedHashMap<>();");
        for p in &jparams {
            if let JSlot::Param(raw) = p.slot {
                if raw.location == ParamLocation::Query {
                    let delim_lit = match raw.delimiter() {
                        Some(sep) => dq_string(sep),
                        None => "null".to_string(),
                    };
                    c.line(format!("if ({} != null) {{", p.name));
                    c.line(format!(
                        "    ApiClient.addQueryParam(localVarQueryParams, {}, {}, {delim_lit});",
                        dq_string(&raw.name),
                        p.name,
                    ));
                    c.line("}");
                }
            }
        }

        c.line(
            "java.util.Map<String, String> localVarHeaderParams = new java.util.LinkedHashMap<>();",
        );
        for p in &jparams {
            if let JSlot::Param(raw) = p.slot {
                if raw.location == ParamLocation::Header {
                    c.line(format!("if ({} != null) {{", p.name));
                    c.line(format!(
                        "    localVarHeaderParams.put({}, ApiClient.paramToString({}));",
                        dq_string(&raw.name),
                        p.name
                    ));
                    c.line("}");
                }
            }
        }

        c.line(
            "java.util.Map<String, String> localVarCookieParams = new java.util.LinkedHashMap<>();",
        );
        for p in &jparams {
            if let JSlot::Param(raw) = p.slot {
                if raw.location == ParamLocation::Cookie {
                    c.line(format!("if ({} != null) {{", p.name));
                    c.line(format!(
                        "    localVarCookieParams.put({}, ApiClient.paramToString({}));",
                        dq_string(&raw.name),
                        p.name
                    ));
                    c.line("}");
                }
            }
        }

        let content_type_lit = op
            .body
            .as_ref()
            .map(|b| dq_string(&b.content_type))
            .unwrap_or_else(|| "null".to_string());
        c.line(format!("String localVarContentType = {content_type_lit};"));

        match op.body.as_ref().map(|b| b.kind) {
            Some(BodyKind::Multipart) | Some(BodyKind::FormUrlEncoded) => {
                c.line(
                    "java.util.Map<String, Object> localVarForm = new java.util.LinkedHashMap<>();",
                );
                for p in &jparams {
                    if let JSlot::Form(f) = p.slot {
                        c.line(format!("if ({} != null) {{", p.name));
                        c.line(format!(
                            "    localVarForm.put({}, {});",
                            dq_string(&f.name),
                            p.name
                        ));
                        c.line("}");
                    }
                }
                c.line("Object localVarBody = localVarForm;");
            }
            Some(_) => {
                if let Some(bp) = jparams.iter().find(|p| matches!(p.slot, JSlot::Body)) {
                    c.line(format!("Object localVarBody = {};", bp.name));
                } else {
                    c.line("Object localVarBody = null;");
                }
            }
            None => {
                c.line("Object localVarBody = null;");
            }
        }

        let auth_lits: Vec<String> = op.security.iter().map(|s| dq_string(s)).collect();
        c.line(format!(
            "java.util.List<String> localVarAuthNames = java.util.List.of({});",
            auth_lits.join(", ")
        ));

        let is_binary = matches!(
            op.success.as_ref().map(|s| s.kind),
            Some(ResponseKind::Binary)
        );
        if is_binary {
            c.line(format!(
                "ApiResponse<byte[]> localVarResponse = this.apiClient.sendBytes({}, localVarPath, localVarQueryParams, localVarHeaderParams, localVarCookieParams, localVarBody, localVarContentType, localVarAuthNames);",
                dq_string(&op.method)
            ));
            c.line("return localVarResponse.data();");
        } else {
            c.line(format!(
                "ApiResponse<String> localVarResponse = this.apiClient.send({}, localVarPath, localVarQueryParams, localVarHeaderParams, localVarCookieParams, localVarBody, localVarContentType, localVarAuthNames);",
                dq_string(&op.method)
            ));
            match op.success.as_ref().map(|s| (s.kind, s.ty.as_ref())) {
                Some((ResponseKind::Json, Some(t))) => {
                    c.line("String rawBody = localVarResponse.data();");
                    c.line("if (rawBody == null || rawBody.isBlank()) {");
                    c.line("    return null;");
                    c.line("}");
                    c.line("Object parsed = JsonSupport.parse(rawBody);");
                    let conv = self.decode_json_expr(t, "parsed", true, Some(api_enum_owners), 0);
                    c.line(format!("return {conv};"));
                }
                Some((ResponseKind::Json, None)) => {
                    c.line("String rawBody = localVarResponse.data();");
                    c.line("return (rawBody == null || rawBody.isBlank()) ? null : JsonSupport.parse(rawBody);");
                }
                Some((ResponseKind::Text, _)) => {
                    c.line("return localVarResponse.data();");
                }
                _ => {}
            }
        }

        c.dedent();
        c.line("}");
    }
}

fn java_enum_literal(base: EnumBase, v: &EnumLiteral) -> String {
    match base {
        EnumBase::String => dq_string(&v.as_text()),
        EnumBase::Integer => match v {
            EnumLiteral::Int(i) => {
                if *i >= i32::MIN as i64 && *i <= i32::MAX as i64 {
                    i.to_string()
                } else {
                    "0".to_string()
                }
            }
            _ => "0".to_string(),
        },
        EnumBase::Number => match v {
            EnumLiteral::Int(i) => format!("{i}.0"),
            EnumLiteral::Num(n) => {
                if n.contains('.') || n.contains('e') || n.contains('E') {
                    n.clone()
                } else {
                    format!("{n}.0")
                }
            }
            _ => "0.0".to_string(),
        },
        EnumBase::Boolean => match v {
            EnumLiteral::Bool(b) => b.to_string(),
            _ => "false".to_string(),
        },
    }
}

fn pom_xml(ir: &Ir, base_pkg: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<project xmlns="http://maven.apache.org/POM/4.0.0"
         xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"
         xsi:schemaLocation="http://maven.apache.org/POM/4.0.0 http://maven.apache.org/xsd/maven-4.0.0.xsd">
    <modelVersion>4.0.0</modelVersion>
    <groupId>{base_pkg}</groupId>
    <artifactId>openapi-java-client</artifactId>
    <version>{version}</version>
    <name>{title}</name>
    <properties>
        <maven.compiler.release>21</maven.compiler.release>
        <project.build.sourceEncoding>UTF-8</project.build.sourceEncoding>
    </properties>
</project>
"#,
        version = ir.version.replace(['<', '>'], ""),
        title = ir.title.replace(['<', '>'], "")
    )
}

fn readme_file(ir: &Ir, base_pkg: &str, ctx: &JavaCtx) -> String {
    let mut s = format!(
        "# {} — Java 21 Client\n\nGenerated by [openapi-generator-rs](https://github.com/louismarie/openapi-generator-rs) from OpenAPI document version `{}`.\n\n",
        ir.title, ir.version
    );
    s.push_str("Uses only the Java 21 standard library (`java.net.http.HttpClient`, Java `record` models, enums, and built-in `JsonSupport`) — zero external dependencies.\n\n```java\n");
    s.push_str(&format!("import {base_pkg}.ApiClient;\n"));
    if let Some((tag, _)) = ir.operations_by_tag().into_iter().next() {
        let cls = api_class_name(&tag);
        s.push_str(&format!(
            "import {base_pkg}.api.{cls};\n\nApiClient client = new ApiClient().setBasePath({});\n{cls} api = new {cls}(client);\n",
            dq_string(&ir.base_path)
        ));
    }
    s.push_str("```\n\n## Models\n\n");
    for n in ctx.names.values() {
        s.push_str(&format!("- `{n}`\n"));
    }
    s
}

pub(crate) fn api_exception_java(ctx: &JavaCtx) -> String {
    let mut c = Code::new("    ");
    ctx.header(&mut c);
    c.line(format!("package {};", ctx.base_pkg));
    c.blank();
    c.raw(
        r#"import java.util.Collections;
import java.util.List;
import java.util.Map;

public class ApiException extends Exception {
    private final int statusCode;
    private final Map<String, List<String>> responseHeaders;
    private final String responseBody;

    public ApiException(int statusCode, String message) {
        this(statusCode, message, Collections.emptyMap(), null);
    }

    public ApiException(int statusCode, String message, Map<String, List<String>> responseHeaders, String responseBody) {
        super(message);
        this.statusCode = statusCode;
        this.responseHeaders = responseHeaders == null ? Collections.emptyMap() : responseHeaders;
        this.responseBody = responseBody;
    }

    public ApiException(String message, Throwable cause) {
        super(message, cause);
        this.statusCode = 0;
        this.responseHeaders = Collections.emptyMap();
        this.responseBody = null;
    }

    public int getStatusCode() {
        return this.statusCode;
    }

    public Map<String, List<String>> getResponseHeaders() {
        return this.responseHeaders;
    }

    public String getResponseBody() {
        return this.responseBody;
    }
}
"#,
    );
    c.finish()
}

pub(crate) fn api_response_java(ctx: &JavaCtx) -> String {
    let mut c = Code::new("    ");
    ctx.header(&mut c);
    c.line(format!("package {};", ctx.base_pkg));
    c.blank();
    c.raw(
        r#"import java.util.List;
import java.util.Map;

public record ApiResponse<T>(
    int statusCode,
    Map<String, List<String>> headers,
    T data
) {}
"#,
    );
    c.finish()
}

pub(crate) fn json_support_java(ctx: &JavaCtx) -> String {
    let mut c = Code::new("    ");
    ctx.header(&mut c);
    c.line(format!("package {};", ctx.base_pkg));
    c.blank();
    c.raw(
        r#"import java.lang.reflect.Method;
import java.math.BigDecimal;
import java.time.LocalDate;
import java.time.OffsetDateTime;
import java.util.ArrayList;
import java.util.Base64;
import java.util.Collection;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.UUID;
import java.util.function.Function;

/**
 * Zero-dependency RFC 8259 JSON parser, serializer and typed coercion helpers.
 */
public final class JsonSupport {
    private JsonSupport() {}

    public static Object parse(String text) {
        if (text == null || text.isBlank()) {
            return null;
        }
        Parser p = new Parser(text);
        Object val = p.parseValue();
        p.skipWs();
        return val;
    }

    public static String stringify(Object value) {
        StringBuilder sb = new StringBuilder();
        writeJson(sb, toJsonValue(value));
        return sb.toString();
    }

    public static Object toJsonValue(Object value) {
        if (value == null) {
            return null;
        }
        if (value instanceof String || value instanceof Number || value instanceof Boolean) {
            return value;
        }
        if (value instanceof LocalDate || value instanceof OffsetDateTime || value instanceof UUID) {
            return value.toString();
        }
        if (value instanceof byte[] bytes) {
            return Base64.getEncoder().encodeToString(bytes);
        }
        if (value instanceof Map<?, ?> map) {
            Map<String, Object> out = new LinkedHashMap<>();
            for (Map.Entry<?, ?> e : map.entrySet()) {
                out.put(String.valueOf(e.getKey()), toJsonValue(e.getValue()));
            }
            return out;
        }
        if (value instanceof Collection<?> col) {
            List<Object> out = new ArrayList<>(col.size());
            for (Object item : col) {
                out.add(toJsonValue(item));
            }
            return out;
        }
        try {
            Method m = value.getClass().getMethod("toJson");
            return m.invoke(value);
        } catch (ReflectiveOperationException ignored) {
            return value.toString();
        }
    }

    @SuppressWarnings("unchecked")
    public static Map<String, Object> asMap(Object raw) {
        if (raw instanceof Map<?, ?> map) {
            Map<String, Object> out = new LinkedHashMap<>();
            for (Map.Entry<?, ?> e : map.entrySet()) {
                out.put(String.valueOf(e.getKey()), e.getValue());
            }
            return out;
        }
        return null;
    }

    public static <T> List<T> asTypedList(Object raw, Function<Object, T> mapper) {
        if (!(raw instanceof List<?> list)) {
            return null;
        }
        List<T> out = new ArrayList<>(list.size());
        for (Object item : list) {
            out.add(mapper.apply(item));
        }
        return out;
    }

    public static <T> Map<String, T> asTypedMap(Object raw, Function<Object, T> mapper) {
        Map<String, Object> map = asMap(raw);
        if (map == null) {
            return null;
        }
        Map<String, T> out = new LinkedHashMap<>();
        for (Map.Entry<String, Object> e : map.entrySet()) {
            out.put(e.getKey(), mapper.apply(e.getValue()));
        }
        return out;
    }

    public static String asString(Object raw) {
        if (raw == null) return null;
        return raw instanceof String s ? s : String.valueOf(raw);
    }

    public static Integer asInteger(Object raw) {
        if (raw == null) return null;
        if (raw instanceof Number n) return n.intValue();
        return Integer.valueOf(String.valueOf(raw));
    }

    public static Long asLong(Object raw) {
        if (raw == null) return null;
        if (raw instanceof Number n) return n.longValue();
        return Long.valueOf(String.valueOf(raw));
    }

    public static Float asFloat(Object raw) {
        if (raw == null) return null;
        if (raw instanceof Number n) return n.floatValue();
        return Float.valueOf(String.valueOf(raw));
    }

    public static Double asDouble(Object raw) {
        if (raw == null) return null;
        if (raw instanceof Number n) return n.doubleValue();
        return Double.valueOf(String.valueOf(raw));
    }

    public static Boolean asBoolean(Object raw) {
        if (raw == null) return null;
        if (raw instanceof Boolean b) return b;
        return Boolean.valueOf(String.valueOf(raw));
    }

    public static LocalDate asLocalDate(Object raw) {
        if (raw == null) return null;
        if (raw instanceof LocalDate d) return d;
        String s = String.valueOf(raw);
        return s.length() > 10 ? LocalDate.parse(s.substring(0, 10)) : LocalDate.parse(s);
    }

    public static OffsetDateTime asOffsetDateTime(Object raw) {
        if (raw == null) return null;
        if (raw instanceof OffsetDateTime dt) return dt;
        return OffsetDateTime.parse(String.valueOf(raw));
    }

    public static UUID asUuid(Object raw) {
        if (raw == null) return null;
        if (raw instanceof UUID u) return u;
        return UUID.fromString(String.valueOf(raw));
    }

    public static BigDecimal asBigDecimal(Object raw) {
        if (raw == null) return null;
        if (raw instanceof BigDecimal bd) return bd;
        return new BigDecimal(String.valueOf(raw));
    }

    public static byte[] asBytes(Object raw) {
        if (raw == null) return null;
        if (raw instanceof byte[] b) return b;
        return Base64.getDecoder().decode(String.valueOf(raw));
    }

    private static void writeJson(StringBuilder sb, Object value) {
        if (value == null) {
            sb.append("null");
        } else if (value instanceof String s) {
            writeString(sb, s);
        } else if (value instanceof Number || value instanceof Boolean) {
            sb.append(value);
        } else if (value instanceof Map<?, ?> map) {
            sb.append('{');
            boolean first = true;
            for (Map.Entry<?, ?> e : map.entrySet()) {
                if (!first) sb.append(',');
                first = false;
                writeString(sb, String.valueOf(e.getKey()));
                sb.append(':');
                writeJson(sb, e.getValue());
            }
            sb.append('}');
        } else if (value instanceof Collection<?> col) {
            sb.append('[');
            boolean first = true;
            for (Object item : col) {
                if (!first) sb.append(',');
                first = false;
                writeJson(sb, item);
            }
            sb.append(']');
        } else {
            writeString(sb, String.valueOf(value));
        }
    }

    private static void writeString(StringBuilder sb, String s) {
        sb.append('"');
        for (int i = 0; i < s.length(); i++) {
            char ch = s.charAt(i);
            switch (ch) {
                case '"' -> sb.append("\\\"");
                case '\\' -> sb.append("\\\\");
                case '\b' -> sb.append("\\b");
                case '\f' -> sb.append("\\f");
                case '\n' -> sb.append("\\n");
                case '\r' -> sb.append("\\r");
                case '\t' -> sb.append("\\t");
                default -> {
                    if (ch < 0x20) {
                        sb.append(String.format("\\u%04x", (int) ch));
                    } else {
                        sb.append(ch);
                    }
                }
            }
        }
        sb.append('"');
    }

    private static final class Parser {
        private final String src;
        private int pos;

        Parser(String src) {
            this.src = src;
        }

        void skipWs() {
            while (pos < src.length()) {
                char c = src.charAt(pos);
                if (c == ' ' || c == '\t' || c == '\n' || c == '\r') {
                    pos++;
                } else {
                    break;
                }
            }
        }

        Object parseValue() {
            skipWs();
            if (pos >= src.length()) {
                return null;
            }
            char c = src.charAt(pos);
            return switch (c) {
                case '{' -> parseObject();
                case '[' -> parseArray();
                case '"' -> parseString();
                case 't' -> { expectLiteral("true"); yield Boolean.TRUE; }
                case 'f' -> { expectLiteral("false"); yield Boolean.FALSE; }
                case 'n' -> { expectLiteral("null"); yield null; }
                default -> parseNumber();
            };
        }

        private Map<String, Object> parseObject() {
            pos++; // '{'
            Map<String, Object> map = new LinkedHashMap<>();
            skipWs();
            if (pos < src.length() && src.charAt(pos) == '}') {
                pos++;
                return map;
            }
            while (pos < src.length()) {
                skipWs();
                String key = parseString();
                skipWs();
                if (pos < src.length() && src.charAt(pos) == ':') {
                    pos++;
                }
                Object val = parseValue();
                map.put(key, val);
                skipWs();
                if (pos < src.length() && src.charAt(pos) == ',') {
                    pos++;
                } else {
                    if (pos < src.length() && src.charAt(pos) == '}') {
                        pos++;
                    }
                    break;
                }
            }
            return map;
        }

        private List<Object> parseArray() {
            pos++; // '['
            List<Object> list = new ArrayList<>();
            skipWs();
            if (pos < src.length() && src.charAt(pos) == ']') {
                pos++;
                return list;
            }
            while (pos < src.length()) {
                list.add(parseValue());
                skipWs();
                if (pos < src.length() && src.charAt(pos) == ',') {
                    pos++;
                } else {
                    if (pos < src.length() && src.charAt(pos) == ']') {
                        pos++;
                    }
                    break;
                }
            }
            return list;
        }

        private String parseString() {
            pos++; // '"'
            StringBuilder sb = new StringBuilder();
            while (pos < src.length()) {
                char c = src.charAt(pos++);
                if (c == '"') {
                    return sb.toString();
                }
                if (c == '\\' && pos < src.length()) {
                    char esc = src.charAt(pos++);
                    switch (esc) {
                        case '"' -> sb.append('"');
                        case '\\' -> sb.append('\\');
                        case '/' -> sb.append('/');
                        case 'b' -> sb.append('\b');
                        case 'f' -> sb.append('\f');
                        case 'n' -> sb.append('\n');
                        case 'r' -> sb.append('\r');
                        case 't' -> sb.append('\t');
                        case 'u' -> {
                            if (pos + 4 <= src.length()) {
                                int code = Integer.parseInt(src.substring(pos, pos + 4), 16);
                                sb.append((char) code);
                                pos += 4;
                            }
                        }
                        default -> sb.append(esc);
                    }
                } else {
                    sb.append(c);
                }
            }
            return sb.toString();
        }

        private Number parseNumber() {
            int start = pos;
            boolean isFloat = false;
            while (pos < src.length()) {
                char c = src.charAt(pos);
                if (c == '.' || c == 'e' || c == 'E') {
                    isFloat = true;
                    pos++;
                } else if (c == '-' || c == '+' || (c >= '0' && c <= '9')) {
                    pos++;
                } else {
                    break;
                }
            }
            String token = src.substring(start, pos);
            if (isFloat) {
                return Double.valueOf(token);
            }
            try {
                return Long.valueOf(token);
            } catch (NumberFormatException e) {
                return new BigDecimal(token);
            }
        }

        private void expectLiteral(String lit) {
            if (src.startsWith(lit, pos)) {
                pos += lit.length();
            } else {
                throw new IllegalArgumentException("Invalid JSON literal at position " + pos);
            }
        }
    }
}
"#,
    );
    c.finish()
}

fn api_client_java(ctx: &JavaCtx, ir: &Ir) -> String {
    let mut c = Code::new("    ");
    ctx.header(&mut c);
    c.line(format!("package {};", ctx.base_pkg));
    c.blank();
    c.line("import java.io.IOException;");
    c.line("import java.net.URI;");
    c.line("import java.net.URLEncoder;");
    c.line("import java.net.http.HttpClient;");
    c.line("import java.net.http.HttpRequest;");
    c.line("import java.net.http.HttpResponse;");
    c.line("import java.nio.charset.StandardCharsets;");
    c.line("import java.time.Duration;");
    c.line("import java.util.ArrayList;");
    c.line("import java.util.Base64;");
    c.line("import java.util.Collection;");
    c.line("import java.util.LinkedHashMap;");
    c.line("import java.util.List;");
    c.line("import java.util.Map;");
    c.blank();

    c.line("public class ApiClient {");
    c.indent();
    c.line(format!(
        "public static final String DEFAULT_BASE_PATH = {};",
        dq_string(&ir.base_path)
    ));
    c.blank();
    c.line("private String basePath = DEFAULT_BASE_PATH;");
    c.line("private HttpClient httpClient = HttpClient.newBuilder().connectTimeout(Duration.ofSeconds(30)).build();");
    c.line("private String bearerToken;");
    c.line("private String username;");
    c.line("private String password;");
    c.line("private final Map<String, String> apiKeys = new LinkedHashMap<>();");
    c.line("private final Map<String, String> defaultHeaders = new LinkedHashMap<>();");
    c.blank();

    c.line("public String getBasePath() { return this.basePath; }");
    c.line("public ApiClient setBasePath(String basePath) { this.basePath = basePath.replaceAll(\"/+$\", \"\"); return this; }");
    c.line("public ApiClient setHttpClient(HttpClient httpClient) { this.httpClient = httpClient; return this; }");
    c.line(
        "public ApiClient setBearerToken(String token) { this.bearerToken = token; return this; }",
    );
    c.line("public ApiClient setBasicAuth(String username, String password) { this.username = username; this.password = password; return this; }");
    c.line("public ApiClient setApiKey(String name, String value) { this.apiKeys.put(name, value); return this; }");
    c.line("public ApiClient addDefaultHeader(String name, String value) { this.defaultHeaders.put(name, value); return this; }");
    c.blank();

    c.line("public static String urlEncode(String value) {");
    c.line("    return URLEncoder.encode(value == null ? \"\" : value, StandardCharsets.UTF_8).replace(\"+\", \"%20\");");
    c.line("}");
    c.blank();

    c.line("public static String paramToString(Object value, String delimiter) {");
    c.line("    if (value == null) return \"\";");
    c.line("    if (value instanceof Collection<?> col) {");
    c.line("        List<String> parts = new ArrayList<>();");
    c.line("        for (Object item : col) parts.add(String.valueOf(item));");
    c.line("        return String.join(delimiter == null ? \",\" : delimiter, parts);");
    c.line("    }");
    c.line("    return String.valueOf(value);");
    c.line("}");
    c.blank();
    c.line("public static String paramToString(Object value) {");
    c.line("    return paramToString(value, \",\");");
    c.line("}");
    c.blank();

    c.line("public static void addQueryParam(Map<String, List<String>> query, String key, Object value, String delimiter) {");
    c.line("    if (value == null) return;");
    c.line("    List<String> bucket = query.computeIfAbsent(key, k -> new ArrayList<>());");
    c.line("    if (value instanceof Collection<?> col) {");
    c.line("        if (delimiter == null) {");
    c.line("            for (Object item : col) { if (item != null) bucket.add(String.valueOf(item)); }");
    c.line("        } else {");
    c.line("            bucket.add(paramToString(col, delimiter));");
    c.line("        }");
    c.line("    } else {");
    c.line("        bucket.add(String.valueOf(value));");
    c.line("    }");
    c.line("}");
    c.blank();
    c.line("public static void addQueryParam(Map<String, List<String>> query, String key, Object value, boolean explode) {");
    c.line("    addQueryParam(query, key, value, explode ? null : \",\");");
    c.line("}");
    c.blank();

    // Auth application based on spec security schemes
    c.line("private void applyAuth(List<String> authNames, Map<String, List<String>> queryParams, Map<String, String> headers, Map<String, String> cookies) {");
    c.indent();
    c.line("for (String auth : authNames) {");
    c.indent();
    c.line("switch (auth) {");
    c.indent();
    for (name, scheme) in &ir.security_schemes {
        let lit = dq_string(name);
        match scheme {
            SecurityScheme::Bearer { .. }
            | SecurityScheme::OAuth2
            | SecurityScheme::OpenIdConnect => {
                c.line(format!("case {lit} -> {{"));
                c.line("    if (this.bearerToken != null && !this.bearerToken.isEmpty()) {");
                c.line("        headers.putIfAbsent(\"Authorization\", \"Bearer \" + this.bearerToken);");
                c.line("    }");
                c.line("}");
            }
            SecurityScheme::Basic => {
                c.line(format!("case {lit} -> {{"));
                c.line("    if (this.username != null || this.password != null) {");
                c.line("        String creds = (this.username == null ? \"\" : this.username) + \":\" + (this.password == null ? \"\" : this.password);");
                c.line("        headers.putIfAbsent(\"Authorization\", \"Basic \" + Base64.getEncoder().encodeToString(creds.getBytes(StandardCharsets.UTF_8)));");
                c.line("    }");
                c.line("}");
            }
            SecurityScheme::ApiKey {
                name: key_name,
                location,
            } => {
                let klit = dq_string(key_name);
                c.line(format!("case {lit} -> {{"));
                c.line(format!(
                    "    String k = this.apiKeys.getOrDefault({lit}, this.apiKeys.get({klit}));"
                ));
                c.line("    if (k != null && !k.isEmpty()) {");
                match location {
                    ParamLocation::Query => {
                        c.line(format!(
                            "        addQueryParam(queryParams, {klit}, k, true);"
                        ));
                    }
                    ParamLocation::Cookie => {
                        c.line(format!("        cookies.putIfAbsent({klit}, k);"));
                    }
                    _ => {
                        c.line(format!("        headers.putIfAbsent({klit}, k);"));
                    }
                }
                c.line("    }");
                c.line("}");
            }
        }
    }
    c.line("default -> {}");
    c.dedent();
    c.line("}");
    c.dedent();
    c.line("}");
    c.dedent();
    c.line("}");
    c.blank();

    c.raw(
        r#"    private HttpRequest buildRequest(
        String method,
        String path,
        Map<String, List<String>> queryParams,
        Map<String, String> headerParams,
        Map<String, String> cookieParams,
        Object body,
        String contentType,
        List<String> authNames
    ) {
        Map<String, List<String>> q = new LinkedHashMap<>(queryParams);
        Map<String, String> h = new LinkedHashMap<>(this.defaultHeaders);
        h.putAll(headerParams);
        Map<String, String> cookies = new LinkedHashMap<>(cookieParams);
        applyAuth(authNames, q, h, cookies);

        StringBuilder url = new StringBuilder(this.basePath);
        if (!path.startsWith("/")) {
            url.append('/');
        }
        url.append(path);
        if (!q.isEmpty()) {
            char sep = url.indexOf("?") >= 0 ? '&' : '?';
            for (Map.Entry<String, List<String>> e : q.entrySet()) {
                for (String val : e.getValue()) {
                    url.append(sep).append(urlEncode(e.getKey())).append('=').append(urlEncode(val));
                    sep = '&';
                }
            }
        }

        if (!cookies.isEmpty()) {
            StringBuilder cookieHeader = new StringBuilder();
            for (Map.Entry<String, String> e : cookies.entrySet()) {
                if (!cookieHeader.isEmpty()) cookieHeader.append("; ");
                cookieHeader.append(e.getKey()).append('=').append(urlEncode(e.getValue()));
            }
            h.put("Cookie", cookieHeader.toString());
        }

        HttpRequest.BodyPublisher publisher = HttpRequest.BodyPublishers.noBody();
        if (body != null) {
            if (contentType != null && contentType.startsWith("application/x-www-form-urlencoded") && body instanceof Map<?, ?> form) {
                StringBuilder encoded = new StringBuilder();
                for (Map.Entry<?, ?> e : form.entrySet()) {
                    if (!encoded.isEmpty()) encoded.append('&');
                    encoded.append(urlEncode(String.valueOf(e.getKey()))).append('=').append(urlEncode(String.valueOf(e.getValue())));
                }
                h.putIfAbsent("Content-Type", "application/x-www-form-urlencoded");
                publisher = HttpRequest.BodyPublishers.ofString(encoded.toString(), StandardCharsets.UTF_8);
            } else if (body instanceof byte[] bytes) {
                h.putIfAbsent("Content-Type", contentType == null ? "application/octet-stream" : contentType);
                publisher = HttpRequest.BodyPublishers.ofByteArray(bytes);
            } else if (contentType != null && contentType.startsWith("text/")) {
                h.putIfAbsent("Content-Type", contentType);
                publisher = HttpRequest.BodyPublishers.ofString(String.valueOf(body), StandardCharsets.UTF_8);
            } else {
                h.putIfAbsent("Content-Type", contentType == null ? "application/json" : contentType);
                publisher = HttpRequest.BodyPublishers.ofString(JsonSupport.stringify(body), StandardCharsets.UTF_8);
            }
        }

        HttpRequest.Builder builder = HttpRequest.newBuilder(URI.create(url.toString()))
            .method(method, publisher);
        for (Map.Entry<String, String> e : h.entrySet()) {
            builder.header(e.getKey(), e.getValue());
        }
        return builder.build();
    }

    public ApiResponse<String> send(
        String method,
        String path,
        Map<String, List<String>> queryParams,
        Map<String, String> headerParams,
        Map<String, String> cookieParams,
        Object body,
        String contentType,
        List<String> authNames
    ) throws ApiException {
        HttpRequest req = buildRequest(method, path, queryParams, headerParams, cookieParams, body, contentType, authNames);
        try {
            HttpResponse<String> resp = this.httpClient.send(req, HttpResponse.BodyHandlers.ofString(StandardCharsets.UTF_8));
            if (resp.statusCode() < 200 || resp.statusCode() >= 300) {
                throw new ApiException(resp.statusCode(), "HTTP " + resp.statusCode() + " calling " + method + " " + path, resp.headers().map(), resp.body());
            }
            return new ApiResponse<>(resp.statusCode(), resp.headers().map(), resp.body());
        } catch (IOException e) {
            throw new ApiException("I/O error calling " + method + " " + path, e);
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
            throw new ApiException("Interrupted calling " + method + " " + path, e);
        }
    }

    public ApiResponse<byte[]> sendBytes(
        String method,
        String path,
        Map<String, List<String>> queryParams,
        Map<String, String> headerParams,
        Map<String, String> cookieParams,
        Object body,
        String contentType,
        List<String> authNames
    ) throws ApiException {
        HttpRequest req = buildRequest(method, path, queryParams, headerParams, cookieParams, body, contentType, authNames);
        try {
            HttpResponse<byte[]> resp = this.httpClient.send(req, HttpResponse.BodyHandlers.ofByteArray());
            if (resp.statusCode() < 200 || resp.statusCode() >= 300) {
                throw new ApiException(resp.statusCode(), "HTTP " + resp.statusCode() + " calling " + method + " " + path, resp.headers().map(), new String(resp.body(), StandardCharsets.UTF_8));
            }
            return new ApiResponse<>(resp.statusCode(), resp.headers().map(), resp.body());
        } catch (IOException e) {
            throw new ApiException("I/O error calling " + method + " " + path, e);
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
            throw new ApiException("Interrupted calling " + method + " " + path, e);
        }
    }
"#,
    );
    c.dedent();
    c.line("}");
    c.finish()
}

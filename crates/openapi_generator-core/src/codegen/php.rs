//! `php` generator: strict PHP 8.2+ client (`declare(strict_types=1);`), `final readonly class`
//! DTOs with promoted typed properties, backed `enum`s (`string`/`int`), typed API client
//! classes, and a zero-dependency stdlib HTTP transport (`ApiClient`).
//!
//! Verified with `php -l` (PHP 8.3) and structural validation.

use super::Code;
use crate::error::Result;
use crate::ir::*;
use crate::naming::{
    camel_case, comment_text, dedupe, enum_member_screaming, pascal_case, screaming_snake_case,
    snake_case, starts_with_digit,
};
use crate::{GeneratedSdk, GeneratorOptions};
use std::collections::{BTreeMap, BTreeSet};

/// PHP reserved class / type / keyword identifiers (checked case-insensitively).
const PHP_CLASS_RESERVED: &[&str] = &[
    "abstract",
    "and",
    "array",
    "as",
    "bool",
    "break",
    "callable",
    "case",
    "catch",
    "class",
    "clone",
    "const",
    "continue",
    "declare",
    "default",
    "die",
    "do",
    "echo",
    "else",
    "elseif",
    "empty",
    "enddeclare",
    "endfor",
    "endforeach",
    "endif",
    "endswitch",
    "endwhile",
    "enum",
    "eval",
    "exit",
    "extends",
    "false",
    "final",
    "finally",
    "float",
    "fn",
    "for",
    "foreach",
    "function",
    "global",
    "goto",
    "if",
    "implements",
    "include",
    "include_once",
    "instanceof",
    "insteadof",
    "int",
    "interface",
    "isset",
    "iterable",
    "list",
    "match",
    "mixed",
    "namespace",
    "never",
    "new",
    "null",
    "numeric",
    "object",
    "or",
    "parent",
    "print",
    "private",
    "protected",
    "public",
    "readonly",
    "require",
    "require_once",
    "resource",
    "return",
    "self",
    "static",
    "string",
    "switch",
    "throw",
    "trait",
    "true",
    "try",
    "unset",
    "use",
    "var",
    "void",
    "while",
    "xor",
    "yield",
    "datetime",
    "datetimeimmutable",
    "jsonserializable",
    "throwable",
    "exception",
    "apiclient",
    "apiexception",
    "configuration",
    "objectserializer",
];

const PHP_METHOD_RESERVED: &[&str] = &[
    "__construct",
    "__destruct",
    "__call",
    "__callstatic",
    "__get",
    "__set",
    "__isset",
    "__unset",
    "__sleep",
    "__wakeup",
    "__serialize",
    "__unserialize",
    "__tostring",
    "__invoke",
    "__set_state",
    "__clone",
    "__debuginfo",
    "getconfig",
    "getapiclient",
    "abstract",
    "and",
    "array",
    "as",
    "break",
    "callable",
    "case",
    "catch",
    "class",
    "clone",
    "const",
    "continue",
    "declare",
    "default",
    "die",
    "do",
    "echo",
    "else",
    "elseif",
    "empty",
    "enddeclare",
    "endfor",
    "endforeach",
    "endif",
    "endswitch",
    "endwhile",
    "eval",
    "exit",
    "extends",
    "final",
    "finally",
    "fn",
    "for",
    "foreach",
    "function",
    "global",
    "goto",
    "if",
    "implements",
    "include",
    "include_once",
    "instanceof",
    "insteadof",
    "interface",
    "isset",
    "list",
    "match",
    "namespace",
    "new",
    "or",
    "print",
    "private",
    "protected",
    "public",
    "readonly",
    "require",
    "require_once",
    "return",
    "static",
    "switch",
    "throw",
    "trait",
    "try",
    "unset",
    "use",
    "var",
    "while",
    "xor",
    "yield",
];

pub fn generate(ir: &Ir, opts: &GeneratorOptions) -> Result<GeneratedSdk> {
    let root_ns = resolve_namespace(opts);
    let ctx = PhpCtx::new(ir, &root_ns);
    let mut files = BTreeMap::new();

    files.insert("composer.json".to_string(), composer_json(ir, &root_ns));
    files.insert("README.md".to_string(), readme_file(ir, &root_ns, &ctx));
    files.insert(
        "lib/Configuration.php".to_string(),
        configuration_php(&ctx, ir),
    );
    files.insert("lib/ApiException.php".to_string(), api_exception_php(&ctx));
    files.insert(
        "lib/ObjectSerializer.php".to_string(),
        object_serializer_php(&ctx),
    );
    files.insert("lib/ApiClient.php".to_string(), api_client_php(&ctx, ir));

    for (ir_name, model) in &ir.models {
        let php_name = ctx.model_name(ir_name);
        let content = ctx.model_file(&php_name, model);
        files.insert(format!("lib/Model/{php_name}.php"), content);
    }

    let groups = ir.operations_by_tag();
    let mut used_apis_lower = BTreeSet::new();
    let mut operations = BTreeMap::new();
    for (tag, ops) in &groups {
        let base_cls = api_class_name(tag);
        let cls = dedupe_ci(&base_cls, &mut used_apis_lower);
        let (content, methods) = ctx.api_file(&cls, ops);
        for (op_id, m) in methods {
            operations.insert(op_id, m);
        }
        files.insert(format!("lib/Api/{cls}.php"), content);
    }

    Ok(GeneratedSdk {
        target: "php".to_string(),
        files,
        models: ctx.names.clone(),
        operations,
        warnings: Vec::new(),
    })
}

fn resolve_namespace(opts: &GeneratorOptions) -> String {
    resolve_namespace_with_default(opts, "OpenAPI\\Client")
}

pub(crate) fn resolve_namespace_with_default(opts: &GeneratorOptions, default_ns: &str) -> String {
    let raw = opts
        .package_name
        .as_deref()
        .or_else(|| opts.get("invokerPackage"))
        .or_else(|| opts.get("packageName"))
        .unwrap_or(default_ns);
    let parts: Vec<String> = raw
        .split(['\\', '/', '.', '-'])
        .filter(|s| !s.is_empty())
        .map(|seg| {
            let mut p = pascal_case(seg);
            if p.is_empty() || starts_with_digit(&p) {
                p = format!("Ns{p}");
            }
            if PHP_CLASS_RESERVED.contains(&p.to_ascii_lowercase().as_str()) {
                p = format!("Ns{p}");
            }
            p
        })
        .collect();
    if parts.is_empty() {
        default_ns.to_string()
    } else {
        parts.join("\\")
    }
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

fn php_model_symbol(ir_name: &str) -> String {
    let mut name = pascal_case(ir_name);
    if name.is_empty() {
        name = "Model".to_string();
    }
    if starts_with_digit(&name) || PHP_CLASS_RESERVED.contains(&name.to_ascii_lowercase().as_str())
    {
        name = format!("Model{name}");
    }
    name
}

pub(crate) fn php_var_name(raw: &str) -> String {
    let mut name = snake_case(raw);
    if name.is_empty() {
        name = "value".to_string();
    }
    if starts_with_digit(&name) || name == "this" || name == "globals" {
        name = format!("var_{name}");
    }
    name
}

pub(crate) fn php_method_name(op_id: &str) -> String {
    let mut name = camel_case(op_id);
    if name.is_empty() {
        name = "callOperation".to_string();
    }
    if starts_with_digit(&name) || PHP_METHOD_RESERVED.contains(&name.to_ascii_lowercase().as_str())
    {
        name = format!("call_{name}");
    }
    name
}

pub(crate) fn dedupe_ci(base: &str, used_lower: &mut BTreeSet<String>) -> String {
    if used_lower.insert(base.to_ascii_lowercase()) {
        return base.to_string();
    }
    let mut i = 1usize;
    loop {
        let candidate = format!("{base}{i}");
        if used_lower.insert(candidate.to_ascii_lowercase()) {
            return candidate;
        }
        i += 1;
    }
}

/// Safe PHP string literal (single-quoted when ASCII printable, double-quoted with `$` escaped
/// when control characters are present).
pub(crate) fn php_string(s: &str) -> String {
    let needs_dq = s.chars().any(|c| (c as u32) < 0x20 || (c as u32) == 0x7f);
    if !needs_dq {
        let escaped = s.replace('\\', "\\\\").replace('\'', "\\'");
        return format!("'{escaped}'");
    }
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '$' => out.push_str("\\$"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || (c as u32) == 0x7f => {
                out.push_str(&format!("\\x{:02x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn php_enum_case_name(lit: &EnumLiteral, used_lower: &mut BTreeSet<String>) -> String {
    let base = enum_member_screaming(&lit.as_text(), lit.is_numeric());
    let safe = if starts_with_digit(&base)
        || base.eq_ignore_ascii_case("class")
        || PHP_CLASS_RESERVED.contains(&base.to_ascii_lowercase().as_str())
    {
        format!("VALUE_{base}")
    } else {
        base
    };
    dedupe_ci(&safe, used_lower)
}

fn php_const_ident(raw: &str) -> String {
    let s = screaming_snake_case(raw);
    if s.is_empty() || starts_with_digit(&s) || s.eq_ignore_ascii_case("class") {
        format!("CONST_{s}")
    } else {
        s
    }
}

pub(crate) struct PhpCtx<'a> {
    pub(crate) ir: &'a Ir,
    pub(crate) root_ns: String,
    pub(crate) names: BTreeMap<String, String>,
}

impl<'a> PhpCtx<'a> {
    pub(crate) fn new(ir: &'a Ir, root_ns: &str) -> Self {
        let mut used_lower = BTreeSet::new();
        let mut names = BTreeMap::new();
        for k in ir.models.keys() {
            let sym = dedupe_ci(&php_model_symbol(k), &mut used_lower);
            names.insert(k.clone(), sym);
        }
        Self {
            ir,
            root_ns: root_ns.to_string(),
            names,
        }
    }

    pub(crate) fn model_name(&self, ir_name: &str) -> String {
        self.names
            .get(ir_name)
            .cloned()
            .unwrap_or_else(|| php_model_symbol(ir_name))
    }

    pub(crate) fn model_fqcn(&self, ir_name: &str) -> String {
        format!("\\{}\\Model\\{}", self.root_ns, self.model_name(ir_name))
    }

    pub(crate) fn header(&self, c: &mut Code, namespace: &str) {
        c.line("<?php");
        c.line("declare(strict_types=1);");
        c.blank();
        c.line("/**");
        for l in super::banner_lines(self.ir) {
            if l.is_empty() {
                c.line(" *");
            } else {
                c.line(format!(" * {l}"));
            }
        }
        c.line(" */");
        c.blank();
        c.line(format!("namespace {namespace};"));
        c.blank();
    }

    /// PHP 8.2+ native type hint (without leading `?`).
    fn php_base_type(&self, t: &TypeRef) -> String {
        match &t.kind {
            TypeKind::String | TypeKind::Uuid | TypeKind::Decimal | TypeKind::Binary => {
                "string".to_string()
            }
            TypeKind::Integer | TypeKind::Long => "int".to_string(),
            TypeKind::Float | TypeKind::Double | TypeKind::Number => "float".to_string(),
            TypeKind::Boolean => "bool".to_string(),
            TypeKind::Date | TypeKind::DateTime => "\\DateTimeImmutable".to_string(),
            TypeKind::Any => "mixed".to_string(),
            TypeKind::FreeFormObject
            | TypeKind::Array(_)
            | TypeKind::Tuple(_)
            | TypeKind::Map(_) => "array".to_string(),
            TypeKind::Model(m) => self.model_fqcn(m),
            TypeKind::Enum(e) => match e.values.base {
                EnumBase::String => "string".to_string(),
                EnumBase::Integer => "int".to_string(),
                EnumBase::Number => "float".to_string(),
                EnumBase::Boolean => "bool".to_string(),
            },
            TypeKind::Const(lit) => match lit {
                EnumLiteral::Str(_) => "string".to_string(),
                EnumLiteral::Int(_) => "int".to_string(),
                EnumLiteral::Num(_) => "float".to_string(),
                EnumLiteral::Bool(_) => "bool".to_string(),
            },
        }
    }

    pub(crate) fn php_type(&self, t: &TypeRef, optional: bool) -> String {
        let base = self.php_base_type(t);
        if base == "mixed" {
            "mixed".to_string()
        } else if optional || t.nullable {
            format!("?{base}")
        } else {
            base
        }
    }

    pub(crate) fn hydrate_expr(
        &self,
        t: &TypeRef,
        expr: &str,
        optional: bool,
        depth: usize,
    ) -> String {
        let os = format!("\\{}\\ObjectSerializer", self.root_ns);
        let nullable = optional || t.nullable;
        let inner = match &t.kind {
            TypeKind::String | TypeKind::Uuid | TypeKind::Decimal | TypeKind::Binary => {
                format!("(string) {expr}")
            }
            TypeKind::Integer | TypeKind::Long => format!("(int) {expr}"),
            TypeKind::Float | TypeKind::Double | TypeKind::Number => format!("(float) {expr}"),
            TypeKind::Boolean => format!("(bool) {expr}"),
            TypeKind::Date | TypeKind::DateTime => format!("{os}::toDateTime({expr})"),
            TypeKind::Any => expr.to_string(),
            TypeKind::FreeFormObject => format!("(is_array({expr}) ? {expr} : [])"),
            TypeKind::Model(m) => {
                let fqcn = self.model_fqcn(m);
                match self.ir.model(m).map(|md| &md.kind) {
                    Some(ModelKind::Enum(em)) if is_php_backed_enum(em) => {
                        let cast = match em.base {
                            EnumBase::Integer => format!("(int) {expr}"),
                            _ => format!("(string) {expr}"),
                        };
                        format!("({expr} instanceof {fqcn} ? {expr} : {fqcn}::from({cast}))")
                    }
                    Some(ModelKind::Enum(_)) => format!("{fqcn}::fromValue({expr})"),
                    Some(ModelKind::Union(_)) => format!("{fqcn}::fromValue({expr})"),
                    _ => format!(
                        "({expr} instanceof {fqcn} ? {expr} : {fqcn}::fromArray(is_array({expr}) ? {expr} : []))"
                    ),
                }
            }
            TypeKind::Enum(e) => match e.values.base {
                EnumBase::String => format!("(string) {expr}"),
                EnumBase::Integer => format!("(int) {expr}"),
                EnumBase::Number => format!("(float) {expr}"),
                EnumBase::Boolean => format!("(bool) {expr}"),
            },
            TypeKind::Array(el) => {
                let v = format!("$item{depth}");
                let conv = self.hydrate_expr(el, &v, false, depth + 1);
                format!(
                    "(is_array({expr}) ? array_values(array_map(static fn (mixed {v}): mixed => {conv}, {expr})) : [])"
                )
            }
            TypeKind::Tuple(_) => format!("(is_array({expr}) ? array_values({expr}) : [])"),
            TypeKind::Map(val) => {
                let v = format!("$val{depth}");
                let conv = self.hydrate_expr(val, &v, false, depth + 1);
                format!(
                    "(is_array({expr}) ? array_map(static fn (mixed {v}): mixed => {conv}, {expr}) : [])"
                )
            }
            TypeKind::Const(lit) => match lit {
                EnumLiteral::Str(_) => format!("(string) {expr}"),
                EnumLiteral::Int(_) => format!("(int) {expr}"),
                EnumLiteral::Num(_) => format!("(float) {expr}"),
                EnumLiteral::Bool(_) => format!("(bool) {expr}"),
            },
        };
        if nullable && !matches!(t.kind, TypeKind::Any) {
            format!("({expr} === null ? null : {inner})")
        } else {
            inner
        }
    }

    pub(crate) fn model_file(&self, php_name: &str, model: &Model) -> String {
        let mut c = Code::new("    ");
        self.header(&mut c, &format!("{}\\Model", self.root_ns));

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
            ModelKind::Enum(e) => self.emit_enum(&mut c, php_name, e),
            ModelKind::Object(o) => self.emit_object(&mut c, php_name, o),
            ModelKind::Union(u) => self.emit_union(&mut c, php_name, u),
        }
        c.finish()
    }

    fn emit_enum(&self, c: &mut Code, php_name: &str, e: &EnumModel) {
        if is_php_backed_enum(e) {
            let backing = match e.base {
                EnumBase::Integer => "int",
                _ => "string",
            };
            c.line(format!("enum {php_name}: {backing}"));
            c.line("{");
            c.indent();
            let mut used_names = BTreeSet::new();
            let mut seen_vals = BTreeSet::new();
            for v in &e.values {
                let key = v.as_text();
                if !seen_vals.insert(key.clone()) {
                    continue;
                }
                let case_name = php_enum_case_name(v, &mut used_names);
                let lit = match e.base {
                    EnumBase::Integer => match v {
                        EnumLiteral::Int(i) => i.to_string(),
                        _ => "0".to_string(),
                    },
                    _ => php_string(&key),
                };
                c.line(format!("case {case_name} = {lit};"));
            }
            c.dedent();
            c.line("}");
        } else {
            // Non-backed enum wrapper (float / bool / empty)
            let val_type = match e.base {
                EnumBase::Number => "float",
                EnumBase::Boolean => "bool",
                EnumBase::Integer => "int",
                EnumBase::String => "string",
            };
            c.line(format!(
                "final readonly class {php_name} implements \\JsonSerializable"
            ));
            c.line("{");
            c.indent();
            let mut used_names = BTreeSet::new();
            for v in &e.values {
                let cname = php_enum_case_name(v, &mut used_names);
                let lit = match e.base {
                    EnumBase::Number => match v {
                        EnumLiteral::Int(i) => format!("{i}.0"),
                        EnumLiteral::Num(n) => n.clone(),
                        _ => "0.0".to_string(),
                    },
                    EnumBase::Boolean => match v {
                        EnumLiteral::Bool(b) => b.to_string(),
                        _ => "false".to_string(),
                    },
                    EnumBase::Integer => match v {
                        EnumLiteral::Int(i) => i.to_string(),
                        _ => "0".to_string(),
                    },
                    EnumBase::String => php_string(&v.as_text()),
                };
                c.line(format!("public const {cname} = {lit};"));
            }
            c.blank();
            c.line(format!(
                "public function __construct(public {val_type} $value) {{}}"
            ));
            c.blank();
            c.line("public static function fromValue(mixed $value): self");
            c.line("{");
            c.indent();
            c.line("if ($value instanceof self) {");
            c.line("    return $value;");
            c.line("}");
            c.line(format!("return new self(({val_type}) $value);"));
            c.dedent();
            c.line("}");
            c.blank();
            c.line(format!("public function jsonSerialize(): {val_type}"));
            c.line("{");
            c.line("    return $this->value;");
            c.line("}");
            c.dedent();
            c.line("}");
        }
    }

    fn emit_object(&self, c: &mut Code, php_name: &str, o: &ObjectModel) {
        let mut used_props = BTreeSet::new();
        used_props.insert("additional_properties".to_string());
        struct PhpField<'a> {
            prop: String,
            wire: String,
            required: bool,
            ty: &'a TypeRef,
        }
        let mut fields: Vec<PhpField> = Vec::new();
        for p in &o.properties {
            let prop = dedupe(&php_var_name(&p.name), &mut used_props);
            fields.push(PhpField {
                prop,
                wire: p.name.clone(),
                required: p.required && !p.ty.nullable,
                ty: &p.ty,
            });
        }
        // Order required constructor params before optional ones (strict PHP 8.2+ compliance).
        let mut ordered: Vec<&PhpField> = fields.iter().filter(|f| f.required).collect();
        ordered.extend(fields.iter().filter(|f| !f.required));

        c.line(format!(
            "final readonly class {php_name} implements \\JsonSerializable"
        ));
        c.line("{");
        c.indent();

        // Emit OPENAPI_ATTRIBUTE_MAP constant (exact wire names)
        c.line("public const ATTRIBUTE_MAP = [");
        c.indent();
        for f in &fields {
            c.line(format!(
                "{} => {},",
                php_string(&f.prop),
                php_string(&f.wire)
            ));
        }
        c.dedent();
        c.line("];");

        // Emit allowable values constants for any inline enums
        let mut used_consts = BTreeSet::new();
        used_consts.insert("ATTRIBUTE_MAP".to_string());
        for f in &fields {
            if let TypeKind::Enum(e) = &f.ty.kind {
                let cname = dedupe(
                    &format!("{}_ALLOWABLE_VALUES", php_const_ident(&f.prop)),
                    &mut used_consts,
                );
                let lits: Vec<String> = e
                    .values
                    .values
                    .iter()
                    .map(|v| match e.values.base {
                        EnumBase::Integer => match v {
                            EnumLiteral::Int(i) => i.to_string(),
                            _ => "0".to_string(),
                        },
                        EnumBase::Number => v.as_text(),
                        EnumBase::Boolean => v.as_text(),
                        EnumBase::String => php_string(&v.as_text()),
                    })
                    .collect();
                c.line(format!("public const {cname} = [{}];", lits.join(", ")));
            }
        }
        c.blank();

        // Constructor with promoted readonly properties
        if ordered.is_empty() && o.additional_properties.is_none() {
            c.line("public function __construct() {}");
        } else {
            c.line("public function __construct(");
            c.indent();
            for f in &ordered {
                let ty = self.php_type(f.ty, !f.required);
                if f.required {
                    c.line(format!("public {ty} ${},", f.prop));
                } else {
                    c.line(format!("public {ty} ${} = null,", f.prop));
                }
            }
            if o.additional_properties.is_some() {
                c.line("/** @var array<string, mixed> */");
                c.line("public array $additional_properties = [],");
            }
            c.dedent();
            c.line(") {}");
        }
        c.blank();

        // fromArray(array $data): self
        c.line("/** @param array<string, mixed> $data */");
        c.line("public static function fromArray(array $data): self");
        c.line("{");
        c.indent();
        if let Some(ap) = &o.additional_properties {
            c.line("$extra = [];");
            c.line("$known = array_flip(self::ATTRIBUTE_MAP);");
            c.line("foreach ($data as $k => $v) {");
            c.indent();
            c.line("if (!isset($known[(string) $k])) {");
            let conv = self.hydrate_expr(ap, "$v", false, 1);
            c.line(format!("    $extra[(string) $k] = {conv};"));
            c.line("}");
            c.dedent();
            c.line("}");
        }
        if ordered.is_empty() && o.additional_properties.is_none() {
            c.line("return new self();");
        } else {
            c.line("return new self(");
            c.indent();
            for f in &ordered {
                let wire = php_string(&f.wire);
                let raw_expr = format!("($data[{wire}] ?? null)");
                let expr = if f.required {
                    let default_val = self.php_zero_default(f.ty);
                    let hydrated = self.hydrate_expr(f.ty, &format!("$data[{wire}]"), false, 0);
                    format!("(array_key_exists({wire}, $data) && $data[{wire}] !== null ? ({hydrated}) : ({default_val}))")
                } else {
                    self.hydrate_expr(f.ty, &raw_expr, true, 0)
                };
                c.line(format!("{}: {expr},", f.prop));
            }
            if o.additional_properties.is_some() {
                c.line("additional_properties: $extra,");
            }
            c.dedent();
            c.line(");");
        }
        c.dedent();
        c.line("}");
        c.blank();

        // jsonSerialize(): array
        let os = format!("\\{}\\ObjectSerializer", self.root_ns);
        c.line("/** @return array<string, mixed> */");
        c.line("public function jsonSerialize(): array");
        c.line("{");
        c.indent();
        c.line("$out = [];");
        for f in &fields {
            let wire = php_string(&f.wire);
            if f.required {
                c.line(format!(
                    "$out[{wire}] = {os}::sanitizeForSerialization($this->{});",
                    f.prop
                ));
            } else {
                c.line(format!("if ($this->{} !== null) {{", f.prop));
                c.line(format!(
                    "    $out[{wire}] = {os}::sanitizeForSerialization($this->{});",
                    f.prop
                ));
                c.line("}");
            }
        }
        if o.additional_properties.is_some() {
            c.line("foreach ($this->additional_properties as $k => $v) {");
            c.line(format!(
                "    $out[(string) $k] = {os}::sanitizeForSerialization($v);"
            ));
            c.line("}");
        }
        c.line("return $out;");
        c.dedent();
        c.line("}");
        c.blank();
        c.line("/** @return array<string, mixed> */");
        c.line("public function toArray(): array");
        c.line("{");
        c.line("    return $this->jsonSerialize();");
        c.line("}");

        c.dedent();
        c.line("}");
    }

    fn emit_union(&self, c: &mut Code, php_name: &str, u: &UnionModel) {
        let os = format!("\\{}\\ObjectSerializer", self.root_ns);
        c.line(format!(
            "final readonly class {php_name} implements \\JsonSerializable"
        ));
        c.line("{");
        c.indent();
        c.line("public function __construct(public mixed $value) {}");
        c.blank();
        c.line("public static function fromValue(mixed $value): self");
        c.line("{");
        c.indent();
        c.line("if ($value instanceof self) {");
        c.line("    return $value;");
        c.line("}");
        if let Some(d) = &u.discriminator {
            let prop_lit = php_string(&d.property);
            c.line(format!(
                "if (is_array($value) && isset($value[{prop_lit}]) && is_string($value[{prop_lit}])) {{"
            ));
            c.indent();
            c.line(format!("return match ($value[{prop_lit}]) {{"));
            c.indent();
            let mut seen_disc = BTreeSet::new();
            for (val, target_model) in &d.mapping {
                if !seen_disc.insert(val.clone()) {
                    continue;
                }
                let fqcn = self.model_fqcn(target_model);
                let ctor = match self.ir.model(target_model).map(|m| &m.kind) {
                    Some(ModelKind::Object(_)) => format!("new self({fqcn}::fromArray($value))"),
                    _ => format!("new self({fqcn}::fromValue($value))"),
                };
                c.line(format!("{} => {ctor},", php_string(val)));
            }
            c.line("default => new self($value),");
            c.dedent();
            c.line("};");
            c.dedent();
            c.line("}");
        }
        c.line("return new self($value);");
        c.dedent();
        c.line("}");
        c.blank();
        c.line("public function jsonSerialize(): mixed");
        c.line("{");
        c.line(format!(
            "    return {os}::sanitizeForSerialization($this->value);"
        ));
        c.line("}");
        c.dedent();
        c.line("}");
    }

    fn api_file(&self, class_name: &str, ops: &[&Operation]) -> (String, Vec<(String, String)>) {
        let mut c = Code::new("    ");
        self.header(&mut c, &format!("{}\\Api", self.root_ns));
        c.line(format!("use {}\\{};", self.root_ns, "ApiClient"));
        c.line(format!("use {}\\{};", self.root_ns, "ApiException"));
        c.line(format!("use {}\\{};", self.root_ns, "Configuration"));
        c.line(format!("use {}\\{};", self.root_ns, "ObjectSerializer"));
        c.blank();

        c.line(format!("class {class_name}"));
        c.line("{");
        c.indent();
        c.line("private ApiClient $apiClient;");
        c.blank();
        c.line("public function __construct(?ApiClient $apiClient = null, ?Configuration $config = null)");
        c.line("{");
        c.line(
            "    $this->apiClient = $apiClient ?? new ApiClient($config ?? new Configuration());",
        );
        c.line("}");
        c.blank();
        c.line("public function getConfig(): Configuration");
        c.line("{");
        c.line("    return $this->apiClient->getConfig();");
        c.line("}");

        let mut used_methods_ci = BTreeSet::new();
        used_methods_ci.insert("__construct".to_string());
        used_methods_ci.insert("getconfig".to_string());

        let mut methods = Vec::new();
        for op in ops {
            let mname = dedupe_ci(&php_method_name(&op.operation_id), &mut used_methods_ci);
            c.blank();
            self.emit_operation(&mut c, op, &mname);
            methods.push((op.operation_id.clone(), mname));
        }

        c.dedent();
        c.line("}");
        (c.finish(), methods)
    }

    fn emit_operation(&self, c: &mut Code, op: &Operation, mname: &str) {
        let mut used_vars = BTreeSet::new();
        for reserved in [
            "resourcePath",
            "queryParams",
            "headerParams",
            "cookieParams",
            "formParams",
            "body",
            "contentType",
            "authNames",
            "response",
            "decoded",
        ] {
            used_vars.insert(reserved.to_string());
        }

        struct PParam<'a> {
            var: String,
            ty: TypeRef,
            required: bool,
            slot: PSlot<'a>,
        }
        enum PSlot<'a> {
            Param(&'a Parameter),
            Body,
            Form(&'a FormField),
        }

        let mut params = Vec::new();
        for p in &op.params {
            let var = dedupe(&php_var_name(&p.name), &mut used_vars);
            params.push(PParam {
                var,
                ty: p.ty.clone(),
                required: p.required,
                slot: PSlot::Param(p),
            });
        }
        if let Some(b) = &op.body {
            match b.kind {
                BodyKind::Multipart | BodyKind::FormUrlEncoded => {
                    for f in &b.form_fields {
                        let var = dedupe(&php_var_name(&f.name), &mut used_vars);
                        params.push(PParam {
                            var,
                            ty: f.ty.clone(),
                            required: f.required,
                            slot: PSlot::Form(f),
                        });
                    }
                }
                _ => {
                    let var = dedupe(&php_var_name(&b.param_name), &mut used_vars);
                    params.push(PParam {
                        var,
                        ty: b.ty.clone().unwrap_or_else(TypeRef::any),
                        required: b.required,
                        slot: PSlot::Body,
                    });
                }
            }
        }

        // Strict PHP 8.2+: required parameters first, optional parameters (= null) after.
        let mut ordered: Vec<&PParam> = params.iter().filter(|p| p.required).collect();
        ordered.extend(params.iter().filter(|p| !p.required));

        let ret_type = match &op.success {
            Some(s) => match s.kind {
                ResponseKind::Json => {
                    s.ty.as_ref()
                        .map(|t| self.php_type(t, false))
                        .unwrap_or_else(|| "mixed".to_string())
                }
                ResponseKind::Binary | ResponseKind::Text => "string".to_string(),
                ResponseKind::Empty => "void".to_string(),
            },
            None => "void".to_string(),
        };

        let sig_args: Vec<String> = ordered
            .iter()
            .map(|p| {
                let ty = self.php_type(&p.ty, !p.required);
                if p.required {
                    format!("{ty} ${}", p.var)
                } else {
                    format!("{ty} ${} = null", p.var)
                }
            })
            .collect();

        c.line("/**");
        if let Some(s) = &op.summary {
            c.line(format!(" * {}", comment_text(s)));
        }
        if let Some(d) = &op.description {
            c.line(format!(" * {}", comment_text(d)));
        }
        if op.deprecated {
            c.line(" * @deprecated");
        }
        c.line(" * @throws ApiException");
        c.line(" */");
        c.line(format!(
            "public function {mname}({}): {ret_type}",
            sig_args.join(", ")
        ));
        c.line("{");
        c.indent();

        c.line(format!("$resourcePath = {};", php_string(&op.path)));
        for p in &ordered {
            if let PSlot::Param(raw) = p.slot {
                if raw.location == ParamLocation::Path {
                    c.line(format!(
                        "$resourcePath = str_replace({}, rawurlencode(ObjectSerializer::toString(${})), $resourcePath);",
                        php_string(&format!("{{{}}}", raw.name)),
                        p.var
                    ));
                }
            }
        }

        c.line("$queryParams = [];");
        for p in &ordered {
            if let PSlot::Param(raw) = p.slot {
                if raw.location == ParamLocation::Query {
                    let delim_lit = match raw.delimiter() {
                        Some(sep) => php_string(sep),
                        None => "null".to_string(),
                    };
                    c.line(format!("if (${} !== null) {{", p.var));
                    c.line(format!(
                        "    $queryParams[{}] = ObjectSerializer::toQueryValue(${}, {delim_lit});",
                        php_string(&raw.name),
                        p.var,
                    ));
                    c.line("}");
                }
            }
        }

        c.line("$headerParams = [];");
        for p in &ordered {
            if let PSlot::Param(raw) = p.slot {
                if raw.location == ParamLocation::Header {
                    c.line(format!("if (${} !== null) {{", p.var));
                    c.line(format!(
                        "    $headerParams[{}] = ObjectSerializer::toString(${});",
                        php_string(&raw.name),
                        p.var
                    ));
                    c.line("}");
                }
            }
        }

        c.line("$cookieParams = [];");
        for p in &ordered {
            if let PSlot::Param(raw) = p.slot {
                if raw.location == ParamLocation::Cookie {
                    c.line(format!("if (${} !== null) {{", p.var));
                    c.line(format!(
                        "    $cookieParams[{}] = ObjectSerializer::toString(${});",
                        php_string(&raw.name),
                        p.var
                    ));
                    c.line("}");
                }
            }
        }

        let content_type_lit = op
            .body
            .as_ref()
            .map(|b| php_string(&b.content_type))
            .unwrap_or_else(|| "null".to_string());
        c.line(format!("$contentType = {content_type_lit};"));

        match op.body.as_ref().map(|b| b.kind) {
            Some(BodyKind::Multipart) | Some(BodyKind::FormUrlEncoded) => {
                c.line("$body = [];");
                for p in &ordered {
                    if let PSlot::Form(f) = p.slot {
                        c.line(format!("if (${} !== null) {{", p.var));
                        c.line(format!(
                            "    $body[{}] = ObjectSerializer::sanitizeForSerialization(${});",
                            php_string(&f.name),
                            p.var
                        ));
                        c.line("}");
                    }
                }
            }
            Some(_) => {
                if let Some(bp) = ordered.iter().find(|p| matches!(p.slot, PSlot::Body)) {
                    c.line(format!(
                        "$body = ${} === null ? null : ObjectSerializer::sanitizeForSerialization(${});",
                        bp.var, bp.var
                    ));
                } else {
                    c.line("$body = null;");
                }
            }
            None => {
                c.line("$body = null;");
            }
        }

        let auth_lits: Vec<String> = op.security.iter().map(|s| php_string(s)).collect();
        c.line(format!("$authNames = [{}];", auth_lits.join(", ")));
        c.line(format!(
            "$response = $this->apiClient->request({}, $resourcePath, $queryParams, $headerParams, $cookieParams, $body, $contentType, $authNames);",
            php_string(&op.method)
        ));

        match op.success.as_ref().map(|s| (s.kind, s.ty.as_ref())) {
            Some((ResponseKind::Json, Some(t))) => {
                c.line("$decoded = $response === '' ? null : json_decode($response, true);");
                let hydrated = self.hydrate_expr(t, "$decoded", false, 0);
                c.line(format!("return {hydrated};"));
            }
            Some((ResponseKind::Json, None)) => {
                c.line("return $response === '' ? null : json_decode($response, true);");
            }
            Some((ResponseKind::Text, _)) | Some((ResponseKind::Binary, _)) => {
                c.line("return $response;");
            }
            _ => {}
        }

        c.dedent();
        c.line("}");
    }
    fn php_zero_default(&self, t: &TypeRef) -> String {
        match &t.kind {
            TypeKind::String | TypeKind::Uuid | TypeKind::Decimal | TypeKind::Binary => {
                "''".to_string()
            }
            TypeKind::Integer | TypeKind::Long => "0".to_string(),
            TypeKind::Float | TypeKind::Double | TypeKind::Number => "0.0".to_string(),
            TypeKind::Boolean => "false".to_string(),
            TypeKind::Date | TypeKind::DateTime => {
                "new \\DateTimeImmutable('1970-01-01T00:00:00Z')".to_string()
            }
            TypeKind::Any => "null".to_string(),
            TypeKind::FreeFormObject
            | TypeKind::Array(_)
            | TypeKind::Tuple(_)
            | TypeKind::Map(_) => "[]".to_string(),
            TypeKind::Enum(e) => match e.values.base {
                EnumBase::Integer => "0".to_string(),
                EnumBase::Number => "0.0".to_string(),
                EnumBase::Boolean => "false".to_string(),
                EnumBase::String => "''".to_string(),
            },
            TypeKind::Const(lit) => match lit {
                EnumLiteral::Str(s) => php_string(s),
                EnumLiteral::Int(i) => i.to_string(),
                EnumLiteral::Num(n) => n.clone(),
                EnumLiteral::Bool(true) => "true".to_string(),
                EnumLiteral::Bool(false) => "false".to_string(),
            },
            TypeKind::Model(m) => {
                let fqcn = self.model_fqcn(m);
                match self.ir.model(m).map(|md| &md.kind) {
                    Some(ModelKind::Enum(em)) if is_php_backed_enum(em) => {
                        format!("{fqcn}::cases()[0]")
                    }
                    Some(ModelKind::Enum(_)) => format!("{fqcn}::fromValue('')"),
                    Some(ModelKind::Union(_)) => format!("{fqcn}::fromValue(null)"),
                    _ => format!("{fqcn}::fromArray([])"),
                }
            }
        }
    }
}

pub(crate) fn is_php_backed_enum(e: &EnumModel) -> bool {
    matches!(e.base, EnumBase::String | EnumBase::Integer) && !e.values.is_empty()
}

fn composer_json(ir: &Ir, root_ns: &str) -> String {
    let psr4_ns = format!("{}\\\\", root_ns.replace('\\', "\\\\"));
    format!(
        r#"{{
    "name": "openapitools/openapi-php-client",
    "version": "{version}",
    "description": "Strict PHP 8.2+ OpenAPI client generated by openapi-generator-rs",
    "require": {{
        "php": "^8.2"
    }},
    "autoload": {{
        "psr-4": {{
            "{psr4_ns}": "lib/"
        }}
    }}
}}
"#,
        version = ir.version.replace('"', "")
    )
}

fn readme_file(ir: &Ir, root_ns: &str, ctx: &PhpCtx) -> String {
    let mut s = format!(
        "# {} — PHP 8.2+ Client\n\nGenerated by [openapi-generator-rs](https://github.com/louismarie/openapi-generator-rs) from OpenAPI document version `{}`.\n\n",
        ir.title, ir.version
    );
    s.push_str("Strict PHP 8.2+ (`declare(strict_types=1);`), readonly DTO classes, backed enums, and a zero-dependency stdlib HTTP client.\n\n```php\n<?php\ndeclare(strict_types=1);\n\n");
    s.push_str(&format!("use {root_ns}\\Configuration;\n"));
    if let Some((tag, _)) = ir.operations_by_tag().into_iter().next() {
        let cls = api_class_name(&tag);
        s.push_str(&format!(
            "use {root_ns}\\Api\\{cls};\n\n$config = (new Configuration())->setHost({});\n$api = new {cls}(config: $config);\n",
            php_string(&ir.base_path)
        ));
    }
    s.push_str("```\n\n## Models\n\n");
    for n in ctx.names.values() {
        s.push_str(&format!("- `{n}`\n"));
    }
    s
}

fn configuration_php(ctx: &PhpCtx, ir: &Ir) -> String {
    let mut c = Code::new("    ");
    ctx.header(&mut c, &ctx.root_ns);
    c.line("class Configuration");
    c.line("{");
    c.indent();
    c.line(format!(
        "private string $host = {};",
        php_string(&ir.base_path)
    ));
    c.line("private ?string $accessToken = null;");
    c.line("private ?string $username = null;");
    c.line("private ?string $password = null;");
    c.line("/** @var array<string, string> */");
    c.line("private array $apiKeys = [];");
    c.line("/** @var array<string, string> */");
    c.line("private array $defaultHeaders = [];");
    c.line("private float $timeout = 30.0;");
    c.blank();
    c.line("public function getHost(): string { return $this->host; }");
    c.line("public function setHost(string $host): self { $this->host = rtrim($host, '/'); return $this; }");
    c.line("public function getAccessToken(): ?string { return $this->accessToken; }");
    c.line("public function setAccessToken(?string $token): self { $this->accessToken = $token; return $this; }");
    c.line("public function getUsername(): ?string { return $this->username; }");
    c.line("public function setUsername(?string $username): self { $this->username = $username; return $this; }");
    c.line("public function getPassword(): ?string { return $this->password; }");
    c.line("public function setPassword(?string $password): self { $this->password = $password; return $this; }");
    c.line("public function setApiKey(string $name, string $value): self { $this->apiKeys[$name] = $value; return $this; }");
    c.line("public function getApiKey(string $name): ?string { return $this->apiKeys[$name] ?? null; }");
    c.line("public function addDefaultHeader(string $name, string $value): self { $this->defaultHeaders[$name] = $value; return $this; }");
    c.line("/** @return array<string, string> */");
    c.line("public function getDefaultHeaders(): array { return $this->defaultHeaders; }");
    c.line("public function getTimeout(): float { return $this->timeout; }");
    c.line("public function setTimeout(float $timeout): self { $this->timeout = $timeout; return $this; }");
    c.dedent();
    c.line("}");
    c.finish()
}

fn api_exception_php(ctx: &PhpCtx) -> String {
    let mut c = Code::new("    ");
    ctx.header(&mut c, &ctx.root_ns);
    c.raw(
        r#"class ApiException extends \RuntimeException
{
    /**
     * @param array<string, list<string>> $responseHeaders
     */
    public function __construct(
        string $message,
        int $code = 0,
        private readonly array $responseHeaders = [],
        private readonly ?string $responseBody = null,
        ?\Throwable $previous = null,
    ) {
        parent::__construct($message, $code, $previous);
    }

    /** @return array<string, list<string>> */
    public function getResponseHeaders(): array
    {
        return $this->responseHeaders;
    }

    public function getResponseBody(): ?string
    {
        return $this->responseBody;
    }
}
"#,
    );
    c.finish()
}

pub(crate) fn object_serializer_php(ctx: &PhpCtx) -> String {
    let mut c = Code::new("    ");
    ctx.header(&mut c, &ctx.root_ns);
    c.raw(
        r#"final class ObjectSerializer
{
    public static function toString(mixed $value): string
    {
        if ($value === null) {
            return '';
        }
        if ($value instanceof \BackedEnum) {
            return (string) $value->value;
        }
        if ($value instanceof \DateTimeInterface) {
            return $value->format(\DateTimeInterface::ATOM);
        }
        if (is_bool($value)) {
            return $value ? 'true' : 'false';
        }
        if (is_array($value)) {
            return implode(',', array_map(static fn (mixed $v): string => self::toString($v), $value));
        }
        return (string) $value;
    }

    /** @return string|list<string> */
    public static function toQueryValue(mixed $value, bool|string|null $delimiter = null): string|array
    {
        if (is_array($value)) {
            $items = array_values(array_map(static fn (mixed $v): string => self::toString($v), $value));
            if ($delimiter === true || $delimiter === null) {
                return $items;
            }
            $sep = is_string($delimiter) ? $delimiter : ',';
            return implode($sep, $items);
        }
        return self::toString($value);
    }

    public static function toDateTime(mixed $value): \DateTimeImmutable
    {
        if ($value instanceof \DateTimeImmutable) {
            return $value;
        }
        if ($value instanceof \DateTimeInterface) {
            return \DateTimeImmutable::createFromInterface($value);
        }
        return new \DateTimeImmutable((string) $value);
    }

    public static function sanitizeForSerialization(mixed $data): mixed
    {
        if ($data === null || is_scalar($data)) {
            return $data;
        }
        if ($data instanceof \BackedEnum) {
            return $data->value;
        }
        if ($data instanceof \DateTimeInterface) {
            return $data->format(\DateTimeInterface::ATOM);
        }
        if ($data instanceof \JsonSerializable) {
            return $data->jsonSerialize();
        }
        if (is_array($data)) {
            $out = [];
            foreach ($data as $k => $v) {
                $out[$k] = self::sanitizeForSerialization($v);
            }
            return $out;
        }
        return (string) $data;
    }
}
"#,
    );
    c.finish()
}

fn api_client_php(ctx: &PhpCtx, ir: &Ir) -> String {
    let mut c = Code::new("    ");
    ctx.header(&mut c, &ctx.root_ns);
    c.line("class ApiClient");
    c.line("{");
    c.indent();
    c.line("public function __construct(private readonly Configuration $config = new Configuration()) {}");
    c.blank();
    c.line("public function getConfig(): Configuration");
    c.line("{");
    c.line("    return $this->config;");
    c.line("}");
    c.blank();
    c.line("/**");
    c.line(" * @param array<string, string|list<string>> $queryParams");
    c.line(" * @param array<string, string> $headerParams");
    c.line(" * @param array<string, string> $cookieParams");
    c.line(" * @param list<string> $authNames");
    c.line(" * @throws ApiException");
    c.line(" */");
    c.line("public function request(");
    c.indent();
    c.line("string $method,");
    c.line("string $resourcePath,");
    c.line("array $queryParams = [],");
    c.line("array $headerParams = [],");
    c.line("array $cookieParams = [],");
    c.line("mixed $body = null,");
    c.line("?string $contentType = null,");
    c.line("array $authNames = [],");
    c.dedent();
    c.line("): string {");
    c.indent();
    c.line("$headers = array_merge($this->config->getDefaultHeaders(), $headerParams);");
    c.line("foreach ($authNames as $auth) {");
    c.indent();
    c.line("switch ($auth) {");
    c.indent();
    for (name, scheme) in &ir.security_schemes {
        let lit = php_string(name);
        match scheme {
            SecurityScheme::Bearer { .. }
            | SecurityScheme::OAuth2
            | SecurityScheme::OpenIdConnect => {
                c.line(format!("case {lit}:"));
                c.line("    if ($this->config->getAccessToken() !== null && !isset($headers['Authorization'])) {");
                c.line("        $headers['Authorization'] = 'Bearer ' . $this->config->getAccessToken();");
                c.line("    }");
                c.line("    break;");
            }
            SecurityScheme::Basic => {
                c.line(format!("case {lit}:"));
                c.line("    if (($this->config->getUsername() !== null || $this->config->getPassword() !== null) && !isset($headers['Authorization'])) {");
                c.line("        $creds = ($this->config->getUsername() ?? '') . ':' . ($this->config->getPassword() ?? '');");
                c.line("        $headers['Authorization'] = 'Basic ' . base64_encode($creds);");
                c.line("    }");
                c.line("    break;");
            }
            SecurityScheme::ApiKey {
                name: key_name,
                location,
            } => {
                let klit = php_string(key_name);
                c.line(format!("case {lit}:"));
                c.line(format!(
                    "    $apiKey = $this->config->getApiKey({lit}) ?? $this->config->getApiKey({klit});"
                ));
                c.line("    if ($apiKey !== null && $apiKey !== '') {");
                match location {
                    ParamLocation::Query => {
                        c.line(format!("        $queryParams[{klit}] = $apiKey;"));
                    }
                    ParamLocation::Cookie => {
                        c.line(format!("        $cookieParams[{klit}] = $apiKey;"));
                    }
                    _ => {
                        c.line(format!("        $headers[{klit}] = $apiKey;"));
                    }
                }
                c.line("    }");
                c.line("    break;");
            }
        }
    }
    c.dedent();
    c.line("}");
    c.dedent();
    c.line("}");
    c.blank();
    c.raw(
        r#"        if ($cookieParams !== []) {
            $pairs = [];
            foreach ($cookieParams as $k => $v) {
                $pairs[] = $k . '=' . rawurlencode($v);
            }
            $headers['Cookie'] = implode('; ', $pairs);
        }

        $url = rtrim($this->config->getHost(), '/') . '/' . ltrim($resourcePath, '/');
        if ($queryParams !== []) {
            $qParts = [];
            foreach ($queryParams as $k => $val) {
                if (is_array($val)) {
                    foreach ($val as $item) {
                        $qParts[] = rawurlencode($k) . '=' . rawurlencode($item);
                    }
                } else {
                    $qParts[] = rawurlencode($k) . '=' . rawurlencode($val);
                }
            }
            $url .= (str_contains($url, '?') ? '&' : '?') . implode('&', $qParts);
        }

        $payload = '';
        if ($body !== null) {
            if ($contentType === 'application/x-www-form-urlencoded' && is_array($body)) {
                $headers['Content-Type'] = 'application/x-www-form-urlencoded';
                $payload = http_build_query($body);
            } elseif (is_string($body) && $contentType !== null && !str_contains($contentType, 'json')) {
                $headers['Content-Type'] = $contentType;
                $payload = $body;
            } else {
                $headers['Content-Type'] = $contentType ?? 'application/json';
                $encoded = json_encode($body);
                $payload = $encoded === false ? '{}' : $encoded;
            }
        }

        $headerLines = [];
        foreach ($headers as $k => $v) {
            $headerLines[] = $k . ': ' . $v;
        }

        $context = stream_context_create([
            'http' => [
                'method' => $method,
                'header' => implode("\r\n", $headerLines),
                'content' => $payload,
                'timeout' => $this->config->getTimeout(),
                'ignore_errors' => true,
            ],
        ]);

        $responseBody = @file_get_contents($url, false, $context);
        $rawHeaders = isset($http_response_header) && is_array($http_response_header) ? $http_response_header : [];
        $statusCode = 0;
        if (isset($rawHeaders[0]) && preg_match('/HTTP\/\S+\s+(\d{3})/', $rawHeaders[0], $m) === 1) {
            $statusCode = (int) $m[1];
        }
        $parsedHeaders = [];
        foreach (array_slice($rawHeaders, 1) as $line) {
            $parts = explode(':', $line, 2);
            if (count($parts) === 2) {
                $parsedHeaders[strtolower(trim($parts[0]))][] = trim($parts[1]);
            }
        }

        if ($responseBody === false || $statusCode < 200 || $statusCode >= 300) {
            throw new ApiException(
                sprintf('HTTP %d calling %s %s', $statusCode, $method, $resourcePath),
                $statusCode,
                $parsedHeaders,
                is_string($responseBody) ? $responseBody : null,
            );
        }

        return $responseBody;
"#,
    );
    c.dedent();
    c.line("}");
    c.dedent();
    c.line("}");
    c.finish()
}

//! `python-stdlib-server` generator: zero-dependency Python 3.12+ typed HTTP server stub
//! built on `http.server.ThreadingHTTPServer`, regex route dispatcher, typed `@dataclass` +
//! `TypedDict` models, JSON request validation, and structured error responder.
//!
//! Emits 100% stdlib Python 3.12+ with zero external pip dependencies (verifies offline via
//! `python3 -m py_compile` and runtime import).

use super::python::SERDE_PY;
use super::{banner_lines, model_inline_enums, Code};
use crate::error::Result;
use crate::ir::*;
use crate::naming::{
    comment_text, dedupe, dq_string, enum_member_screaming, pascal_case, py_identifier, snake_case,
    starts_with_digit, PY_KEYWORDS,
};
use crate::{GeneratedSdk, GeneratorOptions};
use std::collections::{BTreeMap, BTreeSet};

const RUNTIME_PY: &str = include_str!("assets/python_stdlib_server_runtime.py");

const PY_SERVER_RESERVED: &[&str] = &[
    "BadRequestError",
    "Enum",
    "False",
    "ForbiddenError",
    "HttpError",
    "MethodNotAllowedError",
    "None",
    "NotFoundError",
    "NotImplementedApiError",
    "OpenApiRequestHandler",
    "OpenApiServer",
    "Request",
    "Response",
    "Route",
    "Router",
    "True",
    "UnauthorizedError",
    "ValidationError",
];

pub fn generate(ir: &Ir, opts: &GeneratorOptions) -> Result<GeneratedSdk> {
    let pkg = package_name(opts);
    let ctx = PyStdlibServer::new(ir, &pkg);
    let mut files = BTreeMap::new();
    let banner = ctx.banner();

    files.insert(
        format!("{pkg}/serde.py"),
        SERDE_PY.replace("{{BANNER}}", &banner),
    );
    files.insert(
        format!("{pkg}/server.py"),
        RUNTIME_PY
            .replace("{{BANNER}}", &banner)
            .replace("{{PACKAGE}}", &pkg),
    );

    // Models (@dataclass + companion TypedDict + Enum + Union)
    let mut models_init = Code::new("    ");
    ctx.header(&mut models_init);
    models_init.line("from __future__ import annotations");
    models_init.blank();
    let mut model_exports = Vec::new();
    for (ir_name, model) in &ir.models {
        let cls = ctx.model_name(ir_name);
        let module = ctx.model_module(ir_name);
        let dict_name = ctx.dict_name(ir_name);
        let content = ctx.model_file(&cls, dict_name.as_deref(), model);
        files.insert(format!("{pkg}/models/{module}.py"), content);
        if let Some(ref td) = dict_name {
            models_init.line(format!("from {pkg}.models.{module} import {cls}, {td}"));
            model_exports.push(cls);
            model_exports.push(td.clone());
        } else {
            models_init.line(format!("from {pkg}.models.{module} import {cls}"));
            model_exports.push(cls);
        }
    }
    models_init.blank();
    models_init.line("__all__ = [");
    models_init.indent();
    for sym in &model_exports {
        models_init.line(format!("{},", dq_string(sym)));
    }
    models_init.dedent();
    models_init.line("]");
    files.insert(format!("{pkg}/models/__init__.py"), models_init.finish());

    // APIs (handler ABC + route registration adapter per tag)
    let groups = ir.operations_by_tag();
    let mut used_api_mods = BTreeSet::new();
    let mut used_api_cls: BTreeSet<String> = ctx.names.values().cloned().collect();
    for td in ctx.dict_names.values() {
        used_api_cls.insert(td.clone());
    }
    let mut api_meta: BTreeMap<String, (String, String, String)> = BTreeMap::new();
    for tag in groups.keys() {
        let cls = dedupe(&handler_class_name(tag), &mut used_api_cls);
        let module = dedupe(&api_module_name(tag), &mut used_api_mods);
        let reg_fn = format!("register_{module}_routes");
        api_meta.insert(tag.clone(), (cls, module, reg_fn));
    }
    let api_enum_owner = ctx.api_enum_owners(&groups, &api_meta);

    let mut operations = BTreeMap::new();
    let mut apis_init = Code::new("    ");
    ctx.header(&mut apis_init);
    apis_init.line("from __future__ import annotations");
    apis_init.blank();
    let mut api_exports = Vec::new();
    for (tag, ops) in &groups {
        let (cls, module, reg_fn) = api_meta.get(tag).cloned().unwrap_or_else(|| {
            (
                "DefaultApiHandler".to_string(),
                "default_api".to_string(),
                "register_default_api_routes".to_string(),
            )
        });
        let (content, methods) = ctx.api_file(&cls, &module, &reg_fn, ops, &api_enum_owner);
        for (op_id, method) in methods {
            operations.insert(op_id, method);
        }
        files.insert(format!("{pkg}/apis/{module}.py"), content);
        apis_init.line(format!("from {pkg}.apis.{module} import {cls}, {reg_fn}"));
        api_exports.push(cls);
        api_exports.push(reg_fn);
    }
    apis_init.blank();
    apis_init.line("__all__ = [");
    apis_init.indent();
    for sym in &api_exports {
        apis_init.line(format!("{},", dq_string(sym)));
    }
    apis_init.dedent();
    apis_init.line("]");
    files.insert(format!("{pkg}/apis/__init__.py"), apis_init.finish());

    // Top-level router builder & app factory
    files.insert(format!("{pkg}/router.py"), ctx.router_file(&api_meta));
    files.insert(format!("{pkg}/__main__.py"), ctx.main_file());

    // Top-level __init__.py
    let mut root_init = Code::new("    ");
    ctx.header(&mut root_init);
    root_init.line("from __future__ import annotations");
    root_init.blank();
    root_init.line(format!("from {pkg}.router import build_router, create_app"));
    root_init.line(format!(
        "from {pkg}.server import BadRequestError, ForbiddenError, HttpError, MethodNotAllowedError, NotFoundError, NotImplementedApiError, OpenApiRequestHandler, OpenApiServer, Request, Response, Route, Router, UnauthorizedError, ValidationError, create_server, current_request, serve"
    ));
    for tag in groups.keys() {
        if let Some((cls, module, reg_fn)) = api_meta.get(tag) {
            root_init.line(format!("from {pkg}.apis.{module} import {cls}, {reg_fn}"));
        }
    }
    for ir_name in ir.models.keys() {
        let cls = ctx.model_name(ir_name);
        let module = ctx.model_module(ir_name);
        if let Some(td) = ctx.dict_name(ir_name) {
            root_init.line(format!("from {pkg}.models.{module} import {cls}, {td}"));
        } else {
            root_init.line(format!("from {pkg}.models.{module} import {cls}"));
        }
    }
    root_init.blank();
    root_init.line("__all__ = [");
    root_init.indent();
    for sym in [
        "BadRequestError",
        "ForbiddenError",
        "HttpError",
        "MethodNotAllowedError",
        "NotFoundError",
        "NotImplementedApiError",
        "OpenApiRequestHandler",
        "OpenApiServer",
        "Request",
        "Response",
        "Route",
        "Router",
        "UnauthorizedError",
        "ValidationError",
        "build_router",
        "create_app",
        "create_server",
        "current_request",
        "serve",
    ] {
        root_init.line(format!("{},", dq_string(sym)));
    }
    for sym in &api_exports {
        root_init.line(format!("{},", dq_string(sym)));
    }
    for sym in &model_exports {
        root_init.line(format!("{},", dq_string(sym)));
    }
    root_init.dedent();
    root_init.line("]");
    files.insert(format!("{pkg}/__init__.py"), root_init.finish());

    files.insert(format!("{pkg}/py.typed"), String::new());
    files.insert("pyproject.toml".to_string(), ctx.pyproject());
    files.insert("README.md".to_string(), ctx.readme(&api_meta));

    Ok(GeneratedSdk {
        target: "python-stdlib-server".to_string(),
        files,
        models: ctx.names.clone(),
        operations,
        warnings: Vec::new(),
    })
}

fn package_name(opts: &GeneratorOptions) -> String {
    let raw = opts
        .package_name
        .as_deref()
        .or_else(|| opts.get("packageName"))
        .unwrap_or("openapi_server");
    let mut name = snake_case(raw);
    if name.is_empty() {
        name = "openapi_server".to_string();
    }
    if starts_with_digit(&name) || PY_KEYWORDS.contains(&name.as_str()) {
        name = format!("pkg_{name}");
    }
    name
}

fn handler_class_name(tag: &str) -> String {
    let p = pascal_case(tag);
    if p.is_empty() {
        "DefaultApiHandler".to_string()
    } else if starts_with_digit(&p) {
        format!("Api{p}ApiHandler")
    } else {
        format!("{p}ApiHandler")
    }
}

fn api_module_name(tag: &str) -> String {
    let s = snake_case(tag);
    if s.is_empty() {
        "default_api".to_string()
    } else if starts_with_digit(&s) || PY_KEYWORDS.contains(&s.as_str()) {
        format!("api_{s}")
    } else {
        format!("{s}_api")
    }
}

fn method_name(operation_id: &str) -> String {
    let mut m = snake_case(operation_id);
    if m.is_empty() {
        m = "operation".to_string();
    }
    if starts_with_digit(&m) || PY_KEYWORDS.contains(&m.as_str()) {
        m = format!("handle_{m}");
    }
    m
}

fn model_symbol(ir_name: &str) -> String {
    if PY_SERVER_RESERVED.contains(&ir_name)
        || PY_KEYWORDS.contains(&ir_name)
        || starts_with_digit(ir_name)
    {
        format!("Model{ir_name}")
    } else {
        ir_name.to_string()
    }
}

fn model_module_name(ir_name: &str) -> String {
    let mut m = snake_case(ir_name);
    if m.is_empty() {
        m = "model".to_string();
    }
    if starts_with_digit(&m) || PY_KEYWORDS.contains(&m.as_str()) || m == "init" || m == "__init__"
    {
        m = format!("model_{m}");
    }
    m
}

fn py_literal(v: &EnumLiteral) -> String {
    match v {
        EnumLiteral::Str(s) => dq_string(s),
        EnumLiteral::Int(i) => i.to_string(),
        EnumLiteral::Num(n) => n.clone(),
        EnumLiteral::Bool(true) => "True".to_string(),
        EnumLiteral::Bool(false) => "False".to_string(),
    }
}

fn default_success_status(op: &Operation) -> u16 {
    if let Some(s) = &op.success {
        if let Ok(code) = s.status.parse::<u16>() {
            return code;
        }
        if s.kind == ResponseKind::Empty {
            return 204;
        }
    }
    if op.method.eq_ignore_ascii_case("POST") {
        201
    } else if op.method.eq_ignore_ascii_case("DELETE") {
        204
    } else {
        200
    }
}

fn response_kind_str(op: &Operation) -> &'static str {
    match op.success.as_ref().map(|s| s.kind) {
        Some(ResponseKind::Binary) => "binary",
        Some(ResponseKind::Text) => "text",
        Some(ResponseKind::Empty) | None => "empty",
        Some(ResponseKind::Json) => "json",
    }
}

enum PySlot<'a> {
    Param(&'a Parameter),
    Body(&'a RequestBody),
    Form(&'a FormField),
}

struct PyParam<'a> {
    name: String,
    required: bool,
    ty: TypeRef,
    slot: PySlot<'a>,
}

struct PyStdlibServer<'a> {
    ir: &'a Ir,
    pkg: String,
    /// IR model name -> Python class name
    names: BTreeMap<String, String>,
    /// IR model name -> Python module name
    modules: BTreeMap<String, String>,
    /// IR object model name -> companion TypedDict name
    dict_names: BTreeMap<String, String>,
    /// Inline enum name -> (owner IR model name, InlineEnum)
    enum_owner: BTreeMap<String, (String, InlineEnum)>,
}

impl<'a> PyStdlibServer<'a> {
    fn new(ir: &'a Ir, pkg: &str) -> Self {
        let mut used_cls = BTreeSet::new();
        for r in PY_SERVER_RESERVED {
            used_cls.insert((*r).to_string());
        }
        let mut used_mod = BTreeSet::new();
        let mut names = BTreeMap::new();
        let mut modules = BTreeMap::new();
        for ir_name in ir.models.keys() {
            let cls = dedupe(&model_symbol(ir_name), &mut used_cls);
            let module = dedupe(&model_module_name(&cls), &mut used_mod);
            names.insert(ir_name.clone(), cls);
            modules.insert(ir_name.clone(), module);
        }
        let mut dict_names = BTreeMap::new();
        for (ir_name, model) in &ir.models {
            if matches!(model.kind, ModelKind::Object(_)) {
                if let Some(cls) = names.get(ir_name) {
                    let td = dedupe(&format!("{cls}Dict"), &mut used_cls);
                    dict_names.insert(ir_name.clone(), td);
                }
            }
        }
        let enum_owner = model_inline_enums(ir);
        PyStdlibServer {
            ir,
            pkg: pkg.to_string(),
            names,
            modules,
            dict_names,
            enum_owner,
        }
    }

    fn banner(&self) -> String {
        banner_lines(self.ir).join("\n")
    }

    fn header(&self, c: &mut Code) {
        c.line("# coding: utf-8");
        c.line("\"\"\"");
        for l in banner_lines(self.ir) {
            c.line(l);
        }
        c.line("\"\"\"");
        c.blank();
    }

    fn model_name(&self, ir_name: &str) -> String {
        self.names
            .get(ir_name)
            .cloned()
            .unwrap_or_else(|| model_symbol(ir_name))
    }

    fn model_module(&self, ir_name: &str) -> String {
        self.modules
            .get(ir_name)
            .cloned()
            .unwrap_or_else(|| model_module_name(ir_name))
    }

    fn dict_name(&self, ir_name: &str) -> Option<String> {
        self.dict_names.get(ir_name).cloned()
    }

    /// Python 3.12+ PEP 604 type annotation (`list[T]`, `dict[str, T]`, `T | None`).
    fn py_type(&self, t: &TypeRef) -> String {
        let base = match &t.kind {
            TypeKind::String | TypeKind::Uuid => "str".to_string(),
            TypeKind::Decimal => "_decimal.Decimal".to_string(),
            TypeKind::Integer | TypeKind::Long => "int".to_string(),
            TypeKind::Float | TypeKind::Double | TypeKind::Number => "float".to_string(),
            TypeKind::Boolean => "bool".to_string(),
            TypeKind::Date => "_datetime.date".to_string(),
            TypeKind::DateTime => "_datetime.datetime".to_string(),
            TypeKind::Binary => "bytes".to_string(),
            TypeKind::Any => "_t.Any".to_string(),
            TypeKind::FreeFormObject => "dict[str, _t.Any]".to_string(),
            TypeKind::Array(inner) => format!("list[{}]", self.py_type(inner)),
            TypeKind::Tuple(items) => {
                if items.is_empty() {
                    "tuple[()]".to_string()
                } else {
                    let parts: Vec<String> = items.iter().map(|i| self.py_type(i)).collect();
                    format!("tuple[{}]", parts.join(", "))
                }
            }
            TypeKind::Map(inner) => format!("dict[str, {}]", self.py_type(inner)),
            TypeKind::Model(n) => self.model_name(n),
            TypeKind::Enum(e) => e.name.clone(),
            TypeKind::Const(lit) => match lit {
                EnumLiteral::Str(s) => format!("_t.Literal[{}]", dq_string(s)),
                EnumLiteral::Int(i) => format!("_t.Literal[{i}]"),
                EnumLiteral::Num(_) => "float".to_string(),
                EnumLiteral::Bool(true) => "_t.Literal[True]".to_string(),
                EnumLiteral::Bool(false) => "_t.Literal[False]".to_string(),
            },
        };
        if t.nullable && !matches!(t.kind, TypeKind::Any) {
            format!("{base} | None")
        } else {
            base
        }
    }

    fn py_param_type(&self, t: &TypeRef, required: bool) -> String {
        let base = self.py_type(&TypeRef::new(t.kind.clone()));
        if (!required || t.nullable) && base != "_t.Any" {
            format!("{base} | None")
        } else {
            base
        }
    }

    fn needs_decode(&self, t: &TypeRef) -> bool {
        match &t.kind {
            TypeKind::Date
            | TypeKind::DateTime
            | TypeKind::Decimal
            | TypeKind::Model(_)
            | TypeKind::Enum(_) => true,
            TypeKind::Array(i) | TypeKind::Map(i) => self.needs_decode(i),
            TypeKind::Tuple(_) => true,
            _ => false,
        }
    }

    fn decode_expr(&self, t: &TypeRef, expr: &str, depth: usize) -> String {
        let inner = match &t.kind {
            TypeKind::Date => format!("_serde.parse_date({expr})"),
            TypeKind::DateTime => format!("_serde.parse_datetime({expr})"),
            TypeKind::Decimal => format!("_serde.parse_decimal({expr})"),
            TypeKind::Model(n) => format!("{}.from_dict({expr})", self.model_name(n)),
            TypeKind::Enum(e) => format!("{}.from_dict({expr})", e.name),
            TypeKind::Array(i) if self.needs_decode(i) => {
                let v = format!("_item{depth}");
                format!("[{} for {v} in {expr}]", self.decode_expr(i, &v, depth + 1))
            }
            TypeKind::Tuple(items) => {
                if items.is_empty() {
                    "()".to_string()
                } else {
                    let parts: Vec<String> = items
                        .iter()
                        .enumerate()
                        .map(|(idx, it)| {
                            let slot = format!("{expr}[{idx}]");
                            self.decode_expr(it, &slot, depth + 1)
                        })
                        .collect();
                    match parts.as_slice() {
                        [only] => format!("({only},)"),
                        many => format!("({})", many.join(", ")),
                    }
                }
            }
            TypeKind::Map(i) if self.needs_decode(i) => {
                let k = format!("_k{depth}");
                let v = format!("_v{depth}");
                format!(
                    "{{{k}: {} for {k}, {v} in {expr}.items()}}",
                    self.decode_expr(i, &v, depth + 1)
                )
            }
            _ => return expr.to_string(),
        };
        if t.nullable && depth > 0 {
            format!("(None if {expr} is None else {inner})")
        } else {
            inner
        }
    }

    fn collect_model_imports_for_types(
        &self,
        types: &[&TypeRef],
        self_ir_name: Option<&str>,
    ) -> (BTreeSet<String>, BTreeMap<String, BTreeSet<String>>) {
        let mut model_refs = BTreeSet::new();
        let mut foreign_enums: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for t in types {
            let mut refs = Vec::new();
            t.model_refs(&mut refs);
            for r in refs {
                if self_ir_name != Some(r) {
                    model_refs.insert(r.to_string());
                }
            }
            let mut enums = Vec::new();
            t.inline_enums(&mut enums);
            for e in enums {
                if let Some((owner, _)) = self.enum_owner.get(&e.name) {
                    if self_ir_name != Some(owner.as_str()) {
                        foreign_enums
                            .entry(owner.clone())
                            .or_default()
                            .insert(e.name.clone());
                    }
                }
            }
        }
        (model_refs, foreign_enums)
    }

    fn enum_decl(&self, c: &mut Code, name: &str, e: &EnumModel, description: Option<&str>) {
        let base = match e.base {
            EnumBase::String => "str, _enum.Enum",
            EnumBase::Integer => "int, _enum.Enum",
            EnumBase::Number | EnumBase::Boolean => "_enum.Enum",
        };
        c.line(format!("class {name}({base}):"));
        c.indent();
        if let Some(d) = description {
            c.line(format!("\"\"\"{}\"\"\"", comment_text(d)));
        }
        let mut used = BTreeSet::new();
        for v in &e.values {
            let member = dedupe(
                &enum_member_screaming(&v.as_text(), v.is_numeric()),
                &mut used,
            );
            c.line(format!("{member} = {}", py_literal(v)));
        }
        if e.values.is_empty() {
            c.line("pass");
        }
        c.blank();
        c.line("@classmethod");
        c.line(format!("def from_dict(cls, obj: _t.Any) -> {name}:"));
        c.indent();
        c.line("if isinstance(obj, cls):");
        c.indent();
        c.line("return obj");
        c.dedent();
        c.line("return cls(obj)");
        c.dedent();
        c.blank();
        c.line("def to_dict(self) -> _t.Any:");
        c.indent();
        c.line("return self.value");
        c.dedent();
        c.dedent();
        c.blank();
    }

    fn model_file(&self, cls: &str, dict_name: Option<&str>, model: &Model) -> String {
        match &model.kind {
            ModelKind::Enum(e) => self.enum_file(cls, model, e),
            ModelKind::Object(o) => self.object_file(cls, dict_name, model, o),
            ModelKind::Union(u) => self.union_file(cls, model, u),
        }
    }

    fn enum_file(&self, cls: &str, model: &Model, e: &EnumModel) -> String {
        let mut c = Code::new("    ");
        self.header(&mut c);
        c.line("from __future__ import annotations");
        c.blank();
        c.line("import enum as _enum");
        c.line("import typing as _t");
        c.blank();
        self.enum_decl(&mut c, cls, e, model.description.as_deref());
        c.finish()
    }

    fn object_file(
        &self,
        cls: &str,
        dict_name: Option<&str>,
        model: &Model,
        o: &ObjectModel,
    ) -> String {
        let mut c = Code::new("    ");
        self.header(&mut c);
        c.line("from __future__ import annotations");
        c.blank();
        c.line("import dataclasses as _dc");
        c.line("import datetime as _datetime");
        c.line("import decimal as _decimal");
        c.line("import enum as _enum");
        c.line("import json as _json");
        c.line("import typing as _t");
        c.blank();
        c.line(format!("from {} import serde as _serde", self.pkg));
        c.line(format!("from {} import server as _server", self.pkg));

        // Deduplicate field names; required fields first for Python @dataclass rules.
        let mut used_fields = BTreeSet::new();
        let mut named_props: Vec<(String, &Property)> = o
            .properties
            .iter()
            .map(|p| {
                let mut f = py_identifier(&p.name);
                if matches!(
                    f.as_str(),
                    "from_dict" | "to_dict" | "to_json" | "from_json" | "additional_properties"
                ) {
                    f = format!("var_{f}");
                }
                (dedupe(&f, &mut used_fields), p)
            })
            .collect();
        let mut ordered: Vec<(String, &Property)> = Vec::with_capacity(named_props.len());
        for item in &named_props {
            if item.1.required {
                ordered.push(item.clone());
            }
        }
        for item in named_props.drain(..) {
            if !item.1.required {
                ordered.push(item);
            }
        }

        let mut all_types: Vec<&TypeRef> = ordered.iter().map(|(_, p)| &p.ty).collect();
        if let Some(ap) = &o.additional_properties {
            all_types.push(ap);
        }
        let (model_refs, foreign_enums) =
            self.collect_model_imports_for_types(&all_types, Some(&model.name));

        let mut own_enums: BTreeMap<String, &InlineEnum> = BTreeMap::new();
        for t in &all_types {
            let mut found = Vec::new();
            t.inline_enums(&mut found);
            for e in found {
                match self.enum_owner.get(&e.name) {
                    Some((owner, _)) if owner != &model.name => {}
                    _ => {
                        own_enums.insert(e.name.clone(), e);
                    }
                }
            }
        }

        if !model_refs.is_empty() || !foreign_enums.is_empty() {
            c.blank();
            c.line("if _t.TYPE_CHECKING:");
            c.indent();
            for r in &model_refs {
                c.line(format!(
                    "from {}.models.{} import {}",
                    self.pkg,
                    self.model_module(r),
                    self.model_name(r)
                ));
            }
            for (owner, names) in &foreign_enums {
                let list: Vec<&str> = names.iter().map(String::as_str).collect();
                c.line(format!(
                    "from {}.models.{} import {}",
                    self.pkg,
                    self.model_module(owner),
                    list.join(", ")
                ));
            }
            c.dedent();
        }
        c.blank();

        for (ename, e) in &own_enums {
            self.enum_decl(&mut c, ename, &e.values, None);
        }

        // Companion TypedDict (functional syntax supports arbitrary wire keys & avoids forward-ref NameError)
        if let Some(td) = dict_name {
            c.line(format!("{td} = _t.TypedDict("));
            c.indent();
            c.line(format!("{},", dq_string(td)));
            c.line("{");
            c.indent();
            for (_, p) in &ordered {
                let ty = self.py_type(&p.ty);
                c.line(format!("{}: {},", dq_string(&p.name), dq_string(&ty)));
            }
            c.dedent();
            c.line("},");
            c.line("total=False,");
            c.dedent();
            c.line(")");
            c.blank();
        }

        // Dataclass model
        c.line("@_dc.dataclass");
        c.line(format!("class {cls}:"));
        c.indent();
        if let Some(d) = &model.description {
            c.line(format!("\"\"\"{}\"\"\"", comment_text(d)));
            c.blank();
        }
        for (fname, p) in &ordered {
            let ty = self.py_type(&p.ty);
            if p.required {
                c.line(format!("{fname}: {ty}"));
            } else if ty.ends_with("| None") || ty == "_t.Any" {
                c.line(format!("{fname}: {ty} = None"));
            } else {
                c.line(format!("{fname}: {ty} | None = None"));
            }
        }
        if let Some(ap) = &o.additional_properties {
            c.line(format!(
                "additional_properties: dict[str, {}] = _dc.field(default_factory=dict)",
                self.py_type(ap)
            ));
        }
        if ordered.is_empty() && o.additional_properties.is_none() {
            c.line("pass");
        }
        c.blank();

        let required_wire_keys: Vec<String> = ordered
            .iter()
            .filter(|(_, p)| p.required)
            .map(|(_, p)| dq_string(&p.name))
            .collect();

        // from_dict with required-field validation
        c.line("@classmethod");
        c.line(format!("def from_dict(cls, obj: _t.Any) -> {cls}:"));
        c.indent();
        c.line("if isinstance(obj, cls):");
        c.indent();
        c.line("return obj");
        c.dedent();
        c.line("if not isinstance(obj, dict):");
        c.indent();
        c.line(format!(
            "raise _server.ValidationError({} + type(obj).__name__)",
            dq_string(&format!("Expected JSON object for {cls}, got "))
        ));
        c.dedent();
        if !required_wire_keys.is_empty() {
            let tuple_lit = match required_wire_keys.as_slice() {
                [only] => format!("({only},)"),
                many => format!("({})", many.join(", ")),
            };
            c.line(format!(
                "_server.validate_required_keys(obj, {tuple_lit}, {})",
                dq_string(cls)
            ));
        }
        for r in &model_refs {
            c.line(format!(
                "from {}.models.{} import {}",
                self.pkg,
                self.model_module(r),
                self.model_name(r)
            ));
        }
        for (owner, names) in &foreign_enums {
            let list: Vec<&str> = names.iter().map(String::as_str).collect();
            c.line(format!(
                "from {}.models.{} import {}",
                self.pkg,
                self.model_module(owner),
                list.join(", ")
            ));
        }
        if o.additional_properties.is_some() {
            let known: Vec<String> = ordered.iter().map(|(_, p)| dq_string(&p.name)).collect();
            c.line(format!("_known = {{{}}}", known.join(", ")));
            if let Some(ap) = &o.additional_properties {
                let ap_dec = self.decode_expr(ap, "_v", 1);
                c.line(format!(
                    "_extra = {{_k: {ap_dec} for _k, _v in obj.items() if _k not in _known}}"
                ));
            }
        }
        c.line("return cls(");
        c.indent();
        for (fname, p) in &ordered {
            let key = dq_string(&p.name);
            let get = format!("obj.get({key})");
            let dec = self.decode_expr(&TypeRef::new(p.ty.kind.clone()), &get, 0);
            let expr = if !self.needs_decode(&p.ty) {
                get
            } else {
                format!("None if {get} is None else {dec}")
            };
            c.line(format!("{fname}={expr},"));
        }
        if o.additional_properties.is_some() {
            c.line("additional_properties=_extra,");
        }
        c.dedent();
        c.line(")");
        c.dedent();
        c.blank();

        // to_dict
        c.line("def to_dict(self) -> dict[str, _t.Any]:");
        c.indent();
        c.line("_out: dict[str, _t.Any] = {}");
        if o.additional_properties.is_some() {
            c.line("for _k, _v in self.additional_properties.items():");
            c.indent();
            c.line("_out[_k] = _serde.to_jsonable(_v)");
            c.dedent();
        }
        for (fname, p) in &ordered {
            let key = dq_string(&p.name);
            if p.required {
                c.line(format!("_out[{key}] = _serde.to_jsonable(self.{fname})"));
            } else {
                c.line(format!("if self.{fname} is not None:"));
                c.indent();
                c.line(format!("_out[{key}] = _serde.to_jsonable(self.{fname})"));
                c.dedent();
            }
        }
        c.line("return _out");
        c.dedent();
        c.blank();

        c.line("def to_json(self) -> str:");
        c.indent();
        c.line("return _json.dumps(self.to_dict())");
        c.dedent();
        c.blank();

        c.line("@classmethod");
        c.line(format!("def from_json(cls, json_str: str) -> {cls}:"));
        c.indent();
        c.line("return cls.from_dict(_json.loads(json_str))");
        c.dedent();

        c.dedent();
        c.finish()
    }

    fn union_file(&self, cls: &str, model: &Model, u: &UnionModel) -> String {
        let mut c = Code::new("    ");
        self.header(&mut c);
        c.line("from __future__ import annotations");
        c.blank();
        c.line("import dataclasses as _dc");
        c.line("import datetime as _datetime");
        c.line("import decimal as _decimal");
        c.line("import enum as _enum");
        c.line("import json as _json");
        c.line("import typing as _t");
        c.blank();
        c.line(format!("from {} import serde as _serde", self.pkg));

        let variant_refs: Vec<&TypeRef> = u.variants.iter().collect();
        let (mut model_refs, foreign_enums) =
            self.collect_model_imports_for_types(&variant_refs, Some(&model.name));
        let mut own_enums: BTreeMap<String, &InlineEnum> = BTreeMap::new();
        for t in &variant_refs {
            let mut found = Vec::new();
            t.inline_enums(&mut found);
            for e in found {
                match self.enum_owner.get(&e.name) {
                    Some((owner, _)) if owner != &model.name => {}
                    _ => {
                        own_enums.insert(e.name.clone(), e);
                    }
                }
            }
        }
        if let Some(d) = &u.discriminator {
            for (_, m) in &d.mapping {
                if m != &model.name {
                    model_refs.insert(m.clone());
                }
            }
        }
        if !model_refs.is_empty() || !foreign_enums.is_empty() {
            c.blank();
            c.line("if _t.TYPE_CHECKING:");
            c.indent();
            for r in &model_refs {
                c.line(format!(
                    "from {}.models.{} import {}",
                    self.pkg,
                    self.model_module(r),
                    self.model_name(r)
                ));
            }
            for (owner, names) in &foreign_enums {
                let list: Vec<&str> = names.iter().map(String::as_str).collect();
                c.line(format!(
                    "from {}.models.{} import {}",
                    self.pkg,
                    self.model_module(owner),
                    list.join(", ")
                ));
            }
            c.dedent();
        }
        c.blank();

        for (ename, e) in &own_enums {
            self.enum_decl(&mut c, ename, &e.values, None);
        }

        let mut seen_vtypes = BTreeSet::new();
        let mut variant_types = Vec::new();
        for v in &u.variants {
            let vt = self.py_type(v);
            if seen_vtypes.insert(vt.clone()) {
                variant_types.push(vt);
            }
        }
        let actual_ty = if variant_types.is_empty() {
            "_t.Any".to_string()
        } else {
            format!("{} | None", variant_types.join(" | "))
        };

        c.line("@_dc.dataclass");
        c.line(format!("class {cls}:"));
        c.indent();
        if let Some(d) = &model.description {
            c.line(format!("\"\"\"{}\"\"\"", comment_text(d)));
            c.blank();
        }
        c.line(format!("actual_instance: {actual_ty} = None"));
        c.blank();

        c.line("@classmethod");
        c.line(format!("def from_dict(cls, obj: _t.Any) -> {cls}:"));
        c.indent();
        c.line("if isinstance(obj, cls):");
        c.indent();
        c.line("return obj");
        c.dedent();
        for r in &model_refs {
            c.line(format!(
                "from {}.models.{} import {}",
                self.pkg,
                self.model_module(r),
                self.model_name(r)
            ));
        }
        for (owner, names) in &foreign_enums {
            let list: Vec<&str> = names.iter().map(String::as_str).collect();
            c.line(format!(
                "from {}.models.{} import {}",
                self.pkg,
                self.model_module(owner),
                list.join(", ")
            ));
        }
        if let Some(d) = u.discriminator.as_ref().filter(|d| !d.mapping.is_empty()) {
            c.line(format!(
                "if isinstance(obj, dict) and {} in obj:",
                dq_string(&d.property)
            ));
            c.indent();
            c.line(format!("_disc = str(obj[{}])", dq_string(&d.property)));
            for (disc_val, target_model) in &d.mapping {
                c.line(format!("if _disc == {}:", dq_string(disc_val)));
                c.indent();
                c.line(format!(
                    "return cls(actual_instance={}.from_dict(obj))",
                    self.model_name(target_model)
                ));
                c.dedent();
            }
            c.dedent();
        }
        for v in &u.variants {
            if let Some(m) = v.model_name() {
                c.line("try:");
                c.indent();
                c.line(format!(
                    "return cls(actual_instance={}.from_dict(obj))",
                    self.model_name(m)
                ));
                c.dedent();
                c.line("except Exception:");
                c.indent();
                c.line("pass");
                c.dedent();
            }
        }
        c.line("return cls(actual_instance=obj)");
        c.dedent();
        c.blank();

        c.line("def to_dict(self) -> _t.Any:");
        c.indent();
        c.line("return _serde.to_jsonable(self.actual_instance)");
        c.dedent();
        c.blank();

        c.line("def to_json(self) -> str:");
        c.indent();
        c.line("return _json.dumps(self.to_dict())");
        c.dedent();

        c.dedent();
        c.finish()
    }

    fn api_enum_owners(
        &self,
        groups: &BTreeMap<String, Vec<&Operation>>,
        api_meta: &BTreeMap<String, (String, String, String)>,
    ) -> BTreeMap<String, (String, InlineEnum)> {
        let mut out = BTreeMap::new();
        for (tag, ops) in groups {
            let module = api_meta
                .get(tag)
                .map(|(_, m, _)| m.clone())
                .unwrap_or_else(|| "default_api".to_string());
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
                if let Some(s) = &op.success {
                    if let Some(t) = &s.ty {
                        t.inline_enums(&mut found);
                    }
                }
                for e in found {
                    if !self.enum_owner.contains_key(&e.name) {
                        out.entry(e.name.clone())
                            .or_insert_with(|| (module.clone(), e.clone()));
                    }
                }
            }
        }
        out
    }

    fn build_params<'b>(&self, op: &'b Operation) -> Vec<PyParam<'b>> {
        let mut used = BTreeSet::new();
        used.insert("self".to_string());
        used.insert("req".to_string());
        let mut params = Vec::new();
        for p in &op.params {
            let mut n = py_identifier(&p.name);
            if n == "self" {
                n = "param_self".to_string();
            }
            let name = dedupe(&n, &mut used);
            params.push(PyParam {
                name,
                required: p.required,
                ty: p.ty.clone(),
                slot: PySlot::Param(p),
            });
        }
        if let Some(b) = &op.body {
            match b.kind {
                BodyKind::Json | BodyKind::Text | BodyKind::Binary => {
                    let ty = b.ty.clone().unwrap_or_else(|| match b.kind {
                        BodyKind::Binary => TypeRef::new(TypeKind::Binary),
                        BodyKind::Text => TypeRef::new(TypeKind::String),
                        _ => TypeRef::any(),
                    });
                    let base = if b.param_name.is_empty() {
                        "body".to_string()
                    } else {
                        py_identifier(&b.param_name)
                    };
                    let name = dedupe(&base, &mut used);
                    params.push(PyParam {
                        name,
                        required: b.required,
                        ty,
                        slot: PySlot::Body(b),
                    });
                }
                BodyKind::Multipart | BodyKind::FormUrlEncoded => {
                    for f in &b.form_fields {
                        let name = dedupe(&py_identifier(&f.name), &mut used);
                        params.push(PyParam {
                            name,
                            required: f.required,
                            ty: f.ty.clone(),
                            slot: PySlot::Form(f),
                        });
                    }
                }
            }
        }
        // Required parameters before optional parameters (valid Python signature).
        let mut ordered = Vec::with_capacity(params.len());
        for p in &params {
            if p.required {
                ordered.push(PyParam {
                    name: p.name.clone(),
                    required: p.required,
                    ty: p.ty.clone(),
                    slot: match p.slot {
                        PySlot::Param(x) => PySlot::Param(x),
                        PySlot::Body(x) => PySlot::Body(x),
                        PySlot::Form(x) => PySlot::Form(x),
                    },
                });
            }
        }
        for p in params {
            if !p.required {
                ordered.push(p);
            }
        }
        ordered
    }

    fn coerce_scalar_expr(&self, wire_name: &str, ty: &TypeRef, raw_expr: &str) -> String {
        let wn = dq_string(wire_name);
        match &ty.kind {
            TypeKind::Integer | TypeKind::Long => {
                format!("_server.parse_param_int({wn}, {raw_expr})")
            }
            TypeKind::Float | TypeKind::Double | TypeKind::Number => {
                format!("_server.parse_param_float({wn}, {raw_expr})")
            }
            TypeKind::Boolean => format!("_server.parse_param_bool({wn}, {raw_expr})"),
            TypeKind::Date => format!("_server.parse_param_date({wn}, {raw_expr})"),
            TypeKind::DateTime => format!("_server.parse_param_datetime({wn}, {raw_expr})"),
            TypeKind::Decimal => format!("_server.parse_param_decimal({wn}, {raw_expr})"),
            TypeKind::Enum(e) => format!("_server.parse_param_enum({wn}, {raw_expr}, {})", e.name),
            TypeKind::Model(n)
                if matches!(self.ir.model(n).map(|m| &m.kind), Some(ModelKind::Enum(_))) =>
            {
                format!(
                    "_server.parse_param_enum({wn}, {raw_expr}, {})",
                    self.model_name(n)
                )
            }
            _ => raw_expr.to_string(),
        }
    }

    fn api_file(
        &self,
        cls: &str,
        module: &str,
        reg_fn: &str,
        ops: &[&Operation],
        api_enum_owner: &BTreeMap<String, (String, InlineEnum)>,
    ) -> (String, Vec<(String, String)>) {
        let mut c = Code::new("    ");
        self.header(&mut c);
        c.line("from __future__ import annotations");
        c.blank();
        c.line("import abc as _abc");
        c.line("import datetime as _datetime");
        c.line("import decimal as _decimal");
        c.line("import enum as _enum");
        c.line("import typing as _t");
        c.blank();
        c.line(format!("from {} import serde as _serde", self.pkg));
        c.line(format!("from {} import server as _server", self.pkg));

        // Collect all types referenced in this API module.
        let mut all_types: Vec<&TypeRef> = Vec::new();
        for op in ops {
            for p in &op.params {
                all_types.push(&p.ty);
            }
            if let Some(b) = &op.body {
                if let Some(t) = &b.ty {
                    all_types.push(t);
                }
                for f in &b.form_fields {
                    all_types.push(&f.ty);
                }
            }
            if let Some(s) = &op.success {
                if let Some(t) = &s.ty {
                    all_types.push(t);
                }
            }
        }
        let (model_refs, model_enums) = self.collect_model_imports_for_types(&all_types, None);
        let mut own_enums: BTreeMap<String, &InlineEnum> = BTreeMap::new();
        let mut foreign_api_enums: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for t in &all_types {
            let mut found = Vec::new();
            t.inline_enums(&mut found);
            for e in found {
                if self.enum_owner.contains_key(&e.name) {
                    continue;
                }
                match api_enum_owner.get(&e.name) {
                    Some((owner_mod, _)) if owner_mod != module => {
                        foreign_api_enums
                            .entry(owner_mod.clone())
                            .or_default()
                            .insert(e.name.clone());
                    }
                    _ => {
                        own_enums.insert(e.name.clone(), e);
                    }
                }
            }
        }

        for r in &model_refs {
            c.line(format!(
                "from {}.models.{} import {}",
                self.pkg,
                self.model_module(r),
                self.model_name(r)
            ));
        }
        for (owner, names) in &model_enums {
            let list: Vec<&str> = names.iter().map(String::as_str).collect();
            c.line(format!(
                "from {}.models.{} import {}",
                self.pkg,
                self.model_module(owner),
                list.join(", ")
            ));
        }
        for (owner_mod, names) in &foreign_api_enums {
            let list: Vec<&str> = names.iter().map(String::as_str).collect();
            c.line(format!(
                "from {}.apis.{owner_mod} import {}",
                self.pkg,
                list.join(", ")
            ));
        }
        c.blank();

        for (ename, e) in &own_enums {
            self.enum_decl(&mut c, ename, &e.values, None);
        }

        // Handler interface (ABC with default 501 Not Implemented methods)
        c.line(format!("class {cls}(_abc.ABC):"));
        c.indent();
        c.line(format!(
            "\"\"\"Handler interface for `{cls}` operations. Override methods to implement endpoints.\"\"\""
        ));
        c.blank();

        let mut used_methods = BTreeSet::new();
        let mut method_map: Vec<(String, String)> = Vec::new();
        let mut op_plans: Vec<(&Operation, String, Vec<PyParam<'_>>)> = Vec::new();

        for op in ops {
            let mname = dedupe(&method_name(&op.operation_id), &mut used_methods);
            method_map.push((op.operation_id.clone(), mname.clone()));
            let params = self.build_params(op);

            let ret_ty = match op.success.as_ref().and_then(|s| s.ty.as_ref()) {
                Some(t) => format!("{} | _server.Response", self.py_type(t)),
                None => match op.success.as_ref().map(|s| s.kind) {
                    Some(ResponseKind::Binary) => "bytes | _server.Response".to_string(),
                    Some(ResponseKind::Text) => "str | _server.Response".to_string(),
                    Some(ResponseKind::Json) => "_t.Any".to_string(),
                    Some(ResponseKind::Empty) | None => "None | _server.Response".to_string(),
                },
            };

            if params.is_empty() {
                c.line(format!("def {mname}(self) -> {ret_ty}:"));
            } else {
                c.line(format!("def {mname}("));
                c.indent();
                c.line("self,");
                for p in &params {
                    let pty = self.py_param_type(&p.ty, p.required);
                    if p.required {
                        c.line(format!("{}: {},", p.name, pty));
                    } else {
                        c.line(format!("{}: {} = None,", p.name, pty));
                    }
                }
                c.dedent();
                c.line(format!(") -> {ret_ty}:"));
            }
            c.indent();
            let doc = op
                .summary
                .as_deref()
                .map(comment_text)
                .unwrap_or_else(|| format!("{} {}", op.method, op.path));
            c.line(format!("\"\"\"{doc}\"\"\""));
            c.line(format!(
                "raise _server.NotImplementedApiError({})",
                dq_string(&op.operation_id)
            ));
            c.dedent();
            c.blank();

            op_plans.push((op, mname, params));
        }

        if op_plans.is_empty() {
            c.line("pass");
        }
        c.dedent();
        c.blank();

        // Route registration function wiring regex routes -> parameter extraction -> handler
        c.line(format!(
            "def {reg_fn}(router: _server.Router, handler: {cls}) -> None:"
        ));
        c.indent();
        c.line(format!(
            "\"\"\"Register all `{cls}` routes on ``router``.\"\"\""
        ));
        if op_plans.is_empty() {
            c.line("return None");
        }
        for (idx, (op, mname, params)) in op_plans.iter().enumerate() {
            let adapter = format!("_route_{idx}_{mname}");
            let default_status = default_success_status(op);
            let resp_kind = response_kind_str(op);

            c.line(format!(
                "def {adapter}(req: _server.Request) -> _server.Response:"
            ));
            c.indent();
            for p in params {
                match p.slot {
                    PySlot::Param(param) => {
                        let wn = dq_string(&param.name);
                        match param.location {
                            ParamLocation::Path => {
                                c.line(format!("_raw_{0} = req.path_params.get({wn})", p.name));
                                c.line(format!("if _raw_{0} is None:", p.name));
                                c.indent();
                                c.line(format!(
                                    "raise _server.ValidationError({})",
                                    dq_string(&format!("Missing path parameter '{}'", param.name))
                                ));
                                c.dedent();
                                let coerced = self.coerce_scalar_expr(
                                    &param.name,
                                    &p.ty,
                                    &format!("_raw_{}", p.name),
                                );
                                c.line(format!("{} = {coerced}", p.name));
                            }
                            ParamLocation::Query => {
                                if let TypeKind::Array(elem) = &p.ty.kind {
                                    let delim = match param.delimiter() {
                                        Some(d) => dq_string(d),
                                        None => "None".to_string(),
                                    };
                                    c.line(format!(
                                        "_raw_{0} = _server.split_delimited_values(req.query_list({wn}), {delim})",
                                        p.name
                                    ));
                                    if p.required {
                                        c.line(format!("if not _raw_{0}:", p.name));
                                        c.indent();
                                        c.line(format!(
                                            "raise _server.ValidationError({})",
                                            dq_string(&format!(
                                                "Missing required query parameter '{}'",
                                                param.name
                                            ))
                                        ));
                                        c.dedent();
                                        let item_c =
                                            self.coerce_scalar_expr(&param.name, elem, "_v");
                                        c.line(format!(
                                            "{0} = [{item_c} for _v in _raw_{0}]",
                                            p.name
                                        ));
                                    } else {
                                        let item_c =
                                            self.coerce_scalar_expr(&param.name, elem, "_v");
                                        c.line(format!(
                                            "{0} = [{item_c} for _v in _raw_{0}] if _raw_{0} else None",
                                            p.name
                                        ));
                                    }
                                } else {
                                    c.line(format!("_raw_{0} = req.query({wn})", p.name));
                                    if p.required {
                                        c.line(format!("if _raw_{0} is None:", p.name));
                                        c.indent();
                                        c.line(format!(
                                            "raise _server.ValidationError({})",
                                            dq_string(&format!(
                                                "Missing required query parameter '{}'",
                                                param.name
                                            ))
                                        ));
                                        c.dedent();
                                        let coerced = self.coerce_scalar_expr(
                                            &param.name,
                                            &p.ty,
                                            &format!("_raw_{}", p.name),
                                        );
                                        c.line(format!("{} = {coerced}", p.name));
                                    } else {
                                        let coerced = self.coerce_scalar_expr(
                                            &param.name,
                                            &p.ty,
                                            &format!("_raw_{}", p.name),
                                        );
                                        c.line(format!(
                                            "{0} = None if _raw_{0} is None else {coerced}",
                                            p.name
                                        ));
                                    }
                                }
                            }
                            ParamLocation::Header => {
                                c.line(format!("_raw_{0} = req.header({wn})", p.name));
                                if p.required {
                                    c.line(format!("if _raw_{0} is None:", p.name));
                                    c.indent();
                                    c.line(format!(
                                        "raise _server.ValidationError({})",
                                        dq_string(&format!(
                                            "Missing required header '{}'",
                                            param.name
                                        ))
                                    ));
                                    c.dedent();
                                    let coerced = self.coerce_scalar_expr(
                                        &param.name,
                                        &p.ty,
                                        &format!("_raw_{}", p.name),
                                    );
                                    c.line(format!("{} = {coerced}", p.name));
                                } else {
                                    let coerced = self.coerce_scalar_expr(
                                        &param.name,
                                        &p.ty,
                                        &format!("_raw_{}", p.name),
                                    );
                                    c.line(format!(
                                        "{0} = None if _raw_{0} is None else {coerced}",
                                        p.name
                                    ));
                                }
                            }
                            ParamLocation::Cookie => {
                                c.line(format!("_raw_{0} = req.cookies.get({wn})", p.name));
                                if p.required {
                                    c.line(format!("if _raw_{0} is None:", p.name));
                                    c.indent();
                                    c.line(format!(
                                        "raise _server.ValidationError({})",
                                        dq_string(&format!(
                                            "Missing required cookie '{}'",
                                            param.name
                                        ))
                                    ));
                                    c.dedent();
                                    let coerced = self.coerce_scalar_expr(
                                        &param.name,
                                        &p.ty,
                                        &format!("_raw_{}", p.name),
                                    );
                                    c.line(format!("{} = {coerced}", p.name));
                                } else {
                                    let coerced = self.coerce_scalar_expr(
                                        &param.name,
                                        &p.ty,
                                        &format!("_raw_{}", p.name),
                                    );
                                    c.line(format!(
                                        "{0} = None if _raw_{0} is None else {coerced}",
                                        p.name
                                    ));
                                }
                            }
                        }
                    }
                    PySlot::Body(b) => match b.kind {
                        BodyKind::Json => {
                            let req_flag = if p.required { "True" } else { "False" };
                            if self.needs_decode(&p.ty) {
                                let dec =
                                    self.decode_expr(&TypeRef::new(p.ty.kind.clone()), "_raw", 0);
                                c.line(format!(
                                    "{} = _server.decode_json_request(req, required={req_flag}, decoder=lambda _raw: {dec})",
                                    p.name
                                ));
                            } else {
                                c.line(format!(
                                    "{} = _server.decode_json_request(req, required={req_flag})",
                                    p.name
                                ));
                            }
                        }
                        BodyKind::Binary => {
                            if p.required {
                                c.line(format!("{} = req.body", p.name));
                            } else {
                                c.line(format!("{} = req.body if req.body else None", p.name));
                            }
                        }
                        BodyKind::Text => {
                            if p.required {
                                c.line(format!("{} = req.text()", p.name));
                            } else {
                                c.line(format!("{} = req.text() if req.body else None", p.name));
                            }
                        }
                        BodyKind::Multipart | BodyKind::FormUrlEncoded => {}
                    },
                    PySlot::Form(f) => {
                        let wn = dq_string(&f.name);
                        c.line(format!("_form_{0} = req.form().get({wn})", p.name));
                        if p.required {
                            c.line(format!("if not _form_{0}:", p.name));
                            c.indent();
                            c.line(format!(
                                "raise _server.ValidationError({})",
                                dq_string(&format!("Missing required form field '{}'", f.name))
                            ));
                            c.dedent();
                            let coerced = self.coerce_scalar_expr(
                                &f.name,
                                &p.ty,
                                &format!("_form_{}[0]", p.name),
                            );
                            c.line(format!("{} = {coerced}", p.name));
                        } else {
                            let coerced = self.coerce_scalar_expr(
                                &f.name,
                                &p.ty,
                                &format!("_form_{}[0]", p.name),
                            );
                            c.line(format!("{0} = {coerced} if _form_{0} else None", p.name));
                        }
                    }
                }
            }

            let call_args: Vec<String> = params
                .iter()
                .map(|p| format!("{}={}", p.name, p.name))
                .collect();
            c.line(format!(
                "_result = handler.{mname}({})",
                call_args.join(", ")
            ));
            c.line(format!(
                "return _server.coerce_handler_result(_result, default_status={default_status}, response_kind={})",
                dq_string(resp_kind)
            ));
            c.dedent();
            c.line(format!(
                "router.add_route({}, {}, {}, {adapter})",
                dq_string(&op.method),
                dq_string(&op.path),
                dq_string(&op.operation_id)
            ));
        }
        c.dedent();
        c.blank();

        (c.finish(), method_map)
    }

    fn router_file(&self, api_meta: &BTreeMap<String, (String, String, String)>) -> String {
        let mut c = Code::new("    ");
        self.header(&mut c);
        c.line("from __future__ import annotations");
        c.blank();
        c.line(format!("from {} import server as _server", self.pkg));
        for (cls, module, reg_fn) in api_meta.values() {
            c.line(format!(
                "from {}.apis.{module} import {cls}, {reg_fn}",
                self.pkg
            ));
        }
        c.blank();

        let mut used_arg = BTreeSet::new();
        used_arg.insert("base_path".to_string());
        used_arg.insert("host".to_string());
        used_arg.insert("port".to_string());
        used_arg.insert("quiet".to_string());
        let mut tag_args: Vec<(String, String, String)> = Vec::new();
        for (tag, (cls, _module, reg_fn)) in api_meta {
            let arg = dedupe(&py_identifier(tag), &mut used_arg);
            tag_args.push((arg, cls.clone(), reg_fn.clone()));
        }

        c.line("def build_router(");
        c.indent();
        c.line("*,");
        c.line("base_path: str = \"\",");
        for (arg, cls, _) in &tag_args {
            c.line(format!("{arg}: {cls} | None = None,"));
        }
        c.dedent();
        c.line(") -> _server.Router:");
        c.indent();
        c.line("\"\"\"Build a :class:`Router` with all registered API tag handlers.\"\"\"");
        c.line("router = _server.Router(base_path=base_path)");
        for (arg, cls, reg_fn) in &tag_args {
            c.line(format!(
                "{reg_fn}(router, {arg} if {arg} is not None else {cls}())"
            ));
        }
        c.line("return router");
        c.dedent();
        c.blank();

        c.line("def create_app(");
        c.indent();
        c.line("*,");
        c.line("host: str = \"127.0.0.1\",");
        c.line("port: int = 0,");
        c.line("quiet: bool = True,");
        c.line("base_path: str = \"\",");
        for (arg, cls, _) in &tag_args {
            c.line(format!("{arg}: {cls} | None = None,"));
        }
        c.dedent();
        c.line(") -> _server.OpenApiServer:");
        c.indent();
        c.line("\"\"\"Create a bound zero-dependency :class:`OpenApiServer`.\"\"\"");
        c.line("router = build_router(");
        c.indent();
        c.line("base_path=base_path,");
        for (arg, _, _) in &tag_args {
            c.line(format!("{arg}={arg},"));
        }
        c.dedent();
        c.line(")");
        c.line("return _server.create_server(router, host=host, port=port, quiet=quiet)");
        c.dedent();

        c.finish()
    }

    fn main_file(&self) -> String {
        let mut c = Code::new("    ");
        self.header(&mut c);
        c.line("from __future__ import annotations");
        c.blank();
        c.line("import argparse");
        c.line(format!("from {}.router import build_router", self.pkg));
        c.line(format!("from {}.server import serve", self.pkg));
        c.blank();
        c.line("def main() -> None:");
        c.indent();
        c.line("parser = argparse.ArgumentParser(description=\"Run zero-dependency OpenAPI stdlib HTTP server\")");
        c.line("parser.add_argument(\"--host\", default=\"127.0.0.1\")");
        c.line("parser.add_argument(\"--port\", type=int, default=8080)");
        c.line("parser.add_argument(\"--base-path\", default=\"\")");
        c.line("args = parser.parse_args()");
        c.line("router = build_router(base_path=args.base_path)");
        c.line("serve(router, host=args.host, port=args.port, quiet=False)");
        c.dedent();
        c.blank();
        c.line("if __name__ == \"__main__\":");
        c.indent();
        c.line("main()");
        c.dedent();
        c.finish()
    }

    fn pyproject(&self) -> String {
        format!(
            "[build-system]\nrequires = [\"setuptools>=61.0\"]\nbuild-backend = \"setuptools.build_meta\"\n\n[project]\nname = {}\nversion = {}\ndescription = {}\nrequires-python = \">=3.12\"\ndependencies = []\n\n[tool.setuptools.packages.find]\ninclude = [{}]\n",
            dq_string(&self.pkg),
            dq_string(&self.ir.version),
            dq_string(&self.ir.title),
            dq_string(&format!("{}*", self.pkg)),
        )
    }

    fn readme(&self, api_meta: &BTreeMap<String, (String, String, String)>) -> String {
        let mut s = format!(
            "# {} — Python 3.12+ Zero-Dependency Stdlib HTTP Server\n\nGenerated by [openapi-generator-rs](https://github.com/louismarie/openapi-generator-rs) from OpenAPI document version `{}`.\n\nZero external pip dependencies — runs out of the box on Python 3.12+ using `http.server.ThreadingHTTPServer`.\n\n## Quick Start\n\n```python\nfrom {} import build_router, serve\n\nrouter = build_router()\nserve(router, host=\"127.0.0.1\", port=8080)\n```\n\n## Handler Interfaces\n\n",
            self.ir.title, self.ir.version, self.pkg
        );
        for (cls, module, _) in api_meta.values() {
            s.push_str(&format!("- `{}.apis.{module}.{cls}`\n", self.pkg));
        }
        s.push_str("\n## Models\n\n");
        for cls in self.names.values() {
            s.push_str(&format!("- `{cls}`\n"));
        }
        s
    }
}

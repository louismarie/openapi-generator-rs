//! `python-httpx` generator: modern Python 3.10+ async SDK (`async def`, `httpx.AsyncClient`
//! with an automatic zero-dependency `asyncio` + `urllib.request` fallback adapter), strict PEP 484
//! / PEP 604 type hints, Pydantic-v2-compatible `@dataclass` + `TypedDict` models (plus optional
//! `library=pydantic-v2` mode), bearer/apiKey/basic/oauth2 auth helpers, `multipart/form-data`,
//! and OpenAPI 3.1.0 union / `const` / `prefixItems` tuple support.

use super::{banner_lines, model_inline_enums, Code};
use crate::error::Result;
use crate::ir::*;
use crate::naming::{
    comment_text, dedupe, dq_string, enum_member_screaming, pascal_case, py_identifier, snake_case,
    starts_with_digit, PY_KEYWORDS,
};
use crate::{GeneratedSdk, GeneratorOptions};
use std::collections::{BTreeMap, BTreeSet};

const ASYNC_API_CLIENT_PY: &str = include_str!("assets/async_api_client.py");
const EXCEPTIONS_PY: &str = include_str!("assets/exceptions.py");
const SERDE_PY: &str = include_str!("assets/serde.py");

const PY_MODEL_RESERVED: &[&str] = &[
    "ApiClient",
    "ApiException",
    "ApiKeyAuth",
    "AsyncApiClient",
    "AsyncTransport",
    "AuthHelper",
    "BaseModel",
    "BasicAuth",
    "BearerAuth",
    "ConfigDict",
    "Configuration",
    "Enum",
    "False",
    "Field",
    "HttpResponse",
    "HttpxTransport",
    "None",
    "StdlibAsyncTransport",
    "True",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HttpxModelStyle {
    Dataclass,
    PydanticV2,
}

impl HttpxModelStyle {
    fn from_opts(opts: &GeneratorOptions) -> Self {
        match opts
            .get("library")
            .map(|s| s.trim().to_ascii_lowercase())
            .as_deref()
        {
            Some("pydantic-v2") | Some("pydantic_v2") | Some("pydantic") | Some("pydantic2") => {
                HttpxModelStyle::PydanticV2
            }
            _ => HttpxModelStyle::Dataclass,
        }
    }
}

pub fn generate(ir: &Ir, opts: &GeneratorOptions) -> Result<GeneratedSdk> {
    let pkg = package_name(opts);
    let style = HttpxModelStyle::from_opts(opts);
    let ctx = PyHttpx::new(ir, &pkg, style);
    let mut files = BTreeMap::new();
    let banner = ctx.banner();

    files.insert(format!("{pkg}/configuration.py"), ctx.configuration_file());
    files.insert(
        format!("{pkg}/api_client.py"),
        ASYNC_API_CLIENT_PY
            .replace("{{BANNER}}", &banner)
            .replace("{{PACKAGE}}", &pkg),
    );
    files.insert(
        format!("{pkg}/exceptions.py"),
        EXCEPTIONS_PY.replace("{{BANNER}}", &banner),
    );
    files.insert(
        format!("{pkg}/serde.py"),
        SERDE_PY.replace("{{BANNER}}", &banner),
    );

    // models
    let mut models_init = Code::new("    ");
    ctx.header(&mut models_init);
    models_init.line("from __future__ import annotations");
    models_init.blank();
    let mut model_exports = Vec::new();
    for (ir_name, model) in &ir.models {
        let cls = ctx.model_name(ir_name);
        let module = ctx.model_module(ir_name);
        let content = ctx.model_file(&cls, model);
        files.insert(format!("{pkg}/models/{module}.py"), content);
        models_init.line(format!("from {pkg}.models.{module} import {cls}"));
        model_exports.push(cls);
    }
    models_init.blank();
    models_init.line("__all__ = [");
    models_init.indent();
    for cls in &model_exports {
        models_init.line(format!("{},", dq_string(cls)));
    }
    models_init.dedent();
    models_init.line("]");
    files.insert(format!("{pkg}/models/__init__.py"), models_init.finish());

    // apis
    let groups = ir.operations_by_tag();
    let mut used_api_mods = BTreeSet::new();
    let mut used_api_cls: BTreeSet<String> = ctx.names.values().cloned().collect();
    let mut api_meta: BTreeMap<String, (String, String)> = BTreeMap::new();
    for tag in groups.keys() {
        let cls = dedupe(&api_class_name(tag), &mut used_api_cls);
        let module = dedupe(&api_module_name(tag), &mut used_api_mods);
        api_meta.insert(tag.clone(), (cls, module));
    }
    let api_enum_owner = ctx.api_enum_owners(&groups, &api_meta);

    let mut operations = BTreeMap::new();
    let mut apis_init = Code::new("    ");
    ctx.header(&mut apis_init);
    apis_init.line("from __future__ import annotations");
    apis_init.blank();
    let mut api_exports = Vec::new();
    for (tag, ops) in &groups {
        let (cls, module) = api_meta
            .get(tag)
            .cloned()
            .unwrap_or_else(|| ("DefaultApi".to_string(), "default_api".to_string()));
        let (content, methods) = ctx.api_file(&cls, &module, ops, &api_enum_owner);
        for (op_id, method) in methods {
            operations.insert(op_id, method);
        }
        files.insert(format!("{pkg}/apis/{module}.py"), content);
        apis_init.line(format!("from {pkg}.apis.{module} import {cls}"));
        api_exports.push(cls);
    }
    apis_init.blank();
    apis_init.line("__all__ = [");
    apis_init.indent();
    for cls in &api_exports {
        apis_init.line(format!("{},", dq_string(cls)));
    }
    apis_init.dedent();
    apis_init.line("]");
    files.insert(format!("{pkg}/apis/__init__.py"), apis_init.finish());

    // top-level __init__.py
    let mut root_init = Code::new("    ");
    ctx.header(&mut root_init);
    root_init.line("from __future__ import annotations");
    root_init.blank();
    root_init.line(format!(
        "from {pkg}.api_client import ApiClient, AsyncApiClient, AsyncTransport, HttpResponse, HttpxTransport, StdlibAsyncTransport"
    ));
    root_init.line(format!(
        "from {pkg}.configuration import ApiKeyAuth, AuthHelper, BasicAuth, BearerAuth, Configuration"
    ));
    root_init.line(format!("from {pkg}.exceptions import ApiException"));
    for tag in groups.keys() {
        if let Some((cls, module)) = api_meta.get(tag) {
            root_init.line(format!("from {pkg}.apis.{module} import {cls}"));
        }
    }
    for ir_name in ir.models.keys() {
        let cls = ctx.model_name(ir_name);
        let module = ctx.model_module(ir_name);
        root_init.line(format!("from {pkg}.models.{module} import {cls}"));
    }
    root_init.blank();
    root_init.line("__all__ = [");
    root_init.indent();
    for sym in [
        "ApiClient",
        "ApiException",
        "ApiKeyAuth",
        "AsyncApiClient",
        "AsyncTransport",
        "AuthHelper",
        "BasicAuth",
        "BearerAuth",
        "Configuration",
        "HttpResponse",
        "HttpxTransport",
        "StdlibAsyncTransport",
    ] {
        root_init.line(format!("{},", dq_string(sym)));
    }
    for cls in &api_exports {
        root_init.line(format!("{},", dq_string(cls)));
    }
    for cls in &model_exports {
        root_init.line(format!("{},", dq_string(cls)));
    }
    root_init.dedent();
    root_init.line("]");
    files.insert(format!("{pkg}/__init__.py"), root_init.finish());

    files.insert(format!("{pkg}/py.typed"), String::new());
    files.insert("pyproject.toml".to_string(), ctx.pyproject());
    files.insert("README.md".to_string(), ctx.readme(&api_meta));

    Ok(GeneratedSdk {
        target: "python-httpx".to_string(),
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
        .unwrap_or("openapi_client");
    let mut name = snake_case(raw);
    if name.is_empty() {
        name = "openapi_client".to_string();
    }
    if starts_with_digit(&name) || PY_KEYWORDS.contains(&name.as_str()) {
        name = format!("pkg_{name}");
    }
    name
}

fn api_class_name(tag: &str) -> String {
    let p = pascal_case(tag);
    if p.is_empty() {
        "DefaultApi".to_string()
    } else if starts_with_digit(&p) {
        format!("Api{p}Api")
    } else {
        format!("{p}Api")
    }
}

fn api_module_name(tag: &str) -> String {
    let s = snake_case(tag);
    if s.is_empty() {
        "default_api".to_string()
    } else if starts_with_digit(&s) {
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
        m = format!("call_{m}");
    }
    m
}

fn model_symbol(ir_name: &str) -> String {
    if PY_MODEL_RESERVED.contains(&ir_name)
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

struct PyHttpx<'a> {
    ir: &'a Ir,
    pkg: String,
    style: HttpxModelStyle,
    names: BTreeMap<String, String>,
    modules: BTreeMap<String, String>,
    enum_owner: BTreeMap<String, (String, InlineEnum)>,
}

impl<'a> PyHttpx<'a> {
    fn new(ir: &'a Ir, pkg: &str, style: HttpxModelStyle) -> Self {
        let mut used_cls = BTreeSet::new();
        let mut used_mod = BTreeSet::new();
        let mut names = BTreeMap::new();
        let mut modules = BTreeMap::new();
        for ir_name in ir.models.keys() {
            let cls = dedupe(&model_symbol(ir_name), &mut used_cls);
            let module = dedupe(&model_module_name(&cls), &mut used_mod);
            names.insert(ir_name.clone(), cls);
            modules.insert(ir_name.clone(), module);
        }
        let enum_owner = model_inline_enums(ir);
        PyHttpx {
            ir,
            pkg: pkg.to_string(),
            style,
            names,
            modules,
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

    /// Python 3.10+ PEP 585 / PEP 604 type annotation.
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

    fn py_param_type(&self, t: &TypeRef, required: bool, is_file: bool) -> String {
        let base = if is_file {
            match &t.kind {
                TypeKind::Array(_) => "list[FileValue]".to_string(),
                _ => "FileValue".to_string(),
            }
        } else {
            self.py_type(&TypeRef::new(t.kind.clone()))
        };
        if (!required || t.nullable) && base != "_t.Any" {
            format!("{base} | None")
        } else {
            base
        }
    }

    fn configuration_file(&self) -> String {
        let mut c = Code::new("    ");
        self.header(&mut c);
        c.line("from __future__ import annotations");
        c.blank();
        c.line("import base64");
        c.line("import typing as _t");
        c.blank();
        c.line("AUTH_SETTINGS: dict[str, dict[str, str]] = {");
        c.indent();
        for (name, scheme) in &self.ir.security_schemes {
            let entry = match scheme {
                SecurityScheme::Bearer { .. } => "{\"type\": \"bearer\"}".to_string(),
                SecurityScheme::OAuth2 | SecurityScheme::OpenIdConnect => {
                    "{\"type\": \"oauth2\"}".to_string()
                }
                SecurityScheme::Basic => "{\"type\": \"basic\"}".to_string(),
                SecurityScheme::ApiKey {
                    name: key_name,
                    location,
                } => format!(
                    "{{\"type\": \"api_key\", \"key\": {}, \"in\": {}}}",
                    dq_string(key_name),
                    dq_string(location.as_str())
                ),
            };
            c.line(format!("{}: {entry},", dq_string(name)));
        }
        c.dedent();
        c.line("}");
        c.blank();
        c.blank();

        c.line("class AuthHelper(_t.Protocol):");
        c.indent();
        c.line("\"\"\"Composable request authenticator for bearer / apiKey / basic schemes.\"\"\"");
        c.blank();
        c.line("def apply(");
        c.indent();
        c.line("self,");
        c.line("headers: dict[str, str],");
        c.line("query: list[tuple[str, str]],");
        c.line("cookies: dict[str, str],");
        c.dedent();
        c.line(") -> None: ...");
        c.dedent();
        c.blank();
        c.blank();

        c.line("class BearerAuth:");
        c.indent();
        c.line("\"\"\"Applies an ``Authorization: Bearer <token>`` header.\"\"\"");
        c.blank();
        c.line("def __init__(self, token: str) -> None:");
        c.indent();
        c.line("self.token = token");
        c.dedent();
        c.blank();
        c.line("def apply(self, headers: dict[str, str], query: list[tuple[str, str]], cookies: dict[str, str]) -> None:");
        c.indent();
        c.line("if self.token:");
        c.indent();
        c.line("headers[\"Authorization\"] = f\"Bearer {self.token}\"");
        c.dedent();
        c.dedent();
        c.dedent();
        c.blank();
        c.blank();

        c.line("class BasicAuth:");
        c.indent();
        c.line("\"\"\"Applies an HTTP Basic ``Authorization`` header.\"\"\"");
        c.blank();
        c.line("def __init__(self, username: str, password: str) -> None:");
        c.indent();
        c.line("self.username = username");
        c.line("self.password = password");
        c.dedent();
        c.blank();
        c.line("def apply(self, headers: dict[str, str], query: list[tuple[str, str]], cookies: dict[str, str]) -> None:");
        c.indent();
        c.line("raw = f\"{self.username}:{self.password}\".encode(\"utf-8\")");
        c.line("headers[\"Authorization\"] = \"Basic \" + base64.b64encode(raw).decode(\"ascii\")");
        c.dedent();
        c.dedent();
        c.blank();
        c.blank();

        c.line("class ApiKeyAuth:");
        c.indent();
        c.line("\"\"\"Applies an API key into a request header, query parameter, or cookie.\"\"\"");
        c.blank();
        c.line("def __init__(");
        c.indent();
        c.line("self,");
        c.line("name: str,");
        c.line("value: str,");
        c.line("*,");
        c.line("location: _t.Literal[\"header\", \"query\", \"cookie\"] = \"header\",");
        c.line("prefix: str | None = None,");
        c.dedent();
        c.line(") -> None:");
        c.indent();
        c.line("self.name = name");
        c.line("self.value = value");
        c.line("self.location = location");
        c.line("self.prefix = prefix");
        c.dedent();
        c.blank();
        c.line("def apply(self, headers: dict[str, str], query: list[tuple[str, str]], cookies: dict[str, str]) -> None:");
        c.indent();
        c.line("formatted = f\"{self.prefix} {self.value}\" if self.prefix else self.value");
        c.line("if self.location == \"query\":");
        c.indent();
        c.line("query.append((self.name, formatted))");
        c.dedent();
        c.line("elif self.location == \"cookie\":");
        c.indent();
        c.line("cookies[self.name] = formatted");
        c.dedent();
        c.line("else:");
        c.indent();
        c.line("headers[self.name] = formatted");
        c.dedent();
        c.dedent();
        c.dedent();
        c.blank();
        c.blank();

        c.line("class Configuration:");
        c.indent();
        c.line("\"\"\"Async client configuration (host, credentials, timeout, TLS, default headers).\"\"\"");
        c.blank();
        c.line("def __init__(");
        c.indent();
        c.line("self,");
        c.line(format!("host: str = {},", dq_string(&self.ir.base_path)));
        c.line("api_key: dict[str, str] | None = None,");
        c.line("api_key_prefix: dict[str, str] | None = None,");
        c.line("username: str | None = None,");
        c.line("password: str | None = None,");
        c.line("access_token: str | None = None,");
        c.line("default_headers: dict[str, str] | None = None,");
        c.line("timeout: float | None = 30.0,");
        c.line("verify_ssl: bool = True,");
        c.line("auth_helpers: _t.Sequence[AuthHelper] | None = None,");
        c.dedent();
        c.line(") -> None:");
        c.indent();
        c.line("self.host = host");
        c.line("self.api_key: dict[str, str] = dict(api_key or {})");
        c.line("self.api_key_prefix: dict[str, str] = dict(api_key_prefix or {})");
        c.line("self.username = username");
        c.line("self.password = password");
        c.line("self.access_token = access_token");
        c.line("self.default_headers: dict[str, str] = dict(default_headers or {})");
        c.line("self.timeout = timeout");
        c.line("self.verify_ssl = verify_ssl");
        c.line("self.auth_helpers: list[AuthHelper] = list(auth_helpers or [])");
        c.dedent();
        c.blank();
        c.line("@classmethod");
        c.line(format!(
            "def with_bearer_auth(cls, token: str, host: str = {}) -> Configuration:",
            dq_string(&self.ir.base_path)
        ));
        c.indent();
        c.line("return cls(host=host, access_token=token)");
        c.dedent();
        c.blank();
        c.line("@classmethod");
        c.line(format!(
            "def with_oauth2(cls, token: str, host: str = {}) -> Configuration:",
            dq_string(&self.ir.base_path)
        ));
        c.indent();
        c.line("return cls(host=host, access_token=token)");
        c.dedent();
        c.blank();
        c.line("@classmethod");
        c.line(format!(
            "def with_basic_auth(cls, username: str, password: str, host: str = {}) -> Configuration:",
            dq_string(&self.ir.base_path)
        ));
        c.indent();
        c.line("return cls(host=host, username=username, password=password)");
        c.dedent();
        c.blank();
        c.line("@classmethod");
        c.line(format!(
            "def with_api_key(cls, scheme: str, key: str, prefix: str | None = None, host: str = {}) -> Configuration:",
            dq_string(&self.ir.base_path)
        ));
        c.indent();
        c.line("prefixes = {scheme: prefix} if prefix else None");
        c.line("return cls(host=host, api_key={scheme: key}, api_key_prefix=prefixes)");
        c.dedent();
        c.blank();
        c.line("def get_access_token(self, _name: str) -> str | None:");
        c.indent();
        c.line("return self.access_token");
        c.dedent();
        c.blank();
        c.line("def get_api_key(self, name: str, key_name: str) -> str | None:");
        c.indent();
        c.line("raw = self.api_key.get(name)");
        c.line("if raw is None:");
        c.indent();
        c.line("raw = self.api_key.get(key_name)");
        c.dedent();
        c.line("if raw is None:");
        c.indent();
        c.line("return None");
        c.dedent();
        c.line("prefix = self.api_key_prefix.get(name) or self.api_key_prefix.get(key_name)");
        c.line("return f\"{prefix} {raw}\" if prefix else raw");
        c.dedent();
        c.dedent();
        c.finish()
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

    fn model_file(&self, cls: &str, model: &Model) -> String {
        match &model.kind {
            ModelKind::Enum(e) => self.enum_file(cls, model, e),
            ModelKind::Object(o) => self.object_file(cls, model, o),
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
                    if parts.len() == 1 {
                        format!("({},)", parts[0])
                    } else {
                        format!("({})", parts.join(", "))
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

    fn object_file(&self, cls: &str, model: &Model, o: &ObjectModel) -> String {
        if self.style == HttpxModelStyle::PydanticV2 {
            return self.object_file_pydantic(cls, model, o);
        }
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

        let mut used_fields = BTreeSet::new();
        let mut named_props: Vec<(String, &Property)> = o
            .properties
            .iter()
            .map(|p| {
                let mut f = py_identifier(&p.name);
                if matches!(
                    f.as_str(),
                    "from_dict"
                        | "to_dict"
                        | "to_json"
                        | "from_json"
                        | "model_validate"
                        | "model_validate_json"
                        | "model_dump"
                        | "model_dump_json"
                        | "additional_properties"
                ) {
                    f = format!("var_{f}");
                }
                (dedupe(&f, &mut used_fields), p)
            })
            .collect();

        // Required fields first for Python dataclass rules.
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

        // Emit a companion TypedDict wire-shape descriptor (safe against name collisions).
        let td_name = format!("{cls}Dict");
        let td_collides = self.names.values().any(|n| n == &td_name)
            || own_enums.contains_key(&td_name)
            || foreign_enums.values().any(|s| s.contains(&td_name));
        if !td_collides {
            let mut td_fields: Vec<(String, String)> = Vec::new();
            let mut seen_td_keys = BTreeSet::new();
            for (_, p) in &ordered {
                let valid_ident = !p.name.is_empty()
                    && !starts_with_digit(&p.name)
                    && !PY_KEYWORDS.contains(&p.name.as_str())
                    && p.name
                        .chars()
                        .all(|ch| ch.is_ascii_alphanumeric() || ch == '_');
                if valid_ident && seen_td_keys.insert(p.name.clone()) {
                    let ty = self.py_type(&p.ty);
                    td_fields.push((p.name.clone(), ty));
                }
            }
            c.line(format!("class {td_name}(_t.TypedDict, total=False):"));
            c.indent();
            c.line(format!(
                "\"\"\"Wire-format TypedDict representation for :class:`{cls}`.\"\"\""
            ));
            if td_fields.is_empty() {
                c.line("pass");
            } else {
                for (k, ty) in &td_fields {
                    c.line(format!("{k}: {ty}"));
                }
            }
            c.dedent();
            c.blank();
            c.blank();
        }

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
            } else if ty.ends_with(" | None") || ty == "_t.Any" {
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

        // from_dict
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
            "raise TypeError({} + type(obj).__name__)",
            dq_string(&format!("Expected dict for {cls}, got "))
        ));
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

        // to_json / from_json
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
        c.blank();

        // Pydantic-v2-compatible method aliases for zero-friction interoperability
        c.line("@classmethod");
        c.line(format!("def model_validate(cls, obj: _t.Any) -> {cls}:"));
        c.indent();
        c.line("return cls.from_dict(obj)");
        c.dedent();
        c.blank();
        c.line("@classmethod");
        c.line(format!(
            "def model_validate_json(cls, json_data: str | bytes) -> {cls}:"
        ));
        c.indent();
        c.line("text = json_data.decode(\"utf-8\") if isinstance(json_data, (bytes, bytearray)) else json_data");
        c.line("return cls.from_json(text)");
        c.dedent();
        c.blank();
        c.line("def model_dump(self, **_kwargs: _t.Any) -> dict[str, _t.Any]:");
        c.indent();
        c.line("return self.to_dict()");
        c.dedent();
        c.blank();
        c.line("def model_dump_json(self, **_kwargs: _t.Any) -> str:");
        c.indent();
        c.line("return self.to_json()");
        c.dedent();

        c.dedent();
        c.finish()
    }

    fn object_file_pydantic(&self, cls: &str, model: &Model, o: &ObjectModel) -> String {
        let mut c = Code::new("    ");
        self.header(&mut c);
        c.line("from __future__ import annotations");
        c.blank();
        c.line("import datetime as _datetime");
        c.line("import decimal as _decimal");
        c.line("import enum as _enum");
        c.line("import typing as _t");
        c.blank();
        c.line("from pydantic import BaseModel, ConfigDict, Field");

        let mut used_fields = BTreeSet::new();
        let named_props: Vec<(String, &Property)> = o
            .properties
            .iter()
            .map(|p| {
                let mut f = py_identifier(&p.name);
                if matches!(
                    f.as_str(),
                    "from_dict"
                        | "to_dict"
                        | "to_json"
                        | "from_json"
                        | "model_config"
                        | "model_dump"
                        | "model_dump_json"
                        | "model_validate"
                        | "model_validate_json"
                        | "additional_properties"
                ) {
                    f = format!("var_{f}");
                }
                (dedupe(&f, &mut used_fields), p)
            })
            .collect();

        let mut all_types: Vec<&TypeRef> = named_props.iter().map(|(_, p)| &p.ty).collect();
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

        c.line(format!("class {cls}(BaseModel):"));
        c.indent();
        if let Some(d) = &model.description {
            c.line(format!("\"\"\"{}\"\"\"", comment_text(d)));
            c.blank();
        }
        let extra_mode = if o.additional_properties.is_some() {
            "\"allow\""
        } else {
            "\"ignore\""
        };
        c.line(format!(
            "model_config = ConfigDict(populate_by_name=True, extra={extra_mode})"
        ));
        c.blank();

        for (fname, p) in &named_props {
            let ty = self.py_type(&p.ty);
            let field_ty = if p.required || ty.ends_with(" | None") || ty == "_t.Any" {
                ty
            } else {
                format!("{ty} | None")
            };
            let alias = if fname != &p.name {
                Some(format!("alias={}", dq_string(&p.name)))
            } else {
                None
            };
            let rhs = match (p.required, alias) {
                (true, Some(al)) => format!(" = Field(..., {al})"),
                (true, None) => String::new(),
                (false, Some(al)) => format!(" = Field(default=None, {al})"),
                (false, None) => " = None".to_string(),
            };
            c.line(format!("{fname}: {field_ty}{rhs}"));
        }
        c.blank();

        c.line("@classmethod");
        c.line(format!("def from_dict(cls, obj: _t.Any) -> {cls}:"));
        c.indent();
        c.line("if isinstance(obj, cls):");
        c.indent();
        c.line("return obj");
        c.dedent();
        c.line("return cls.model_validate(obj)");
        c.dedent();
        c.blank();

        c.line("def to_dict(self) -> dict[str, _t.Any]:");
        c.indent();
        c.line("return self.model_dump(by_alias=True, exclude_none=True, mode=\"json\")");
        c.dedent();
        c.blank();

        c.line("def to_json(self) -> str:");
        c.indent();
        c.line("return self.model_dump_json(by_alias=True, exclude_none=True)");
        c.dedent();
        c.blank();

        c.line("@classmethod");
        c.line(format!("def from_json(cls, json_str: str) -> {cls}:"));
        c.indent();
        c.line("return cls.model_validate_json(json_str)");
        c.dedent();

        c.dedent();
        c.finish()
    }

    fn union_file(&self, cls: &str, model: &Model, u: &UnionModel) -> String {
        let mut c = Code::new("    ");
        self.header(&mut c);
        c.line("from __future__ import annotations");
        c.blank();
        if self.style == HttpxModelStyle::PydanticV2 {
            c.line("import datetime as _datetime");
            c.line("import decimal as _decimal");
            c.line("import enum as _enum");
            c.line("import json as _json");
            c.line("import typing as _t");
            c.blank();
            c.line("from pydantic import BaseModel, ConfigDict");
        } else {
            c.line("import dataclasses as _dc");
            c.line("import datetime as _datetime");
            c.line("import decimal as _decimal");
            c.line("import enum as _enum");
            c.line("import json as _json");
            c.line("import typing as _t");
        }
        c.blank();
        c.line(format!("from {} import serde as _serde", self.pkg));

        let types: Vec<&TypeRef> = u.variants.iter().collect();
        let (mut model_refs, foreign_enums) =
            self.collect_model_imports_for_types(&types, Some(&model.name));
        if let Some(d) = &u.discriminator {
            for (_, m) in &d.mapping {
                if m != &model.name {
                    model_refs.insert(m.clone());
                }
            }
        }
        let mut own_enums: BTreeMap<String, &InlineEnum> = BTreeMap::new();
        for t in &types {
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

        let variant_types: Vec<String> = u.variants.iter().map(|v| self.py_type(v)).collect();
        let actual_ty = if variant_types.is_empty() {
            "_t.Any".to_string()
        } else {
            format!("{} | None", variant_types.join(" | "))
        };

        if self.style == HttpxModelStyle::PydanticV2 {
            c.line(format!("class {cls}(BaseModel):"));
            c.indent();
            if let Some(d) = &model.description {
                c.line(format!("\"\"\"{}\"\"\"", comment_text(d)));
                c.blank();
            }
            c.line("model_config = ConfigDict(arbitrary_types_allowed=True)");
            c.blank();
        } else {
            c.line("@_dc.dataclass");
            c.line(format!("class {cls}:"));
            c.indent();
            if let Some(d) = &model.description {
                c.line(format!("\"\"\"{}\"\"\"", comment_text(d)));
                c.blank();
            }
        }
        c.line(format!("actual_instance: {actual_ty} = None"));
        c.blank();

        let mut emitted_helpers = BTreeSet::new();
        let mut helper_targets: Vec<(String, String)> = Vec::new();
        if let Some(d) = u.discriminator.as_ref().filter(|d| !d.mapping.is_empty()) {
            for (disc_val, m) in &d.mapping {
                let s = snake_case(disc_val);
                let suffix = if s.is_empty() { snake_case(m) } else { s };
                if emitted_helpers.insert(suffix.clone()) {
                    helper_targets.push((suffix, m.clone()));
                }
            }
        } else {
            for v in &u.variants {
                if let Some(m) = v.model_name() {
                    let suffix = snake_case(m);
                    if emitted_helpers.insert(suffix.clone()) {
                        helper_targets.push((suffix, m.to_string()));
                    }
                }
            }
        }
        for (suffix, m) in &helper_targets {
            let mcls = self.model_name(m);
            let mmod = self.model_module(m);
            c.line(format!("def is_{suffix}(self) -> bool:"));
            c.indent();
            if m != &model.name {
                c.line(format!("from {}.models.{mmod} import {mcls}", self.pkg));
            }
            c.line(format!("return isinstance(self.actual_instance, {mcls})"));
            c.dedent();
            c.blank();
            c.line(format!("def as_{suffix}(self) -> {mcls} | None:"));
            c.indent();
            if m != &model.name {
                c.line(format!("from {}.models.{mmod} import {mcls}", self.pkg));
            }
            c.line(format!(
                "return self.actual_instance if isinstance(self.actual_instance, {mcls}) else None"
            ));
            c.dedent();
            c.blank();
        }

        c.line("@classmethod");
        c.line(format!("def from_dict(cls, obj: _t.Any) -> {cls}:"));
        c.indent();
        c.line("if isinstance(obj, cls):");
        c.indent();
        c.line("return obj");
        c.dedent();
        c.line("if obj is None:");
        c.indent();
        c.line("return cls(actual_instance=None)");
        c.dedent();
        for r in &model_refs {
            c.line(format!(
                "from {}.models.{} import {}",
                self.pkg,
                self.model_module(r),
                self.model_name(r)
            ));
        }
        if let Some(d) = u.discriminator.as_ref().filter(|d| !d.mapping.is_empty()) {
            c.line("if isinstance(obj, dict):");
            c.indent();
            c.line(format!("_disc = obj.get({})", dq_string(&d.property)));
            for (idx, (val, m)) in d.mapping.iter().enumerate() {
                let kw = if idx == 0 { "if" } else { "elif" };
                c.line(format!("{kw} _disc == {}:", dq_string(val)));
                c.indent();
                c.line(format!(
                    "return cls(actual_instance={}.from_dict(obj))",
                    self.model_name(m)
                ));
                c.dedent();
            }
            c.dedent();
        }
        for v in &u.variants {
            if let Some(m) = v.model_name() {
                let mcls = self.model_name(m);
                c.line(format!("if isinstance(obj, {mcls}):"));
                c.indent();
                c.line("return cls(actual_instance=obj)");
                c.dedent();
            }
        }
        for v in &u.variants {
            if let Some(m) = v.model_name() {
                let mcls = self.model_name(m);
                c.line("try:");
                c.indent();
                c.line(format!("return cls(actual_instance={mcls}.from_dict(obj))"));
                c.dedent();
                c.line("except (TypeError, ValueError, KeyError):");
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
        c.blank();

        c.line("@classmethod");
        c.line(format!("def from_json(cls, json_str: str) -> {cls}:"));
        c.indent();
        c.line("return cls.from_dict(_json.loads(json_str))");
        c.dedent();

        if self.style != HttpxModelStyle::PydanticV2 {
            c.blank();
            c.line("@classmethod");
            c.line(format!("def model_validate(cls, obj: _t.Any) -> {cls}:"));
            c.indent();
            c.line("return cls.from_dict(obj)");
            c.dedent();
            c.blank();
            c.line("def model_dump(self, **_kwargs: _t.Any) -> _t.Any:");
            c.indent();
            c.line("return self.to_dict()");
            c.dedent();
        }

        c.dedent();
        c.finish()
    }

    fn api_enum_owners(
        &self,
        groups: &BTreeMap<String, Vec<&Operation>>,
        api_meta: &BTreeMap<String, (String, String)>,
    ) -> BTreeMap<String, (String, InlineEnum)> {
        let mut out: BTreeMap<String, (String, InlineEnum)> = BTreeMap::new();
        for (tag, ops) in groups {
            let module = api_meta
                .get(tag)
                .map(|(_, m)| m.clone())
                .unwrap_or_default();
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
                        .or_insert_with(|| (module.clone(), e.clone()));
                }
            }
        }
        out
    }

    fn op_params(&self, op: &'a Operation) -> Vec<PyParam<'a>> {
        let mut used = BTreeSet::new();
        let mut raw = Vec::new();
        for p in &op.params {
            raw.push(PyParam {
                name: dedupe(&py_identifier(&p.name), &mut used),
                required: p.required,
                ty: p.ty.clone(),
                slot: PySlot::Param(p),
            });
        }
        if let Some(b) = &op.body {
            match b.kind {
                BodyKind::Multipart | BodyKind::FormUrlEncoded => {
                    for f in &b.form_fields {
                        raw.push(PyParam {
                            name: dedupe(&py_identifier(&f.name), &mut used),
                            required: f.required,
                            ty: f.ty.clone(),
                            slot: PySlot::Form(f),
                        });
                    }
                }
                _ => raw.push(PyParam {
                    name: dedupe(&py_identifier(&b.param_name), &mut used),
                    required: b.required,
                    ty: b.ty.clone().unwrap_or_else(TypeRef::any),
                    slot: PySlot::Body(b),
                }),
            }
        }
        let mut ordered = Vec::with_capacity(raw.len());
        let mut opt = Vec::new();
        for p in raw {
            if p.required {
                ordered.push(p);
            } else {
                opt.push(p);
            }
        }
        ordered.extend(opt);
        ordered
    }

    fn return_type(&self, op: &Operation) -> String {
        match &op.success {
            Some(s) => match s.kind {
                ResponseKind::Json => {
                    s.ty.as_ref()
                        .map(|t| self.py_type(t))
                        .unwrap_or_else(|| "_t.Any".to_string())
                }
                ResponseKind::Binary => "bytes".to_string(),
                ResponseKind::Text => "str".to_string(),
                ResponseKind::Empty => "None".to_string(),
            },
            None => "None".to_string(),
        }
    }

    fn api_file(
        &self,
        cls: &str,
        module: &str,
        ops: &[&'a Operation],
        api_enum_owner: &BTreeMap<String, (String, InlineEnum)>,
    ) -> (String, Vec<(String, String)>) {
        let mut c = Code::new("    ");
        self.header(&mut c);
        c.line("from __future__ import annotations");
        c.blank();
        c.line("import datetime as _datetime");
        c.line("import decimal as _decimal");
        c.line("import enum as _enum");
        c.line("import typing as _t");
        c.blank();
        c.line(format!("from {} import serde as _serde", self.pkg));
        c.line(format!(
            "from {}.api_client import AsyncApiClient, FileValue",
            self.pkg
        ));

        let mut types: Vec<&TypeRef> = Vec::new();
        for op in ops {
            for p in &op.params {
                types.push(&p.ty);
            }
            if let Some(b) = &op.body {
                if let Some(t) = &b.ty {
                    types.push(t);
                }
                for f in &b.form_fields {
                    types.push(&f.ty);
                }
            }
            if let Some(t) = op.success.as_ref().and_then(|s| s.ty.as_ref()) {
                types.push(t);
            }
            for e in &op.errors {
                if let Some(t) = &e.ty {
                    types.push(t);
                }
            }
        }

        let (model_refs, model_enum_imports) = self.collect_model_imports_for_types(&types, None);
        let mut api_enum_imports: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut own_enums: BTreeMap<String, InlineEnum> = BTreeMap::new();
        for t in &types {
            let mut found = Vec::new();
            t.inline_enums(&mut found);
            for e in found {
                if self.enum_owner.contains_key(&e.name) {
                    continue;
                }
                if let Some((owner_mod, _)) = api_enum_owner.get(&e.name) {
                    if owner_mod == module {
                        own_enums.insert(e.name.clone(), e.clone());
                    } else {
                        api_enum_imports
                            .entry(owner_mod.clone())
                            .or_default()
                            .insert(e.name.clone());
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
        for (owner, names) in &model_enum_imports {
            let list: Vec<&str> = names.iter().map(String::as_str).collect();
            c.line(format!(
                "from {}.models.{} import {}",
                self.pkg,
                self.model_module(owner),
                list.join(", ")
            ));
        }
        for (owner_mod, names) in &api_enum_imports {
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

        c.line(format!("class {cls}:"));
        c.indent();
        c.line(format!(
            "\"\"\"Async {cls} operations (httpx / asyncio).\"\"\""
        ));
        c.blank();
        c.line("def __init__(self, api_client: AsyncApiClient | None = None) -> None:");
        c.indent();
        c.line("self.api_client = api_client if api_client is not None else AsyncApiClient()");
        c.dedent();
        c.blank();
        c.line(format!("async def __aenter__(self) -> {cls}:"));
        c.indent();
        c.line("await self.api_client.__aenter__()");
        c.line("return self");
        c.dedent();
        c.blank();
        c.line("async def __aexit__(self, exc_type: type[BaseException] | None, exc: BaseException | None, tb: _t.Any) -> None:");
        c.indent();
        c.line("await self.api_client.__aexit__(exc_type, exc, tb)");
        c.dedent();

        let mut used_methods = BTreeSet::new();
        let mut methods = Vec::new();
        for op in ops {
            let method = dedupe(&method_name(&op.operation_id), &mut used_methods);
            c.blank();
            self.operation(&mut c, op, &method);
            methods.push((op.operation_id.clone(), method));
        }

        c.dedent();
        (c.finish(), methods)
    }

    fn operation(&self, c: &mut Code, op: &Operation, method: &str) {
        let params = self.op_params(op);
        let ret = self.return_type(op);

        if params.is_empty() {
            c.line(format!("async def {method}(self) -> {ret}:"));
        } else {
            c.line(format!("async def {method}("));
            c.indent();
            c.line("self,");
            for p in &params {
                let is_file = matches!(p.slot, PySlot::Form(f) if f.is_file)
                    || matches!(p.slot, PySlot::Body(b) if b.kind == BodyKind::Binary);
                let ty = self.py_param_type(&p.ty, p.required, is_file);
                if p.required {
                    c.line(format!("{}: {ty},", p.name));
                } else {
                    c.line(format!("{}: {ty} = None,", p.name));
                }
            }
            c.dedent();
            c.line(format!(") -> {ret}:"));
        }
        c.indent();
        if let Some(doc) = op.summary.as_deref().or(op.description.as_deref()) {
            c.line(format!("\"\"\"{}\"\"\"", comment_text(doc)));
        }

        let mut path_entries = Vec::new();
        let mut query_entries = Vec::new();
        let mut header_entries = Vec::new();
        let mut cookie_entries = Vec::new();
        let mut collection_formats = Vec::new();
        let mut form_entries = Vec::new();
        let mut file_entries = Vec::new();
        let mut body_var: Option<(&str, &RequestBody)> = None;

        for p in &params {
            match p.slot {
                PySlot::Param(raw) => match raw.location {
                    ParamLocation::Path => {
                        path_entries.push(format!("{}: {}", dq_string(&raw.name), p.name));
                    }
                    ParamLocation::Query => {
                        query_entries.push(format!("({}, {})", dq_string(&raw.name), p.name));
                        let coll = raw.collection_format();
                        if matches!(p.ty.kind, TypeKind::Array(_)) && coll != "multi" {
                            collection_formats.push(format!(
                                "{}: {}",
                                dq_string(&raw.name),
                                dq_string(coll)
                            ));
                        }
                    }
                    ParamLocation::Header => {
                        header_entries.push(format!("{}: {}", dq_string(&raw.name), p.name));
                    }
                    ParamLocation::Cookie => {
                        cookie_entries.push(format!("{}: {}", dq_string(&raw.name), p.name));
                    }
                },
                PySlot::Form(f) => {
                    if f.is_file {
                        file_entries.push(format!("({}, {})", dq_string(&f.name), p.name));
                    } else {
                        form_entries.push(format!(
                            "({}, _serde.to_jsonable({}))",
                            dq_string(&f.name),
                            p.name
                        ));
                    }
                }
                PySlot::Body(b) => {
                    body_var = Some((&p.name, b));
                }
            }
        }

        let mut error_entries = Vec::new();
        for e in &op.errors {
            if let Some(t) = &e.ty {
                if self.needs_decode(t) {
                    error_entries.push(format!(
                        "{}: lambda _d: {}",
                        dq_string(&e.status),
                        self.decode_expr(t, "_d", 0)
                    ));
                }
            }
        }

        let response_kind = match op.success.as_ref().map(|s| s.kind) {
            Some(ResponseKind::Json) => "json",
            Some(ResponseKind::Binary) => "binary",
            Some(ResponseKind::Text) => "text",
            Some(ResponseKind::Empty) | None => "none",
        };

        let auth_items: Vec<String> = op.security.iter().map(|s| dq_string(s)).collect();
        let auth_tuple = match auth_items.as_slice() {
            [] => "()".to_string(),
            [one] => format!("({one},)"),
            many => format!("({})", many.join(", ")),
        };

        c.line("_raw = await self.api_client.call_api(");
        c.indent();
        c.line(format!("{},", dq_string(&op.method)));
        c.line(format!("{},", dq_string(&op.path)));
        if !path_entries.is_empty() {
            c.line(format!("path_params={{{}}},", path_entries.join(", ")));
        }
        if !query_entries.is_empty() {
            c.line(format!("query_params=[{}],", query_entries.join(", ")));
        }
        if !header_entries.is_empty() {
            c.line(format!("header_params={{{}}},", header_entries.join(", ")));
        }
        if !cookie_entries.is_empty() {
            c.line(format!("cookie_params={{{}}},", cookie_entries.join(", ")));
        }
        if !collection_formats.is_empty() {
            c.line(format!(
                "collection_formats={{{}}},",
                collection_formats.join(", ")
            ));
        }
        if let Some((bname, b)) = body_var {
            let expr = match b.kind {
                BodyKind::Json => format!("_serde.to_jsonable({bname})"),
                _ => bname.to_string(),
            };
            c.line(format!("body={expr},"));
            c.line(format!("content_type={},", dq_string(&b.content_type)));
        } else if let Some(b) = &op.body {
            c.line(format!("content_type={},", dq_string(&b.content_type)));
            if !form_entries.is_empty() {
                c.line(format!("form_params=[{}],", form_entries.join(", ")));
            }
            if !file_entries.is_empty() {
                c.line(format!("files=[{}],", file_entries.join(", ")));
            }
        }
        if !auth_items.is_empty() {
            c.line(format!("auth={auth_tuple},"));
        }
        c.line(format!("response_kind={},", dq_string(response_kind)));
        if !error_entries.is_empty() {
            c.line(format!("error_types={{{}}},", error_entries.join(", ")));
        }
        c.dedent();
        c.line(")");

        match op.success.as_ref().map(|s| (s.kind, s.ty.as_ref())) {
            Some((ResponseKind::Empty, _)) | None => {
                c.line("return None");
            }
            Some((ResponseKind::Json, Some(t))) if self.needs_decode(t) => {
                let dec = self.decode_expr(&TypeRef::new(t.kind.clone()), "_raw", 0);
                c.line(format!("return None if _raw is None else {dec}"));
            }
            _ => {
                c.line("return _raw");
            }
        }
        c.dedent();
    }

    fn pyproject(&self) -> String {
        let deps = if self.style == HttpxModelStyle::PydanticV2 {
            "dependencies = [\"httpx>=0.27.0\", \"pydantic>=2.0,<3.0\"]\n"
        } else {
            "dependencies = [\"httpx>=0.27.0\"]\n"
        };
        format!(
            "[build-system]\nrequires = [\"setuptools>=61.0\"]\nbuild-backend = \"setuptools.build_meta\"\n\n[project]\nname = {}\nversion = {}\ndescription = {}\nrequires-python = \">=3.10\"\n{deps}",
            dq_string(&self.pkg),
            dq_string(&self.ir.version),
            dq_string(&self.ir.title),
        )
    }

    fn readme(&self, api_meta: &BTreeMap<String, (String, String)>) -> String {
        let mut s = format!(
            "# {} — Async Python (`python-httpx`) Client\n\nGenerated by [openapi-generator-rs](https://github.com/louismarie/openapi-generator-rs) from OpenAPI document version `{}`.\n\nUses `httpx.AsyncClient` when installed and automatically falls back to a zero-dependency `asyncio` + `urllib.request` transport offline.\n\n",
            self.ir.title, self.ir.version
        );
        s.push_str(&format!(
            "```python\nimport asyncio\nfrom {} import AsyncApiClient, Configuration\n",
            self.pkg
        ));
        if let Some((_, (cls, _))) = api_meta.iter().next() {
            s.push_str(&format!(
                "from {} import {cls}\n\nasync def main() -> None:\n    async with AsyncApiClient(Configuration(host={})) as client:\n        api = {cls}(client)\n        print(api)\n\nasyncio.run(main())\n",
                self.pkg,
                dq_string(&self.ir.base_path)
            ));
        }
        s.push_str("```\n\n## Models\n\n");
        for cls in self.names.values() {
            s.push_str(&format!("- `{cls}`\n"));
        }
        s
    }
}

fn py_literal(v: &EnumLiteral) -> String {
    match v {
        EnumLiteral::Str(s) => dq_string(s),
        EnumLiteral::Int(i) => i.to_string(),
        EnumLiteral::Num(n) => n.clone(),
        EnumLiteral::Bool(b) => {
            if *b {
                "True".to_string()
            } else {
                "False".to_string()
            }
        }
    }
}

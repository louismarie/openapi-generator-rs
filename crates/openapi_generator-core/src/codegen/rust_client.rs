//! `rust` generator: idiomatic `serde` + `reqwest`-compatible models and typed client structs
//! (`#![forbid(unsafe_code)]`, zero `.unwrap()`/`.expect()`, deterministic `BTreeMap` layout,
//! compiles cleanly with `cargo check`).

use super::{banner_lines, model_inline_enums, Code};
use crate::error::Result;
use crate::ir::*;
use crate::naming::{comment_text, dedupe, dq_string, pascal_case, snake_case, starts_with_digit};
use crate::{GeneratedSdk, GeneratorOptions};
use std::collections::{BTreeMap, BTreeSet};

const RUST_KEYWORDS: &[&str] = &[
    "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern",
    "false", "fn", "for", "gen", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut",
    "pub", "ref", "return", "self", "Self", "static", "struct", "super", "trait", "true", "type",
    "unsafe", "use", "where", "while", "abstract", "become", "box", "do", "final", "macro",
    "override", "priv", "try", "typeof", "unsized", "virtual", "yield",
];

const RUST_MODEL_RESERVED: &[&str] = &[
    "Box", "Option", "Result", "String", "Vec", "Self", "Error", "Default", "Clone", "Debug",
    "Copy", "Send", "Sync", "Drop", "Fn", "Iterator", "From", "Into", "TryFrom", "TryInto",
];

pub fn generate(ir: &Ir, opts: &GeneratorOptions) -> Result<GeneratedSdk> {
    let pkg = package_name(opts);
    let enable_reqwest_dep = matches!(
        opts.get("library")
            .or_else(|| opts.get("reqwest"))
            .map(|s| s.trim().to_ascii_lowercase())
            .as_deref(),
        Some("reqwest") | Some("true")
    );
    let ctx = Rs::new(ir, &pkg, enable_reqwest_dep);
    let mut files = BTreeMap::new();

    files.insert("Cargo.toml".to_string(), ctx.cargo_toml());

    // Models
    let mut models_mod = Code::new("    ");
    ctx.doc_header(&mut models_mod);
    let mut used_model_mods = BTreeSet::new();
    used_model_mods.insert("mod".to_string());
    let mut model_mod_names: BTreeMap<String, String> = BTreeMap::new();
    for ir_name in ir.models.keys() {
        let sym = ctx.model_name(ir_name);
        let mname = dedupe(&rs_mod_name(&sym), &mut used_model_mods);
        model_mod_names.insert(ir_name.clone(), mname);
    }

    for (ir_name, model) in &ir.models {
        let sym = ctx.model_name(ir_name);
        let mname = model_mod_names
            .get(ir_name)
            .cloned()
            .unwrap_or_else(|| rs_mod_name(&sym));
        let content = ctx.model_file(&sym, model);
        files.insert(format!("src/models/{mname}.rs"), content);
        models_mod.line(format!("pub mod {mname};"));
        models_mod.line(format!("pub use self::{mname}::{sym};"));
        // Also re-export inline enums owned by this model so apis and other models can use `models::EnumName`.
        for (ename, (owner, rs_ename, _)) in &ctx.enum_owner {
            if owner == ir_name {
                let _ = ename;
                models_mod.line(format!("pub use self::{mname}::{rs_ename};"));
            }
        }
    }
    files.insert("src/models/mod.rs".to_string(), models_mod.finish());

    // APIs
    let groups = ir.operations_by_tag();
    let mut used_api_mods = BTreeSet::new();
    used_api_mods.insert("mod".to_string());
    used_api_mods.insert("configuration".to_string());
    let mut used_api_structs: BTreeSet<String> = ctx.names.values().cloned().collect();
    let mut api_meta: BTreeMap<String, (String, String)> = BTreeMap::new();
    for tag in groups.keys() {
        let struct_name = dedupe(&api_struct_name(tag), &mut used_api_structs);
        let mod_name = dedupe(&api_mod_name(tag), &mut used_api_mods);
        api_meta.insert(tag.clone(), (struct_name, mod_name));
    }
    let api_enum_owner = ctx.api_enum_owners(&groups, &api_meta);

    files.insert(
        "src/apis/configuration.rs".to_string(),
        ctx.configuration_file(),
    );

    let mut apis_mod = Code::new("    ");
    ctx.doc_header(&mut apis_mod);
    apis_mod.line("pub mod configuration;");
    apis_mod.line("pub use self::configuration::{ApiError, ApiKey, BasicAuth, Configuration, HttpRequest, HttpResponse, HttpTransport, ResponseContent};");
    apis_mod.blank();

    let mut operations = BTreeMap::new();
    for (tag, ops) in &groups {
        let (struct_name, mod_name) = api_meta
            .get(tag)
            .cloned()
            .unwrap_or_else(|| ("DefaultApi".to_string(), "default_api".to_string()));
        let (content, methods) = ctx.api_file(&struct_name, &mod_name, ops, &api_enum_owner);
        for (op_id, method) in methods {
            operations.insert(op_id, method);
        }
        files.insert(format!("src/apis/{mod_name}.rs"), content);
        apis_mod.line(format!("pub mod {mod_name};"));
        apis_mod.line(format!("pub use self::{mod_name}::{struct_name};"));
    }
    files.insert("src/apis/mod.rs".to_string(), apis_mod.finish());

    // src/lib.rs
    let mut lib = Code::new("    ");
    lib.line("#![forbid(unsafe_code)]");
    lib.line("#![allow(unused_imports, dead_code, unused_variables, unused_mut, non_camel_case_types, clippy::all)]");
    lib.blank();
    ctx.doc_header(&mut lib);
    lib.line("pub mod apis;");
    lib.line("pub mod models;");
    files.insert("src/lib.rs".to_string(), lib.finish());

    files.insert("README.md".to_string(), ctx.readme(&api_meta));

    Ok(GeneratedSdk {
        target: "rust".to_string(),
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
    if starts_with_digit(&name) || RUST_KEYWORDS.contains(&name.as_str()) {
        name = format!("pkg_{name}");
    }
    name
}

pub(crate) fn sanitize_semver(raw: &str) -> String {
    let cleaned = raw.trim().trim_start_matches(['v', 'V']);
    let parts: Vec<&str> = cleaned.split('.').collect();
    let major = parts
        .first()
        .and_then(|s| {
            s.chars()
                .take_while(|c| c.is_ascii_digit())
                .collect::<String>()
                .parse::<u64>()
                .ok()
        })
        .unwrap_or(0);
    let minor = parts
        .get(1)
        .and_then(|s| {
            s.chars()
                .take_while(|c| c.is_ascii_digit())
                .collect::<String>()
                .parse::<u64>()
                .ok()
        })
        .unwrap_or(1);
    let patch = parts
        .get(2)
        .and_then(|s| {
            s.chars()
                .take_while(|c| c.is_ascii_digit())
                .collect::<String>()
                .parse::<u64>()
                .ok()
        })
        .unwrap_or(0);
    format!("{major}.{minor}.{patch}")
}

pub fn api_struct_name(tag: &str) -> String {
    let p = pascal_case(tag);
    if p.is_empty() {
        "DefaultApi".to_string()
    } else if starts_with_digit(&p) {
        format!("Api{p}Api")
    } else {
        format!("{p}Api")
    }
}

pub(crate) fn api_mod_name(tag: &str) -> String {
    let s = snake_case(tag);
    if s.is_empty() {
        "default_api".to_string()
    } else if starts_with_digit(&s) || RUST_KEYWORDS.contains(&s.as_str()) {
        format!("api_{s}")
    } else {
        format!("{s}_api")
    }
}

pub fn method_name(operation_id: &str) -> String {
    let mut m = snake_case(operation_id);
    if m.is_empty() {
        m = "operation".to_string();
    }
    if starts_with_digit(&m) || RUST_KEYWORDS.contains(&m.as_str()) || m == "new" {
        m = format!("call_{m}");
    }
    m
}

pub fn model_symbol(ir_name: &str) -> String {
    let mut base = pascal_case(ir_name);
    if base.is_empty() {
        base = "Model".to_string();
    }
    if starts_with_digit(&base)
        || RUST_MODEL_RESERVED.contains(&base.as_str())
        || RUST_KEYWORDS.contains(&base.as_str())
    {
        format!("Model{base}")
    } else {
        base
    }
}

pub(crate) fn rs_mod_name(sym: &str) -> String {
    let mut m = snake_case(sym);
    if m.is_empty() {
        m = "model".to_string();
    }
    if starts_with_digit(&m) || RUST_KEYWORDS.contains(&m.as_str()) || m == "mod" || m == "lib" {
        m = format!("model_{m}");
    }
    m
}

pub(crate) fn rs_field_name(raw: &str) -> String {
    let mut f = snake_case(raw);
    if f.is_empty() {
        f = "field".to_string();
    }
    if starts_with_digit(&f) || RUST_KEYWORDS.contains(&f.as_str()) {
        f = format!("var_{f}");
    }
    f
}

fn rs_variant_name(raw: &str, numeric: bool) -> String {
    if numeric {
        let mut s = String::from("Number");
        for ch in raw.chars() {
            match ch {
                '-' => s.push_str("Minus"),
                '.' => s.push_str("Dot"),
                c if c.is_ascii_alphanumeric() => s.push(c),
                _ => {}
            }
        }
        return s;
    }
    let mut v = pascal_case(raw);
    if v.is_empty() {
        v = "Empty".to_string();
    }
    if starts_with_digit(&v) {
        v = format!("V{v}");
    }
    if RUST_KEYWORDS.contains(&v.as_str()) || v == "Self" {
        v = format!("Var{v}");
    }
    v
}

enum RsSlot<'a> {
    Param(&'a Parameter),
    Body,
    Form(&'a FormField),
}

struct RsParam<'a> {
    name: String,
    required: bool,
    ty: TypeRef,
    slot: RsSlot<'a>,
}

pub(crate) struct Rs<'a> {
    pub(crate) ir: &'a Ir,
    pub(crate) pkg: String,
    pub(crate) enable_reqwest_dep: bool,
    pub(crate) names: BTreeMap<String, String>,
    /// inline enum IR name -> (owner IR model name, Rust enum name, def)
    pub(crate) enum_owner: BTreeMap<String, (String, String, InlineEnum)>,
    /// Models participating in a direct struct/enum size cycle (need `Box<Model>`).
    pub(crate) cyclic_models: BTreeSet<String>,
}

impl<'a> Rs<'a> {
    pub(crate) fn new(ir: &'a Ir, pkg: &str, enable_reqwest_dep: bool) -> Self {
        let mut used_types: BTreeSet<String> =
            RUST_MODEL_RESERVED.iter().map(|s| s.to_string()).collect();
        let mut names = BTreeMap::new();
        for ir_name in ir.models.keys() {
            let sym = dedupe(&model_symbol(ir_name), &mut used_types);
            names.insert(ir_name.clone(), sym);
        }
        let mut enum_owner = BTreeMap::new();
        for (ename, (owner, def)) in model_inline_enums(ir) {
            let rs_ename = dedupe(&model_symbol(&ename), &mut used_types);
            enum_owner.insert(ename, (owner, rs_ename, def));
        }
        let cyclic_models = detect_size_cycles(ir);
        Rs {
            ir,
            pkg: pkg.to_string(),
            enable_reqwest_dep,
            names,
            enum_owner,
            cyclic_models,
        }
    }

    pub(crate) fn doc_header(&self, c: &mut Code) {
        for l in banner_lines(self.ir) {
            if l.is_empty() {
                c.line("//");
            } else {
                c.line(format!("// {l}"));
            }
        }
        c.blank();
    }

    pub(crate) fn model_name(&self, ir_name: &str) -> String {
        self.names
            .get(ir_name)
            .cloned()
            .unwrap_or_else(|| model_symbol(ir_name))
    }

    fn inline_enum_rs_name(
        &self,
        ename: &str,
        api_enums: &BTreeMap<String, (String, String, InlineEnum)>,
    ) -> String {
        if let Some((_, rs_name, _)) = self.enum_owner.get(ename) {
            format!("crate::models::{rs_name}")
        } else if let Some((owner_mod, rs_name, _)) = api_enums.get(ename) {
            format!("crate::apis::{owner_mod}::{rs_name}")
        } else {
            model_symbol(ename)
        }
    }

    pub(crate) fn rs_base_type(
        &self,
        t: &TypeRef,
        api_enums: &BTreeMap<String, (String, String, InlineEnum)>,
        box_cyclic: bool,
    ) -> String {
        match &t.kind {
            TypeKind::String
            | TypeKind::Date
            | TypeKind::DateTime
            | TypeKind::Uuid
            | TypeKind::Decimal => "String".to_string(),
            TypeKind::Integer => "i32".to_string(),
            TypeKind::Long => "i64".to_string(),
            TypeKind::Float => "f32".to_string(),
            TypeKind::Double | TypeKind::Number => "f64".to_string(),
            TypeKind::Boolean => "bool".to_string(),
            TypeKind::Binary => "Vec<u8>".to_string(),
            TypeKind::Any => "serde_json::Value".to_string(),
            TypeKind::FreeFormObject => {
                "std::collections::BTreeMap<String, serde_json::Value>".to_string()
            }
            TypeKind::Array(inner) => {
                format!("Vec<{}>", self.rs_elem_type(inner, api_enums))
            }
            TypeKind::Tuple(items) => {
                if items.is_empty() || items.len() > 12 {
                    "Vec<serde_json::Value>".to_string()
                } else if items.len() == 1 {
                    format!("({},)", self.rs_elem_type(&items[0], api_enums))
                } else {
                    let parts: Vec<String> = items
                        .iter()
                        .map(|i| self.rs_elem_type(i, api_enums))
                        .collect();
                    format!("({})", parts.join(", "))
                }
            }
            TypeKind::Map(inner) => {
                format!(
                    "std::collections::BTreeMap<String, {}>",
                    self.rs_elem_type(inner, api_enums)
                )
            }
            TypeKind::Model(n) => {
                let path = format!("crate::models::{}", self.model_name(n));
                if box_cyclic && self.cyclic_models.contains(n) {
                    format!("Box<{path}>")
                } else {
                    path
                }
            }
            TypeKind::Enum(e) => self.inline_enum_rs_name(&e.name, api_enums),
            TypeKind::Const(lit) => match lit {
                EnumLiteral::Str(_) => "String".to_string(),
                EnumLiteral::Int(_) => "i64".to_string(),
                EnumLiteral::Num(_) => "f64".to_string(),
                EnumLiteral::Bool(_) => "bool".to_string(),
            },
        }
    }

    pub(crate) fn rs_elem_type(
        &self,
        t: &TypeRef,
        api_enums: &BTreeMap<String, (String, String, InlineEnum)>,
    ) -> String {
        let base = self.rs_base_type(t, api_enums, false);
        if t.nullable && !matches!(t.kind, TypeKind::Any) {
            format!("Option<{base}>")
        } else {
            base
        }
    }

    fn rs_field_type(
        &self,
        p: &Property,
        api_enums: &BTreeMap<String, (String, String, InlineEnum)>,
    ) -> (String, bool) {
        let base = self.rs_base_type(&p.ty, api_enums, true);
        let is_opt = (!p.required || p.ty.nullable) && !matches!(p.ty.kind, TypeKind::Any);
        if is_opt {
            (format!("Option<{base}>"), true)
        } else {
            (base, false)
        }
    }

    fn cargo_toml(&self) -> String {
        let ver = sanitize_semver(&self.ir.version);
        if self.enable_reqwest_dep {
            format!(
                "[package]\nname = {}\nversion = {}\nedition = \"2021\"\ndescription = {}\n\n[features]\ndefault = [\"reqwest-client\"]\nreqwest-client = [\"dep:reqwest\"]\n\n[dependencies]\nserde = {{ version = \"1\", features = [\"derive\"] }}\nserde_json = \"1\"\nreqwest = {{ version = \"0.12\", features = [\"blocking\", \"json\"], optional = true }}\n",
                dq_string(&self.pkg),
                dq_string(&ver),
                dq_string(&self.ir.title),
            )
        } else {
            format!(
                "[package]\nname = {}\nversion = {}\nedition = \"2021\"\ndescription = {}\n\n[features]\ndefault = []\nreqwest-client = []\n\n[dependencies]\nserde = {{ version = \"1\", features = [\"derive\"] }}\nserde_json = \"1\"\n# Optional: enable built-in reqwest transport by generating with `-p library=reqwest`\n",
                dq_string(&self.pkg),
                dq_string(&ver),
                dq_string(&self.ir.title),
            )
        }
    }

    fn configuration_file(&self) -> String {
        let mut c = Code::new("    ");
        self.doc_header(&mut c);
        c.line("use std::collections::BTreeMap;");
        c.line("use std::fmt;");
        c.blank();
        c.line("#[derive(Debug, Clone, PartialEq, Eq)]");
        c.line("pub struct ApiKey {");
        c.indent();
        c.line("pub prefix: Option<String>,");
        c.line("pub key: String,");
        c.dedent();
        c.line("}");
        c.blank();
        c.line("pub type BasicAuth = (String, Option<String>);");
        c.blank();
        c.line("#[derive(Debug, Clone)]");
        c.line("pub struct Configuration {");
        c.indent();
        c.line("pub base_path: String,");
        c.line("pub user_agent: Option<String>,");
        c.line("pub basic_auth: Option<BasicAuth>,");
        c.line("pub bearer_access_token: Option<String>,");
        c.line("pub api_key: Option<ApiKey>,");
        c.line("pub api_keys: BTreeMap<String, ApiKey>,");
        c.line("pub default_headers: BTreeMap<String, String>,");
        c.dedent();
        c.line("}");
        c.blank();
        c.line("impl Default for Configuration {");
        c.indent();
        c.line("fn default() -> Self {");
        c.indent();
        c.line("Self {");
        c.indent();
        c.line(format!(
            "base_path: {}.to_string(),",
            dq_string(&self.ir.base_path)
        ));
        c.line(format!(
            "user_agent: Some({}.to_string()),",
            dq_string(&format!(
                "openapi-generator-rs/{}/rust",
                env!("CARGO_PKG_VERSION")
            ))
        ));
        c.line("basic_auth: None,");
        c.line("bearer_access_token: None,");
        c.line("api_key: None,");
        c.line("api_keys: BTreeMap::new(),");
        c.line("default_headers: BTreeMap::new(),");
        c.dedent();
        c.line("}");
        c.dedent();
        c.line("}");
        c.dedent();
        c.line("}");
        c.blank();
        c.line("impl Configuration {");
        c.indent();
        c.line("pub fn new(base_path: impl Into<String>) -> Self {");
        c.indent();
        c.line("Self { base_path: base_path.into(), ..Self::default() }");
        c.dedent();
        c.line("}");
        c.blank();
        c.line("pub fn with_bearer_token(mut self, token: impl Into<String>) -> Self {");
        c.indent();
        c.line("self.bearer_access_token = Some(token.into());");
        c.line("self");
        c.dedent();
        c.line("}");
        c.blank();
        c.line("pub fn with_oauth2_token(mut self, token: impl Into<String>) -> Self {");
        c.indent();
        c.line("self.bearer_access_token = Some(token.into());");
        c.line("self");
        c.dedent();
        c.line("}");
        c.blank();
        c.line("pub fn with_basic_auth(mut self, username: impl Into<String>, password: Option<String>) -> Self {");
        c.indent();
        c.line("self.basic_auth = Some((username.into(), password));");
        c.line("self");
        c.dedent();
        c.line("}");
        c.blank();
        c.line("pub fn with_api_key(mut self, scheme: impl Into<String>, key: impl Into<String>, prefix: Option<String>) -> Self {");
        c.indent();
        c.line("self.api_keys.insert(scheme.into(), ApiKey { prefix, key: key.into() });");
        c.line("self");
        c.dedent();
        c.line("}");
        c.blank();
        c.line("pub fn resolve_api_key(&self, scheme: &str, key_name: &str) -> Option<String> {");
        c.indent();
        c.line("let entry = self.api_keys.get(scheme).or_else(|| self.api_keys.get(key_name)).or(self.api_key.as_ref())?;");
        c.line("Some(match &entry.prefix {");
        c.indent();
        c.line("Some(p) if !p.is_empty() => format!(\"{p} {}\", entry.key),");
        c.line("_ => entry.key.clone(),");
        c.dedent();
        c.line("})");
        c.dedent();
        c.line("}");
        c.dedent();
        c.line("}");
        c.blank();
        c.line("#[derive(Debug, Clone, PartialEq, Eq)]");
        c.line("pub struct HttpRequest {");
        c.indent();
        c.line("pub method: String,");
        c.line("pub url: String,");
        c.line("pub query: Vec<(String, String)>,");
        c.line("pub headers: BTreeMap<String, String>,");
        c.line("pub body: Option<Vec<u8>>,");
        c.dedent();
        c.line("}");
        c.blank();
        c.line("#[derive(Debug, Clone, PartialEq, Eq)]");
        c.line("pub struct HttpResponse {");
        c.indent();
        c.line("pub status: u16,");
        c.line("pub headers: BTreeMap<String, String>,");
        c.line("pub body: Vec<u8>,");
        c.dedent();
        c.line("}");
        c.blank();
        c.line("/// Pluggable HTTP transport (enable the `reqwest-client` feature for built-in `reqwest` support).");
        c.line("pub trait HttpTransport {");
        c.indent();
        c.line("fn send(&self, request: HttpRequest) -> Result<HttpResponse, String>;");
        c.dedent();
        c.line("}");
        c.blank();
        c.line("#[cfg(feature = \"reqwest-client\")]");
        c.line("pub struct ReqwestTransport {");
        c.indent();
        c.line("pub client: reqwest::blocking::Client,");
        c.dedent();
        c.line("}");
        c.blank();
        c.line("#[cfg(feature = \"reqwest-client\")]");
        c.line("impl Default for ReqwestTransport {");
        c.indent();
        c.line("fn default() -> Self { Self { client: reqwest::blocking::Client::new() } }");
        c.dedent();
        c.line("}");
        c.blank();
        c.line("#[cfg(feature = \"reqwest-client\")]");
        c.line("impl HttpTransport for ReqwestTransport {");
        c.indent();
        c.line("fn send(&self, request: HttpRequest) -> Result<HttpResponse, String> {");
        c.indent();
        c.line("let method = reqwest::Method::from_bytes(request.method.as_bytes()).map_err(|e| e.to_string())?;");
        c.line(
            "let mut builder = self.client.request(method, &request.url).query(&request.query);",
        );
        c.line(
            "for (k, v) in &request.headers { builder = builder.header(k.as_str(), v.as_str()); }",
        );
        c.line("if let Some(body) = request.body { builder = builder.body(body); }");
        c.line("let resp = builder.send().map_err(|e| e.to_string())?;");
        c.line("let status = resp.status().as_u16();");
        c.line("let mut headers = BTreeMap::new();");
        c.line("for (k, v) in resp.headers() { if let Ok(s) = v.to_str() { headers.insert(k.to_string(), s.to_string()); } }");
        c.line("let body = resp.bytes().map_err(|e| e.to_string())?.to_vec();");
        c.line("Ok(HttpResponse { status, headers, body })");
        c.dedent();
        c.line("}");
        c.dedent();
        c.line("}");
        c.blank();
        c.line("#[derive(Debug, Clone)]");
        c.line("pub struct ResponseContent<T> {");
        c.indent();
        c.line("pub status: u16,");
        c.line("pub content: String,");
        c.line("pub entity: Option<T>,");
        c.dedent();
        c.line("}");
        c.blank();
        c.line("#[derive(Debug)]");
        c.line("pub enum ApiError<T> {");
        c.indent();
        c.line("Transport(String),");
        c.line("Serde(serde_json::Error),");
        c.line("ResponseError(ResponseContent<T>),");
        c.dedent();
        c.line("}");
        c.blank();
        c.line("impl<T: fmt::Debug> fmt::Display for ApiError<T> {");
        c.indent();
        c.line("fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {");
        c.indent();
        c.line("match self {");
        c.indent();
        c.line("ApiError::Transport(e) => write!(f, \"transport error: {e}\"),");
        c.line("ApiError::Serde(e) => write!(f, \"serialization error: {e}\"),");
        c.line("ApiError::ResponseError(r) => write!(f, \"HTTP {}: {}\", r.status, r.content),");
        c.dedent();
        c.line("}");
        c.dedent();
        c.line("}");
        c.dedent();
        c.line("}");
        c.blank();
        c.line("impl<T: fmt::Debug> std::error::Error for ApiError<T> {}");
        c.blank();
        c.line("pub fn urlencode(s: &str) -> String {");
        c.indent();
        c.line("let mut out = String::with_capacity(s.len());");
        c.line("for b in s.bytes() {");
        c.indent();
        c.line("if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {");
        c.indent();
        c.line("out.push(b as char);");
        c.dedent();
        c.line("} else {");
        c.indent();
        c.line("out.push_str(&format!(\"%{b:02X}\"));");
        c.dedent();
        c.line("}");
        c.dedent();
        c.line("}");
        c.line("out");
        c.dedent();
        c.line("}");
        c.blank();
        c.line("pub fn encode_basic_auth(username: &str, password: Option<&str>) -> String {");
        c.indent();
        c.line("const TABLE: &[u8; 64] = b\"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/\";");
        c.line("let raw = format!(\"{username}:{}\", password.unwrap_or(\"\"));");
        c.line("let bytes = raw.as_bytes();");
        c.line("let mut out = String::with_capacity((bytes.len() + 2) / 3 * 4);");
        c.line("let mut i = 0;");
        c.line("while i < bytes.len() {");
        c.indent();
        c.line("let b0 = bytes.get(i).copied().unwrap_or(0) as u32;");
        c.line("let b1 = bytes.get(i + 1).copied();");
        c.line("let b2 = bytes.get(i + 2).copied();");
        c.line("let n = (b0 << 16) | ((b1.unwrap_or(0) as u32) << 8) | (b2.unwrap_or(0) as u32);");
        c.line("out.push(TABLE[((n >> 18) & 63) as usize] as char);");
        c.line("out.push(TABLE[((n >> 12) & 63) as usize] as char);");
        c.line(
            "out.push(if b1.is_some() { TABLE[((n >> 6) & 63) as usize] as char } else { '=' });",
        );
        c.line("out.push(if b2.is_some() { TABLE[(n & 63) as usize] as char } else { '=' });");
        c.line("i += 3;");
        c.dedent();
        c.line("}");
        c.line("out");
        c.dedent();
        c.line("}");
        c.finish()
    }

    pub(crate) fn emit_enum_decl(
        &self,
        c: &mut Code,
        name: &str,
        e: &EnumModel,
        description: Option<&str>,
    ) {
        if let Some(d) = description {
            c.line(format!("/// {}", comment_text(d)));
        }
        let mut used = BTreeSet::new();
        let variants: Vec<(String, &EnumLiteral)> = e
            .values
            .iter()
            .map(|v| {
                (
                    dedupe(&rs_variant_name(&v.as_text(), v.is_numeric()), &mut used),
                    v,
                )
            })
            .collect();

        match e.base {
            EnumBase::String => {
                c.line("#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, serde::Serialize, serde::Deserialize)]");
                c.line(format!("pub enum {name} {{"));
                c.indent();
                for (vname, lit) in &variants {
                    c.line(format!("#[serde(rename = {})]", dq_string(&lit.as_text())));
                    c.line(format!("{vname},"));
                }
                c.dedent();
                c.line("}");
                c.blank();
                c.line(format!("impl std::fmt::Display for {name} {{"));
                c.indent();
                c.line("fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {");
                c.indent();
                if variants.is_empty() {
                    c.line("write!(f, \"\")");
                } else {
                    c.line("match self {");
                    c.indent();
                    for (vname, lit) in &variants {
                        c.line(format!(
                            "Self::{vname} => write!(f, {}),",
                            dq_string(&lit.as_text())
                        ));
                    }
                    c.dedent();
                    c.line("}");
                }
                c.dedent();
                c.line("}");
                c.dedent();
                c.line("}");
            }
            EnumBase::Integer => {
                c.line("#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]");
                c.line(format!("pub enum {name} {{"));
                c.indent();
                for (vname, _) in &variants {
                    c.line(format!("{vname},"));
                }
                c.dedent();
                c.line("}");
                c.blank();
                c.line(format!("impl {name} {{"));
                c.indent();
                c.line("pub fn as_i64(self) -> i64 {");
                c.indent();
                if variants.is_empty() {
                    c.line("0");
                } else {
                    c.line("match self {");
                    c.indent();
                    for (vname, lit) in &variants {
                        let iv = match lit {
                            EnumLiteral::Int(i) => *i,
                            _ => 0,
                        };
                        c.line(format!("Self::{vname} => {iv},"));
                    }
                    c.dedent();
                    c.line("}");
                }
                c.dedent();
                c.line("}");
                c.dedent();
                c.line("}");
                c.blank();
                c.line(format!("impl std::fmt::Display for {name} {{"));
                c.indent();
                c.line("fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {");
                c.indent();
                c.line("write!(f, \"{}\", self.as_i64())");
                c.dedent();
                c.line("}");
                c.dedent();
                c.line("}");
                c.blank();
                c.line(format!("impl serde::Serialize for {name} {{"));
                c.indent();
                c.line("fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {");
                c.indent();
                c.line("serializer.serialize_i64(self.as_i64())");
                c.dedent();
                c.line("}");
                c.dedent();
                c.line("}");
                c.blank();
                c.line(format!("impl<'de> serde::Deserialize<'de> for {name} {{"));
                c.indent();
                c.line("fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {");
                c.indent();
                c.line("let v = i64::deserialize(deserializer)?;");
                c.line("match v {");
                c.indent();
                let mut seen_ints = BTreeSet::new();
                for (vname, lit) in &variants {
                    let iv = match lit {
                        EnumLiteral::Int(i) => *i,
                        _ => 0,
                    };
                    if seen_ints.insert(iv) {
                        c.line(format!("{iv} => Ok(Self::{vname}),"));
                    }
                }
                c.line(format!(
                    "other => Err(serde::de::Error::custom(format!(\"invalid {name} value: {{other}}\"))),"
                ));
                c.dedent();
                c.line("}");
                c.dedent();
                c.line("}");
                c.dedent();
                c.line("}");
            }
            EnumBase::Number | EnumBase::Boolean => {
                c.line("#[derive(Clone, Copy, Debug, PartialEq)]");
                c.line(format!("pub enum {name} {{"));
                c.indent();
                for (vname, _) in &variants {
                    c.line(format!("{vname},"));
                }
                c.dedent();
                c.line("}");
                c.blank();
                c.line(format!("impl std::fmt::Display for {name} {{"));
                c.indent();
                c.line("fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {");
                c.indent();
                if variants.is_empty() {
                    c.line("write!(f, \"\")");
                } else {
                    c.line("match self {");
                    c.indent();
                    for (vname, lit) in &variants {
                        c.line(format!(
                            "Self::{vname} => write!(f, {}),",
                            dq_string(&lit.as_text())
                        ));
                    }
                    c.dedent();
                    c.line("}");
                }
                c.dedent();
                c.line("}");
                c.dedent();
                c.line("}");
                c.blank();
                c.line(format!("impl serde::Serialize for {name} {{"));
                c.indent();
                c.line("fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {");
                c.indent();
                if variants.is_empty() {
                    c.line("serializer.serialize_unit()");
                } else {
                    c.line("match self {");
                    c.indent();
                    for (vname, lit) in &variants {
                        match lit {
                            EnumLiteral::Bool(b) => {
                                c.line(format!("Self::{vname} => serializer.serialize_bool({b}),"));
                            }
                            EnumLiteral::Int(i) => {
                                c.line(format!(
                                    "Self::{vname} => serializer.serialize_f64({i}.0),"
                                ));
                            }
                            EnumLiteral::Num(n) => {
                                c.line(format!(
                                    "Self::{vname} => serializer.serialize_f64({n}_f64),"
                                ));
                            }
                            EnumLiteral::Str(s) => {
                                c.line(format!(
                                    "Self::{vname} => serializer.serialize_str({}),",
                                    dq_string(s)
                                ));
                            }
                        }
                    }
                    c.dedent();
                    c.line("}");
                }
                c.dedent();
                c.line("}");
                c.dedent();
                c.line("}");
                c.blank();
                c.line(format!("impl<'de> serde::Deserialize<'de> for {name} {{"));
                c.indent();
                c.line("fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {");
                c.indent();
                c.line("let val = serde_json::Value::deserialize(deserializer)?;");
                c.line("let s = val.to_string();");
                for (vname, lit) in &variants {
                    c.line(format!(
                        "if s == {} {{ return Ok(Self::{vname}); }}",
                        dq_string(&lit.as_text())
                    ));
                }
                c.line(format!(
                    "Err(serde::de::Error::custom(format!(\"invalid {name} value: {{val}}\")))"
                ));
                c.dedent();
                c.line("}");
                c.dedent();
                c.line("}");
            }
        }
        c.blank();
    }

    pub(crate) fn model_file(&self, sym: &str, model: &Model) -> String {
        let mut c = Code::new("    ");
        self.doc_header(&mut c);
        let empty_api_enums = BTreeMap::new();
        match &model.kind {
            ModelKind::Enum(e) => {
                self.emit_enum_decl(&mut c, sym, e, model.description.as_deref());
            }
            ModelKind::Object(o) => {
                self.emit_object_model(&mut c, sym, model, o, &empty_api_enums);
            }
            ModelKind::Union(u) => {
                self.emit_union_model(&mut c, sym, model, u, &empty_api_enums);
            }
        }
        c.finish()
    }

    fn emit_object_model(
        &self,
        c: &mut Code,
        sym: &str,
        model: &Model,
        o: &ObjectModel,
        api_enums: &BTreeMap<String, (String, String, InlineEnum)>,
    ) {
        // Emit inline enums owned by this model
        let mut own_enums: BTreeMap<String, (String, &InlineEnum)> = BTreeMap::new();
        let mut all_types: Vec<&TypeRef> = o.properties.iter().map(|p| &p.ty).collect();
        if let Some(ap) = &o.additional_properties {
            all_types.push(ap);
        }
        for t in all_types {
            let mut found = Vec::new();
            t.inline_enums(&mut found);
            for e in found {
                if let Some((owner, rs_ename, _)) = self.enum_owner.get(&e.name) {
                    if owner == &model.name {
                        own_enums.insert(e.name.clone(), (rs_ename.clone(), e));
                    }
                }
            }
        }
        for (_, (rs_ename, e)) in own_enums {
            self.emit_enum_decl(c, &rs_ename, &e.values, None);
        }

        if let Some(d) = &model.description {
            c.line(format!("/// {}", comment_text(d)));
        }
        c.line("#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]");
        c.line(format!("pub struct {sym} {{"));
        c.indent();

        let mut used_fields = BTreeSet::new();
        if o.additional_properties.is_some() {
            used_fields.insert("additional_properties".to_string());
        }
        let mut field_plans: Vec<(String, String, bool, &Property)> = Vec::new();
        for p in &o.properties {
            let fname = dedupe(&rs_field_name(&p.name), &mut used_fields);
            let (fty, is_opt) = self.rs_field_type(p, api_enums);
            if let Some(d) = &p.description {
                c.line(format!("/// {}", comment_text(d)));
            }
            if fname != p.name {
                c.line(format!("#[serde(rename = {})]", dq_string(&p.name)));
            }
            if !p.required && is_opt {
                c.line("#[serde(default, skip_serializing_if = \"Option::is_none\")]");
            } else if !p.required {
                c.line("#[serde(default)]");
            }
            c.line(format!("pub {fname}: {fty},"));
            field_plans.push((fname, fty, is_opt, p));
        }
        if let Some(ap) = &o.additional_properties {
            let ap_ty = self.rs_elem_type(ap, api_enums);
            c.line("#[serde(flatten, default)]");
            c.line(format!(
                "pub additional_properties: std::collections::BTreeMap<String, {ap_ty}>,"
            ));
        }
        c.dedent();
        c.line("}");
        c.blank();

        // Constructor `new(...)` taking required fields
        let req_params: Vec<String> = field_plans
            .iter()
            .filter(|(_, _, _, p)| p.required)
            .map(|(fname, fty, _, _)| format!("{fname}: {fty}"))
            .collect();
        c.line(format!("impl {sym} {{"));
        c.indent();
        c.line(format!("pub fn new({}) -> Self {{", req_params.join(", ")));
        c.indent();
        c.line("Self {");
        c.indent();
        for (fname, _, is_opt, p) in &field_plans {
            if p.required {
                c.line(format!("{fname},"));
            } else if *is_opt {
                c.line(format!("{fname}: None,"));
            } else {
                c.line(format!("{fname}: serde_json::Value::Null,"));
            }
        }
        if o.additional_properties.is_some() {
            c.line("additional_properties: std::collections::BTreeMap::new(),");
        }
        c.dedent();
        c.line("}");
        c.dedent();
        c.line("}");
        c.dedent();
        c.line("}");
        c.blank();
    }

    fn emit_union_model(
        &self,
        c: &mut Code,
        sym: &str,
        model: &Model,
        u: &UnionModel,
        api_enums: &BTreeMap<String, (String, String, InlineEnum)>,
    ) {
        // Emit inline enums owned by this union model
        let mut own_enums: BTreeMap<String, (String, &InlineEnum)> = BTreeMap::new();
        for v in &u.variants {
            let mut found = Vec::new();
            v.inline_enums(&mut found);
            for e in found {
                if let Some((owner, rs_ename, _)) = self.enum_owner.get(&e.name) {
                    if owner == &model.name {
                        own_enums.insert(e.name.clone(), (rs_ename.clone(), e));
                    }
                }
            }
        }
        for (_, (rs_ename, e)) in own_enums {
            self.emit_enum_decl(c, &rs_ename, &e.values, None);
        }

        if let Some(d) = &model.description {
            c.line(format!("/// {}", comment_text(d)));
        }

        // Build variant list: (VariantName, inner_type, is_boxed, ir_model_name)
        let mut used = BTreeSet::new();
        let mut variants: Vec<(String, String, bool, Option<String>)> = Vec::new();
        for (idx, v) in u.variants.iter().enumerate() {
            let (raw_vname, inner_ty, boxed, ir_m) = match &v.kind {
                TypeKind::Model(n) => {
                    let m = self.model_name(n);
                    (
                        m.clone(),
                        format!("crate::models::{m}"),
                        true,
                        Some(n.clone()),
                    )
                }
                TypeKind::Enum(e) => (
                    model_symbol(&e.name),
                    self.inline_enum_rs_name(&e.name, api_enums),
                    false,
                    None,
                ),
                _ => (
                    format!("Variant{}", idx + 1),
                    self.rs_base_type(v, api_enums, false),
                    false,
                    None,
                ),
            };
            let vname = dedupe(&rs_variant_name(&raw_vname, false), &mut used);
            variants.push((vname, inner_ty, boxed, ir_m));
        }

        let discriminated = u.discriminator.as_ref().filter(|d| !d.mapping.is_empty());

        if discriminated.is_some() {
            c.line("#[derive(Clone, Debug, PartialEq, serde::Serialize)]");
            c.line("#[serde(untagged)]");
        } else {
            c.line("#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]");
            c.line("#[serde(untagged)]");
        }
        c.line(format!("pub enum {sym} {{"));
        c.indent();
        for (vname, inner_ty, boxed, _) in &variants {
            if *boxed {
                c.line(format!("{vname}(Box<{inner_ty}>),"));
            } else {
                c.line(format!("{vname}({inner_ty}),"));
            }
        }
        if variants.is_empty() {
            c.line("Unknown(serde_json::Value),");
        }
        c.dedent();
        c.line("}");
        c.blank();

        // Discriminated Deserialize implementation
        if let Some(d) = discriminated {
            c.line(format!("impl<'de> serde::Deserialize<'de> for {sym} {{"));
            c.indent();
            c.line("fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {");
            c.indent();
            c.line("let val = serde_json::Value::deserialize(deserializer)?;");
            c.line(format!(
                "if let Some(tag) = val.get({}).and_then(serde_json::Value::as_str) {{",
                dq_string(&d.property)
            ));
            c.indent();
            c.line("match tag {");
            c.indent();
            let mut matched_tags = BTreeSet::new();
            for (disc_val, target_ir) in &d.mapping {
                if !matched_tags.insert(disc_val.clone()) {
                    continue;
                }
                if let Some((vname, inner_ty, boxed, _)) = variants
                    .iter()
                    .find(|(_, _, _, m)| m.as_deref() == Some(target_ir.as_str()))
                {
                    let wrap = if *boxed {
                        format!("Self::{vname}(Box::new(v))")
                    } else {
                        format!("Self::{vname}(v)")
                    };
                    c.line(format!("{} => {{", dq_string(disc_val)));
                    c.indent();
                    c.line(format!(
                        "let v: {inner_ty} = serde_json::from_value(val).map_err(serde::de::Error::custom)?;"
                    ));
                    c.line(format!("return Ok({wrap});"));
                    c.dedent();
                    c.line("}");
                }
            }
            c.line("_ => {}");
            c.dedent();
            c.line("}");
            c.dedent();
            c.line("}");
            // Fallback: try variants in declaration order
            for (vname, inner_ty, boxed, _) in &variants {
                let wrap = if *boxed {
                    format!("Self::{vname}(Box::new(v))")
                } else {
                    format!("Self::{vname}(v)")
                };
                c.line(format!(
                    "if let Ok(v) = serde_json::from_value::<{inner_ty}>(val.clone()) {{ return Ok({wrap}); }}"
                ));
            }
            c.line(format!(
                "Err(serde::de::Error::custom(\"data did not match any variant of {sym}\"))"
            ));
            c.dedent();
            c.line("}");
            c.dedent();
            c.line("}");
            c.blank();
        }

        // Narrowing helper methods (`is_<variant>` / `as_<variant>`)
        if !variants.is_empty() {
            c.line(format!("impl {sym} {{"));
            c.indent();
            let mut used_methods = BTreeSet::new();
            for (vname, inner_ty, boxed, _) in &variants {
                let snake = snake_case(vname);
                let is_fn = dedupe(&format!("is_{snake}"), &mut used_methods);
                let as_fn = dedupe(&format!("as_{snake}"), &mut used_methods);
                c.line(format!("pub fn {is_fn}(&self) -> bool {{"));
                c.indent();
                c.line(format!("matches!(self, Self::{vname}(_))"));
                c.dedent();
                c.line("}");
                c.blank();
                c.line(format!("pub fn {as_fn}(&self) -> Option<&{inner_ty}> {{"));
                c.indent();
                if *boxed {
                    c.line(format!(
                        "match self {{ Self::{vname}(v) => Some(v.as_ref()), _ => None }}"
                    ));
                } else {
                    c.line(format!(
                        "match self {{ Self::{vname}(v) => Some(v), _ => None }}"
                    ));
                }
                c.dedent();
                c.line("}");
                c.blank();
            }
            c.dedent();
            c.line("}");
            c.blank();
        }
    }

    pub(crate) fn api_enum_owners(
        &self,
        groups: &BTreeMap<String, Vec<&Operation>>,
        api_meta: &BTreeMap<String, (String, String)>,
    ) -> BTreeMap<String, (String, String, InlineEnum)> {
        let mut out: BTreeMap<String, (String, String, InlineEnum)> = BTreeMap::new();
        let mut used: BTreeSet<String> = self.names.values().cloned().collect();
        for (_, rs_name, _) in self.enum_owner.values() {
            used.insert(rs_name.clone());
        }
        for (tag, ops) in groups {
            let mod_name = api_meta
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
                    if self.enum_owner.contains_key(&e.name) || out.contains_key(&e.name) {
                        continue;
                    }
                    let rs_name = dedupe(&model_symbol(&e.name), &mut used);
                    out.insert(e.name.clone(), (mod_name.clone(), rs_name, e.clone()));
                }
            }
        }
        out
    }

    fn op_params(&self, op: &'a Operation) -> Vec<RsParam<'a>> {
        let mut used = BTreeSet::new();
        for reserved in [
            "self",
            "url",
            "query",
            "headers",
            "body",
            "cookies",
            "req",
            "resp",
            "form_pairs",
        ] {
            used.insert(reserved.to_string());
        }
        let mut out = Vec::new();
        for p in &op.params {
            out.push(RsParam {
                name: dedupe(&rs_field_name(&p.name), &mut used),
                required: p.required,
                ty: p.ty.clone(),
                slot: RsSlot::Param(p),
            });
        }
        if let Some(b) = &op.body {
            match b.kind {
                BodyKind::Multipart | BodyKind::FormUrlEncoded => {
                    for f in &b.form_fields {
                        out.push(RsParam {
                            name: dedupe(&rs_field_name(&f.name), &mut used),
                            required: f.required,
                            ty: f.ty.clone(),
                            slot: RsSlot::Form(f),
                        });
                    }
                }
                _ => out.push(RsParam {
                    name: dedupe(&rs_field_name(&b.param_name), &mut used),
                    required: b.required,
                    ty: b.ty.clone().unwrap_or_else(TypeRef::any),
                    slot: RsSlot::Body,
                }),
            }
        }
        out
    }

    fn return_type(
        &self,
        op: &Operation,
        api_enums: &BTreeMap<String, (String, String, InlineEnum)>,
    ) -> String {
        match &op.success {
            Some(s) => match s.kind {
                ResponseKind::Json => {
                    s.ty.as_ref()
                        .map(|t| self.rs_base_type(t, api_enums, false))
                        .unwrap_or_else(|| "serde_json::Value".to_string())
                }
                ResponseKind::Binary => "Vec<u8>".to_string(),
                ResponseKind::Text => "String".to_string(),
                ResponseKind::Empty => "()".to_string(),
            },
            None => "()".to_string(),
        }
    }

    fn api_file(
        &self,
        struct_name: &str,
        mod_name: &str,
        ops: &[&'a Operation],
        api_enums: &BTreeMap<String, (String, String, InlineEnum)>,
    ) -> (String, Vec<(String, String)>) {
        let mut c = Code::new("    ");
        self.doc_header(&mut c);
        c.line("use std::collections::BTreeMap;");
        c.line("use crate::apis::configuration::{encode_basic_auth, urlencode, ApiError, Configuration, HttpRequest, HttpTransport, ResponseContent};");
        c.blank();

        // Emit inline enums owned by this API module
        for (owner_mod, rs_name, e) in api_enums.values() {
            if owner_mod == mod_name {
                self.emit_enum_decl(&mut c, rs_name, &e.values, None);
            }
        }

        c.line(format!("pub struct {struct_name}<'a, T: HttpTransport> {{"));
        c.indent();
        c.line("pub configuration: &'a Configuration,");
        c.line("pub transport: &'a T,");
        c.dedent();
        c.line("}");
        c.blank();

        c.line(format!(
            "impl<'a, T: HttpTransport> {struct_name}<'a, T> {{"
        ));
        c.indent();
        c.line("pub fn new(configuration: &'a Configuration, transport: &'a T) -> Self {");
        c.indent();
        c.line("Self { configuration, transport }");
        c.dedent();
        c.line("}");

        let mut used_methods = BTreeSet::new();
        used_methods.insert("new".to_string());
        let mut methods = Vec::new();
        for op in ops {
            let method = dedupe(&method_name(&op.operation_id), &mut used_methods);
            c.blank();
            self.emit_operation(&mut c, op, &method, api_enums);
            methods.push((op.operation_id.clone(), method));
        }

        c.dedent();
        c.line("}");
        (c.finish(), methods)
    }

    fn emit_operation(
        &self,
        c: &mut Code,
        op: &Operation,
        method: &str,
        api_enums: &BTreeMap<String, (String, String, InlineEnum)>,
    ) {
        let params = self.op_params(op);
        let ret = self.return_type(op, api_enums);

        if let Some(doc) = op.summary.as_deref().or(op.description.as_deref()) {
            c.line(format!("/// {}", comment_text(doc)));
        }

        let mut sig = vec!["&self".to_string()];
        for p in &params {
            let base = self.rs_base_type(&p.ty, api_enums, false);
            let pty = if p.required && (!p.ty.nullable || matches!(p.ty.kind, TypeKind::Any)) {
                base
            } else {
                format!("Option<{base}>")
            };
            sig.push(format!("{}: {pty}", p.name));
        }
        c.line(format!(
            "pub fn {method}({}) -> Result<{ret}, ApiError<serde_json::Value>> {{",
            sig.join(", ")
        ));
        c.indent();

        c.line(format!(
            "let mut url = format!(\"{{}}{{}}\", self.configuration.base_path.trim_end_matches('/'), {});",
            dq_string(&op.path)
        ));
        for p in &params {
            let RsSlot::Param(raw) = p.slot else { continue };
            if raw.location != ParamLocation::Path {
                continue;
            }
            let is_direct = p.required && (!p.ty.nullable || matches!(p.ty.kind, TypeKind::Any));
            let val_expr = self.param_to_string_expr(&p.ty, &p.name, is_direct);
            c.line(format!(
                "url = url.replace({}, &urlencode(&{val_expr}));",
                dq_string(&format!("{{{}}}", raw.name))
            ));
        }

        c.line("let mut query: Vec<(String, String)> = Vec::new();");
        c.line("let mut headers: BTreeMap<String, String> = self.configuration.default_headers.clone();");
        c.line("if let Some(ua) = &self.configuration.user_agent { headers.entry(\"User-Agent\".to_string()).or_insert_with(|| ua.clone()); }");

        let mut has_cookies = false;
        for p in &params {
            if matches!(p.slot, RsSlot::Param(raw) if raw.location == ParamLocation::Cookie) {
                has_cookies = true;
            }
        }
        for scheme_name in &op.security {
            if matches!(
                self.ir.security_schemes.get(scheme_name),
                Some(SecurityScheme::ApiKey {
                    location: ParamLocation::Cookie,
                    ..
                })
            ) {
                has_cookies = true;
            }
        }
        if has_cookies {
            c.line("let mut cookies: Vec<String> = Vec::new();");
        }

        for p in &params {
            let RsSlot::Param(raw) = p.slot else { continue };
            let is_direct = p.required && (!p.ty.nullable || matches!(p.ty.kind, TypeKind::Any));
            match raw.location {
                ParamLocation::Query => {
                    if is_direct {
                        self.emit_rs_query_push(c, &raw.name, &p.name, &p.ty, raw.delimiter());
                    } else {
                        c.line(format!("if let Some(ref _v) = {} {{", p.name));
                        c.indent();
                        self.emit_rs_query_push(c, &raw.name, "_v", &p.ty, raw.delimiter());
                        c.dedent();
                        c.line("}");
                    }
                }
                ParamLocation::Header => {
                    if is_direct {
                        let s = self.param_to_string_expr(&p.ty, &p.name, true);
                        c.line(format!(
                            "headers.insert({}.to_string(), {s});",
                            dq_string(&raw.name)
                        ));
                    } else {
                        c.line(format!("if let Some(ref _v) = {} {{", p.name));
                        c.indent();
                        let s = self.param_to_string_expr(&p.ty, "_v", true);
                        c.line(format!(
                            "headers.insert({}.to_string(), {s});",
                            dq_string(&raw.name)
                        ));
                        c.dedent();
                        c.line("}");
                    }
                }
                ParamLocation::Cookie => {
                    if is_direct {
                        let s = self.param_to_string_expr(&p.ty, &p.name, true);
                        c.line(format!(
                            "cookies.push(format!(\"{{}}={{}}\", {}, urlencode(&{s})));",
                            dq_string(&raw.name)
                        ));
                    } else {
                        c.line(format!("if let Some(ref _v) = {} {{", p.name));
                        c.indent();
                        let s = self.param_to_string_expr(&p.ty, "_v", true);
                        c.line(format!(
                            "cookies.push(format!(\"{{}}={{}}\", {}, urlencode(&{s})));",
                            dq_string(&raw.name)
                        ));
                        c.dedent();
                        c.line("}");
                    }
                }
                ParamLocation::Path => {}
            }
        }

        // Security
        for scheme_name in &op.security {
            let Some(scheme) = self.ir.security_schemes.get(scheme_name) else {
                continue;
            };
            match scheme {
                SecurityScheme::Bearer { .. }
                | SecurityScheme::OAuth2
                | SecurityScheme::OpenIdConnect => {
                    c.line("if let Some(ref token) = self.configuration.bearer_access_token {");
                    c.indent();
                    c.line("headers.insert(\"Authorization\".to_string(), format!(\"Bearer {token}\"));");
                    c.dedent();
                    c.line("}");
                }
                SecurityScheme::Basic => {
                    c.line("if let Some((ref user, ref pass)) = self.configuration.basic_auth {");
                    c.indent();
                    c.line("headers.insert(\"Authorization\".to_string(), format!(\"Basic {}\", encode_basic_auth(user, pass.as_deref())));");
                    c.dedent();
                    c.line("}");
                }
                SecurityScheme::ApiKey { name, location } => {
                    c.line(format!(
                        "if let Some(val) = self.configuration.resolve_api_key({}, {}) {{",
                        dq_string(scheme_name),
                        dq_string(name)
                    ));
                    c.indent();
                    match location {
                        ParamLocation::Query => {
                            c.line(format!(
                                "query.push(({}.to_string(), val));",
                                dq_string(name)
                            ));
                        }
                        ParamLocation::Cookie => {
                            c.line(format!(
                                "cookies.push(format!(\"{{}}={{}}\", {}, urlencode(&val)));",
                                dq_string(name)
                            ));
                        }
                        _ => {
                            c.line(format!(
                                "headers.insert({}.to_string(), val);",
                                dq_string(name)
                            ));
                        }
                    }
                    c.dedent();
                    c.line("}");
                }
            }
        }

        if has_cookies {
            c.line("if !cookies.is_empty() { headers.insert(\"Cookie\".to_string(), cookies.join(\"; \")); }");
        }

        // Body
        match &op.body {
            None => {
                c.line("let body: Option<Vec<u8>> = None;");
            }
            Some(b) => {
                c.line(format!(
                    "headers.insert(\"Content-Type\".to_string(), {}.to_string());",
                    dq_string(&b.content_type)
                ));
                match b.kind {
                    BodyKind::Json => {
                        if let Some(p) = params.iter().find(|p| matches!(p.slot, RsSlot::Body)) {
                            let is_direct = p.required
                                && (!p.ty.nullable || matches!(p.ty.kind, TypeKind::Any));
                            if is_direct {
                                c.line(format!(
                                    "let body: Option<Vec<u8>> = Some(serde_json::to_vec(&{}).map_err(ApiError::Serde)?);",
                                    p.name
                                ));
                            } else {
                                c.line(format!(
                                    "let body: Option<Vec<u8>> = match {}.as_ref() {{",
                                    p.name
                                ));
                                c.indent();
                                c.line("Some(_b) => Some(serde_json::to_vec(_b).map_err(ApiError::Serde)?),");
                                c.line("None => None,");
                                c.dedent();
                                c.line("};");
                            }
                        } else {
                            c.line("let body: Option<Vec<u8>> = None;");
                        }
                    }
                    BodyKind::Binary => {
                        if let Some(p) = params.iter().find(|p| matches!(p.slot, RsSlot::Body)) {
                            let is_direct = p.required && !p.ty.nullable;
                            if is_direct {
                                c.line(format!("let body: Option<Vec<u8>> = Some({});", p.name));
                            } else {
                                c.line(format!("let body: Option<Vec<u8>> = {};", p.name));
                            }
                        } else {
                            c.line("let body: Option<Vec<u8>> = None;");
                        }
                    }
                    BodyKind::Text => {
                        if let Some(p) = params.iter().find(|p| matches!(p.slot, RsSlot::Body)) {
                            let is_direct = p.required && !p.ty.nullable;
                            if is_direct {
                                c.line(format!(
                                    "let body: Option<Vec<u8>> = Some({}.into_bytes());",
                                    p.name
                                ));
                            } else {
                                c.line(format!(
                                    "let body: Option<Vec<u8>> = {}.map(|s| s.into_bytes());",
                                    p.name
                                ));
                            }
                        } else {
                            c.line("let body: Option<Vec<u8>> = None;");
                        }
                    }
                    BodyKind::Multipart | BodyKind::FormUrlEncoded => {
                        c.line("let mut form_pairs: Vec<String> = Vec::new();");
                        for p in &params {
                            let RsSlot::Form(f) = p.slot else { continue };
                            let is_direct = p.required
                                && (!p.ty.nullable || matches!(p.ty.kind, TypeKind::Any));
                            if is_direct {
                                let s = self.form_val_expr(&p.ty, &p.name);
                                c.line(format!(
                                    "form_pairs.push(format!(\"{{}}={{}}\", {}, urlencode(&{s})));",
                                    dq_string(&f.name)
                                ));
                            } else {
                                c.line(format!("if let Some(ref _v) = {} {{", p.name));
                                c.indent();
                                let s = self.form_val_expr(&p.ty, "_v");
                                c.line(format!(
                                    "form_pairs.push(format!(\"{{}}={{}}\", {}, urlencode(&{s})));",
                                    dq_string(&f.name)
                                ));
                                c.dedent();
                                c.line("}");
                            }
                        }
                        c.line(
                            "let body: Option<Vec<u8>> = Some(form_pairs.join(\"&\").into_bytes());",
                        );
                    }
                }
            }
        }

        c.line(format!(
            "let req = HttpRequest {{ method: {}.to_string(), url, query, headers, body }};",
            dq_string(&op.method)
        ));
        c.line("let resp = self.transport.send(req).map_err(ApiError::Transport)?;");
        c.line("if !(200..300).contains(&resp.status) {");
        c.indent();
        c.line("let content = String::from_utf8_lossy(&resp.body).to_string();");
        c.line("let entity = serde_json::from_slice(&resp.body).ok();");
        c.line("return Err(ApiError::ResponseError(ResponseContent { status: resp.status, content, entity }));");
        c.dedent();
        c.line("}");

        match op.success.as_ref().map(|s| s.kind) {
            Some(ResponseKind::Json) => {
                c.line("serde_json::from_slice(&resp.body).map_err(ApiError::Serde)");
            }
            Some(ResponseKind::Binary) => {
                c.line("Ok(resp.body)");
            }
            Some(ResponseKind::Text) => {
                c.line("Ok(String::from_utf8_lossy(&resp.body).to_string())");
            }
            Some(ResponseKind::Empty) | None => {
                c.line("Ok(())");
            }
        }

        c.dedent();
        c.line("}");
    }

    fn readme(&self, api_meta: &BTreeMap<String, (String, String)>) -> String {
        let mut s = format!(
            "# {} — Rust client\n\nGenerated by [openapi-generator-rs](https://github.com/louismarie/openapi-generator-rs) from OpenAPI document version `{}`.\n\n",
            self.ir.title, self.ir.version
        );
        s.push_str(&format!(
            "```rust\nuse {}::apis::configuration::Configuration;\n",
            self.pkg
        ));
        if let Some((_, (struct_name, _))) = api_meta.iter().next() {
            s.push_str(&format!(
                "// With `--features reqwest-client`:\n// let transport = {}::apis::configuration::ReqwestTransport::default();\n// let cfg = Configuration::default();\n// let api = {}::apis::{struct_name}::new(&cfg, &transport);\n",
                self.pkg, self.pkg
            ));
        }
        s.push_str("```\n\n## Models\n\n");
        for sym in self.names.values() {
            s.push_str(&format!("- `{sym}`\n"));
        }
        s
    }

    fn is_enum_model(&self, name: &str) -> bool {
        matches!(
            self.ir.model(name).map(|m| &m.kind),
            Some(ModelKind::Enum(_))
        )
    }

    fn param_to_string_expr(&self, ty: &TypeRef, var: &str, direct: bool) -> String {
        let inner = match &ty.kind {
            TypeKind::String
            | TypeKind::Date
            | TypeKind::DateTime
            | TypeKind::Uuid
            | TypeKind::Decimal
            | TypeKind::Integer
            | TypeKind::Long
            | TypeKind::Float
            | TypeKind::Double
            | TypeKind::Number
            | TypeKind::Boolean
            | TypeKind::Const(_)
            | TypeKind::Enum(_) => format!("format!(\"{{{var}}}\")"),
            TypeKind::Model(n) if self.is_enum_model(n) => format!("format!(\"{{{var}}}\")"),
            TypeKind::Array(elem) => {
                let elem_inner = self.param_to_string_expr(elem, "_x", true);
                let elem_str = if elem.nullable && !matches!(elem.kind, TypeKind::Any) {
                    format!("_e.as_ref().map(|_x| {elem_inner}).unwrap_or_default()")
                } else {
                    self.param_to_string_expr(elem, "_e", true)
                };
                format!("{var}.iter().map(|_e| {elem_str}).collect::<Vec<_>>().join(\",\")")
            }
            _ => format!("serde_json::to_string(&{var}).unwrap_or_default()"),
        };
        if direct {
            inner
        } else {
            format!(
                "{var}.as_ref().map(|_v| {}).unwrap_or_default()",
                self.param_to_string_expr(ty, "_v", true)
            )
        }
    }

    fn form_val_expr(&self, ty: &TypeRef, var: &str) -> String {
        match &ty.kind {
            TypeKind::Binary => format!("String::from_utf8_lossy(&{var}).to_string()"),
            _ => self.param_to_string_expr(ty, var, true),
        }
    }

    fn emit_rs_query_push(
        &self,
        c: &mut Code,
        raw_name: &str,
        var: &str,
        ty: &TypeRef,
        delimiter: Option<&str>,
    ) {
        match &ty.kind {
            TypeKind::Array(elem) if delimiter.is_none() => {
                c.line(format!("for _item in {var}.iter() {{"));
                c.indent();
                let item_s = if elem.nullable && !matches!(elem.kind, TypeKind::Any) {
                    format!(
                        "_item.as_ref().map(|_x| {}).unwrap_or_default()",
                        self.param_to_string_expr(elem, "_x", true)
                    )
                } else {
                    self.param_to_string_expr(elem, "_item", true)
                };
                c.line(format!(
                    "query.push(({}.to_string(), {item_s}));",
                    dq_string(raw_name)
                ));
                c.dedent();
                c.line("}");
            }
            TypeKind::Array(elem) => {
                let sep = delimiter.unwrap_or(",");
                let elem_inner = self.param_to_string_expr(elem, "_x", true);
                let elem_str = if elem.nullable && !matches!(elem.kind, TypeKind::Any) {
                    format!("_e.as_ref().map(|_x| {elem_inner}).unwrap_or_default()")
                } else {
                    self.param_to_string_expr(elem, "_e", true)
                };
                c.line(format!(
                    "query.push(({}.to_string(), {var}.iter().map(|_e| {elem_str}).collect::<Vec<_>>().join({})));",
                    dq_string(raw_name),
                    dq_string(sep)
                ));
            }
            _ => {
                let s = self.param_to_string_expr(ty, var, true);
                c.line(format!(
                    "query.push(({}.to_string(), {s}));",
                    dq_string(raw_name)
                ));
            }
        }
    }
}

/// Detect all models participating in a direct size cycle (through struct fields or Option<Model>,
/// excluding Vec/BTreeMap which heap-allocate) so Rust structs wrap cyclic edges in `Box<T>`.
fn detect_size_cycles(ir: &Ir) -> BTreeSet<String> {
    let mut adj: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (name, model) in &ir.models {
        let mut edges = Vec::new();
        if let ModelKind::Object(o) = &model.kind {
            for p in &o.properties {
                if let TypeKind::Model(target) = &p.ty.kind {
                    if matches!(
                        ir.models.get(target).map(|m| &m.kind),
                        Some(ModelKind::Object(_)) | Some(ModelKind::Union(_))
                    ) {
                        edges.push(target.as_str());
                    }
                }
            }
        }
        adj.insert(name.as_str(), edges);
    }

    let mut cyclic = BTreeSet::new();
    for start in adj.keys().copied() {
        let mut stack: Vec<&str> = adj.get(start).cloned().unwrap_or_default();
        let mut seen = BTreeSet::new();
        while let Some(node) = stack.pop() {
            if node == start {
                cyclic.insert(start.to_string());
                break;
            }
            if seen.insert(node) {
                if let Some(nexts) = adj.get(node) {
                    stack.extend(nexts.iter().copied());
                }
            }
        }
    }
    cyclic
}

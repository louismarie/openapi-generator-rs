//! `go-server` generator: idiomatic, zero-dependency Go 1.22+ `net/http` server package
//! featuring pattern-based `http.ServeMux` routing (`"GET /pets/{petId}"`), per-tag
//! `*APIServicer` handler interfaces, `*APIController` adapters, strict JSON request decoding &
//! OpenAPI 3.0/3.1 constraint validation (`Validate() error`), typed `APIError` JSON error
//! responder, multipart/form/binary/text body parsing, and security scheme extractors
//! (`bearer`, `apiKey` header/query/cookie, `basic`, `oauth2`) respecting `security: []`.

use super::{banner_lines, model_inline_enums, Code};
use crate::error::Result;
use crate::ir::*;
use crate::naming::{
    comment_text, dedupe, dq_string, enum_member_screaming, go_exported, snake_case,
    starts_with_digit, GO_KEYWORDS,
};
use crate::{GeneratedSdk, GeneratorOptions};
use std::collections::{BTreeMap, BTreeSet};

const GO_SERVER_RESERVED_SYMBOLS: &[&str] = &[
    "APIError",
    "AuthCredentials",
    "AuthFromContext",
    "Authenticator",
    "BadRequestError",
    "DecodeJSONRequest",
    "DefaultAuthenticator",
    "DefaultErrorHandler",
    "EncodeResponse",
    "ErrorHandlerFunc",
    "ErrorResponse",
    "ExtractAPIKey",
    "ExtractBasicAuth",
    "ExtractBearerAuth",
    "ExtractOAuth2Auth",
    "ForbiddenError",
    "FormFile",
    "ImplResponse",
    "InternalServerError",
    "Middleware",
    "NewAPIError",
    "NewRouter",
    "NotFoundError",
    "Response",
    "RouteRegistrar",
    "RouterOption",
    "SecuritySchemeInfo",
    "SecuritySchemes",
    "UnauthorizedError",
    "UnprocessableEntityError",
    "Validator",
    "WithAuthCredentials",
    "WithAuthenticator",
    "WithErrorHandler",
    "WithMiddleware",
    "WithStrictAuth",
    "authContextKey",
    "controllerConfig",
    "parseBoolParam",
    "parseFloat32Param",
    "parseFloat64Param",
    "parseInt32Param",
    "parseInt64Param",
    "parseSliceParam",
    "parseTimeParam",
    "readMultipartFile",
    "readMultipartFiles",
];

pub fn generate(ir: &Ir, opts: &GeneratorOptions) -> Result<GeneratedSdk> {
    let pkg = package_name(opts);
    let module_path = opts
        .get("moduleName")
        .or_else(|| opts.get("gitRepoId"))
        .map(str::to_string)
        .unwrap_or_else(|| format!("github.com/openapi-generator-rs/{pkg}"));

    let ctx = GoServer::new(ir, &pkg);
    let mut files = BTreeMap::new();

    files.insert(
        "go.mod".to_string(),
        format!("module {module_path}\n\ngo 1.22\n"),
    );
    files.insert("server.go".to_string(), ctx.server_file());
    files.insert("router.go".to_string(), ctx.router_file());

    let groups = ir.operations_by_tag();
    let mut used_files: BTreeSet<String> = ["server".to_string(), "router".to_string()]
        .into_iter()
        .collect();
    let mut used_pkg_symbols = ctx.used_types.clone();

    // Plan per-tag servicer & controller names
    let mut api_meta: BTreeMap<String, (String, String, String)> = BTreeMap::new();
    for tag in groups.keys() {
        let base_tag = go_exported(if tag.is_empty() { "default" } else { tag });
        let servicer = dedupe(&format!("{base_tag}APIServicer"), &mut used_pkg_symbols);
        let controller = dedupe(&format!("{base_tag}APIController"), &mut used_pkg_symbols);
        let _ctor = dedupe(&format!("New{controller}"), &mut used_pkg_symbols);
        let mut fbase = api_file_base(tag);
        if fbase.ends_with("_test") {
            fbase.push_str("_api");
        }
        let file_base = dedupe(&fbase, &mut used_files);
        api_meta.insert(tag.clone(), (servicer, controller, file_base));
    }

    let api_enum_owner = ctx.api_enum_owners(&groups, &api_meta, &mut used_pkg_symbols);

    // Models
    for (ir_name, model) in &ir.models {
        let go_name = ctx.model_name(ir_name);
        let mut fbase = format!("model_{}", snake_case(&go_name));
        if fbase.ends_with("_test") {
            fbase.push_str("_model");
        }
        let file_base = dedupe(&fbase, &mut used_files);
        let content = ctx.model_file(&go_name, model, &mut used_pkg_symbols);
        files.insert(format!("{file_base}.go"), content);
    }

    // APIs
    let mut operations = BTreeMap::new();
    for (tag, ops) in &groups {
        let (servicer, controller, file_base) = api_meta.get(tag).cloned().unwrap_or_else(|| {
            (
                "DefaultAPIServicer".to_string(),
                "DefaultAPIController".to_string(),
                "api_default".to_string(),
            )
        });
        let (content, methods) = ctx.api_file(
            &servicer,
            &controller,
            ops,
            &api_enum_owner,
            &mut used_pkg_symbols,
        );
        for (op_id, method) in methods {
            operations.insert(op_id, method);
        }
        files.insert(format!("{file_base}.go"), content);
    }

    files.insert("README.md".to_string(), ctx.readme_file(&api_meta));

    Ok(GeneratedSdk {
        target: "go-server".to_string(),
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
        .unwrap_or("openapiserver");
    let mut clean: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
        .map(|c| c.to_ascii_lowercase())
        .collect();
    if clean.is_empty() {
        clean = "openapiserver".to_string();
    }
    if starts_with_digit(&clean) || GO_KEYWORDS.contains(&clean.as_str()) {
        clean = format!("pkg{clean}");
    }
    clean
}

fn api_file_base(tag: &str) -> String {
    let s = snake_case(tag);
    if s.is_empty() {
        "api_default".to_string()
    } else {
        format!("api_{s}")
    }
}

fn model_symbol(ir_name: &str) -> String {
    let base = go_exported(ir_name);
    if GO_SERVER_RESERVED_SYMBOLS.contains(&base.as_str()) {
        format!("Model{base}")
    } else {
        base
    }
}

fn method_name(operation_id: &str) -> String {
    let p = go_exported(operation_id);
    if p.is_empty() {
        "Operation".to_string()
    } else {
        p
    }
}

/// Sanitize an OpenAPI path template into a valid Go 1.22 `http.ServeMux` pattern
/// and return `(pattern, map<raw_param_name -> mux_wildcard_name>)`.
fn build_go_mux_pattern(
    method: &str,
    raw_path: &str,
    is_webhook: bool,
) -> (String, BTreeMap<String, String>) {
    let prefixed = if is_webhook {
        if raw_path.starts_with('/') {
            format!("/webhooks{raw_path}")
        } else {
            format!("/webhooks/{raw_path}")
        }
    } else if raw_path.starts_with('/') {
        raw_path.to_string()
    } else {
        format!("/{raw_path}")
    };

    let mut used_wildcards = BTreeSet::new();
    let mut param_map = BTreeMap::new();
    let mut out_segments = Vec::new();

    for seg in prefixed.split('/').skip(1) {
        if seg.starts_with('{')
            && seg.ends_with('}')
            && seg.len() > 2
            && !seg[1..seg.len() - 1].contains('{')
        {
            let raw_name = &seg[1..seg.len() - 1];
            let wc = sanitize_go_wildcard(raw_name, &mut used_wildcards);
            param_map.insert(raw_name.to_string(), wc.clone());
            out_segments.push(format!("{{{wc}}}"));
        } else if seg.contains('{') && seg.contains('}') {
            // Partial segment template like `{id}.json` -> capture whole segment as wildcard
            let inner = seg
                .split_once('{')
                .and_then(|(_, rest)| rest.split_once('}'))
                .map(|(n, _)| n)
                .unwrap_or("param");
            let wc = sanitize_go_wildcard(inner, &mut used_wildcards);
            param_map.insert(inner.to_string(), wc.clone());
            out_segments.push(format!("{{{wc}}}"));
        } else {
            out_segments.push(seg.to_string());
        }
    }

    let clean_path = if out_segments.is_empty() {
        "/".to_string()
    } else {
        format!("/{}", out_segments.join("/"))
    };
    (format!("{method} {clean_path}"), param_map)
}

fn sanitize_go_wildcard(raw: &str, used: &mut BTreeSet<String>) -> String {
    let mut out = String::new();
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() || starts_with_digit(&out) {
        out = format!("p_{out}");
    }
    dedupe(&out, used)
}

/// Normalized signature for detecting colliding Go 1.22 ServeMux route patterns.
fn mux_collision_key(pattern: &str) -> String {
    let mut out = String::new();
    let mut in_brace = false;
    for ch in pattern.chars() {
        if ch == '{' {
            in_brace = true;
            out.push_str("{}");
        } else if ch == '}' {
            in_brace = false;
        } else if !in_brace {
            out.push(ch);
        }
    }
    out
}

struct GoServer<'a> {
    ir: &'a Ir,
    pkg: String,
    names: BTreeMap<String, String>,
    used_types: BTreeSet<String>,
    /// inline enum IR name -> (owner IR model name, Go type name, def)
    enum_owner: BTreeMap<String, (String, String, InlineEnum)>,
    cyclic_models: BTreeSet<String>,
}

impl<'a> GoServer<'a> {
    fn new(ir: &'a Ir, pkg: &str) -> Self {
        let mut used_types: BTreeSet<String> = GO_SERVER_RESERVED_SYMBOLS
            .iter()
            .map(|s| s.to_string())
            .collect();
        let mut names = BTreeMap::new();
        for ir_name in ir.models.keys() {
            let sym = dedupe(&model_symbol(ir_name), &mut used_types);
            names.insert(ir_name.clone(), sym);
        }
        let mut enum_owner = BTreeMap::new();
        for (ename, (owner, def)) in model_inline_enums(ir) {
            let go_ename = dedupe(&go_exported(&ename), &mut used_types);
            enum_owner.insert(ename, (owner, go_ename, def));
        }
        let cyclic_models = detect_required_cycles(ir);
        GoServer {
            ir,
            pkg: pkg.to_string(),
            names,
            used_types,
            enum_owner,
            cyclic_models,
        }
    }

    fn header(&self, c: &mut Code) {
        c.line("/*");
        for l in banner_lines(self.ir) {
            c.line(l);
        }
        c.line("*/");
        c.blank();
        c.line(format!("package {}", self.pkg));
        c.blank();
    }

    fn model_name(&self, ir_name: &str) -> String {
        self.names
            .get(ir_name)
            .cloned()
            .unwrap_or_else(|| model_symbol(ir_name))
    }

    fn inline_enum_go_name(
        &self,
        ename: &str,
        api_enums: &BTreeMap<String, (String, String, InlineEnum)>,
    ) -> String {
        if let Some((_, go_name, _)) = self.enum_owner.get(ename) {
            go_name.clone()
        } else if let Some((_, go_name, _)) = api_enums.get(ename) {
            go_name.clone()
        } else {
            go_exported(ename)
        }
    }

    fn go_base_type(
        &self,
        t: &TypeRef,
        api_enums: &BTreeMap<String, (String, String, InlineEnum)>,
    ) -> String {
        match &t.kind {
            TypeKind::String | TypeKind::Uuid | TypeKind::Decimal | TypeKind::Date => {
                "string".to_string()
            }
            TypeKind::Integer => "int32".to_string(),
            TypeKind::Long => "int64".to_string(),
            TypeKind::Float => "float32".to_string(),
            TypeKind::Double | TypeKind::Number => "float64".to_string(),
            TypeKind::Boolean => "bool".to_string(),
            TypeKind::DateTime => "time.Time".to_string(),
            TypeKind::Binary => "[]byte".to_string(),
            TypeKind::Any => "any".to_string(),
            TypeKind::FreeFormObject => "map[string]any".to_string(),
            TypeKind::Array(inner) => {
                format!("[]{}", self.go_elem_type(inner, api_enums))
            }
            TypeKind::Tuple(_) => "[]any".to_string(),
            TypeKind::Map(inner) => {
                format!("map[string]{}", self.go_elem_type(inner, api_enums))
            }
            TypeKind::Model(n) => self.model_name(n),
            TypeKind::Enum(e) => self.inline_enum_go_name(&e.name, api_enums),
            TypeKind::Const(lit) => match lit {
                EnumLiteral::Str(_) => "string".to_string(),
                EnumLiteral::Int(_) => "int64".to_string(),
                EnumLiteral::Num(_) => "float64".to_string(),
                EnumLiteral::Bool(_) => "bool".to_string(),
            },
        }
    }

    fn go_elem_type(
        &self,
        t: &TypeRef,
        api_enums: &BTreeMap<String, (String, String, InlineEnum)>,
    ) -> String {
        let base = self.go_base_type(t, api_enums);
        if t.nullable && !is_go_nilable(&t.kind) {
            format!("*{base}")
        } else {
            base
        }
    }

    fn go_field_type(
        &self,
        p: &Property,
        api_enums: &BTreeMap<String, (String, String, InlineEnum)>,
    ) -> (String, bool) {
        let base = self.go_base_type(&p.ty, api_enums);
        let force_ptr = match &p.ty.kind {
            TypeKind::Model(n) => self.cyclic_models.contains(n),
            _ => false,
        };
        let is_ptr = (!p.required || p.ty.nullable || force_ptr) && !is_go_nilable(&p.ty.kind);
        if is_ptr {
            (format!("*{base}"), true)
        } else {
            (base, false)
        }
    }

    fn emit_imports(c: &mut Code, body: &str, extra: &[&str]) {
        let candidates: &[(&str, &str)] = &[
            ("context.", "context"),
            ("json.", "encoding/json"),
            ("errors.", "errors"),
            ("fmt.", "fmt"),
            ("io.", "io"),
            ("http.", "net/http"),
            ("reflect.", "reflect"),
            ("strconv.", "strconv"),
            ("strings.", "strings"),
            ("time.", "time"),
            ("utf8.", "unicode/utf8"),
        ];
        // Strip Go double-quoted string literals and `//` comments before scanning for package uses.
        let code_only = strip_go_strings_and_comments(body);
        let mut pkgs = BTreeSet::new();
        for (needle, pkg) in candidates {
            if has_go_pkg_ref(&code_only, needle) {
                pkgs.insert(*pkg);
            }
        }
        for e in extra {
            pkgs.insert(*e);
        }
        if pkgs.is_empty() {
            return;
        }
        if pkgs.len() == 1 {
            if let Some(p) = pkgs.iter().next() {
                c.line(format!("import {}", dq_string(p)));
            }
        } else {
            c.line("import (");
            c.indent();
            for p in pkgs {
                c.line(dq_string(p));
            }
            c.dedent();
            c.line(")");
        }
        c.blank();
    }

    fn api_enum_owners(
        &self,
        groups: &BTreeMap<String, Vec<&Operation>>,
        api_meta: &BTreeMap<String, (String, String, String)>,
        used_pkg_symbols: &mut BTreeSet<String>,
    ) -> BTreeMap<String, (String, String, InlineEnum)> {
        let mut out = BTreeMap::new();
        for (tag, ops) in groups {
            let owner = api_meta
                .get(tag)
                .map(|(_, ctrl, _)| ctrl.clone())
                .unwrap_or_else(|| "DefaultAPIController".to_string());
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
                    let go_name = dedupe(&go_exported(&e.name), used_pkg_symbols);
                    out.insert(e.name.clone(), (owner.clone(), go_name, e.clone()));
                }
            }
        }
        out
    }

    fn server_file(&self) -> String {
        let mut c = Code::new("\t");
        self.header(&mut c);
        c.raw(GO_SERVER_RUNTIME);
        c.finish()
    }

    fn router_file(&self) -> String {
        let mut c = Code::new("\t");
        self.header(&mut c);
        c.line("import \"net/http\"");
        c.blank();
        c.line("// SecuritySchemeInfo describes an OpenAPI security scheme declared in the spec.");
        c.line("type SecuritySchemeInfo struct {");
        c.indent();
        c.line("Type string");
        c.line("Name string");
        c.line("In   string");
        c.dedent();
        c.line("}");
        c.blank();
        c.line("// SecuritySchemes holds the spec's declared components.securitySchemes.");
        c.line("var SecuritySchemes = map[string]SecuritySchemeInfo{");
        c.indent();
        for (name, scheme) in &self.ir.security_schemes {
            let val = match scheme {
                SecurityScheme::Bearer { .. } => "{Type: \"bearer\"}".to_string(),
                SecurityScheme::Basic => "{Type: \"basic\"}".to_string(),
                SecurityScheme::ApiKey { name: kn, location } => format!(
                    "{{Type: \"apiKey\", Name: {}, In: {}}}",
                    dq_string(kn),
                    dq_string(location.as_str())
                ),
                SecurityScheme::OAuth2 => "{Type: \"oauth2\"}".to_string(),
                SecurityScheme::OpenIdConnect => "{Type: \"openIdConnect\"}".to_string(),
            };
            c.line(format!("{}: {val},", dq_string(name)));
        }
        c.dedent();
        c.line("}");
        c.blank();
        c.line("// NewRouter mounts every generated API controller onto a Go 1.22+ http.ServeMux.");
        c.line("func NewRouter(registrars ...RouteRegistrar) *http.ServeMux {");
        c.indent();
        c.line("mux := http.NewServeMux()");
        c.line("for _, reg := range registrars {");
        c.indent();
        c.line("if reg != nil {");
        c.indent();
        c.line("reg.RegisterRoutes(mux)");
        c.dedent();
        c.line("}");
        c.dedent();
        c.line("}");
        c.line("return mux");
        c.dedent();
        c.line("}");
        c.finish()
    }

    fn model_file(
        &self,
        go_name: &str,
        model: &Model,
        used_pkg_symbols: &mut BTreeSet<String>,
    ) -> String {
        let empty_api_enums = BTreeMap::new();
        let mut body = Code::new("\t");

        // Emit inline enums owned by this model
        let mut owned: Vec<(String, InlineEnum)> = self
            .enum_owner
            .values()
            .filter(|(owner, _, _)| self.model_name(owner) == go_name)
            .map(|(_, gn, def)| (gn.clone(), def.clone()))
            .collect();
        owned.sort_by(|a, b| a.0.cmp(&b.0));
        for (gn, def) in &owned {
            self.emit_enum(&mut body, gn, &def.values, None, used_pkg_symbols);
            body.blank();
        }

        match &model.kind {
            ModelKind::Enum(e) => {
                self.emit_enum(
                    &mut body,
                    go_name,
                    e,
                    model.description.as_deref(),
                    used_pkg_symbols,
                );
            }
            ModelKind::Object(o) => {
                self.emit_object(
                    &mut body,
                    go_name,
                    model,
                    o,
                    &empty_api_enums,
                    used_pkg_symbols,
                );
            }
            ModelKind::Union(u) => {
                self.emit_union(
                    &mut body,
                    go_name,
                    model,
                    u,
                    &empty_api_enums,
                    used_pkg_symbols,
                );
            }
        }

        let body_str = body.finish();
        let mut out = Code::new("\t");
        self.header(&mut out);
        Self::emit_imports(&mut out, &body_str, &[]);
        out.raw(&body_str);
        out.finish()
    }

    fn emit_enum(
        &self,
        c: &mut Code,
        go_name: &str,
        e: &EnumModel,
        desc: Option<&str>,
        used_pkg_symbols: &mut BTreeSet<String>,
    ) {
        let base_ty = match e.base {
            EnumBase::Integer => "int32",
            EnumBase::Number => "float64",
            EnumBase::Boolean => "bool",
            EnumBase::String => "string",
        };
        if let Some(d) = desc {
            c.line(format!("// {go_name} {}", comment_text(d)));
        }
        c.line(format!("type {go_name} {base_ty}"));
        c.blank();
        if !e.values.is_empty() {
            let prefix = enum_member_screaming(&snake_case(go_name), false);
            c.line("const (");
            c.indent();
            for v in &e.values {
                let member_suffix = enum_member_screaming(&v.as_text(), v.is_numeric());
                let raw_const = format!("{prefix}_{member_suffix}");
                let const_name = dedupe(&raw_const, used_pkg_symbols);
                let lit = go_literal(v, e.base);
                c.line(format!("{const_name} {go_name} = {lit}"));
            }
            c.dedent();
            c.line(")");
            c.blank();
        }
        c.line(format!("func (v {go_name}) IsValid() bool {{"));
        c.indent();
        if e.values.is_empty() {
            c.line("return true");
        } else {
            c.line("switch v {");
            let lits: Vec<String> = e.values.iter().map(|v| go_literal(v, e.base)).collect();
            c.line(format!("case {}:", lits.join(", ")));
            c.indent();
            c.line("return true");
            c.dedent();
            c.line("}");
            c.line("return false");
        }
        c.dedent();
        c.line("}");
    }

    fn emit_object(
        &self,
        c: &mut Code,
        go_name: &str,
        model: &Model,
        o: &ObjectModel,
        api_enums: &BTreeMap<String, (String, String, InlineEnum)>,
        used_pkg_symbols: &mut BTreeSet<String>,
    ) {
        if let Some(d) = &model.description {
            c.line(format!("// {go_name} {}", comment_text(d)));
        }
        c.line(format!("type {go_name} struct {{"));
        c.indent();

        let mut used_fields: BTreeSet<String> = ["AdditionalProperties", "Validate"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let mut field_plan: Vec<(String, String, bool, &Property)> = Vec::new();
        for p in &o.properties {
            let fname = dedupe(&go_exported(&p.name), &mut used_fields);
            let (fty, is_ptr) = self.go_field_type(p, api_enums);
            let tag_name = go_struct_tag_escape(&p.name);
            let omitempty = if p.required && !p.ty.nullable {
                ""
            } else {
                ",omitempty"
            };
            c.line(format!("{fname} {fty} `json:\"{tag_name}{omitempty}\"`"));
            field_plan.push((fname, fty, is_ptr, p));
        }
        if let Some(ap) = &o.additional_properties {
            let val_ty = self.go_elem_type(ap, api_enums);
            c.line(format!(
                "AdditionalProperties map[string]{val_ty} `json:\"-\"`"
            ));
        }
        c.dedent();
        c.line("}");
        c.blank();

        // Constructor for required fields (keeps API ergonomic and matches client models)
        let ctor_name = dedupe(&format!("New{go_name}"), used_pkg_symbols);
        c.line(format!("func {ctor_name}() *{go_name} {{"));
        c.indent();
        c.line(format!("return &{go_name}{{}}"));
        c.dedent();
        c.line("}");
        c.blank();

        // Emit Validate() error checking JSON Schema 2020-12 / OpenAPI 3.1 constraints
        c.line(format!(
            "// Validate checks OpenAPI schema constraints on {go_name}."
        ));
        c.line(format!("func (o *{go_name}) Validate() error {{"));
        c.indent();
        c.line("if o == nil {");
        c.indent();
        c.line("return nil");
        c.dedent();
        c.line("}");
        for (fname, _fty, is_ptr, p) in &field_plan {
            self.emit_field_validation(c, fname, *is_ptr, p);
        }
        c.line("return nil");
        c.dedent();
        c.line("}");
    }

    fn emit_field_validation(&self, c: &mut Code, fname: &str, is_ptr: bool, p: &Property) {
        let field_label = dq_string(&p.name);

        // Const literal check
        if let TypeKind::Const(ref lit) = p.ty.kind {
            let access = if is_ptr {
                format!("*o.{fname}")
            } else {
                format!("o.{fname}")
            };
            let expected = match lit {
                EnumLiteral::Str(s) => dq_string(s),
                EnumLiteral::Int(i) => i.to_string(),
                EnumLiteral::Num(n) => n.clone(),
                EnumLiteral::Bool(true) => "true".to_string(),
                EnumLiteral::Bool(false) => "false".to_string(),
            };
            if is_ptr {
                c.line(format!("if o.{fname} != nil && {access} != {expected} {{"));
            } else {
                c.line(format!("if {access} != {expected} {{"));
            }
            c.indent();
            c.line(format!(
                "return fmt.Errorf(\"field %s must equal %v\", {field_label}, {expected})"
            ));
            c.dedent();
            c.line("}");
            return;
        }

        // Tuple exact length check
        if let TypeKind::Tuple(ref items) = p.ty.kind {
            let n = items.len();
            if n > 0 {
                c.line(format!("if o.{fname} != nil && len(o.{fname}) != {n} {{"));
                c.indent();
                c.line(format!(
                    "return fmt.Errorf(\"tuple field %s must have exactly {n} elements\", {field_label})"
                ));
                c.dedent();
                c.line("}");
            }
        }

        let Some(cs) = p.ty.constraints_ref() else {
            return;
        };

        // String length constraints
        if matches!(
            p.ty.kind,
            TypeKind::String | TypeKind::Uuid | TypeKind::Decimal | TypeKind::Date
        ) && (cs.min_length.is_some() || cs.max_length.is_some())
        {
            let access = if is_ptr {
                format!("*o.{fname}")
            } else {
                format!("o.{fname}")
            };
            if is_ptr {
                c.line(format!("if o.{fname} != nil {{"));
                c.indent();
            }
            if let Some(min_l) = cs.min_length {
                c.line(format!("if utf8.RuneCountInString({access}) < {min_l} {{"));
                c.indent();
                c.line(format!(
                    "return fmt.Errorf(\"field %s length must be >= {min_l}\", {field_label})"
                ));
                c.dedent();
                c.line("}");
            }
            if let Some(max_l) = cs.max_length {
                c.line(format!("if utf8.RuneCountInString({access}) > {max_l} {{"));
                c.indent();
                c.line(format!(
                    "return fmt.Errorf(\"field %s length must be <= {max_l}\", {field_label})"
                ));
                c.dedent();
                c.line("}");
            }
            if is_ptr {
                c.dedent();
                c.line("}");
            }
        }

        // Numeric range constraints (including OpenAPI 3.1 numeric exclusiveMinimum/Maximum)
        if matches!(
            p.ty.kind,
            TypeKind::Integer
                | TypeKind::Long
                | TypeKind::Float
                | TypeKind::Double
                | TypeKind::Number
        ) && (cs.minimum.is_some()
            || cs.maximum.is_some()
            || cs.exclusive_minimum.is_some()
            || cs.exclusive_maximum.is_some())
        {
            let access = if is_ptr {
                format!("float64(*o.{fname})")
            } else {
                format!("float64(o.{fname})")
            };
            if is_ptr {
                c.line(format!("if o.{fname} != nil {{"));
                c.indent();
            }
            if let Some(ref min) = cs.minimum {
                if let Ok(v) = min.parse::<f64>() {
                    c.line(format!("if {access} < {v:?} {{"));
                    c.indent();
                    c.line(format!(
                        "return fmt.Errorf(\"field %s must be >= {min}\", {field_label})"
                    ));
                    c.dedent();
                    c.line("}");
                }
            }
            if let Some(ref ex_min) = cs.exclusive_minimum {
                if let Ok(v) = ex_min.parse::<f64>() {
                    c.line(format!("if {access} <= {v:?} {{"));
                    c.indent();
                    c.line(format!(
                        "return fmt.Errorf(\"field %s must be > {ex_min}\", {field_label})"
                    ));
                    c.dedent();
                    c.line("}");
                }
            }
            if let Some(ref max) = cs.maximum {
                if let Ok(v) = max.parse::<f64>() {
                    c.line(format!("if {access} > {v:?} {{"));
                    c.indent();
                    c.line(format!(
                        "return fmt.Errorf(\"field %s must be <= {max}\", {field_label})"
                    ));
                    c.dedent();
                    c.line("}");
                }
            }
            if let Some(ref ex_max) = cs.exclusive_maximum {
                if let Ok(v) = ex_max.parse::<f64>() {
                    c.line(format!("if {access} >= {v:?} {{"));
                    c.indent();
                    c.line(format!(
                        "return fmt.Errorf(\"field %s must be < {ex_max}\", {field_label})"
                    ));
                    c.dedent();
                    c.line("}");
                }
            }
            if is_ptr {
                c.dedent();
                c.line("}");
            }
        }

        // Array length constraints
        if matches!(p.ty.kind, TypeKind::Array(_))
            && (cs.min_items.is_some() || cs.max_items.is_some())
        {
            if let Some(min_i) = cs.min_items {
                c.line(format!(
                    "if o.{fname} != nil && len(o.{fname}) < {min_i} {{"
                ));
                c.indent();
                c.line(format!(
                    "return fmt.Errorf(\"field %s must contain at least {min_i} item(s)\", {field_label})"
                ));
                c.dedent();
                c.line("}");
            }
            if let Some(max_i) = cs.max_items {
                c.line(format!("if len(o.{fname}) > {max_i} {{"));
                c.indent();
                c.line(format!(
                    "return fmt.Errorf(\"field %s must contain at most {max_i} item(s)\", {field_label})"
                ));
                c.dedent();
                c.line("}");
            }
        }
    }

    fn emit_union(
        &self,
        c: &mut Code,
        go_name: &str,
        model: &Model,
        u: &UnionModel,
        api_enums: &BTreeMap<String, (String, String, InlineEnum)>,
        _used_pkg_symbols: &mut BTreeSet<String>,
    ) {
        if let Some(d) = &model.description {
            c.line(format!("// {go_name} {}", comment_text(d)));
        }
        c.line(format!("type {go_name} struct {{"));
        c.indent();
        let mut used_fields = BTreeSet::new();
        let mut fields: Vec<(String, String)> = Vec::new();
        for (idx, v) in u.variants.iter().enumerate() {
            let base_ty = self.go_base_type(v, api_enums);
            let raw_fname = match &v.kind {
                TypeKind::Model(n) => self.model_name(n),
                _ => format!("Variant{idx}"),
            };
            let fname = dedupe(&go_exported(&raw_fname), &mut used_fields);
            c.line(format!("{fname} *{base_ty}"));
            fields.push((fname, base_ty));
        }
        if fields.is_empty() {
            c.line("Value any");
        }
        c.dedent();
        c.line("}");
        c.blank();

        c.line(format!(
            "func (dst *{go_name}) UnmarshalJSON(data []byte) error {{"
        ));
        c.indent();
        if fields.is_empty() {
            c.line("return json.Unmarshal(data, &dst.Value)");
        } else {
            c.line("if string(data) == \"null\" {");
            c.indent();
            c.line("return nil");
            c.dedent();
            c.line("}");
            for (fname, base_ty) in &fields {
                c.line("{");
                c.indent();
                c.line(format!("var cand {base_ty}"));
                c.line("if err := json.Unmarshal(data, &cand); err == nil {");
                c.indent();
                c.line(format!("dst.{fname} = &cand"));
                c.line("return nil");
                c.dedent();
                c.line("}");
                c.dedent();
                c.line("}");
            }
            c.line(format!(
                "return errors.New(\"data failed to match any variant of {go_name}\")"
            ));
        }
        c.dedent();
        c.line("}");
        c.blank();

        c.line(format!(
            "func (src {go_name}) MarshalJSON() ([]byte, error) {{"
        ));
        c.indent();
        if fields.is_empty() {
            c.line("return json.Marshal(src.Value)");
        } else {
            for (fname, _) in &fields {
                c.line(format!("if src.{fname} != nil {{"));
                c.indent();
                c.line(format!("return json.Marshal(src.{fname})"));
                c.dedent();
                c.line("}");
            }
            c.line("return []byte(\"null\"), nil");
        }
        c.dedent();
        c.line("}");
    }

    fn api_file(
        &self,
        servicer: &str,
        controller: &str,
        ops: &[&Operation],
        api_enum_owner: &BTreeMap<String, (String, String, InlineEnum)>,
        used_pkg_symbols: &mut BTreeSet<String>,
    ) -> (String, BTreeMap<String, String>) {
        let mut body = Code::new("\t");

        // Owned API-level inline enums
        let mut owned: Vec<(String, InlineEnum)> = api_enum_owner
            .values()
            .filter(|(owner, _, _)| owner == controller)
            .map(|(_, gn, def)| (gn.clone(), def.clone()))
            .collect();
        owned.sort_by(|a, b| a.0.cmp(&b.0));
        for (gn, def) in &owned {
            self.emit_enum(&mut body, gn, &def.values, None, used_pkg_symbols);
            body.blank();
        }

        struct OpPlan<'b> {
            op: &'b Operation,
            method: String,
            params_struct: Option<String>,
            param_fields: Vec<(String, String, bool, &'b Parameter)>,
            form_fields: Vec<(String, String, bool, &'b FormField)>,
            body_ty: Option<String>,
            mux_pattern: String,
            path_wildcards: BTreeMap<String, String>,
        }

        let mut used_methods = BTreeSet::new();
        let mut plans: Vec<OpPlan<'_>> = Vec::new();
        let mut op_map = BTreeMap::new();

        for op in ops {
            let m = dedupe(&method_name(&op.operation_id), &mut used_methods);
            op_map.insert(op.operation_id.clone(), m.clone());

            let has_form = op.body.as_ref().is_some_and(|b| {
                matches!(b.kind, BodyKind::Multipart | BodyKind::FormUrlEncoded)
                    && !b.form_fields.is_empty()
            });
            let needs_params = !op.params.is_empty() || has_form;
            let params_struct = if needs_params {
                Some(dedupe(&format!("{m}Params"), used_pkg_symbols))
            } else {
                None
            };

            let mut used_pfields = BTreeSet::new();
            let mut param_fields = Vec::new();
            for p in &op.params {
                let fname = dedupe(&go_exported(&p.name), &mut used_pfields);
                let base = self.go_base_type(&p.ty, api_enum_owner);
                let is_ptr = (!p.required || p.ty.nullable) && !is_go_nilable(&p.ty.kind);
                let fty = if is_ptr { format!("*{base}") } else { base };
                param_fields.push((fname, fty, is_ptr, p));
            }

            let mut form_fields = Vec::new();
            if let Some(b) = &op.body {
                if matches!(b.kind, BodyKind::Multipart | BodyKind::FormUrlEncoded) {
                    for f in &b.form_fields {
                        let fname = dedupe(&go_exported(&f.name), &mut used_pfields);
                        let (fty, is_ptr) = if f.is_file {
                            if matches!(f.ty.kind, TypeKind::Array(_)) {
                                ("[]FormFile".to_string(), false)
                            } else if f.required {
                                ("FormFile".to_string(), false)
                            } else {
                                ("*FormFile".to_string(), true)
                            }
                        } else {
                            let base = self.go_base_type(&f.ty, api_enum_owner);
                            let ptr = (!f.required || f.ty.nullable) && !is_go_nilable(&f.ty.kind);
                            if ptr {
                                (format!("*{base}"), true)
                            } else {
                                (base, false)
                            }
                        };
                        form_fields.push((fname, fty, is_ptr, f));
                    }
                }
            }

            let body_ty = op.body.as_ref().and_then(|b| match b.kind {
                BodyKind::Json => {
                    let ty =
                        b.ty.as_ref()
                            .map(|t| self.go_base_type(t, api_enum_owner))
                            .unwrap_or_else(|| "any".to_string());
                    Some(ty)
                }
                BodyKind::Binary => Some("[]byte".to_string()),
                BodyKind::Text => Some("string".to_string()),
                BodyKind::Multipart | BodyKind::FormUrlEncoded => None,
            });

            let (mux_pattern, path_wildcards) =
                build_go_mux_pattern(&op.method, &op.path, op.is_webhook);

            plans.push(OpPlan {
                op,
                method: m,
                params_struct,
                param_fields,
                form_fields,
                body_ty,
                mux_pattern,
                path_wildcards,
            });
        }

        // Emit Params structs
        for plan in &plans {
            if let Some(ref ps) = plan.params_struct {
                body.line(format!(
                    "// {ps} holds parsed request parameters for {}.",
                    plan.method
                ));
                body.line(format!("type {ps} struct {{"));
                body.indent();
                for (fname, fty, _, _) in &plan.param_fields {
                    body.line(format!("{fname} {fty}"));
                }
                for (fname, fty, _, _) in &plan.form_fields {
                    body.line(format!("{fname} {fty}"));
                }
                body.dedent();
                body.line("}");
                body.blank();
            }
        }

        // Emit typed response helper constructors for each operation
        for plan in &plans {
            if let Some(ref s) = plan.op.success {
                let code_num: u16 = s.status.parse().unwrap_or(200);
                let helper = dedupe(
                    &format!("{}{}Response", plan.method, s.status),
                    used_pkg_symbols,
                );
                match (&s.kind, &s.ty) {
                    (ResponseKind::Empty, _) => {
                        body.line(format!("func {helper}() ImplResponse {{"));
                        body.indent();
                        body.line(format!("return Response({code_num}, nil)"));
                        body.dedent();
                        body.line("}");
                    }
                    (ResponseKind::Text, _) => {
                        let ct = s
                            .content_type
                            .as_deref()
                            .unwrap_or("text/plain; charset=utf-8");
                        body.line(format!("func {helper}(body string) ImplResponse {{"));
                        body.indent();
                        body.line(format!(
                            "return ImplResponse{{Code: {code_num}, Headers: http.Header{{\"Content-Type\": {{{}}}}}, Body: body}}",
                            dq_string(ct)
                        ));
                        body.dedent();
                        body.line("}");
                    }
                    (ResponseKind::Binary, _) => {
                        let ct = s
                            .content_type
                            .as_deref()
                            .unwrap_or("application/octet-stream");
                        body.line(format!("func {helper}(body []byte) ImplResponse {{"));
                        body.indent();
                        body.line(format!(
                            "return ImplResponse{{Code: {code_num}, Headers: http.Header{{\"Content-Type\": {{{}}}}}, Body: body}}",
                            dq_string(ct)
                        ));
                        body.dedent();
                        body.line("}");
                    }
                    (ResponseKind::Json, ty_opt) => {
                        let rty = ty_opt
                            .as_ref()
                            .map(|t| self.go_elem_type(t, api_enum_owner))
                            .unwrap_or_else(|| "any".to_string());
                        body.line(format!("func {helper}(body {rty}) ImplResponse {{"));
                        body.indent();
                        body.line(format!("return Response({code_num}, body)"));
                        body.dedent();
                        body.line("}");
                    }
                }
                body.blank();
            }
        }

        // Emit Servicer interface
        body.line(format!(
            "// {servicer} defines the handler contract for this API tag."
        ));
        body.line(format!("type {servicer} interface {{"));
        body.indent();
        for plan in &plans {
            let mut args = vec!["ctx context.Context".to_string()];
            if let Some(ref ps) = plan.params_struct {
                args.push(format!("params {ps}"));
            }
            if let Some(ref bty) = plan.body_ty {
                args.push(format!("body {bty}"));
            }
            body.line(format!(
                "{}({}) (ImplResponse, error)",
                plan.method,
                args.join(", ")
            ));
        }
        body.dedent();
        body.line("}");
        body.blank();

        // Emit Controller struct + constructor + RegisterRoutes
        body.line(format!(
            "// {controller} binds HTTP requests to a {servicer} implementation."
        ));
        body.line(format!("type {controller} struct {{"));
        body.indent();
        body.line(format!("service {servicer}"));
        body.line("cfg     controllerConfig");
        body.dedent();
        body.line("}");
        body.blank();

        body.line(format!(
            "func New{controller}(s {servicer}, opts ...RouterOption) *{controller} {{"
        ));
        body.indent();
        body.line("cfg := controllerConfig{");
        body.indent();
        body.line("errorHandler:  DefaultErrorHandler,");
        body.line("authenticator: DefaultAuthenticator,");
        body.dedent();
        body.line("}");
        body.line("for _, opt := range opts {");
        body.indent();
        body.line("if opt != nil {");
        body.indent();
        body.line("opt(&cfg)");
        c_close(&mut body);
        c_close(&mut body);
        body.line(format!("return &{controller}{{service: s, cfg: cfg}}"));
        c_close(&mut body);
        body.blank();

        body.line(format!(
            "func (c *{controller}) RegisterRoutes(mux *http.ServeMux) {{"
        ));
        body.indent();
        let mut seen_mux_keys = BTreeSet::new();
        for plan in &plans {
            let key = mux_collision_key(&plan.mux_pattern);
            if !seen_mux_keys.insert(key) {
                continue;
            }
            body.line(format!(
                "mux.Handle({}, c.cfg.wrap(http.HandlerFunc(c.handle{})))",
                dq_string(&plan.mux_pattern),
                plan.method
            ));
        }
        c_close(&mut body);
        body.blank();

        // Emit HTTP handler methods
        for plan in &plans {
            body.line(format!(
                "func (c *{controller}) handle{}(w http.ResponseWriter, r *http.Request) {{",
                plan.method
            ));
            body.indent();

            // Auth handling (respects per-operation `security: []` opt-out!)
            if !plan.op.security.is_empty() {
                let sec_lits: Vec<String> = plan.op.security.iter().map(|s| dq_string(s)).collect();
                body.line(format!("reqSchemes := []string{{{}}}", sec_lits.join(", ")));
                body.line("if creds, err := c.cfg.authenticator(r, reqSchemes); err == nil {");
                body.indent();
                body.line("r = r.WithContext(WithAuthCredentials(r.Context(), creds))");
                body.dedent();
                body.line("} else if c.cfg.strictAuth {");
                body.indent();
                body.line("c.cfg.errorHandler(w, r, err)");
                body.line("return");
                c_close(&mut body);
            }

            if let Some(ref ps) = plan.params_struct {
                body.line(format!("var params {ps}"));
                let has_query = plan
                    .param_fields
                    .iter()
                    .any(|(_, _, _, p)| p.location == ParamLocation::Query);
                if has_query {
                    body.line("query := r.URL.Query()");
                }
                for (fname, _fty, is_ptr, p) in &plan.param_fields {
                    self.emit_param_parse(
                        &mut body,
                        fname,
                        *is_ptr,
                        p,
                        &plan.path_wildcards,
                        api_enum_owner,
                    );
                }

                // Multipart / form-urlencoded fields
                if !plan.form_fields.is_empty() {
                    let is_multipart = plan
                        .op
                        .body
                        .as_ref()
                        .is_some_and(|b| b.kind == BodyKind::Multipart);
                    if is_multipart {
                        body.line("if err := r.ParseMultipartForm(32 << 20); err != nil && !errors.Is(err, http.ErrNotMultipart) {");
                        body.indent();
                        body.line("c.cfg.errorHandler(w, r, BadRequestError(\"invalid multipart form: \" + err.Error()))");
                        body.line("return");
                        c_close(&mut body);
                    } else {
                        body.line("if err := r.ParseForm(); err != nil {");
                        body.indent();
                        body.line("c.cfg.errorHandler(w, r, BadRequestError(\"invalid form body: \" + err.Error()))");
                        body.line("return");
                        c_close(&mut body);
                    }
                    for (fname, _fty, is_ptr, f) in &plan.form_fields {
                        self.emit_form_field_parse(&mut body, fname, *is_ptr, f, api_enum_owner);
                    }
                }
            }

            if let Some(ref bty) = plan.body_ty {
                let kind = plan
                    .op
                    .body
                    .as_ref()
                    .map(|b| b.kind)
                    .unwrap_or(BodyKind::Json);
                match kind {
                    BodyKind::Json => {
                        body.line(format!("var body {bty}"));
                        body.line("if err := DecodeJSONRequest(r, &body); err != nil {");
                        body.indent();
                        body.line("c.cfg.errorHandler(w, r, err)");
                        body.line("return");
                        c_close(&mut body);
                    }
                    BodyKind::Binary => {
                        body.line("body, err := io.ReadAll(r.Body)");
                        body.line("if err != nil {");
                        body.indent();
                        body.line("c.cfg.errorHandler(w, r, BadRequestError(\"failed to read request body: \" + err.Error()))");
                        body.line("return");
                        c_close(&mut body);
                    }
                    BodyKind::Text => {
                        body.line("rawBody, err := io.ReadAll(r.Body)");
                        body.line("if err != nil {");
                        body.indent();
                        body.line("c.cfg.errorHandler(w, r, BadRequestError(\"failed to read request body: \" + err.Error()))");
                        body.line("return");
                        c_close(&mut body);
                        body.line("body := string(rawBody)");
                    }
                    BodyKind::Multipart | BodyKind::FormUrlEncoded => {}
                }
            }

            let mut call_args = vec!["r.Context()".to_string()];
            if plan.params_struct.is_some() {
                call_args.push("params".to_string());
            }
            if plan.body_ty.is_some() {
                call_args.push("body".to_string());
            }
            body.line(format!(
                "result, err := c.service.{}({})",
                plan.method,
                call_args.join(", ")
            ));
            body.line("if err != nil {");
            body.indent();
            body.line("c.cfg.errorHandler(w, r, err)");
            body.line("return");
            c_close(&mut body);
            body.line("if err := EncodeResponse(w, result); err != nil {");
            body.indent();
            body.line("c.cfg.errorHandler(w, r, err)");
            c_close(&mut body);
            c_close(&mut body);
            body.blank();
        }

        let body_str = body.finish();
        let mut out = Code::new("\t");
        self.header(&mut out);
        Self::emit_imports(&mut out, &body_str, &["net/http"]);
        out.raw(&body_str);
        (out.finish(), op_map)
    }

    fn emit_param_parse(
        &self,
        c: &mut Code,
        fname: &str,
        is_ptr: bool,
        p: &Parameter,
        path_wildcards: &BTreeMap<String, String>,
        api_enums: &BTreeMap<String, (String, String, InlineEnum)>,
    ) {
        c.line("{");
        c.indent();
        match p.location {
            ParamLocation::Path => {
                let wc = path_wildcards
                    .get(&p.name)
                    .map(String::as_str)
                    .unwrap_or(&p.name);
                c.line(format!("raw := r.PathValue({})", dq_string(wc)));
                c.line("if raw == \"\" {");
                c.indent();
                c.line(format!(
                    "c.cfg.errorHandler(w, r, BadRequestError(\"missing required path parameter {}\"))",
                    go_struct_tag_escape(&p.name)
                ));
                c.line("return");
                c_close(c);
                self.emit_scalar_assign(c, fname, is_ptr, &p.ty, "raw", &p.name, api_enums);
            }
            ParamLocation::Query => {
                if let TypeKind::Array(ref elem) = p.ty.kind {
                    let delim = p.delimiter().unwrap_or("");
                    c.line(format!(
                        "rawVals := parseSliceParam(query[{}], {})",
                        dq_string(&p.name),
                        dq_string(delim)
                    ));
                    if p.required {
                        c.line("if len(rawVals) == 0 {");
                        c.indent();
                        c.line(format!(
                            "c.cfg.errorHandler(w, r, BadRequestError(\"missing required query parameter {}\"))",
                            go_struct_tag_escape(&p.name)
                        ));
                        c.line("return");
                        c_close(c);
                    }
                    c.line("if len(rawVals) > 0 {");
                    c.indent();
                    let elem_ty = self.go_elem_type(elem, api_enums);
                    c.line(format!("items := make([]{elem_ty}, 0, len(rawVals))"));
                    c.line("for _, itemRaw := range rawVals {");
                    c.indent();
                    self.emit_array_elem_parse(c, elem, "itemRaw", &p.name, api_enums);
                    c_close(c);
                    c.line(format!("params.{fname} = items"));
                    c_close(c);
                } else {
                    c.line(format!("if query.Has({}) {{", dq_string(&p.name)));
                    c.indent();
                    c.line(format!("raw := query.Get({})", dq_string(&p.name)));
                    self.emit_scalar_assign(c, fname, is_ptr, &p.ty, "raw", &p.name, api_enums);
                    if p.required {
                        c.dedent();
                        c.line("} else {");
                        c.indent();
                        c.line(format!(
                            "c.cfg.errorHandler(w, r, BadRequestError(\"missing required query parameter {}\"))",
                            go_struct_tag_escape(&p.name)
                        ));
                        c.line("return");
                    }
                    c_close(c);
                }
            }
            ParamLocation::Header => {
                c.line(format!("raw := r.Header.Get({})", dq_string(&p.name)));
                c.line("if raw != \"\" {");
                c.indent();
                self.emit_scalar_assign(c, fname, is_ptr, &p.ty, "raw", &p.name, api_enums);
                if p.required {
                    c.dedent();
                    c.line("} else {");
                    c.indent();
                    c.line(format!(
                        "c.cfg.errorHandler(w, r, BadRequestError(\"missing required header {}\"))",
                        go_struct_tag_escape(&p.name)
                    ));
                    c.line("return");
                }
                c_close(c);
            }
            ParamLocation::Cookie => {
                c.line(format!(
                    "if ck, err := r.Cookie({}); err == nil {{",
                    dq_string(&p.name)
                ));
                c.indent();
                self.emit_scalar_assign(c, fname, is_ptr, &p.ty, "ck.Value", &p.name, api_enums);
                if p.required {
                    c.dedent();
                    c.line("} else {");
                    c.indent();
                    c.line(format!(
                        "c.cfg.errorHandler(w, r, BadRequestError(\"missing required cookie {}\"))",
                        go_struct_tag_escape(&p.name)
                    ));
                    c.line("return");
                }
                c_close(c);
            }
        }
        c_close(c);
    }

    fn emit_form_field_parse(
        &self,
        c: &mut Code,
        fname: &str,
        is_ptr: bool,
        f: &FormField,
        api_enums: &BTreeMap<String, (String, String, InlineEnum)>,
    ) {
        c.line("{");
        c.indent();
        if f.is_file {
            if matches!(f.ty.kind, TypeKind::Array(_)) {
                c.line(format!(
                    "files, err := readMultipartFiles(r, {})",
                    dq_string(&f.name)
                ));
                c.line("if err != nil {");
                c.indent();
                c.line("c.cfg.errorHandler(w, r, BadRequestError(err.Error()))");
                c.line("return");
                c_close(c);
                c.line(format!("params.{fname} = files"));
            } else {
                c.line(format!(
                    "file, ok, err := readMultipartFile(r, {})",
                    dq_string(&f.name)
                ));
                c.line("if err != nil {");
                c.indent();
                c.line("c.cfg.errorHandler(w, r, BadRequestError(err.Error()))");
                c.line("return");
                c_close(c);
                c.line("if ok {");
                c.indent();
                if is_ptr {
                    c.line(format!("params.{fname} = &file"));
                } else {
                    c.line(format!("params.{fname} = file"));
                }
                if f.required {
                    c.dedent();
                    c.line("} else {");
                    c.indent();
                    c.line(format!(
                        "c.cfg.errorHandler(w, r, BadRequestError(\"missing required file field {}\"))",
                        go_struct_tag_escape(&f.name)
                    ));
                    c.line("return");
                }
                c_close(c);
            }
        } else {
            c.line(format!("raw := r.FormValue({})", dq_string(&f.name)));
            c.line("if raw != \"\" {");
            c.indent();
            self.emit_scalar_assign(c, fname, is_ptr, &f.ty, "raw", &f.name, api_enums);
            if f.required {
                c.dedent();
                c.line("} else {");
                c.indent();
                c.line(format!(
                    "c.cfg.errorHandler(w, r, BadRequestError(\"missing required form field {}\"))",
                    go_struct_tag_escape(&f.name)
                ));
                c.line("return");
            }
            c_close(c);
        }
        c_close(c);
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_scalar_assign(
        &self,
        c: &mut Code,
        fname: &str,
        is_ptr: bool,
        ty: &TypeRef,
        raw_var: &str,
        label: &str,
        api_enums: &BTreeMap<String, (String, String, InlineEnum)>,
    ) {
        let assign = |c: &mut Code, val_expr: &str| {
            if is_ptr {
                c.line(format!("v := {val_expr}"));
                c.line(format!("params.{fname} = &v"));
            } else {
                c.line(format!("params.{fname} = {val_expr}"));
            }
        };
        let label_q = dq_string(label);
        match &ty.kind {
            TypeKind::String | TypeKind::Uuid | TypeKind::Decimal | TypeKind::Date => {
                assign(c, raw_var);
            }
            TypeKind::Integer => {
                c.line(format!(
                    "parsed, err := parseInt32Param({raw_var}, {label_q})"
                ));
                c.line("if err != nil { c.cfg.errorHandler(w, r, err); return }");
                assign(c, "parsed");
            }
            TypeKind::Long => {
                c.line(format!(
                    "parsed, err := parseInt64Param({raw_var}, {label_q})"
                ));
                c.line("if err != nil { c.cfg.errorHandler(w, r, err); return }");
                assign(c, "parsed");
            }
            TypeKind::Float => {
                c.line(format!(
                    "parsed, err := parseFloat32Param({raw_var}, {label_q})"
                ));
                c.line("if err != nil { c.cfg.errorHandler(w, r, err); return }");
                assign(c, "parsed");
            }
            TypeKind::Double | TypeKind::Number => {
                c.line(format!(
                    "parsed, err := parseFloat64Param({raw_var}, {label_q})"
                ));
                c.line("if err != nil { c.cfg.errorHandler(w, r, err); return }");
                assign(c, "parsed");
            }
            TypeKind::Boolean => {
                c.line(format!(
                    "parsed, err := parseBoolParam({raw_var}, {label_q})"
                ));
                c.line("if err != nil { c.cfg.errorHandler(w, r, err); return }");
                assign(c, "parsed");
            }
            TypeKind::DateTime => {
                c.line(format!(
                    "parsed, err := parseTimeParam({raw_var}, {label_q})"
                ));
                c.line("if err != nil { c.cfg.errorHandler(w, r, err); return }");
                assign(c, "parsed");
            }
            TypeKind::Binary => {
                c.line(format!("params.{fname} = []byte({raw_var})"));
            }
            TypeKind::Any => {
                c.line(format!("params.{fname} = {raw_var}"));
            }
            TypeKind::Const(lit) => match lit {
                EnumLiteral::Str(_) => assign(c, raw_var),
                EnumLiteral::Int(_) => {
                    c.line(format!(
                        "parsed, err := parseInt64Param({raw_var}, {label_q})"
                    ));
                    c.line("if err != nil { c.cfg.errorHandler(w, r, err); return }");
                    assign(c, "parsed");
                }
                EnumLiteral::Num(_) => {
                    c.line(format!(
                        "parsed, err := parseFloat64Param({raw_var}, {label_q})"
                    ));
                    c.line("if err != nil { c.cfg.errorHandler(w, r, err); return }");
                    assign(c, "parsed");
                }
                EnumLiteral::Bool(_) => {
                    c.line(format!(
                        "parsed, err := parseBoolParam({raw_var}, {label_q})"
                    ));
                    c.line("if err != nil { c.cfg.errorHandler(w, r, err); return }");
                    assign(c, "parsed");
                }
            },
            TypeKind::Enum(e) => {
                let gn = self.inline_enum_go_name(&e.name, api_enums);
                self.emit_enum_parse(c, &gn, e.values.base, raw_var, &label_q, fname, is_ptr);
            }
            TypeKind::Model(n) => {
                let gn = self.model_name(n);
                if let Some(ModelKind::Enum(em)) = self.ir.model(n).map(|m| &m.kind) {
                    self.emit_enum_parse(c, &gn, em.base, raw_var, &label_q, fname, is_ptr);
                } else {
                    c.line(format!("var parsed {gn}"));
                    c.line(format!(
                        "if err := json.Unmarshal([]byte({raw_var}), &parsed); err != nil {{"
                    ));
                    c.indent();
                    c.line(format!(
                        "c.cfg.errorHandler(w, r, BadRequestError(\"invalid parameter {}\"))",
                        go_struct_tag_escape(label)
                    ));
                    c.line("return");
                    c_close(c);
                    assign(c, "parsed");
                }
            }
            _ => {
                let bty = self.go_base_type(ty, api_enums);
                c.line(format!("var parsed {bty}"));
                c.line(format!(
                    "if err := json.Unmarshal([]byte({raw_var}), &parsed); err != nil {{"
                ));
                c.indent();
                c.line(format!(
                    "c.cfg.errorHandler(w, r, BadRequestError(\"invalid parameter {}\"))",
                    go_struct_tag_escape(label)
                ));
                c.line("return");
                c_close(c);
                assign(c, "parsed");
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_enum_parse(
        &self,
        c: &mut Code,
        gn: &str,
        base: EnumBase,
        raw_var: &str,
        label_q: &str,
        fname: &str,
        is_ptr: bool,
    ) {
        match base {
            EnumBase::Integer => {
                c.line(format!("num, err := parseInt32Param({raw_var}, {label_q})"));
                c.line("if err != nil { c.cfg.errorHandler(w, r, err); return }");
                c.line(format!("ev := {gn}(num)"));
            }
            EnumBase::Number => {
                c.line(format!(
                    "num, err := parseFloat64Param({raw_var}, {label_q})"
                ));
                c.line("if err != nil { c.cfg.errorHandler(w, r, err); return }");
                c.line(format!("ev := {gn}(num)"));
            }
            EnumBase::Boolean => {
                c.line(format!("bv, err := parseBoolParam({raw_var}, {label_q})"));
                c.line("if err != nil { c.cfg.errorHandler(w, r, err); return }");
                c.line(format!("ev := {gn}(bv)"));
            }
            EnumBase::String => {
                c.line(format!("ev := {gn}({raw_var})"));
            }
        }
        if is_ptr {
            c.line(format!("params.{fname} = &ev"));
        } else {
            c.line(format!("params.{fname} = ev"));
        }
    }

    fn emit_array_elem_parse(
        &self,
        c: &mut Code,
        elem: &TypeRef,
        raw_var: &str,
        label: &str,
        api_enums: &BTreeMap<String, (String, String, InlineEnum)>,
    ) {
        let label_q = dq_string(label);
        let needs_ptr = elem.nullable && !is_go_nilable(&elem.kind);
        let push = |c: &mut Code, expr: &str| {
            if needs_ptr {
                c.line(format!("v := {expr}"));
                c.line("items = append(items, &v)");
            } else {
                c.line(format!("items = append(items, {expr})"));
            }
        };
        match &elem.kind {
            TypeKind::String | TypeKind::Uuid | TypeKind::Decimal | TypeKind::Date => {
                push(c, raw_var);
            }
            TypeKind::Integer => {
                c.line(format!(
                    "parsed, err := parseInt32Param({raw_var}, {label_q})"
                ));
                c.line("if err != nil { c.cfg.errorHandler(w, r, err); return }");
                push(c, "parsed");
            }
            TypeKind::Long => {
                c.line(format!(
                    "parsed, err := parseInt64Param({raw_var}, {label_q})"
                ));
                c.line("if err != nil { c.cfg.errorHandler(w, r, err); return }");
                push(c, "parsed");
            }
            TypeKind::Float => {
                c.line(format!(
                    "parsed, err := parseFloat32Param({raw_var}, {label_q})"
                ));
                c.line("if err != nil { c.cfg.errorHandler(w, r, err); return }");
                push(c, "parsed");
            }
            TypeKind::Double | TypeKind::Number => {
                c.line(format!(
                    "parsed, err := parseFloat64Param({raw_var}, {label_q})"
                ));
                c.line("if err != nil { c.cfg.errorHandler(w, r, err); return }");
                push(c, "parsed");
            }
            TypeKind::Boolean => {
                c.line(format!(
                    "parsed, err := parseBoolParam({raw_var}, {label_q})"
                ));
                c.line("if err != nil { c.cfg.errorHandler(w, r, err); return }");
                push(c, "parsed");
            }
            TypeKind::Enum(e) => {
                let gn = self.inline_enum_go_name(&e.name, api_enums);
                match e.values.base {
                    EnumBase::Integer => {
                        c.line(format!("num, err := parseInt32Param({raw_var}, {label_q})"));
                        c.line("if err != nil { c.cfg.errorHandler(w, r, err); return }");
                        push(c, &format!("{gn}(num)"));
                    }
                    EnumBase::Number => {
                        c.line(format!(
                            "num, err := parseFloat64Param({raw_var}, {label_q})"
                        ));
                        c.line("if err != nil { c.cfg.errorHandler(w, r, err); return }");
                        push(c, &format!("{gn}(num)"));
                    }
                    EnumBase::Boolean => {
                        c.line(format!("bv, err := parseBoolParam({raw_var}, {label_q})"));
                        c.line("if err != nil { c.cfg.errorHandler(w, r, err); return }");
                        push(c, &format!("{gn}(bv)"));
                    }
                    EnumBase::String => push(c, &format!("{gn}({raw_var})")),
                }
            }
            TypeKind::Model(n) => {
                let gn = self.model_name(n);
                if let Some(ModelKind::Enum(em)) = self.ir.model(n).map(|m| &m.kind) {
                    match em.base {
                        EnumBase::Integer => {
                            c.line(format!("num, err := parseInt32Param({raw_var}, {label_q})"));
                            c.line("if err != nil { c.cfg.errorHandler(w, r, err); return }");
                            push(c, &format!("{gn}(num)"));
                        }
                        EnumBase::Number => {
                            c.line(format!(
                                "num, err := parseFloat64Param({raw_var}, {label_q})"
                            ));
                            c.line("if err != nil { c.cfg.errorHandler(w, r, err); return }");
                            push(c, &format!("{gn}(num)"));
                        }
                        EnumBase::Boolean => {
                            c.line(format!("bv, err := parseBoolParam({raw_var}, {label_q})"));
                            c.line("if err != nil { c.cfg.errorHandler(w, r, err); return }");
                            push(c, &format!("{gn}(bv)"));
                        }
                        EnumBase::String => push(c, &format!("{gn}({raw_var})")),
                    }
                } else {
                    c.line(format!("var parsed {gn}"));
                    c.line(format!("if err := json.Unmarshal([]byte({raw_var}), &parsed); err != nil {{ c.cfg.errorHandler(w, r, BadRequestError(\"invalid parameter {}\")); return }}", go_struct_tag_escape(label)));
                    push(c, "parsed");
                }
            }
            _ => {
                let bty = self.go_base_type(elem, api_enums);
                c.line(format!("var parsed {bty}"));
                c.line(format!("if err := json.Unmarshal([]byte({raw_var}), &parsed); err != nil {{ c.cfg.errorHandler(w, r, BadRequestError(\"invalid parameter {}\")); return }}", go_struct_tag_escape(label)));
                push(c, "parsed");
            }
        }
    }

    fn readme_file(&self, api_meta: &BTreeMap<String, (String, String, String)>) -> String {
        let mut c = Code::new("    ");
        c.line(format!("# {} (Go 1.22+ `net/http` Server)", self.ir.title));
        c.blank();
        if let Some(d) = &self.ir.description {
            c.line(d);
            c.blank();
        }
        c.line(format!(
            "Generated by `openapi-generator-rs` {} (`go-server`, zero external dependencies, Go 1.22+ `http.ServeMux` pattern routing).",
            env!("CARGO_PKG_VERSION")
        ));
        c.blank();
        c.line("## Controllers & Servicer Interfaces");
        c.blank();
        for (tag, (servicer, controller, file_base)) in api_meta {
            c.line(format!(
                "- `{tag}`: `{servicer}` / `{controller}` (`{file_base}.go`)"
            ));
        }
        c.finish()
    }
}

fn c_close(c: &mut Code) {
    c.dedent();
    c.line("}");
}

fn strip_go_strings_and_comments(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    for line in src.lines() {
        let bytes = line.as_bytes();
        let mut i = 0;
        let mut in_dq = false;
        let mut in_bt = false;
        while let Some(&b) = bytes.get(i) {
            if in_dq {
                if b == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                    continue;
                }
                if b == b'"' {
                    in_dq = false;
                }
                i += 1;
                continue;
            }
            if in_bt {
                if b == b'`' {
                    in_bt = false;
                }
                i += 1;
                continue;
            }
            if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
                break;
            }
            if b == b'"' {
                in_dq = true;
                out.push(' ');
                i += 1;
                continue;
            }
            if b == b'`' {
                in_bt = true;
                out.push(' ');
                i += 1;
                continue;
            }
            out.push(b as char);
            i += 1;
        }
        out.push('\n');
    }
    out
}

fn has_go_pkg_ref(code: &str, needle: &str) -> bool {
    let mut rest = code;
    while let Some(pos) = rest.find(needle) {
        let prev_is_ident = pos > 0
            && rest
                .as_bytes()
                .get(pos - 1)
                .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'.');
        if !prev_is_ident {
            return true;
        }
        let next_idx = pos + needle.len();
        rest = rest.get(next_idx..).unwrap_or("");
    }
    false
}

fn is_go_nilable(kind: &TypeKind) -> bool {
    matches!(
        kind,
        TypeKind::Array(_)
            | TypeKind::Tuple(_)
            | TypeKind::Map(_)
            | TypeKind::FreeFormObject
            | TypeKind::Any
            | TypeKind::Binary
    )
}

fn go_struct_tag_escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace(['`', '\r', '\n', '\t'], "")
}

fn go_literal(v: &EnumLiteral, base: EnumBase) -> String {
    match base {
        EnumBase::String => dq_string(&v.as_text()),
        EnumBase::Integer => match v {
            EnumLiteral::Int(i) => i.to_string(),
            _ => "0".to_string(),
        },
        EnumBase::Number => match v {
            EnumLiteral::Int(i) => i.to_string(),
            EnumLiteral::Num(s) => s.clone(),
            _ => "0".to_string(),
        },
        EnumBase::Boolean => match v {
            EnumLiteral::Bool(true) => "true".to_string(),
            _ => "false".to_string(),
        },
    }
}

fn detect_required_cycles(ir: &Ir) -> BTreeSet<String> {
    let mut adj: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (name, model) in &ir.models {
        if let ModelKind::Object(o) = &model.kind {
            let mut edges = Vec::new();
            for p in &o.properties {
                if p.required && !p.ty.nullable {
                    if let TypeKind::Model(target) = &p.ty.kind {
                        if matches!(
                            ir.models.get(target).map(|m| &m.kind),
                            Some(ModelKind::Object(_)) | Some(ModelKind::Union(_))
                        ) {
                            edges.push(target.clone());
                        }
                    }
                }
            }
            adj.insert(name.clone(), edges);
        }
    }
    let mut cyclic = BTreeSet::new();
    for start in ir.models.keys() {
        let mut stack: Vec<String> = adj.get(start).cloned().unwrap_or_default();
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

const GO_SERVER_RUNTIME: &str = r#"import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"strconv"
	"strings"
	"time"
)

// ImplResponse represents a handler response with HTTP status, headers and payload.
type ImplResponse struct {
	Code    int
	Headers http.Header
	Body    any
}

// Response creates an ImplResponse with the given HTTP status code and payload.
func Response(code int, body any) ImplResponse {
	return ImplResponse{Code: code, Body: body}
}

// ErrorResponse is the standard JSON error envelope written by DefaultErrorHandler.
type ErrorResponse struct {
	Status  int    `json:"status"`
	Code    string `json:"code"`
	Message string `json:"message"`
	Details any    `json:"details,omitempty"`
}

// APIError is a typed HTTP error returned by decoders, validators, or service handlers.
type APIError struct {
	Status  int
	Code    string
	Message string
	Details any
}

func (e *APIError) Error() string {
	return fmt.Sprintf("%d %s: %s", e.Status, e.Code, e.Message)
}

func NewAPIError(status int, code, message string) *APIError {
	return &APIError{Status: status, Code: code, Message: message}
}

func BadRequestError(message string) *APIError {
	return NewAPIError(http.StatusBadRequest, "bad_request", message)
}

func UnauthorizedError(message string) *APIError {
	return NewAPIError(http.StatusUnauthorized, "unauthorized", message)
}

func ForbiddenError(message string) *APIError {
	return NewAPIError(http.StatusForbidden, "forbidden", message)
}

func NotFoundError(message string) *APIError {
	return NewAPIError(http.StatusNotFound, "not_found", message)
}

func UnprocessableEntityError(message string) *APIError {
	return NewAPIError(http.StatusUnprocessableEntity, "validation_error", message)
}

func InternalServerError(message string) *APIError {
	return NewAPIError(http.StatusInternalServerError, "internal_error", message)
}

// Validator is implemented by generated models to enforce OpenAPI schema constraints.
type Validator interface {
	Validate() error
}

// FormFile represents an uploaded multipart file.
type FormFile struct {
	Filename    string
	ContentType string
	Content     []byte
}

// ErrorHandlerFunc writes an error response to w.
type ErrorHandlerFunc func(w http.ResponseWriter, r *http.Request, err error)

// Middleware wraps an http.Handler.
type Middleware func(http.Handler) http.Handler

// RouteRegistrar mounts routes onto a Go 1.22+ http.ServeMux.
type RouteRegistrar interface {
	RegisterRoutes(mux *http.ServeMux)
}

// AuthCredentials holds credentials extracted from an incoming HTTP request.
type AuthCredentials struct {
	Scheme      string
	BearerToken string
	OAuth2Token string
	Username    string
	Password    string
	APIKey      string
}

type authContextKey struct{}

// WithAuthCredentials attaches AuthCredentials to ctx.
func WithAuthCredentials(ctx context.Context, creds AuthCredentials) context.Context {
	return context.WithValue(ctx, authContextKey{}, creds)
}

// AuthFromContext retrieves AuthCredentials attached by the controller, if any.
func AuthFromContext(ctx context.Context) (AuthCredentials, bool) {
	creds, ok := ctx.Value(authContextKey{}).(AuthCredentials)
	return creds, ok
}

// Authenticator inspects an incoming request against the operation's declared security schemes.
type Authenticator func(r *http.Request, schemes []string) (AuthCredentials, error)

type controllerConfig struct {
	errorHandler  ErrorHandlerFunc
	authenticator Authenticator
	strictAuth    bool
	middlewares   []Middleware
}

func (cfg controllerConfig) wrap(h http.Handler) http.Handler {
	for i := len(cfg.middlewares) - 1; i >= 0; i-- {
		h = cfg.middlewares[i](h)
	}
	return h
}

// RouterOption configures a generated APIController.
type RouterOption func(*controllerConfig)

func WithErrorHandler(fn ErrorHandlerFunc) RouterOption {
	return func(c *controllerConfig) {
		if fn != nil {
			c.errorHandler = fn
		}
	}
}

func WithMiddleware(mw ...Middleware) RouterOption {
	return func(c *controllerConfig) {
		c.middlewares = append(c.middlewares, mw...)
	}
}

func WithAuthenticator(fn Authenticator) RouterOption {
	return func(c *controllerConfig) {
		if fn != nil {
			c.authenticator = fn
		}
	}
}

func WithStrictAuth(strict bool) RouterOption {
	return func(c *controllerConfig) {
		c.strictAuth = strict
	}
}

// DefaultErrorHandler encodes APIError (or unknown errors as 500) as JSON.
func DefaultErrorHandler(w http.ResponseWriter, _ *http.Request, err error) {
	status := http.StatusInternalServerError
	env := ErrorResponse{
		Status:  status,
		Code:    "internal_error",
		Message: "internal server error",
	}
	var apiErr *APIError
	if errors.As(err, &apiErr) {
		status = apiErr.Status
		env = ErrorResponse{
			Status:  apiErr.Status,
			Code:    apiErr.Code,
			Message: apiErr.Message,
			Details: apiErr.Details,
		}
	} else if err != nil {
		env.Message = err.Error()
	}
	w.Header().Set("Content-Type", "application/json; charset=utf-8")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(env)
}

// DecodeJSONRequest decodes a JSON request body into dst and calls Validate() if implemented.
func DecodeJSONRequest[T any](r *http.Request, dst *T) error {
	if r.Body == nil {
		return BadRequestError("request body is empty")
	}
	dec := json.NewDecoder(r.Body)
	if err := dec.Decode(dst); err != nil {
		if errors.Is(err, io.EOF) {
			return BadRequestError("request body is empty")
		}
		return BadRequestError("invalid JSON request body: " + err.Error())
	}
	if v, ok := any(dst).(Validator); ok {
		if err := v.Validate(); err != nil {
			return UnprocessableEntityError(err.Error())
		}
	}
	return nil
}

// EncodeResponse writes an ImplResponse to w.
func EncodeResponse(w http.ResponseWriter, resp ImplResponse) error {
	for k, vals := range resp.Headers {
		for _, v := range vals {
			w.Header().Add(k, v)
		}
	}
	code := resp.Code
	if code == 0 {
		code = http.StatusOK
	}
	if code == http.StatusNoContent || resp.Body == nil {
		w.WriteHeader(code)
		return nil
	}
	if rawBytes, ok := resp.Body.([]byte); ok {
		if w.Header().Get("Content-Type") == "" {
			w.Header().Set("Content-Type", "application/octet-stream")
		}
		w.WriteHeader(code)
		_, err := w.Write(rawBytes)
		return err
	}
	if str, ok := resp.Body.(string); ok {
		ct := w.Header().Get("Content-Type")
		if strings.HasPrefix(strings.ToLower(ct), "text/") {
			w.WriteHeader(code)
			_, err := io.WriteString(w, str)
			return err
		}
	}
	if w.Header().Get("Content-Type") == "" {
		w.Header().Set("Content-Type", "application/json; charset=utf-8")
	}
	w.WriteHeader(code)
	return json.NewEncoder(w).Encode(resp.Body)
}

// ExtractBearerAuth extracts a Bearer token from the Authorization header.
func ExtractBearerAuth(r *http.Request) (string, bool) {
	hdr := r.Header.Get("Authorization")
	if len(hdr) > 7 && strings.EqualFold(hdr[:7], "Bearer ") {
		tok := strings.TrimSpace(hdr[7:])
		if tok != "" {
			return tok, true
		}
	}
	return "", false
}

// ExtractOAuth2Auth extracts an OAuth2 Bearer access token from the Authorization header.
func ExtractOAuth2Auth(r *http.Request) (string, bool) {
	return ExtractBearerAuth(r)
}

// ExtractBasicAuth extracts HTTP Basic credentials from the Authorization header.
func ExtractBasicAuth(r *http.Request) (string, string, bool) {
	return r.BasicAuth()
}

// ExtractAPIKey extracts an API key from a header, query parameter, or cookie.
func ExtractAPIKey(r *http.Request, name, in string) (string, bool) {
	switch in {
	case "query":
		v := r.URL.Query().Get(name)
		return v, v != ""
	case "cookie":
		ck, err := r.Cookie(name)
		if err != nil || ck.Value == "" {
			return "", false
		}
		return ck.Value, true
	default:
		v := r.Header.Get(name)
		return v, v != ""
	}
}

// DefaultAuthenticator matches any declared OpenAPI security scheme on the request.
func DefaultAuthenticator(r *http.Request, schemes []string) (AuthCredentials, error) {
	if len(schemes) == 0 {
		return AuthCredentials{}, nil
	}
	for _, schemeName := range schemes {
		info, ok := SecuritySchemes[schemeName]
		if !ok {
			continue
		}
		switch info.Type {
		case "bearer":
			if tok, found := ExtractBearerAuth(r); found {
				return AuthCredentials{Scheme: schemeName, BearerToken: tok}, nil
			}
		case "oauth2", "openIdConnect":
			if tok, found := ExtractOAuth2Auth(r); found {
				return AuthCredentials{Scheme: schemeName, OAuth2Token: tok, BearerToken: tok}, nil
			}
		case "basic":
			if user, pass, found := ExtractBasicAuth(r); found {
				return AuthCredentials{Scheme: schemeName, Username: user, Password: pass}, nil
			}
		case "apiKey":
			if key, found := ExtractAPIKey(r, info.Name, info.In); found {
				return AuthCredentials{Scheme: schemeName, APIKey: key}, nil
			}
		}
	}
	return AuthCredentials{}, UnauthorizedError("missing or invalid authentication credentials")
}

func parseInt32Param(raw, name string) (int32, error) {
	v, err := strconv.ParseInt(raw, 10, 32)
	if err != nil {
		return 0, BadRequestError(fmt.Sprintf("invalid integer parameter %q: %v", name, err))
	}
	return int32(v), nil
}

func parseInt64Param(raw, name string) (int64, error) {
	v, err := strconv.ParseInt(raw, 10, 64)
	if err != nil {
		return 0, BadRequestError(fmt.Sprintf("invalid int64 parameter %q: %v", name, err))
	}
	return v, nil
}

func parseFloat32Param(raw, name string) (float32, error) {
	v, err := strconv.ParseFloat(raw, 32)
	if err != nil {
		return 0, BadRequestError(fmt.Sprintf("invalid float32 parameter %q: %v", name, err))
	}
	return float32(v), nil
}

func parseFloat64Param(raw, name string) (float64, error) {
	v, err := strconv.ParseFloat(raw, 64)
	if err != nil {
		return 0, BadRequestError(fmt.Sprintf("invalid number parameter %q: %v", name, err))
	}
	return v, nil
}

func parseBoolParam(raw, name string) (bool, error) {
	v, err := strconv.ParseBool(raw)
	if err != nil {
		return false, BadRequestError(fmt.Sprintf("invalid boolean parameter %q: %v", name, err))
	}
	return v, nil
}

func parseTimeParam(raw, name string) (time.Time, error) {
	t, err := time.Parse(time.RFC3339, raw)
	if err != nil {
		return time.Time{}, BadRequestError(fmt.Sprintf("invalid RFC3339 date-time parameter %q: %v", name, err))
	}
	return t, nil
}

func parseSliceParam(vals []string, delim string) []string {
	if len(vals) == 0 {
		return nil
	}
	if delim == "" {
		return vals
	}
	var out []string
	for _, v := range vals {
		for _, part := range strings.Split(v, delim) {
			if part != "" {
				out = append(out, part)
			}
		}
	}
	return out
}

func readMultipartFile(r *http.Request, name string) (FormFile, bool, error) {
	file, hdr, err := r.FormFile(name)
	if err != nil {
		if errors.Is(err, http.ErrMissingFile) {
			return FormFile{}, false, nil
		}
		return FormFile{}, false, err
	}
	defer file.Close()
	data, err := io.ReadAll(file)
	if err != nil {
		return FormFile{}, false, err
	}
	return FormFile{
		Filename:    hdr.Filename,
		ContentType: hdr.Header.Get("Content-Type"),
		Content:     data,
	}, true, nil
}

func readMultipartFiles(r *http.Request, name string) ([]FormFile, error) {
	if r.MultipartForm == nil {
		return nil, nil
	}
	headers := r.MultipartForm.File[name]
	out := make([]FormFile, 0, len(headers))
	for _, hdr := range headers {
		f, err := hdr.Open()
		if err != nil {
			return nil, err
		}
		data, readErr := io.ReadAll(f)
		_ = f.Close()
		if readErr != nil {
			return nil, readErr
		}
		out = append(out, FormFile{
			Filename:    hdr.Filename,
			ContentType: hdr.Header.Get("Content-Type"),
			Content:     data,
		})
	}
	return out, nil
}
"#;

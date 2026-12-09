//! `go` generator: emits a zero-dependency Go 1.21+ client package (`configuration.go`,
//! `client.go`, `utils.go`, `model_*.go`, `api_*.go`, `go.mod`) mirroring upstream
//! `openapi-generator` Go conventions (`APIClient`, fluent `Api<Op>Request` builders,
//! `GenericOpenAPIError`, struct getters/setters, discriminated/undiscriminated unions).

use super::{banner_lines, model_inline_enums, Code};
use crate::error::Result;
use crate::ir::*;
use crate::naming::{
    comment_text, dedupe, dq_string, enum_member_screaming, go_exported, go_local, snake_case,
    starts_with_digit, GO_KEYWORDS,
};
use crate::{GeneratedSdk, GeneratorOptions};
use std::collections::{BTreeMap, BTreeSet};

const GO_RESERVED_SYMBOLS: &[&str] = &[
    "APIClient",
    "APIKey",
    "BasicAuth",
    "Configuration",
    "ContextAPIKeys",
    "ContextAccessToken",
    "ContextBasicAuth",
    "ContextOAuth2",
    "GenericOpenAPIError",
    "IsNil",
    "MappedNullable",
    "NewAPIClient",
    "NewConfiguration",
    "PtrBool",
    "PtrFloat32",
    "PtrFloat64",
    "PtrInt",
    "PtrInt32",
    "PtrInt64",
    "PtrString",
    "PtrTime",
    "ServerConfiguration",
    "ServerVariable",
    "WithAPIKey",
    "WithBasicAuth",
    "WithBearerAuth",
    "WithOAuth2",
    "contextKey",
    "formFile",
    "parameterAddToHeaderOrQuery",
    "parameterValueToString",
    "service",
];

pub fn generate(ir: &Ir, opts: &GeneratorOptions) -> Result<GeneratedSdk> {
    let pkg = package_name(opts);
    let module_path = opts
        .get("moduleName")
        .or_else(|| opts.get("gitRepoId"))
        .map(str::to_string)
        .unwrap_or_else(|| format!("github.com/openapi-generator-rs/{pkg}"));
    let ctx = Go::new(ir, &pkg);
    let mut files = BTreeMap::new();

    files.insert(
        "go.mod".to_string(),
        format!("module {module_path}\n\ngo 1.21\n"),
    );
    files.insert("configuration.go".to_string(), ctx.configuration_file());
    files.insert("utils.go".to_string(), ctx.utils_file());

    // API groups
    let groups = ir.operations_by_tag();
    let mut used_api_files = BTreeSet::new();
    let mut used_services = ctx.used_types.clone();
    let mut api_meta: BTreeMap<String, (String, String, String)> = BTreeMap::new();
    for tag in groups.keys() {
        let base_svc = format!(
            "{}API",
            go_exported(if tag.is_empty() { "default" } else { tag })
        );
        let field = dedupe(&base_svc, &mut used_services);
        let svc_type = format!("{field}Service");
        let file_base = dedupe(&api_file_base(tag), &mut used_api_files);
        api_meta.insert(tag.clone(), (field, svc_type, file_base));
    }

    files.insert("client.go".to_string(), ctx.client_file(&api_meta));

    // Models
    let mut used_model_files: BTreeSet<String> = [
        "client".to_string(),
        "configuration".to_string(),
        "utils".to_string(),
    ]
    .into_iter()
    .collect();
    for (_, _, f) in api_meta.values() {
        used_model_files.insert(f.clone());
    }
    let mut used_pkg_symbols = ctx.used_types.clone();
    for (_, svc_type, _) in api_meta.values() {
        used_pkg_symbols.insert(svc_type.clone());
    }
    let api_enum_owner = ctx.api_enum_owners(&groups, &api_meta, &mut used_pkg_symbols);
    for (ir_name, model) in &ir.models {
        let go_name = ctx.model_name(ir_name);
        let file_base = dedupe(
            &format!("model_{}", snake_case(&go_name)),
            &mut used_model_files,
        );
        let content = ctx.model_file(&go_name, model, &mut used_pkg_symbols);
        files.insert(format!("{file_base}.go"), content);
    }

    // APIs
    let mut operations = BTreeMap::new();
    for (tag, ops) in &groups {
        let (_, svc_type, file_base) = api_meta.get(tag).cloned().unwrap_or_else(|| {
            (
                "DefaultAPI".to_string(),
                "DefaultAPIService".to_string(),
                "api_default".to_string(),
            )
        });
        let (content, methods) =
            ctx.api_file(&svc_type, ops, &api_enum_owner, &mut used_pkg_symbols);
        for (op_id, method) in methods {
            operations.insert(op_id, method);
        }
        files.insert(format!("{file_base}.go"), content);
    }

    files.insert("README.md".to_string(), ctx.readme(&api_meta));

    Ok(GeneratedSdk {
        target: "go".to_string(),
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
        .unwrap_or("openapi");
    let mut clean: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
        .map(|c| c.to_ascii_lowercase())
        .collect();
    if clean.is_empty() {
        clean = "openapi".to_string();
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

pub fn method_name(operation_id: &str) -> String {
    let p = go_exported(operation_id);
    if p.is_empty() {
        "Operation".to_string()
    } else {
        p
    }
}

pub fn model_symbol(ir_name: &str) -> String {
    let base = go_exported(ir_name);
    if GO_RESERVED_SYMBOLS.contains(&base.as_str()) {
        format!("Model{base}")
    } else {
        base
    }
}

enum GoSlot<'a> {
    Param(&'a Parameter),
    Body,
    Form(&'a FormField),
}

struct GoParam<'a> {
    field: String,
    setter: String,
    required: bool,
    ty: TypeRef,
    slot: GoSlot<'a>,
}

struct Go<'a> {
    ir: &'a Ir,
    pkg: String,
    names: BTreeMap<String, String>,
    used_types: BTreeSet<String>,
    /// inline enum IR name -> (owner IR model name, Go type name, def)
    enum_owner: BTreeMap<String, (String, String, InlineEnum)>,
    /// Models participating in a required-only direct struct cycle (need pointer indirection).
    cyclic_models: BTreeSet<String>,
}

impl<'a> Go<'a> {
    fn new(ir: &'a Ir, pkg: &str) -> Self {
        let mut used_types: BTreeSet<String> =
            GO_RESERVED_SYMBOLS.iter().map(|s| s.to_string()).collect();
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
        Go {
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
            TypeKind::String | TypeKind::Uuid | TypeKind::Decimal => "string".to_string(),
            TypeKind::Integer => "int32".to_string(),
            TypeKind::Long => "int64".to_string(),
            TypeKind::Float => "float32".to_string(),
            TypeKind::Double | TypeKind::Number => "float64".to_string(),
            TypeKind::Boolean => "bool".to_string(),
            TypeKind::Date => "string".to_string(),
            TypeKind::DateTime => "time.Time".to_string(),
            TypeKind::Binary => "[]byte".to_string(),
            TypeKind::Any => "interface{}".to_string(),
            TypeKind::FreeFormObject => "map[string]interface{}".to_string(),
            TypeKind::Array(inner) => {
                let elem = self.go_elem_type(inner, api_enums);
                format!("[]{elem}")
            }
            TypeKind::Tuple(_) => "[]interface{}".to_string(),
            TypeKind::Map(inner) => {
                let elem = self.go_elem_type(inner, api_enums);
                format!("map[string]{elem}")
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
            ("bytes.", "bytes"),
            ("context.", "context"),
            ("base64.", "encoding/base64"),
            ("json.", "encoding/json"),
            ("errors.", "errors"),
            ("fmt.", "fmt"),
            ("io.", "io"),
            ("multipart.", "mime/multipart"),
            ("http.", "net/http"),
            ("url.", "net/url"),
            ("reflect.", "reflect"),
            ("strings.", "strings"),
            ("time.", "time"),
        ];
        let mut pkgs = BTreeSet::new();
        for (needle, pkg) in candidates {
            if body.contains(needle) {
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

    fn configuration_file(&self) -> String {
        let mut c = Code::new("\t");
        self.header(&mut c);
        c.line("import (");
        c.indent();
        c.line("\"context\"");
        c.line("\"net/http\"");
        c.dedent();
        c.line(")");
        c.blank();
        c.line("type contextKey string");
        c.blank();
        c.line("const (");
        c.indent();
        c.line("ContextOAuth2      contextKey = \"token\"");
        c.line("ContextBasicAuth   contextKey = \"basic\"");
        c.line("ContextAccessToken contextKey = \"accesstoken\"");
        c.line("ContextAPIKeys     contextKey = \"apikey\"");
        c.dedent();
        c.line(")");
        c.blank();
        c.line("type BasicAuth struct {");
        c.indent();
        c.line("UserName string");
        c.line("Password string");
        c.dedent();
        c.line("}");
        c.blank();
        c.line("type APIKey struct {");
        c.indent();
        c.line("Key    string");
        c.line("Prefix string");
        c.dedent();
        c.line("}");
        c.blank();
        c.line("type ServerVariable struct {");
        c.indent();
        c.line("Description  string");
        c.line("DefaultValue string");
        c.line("EnumValues   []string");
        c.dedent();
        c.line("}");
        c.blank();
        c.line("type ServerConfiguration struct {");
        c.indent();
        c.line("URL         string");
        c.line("Description string");
        c.line("Variables   map[string]ServerVariable");
        c.dedent();
        c.line("}");
        c.blank();
        c.line("type Configuration struct {");
        c.indent();
        c.line("Host          string");
        c.line("Scheme        string");
        c.line("DefaultHeader map[string]string");
        c.line("UserAgent     string");
        c.line("Debug         bool");
        c.line("Servers       []ServerConfiguration");
        c.line("HTTPClient    *http.Client");
        c.dedent();
        c.line("}");
        c.blank();
        c.line("func NewConfiguration() *Configuration {");
        c.indent();
        c.line("cfg := &Configuration{");
        c.indent();
        c.line("DefaultHeader: make(map[string]string),");
        c.line(format!(
            "UserAgent:     {},",
            dq_string(&format!(
                "openapi-generator-rs/{}/go",
                env!("CARGO_PKG_VERSION")
            ))
        ));
        c.line("Servers: []ServerConfiguration{");
        c.indent();
        c.line("{");
        c.indent();
        c.line(format!("URL:         {},", dq_string(&self.ir.base_path)));
        c.line("Description: \"Default server\",");
        c.dedent();
        c.line("},");
        c.dedent();
        c.line("},");
        c.dedent();
        c.line("}");
        c.line("return cfg");
        c.dedent();
        c.line("}");
        c.blank();
        c.line("// WithBearerAuth returns a context carrying a Bearer access token.");
        c.line("func WithBearerAuth(ctx context.Context, token string) context.Context {");
        c.indent();
        c.line("return context.WithValue(ctx, ContextAccessToken, token)");
        c.dedent();
        c.line("}");
        c.blank();
        c.line("// WithOAuth2 returns a context carrying an OAuth2 access token.");
        c.line("func WithOAuth2(ctx context.Context, token string) context.Context {");
        c.indent();
        c.line("return context.WithValue(ctx, ContextOAuth2, token)");
        c.dedent();
        c.line("}");
        c.blank();
        c.line("// WithBasicAuth returns a context carrying HTTP Basic credentials.");
        c.line(
            "func WithBasicAuth(ctx context.Context, username, password string) context.Context {",
        );
        c.indent();
        c.line("return context.WithValue(ctx, ContextBasicAuth, BasicAuth{UserName: username, Password: password})");
        c.dedent();
        c.line("}");
        c.blank();
        c.line(
            "// WithAPIKey returns a context carrying an API key for the given security scheme.",
        );
        c.line(
            "func WithAPIKey(ctx context.Context, scheme, key, prefix string) context.Context {",
        );
        c.indent();
        c.line("keys := make(map[string]APIKey)");
        c.line("if existing, ok := ctx.Value(ContextAPIKeys).(map[string]APIKey); ok {");
        c.indent();
        c.line("for k, v := range existing {");
        c.indent();
        c.line("keys[k] = v");
        c.dedent();
        c.line("}");
        c.dedent();
        c.line("}");
        c.line("keys[scheme] = APIKey{Key: key, Prefix: prefix}");
        c.line("return context.WithValue(ctx, ContextAPIKeys, keys)");
        c.dedent();
        c.line("}");
        c.blank();
        c.line("func (c *Configuration) AddDefaultHeader(key string, value string) {");
        c.indent();
        c.line("c.DefaultHeader[key] = value");
        c.dedent();
        c.line("}");
        c.blank();
        c.line("func (c *Configuration) ServerURL(index int) string {");
        c.indent();
        c.line("if c.Host != \"\" {");
        c.indent();
        c.line("scheme := c.Scheme");
        c.line("if scheme == \"\" {");
        c.indent();
        c.line("scheme = \"https\"");
        c.dedent();
        c.line("}");
        c.line("return scheme + \"://\" + c.Host");
        c.dedent();
        c.line("}");
        c.line("if index >= 0 && index < len(c.Servers) {");
        c.indent();
        c.line("return c.Servers[index].URL");
        c.dedent();
        c.line("}");
        c.line(format!("return {}", dq_string(&self.ir.base_path)));
        c.dedent();
        c.line("}");
        c.blank();
        c.line("func contextWithValue(ctx context.Context) context.Context {");
        c.indent();
        c.line("if ctx == nil {");
        c.indent();
        c.line("return context.Background()");
        c.dedent();
        c.line("}");
        c.line("return ctx");
        c.dedent();
        c.line("}");
        c.finish()
    }

    fn utils_file(&self) -> String {
        let mut c = Code::new("\t");
        self.header(&mut c);
        c.line("import (");
        c.indent();
        c.line("\"reflect\"");
        c.line("\"time\"");
        c.dedent();
        c.line(")");
        c.blank();
        for (name, ty) in [
            ("PtrBool", "bool"),
            ("PtrInt", "int"),
            ("PtrInt32", "int32"),
            ("PtrInt64", "int64"),
            ("PtrFloat32", "float32"),
            ("PtrFloat64", "float64"),
            ("PtrString", "string"),
            ("PtrTime", "time.Time"),
        ] {
            c.line(format!("func {name}(v {ty}) *{ty} {{ return &v }}"));
        }
        c.blank();
        c.line("type MappedNullable interface {");
        c.indent();
        c.line("ToMap() (map[string]interface{}, error)");
        c.dedent();
        c.line("}");
        c.blank();
        c.line("func IsNil(i interface{}) bool {");
        c.indent();
        c.line("if i == nil {");
        c.indent();
        c.line("return true");
        c.dedent();
        c.line("}");
        c.line("v := reflect.ValueOf(i)");
        c.line("switch v.Kind() {");
        c.line("case reflect.Chan, reflect.Func, reflect.Interface, reflect.Map, reflect.Ptr, reflect.Slice:");
        c.indent();
        c.line("return v.IsNil()");
        c.dedent();
        c.line("}");
        c.line("return false");
        c.dedent();
        c.line("}");
        c.finish()
    }

    fn client_file(&self, api_meta: &BTreeMap<String, (String, String, String)>) -> String {
        let mut c = Code::new("\t");
        self.header(&mut c);
        c.line("import (");
        c.indent();
        c.line("\"bytes\"");
        c.line("\"context\"");
        c.line("\"encoding/base64\"");
        c.line("\"encoding/json\"");
        c.line("\"fmt\"");
        c.line("\"io\"");
        c.line("\"mime/multipart\"");
        c.line("\"net/http\"");
        c.line("\"net/url\"");
        c.line("\"reflect\"");
        c.line("\"strings\"");
        c.line("\"time\"");
        c.dedent();
        c.line(")");
        c.blank();
        c.line("type APIClient struct {");
        c.indent();
        c.line("cfg    *Configuration");
        c.line("common service");
        for (field, svc_type, _) in api_meta.values() {
            c.line(format!("{field} *{svc_type}"));
        }
        c.dedent();
        c.line("}");
        c.blank();
        c.line("type service struct {");
        c.indent();
        c.line("client *APIClient");
        c.dedent();
        c.line("}");
        c.blank();
        c.line("type formFile struct {");
        c.indent();
        c.line("formFileName string");
        c.line("fileName     string");
        c.line("fileBytes    []byte");
        c.dedent();
        c.line("}");
        c.blank();
        c.line("func NewAPIClient(cfg *Configuration) *APIClient {");
        c.indent();
        c.line("if cfg == nil {");
        c.indent();
        c.line("cfg = NewConfiguration()");
        c.dedent();
        c.line("}");
        c.line("if cfg.HTTPClient == nil {");
        c.indent();
        c.line("cfg.HTTPClient = http.DefaultClient");
        c.dedent();
        c.line("}");
        c.line("c := &APIClient{}");
        c.line("c.cfg = cfg");
        c.line("c.common.client = c");
        for (field, svc_type, _) in api_meta.values() {
            c.line(format!("c.{field} = (*{svc_type})(&c.common)"));
        }
        c.line("return c");
        c.dedent();
        c.line("}");
        c.blank();
        c.line("func (c *APIClient) GetConfig() *Configuration {");
        c.indent();
        c.line("return c.cfg");
        c.dedent();
        c.line("}");
        c.blank();
        c.line("type GenericOpenAPIError struct {");
        c.indent();
        c.line("body       []byte");
        c.line("error      string");
        c.line("model      interface{}");
        c.line("statusCode int");
        c.dedent();
        c.line("}");
        c.blank();
        c.line("func (e GenericOpenAPIError) Error() string { return e.error }");
        c.line("func (e GenericOpenAPIError) Body() []byte { return e.body }");
        c.line("func (e GenericOpenAPIError) Model() interface{} { return e.model }");
        c.line("func (e GenericOpenAPIError) StatusCode() int { return e.statusCode }");
        c.blank();
        c.line("func parameterValueToString(obj interface{}) string {");
        c.indent();
        c.line("if obj == nil {");
        c.indent();
        c.line("return \"\"");
        c.dedent();
        c.line("}");
        c.line("switch v := obj.(type) {");
        c.line("case time.Time:");
        c.indent();
        c.line("return v.Format(time.RFC3339)");
        c.dedent();
        c.line("case *time.Time:");
        c.indent();
        c.line("if v == nil {");
        c.indent();
        c.line("return \"\"");
        c.dedent();
        c.line("}");
        c.line("return v.Format(time.RFC3339)");
        c.dedent();
        c.line("}");
        c.line("rv := reflect.ValueOf(obj)");
        c.line("if rv.Kind() == reflect.Ptr {");
        c.indent();
        c.line("if rv.IsNil() {");
        c.indent();
        c.line("return \"\"");
        c.dedent();
        c.line("}");
        c.line("return fmt.Sprintf(\"%v\", rv.Elem().Interface())");
        c.dedent();
        c.line("}");
        c.line("return fmt.Sprintf(\"%v\", obj)");
        c.dedent();
        c.line("}");
        c.blank();
        c.line("func parameterAddToHeaderOrQuery(values url.Values, key string, obj interface{}, collectionType string) {");
        c.indent();
        c.line("if IsNil(obj) {");
        c.indent();
        c.line("return");
        c.dedent();
        c.line("}");
        c.line("rv := reflect.ValueOf(obj)");
        c.line("if rv.Kind() == reflect.Slice {");
        c.indent();
        c.line("if collectionType == \"csv\" || collectionType == \"pipes\" || collectionType == \"ssv\" || collectionType == \"tsv\" {");
        c.indent();
        c.line("sep := \",\"");
        c.line("switch collectionType {");
        c.line("case \"pipes\":");
        c.indent();
        c.line("sep = \"|\"");
        c.dedent();
        c.line("case \"ssv\":");
        c.indent();
        c.line("sep = \" \"");
        c.dedent();
        c.line("case \"tsv\":");
        c.indent();
        c.line("sep = \"\\t\"");
        c.dedent();
        c.line("}");
        c.line("parts := make([]string, 0, rv.Len())");
        c.line("for i := 0; i < rv.Len(); i++ {");
        c.indent();
        c.line("parts = append(parts, parameterValueToString(rv.Index(i).Interface()))");
        c.dedent();
        c.line("}");
        c.line("values.Add(key, strings.Join(parts, sep))");
        c.dedent();
        c.line("} else {");
        c.indent();
        c.line("for i := 0; i < rv.Len(); i++ {");
        c.indent();
        c.line("values.Add(key, parameterValueToString(rv.Index(i).Interface()))");
        c.dedent();
        c.line("}");
        c.dedent();
        c.line("}");
        c.line("return");
        c.dedent();
        c.line("}");
        c.line("values.Add(key, parameterValueToString(obj))");
        c.dedent();
        c.line("}");
        c.blank();
        c.line("func (c *APIClient) prepareRequest(");
        c.indent();
        c.line("ctx context.Context,");
        c.line("path string,");
        c.line("method string,");
        c.line("postBody interface{},");
        c.line("headerParams map[string]string,");
        c.line("queryParams url.Values,");
        c.line("formParams url.Values,");
        c.line("formFiles []formFile,");
        c.dedent();
        c.line(") (*http.Request, error) {");
        c.indent();
        c.line("ctx = contextWithValue(ctx)");
        c.line("var body *bytes.Buffer");
        c.line("if postBody != nil {");
        c.indent();
        c.line("contentType := headerParams[\"Content-Type\"]");
        c.line("switch v := postBody.(type) {");
        c.line("case []byte:");
        c.indent();
        c.line("body = bytes.NewBuffer(v)");
        c.dedent();
        c.line("case string:");
        c.indent();
        c.line("if strings.Contains(strings.ToLower(contentType), \"json\") {");
        c.indent();
        c.line("raw, err := json.Marshal(v)");
        c.line("if err != nil {");
        c.indent();
        c.line("return nil, err");
        c.dedent();
        c.line("}");
        c.line("body = bytes.NewBuffer(raw)");
        c.dedent();
        c.line("} else {");
        c.indent();
        c.line("body = bytes.NewBufferString(v)");
        c.dedent();
        c.line("}");
        c.dedent();
        c.line("default:");
        c.indent();
        c.line("raw, err := json.Marshal(postBody)");
        c.line("if err != nil {");
        c.indent();
        c.line("return nil, err");
        c.dedent();
        c.line("}");
        c.line("body = bytes.NewBuffer(raw)");
        c.dedent();
        c.line("}");
        c.dedent();
        c.line("} else if strings.HasPrefix(headerParams[\"Content-Type\"], \"multipart/\") {");
        c.indent();
        c.line("body = &bytes.Buffer{}");
        c.line("w := multipart.NewWriter(body)");
        c.line("for k, vals := range formParams {");
        c.indent();
        c.line("for _, v := range vals {");
        c.indent();
        c.line("if err := w.WriteField(k, v); err != nil {");
        c.indent();
        c.line("return nil, err");
        c.dedent();
        c.line("}");
        c.dedent();
        c.line("}");
        c.dedent();
        c.line("}");
        c.line("for _, f := range formFiles {");
        c.indent();
        c.line("part, err := w.CreateFormFile(f.formFileName, f.fileName)");
        c.line("if err != nil {");
        c.indent();
        c.line("return nil, err");
        c.dedent();
        c.line("}");
        c.line("if _, err := part.Write(f.fileBytes); err != nil {");
        c.indent();
        c.line("return nil, err");
        c.dedent();
        c.line("}");
        c.dedent();
        c.line("}");
        c.line("headerParams[\"Content-Type\"] = w.FormDataContentType()");
        c.line("if err := w.Close(); err != nil {");
        c.indent();
        c.line("return nil, err");
        c.dedent();
        c.line("}");
        c.dedent();
        c.line(
            "} else if headerParams[\"Content-Type\"] == \"application/x-www-form-urlencoded\" {",
        );
        c.indent();
        c.line("body = bytes.NewBufferString(formParams.Encode())");
        c.dedent();
        c.line("}");
        c.blank();
        c.line("parsedURL, err := url.Parse(path)");
        c.line("if err != nil {");
        c.indent();
        c.line("return nil, err");
        c.dedent();
        c.line("}");
        c.line("q := parsedURL.Query()");
        c.line("for k, vals := range queryParams {");
        c.indent();
        c.line("for _, v := range vals {");
        c.indent();
        c.line("q.Add(k, v)");
        c.dedent();
        c.line("}");
        c.dedent();
        c.line("}");
        c.line("parsedURL.RawQuery = q.Encode()");
        c.blank();
        c.line("var reader io.Reader");
        c.line("if body != nil {");
        c.indent();
        c.line("reader = body");
        c.dedent();
        c.line("}");
        c.line("req, err := http.NewRequestWithContext(ctx, method, parsedURL.String(), reader)");
        c.line("if err != nil {");
        c.indent();
        c.line("return nil, err");
        c.dedent();
        c.line("}");
        c.line("for k, v := range c.cfg.DefaultHeader {");
        c.indent();
        c.line("req.Header.Set(k, v)");
        c.dedent();
        c.line("}");
        c.line("for k, v := range headerParams {");
        c.indent();
        c.line("req.Header.Set(k, v)");
        c.dedent();
        c.line("}");
        c.line("if c.cfg.UserAgent != \"\" {");
        c.indent();
        c.line("req.Header.Set(\"User-Agent\", c.cfg.UserAgent)");
        c.dedent();
        c.line("}");
        c.line("return req, nil");
        c.dedent();
        c.line("}");
        c.blank();
        c.line("func (c *APIClient) callAPI(request *http.Request) (*http.Response, error) {");
        c.indent();
        c.line("return c.cfg.HTTPClient.Do(request)");
        c.dedent();
        c.line("}");
        c.blank();
        c.line("func (c *APIClient) decode(v interface{}, b []byte, contentType string) error {");
        c.indent();
        c.line("if len(b) == 0 {");
        c.indent();
        c.line("return nil");
        c.dedent();
        c.line("}");
        c.line("if s, ok := v.(*string); ok {");
        c.indent();
        c.line("*s = string(b)");
        c.line("return nil");
        c.dedent();
        c.line("}");
        c.line("if raw, ok := v.(*[]byte); ok {");
        c.indent();
        c.line("*raw = append([]byte(nil), b...)");
        c.line("return nil");
        c.dedent();
        c.line("}");
        c.line("return json.Unmarshal(b, v)");
        c.dedent();
        c.line("}");
        c.blank();
        c.line("func applyBasicAuth(ctx context.Context, headers map[string]string) {");
        c.indent();
        c.line("if ctx == nil {");
        c.indent();
        c.line("return");
        c.dedent();
        c.line("}");
        c.line("if auth, ok := ctx.Value(ContextBasicAuth).(BasicAuth); ok {");
        c.indent();
        c.line("raw := auth.UserName + \":\" + auth.Password");
        c.line("headers[\"Authorization\"] = \"Basic \" + base64.StdEncoding.EncodeToString([]byte(raw))");
        c.dedent();
        c.line("}");
        c.dedent();
        c.line("}");
        c.blank();
        c.line("func applyBearerAuth(ctx context.Context, headers map[string]string) {");
        c.indent();
        c.line("if ctx == nil {");
        c.indent();
        c.line("return");
        c.dedent();
        c.line("}");
        c.line("if tok, ok := ctx.Value(ContextAccessToken).(string); ok && tok != \"\" {");
        c.indent();
        c.line("headers[\"Authorization\"] = \"Bearer \" + tok");
        c.dedent();
        c.line("}");
        c.dedent();
        c.line("}");
        c.blank();
        c.line("func applyAPIKey(ctx context.Context, schemeName, keyName, where string, headers map[string]string, query url.Values) {");
        c.indent();
        c.line("if ctx == nil {");
        c.indent();
        c.line("return");
        c.dedent();
        c.line("}");
        c.line("keys, ok := ctx.Value(ContextAPIKeys).(map[string]APIKey)");
        c.line("if !ok {");
        c.indent();
        c.line("return");
        c.dedent();
        c.line("}");
        c.line("k, ok := keys[schemeName]");
        c.line("if !ok {");
        c.indent();
        c.line("k, ok = keys[keyName]");
        c.dedent();
        c.line("}");
        c.line("if !ok || k.Key == \"\" {");
        c.indent();
        c.line("return");
        c.dedent();
        c.line("}");
        c.line("val := k.Key");
        c.line("if k.Prefix != \"\" {");
        c.indent();
        c.line("val = k.Prefix + \" \" + val");
        c.dedent();
        c.line("}");
        c.line("switch where {");
        c.line("case \"query\":");
        c.indent();
        c.line("query.Add(keyName, val)");
        c.dedent();
        c.line("case \"cookie\":");
        c.indent();
        c.line("if prev := headers[\"Cookie\"]; prev != \"\" {");
        c.indent();
        c.line("headers[\"Cookie\"] = prev + \"; \" + keyName + \"=\" + url.QueryEscape(val)");
        c.dedent();
        c.line("} else {");
        c.indent();
        c.line("headers[\"Cookie\"] = keyName + \"=\" + url.QueryEscape(val)");
        c.dedent();
        c.line("}");
        c.dedent();
        c.line("default:");
        c.indent();
        c.line("headers[keyName] = val");
        c.dedent();
        c.line("}");
        c.dedent();
        c.line("}");
        c.finish()
    }

    fn emit_enum_decl(
        &self,
        body: &mut Code,
        go_name: &str,
        e: &EnumModel,
        description: Option<&str>,
        used_consts: &mut BTreeSet<String>,
    ) {
        let base_ty = match e.base {
            EnumBase::String => "string",
            EnumBase::Integer => "int32",
            EnumBase::Number => "float64",
            EnumBase::Boolean => "bool",
        };
        if let Some(d) = description {
            body.line(format!("// {go_name} {}", comment_text(d)));
        }
        body.line(format!("type {go_name} {base_ty}"));
        body.blank();
        let prefix = snake_case(go_name).to_ascii_uppercase();
        let mut const_names = Vec::new();
        if !e.values.is_empty() {
            body.line("const (");
            body.indent();
            for v in &e.values {
                let raw_member = enum_member_screaming(&v.as_text(), v.is_numeric());
                let cname = dedupe(&format!("{prefix}_{raw_member}"), used_consts);
                body.line(format!("{cname} {go_name} = {}", go_literal(v, e.base)));
                const_names.push(cname);
            }
            body.dedent();
            body.line(")");
            body.blank();
        }
        let allowed_var = dedupe(&format!("Allowed{go_name}EnumValues"), used_consts);
        body.line(format!("var {allowed_var} = []{go_name}{{"));
        body.indent();
        for cname in &const_names {
            body.line(format!("{cname},"));
        }
        body.dedent();
        body.line("}");
        body.blank();
        body.line(format!("func (v {go_name}) IsValid() bool {{"));
        body.indent();
        body.line(format!("for _, existing := range {allowed_var} {{"));
        body.indent();
        body.line("if existing == v {");
        c_return_true(body);
        body.dedent();
        body.line("}");
        body.dedent();
        body.line("}");
        body.line("return false");
        body.dedent();
        body.line("}");
        body.blank();
        body.line(format!("func (v {go_name}) Ptr() *{go_name} {{"));
        body.indent();
        body.line("return &v");
        body.dedent();
        body.line("}");
        body.blank();
        let from_val_fn = dedupe(&format!("New{go_name}FromValue"), used_consts);
        body.line(format!(
            "func {from_val_fn}(v {base_ty}) (*{go_name}, error) {{"
        ));
        body.indent();
        body.line(format!("ev := {go_name}(v)"));
        body.line("if ev.IsValid() {");
        body.indent();
        body.line("return &ev, nil");
        body.dedent();
        body.line("}");
        body.line(format!(
            "return nil, fmt.Errorf(\"invalid value '%v' for {go_name}: valid values are %v\", v, {allowed_var})"
        ));
        body.dedent();
        body.line("}");
        body.blank();
        body.line(format!(
            "func (v *{go_name}) UnmarshalJSON(src []byte) error {{"
        ));
        body.indent();
        body.line(format!("var value {base_ty}"));
        body.line("if err := json.Unmarshal(src, &value); err != nil {");
        body.indent();
        body.line("return err");
        body.dedent();
        body.line("}");
        body.line(format!("*v = {go_name}(value)"));
        body.line("return nil");
        body.dedent();
        body.line("}");
        body.blank();
    }

    fn model_file(
        &self,
        go_name: &str,
        model: &Model,
        used_consts: &mut BTreeSet<String>,
    ) -> String {
        let mut body = Code::new("\t");
        let empty_api_enums = BTreeMap::new();
        match &model.kind {
            ModelKind::Enum(e) => {
                self.emit_enum_decl(
                    &mut body,
                    go_name,
                    e,
                    model.description.as_deref(),
                    used_consts,
                );
            }
            ModelKind::Object(o) => {
                self.emit_object_body(&mut body, go_name, model, o, used_consts, &empty_api_enums);
            }
            ModelKind::Union(u) => {
                self.emit_union_body(&mut body, go_name, model, u, used_consts, &empty_api_enums);
            }
        }
        let body_str = body.finish();
        let mut c = Code::new("\t");
        self.header(&mut c);
        Self::emit_imports(&mut c, &body_str, &[]);
        c.raw(&body_str);
        c.finish()
    }

    fn emit_object_body(
        &self,
        body: &mut Code,
        go_name: &str,
        model: &Model,
        o: &ObjectModel,
        used_consts: &mut BTreeSet<String>,
        api_enums: &BTreeMap<String, (String, String, InlineEnum)>,
    ) {
        // Emit any inline enums owned by this model first.
        let mut own_enums: BTreeMap<String, (String, &InlineEnum)> = BTreeMap::new();
        let mut all_types: Vec<&TypeRef> = o.properties.iter().map(|p| &p.ty).collect();
        if let Some(ap) = &o.additional_properties {
            all_types.push(ap);
        }
        for t in all_types {
            let mut found = Vec::new();
            t.inline_enums(&mut found);
            for e in found {
                if let Some((owner, go_ename, _)) = self.enum_owner.get(&e.name) {
                    if owner == &model.name {
                        own_enums.insert(e.name.clone(), (go_ename.clone(), e));
                    }
                }
            }
        }
        for (_, (go_ename, e)) in own_enums {
            self.emit_enum_decl(body, &go_ename, &e.values, None, used_consts);
        }

        // Field names
        let mut used_fields = BTreeSet::new();
        if o.additional_properties.is_some() {
            used_fields.insert("AdditionalProperties".to_string());
            used_fields.insert("MarshalJSON".to_string());
            used_fields.insert("UnmarshalJSON".to_string());
        }
        let props: Vec<(String, String, bool, &Property)> = o
            .properties
            .iter()
            .map(|p| {
                let fname = dedupe(&go_exported(&p.name), &mut used_fields);
                let (fty, is_ptr) = self.go_field_type(p, api_enums);
                (fname, fty, is_ptr, p)
            })
            .collect();

        if let Some(d) = &model.description {
            body.line(format!("// {go_name} {}", comment_text(d)));
        }
        body.line(format!("type {go_name} struct {{"));
        body.indent();
        for (fname, fty, _, p) in &props {
            let tag_name = go_struct_tag_escape(&p.name);
            let omitempty = if p.required { "" } else { ",omitempty" };
            body.line(format!("{fname} {fty} `json:\"{tag_name}{omitempty}\"`"));
        }
        if let Some(ap) = &o.additional_properties {
            let ap_ty = self.go_elem_type(ap, api_enums);
            body.line(format!(
                "AdditionalProperties map[string]{ap_ty} `json:\"-\"`"
            ));
        }
        body.dedent();
        body.line("}");
        body.blank();

        // Constructor New<Name>
        let mut ctor_params = Vec::new();
        let mut used_locals = BTreeSet::new();
        used_locals.insert("this".to_string());
        let mut req_assigns = Vec::new();
        for (fname, fty, _, p) in &props {
            if p.required {
                let local = dedupe(&go_local(&p.name), &mut used_locals);
                ctor_params.push(format!("{local} {fty}"));
                req_assigns.push((fname.clone(), local));
            }
        }
        let ctor_name = dedupe(&format!("New{go_name}"), used_consts);
        body.line(format!(
            "func {ctor_name}({}) *{go_name} {{",
            ctor_params.join(", ")
        ));
        body.indent();
        body.line(format!("this := {go_name}{{}}"));
        for (fname, local) in req_assigns {
            body.line(format!("this.{fname} = {local}"));
        }
        body.line("return &this");
        body.dedent();
        body.line("}");
        body.blank();

        let ctor_defaults = dedupe(&format!("New{go_name}WithDefaults"), used_consts);
        body.line(format!("func {ctor_defaults}() *{go_name} {{"));
        body.indent();
        body.line(format!("this := {go_name}{{}}"));
        body.line("return &this");
        body.dedent();
        body.line("}");
        body.blank();

        // Getters / Setters (skipping any method name that collides with a struct field)
        let mut used_methods = used_fields.clone();
        if o.additional_properties.is_some() {
            used_methods.insert("MarshalJSON".to_string());
            used_methods.insert("UnmarshalJSON".to_string());
        }
        for (fname, fty, is_ptr, p) in &props {
            let base_ty = self.go_base_type(&p.ty, api_enums);
            let get_name = format!("Get{fname}");
            if used_methods.insert(get_name.clone()) {
                body.line(format!("func (o *{go_name}) {get_name}() {base_ty} {{"));
                body.indent();
                if *is_ptr {
                    body.line(format!("if o == nil || o.{fname} == nil {{"));
                    body.indent();
                    body.line(format!("var ret {base_ty}"));
                    body.line("return ret");
                    body.dedent();
                    body.line("}");
                    body.line(format!("return *o.{fname}"));
                } else {
                    body.line("if o == nil {");
                    body.indent();
                    body.line(format!("var ret {base_ty}"));
                    body.line("return ret");
                    body.dedent();
                    body.line("}");
                    body.line(format!("return o.{fname}"));
                }
                body.dedent();
                body.line("}");
                body.blank();
            }

            let get_ok_name = format!("Get{fname}Ok");
            if used_methods.insert(get_ok_name.clone()) {
                let ok_ret = if *is_ptr {
                    format!("(*{base_ty}, bool)")
                } else {
                    format!("(*{fty}, bool)")
                };
                body.line(format!("func (o *{go_name}) {get_ok_name}() {ok_ret} {{"));
                body.indent();
                if *is_ptr {
                    body.line(format!("if o == nil || o.{fname} == nil {{"));
                    body.indent();
                    body.line("return nil, false");
                    body.dedent();
                    body.line("}");
                    body.line(format!("return o.{fname}, true"));
                } else {
                    body.line("if o == nil {");
                    body.indent();
                    body.line("return nil, false");
                    body.dedent();
                    body.line("}");
                    body.line(format!("return &o.{fname}, true"));
                }
                body.dedent();
                body.line("}");
                body.blank();
            }

            if *is_ptr {
                let has_name = format!("Has{fname}");
                if used_methods.insert(has_name.clone()) {
                    body.line(format!("func (o *{go_name}) {has_name}() bool {{"));
                    body.indent();
                    body.line(format!("return o != nil && o.{fname} != nil"));
                    body.dedent();
                    body.line("}");
                    body.blank();
                }
            }

            let set_name = format!("Set{fname}");
            if used_methods.insert(set_name.clone()) {
                body.line(format!("func (o *{go_name}) {set_name}(v {base_ty}) {{"));
                body.indent();
                if *is_ptr {
                    body.line(format!("o.{fname} = &v"));
                } else {
                    body.line(format!("o.{fname} = v"));
                }
                body.dedent();
                body.line("}");
                body.blank();
            }

            if *is_ptr {
                let set_nil_name = format!("Set{fname}Nil");
                if used_methods.insert(set_nil_name.clone()) {
                    body.line(format!("func (o *{go_name}) {set_nil_name}() {{"));
                    body.indent();
                    body.line(format!("o.{fname} = nil"));
                    body.dedent();
                    body.line("}");
                    body.blank();
                }
            }
        }

        // Custom JSON marshaling when additionalProperties is declared
        if let Some(ap) = &o.additional_properties {
            let ap_ty = self.go_elem_type(ap, api_enums);
            body.line(format!(
                "func (o {go_name}) MarshalJSON() ([]byte, error) {{"
            ));
            body.indent();
            body.line("toSerialize := map[string]interface{}{}");
            for (fname, _, is_ptr, p) in &props {
                let key = dq_string(&p.name);
                if p.required {
                    body.line(format!("toSerialize[{key}] = o.{fname}"));
                } else if *is_ptr || is_go_nilable(&p.ty.kind) {
                    body.line(format!("if !IsNil(o.{fname}) {{"));
                    body.indent();
                    body.line(format!("toSerialize[{key}] = o.{fname}"));
                    body.dedent();
                    body.line("}");
                } else {
                    body.line(format!("toSerialize[{key}] = o.{fname}"));
                }
            }
            body.line("for key, value := range o.AdditionalProperties {");
            body.indent();
            body.line("toSerialize[key] = value");
            body.dedent();
            body.line("}");
            body.line("return json.Marshal(toSerialize)");
            body.dedent();
            body.line("}");
            body.blank();

            body.line(format!(
                "func (o *{go_name}) UnmarshalJSON(data []byte) error {{"
            ));
            body.indent();
            body.line(format!("type _{go_name} {go_name}"));
            body.line(format!("var alias _{go_name}"));
            body.line("if err := json.Unmarshal(data, &alias); err != nil {");
            body.indent();
            body.line("return err");
            body.dedent();
            body.line("}");
            body.line(format!("*o = {go_name}(alias)"));
            body.line("var raw map[string]json.RawMessage");
            body.line("if err := json.Unmarshal(data, &raw); err != nil {");
            body.indent();
            body.line("return err");
            body.dedent();
            body.line("}");
            for (_, _, _, p) in &props {
                body.line(format!("delete(raw, {})", dq_string(&p.name)));
            }
            body.line("if len(raw) > 0 {");
            body.indent();
            body.line(format!(
                "o.AdditionalProperties = make(map[string]{ap_ty}, len(raw))"
            ));
            body.line("for k, v := range raw {");
            body.indent();
            body.line(format!("var item {ap_ty}"));
            body.line("if err := json.Unmarshal(v, &item); err != nil {");
            body.indent();
            body.line("return err");
            body.dedent();
            body.line("}");
            body.line("o.AdditionalProperties[k] = item");
            body.dedent();
            body.line("}");
            body.dedent();
            body.line("}");
            body.line("return nil");
            body.dedent();
            body.line("}");
            body.blank();
        }
    }

    fn emit_union_body(
        &self,
        body: &mut Code,
        go_name: &str,
        model: &Model,
        u: &UnionModel,
        used_consts: &mut BTreeSet<String>,
        api_enums: &BTreeMap<String, (String, String, InlineEnum)>,
    ) {
        // Emit any inline enums owned by this union model first.
        let mut own_enums: BTreeMap<String, (String, &InlineEnum)> = BTreeMap::new();
        for v in &u.variants {
            let mut found = Vec::new();
            v.inline_enums(&mut found);
            for e in found {
                if let Some((owner, go_ename, _)) = self.enum_owner.get(&e.name) {
                    if owner == &model.name {
                        own_enums.insert(e.name.clone(), (go_ename.clone(), e));
                    }
                }
            }
        }
        for (_, (go_ename, e)) in own_enums {
            self.emit_enum_decl(body, &go_ename, &e.values, None, used_consts);
        }

        let mut used_fields = BTreeSet::new();
        used_fields.insert("MarshalJSON".to_string());
        used_fields.insert("UnmarshalJSON".to_string());
        used_fields.insert("GetActualInstance".to_string());

        let mut variant_fields: Vec<(String, String, Option<String>)> = Vec::new();
        for (idx, v) in u.variants.iter().enumerate() {
            let base = self.go_base_type(v, api_enums);
            let raw_fname = match &v.kind {
                TypeKind::Model(n) => self.model_name(n),
                TypeKind::Enum(e) => self.inline_enum_go_name(&e.name, api_enums),
                _ => format!("Variant{}", idx + 1),
            };
            let fname = dedupe(&go_exported(&raw_fname), &mut used_fields);
            variant_fields.push((fname, base, v.model_name().map(str::to_string)));
        }

        if let Some(d) = &model.description {
            body.line(format!("// {go_name} {}", comment_text(d)));
        }
        body.line(format!("type {go_name} struct {{"));
        body.indent();
        for (fname, base, _) in &variant_fields {
            body.line(format!("{fname} *{base}"));
        }
        body.dedent();
        body.line("}");
        body.blank();

        // UnmarshalJSON
        body.line(format!(
            "func (dst *{go_name}) UnmarshalJSON(data []byte) error {{"
        ));
        body.indent();
        if let Some(d) = u.discriminator.as_ref().filter(|d| !d.mapping.is_empty()) {
            body.line("var disc map[string]interface{}");
            body.line("if err := json.Unmarshal(data, &disc); err == nil {");
            body.indent();
            body.line(format!(
                "if raw, ok := disc[{}]; ok {{",
                dq_string(&d.property)
            ));
            body.indent();
            body.line("if val, ok := raw.(string); ok {");
            body.indent();
            body.line("switch val {");
            for (disc_val, ir_target) in &d.mapping {
                if let Some((fname, base, _)) = variant_fields
                    .iter()
                    .find(|(_, _, m)| m.as_deref() == Some(ir_target.as_str()))
                {
                    body.line(format!("case {}:", dq_string(disc_val)));
                    body.indent();
                    body.line(format!("dst.{fname} = &{base}{{}}"));
                    body.line(format!("return json.Unmarshal(data, dst.{fname})"));
                    body.dedent();
                }
            }
            body.line("}");
            body.dedent();
            body.line("}");
            body.dedent();
            body.line("}");
            body.dedent();
            body.line("}");
        }
        for (fname, base, _) in &variant_fields {
            body.line("{");
            body.indent();
            body.line(format!("var candidate {base}"));
            body.line("if err := json.Unmarshal(data, &candidate); err == nil {");
            body.indent();
            body.line(format!("dst.{fname} = &candidate"));
            body.line("return nil");
            body.dedent();
            body.line("}");
            body.dedent();
            body.line("}");
        }
        body.line(format!(
            "return fmt.Errorf(\"data failed to match schemas in {go_name}\")"
        ));
        body.dedent();
        body.line("}");
        body.blank();

        // MarshalJSON
        body.line(format!(
            "func (src {go_name}) MarshalJSON() ([]byte, error) {{"
        ));
        body.indent();
        for (fname, _, _) in &variant_fields {
            body.line(format!("if src.{fname} != nil {{"));
            body.indent();
            body.line(format!("return json.Marshal(src.{fname})"));
            body.dedent();
            body.line("}");
        }
        body.line("return []byte(\"null\"), nil");
        body.dedent();
        body.line("}");
        body.blank();

        // GetActualInstance
        body.line(format!(
            "func (obj *{go_name}) GetActualInstance() interface{{}} {{"
        ));
        body.indent();
        body.line("if obj == nil {");
        body.indent();
        body.line("return nil");
        body.dedent();
        body.line("}");
        for (fname, _, _) in &variant_fields {
            body.line(format!("if obj.{fname} != nil {{"));
            body.indent();
            body.line(format!("return obj.{fname}"));
            body.dedent();
            body.line("}");
        }
        body.line("return nil");
        body.dedent();
        body.line("}");
        body.blank();

        // Narrowing helpers: Is<Variant>() / As<Variant>()
        let mut used_helpers = used_fields.clone();
        for (fname, base, _) in &variant_fields {
            let is_fn = format!("Is{fname}");
            if used_helpers.insert(is_fn.clone()) {
                body.line(format!("func (obj *{go_name}) {is_fn}() bool {{"));
                body.indent();
                body.line(format!("return obj != nil && obj.{fname} != nil"));
                body.dedent();
                body.line("}");
                body.blank();
            }
            let as_fn = format!("As{fname}");
            if used_helpers.insert(as_fn.clone()) {
                body.line(format!(
                    "func (obj *{go_name}) {as_fn}() (*{base}, bool) {{"
                ));
                body.indent();
                body.line(format!("if obj == nil || obj.{fname} == nil {{"));
                body.indent();
                body.line("return nil, false");
                body.dedent();
                body.line("}");
                body.line(format!("return obj.{fname}, true"));
                body.dedent();
                body.line("}");
                body.blank();
            }
        }
    }

    fn api_enum_owners(
        &self,
        groups: &BTreeMap<String, Vec<&Operation>>,
        api_meta: &BTreeMap<String, (String, String, String)>,
        used: &mut BTreeSet<String>,
    ) -> BTreeMap<String, (String, String, InlineEnum)> {
        let mut out: BTreeMap<String, (String, String, InlineEnum)> = BTreeMap::new();
        for (tag, ops) in groups {
            let svc = api_meta
                .get(tag)
                .map(|(_, s, _)| s.clone())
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
                    let go_ename = dedupe(&go_exported(&e.name), used);
                    out.insert(e.name.clone(), (svc.clone(), go_ename, e.clone()));
                }
            }
        }
        out
    }

    fn op_params(&self, op: &'a Operation) -> Vec<GoParam<'a>> {
        let mut used_fields = BTreeSet::new();
        used_fields.insert("ctx".to_string());
        used_fields.insert("ApiService".to_string());
        used_fields.insert("r".to_string());
        used_fields.insert("a".to_string());
        let mut used_setters = BTreeSet::new();
        used_setters.insert("Execute".to_string());
        used_setters.insert("ApiService".to_string());

        let mut out = Vec::new();
        for p in &op.params {
            let field = dedupe(&go_local(&p.name), &mut used_fields);
            let setter = dedupe(&go_exported(&p.name), &mut used_setters);
            out.push(GoParam {
                field,
                setter,
                required: p.required,
                ty: p.ty.clone(),
                slot: GoSlot::Param(p),
            });
        }
        if let Some(b) = &op.body {
            match b.kind {
                BodyKind::Multipart | BodyKind::FormUrlEncoded => {
                    for f in &b.form_fields {
                        let field = dedupe(&go_local(&f.name), &mut used_fields);
                        let setter = dedupe(&go_exported(&f.name), &mut used_setters);
                        out.push(GoParam {
                            field,
                            setter,
                            required: f.required,
                            ty: f.ty.clone(),
                            slot: GoSlot::Form(f),
                        });
                    }
                }
                _ => {
                    let field = dedupe(&go_local(&b.param_name), &mut used_fields);
                    let setter = dedupe(&go_exported(&b.param_name), &mut used_setters);
                    out.push(GoParam {
                        field,
                        setter,
                        required: b.required,
                        ty: b.ty.clone().unwrap_or_else(TypeRef::any),
                        slot: GoSlot::Body,
                    });
                }
            }
        }
        out
    }

    fn return_type(
        &self,
        op: &Operation,
        api_enums: &BTreeMap<String, (String, String, InlineEnum)>,
    ) -> Option<String> {
        match &op.success {
            Some(s) => match s.kind {
                ResponseKind::Json => Some(
                    s.ty.as_ref()
                        .map(|t| self.go_base_type(t, api_enums))
                        .unwrap_or_else(|| "interface{}".to_string()),
                ),
                ResponseKind::Binary => Some("[]byte".to_string()),
                ResponseKind::Text => Some("string".to_string()),
                ResponseKind::Empty => None,
            },
            None => None,
        }
    }

    fn api_file(
        &self,
        svc_type: &str,
        ops: &[&'a Operation],
        api_enums: &BTreeMap<String, (String, String, InlineEnum)>,
        used_pkg_symbols: &mut BTreeSet<String>,
    ) -> (String, Vec<(String, String)>) {
        let mut body = Code::new("\t");

        // Emit inline enums owned by this API service.
        for (owner, go_ename, e) in api_enums.values() {
            if owner == svc_type {
                self.emit_enum_decl(&mut body, go_ename, &e.values, None, used_pkg_symbols);
            }
        }

        body.line(format!("type {svc_type} service"));
        body.blank();

        let mut used_methods = BTreeSet::new();
        let mut methods = Vec::new();
        for op in ops {
            let method = dedupe(&method_name(&op.operation_id), &mut used_methods);
            let req_struct = dedupe(&format!("Api{method}Request"), used_pkg_symbols);
            self.emit_operation(&mut body, svc_type, op, &method, &req_struct, api_enums);
            methods.push((op.operation_id.clone(), method));
        }

        let body_str = body.finish();
        let mut c = Code::new("\t");
        self.header(&mut c);
        Self::emit_imports(&mut c, &body_str, &[]);
        c.raw(&body_str);
        (c.finish(), methods)
    }

    fn emit_operation(
        &self,
        body: &mut Code,
        svc_type: &str,
        op: &'a Operation,
        method: &str,
        req_struct: &str,
        api_enums: &BTreeMap<String, (String, String, InlineEnum)>,
    ) {
        let params = self.op_params(op);
        let ret = self.return_type(op, api_enums);
        let (ret_sig, zero_ret) = match &ret {
            Some(r) => (format!("({r}, *http.Response, error)"), Some(r.clone())),
            None => ("(*http.Response, error)".to_string(), None),
        };

        // Request builder struct
        body.line(format!("type {req_struct} struct {{"));
        body.indent();
        body.line("ctx context.Context");
        body.line(format!("ApiService *{svc_type}"));
        for p in &params {
            let base = self.go_base_type(&p.ty, api_enums);
            let is_path =
                matches!(p.slot, GoSlot::Param(raw) if raw.location == ParamLocation::Path);
            if is_path || is_go_nilable(&p.ty.kind) {
                body.line(format!("{} {base}", p.field));
            } else {
                body.line(format!("{} *{base}", p.field));
            }
        }
        body.dedent();
        body.line("}");
        body.blank();

        // Fluent setters for non-path parameters
        for p in &params {
            if matches!(p.slot, GoSlot::Param(raw) if raw.location == ParamLocation::Path) {
                continue;
            }
            let base = self.go_base_type(&p.ty, api_enums);
            body.line(format!(
                "func (r {req_struct}) {}({} {base}) {req_struct} {{",
                p.setter, p.field
            ));
            body.indent();
            if is_go_nilable(&p.ty.kind) {
                body.line(format!("r.{} = {}", p.field, p.field));
            } else {
                body.line(format!("r.{} = &{}", p.field, p.field));
            }
            body.line("return r");
            body.dedent();
            body.line("}");
            body.blank();
        }

        // Execute wrapper
        body.line(format!("func (r {req_struct}) Execute() {ret_sig} {{"));
        body.indent();
        body.line(format!("return r.ApiService.{method}Execute(r)"));
        body.dedent();
        body.line("}");
        body.blank();

        // Entrypoint: Service.<Method>(ctx, pathParams...)
        let mut entry_sig = vec!["ctx context.Context".to_string()];
        let mut path_inits = Vec::new();
        for p in &params {
            if matches!(p.slot, GoSlot::Param(raw) if raw.location == ParamLocation::Path) {
                let base = self.go_base_type(&p.ty, api_enums);
                entry_sig.push(format!("{} {base}", p.field));
                path_inits.push(p.field.clone());
            }
        }
        if let Some(summary) = op.summary.as_deref().or(op.description.as_deref()) {
            body.line(format!("// {method} {}", comment_text(summary)));
        }
        body.line(format!(
            "func (a *{svc_type}) {method}({}) {req_struct} {{",
            entry_sig.join(", ")
        ));
        body.indent();
        body.line(format!("return {req_struct}{{"));
        body.indent();
        body.line("ApiService: a,");
        body.line("ctx: ctx,");
        for f in path_inits {
            body.line(format!("{f}: {f},"));
        }
        body.dedent();
        body.line("}");
        body.dedent();
        body.line("}");
        body.blank();

        // Execute implementation
        body.line(format!(
            "func (a *{svc_type}) {method}Execute(r {req_struct}) {ret_sig} {{"
        ));
        body.indent();
        if let Some(ref rty) = zero_ret {
            body.line(format!("var localVarReturnValue {rty}"));
        }
        let err_ret = |resp: &str, err: &str| -> String {
            if zero_ret.is_some() {
                format!("return localVarReturnValue, {resp}, {err}")
            } else {
                format!("return {resp}, {err}")
            }
        };

        body.line(format!("localVarHTTPMethod := {}", dq_string(&op.method)));
        body.line(format!(
            "localVarPath := strings.TrimRight(a.client.cfg.ServerURL(0), \"/\") + {}",
            dq_string(&op.path)
        ));
        for p in &params {
            if let GoSlot::Param(raw) = p.slot {
                if raw.location == ParamLocation::Path {
                    body.line(format!(
                        "localVarPath = strings.Replace(localVarPath, {}, url.PathEscape(parameterValueToString(r.{})), -1)",
                        dq_string(&format!("{{{}}}", raw.name)),
                        p.field
                    ));
                }
            }
        }
        body.blank();
        body.line("localVarHeaderParams := make(map[string]string)");
        body.line("localVarQueryParams := url.Values{}");
        body.line("localVarFormParams := url.Values{}");
        body.line("var formFiles []formFile");
        body.line("var localVarPostBody interface{}");
        body.blank();

        // Required non-path validation
        for p in &params {
            if !p.required {
                continue;
            }
            if matches!(p.slot, GoSlot::Param(raw) if raw.location == ParamLocation::Path) {
                continue;
            }
            body.line(format!("if IsNil(r.{}) {{", p.field));
            body.indent();
            body.line(err_ret(
                "nil",
                &format!(
                    "fmt.Errorf({} + \" is required and must be specified\")",
                    dq_string(&p.field)
                ),
            ));
            body.dedent();
            body.line("}");
        }

        // Query / Header / Cookie params
        let mut cookies = Vec::new();
        for p in &params {
            let GoSlot::Param(raw) = p.slot else { continue };
            match raw.location {
                ParamLocation::Query => {
                    let coll = if matches!(p.ty.kind, TypeKind::Array(_)) {
                        raw.collection_format()
                    } else {
                        "multi"
                    };
                    body.line(format!("if !IsNil(r.{}) {{", p.field));
                    body.indent();
                    body.line(format!(
                        "parameterAddToHeaderOrQuery(localVarQueryParams, {}, r.{}, {})",
                        dq_string(&raw.name),
                        p.field,
                        dq_string(coll)
                    ));
                    body.dedent();
                    body.line("}");
                }
                ParamLocation::Header => {
                    body.line(format!("if !IsNil(r.{}) {{", p.field));
                    body.indent();
                    body.line(format!(
                        "localVarHeaderParams[{}] = parameterValueToString(r.{})",
                        dq_string(&raw.name),
                        p.field
                    ));
                    body.dedent();
                    body.line("}");
                }
                ParamLocation::Cookie => {
                    cookies.push((raw.name.clone(), p.field.clone()));
                }
                ParamLocation::Path => {}
            }
        }
        if !cookies.is_empty() {
            body.line("var cookieParts []string");
            for (raw_name, field) in cookies {
                body.line(format!("if !IsNil(r.{field}) {{"));
                body.indent();
                body.line(format!(
                    "cookieParts = append(cookieParts, {} + \"=\" + url.QueryEscape(parameterValueToString(r.{field})))",
                    dq_string(&raw_name)
                ));
                body.dedent();
                body.line("}");
            }
            body.line("if len(cookieParts) > 0 {");
            body.indent();
            body.line("localVarHeaderParams[\"Cookie\"] = strings.Join(cookieParts, \"; \")");
            body.dedent();
            body.line("}");
        }

        // Request body
        if let Some(b) = &op.body {
            body.line(format!(
                "localVarHeaderParams[\"Content-Type\"] = {}",
                dq_string(&b.content_type)
            ));
            match b.kind {
                BodyKind::Multipart | BodyKind::FormUrlEncoded => {
                    for p in &params {
                        let GoSlot::Form(f) = p.slot else { continue };
                        body.line(format!("if !IsNil(r.{}) {{", p.field));
                        body.indent();
                        if f.is_file {
                            match &p.ty.kind {
                                TypeKind::Array(_) => {
                                    body.line(format!(
                                        "for _, fileBytes := range r.{} {{",
                                        p.field
                                    ));
                                    body.indent();
                                    body.line(format!(
                                        "formFiles = append(formFiles, formFile{{formFileName: {}, fileName: {}, fileBytes: fileBytes}})",
                                        dq_string(&f.name),
                                        dq_string(&f.name)
                                    ));
                                    body.dedent();
                                    body.line("}");
                                }
                                _ => {
                                    body.line(format!(
                                        "formFiles = append(formFiles, formFile{{formFileName: {}, fileName: {}, fileBytes: r.{}}})",
                                        dq_string(&f.name),
                                        dq_string(&f.name),
                                        p.field
                                    ));
                                }
                            }
                        } else {
                            body.line(format!(
                                "parameterAddToHeaderOrQuery(localVarFormParams, {}, r.{}, \"multi\")",
                                dq_string(&f.name),
                                p.field
                            ));
                        }
                        body.dedent();
                        body.line("}");
                    }
                }
                BodyKind::Json | BodyKind::Binary | BodyKind::Text => {
                    if let Some(p) = params.iter().find(|p| matches!(p.slot, GoSlot::Body)) {
                        body.line(format!("if !IsNil(r.{}) {{", p.field));
                        body.indent();
                        body.line(format!("localVarPostBody = r.{}", p.field));
                        body.dedent();
                        body.line("}");
                    }
                }
            }
        }

        // Security schemes
        for scheme_name in &op.security {
            let Some(scheme) = self.ir.security_schemes.get(scheme_name) else {
                continue;
            };
            match scheme {
                SecurityScheme::Bearer { .. }
                | SecurityScheme::OAuth2
                | SecurityScheme::OpenIdConnect => {
                    body.line("applyBearerAuth(r.ctx, localVarHeaderParams)");
                }
                SecurityScheme::Basic => {
                    body.line("applyBasicAuth(r.ctx, localVarHeaderParams)");
                }
                SecurityScheme::ApiKey { name, location } => {
                    body.line(format!(
                        "applyAPIKey(r.ctx, {}, {}, {}, localVarHeaderParams, localVarQueryParams)",
                        dq_string(scheme_name),
                        dq_string(name),
                        dq_string(location.as_str())
                    ));
                }
            }
        }

        body.line("req, err := a.client.prepareRequest(r.ctx, localVarPath, localVarHTTPMethod, localVarPostBody, localVarHeaderParams, localVarQueryParams, localVarFormParams, formFiles)");
        body.line("if err != nil {");
        body.indent();
        body.line(err_ret("nil", "err"));
        body.dedent();
        body.line("}");
        body.line("localVarHTTPResponse, err := a.client.callAPI(req)");
        body.line("if err != nil || localVarHTTPResponse == nil {");
        body.indent();
        body.line(err_ret("localVarHTTPResponse", "err"));
        body.dedent();
        body.line("}");
        body.line("localVarBody, err := io.ReadAll(localVarHTTPResponse.Body)");
        body.line("localVarHTTPResponse.Body.Close()");
        body.line("localVarHTTPResponse.Body = io.NopCloser(bytes.NewBuffer(localVarBody))");
        body.line("if err != nil {");
        body.indent();
        body.line(err_ret("localVarHTTPResponse", "err"));
        body.dedent();
        body.line("}");
        body.line("if localVarHTTPResponse.StatusCode >= 300 {");
        body.indent();
        body.line("newErr := &GenericOpenAPIError{");
        body.indent();
        body.line("body:       localVarBody,");
        body.line("error:      localVarHTTPResponse.Status,");
        body.line("statusCode: localVarHTTPResponse.StatusCode,");
        body.dedent();
        body.line("}");
        let typed_errors: Vec<(&str, String)> = op
            .errors
            .iter()
            .filter_map(|e| {
                e.ty.as_ref()
                    .map(|t| (e.status.as_str(), self.go_base_type(t, api_enums)))
            })
            .collect();
        if !typed_errors.is_empty() {
            let mut numeric = Vec::new();
            let mut default_ty: Option<String> = None;
            for (st, ty) in typed_errors {
                if st == "default" {
                    default_ty = Some(ty);
                } else if let Ok(code) = st.parse::<u16>() {
                    numeric.push((code, ty));
                }
            }
            if !numeric.is_empty() || default_ty.is_some() {
                body.line("switch localVarHTTPResponse.StatusCode {");
                for (code, ty) in numeric {
                    body.line(format!("case {code}:"));
                    body.indent();
                    body.line(format!("var v {ty}"));
                    body.line("if err := a.client.decode(&v, localVarBody, localVarHTTPResponse.Header.Get(\"Content-Type\")); err == nil {");
                    body.indent();
                    body.line("newErr.model = v");
                    body.dedent();
                    body.line("}");
                    body.dedent();
                }
                if let Some(ty) = default_ty {
                    body.line("default:");
                    body.indent();
                    body.line(format!("var v {ty}"));
                    body.line("if err := a.client.decode(&v, localVarBody, localVarHTTPResponse.Header.Get(\"Content-Type\")); err == nil {");
                    body.indent();
                    body.line("newErr.model = v");
                    body.dedent();
                    body.line("}");
                    body.dedent();
                }
                body.line("}");
            }
        }
        body.line(err_ret("localVarHTTPResponse", "newErr"));
        body.dedent();
        body.line("}");

        if zero_ret.is_some() {
            body.line("if err := a.client.decode(&localVarReturnValue, localVarBody, localVarHTTPResponse.Header.Get(\"Content-Type\")); err != nil {");
            body.indent();
            body.line("newErr := &GenericOpenAPIError{");
            body.indent();
            body.line("body:  localVarBody,");
            body.line("error: err.Error(),");
            body.dedent();
            body.line("}");
            body.line(err_ret("localVarHTTPResponse", "newErr"));
            body.dedent();
            body.line("}");
            body.line("return localVarReturnValue, localVarHTTPResponse, nil");
        } else {
            body.line("return localVarHTTPResponse, nil");
        }
        body.dedent();
        body.line("}");
        body.blank();
    }

    fn readme(&self, api_meta: &BTreeMap<String, (String, String, String)>) -> String {
        let mut s = format!(
            "# {} — Go client\n\nGenerated by [openapi-generator-rs](https://github.com/louismarie/openapi-generator-rs) from OpenAPI document version `{}`.\n\n",
            self.ir.title, self.ir.version
        );
        s.push_str(&format!(
            "```go\ncfg := {}.NewConfiguration()\nclient := {}.NewAPIClient(cfg)\n",
            self.pkg, self.pkg
        ));
        if let Some((field, _, _)) = api_meta.values().next() {
            s.push_str(&format!("_ = client.{field}\n"));
        }
        s.push_str("```\n\n## Models\n\n");
        for name in self.names.values() {
            s.push_str(&format!("- `{name}`\n"));
        }
        s
    }
}

fn c_return_true(c: &mut Code) {
    c.indent();
    c.line("return true");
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
            EnumLiteral::Num(n) => n.clone(),
            _ => "0".to_string(),
        },
        EnumBase::Boolean => match v {
            EnumLiteral::Bool(b) => b.to_string(),
            _ => "false".to_string(),
        },
    }
}

/// Find any model that participates in a required, non-nullable direct value-type cycle
/// so Go struct emission can break the cycle with a pointer (`*Model`).
fn detect_required_cycles(ir: &Ir) -> BTreeSet<String> {
    let mut adj: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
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
                            edges.push(target.as_str());
                        }
                    }
                }
            }
            adj.insert(name.as_str(), edges);
        }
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

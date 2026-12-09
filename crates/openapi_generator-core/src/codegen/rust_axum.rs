//! `rust-axum` server stub generator: typed Axum-compatible Rust server crate (`src/models/`,
//! `src/apis/` trait per tag + typed response enums, `src/router.rs` wiring path/query/header/
//! cookie/JSON/form extractors, `src/server.rs` zero-dependency HTTP/1.1 Axum-compatible runtime,
//! `#![forbid(unsafe_code)]`, zero warnings under `RUSTFLAGS="-D warnings"`).

use super::rust_client::{
    api_mod_name, api_struct_name, method_name, rs_field_name, rs_mod_name, sanitize_semver, Rs,
};
use super::Code;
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

pub fn generate(ir: &Ir, opts: &GeneratorOptions) -> Result<GeneratedSdk> {
    let pkg = package_name(opts);
    let enable_axum_dep = matches!(
        opts.get("library")
            .or_else(|| opts.get("axum"))
            .map(|s| s.trim().to_ascii_lowercase())
            .as_deref(),
        Some("axum") | Some("true")
    );
    let rs = Rs::new(ir, &pkg, false);
    let mut files = BTreeMap::new();

    files.insert(
        "Cargo.toml".to_string(),
        cargo_toml(ir, &pkg, enable_axum_dep),
    );

    // Models (shared with `rust` client generator for identical wire representations)
    let mut models_mod = Code::new("    ");
    rs.doc_header(&mut models_mod);
    let mut used_model_mods = BTreeSet::new();
    used_model_mods.insert("mod".to_string());
    let mut model_mod_names: BTreeMap<String, String> = BTreeMap::new();
    for ir_name in ir.models.keys() {
        let sym = rs.model_name(ir_name);
        let mname = dedupe(&rs_mod_name(&sym), &mut used_model_mods);
        model_mod_names.insert(ir_name.clone(), mname);
    }

    for (ir_name, model) in &ir.models {
        let sym = rs.model_name(ir_name);
        let mname = model_mod_names
            .get(ir_name)
            .cloned()
            .unwrap_or_else(|| rs_mod_name(&sym));
        let content = rs.model_file(&sym, model);
        files.insert(format!("src/models/{mname}.rs"), content);
        models_mod.line(format!("pub mod {mname};"));
        models_mod.line(format!("pub use self::{mname}::{sym};"));
        for (owner, rs_ename, _) in rs.enum_owner.values() {
            if owner == ir_name {
                models_mod.line(format!("pub use self::{mname}::{rs_ename};"));
            }
        }
    }
    files.insert("src/models/mod.rs".to_string(), models_mod.finish());

    // Server runtime + Axum-style extractors & Router
    files.insert("src/server.rs".to_string(), server_runtime_file(&rs));

    // APIs (one trait per tag + typed request param structs + typed response enums)
    let groups = ir.operations_by_tag();
    let mut used_api_mods = BTreeSet::new();
    used_api_mods.insert("mod".to_string());
    let mut used_api_traits: BTreeSet<String> = rs.names.values().cloned().collect();
    let mut api_meta: BTreeMap<String, (String, String)> = BTreeMap::new();
    for tag in groups.keys() {
        let trait_name = dedupe(&api_struct_name(tag), &mut used_api_traits);
        let mod_name = dedupe(&api_mod_name(tag), &mut used_api_mods);
        api_meta.insert(tag.clone(), (trait_name, mod_name));
    }
    let api_enum_owner = rs.api_enum_owners(&groups, &api_meta);

    let mut apis_mod = Code::new("    ");
    rs.doc_header(&mut apis_mod);

    let mut operations = BTreeMap::new();
    let mut tag_plans: Vec<TagRouterPlan> = Vec::new();

    for (tag, ops) in &groups {
        let (trait_name, mod_name) = api_meta
            .get(tag)
            .cloned()
            .unwrap_or_else(|| ("DefaultApi".to_string(), "default_api".to_string()));
        let (content, methods, plan) =
            emit_api_trait_file(&rs, &trait_name, &mod_name, ops, &api_enum_owner);
        for (op_id, mname) in methods {
            operations.insert(op_id, mname);
        }
        files.insert(format!("src/apis/{mod_name}.rs"), content);
        apis_mod.line(format!("pub mod {mod_name};"));
        apis_mod.line(format!("pub use self::{mod_name}::{trait_name};"));
        tag_plans.push(plan);
    }
    files.insert("src/apis/mod.rs".to_string(), apis_mod.finish());

    // Router wiring all tag traits and extractors
    files.insert(
        "src/router.rs".to_string(),
        emit_router_file(&rs, &tag_plans, &api_enum_owner),
    );

    // src/lib.rs
    let mut lib = Code::new("    ");
    lib.line("#![forbid(unsafe_code)]");
    lib.line("#![allow(unused_imports, dead_code, unused_variables, unused_mut, non_camel_case_types, clippy::all)]");
    lib.blank();
    rs.doc_header(&mut lib);
    lib.line("pub mod apis;");
    lib.line("pub mod models;");
    lib.line("pub mod router;");
    lib.line("pub mod server;");
    lib.blank();
    lib.line("pub use self::server::{HeaderMap, IntoResponse, Json, Method, Path, Query, Request, Response, Router, ServerError, StatusCode};");
    files.insert("src/lib.rs".to_string(), lib.finish());

    files.insert("README.md".to_string(), readme_file(ir, &pkg, &api_meta));

    Ok(GeneratedSdk {
        target: "rust-axum".to_string(),
        files,
        models: rs.names.clone(),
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
    if starts_with_digit(&name) || RUST_KEYWORDS.contains(&name.as_str()) {
        name = format!("pkg_{name}");
    }
    name
}

fn cargo_toml(ir: &Ir, pkg: &str, enable_axum_dep: bool) -> String {
    let ver = sanitize_semver(&ir.version);
    if enable_axum_dep {
        format!(
            "[package]\nname = {}\nversion = {}\nedition = \"2021\"\ndescription = {}\n\n[features]\ndefault = [\"axum-runtime\"]\naxum-runtime = [\"dep:axum\", \"dep:tokio\"]\n\n[dependencies]\nserde = {{ version = \"1\", features = [\"derive\"] }}\nserde_json = \"1\"\naxum = {{ version = \"0.8\", optional = true }}\ntokio = {{ version = \"1\", features = [\"rt-multi-thread\", \"macros\", \"net\"], optional = true }}\n",
            dq_string(pkg),
            dq_string(&ver),
            dq_string(&ir.title),
        )
    } else {
        format!(
            "[package]\nname = {}\nversion = {}\nedition = \"2021\"\ndescription = {}\n\n[features]\ndefault = []\naxum-runtime = []\n\n[dependencies]\nserde = {{ version = \"1\", features = [\"derive\"] }}\nserde_json = \"1\"\n# Optional: enable external axum + tokio dependencies by generating with `-p library=axum`\n",
            dq_string(pkg),
            dq_string(&ver),
            dq_string(&ir.title),
        )
    }
}

struct ParamFieldPlan {
    wire_name: String,
    field_name: String,
    ty: TypeRef,
    is_opt: bool,
    required: bool,
    delimiter: Option<&'static str>,
}

struct OpRoutePlan {
    method: String,
    path: String,
    fn_name: String,
    path_struct: Option<(String, Vec<ParamFieldPlan>)>,
    query_struct: Option<(String, Vec<ParamFieldPlan>)>,
    header_struct: Option<(String, Vec<ParamFieldPlan>)>,
    cookie_struct: Option<(String, Vec<ParamFieldPlan>)>,
    body_plan: Option<BodyPlan>,
}

enum BodyPlan {
    Json {
        ty_str: String,
        required: bool,
    },
    Binary {
        required: bool,
    },
    Text {
        required: bool,
    },
    Form {
        struct_name: String,
        is_multipart: bool,
        fields: Vec<FormFieldPlan>,
    },
}

struct FormFieldPlan {
    wire_name: String,
    field_name: String,
    ty: TypeRef,
    is_opt: bool,
    is_file: bool,
    required: bool,
}

struct TagRouterPlan {
    trait_name: String,
    mod_name: String,
    router_fn: String,
    ops: Vec<OpRoutePlan>,
}

fn param_field_rs_type(
    rs: &Rs<'_>,
    ty: &TypeRef,
    required: bool,
    api_enums: &BTreeMap<String, (String, String, InlineEnum)>,
) -> (String, bool) {
    let base = rs.rs_base_type(ty, api_enums, false);
    let is_opt = (!required || ty.nullable) && !matches!(ty.kind, TypeKind::Any);
    if is_opt {
        (format!("Option<{base}>"), true)
    } else {
        (base, false)
    }
}

fn response_variant_name(status: &str, used: &mut BTreeSet<String>) -> String {
    let base = if status.eq_ignore_ascii_case("default") {
        "Default".to_string()
    } else if status.chars().all(|c| c.is_ascii_digit()) {
        format!("Status{status}")
    } else {
        let p = pascal_case(status);
        if p.is_empty() {
            "StatusOther".to_string()
        } else {
            format!("Status{p}")
        }
    };
    dedupe(&base, used)
}

fn status_code_number(status: &str, is_success: bool) -> u16 {
    if let Ok(code) = status.parse::<u16>() {
        return code;
    }
    let upper = status.to_ascii_uppercase();
    if upper.starts_with('2') {
        200
    } else if upper.starts_with('3') {
        302
    } else if upper.starts_with('4') {
        400
    } else if upper.starts_with('5') {
        500
    } else if is_success {
        200
    } else {
        500
    }
}

struct TraitMethodSig {
    fn_name: String,
    summary: Option<String>,
    route_doc: String,
    args: Vec<String>,
    resp_enum: String,
}

fn emit_api_trait_file(
    rs: &Rs<'_>,
    trait_name: &str,
    mod_name: &str,
    ops: &[&Operation],
    api_enums: &BTreeMap<String, (String, String, InlineEnum)>,
) -> (String, Vec<(String, String)>, TagRouterPlan) {
    let mut c = Code::new("    ");
    rs.doc_header(&mut c);

    // Emit inline enums owned by this API module
    for (owner_mod, rs_ename, e) in api_enums.values() {
        if owner_mod == mod_name {
            rs.emit_enum_decl(&mut c, rs_ename, &e.values, None);
        }
    }

    let mut used_types: BTreeSet<String> = BTreeSet::new();
    used_types.insert(trait_name.to_string());
    for (owner_mod, rs_ename, _) in api_enums.values() {
        if owner_mod == mod_name {
            used_types.insert(rs_ename.clone());
        }
    }

    let mut used_methods = BTreeSet::new();
    let mut method_map = Vec::new();
    let mut route_plans = Vec::new();
    let mut trait_sigs: Vec<TraitMethodSig> = Vec::new();

    for op in ops {
        let fn_name = dedupe(&method_name(&op.operation_id), &mut used_methods);
        method_map.push((op.operation_id.clone(), fn_name.clone()));
        let op_pascal = pascal_case(&fn_name);

        // Build typed param structs per location
        let build_param_struct =
            |loc: ParamLocation, suffix: &str, used_t: &mut BTreeSet<String>, code: &mut Code| {
                let matching: Vec<&Parameter> =
                    op.params.iter().filter(|p| p.location == loc).collect();
                if matching.is_empty() {
                    return None;
                }
                let sname = dedupe(&format!("{op_pascal}{suffix}"), used_t);
                let mut used_f = BTreeSet::new();
                let mut fields = Vec::new();
                code.line("#[derive(Debug, Clone, PartialEq)]");
                code.line(format!("pub struct {sname} {{"));
                code.indent();
                for p in matching {
                    let fname = dedupe(&rs_field_name(&p.name), &mut used_f);
                    let (fty, is_opt) = param_field_rs_type(rs, &p.ty, p.required, api_enums);
                    if let Some(d) = &p.description {
                        code.line(format!("/// {}", comment_text(d)));
                    }
                    code.line(format!("pub {fname}: {fty},"));
                    fields.push(ParamFieldPlan {
                        wire_name: p.name.clone(),
                        field_name: fname,
                        ty: p.ty.clone(),
                        is_opt,
                        required: p.required,
                        delimiter: p.delimiter(),
                    });
                }
                code.dedent();
                code.line("}");
                code.blank();
                Some((sname, fields))
            };

        let path_struct =
            build_param_struct(ParamLocation::Path, "PathParams", &mut used_types, &mut c);
        let query_struct =
            build_param_struct(ParamLocation::Query, "QueryParams", &mut used_types, &mut c);
        let header_struct = build_param_struct(
            ParamLocation::Header,
            "HeaderParams",
            &mut used_types,
            &mut c,
        );
        let cookie_struct = build_param_struct(
            ParamLocation::Cookie,
            "CookieParams",
            &mut used_types,
            &mut c,
        );

        let body_plan = if let Some(rb) = &op.body {
            match rb.kind {
                BodyKind::Json => {
                    let inner = rb
                        .ty
                        .as_ref()
                        .map(|t| rs.rs_base_type(t, api_enums, false))
                        .unwrap_or_else(|| "serde_json::Value".to_string());
                    let ty_str = if rb.required {
                        inner
                    } else {
                        format!("Option<{inner}>")
                    };
                    Some(BodyPlan::Json {
                        ty_str,
                        required: rb.required,
                    })
                }
                BodyKind::Binary => Some(BodyPlan::Binary {
                    required: rb.required,
                }),
                BodyKind::Text => Some(BodyPlan::Text {
                    required: rb.required,
                }),
                BodyKind::Multipart | BodyKind::FormUrlEncoded => {
                    let sname = dedupe(&format!("{op_pascal}Form"), &mut used_types);
                    let mut used_f = BTreeSet::new();
                    let mut fields = Vec::new();
                    c.line("#[derive(Debug, Clone, PartialEq)]");
                    c.line(format!("pub struct {sname} {{"));
                    c.indent();
                    for ff in &rb.form_fields {
                        let fname = dedupe(&rs_field_name(&ff.name), &mut used_f);
                        let (fty, is_opt) = param_field_rs_type(rs, &ff.ty, ff.required, api_enums);
                        if let Some(d) = &ff.description {
                            c.line(format!("/// {}", comment_text(d)));
                        }
                        c.line(format!("pub {fname}: {fty},"));
                        fields.push(FormFieldPlan {
                            wire_name: ff.name.clone(),
                            field_name: fname,
                            ty: ff.ty.clone(),
                            is_opt,
                            is_file: ff.is_file,
                            required: ff.required,
                        });
                    }
                    c.dedent();
                    c.line("}");
                    c.blank();
                    Some(BodyPlan::Form {
                        struct_name: sname,
                        is_multipart: rb.kind == BodyKind::Multipart,
                        fields,
                    })
                }
            }
        } else {
            None
        };

        // Typed response enum
        let resp_enum = dedupe(&format!("{op_pascal}Response"), &mut used_types);
        let mut all_resps: Vec<(&ResponseInfo, bool)> = Vec::new();
        if let Some(succ) = &op.success {
            all_resps.push((succ, true));
        }
        for err in &op.errors {
            all_resps.push((err, false));
        }

        let mut used_variants = BTreeSet::new();
        struct RespVariant {
            vname: String,
            status_code: u16,
            kind: ResponseKind,
            content_type: Option<String>,
            payload_ty: Option<String>,
            description: Option<String>,
        }
        let mut resp_variants = Vec::new();
        for (r, is_succ) in all_resps {
            let vname = response_variant_name(&r.status, &mut used_variants);
            let status_code = status_code_number(&r.status, is_succ);
            let payload_ty = match r.kind {
                ResponseKind::Empty => None,
                ResponseKind::Binary => Some("Vec<u8>".to_string()),
                ResponseKind::Text => Some("String".to_string()),
                ResponseKind::Json => Some(
                    r.ty.as_ref()
                        .map(|t| rs.rs_elem_type(t, api_enums))
                        .unwrap_or_else(|| "serde_json::Value".to_string()),
                ),
            };
            resp_variants.push(RespVariant {
                vname,
                status_code,
                kind: r.kind,
                content_type: r.content_type.clone(),
                payload_ty,
                description: r.description.clone(),
            });
        }
        if resp_variants.is_empty() {
            resp_variants.push(RespVariant {
                vname: "Status200".to_string(),
                status_code: 200,
                kind: ResponseKind::Empty,
                content_type: None,
                payload_ty: None,
                description: Some("OK".to_string()),
            });
        }

        c.line("#[derive(Debug, Clone)]");
        c.line(format!("pub enum {resp_enum} {{"));
        c.indent();
        for v in &resp_variants {
            if let Some(d) = &v.description {
                c.line(format!("/// {}", comment_text(d)));
            }
            if let Some(pty) = &v.payload_ty {
                c.line(format!("{}({pty}),", v.vname));
            } else {
                c.line(format!("{},", v.vname));
            }
        }
        c.dedent();
        c.line("}");
        c.blank();

        c.line(format!(
            "impl crate::server::IntoResponse for {resp_enum} {{"
        ));
        c.indent();
        c.line("fn into_response(self) -> crate::server::Response {");
        c.indent();
        c.line("match self {");
        c.indent();
        for v in &resp_variants {
            match (&v.payload_ty, v.kind) {
                (None, _) => {
                    c.line(format!(
                        "Self::{} => crate::server::Response::empty(crate::server::StatusCode::from_u16({})),",
                        v.vname, v.status_code
                    ));
                }
                (Some(_), ResponseKind::Json) => {
                    let ct = v.content_type.as_deref().unwrap_or("application/json");
                    c.line(format!(
                        "Self::{}(body) => crate::server::Response::json_with_content_type(crate::server::StatusCode::from_u16({}), &body, {}),",
                        v.vname,
                        v.status_code,
                        dq_string(ct)
                    ));
                }
                (Some(_), ResponseKind::Text) => {
                    let ct = v
                        .content_type
                        .as_deref()
                        .unwrap_or("text/plain; charset=utf-8");
                    c.line(format!(
                        "Self::{}(body) => crate::server::Response::text_with_content_type(crate::server::StatusCode::from_u16({}), body, {}),",
                        v.vname,
                        v.status_code,
                        dq_string(ct)
                    ));
                }
                (Some(_), ResponseKind::Binary) => {
                    let ct = v
                        .content_type
                        .as_deref()
                        .unwrap_or("application/octet-stream");
                    c.line(format!(
                        "Self::{}(body) => crate::server::Response::bytes(crate::server::StatusCode::from_u16({}), body, {}),",
                        v.vname,
                        v.status_code,
                        dq_string(ct)
                    ));
                }
                (Some(_), ResponseKind::Empty) => {
                    c.line(format!(
                        "Self::{}(_) => crate::server::Response::empty(crate::server::StatusCode::from_u16({})),",
                        v.vname, v.status_code
                    ));
                }
            }
        }
        c.dedent();
        c.line("}");
        c.dedent();
        c.line("}");
        c.dedent();
        c.line("}");
        c.blank();

        // Build trait method signature args
        let mut args = vec!["&self".to_string()];
        if let Some((ref sname, _)) = path_struct {
            args.push(format!("path: crate::server::Path<{sname}>"));
        }
        if let Some((ref sname, _)) = query_struct {
            args.push(format!("query: crate::server::Query<{sname}>"));
        }
        if let Some((ref sname, _)) = header_struct {
            args.push(format!("headers: {sname}"));
        }
        if let Some((ref sname, _)) = cookie_struct {
            args.push(format!("cookies: {sname}"));
        }
        if let Some(ref bp) = body_plan {
            match bp {
                BodyPlan::Json { ty_str, .. } => {
                    args.push(format!("body: crate::server::Json<{ty_str}>"));
                }
                BodyPlan::Binary { required } => {
                    if *required {
                        args.push("body: Vec<u8>".to_string());
                    } else {
                        args.push("body: Option<Vec<u8>>".to_string());
                    }
                }
                BodyPlan::Text { required } => {
                    if *required {
                        args.push("body: String".to_string());
                    } else {
                        args.push("body: Option<String>".to_string());
                    }
                }
                BodyPlan::Form { struct_name, .. } => {
                    args.push(format!("form: {struct_name}"));
                }
            }
        }

        let summary = op
            .summary
            .as_deref()
            .or(op.description.as_deref())
            .map(comment_text);
        let route_doc = format!("{} {}", op.method, op.path);
        trait_sigs.push(TraitMethodSig {
            fn_name: fn_name.clone(),
            summary,
            route_doc,
            args,
            resp_enum,
        });

        route_plans.push(OpRoutePlan {
            method: op.method.clone(),
            path: op.path.clone(),
            fn_name,
            path_struct,
            query_struct,
            header_struct,
            cookie_struct,
            body_plan,
        });
    }

    // Emit the trait itself
    c.line(format!(
        "/// Server handler trait for `{trait_name}` operations."
    ));
    c.line(format!("pub trait {trait_name}: Send + Sync + 'static {{"));
    c.indent();
    for sig in trait_sigs {
        if let Some(s) = sig.summary {
            c.line(format!("/// {s}"));
        }
        c.line(format!("/// Route: `{}`", sig.route_doc));
        c.line(format!(
            "fn {}({}) -> Result<{}, crate::server::ServerError>;",
            sig.fn_name,
            sig.args.join(", "),
            sig.resp_enum
        ));
        c.blank();
    }
    c.dedent();
    c.line("}");
    c.blank();

    let router_fn = format!("{mod_name}_router");
    let plan = TagRouterPlan {
        trait_name: trait_name.to_string(),
        mod_name: mod_name.to_string(),
        router_fn,
        ops: route_plans,
    };

    (c.finish(), method_map, plan)
}

fn emit_parse_expr(
    rs: &Rs<'_>,
    ty: &TypeRef,
    raw_var: &str,
    label: &str,
    api_enums: &BTreeMap<String, (String, String, InlineEnum)>,
) -> String {
    match &ty.kind {
        TypeKind::String
        | TypeKind::Date
        | TypeKind::DateTime
        | TypeKind::Uuid
        | TypeKind::Decimal => {
            format!("Ok::<String, crate::server::ServerError>({raw_var}.to_string())")
        }
        TypeKind::Integer => {
            format!("crate::server::parse_i32({raw_var}, {})", dq_string(label))
        }
        TypeKind::Long => {
            format!("crate::server::parse_i64({raw_var}, {})", dq_string(label))
        }
        TypeKind::Float => {
            format!("crate::server::parse_f32({raw_var}, {})", dq_string(label))
        }
        TypeKind::Double | TypeKind::Number => {
            format!("crate::server::parse_f64({raw_var}, {})", dq_string(label))
        }
        TypeKind::Boolean => {
            format!("crate::server::parse_bool({raw_var}, {})", dq_string(label))
        }
        TypeKind::Binary => {
            format!("Ok::<Vec<u8>, crate::server::ServerError>({raw_var}.as_bytes().to_vec())")
        }
        TypeKind::Any => {
            format!("Ok::<serde_json::Value, crate::server::ServerError>(serde_json::from_str({raw_var}).unwrap_or_else(|_| serde_json::Value::String({raw_var}.to_string())))")
        }
        TypeKind::FreeFormObject => {
            format!(
                "crate::server::parse_json_str::<std::collections::BTreeMap<String, serde_json::Value>>({raw_var}, {})",
                dq_string(label)
            )
        }
        TypeKind::Tuple(_) => {
            let rust_ty = rs.rs_base_type(ty, api_enums, false);
            format!(
                "crate::server::parse_json_str::<{rust_ty}>({raw_var}, {})",
                dq_string(label)
            )
        }
        TypeKind::Const(lit) => match lit {
            EnumLiteral::Str(_) => {
                format!("Ok::<String, crate::server::ServerError>({raw_var}.to_string())")
            }
            EnumLiteral::Int(_) => {
                format!("crate::server::parse_i64({raw_var}, {})", dq_string(label))
            }
            EnumLiteral::Num(_) => {
                format!("crate::server::parse_f64({raw_var}, {})", dq_string(label))
            }
            EnumLiteral::Bool(_) => {
                format!("crate::server::parse_bool({raw_var}, {})", dq_string(label))
            }
        },
        TypeKind::Map(inner) => {
            let inner_ty = rs.rs_elem_type(inner, api_enums);
            format!(
                "crate::server::parse_json_str::<std::collections::BTreeMap<String, {inner_ty}>>({raw_var}, {})",
                dq_string(label)
            )
        }
        TypeKind::Model(name) => {
            let mty = format!("crate::models::{}", rs.model_name(name));
            if let Some(m) = rs.ir.models.get(name) {
                match &m.kind {
                    ModelKind::Enum(e) => match e.base {
                        EnumBase::String => {
                            return format!(
                                "crate::server::parse_string_enum::<{mty}>({raw_var}, {})",
                                dq_string(label)
                            );
                        }
                        EnumBase::Integer => {
                            return format!(
                                "crate::server::parse_int_enum::<{mty}>({raw_var}, {})",
                                dq_string(label)
                            );
                        }
                        EnumBase::Number | EnumBase::Boolean => {
                            return format!(
                                "crate::server::parse_json_str::<{mty}>({raw_var}, {})",
                                dq_string(label)
                            );
                        }
                    },
                    ModelKind::Object(_) | ModelKind::Union(_) => {}
                }
            }
            format!(
                "crate::server::parse_json_str::<{mty}>({raw_var}, {})",
                dq_string(label)
            )
        }
        TypeKind::Enum(e) => {
            let ety = rs.rs_base_type(ty, api_enums, false);
            match e.values.base {
                EnumBase::String => format!(
                    "crate::server::parse_string_enum::<{ety}>({raw_var}, {})",
                    dq_string(label)
                ),
                EnumBase::Integer => format!(
                    "crate::server::parse_int_enum::<{ety}>({raw_var}, {})",
                    dq_string(label)
                ),
                EnumBase::Number | EnumBase::Boolean => format!(
                    "crate::server::parse_json_str::<{ety}>({raw_var}, {})",
                    dq_string(label)
                ),
            }
        }
        TypeKind::Array(inner) => {
            let elem_ty = rs.rs_elem_type(inner, api_enums);
            format!(
                "crate::server::parse_json_str::<Vec<{elem_ty}>>({raw_var}, {})",
                dq_string(label)
            )
        }
    }
}

fn emit_param_extraction(
    c: &mut Code,
    rs: &Rs<'_>,
    f: &ParamFieldPlan,
    source_kind: &str,
    api_enums: &BTreeMap<String, (String, String, InlineEnum)>,
) {
    let local_var = format!("_f_{}", f.field_name);
    let wname = dq_string(&f.wire_name);

    // Handle array query/header/cookie parameters (explode vs delimited)
    if let TypeKind::Array(inner) = &f.ty.kind {
        let raw_list_expr = match source_kind {
            "query" => match f.delimiter {
                None => format!("crate::server::extract_query_list(&req, {wname}, None)"),
                Some(sep) => format!(
                    "crate::server::extract_query_list(&req, {wname}, Some({}))",
                    dq_string(sep)
                ),
            },
            "header" => format!("crate::server::extract_header_list(&req, {wname})"),
            "cookie" => format!("crate::server::extract_cookie_list(&req, {wname})"),
            _ => format!("crate::server::extract_path_list(&path_vars, {wname})"),
        };
        let inner_parse = emit_parse_expr(rs, inner, "item", &f.wire_name, api_enums);
        let elem_expr = if inner.nullable && !matches!(inner.kind, TypeKind::Any) {
            format!("if item.is_empty() {{ None }} else {{ Some({inner_parse}?) }}")
        } else {
            format!("{inner_parse}?")
        };
        if f.is_opt {
            c.line(format!("let {local_var} = {{"));
            c.indent();
            c.line(format!("let raw_items = {raw_list_expr};"));
            c.line("if raw_items.is_empty() {");
            c.indent();
            c.line("None");
            c.dedent();
            c.line("} else {");
            c.indent();
            c.line("let mut parsed = Vec::with_capacity(raw_items.len());");
            c.line("for item in raw_items {");
            c.indent();
            c.line(format!("parsed.push({elem_expr});"));
            c.dedent();
            c.line("}");
            c.line("Some(parsed)");
            c.dedent();
            c.line("}");
            c.dedent();
            c.line("};");
        } else {
            c.line(format!("let {local_var} = {{"));
            c.indent();
            c.line(format!("let raw_items = {raw_list_expr};"));
            if f.required {
                c.line(format!(
                    "if raw_items.is_empty() {{ return Err(crate::server::ServerError::bad_request(format!(\"missing required parameter `{{}}`\", {wname}))); }}"
                ));
            }
            c.line("let mut parsed = Vec::with_capacity(raw_items.len());");
            c.line("for item in raw_items {");
            c.indent();
            c.line(format!("parsed.push({elem_expr});"));
            c.dedent();
            c.line("}");
            c.line("parsed");
            c.dedent();
            c.line("};");
        }
        return;
    }

    let lookup_expr = match source_kind {
        "path" => format!("path_vars.get({wname}).map(String::as_str)"),
        "query" => format!("crate::server::extract_query_one(&req, {wname})"),
        "header" => format!("req.headers.get({wname})"),
        "cookie" => format!("crate::server::extract_cookie(&req, {wname})"),
        _ => "None".to_string(),
    };
    let parse_expr = emit_parse_expr(rs, &f.ty, "raw", &f.wire_name, api_enums);

    if f.is_opt {
        c.line(format!("let {local_var} = match {lookup_expr} {{"));
        c.indent();
        c.line(format!("Some(raw) => Some({parse_expr}?),"));
        c.line("None => None,");
        c.dedent();
        c.line("};");
    } else if matches!(f.ty.kind, TypeKind::Any) && !f.required {
        c.line(format!("let {local_var} = match {lookup_expr} {{"));
        c.indent();
        c.line(format!("Some(raw) => {parse_expr}?,"));
        c.line("None => serde_json::Value::Null,");
        c.dedent();
        c.line("};");
    } else {
        c.line(format!("let {local_var} = match {lookup_expr} {{"));
        c.indent();
        c.line(format!("Some(raw) => {parse_expr}?,"));
        c.line(format!(
            "None => return Err(crate::server::ServerError::bad_request(format!(\"missing required parameter `{{}}`\", {wname}))),"
        ));
        c.dedent();
        c.line("};");
    }
}

fn emit_router_file(
    rs: &Rs<'_>,
    tag_plans: &[TagRouterPlan],
    api_enums: &BTreeMap<String, (String, String, InlineEnum)>,
) -> String {
    let mut c = Code::new("    ");
    rs.doc_header(&mut c);
    c.line("use crate::server::{IntoResponse, Method, Request, Response, Router, ServerError};");
    c.line("use std::collections::BTreeMap;");
    c.line("use std::sync::Arc;");
    c.blank();

    // Per-tag router builders
    for plan in tag_plans {
        let trait_path = format!("crate::apis::{}::{}", plan.mod_name, plan.trait_name);
        c.line(format!(
            "/// Build an Axum-compatible router for `{}`.",
            plan.trait_name
        ));
        c.line(format!(
            "pub fn {}<T: {trait_path}>(service: Arc<T>) -> Router {{",
            plan.router_fn
        ));
        c.indent();
        c.line("let mut router = Router::new();");
        for op in &plan.ops {
            c.line("{");
            c.indent();
            c.line("let svc = Arc::clone(&service);");
            let method_expr = match op.method.as_str() {
                "GET" => "Method::GET",
                "POST" => "Method::POST",
                "PUT" => "Method::PUT",
                "PATCH" => "Method::PATCH",
                "DELETE" => "Method::DELETE",
                "OPTIONS" => "Method::OPTIONS",
                "HEAD" => "Method::HEAD",
                "TRACE" => "Method::TRACE",
                _ => "Method::GET",
            };
            c.line(format!(
                "router = router.route({method_expr}, {}, move |req: Request, path_vars: BTreeMap<String, String>| {{",
                dq_string(&op.path)
            ));
            c.indent();
            c.line("let res: Result<Response, ServerError> = (|| {");
            c.indent();

            let mut call_args = Vec::new();
            let mod_prefix = format!("crate::apis::{}", plan.mod_name);

            if let Some((ref sname, ref fields)) = op.path_struct {
                for f in fields {
                    emit_param_extraction(&mut c, rs, f, "path", api_enums);
                }
                let finits: Vec<String> = fields
                    .iter()
                    .map(|f| format!("{}: _f_{}", f.field_name, f.field_name))
                    .collect();
                c.line(format!(
                    "let path_params = crate::server::Path({mod_prefix}::{sname} {{ {} }});",
                    finits.join(", ")
                ));
                call_args.push("path_params".to_string());
            }

            if let Some((ref sname, ref fields)) = op.query_struct {
                for f in fields {
                    emit_param_extraction(&mut c, rs, f, "query", api_enums);
                }
                let finits: Vec<String> = fields
                    .iter()
                    .map(|f| format!("{}: _f_{}", f.field_name, f.field_name))
                    .collect();
                c.line(format!(
                    "let query_params = crate::server::Query({mod_prefix}::{sname} {{ {} }});",
                    finits.join(", ")
                ));
                call_args.push("query_params".to_string());
            }

            if let Some((ref sname, ref fields)) = op.header_struct {
                for f in fields {
                    emit_param_extraction(&mut c, rs, f, "header", api_enums);
                }
                let finits: Vec<String> = fields
                    .iter()
                    .map(|f| format!("{}: _f_{}", f.field_name, f.field_name))
                    .collect();
                c.line(format!(
                    "let header_params = {mod_prefix}::{sname} {{ {} }};",
                    finits.join(", ")
                ));
                call_args.push("header_params".to_string());
            }

            if let Some((ref sname, ref fields)) = op.cookie_struct {
                for f in fields {
                    emit_param_extraction(&mut c, rs, f, "cookie", api_enums);
                }
                let finits: Vec<String> = fields
                    .iter()
                    .map(|f| format!("{}: _f_{}", f.field_name, f.field_name))
                    .collect();
                c.line(format!(
                    "let cookie_params = {mod_prefix}::{sname} {{ {} }};",
                    finits.join(", ")
                ));
                call_args.push("cookie_params".to_string());
            }

            if let Some(ref bp) = op.body_plan {
                match bp {
                    BodyPlan::Json { ty_str, required } => {
                        if *required {
                            c.line(format!(
                                "let body_val: {ty_str} = crate::server::extract_json(&req)?;"
                            ));
                        } else {
                            c.line(format!(
                                "let body_val: {ty_str} = if req.body.is_empty() {{ None }} else {{ Some(crate::server::extract_json(&req)?) }};"
                            ));
                        }
                        c.line("let body_param = crate::server::Json(body_val);");
                        call_args.push("body_param".to_string());
                    }
                    BodyPlan::Binary { required } => {
                        if *required {
                            c.line("let body_param = req.body.clone();");
                        } else {
                            c.line("let body_param = if req.body.is_empty() { None } else { Some(req.body.clone()) };");
                        }
                        call_args.push("body_param".to_string());
                    }
                    BodyPlan::Text { required } => {
                        if *required {
                            c.line(
                                "let body_param = String::from_utf8_lossy(&req.body).to_string();",
                            );
                        } else {
                            c.line("let body_param = if req.body.is_empty() { None } else { Some(String::from_utf8_lossy(&req.body).to_string()) };");
                        }
                        call_args.push("body_param".to_string());
                    }
                    BodyPlan::Form {
                        struct_name,
                        is_multipart,
                        fields,
                    } => {
                        if *is_multipart {
                            c.line("let form_parts = crate::server::parse_multipart_form(&req);");
                        } else {
                            c.line("let form_parts = crate::server::parse_urlencoded_form(&req);");
                        }
                        for ff in fields {
                            let local_var = format!("_ff_{}", ff.field_name);
                            let wname = dq_string(&ff.wire_name);
                            if matches!(ff.ty.kind, TypeKind::Array(ref inner) if inner.is_binary())
                            {
                                if ff.is_opt {
                                    c.line(format!(
                                        "let {local_var} = form_parts.get({wname}).map(|b| vec![b.clone()]);"
                                    ));
                                } else {
                                    c.line(format!(
                                        "let {local_var} = vec![form_parts.get({wname}).cloned().ok_or_else(|| ServerError::bad_request(format!(\"missing required form field `{{}}`\", {wname})))?];"
                                    ));
                                }
                            } else if ff.is_file || matches!(ff.ty.kind, TypeKind::Binary) {
                                if ff.is_opt {
                                    c.line(format!(
                                        "let {local_var} = form_parts.get({wname}).cloned();"
                                    ));
                                } else {
                                    c.line(format!(
                                        "let {local_var} = form_parts.get({wname}).cloned().ok_or_else(|| ServerError::bad_request(format!(\"missing required form field `{{}}`\", {wname})))?;"
                                    ));
                                }
                            } else {
                                let parse_expr = emit_parse_expr(
                                    rs,
                                    &ff.ty,
                                    "raw_str",
                                    &ff.wire_name,
                                    api_enums,
                                );
                                if ff.is_opt {
                                    c.line(format!(
                                        "let {local_var} = match form_parts.get({wname}) {{ Some(bytes) => {{ let raw_str = String::from_utf8_lossy(bytes); let raw_str = raw_str.as_ref(); Some({parse_expr}?) }}, None => None }};"
                                    ));
                                } else if matches!(ff.ty.kind, TypeKind::Any) && !ff.required {
                                    c.line(format!(
                                        "let {local_var} = match form_parts.get({wname}) {{ Some(bytes) => {{ let raw_str = String::from_utf8_lossy(bytes); let raw_str = raw_str.as_ref(); {parse_expr}? }}, None => serde_json::Value::Null }};"
                                    ));
                                } else {
                                    c.line(format!(
                                        "let {local_var} = match form_parts.get({wname}) {{ Some(bytes) => {{ let raw_str = String::from_utf8_lossy(bytes); let raw_str = raw_str.as_ref(); {parse_expr}? }}, None => return Err(ServerError::bad_request(format!(\"missing required form field `{{}}`\", {wname}))) }};"
                                    ));
                                }
                            }
                        }
                        let finits: Vec<String> = fields
                            .iter()
                            .map(|f| format!("{}: _ff_{}", f.field_name, f.field_name))
                            .collect();
                        c.line(format!(
                            "let form_param = {mod_prefix}::{struct_name} {{ {} }};",
                            finits.join(", ")
                        ));
                        call_args.push("form_param".to_string());
                    }
                }
            }

            c.line(format!(
                "let out = svc.{}({})?;",
                op.fn_name,
                call_args.join(", ")
            ));
            c.line("Ok(out.into_response())");
            c.dedent();
            c.line("})();");
            c.line("match res { Ok(r) => r, Err(e) => e.into_response() }");
            c.dedent();
            c.line("});");
            c.dedent();
            c.line("}");
        }
        c.line("router");
        c.dedent();
        c.line("}");
        c.blank();
    }

    // Combined router helper for a single server struct implementing all API traits
    if !tag_plans.is_empty() {
        let bounds: Vec<String> = tag_plans
            .iter()
            .map(|p| format!("crate::apis::{}::{}", p.mod_name, p.trait_name))
            .collect();
        c.line("/// Build a unified router mounting every generated API trait from a single shared service.");
        c.line(format!(
            "pub fn new<T: {}>(service: Arc<T>) -> Router {{",
            bounds.join(" + ")
        ));
        c.indent();
        c.line("let mut router = Router::new();");
        for plan in tag_plans {
            c.line(format!(
                "router = router.merge({}(Arc::clone(&service)));",
                plan.router_fn
            ));
        }
        c.line("router");
        c.dedent();
        c.line("}");
    } else {
        c.line("/// Build an empty router (specification declares no operations).");
        c.line("pub fn new() -> Router {");
        c.indent();
        c.line("Router::new()");
        c.dedent();
        c.line("}");
    }

    c.finish()
}

fn server_runtime_file(rs: &Rs<'_>) -> String {
    let mut c = Code::new("    ");
    rs.doc_header(&mut c);
    c.raw(SERVER_RUNTIME_RS);
    c.finish()
}

const SERVER_RUNTIME_RS: &str = r#"use serde::de::DeserializeOwned;
use serde::Serialize;
use std::collections::BTreeMap;
use std::fmt;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct StatusCode(u16);

impl StatusCode {
    pub const OK: Self = Self(200);
    pub const CREATED: Self = Self(201);
    pub const ACCEPTED: Self = Self(202);
    pub const NO_CONTENT: Self = Self(204);
    pub const BAD_REQUEST: Self = Self(400);
    pub const UNAUTHORIZED: Self = Self(401);
    pub const FORBIDDEN: Self = Self(403);
    pub const NOT_FOUND: Self = Self(404);
    pub const METHOD_NOT_ALLOWED: Self = Self(405);
    pub const CONFLICT: Self = Self(409);
    pub const UNPROCESSABLE_ENTITY: Self = Self(422);
    pub const INTERNAL_SERVER_ERROR: Self = Self(500);

    pub const fn from_u16(code: u16) -> Self {
        Self(code)
    }

    pub const fn as_u16(self) -> u16 {
        self.0
    }

    pub const fn reason_phrase(self) -> &'static str {
        match self.0 {
            200 => "OK",
            201 => "Created",
            202 => "Accepted",
            204 => "No Content",
            304 => "Not Modified",
            400 => "Bad Request",
            401 => "Unauthorized",
            403 => "Forbidden",
            404 => "Not Found",
            405 => "Method Not Allowed",
            409 => "Conflict",
            422 => "Unprocessable Entity",
            429 => "Too Many Requests",
            500 => "Internal Server Error",
            502 => "Bad Gateway",
            503 => "Service Unavailable",
            _ => "Status",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Method {
    GET,
    POST,
    PUT,
    PATCH,
    DELETE,
    OPTIONS,
    HEAD,
    TRACE,
}

impl Method {
    pub fn parse_str(s: &str) -> Option<Self> {
        match s.to_ascii_uppercase().as_str() {
            "GET" => Some(Self::GET),
            "POST" => Some(Self::POST),
            "PUT" => Some(Self::PUT),
            "PATCH" => Some(Self::PATCH),
            "DELETE" => Some(Self::DELETE),
            "OPTIONS" => Some(Self::OPTIONS),
            "HEAD" => Some(Self::HEAD),
            "TRACE" => Some(Self::TRACE),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HeaderMap {
    inner: BTreeMap<String, String>,
}

impl HeaderMap {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, name: impl AsRef<str>, value: impl Into<String>) {
        self.inner
            .insert(name.as_ref().to_ascii_lowercase(), value.into());
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        self.inner
            .get(&name.to_ascii_lowercase())
            .map(String::as_str)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&String, &String)> {
        self.inner.iter()
    }
}

/// Axum-compatible path parameter extractor wrapper.
#[derive(Debug, Clone, PartialEq)]
pub struct Path<T>(pub T);

/// Axum-compatible query parameter extractor wrapper.
#[derive(Debug, Clone, PartialEq)]
pub struct Query<T>(pub T);

/// Axum-compatible JSON body extractor / response wrapper.
#[derive(Debug, Clone, PartialEq)]
pub struct Json<T>(pub T);

#[derive(Debug, Clone)]
pub struct Request {
    pub method: Method,
    pub path: String,
    pub raw_query: String,
    pub query_pairs: Vec<(String, String)>,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct Response {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

impl Response {
    pub fn empty(status: StatusCode) -> Self {
        Self {
            status,
            headers: HeaderMap::new(),
            body: Vec::new(),
        }
    }

    pub fn json<T: Serialize>(status: StatusCode, value: &T) -> Self {
        Self::json_with_content_type(status, value, "application/json")
    }

    pub fn json_with_content_type<T: Serialize>(
        status: StatusCode,
        value: &T,
        content_type: &str,
    ) -> Self {
        let mut headers = HeaderMap::new();
        match serde_json::to_vec(value) {
            Ok(body) => {
                headers.insert("content-type", content_type);
                Self {
                    status,
                    headers,
                    body,
                }
            }
            Err(e) => ServerError::internal(format!("response serialization failed: {e}"))
                .into_response(),
        }
    }

    pub fn text_with_content_type(status: StatusCode, text: String, content_type: &str) -> Self {
        let mut headers = HeaderMap::new();
        headers.insert("content-type", content_type);
        Self {
            status,
            headers,
            body: text.into_bytes(),
        }
    }

    pub fn bytes(status: StatusCode, body: Vec<u8>, content_type: &str) -> Self {
        let mut headers = HeaderMap::new();
        headers.insert("content-type", content_type);
        Self {
            status,
            headers,
            body,
        }
    }
}

pub trait IntoResponse {
    fn into_response(self) -> Response;
}

impl IntoResponse for Response {
    fn into_response(self) -> Response {
        self
    }
}

impl IntoResponse for StatusCode {
    fn into_response(self) -> Response {
        Response::empty(self)
    }
}

impl<T: Serialize> IntoResponse for Json<T> {
    fn into_response(self) -> Response {
        Response::json(StatusCode::OK, &self.0)
    }
}

#[derive(Debug, Clone)]
pub struct ServerError {
    pub status: StatusCode,
    pub message: String,
}

impl ServerError {
    pub fn bad_request(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            message: msg.into(),
        }
    }

    pub fn not_found(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::NOT_FOUND,
            message: msg.into(),
        }
    }

    pub fn internal(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message: msg.into(),
        }
    }
}

impl fmt::Display for ServerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "HTTP {}: {}", self.status.as_u16(), self.message)
    }
}

impl std::error::Error for ServerError {}

impl IntoResponse for ServerError {
    fn into_response(self) -> Response {
        let payload = serde_json::json!({
            "error": self.message,
            "status": self.status.as_u16(),
        });
        Response::json(self.status, &payload)
    }
}

type BoxHandler =
    Arc<dyn Fn(Request, BTreeMap<String, String>) -> Response + Send + Sync + 'static>;

#[derive(Clone)]
struct RouteEntry {
    method: Method,
    segments: Vec<RouteSegment>,
    literal_count: usize,
    handler: BoxHandler,
}

#[derive(Clone)]
enum RouteSegment {
    Literal(String),
    Param(String),
}

/// Axum-compatible HTTP router with typed path parameter extraction.
#[derive(Clone, Default)]
pub struct Router {
    routes: Vec<RouteEntry>,
    prefix: String,
}

impl Router {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_prefix(mut self, prefix: impl Into<String>) -> Self {
        let raw = prefix.into();
        self.prefix = raw.trim_end_matches('/').to_string();
        self
    }

    pub fn route<F>(mut self, method: Method, pattern: &str, handler: F) -> Self
    where
        F: Fn(Request, BTreeMap<String, String>) -> Response + Send + Sync + 'static,
    {
        let segments = parse_pattern(pattern);
        let literal_count = segments
            .iter()
            .filter(|s| matches!(s, RouteSegment::Literal(_)))
            .count();
        self.routes.push(RouteEntry {
            method,
            segments,
            literal_count,
            handler: Arc::new(handler),
        });
        self
    }

    pub fn merge(mut self, other: Router) -> Self {
        self.routes.extend(other.routes);
        self
    }

    pub fn handle(&self, req: Request) -> Response {
        let req_path = if !self.prefix.is_empty() {
            req.path
                .strip_prefix(&self.prefix)
                .unwrap_or(req.path.as_str())
        } else {
            req.path.as_str()
        };
        let req_segs: Vec<&str> = req_path
            .trim_matches('/')
            .split('/')
            .filter(|s| !s.is_empty())
            .collect();

        let mut best: Option<(&RouteEntry, BTreeMap<String, String>)> = None;
        let mut path_matched_other_method = false;

        for entry in &self.routes {
            if let Some(vars) = match_route(&entry.segments, &req_segs) {
                if entry.method == req.method {
                    let replace = match &best {
                        None => true,
                        Some((prev, _)) => entry.literal_count > prev.literal_count,
                    };
                    if replace {
                        best = Some((entry, vars));
                    }
                } else {
                    path_matched_other_method = true;
                }
            }
        }

        if let Some((entry, vars)) = best {
            (entry.handler)(req, vars)
        } else if path_matched_other_method {
            Response::empty(StatusCode::METHOD_NOT_ALLOWED)
        } else {
            ServerError::not_found(format!("no route for {}", req.path)).into_response()
        }
    }
}

fn parse_pattern(pattern: &str) -> Vec<RouteSegment> {
    pattern
        .trim_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .map(|seg| {
            if let Some(inner) = seg.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
                RouteSegment::Param(inner.to_string())
            } else {
                RouteSegment::Literal(seg.to_string())
            }
        })
        .collect()
}

fn match_route(segments: &[RouteSegment], req_segs: &[&str]) -> Option<BTreeMap<String, String>> {
    if segments.len() != req_segs.len() {
        return None;
    }
    let mut vars = BTreeMap::new();
    for (pat, actual) in segments.iter().zip(req_segs.iter()) {
        match pat {
            RouteSegment::Literal(lit) => {
                if lit != actual {
                    return None;
                }
            }
            RouteSegment::Param(name) => {
                vars.insert(name.clone(), percent_decode_path(actual));
            }
        }
    }
    Some(vars)
}

/// Serve a `Router` on a bound `TcpListener` until `shutdown` becomes `true`.
pub fn serve_until(
    listener: TcpListener,
    router: Router,
    shutdown: Arc<AtomicBool>,
) -> std::io::Result<()> {
    listener.set_nonblocking(true)?;
    let router = Arc::new(router);
    while !shutdown.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((stream, _)) => {
                let r = Arc::clone(&router);
                thread::spawn(move || {
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
                    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
                    handle_tcp_stream(stream, &r);
                });
            }
            Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(5));
            }
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Serve a `Router` indefinitely on a bound `TcpListener`.
pub fn serve(listener: TcpListener, router: Router) -> std::io::Result<()> {
    serve_until(listener, router, Arc::new(AtomicBool::new(false)))
}

const MAX_BODY_BYTES: usize = 16 * 1024 * 1024;

fn handle_tcp_stream(mut stream: TcpStream, router: &Router) {
    let Ok(cloned) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(cloned);
    let mut req_line = String::new();
    if reader.read_line(&mut req_line).unwrap_or(0) == 0 || req_line.len() > 8192 {
        return;
    }
    let mut parts = req_line.split_whitespace();
    let Some(method_str) = parts.next() else {
        return;
    };
    let Some(raw_target) = parts.next() else {
        return;
    };
    let Some(method) = Method::parse_str(method_str) else {
        let resp = Response::empty(StatusCode::METHOD_NOT_ALLOWED);
        write_http_response(&mut stream, &resp);
        return;
    };

    let (path, raw_query) = match raw_target.split_once('?') {
        Some((p, q)) => (p.to_string(), q.to_string()),
        None => (raw_target.to_string(), String::new()),
    };
    let query_pairs = parse_query_string(&raw_query);

    let mut headers = HeaderMap::new();
    let mut hdr_count = 0usize;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 || line.len() > 8192 {
            break;
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        hdr_count += 1;
        if hdr_count > 128 {
            let resp = Response::empty(StatusCode::from_u16(431));
            write_http_response(&mut stream, &resp);
            return;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            headers.insert(k.trim(), v.trim().to_string());
        }
    }

    let body = if headers
        .get("transfer-encoding")
        .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"))
    {
        read_chunked_body(&mut reader)
    } else if let Some(len) = headers
        .get("content-length")
        .and_then(|v| v.parse::<usize>().ok())
    {
        if len > MAX_BODY_BYTES {
            let resp = Response::empty(StatusCode::from_u16(413));
            write_http_response(&mut stream, &resp);
            return;
        }
        let mut buf = Vec::with_capacity(len.min(64 * 1024));
        let mut limited = reader.take(len as u64);
        let _ = limited.read_to_end(&mut buf);
        buf
    } else {
        Vec::new()
    };

    let req = Request {
        method,
        path,
        raw_query,
        query_pairs,
        headers,
        body,
    };
    let resp = router.handle(req);
    write_http_response(&mut stream, &resp);
}

fn read_chunked_body<R: BufRead>(reader: &mut R) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let mut size_line = String::new();
        if reader.read_line(&mut size_line).unwrap_or(0) == 0 || size_line.len() > 256 {
            break;
        }
        let hex = size_line.trim().split(';').next().unwrap_or("0");
        let Ok(size) = usize::from_str_radix(hex, 16) else {
            break;
        };
        if size == 0 {
            let mut trailer = String::new();
            let _ = reader.read_line(&mut trailer);
            break;
        }
        if out.len().checked_add(size).is_none_or(|t| t > MAX_BODY_BYTES) {
            break;
        }
        let mut chunk = Vec::with_capacity(size.min(64 * 1024));
        let mut limited = reader.take(size as u64);
        if limited.read_to_end(&mut chunk).is_err() || chunk.len() != size {
            break;
        }
        out.extend_from_slice(&chunk);
        let mut crlf = [0u8; 2];
        let _ = reader.read_exact(&mut crlf);
    }
    out
}

fn write_http_response(stream: &mut TcpStream, resp: &Response) {
    let mut head = format!(
        "HTTP/1.1 {} {}\r\n",
        resp.status.as_u16(),
        resp.status.reason_phrase()
    );
    let mut has_ct = false;
    for (k, v) in resp.headers.iter() {
        if k == "content-length" || k == "connection" {
            continue;
        }
        if k == "content-type" {
            has_ct = true;
        }
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    if !has_ct && !resp.body.is_empty() {
        head.push_str("content-type: application/octet-stream\r\n");
    }
    head.push_str(&format!("content-length: {}\r\n", resp.body.len()));
    head.push_str("connection: close\r\n\r\n");
    let _ = stream.write_all(head.as_bytes());
    if !resp.body.is_empty() {
        let _ = stream.write_all(&resp.body);
    }
    let _ = stream.flush();
}

pub fn percent_decode_path(s: &str) -> String {
    percent_decode_impl(s, false)
}

pub fn percent_decode(s: &str) -> String {
    percent_decode_impl(s, true)
}

fn percent_decode_impl(s: &str, plus_as_space: bool) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes.get(i).copied().unwrap_or(b'%');
        if plus_as_space && b == b'+' {
            out.push(b' ');
            i += 1;
        } else if b == b'%' {
            let hi = bytes.get(i + 1).and_then(|c| (*c as char).to_digit(16));
            let lo = bytes.get(i + 2).and_then(|c| (*c as char).to_digit(16));
            if let (Some(h), Some(l)) = (hi, lo) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
            out.push(b);
            i += 1;
        } else {
            out.push(b);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_string())
}

pub fn parse_query_string(raw: &str) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    if raw.is_empty() {
        return pairs;
    }
    for part in raw.split('&') {
        if part.is_empty() {
            continue;
        }
        match part.split_once('=') {
            Some((k, v)) => pairs.push((percent_decode(k), percent_decode(v))),
            None => pairs.push((percent_decode(part), String::new())),
        }
    }
    pairs
}

pub fn extract_query_one<'a>(req: &'a Request, name: &str) -> Option<&'a str> {
    req.query_pairs
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.as_str())
}

pub fn extract_query_list<'a>(
    req: &'a Request,
    name: &str,
    delimiter: Option<&str>,
) -> Vec<&'a str> {
    let mut out = Vec::new();
    for (k, v) in &req.query_pairs {
        if k == name {
            match delimiter {
                None => out.push(v.as_str()),
                Some(sep) => {
                    for item in v.split(sep) {
                        if !item.is_empty() {
                            out.push(item);
                        }
                    }
                }
            }
        }
    }
    out
}

pub fn extract_header_list<'a>(req: &'a Request, name: &str) -> Vec<&'a str> {
    match req.headers.get(name) {
        Some(v) => v.split(',').map(str::trim).filter(|s| !s.is_empty()).collect(),
        None => Vec::new(),
    }
}

pub fn extract_cookie<'a>(req: &'a Request, name: &str) -> Option<&'a str> {
    let raw = req.headers.get("cookie")?;
    for pair in raw.split(';') {
        if let Some((k, v)) = pair.trim().split_once('=') {
            if k.trim() == name {
                return Some(v.trim());
            }
        }
    }
    None
}

pub fn extract_cookie_list<'a>(req: &'a Request, name: &str) -> Vec<&'a str> {
    match extract_cookie(req, name) {
        Some(v) => v.split(',').map(str::trim).filter(|s| !s.is_empty()).collect(),
        None => Vec::new(),
    }
}

pub fn extract_path_list<'a>(
    path_vars: &'a BTreeMap<String, String>,
    name: &str,
) -> Vec<&'a str> {
    match path_vars.get(name) {
        Some(v) => v.split(',').filter(|s| !s.is_empty()).collect(),
        None => Vec::new(),
    }
}

pub fn extract_json<T: DeserializeOwned>(req: &Request) -> Result<T, ServerError> {
    serde_json::from_slice(&req.body)
        .map_err(|e| ServerError::bad_request(format!("invalid JSON body: {e}")))
}

pub fn parse_urlencoded_form(req: &Request) -> BTreeMap<String, Vec<u8>> {
    let text = String::from_utf8_lossy(&req.body);
    let mut out = BTreeMap::new();
    for (k, v) in parse_query_string(&text) {
        out.insert(k, v.into_bytes());
    }
    out
}

pub fn parse_multipart_form(req: &Request) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    let Some(ct) = req.headers.get("content-type") else {
        return out;
    };
    let boundary = ct.split(';').find_map(|part| {
        let trimmed = part.trim();
        trimmed
            .strip_prefix("boundary=")
            .map(|b| b.trim_matches('"').to_string())
    });
    let Some(boundary) = boundary else {
        return out;
    };
    let delim = format!("--{boundary}");
    let body_str = String::from_utf8_lossy(&req.body);
    for section in body_str.split(&delim) {
        let section = section.trim_start_matches("\r\n");
        if section.is_empty() || section.starts_with("--") {
            continue;
        }
        let Some((hdr_block, payload)) = section
            .split_once("\r\n\r\n")
            .or_else(|| section.split_once("\n\n"))
        else {
            continue;
        };
        let mut field_name = None;
        for line in hdr_block.lines() {
            if line.to_ascii_lowercase().starts_with("content-disposition:") {
                for kv in line.split(';') {
                    let kv = kv.trim();
                    if let Some(v) = kv.strip_prefix("name=") {
                        field_name = Some(v.trim_matches('"').to_string());
                    }
                }
            }
        }
        if let Some(name) = field_name {
            let trimmed_payload = payload
                .strip_suffix("\r\n")
                .or_else(|| payload.strip_suffix('\n'))
                .unwrap_or(payload);
            out.insert(name, trimmed_payload.as_bytes().to_vec());
        }
    }
    out
}

pub fn parse_i32(raw: &str, name: &str) -> Result<i32, ServerError> {
    raw.parse::<i32>()
        .map_err(|_| ServerError::bad_request(format!("invalid integer for `{name}`: `{raw}`")))
}

pub fn parse_i64(raw: &str, name: &str) -> Result<i64, ServerError> {
    raw.parse::<i64>()
        .map_err(|_| ServerError::bad_request(format!("invalid int64 for `{name}`: `{raw}`")))
}

pub fn parse_f32(raw: &str, name: &str) -> Result<f32, ServerError> {
    raw.parse::<f32>()
        .map_err(|_| ServerError::bad_request(format!("invalid float for `{name}`: `{raw}`")))
}

pub fn parse_f64(raw: &str, name: &str) -> Result<f64, ServerError> {
    raw.parse::<f64>()
        .map_err(|_| ServerError::bad_request(format!("invalid number for `{name}`: `{raw}`")))
}

pub fn parse_bool(raw: &str, name: &str) -> Result<bool, ServerError> {
    match raw.to_ascii_lowercase().as_str() {
        "true" | "1" => Ok(true),
        "false" | "0" => Ok(false),
        _ => Err(ServerError::bad_request(format!(
            "invalid boolean for `{name}`: `{raw}`"
        ))),
    }
}

pub fn parse_string_enum<T: DeserializeOwned>(raw: &str, name: &str) -> Result<T, ServerError> {
    serde_json::from_value(serde_json::Value::String(raw.to_string()))
        .map_err(|e| ServerError::bad_request(format!("invalid value for `{name}`: {e}")))
}

pub fn parse_int_enum<T: DeserializeOwned>(raw: &str, name: &str) -> Result<T, ServerError> {
    let n = parse_i64(raw, name)?;
    serde_json::from_value(serde_json::Value::from(n))
        .map_err(|e| ServerError::bad_request(format!("invalid value for `{name}`: {e}")))
}

pub fn parse_json_str<T: DeserializeOwned>(raw: &str, name: &str) -> Result<T, ServerError> {
    serde_json::from_str(raw)
        .map_err(|e| ServerError::bad_request(format!("invalid value for `{name}`: {e}")))
}
"#;

fn readme_file(ir: &Ir, pkg: &str, api_meta: &BTreeMap<String, (String, String)>) -> String {
    let mut c = Code::new("    ");
    c.line(format!("# {} (Rust Axum Server Stubs)", ir.title));
    c.blank();
    if let Some(d) = &ir.description {
        c.line(d);
        c.blank();
    }
    c.line(format!(
        "Generated by `openapi-generator-rs` {} (`rust-axum` target).",
        env!("CARGO_PKG_VERSION")
    ));
    c.blank();
    c.line("## Implementing the Server");
    c.blank();
    c.line("Implement the generated API traits in `src/apis/` and mount them with `router::new(Arc::new(service))`:");
    c.blank();
    c.line("```rust,ignore");
    c.line(format!("use {pkg}::{{router, server}};"));
    c.line("use std::net::TcpListener;");
    c.line("use std::sync::Arc;");
    c.blank();
    c.line("let app = router::new(Arc::new(MyService::default()));");
    c.line("let listener = TcpListener::bind(\"127.0.0.1:8080\")?;");
    c.line("server::serve(listener, app)?;");
    c.line("```");
    c.blank();
    if !api_meta.is_empty() {
        c.line("## Generated API Traits");
        c.blank();
        for (trait_name, mod_name) in api_meta.values() {
            c.line(format!("- `{pkg}::apis::{mod_name}::{trait_name}`"));
        }
        c.blank();
    }
    c.finish()
}

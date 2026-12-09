//! `java-server` generator: idiomatic, zero-dependency Java 21 HTTP server stub built on the
//! standard JDK `com.sun.net.httpserver.HttpServer` + virtual threads, per-tag `*ApiService`
//! handler interfaces, `*ApiController` route registrars, `ApiRouter` path/method dispatcher,
//! typed `ServerRequest` / `ServerResponse<T>` / `ApiServerException`, Java 21 `record`/POJO
//! models, enums, unions, and built-in `JsonSupport` JSON codec.
//!
//! Compiles (`javac`) and runs (`java`) 100% offline on any JDK 21 with zero external JARs.

use super::java::{
    api_class_name, java_ident, java_method_name, json_support_java, resolve_package_with_default,
    JavaCtx,
};
use super::Code;
use crate::error::Result;
use crate::ir::*;
use crate::naming::{comment_text, dedupe, dq_string};
use crate::{GeneratedSdk, GeneratorOptions};
use std::collections::{BTreeMap, BTreeSet};

pub fn generate(ir: &Ir, opts: &GeneratorOptions) -> Result<GeneratedSdk> {
    let base_pkg = resolve_package_with_default(opts, "org.openapitools.server");
    let model_pkg = format!("{base_pkg}.model");
    let api_pkg = format!("{base_pkg}.api");
    let pkg_dir = format!("src/main/java/{}", base_pkg.replace('.', "/"));

    let ctx = JavaCtx::new(ir, &base_pkg, &model_pkg, &api_pkg);
    let mut files = BTreeMap::new();

    files.insert("pom.xml".to_string(), pom_xml(ir, &base_pkg));
    files.insert(
        format!("{pkg_dir}/JsonSupport.java"),
        json_support_java(&ctx),
    );
    files.insert(
        format!("{pkg_dir}/AuthCredentials.java"),
        auth_credentials_java(&ctx),
    );
    files.insert(
        format!("{pkg_dir}/SecuritySchemes.java"),
        security_schemes_java(&ctx, ir),
    );
    files.insert(
        format!("{pkg_dir}/ApiServerException.java"),
        api_server_exception_java(&ctx),
    );
    files.insert(
        format!("{pkg_dir}/ServerRequest.java"),
        server_request_java(&ctx),
    );
    files.insert(
        format!("{pkg_dir}/ServerResponse.java"),
        server_response_java(&ctx),
    );
    files.insert(format!("{pkg_dir}/ApiRouter.java"), api_router_java(&ctx));
    files.insert(format!("{pkg_dir}/ApiServer.java"), api_server_java(&ctx));

    for (ir_name, model) in &ir.models {
        let jname = ctx.model_name(ir_name);
        let content = ctx.model_file(&jname, model);
        files.insert(format!("{pkg_dir}/model/{jname}.java"), content);
    }

    let groups = ir.operations_by_tag();
    let mut used_api_classes: BTreeSet<String> = ctx.names.values().cloned().collect();
    let mut service_names: BTreeMap<String, String> = BTreeMap::new();
    let mut controller_names: BTreeMap<String, String> = BTreeMap::new();
    for tag in groups.keys() {
        let base = api_class_name(tag);
        let svc = dedupe(&format!("{base}Service"), &mut used_api_classes);
        let ctrl = dedupe(&format!("{base}Controller"), &mut used_api_classes);
        service_names.insert(tag.clone(), svc);
        controller_names.insert(tag.clone(), ctrl);
    }
    let api_enum_owners = ctx.api_enum_owners(&groups, &service_names);

    let mut operations = BTreeMap::new();
    for (tag, ops) in &groups {
        let svc_name = service_names
            .get(tag)
            .cloned()
            .unwrap_or_else(|| "DefaultApiService".to_string());
        let ctrl_name = controller_names
            .get(tag)
            .cloned()
            .unwrap_or_else(|| "DefaultApiController".to_string());

        let (svc_src, ctrl_src, methods) =
            emit_tag_service_and_controller(&ctx, &svc_name, &ctrl_name, ops, &api_enum_owners);
        for (op_id, m) in methods {
            operations.insert(op_id, m);
        }
        files.insert(format!("{pkg_dir}/api/{svc_name}.java"), svc_src);
        files.insert(format!("{pkg_dir}/api/{ctrl_name}.java"), ctrl_src);
    }

    files.insert(
        "README.md".to_string(),
        readme_file(ir, &base_pkg, &ctx, &service_names, &controller_names),
    );

    Ok(GeneratedSdk {
        target: "java-server".to_string(),
        files,
        models: ctx.names.clone(),
        operations,
        warnings: Vec::new(),
    })
}

struct OpParam<'a> {
    name: String,
    jtype: String,
    ty: TypeRef,
    required: bool,
    slot: OpSlot<'a>,
}

enum OpSlot<'a> {
    Param(&'a Parameter),
    Body(&'a RequestBody),
    Form(&'a FormField),
}

fn collect_op_params<'a>(
    ctx: &JavaCtx<'a>,
    op: &'a Operation,
    api_enum_owners: &BTreeMap<String, (String, String, InlineEnum)>,
) -> Vec<OpParam<'a>> {
    let mut used = BTreeSet::new();
    for reserved in [
        "request",
        "router",
        "service",
        "rawBody",
        "parsed",
        "formParams",
        "multipartParts",
        "rawVal",
        "rawList",
        "item",
    ] {
        used.insert(reserved.to_string());
    }

    let mut out = Vec::new();
    for p in &op.params {
        let name = dedupe(&java_ident(&p.name), &mut used);
        let jtype = ctx.java_type(&p.ty, true, Some(api_enum_owners));
        out.push(OpParam {
            name,
            jtype,
            ty: p.ty.clone(),
            required: p.required,
            slot: OpSlot::Param(p),
        });
    }
    if let Some(b) = &op.body {
        match b.kind {
            BodyKind::Multipart | BodyKind::FormUrlEncoded => {
                for f in &b.form_fields {
                    let name = dedupe(&java_ident(&f.name), &mut used);
                    let jtype = if f.is_file {
                        match &f.ty.kind {
                            TypeKind::Array(_) => "java.util.List<byte[]>".to_string(),
                            _ => "byte[]".to_string(),
                        }
                    } else {
                        ctx.java_type(&f.ty, true, Some(api_enum_owners))
                    };
                    out.push(OpParam {
                        name,
                        jtype,
                        ty: f.ty.clone(),
                        required: f.required,
                        slot: OpSlot::Form(f),
                    });
                }
            }
            _ => {
                let name = dedupe(&java_ident(&b.param_name), &mut used);
                let ty = match b.kind {
                    BodyKind::Binary => TypeRef::new(TypeKind::Binary),
                    BodyKind::Text => TypeRef::new(TypeKind::String),
                    _ => b.ty.clone().unwrap_or_else(TypeRef::any),
                };
                let jtype = ctx.java_type(&ty, true, Some(api_enum_owners));
                out.push(OpParam {
                    name,
                    jtype,
                    ty,
                    required: b.required,
                    slot: OpSlot::Body(b),
                });
            }
        }
    }
    out
}

fn response_payload_type(
    ctx: &JavaCtx,
    op: &Operation,
    api_enum_owners: &BTreeMap<String, (String, String, InlineEnum)>,
) -> String {
    match &op.success {
        Some(s) => match s.kind {
            ResponseKind::Json => {
                s.ty.as_ref()
                    .map(|t| ctx.java_type(t, true, Some(api_enum_owners)))
                    .unwrap_or_else(|| "Object".to_string())
            }
            ResponseKind::Binary => "byte[]".to_string(),
            ResponseKind::Text => "String".to_string(),
            ResponseKind::Empty => "Void".to_string(),
        },
        None => "Void".to_string(),
    }
}

fn route_path(op: &Operation) -> String {
    let mut p = op.path.trim().to_string();
    if !p.starts_with('/') {
        p.insert(0, '/');
    }
    if op.is_webhook && !p.starts_with("/webhooks/") && p != "/webhooks" {
        format!("/webhooks{p}")
    } else {
        p
    }
}

/// Emit a Java expression that parses a single raw string value `expr` into the target `TypeRef`.
fn parse_scalar_expr(
    ctx: &JavaCtx,
    t: &TypeRef,
    param_label: &str,
    expr: &str,
    api_enum_owners: &BTreeMap<String, (String, String, InlineEnum)>,
    depth: usize,
) -> String {
    let lbl = dq_string(param_label);
    let lv = format!("v{depth}");
    match &t.kind {
        TypeKind::String => expr.to_string(),
        TypeKind::Integer => format!("ServerRequest.parseInteger({lbl}, {expr})"),
        TypeKind::Long => format!("ServerRequest.parseLong({lbl}, {expr})"),
        TypeKind::Float => format!("ServerRequest.parseFloat({lbl}, {expr})"),
        TypeKind::Double | TypeKind::Number => format!("ServerRequest.parseDouble({lbl}, {expr})"),
        TypeKind::Boolean => format!("ServerRequest.parseBoolean({lbl}, {expr})"),
        TypeKind::Date => format!("ServerRequest.parseLocalDate({lbl}, {expr})"),
        TypeKind::DateTime => format!("ServerRequest.parseOffsetDateTime({lbl}, {expr})"),
        TypeKind::Uuid => format!("ServerRequest.parseUuid({lbl}, {expr})"),
        TypeKind::Decimal => format!("ServerRequest.parseBigDecimal({lbl}, {expr})"),
        TypeKind::Binary => format!("ServerRequest.parseBytes({lbl}, {expr})"),
        TypeKind::Any => expr.to_string(),
        TypeKind::FreeFormObject => format!("JsonSupport.asMap(JsonSupport.parse({expr}))"),
        TypeKind::Model(m) => {
            let sym = ctx.model_name(m);
            let fq = format!("{}.{sym}", ctx.model_pkg);
            if let Some(model) = ctx.ir.model(m) {
                if let ModelKind::Enum(e) = &model.kind {
                    let coerced = match e.base {
                        EnumBase::String => expr.to_string(),
                        EnumBase::Integer => format!("ServerRequest.parseInteger({lbl}, {expr})"),
                        EnumBase::Number => format!("ServerRequest.parseDouble({lbl}, {expr})"),
                        EnumBase::Boolean => format!("ServerRequest.parseBoolean({lbl}, {expr})"),
                    };
                    return format!("{fq}.fromValue({coerced})");
                }
            }
            format!("{fq}.fromJson(JsonSupport.parse({expr}))")
        }
        TypeKind::Enum(e) => {
            let coerced = match e.values.base {
                EnumBase::String => expr.to_string(),
                EnumBase::Integer => format!("ServerRequest.parseInteger({lbl}, {expr})"),
                EnumBase::Number => format!("ServerRequest.parseDouble({lbl}, {expr})"),
                EnumBase::Boolean => format!("ServerRequest.parseBoolean({lbl}, {expr})"),
            };
            if let Some((owner, nested, _)) = ctx.enum_owner.get(&e.name) {
                format!("{}.{owner}.{nested}.fromValue({coerced})", ctx.model_pkg)
            } else if let Some((owner, nested, _)) = api_enum_owners.get(&e.name) {
                format!("{owner}.{nested}.fromValue({coerced})")
            } else {
                expr.to_string()
            }
        }
        TypeKind::Const(lit) => match lit {
            EnumLiteral::Str(_) => expr.to_string(),
            EnumLiteral::Int(_) => format!("ServerRequest.parseLong({lbl}, {expr})"),
            EnumLiteral::Num(_) => format!("ServerRequest.parseDouble({lbl}, {expr})"),
            EnumLiteral::Bool(_) => format!("ServerRequest.parseBoolean({lbl}, {expr})"),
        },
        TypeKind::Array(inner) => {
            let inner_expr =
                parse_scalar_expr(ctx, inner, param_label, &lv, api_enum_owners, depth + 1);
            format!(
                "ServerRequest.parseList(java.util.List.of({expr}), \",\", {lv} -> {inner_expr})"
            )
        }
        TypeKind::Tuple(_) => {
            format!("JsonSupport.asTypedList(JsonSupport.parse({expr}), {lv} -> {lv})")
        }
        TypeKind::Map(inner) => {
            let inner_conv =
                ctx.decode_json_expr(inner, &lv, true, Some(api_enum_owners), depth + 1);
            format!("JsonSupport.asTypedMap(JsonSupport.parse({expr}), {lv} -> {inner_conv})")
        }
    }
}

fn emit_tag_service_and_controller(
    ctx: &JavaCtx,
    svc_name: &str,
    ctrl_name: &str,
    ops: &[&Operation],
    api_enum_owners: &BTreeMap<String, (String, String, InlineEnum)>,
) -> (String, String, Vec<(String, String)>) {
    let mut svc = Code::new("    ");
    ctx.header(&mut svc);
    svc.line(format!("package {};", ctx.api_pkg));
    svc.blank();
    svc.line(format!("import {}.ApiServerException;", ctx.base_pkg));
    svc.line(format!("import {}.JsonSupport;", ctx.base_pkg));
    svc.line(format!("import {}.ServerRequest;", ctx.base_pkg));
    svc.line(format!("import {}.ServerResponse;", ctx.base_pkg));
    svc.blank();
    svc.line(format!("public interface {svc_name} {{"));
    svc.indent();

    let mut ctrl = Code::new("    ");
    ctx.header(&mut ctrl);
    ctrl.line(format!("package {};", ctx.api_pkg));
    ctrl.blank();
    ctrl.line(format!("import {}.ApiRouter;", ctx.base_pkg));
    ctrl.line(format!("import {}.ApiServerException;", ctx.base_pkg));
    ctrl.line(format!("import {}.JsonSupport;", ctx.base_pkg));
    ctrl.line(format!("import {}.ServerRequest;", ctx.base_pkg));
    ctrl.line(format!("import {}.ServerResponse;", ctx.base_pkg));
    ctrl.blank();
    ctrl.line(format!(
        "public final class {ctrl_name} implements ApiRouter.RouteRegistrar {{"
    ));
    ctrl.indent();
    ctrl.line(format!("private final {svc_name} service;"));
    ctrl.blank();
    ctrl.line(format!("public {ctrl_name}({svc_name} service) {{"));
    ctrl.indent();
    ctrl.line("this.service = java.util.Objects.requireNonNull(service, \"service\");");
    ctrl.dedent();
    ctrl.line("}");
    ctrl.blank();
    ctrl.line("@Override");
    ctrl.line("public void registerRoutes(ApiRouter router) {");
    ctrl.indent();

    let mut used_methods = BTreeSet::new();
    let mut methods = Vec::new();
    let mut handler_blocks: Vec<String> = Vec::new();

    for op in ops {
        let mname = dedupe(&java_method_name(&op.operation_id), &mut used_methods);
        methods.push((op.operation_id.clone(), mname.clone()));

        let params = collect_op_params(ctx, op, api_enum_owners);
        let ret_ty = response_payload_type(ctx, op, api_enum_owners);

        // 1. Service interface method (with default 501 stub)
        svc.line("/**");
        if let Some(s) = &op.summary {
            svc.line(format!(" * {}", comment_text(s)));
        }
        if let Some(d) = &op.description {
            svc.line(format!(" * {}", comment_text(d)));
        }
        svc.line(format!(" * {} {}", op.method, op.path));
        svc.line(" */");
        if op.deprecated {
            svc.line("@Deprecated");
        }
        let mut sig_args: Vec<String> = params
            .iter()
            .map(|p| format!("{} {}", p.jtype, p.name))
            .collect();
        sig_args.push("ServerRequest request".to_string());
        svc.line(format!(
            "default ServerResponse<{ret_ty}> {mname}({}) {{",
            sig_args.join(", ")
        ));
        svc.indent();
        svc.line(format!(
            "throw ApiServerException.notImplemented({});",
            dq_string(&format!(
                "Operation '{}' is not implemented",
                op.operation_id
            ))
        ));
        svc.dedent();
        svc.line("}");
        svc.blank();

        // 2. Register route on ApiRouter
        let rpath = route_path(op);
        let auth_lits: Vec<String> = op.security.iter().map(|s| dq_string(s)).collect();
        let handler_fn = format!("handle_{mname}");
        ctrl.line(format!(
            "router.register({}, {}, java.util.List.of({}), this::{handler_fn});",
            dq_string(&op.method),
            dq_string(&rpath),
            auth_lits.join(", ")
        ));

        // 3. Emit private route handler adapter on Controller
        let mut h = Code::new("    ");
        h.indent();
        h.line(format!(
            "private ServerResponse<?> {handler_fn}(ServerRequest request) {{"
        ));
        h.indent();

        let has_form_urlencoded = matches!(
            op.body.as_ref().map(|b| b.kind),
            Some(BodyKind::FormUrlEncoded)
        );
        let has_multipart = matches!(op.body.as_ref().map(|b| b.kind), Some(BodyKind::Multipart));
        if has_form_urlencoded {
            h.line(
                "java.util.Map<String, java.util.List<String>> formParams = request.formParams();",
            );
        }
        if has_multipart {
            h.line("java.util.List<ServerRequest.MultipartPart> multipartParts = request.multipartParts();");
        }

        for p in &params {
            match p.slot {
                OpSlot::Param(raw) => {
                    let pname = &p.name;
                    let jtype = &p.jtype;
                    let key_lit = dq_string(&raw.name);
                    match raw.location {
                        ParamLocation::Path => {
                            let raw_var = format!("__raw_{pname}");
                            h.line(format!("String {raw_var} = request.pathParam({key_lit});"));
                            if p.required {
                                h.line(format!("if ({raw_var} == null) {{"));
                                h.line(format!(
                                    "    throw ApiServerException.badRequest({});",
                                    dq_string(&format!(
                                        "Missing required path parameter '{}'",
                                        raw.name
                                    ))
                                ));
                                h.line("}");
                            }
                            let parsed = parse_scalar_expr(
                                ctx,
                                &p.ty,
                                &raw.name,
                                &raw_var,
                                api_enum_owners,
                                0,
                            );
                            h.line(format!(
                                "{jtype} {pname} = ({raw_var} == null) ? null : {parsed};"
                            ));
                        }
                        ParamLocation::Query => {
                            if let TypeKind::Array(inner) = &p.ty.kind {
                                let raw_var = format!("__raw_{pname}");
                                let delim_lit = match raw.delimiter() {
                                    Some(sep) => dq_string(sep),
                                    None => "null".to_string(),
                                };
                                h.line(format!(
                                    "java.util.List<String> {raw_var} = request.queryParams({key_lit});"
                                ));
                                if p.required {
                                    h.line(format!("if ({raw_var}.isEmpty()) {{"));
                                    h.line(format!(
                                        "    throw ApiServerException.badRequest({});",
                                        dq_string(&format!(
                                            "Missing required query parameter '{}'",
                                            raw.name
                                        ))
                                    ));
                                    h.line("}");
                                }
                                let item_conv = parse_scalar_expr(
                                    ctx,
                                    inner,
                                    &raw.name,
                                    "item",
                                    api_enum_owners,
                                    1,
                                );
                                h.line(format!(
                                    "{jtype} {pname} = {raw_var}.isEmpty() ? null : ServerRequest.parseList({raw_var}, {delim_lit}, item -> {item_conv});"
                                ));
                            } else {
                                let raw_var = format!("__raw_{pname}");
                                h.line(format!(
                                    "String {raw_var} = request.queryParam({key_lit});"
                                ));
                                if p.required {
                                    h.line(format!("if ({raw_var} == null) {{"));
                                    h.line(format!(
                                        "    throw ApiServerException.badRequest({});",
                                        dq_string(&format!(
                                            "Missing required query parameter '{}'",
                                            raw.name
                                        ))
                                    ));
                                    h.line("}");
                                }
                                let parsed = parse_scalar_expr(
                                    ctx,
                                    &p.ty,
                                    &raw.name,
                                    &raw_var,
                                    api_enum_owners,
                                    0,
                                );
                                h.line(format!(
                                    "{jtype} {pname} = ({raw_var} == null) ? null : {parsed};"
                                ));
                            }
                        }
                        ParamLocation::Header => {
                            let raw_var = format!("__raw_{pname}");
                            h.line(format!("String {raw_var} = request.header({key_lit});"));
                            if p.required {
                                h.line(format!("if ({raw_var} == null) {{"));
                                h.line(format!(
                                    "    throw ApiServerException.badRequest({});",
                                    dq_string(&format!(
                                        "Missing required header parameter '{}'",
                                        raw.name
                                    ))
                                ));
                                h.line("}");
                            }
                            let parsed = parse_scalar_expr(
                                ctx,
                                &p.ty,
                                &raw.name,
                                &raw_var,
                                api_enum_owners,
                                0,
                            );
                            h.line(format!(
                                "{jtype} {pname} = ({raw_var} == null) ? null : {parsed};"
                            ));
                        }
                        ParamLocation::Cookie => {
                            let raw_var = format!("__raw_{pname}");
                            h.line(format!("String {raw_var} = request.cookie({key_lit});"));
                            if p.required {
                                h.line(format!("if ({raw_var} == null) {{"));
                                h.line(format!(
                                    "    throw ApiServerException.badRequest({});",
                                    dq_string(&format!(
                                        "Missing required cookie parameter '{}'",
                                        raw.name
                                    ))
                                ));
                                h.line("}");
                            }
                            let parsed = parse_scalar_expr(
                                ctx,
                                &p.ty,
                                &raw.name,
                                &raw_var,
                                api_enum_owners,
                                0,
                            );
                            h.line(format!(
                                "{jtype} {pname} = ({raw_var} == null) ? null : {parsed};"
                            ));
                        }
                    }
                }
                OpSlot::Body(b) => {
                    let pname = &p.name;
                    let jtype = &p.jtype;
                    match b.kind {
                        BodyKind::Binary => {
                            h.line(format!("byte[] {pname} = request.bodyBytes();"));
                            if p.required {
                                h.line(format!("if ({pname} == null || {pname}.length == 0) {{"));
                                h.line("    throw ApiServerException.badRequest(\"Missing required binary request body\");");
                                h.line("}");
                            }
                        }
                        BodyKind::Text => {
                            h.line(format!("String {pname} = request.bodyString();"));
                            if p.required {
                                h.line(format!("if ({pname} == null || {pname}.isEmpty()) {{"));
                                h.line("    throw ApiServerException.badRequest(\"Missing required text request body\");");
                                h.line("}");
                            }
                        }
                        _ => {
                            h.line("String rawBody = request.bodyString();");
                            if p.required {
                                h.line("if (rawBody == null || rawBody.isBlank()) {");
                                h.line("    throw ApiServerException.badRequest(\"Missing required JSON request body\");");
                                h.line("}");
                            }
                            h.line(format!("{jtype} {pname} = null;"));
                            h.line("if (rawBody != null && !rawBody.isBlank()) {");
                            h.indent();
                            h.line("try {");
                            h.indent();
                            h.line("Object parsed = JsonSupport.parse(rawBody);");
                            let conv = ctx.decode_json_expr(
                                &p.ty,
                                "parsed",
                                true,
                                Some(api_enum_owners),
                                0,
                            );
                            h.line(format!("{pname} = {conv};"));
                            h.dedent();
                            h.line("} catch (RuntimeException ex) {");
                            h.indent();
                            h.line("throw ApiServerException.badRequest(\"Invalid JSON request body: \" + ex.getMessage());");
                            h.dedent();
                            h.line("}");
                            h.dedent();
                            h.line("}");
                        }
                    }
                }
                OpSlot::Form(f) => {
                    let pname = &p.name;
                    let jtype = &p.jtype;
                    let key_lit = dq_string(&f.name);
                    if has_multipart {
                        if f.is_file {
                            match &f.ty.kind {
                                TypeKind::Array(_) => {
                                    h.line(format!(
                                        "java.util.List<byte[]> {pname} = ServerRequest.multipartFiles(multipartParts, {key_lit});"
                                    ));
                                    if p.required {
                                        h.line(format!("if ({pname}.isEmpty()) {{"));
                                        h.line(format!(
                                            "    throw ApiServerException.badRequest({});",
                                            dq_string(&format!(
                                                "Missing required multipart file '{}'",
                                                f.name
                                            ))
                                        ));
                                        h.line("}");
                                    }
                                }
                                _ => {
                                    h.line(format!(
                                        "byte[] {pname} = ServerRequest.multipartFile(multipartParts, {key_lit});"
                                    ));
                                    if p.required {
                                        h.line(format!("if ({pname} == null) {{"));
                                        h.line(format!(
                                            "    throw ApiServerException.badRequest({});",
                                            dq_string(&format!(
                                                "Missing required multipart file '{}'",
                                                f.name
                                            ))
                                        ));
                                        h.line("}");
                                    }
                                }
                            }
                        } else {
                            let raw_var = format!("__raw_{pname}");
                            h.line(format!(
                                "String {raw_var} = ServerRequest.multipartText(multipartParts, {key_lit});"
                            ));
                            if p.required {
                                h.line(format!("if ({raw_var} == null) {{"));
                                h.line(format!(
                                    "    throw ApiServerException.badRequest({});",
                                    dq_string(&format!("Missing required form field '{}'", f.name))
                                ));
                                h.line("}");
                            }
                            let parsed = parse_scalar_expr(
                                ctx,
                                &p.ty,
                                &f.name,
                                &raw_var,
                                api_enum_owners,
                                0,
                            );
                            h.line(format!(
                                "{jtype} {pname} = ({raw_var} == null) ? null : {parsed};"
                            ));
                        }
                    } else {
                        let raw_var = format!("__raw_{pname}");
                        if let TypeKind::Array(inner) = &p.ty.kind {
                            h.line(format!(
                                "java.util.List<String> {raw_var} = formParams.getOrDefault({key_lit}, java.util.List.of());"
                            ));
                            if p.required {
                                h.line(format!("if ({raw_var}.isEmpty()) {{"));
                                h.line(format!(
                                    "    throw ApiServerException.badRequest({});",
                                    dq_string(&format!("Missing required form field '{}'", f.name))
                                ));
                                h.line("}");
                            }
                            let item_conv =
                                parse_scalar_expr(ctx, inner, &f.name, "item", api_enum_owners, 1);
                            h.line(format!(
                                "{jtype} {pname} = {raw_var}.isEmpty() ? null : ServerRequest.parseList({raw_var}, null, item -> {item_conv});"
                            ));
                        } else {
                            h.line(format!(
                                "String {raw_var} = ServerRequest.firstValue(formParams, {key_lit});"
                            ));
                            if p.required {
                                h.line(format!("if ({raw_var} == null) {{"));
                                h.line(format!(
                                    "    throw ApiServerException.badRequest({});",
                                    dq_string(&format!("Missing required form field '{}'", f.name))
                                ));
                                h.line("}");
                            }
                            let parsed = parse_scalar_expr(
                                ctx,
                                &p.ty,
                                &f.name,
                                &raw_var,
                                api_enum_owners,
                                0,
                            );
                            h.line(format!(
                                "{jtype} {pname} = ({raw_var} == null) ? null : {parsed};"
                            ));
                        }
                    }
                }
            }
        }

        let mut call_args: Vec<String> = params.iter().map(|p| p.name.clone()).collect();
        call_args.push("request".to_string());
        h.line(format!(
            "return this.service.{mname}({});",
            call_args.join(", ")
        ));
        h.dedent();
        h.line("}");
        h.dedent();
        handler_blocks.push(h.finish());
    }

    // Owned API-level inline enums live inside the Service interface
    for (owner, nested, def) in api_enum_owners.values() {
        if owner == svc_name {
            ctx.emit_enum(&mut svc, nested, &def.values);
        }
    }

    svc.dedent();
    svc.line("}");

    ctrl.dedent();
    ctrl.line("}");
    for block in handler_blocks {
        ctrl.blank();
        ctrl.raw(&block);
    }
    ctrl.dedent();
    ctrl.line("}");

    (svc.finish(), ctrl.finish(), methods)
}

fn auth_credentials_java(ctx: &JavaCtx) -> String {
    let mut c = Code::new("    ");
    ctx.header(&mut c);
    c.line(format!("package {};", ctx.base_pkg));
    c.blank();
    c.raw(
        r#"/**
 * Extracted authentication credentials for an incoming HTTP request.
 */
public record AuthCredentials(
    String scheme,
    String type,
    String token,
    String username,
    String password,
    String apiKey
) {}
"#,
    );
    c.finish()
}

fn security_schemes_java(ctx: &JavaCtx, ir: &Ir) -> String {
    let mut c = Code::new("    ");
    ctx.header(&mut c);
    c.line(format!("package {};", ctx.base_pkg));
    c.blank();
    c.raw(
        r#"import java.nio.charset.StandardCharsets;
import java.util.Base64;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

/**
 * OpenAPI security scheme metadata and pluggable request authenticator.
 */
public final class SecuritySchemes {
    private SecuritySchemes() {}

    public record SchemeInfo(String name, String type, String keyName, String location) {}

    @FunctionalInterface
    public interface ServerAuthenticator {
        AuthCredentials authenticate(ServerRequest request, List<String> requiredSchemes);
    }

    public static final Map<String, SchemeInfo> SCHEMES;
    static {
        Map<String, SchemeInfo> map = new LinkedHashMap<>();
"#,
    );
    for (name, scheme) in &ir.security_schemes {
        let (kind, key_name, loc) = match scheme {
            SecurityScheme::Bearer { .. } => ("bearer", "Authorization", "header"),
            SecurityScheme::OAuth2 | SecurityScheme::OpenIdConnect => {
                ("oauth2", "Authorization", "header")
            }
            SecurityScheme::Basic => ("basic", "Authorization", "header"),
            SecurityScheme::ApiKey { name: k, location } => {
                ("api_key", k.as_str(), location.as_str())
            }
        };
        c.line(format!(
            "        map.put({n}, new SchemeInfo({n}, {k}, {kn}, {l}));",
            n = dq_string(name),
            k = dq_string(kind),
            kn = dq_string(key_name),
            l = dq_string(loc),
        ));
    }
    c.raw(
        r#"        SCHEMES = Collections.unmodifiableMap(map);
    }

    /**
     * Default authenticator: extracts credentials matching any of the operation's declared
     * security schemes. Respects {@code security: []} (empty list = public route).
     * When {@code strict} is {@code true}, rejects missing credentials with HTTP 401.
     */
    public static ServerAuthenticator defaultAuthenticator(boolean strict) {
        return (request, requiredSchemes) -> {
            if (requiredSchemes == null || requiredSchemes.isEmpty()) {
                return null;
            }
            for (String schemeName : requiredSchemes) {
                SchemeInfo info = SCHEMES.get(schemeName);
                if (info == null) {
                    continue;
                }
                switch (info.type()) {
                    case "bearer", "oauth2" -> {
                        String authz = request.header("Authorization");
                        if (authz != null && authz.regionMatches(true, 0, "Bearer ", 0, 7)) {
                            String tok = authz.substring(7).trim();
                            if (!tok.isEmpty()) {
                                return new AuthCredentials(schemeName, info.type(), tok, null, null, null);
                            }
                        }
                    }
                    case "basic" -> {
                        String authz = request.header("Authorization");
                        if (authz != null && authz.regionMatches(true, 0, "Basic ", 0, 6)) {
                            try {
                                String decoded = new String(
                                    Base64.getDecoder().decode(authz.substring(6).trim()),
                                    StandardCharsets.UTF_8
                                );
                                int idx = decoded.indexOf(':');
                                String user = idx >= 0 ? decoded.substring(0, idx) : decoded;
                                String pass = idx >= 0 ? decoded.substring(idx + 1) : "";
                                return new AuthCredentials(schemeName, "basic", null, user, pass, null);
                            } catch (IllegalArgumentException ignored) {
                                // Invalid Base64; continue trying other schemes
                            }
                        }
                    }
                    case "api_key" -> {
                        String val = switch (info.location()) {
                            case "query" -> request.queryParam(info.keyName());
                            case "cookie" -> request.cookie(info.keyName());
                            default -> request.header(info.keyName());
                        };
                        if (val != null && !val.isEmpty()) {
                            return new AuthCredentials(schemeName, "api_key", null, null, null, val);
                        }
                    }
                    default -> {}
                }
            }
            if (strict) {
                throw ApiServerException.unauthorized("Missing or invalid authentication credentials");
            }
            return null;
        };
    }
}
"#,
    );
    c.finish()
}

fn api_server_exception_java(ctx: &JavaCtx) -> String {
    let mut c = Code::new("    ");
    ctx.header(&mut c);
    c.line(format!("package {};", ctx.base_pkg));
    c.blank();
    c.raw(
        r#"import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

/**
 * Typed HTTP error exception automatically serialized by {@link ApiRouter}.
 */
public class ApiServerException extends RuntimeException {
    private final int statusCode;
    private final Object errorBody;
    private final Map<String, List<String>> headers;

    public ApiServerException(int statusCode, String message) {
        this(statusCode, message, defaultBody(statusCode, message), Collections.emptyMap());
    }

    public ApiServerException(int statusCode, String message, Object errorBody) {
        this(statusCode, message, errorBody, Collections.emptyMap());
    }

    public ApiServerException(int statusCode, String message, Object errorBody, Map<String, List<String>> headers) {
        super(message);
        this.statusCode = statusCode;
        this.errorBody = errorBody != null ? errorBody : defaultBody(statusCode, message);
        this.headers = headers == null ? Collections.emptyMap() : headers;
    }

    private static Map<String, Object> defaultBody(int statusCode, String message) {
        Map<String, Object> m = new LinkedHashMap<>();
        m.put("status", statusCode);
        m.put("error", message == null ? "" : message);
        return m;
    }

    public int getStatusCode() {
        return this.statusCode;
    }

    public Object getErrorBody() {
        return this.errorBody;
    }

    public Map<String, List<String>> getHeaders() {
        return this.headers;
    }

    public static ApiServerException of(int statusCode, Object body) {
        return new ApiServerException(statusCode, "HTTP " + statusCode, body);
    }

    public static ApiServerException badRequest(String message) {
        return new ApiServerException(400, message);
    }

    public static ApiServerException unauthorized(String message) {
        return new ApiServerException(401, message);
    }

    public static ApiServerException forbidden(String message) {
        return new ApiServerException(403, message);
    }

    public static ApiServerException notFound(String message) {
        return new ApiServerException(404, message);
    }

    public static ApiServerException methodNotAllowed(String message, String allowHeader) {
        Map<String, List<String>> h = new LinkedHashMap<>();
        if (allowHeader != null && !allowHeader.isEmpty()) {
            h.put("Allow", List.of(allowHeader));
        }
        return new ApiServerException(405, message, defaultBody(405, message), h);
    }

    public static ApiServerException conflict(String message) {
        return new ApiServerException(409, message);
    }

    public static ApiServerException unprocessableEntity(String message) {
        return new ApiServerException(422, message);
    }

    public static ApiServerException internalError(String message) {
        return new ApiServerException(500, message);
    }

    public static ApiServerException notImplemented(String message) {
        return new ApiServerException(501, message);
    }
}
"#,
    );
    c.finish()
}

fn server_response_java(ctx: &JavaCtx) -> String {
    let mut c = Code::new("    ");
    ctx.header(&mut c);
    c.line(format!("package {};", ctx.base_pkg));
    c.blank();
    c.raw(
        r#"import java.util.ArrayList;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

/**
 * Typed HTTP server response wrapper returned by generated {@code *ApiService} methods.
 */
public final class ServerResponse<T> {
    private final int statusCode;
    private final T body;
    private final String contentType;
    private final Map<String, List<String>> headers;

    public ServerResponse(int statusCode, T body, String contentType, Map<String, List<String>> headers) {
        this.statusCode = statusCode;
        this.body = body;
        this.contentType = contentType;
        this.headers = new LinkedHashMap<>();
        if (headers != null) {
            for (Map.Entry<String, List<String>> e : headers.entrySet()) {
                this.headers.put(e.getKey(), new ArrayList<>(e.getValue()));
            }
        }
    }

    public int statusCode() {
        return this.statusCode;
    }

    public T body() {
        return this.body;
    }

    public String contentType() {
        return this.contentType;
    }

    public Map<String, List<String>> headers() {
        return Collections.unmodifiableMap(this.headers);
    }

    public ServerResponse<T> withHeader(String name, String value) {
        this.headers.computeIfAbsent(name, k -> new ArrayList<>()).add(value);
        return this;
    }

    public static <T> ServerResponse<T> ok(T body) {
        return new ServerResponse<>(200, body, "application/json; charset=utf-8", null);
    }

    public static <T> ServerResponse<T> created(T body) {
        return new ServerResponse<>(201, body, "application/json; charset=utf-8", null);
    }

    public static ServerResponse<Void> noContent() {
        return new ServerResponse<>(204, null, null, null);
    }

    public static <T> ServerResponse<T> of(int statusCode, T body) {
        return new ServerResponse<>(statusCode, body, "application/json; charset=utf-8", null);
    }

    public static <T> ServerResponse<T> json(int statusCode, T body) {
        return new ServerResponse<>(statusCode, body, "application/json; charset=utf-8", null);
    }

    public static ServerResponse<String> text(int statusCode, String text) {
        return new ServerResponse<>(statusCode, text, "text/plain; charset=utf-8", null);
    }

    public static ServerResponse<byte[]> bytes(int statusCode, String contentType, byte[] data) {
        return new ServerResponse<>(
            statusCode,
            data,
            contentType != null ? contentType : "application/octet-stream",
            null
        );
    }
}
"#,
    );
    c.finish()
}

fn server_request_java(ctx: &JavaCtx) -> String {
    let mut c = Code::new("    ");
    ctx.header(&mut c);
    c.line(format!("package {};", ctx.base_pkg));
    c.blank();
    c.raw(
        r#"import com.sun.net.httpserver.Headers;
import com.sun.net.httpserver.HttpExchange;
import java.io.IOException;
import java.io.InputStream;
import java.math.BigDecimal;
import java.net.URI;
import java.net.URLDecoder;
import java.nio.charset.StandardCharsets;
import java.time.LocalDate;
import java.time.OffsetDateTime;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Base64;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.UUID;
import java.util.function.Function;

/**
 * Typed view over an incoming JDK {@link HttpExchange} with path/query/header/cookie/body/multipart extraction.
 */
public final class ServerRequest {
    public record MultipartPart(String name, String filename, String contentType, byte[] data) {}

    private final HttpExchange exchange;
    private final String method;
    private final String path;
    private final String rawQuery;
    private final Map<String, String> pathParams;
    private final Map<String, List<String>> queryParams;
    private final Map<String, String> cookies;
    private final byte[] bodyBytes;
    private AuthCredentials auth;

    public ServerRequest(HttpExchange exchange, Map<String, String> pathParams) throws IOException {
        this.exchange = exchange;
        this.method = exchange.getRequestMethod().toUpperCase(Locale.ROOT);
        URI uri = exchange.getRequestURI();
        this.path = uri.getPath() == null ? "/" : uri.getPath();
        this.rawQuery = uri.getRawQuery();
        this.pathParams = pathParams == null ? Collections.emptyMap() : Collections.unmodifiableMap(pathParams);
        this.queryParams = parseQueryString(this.rawQuery);
        this.cookies = parseCookies(exchange.getRequestHeaders());
        try (InputStream is = exchange.getRequestBody()) {
            this.bodyBytes = is == null ? new byte[0] : is.readAllBytes();
        }
    }

    public HttpExchange exchange() {
        return this.exchange;
    }

    public String method() {
        return this.method;
    }

    public String path() {
        return this.path;
    }

    public String rawQuery() {
        return this.rawQuery;
    }

    public AuthCredentials auth() {
        return this.auth;
    }

    void setAuth(AuthCredentials auth) {
        this.auth = auth;
    }

    public String pathParam(String name) {
        return this.pathParams.get(name);
    }

    public Map<String, String> pathParams() {
        return this.pathParams;
    }

    public String queryParam(String name) {
        List<String> values = this.queryParams.get(name);
        return (values == null || values.isEmpty()) ? null : values.get(0);
    }

    public List<String> queryParams(String name) {
        List<String> values = this.queryParams.get(name);
        return values == null ? Collections.emptyList() : Collections.unmodifiableList(values);
    }

    public String header(String name) {
        Headers h = this.exchange.getRequestHeaders();
        String direct = h.getFirst(name);
        if (direct != null) {
            return direct;
        }
        for (Map.Entry<String, List<String>> e : h.entrySet()) {
            if (e.getKey() != null && e.getKey().equalsIgnoreCase(name) && !e.getValue().isEmpty()) {
                return e.getValue().get(0);
            }
        }
        return null;
    }

    public String cookie(String name) {
        return this.cookies.get(name);
    }

    public byte[] bodyBytes() {
        return this.bodyBytes;
    }

    public String bodyString() {
        return new String(this.bodyBytes, StandardCharsets.UTF_8);
    }

    public Object bodyJson() {
        return JsonSupport.parse(bodyString());
    }

    public Map<String, List<String>> formParams() {
        return parseQueryString(bodyString());
    }

    public List<MultipartPart> multipartParts() {
        String ctype = header("Content-Type");
        if (ctype == null) {
            return Collections.emptyList();
        }
        String boundary = null;
        for (String piece : ctype.split(";")) {
            String trimmed = piece.trim();
            if (trimmed.toLowerCase(Locale.ROOT).startsWith("boundary=")) {
                boundary = trimmed.substring(9).trim();
                if (boundary.startsWith("\"") && boundary.endsWith("\"") && boundary.length() >= 2) {
                    boundary = boundary.substring(1, boundary.length() - 1);
                }
                break;
            }
        }
        if (boundary == null || boundary.isEmpty()) {
            return Collections.emptyList();
        }
        return parseMultipart(this.bodyBytes, boundary);
    }

    // --------------------------------------------------------- static helpers
    public static String firstValue(Map<String, List<String>> map, String key) {
        List<String> vals = map.get(key);
        return (vals == null || vals.isEmpty()) ? null : vals.get(0);
    }

    public static String multipartText(List<MultipartPart> parts, String name) {
        for (MultipartPart p : parts) {
            if (name.equals(p.name())) {
                return new String(p.data(), StandardCharsets.UTF_8);
            }
        }
        return null;
    }

    public static byte[] multipartFile(List<MultipartPart> parts, String name) {
        for (MultipartPart p : parts) {
            if (name.equals(p.name())) {
                return p.data();
            }
        }
        return null;
    }

    public static List<byte[]> multipartFiles(List<MultipartPart> parts, String name) {
        List<byte[]> out = new ArrayList<>();
        for (MultipartPart p : parts) {
            if (name.equals(p.name())) {
                out.add(p.data());
            }
        }
        return out;
    }

    public static <T> List<T> parseList(List<String> rawValues, String delimiter, Function<String, T> parser) {
        List<T> out = new ArrayList<>();
        for (String raw : rawValues) {
            if (raw == null) {
                continue;
            }
            if (delimiter != null && !delimiter.isEmpty()) {
                for (String piece : raw.split(java.util.regex.Pattern.quote(delimiter), -1)) {
                    if (!piece.isEmpty()) {
                        out.add(parser.apply(piece));
                    }
                }
            } else {
                out.add(parser.apply(raw));
            }
        }
        return out;
    }

    public static Integer parseInteger(String name, String raw) {
        try {
            return Integer.valueOf(raw.trim());
        } catch (RuntimeException ex) {
            throw ApiServerException.badRequest("Invalid integer parameter '" + name + "': " + raw);
        }
    }

    public static Long parseLong(String name, String raw) {
        try {
            return Long.valueOf(raw.trim());
        } catch (RuntimeException ex) {
            throw ApiServerException.badRequest("Invalid long parameter '" + name + "': " + raw);
        }
    }

    public static Float parseFloat(String name, String raw) {
        try {
            return Float.valueOf(raw.trim());
        } catch (RuntimeException ex) {
            throw ApiServerException.badRequest("Invalid float parameter '" + name + "': " + raw);
        }
    }

    public static Double parseDouble(String name, String raw) {
        try {
            return Double.valueOf(raw.trim());
        } catch (RuntimeException ex) {
            throw ApiServerException.badRequest("Invalid number parameter '" + name + "': " + raw);
        }
    }

    public static Boolean parseBoolean(String name, String raw) {
        String s = raw.trim().toLowerCase(Locale.ROOT);
        if ("true".equals(s) || "1".equals(s)) {
            return Boolean.TRUE;
        }
        if ("false".equals(s) || "0".equals(s)) {
            return Boolean.FALSE;
        }
        throw ApiServerException.badRequest("Invalid boolean parameter '" + name + "': " + raw);
    }

    public static LocalDate parseLocalDate(String name, String raw) {
        try {
            String s = raw.trim();
            return s.length() > 10 ? LocalDate.parse(s.substring(0, 10)) : LocalDate.parse(s);
        } catch (RuntimeException ex) {
            throw ApiServerException.badRequest("Invalid date parameter '" + name + "': " + raw);
        }
    }

    public static OffsetDateTime parseOffsetDateTime(String name, String raw) {
        try {
            return OffsetDateTime.parse(raw.trim());
        } catch (RuntimeException ex) {
            throw ApiServerException.badRequest("Invalid date-time parameter '" + name + "': " + raw);
        }
    }

    public static UUID parseUuid(String name, String raw) {
        try {
            return UUID.fromString(raw.trim());
        } catch (RuntimeException ex) {
            throw ApiServerException.badRequest("Invalid UUID parameter '" + name + "': " + raw);
        }
    }

    public static BigDecimal parseBigDecimal(String name, String raw) {
        try {
            return new BigDecimal(raw.trim());
        } catch (RuntimeException ex) {
            throw ApiServerException.badRequest("Invalid decimal parameter '" + name + "': " + raw);
        }
    }

    public static byte[] parseBytes(String name, String raw) {
        try {
            return Base64.getDecoder().decode(raw.trim());
        } catch (RuntimeException ex) {
            return raw.getBytes(StandardCharsets.UTF_8);
        }
    }

    public static Map<String, List<String>> parseQueryString(String rawQuery) {
        if (rawQuery == null || rawQuery.isEmpty()) {
            return Collections.emptyMap();
        }
        Map<String, List<String>> out = new LinkedHashMap<>();
        for (String pair : rawQuery.split("&")) {
            if (pair.isEmpty()) {
                continue;
            }
            int eq = pair.indexOf('=');
            String key = urlDecode(eq >= 0 ? pair.substring(0, eq) : pair);
            String val = eq >= 0 ? urlDecode(pair.substring(eq + 1)) : "";
            out.computeIfAbsent(key, k -> new ArrayList<>()).add(val);
        }
        return out;
    }

    private static Map<String, String> parseCookies(Headers headers) {
        List<String> cookieHeaders = headers.get("Cookie");
        if (cookieHeaders == null || cookieHeaders.isEmpty()) {
            return Collections.emptyMap();
        }
        Map<String, String> out = new LinkedHashMap<>();
        for (String header : cookieHeaders) {
            for (String pair : header.split(";")) {
                int eq = pair.indexOf('=');
                if (eq > 0) {
                    String k = pair.substring(0, eq).trim();
                    String v = urlDecode(pair.substring(eq + 1).trim());
                    out.put(k, v);
                }
            }
        }
        return out;
    }

    public static String urlDecode(String value) {
        return URLDecoder.decode(value, StandardCharsets.UTF_8);
    }

    private static List<MultipartPart> parseMultipart(byte[] body, String boundary) {
        byte[] delim = ("--" + boundary).getBytes(StandardCharsets.ISO_8859_1);
        List<MultipartPart> parts = new ArrayList<>();
        int pos = indexOfBytes(body, delim, 0);
        while (pos >= 0) {
            pos += delim.length;
            if (pos + 1 < body.length && body[pos] == '-' && body[pos + 1] == '-') {
                break;
            }
            if (pos + 1 < body.length && body[pos] == '\r' && body[pos + 1] == '\n') {
                pos += 2;
            }
            int next = indexOfBytes(body, delim, pos);
            if (next < 0) {
                break;
            }
            int partEnd = next;
            if (partEnd >= 2 && body[partEnd - 2] == '\r' && body[partEnd - 1] == '\n') {
                partEnd -= 2;
            }
            byte[] headerSep = new byte[] { '\r', '\n', '\r', '\n' };
            int headerEnd = indexOfBytes(body, headerSep, pos);
            if (headerEnd >= 0 && headerEnd < partEnd) {
                String hdrBlock = new String(body, pos, headerEnd - pos, StandardCharsets.UTF_8);
                byte[] data = Arrays.copyOfRange(body, headerEnd + 4, partEnd);
                String name = null;
                String filename = null;
                String contentType = "application/octet-stream";
                for (String line : hdrBlock.split("\r\n")) {
                    int colon = line.indexOf(':');
                    if (colon <= 0) {
                        continue;
                    }
                    String hk = line.substring(0, colon).trim().toLowerCase(Locale.ROOT);
                    String hv = line.substring(colon + 1).trim();
                    if ("content-disposition".equals(hk)) {
                        name = extractQuotedParam(hv, "name");
                        filename = extractQuotedParam(hv, "filename");
                    } else if ("content-type".equals(hk)) {
                        contentType = hv;
                    }
                }
                if (name != null) {
                    parts.add(new MultipartPart(name, filename, contentType, data));
                }
            }
            pos = next;
        }
        return parts;
    }

    private static String extractQuotedParam(String header, String key) {
        String needle = key + "=\"";
        int idx = header.indexOf(needle);
        if (idx < 0) {
            return null;
        }
        int start = idx + needle.length();
        int end = header.indexOf('"', start);
        return end > start ? header.substring(start, end) : null;
    }

    private static int indexOfBytes(byte[] haystack, byte[] needle, int from) {
        outer:
        for (int i = from; i <= haystack.length - needle.length; i++) {
            for (int j = 0; j < needle.length; j++) {
                if (haystack[i + j] != needle[j]) {
                    continue outer;
                }
            }
            return i;
        }
        return -1;
    }
}
"#,
    );
    c.finish()
}

fn api_router_java(ctx: &JavaCtx) -> String {
    let mut c = Code::new("    ");
    ctx.header(&mut c);
    c.line(format!("package {};", ctx.base_pkg));
    c.blank();
    c.raw(
        r#"import com.sun.net.httpserver.HttpExchange;
import com.sun.net.httpserver.HttpHandler;
import java.io.IOException;
import java.io.OutputStream;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.Set;

/**
 * Zero-dependency OpenAPI route dispatcher implementing JDK {@link HttpHandler}.
 * Matches static literal segments ahead of parameterized {@code {param}} segments,
 * dispatches typed handlers, enforces optional security schemes, and serializes JSON/text/binary responses.
 */
public final class ApiRouter implements HttpHandler {
    @FunctionalInterface
    public interface RouteRegistrar {
        void registerRoutes(ApiRouter router);
    }

    @FunctionalInterface
    public interface RouteHandler {
        ServerResponse<?> handle(ServerRequest request) throws Exception;
    }

    private record Segment(boolean isParam, String literalOrName) {}

    private record RouteEntry(
        String method,
        String template,
        List<Segment> segments,
        int staticSegmentCount,
        List<String> securitySchemes,
        RouteHandler handler
    ) {}

    private final List<RouteEntry> routes = new ArrayList<>();
    private SecuritySchemes.ServerAuthenticator authenticator = SecuritySchemes.defaultAuthenticator(false);
    private String basePath = "";

    public ApiRouter() {}

    public ApiRouter(RouteRegistrar... registrars) {
        for (RouteRegistrar reg : registrars) {
            if (reg != null) {
                reg.registerRoutes(this);
            }
        }
    }

    public ApiRouter registerAll(RouteRegistrar... registrars) {
        for (RouteRegistrar reg : registrars) {
            if (reg != null) {
                reg.registerRoutes(this);
            }
        }
        return this;
    }

    public ApiRouter withAuthenticator(SecuritySchemes.ServerAuthenticator authenticator) {
        this.authenticator = authenticator != null
            ? authenticator
            : SecuritySchemes.defaultAuthenticator(false);
        return this;
    }

    public ApiRouter withStrictAuth(boolean strict) {
        this.authenticator = SecuritySchemes.defaultAuthenticator(strict);
        return this;
    }

    public ApiRouter withBasePath(String basePath) {
        if (basePath == null || basePath.isBlank() || "/".equals(basePath.trim())) {
            this.basePath = "";
        } else {
            String trimmed = basePath.trim();
            if (!trimmed.startsWith("/")) {
                trimmed = "/" + trimmed;
            }
            while (trimmed.endsWith("/") && trimmed.length() > 1) {
                trimmed = trimmed.substring(0, trimmed.length() - 1);
            }
            this.basePath = trimmed;
        }
        return this;
    }

    public void register(String method, String pathTemplate, List<String> securitySchemes, RouteHandler handler) {
        List<Segment> segs = compileTemplate(pathTemplate);
        int statics = 0;
        for (Segment s : segs) {
            if (!s.isParam()) {
                statics++;
            }
        }
        this.routes.add(new RouteEntry(
            method.toUpperCase(Locale.ROOT),
            pathTemplate,
            segs,
            statics,
            securitySchemes == null ? List.of() : List.copyOf(securitySchemes),
            handler
        ));
    }

    @Override
    public void handle(HttpExchange exchange) throws IOException {
        try {
            String method = exchange.getRequestMethod().toUpperCase(Locale.ROOT);
            String reqPath = exchange.getRequestURI().getRawPath();
            if (reqPath == null || reqPath.isEmpty()) {
                reqPath = "/";
            }
            if (!this.basePath.isEmpty() && reqPath.startsWith(this.basePath)) {
                String stripped = reqPath.substring(this.basePath.length());
                if (stripped.isEmpty() || stripped.startsWith("/")) {
                    reqPath = stripped.isEmpty() ? "/" : stripped;
                }
            }
            List<String> reqSegments = splitPath(reqPath);

            RouteEntry bestRoute = null;
            Map<String, String> bestParams = null;
            Set<String> allowedMethods = new LinkedHashSet<>();

            for (RouteEntry route : this.routes) {
                Map<String, String> matched = matchSegments(route.segments(), reqSegments);
                if (matched == null) {
                    continue;
                }
                allowedMethods.add(route.method());
                if (!route.method().equals(method)) {
                    continue;
                }
                if (bestRoute == null || route.staticSegmentCount() > bestRoute.staticSegmentCount()) {
                    bestRoute = route;
                    bestParams = matched;
                }
            }

            if (bestRoute == null) {
                if (!allowedMethods.isEmpty()) {
                    writeException(
                        exchange,
                        ApiServerException.methodNotAllowed(
                            "Method " + method + " not allowed for " + reqPath,
                            String.join(", ", allowedMethods)
                        )
                    );
                } else {
                    writeException(exchange, ApiServerException.notFound("Route not found: " + reqPath));
                }
                return;
            }

            ServerRequest request = new ServerRequest(exchange, bestParams);
            if (!bestRoute.securitySchemes().isEmpty() && this.authenticator != null) {
                AuthCredentials creds = this.authenticator.authenticate(request, bestRoute.securitySchemes());
                request.setAuth(creds);
            }
            ServerResponse<?> response = bestRoute.handler().handle(request);
            if (response == null) {
                response = ServerResponse.noContent();
            }
            writeResponse(exchange, response);
        } catch (ApiServerException ex) {
            writeException(exchange, ex);
        } catch (Exception ex) {
            writeException(exchange, ApiServerException.internalError(
                ex.getMessage() != null ? ex.getMessage() : ex.getClass().getSimpleName()
            ));
        } finally {
            exchange.close();
        }
    }

    private static void writeResponse(HttpExchange exchange, ServerResponse<?> response) throws IOException {
        for (Map.Entry<String, List<String>> h : response.headers().entrySet()) {
            for (String v : h.getValue()) {
                exchange.getResponseHeaders().add(h.getKey(), v);
            }
        }
        int status = response.statusCode();
        Object body = response.body();
        if (status == 204 || status == 304 || (body == null && response.contentType() == null)) {
            exchange.sendResponseHeaders(status, -1);
            return;
        }
        byte[] payload;
        String contentType = response.contentType();
        if (body instanceof byte[] raw) {
            payload = raw;
            if (contentType == null) {
                contentType = "application/octet-stream";
            }
        } else if (body instanceof String text && contentType != null && contentType.startsWith("text/")) {
            payload = text.getBytes(StandardCharsets.UTF_8);
        } else {
            payload = JsonSupport.stringify(body).getBytes(StandardCharsets.UTF_8);
            if (contentType == null) {
                contentType = "application/json; charset=utf-8";
            }
        }
        exchange.getResponseHeaders().set("Content-Type", contentType);
        exchange.sendResponseHeaders(status, payload.length);
        try (OutputStream os = exchange.getResponseBody()) {
            os.write(payload);
        }
    }

    private static void writeException(HttpExchange exchange, ApiServerException ex) throws IOException {
        for (Map.Entry<String, List<String>> h : ex.getHeaders().entrySet()) {
            for (String v : h.getValue()) {
                exchange.getResponseHeaders().add(h.getKey(), v);
            }
        }
        byte[] payload = JsonSupport.stringify(ex.getErrorBody()).getBytes(StandardCharsets.UTF_8);
        exchange.getResponseHeaders().set("Content-Type", "application/json; charset=utf-8");
        exchange.sendResponseHeaders(ex.getStatusCode(), payload.length);
        try (OutputStream os = exchange.getResponseBody()) {
            os.write(payload);
        }
    }

    private static List<Segment> compileTemplate(String template) {
        List<String> raw = splitPath(template);
        List<Segment> out = new ArrayList<>(raw.size());
        for (String seg : raw) {
            if (seg.startsWith("{") && seg.endsWith("}") && seg.length() >= 3) {
                out.add(new Segment(true, seg.substring(1, seg.length() - 1)));
            } else {
                out.add(new Segment(false, seg));
            }
        }
        return out;
    }

    private static List<String> splitPath(String path) {
        List<String> out = new ArrayList<>();
        for (String piece : path.split("/")) {
            if (!piece.isEmpty()) {
                out.add(piece);
            }
        }
        return out;
    }

    private static Map<String, String> matchSegments(List<Segment> pattern, List<String> actual) {
        if (pattern.size() != actual.size()) {
            return null;
        }
        Map<String, String> params = new LinkedHashMap<>();
        for (int i = 0; i < pattern.size(); i++) {
            Segment p = pattern.get(i);
            String a = actual.get(i);
            if (p.isParam()) {
                params.put(p.literalOrName(), ServerRequest.urlDecode(a));
            } else if (!p.literalOrName().equals(a)) {
                return null;
            }
        }
        return params;
    }
}
"#,
    );
    c.finish()
}

fn api_server_java(ctx: &JavaCtx) -> String {
    let mut c = Code::new("    ");
    ctx.header(&mut c);
    c.line(format!("package {};", ctx.base_pkg));
    c.blank();
    c.raw(
        r#"import com.sun.net.httpserver.HttpServer;
import java.io.IOException;
import java.net.InetSocketAddress;
import java.util.concurrent.Executors;

/**
 * Lightweight JDK 21 {@link HttpServer} wrapper backed by virtual threads.
 * Pass {@code port = 0} to bind an ephemeral OS-assigned port on {@code 127.0.0.1}.
 */
public final class ApiServer implements AutoCloseable {
    private final HttpServer server;
    private final String host;

    private ApiServer(HttpServer server, String host) {
        this.server = server;
        this.host = host;
    }

    public static ApiServer create(String host, int port, ApiRouter router) throws IOException {
        String bindHost = (host == null || host.isBlank()) ? "127.0.0.1" : host;
        HttpServer http = HttpServer.create(new InetSocketAddress(bindHost, port), 0);
        http.createContext("/", router);
        http.setExecutor(Executors.newVirtualThreadPerTaskExecutor());
        return new ApiServer(http, bindHost);
    }

    public void start() {
        this.server.start();
    }

    public void stop(int delaySeconds) {
        this.server.stop(delaySeconds);
    }

    public int port() {
        return this.server.getAddress().getPort();
    }

    public String baseUrl() {
        return "http://" + this.host + ":" + port();
    }

    @Override
    public void close() {
        stop(0);
    }
}
"#,
    );
    c.finish()
}

fn pom_xml(ir: &Ir, base_pkg: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<project xmlns="http://maven.apache.org/POM/4.0.0"
         xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"
         xsi:schemaLocation="http://maven.apache.org/POM/4.0.0 http://maven.apache.org/xsd/maven-4.0.0.xsd">
    <modelVersion>4.0.0</modelVersion>
    <groupId>{base_pkg}</groupId>
    <artifactId>openapi-java-server</artifactId>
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

fn readme_file(
    ir: &Ir,
    base_pkg: &str,
    ctx: &JavaCtx,
    service_names: &BTreeMap<String, String>,
    controller_names: &BTreeMap<String, String>,
) -> String {
    let mut s = format!(
        "# {} — Java 21 HTTP Server (`java-server`)\n\nGenerated by [openapi-generator-rs](https://github.com/louismarie/openapi-generator-rs) from OpenAPI document version `{}`.\n\nUses only the Java 21 standard library (`com.sun.net.httpserver.HttpServer`, JDK 21 virtual threads, Java `record` models, enums, and built-in `JsonSupport`) — zero external JAR dependencies.\n\n```java\n",
        ir.title, ir.version
    );
    s.push_str(&format!("import {base_pkg}.ApiRouter;\n"));
    s.push_str(&format!("import {base_pkg}.ApiServer;\n"));
    if let Some((tag, svc)) = service_names.iter().next() {
        let ctrl = controller_names
            .get(tag)
            .map(String::as_str)
            .unwrap_or("DefaultApiController");
        s.push_str(&format!(
            "import {base_pkg}.api.{ctrl};\nimport {base_pkg}.api.{svc};\n\nApiRouter router = new ApiRouter(new {ctrl}(new {svc}() {{}}));\nApiServer server = ApiServer.create(\"127.0.0.1\", 8080, router);\nserver.start();\n"
        ));
    }
    s.push_str("```\n\n## Models\n\n");
    for n in ctx.names.values() {
        s.push_str(&format!("- `{n}`\n"));
    }
    s
}

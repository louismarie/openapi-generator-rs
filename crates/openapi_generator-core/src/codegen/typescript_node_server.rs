//! `typescript-node-server` generator: idiomatic, strict, zero-dependency Node 22/24 TypeScript
//! HTTP server stub built directly on Node's built-in `node:http` (`IncomingMessage`,
//! `ServerResponse`, `createServer`).
//!
//! Emits typed models (`models/*.ts` with `FromJSON`/`ToJSON` including `readOnly` fields for
//! server responses), per-tag handler interfaces + route registrars (`apis/*Api.ts`), typed
//! path/query/header/cookie extraction & JSON body validation (`runtime.ts`), and the
//! `createRouter(handlers)` / `createServer(handlers)` entry point (`server.ts`).
//!
//! Verified with `tsc --noEmit --strict` and live Node HTTP cross-language interop tests.

use super::typescript_fetch::{api_class_name, method_name, Slot, Ts, TsParam};
use super::Code;
use crate::error::Result;
use crate::ir::*;
use crate::naming::{
    camel_case, comment_text, dedupe, pascal_case, starts_with_digit, ts_key, ts_property_name,
    ts_string,
};
use crate::{GeneratedSdk, GeneratorOptions};
use std::collections::{BTreeMap, BTreeSet};

const NODE_SERVER_RUNTIME_TS: &str = include_str!("assets/node_server_runtime.ts");

/// Symbols exported by `runtime.ts` and `server.ts`; models and API types must not collide.
const NODE_SERVER_EXPORTS: &[&str] = &[
    "ApiRouter",
    "BASE_PATH",
    "CreateServerOptions",
    "HandlerResponse",
    "HttpError",
    "IncomingMessage",
    "RequestContext",
    "RouteHandler",
    "Server",
    "ServerHandlers",
    "ServerResponse",
    "binaryResponse",
    "createRouter",
    "createServer",
    "created",
    "extractCookieParam",
    "extractHeaderParam",
    "extractPathParam",
    "extractQueryArray",
    "extractQueryParam",
    "jsonResponse",
    "mapValues",
    "noContent",
    "ok",
    "parseBinaryBody",
    "parseBooleanParam",
    "parseDateParam",
    "parseFormBody",
    "parseJsonBody",
    "parseNumberParam",
    "parseTextBody",
    "textResponse",
    "validateRequiredObject",
];

type OpPlan<'a> = (&'a Operation, String, Option<(String, bool)>);

pub fn generate(ir: &Ir, opts: &GeneratorOptions) -> Result<GeneratedSdk> {
    let ctx = Ts::new_with_options(ir, "../runtime", false, true, NODE_SERVER_EXPORTS);
    let mut files = BTreeMap::new();
    let banner = ctx.banner();

    files.insert(
        "runtime.ts".to_string(),
        NODE_SERVER_RUNTIME_TS
            .replace("{{BANNER}}", &banner)
            .replace("{{BASE_PATH}}", &format!("{:?}", ir.base_path)),
    );

    // Models (with readOnly properties included in ToJSON for server responses)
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

    // APIs (per-tag handler interfaces + route registrars)
    let groups = ir.operations_by_tag();
    let mut used_top_symbols: BTreeSet<String> = ctx
        .names
        .values()
        .cloned()
        .chain(ctx.enum_owner.keys().cloned())
        .chain(NODE_SERVER_EXPORTS.iter().map(|s| (*s).to_string()))
        .collect();

    let mut api_names: BTreeMap<String, String> = BTreeMap::new();
    let mut handler_names: BTreeMap<String, String> = BTreeMap::new();
    let mut register_fn_names: BTreeMap<String, String> = BTreeMap::new();
    let mut handler_prop_names: BTreeMap<String, String> = BTreeMap::new();
    let mut used_handler_props = BTreeSet::new();

    for tag in groups.keys() {
        let base_api = dedupe(&api_class_name(tag), &mut used_top_symbols);
        let handler_iface = dedupe(&format!("{base_api}Handler"), &mut used_top_symbols);
        let register_fn = dedupe(&format!("register{base_api}Routes"), &mut used_top_symbols);
        let prop = dedupe(&ts_property_name(&base_api), &mut used_handler_props);
        api_names.insert(tag.clone(), base_api);
        handler_names.insert(tag.clone(), handler_iface);
        register_fn_names.insert(tag.clone(), register_fn);
        handler_prop_names.insert(tag.clone(), prop);
    }

    let api_enum_owner = ctx.api_enum_owners(&groups, &api_names);
    for e in api_enum_owner.keys() {
        used_top_symbols.insert(e.clone());
    }

    // Plan request interface names and method names across all tags without collisions.
    let mut all_plans: BTreeMap<String, Vec<OpPlan<'_>>> = BTreeMap::new();
    for (tag, ops) in &groups {
        let mut used_methods = BTreeSet::new();
        let mut tag_plans = Vec::with_capacity(ops.len());
        for op in ops {
            let method = dedupe(&method_name(&op.operation_id), &mut used_methods);
            let params = ctx.op_params(op);
            let req_info = if params.is_empty() {
                None
            } else {
                let mut pascal = pascal_case(&op.operation_id);
                if pascal.is_empty() {
                    pascal = "Operation".to_string();
                } else if starts_with_digit(&pascal) {
                    pascal = format!("Op{pascal}");
                }
                let base_iface = if used_top_symbols.contains(&format!("{pascal}Request")) {
                    format!("{pascal}OperationRequest")
                } else {
                    format!("{pascal}Request")
                };
                let iface = dedupe(&base_iface, &mut used_top_symbols);
                let has_required = params.iter().any(|p| p.required);
                Some((iface, has_required))
            };
            tag_plans.push((*op, method, req_info));
        }
        all_plans.insert(tag.clone(), tag_plans);
    }

    let mut operations = BTreeMap::new();
    let mut api_index = Code::new("    ");
    api_index.line("/* tslint:disable */");
    api_index.line("/* eslint-disable */");

    for (tag, ops) in &groups {
        let class = api_names
            .get(tag)
            .cloned()
            .unwrap_or_else(|| "DefaultApi".to_string());
        let handler_iface = handler_names
            .get(tag)
            .cloned()
            .unwrap_or_else(|| "DefaultApiHandler".to_string());
        let register_fn = register_fn_names
            .get(tag)
            .cloned()
            .unwrap_or_else(|| "registerDefaultApiRoutes".to_string());
        let tag_plans = all_plans.get(tag).map(Vec::as_slice).unwrap_or(&[]);

        let (content, methods) = emit_api_handler_file(
            &ctx,
            &class,
            &handler_iface,
            &register_fn,
            ops,
            tag_plans,
            &api_enum_owner,
        );
        for (op_id, m) in methods {
            operations.insert(op_id, m);
        }
        files.insert(format!("apis/{class}.ts"), content);
        api_index.line(format!("export * from './{class}';"));
    }
    if !groups.is_empty() {
        files.insert("apis/index.ts".to_string(), api_index.finish());
    }

    // server.ts (`createRouter` + `createServer`)
    files.insert(
        "server.ts".to_string(),
        emit_server_file(
            &ctx,
            &groups,
            &api_names,
            &handler_names,
            &register_fn_names,
            &handler_prop_names,
        ),
    );

    // index.ts
    let mut index = Code::new("    ");
    index.line("/* tslint:disable */");
    index.line("/* eslint-disable */");
    index.line("export * from './runtime';");
    index.line("export * from './server';");
    if !groups.is_empty() {
        index.line("export * from './apis/index';");
    }
    if !ir.models.is_empty() {
        index.line("export * from './models/index';");
    }
    files.insert("index.ts".to_string(), index.finish());

    files.insert("package.json".to_string(), package_json(ir, opts));
    files.insert("tsconfig.json".to_string(), tsconfig_json());
    files.insert(
        "README.md".to_string(),
        readme_file(ir, &ctx, &groups, &handler_prop_names, &handler_names),
    );

    Ok(GeneratedSdk {
        target: "typescript-node-server".to_string(),
        files,
        models: ctx.names.clone(),
        operations,
        warnings: Vec::new(),
    })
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

fn emit_api_handler_file(
    ctx: &Ts<'_>,
    class: &str,
    handler_iface: &str,
    register_fn: &str,
    ops: &[&Operation],
    tag_plans: &[OpPlan<'_>],
    api_enum_owner: &BTreeMap<String, (String, InlineEnum)>,
) -> (String, Vec<(String, String)>) {
    let mut c = Code::new("    ");
    ctx.header(&mut c);

    // Collect referenced models, inline enums, and runtime helpers.
    let mut model_refs = BTreeSet::new();
    let mut model_from_json = BTreeSet::new();
    let mut model_to_json = BTreeSet::new();
    let mut inline_enums: Vec<&InlineEnum> = Vec::new();
    let mut uses_map_values = false;
    let mut rt_imports = BTreeSet::new();
    rt_imports.insert("ApiRouter");
    rt_imports.insert("HandlerResponse");
    rt_imports.insert("RequestContext");

    for op in ops {
        for p in &op.params {
            let mut r = Vec::new();
            p.ty.model_refs(&mut r);
            for m in r {
                model_refs.insert(m.to_string());
                model_from_json.insert(m.to_string());
            }
            p.ty.inline_enums(&mut inline_enums);
            uses_map_values = uses_map_values || ctx.uses_map_values(&p.ty);
            match p.location {
                ParamLocation::Path => {
                    rt_imports.insert("extractPathParam");
                }
                ParamLocation::Query => {
                    if matches!(p.ty.kind, TypeKind::Array(_)) {
                        rt_imports.insert("extractQueryArray");
                    } else {
                        rt_imports.insert("extractQueryParam");
                    }
                }
                ParamLocation::Header => {
                    rt_imports.insert("extractHeaderParam");
                }
                ParamLocation::Cookie => {
                    rt_imports.insert("extractCookieParam");
                }
            }
            collect_scalar_rt_imports(ctx, &p.ty, &mut rt_imports);
        }
        if let Some(b) = &op.body {
            match b.kind {
                BodyKind::Json => {
                    rt_imports.insert("parseJsonBody");
                    if let Some(t) = &b.ty {
                        let mut r = Vec::new();
                        t.model_refs(&mut r);
                        for m in r {
                            model_refs.insert(m.to_string());
                            model_from_json.insert(m.to_string());
                        }
                        t.inline_enums(&mut inline_enums);
                        uses_map_values = uses_map_values || ctx.uses_map_values(t);
                        if let TypeKind::Model(m) = &t.kind {
                            if matches!(
                                ctx.ir.model(m).map(|md| &md.kind),
                                Some(ModelKind::Object(_))
                            ) {
                                rt_imports.insert("validateRequiredObject");
                            }
                        }
                    }
                }
                BodyKind::Text => {
                    rt_imports.insert("parseTextBody");
                }
                BodyKind::Binary => {
                    rt_imports.insert("parseBinaryBody");
                }
                BodyKind::Multipart | BodyKind::FormUrlEncoded => {
                    rt_imports.insert("parseFormBody");
                    for f in &b.form_fields {
                        let mut r = Vec::new();
                        f.ty.model_refs(&mut r);
                        for m in r {
                            model_refs.insert(m.to_string());
                            model_from_json.insert(m.to_string());
                        }
                        f.ty.inline_enums(&mut inline_enums);
                        uses_map_values = uses_map_values || ctx.uses_map_values(&f.ty);
                        if f.required {
                            rt_imports.insert("HttpError");
                        }
                        collect_scalar_rt_imports(ctx, &f.ty, &mut rt_imports);
                    }
                }
            }
        }
        if let Some(s) = &op.success {
            if let Some(t) = &s.ty {
                let mut r = Vec::new();
                t.model_refs(&mut r);
                for m in r {
                    model_refs.insert(m.to_string());
                    model_to_json.insert(m.to_string());
                }
                t.inline_enums(&mut inline_enums);
                uses_map_values = uses_map_values || ctx.uses_map_values(t);
            }
        }
    }

    if uses_map_values {
        rt_imports.insert("mapValues");
    }

    // Runtime imports
    c.line("import {");
    c.indent();
    for sym in &rt_imports {
        let kw = if matches!(*sym, "HandlerResponse" | "RequestContext") {
            "type "
        } else {
            ""
        };
        c.line(format!("{kw}{sym},"));
    }
    c.dedent();
    c.line("} from '../runtime';");

    // Model imports
    if !model_refs.is_empty() {
        let mut type_syms: BTreeSet<String> = BTreeSet::new();
        let mut val_syms: BTreeSet<String> = BTreeSet::new();
        for m in &model_refs {
            let ts = ctx.model_name(m);
            type_syms.insert(ts.clone());
            if model_from_json.contains(m) {
                val_syms.insert(format!("{ts}FromJSON"));
            }
            if model_to_json.contains(m) {
                val_syms.insert(format!("{ts}ToJSON"));
            }
        }
        if !type_syms.is_empty() {
            c.line("import type {");
            c.indent();
            for s in &type_syms {
                c.line(format!("{s},"));
            }
            c.dedent();
            c.line("} from '../models/index';");
        }
        if !val_syms.is_empty() {
            c.line("import {");
            c.indent();
            for s in &val_syms {
                c.line(format!("{s},"));
            }
            c.dedent();
            c.line("} from '../models/index';");
        }
    }

    // Inline enums owned by models or sibling API files
    let mut from_models: BTreeSet<String> = BTreeSet::new();
    let mut from_apis: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut own_enums: BTreeMap<String, &InlineEnum> = BTreeMap::new();
    for e in inline_enums {
        if ctx.enum_owner.contains_key(&e.name) {
            from_models.insert(e.name.clone());
        } else if let Some((owner, _)) = api_enum_owner.get(&e.name) {
            if owner == class {
                own_enums.insert(e.name.clone(), e);
            } else {
                from_apis
                    .entry(owner.clone())
                    .or_default()
                    .insert(e.name.clone());
            }
        }
    }
    if !from_models.is_empty() {
        let list: Vec<&str> = from_models.iter().map(String::as_str).collect();
        c.line(format!(
            "import type {{ {} }} from '../models/index';",
            list.join(", ")
        ));
    }
    for (owner, names) in &from_apis {
        let list: Vec<&str> = names.iter().map(String::as_str).collect();
        c.line(format!(
            "import type {{ {} }} from './{owner}';",
            list.join(", ")
        ));
    }
    c.blank();

    // Declare own inline enums
    for (ename, e) in &own_enums {
        ctx.enum_decl(&mut c, ename, &e.values, None);
    }

    // Request interfaces for operations with params / bodies
    for (op, _, req_info) in tag_plans {
        let Some((iface, _)) = req_info else {
            continue;
        };
        let params = ctx.op_params(op);
        c.line(format!("export interface {iface} {{"));
        c.indent();
        for p in &params {
            if let Some(d) = &p.description {
                c.line(format!("/** {} */", comment_text(d)));
            }
            let opt = if p.required { "" } else { "?" };
            c.line(format!("{}{opt}: {};", ts_key(&p.name), ctx.ts_type(&p.ty)));
        }
        c.dedent();
        c.line("}");
        c.blank();
    }

    // Per-tag Handler Interface
    c.line(format!("export interface {handler_iface} {{"));
    c.indent();
    let mut methods = Vec::new();
    for (op, method, req_info) in tag_plans {
        methods.push((op.operation_id.clone(), method.clone()));
        if op.summary.is_some() || op.description.is_some() || op.deprecated {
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
            c.line(" */");
        }
        let ret = ctx.return_type(op);
        let sig_params = match req_info {
            Some((iface, _)) => format!("request: {iface}, ctx: RequestContext"),
            None => "ctx: RequestContext".to_string(),
        };
        c.line(format!(
            "{method}({sig_params}): Promise<HandlerResponse<{ret}>> | HandlerResponse<{ret}>;"
        ));
    }
    c.dedent();
    c.line("}");
    c.blank();

    // Route registration function
    c.line(format!(
        "export function {register_fn}(router: ApiRouter, handler: {handler_iface}): void {{"
    ));
    c.indent();
    for (op, method, req_info) in tag_plans {
        let rpath = route_path(op);
        c.line(format!(
            "router.add({}, {}, async (ctx: RequestContext): Promise<HandlerResponse<unknown>> => {{",
            ts_string(&op.method),
            ts_string(&rpath)
        ));
        c.indent();
        let params = ctx.op_params(op);
        if let Some((iface, _)) = req_info {
            let has_form = params.iter().any(|p| matches!(p.slot, Slot::Form(_)));
            if has_form {
                let form_required = op.body.as_ref().is_some_and(|b| b.required);
                c.line(format!(
                    "const __formData = parseFormBody(ctx, {form_required});"
                ));
            }
            let mut assignments: Vec<(String, String)> = Vec::new();
            for (idx, p) in params.iter().enumerate() {
                let var = format!("__p{idx}");
                emit_param_extraction(&mut c, ctx, op, p, &var);
                assignments.push((p.name.clone(), var));
            }
            c.line(format!("const __req: {iface} = {{"));
            c.indent();
            for (prop_name, var) in assignments {
                c.line(format!("{}: {var},", ts_key(&prop_name)));
            }
            c.dedent();
            c.line("};");
            c.line(format!(
                "const __response = await handler.{method}(__req, ctx);"
            ));
        } else {
            c.line(format!("const __response = await handler.{method}(ctx);"));
        }

        // Convert response body using ToJSON when JSON response type needs conversion
        if let Some(s) = &op.success {
            if s.kind == ResponseKind::Json {
                if let Some(ty) = &s.ty {
                    if ctx.needs_conv(ty) {
                        let conv = ctx.to_json(ty, "__response.body", 0);
                        c.line("if (__response.body !== undefined && __response.body !== null) {");
                        c.line(format!("    return {{ ...__response, body: {conv} }};"));
                        c.line("}");
                    }
                }
            }
        }
        c.line("return __response;");
        c.dedent();
        c.line("});");
    }
    c.dedent();
    c.line("}");
    c.blank();

    (c.finish(), methods)
}

fn collect_scalar_rt_imports(ctx: &Ts<'_>, ty: &TypeRef, rt: &mut BTreeSet<&'static str>) {
    match &ty.kind {
        TypeKind::Integer
        | TypeKind::Long
        | TypeKind::Float
        | TypeKind::Double
        | TypeKind::Number => {
            rt.insert("parseNumberParam");
        }
        TypeKind::Boolean => {
            rt.insert("parseBooleanParam");
        }
        TypeKind::Date | TypeKind::DateTime => {
            rt.insert("parseDateParam");
        }
        TypeKind::Array(inner) => collect_scalar_rt_imports(ctx, inner, rt),
        TypeKind::Tuple(items) => {
            for item in items {
                collect_scalar_rt_imports(ctx, item, rt);
            }
        }
        TypeKind::Map(inner) => collect_scalar_rt_imports(ctx, inner, rt),
        TypeKind::Enum(e) => match e.values.base {
            EnumBase::Integer | EnumBase::Number => {
                rt.insert("parseNumberParam");
            }
            EnumBase::Boolean => {
                rt.insert("parseBooleanParam");
            }
            EnumBase::String => {}
        },
        TypeKind::Model(m) => {
            if let Some(ModelKind::Enum(e)) = ctx.ir.model(m).map(|md| &md.kind) {
                match e.base {
                    EnumBase::Integer | EnumBase::Number => {
                        rt.insert("parseNumberParam");
                    }
                    EnumBase::Boolean => {
                        rt.insert("parseBooleanParam");
                    }
                    EnumBase::String => {}
                }
            }
        }
        TypeKind::Const(lit) => match lit {
            EnumLiteral::Int(_) | EnumLiteral::Num(_) => {
                rt.insert("parseNumberParam");
            }
            EnumLiteral::Bool(_) => {
                rt.insert("parseBooleanParam");
            }
            EnumLiteral::Str(_) => {}
        },
        TypeKind::FreeFormObject => {}
        _ => {}
    }
}

fn parse_scalar_ts_expr(ctx: &Ts<'_>, ty: &TypeRef, label: &str, raw_expr: &str) -> String {
    let lbl = ts_string(label);
    let ts_t = ctx.ts_type(ty);
    match &ty.kind {
        TypeKind::String | TypeKind::Uuid | TypeKind::Decimal => raw_expr.to_string(),
        TypeKind::Integer | TypeKind::Long => {
            format!("parseNumberParam({lbl}, {raw_expr}, true)")
        }
        TypeKind::Float | TypeKind::Double | TypeKind::Number => {
            format!("parseNumberParam({lbl}, {raw_expr}, false)")
        }
        TypeKind::Boolean => format!("parseBooleanParam({lbl}, {raw_expr})"),
        TypeKind::Date | TypeKind::DateTime => format!("parseDateParam({lbl}, {raw_expr})"),
        TypeKind::Binary => {
            format!("new Blob([new TextEncoder().encode({raw_expr}) as unknown as BlobPart])")
        }
        TypeKind::Any => raw_expr.to_string(),
        TypeKind::FreeFormObject => {
            format!("(JSON.parse({raw_expr}) as {{ [key: string]: any; }})")
        }
        TypeKind::Model(m) => {
            let sym = ctx.model_name(m);
            match ctx.ir.model(m).map(|md| &md.kind) {
                Some(ModelKind::Enum(e)) => match e.base {
                    EnumBase::Integer => {
                        format!("{sym}FromJSON(parseNumberParam({lbl}, {raw_expr}, true))")
                    }
                    EnumBase::Number => {
                        format!("{sym}FromJSON(parseNumberParam({lbl}, {raw_expr}, false))")
                    }
                    EnumBase::Boolean => {
                        format!("{sym}FromJSON(parseBooleanParam({lbl}, {raw_expr}))")
                    }
                    EnumBase::String => format!("{sym}FromJSON({raw_expr})"),
                },
                _ => format!("{sym}FromJSON(JSON.parse({raw_expr}))"),
            }
        }
        TypeKind::Enum(e) => match e.values.base {
            EnumBase::Integer => {
                format!("(parseNumberParam({lbl}, {raw_expr}, true) as {ts_t})")
            }
            EnumBase::Number => {
                format!("(parseNumberParam({lbl}, {raw_expr}, false) as {ts_t})")
            }
            EnumBase::Boolean => {
                format!("(parseBooleanParam({lbl}, {raw_expr}) as {ts_t})")
            }
            EnumBase::String => format!("({raw_expr} as {ts_t})"),
        },
        TypeKind::Const(lit) => match lit {
            EnumLiteral::Int(_) => format!("(parseNumberParam({lbl}, {raw_expr}, true) as {ts_t})"),
            EnumLiteral::Num(_) => {
                format!("(parseNumberParam({lbl}, {raw_expr}, false) as {ts_t})")
            }
            EnumLiteral::Bool(_) => format!("(parseBooleanParam({lbl}, {raw_expr}) as {ts_t})"),
            EnumLiteral::Str(_) => format!("({raw_expr} as {ts_t})"),
        },
        TypeKind::Array(inner) => {
            let elem = parse_scalar_ts_expr(ctx, inner, label, "__el");
            format!(
                "({raw_expr}.length === 0 ? [] : {raw_expr}.split(',').map((__el: string) => {elem}))"
            )
        }
        TypeKind::Tuple(_) | TypeKind::Map(_) => {
            format!("(JSON.parse({raw_expr}) as {ts_t})")
        }
    }
}

fn emit_param_extraction(c: &mut Code, ctx: &Ts<'_>, op: &Operation, p: &TsParam<'_>, var: &str) {
    let ts_t = ctx.ts_type(&p.ty);
    let opt_t = if p.required {
        ts_t.clone()
    } else {
        format!("{ts_t} | undefined")
    };
    match p.slot {
        Slot::Param(param) => {
            let wire = ts_string(&param.name);
            match param.location {
                ParamLocation::Path => {
                    let raw = format!("{var}_raw");
                    c.line(format!("const {raw} = extractPathParam(ctx, {wire});"));
                    let parsed = parse_scalar_ts_expr(ctx, &param.ty, &param.name, &raw);
                    c.line(format!("const {var}: {opt_t} = {parsed};"));
                }
                ParamLocation::Query => {
                    if let TypeKind::Array(inner) = &param.ty.kind {
                        let delim_lit = match param.delimiter() {
                            Some(d) => ts_string(d),
                            None => "null".to_string(),
                        };
                        let raw = format!("{var}_raw");
                        c.line(format!(
                            "const {raw} = extractQueryArray(ctx, {wire}, {delim_lit}, {});",
                            param.required
                        ));
                        let elem = parse_scalar_ts_expr(ctx, inner, &param.name, "__el");
                        if param.required {
                            c.line(format!(
                                "const {var}: {opt_t} = ({raw} ?? []).map((__el: string) => {elem});"
                            ));
                        } else {
                            c.line(format!(
                                "const {var}: {opt_t} = {raw} === undefined ? undefined : {raw}.map((__el: string) => {elem});"
                            ));
                        }
                    } else {
                        let raw = format!("{var}_raw");
                        c.line(format!(
                            "const {raw} = extractQueryParam(ctx, {wire}, {});",
                            param.required
                        ));
                        let parsed = parse_scalar_ts_expr(ctx, &param.ty, &param.name, &raw);
                        if param.required {
                            c.line(format!("const {var}: {opt_t} = {parsed} as {ts_t};"));
                        } else {
                            c.line(format!(
                                "const {var}: {opt_t} = {raw} === undefined ? undefined : {parsed};"
                            ));
                        }
                    }
                }
                ParamLocation::Header => {
                    let raw = format!("{var}_raw");
                    c.line(format!(
                        "const {raw} = extractHeaderParam(ctx, {wire}, {});",
                        param.required
                    ));
                    let parsed = parse_scalar_ts_expr(ctx, &param.ty, &param.name, &raw);
                    if param.required {
                        c.line(format!("const {var}: {opt_t} = {parsed} as {ts_t};"));
                    } else {
                        c.line(format!(
                            "const {var}: {opt_t} = {raw} === undefined ? undefined : {parsed};"
                        ));
                    }
                }
                ParamLocation::Cookie => {
                    let raw = format!("{var}_raw");
                    c.line(format!(
                        "const {raw} = extractCookieParam(ctx, {wire}, {});",
                        param.required
                    ));
                    let parsed = parse_scalar_ts_expr(ctx, &param.ty, &param.name, &raw);
                    if param.required {
                        c.line(format!("const {var}: {opt_t} = {parsed} as {ts_t};"));
                    } else {
                        c.line(format!(
                            "const {var}: {opt_t} = {raw} === undefined ? undefined : {parsed};"
                        ));
                    }
                }
            }
        }
        Slot::Body => {
            let body_kind = op.body.as_ref().map(|b| b.kind).unwrap_or(BodyKind::Json);
            match body_kind {
                BodyKind::Text => {
                    let raw = format!("{var}_raw");
                    c.line(format!("const {raw} = parseTextBody(ctx, {});", p.required));
                    if p.required {
                        c.line(format!("const {var}: {opt_t} = ({raw} ?? '') as {ts_t};"));
                    } else {
                        c.line(format!("const {var}: {opt_t} = {raw} as {opt_t};"));
                    }
                }
                BodyKind::Binary => {
                    let raw = format!("{var}_raw");
                    c.line(format!(
                        "const {raw} = parseBinaryBody(ctx, {});",
                        p.required
                    ));
                    if p.required {
                        c.line(format!(
                            "const {var}: {opt_t} = ({raw} ?? new Blob([])) as {ts_t};"
                        ));
                    } else {
                        c.line(format!("const {var}: {opt_t} = {raw} as {opt_t};"));
                    }
                }
                _ => {
                    let raw = format!("{var}_raw");
                    c.line(format!("const {raw} = parseJsonBody(ctx, {});", p.required));
                    // Validate required non-readOnly fields when body is a named ObjectModel
                    let req_keys: Option<Vec<String>> = match &p.ty.kind {
                        TypeKind::Model(m) => match ctx.ir.model(m).map(|md| &md.kind) {
                            Some(ModelKind::Object(o)) => Some(
                                o.properties
                                    .iter()
                                    .filter(|prop| prop.required && !prop.read_only)
                                    .map(|prop| ts_string(&prop.name))
                                    .collect(),
                            ),
                            _ => None,
                        },
                        _ => None,
                    };
                    if let Some(keys) = req_keys {
                        let key_list = keys.join(", ");
                        let label = ts_string(&p.name);
                        if p.required && !p.ty.nullable {
                            c.line(format!(
                                "validateRequiredObject({label}, {raw}, [{key_list}]);"
                            ));
                        } else {
                            c.line(format!("if ({raw} !== undefined && {raw} !== null) {{"));
                            c.line(format!(
                                "    validateRequiredObject({label}, {raw}, [{key_list}]);"
                            ));
                            c.line("}");
                        }
                    }
                    let conv = ctx.from_json(&p.ty, &raw, 0);
                    if p.required && !p.ty.nullable {
                        c.line(format!("const {var}: {opt_t} = ({conv}) as {ts_t};"));
                    } else if p.required {
                        c.line(format!(
                            "const {var}: {opt_t} = {raw} === null ? null : ({conv}) as {ts_t};"
                        ));
                    } else if p.ty.nullable {
                        c.line(format!(
                            "const {var}: {opt_t} = {raw} === undefined ? undefined : {raw} === null ? null : ({conv}) as {ts_t};"
                        ));
                    } else {
                        c.line(format!(
                            "const {var}: {opt_t} = {raw} === undefined ? undefined : ({conv}) as {ts_t};"
                        ));
                    }
                }
            }
        }
        Slot::Form(field) => {
            let wire = ts_string(&field.name);
            let raw = format!("{var}_raw");
            c.line(format!("const {raw} = __formData[{wire}];"));
            if field.required {
                c.line(format!("if ({raw} === undefined) {{"));
                c.line(format!(
                    "    throw HttpError.badRequest({});",
                    ts_string(&format!("missing required form field '{}'", field.name))
                ));
                c.line("}");
                let parsed = parse_scalar_ts_expr(ctx, &field.ty, &field.name, &raw);
                c.line(format!("const {var}: {opt_t} = ({parsed}) as {ts_t};"));
            } else {
                let parsed = parse_scalar_ts_expr(ctx, &field.ty, &field.name, &raw);
                c.line(format!(
                    "const {var}: {opt_t} = {raw} === undefined ? undefined : ({parsed}) as {ts_t};"
                ));
            }
        }
    }
}

fn emit_server_file(
    ctx: &Ts<'_>,
    groups: &BTreeMap<String, Vec<&Operation>>,
    api_names: &BTreeMap<String, String>,
    handler_names: &BTreeMap<String, String>,
    register_fn_names: &BTreeMap<String, String>,
    handler_prop_names: &BTreeMap<String, String>,
) -> String {
    let mut c = Code::new("    ");
    ctx.header(&mut c);

    c.line("import type { Server } from 'node:http';");
    c.line("import { ApiRouter, BASE_PATH } from './runtime';");
    for tag in groups.keys() {
        let Some(class) = api_names.get(tag) else {
            continue;
        };
        let Some(hiface) = handler_names.get(tag) else {
            continue;
        };
        let Some(rfn) = register_fn_names.get(tag) else {
            continue;
        };
        c.line(format!(
            "import {{ type {hiface}, {rfn} }} from './apis/{class}';"
        ));
    }
    c.blank();

    c.line("export interface CreateServerOptions {");
    c.indent();
    c.line("/** Optional URL base path prefix to strip before matching routes (defaults to spec base path). */");
    c.line("basePath?: string;");
    c.dedent();
    c.line("}");
    c.blank();

    c.line("export interface ServerHandlers {");
    c.indent();
    for tag in groups.keys() {
        let Some(hiface) = handler_names.get(tag) else {
            continue;
        };
        let Some(prop) = handler_prop_names.get(tag) else {
            continue;
        };
        c.line(format!("{}?: {hiface};", ts_key(prop)));
    }
    c.dedent();
    c.line("}");
    c.blank();

    c.line(
        "export function createRouter(handlers: ServerHandlers, options?: CreateServerOptions): ApiRouter {",
    );
    c.indent();
    c.line("const router = new ApiRouter(options?.basePath ?? BASE_PATH);");
    for tag in groups.keys() {
        let Some(rfn) = register_fn_names.get(tag) else {
            continue;
        };
        let Some(prop) = handler_prop_names.get(tag) else {
            continue;
        };
        let access = if crate::naming::is_identifier(prop) {
            format!("handlers.{prop}")
        } else {
            format!("handlers[{}]", ts_string(prop))
        };
        c.line(format!("if ({access}) {{"));
        c.line(format!("    {rfn}(router, {access});"));
        c.line("}");
    }
    c.line("return router;");
    c.dedent();
    c.line("}");
    c.blank();

    c.line(
        "export function createServer(handlers: ServerHandlers, options?: CreateServerOptions): Server {",
    );
    c.indent();
    c.line("return createRouter(handlers, options).createHttpServer();");
    c.dedent();
    c.line("}");
    c.blank();

    c.finish()
}

fn package_json(ir: &Ir, opts: &GeneratorOptions) -> String {
    let raw_name = opts
        .package_name
        .as_deref()
        .or_else(|| opts.get("npmName"))
        .or_else(|| opts.get("packageName"))
        .unwrap_or("openapi-node-server");
    let pkg_name: String = raw_name
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ch == '@' || ch == '/' {
                ch.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let version = ir.version.replace('"', "");
    let pkg = serde_json::json!({
        "name": if pkg_name.is_empty() { "openapi-node-server" } else { pkg_name.as_str() },
        "version": if version.is_empty() { "1.0.0" } else { version.as_str() },
        "description": format!("Zero-dependency Node HTTP TypeScript server generated from {} by openapi-generator-rs", ir.title),
        "main": "dist/index.js",
        "types": "dist/index.d.ts",
        "engines": {
            "node": ">=22.0.0"
        },
        "scripts": {
            "build": "tsc",
            "typecheck": "tsc --noEmit --strict"
        },
        "dependencies": {},
        "devDependencies": {
            "@types/node": "^22.0.0",
            "typescript": "^5.5.0"
        }
    });
    serde_json::to_string_pretty(&pkg).unwrap_or_else(|_| "{}".to_string()) + "\n"
}

fn tsconfig_json() -> String {
    let cfg = serde_json::json!({
        "compilerOptions": {
            "target": "ES2022",
            "module": "CommonJS",
            "moduleResolution": "Node",
            "lib": ["ES2022", "DOM"],
            "strict": true,
            "esModuleInterop": true,
            "declaration": true,
            "outDir": "dist",
            "skipLibCheck": true
        },
        "include": ["**/*.ts"],
        "exclude": ["dist", "node_modules"]
    });
    serde_json::to_string_pretty(&cfg).unwrap_or_else(|_| "{}".to_string()) + "\n"
}

fn readme_file(
    ir: &Ir,
    ctx: &Ts<'_>,
    groups: &BTreeMap<String, Vec<&Operation>>,
    handler_prop_names: &BTreeMap<String, String>,
    handler_names: &BTreeMap<String, String>,
) -> String {
    let mut s = format!(
        "# {} — Zero-Dependency Node TypeScript HTTP Server\n\nGenerated by [openapi-generator-rs](https://github.com/louismarie/openapi-generator-rs) from OpenAPI document version `{}`.\n\n",
        ir.title, ir.version
    );
    s.push_str(
        "Zero external npm runtime dependencies — built directly on Node's `node:http` (`IncomingMessage`, `ServerResponse`), strict TypeScript interfaces, typed path/query/header/cookie extraction, JSON body validation, and `createServer(handlers)`.\n\n```ts\nimport { createServer, ok } from './index';\n\nconst server = createServer({\n",
    );
    if let Some((tag, _)) = groups.iter().next() {
        let prop = handler_prop_names
            .get(tag)
            .cloned()
            .unwrap_or_else(|| camel_case(tag));
        let iface = handler_names
            .get(tag)
            .cloned()
            .unwrap_or_else(|| "DefaultApiHandler".to_string());
        s.push_str(&format!(
            "    // Implement {iface}\n    {prop}: myHandler,\n"
        ));
    }
    s.push_str("});\n\nserver.listen(3000, '127.0.0.1');\n```\n\n## Models\n\n");
    for n in ctx.names.values() {
        s.push_str(&format!("- `{n}`\n"));
    }
    s
}

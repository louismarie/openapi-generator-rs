//! `typescript-axios` generator: Axios-compatible typed client (`Configuration`, `BaseAPI`,
//! typed `*Api` classes returning `Promise<AxiosResponse<T>>`, full `FromJSON`/`ToJSON` wire
//! serialization, discriminated union narrowing helpers, zero external runtime bloat) —
//! verified under `tsc --noEmit --strict`.

use super::typescript_fetch::{api_class_name, method_name, plan_api_names, Ts};
use super::Code;
use crate::error::Result;
use crate::ir::*;
use crate::naming::{comment_text, dedupe, ts_property_name, ts_string};
use crate::{GeneratedSdk, GeneratorOptions};
use std::collections::{BTreeMap, BTreeSet};

const AXIOS_COMMON_TS: &str = include_str!("assets/axios_common.ts");

pub fn generate(ir: &Ir, _opts: &GeneratorOptions) -> Result<GeneratedSdk> {
    let ts = Ts::new(ir, "../common", true);
    let mut files = BTreeMap::new();
    let banner = ts.banner();

    files.insert(
        "common.ts".to_string(),
        AXIOS_COMMON_TS.replace("{{BANNER}}", &banner),
    );
    files.insert("configuration.ts".to_string(), configuration_file(&ts));
    files.insert("base.ts".to_string(), base_file(&ts, &ir.base_path));

    // Models (kebab-case filenames matching upstream `typescript-axios` `withSeparateModelsAndApi=true`)
    let mut model_index = Code::new("    ");
    model_index.line("/* tslint:disable */");
    model_index.line("/* eslint-disable */");
    let mut model_stems = Vec::new();
    for (ir_name, model) in &ir.models {
        let ts_name = ts.model_name(ir_name);
        let stem = ts.file_stem(&ts_name);
        let content = ts.model_file(&ts_name, model);
        files.insert(format!("models/{stem}.ts"), content);
        model_stems.push(stem);
    }
    model_stems.sort();
    for stem in model_stems {
        model_index.line(format!("export * from './{stem}';"));
    }
    if !ir.models.is_empty() {
        files.insert("models/index.ts".to_string(), model_index.finish());
    }

    // APIs
    let mut operations = BTreeMap::new();
    let mut api_index = Code::new("    ");
    api_index.line("/* tslint:disable */");
    api_index.line("/* eslint-disable */");
    let groups = ir.operations_by_tag();
    let api_names = plan_api_names(&groups, &ts.names);
    let api_enum_owner = ts.api_enum_owners(&groups, &api_names);

    for (tag, ops) in &groups {
        let class = api_names
            .get(tag)
            .cloned()
            .unwrap_or_else(|| "DefaultApi".to_string());
        let stem = ts.file_stem(&class);
        let (content, methods) = api_file(&ts, &class, ops, &api_enum_owner);
        for (op_id, m) in methods {
            operations.insert(op_id, m);
        }
        files.insert(format!("apis/{stem}.ts"), content);
        api_index.line(format!("export * from './{stem}';"));
    }
    if !groups.is_empty() {
        files.insert("apis/index.ts".to_string(), api_index.finish());
    }

    let mut index = Code::new("    ");
    index.line("/* tslint:disable */");
    index.line("/* eslint-disable */");
    index.line("export * from './base';");
    index.line("export * from './common';");
    index.line("export * from './configuration';");
    if !groups.is_empty() {
        index.line("export * from './apis/index';");
    }
    if !ir.models.is_empty() {
        index.line("export * from './models/index';");
    }
    files.insert("index.ts".to_string(), index.finish());
    files.insert("README.md".to_string(), readme_file(&ts));

    Ok(GeneratedSdk {
        target: "typescript-axios".to_string(),
        files,
        models: ts.names.clone(),
        operations,
        warnings: Vec::new(),
    })
}

fn configuration_file(ts: &Ts) -> String {
    let mut c = Code::new("    ");
    ts.header(&mut c);
    c.line("import type { RawAxiosRequestConfig } from './common';");
    c.blank();
    c.line("export interface ConfigurationParameters {");
    c.indent();
    c.line("apiKey?: string | Promise<string> | ((name: string) => string | Promise<string>);");
    c.line("username?: string;");
    c.line("password?: string;");
    c.line("accessToken?: string | Promise<string> | ((name?: string, scopes?: string[]) => string | Promise<string>);");
    c.line("basePath?: string;");
    c.line("baseOptions?: RawAxiosRequestConfig;");
    c.dedent();
    c.line("}");
    c.blank();
    c.line("export class Configuration {");
    c.indent();
    c.line("apiKey?: string | Promise<string> | ((name: string) => string | Promise<string>);");
    c.line("username?: string;");
    c.line("password?: string;");
    c.line("accessToken?: string | Promise<string> | ((name?: string, scopes?: string[]) => string | Promise<string>);");
    c.line("basePath?: string;");
    c.line("baseOptions?: RawAxiosRequestConfig;");
    c.blank();
    c.line("constructor(param: ConfigurationParameters = {}) {");
    c.indent();
    c.line("this.apiKey = param.apiKey;");
    c.line("this.username = param.username;");
    c.line("this.password = param.password;");
    c.line("this.accessToken = param.accessToken;");
    c.line("this.basePath = param.basePath;");
    c.line("this.baseOptions = param.baseOptions;");
    c.dedent();
    c.line("}");
    c.blank();
    c.line("public isJsonMime(mime: string): boolean {");
    c.indent();
    c.line("const jsonMime = new RegExp('^(application\\/json|[^;/ \\t]+\\/[^;/ \\t]+[+]json)[ \\t]*(;.*)?$', 'i');");
    c.line("return mime !== null && (jsonMime.test(mime) || mime.toLowerCase() === 'application/json-patch+json');");
    c.dedent();
    c.line("}");
    c.blank();
    c.line("public static withBearerAuth(token: string | (() => string | Promise<string>), basePath?: string): Configuration {");
    c.line("    return new Configuration({ basePath, accessToken: typeof token === 'function' ? () => token() : token });");
    c.line("}");
    c.blank();
    c.line("public static withApiKey(apiKey: string | ((name: string) => string | Promise<string>), basePath?: string): Configuration {");
    c.line("    return new Configuration({ basePath, apiKey });");
    c.line("}");
    c.blank();
    c.line("public static withBasicAuth(username: string, password: string, basePath?: string): Configuration {");
    c.line("    return new Configuration({ basePath, username, password });");
    c.line("}");
    c.blank();
    c.line("public static withOAuth2(token: string | ((name?: string, scopes?: string[]) => string | Promise<string>), basePath?: string): Configuration {");
    c.line("    return new Configuration({ basePath, accessToken: token });");
    c.line("}");
    c.dedent();
    c.line("}");
    c.finish()
}

fn base_file(ts: &Ts, base_path: &str) -> String {
    let mut c = Code::new("    ");
    ts.header(&mut c);
    c.line("import type { Configuration } from './configuration';");
    c.line("import { type AxiosInstance, type AxiosRequestConfig, defaultAxiosInstance } from './common';");
    c.blank();
    c.line(format!(
        "export const BASE_PATH = {}.replace(/\\/+$/, '');",
        ts_string(base_path)
    ));
    c.blank();
    c.line("export const COLLECTION_FORMATS = {");
    c.indent();
    c.line("csv: ',',");
    c.line("ssv: ' ',");
    c.line("tsv: '\\t',");
    c.line("pipes: '|',");
    c.dedent();
    c.line("};");
    c.blank();
    c.line("export interface RequestArgs {");
    c.indent();
    c.line("url: string;");
    c.line("options: AxiosRequestConfig;");
    c.dedent();
    c.line("}");
    c.blank();
    c.line("export class BaseAPI {");
    c.indent();
    c.line("protected configuration: Configuration | undefined;");
    c.line("protected basePath: string;");
    c.line("protected axios: AxiosInstance;");
    c.blank();
    c.line("constructor(configuration?: Configuration, basePath: string = BASE_PATH, axios: AxiosInstance = defaultAxiosInstance) {");
    c.indent();
    c.line("this.configuration = configuration;");
    c.line("this.basePath = basePath;");
    c.line("this.axios = axios;");
    c.line("if (configuration) {");
    c.indent();
    c.line("this.basePath = configuration.basePath ?? basePath;");
    c.dedent();
    c.line("}");
    c.dedent();
    c.line("}");
    c.dedent();
    c.line("}");
    c.blank();
    c.line("export class RequiredError extends Error {");
    c.indent();
    c.line("public override name: string = 'RequiredError';");
    c.line("public field: string;");
    c.line("constructor(field: string, msg?: string) {");
    c.indent();
    c.line("super(msg);");
    c.line("this.field = field;");
    c.dedent();
    c.line("}");
    c.dedent();
    c.line("}");
    c.finish()
}

enum AxSlot<'a> {
    Param(&'a Parameter),
    Body,
    Form(&'a FormField),
}

struct AxParam<'a> {
    name: String,
    required: bool,
    ty: TypeRef,
    slot: AxSlot<'a>,
}

fn op_params<'a>(op: &'a Operation) -> Vec<AxParam<'a>> {
    let mut used = BTreeSet::new();
    for reserved in [
        "options",
        "localVarPath",
        "localVarQueryParameter",
        "localVarHeaderParameter",
        "localVarRequestOptions",
        "localVarFormParams",
        "localVarData",
        "response",
        "cookieParts",
        "apiKeyValue",
        "tokenValue",
    ] {
        used.insert(reserved.to_string());
    }
    let mut raw = Vec::new();
    for p in &op.params {
        raw.push(AxParam {
            name: dedupe(&ts_property_name(&p.name), &mut used),
            required: p.required,
            ty: p.ty.clone(),
            slot: AxSlot::Param(p),
        });
    }
    if let Some(b) = &op.body {
        match b.kind {
            BodyKind::Multipart | BodyKind::FormUrlEncoded => {
                for f in &b.form_fields {
                    raw.push(AxParam {
                        name: dedupe(&ts_property_name(&f.name), &mut used),
                        required: f.required,
                        ty: f.ty.clone(),
                        slot: AxSlot::Form(f),
                    });
                }
            }
            _ => raw.push(AxParam {
                name: dedupe(&ts_property_name(&b.param_name), &mut used),
                required: b.required,
                ty: b.ty.clone().unwrap_or_else(TypeRef::any),
                slot: AxSlot::Body,
            }),
        }
    }
    // Required parameters must precede optional parameters in TypeScript positional signatures.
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

fn api_file<'a>(
    ts: &Ts<'a>,
    class: &str,
    ops: &[&'a Operation],
    api_enum_owner: &BTreeMap<String, (String, InlineEnum)>,
) -> (String, Vec<(String, String)>) {
    let mut c = Code::new("    ");
    ts.header(&mut c);
    c.line("import { BaseAPI, COLLECTION_FORMATS, RequiredError } from '../base';");
    c.line("import { type AxiosResponse, type RawAxiosRequestConfig, encodeBasicAuth, mapValues } from '../common';");

    let mut refs = BTreeSet::new();
    let mut enums: Vec<InlineEnum> = Vec::new();
    for op in ops {
        let mut types: Vec<&TypeRef> = op.params.iter().map(|p| &p.ty).collect();
        if let Some(b) = &op.body {
            if let Some(t) = &b.ty {
                types.push(t);
            }
            types.extend(b.form_fields.iter().map(|f| &f.ty));
        }
        if let Some(t) = op.success.as_ref().and_then(|s| s.ty.as_ref()) {
            types.push(t);
        }
        for t in types {
            let mut r = Vec::new();
            t.model_refs(&mut r);
            refs.extend(r.into_iter().map(str::to_string));
            let mut e = Vec::new();
            t.inline_enums(&mut e);
            enums.extend(e.into_iter().cloned());
        }
    }

    let mut model_enum_imports: BTreeSet<String> = BTreeSet::new();
    let mut api_enum_imports: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut own_enums: BTreeMap<String, InlineEnum> = BTreeMap::new();
    for e in enums {
        if ts.enum_owner.contains_key(&e.name) {
            model_enum_imports.insert(e.name.clone());
        } else if let Some((owner, _)) = api_enum_owner.get(&e.name) {
            if owner == class {
                own_enums.insert(e.name.clone(), e);
            } else {
                api_enum_imports
                    .entry(owner.clone())
                    .or_default()
                    .insert(e.name.clone());
            }
        }
    }

    if !refs.is_empty() || !model_enum_imports.is_empty() {
        c.line("import {");
        c.indent();
        for r in &refs {
            let sym = ts.model_name(r);
            c.line(format!("type {sym},"));
            c.line(format!("{sym}FromJSON,"));
            c.line(format!("{sym}ToJSON,"));
        }
        for e in &model_enum_imports {
            c.line(format!("{e},"));
        }
        c.dedent();
        c.line("} from '../models/index';");
    }
    for (owner, names) in &api_enum_imports {
        let list: Vec<&str> = names.iter().map(String::as_str).collect();
        let owner_stem = ts.file_stem(owner);
        c.line(format!(
            "import {{ {} }} from './{owner_stem}';",
            list.join(", ")
        ));
    }
    // Keep unused helper imports clean under strict TS (mapValues/encodeBasicAuth/COLLECTION_FORMATS/RequiredError)
    c.line("void COLLECTION_FORMATS; void RequiredError; void encodeBasicAuth; void mapValues;");
    c.blank();

    for (name, e) in &own_enums {
        ts.enum_decl(&mut c, name, &e.values, None);
    }

    c.line("/**");
    c.line(format!(" * {class} - Axios-compatible typed API client"));
    c.line(" */");
    c.line(format!("export class {class} extends BaseAPI {{"));
    c.indent();

    let mut used_methods = BTreeSet::new();
    let mut methods = Vec::new();
    for op in ops {
        let method = dedupe(&method_name(&op.operation_id), &mut used_methods);
        c.blank();
        emit_operation(ts, &mut c, op, &method);
        methods.push((op.operation_id.clone(), method));
    }

    c.dedent();
    c.line("}");
    c.blank();
    (c.finish(), methods)
}

fn emit_operation(ts: &Ts, c: &mut Code, op: &Operation, method: &str) {
    let params = op_params(op);
    let ret = ts.return_type(op);

    c.line("/**");
    if let Some(d) = &op.description {
        c.line(format!(" * {}", comment_text(d)));
    }
    if let Some(s) = &op.summary {
        c.line(format!(" * {}", comment_text(s)));
    }
    if op.deprecated {
        c.line(" * @deprecated");
    }
    c.line(" */");

    let mut sig_parts = Vec::new();
    for p in &params {
        let opt = if p.required { "" } else { "?" };
        sig_parts.push(format!("{}{opt}: {}", p.name, ts.ts_type(&p.ty)));
    }
    sig_parts.push("options?: RawAxiosRequestConfig".to_string());

    c.line(format!(
        "public async {method}({}): Promise<AxiosResponse<{ret}>> {{",
        sig_parts.join(", ")
    ));
    c.indent();

    // Required param checks
    for p in params.iter().filter(|p| p.required) {
        c.line(format!(
            "if ({} === null || {} === undefined) {{",
            p.name, p.name
        ));
        c.indent();
        c.line(format!(
            "throw new RequiredError({}, {});",
            ts_string(&p.name),
            ts_string(&format!(
                "Required parameter {} was null or undefined when calling {method}.",
                p.name
            ))
        ));
        c.dedent();
        c.line("}");
    }

    c.line(format!(
        "let localVarPath = `{}`;",
        op.path.replace('`', "\\`").replace("${", "\\${")
    ));
    for p in &params {
        if let AxSlot::Param(raw) = p.slot {
            if raw.location == ParamLocation::Path {
                c.line(format!(
                    "localVarPath = localVarPath.replace({}, encodeURIComponent(String({})));",
                    ts_string(&format!("{{{}}}", raw.name)),
                    p.name
                ));
            }
        }
    }

    c.line("const localVarQueryParameter: Record<string, any> = {};");
    c.line("const localVarHeaderParameter: Record<string, string> = {};");

    for p in &params {
        let AxSlot::Param(raw) = p.slot else { continue };
        match raw.location {
            ParamLocation::Query => {
                let coll = raw.collection_format();
                let expr = match &p.ty.kind {
                    TypeKind::DateTime => format!("({} as any) instanceof Date ? ({} as Date).toISOString() : {}", p.name, p.name, p.name),
                    TypeKind::Date => format!("({} as any) instanceof Date ? ({} as Date).toISOString().substring(0, 10) : {}", p.name, p.name, p.name),
                    TypeKind::Array(_) if coll != "multi" => {
                        format!("{}.join(COLLECTION_FORMATS[{}])", p.name, ts_string(coll))
                    }
                    _ => p.name.clone(),
                };
                c.line(format!(
                    "if ({} !== undefined && {} !== null) {{",
                    p.name, p.name
                ));
                c.line(format!(
                    "    localVarQueryParameter[{}] = {expr};",
                    ts_string(&raw.name)
                ));
                c.line("}");
            }
            ParamLocation::Header => {
                let expr = if matches!(p.ty.kind, TypeKind::Array(_)) {
                    format!("{}.join(COLLECTION_FORMATS.csv)", p.name)
                } else {
                    format!("String({})", p.name)
                };
                c.line(format!(
                    "if ({} !== undefined && {} !== null) {{",
                    p.name, p.name
                ));
                c.line(format!(
                    "    localVarHeaderParameter[{}] = {expr};",
                    ts_string(&raw.name)
                ));
                c.line("}");
            }
            _ => {}
        }
    }

    let cookies: Vec<(&str, &str)> = params
        .iter()
        .filter_map(|p| match p.slot {
            AxSlot::Param(raw) if raw.location == ParamLocation::Cookie => {
                Some((raw.name.as_str(), p.name.as_str()))
            }
            _ => None,
        })
        .collect();
    if !cookies.is_empty() {
        c.line("const cookieParts: string[] = [];");
        for (raw, name) in cookies {
            c.line(format!("if ({name} !== undefined && {name} !== null) {{"));
            c.line(format!(
                "    cookieParts.push({} + '=' + encodeURIComponent(String({name})));",
                ts_string(raw)
            ));
            c.line("}");
        }
        c.line("if (cookieParts.length > 0) {");
        c.line("    localVarHeaderParameter['Cookie'] = cookieParts.join('; ');");
        c.line("}");
    }

    // Security schemes
    for scheme_name in &op.security {
        let Some(scheme) = ts.ir.security_schemes.get(scheme_name) else {
            continue;
        };
        match scheme {
            SecurityScheme::Bearer { .. } => {
                c.line("if (this.configuration && this.configuration.accessToken) {");
                c.indent();
                c.line("const tokenValue = typeof this.configuration.accessToken === 'function'");
                c.line(format!(
                    "    ? await this.configuration.accessToken({}, [])",
                    ts_string(scheme_name)
                ));
                c.line("    : await this.configuration.accessToken;");
                c.line("if (tokenValue) {");
                c.line("    localVarHeaderParameter['Authorization'] = `Bearer ${tokenValue}`;");
                c.line("}");
                c.dedent();
                c.line("}");
            }
            SecurityScheme::OAuth2 | SecurityScheme::OpenIdConnect => {
                c.line("if (this.configuration && this.configuration.accessToken) {");
                c.indent();
                c.line("const tokenValue = typeof this.configuration.accessToken === 'function'");
                c.line(format!(
                    "    ? await this.configuration.accessToken({}, [])",
                    ts_string(scheme_name)
                ));
                c.line("    : await this.configuration.accessToken;");
                c.line("if (tokenValue) {");
                c.line("    localVarHeaderParameter['Authorization'] = tokenValue.startsWith('Bearer ') ? tokenValue : `Bearer ${tokenValue}`;");
                c.line("}");
                c.dedent();
                c.line("}");
            }
            SecurityScheme::Basic => {
                c.line("if (this.configuration && (this.configuration.username !== undefined || this.configuration.password !== undefined)) {");
                c.line("    localVarHeaderParameter['Authorization'] = 'Basic ' + encodeBasicAuth(this.configuration.username || '', this.configuration.password || '');");
                c.line("}");
            }
            SecurityScheme::ApiKey { name, location } => {
                c.line("if (this.configuration && this.configuration.apiKey) {");
                c.indent();
                c.line("const apiKeyValue = typeof this.configuration.apiKey === 'function'");
                c.line(format!(
                    "    ? await this.configuration.apiKey({})",
                    ts_string(name)
                ));
                c.line("    : await this.configuration.apiKey;");
                c.line("if (apiKeyValue) {");
                c.indent();
                match location {
                    ParamLocation::Query => {
                        c.line(format!(
                            "localVarQueryParameter[{}] = apiKeyValue;",
                            ts_string(name)
                        ));
                    }
                    ParamLocation::Cookie => {
                        c.line(format!(
                            "localVarHeaderParameter['Cookie'] = (localVarHeaderParameter['Cookie'] ? localVarHeaderParameter['Cookie'] + '; ' : '') + {} + '=' + apiKeyValue;",
                            ts_string(name)
                        ));
                    }
                    _ => {
                        c.line(format!(
                            "localVarHeaderParameter[{}] = apiKeyValue;",
                            ts_string(name)
                        ));
                    }
                }
                c.dedent();
                c.line("}");
                c.dedent();
                c.line("}");
            }
        }
    }

    // Request body
    let mut data_expr: Option<String> = None;
    if let Some(b) = &op.body {
        match b.kind {
            BodyKind::Multipart | BodyKind::FormUrlEncoded => {
                let is_multi = b.kind == BodyKind::Multipart;
                let ctor = if is_multi {
                    "new FormData()"
                } else {
                    "new URLSearchParams()"
                };
                if !is_multi {
                    c.line(format!(
                        "localVarHeaderParameter['Content-Type'] = {};",
                        ts_string(&b.content_type)
                    ));
                }
                c.line(format!("const localVarFormParams = {ctor};"));
                for p in &params {
                    let AxSlot::Form(f) = p.slot else { continue };
                    c.line(format!(
                        "if ({} !== undefined && {} !== null) {{",
                        p.name, p.name
                    ));
                    c.indent();
                    match &p.ty.kind {
                        TypeKind::Array(inner) => {
                            let val = axios_form_val(ts, inner, "el", is_multi);
                            c.line(format!("{}.forEach((el) => {{", p.name));
                            c.line(format!(
                                "    localVarFormParams.append({}, {val});",
                                ts_string(&f.name)
                            ));
                            c.line("});");
                        }
                        _ => {
                            let val = axios_form_val(ts, &p.ty, &p.name, is_multi);
                            c.line(format!(
                                "localVarFormParams.append({}, {val});",
                                ts_string(&f.name)
                            ));
                        }
                    }
                    c.dedent();
                    c.line("}");
                }
                data_expr = Some("localVarFormParams".to_string());
            }
            BodyKind::Json => {
                c.line(format!(
                    "localVarHeaderParameter['Content-Type'] = {};",
                    ts_string(&b.content_type)
                ));
                if let Some(p) = params.iter().find(|p| matches!(p.slot, AxSlot::Body)) {
                    let expr = if ts.needs_conv(&p.ty) {
                        let conv = ts.to_json(&TypeRef::new(p.ty.kind.clone()), &p.name, 0);
                        if p.required && !p.ty.nullable {
                            conv
                        } else {
                            format!("{} == null ? {} : {conv}", p.name, p.name)
                        }
                    } else {
                        p.name.clone()
                    };
                    data_expr = Some(expr);
                }
            }
            BodyKind::Binary | BodyKind::Text => {
                c.line(format!(
                    "localVarHeaderParameter['Content-Type'] = {};",
                    ts_string(&b.content_type)
                ));
                if let Some(p) = params.iter().find(|p| matches!(p.slot, AxSlot::Body)) {
                    data_expr = Some(p.name.clone());
                }
            }
        }
    }

    let response_type = match op.success.as_ref().map(|s| s.kind) {
        Some(ResponseKind::Binary) => Some("'blob'"),
        Some(ResponseKind::Text) => Some("'text'"),
        _ => None,
    };

    c.line("const localVarRequestOptions: RawAxiosRequestConfig = {");
    c.indent();
    c.line("...(this.configuration?.baseOptions || {}),");
    c.line("...(options || {}),");
    c.line("baseURL: this.basePath,");
    c.line("url: localVarPath,");
    c.line(format!("method: {},", ts_string(&op.method)));
    c.line("params: { ...(options?.params || {}), ...localVarQueryParameter },");
    c.line("headers: { ...(this.configuration?.baseOptions?.headers || {}), ...localVarHeaderParameter, ...(options?.headers || {}) },");
    if let Some(d) = data_expr {
        c.line(format!("data: {d},"));
    }
    if let Some(rt) = response_type {
        c.line(format!("responseType: {rt},"));
    }
    c.dedent();
    c.line("};");

    c.line("const response = await this.axios.request<any>(localVarRequestOptions);");
    match op.success.as_ref().map(|s| (s.kind, s.ty.as_ref())) {
        Some((ResponseKind::Json, Some(t))) if ts.needs_conv(t) => {
            c.line(format!(
                "return {{ ...response, data: response.data == null ? response.data : {} }};",
                ts.from_json(&TypeRef::new(t.kind.clone()), "response.data", 0)
            ));
        }
        _ => {
            c.line(format!("return response as AxiosResponse<{ret}>;"));
        }
    }

    c.dedent();
    c.line("}");
}

fn axios_form_val(ts: &Ts, t: &TypeRef, src: &str, multipart: bool) -> String {
    match &t.kind {
        TypeKind::Binary => {
            if multipart {
                format!("{src} as any")
            } else {
                format!("String({src})")
            }
        }
        TypeKind::DateTime => {
            format!(
                "(({src} as any) instanceof Date ? ({src} as Date).toISOString() : String({src}))"
            )
        }
        TypeKind::Date => {
            format!("(({src} as any) instanceof Date ? ({src} as Date).toISOString().substring(0, 10) : String({src}))")
        }
        TypeKind::Model(_) | TypeKind::Map(_) | TypeKind::FreeFormObject | TypeKind::Any => {
            let json = ts.to_json(&TypeRef::new(t.kind.clone()), src, 0);
            if multipart {
                format!("new Blob([JSON.stringify({json})], {{ type: 'application/json' }})")
            } else {
                format!("JSON.stringify({json})")
            }
        }
        _ => format!("String({src})"),
    }
}

fn readme_file(ts: &Ts) -> String {
    let mut s = format!(
        "# {} — TypeScript (Axios) client\n\nGenerated by [openapi-generator-rs](https://github.com/louismarie/openapi-generator-rs) from OpenAPI document version `{}`.\n\n",
        ts.ir.title, ts.ir.version
    );
    s.push_str("```ts\nimport { Configuration } from './configuration';\n");
    if let Some((tag, _)) = ts.ir.operations_by_tag().into_iter().next() {
        let class = api_class_name(&tag);
        s.push_str(&format!(
            "import {{ {class} }} from './apis/index';\n\nconst api = new {class}(new Configuration({{ basePath: '{}' }}));\n",
            ts.ir.base_path
        ));
    }
    s.push_str("```\n\n## Models\n\n");
    for n in ts.names.values() {
        s.push_str(&format!("- `{n}`\n"));
    }
    s
}

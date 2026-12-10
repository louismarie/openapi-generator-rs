//! `java-httpclient` generator: modern, zero-dependency JDK 21 `java.net.http.HttpClient`
//! async + sync SDK with `CompletableFuture<T>` / `CompletableFuture<ApiResponse<T>>`,
//! fluent `ApiClient.builder()`, virtual-thread executor option, Java 21 `record`/POJO models,
//! typed enums, discriminated unions, bearer/apiKey/basic auth, and built-in RFC 8259
//! `JsonSupport` serialization.
//!
//! Compiles (`javac 21`) and runs (`java 21`) 100% offline with zero external JARs.

use super::java::{
    api_class_name, api_exception_java, api_response_java, java_ident, java_method_name,
    json_support_java, resolve_package_with_default, JavaCtx,
};
use super::Code;
use crate::error::Result;
use crate::ir::*;
use crate::naming::{comment_text, dedupe, dq_string};
use crate::{GeneratedSdk, GeneratorOptions};
use std::collections::{BTreeMap, BTreeSet};

pub fn generate(ir: &Ir, opts: &GeneratorOptions) -> Result<GeneratedSdk> {
    let base_pkg = resolve_package_with_default(opts, "org.openapitools.httpclient");
    let model_pkg = format!("{base_pkg}.model");
    let api_pkg = format!("{base_pkg}.api");
    let pkg_dir = format!("src/main/java/{}", base_pkg.replace('.', "/"));

    let ctx = JavaCtx::new(ir, &base_pkg, &model_pkg, &api_pkg);
    let mut files = BTreeMap::new();

    files.insert("pom.xml".to_string(), pom_xml(ir, &base_pkg));
    files.insert("README.md".to_string(), readme_file(ir, &base_pkg, &ctx));
    files.insert(
        format!("{pkg_dir}/ApiException.java"),
        api_exception_java(&ctx),
    );
    files.insert(
        format!("{pkg_dir}/ApiResponse.java"),
        api_response_java(&ctx),
    );
    files.insert(
        format!("{pkg_dir}/JsonSupport.java"),
        json_support_java(&ctx),
    );
    files.insert(
        format!("{pkg_dir}/ApiClient.java"),
        async_api_client_java(&ctx, ir),
    );

    for (ir_name, model) in &ir.models {
        let jname = ctx.model_name(ir_name);
        let content = ctx.model_file(&jname, model);
        files.insert(format!("{pkg_dir}/model/{jname}.java"), content);
    }

    let groups = ir.operations_by_tag();
    let mut used_api_classes: BTreeSet<String> = ctx.names.values().cloned().collect();
    let mut api_names: BTreeMap<String, String> = BTreeMap::new();
    for tag in groups.keys() {
        let cls = dedupe(&api_class_name(tag), &mut used_api_classes);
        api_names.insert(tag.clone(), cls);
    }
    let api_enum_owners = ctx.api_enum_owners(&groups, &api_names);

    let mut operations = BTreeMap::new();
    for (tag, ops) in &groups {
        let class_name = api_names
            .get(tag)
            .cloned()
            .unwrap_or_else(|| "DefaultApi".to_string());
        let (content, methods) = emit_async_api_file(&ctx, &class_name, ops, &api_enum_owners);
        for (op_id, m) in methods {
            operations.insert(op_id, m);
        }
        files.insert(format!("{pkg_dir}/api/{class_name}.java"), content);
    }

    Ok(GeneratedSdk {
        target: "java-httpclient".to_string(),
        files,
        models: ctx.names.clone(),
        operations,
        warnings: Vec::new(),
    })
}

fn emit_async_api_file(
    ctx: &JavaCtx<'_>,
    class_name: &str,
    ops: &[&Operation],
    api_enum_owners: &BTreeMap<String, (String, String, InlineEnum)>,
) -> (String, Vec<(String, String)>) {
    let mut c = Code::new("    ");
    ctx.header(&mut c);
    c.line(format!("package {};", ctx.api_pkg));
    c.blank();
    c.line("import java.util.concurrent.CompletableFuture;");
    c.line(format!("import {}.ApiClient;", ctx.base_pkg));
    c.line(format!("import {}.ApiException;", ctx.base_pkg));
    c.line(format!("import {}.ApiResponse;", ctx.base_pkg));
    c.line(format!("import {}.JsonSupport;", ctx.base_pkg));
    c.blank();

    c.line(format!("public class {class_name} {{"));
    c.indent();
    c.line("private ApiClient apiClient;");
    c.blank();
    c.line(format!("public {class_name}() {{"));
    c.line("    this(new ApiClient());");
    c.line("}");
    c.blank();
    c.line(format!("public {class_name}(ApiClient apiClient) {{"));
    c.line("    this.apiClient = apiClient;");
    c.line("}");
    c.blank();
    c.line("public ApiClient getApiClient() {");
    c.line("    return this.apiClient;");
    c.line("}");
    c.blank();
    c.line("public void setApiClient(ApiClient apiClient) {");
    c.line("    this.apiClient = apiClient;");
    c.line("}");

    // Reserve base method names first so sibling operations don't collide with Async/WithHttpInfo suffixes.
    let mut used_methods = BTreeSet::new();
    let mut base_names: Vec<String> = Vec::with_capacity(ops.len());
    for op in ops {
        let mname = dedupe(&java_method_name(&op.operation_id), &mut used_methods);
        base_names.push(mname);
    }

    let mut methods = Vec::with_capacity(ops.len());
    for (op, mname) in ops.iter().zip(base_names) {
        let m_async = dedupe(&format!("{mname}Async"), &mut used_methods);
        let m_http = dedupe(&format!("{mname}WithHttpInfo"), &mut used_methods);
        let m_http_async = dedupe(&format!("{mname}WithHttpInfoAsync"), &mut used_methods);
        c.blank();
        emit_async_operation(
            ctx,
            &mut c,
            op,
            &mname,
            &m_async,
            &m_http,
            &m_http_async,
            api_enum_owners,
        );
        methods.push((op.operation_id.clone(), mname));
    }

    for (owner, nested, def) in api_enum_owners.values() {
        if owner == class_name {
            c.blank();
            ctx.emit_enum(&mut c, nested, &def.values);
        }
    }

    c.dedent();
    c.line("}");
    (c.finish(), methods)
}

#[allow(clippy::too_many_arguments)]
fn emit_async_operation(
    ctx: &JavaCtx<'_>,
    c: &mut Code,
    op: &Operation,
    mname: &str,
    m_async: &str,
    m_http: &str,
    m_http_async: &str,
    api_enum_owners: &BTreeMap<String, (String, String, InlineEnum)>,
) {
    let mut used_params = BTreeSet::new();
    for reserved in [
        "localVarPath",
        "localVarQueryParams",
        "localVarHeaderParams",
        "localVarCookieParams",
        "localVarBody",
        "localVarContentType",
        "localVarAuthNames",
        "localVarForm",
        "localVarResponse",
        "rawBody",
        "parsed",
        "decoded",
        "item0",
        "item1",
        "item2",
        "item3",
        "item4",
    ] {
        used_params.insert(reserved.to_string());
    }

    struct JParam<'a> {
        name: String,
        jtype: String,
        required: bool,
        slot: JSlot<'a>,
    }
    enum JSlot<'a> {
        Param(&'a Parameter),
        Body,
        Form(&'a FormField),
    }

    let mut jparams: Vec<JParam> = Vec::new();
    for p in &op.params {
        let pname = dedupe(&java_ident(&p.name), &mut used_params);
        let jtype = ctx.java_type(&p.ty, true, Some(api_enum_owners));
        jparams.push(JParam {
            name: pname,
            jtype,
            required: p.required,
            slot: JSlot::Param(p),
        });
    }
    if let Some(b) = &op.body {
        match b.kind {
            BodyKind::Multipart | BodyKind::FormUrlEncoded => {
                for f in &b.form_fields {
                    let pname = dedupe(&java_ident(&f.name), &mut used_params);
                    let jtype = ctx.java_type(&f.ty, true, Some(api_enum_owners));
                    jparams.push(JParam {
                        name: pname,
                        jtype,
                        required: f.required,
                        slot: JSlot::Form(f),
                    });
                }
            }
            _ => {
                let pname = dedupe(&java_ident(&b.param_name), &mut used_params);
                let ty = b.ty.clone().unwrap_or_else(TypeRef::any);
                let jtype = ctx.java_type(&ty, true, Some(api_enum_owners));
                jparams.push(JParam {
                    name: pname,
                    jtype,
                    required: b.required,
                    slot: JSlot::Body,
                });
            }
        }
    }

    let ret_type = match &op.success {
        Some(s) => match s.kind {
            ResponseKind::Json => {
                s.ty.as_ref()
                    .map(|t| ctx.java_type(t, true, Some(api_enum_owners)))
                    .unwrap_or_else(|| "Object".to_string())
            }
            ResponseKind::Binary => "byte[]".to_string(),
            ResponseKind::Text => "String".to_string(),
            ResponseKind::Empty => "void".to_string(),
        },
        None => "void".to_string(),
    };
    let is_void = ret_type == "void";
    let boxed_ret = if is_void { "Void" } else { ret_type.as_str() };

    let sig_args: Vec<String> = jparams
        .iter()
        .map(|p| format!("{} {}", p.jtype, p.name))
        .collect();
    let sig = sig_args.join(", ");
    let call_args: Vec<&str> = jparams.iter().map(|p| p.name.as_str()).collect();
    let call_arg_list = call_args.join(", ");

    // 1. Primary non-blocking async method with HTTP status/headers: `CompletableFuture<ApiResponse<T>>`
    emit_javadoc(
        c,
        op,
        "Asynchronous request returning status code, headers, and response body.",
    );
    if op.deprecated {
        c.line("@Deprecated");
    }
    c.line(format!(
        "public CompletableFuture<ApiResponse<{boxed_ret}>> {m_http_async}({sig}) {{"
    ));
    c.indent();

    for p in &jparams {
        if p.required {
            c.line(format!("if ({} == null) {{", p.name));
            c.line(format!(
                "    return CompletableFuture.failedFuture(new ApiException(400, {}));",
                dq_string(&format!(
                    "Missing required parameter '{}' when calling {}",
                    p.name, mname
                ))
            ));
            c.line("}");
        }
    }

    c.line(format!("String localVarPath = {};", dq_string(&op.path)));
    for p in &jparams {
        if let JSlot::Param(raw) = p.slot {
            if raw.location == ParamLocation::Path {
                c.line(format!(
                    "localVarPath = localVarPath.replace({}, ApiClient.urlEncode(ApiClient.paramToString({})));",
                    dq_string(&format!("{{{}}}", raw.name)),
                    p.name
                ));
            }
        }
    }

    c.line(
        "java.util.Map<String, java.util.List<String>> localVarQueryParams = new java.util.LinkedHashMap<>();",
    );
    for p in &jparams {
        if let JSlot::Param(raw) = p.slot {
            if raw.location == ParamLocation::Query {
                let delim_lit = match raw.delimiter() {
                    Some(sep) => dq_string(sep),
                    None => "null".to_string(),
                };
                c.line(format!("if ({} != null) {{", p.name));
                c.line(format!(
                    "    ApiClient.addQueryParam(localVarQueryParams, {}, {}, {delim_lit});",
                    dq_string(&raw.name),
                    p.name,
                ));
                c.line("}");
            }
        }
    }

    c.line("java.util.Map<String, String> localVarHeaderParams = new java.util.LinkedHashMap<>();");
    for p in &jparams {
        if let JSlot::Param(raw) = p.slot {
            if raw.location == ParamLocation::Header {
                c.line(format!("if ({} != null) {{", p.name));
                c.line(format!(
                    "    localVarHeaderParams.put({}, ApiClient.paramToString({}));",
                    dq_string(&raw.name),
                    p.name
                ));
                c.line("}");
            }
        }
    }

    c.line("java.util.Map<String, String> localVarCookieParams = new java.util.LinkedHashMap<>();");
    for p in &jparams {
        if let JSlot::Param(raw) = p.slot {
            if raw.location == ParamLocation::Cookie {
                c.line(format!("if ({} != null) {{", p.name));
                c.line(format!(
                    "    localVarCookieParams.put({}, ApiClient.paramToString({}));",
                    dq_string(&raw.name),
                    p.name
                ));
                c.line("}");
            }
        }
    }

    let content_type_lit = op
        .body
        .as_ref()
        .map(|b| dq_string(&b.content_type))
        .unwrap_or_else(|| "null".to_string());
    c.line(format!("String localVarContentType = {content_type_lit};"));

    match op.body.as_ref().map(|b| b.kind) {
        Some(BodyKind::Multipart) | Some(BodyKind::FormUrlEncoded) => {
            c.line("java.util.Map<String, Object> localVarForm = new java.util.LinkedHashMap<>();");
            for p in &jparams {
                if let JSlot::Form(f) = p.slot {
                    c.line(format!("if ({} != null) {{", p.name));
                    c.line(format!(
                        "    localVarForm.put({}, {});",
                        dq_string(&f.name),
                        p.name
                    ));
                    c.line("}");
                }
            }
            c.line("Object localVarBody = localVarForm;");
        }
        Some(_) => {
            if let Some(bp) = jparams.iter().find(|p| matches!(p.slot, JSlot::Body)) {
                c.line(format!("Object localVarBody = {};", bp.name));
            } else {
                c.line("Object localVarBody = null;");
            }
        }
        None => {
            c.line("Object localVarBody = null;");
        }
    }

    let auth_lits: Vec<String> = op.security.iter().map(|s| dq_string(s)).collect();
    c.line(format!(
        "java.util.List<String> localVarAuthNames = java.util.List.of({});",
        auth_lits.join(", ")
    ));

    let is_binary = matches!(
        op.success.as_ref().map(|s| s.kind),
        Some(ResponseKind::Binary)
    );
    if is_binary {
        c.line(format!(
            "return this.apiClient.sendBytesAsync({}, localVarPath, localVarQueryParams, localVarHeaderParams, localVarCookieParams, localVarBody, localVarContentType, localVarAuthNames);",
            dq_string(&op.method)
        ));
    } else {
        c.line(format!(
            "return this.apiClient.sendAsync({}, localVarPath, localVarQueryParams, localVarHeaderParams, localVarCookieParams, localVarBody, localVarContentType, localVarAuthNames)",
            dq_string(&op.method)
        ));
        c.indent();
        c.line(".thenApply(localVarResponse -> {");
        c.indent();
        match op.success.as_ref().map(|s| (s.kind, s.ty.as_ref())) {
            Some((ResponseKind::Json, Some(t))) => {
                c.line("String rawBody = localVarResponse.data();");
                c.line("if (rawBody == null || rawBody.isBlank()) {");
                c.line(format!(
                    "    return new ApiResponse<{boxed_ret}>(localVarResponse.statusCode(), localVarResponse.headers(), null);"
                ));
                c.line("}");
                c.line("Object parsed = JsonSupport.parse(rawBody);");
                let conv = ctx.decode_json_expr(t, "parsed", true, Some(api_enum_owners), 0);
                c.line(format!("{boxed_ret} decoded = {conv};"));
                c.line(format!(
                    "return new ApiResponse<{boxed_ret}>(localVarResponse.statusCode(), localVarResponse.headers(), decoded);"
                ));
            }
            Some((ResponseKind::Json, None)) => {
                c.line("String rawBody = localVarResponse.data();");
                c.line("Object decoded = (rawBody == null || rawBody.isBlank()) ? null : JsonSupport.parse(rawBody);");
                c.line(format!(
                    "return new ApiResponse<{boxed_ret}>(localVarResponse.statusCode(), localVarResponse.headers(), decoded);"
                ));
            }
            Some((ResponseKind::Text, _)) => {
                c.line(format!(
                    "return new ApiResponse<{boxed_ret}>(localVarResponse.statusCode(), localVarResponse.headers(), localVarResponse.data());"
                ));
            }
            _ => {
                c.line(
                    "return new ApiResponse<Void>(localVarResponse.statusCode(), localVarResponse.headers(), null);",
                );
            }
        }
        c.dedent();
        c.line("});");
        c.dedent();
    }

    c.dedent();
    c.line("}");
    c.blank();

    // 2. Ergonomic async method: `CompletableFuture<T>`
    emit_javadoc(
        c,
        op,
        "Asynchronous request returning the decoded response payload.",
    );
    if op.deprecated {
        c.line("@Deprecated");
    }
    c.line(format!(
        "public CompletableFuture<{boxed_ret}> {m_async}({sig}) {{"
    ));
    c.indent();
    c.line(format!(
        "return this.{m_http_async}({call_arg_list}).thenApply(ApiResponse::data);"
    ));
    c.dedent();
    c.line("}");
    c.blank();

    // 3. Synchronous method with HTTP status/headers: `ApiResponse<T>`
    emit_javadoc(
        c,
        op,
        "Synchronous request returning status code, headers, and response body.",
    );
    if op.deprecated {
        c.line("@Deprecated");
    }
    c.line(format!(
        "public ApiResponse<{boxed_ret}> {m_http}({sig}) throws ApiException {{"
    ));
    c.indent();
    c.line(format!(
        "return ApiClient.await(this.{m_http_async}({call_arg_list}));"
    ));
    c.dedent();
    c.line("}");
    c.blank();

    // 4. Synchronous ergonomic method: `T` (or `void`)
    emit_javadoc(
        c,
        op,
        "Synchronous request returning the decoded response payload.",
    );
    if op.deprecated {
        c.line("@Deprecated");
    }
    c.line(format!(
        "public {ret_type} {mname}({sig}) throws ApiException {{"
    ));
    c.indent();
    if is_void {
        c.line(format!("ApiClient.await(this.{m_async}({call_arg_list}));"));
    } else {
        c.line(format!(
            "return ApiClient.await(this.{m_async}({call_arg_list}));"
        ));
    }
    c.dedent();
    c.line("}");
}

fn emit_javadoc(c: &mut Code, op: &Operation, fallback_note: &str) {
    c.line("/**");
    if let Some(s) = &op.summary {
        c.line(format!(" * {}", comment_text(s)));
    }
    if let Some(d) = &op.description {
        c.line(format!(" * {}", comment_text(d)));
    }
    if op.summary.is_none() && op.description.is_none() {
        c.line(format!(" * {fallback_note}"));
    }
    c.line(" */");
}

fn async_api_client_java(ctx: &JavaCtx<'_>, ir: &Ir) -> String {
    let mut c = Code::new("    ");
    ctx.header(&mut c);
    c.line(format!("package {};", ctx.base_pkg));
    c.blank();
    c.line("import java.io.ByteArrayOutputStream;");
    c.line("import java.io.IOException;");
    c.line("import java.net.URI;");
    c.line("import java.net.URLEncoder;");
    c.line("import java.net.http.HttpClient;");
    c.line("import java.net.http.HttpRequest;");
    c.line("import java.net.http.HttpResponse;");
    c.line("import java.nio.charset.StandardCharsets;");
    c.line("import java.time.Duration;");
    c.line("import java.util.ArrayList;");
    c.line("import java.util.Base64;");
    c.line("import java.util.Collection;");
    c.line("import java.util.LinkedHashMap;");
    c.line("import java.util.List;");
    c.line("import java.util.Map;");
    c.line("import java.util.UUID;");
    c.line("import java.util.concurrent.CompletableFuture;");
    c.line("import java.util.concurrent.CompletionException;");
    c.line("import java.util.concurrent.ExecutionException;");
    c.line("import java.util.concurrent.Executor;");
    c.line("import java.util.concurrent.ExecutorService;");
    c.line("import java.util.concurrent.Executors;");
    c.blank();

    c.line("/**");
    c.line(" * Modern zero-dependency JDK 21 {@link java.net.http.HttpClient} async/sync SDK transport.");
    c.line(" */");
    c.line("public class ApiClient implements AutoCloseable {");
    c.indent();
    c.line(format!(
        "public static final String DEFAULT_BASE_PATH = {};",
        dq_string(&ir.base_path)
    ));
    c.blank();
    c.line("private String basePath = DEFAULT_BASE_PATH;");
    c.line("private HttpClient httpClient;");
    c.line("private ExecutorService ownedExecutor;");
    c.line("private Duration requestTimeout = Duration.ofSeconds(30);");
    c.line("private String bearerToken;");
    c.line("private String username;");
    c.line("private String password;");
    c.line("private final Map<String, String> apiKeys = new LinkedHashMap<>();");
    c.line("private final Map<String, String> defaultHeaders = new LinkedHashMap<>();");
    c.blank();

    c.line("public ApiClient() {");
    c.line("    this.httpClient = HttpClient.newBuilder()");
    c.line("        .connectTimeout(Duration.ofSeconds(30))");
    c.line("        .build();");
    c.line("}");
    c.blank();

    c.line("private ApiClient(Builder b) {");
    c.indent();
    c.line("this.basePath = b.basePath;");
    c.line("this.requestTimeout = b.requestTimeout;");
    c.line("this.bearerToken = b.bearerToken;");
    c.line("this.username = b.username;");
    c.line("this.password = b.password;");
    c.line("this.apiKeys.putAll(b.apiKeys);");
    c.line("this.defaultHeaders.putAll(b.defaultHeaders);");
    c.line("if (b.httpClient != null) {");
    c.line("    this.httpClient = b.httpClient;");
    c.line("} else {");
    c.line("    HttpClient.Builder hb = HttpClient.newBuilder().connectTimeout(b.connectTimeout);");
    c.line("    if (b.httpVersion != null) {");
    c.line("        hb.version(b.httpVersion);");
    c.line("    }");
    c.line("    if (b.executor != null) {");
    c.line("        hb.executor(b.executor);");
    c.line("    } else if (b.virtualThreads) {");
    c.line("        this.ownedExecutor = Executors.newVirtualThreadPerTaskExecutor();");
    c.line("        hb.executor(this.ownedExecutor);");
    c.line("    }");
    c.line("    this.httpClient = hb.build();");
    c.line("}");
    c.dedent();
    c.line("}");
    c.blank();

    c.line("public static Builder builder() {");
    c.line("    return new Builder();");
    c.line("}");
    c.blank();

    c.raw(
        r#"    public static final class Builder {
        private String basePath = DEFAULT_BASE_PATH;
        private HttpClient httpClient;
        private HttpClient.Version httpVersion;
        private Duration connectTimeout = Duration.ofSeconds(30);
        private Duration requestTimeout = Duration.ofSeconds(30);
        private Executor executor;
        private boolean virtualThreads = false;
        private String bearerToken;
        private String username;
        private String password;
        private final Map<String, String> apiKeys = new LinkedHashMap<>();
        private final Map<String, String> defaultHeaders = new LinkedHashMap<>();

        public Builder basePath(String basePath) {
            this.basePath = basePath == null ? DEFAULT_BASE_PATH : basePath.replaceAll("/+$", "");
            return this;
        }

        public Builder httpClient(HttpClient httpClient) {
            this.httpClient = httpClient;
            return this;
        }

        public Builder httpVersion(HttpClient.Version version) {
            this.httpVersion = version;
            return this;
        }

        public Builder connectTimeout(Duration timeout) {
            if (timeout != null) this.connectTimeout = timeout;
            return this;
        }

        public Builder requestTimeout(Duration timeout) {
            this.requestTimeout = timeout;
            return this;
        }

        public Builder executor(Executor executor) {
            this.executor = executor;
            return this;
        }

        public Builder useVirtualThreads() {
            this.virtualThreads = true;
            return this;
        }

        public Builder bearerToken(String token) {
            this.bearerToken = token;
            return this;
        }

        public Builder basicAuth(String username, String password) {
            this.username = username;
            this.password = password;
            return this;
        }

        public Builder apiKey(String name, String value) {
            this.apiKeys.put(name, value);
            return this;
        }

        public Builder defaultHeader(String name, String value) {
            this.defaultHeaders.put(name, value);
            return this;
        }

        public ApiClient build() {
            return new ApiClient(this);
        }
    }

"#,
    );

    c.line("public String getBasePath() { return this.basePath; }");
    c.line("public HttpClient getHttpClient() { return this.httpClient; }");
    c.line("public ApiClient setBasePath(String basePath) { this.basePath = basePath.replaceAll(\"/+$\", \"\"); return this; }");
    c.line("public ApiClient setHttpClient(HttpClient httpClient) { this.httpClient = httpClient; return this; }");
    c.line("public ApiClient setRequestTimeout(Duration timeout) { this.requestTimeout = timeout; return this; }");
    c.line(
        "public ApiClient setBearerToken(String token) { this.bearerToken = token; return this; }",
    );
    c.line("public ApiClient setBasicAuth(String username, String password) { this.username = username; this.password = password; return this; }");
    c.line("public ApiClient setApiKey(String name, String value) { this.apiKeys.put(name, value); return this; }");
    c.line("public ApiClient addDefaultHeader(String name, String value) { this.defaultHeaders.put(name, value); return this; }");
    c.blank();

    c.line("@Override");
    c.line("public void close() {");
    c.line("    if (this.ownedExecutor != null) {");
    c.line("        this.ownedExecutor.close();");
    c.line("    }");
    c.line("}");
    c.blank();

    c.line("public static <T> T await(CompletableFuture<T> future) throws ApiException {");
    c.indent();
    c.line("try {");
    c.line("    return future.get();");
    c.line("} catch (InterruptedException e) {");
    c.line("    Thread.currentThread().interrupt();");
    c.line("    throw new ApiException(\"Interrupted waiting for HTTP response\", e);");
    c.line("} catch (ExecutionException | CompletionException e) {");
    c.line("    Throwable cause = e.getCause();");
    c.line("    while (cause instanceof CompletionException && cause.getCause() != null) {");
    c.line("        cause = cause.getCause();");
    c.line("    }");
    c.line("    if (cause instanceof ApiException apiEx) {");
    c.line("        throw apiEx;");
    c.line("    }");
    c.line("    throw new ApiException(cause == null ? \"HTTP call failed\" : cause.getMessage(), cause == null ? e : cause);");
    c.line("}");
    c.dedent();
    c.line("}");
    c.blank();

    c.line("public static String urlEncode(String value) {");
    c.line("    return URLEncoder.encode(value == null ? \"\" : value, StandardCharsets.UTF_8).replace(\"+\", \"%20\");");
    c.line("}");
    c.blank();

    c.line("public static String paramToString(Object value, String delimiter) {");
    c.line("    if (value == null) return \"\";");
    c.line("    if (value instanceof Collection<?> col) {");
    c.line("        List<String> parts = new ArrayList<>();");
    c.line("        for (Object item : col) parts.add(String.valueOf(item));");
    c.line("        return String.join(delimiter == null ? \",\" : delimiter, parts);");
    c.line("    }");
    c.line("    return String.valueOf(value);");
    c.line("}");
    c.blank();
    c.line("public static String paramToString(Object value) {");
    c.line("    return paramToString(value, \",\");");
    c.line("}");
    c.blank();

    c.line("public static void addQueryParam(Map<String, List<String>> query, String key, Object value, String delimiter) {");
    c.line("    if (value == null) return;");
    c.line("    List<String> bucket = query.computeIfAbsent(key, k -> new ArrayList<>());");
    c.line("    if (value instanceof Collection<?> col) {");
    c.line("        if (delimiter == null) {");
    c.line("            for (Object item : col) { if (item != null) bucket.add(String.valueOf(item)); }");
    c.line("        } else {");
    c.line("            bucket.add(paramToString(col, delimiter));");
    c.line("        }");
    c.line("    } else {");
    c.line("        bucket.add(String.valueOf(value));");
    c.line("    }");
    c.line("}");
    c.blank();

    // Spec-driven security scheme wiring
    c.line("private void applyAuth(List<String> authNames, Map<String, List<String>> queryParams, Map<String, String> headers, Map<String, String> cookies) {");
    c.indent();
    c.line("for (String auth : authNames) {");
    c.indent();
    c.line("switch (auth) {");
    c.indent();
    for (name, scheme) in &ir.security_schemes {
        let lit = dq_string(name);
        match scheme {
            SecurityScheme::Bearer { .. }
            | SecurityScheme::OAuth2
            | SecurityScheme::OpenIdConnect => {
                c.line(format!("case {lit} -> {{"));
                c.line("    if (this.bearerToken != null && !this.bearerToken.isEmpty()) {");
                c.line("        headers.putIfAbsent(\"Authorization\", \"Bearer \" + this.bearerToken);");
                c.line("    }");
                c.line("}");
            }
            SecurityScheme::Basic => {
                c.line(format!("case {lit} -> {{"));
                c.line("    if (this.username != null || this.password != null) {");
                c.line("        String creds = (this.username == null ? \"\" : this.username) + \":\" + (this.password == null ? \"\" : this.password);");
                c.line("        headers.putIfAbsent(\"Authorization\", \"Basic \" + Base64.getEncoder().encodeToString(creds.getBytes(StandardCharsets.UTF_8)));");
                c.line("    }");
                c.line("}");
            }
            SecurityScheme::ApiKey {
                name: key_name,
                location,
            } => {
                let klit = dq_string(key_name);
                c.line(format!("case {lit} -> {{"));
                c.line(format!(
                    "    String k = this.apiKeys.getOrDefault({lit}, this.apiKeys.get({klit}));"
                ));
                c.line("    if (k != null && !k.isEmpty()) {");
                match location {
                    ParamLocation::Query => {
                        c.line(format!(
                            "        addQueryParam(queryParams, {klit}, k, null);"
                        ));
                    }
                    ParamLocation::Cookie => {
                        c.line(format!("        cookies.putIfAbsent({klit}, k);"));
                    }
                    _ => {
                        c.line(format!("        headers.putIfAbsent({klit}, k);"));
                    }
                }
                c.line("    }");
                c.line("}");
            }
        }
    }
    c.line("default -> {}");
    c.dedent();
    c.line("}");
    c.dedent();
    c.line("}");
    c.dedent();
    c.line("}");
    c.blank();

    c.raw(
        r#"    private static byte[] encodeMultipart(String boundary, Map<?, ?> form) {
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        for (Map.Entry<?, ?> e : form.entrySet()) {
            String fieldName = String.valueOf(e.getKey()).replace("\"", "");
            Object val = e.getValue();
            if (val == null) continue;
            byte[] header;
            byte[] payload;
            if (val instanceof byte[] bytes) {
                header = ("--" + boundary + "\r\nContent-Disposition: form-data; name=\"" + fieldName
                    + "\"; filename=\"" + fieldName + ".bin\"\r\nContent-Type: application/octet-stream\r\n\r\n")
                    .getBytes(StandardCharsets.UTF_8);
                payload = bytes;
            } else {
                header = ("--" + boundary + "\r\nContent-Disposition: form-data; name=\"" + fieldName
                    + "\"\r\n\r\n").getBytes(StandardCharsets.UTF_8);
                payload = String.valueOf(val).getBytes(StandardCharsets.UTF_8);
            }
            out.writeBytes(header);
            out.writeBytes(payload);
            out.writeBytes("\r\n".getBytes(StandardCharsets.UTF_8));
        }
        out.writeBytes(("--" + boundary + "--\r\n").getBytes(StandardCharsets.UTF_8));
        return out.toByteArray();
    }

    private HttpRequest buildRequest(
        String method,
        String path,
        Map<String, List<String>> queryParams,
        Map<String, String> headerParams,
        Map<String, String> cookieParams,
        Object body,
        String contentType,
        List<String> authNames
    ) {
        Map<String, List<String>> q = new LinkedHashMap<>(queryParams);
        Map<String, String> h = new LinkedHashMap<>(this.defaultHeaders);
        h.putAll(headerParams);
        Map<String, String> cookies = new LinkedHashMap<>(cookieParams);
        applyAuth(authNames, q, h, cookies);

        StringBuilder url = new StringBuilder(this.basePath);
        if (!path.startsWith("/")) {
            url.append('/');
        }
        url.append(path);
        if (!q.isEmpty()) {
            char sep = url.indexOf("?") >= 0 ? '&' : '?';
            for (Map.Entry<String, List<String>> e : q.entrySet()) {
                for (String val : e.getValue()) {
                    url.append(sep).append(urlEncode(e.getKey())).append('=').append(urlEncode(val));
                    sep = '&';
                }
            }
        }

        if (!cookies.isEmpty()) {
            StringBuilder cookieHeader = new StringBuilder();
            for (Map.Entry<String, String> e : cookies.entrySet()) {
                if (!cookieHeader.isEmpty()) cookieHeader.append("; ");
                cookieHeader.append(e.getKey()).append('=').append(urlEncode(e.getValue()));
            }
            h.put("Cookie", cookieHeader.toString());
        }

        HttpRequest.BodyPublisher publisher = HttpRequest.BodyPublishers.noBody();
        if (body != null) {
            if (contentType != null && contentType.startsWith("multipart/form-data") && body instanceof Map<?, ?> form) {
                String boundary = "----OpenApiBoundary" + UUID.randomUUID().toString().replace("-", "");
                h.put("Content-Type", "multipart/form-data; boundary=" + boundary);
                publisher = HttpRequest.BodyPublishers.ofByteArray(encodeMultipart(boundary, form));
            } else if (contentType != null && contentType.startsWith("application/x-www-form-urlencoded") && body instanceof Map<?, ?> form) {
                StringBuilder encoded = new StringBuilder();
                for (Map.Entry<?, ?> e : form.entrySet()) {
                    if (!encoded.isEmpty()) encoded.append('&');
                    encoded.append(urlEncode(String.valueOf(e.getKey()))).append('=').append(urlEncode(String.valueOf(e.getValue())));
                }
                h.putIfAbsent("Content-Type", "application/x-www-form-urlencoded");
                publisher = HttpRequest.BodyPublishers.ofString(encoded.toString(), StandardCharsets.UTF_8);
            } else if (body instanceof byte[] bytes) {
                h.putIfAbsent("Content-Type", contentType == null ? "application/octet-stream" : contentType);
                publisher = HttpRequest.BodyPublishers.ofByteArray(bytes);
            } else if (contentType != null && contentType.startsWith("text/")) {
                h.putIfAbsent("Content-Type", contentType);
                publisher = HttpRequest.BodyPublishers.ofString(String.valueOf(body), StandardCharsets.UTF_8);
            } else {
                h.putIfAbsent("Content-Type", contentType == null ? "application/json" : contentType);
                publisher = HttpRequest.BodyPublishers.ofString(JsonSupport.stringify(body), StandardCharsets.UTF_8);
            }
        }

        HttpRequest.Builder builder = HttpRequest.newBuilder(URI.create(url.toString()))
            .method(method, publisher);
        if (this.requestTimeout != null) {
            builder.timeout(this.requestTimeout);
        }
        for (Map.Entry<String, String> e : h.entrySet()) {
            builder.header(e.getKey(), e.getValue());
        }
        return builder.build();
    }

    public CompletableFuture<ApiResponse<String>> sendAsync(
        String method,
        String path,
        Map<String, List<String>> queryParams,
        Map<String, String> headerParams,
        Map<String, String> cookieParams,
        Object body,
        String contentType,
        List<String> authNames
    ) {
        HttpRequest req;
        try {
            req = buildRequest(method, path, queryParams, headerParams, cookieParams, body, contentType, authNames);
        } catch (RuntimeException e) {
            return CompletableFuture.failedFuture(new ApiException("Failed to build request for " + method + " " + path, e));
        }
        return this.httpClient
            .sendAsync(req, HttpResponse.BodyHandlers.ofString(StandardCharsets.UTF_8))
            .handle((resp, err) -> {
                if (err != null) {
                    Throwable cause = err instanceof CompletionException && err.getCause() != null ? err.getCause() : err;
                    throw new CompletionException(new ApiException("I/O error calling " + method + " " + path, cause));
                }
                if (resp.statusCode() < 200 || resp.statusCode() >= 300) {
                    throw new CompletionException(new ApiException(
                        resp.statusCode(),
                        "HTTP " + resp.statusCode() + " calling " + method + " " + path,
                        resp.headers().map(),
                        resp.body()
                    ));
                }
                return new ApiResponse<>(resp.statusCode(), resp.headers().map(), resp.body());
            });
    }

    public CompletableFuture<ApiResponse<byte[]>> sendBytesAsync(
        String method,
        String path,
        Map<String, List<String>> queryParams,
        Map<String, String> headerParams,
        Map<String, String> cookieParams,
        Object body,
        String contentType,
        List<String> authNames
    ) {
        HttpRequest req;
        try {
            req = buildRequest(method, path, queryParams, headerParams, cookieParams, body, contentType, authNames);
        } catch (RuntimeException e) {
            return CompletableFuture.failedFuture(new ApiException("Failed to build request for " + method + " " + path, e));
        }
        return this.httpClient
            .sendAsync(req, HttpResponse.BodyHandlers.ofByteArray())
            .handle((resp, err) -> {
                if (err != null) {
                    Throwable cause = err instanceof CompletionException && err.getCause() != null ? err.getCause() : err;
                    throw new CompletionException(new ApiException("I/O error calling " + method + " " + path, cause));
                }
                if (resp.statusCode() < 200 || resp.statusCode() >= 300) {
                    throw new CompletionException(new ApiException(
                        resp.statusCode(),
                        "HTTP " + resp.statusCode() + " calling " + method + " " + path,
                        resp.headers().map(),
                        new String(resp.body(), StandardCharsets.UTF_8)
                    ));
                }
                return new ApiResponse<>(resp.statusCode(), resp.headers().map(), resp.body());
            });
    }

    public ApiResponse<String> send(
        String method,
        String path,
        Map<String, List<String>> queryParams,
        Map<String, String> headerParams,
        Map<String, String> cookieParams,
        Object body,
        String contentType,
        List<String> authNames
    ) throws ApiException {
        HttpRequest req = buildRequest(method, path, queryParams, headerParams, cookieParams, body, contentType, authNames);
        try {
            HttpResponse<String> resp = this.httpClient.send(req, HttpResponse.BodyHandlers.ofString(StandardCharsets.UTF_8));
            if (resp.statusCode() < 200 || resp.statusCode() >= 300) {
                throw new ApiException(resp.statusCode(), "HTTP " + resp.statusCode() + " calling " + method + " " + path, resp.headers().map(), resp.body());
            }
            return new ApiResponse<>(resp.statusCode(), resp.headers().map(), resp.body());
        } catch (IOException e) {
            throw new ApiException("I/O error calling " + method + " " + path, e);
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
            throw new ApiException("Interrupted calling " + method + " " + path, e);
        }
    }

    public ApiResponse<byte[]> sendBytes(
        String method,
        String path,
        Map<String, List<String>> queryParams,
        Map<String, String> headerParams,
        Map<String, String> cookieParams,
        Object body,
        String contentType,
        List<String> authNames
    ) throws ApiException {
        HttpRequest req = buildRequest(method, path, queryParams, headerParams, cookieParams, body, contentType, authNames);
        try {
            HttpResponse<byte[]> resp = this.httpClient.send(req, HttpResponse.BodyHandlers.ofByteArray());
            if (resp.statusCode() < 200 || resp.statusCode() >= 300) {
                throw new ApiException(resp.statusCode(), "HTTP " + resp.statusCode() + " calling " + method + " " + path, resp.headers().map(), new String(resp.body(), StandardCharsets.UTF_8));
            }
            return new ApiResponse<>(resp.statusCode(), resp.headers().map(), resp.body());
        } catch (IOException e) {
            throw new ApiException("I/O error calling " + method + " " + path, e);
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
            throw new ApiException("Interrupted calling " + method + " " + path, e);
        }
    }
"#,
    );
    c.dedent();
    c.line("}");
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
    <artifactId>openapi-java-httpclient</artifactId>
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

fn readme_file(ir: &Ir, base_pkg: &str, ctx: &JavaCtx<'_>) -> String {
    let mut s = format!(
        "# {} — Java 21 HttpClient Async/Sync SDK\n\nGenerated by [openapi-generator-rs](https://github.com/louismarie/openapi-generator-rs) from OpenAPI document version `{}`.\n\n",
        ir.title, ir.version
    );
    s.push_str("Modern zero-dependency JDK 21 SDK built on `java.net.http.HttpClient`, `CompletableFuture<T>` async + sync methods, virtual threads, Java `record`/POJO models, and built-in `JsonSupport`.\n\n```java\n");
    s.push_str(&format!("import {base_pkg}.ApiClient;\n"));
    if let Some((tag, _)) = ir.operations_by_tag().into_iter().next() {
        let cls = api_class_name(&tag);
        s.push_str(&format!(
            "import {base_pkg}.api.{cls};\n\ntry (ApiClient client = ApiClient.builder()\n        .basePath({})\n        .useVirtualThreads()\n        .build()) {{\n    {cls} api = new {cls}(client);\n}}\n",
            dq_string(&ir.base_path)
        ));
    }
    s.push_str("```\n\n## Models\n\n");
    for n in ctx.names.values() {
        s.push_str(&format!("- `{n}`\n"));
    }
    s
}

//! `php-server` generator: idiomatic, strict PHP 8.3 (`declare(strict_types=1);`) HTTP server
//! router, per-tag handler interfaces, controllers, typed DTO classes with `fromArray`/`toArray`,
//! and JSON response writer — ZERO external Composer dependencies!
//!
//! Verified with `php -l` (every generated `.php` file) and live `php -S` HTTP cross-language
//! interop tests.

use super::php::{
    api_class_name, dedupe_ci, is_php_backed_enum, object_serializer_php, php_method_name,
    php_string, php_var_name, resolve_namespace_with_default, PhpCtx,
};
use super::Code;
use crate::error::Result;
use crate::ir::*;
use crate::naming::{comment_text, dedupe};
use crate::{GeneratedSdk, GeneratorOptions};
use std::collections::{BTreeMap, BTreeSet};

pub fn generate(ir: &Ir, opts: &GeneratorOptions) -> Result<GeneratedSdk> {
    let root_ns = resolve_namespace_with_default(opts, "OpenAPI\\Server");
    let ctx = PhpCtx::new(ir, &root_ns);
    let mut files = BTreeMap::new();

    files.insert("composer.json".to_string(), composer_json(ir, &root_ns));
    files.insert("lib/autoload.php".to_string(), autoload_php(&ctx));
    files.insert(
        "lib/ObjectSerializer.php".to_string(),
        object_serializer_php(&ctx),
    );
    files.insert(
        "lib/ApiServerException.php".to_string(),
        api_server_exception_php(&ctx),
    );
    files.insert(
        "lib/ServerRequest.php".to_string(),
        server_request_php(&ctx),
    );
    files.insert(
        "lib/ServerResponse.php".to_string(),
        server_response_php(&ctx),
    );
    files.insert("lib/Router.php".to_string(), router_php(&ctx, ir));

    for (ir_name, model) in &ir.models {
        let php_name = ctx.model_name(ir_name);
        let content = ctx.model_file(&php_name, model);
        files.insert(format!("lib/Model/{php_name}.php"), content);
    }

    let groups = ir.operations_by_tag();
    let mut used_api_classes_lower = BTreeSet::new();
    let mut handler_names: BTreeMap<String, String> = BTreeMap::new();
    let mut controller_names: BTreeMap<String, String> = BTreeMap::new();
    let mut operations = BTreeMap::new();

    for (tag, ops) in &groups {
        let base_cls = api_class_name(tag);
        let handler_iface = dedupe_ci(
            &format!("{base_cls}HandlerInterface"),
            &mut used_api_classes_lower,
        );
        let controller_cls = dedupe_ci(
            &format!("{base_cls}Controller"),
            &mut used_api_classes_lower,
        );
        handler_names.insert(tag.clone(), handler_iface.clone());
        controller_names.insert(tag.clone(), controller_cls.clone());

        let (iface_src, ctrl_src, methods) =
            emit_tag_handler_and_controller(&ctx, &handler_iface, &controller_cls, ops);
        for (op_id, m) in methods {
            operations.insert(op_id, m);
        }
        files.insert(format!("lib/Api/{handler_iface}.php"), iface_src);
        files.insert(format!("lib/Api/{controller_cls}.php"), ctrl_src);
    }

    files.insert(
        "public/index.php".to_string(),
        public_index_php(&ctx, &controller_names),
    );
    files.insert(
        "README.md".to_string(),
        readme_file(ir, &root_ns, &ctx, &handler_names, &controller_names),
    );

    Ok(GeneratedSdk {
        target: "php-server".to_string(),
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

enum PhpSlot<'a> {
    Param(&'a Parameter),
    Body(&'a RequestBody),
    Form(&'a FormField),
}

struct PhpOpParam<'a> {
    var: String,
    ty: TypeRef,
    required: bool,
    slot: PhpSlot<'a>,
}

fn collect_op_params<'a>(op: &'a Operation) -> Vec<PhpOpParam<'a>> {
    let mut used = BTreeSet::new();
    used.insert("request".to_string());
    let mut out = Vec::new();
    for p in &op.params {
        let var = dedupe(&php_var_name(&p.name), &mut used);
        out.push(PhpOpParam {
            var,
            ty: p.ty.clone(),
            required: p.required,
            slot: PhpSlot::Param(p),
        });
    }
    if let Some(b) = &op.body {
        match b.kind {
            BodyKind::Multipart | BodyKind::FormUrlEncoded => {
                for f in &b.form_fields {
                    let var = dedupe(&php_var_name(&f.name), &mut used);
                    out.push(PhpOpParam {
                        var,
                        ty: f.ty.clone(),
                        required: f.required,
                        slot: PhpSlot::Form(f),
                    });
                }
            }
            _ => {
                let var = dedupe(&php_var_name(&b.param_name), &mut used);
                let ty = match b.kind {
                    BodyKind::Binary | BodyKind::Text => TypeRef::new(TypeKind::String),
                    _ => b.ty.clone().unwrap_or_else(TypeRef::any),
                };
                out.push(PhpOpParam {
                    var,
                    ty,
                    required: b.required,
                    slot: PhpSlot::Body(b),
                });
            }
        }
    }
    out
}

fn emit_tag_handler_and_controller(
    ctx: &PhpCtx<'_>,
    handler_iface: &str,
    controller_cls: &str,
    ops: &[&Operation],
) -> (String, String, Vec<(String, String)>) {
    let api_ns = format!("{}\\Api", ctx.root_ns);
    let req_fqcn = format!("\\{}\\ServerRequest", ctx.root_ns);
    let res_fqcn = format!("\\{}\\ServerResponse", ctx.root_ns);
    let router_fqcn = format!("\\{}\\Router", ctx.root_ns);
    let exc_fqcn = format!("\\{}\\ApiServerException", ctx.root_ns);

    let mut iface = Code::new("    ");
    ctx.header(&mut iface, &api_ns);
    iface.line(format!("interface {handler_iface}"));
    iface.line("{");
    iface.indent();

    let mut ctrl = Code::new("    ");
    ctx.header(&mut ctrl, &api_ns);
    ctrl.line(format!("final class {controller_cls}"));
    ctrl.line("{");
    ctrl.indent();
    ctrl.line(format!(
        "public function __construct(private readonly {handler_iface} $handler) {{}}"
    ));
    ctrl.blank();
    ctrl.line(format!(
        "public function register({router_fqcn} $router): void"
    ));
    ctrl.line("{");
    ctrl.indent();

    let mut used_methods_lower = BTreeSet::new();
    used_methods_lower.insert("register".to_string());
    let mut methods = Vec::new();

    for op in ops {
        let method = dedupe_ci(&php_method_name(&op.operation_id), &mut used_methods_lower);
        methods.push((op.operation_id.clone(), method.clone()));
        let params = collect_op_params(op);

        // Handler interface method doc + signature
        if op.summary.is_some() || op.description.is_some() || op.deprecated {
            iface.line("/**");
            if let Some(s) = &op.summary {
                iface.line(format!(" * {}", comment_text(s)));
            }
            if let Some(d) = &op.description {
                iface.line(format!(" * {}", comment_text(d)));
            }
            if op.deprecated {
                iface.line(" * @deprecated");
            }
            iface.line(" */");
        }
        let mut sig_parts: Vec<String> = Vec::with_capacity(params.len() + 1);
        for p in &params {
            let ptype = ctx.php_type(&p.ty, !p.required);
            sig_parts.push(format!("{ptype} ${}", p.var));
        }
        sig_parts.push(format!("{req_fqcn} $request"));
        iface.line(format!(
            "public function {method}({}): {res_fqcn};",
            sig_parts.join(", ")
        ));
        iface.blank();

        // Controller route registration
        let rpath = route_path(op);
        ctrl.line("$router->add(");
        ctrl.indent();
        ctrl.line(format!("{},", php_string(&op.method)));
        ctrl.line(format!("{},", php_string(&rpath)));
        ctrl.line(format!("function ({req_fqcn} $__req): {res_fqcn} {{"));
        ctrl.indent();

        let has_form = params.iter().any(|p| matches!(p.slot, PhpSlot::Form(_)));
        if has_form {
            let form_req = op.body.as_ref().is_some_and(|b| b.required);
            ctrl.line(format!("$__form = $__req->formBody({form_req});"));
        }

        let mut call_args = Vec::with_capacity(params.len() + 1);
        for (idx, p) in params.iter().enumerate() {
            let arg_var = format!("$__arg{idx}");
            emit_php_param_extraction(&mut ctrl, ctx, p, &arg_var, &exc_fqcn);
            call_args.push(arg_var);
        }
        call_args.push("$__req".to_string());

        ctrl.line(format!(
            "return $this->handler->{method}({});",
            call_args.join(", ")
        ));
        ctrl.dedent();
        ctrl.line("},");
        ctrl.dedent();
        ctrl.line(");");
    }

    iface.dedent();
    iface.line("}");

    ctrl.dedent();
    ctrl.line("}");
    ctrl.dedent();
    ctrl.line("}");

    (iface.finish(), ctrl.finish(), methods)
}

fn parse_php_scalar_expr(
    ctx: &PhpCtx<'_>,
    ty: &TypeRef,
    label: &str,
    raw_expr: &str,
    depth: usize,
) -> String {
    let lbl = php_string(label);
    let req_cls = format!("\\{}\\ServerRequest", ctx.root_ns);
    match &ty.kind {
        TypeKind::String | TypeKind::Uuid | TypeKind::Decimal | TypeKind::Binary => {
            format!("(string) {raw_expr}")
        }
        TypeKind::Integer | TypeKind::Long => {
            format!("{req_cls}::parseInt({lbl}, (string) {raw_expr})")
        }
        TypeKind::Float | TypeKind::Double | TypeKind::Number => {
            format!("{req_cls}::parseFloat({lbl}, (string) {raw_expr})")
        }
        TypeKind::Boolean => format!("{req_cls}::parseBool({lbl}, (string) {raw_expr})"),
        TypeKind::Date | TypeKind::DateTime => {
            format!("{req_cls}::parseDateTime({lbl}, (string) {raw_expr})")
        }
        TypeKind::Any => raw_expr.to_string(),
        TypeKind::FreeFormObject => {
            format!("{req_cls}::parseJsonValue({lbl}, (string) {raw_expr}, true)")
        }
        TypeKind::Model(m) => {
            let fqcn = ctx.model_fqcn(m);
            match ctx.ir.model(m).map(|md| &md.kind) {
                Some(ModelKind::Enum(em)) if is_php_backed_enum(em) => {
                    let coerced = match em.base {
                        EnumBase::Integer => {
                            format!("{req_cls}::parseInt({lbl}, (string) {raw_expr})")
                        }
                        _ => format!("(string) {raw_expr}"),
                    };
                    format!("{fqcn}::from({coerced})")
                }
                Some(ModelKind::Enum(_)) | Some(ModelKind::Union(_)) => {
                    format!("{fqcn}::fromValue({req_cls}::parseJsonValue({lbl}, (string) {raw_expr}, false))")
                }
                _ => format!(
                    "{fqcn}::fromArray({req_cls}::parseJsonValue({lbl}, (string) {raw_expr}, true))"
                ),
            }
        }
        TypeKind::Enum(e) => match e.values.base {
            EnumBase::Integer => format!("{req_cls}::parseInt({lbl}, (string) {raw_expr})"),
            EnumBase::Number => format!("{req_cls}::parseFloat({lbl}, (string) {raw_expr})"),
            EnumBase::Boolean => format!("{req_cls}::parseBool({lbl}, (string) {raw_expr})"),
            EnumBase::String => format!("(string) {raw_expr}"),
        },
        TypeKind::Const(lit) => match lit {
            EnumLiteral::Int(_) => format!("{req_cls}::parseInt({lbl}, (string) {raw_expr})"),
            EnumLiteral::Num(_) => format!("{req_cls}::parseFloat({lbl}, (string) {raw_expr})"),
            EnumLiteral::Bool(_) => format!("{req_cls}::parseBool({lbl}, (string) {raw_expr})"),
            EnumLiteral::Str(_) => format!("(string) {raw_expr}"),
        },
        TypeKind::Array(inner) => {
            let v = format!("$__el{depth}");
            let inner_expr = parse_php_scalar_expr(ctx, inner, label, &v, depth + 1);
            format!(
                "({raw_expr} === '' ? [] : array_values(array_map(static fn (string {v}): mixed => {inner_expr}, explode(',', (string) {raw_expr}))))"
            )
        }
        TypeKind::Tuple(_) | TypeKind::Map(_) => {
            format!("{req_cls}::parseJsonValue({lbl}, (string) {raw_expr}, true)")
        }
    }
}

fn emit_php_param_extraction(
    c: &mut Code,
    ctx: &PhpCtx<'_>,
    p: &PhpOpParam<'_>,
    arg_var: &str,
    exc_fqcn: &str,
) {
    let req_cls = format!("\\{}\\ServerRequest", ctx.root_ns);
    match p.slot {
        PhpSlot::Param(param) => {
            let wire = php_string(&param.name);
            let raw_var = format!("{arg_var}_raw");
            match param.location {
                ParamLocation::Path => {
                    c.line(format!("{raw_var} = $__req->pathParam({wire});"));
                    let expr = parse_php_scalar_expr(ctx, &param.ty, &param.name, &raw_var, 0);
                    c.line(format!("{arg_var} = {expr};"));
                }
                ParamLocation::Query => {
                    if let TypeKind::Array(inner) = &param.ty.kind {
                        let delim_lit = match param.delimiter() {
                            Some(d) => php_string(d),
                            None => "null".to_string(),
                        };
                        c.line(format!(
                            "{raw_var} = $__req->queryParamList({wire}, {delim_lit}, {});",
                            param.required
                        ));
                        let elem = parse_php_scalar_expr(ctx, inner, &param.name, "$__el0", 1);
                        c.line(format!(
                            "{arg_var} = {raw_var} === null ? null : array_values(array_map(static fn (string $__el0): mixed => {elem}, {raw_var}));"
                        ));
                    } else {
                        c.line(format!(
                            "{raw_var} = $__req->queryParam({wire}, {});",
                            param.required
                        ));
                        let expr = parse_php_scalar_expr(ctx, &param.ty, &param.name, &raw_var, 0);
                        c.line(format!("{arg_var} = {raw_var} === null ? null : ({expr});"));
                    }
                }
                ParamLocation::Header => {
                    c.line(format!(
                        "{raw_var} = $__req->headerParam({wire}, {});",
                        param.required
                    ));
                    let expr = parse_php_scalar_expr(ctx, &param.ty, &param.name, &raw_var, 0);
                    c.line(format!("{arg_var} = {raw_var} === null ? null : ({expr});"));
                }
                ParamLocation::Cookie => {
                    c.line(format!(
                        "{raw_var} = $__req->cookieParam({wire}, {});",
                        param.required
                    ));
                    let expr = parse_php_scalar_expr(ctx, &param.ty, &param.name, &raw_var, 0);
                    c.line(format!("{arg_var} = {raw_var} === null ? null : ({expr});"));
                }
            }
        }
        PhpSlot::Body(body) => {
            let raw_var = format!("{arg_var}_raw");
            match body.kind {
                BodyKind::Text | BodyKind::Binary => {
                    c.line(format!("{arg_var} = $__req->textBody({});", body.required));
                }
                _ => {
                    c.line(format!("{raw_var} = $__req->jsonBody({});", body.required));
                    if let TypeKind::Model(m) = &p.ty.kind {
                        if let Some(ModelKind::Object(o)) = ctx.ir.model(m).map(|md| &md.kind) {
                            let req_keys: Vec<String> = o
                                .properties
                                .iter()
                                .filter(|prop| prop.required && !prop.read_only)
                                .map(|prop| php_string(&prop.name))
                                .collect();
                            let keys_arr = format!("[{}]", req_keys.join(", "));
                            let lbl = php_string(&body.param_name);
                            if body.required && !p.ty.nullable {
                                c.line(format!(
                                    "{raw_var} = {req_cls}::validateRequiredObject({lbl}, {raw_var}, {keys_arr});"
                                ));
                            } else {
                                c.line(format!("if ({raw_var} !== null) {{"));
                                c.line(format!(
                                    "    {raw_var} = {req_cls}::validateRequiredObject({lbl}, {raw_var}, {keys_arr});"
                                ));
                                c.line("}");
                            }
                        }
                    }
                    let hydrated = ctx.hydrate_expr(&p.ty, &raw_var, !body.required, 0);
                    c.line(format!("{arg_var} = {hydrated};"));
                }
            }
        }
        PhpSlot::Form(field) => {
            let wire = php_string(&field.name);
            let raw_var = format!("{arg_var}_raw");
            c.line(format!(
                "{raw_var} = array_key_exists({wire}, $__form) ? $__form[{wire}] : null;"
            ));
            if field.required {
                c.line(format!("if ({raw_var} === null) {{"));
                c.line(format!(
                    "    throw {exc_fqcn}::badRequest({});",
                    php_string(&format!("missing required form field '{}'", field.name))
                ));
                c.line("}");
                let expr = parse_php_scalar_expr(ctx, &field.ty, &field.name, &raw_var, 0);
                c.line(format!("{arg_var} = {expr};"));
            } else {
                let expr = parse_php_scalar_expr(ctx, &field.ty, &field.name, &raw_var, 0);
                c.line(format!("{arg_var} = {raw_var} === null ? null : ({expr});"));
            }
        }
    }
}

fn composer_json(ir: &Ir, root_ns: &str) -> String {
    let psr4_ns = format!("{}\\\\", root_ns.replace('\\', "\\\\"));
    format!(
        r#"{{
    "name": "openapitools/openapi-php-server",
    "version": "{version}",
    "description": "Strict PHP 8.3 zero-dependency OpenAPI HTTP server generated by openapi-generator-rs",
    "require": {{
        "php": "^8.2 || ^8.3"
    }},
    "autoload": {{
        "psr-4": {{
            "{psr4_ns}": "lib/"
        }}
    }}
}}
"#,
        version = ir.version.replace('"', "")
    )
}

fn autoload_php(ctx: &PhpCtx<'_>) -> String {
    let mut c = Code::new("    ");
    ctx.header(&mut c, &ctx.root_ns);
    let prefix = format!("{}\\", ctx.root_ns);
    c.line("spl_autoload_register(static function (string $class): void {");
    c.indent();
    c.line(format!("$prefix = {};", php_string(&prefix)));
    c.line("$len = strlen($prefix);");
    c.line("if (strncmp($prefix, $class, $len) !== 0) {");
    c.line("    return;");
    c.line("}");
    c.line("$relative = substr($class, $len);");
    c.line("$file = __DIR__ . '/' . str_replace('\\\\', '/', $relative) . '.php';");
    c.line("if (is_file($file)) {");
    c.line("    require_once $file;");
    c.line("}");
    c.dedent();
    c.line("});");
    c.finish()
}

fn api_server_exception_php(ctx: &PhpCtx<'_>) -> String {
    let mut c = Code::new("    ");
    ctx.header(&mut c, &ctx.root_ns);
    c.raw(
        r#"final class ApiServerException extends \RuntimeException
{
    /**
     * @param array<string, string> $headers
     */
    public function __construct(
        private readonly int $statusCode,
        string $message,
        private readonly mixed $payload = null,
        private readonly array $headers = [],
        ?\Throwable $previous = null,
    ) {
        parent::__construct($message, $statusCode, $previous);
    }

    public function getStatusCode(): int
    {
        return $this->statusCode;
    }

    public function getPayload(): mixed
    {
        return $this->payload;
    }

    /** @return array<string, string> */
    public function getHeaders(): array
    {
        return $this->headers;
    }

    public static function badRequest(string $message, mixed $payload = null): self
    {
        return new self(400, $message, $payload);
    }

    public static function unauthorized(string $message = 'Unauthorized', mixed $payload = null): self
    {
        return new self(401, $message, $payload);
    }

    public static function forbidden(string $message = 'Forbidden', mixed $payload = null): self
    {
        return new self(403, $message, $payload);
    }

    public static function notFound(string $message = 'Not Found', mixed $payload = null): self
    {
        return new self(404, $message, $payload);
    }

    /** @param list<string> $allow */
    public static function methodNotAllowed(array $allow): self
    {
        $headers = $allow !== [] ? ['Allow' => implode(', ', $allow)] : [];
        return new self(
            405,
            'Method Not Allowed',
            ['error' => 'Method Not Allowed', 'status' => 405, 'allow' => $allow],
            $headers,
        );
    }

    public static function conflict(string $message, mixed $payload = null): self
    {
        return new self(409, $message, $payload);
    }

    public static function unprocessableEntity(string $message, mixed $payload = null): self
    {
        return new self(422, $message, $payload);
    }

    public static function internalServerError(string $message = 'Internal Server Error', mixed $payload = null): self
    {
        return new self(500, $message, $payload);
    }
}
"#,
    );
    c.finish()
}

fn server_request_php(ctx: &PhpCtx<'_>) -> String {
    let mut c = Code::new("    ");
    ctx.header(&mut c, &ctx.root_ns);
    c.raw(
        r#"final readonly class ServerRequest
{
    /**
     * @param array<string, string> $pathParams
     * @param array<string, list<string>> $queryParams
     * @param array<string, string> $headers
     * @param array<string, string> $cookies
     */
    public function __construct(
        public string $method,
        public string $path,
        public array $pathParams = [],
        public array $queryParams = [],
        public array $headers = [],
        public array $cookies = [],
        public string $rawBody = '',
    ) {}

    public static function fromGlobals(): self
    {
        $method = strtoupper((string) ($_SERVER['REQUEST_METHOD'] ?? 'GET'));
        $requestUri = (string) ($_SERVER['REQUEST_URI'] ?? '/');
        $parsedPath = parse_url($requestUri, PHP_URL_PATH);
        $path = is_string($parsedPath) && $parsedPath !== '' ? $parsedPath : '/';

        $queryString = (string) ($_SERVER['QUERY_STRING'] ?? '');
        if ($queryString === '') {
            $parsedQuery = parse_url($requestUri, PHP_URL_QUERY);
            if (is_string($parsedQuery)) {
                $queryString = $parsedQuery;
            }
        }
        $queryParams = self::parseQueryString($queryString);

        $headers = [];
        if (function_exists('getallheaders')) {
            $all = getallheaders();
            if (is_array($all)) {
                foreach ($all as $k => $v) {
                    $headers[strtolower((string) $k)] = (string) $v;
                }
            }
        }
        foreach ($_SERVER as $k => $v) {
            if (!is_string($k) || !is_scalar($v)) {
                continue;
            }
            if (str_starts_with($k, 'HTTP_')) {
                $name = strtolower(str_replace('_', '-', substr($k, 5)));
                if (!isset($headers[$name])) {
                    $headers[$name] = (string) $v;
                }
            } elseif ($k === 'CONTENT_TYPE' && !isset($headers['content-type'])) {
                $headers['content-type'] = (string) $v;
            } elseif ($k === 'CONTENT_LENGTH' && !isset($headers['content-length'])) {
                $headers['content-length'] = (string) $v;
            }
        }

        $cookies = [];
        foreach ($_COOKIE as $k => $v) {
            if (is_scalar($v)) {
                $cookies[(string) $k] = (string) $v;
            }
        }

        $raw = file_get_contents('php://input');
        $rawBody = is_string($raw) ? $raw : '';

        return new self(
            method: $method,
            path: $path,
            pathParams: [],
            queryParams: $queryParams,
            headers: $headers,
            cookies: $cookies,
            rawBody: $rawBody,
        );
    }

    /** @return array<string, list<string>> */
    public static function parseQueryString(string $queryString): array
    {
        $out = [];
        if ($queryString === '') {
            return $out;
        }
        foreach (explode('&', $queryString) as $pair) {
            if ($pair === '') {
                continue;
            }
            $parts = explode('=', $pair, 2);
            $key = urldecode($parts[0]);
            $val = isset($parts[1]) ? urldecode($parts[1]) : '';
            if ($key !== '') {
                $out[$key][] = $val;
            }
        }
        return $out;
    }

    /** @param array<string, string> $pathParams */
    public function withPathParams(array $pathParams): self
    {
        return new self(
            method: $this->method,
            path: $this->path,
            pathParams: $pathParams,
            queryParams: $this->queryParams,
            headers: $this->headers,
            cookies: $this->cookies,
            rawBody: $this->rawBody,
        );
    }

    public function pathParam(string $name): string
    {
        if (!array_key_exists($name, $this->pathParams)) {
            throw ApiServerException::badRequest("missing required path parameter '{$name}'");
        }
        return $this->pathParams[$name];
    }

    public function queryParam(string $name, bool $required = false): ?string
    {
        if (!isset($this->queryParams[$name]) || $this->queryParams[$name] === []) {
            if ($required) {
                throw ApiServerException::badRequest("missing required query parameter '{$name}'");
            }
            return null;
        }
        return $this->queryParams[$name][0];
    }

    /** @return list<string>|null */
    public function queryParamList(string $name, ?string $delimiter = null, bool $required = false): ?array
    {
        if (!isset($this->queryParams[$name]) || $this->queryParams[$name] === []) {
            if ($required) {
                throw ApiServerException::badRequest("missing required query parameter '{$name}'");
            }
            return null;
        }
        $values = $this->queryParams[$name];
        if ($delimiter !== null && $delimiter !== '') {
            $split = [];
            foreach ($values as $item) {
                if ($item === '') {
                    continue;
                }
                foreach (explode($delimiter, $item) as $part) {
                    $split[] = $part;
                }
            }
            return $split;
        }
        return array_values($values);
    }

    public function headerParam(string $name, bool $required = false): ?string
    {
        $key = strtolower($name);
        if (!array_key_exists($key, $this->headers)) {
            if ($required) {
                throw ApiServerException::badRequest("missing required header '{$name}'");
            }
            return null;
        }
        return $this->headers[$key];
    }

    public function cookieParam(string $name, bool $required = false): ?string
    {
        if (!array_key_exists($name, $this->cookies)) {
            if ($required) {
                throw ApiServerException::badRequest("missing required cookie '{$name}'");
            }
            return null;
        }
        return $this->cookies[$name];
    }

    public function jsonBody(bool $required = false): mixed
    {
        $trimmed = trim($this->rawBody);
        if ($trimmed === '') {
            if ($required) {
                throw ApiServerException::badRequest('missing required JSON request body');
            }
            return null;
        }
        try {
            return json_decode($trimmed, true, 512, JSON_THROW_ON_ERROR);
        } catch (\JsonException) {
            throw ApiServerException::badRequest('malformed JSON request body');
        }
    }

    public function textBody(bool $required = false): ?string
    {
        if ($this->rawBody === '') {
            if ($required) {
                throw ApiServerException::badRequest('missing required request body');
            }
            return null;
        }
        return $this->rawBody;
    }

    /** @return array<string, string> */
    public function formBody(bool $required = false): array
    {
        if ($this->rawBody === '' && $_POST === []) {
            if ($required) {
                throw ApiServerException::badRequest('missing required form request body');
            }
            return [];
        }
        $out = [];
        if ($_POST !== []) {
            foreach ($_POST as $k => $v) {
                if (is_scalar($v)) {
                    $out[(string) $k] = (string) $v;
                }
            }
            return $out;
        }
        parse_str($this->rawBody, $parsed);
        foreach ($parsed as $k => $v) {
            if (is_scalar($v)) {
                $out[(string) $k] = (string) $v;
            }
        }
        return $out;
    }

    public static function parseInt(string $name, string $raw): int
    {
        $trimmed = trim($raw);
        if ($trimmed === '' || preg_match('/^-?\d+$/', $trimmed) !== 1) {
            throw ApiServerException::badRequest("parameter '{$name}' must be an integer, got '{$raw}'");
        }
        return (int) $trimmed;
    }

    public static function parseFloat(string $name, string $raw): float
    {
        $trimmed = trim($raw);
        if ($trimmed === '' || !is_numeric($trimmed)) {
            throw ApiServerException::badRequest("parameter '{$name}' must be a number, got '{$raw}'");
        }
        return (float) $trimmed;
    }

    public static function parseBool(string $name, string $raw): bool
    {
        $lower = strtolower(trim($raw));
        if ($lower === 'true' || $lower === '1' || $lower === 'yes') {
            return true;
        }
        if ($lower === 'false' || $lower === '0' || $lower === 'no') {
            return false;
        }
        throw ApiServerException::badRequest("parameter '{$name}' must be a boolean, got '{$raw}'");
    }

    public static function parseDateTime(string $name, string $raw): \DateTimeImmutable
    {
        try {
            return new \DateTimeImmutable($raw);
        } catch (\Throwable) {
            throw ApiServerException::badRequest("parameter '{$name}' must be a valid ISO date, got '{$raw}'");
        }
    }

    public static function parseJsonValue(string $name, string $raw, bool $requireArray): mixed
    {
        try {
            $decoded = json_decode($raw, true, 512, JSON_THROW_ON_ERROR);
        } catch (\JsonException) {
            throw ApiServerException::badRequest("parameter '{$name}' must be valid JSON");
        }
        if ($requireArray && !is_array($decoded)) {
            throw ApiServerException::badRequest("parameter '{$name}' must be a JSON object or array");
        }
        return $decoded;
    }

    /**
     * @param list<string> $requiredKeys
     * @return array<string, mixed>
     */
    public static function validateRequiredObject(string $name, mixed $value, array $requiredKeys): array
    {
        if (!is_array($value)) {
            throw ApiServerException::badRequest("request body '{$name}' must be a JSON object");
        }
        foreach ($requiredKeys as $key) {
            if (!array_key_exists($key, $value)) {
                throw ApiServerException::badRequest("missing required field '{$key}' in '{$name}'");
            }
        }
        /** @var array<string, mixed> $value */
        return $value;
    }
}
"#,
    );
    c.finish()
}

fn server_response_php(ctx: &PhpCtx<'_>) -> String {
    let mut c = Code::new("    ");
    ctx.header(&mut c, &ctx.root_ns);
    c.raw(
        r#"final readonly class ServerResponse
{
    /**
     * @param array<string, string> $headers
     */
    public function __construct(
        public int $statusCode = 200,
        public mixed $body = null,
        public array $headers = [],
        public string $contentType = 'application/json; charset=utf-8',
    ) {}

    /** @param array<string, string> $headers */
    public static function ok(mixed $body = null, array $headers = []): self
    {
        return new self(200, $body, $headers, 'application/json; charset=utf-8');
    }

    /** @param array<string, string> $headers */
    public static function created(mixed $body = null, array $headers = []): self
    {
        return new self(201, $body, $headers, 'application/json; charset=utf-8');
    }

    /** @param array<string, string> $headers */
    public static function noContent(array $headers = []): self
    {
        return new self(204, null, $headers, 'application/json; charset=utf-8');
    }

    /** @param array<string, string> $headers */
    public static function json(int $statusCode, mixed $body, array $headers = []): self
    {
        return new self($statusCode, $body, $headers, 'application/json; charset=utf-8');
    }

    /** @param array<string, string> $headers */
    public static function text(
        int $statusCode,
        string $body,
        string $contentType = 'text/plain; charset=utf-8',
        array $headers = [],
    ): self {
        return new self($statusCode, $body, $headers, $contentType);
    }

    /** @param array<string, string> $headers */
    public static function binary(
        int $statusCode,
        string $bytes,
        string $contentType = 'application/octet-stream',
        array $headers = [],
    ): self {
        return new self($statusCode, $bytes, $headers, $contentType);
    }

    public function encodeBody(): string
    {
        if ($this->statusCode === 204 || $this->statusCode === 304) {
            return '';
        }
        $isJson = str_contains(strtolower($this->contentType), 'json');
        if (!$isJson && is_string($this->body)) {
            return $this->body;
        }
        $sanitized = ObjectSerializer::sanitizeForSerialization($this->body);
        $encoded = json_encode($sanitized, JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE);
        return $encoded === false ? 'null' : $encoded;
    }

    public function emit(): void
    {
        http_response_code($this->statusCode);
        $hasContentType = false;
        foreach ($this->headers as $name => $value) {
            if (strtolower($name) === 'content-type') {
                $hasContentType = true;
            }
            header($name . ': ' . $value);
        }
        if ($this->statusCode === 204 || $this->statusCode === 304) {
            return;
        }
        if (!$hasContentType) {
            header('Content-Type: ' . $this->contentType);
        }
        echo $this->encodeBody();
    }
}
"#,
    );
    c.finish()
}

fn router_php(ctx: &PhpCtx<'_>, ir: &Ir) -> String {
    let mut c = Code::new("    ");
    ctx.header(&mut c, &ctx.root_ns);
    c.line("final class Router");
    c.line("{");
    c.indent();
    c.line(format!(
        "public const DEFAULT_BASE_PATH = {};",
        php_string(&ir.base_path)
    ));
    c.blank();
    c.raw(
        r#"    /**
     * @var list<array{
     *     method: string,
     *     template: string,
     *     segments: list<array{param: ?string, literal: ?string}>,
     *     staticCount: int,
     *     handler: callable(ServerRequest): ServerResponse
     * }>
     */
    private array $routes = [];

    private readonly string $basePathPrefix;

    public function __construct(?string $basePath = null)
    {
        $this->basePathPrefix = self::extractBasePathPrefix($basePath ?? self::DEFAULT_BASE_PATH);
    }

    /**
     * @param callable(ServerRequest): ServerResponse $handler
     */
    public function add(string $method, string $pathTemplate, callable $handler): void
    {
        $normalized = self::normalizePath($pathTemplate);
        $compiled = self::compileTemplate($normalized);
        $this->routes[] = [
            'method' => strtoupper($method),
            'template' => $normalized,
            'segments' => $compiled['segments'],
            'staticCount' => $compiled['staticCount'],
            'handler' => $handler,
        ];
        usort($this->routes, static function (array $a, array $b): int {
            if ($b['staticCount'] !== $a['staticCount']) {
                return $b['staticCount'] <=> $a['staticCount'];
            }
            $lenCmp = count($a['segments']) <=> count($b['segments']);
            if ($lenCmp !== 0) {
                return $lenCmp;
            }
            return strcmp($a['template'], $b['template']);
        });
    }

    public function dispatch(ServerRequest $request): ServerResponse
    {
        try {
            $method = strtoupper($request->method);
            $path = self::normalizePath($request->path);
            if (
                $this->basePathPrefix !== ''
                && ($path === $this->basePathPrefix || str_starts_with($path, $this->basePathPrefix . '/'))
            ) {
                $stripped = substr($path, strlen($this->basePathPrefix));
                $path = self::normalizePath($stripped === '' ? '/' : $stripped);
            }
            $actual = self::splitSegments($path);
            $allowed = [];

            foreach ($this->routes as $route) {
                $params = self::matchSegments($route['segments'], $actual);
                if ($params !== null) {
                    if ($route['method'] === $method) {
                        $bound = $request->withPathParams($params);
                        return ($route['handler'])($bound);
                    }
                    $allowed[$route['method']] = true;
                }
            }

            if ($allowed !== []) {
                $methods = array_keys($allowed);
                sort($methods);
                throw ApiServerException::methodNotAllowed($methods);
            }
            throw ApiServerException::notFound("No route matches {$method} {$path}");
        } catch (ApiServerException $e) {
            $payload = $e->getPayload() ?? [
                'error' => $e->getMessage(),
                'status' => $e->getStatusCode(),
            ];
            return ServerResponse::json($e->getStatusCode(), $payload, $e->getHeaders());
        } catch (\ValueError $e) {
            return ServerResponse::json(400, [
                'error' => $e->getMessage(),
                'status' => 400,
            ]);
        } catch (\Throwable $e) {
            return ServerResponse::json(500, [
                'error' => $e->getMessage() !== '' ? $e->getMessage() : 'Internal Server Error',
                'status' => 500,
            ]);
        }
    }

    public function handleGlobals(): void
    {
        $this->dispatch(ServerRequest::fromGlobals())->emit();
    }

    private static function normalizePath(string $path): string
    {
        if ($path === '' || $path === '/') {
            return '/';
        }
        $out = str_starts_with($path, '/') ? $path : '/' . $path;
        if (strlen($out) > 1 && str_ends_with($out, '/')) {
            $out = rtrim($out, '/');
        }
        return $out === '' ? '/' : $out;
    }

    /** @return list<string> */
    private static function splitSegments(string $path): array
    {
        $norm = self::normalizePath($path);
        if ($norm === '/') {
            return [];
        }
        return explode('/', substr($norm, 1));
    }

    /**
     * @return array{segments: list<array{param: ?string, literal: ?string}>, staticCount: int}
     */
    private static function compileTemplate(string $template): array
    {
        $raw = self::splitSegments($template);
        $segments = [];
        $staticCount = 0;
        foreach ($raw as $part) {
            if (str_starts_with($part, '{') && str_ends_with($part, '}') && strlen($part) > 2) {
                $segments[] = ['param' => substr($part, 1, -1), 'literal' => null];
            } else {
                $staticCount++;
                $segments[] = ['param' => null, 'literal' => $part];
            }
        }
        return ['segments' => $segments, 'staticCount' => $staticCount];
    }

    /**
     * @param list<array{param: ?string, literal: ?string}> $compiled
     * @param list<string> $actual
     * @return array<string, string>|null
     */
    private static function matchSegments(array $compiled, array $actual): ?array
    {
        if (count($compiled) !== count($actual)) {
            return null;
        }
        $params = [];
        foreach ($compiled as $i => $seg) {
            $val = $actual[$i];
            if ($seg['param'] !== null) {
                $params[$seg['param']] = rawurldecode($val);
            } elseif ($seg['literal'] !== $val) {
                return null;
            }
        }
        return $params;
    }

    private static function extractBasePathPrefix(string $basePath): string
    {
        if ($basePath === '') {
            return '';
        }
        if (str_starts_with($basePath, 'http://') || str_starts_with($basePath, 'https://')) {
            $parsed = parse_url($basePath, PHP_URL_PATH);
            $pn = is_string($parsed) ? self::normalizePath($parsed) : '/';
            return $pn === '/' ? '' : $pn;
        }
        $pn = self::normalizePath($basePath);
        return $pn === '/' ? '' : $pn;
    }
}
"#,
    );
    c.finish()
}

fn public_index_php(ctx: &PhpCtx<'_>, controller_names: &BTreeMap<String, String>) -> String {
    let mut c = Code::new("    ");
    ctx.header(&mut c, &ctx.root_ns);
    c.line("require_once dirname(__DIR__) . '/lib/autoload.php';");
    c.blank();
    c.line("$router = new Router();");
    if !controller_names.is_empty() {
        c.line("// Register your concrete handler implementations:");
        for ctrl in controller_names.values() {
            c.line(format!(
                "// (new \\{}\\Api\\{ctrl}($myHandler))->register($router);",
                ctx.root_ns
            ));
        }
    }
    c.line("$router->handleGlobals();");
    c.finish()
}

fn readme_file(
    ir: &Ir,
    root_ns: &str,
    ctx: &PhpCtx<'_>,
    handler_names: &BTreeMap<String, String>,
    controller_names: &BTreeMap<String, String>,
) -> String {
    let mut s = format!(
        "# {} — PHP 8.3 Typed HTTP Server\n\nGenerated by [openapi-generator-rs](https://github.com/louismarie/openapi-generator-rs) from OpenAPI document version `{}`.\n\n",
        ir.title, ir.version
    );
    s.push_str(
        "Zero external Composer dependencies — strict PHP 8.3 (`declare(strict_types=1);`), per-tag handler interfaces, path/method `Router`, typed readonly DTOs with `fromArray`/`toArray`, and JSON `ServerResponse` writer.\n\n```php\n<?php\ndeclare(strict_types=1);\n\nrequire_once __DIR__ . '/lib/autoload.php';\n\n",
    );
    s.push_str(&format!("use {root_ns}\\Router;\n"));
    if let Some((tag, hiface)) = handler_names.iter().next() {
        if let Some(ctrl) = controller_names.get(tag) {
            s.push_str(&format!("use {root_ns}\\Api\\{ctrl};\n"));
            s.push_str(&format!("use {root_ns}\\Api\\{hiface};\n\n"));
            s.push_str(&format!(
                "$router = new Router();\n(new {ctrl}($myHandler))->register($router);\n$router->handleGlobals();\n"
            ));
        }
    }
    s.push_str("```\n\nRun locally with PHP's built-in web server:\n\n```bash\nphp -S 127.0.0.1:8080 public/index.php\n```\n\n## Models\n\n");
    for n in ctx.names.values() {
        s.push_str(&format!("- `{n}`\n"));
    }
    s
}

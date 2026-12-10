/* tslint:disable */
/* eslint-disable */
/**
{{BANNER}}
 */

export type ParamLocation = "path" | "query" | "header" | "cookie" | "form";
export type ParamValueType = "string" | "integer" | "number" | "boolean";
export type BodyKind = "" | "json" | "text" | "binary" | "form" | "multipart";

export interface ParamSpec {
    readonly wireName: string;
    readonly flagName: string;
    readonly location: ParamLocation;
    readonly valueType: ParamValueType;
    readonly required: boolean;
    readonly isArray: boolean;
    readonly delimiter: string;
}

export interface ApiKeyScheme {
    readonly name: string;
    readonly location: "header" | "query" | "cookie";
}

export interface CommandSpec {
    readonly name: string;
    readonly aliases: ReadonlyArray<string>;
    readonly method: string;
    readonly path: string;
    readonly summary: string;
    readonly params: ReadonlyArray<ParamSpec>;
    readonly bodyKind: BodyKind;
    readonly bodyContentType: string;
    readonly bodyRequired: boolean;
    readonly apiKeySchemes: ReadonlyArray<ApiKeyScheme>;
}

export interface GlobalOptions {
    baseUrl: string;
    bearerToken: string;
    basicAuth: string;
    apiKey: string;
    apiKeyHeader: string;
    extraHeaders: Record<string, string>;
    timeoutMs: number;
}

export interface CliConfig {
    readonly binName: string;
    readonly apiTitle: string;
    readonly apiVersion: string;
    readonly defaultBaseUrl: string;
    readonly commands: ReadonlyArray<CommandSpec>;
}

export interface CliIo {
    stdout(text: string): void;
    stderr(text: string): void;
    readStdin(): Promise<string>;
    readFile(path: string): Promise<string>;
    env(name: string): string | undefined;
}

interface ParsedArgs {
    global: GlobalOptions;
    subcommand: string;
    help: boolean;
    flags: Record<string, string[]>;
    bodyJson: string;
    hasBodyJson: boolean;
    bodyFile: string;
    hasBodyFile: boolean;
}

interface NodeLikeStream {
    setEncoding?: (enc: string) => void;
    on?: (event: string, listener: (chunk?: string) => void) => void;
    write?: (chunk: string) => void;
}

interface NodeLikeFs {
    readFileSync?: (path: string, encoding: string) => string;
}

interface NodeLikeProcess {
    argv?: string[];
    env?: Record<string, string | undefined>;
    stdin?: NodeLikeStream;
    stdout?: NodeLikeStream;
    stderr?: NodeLikeStream;
    exitCode?: number;
    getBuiltinModule?: (id: string) => unknown;
}

function getNodeProcess(): NodeLikeProcess | undefined {
    return (globalThis as { process?: NodeLikeProcess }).process;
}

export function createNodeCliIo(): CliIo {
    const proc = getNodeProcess();
    return {
        stdout(text: string): void {
            if (proc?.stdout?.write) {
                proc.stdout.write(text);
            } else {
                console.log(text.replace(/\n$/, ""));
            }
        },
        stderr(text: string): void {
            if (proc?.stderr?.write) {
                proc.stderr.write(text);
            } else {
                console.error(text.replace(/\n$/, ""));
            }
        },
        readStdin(): Promise<string> {
            return new Promise<string>((resolve, reject) => {
                const stdin = proc?.stdin;
                if (!stdin || !stdin.on) {
                    reject(new Error("stdin is not available in this runtime"));
                    return;
                }
                const chunks: string[] = [];
                if (stdin.setEncoding) {
                    stdin.setEncoding("utf8");
                }
                stdin.on("data", (chunk?: string) => {
                    if (typeof chunk === "string") {
                        chunks.push(chunk);
                    }
                });
                stdin.on("end", () => resolve(chunks.join("")));
                stdin.on("error", (err?: string) =>
                    reject(new Error(err ? String(err) : "failed to read stdin")),
                );
            });
        },
        async readFile(filePath: string): Promise<string> {
            const builtinFs = proc?.getBuiltinModule?.("node:fs") as NodeLikeFs | undefined;
            if (builtinFs?.readFileSync) {
                return builtinFs.readFileSync(filePath, "utf8");
            }
            const dynamicImport = new Function("m", "return import(m)") as (
                specifier: string,
            ) => Promise<{ readFile: (p: string, enc: string) => Promise<string> }>;
            const fsPromises = await dynamicImport("node:fs/promises");
            return fsPromises.readFile(filePath, "utf8");
        },
        env(name: string): string | undefined {
            return proc?.env?.[name];
        },
    };
}

function trimTrailingSlashes(url: string): string {
    return url.trim().replace(/\/+$/, "");
}

function defaultGlobalOptions(defaultBaseUrl: string, io: CliIo): GlobalOptions {
    const envBase = trimTrailingSlashes(io.env("OPENAPI_BASE_URL") ?? "");
    const fallbackBase = trimTrailingSlashes(defaultBaseUrl);
    const baseUrl = envBase || fallbackBase || "http://127.0.0.1:8080";
    return {
        baseUrl,
        bearerToken: io.env("OPENAPI_BEARER_TOKEN") ?? "",
        basicAuth: io.env("OPENAPI_BASIC_AUTH") ?? "",
        apiKey: io.env("OPENAPI_API_KEY") ?? "",
        apiKeyHeader: io.env("OPENAPI_API_KEY_HEADER") ?? "",
        extraHeaders: {},
        timeoutMs: 30000,
    };
}

function parseArgs(
    args: ReadonlyArray<string>,
    defaultBaseUrl: string,
    io: CliIo,
): ParsedArgs {
    const out: ParsedArgs = {
        global: defaultGlobalOptions(defaultBaseUrl, io),
        subcommand: "",
        help: false,
        flags: {},
        bodyJson: "",
        hasBodyJson: false,
        bodyFile: "",
        hasBodyFile: false,
    };

    for (let i = 0; i < args.length; i++) {
        const arg = args[i] ?? "";
        if (arg === "-h" || arg === "--help") {
            out.help = true;
            continue;
        }
        if (!arg.startsWith("-")) {
            if (out.subcommand === "") {
                out.subcommand = arg;
                continue;
            }
            throw new Error(`unexpected positional argument "${arg}"`);
        }

        let flagName = arg;
        let hasInline = false;
        let inlineVal = "";
        const eqIdx = arg.indexOf("=");
        if (eqIdx >= 0) {
            flagName = arg.slice(0, eqIdx);
            inlineVal = arg.slice(eqIdx + 1);
            hasInline = true;
        }

        const nextVal = (): string => {
            if (hasInline) {
                return inlineVal;
            }
            if (i + 1 < args.length) {
                i += 1;
                return args[i] ?? "";
            }
            throw new Error(`missing value for ${flagName}`);
        };

        switch (flagName) {
            case "--base-url":
                out.global.baseUrl = trimTrailingSlashes(nextVal());
                break;
            case "--bearer-token":
                out.global.bearerToken = nextVal();
                break;
            case "--basic-auth":
                out.global.basicAuth = nextVal();
                break;
            case "--api-key":
                out.global.apiKey = nextVal();
                break;
            case "--api-key-header":
                out.global.apiKeyHeader = nextVal();
                break;
            case "--header": {
                const v = nextVal();
                const colon = v.indexOf(":");
                if (colon <= 0) {
                    throw new Error(`invalid --header "${v}": expected Name: Value`);
                }
                const k = v.slice(0, colon).trim();
                const val = v.slice(colon + 1).trim();
                out.global.extraHeaders[k] = val;
                break;
            }
            case "--timeout-ms": {
                const raw = nextVal();
                const ms = Number(raw);
                if (!/^\d+$/.test(raw) || !Number.isFinite(ms) || ms <= 0) {
                    throw new Error(`invalid --timeout-ms "${raw}"`);
                }
                out.global.timeoutMs = ms;
                break;
            }
            case "--body-json":
                out.bodyJson = nextVal();
                out.hasBodyJson = true;
                break;
            case "--body-file":
                out.bodyFile = nextVal();
                out.hasBodyFile = true;
                break;
            default: {
                const v = nextVal();
                const bucket = out.flags[flagName] ?? [];
                bucket.push(v);
                out.flags[flagName] = bucket;
                break;
            }
        }
    }

    return out;
}

function validateTypedValue(flagName: string, valueType: ParamValueType, raw: string): void {
    switch (valueType) {
        case "integer":
            if (!/^[+-]?\d+$/.test(raw.trim())) {
                throw new Error(`invalid integer value "${raw}" for ${flagName}`);
            }
            break;
        case "number":
            if (raw.trim() === "" || !Number.isFinite(Number(raw))) {
                throw new Error(`invalid number value "${raw}" for ${flagName}`);
            }
            break;
        case "boolean": {
            const lower = raw.trim().toLowerCase();
            if (lower !== "true" && lower !== "false" && lower !== "1" && lower !== "0") {
                throw new Error(`invalid boolean value "${raw}" for ${flagName}`);
            }
            break;
        }
        case "string":
            break;
    }
}

function bytesToBase64(bytes: Uint8Array): string {
    const alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let out = "";
    for (let i = 0; i < bytes.length; i += 3) {
        const b0 = bytes[i] ?? 0;
        const b1 = i + 1 < bytes.length ? (bytes[i + 1] ?? 0) : 0;
        const b2 = i + 2 < bytes.length ? (bytes[i + 2] ?? 0) : 0;
        const n = (b0 << 16) | (b1 << 8) | b2;
        out += alphabet[(n >>> 18) & 63];
        out += alphabet[(n >>> 12) & 63];
        out += i + 1 < bytes.length ? alphabet[(n >>> 6) & 63] : "=";
        out += i + 2 < bytes.length ? alphabet[n & 63] : "=";
    }
    return out;
}

function utf8ToBase64(value: string): string {
    return bytesToBase64(new TextEncoder().encode(value));
}

function hasHeaderIgnoreCase(headers: Record<string, string>, name: string): boolean {
    const target = name.toLowerCase();
    for (const key of Object.keys(headers)) {
        if (key.toLowerCase() === target) {
            return true;
        }
    }
    return false;
}

function printCommandHelp(cmd: CommandSpec, io: CliIo): void {
    io.stdout(`Subcommand: ${cmd.name} (${cmd.method} ${cmd.path})\n`);
    if (cmd.summary !== "") {
        io.stdout(`  ${cmd.summary}\n`);
    }
    if (cmd.params.length > 0) {
        io.stdout("\nParameters:\n");
        for (const p of cmd.params) {
            const req = p.required ? "required" : "optional";
            io.stdout(`  ${p.flagName} <${p.valueType}> (${req}, ${p.location}: ${p.wireName})\n`);
        }
    }
    if (cmd.bodyKind !== "") {
        const req = cmd.bodyRequired ? "required" : "optional";
        io.stdout(
            `\nRequest Body:\n  --body-json <JSON|-> / --body-file <PATH> (${req}, ${cmd.bodyKind})\n`,
        );
    }
}

function printRootHelp(config: CliConfig, io: CliIo): void {
    io.stdout(`${config.apiTitle} (${config.apiVersion}) — TypeScript Node CLI Client\n\n`);
    io.stdout(`USAGE:\n  ${config.binName} <SUBCOMMAND> [FLAGS]\n\n`);
    io.stdout("GLOBAL FLAGS:\n");
    io.stdout(
        `  --base-url <URL>          Target API base URL (default: ${config.defaultBaseUrl}, env: OPENAPI_BASE_URL)\n`,
    );
    io.stdout("  --bearer-token <TOKEN>    Bearer auth token (env: OPENAPI_BEARER_TOKEN)\n");
    io.stdout("  --api-key <KEY>           API key value (env: OPENAPI_API_KEY)\n");
    io.stdout("  --api-key-header <NAME>   Override API key header name (default: X-API-Key)\n");
    io.stdout("  --basic-auth <USER:PASS>  HTTP Basic credentials (env: OPENAPI_BASIC_AUTH)\n");
    io.stdout("  --header <Name: Value>    Extra HTTP header (repeatable)\n");
    io.stdout("  --timeout-ms <MS>         HTTP request timeout in milliseconds (default: 30000)\n");
    io.stdout("  -h, --help                Print help information\n");
    io.stdout("\nBUILT-IN COMMANDS:\n");
    io.stdout("  list-commands             List all available subcommands\n");
    io.stdout("  version                   Print API version\n");
    io.stdout(`\nOPERATIONS (${config.commands.length}):\n`);
    for (const c of config.commands) {
        const padded = c.name.padEnd(32, " ");
        io.stdout(`  ${padded} ${c.method} ${c.path}\n`);
    }
}

export function formatBody(raw: string): string {
    const trimmed = raw.trim();
    if (trimmed === "") {
        return "";
    }
    try {
        const parsed: unknown = JSON.parse(trimmed);
        return JSON.stringify(parsed, null, 2);
    } catch {
        return trimmed;
    }
}

async function loadBodyText(
    parsed: ParsedArgs,
    io: CliIo,
): Promise<{ hasBody: boolean; body: string }> {
    if (parsed.hasBodyJson) {
        if (parsed.bodyJson === "-") {
            const raw = await io.readStdin();
            return { hasBody: true, body: raw };
        }
        return { hasBody: true, body: parsed.bodyJson };
    }
    if (parsed.hasBodyFile) {
        const raw = await io.readFile(parsed.bodyFile);
        return { hasBody: true, body: raw };
    }
    return { hasBody: false, body: "" };
}

async function executeCommand(
    cmd: CommandSpec,
    parsed: ParsedArgs,
    io: CliIo,
    fetchImpl: (input: string, init?: RequestInit) => Promise<Response>,
): Promise<number> {
    if (parsed.help) {
        printCommandHelp(cmd, io);
        return 0;
    }

    let resolvedPath = cmd.path;
    const queryPairs: Array<[string, string]> = [];
    const headers: Record<string, string> = {};
    for (const [k, v] of Object.entries(parsed.global.extraHeaders)) {
        headers[k] = v;
    }
    const cookies: string[] = [];
    const formPairs: Array<[string, string]> = [];

    for (const p of cmd.params) {
        const vals = parsed.flags[p.flagName] ?? [];
        for (const v of vals) {
            try {
                validateTypedValue(p.flagName, p.valueType, v);
            } catch (err) {
                const msg = err instanceof Error ? err.message : String(err);
                io.stderr(`error: ${msg}\n`);
                return 2;
            }
        }
        if (p.required && vals.length === 0) {
            io.stderr(`error: missing required ${p.location} parameter ${p.flagName}\n`);
            return 2;
        }
        if (vals.length === 0) {
            continue;
        }
        switch (p.location) {
            case "path": {
                const placeholder = `{${p.wireName}}`;
                const encoded = encodeURIComponent(vals[0] ?? "");
                resolvedPath = resolvedPath.split(placeholder).join(encoded);
                break;
            }
            case "query":
                if (p.isArray && p.delimiter !== "") {
                    queryPairs.push([p.wireName, vals.join(p.delimiter)]);
                } else if (p.isArray) {
                    for (const v of vals) {
                        queryPairs.push([p.wireName, v]);
                    }
                } else {
                    queryPairs.push([p.wireName, vals[0] ?? ""]);
                }
                break;
            case "header":
                if (p.isArray) {
                    const delim = p.delimiter !== "" ? p.delimiter : ",";
                    headers[p.wireName] = vals.join(delim);
                } else {
                    headers[p.wireName] = vals[0] ?? "";
                }
                break;
            case "cookie":
                cookies.push(`${p.wireName}=${encodeURIComponent(vals[0] ?? "")}`);
                break;
            case "form":
                for (const v of vals) {
                    formPairs.push([p.wireName, v]);
                }
                break;
        }
    }

    if (parsed.global.bearerToken !== "" && !hasHeaderIgnoreCase(headers, "authorization")) {
        headers["Authorization"] = `Bearer ${parsed.global.bearerToken}`;
    }
    if (parsed.global.basicAuth !== "" && !hasHeaderIgnoreCase(headers, "authorization")) {
        headers["Authorization"] = `Basic ${utf8ToBase64(parsed.global.basicAuth)}`;
    }
    if (parsed.global.apiKey !== "") {
        if (cmd.apiKeySchemes.length > 0) {
            for (const scheme of cmd.apiKeySchemes) {
                if (scheme.location === "query") {
                    queryPairs.push([scheme.name, parsed.global.apiKey]);
                } else if (scheme.location === "cookie") {
                    cookies.push(`${scheme.name}=${encodeURIComponent(parsed.global.apiKey)}`);
                } else {
                    const hdr =
                        parsed.global.apiKeyHeader !== ""
                            ? parsed.global.apiKeyHeader
                            : scheme.name;
                    headers[hdr] = parsed.global.apiKey;
                }
            }
        } else {
            const hdr =
                parsed.global.apiKeyHeader !== "" ? parsed.global.apiKeyHeader : "X-API-Key";
            headers[hdr] = parsed.global.apiKey;
        }
    }

    if (cookies.length > 0 && !hasHeaderIgnoreCase(headers, "cookie")) {
        headers["Cookie"] = cookies.join("; ");
    }

    let loaded: { hasBody: boolean; body: string };
    try {
        loaded = await loadBodyText(parsed, io);
    } catch (err) {
        const msg = err instanceof Error ? err.message : String(err);
        io.stderr(`error: ${msg}\n`);
        return 2;
    }

    let requestBody: string | undefined;
    switch (cmd.bodyKind) {
        case "json":
            if (loaded.hasBody) {
                try {
                    JSON.parse(loaded.body);
                } catch {
                    io.stderr("error: invalid --body-json payload: malformed JSON\n");
                    return 2;
                }
                const ct = cmd.bodyContentType !== "" ? cmd.bodyContentType : "application/json";
                if (!hasHeaderIgnoreCase(headers, "content-type")) {
                    headers["Content-Type"] = ct;
                }
                requestBody = loaded.body;
            } else if (cmd.bodyRequired) {
                io.stderr(
                    "error: missing required JSON request body (pass --body-json <JSON> or --body-file <PATH>)\n",
                );
                return 2;
            }
            break;
        case "text":
        case "binary":
            if (loaded.hasBody) {
                const ct =
                    cmd.bodyContentType !== ""
                        ? cmd.bodyContentType
                        : "application/octet-stream";
                if (!hasHeaderIgnoreCase(headers, "content-type")) {
                    headers["Content-Type"] = ct;
                }
                requestBody = loaded.body;
            } else if (cmd.bodyRequired) {
                io.stderr(
                    "error: missing required request body (pass --body-json or --body-file)\n",
                );
                return 2;
            }
            break;
        case "form":
        case "multipart":
            if (loaded.hasBody) {
                const ct =
                    cmd.bodyContentType !== ""
                        ? cmd.bodyContentType
                        : "application/x-www-form-urlencoded";
                if (!hasHeaderIgnoreCase(headers, "content-type")) {
                    headers["Content-Type"] = ct;
                }
                requestBody = loaded.body;
            } else if (formPairs.length > 0) {
                if (!hasHeaderIgnoreCase(headers, "content-type")) {
                    headers["Content-Type"] = "application/x-www-form-urlencoded";
                }
                const params = new URLSearchParams();
                for (const [k, v] of formPairs) {
                    params.append(k, v);
                }
                requestBody = params.toString();
            } else if (cmd.bodyRequired) {
                io.stderr("error: missing required form body\n");
                return 2;
            }
            break;
        default:
            if (loaded.hasBody) {
                if (!hasHeaderIgnoreCase(headers, "content-type")) {
                    headers["Content-Type"] = "application/json";
                }
                requestBody = loaded.body;
            }
            break;
    }

    if (!resolvedPath.startsWith("/")) {
        resolvedPath = `/${resolvedPath}`;
    }
    let targetUrl = `${parsed.global.baseUrl}${resolvedPath}`;
    if (queryPairs.length > 0) {
        const qs = queryPairs
            .map(([k, v]) => `${encodeURIComponent(k)}=${encodeURIComponent(v)}`)
            .join("&");
        targetUrl += `?${qs}`;
    }

    if (!hasHeaderIgnoreCase(headers, "accept")) {
        headers["Accept"] = "application/json, */*;q=0.8";
    }
    if (!hasHeaderIgnoreCase(headers, "user-agent")) {
        headers["User-Agent"] = "openapi-generator-rs-ts-node-cli/0.2.0";
    }

    const controller = new AbortController();
    const timer: ReturnType<typeof setTimeout> = setTimeout(() => {
        controller.abort();
    }, parsed.global.timeoutMs);

    let resp: Response;
    try {
        const init: RequestInit = {
            method: cmd.method,
            headers,
            signal: controller.signal,
        };
        if (requestBody !== undefined && cmd.method !== "GET" && cmd.method !== "HEAD") {
            init.body = requestBody;
        }
        resp = await fetchImpl(targetUrl, init);
    } catch (err) {
        const msg = err instanceof Error ? err.message : String(err);
        io.stderr(`error: HTTP request failed: ${msg}\n`);
        return 1;
    } finally {
        clearTimeout(timer);
    }

    let rawBody = "";
    try {
        rawBody = await resp.text();
    } catch (err) {
        const msg = err instanceof Error ? err.message : String(err);
        io.stderr(`error: failed to read HTTP response body: ${msg}\n`);
        return 1;
    }

    const formatted = formatBody(rawBody);
    if (resp.status >= 400) {
        const statusLine = `HTTP ${resp.status}${resp.statusText ? ` ${resp.statusText}` : ""}`;
        if (formatted !== "") {
            io.stderr(`${statusLine}\n${formatted}\n`);
        } else {
            io.stderr(`${statusLine}\n`);
        }
        return 1;
    }

    if (formatted !== "") {
        io.stdout(`${formatted}\n`);
    }
    return 0;
}

export async function runCli(
    config: CliConfig,
    argv?: ReadonlyArray<string>,
    io: CliIo = createNodeCliIo(),
    fetchImpl: (input: string, init?: RequestInit) => Promise<Response> = (u, init) =>
        fetch(u, init),
): Promise<number> {
    const args = argv ?? getNodeProcess()?.argv?.slice(2) ?? [];
    let parsed: ParsedArgs;
    try {
        parsed = parseArgs(args, config.defaultBaseUrl, io);
    } catch (err) {
        const msg = err instanceof Error ? err.message : String(err);
        io.stderr(`error: ${msg}\n`);
        return 2;
    }

    if (parsed.subcommand === "" || parsed.subcommand === "help") {
        printRootHelp(config, io);
        return 0;
    }
    if (parsed.subcommand === "version") {
        io.stdout(`${config.apiTitle} ${config.apiVersion}\n`);
        return 0;
    }
    if (parsed.subcommand === "list-commands") {
        const names = config.commands.map((c) => c.name).sort();
        for (const n of names) {
            io.stdout(`${n}\n`);
        }
        return 0;
    }

    for (const cmd of config.commands) {
        if (cmd.name === parsed.subcommand || cmd.aliases.includes(parsed.subcommand)) {
            return executeCommand(cmd, parsed, io, fetchImpl);
        }
    }

    io.stderr(
        `error: unknown subcommand "${parsed.subcommand}" (run \`${config.binName} --help\` for usage)\n`,
    );
    return 2;
}

export async function runCliAndExit(config: CliConfig): Promise<void> {
    const code = await runCli(config);
    const proc = getNodeProcess();
    if (proc) {
        proc.exitCode = code;
    }
}

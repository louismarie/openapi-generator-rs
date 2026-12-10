/* tslint:disable */
/* eslint-disable */
/**
{{BANNER}}
 */

export const BASE_PATH = {{BASE_PATH}}.replace(/\/+$/, "");
export const MCP_PROTOCOL_VERSION = "2024-11-05";

export type JsonRpcId = string | number | null;

export interface JsonRpcRequest {
    jsonrpc: "2.0";
    id?: JsonRpcId;
    method: string;
    params?: Record<string, unknown>;
}

export interface JsonRpcError {
    code: number;
    message: string;
    data?: unknown;
}

export interface JsonRpcResponse {
    jsonrpc: "2.0";
    id: JsonRpcId;
    result?: unknown;
    error?: JsonRpcError;
}

export interface JsonSchema {
    type?: string | ReadonlyArray<string>;
    description?: string;
    format?: string;
    enum?: ReadonlyArray<string | number | boolean>;
    const?: string | number | boolean;
    properties?: Record<string, JsonSchema>;
    required?: ReadonlyArray<string>;
    items?: JsonSchema;
    prefixItems?: ReadonlyArray<JsonSchema>;
    additionalProperties?: boolean | JsonSchema;
    oneOf?: ReadonlyArray<JsonSchema>;
    anyOf?: ReadonlyArray<JsonSchema>;
    nullable?: boolean;
    minLength?: number;
    maxLength?: number;
    pattern?: string;
    minimum?: number;
    maximum?: number;
    exclusiveMinimum?: number;
    exclusiveMaximum?: number;
    minItems?: number;
    maxItems?: number;
    uniqueItems?: boolean;
    $ref?: string;
}

export interface McpToolContent {
    type: "text";
    text: string;
}

export interface McpToolCallResult {
    content: McpToolContent[];
    isError?: boolean;
}

export interface McpToolDescriptor {
    name: string;
    description: string;
    inputSchema: JsonSchema;
}

export interface McpToolParamSpec {
    argName: string;
    wireName: string;
    location: "path" | "query" | "header" | "cookie" | "body" | "form";
    required: boolean;
    explode?: boolean;
    delimiter?: string;
    isFile?: boolean;
}

export interface McpSecuritySchemeSpec {
    type: "bearer" | "basic" | "apiKey" | "oauth2" | "openIdConnect";
    name?: string;
    in?: "header" | "query" | "cookie";
}

export interface McpToolDefinition {
    name: string;
    operationId: string;
    method: string;
    path: string;
    description: string;
    inputSchema: JsonSchema;
    params: ReadonlyArray<McpToolParamSpec>;
    contentType?: string;
    bodyKind?: "json" | "multipart" | "form" | "binary" | "text";
    responseKind: "json" | "binary" | "text" | "empty";
    security: ReadonlyArray<string>;
    deprecated?: boolean;
}

export type McpFetchFn = (input: string, init?: RequestInit) => Promise<Response>;

export interface McpBasicAuth {
    username: string;
    password: string;
}

export interface McpServerConfig {
    baseUrl?: string;
    serverName?: string;
    serverVersion?: string;
    bearerToken?: string | (() => string | Promise<string>);
    basicAuth?: McpBasicAuth;
    apiKeys?: Record<string, string>;
    defaultHeaders?: Record<string, string>;
    fetch?: McpFetchFn;
}

export interface McpStdioTransport {
    onLine: (handler: (line: string) => void) => void;
    writeLine: (line: string) => void;
}

const REF_PREFIX = "#/models/";

/**
 * Expands `#/models/<Name>` references into a self-contained JSON Schema object with
 * cycle protection and bounded recursion depth so MCP clients receive complete tool schemas.
 */
export function resolveJsonSchema(
    schema: JsonSchema,
    defs: Record<string, JsonSchema>,
    seen: ReadonlySet<string> = new Set(),
    depth = 0,
): JsonSchema {
    if (schema.$ref && schema.$ref.startsWith(REF_PREFIX)) {
        const modelName = schema.$ref.slice(REF_PREFIX.length);
        const target = defs[modelName];
        if (!target || seen.has(modelName) || depth >= 6) {
            const fallback: JsonSchema = {
                type: "object",
                description: schema.description ?? `Reference to ${modelName}`,
            };
            if (schema.nullable) {
                fallback.nullable = true;
            }
            return fallback;
        }
        const nextSeen = new Set(seen);
        nextSeen.add(modelName);
        const expanded = resolveJsonSchema(target, defs, nextSeen, depth + 1);
        const merged: JsonSchema = { ...expanded };
        if (schema.description) {
            merged.description = schema.description;
        }
        if (schema.nullable) {
            merged.nullable = true;
        }
        return merged;
    }

    const out: JsonSchema = { ...schema };
    if (schema.properties) {
        const props: Record<string, JsonSchema> = {};
        for (const [k, v] of Object.entries(schema.properties)) {
            props[k] = resolveJsonSchema(v, defs, seen, depth + 1);
        }
        out.properties = props;
    }
    if (schema.items) {
        out.items = resolveJsonSchema(schema.items, defs, seen, depth + 1);
    }
    if (schema.prefixItems) {
        out.prefixItems = schema.prefixItems.map((item) =>
            resolveJsonSchema(item, defs, seen, depth + 1),
        );
    }
    if (schema.additionalProperties && typeof schema.additionalProperties === "object") {
        out.additionalProperties = resolveJsonSchema(
            schema.additionalProperties,
            defs,
            seen,
            depth + 1,
        );
    }
    if (schema.oneOf) {
        out.oneOf = schema.oneOf.map((v) => resolveJsonSchema(v, defs, seen, depth + 1));
    }
    if (schema.anyOf) {
        out.anyOf = schema.anyOf.map((v) => resolveJsonSchema(v, defs, seen, depth + 1));
    }
    return out;
}

export function mapValues<T>(data: any, fn: (item: any) => T): { [key: string]: T } {
    if (data == null || typeof data !== "object") {
        return {};
    }
    const out: { [key: string]: T } = {};
    for (const key of Object.keys(data)) {
        out[key] = fn(data[key]);
    }
    return out;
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

function stringifyParam(value: unknown, delimiter = ","): string {
    if (value === null || value === undefined) {
        return "";
    }
    if (Array.isArray(value)) {
        return value.map((item) => stringifyParam(item, delimiter)).join(delimiter);
    }
    if (value instanceof Date) {
        return value.toISOString();
    }
    if (typeof value === "object") {
        return JSON.stringify(value);
    }
    return String(value);
}

function isPlainObject(value: unknown): value is Record<string, unknown> {
    return typeof value === "object" && value !== null && !Array.isArray(value);
}

interface NodeLikeStream {
    setEncoding?: (enc: string) => void;
    on?: (event: string, listener: (chunk: string) => void) => void;
    write?: (chunk: string) => void;
}

interface NodeLikeProcess {
    stdin?: NodeLikeStream;
    stdout?: NodeLikeStream;
}

function createNodeStdioTransport(): McpStdioTransport {
    const proc = (globalThis as { process?: NodeLikeProcess }).process;
    if (!proc || !proc.stdin || !proc.stdout || !proc.stdin.on || !proc.stdout.write) {
        throw new Error(
            "Default stdio transport requires Node.js process.stdin/process.stdout; pass a custom McpStdioTransport instead.",
        );
    }
    const stdin = proc.stdin;
    const stdout = proc.stdout;
    return {
        onLine(handler: (line: string) => void): void {
            let buffer = "";
            if (stdin.setEncoding) {
                stdin.setEncoding("utf8");
            }
            stdin.on?.("data", (chunk: string) => {
                buffer += chunk;
                let idx = buffer.indexOf("\n");
                while (idx >= 0) {
                    const line = buffer.slice(0, idx).replace(/\r$/, "");
                    buffer = buffer.slice(idx + 1);
                    if (line.trim().length > 0) {
                        handler(line);
                    }
                    idx = buffer.indexOf("\n");
                }
            });
            stdin.on?.("end", () => {
                const rest = buffer.trim();
                if (rest.length > 0) {
                    handler(rest);
                }
            });
        },
        writeLine(line: string): void {
            stdout.write?.(line + "\n");
        },
    };
}

/**
 * Zero-dependency Model Context Protocol (MCP) JSON-RPC 2.0 tool server.
 *
 * Implements `initialize`, `ping`, `tools/list`, and `tools/call`, forwarding authenticated
 * requests via `fetch` to the target OpenAPI REST service.
 */
export class McpServer {
    private readonly toolMap: Map<string, McpToolDefinition>;
    private readonly descriptors: McpToolDescriptor[];
    private readonly securitySchemes: Record<string, McpSecuritySchemeSpec>;
    private readonly baseUrl: string;
    private readonly serverName: string;
    private readonly serverVersion: string;
    private readonly bearerToken?: string | (() => string | Promise<string>);
    private readonly basicAuth?: McpBasicAuth;
    private readonly apiKeys: Record<string, string>;
    private readonly defaultHeaders: Record<string, string>;
    private readonly fetchFn: McpFetchFn;

    constructor(
        tools: ReadonlyArray<McpToolDefinition>,
        modelSchemas: Record<string, JsonSchema>,
        securitySchemes: Record<string, McpSecuritySchemeSpec>,
        config: McpServerConfig = {},
    ) {
        this.toolMap = new Map();
        this.descriptors = [];
        for (const tool of tools) {
            this.toolMap.set(tool.name, tool);
            this.descriptors.push({
                name: tool.name,
                description: tool.description,
                inputSchema: resolveJsonSchema(tool.inputSchema, modelSchemas),
            });
        }
        this.securitySchemes = { ...securitySchemes };
        this.baseUrl = (config.baseUrl ?? BASE_PATH).replace(/\/+$/, "");
        this.serverName = config.serverName ?? "openapi-mcp-server";
        this.serverVersion = config.serverVersion ?? "1.0.0";
        this.bearerToken = config.bearerToken;
        this.basicAuth = config.basicAuth;
        this.apiKeys = { ...(config.apiKeys ?? {}) };
        this.defaultHeaders = { ...(config.defaultHeaders ?? {}) };
        this.fetchFn =
            config.fetch ??
            ((input: string, init?: RequestInit) => globalThis.fetch(input, init));
    }

    /** Returns every registered MCP tool with fully resolved JSON Schema `inputSchema`. */
    listTools(): McpToolDescriptor[] {
        return this.descriptors.map((d) => ({
            name: d.name,
            description: d.description,
            inputSchema: d.inputSchema,
        }));
    }

    /** Invokes a single MCP tool and forwards the authenticated HTTP request to the backend API. */
    async callTool(
        name: string,
        rawArgs: Record<string, unknown> = {},
    ): Promise<McpToolCallResult> {
        const tool = this.toolMap.get(name);
        if (!tool) {
            return {
                isError: true,
                content: [
                    {
                        type: "text",
                        text: JSON.stringify({ error: "Unknown tool", tool: name }),
                    },
                ],
            };
        }

        const args = rawArgs ?? {};
        for (const p of tool.params) {
            if (p.required && (args[p.argName] === undefined || args[p.argName] === null)) {
                return {
                    isError: true,
                    content: [
                        {
                            type: "text",
                            text: JSON.stringify({
                                error: "Missing required argument",
                                parameter: p.argName,
                                tool: tool.name,
                            }),
                        },
                    ],
                };
            }
        }

        let resolvedPath = tool.path;
        const queryPairs: Array<[string, string]> = [];
        const headers: Record<string, string> = { ...this.defaultHeaders };
        const cookies: Record<string, string> = {};
        let bodyValue: unknown = undefined;
        const formValues: Array<{ name: string; value: unknown; isFile: boolean }> = [];

        for (const p of tool.params) {
            const val = args[p.argName];
            if (val === undefined || val === null) {
                continue;
            }
            switch (p.location) {
                case "path": {
                    const encoded = encodeURIComponent(stringifyParam(val));
                    resolvedPath = resolvedPath.replace(`{${p.wireName}}`, encoded);
                    break;
                }
                case "query": {
                    if (Array.isArray(val)) {
                        if (p.delimiter) {
                            queryPairs.push([p.wireName, stringifyParam(val, p.delimiter)]);
                        } else {
                            for (const item of val) {
                                if (item !== undefined && item !== null) {
                                    queryPairs.push([p.wireName, stringifyParam(item)]);
                                }
                            }
                        }
                    } else {
                        queryPairs.push([p.wireName, stringifyParam(val)]);
                    }
                    break;
                }
                case "header": {
                    headers[p.wireName] = stringifyParam(val, p.delimiter ?? ",");
                    break;
                }
                case "cookie": {
                    cookies[p.wireName] = stringifyParam(val);
                    break;
                }
                case "body": {
                    bodyValue = val;
                    break;
                }
                case "form": {
                    formValues.push({
                        name: p.wireName,
                        value: val,
                        isFile: Boolean(p.isFile),
                    });
                    break;
                }
            }
        }

        await this.applyAuth(tool.security, queryPairs, headers, cookies);

        const cookieEntries = Object.entries(cookies);
        if (cookieEntries.length > 0) {
            headers["Cookie"] = cookieEntries
                .map(([k, v]) => `${k}=${encodeURIComponent(v)}`)
                .join("; ");
        }

        const normalizedPath = resolvedPath.startsWith("/") ? resolvedPath : `/${resolvedPath}`;
        let url = `${this.baseUrl}${normalizedPath}`;
        if (queryPairs.length > 0) {
            const qs = queryPairs
                .map(([k, v]) => `${encodeURIComponent(k)}=${encodeURIComponent(v)}`)
                .join("&");
            url += (url.includes("?") ? "&" : "?") + qs;
        }

        const init: RequestInit = {
            method: tool.method,
            headers,
        };

        if (tool.bodyKind === "form" && formValues.length > 0) {
            const sp = new URLSearchParams();
            for (const entry of formValues) {
                sp.append(entry.name, stringifyParam(entry.value));
            }
            if (!hasHeaderIgnoreCase(headers, "content-type")) {
                headers["Content-Type"] = "application/x-www-form-urlencoded";
            }
            init.body = sp.toString();
        } else if (tool.bodyKind === "multipart" && formValues.length > 0) {
            const fd = new FormData();
            for (const entry of formValues) {
                fd.append(entry.name, stringifyParam(entry.value));
            }
            init.body = fd;
        } else if (bodyValue !== undefined) {
            if (tool.bodyKind === "text") {
                if (!hasHeaderIgnoreCase(headers, "content-type")) {
                    headers["Content-Type"] = tool.contentType ?? "text/plain";
                }
                init.body = String(bodyValue);
            } else if (tool.bodyKind === "binary") {
                if (!hasHeaderIgnoreCase(headers, "content-type")) {
                    headers["Content-Type"] = tool.contentType ?? "application/octet-stream";
                }
                init.body =
                    bodyValue instanceof Uint8Array
                        ? (bodyValue as unknown as BodyInit)
                        : String(bodyValue);
            } else {
                if (!hasHeaderIgnoreCase(headers, "content-type")) {
                    headers["Content-Type"] = tool.contentType ?? "application/json";
                }
                init.body = JSON.stringify(bodyValue);
            }
        }

        let response: Response;
        try {
            response = await this.fetchFn(url, init);
        } catch (err) {
            const message = err instanceof Error ? err.message : String(err);
            return {
                isError: true,
                content: [
                    {
                        type: "text",
                        text: JSON.stringify({
                            error: "HTTP request failed",
                            tool: tool.name,
                            method: tool.method,
                            url,
                            message,
                        }),
                    },
                ],
            };
        }

        if (!response.ok) {
            let errorBody: unknown = "";
            try {
                const rawText = await response.text();
                try {
                    errorBody = rawText.length > 0 ? JSON.parse(rawText) : "";
                } catch {
                    errorBody = rawText;
                }
            } catch {
                errorBody = "";
            }
            return {
                isError: true,
                content: [
                    {
                        type: "text",
                        text: JSON.stringify(
                            {
                                error: true,
                                status: response.status,
                                statusText: response.statusText,
                                body: errorBody,
                            },
                            null,
                            2,
                        ),
                    },
                ],
            };
        }

        if (tool.responseKind === "empty" || response.status === 204) {
            return {
                isError: false,
                content: [
                    {
                        type: "text",
                        text: JSON.stringify({ ok: true, status: response.status }),
                    },
                ],
            };
        }

        if (tool.responseKind === "binary") {
            const buf = new Uint8Array(await response.arrayBuffer());
            return {
                isError: false,
                content: [
                    {
                        type: "text",
                        text: JSON.stringify({
                            contentType:
                                response.headers.get("content-type") ?? "application/octet-stream",
                            bytes: buf.byteLength,
                            base64: bytesToBase64(buf),
                        }),
                    },
                ],
            };
        }

        const text = await response.text();
        if (tool.responseKind === "text") {
            return {
                isError: false,
                content: [{ type: "text", text }],
            };
        }

        if (text.trim().length === 0) {
            return {
                isError: false,
                content: [
                    {
                        type: "text",
                        text: JSON.stringify({ ok: true, status: response.status }),
                    },
                ],
            };
        }

        try {
            const parsed: unknown = JSON.parse(text);
            return {
                isError: false,
                content: [{ type: "text", text: JSON.stringify(parsed, null, 2) }],
            };
        } catch {
            return {
                isError: false,
                content: [{ type: "text", text }],
            };
        }
    }

    /** Handles a single MCP JSON-RPC 2.0 request object (returns `null` for notifications). */
    async handleRequest(raw: unknown): Promise<JsonRpcResponse | null> {
        if (!isPlainObject(raw)) {
            return {
                jsonrpc: "2.0",
                id: null,
                error: { code: -32600, message: "Invalid Request: expected JSON object" },
            };
        }
        const hasId = Object.prototype.hasOwnProperty.call(raw, "id");
        const id: JsonRpcId =
            typeof raw["id"] === "string" || typeof raw["id"] === "number" || raw["id"] === null
                ? raw["id"]
                : null;

        if (raw["jsonrpc"] !== "2.0" || typeof raw["method"] !== "string") {
            return {
                jsonrpc: "2.0",
                id,
                error: {
                    code: -32600,
                    message: "Invalid Request: missing jsonrpc '2.0' or string method",
                },
            };
        }

        const method = raw["method"];
        const params = isPlainObject(raw["params"]) ? raw["params"] : {};

        // Notifications have no `id` and expect no JSON-RPC response.
        if (!hasId || method.startsWith("notifications/")) {
            return null;
        }

        if (method === "initialize") {
            const clientVersion =
                typeof params["protocolVersion"] === "string" && params["protocolVersion"].length > 0
                    ? params["protocolVersion"]
                    : MCP_PROTOCOL_VERSION;
            return {
                jsonrpc: "2.0",
                id,
                result: {
                    protocolVersion: clientVersion,
                    capabilities: {
                        tools: {
                            listChanged: false,
                        },
                    },
                    serverInfo: {
                        name: this.serverName,
                        version: this.serverVersion,
                    },
                },
            };
        }

        if (method === "ping") {
            return {
                jsonrpc: "2.0",
                id,
                result: {},
            };
        }

        if (method === "tools/list") {
            return {
                jsonrpc: "2.0",
                id,
                result: {
                    tools: this.listTools(),
                },
            };
        }

        if (method === "tools/call") {
            const toolName = params["name"];
            if (typeof toolName !== "string" || toolName.length === 0) {
                return {
                    jsonrpc: "2.0",
                    id,
                    error: { code: -32602, message: "Invalid params: 'name' must be a non-empty string" },
                };
            }
            if (!this.toolMap.has(toolName)) {
                return {
                    jsonrpc: "2.0",
                    id,
                    error: { code: -32602, message: `Unknown tool: ${toolName}` },
                };
            }
            const rawArgs = params["arguments"];
            if (rawArgs !== undefined && !isPlainObject(rawArgs)) {
                return {
                    jsonrpc: "2.0",
                    id,
                    error: { code: -32602, message: "Invalid params: 'arguments' must be an object" },
                };
            }
            const callResult = await this.callTool(toolName, rawArgs ?? {});
            return {
                jsonrpc: "2.0",
                id,
                result: callResult,
            };
        }

        return {
            jsonrpc: "2.0",
            id,
            error: {
                code: -32601,
                message: `Method not found: ${method}`,
            },
        };
    }

    /** Parses a raw JSON-RPC 2.0 text frame and returns the serialized JSON-RPC response (or null). */
    async handleRawMessage(rawJson: string): Promise<string | null> {
        let parsed: unknown;
        try {
            parsed = JSON.parse(rawJson);
        } catch (err) {
            const message = err instanceof Error ? err.message : String(err);
            return JSON.stringify({
                jsonrpc: "2.0",
                id: null,
                error: { code: -32700, message: `Parse error: ${message}` },
            });
        }
        const resp = await this.handleRequest(parsed);
        return resp === null ? null : JSON.stringify(resp);
    }

    /** Starts a newline-delimited JSON-RPC 2.0 stdio transport loop (defaults to Node stdin/stdout). */
    startStdio(transport?: McpStdioTransport): void {
        const io = transport ?? createNodeStdioTransport();
        let queue: Promise<void> = Promise.resolve();
        io.onLine((line: string) => {
            queue = queue.then(async () => {
                const resp = await this.handleRawMessage(line);
                if (resp !== null) {
                    io.writeLine(resp);
                }
            });
        });
    }

    private async applyAuth(
        schemeNames: ReadonlyArray<string>,
        queryPairs: Array<[string, string]>,
        headers: Record<string, string>,
        cookies: Record<string, string>,
    ): Promise<void> {
        for (const schemeName of schemeNames) {
            const spec = this.securitySchemes[schemeName];
            if (!spec) {
                continue;
            }
            if (spec.type === "bearer" || spec.type === "oauth2" || spec.type === "openIdConnect") {
                if (this.bearerToken !== undefined && !hasHeaderIgnoreCase(headers, "authorization")) {
                    const token =
                        typeof this.bearerToken === "function"
                            ? await this.bearerToken()
                            : this.bearerToken;
                    if (token) {
                        headers["Authorization"] = `Bearer ${token}`;
                    }
                }
            } else if (spec.type === "basic") {
                if (this.basicAuth && !hasHeaderIgnoreCase(headers, "authorization")) {
                    const encoded = utf8ToBase64(
                        `${this.basicAuth.username}:${this.basicAuth.password}`,
                    );
                    headers["Authorization"] = `Basic ${encoded}`;
                }
            } else if (spec.type === "apiKey" && spec.name) {
                const keyValue = this.apiKeys[schemeName] ?? this.apiKeys[spec.name];
                if (keyValue) {
                    if (spec.in === "query") {
                        queryPairs.push([spec.name, keyValue]);
                    } else if (spec.in === "cookie") {
                        if (!(spec.name in cookies)) {
                            cookies[spec.name] = keyValue;
                        }
                    } else if (!hasHeaderIgnoreCase(headers, spec.name)) {
                        headers[spec.name] = keyValue;
                    }
                }
            }
        }
    }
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

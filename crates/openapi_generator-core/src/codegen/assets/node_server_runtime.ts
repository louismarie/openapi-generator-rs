/* tslint:disable */
/* eslint-disable */
/**
{{BANNER}}
 */

import {
    createServer as createNodeHttpServer,
    type IncomingMessage,
    type Server,
    type ServerResponse,
} from 'node:http';

export const BASE_PATH = {{BASE_PATH}}.replace(/\/+$/, '');

const MAX_BODY_BYTES = 16 * 1024 * 1024;
const UTF8_DECODER = new TextDecoder('utf-8');
const UTF8_ENCODER = new TextEncoder();

export function mapValues<T>(data: any, fn: (item: any) => T): { [key: string]: T } {
    if (data == null || typeof data !== 'object') {
        return {};
    }
    const result: { [key: string]: T } = {};
    for (const key of Object.keys(data)) {
        result[key] = fn(data[key]);
    }
    return result;
}

export class HttpError extends Error {
    public readonly status: number;
    public readonly body?: unknown;
    public readonly headers?: Record<string, string>;

    constructor(
        status: number,
        message: string,
        body?: unknown,
        headers?: Record<string, string>,
    ) {
        super(message);
        this.name = 'HttpError';
        this.status = status;
        this.body = body;
        this.headers = headers;
    }

    static badRequest(message: string, body?: unknown): HttpError {
        return new HttpError(400, message, body);
    }

    static unauthorized(message: string = 'Unauthorized', body?: unknown): HttpError {
        return new HttpError(401, message, body);
    }

    static forbidden(message: string = 'Forbidden', body?: unknown): HttpError {
        return new HttpError(403, message, body);
    }

    static notFound(message: string = 'Not Found', body?: unknown): HttpError {
        return new HttpError(404, message, body);
    }

    static methodNotAllowed(allow: string[]): HttpError {
        return new HttpError(
            405,
            'Method Not Allowed',
            { error: 'Method Not Allowed', status: 405, allow },
            allow.length > 0 ? { Allow: allow.join(', ') } : undefined,
        );
    }

    static conflict(message: string, body?: unknown): HttpError {
        return new HttpError(409, message, body);
    }

    static unprocessableEntity(message: string, body?: unknown): HttpError {
        return new HttpError(422, message, body);
    }

    static internalServerError(message: string = 'Internal Server Error', body?: unknown): HttpError {
        return new HttpError(500, message, body);
    }
}

export interface RequestContext {
    readonly method: string;
    readonly path: string;
    readonly rawUrl: string;
    readonly pathParams: Readonly<Record<string, string>>;
    readonly query: URLSearchParams;
    readonly headers: Readonly<Record<string, string>>;
    readonly cookies: Readonly<Record<string, string>>;
    readonly rawBody: Uint8Array;
    readonly req: IncomingMessage;
}

export interface HandlerResponse<T = unknown> {
    readonly status: number;
    readonly body?: T;
    readonly headers?: Record<string, string>;
    readonly contentType?: string;
}

export function ok<T>(body: T, headers?: Record<string, string>): HandlerResponse<T> {
    return { status: 200, body, headers, contentType: 'application/json; charset=utf-8' };
}

export function created<T>(body: T, headers?: Record<string, string>): HandlerResponse<T> {
    return { status: 201, body, headers, contentType: 'application/json; charset=utf-8' };
}

export function noContent(headers?: Record<string, string>): HandlerResponse<void> {
    return { status: 204, headers };
}

export function jsonResponse<T>(
    status: number,
    body: T,
    headers?: Record<string, string>,
): HandlerResponse<T> {
    return { status, body, headers, contentType: 'application/json; charset=utf-8' };
}

export function textResponse(
    status: number,
    body: string,
    contentType: string = 'text/plain; charset=utf-8',
    headers?: Record<string, string>,
): HandlerResponse<string> {
    return { status, body, headers, contentType };
}

export function binaryResponse(
    status: number,
    body: Uint8Array | Blob,
    contentType: string = 'application/octet-stream',
    headers?: Record<string, string>,
): HandlerResponse<Uint8Array | Blob> {
    return { status, body, headers, contentType };
}

export type RouteHandler = (
    ctx: RequestContext,
) => Promise<HandlerResponse<unknown>> | HandlerResponse<unknown>;

interface RouteSegment {
    readonly paramName?: string;
    readonly literal?: string;
}

interface CompiledRoute {
    readonly method: string;
    readonly template: string;
    readonly segments: readonly RouteSegment[];
    readonly staticCount: number;
    readonly handler: RouteHandler;
}

function normalizePath(p: string): string {
    if (!p || p === '/') {
        return '/';
    }
    let out = p.startsWith('/') ? p : `/${p}`;
    if (out.length > 1 && out.endsWith('/')) {
        out = out.slice(0, -1);
    }
    return out;
}

function splitSegments(p: string): string[] {
    const norm = normalizePath(p);
    if (norm === '/') {
        return [];
    }
    return norm.slice(1).split('/');
}

function compileTemplate(template: string): { segments: RouteSegment[]; staticCount: number } {
    const raw = splitSegments(template);
    const segments: RouteSegment[] = [];
    let staticCount = 0;
    for (const part of raw) {
        if (part.startsWith('{') && part.endsWith('}') && part.length > 2) {
            segments.push({ paramName: part.slice(1, -1) });
        } else {
            staticCount += 1;
            segments.push({ literal: part });
        }
    }
    return { segments, staticCount };
}

function matchSegments(
    compiled: readonly RouteSegment[],
    actual: readonly string[],
): Record<string, string> | null {
    if (compiled.length !== actual.length) {
        return null;
    }
    const params: Record<string, string> = {};
    for (let i = 0; i < compiled.length; i += 1) {
        const seg = compiled[i];
        const value = actual[i];
        if (seg.paramName !== undefined) {
            try {
                params[seg.paramName] = decodeURIComponent(value);
            } catch {
                throw HttpError.badRequest(`invalid percent-encoding in path parameter '${seg.paramName}'`);
            }
        } else if (seg.literal !== value) {
            return null;
        }
    }
    return params;
}

function extractBasePathPrefix(basePath: string): string {
    if (!basePath) {
        return '';
    }
    try {
        if (basePath.startsWith('http://') || basePath.startsWith('https://')) {
            const parsed = new URL(basePath);
            const pn = normalizePath(parsed.pathname);
            return pn === '/' ? '' : pn;
        }
    } catch {
        // fall through to path-only handling
    }
    const pn = normalizePath(basePath);
    return pn === '/' ? '' : pn;
}

function parseHeaders(req: IncomingMessage): Record<string, string> {
    const out: Record<string, string> = {};
    const raw = req.headers || {};
    for (const key of Object.keys(raw)) {
        const val = raw[key];
        if (typeof val === 'string') {
            out[key.toLowerCase()] = val;
        } else if (Array.isArray(val)) {
            out[key.toLowerCase()] = val.join(', ');
        }
    }
    return out;
}

function parseCookies(cookieHeader: string | undefined): Record<string, string> {
    const out: Record<string, string> = {};
    if (!cookieHeader) {
        return out;
    }
    for (const pair of cookieHeader.split(';')) {
        const idx = pair.indexOf('=');
        if (idx <= 0) {
            continue;
        }
        const k = pair.slice(0, idx).trim();
        const v = pair.slice(idx + 1).trim();
        if (k) {
            try {
                out[k] = decodeURIComponent(v);
            } catch {
                out[k] = v;
            }
        }
    }
    return out;
}

function concatUint8Arrays(chunks: Uint8Array[], totalLength: number): Uint8Array {
    const out = new Uint8Array(totalLength);
    let offset = 0;
    for (const chunk of chunks) {
        out.set(chunk, offset);
        offset += chunk.byteLength;
    }
    return out;
}

function readRequestBody(req: IncomingMessage): Promise<Uint8Array> {
    return new Promise((resolve, reject) => {
        const chunks: Uint8Array[] = [];
        let total = 0;
        let failed = false;
        req.on('data', (chunk: unknown) => {
            if (failed) {
                return;
            }
            const bytes =
                chunk instanceof Uint8Array
                    ? chunk
                    : UTF8_ENCODER.encode(typeof chunk === 'string' ? chunk : String(chunk));
            total += bytes.byteLength;
            if (total > MAX_BODY_BYTES) {
                failed = true;
                reject(new HttpError(413, 'Payload Too Large'));
                return;
            }
            chunks.push(bytes);
        });
        req.on('end', () => {
            if (!failed) {
                resolve(concatUint8Arrays(chunks, total));
            }
        });
        req.on('error', (err: unknown) => {
            if (!failed) {
                failed = true;
                reject(err instanceof Error ? err : new Error(String(err)));
            }
        });
    });
}

async function writeResponse(
    res: ServerResponse,
    response: HandlerResponse<unknown>,
): Promise<void> {
    const status = response.status;
    const headers: Record<string, string> = { ...(response.headers || {}) };

    if (status === 204 || status === 304) {
        res.writeHead(status, headers);
        res.end();
        return;
    }

    const body = response.body;
    if (body === undefined) {
        res.writeHead(status, headers);
        res.end();
        return;
    }

    if (body instanceof Uint8Array) {
        if (!hasHeaderCaseInsensitive(headers, 'content-type')) {
            headers['Content-Type'] = response.contentType || 'application/octet-stream';
        }
        headers['Content-Length'] = String(body.byteLength);
        res.writeHead(status, headers);
        res.end(body);
        return;
    }

    if (typeof Blob !== 'undefined' && body instanceof Blob) {
        const bytes = new Uint8Array(await body.arrayBuffer());
        if (!hasHeaderCaseInsensitive(headers, 'content-type')) {
            headers['Content-Type'] = response.contentType || body.type || 'application/octet-stream';
        }
        headers['Content-Length'] = String(bytes.byteLength);
        res.writeHead(status, headers);
        res.end(bytes);
        return;
    }

    const ct = response.contentType || 'application/json; charset=utf-8';
    const isJson = ct.toLowerCase().includes('json');
    if (typeof body === 'string' && !isJson) {
        const encoded = UTF8_ENCODER.encode(body);
        if (!hasHeaderCaseInsensitive(headers, 'content-type')) {
            headers['Content-Type'] = ct;
        }
        headers['Content-Length'] = String(encoded.byteLength);
        res.writeHead(status, headers);
        res.end(encoded);
        return;
    }

    const payload = JSON.stringify(body);
    const encoded = UTF8_ENCODER.encode(payload === undefined ? 'null' : payload);
    if (!hasHeaderCaseInsensitive(headers, 'content-type')) {
        headers['Content-Type'] = ct;
    }
    headers['Content-Length'] = String(encoded.byteLength);
    res.writeHead(status, headers);
    res.end(encoded);
}

function hasHeaderCaseInsensitive(headers: Record<string, string>, name: string): boolean {
    const target = name.toLowerCase();
    for (const key of Object.keys(headers)) {
        if (key.toLowerCase() === target) {
            return true;
        }
    }
    return false;
}

export class ApiRouter {
    private readonly routes: CompiledRoute[] = [];
    private readonly basePathPrefix: string;

    constructor(basePath: string = '') {
        this.basePathPrefix = extractBasePathPrefix(basePath);
    }

    public add(method: string, template: string, handler: RouteHandler): void {
        const { segments, staticCount } = compileTemplate(template);
        this.routes.push({
            method: method.toUpperCase(),
            template: normalizePath(template),
            segments,
            staticCount,
            handler,
        });
        this.routes.sort((a, b) => {
            if (b.staticCount !== a.staticCount) {
                return b.staticCount - a.staticCount;
            }
            if (a.segments.length !== b.segments.length) {
                return a.segments.length - b.segments.length;
            }
            return a.template.localeCompare(b.template);
        });
    }

    public async dispatch(
        method: string,
        rawUrl: string,
        headers: Record<string, string>,
        rawBody: Uint8Array,
        req: IncomingMessage,
    ): Promise<HandlerResponse<unknown>> {
        const upperMethod = method.toUpperCase();
        const parsedUrl = new URL(rawUrl || '/', 'http://localhost');
        let pathname = normalizePath(parsedUrl.pathname);
        if (
            this.basePathPrefix &&
            (pathname === this.basePathPrefix || pathname.startsWith(`${this.basePathPrefix}/`))
        ) {
            pathname = normalizePath(pathname.slice(this.basePathPrefix.length) || '/');
        }
        const actualSegments = splitSegments(pathname);
        const allowedMethods = new Set<string>();

        for (const route of this.routes) {
            const matched = matchSegments(route.segments, actualSegments);
            if (matched !== null) {
                if (route.method === upperMethod) {
                    const ctx: RequestContext = {
                        method: upperMethod,
                        path: pathname,
                        rawUrl,
                        pathParams: matched,
                        query: parsedUrl.searchParams,
                        headers,
                        cookies: parseCookies(headers['cookie']),
                        rawBody,
                        req,
                    };
                    return await route.handler(ctx);
                }
                allowedMethods.add(route.method);
            }
        }

        if (allowedMethods.size > 0) {
            throw HttpError.methodNotAllowed(Array.from(allowedMethods).sort());
        }
        throw HttpError.notFound(`No route matches ${upperMethod} ${pathname}`);
    }

    public async handle(req: IncomingMessage, res: ServerResponse): Promise<void> {
        try {
            const rawBody = await readRequestBody(req);
            const headers = parseHeaders(req);
            const response = await this.dispatch(
                req.method || 'GET',
                req.url || '/',
                headers,
                rawBody,
                req,
            );
            await writeResponse(res, response);
        } catch (err: unknown) {
            if (err instanceof HttpError) {
                const payload =
                    err.body !== undefined
                        ? err.body
                        : { error: err.message, status: err.status };
                await writeResponse(res, {
                    status: err.status,
                    body: payload,
                    headers: err.headers,
                    contentType: 'application/json; charset=utf-8',
                });
                return;
            }
            const message = err instanceof Error ? err.message : 'Internal Server Error';
            await writeResponse(res, {
                status: 500,
                body: { error: message, status: 500 },
                contentType: 'application/json; charset=utf-8',
            });
        }
    }

    public createHttpServer(): Server {
        return createNodeHttpServer((req: IncomingMessage, res: ServerResponse) => {
            void this.handle(req, res);
        });
    }
}

export function extractPathParam(ctx: RequestContext, name: string): string {
    const val = ctx.pathParams[name];
    if (val === undefined) {
        throw HttpError.badRequest(`missing required path parameter '${name}'`);
    }
    return val;
}

export function extractQueryParam(
    ctx: RequestContext,
    name: string,
    required: true,
): string;
export function extractQueryParam(
    ctx: RequestContext,
    name: string,
    required: false,
): string | undefined;
export function extractQueryParam(
    ctx: RequestContext,
    name: string,
    required: boolean,
): string | undefined;
export function extractQueryParam(
    ctx: RequestContext,
    name: string,
    required: boolean,
): string | undefined {
    const val = ctx.query.get(name);
    if (val === null) {
        if (required) {
            throw HttpError.badRequest(`missing required query parameter '${name}'`);
        }
        return undefined;
    }
    return val;
}

export function extractQueryArray(
    ctx: RequestContext,
    name: string,
    delimiter: string | null,
    required: true,
): string[];
export function extractQueryArray(
    ctx: RequestContext,
    name: string,
    delimiter: string | null,
    required: false,
): string[] | undefined;
export function extractQueryArray(
    ctx: RequestContext,
    name: string,
    delimiter: string | null,
    required: boolean,
): string[] | undefined;
export function extractQueryArray(
    ctx: RequestContext,
    name: string,
    delimiter: string | null,
    required: boolean,
): string[] | undefined {
    const values = ctx.query.getAll(name);
    if (values.length === 0) {
        if (required) {
            throw HttpError.badRequest(`missing required query parameter '${name}'`);
        }
        return undefined;
    }
    if (delimiter !== null) {
        const split: string[] = [];
        for (const item of values) {
            if (item.length === 0) {
                continue;
            }
            for (const part of item.split(delimiter)) {
                split.push(part);
            }
        }
        return split;
    }
    return values;
}

export function extractHeaderParam(
    ctx: RequestContext,
    name: string,
    required: true,
): string;
export function extractHeaderParam(
    ctx: RequestContext,
    name: string,
    required: false,
): string | undefined;
export function extractHeaderParam(
    ctx: RequestContext,
    name: string,
    required: boolean,
): string | undefined;
export function extractHeaderParam(
    ctx: RequestContext,
    name: string,
    required: boolean,
): string | undefined {
    const val = ctx.headers[name.toLowerCase()];
    if (val === undefined) {
        if (required) {
            throw HttpError.badRequest(`missing required header '${name}'`);
        }
        return undefined;
    }
    return val;
}

export function extractCookieParam(
    ctx: RequestContext,
    name: string,
    required: true,
): string;
export function extractCookieParam(
    ctx: RequestContext,
    name: string,
    required: false,
): string | undefined;
export function extractCookieParam(
    ctx: RequestContext,
    name: string,
    required: boolean,
): string | undefined;
export function extractCookieParam(
    ctx: RequestContext,
    name: string,
    required: boolean,
): string | undefined {
    const val = ctx.cookies[name];
    if (val === undefined) {
        if (required) {
            throw HttpError.badRequest(`missing required cookie '${name}'`);
        }
        return undefined;
    }
    return val;
}

export function parseNumberParam(name: string, raw: string, integer: boolean): number {
    const trimmed = raw.trim();
    if (trimmed.length === 0) {
        throw HttpError.badRequest(`parameter '${name}' must be a valid number`);
    }
    const num = Number(trimmed);
    if (!Number.isFinite(num) || (integer && !Number.isInteger(num))) {
        throw HttpError.badRequest(
            `parameter '${name}' must be a valid ${integer ? 'integer' : 'number'}, got '${raw}'`,
        );
    }
    return num;
}

export function parseBooleanParam(name: string, raw: string): boolean {
    const lower = raw.trim().toLowerCase();
    if (lower === 'true' || lower === '1' || lower === 'yes') {
        return true;
    }
    if (lower === 'false' || lower === '0' || lower === 'no') {
        return false;
    }
    throw HttpError.badRequest(`parameter '${name}' must be a boolean, got '${raw}'`);
}

export function parseDateParam(name: string, raw: string): Date {
    const dt = new Date(raw);
    if (Number.isNaN(dt.getTime())) {
        throw HttpError.badRequest(`parameter '${name}' must be a valid ISO date, got '${raw}'`);
    }
    return dt;
}

export function parseJsonBody(ctx: RequestContext, required: boolean): any {
    if (ctx.rawBody.byteLength === 0) {
        if (required) {
            throw HttpError.badRequest('missing required JSON request body');
        }
        return undefined;
    }
    const text = UTF8_DECODER.decode(ctx.rawBody).trim();
    if (text.length === 0) {
        if (required) {
            throw HttpError.badRequest('missing required JSON request body');
        }
        return undefined;
    }
    try {
        return JSON.parse(text);
    } catch {
        throw HttpError.badRequest('malformed JSON request body');
    }
}

export function parseTextBody(ctx: RequestContext, required: true): string;
export function parseTextBody(ctx: RequestContext, required: false): string | undefined;
export function parseTextBody(ctx: RequestContext, required: boolean): string | undefined;
export function parseTextBody(ctx: RequestContext, required: boolean): string | undefined {
    if (ctx.rawBody.byteLength === 0) {
        if (required) {
            throw HttpError.badRequest('missing required text request body');
        }
        return undefined;
    }
    return UTF8_DECODER.decode(ctx.rawBody);
}

export function parseBinaryBody(ctx: RequestContext, required: true): Blob;
export function parseBinaryBody(ctx: RequestContext, required: false): Blob | undefined;
export function parseBinaryBody(ctx: RequestContext, required: boolean): Blob | undefined;
export function parseBinaryBody(ctx: RequestContext, required: boolean): Blob | undefined {
    if (ctx.rawBody.byteLength === 0) {
        if (required) {
            throw HttpError.badRequest('missing required binary request body');
        }
        return undefined;
    }
    const ct = ctx.headers['content-type'] || 'application/octet-stream';
    return new Blob([ctx.rawBody as unknown as BlobPart], { type: ct });
}

export function parseFormBody(ctx: RequestContext, required: boolean): Record<string, string> {
    if (ctx.rawBody.byteLength === 0) {
        if (required) {
            throw HttpError.badRequest('missing required form request body');
        }
        return {};
    }
    const ct = (ctx.headers['content-type'] || '').toLowerCase();
    const text = UTF8_DECODER.decode(ctx.rawBody);
    const out: Record<string, string> = {};
    if (ct.includes('multipart/form-data')) {
        const match = /boundary=([^;\s]+)/i.exec(ctx.headers['content-type'] || '');
        if (match) {
            const boundary = match[1].replace(/^"|"$/g, '');
            const parts = text.split(`--${boundary}`);
            for (const part of parts) {
                const headerEnd = part.indexOf('\r\n\r\n');
                if (headerEnd < 0) {
                    continue;
                }
                const headerSection = part.slice(0, headerEnd);
                const nameMatch = /name="([^"]+)"/i.exec(headerSection);
                if (nameMatch) {
                    let val = part.slice(headerEnd + 4);
                    if (val.endsWith('\r\n')) {
                        val = val.slice(0, -2);
                    }
                    out[nameMatch[1]] = val;
                }
            }
        }
        return out;
    }
    const params = new URLSearchParams(text);
    params.forEach((value, key) => {
        out[key] = value;
    });
    return out;
}

export function validateRequiredObject(
    name: string,
    value: unknown,
    requiredKeys: readonly string[],
): Record<string, unknown> {
    if (value === null || typeof value !== 'object' || Array.isArray(value)) {
        throw HttpError.badRequest(`request body '${name}' must be a JSON object`);
    }
    const obj = value as Record<string, unknown>;
    for (const key of requiredKeys) {
        if (!(key in obj) || obj[key] === undefined) {
            throw HttpError.badRequest(`missing required field '${key}' in '${name}'`);
        }
    }
    return obj;
}

/* tslint:disable */
/* eslint-disable */
/**
{{BANNER}}
 */

export const BASE_PATH = {{BASE_PATH}}.replace(/\/+$/, "");

export interface ConfigurationParameters {
    basePath?: string; // override base path
    fetchApi?: FetchAPI; // override for fetch implementation
    middleware?: Middleware[]; // middleware to apply before/after fetch requests
    queryParamsStringify?: (params: HTTPQuery) => string; // stringify function for query strings
    username?: string; // parameter for basic security
    password?: string; // parameter for basic security
    apiKey?: string | Promise<string> | ((name: string) => string | Promise<string>); // parameter for apiKey security
    accessToken?: string | Promise<string> | ((name?: string, scopes?: string[]) => string | Promise<string>); // parameter for oauth2 / bearer security
    headers?: HTTPHeaders; // header params we want to use on every request
    credentials?: RequestCredentials; // value for the credentials param we want to use on each request
}

export class Configuration {
    private configuration: ConfigurationParameters;
    constructor(configuration: ConfigurationParameters = {}) {
        this.configuration = configuration;
    }

    get basePath(): string {
        return this.configuration.basePath != null ? this.configuration.basePath : BASE_PATH;
    }

    get fetchApi(): FetchAPI | undefined {
        return this.configuration.fetchApi;
    }

    get middleware(): Middleware[] {
        return this.configuration.middleware || [];
    }

    get queryParamsStringify(): (params: HTTPQuery) => string {
        return this.configuration.queryParamsStringify || querystring;
    }

    get username(): string | undefined {
        return this.configuration.username;
    }

    get password(): string | undefined {
        return this.configuration.password;
    }

    get apiKey(): ((name: string) => string | Promise<string>) | undefined {
        const apiKey = this.configuration.apiKey;
        if (apiKey) {
            return typeof apiKey === 'function' ? apiKey : () => apiKey;
        }
        return undefined;
    }

    get accessToken(): ((name?: string, scopes?: string[]) => string | Promise<string>) | undefined {
        const accessToken = this.configuration.accessToken;
        if (accessToken) {
            return typeof accessToken === 'function' ? accessToken : async () => accessToken;
        }
        return undefined;
    }

    get headers(): HTTPHeaders | undefined {
        return this.configuration.headers;
    }

    get credentials(): RequestCredentials | undefined {
        return this.configuration.credentials;
    }

    static withBearerAuth(token: string | (() => string | Promise<string>), basePath?: string): Configuration {
        return new Configuration({
            basePath,
            accessToken: typeof token === 'function' ? () => token() : token,
        });
    }

    static withApiKey(apiKey: string | ((name: string) => string | Promise<string>), basePath?: string): Configuration {
        return new Configuration({ basePath, apiKey });
    }

    static withBasicAuth(username: string, password: string, basePath?: string): Configuration {
        return new Configuration({ basePath, username, password });
    }

    static withOAuth2(token: string | ((name?: string, scopes?: string[]) => string | Promise<string>), basePath?: string): Configuration {
        return new Configuration({ basePath, accessToken: token });
    }
}

export const DefaultConfig = new Configuration();

/**
 * This is the base class for all generated API classes.
 */
export class BaseAPI {
    private static readonly jsonRegex = new RegExp('^(:?application\/json|[^;/ \t]+\/[^;/ \t]+[+]json)[ \t]*(;.*)?$', 'i');
    private middleware: Middleware[];
    protected configuration: Configuration;

    constructor(configuration: Configuration = DefaultConfig) {
        this.configuration = configuration;
        this.middleware = configuration.middleware;
    }

    withMiddleware(...middlewares: Middleware[]): this {
        this.middleware = this.middleware.concat(...middlewares);
        return this;
    }

    withPreMiddleware(...preMiddlewares: Array<Middleware['pre']>): this {
        const middlewares = preMiddlewares.map((pre) => ({ pre }));
        return this.withMiddleware(...middlewares);
    }

    withPostMiddleware(...postMiddlewares: Array<Middleware['post']>): this {
        const middlewares = postMiddlewares.map((post) => ({ post }));
        return this.withMiddleware(...middlewares);
    }

    /**
     * Check if the given MIME is a JSON MIME.
     * JSON MIME examples:
     *   application/json
     *   application/json; charset=UTF8
     *   APPLICATION/JSON
     *   application/vnd.company+json
     */
    protected isJsonMime(mime: string | null | undefined): boolean {
        if (!mime) {
            return false;
        }
        return BaseAPI.jsonRegex.test(mime);
    }

    protected async request(context: RequestOpts, initOverrides?: RequestInit | InitOverrideFunction): Promise<Response> {
        const { url, init } = await this.createFetchParams(context, initOverrides);
        const response = await this.fetchApi(url, init);
        if (response && (response.status >= 200 && response.status < 300)) {
            return response;
        }
        throw new ResponseError(response, 'Response returned an error code');
    }

    private async createFetchParams(context: RequestOpts, initOverrides?: RequestInit | InitOverrideFunction): Promise<FetchParams> {
        let url = this.configuration.basePath.replace(/\/+$/, '') + context.path;
        if (context.query !== undefined && Object.keys(context.query).length !== 0) {
            // only add the querystring to the URL if there are query parameters.
            url += '?' + this.configuration.queryParamsStringify(context.query);
        }

        const headers: HTTPHeaders = Object.assign({}, this.configuration.headers, context.headers);
        Object.keys(headers).forEach((key) => {
            if (headers[key] === undefined) {
                delete headers[key];
            }
        });

        const initOverrideFn: InitOverrideFunction =
            typeof initOverrides === 'function'
                ? initOverrides
                : async () => initOverrides || {};

        const initParams: HTTPRequestInit = {
            method: context.method,
            headers,
            body: context.body,
            credentials: this.configuration.credentials,
        };

        const overriddenInit: RequestInit = {
            ...initParams,
            ...(await initOverrideFn({ init: initParams, context })),
        };

        let body: any;
        if (isFormData(overriddenInit.body) || (overriddenInit.body instanceof URLSearchParams) || isBlob(overriddenInit.body)) {
            body = overriddenInit.body;
        } else if (this.isJsonMime(headers['Content-Type'])) {
            body = JSON.stringify(overriddenInit.body);
        } else {
            body = overriddenInit.body;
        }

        const init: RequestInit = {
            ...overriddenInit,
            body,
        };

        return { url, init };
    }

    private fetchApi = async (url: string, init?: RequestInit): Promise<Response> => {
        let fetchParams: FetchParams = { url, init: init || {} };
        for (const middleware of this.middleware) {
            if (middleware.pre) {
                fetchParams = (await middleware.pre({ fetch: this.fetchApi, ...fetchParams })) || fetchParams;
            }
        }
        let response: Response | undefined = undefined;
        try {
            response = await (this.configuration.fetchApi || fetch)(fetchParams.url, fetchParams.init);
        } catch (e) {
            for (const middleware of this.middleware) {
                if (middleware.onError) {
                    response = (await middleware.onError({
                        fetch: this.fetchApi,
                        url: fetchParams.url,
                        init: fetchParams.init,
                        error: e,
                        response: response ? response.clone() : undefined,
                    })) || response;
                }
            }
            if (response === undefined) {
                if (e instanceof Error) {
                    throw new FetchError(e, 'The request failed and the interceptors did not return an alternative response');
                } else {
                    throw e;
                }
            }
        }
        let finalResponse: Response = response;
        for (const middleware of this.middleware) {
            if (middleware.post) {
                finalResponse = (await middleware.post({
                    fetch: this.fetchApi,
                    url: fetchParams.url,
                    init: fetchParams.init,
                    response: finalResponse.clone(),
                })) || finalResponse;
            }
        }
        return finalResponse;
    };
}

function isBlob(value: unknown): value is Blob {
    return typeof Blob !== 'undefined' && value instanceof Blob;
}

function isFormData(value: unknown): value is FormData {
    return typeof FormData !== 'undefined' && value instanceof FormData;
}

export class ResponseError extends Error {
    override name: string = 'ResponseError';
    public response: Response;
    constructor(response: Response, msg?: string) {
        super(msg);
        this.response = response;
    }
}

export class FetchError extends Error {
    override name: string = 'FetchError';
    public override cause: Error;
    constructor(cause: Error, msg?: string) {
        super(msg);
        this.cause = cause;
    }
}

export class RequiredError extends Error {
    override name: string = 'RequiredError';
    public field: string;
    constructor(field: string, msg?: string) {
        super(msg);
        this.field = field;
    }
}

export const COLLECTION_FORMATS = {
    csv: ',',
    ssv: ' ',
    tsv: '\t',
    pipes: '|',
};

export type FetchAPI = (input: string, init?: RequestInit) => Promise<Response>;

export type Json = any;
export type HTTPMethod = 'GET' | 'POST' | 'PUT' | 'PATCH' | 'DELETE' | 'OPTIONS' | 'HEAD' | 'TRACE';
export type HTTPHeaders = { [key: string]: string };
export type HTTPQueryValue = string | number | null | undefined | boolean | Date | Array<string | number | null | boolean | Date> | Set<string | number | null | boolean> | HTTPQuery;
export type HTTPQuery = { [key: string]: HTTPQueryValue };
export type HTTPBody = Json | FormData | URLSearchParams;
export type HTTPRequestInit = { headers?: HTTPHeaders; method: HTTPMethod; credentials?: RequestCredentials; body?: HTTPBody };

export type InitOverrideFunction = (requestContext: { init: HTTPRequestInit; context: RequestOpts }) => Promise<RequestInit>;

export interface FetchParams {
    url: string;
    init: RequestInit;
}

export interface RequestOpts {
    path: string;
    method: HTTPMethod;
    headers: HTTPHeaders;
    query?: HTTPQuery;
    body?: HTTPBody;
}

export function querystring(params: HTTPQuery, prefix: string = ''): string {
    return Object.keys(params)
        .map((key) => querystringSingleKey(key, params[key], prefix))
        .filter((part) => part.length > 0)
        .join('&');
}

function querystringSingleKey(key: string, value: HTTPQueryValue, keyPrefix: string = ''): string {
    const fullKey = keyPrefix + (keyPrefix.length ? `[${key}]` : key);
    if (value === undefined) {
        return '';
    }
    if (value instanceof Array) {
        if (value.length === 0) {
            return '';
        }
        const multiValue = value
            .map((singleValue) => encodeURIComponent(singleValue instanceof Date ? singleValue.toISOString() : String(singleValue)))
            .join(`&${encodeURIComponent(fullKey)}=`);
        return `${encodeURIComponent(fullKey)}=${multiValue}`;
    }
    if (value instanceof Set) {
        return querystringSingleKey(key, Array.from(value), keyPrefix);
    }
    if (value instanceof Date) {
        return `${encodeURIComponent(fullKey)}=${encodeURIComponent(value.toISOString())}`;
    }
    if (value !== null && typeof value === 'object') {
        return querystring(value, fullKey);
    }
    return `${encodeURIComponent(fullKey)}=${encodeURIComponent(String(value))}`;
}

export function exists(json: any, key: string): boolean {
    const value = json[key];
    return value !== null && value !== undefined;
}

export function mapValues(data: any, fn: (item: any) => any): { [key: string]: any } {
    const result: { [key: string]: any } = {};
    for (const key of Object.keys(data)) {
        result[key] = fn(data[key]);
    }
    return result;
}

export function encodeBasicAuth(username: string, password: string): string {
    return btoa(`${username}:${password}`);
}

export interface RequestContext {
    fetch: FetchAPI;
    url: string;
    init: RequestInit;
}

export interface ResponseContext {
    fetch: FetchAPI;
    url: string;
    init: RequestInit;
    response: Response;
}

export interface ErrorContext {
    fetch: FetchAPI;
    url: string;
    init: RequestInit;
    error: unknown;
    response?: Response;
}

export interface Middleware {
    pre?(context: RequestContext): Promise<FetchParams | void>;
    post?(context: ResponseContext): Promise<Response | void>;
    onError?(context: ErrorContext): Promise<Response | void>;
}

export interface ApiResponse<T> {
    raw: Response;
    value(): Promise<T>;
}

export interface ResponseTransformer<T> {
    (json: any): T;
}

export class JSONApiResponse<T> {
    public raw: Response;
    private transformer: ResponseTransformer<T>;
    constructor(raw: Response, transformer: ResponseTransformer<T> = (jsonValue: any) => jsonValue) {
        this.raw = raw;
        this.transformer = transformer;
    }

    async value(): Promise<T> {
        return this.transformer(await this.raw.json());
    }
}

export class VoidApiResponse {
    public raw: Response;
    constructor(raw: Response) {
        this.raw = raw;
    }

    async value(): Promise<void> {
        return undefined;
    }
}

export class BlobApiResponse {
    public raw: Response;
    constructor(raw: Response) {
        this.raw = raw;
    }

    async value(): Promise<Blob> {
        return await this.raw.blob();
    }
}

export class TextApiResponse {
    public raw: Response;
    constructor(raw: Response) {
        this.raw = raw;
    }

    async value(): Promise<string> {
        return await this.raw.text();
    }
}

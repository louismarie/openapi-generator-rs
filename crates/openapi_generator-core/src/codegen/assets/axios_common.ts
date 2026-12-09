/* tslint:disable */
/* eslint-disable */
/**
{{BANNER}}
 */

export type HTTPMethod = 'GET' | 'POST' | 'PUT' | 'PATCH' | 'DELETE' | 'OPTIONS' | 'HEAD' | 'TRACE';

export interface RawAxiosRequestConfig {
    url?: string;
    method?: string;
    baseURL?: string;
    headers?: Record<string, string>;
    params?: Record<string, any>;
    data?: any;
    responseType?: 'json' | 'text' | 'blob' | 'arraybuffer';
    signal?: AbortSignal;
}

export type AxiosRequestConfig = RawAxiosRequestConfig;

export interface AxiosResponse<T = any> {
    data: T;
    status: number;
    statusText: string;
    headers: Record<string, string>;
    config: AxiosRequestConfig;
}

export interface AxiosInstance {
    request<T = any, R = AxiosResponse<T>>(config: AxiosRequestConfig): Promise<R>;
}

export class AxiosApiError<T = any> extends Error {
    public readonly isAxiosError: boolean = true;
    public response?: AxiosResponse<T>;
    public status?: number;
    public config?: AxiosRequestConfig;

    constructor(message: string, response?: AxiosResponse<T>, config?: AxiosRequestConfig) {
        super(message);
        this.name = 'AxiosApiError';
        this.response = response;
        this.status = response?.status;
        this.config = config;
    }
}

export function encodeBasicAuth(username: string, password: string): string {
    return btoa(`${username}:${password}`);
}

export function mapValues(data: any, fn: (item: any) => any): { [key: string]: any } {
    const result: { [key: string]: any } = {};
    for (const key of Object.keys(data)) {
        result[key] = fn(data[key]);
    }
    return result;
}

export function buildQueryString(params?: Record<string, any>): string {
    if (!params) {
        return '';
    }
    const parts: string[] = [];
    for (const key of Object.keys(params)) {
        const value = params[key];
        if (value === undefined) {
            continue;
        }
        if (Array.isArray(value)) {
            for (const item of value) {
                if (item === undefined) continue;
                const str = item instanceof Date ? item.toISOString() : String(item);
                parts.push(`${encodeURIComponent(key)}=${encodeURIComponent(str)}`);
            }
        } else if (value instanceof Date) {
            parts.push(`${encodeURIComponent(key)}=${encodeURIComponent(value.toISOString())}`);
        } else {
            parts.push(`${encodeURIComponent(key)}=${encodeURIComponent(String(value))}`);
        }
    }
    return parts.join('&');
}

function isBlob(value: unknown): value is Blob {
    return typeof Blob !== 'undefined' && value instanceof Blob;
}

function isFormData(value: unknown): value is FormData {
    return typeof FormData !== 'undefined' && value instanceof FormData;
}

/**
 * Lightweight zero-dependency fetch-backed Axios-compatible adapter.
 * Any real `axios.AxiosInstance` can be passed to `*Api` constructors instead.
 */
export const defaultAxiosInstance: AxiosInstance = {
    async request<T = any, R = AxiosResponse<T>>(config: AxiosRequestConfig): Promise<R> {
        const base = (config.baseURL || '').replace(/\/+$/, '');
        let url = base + (config.url || '');
        const qs = buildQueryString(config.params);
        if (qs) {
            url += (url.includes('?') ? '&' : '?') + qs;
        }

        const headers: Record<string, string> = {};
        if (config.headers) {
            for (const [k, v] of Object.entries(config.headers)) {
                if (v !== undefined) {
                    headers[k] = v;
                }
            }
        }

        let body: BodyInit | undefined = undefined;
        if (config.data !== undefined) {
            if (isFormData(config.data) || config.data instanceof URLSearchParams || isBlob(config.data)) {
                body = config.data;
            } else if (typeof config.data === 'string') {
                const ct = Object.entries(headers).find(([k]) => k.toLowerCase() === 'content-type')?.[1] || '';
                body = ct.toLowerCase().includes('json') ? JSON.stringify(config.data) : config.data;
            } else {
                body = JSON.stringify(config.data);
                if (!Object.keys(headers).some((k) => k.toLowerCase() === 'content-type')) {
                    headers['Content-Type'] = 'application/json';
                }
            }
        }

        const res = await fetch(url, {
            method: (config.method || 'GET').toUpperCase(),
            headers,
            body,
            signal: config.signal,
        });

        const respHeaders: Record<string, string> = {};
        res.headers.forEach((v, k) => {
            respHeaders[k] = v;
        });

        let data: any;
        const contentType = (respHeaders['content-type'] || '').toLowerCase();
        if (res.status === 204 || res.status === 205) {
            data = undefined;
        } else if (config.responseType === 'blob') {
            data = await res.blob();
        } else if (config.responseType === 'arraybuffer') {
            data = await res.arrayBuffer();
        } else if (config.responseType === 'text') {
            data = await res.text();
        } else {
            const text = await res.text();
            if (!text) {
                data = undefined;
            } else if (contentType.includes('json') || text.startsWith('{') || text.startsWith('[')) {
                try {
                    data = JSON.parse(text);
                } catch {
                    data = text;
                }
            } else {
                data = text;
            }
        }

        const axiosResponse: AxiosResponse<T> = {
            data,
            status: res.status,
            statusText: res.statusText,
            headers: respHeaders,
            config,
        };

        if (res.status < 200 || res.status >= 300) {
            throw new AxiosApiError<T>(
                `Request failed with status code ${res.status}`,
                axiosResponse,
                config,
            );
        }

        return axiosResponse as unknown as R;
    },
};

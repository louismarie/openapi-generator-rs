//! `typescript-tanstack-query` generator: typed TanStack Query v5 hooks (`use*Query`,
//! `use*Mutation`), query/mutation option factories, and a deterministic `queryKeys` factory
//! layered cleanly on top of the `typescript-fetch` client and types.
//!
//! Verified under `tsc --noEmit --strict` with zero external runtime dependencies required;
//! call `configureTanStackQuery({ useQuery, useMutation })` with `@tanstack/react-query` v5
//! at application bootstrap to bind the hooks to your React Query runtime.

use super::typescript_fetch::{self, plan_api_names, Ts};
use super::Code;
use crate::error::Result;
use crate::ir::Ir;
use crate::naming::{comment_text, dedupe, pascal_case, ts_property_name, ts_string};
use crate::{GeneratedSdk, GeneratorOptions};
use std::collections::{BTreeMap, BTreeSet};

const TANSTACK_TS: &str = r#"/* tslint:disable */
/* eslint-disable */
/**
{{BANNER}}
 */

/**
 * Lightweight TanStack Query v5 compatible type definitions and runtime bridge.
 *
 * Compatible with `@tanstack/react-query` v5 (`useQuery`, `useMutation`, `queryOptions`).
 * Bind your application's TanStack Query runtime once at startup:
 *
 * ```ts
 * import { useQuery, useMutation } from '@tanstack/react-query';
 * import { configureTanStackQuery } from './tanstack';
 *
 * configureTanStackQuery({ useQuery, useMutation });
 * ```
 */

export type QueryKey = readonly unknown[];

export interface QueryFunctionContext<TQueryKey extends QueryKey = QueryKey> {
    readonly queryKey: TQueryKey;
    readonly signal?: AbortSignal;
}

export interface UseQueryOptions<
    TData = unknown,
    TError = Error,
    TQueryKey extends QueryKey = QueryKey,
> {
    queryKey: TQueryKey;
    queryFn: (context: QueryFunctionContext<TQueryKey>) => Promise<TData>;
    enabled?: boolean;
    staleTime?: number;
    gcTime?: number;
    retry?: boolean | number | ((failureCount: number, error: TError) => boolean);
    refetchOnWindowFocus?: boolean | 'always';
    refetchInterval?: number | false;
    placeholderData?: TData | ((previousData: TData | undefined) => TData | undefined);
}

export interface UseQueryResult<TData = unknown, TError = Error> {
    readonly data: TData | undefined;
    readonly error: TError | null;
    readonly status: 'pending' | 'error' | 'success';
    readonly fetchStatus: 'fetching' | 'paused' | 'idle';
    readonly isPending: boolean;
    readonly isLoading: boolean;
    readonly isFetching: boolean;
    readonly isError: boolean;
    readonly isSuccess: boolean;
    readonly refetch: () => Promise<UseQueryResult<TData, TError>>;
}

export interface UseMutationOptions<
    TData = unknown,
    TError = Error,
    TVariables = void,
    TContext = unknown,
> {
    mutationKey?: QueryKey;
    mutationFn: (variables: TVariables) => Promise<TData>;
    onMutate?: (variables: TVariables) => Promise<TContext | undefined> | TContext | undefined;
    onSuccess?: (data: TData, variables: TVariables, context: TContext | undefined) => Promise<unknown> | unknown;
    onError?: (error: TError, variables: TVariables, context: TContext | undefined) => Promise<unknown> | unknown;
    onSettled?: (
        data: TData | undefined,
        error: TError | null,
        variables: TVariables,
        context: TContext | undefined,
    ) => Promise<unknown> | unknown;
    retry?: boolean | number | ((failureCount: number, error: TError) => boolean);
}

export interface UseMutationResult<
    TData = unknown,
    TError = Error,
    TVariables = void,
    TContext = unknown,
> {
    readonly data: TData | undefined;
    readonly error: TError | null;
    readonly variables: TVariables | undefined;
    readonly context: TContext | undefined;
    readonly status: 'idle' | 'pending' | 'error' | 'success';
    readonly isIdle: boolean;
    readonly isPending: boolean;
    readonly isError: boolean;
    readonly isSuccess: boolean;
    readonly mutate: (variables: TVariables) => void;
    readonly mutateAsync: (variables: TVariables) => Promise<TData>;
    readonly reset: () => void;
}

export interface TanStackQueryAdapter {
    useQuery<TData = unknown, TError = Error, TQueryKey extends QueryKey = QueryKey>(
        options: UseQueryOptions<TData, TError, TQueryKey>,
    ): UseQueryResult<TData, TError>;
    useMutation<TData = unknown, TError = Error, TVariables = void, TContext = unknown>(
        options: UseMutationOptions<TData, TError, TVariables, TContext>,
    ): UseMutationResult<TData, TError, TVariables, TContext>;
}

let activeAdapter: TanStackQueryAdapter | undefined;

export function configureTanStackQuery(adapter: TanStackQueryAdapter): void {
    activeAdapter = adapter;
}

export function getTanStackQueryAdapter(): TanStackQueryAdapter {
    if (!activeAdapter) {
        throw new Error(
            'TanStack Query adapter is not configured. Call configureTanStackQuery({ useQuery, useMutation }) from @tanstack/react-query before invoking hooks.',
        );
    }
    return activeAdapter;
}

export function useTanStackQuery<
    TData = unknown,
    TError = Error,
    TQueryKey extends QueryKey = QueryKey,
>(options: UseQueryOptions<TData, TError, TQueryKey>): UseQueryResult<TData, TError> {
    return getTanStackQueryAdapter().useQuery(options);
}

export function useTanStackMutation<
    TData = unknown,
    TError = Error,
    TVariables = void,
    TContext = unknown,
>(
    options: UseMutationOptions<TData, TError, TVariables, TContext>,
): UseMutationResult<TData, TError, TVariables, TContext> {
    return getTanStackQueryAdapter().useMutation(options);
}
"#;

pub fn generate(ir: &Ir, opts: &GeneratorOptions) -> Result<GeneratedSdk> {
    let mut base = typescript_fetch::generate(ir, opts)?;
    let ts = Ts::new(ir, "../runtime", false);
    let banner = ts.banner();

    base.target = "typescript-tanstack-query".to_string();
    base.files.insert(
        "tanstack.ts".to_string(),
        TANSTACK_TS.replace("{{BANNER}}", &banner),
    );

    let groups = ir.operations_by_tag();
    let api_names = plan_api_names(&groups, &ts.names);
    let api_enum_owner = ts.api_enum_owners(&groups, &api_names);
    let all_plans = ts.plan_all_api_operations(&groups, &api_names, &api_enum_owner);
    let mut used_exports: BTreeSet<String> = base.models.values().cloned().collect();
    for cls in api_names.values() {
        used_exports.insert(cls.clone());
    }
    for plans in all_plans.values() {
        for (_, _, req) in plans {
            if let Some((iface, _)) = req {
                used_exports.insert(iface.clone());
            }
        }
    }
    used_exports.insert("queryKeys".to_string());

    // Build deterministic tag keys & per-tag plans
    let mut used_tag_keys = BTreeSet::new();
    let mut tag_entries: Vec<(String, String, String, String)> = Vec::new(); // (raw_tag, api_class, key_prop, key_const)
    for tag in groups.keys() {
        let api_class = api_names
            .get(tag)
            .cloned()
            .unwrap_or_else(|| "DefaultApi".to_string());
        let key_prop = dedupe(&ts_property_name(tag), &mut used_tag_keys);
        let key_const_base = format!("{}QueryKeys", ts_property_name(&api_class));
        let key_const = dedupe(&key_const_base, &mut used_exports);
        tag_entries.push((tag.clone(), api_class, key_prop, key_const));
    }

    // hooks/queryKeys.ts (alias Request interface imports when two tags share an interface name)
    let mut qk = Code::new("    ");
    ts.header(&mut qk);
    let mut used_qk_types: BTreeSet<String> = BTreeSet::new();
    let mut tag_iface_alias: BTreeMap<(String, String), String> = BTreeMap::new();
    for (tag, api_class, _, _) in &tag_entries {
        let Some(plans) = all_plans.get(tag) else {
            continue;
        };
        let req_ifaces: BTreeSet<String> = plans
            .iter()
            .filter_map(|(_, _, req)| req.as_ref().map(|(iface, _)| iface.clone()))
            .collect();
        if !req_ifaces.is_empty() {
            let mut import_specs = Vec::new();
            for iface in req_ifaces {
                let local_alias = if used_qk_types.insert(iface.clone()) {
                    iface.clone()
                } else {
                    dedupe(&format!("{api_class}_{iface}"), &mut used_qk_types)
                };
                if local_alias == iface {
                    import_specs.push(iface.clone());
                } else {
                    import_specs.push(format!("{iface} as {local_alias}"));
                }
                tag_iface_alias.insert((tag.clone(), iface), local_alias);
            }
            qk.line(format!(
                "import type {{ {} }} from '../apis/{api_class}';",
                import_specs.join(", ")
            ));
        }
    }
    qk.blank();

    for (tag, _api_class, _key_prop, key_const) in &tag_entries {
        let Some(plans) = all_plans.get(tag) else {
            continue;
        };
        let tag_lit = ts_string(tag);
        qk.line(format!("export const {key_const} = {{"));
        qk.indent();
        qk.line(format!("all: [{tag_lit}] as const,"));
        let mut used_k = BTreeSet::new();
        used_k.insert("all".to_string());
        for (_, method, req_info) in plans {
            let fn_key = dedupe(method, &mut used_k);
            let op_lit = ts_string(method);
            match req_info {
                None => {
                    qk.line(format!("{fn_key}: () => [{tag_lit}, {op_lit}] as const,"));
                }
                Some((iface, true)) => {
                    let local = tag_iface_alias
                        .get(&(tag.clone(), iface.clone()))
                        .map(String::as_str)
                        .unwrap_or(iface.as_str());
                    qk.line(format!(
                        "{fn_key}: (params: {local}) => [{tag_lit}, {op_lit}, params] as const,"
                    ));
                }
                Some((iface, false)) => {
                    let local = tag_iface_alias
                        .get(&(tag.clone(), iface.clone()))
                        .map(String::as_str)
                        .unwrap_or(iface.as_str());
                    qk.line(format!(
                        "{fn_key}: (params?: {local}) => [{tag_lit}, {op_lit}, params ?? null] as const,"
                    ));
                }
            }
        }
        qk.dedent();
        qk.line("} as const;");
        qk.blank();
    }

    qk.line("export const queryKeys = {");
    qk.indent();
    for (_tag, _api_class, key_prop, key_const) in &tag_entries {
        qk.line(format!("{key_prop}: {key_const},"));
    }
    qk.dedent();
    qk.line("} as const;");
    base.files
        .insert("hooks/queryKeys.ts".to_string(), qk.finish());

    // Per-tag hooks files
    let mut hooks_index = Code::new("    ");
    hooks_index.line("/* tslint:disable */");
    hooks_index.line("/* eslint-disable */");
    hooks_index.line("export * from './queryKeys';");

    let mut operations = BTreeMap::new();
    for (tag, api_class, _key_prop, key_const) in &tag_entries {
        let Some(plans) = all_plans.get(tag) else {
            continue;
        };
        let mut c = Code::new("    ");
        ts.header(&mut c);

        let mut req_ifaces: BTreeSet<String> = BTreeSet::new();
        let mut has_query = false;
        let mut has_mutation = false;
        for (op, _, req_info) in plans {
            if is_query_method(&op.method) {
                has_query = true;
            } else {
                has_mutation = true;
            }
            if let Some((iface, _)) = req_info {
                req_ifaces.insert(iface.clone());
            }
        }

        // Imports
        let mut tanstack_imports = Vec::new();
        if has_query {
            tanstack_imports.push("type UseQueryOptions");
            tanstack_imports.push("type UseQueryResult");
            tanstack_imports.push("useTanStackQuery");
        }
        if has_mutation {
            tanstack_imports.push("type UseMutationOptions");
            tanstack_imports.push("type UseMutationResult");
            tanstack_imports.push("useTanStackMutation");
        }
        if !tanstack_imports.is_empty() {
            c.line(format!(
                "import {{ {} }} from '../tanstack';",
                tanstack_imports.join(", ")
            ));
        }
        let mut api_imports = vec![format!("type {api_class}")];
        for iface in &req_ifaces {
            api_imports.push(format!("type {iface}"));
        }
        c.line(format!(
            "import {{ {} }} from '../apis/{api_class}';",
            api_imports.join(", ")
        ));
        if has_query || has_mutation {
            c.line(format!("import {{ {key_const} }} from './queryKeys';"));
        }
        c.blank();

        let mut used_key_fns = BTreeSet::new();
        used_key_fns.insert("all".to_string());

        for (op, method, req_info) in plans {
            let key_fn = dedupe(method, &mut used_key_fns);
            let pascal_op = {
                let p = pascal_case(method);
                if p.is_empty() {
                    "Operation".to_string()
                } else {
                    p
                }
            };
            let data_type = format!("Awaited<ReturnType<{api_class}[{}]>>", ts_string(method));

            if is_query_method(&op.method) {
                let opts_fn = dedupe(&format!("{method}QueryOptions"), &mut used_exports);
                let hook_fn = dedupe(&format!("use{pascal_op}Query"), &mut used_exports);
                operations.insert(op.operation_id.clone(), hook_fn.clone());

                write_op_doc(
                    &mut c,
                    op,
                    &format!("Query options factory for `{method}`."),
                );
                match req_info {
                    None => {
                        c.line(format!("export function {opts_fn}<TError = Error>("));
                        c.indent();
                        c.line(format!("api: {api_class},"));
                        c.line(format!(
                            "options?: Omit<UseQueryOptions<{data_type}, TError, ReturnType<typeof {key_const}.{key_fn}>>, 'queryKey' | 'queryFn'>,"
                        ));
                        c.dedent();
                        c.line(format!(
                            "): UseQueryOptions<{data_type}, TError, ReturnType<typeof {key_const}.{key_fn}>> {{"
                        ));
                        c.indent();
                        c.line("return {");
                        c.indent();
                        c.line(format!("queryKey: {key_const}.{key_fn}(),"));
                        c.line(format!(
                            "queryFn: ({{ signal }}) => api.{method}({{ signal }}),"
                        ));
                        c.line("...options,");
                        c.dedent();
                        c.line("};");
                        c.dedent();
                        c.line("}");
                        c.blank();

                        write_op_doc(
                            &mut c,
                            op,
                            &format!("TanStack Query v5 hook for `{method}`."),
                        );
                        c.line(format!("export function {hook_fn}<TError = Error>("));
                        c.indent();
                        c.line(format!("api: {api_class},"));
                        c.line(format!(
                            "options?: Omit<UseQueryOptions<{data_type}, TError, ReturnType<typeof {key_const}.{key_fn}>>, 'queryKey' | 'queryFn'>,"
                        ));
                        c.dedent();
                        c.line(format!("): UseQueryResult<{data_type}, TError> {{"));
                        c.indent();
                        c.line(format!("return useTanStackQuery({opts_fn}(api, options));"));
                        c.dedent();
                        c.line("}");
                        c.blank();
                    }
                    Some((iface, true)) => {
                        c.line(format!("export function {opts_fn}<TError = Error>("));
                        c.indent();
                        c.line(format!("api: {api_class},"));
                        c.line(format!("params: {iface},"));
                        c.line(format!(
                            "options?: Omit<UseQueryOptions<{data_type}, TError, ReturnType<typeof {key_const}.{key_fn}>>, 'queryKey' | 'queryFn'>,"
                        ));
                        c.dedent();
                        c.line(format!(
                            "): UseQueryOptions<{data_type}, TError, ReturnType<typeof {key_const}.{key_fn}>> {{"
                        ));
                        c.indent();
                        c.line("return {");
                        c.indent();
                        c.line(format!("queryKey: {key_const}.{key_fn}(params),"));
                        c.line(format!(
                            "queryFn: ({{ signal }}) => api.{method}(params, {{ signal }}),"
                        ));
                        c.line("...options,");
                        c.dedent();
                        c.line("};");
                        c.dedent();
                        c.line("}");
                        c.blank();

                        write_op_doc(
                            &mut c,
                            op,
                            &format!("TanStack Query v5 hook for `{method}`."),
                        );
                        c.line(format!("export function {hook_fn}<TError = Error>("));
                        c.indent();
                        c.line(format!("api: {api_class},"));
                        c.line(format!("params: {iface},"));
                        c.line(format!(
                            "options?: Omit<UseQueryOptions<{data_type}, TError, ReturnType<typeof {key_const}.{key_fn}>>, 'queryKey' | 'queryFn'>,"
                        ));
                        c.dedent();
                        c.line(format!("): UseQueryResult<{data_type}, TError> {{"));
                        c.indent();
                        c.line(format!(
                            "return useTanStackQuery({opts_fn}(api, params, options));"
                        ));
                        c.dedent();
                        c.line("}");
                        c.blank();
                    }
                    Some((iface, false)) => {
                        c.line(format!("export function {opts_fn}<TError = Error>("));
                        c.indent();
                        c.line(format!("api: {api_class},"));
                        c.line(format!("params?: {iface},"));
                        c.line(format!(
                            "options?: Omit<UseQueryOptions<{data_type}, TError, ReturnType<typeof {key_const}.{key_fn}>>, 'queryKey' | 'queryFn'>,"
                        ));
                        c.dedent();
                        c.line(format!(
                            "): UseQueryOptions<{data_type}, TError, ReturnType<typeof {key_const}.{key_fn}>> {{"
                        ));
                        c.indent();
                        c.line("return {");
                        c.indent();
                        c.line(format!("queryKey: {key_const}.{key_fn}(params),"));
                        c.line(format!(
                            "queryFn: ({{ signal }}) => api.{method}(params ?? {{}}, {{ signal }}),"
                        ));
                        c.line("...options,");
                        c.dedent();
                        c.line("};");
                        c.dedent();
                        c.line("}");
                        c.blank();

                        write_op_doc(
                            &mut c,
                            op,
                            &format!("TanStack Query v5 hook for `{method}`."),
                        );
                        c.line(format!("export function {hook_fn}<TError = Error>("));
                        c.indent();
                        c.line(format!("api: {api_class},"));
                        c.line(format!("params?: {iface},"));
                        c.line(format!(
                            "options?: Omit<UseQueryOptions<{data_type}, TError, ReturnType<typeof {key_const}.{key_fn}>>, 'queryKey' | 'queryFn'>,"
                        ));
                        c.dedent();
                        c.line(format!("): UseQueryResult<{data_type}, TError> {{"));
                        c.indent();
                        c.line(format!(
                            "return useTanStackQuery({opts_fn}(api, params, options));"
                        ));
                        c.dedent();
                        c.line("}");
                        c.blank();
                    }
                }
            } else {
                let opts_fn = dedupe(&format!("{method}MutationOptions"), &mut used_exports);
                let hook_fn = dedupe(&format!("use{pascal_op}Mutation"), &mut used_exports);
                operations.insert(op.operation_id.clone(), hook_fn.clone());

                let (vars_type, call_expr) = match req_info {
                    None => ("void".to_string(), format!("() => api.{method}()")),
                    Some((iface, true)) => (
                        iface.clone(),
                        format!("(variables: {iface}) => api.{method}(variables)"),
                    ),
                    Some((iface, false)) => (
                        format!("{iface} | void"),
                        format!("(variables: {iface} | void) => api.{method}(variables ?? {{}})"),
                    ),
                };

                write_op_doc(
                    &mut c,
                    op,
                    &format!("Mutation options factory for `{method}`."),
                );
                c.line(format!(
                    "export function {opts_fn}<TError = Error, TContext = unknown>("
                ));
                c.indent();
                c.line(format!("api: {api_class},"));
                c.line(format!(
                    "options?: Omit<UseMutationOptions<{data_type}, TError, {vars_type}, TContext>, 'mutationFn'>,"
                ));
                c.dedent();
                c.line(format!(
                    "): UseMutationOptions<{data_type}, TError, {vars_type}, TContext> {{"
                ));
                c.indent();
                c.line("return {");
                c.indent();
                c.line(format!(
                    "mutationKey: [{}, {}] as const,",
                    ts_string(tag),
                    ts_string(method)
                ));
                c.line(format!("mutationFn: {call_expr},"));
                c.line("...options,");
                c.dedent();
                c.line("};");
                c.dedent();
                c.line("}");
                c.blank();

                write_op_doc(
                    &mut c,
                    op,
                    &format!("TanStack Query v5 mutation hook for `{method}`."),
                );
                c.line(format!(
                    "export function {hook_fn}<TError = Error, TContext = unknown>("
                ));
                c.indent();
                c.line(format!("api: {api_class},"));
                c.line(format!(
                    "options?: Omit<UseMutationOptions<{data_type}, TError, {vars_type}, TContext>, 'mutationFn'>,"
                ));
                c.dedent();
                c.line(format!(
                    "): UseMutationResult<{data_type}, TError, {vars_type}, TContext> {{"
                ));
                c.indent();
                c.line(format!(
                    "return useTanStackMutation({opts_fn}(api, options));"
                ));
                c.dedent();
                c.line("}");
                c.blank();
            }
        }

        let hook_file_stem = format!("{api_class}Hooks");
        base.files
            .insert(format!("hooks/{hook_file_stem}.ts"), c.finish());
        hooks_index.line(format!("export * from './{hook_file_stem}';"));
    }

    base.files
        .insert("hooks/index.ts".to_string(), hooks_index.finish());

    // Root index.ts re-exporting runtime, tanstack, apis, models, hooks
    let mut index = Code::new("    ");
    index.line("/* tslint:disable */");
    index.line("/* eslint-disable */");
    index.line("export * from './runtime';");
    index.line("export * from './tanstack';");
    if !groups.is_empty() {
        index.line("export * from './apis/index';");
        index.line("export * from './hooks/index';");
    }
    if !ir.models.is_empty() {
        index.line("export * from './models/index';");
    }
    base.files.insert("index.ts".to_string(), index.finish());
    base.files
        .insert("README.md".to_string(), readme_file(ir, &tag_entries));
    base.operations = operations;

    Ok(base)
}

fn is_query_method(method: &str) -> bool {
    matches!(method, "GET" | "HEAD" | "OPTIONS")
}

fn write_op_doc(c: &mut Code, op: &crate::ir::Operation, fallback: &str) {
    c.line("/**");
    if let Some(s) = &op.summary {
        c.line(format!(" * {}", comment_text(s)));
    } else {
        c.line(format!(" * {fallback}"));
    }
    if let Some(d) = &op.description {
        c.line(format!(" * {}", comment_text(d)));
    }
    if op.deprecated {
        c.line(" * @deprecated");
    }
    c.line(" */");
}

fn readme_file(ir: &Ir, tag_entries: &[(String, String, String, String)]) -> String {
    let mut s = format!(
        "# {} — TypeScript (TanStack Query v5) Client\n\nGenerated by [openapi-generator-rs](https://github.com/louismarie/openapi-generator-rs) from OpenAPI document version `{}`.\n\n",
        ir.title, ir.version
    );
    s.push_str("## Quick Start\n\n```ts\nimport { useQuery, useMutation } from '@tanstack/react-query';\nimport { Configuration, configureTanStackQuery, queryKeys } from './index';\n");
    if let Some((_, api_class, _, _)) = tag_entries.first() {
        s.push_str(&format!(
            "import {{ {api_class} }} from './apis/index';\n\nconfigureTanStackQuery({{ useQuery, useMutation }});\nconst api = new {api_class}(new Configuration({{ basePath: '{}' }}));\n",
            ir.base_path
        ));
    }
    s.push_str("```\n");
    s
}

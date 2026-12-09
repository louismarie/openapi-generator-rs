//! `python-fastapi` server stub generator: typed FastAPI Pydantic v2 models, `APIRouter`
//! endpoints with `Path`/`Query`/`Header`/`Cookie`/`Body`/`Form`/`File` annotations, abstract
//! `Base<Tag>Api` service interfaces, and security dependency helpers.

use super::python::{api_class_name, api_module_name, method_name, Py, PyLibrary, SERDE_PY};
use super::Code;
use crate::error::Result;
use crate::ir::*;
use crate::naming::{
    comment_text, dedupe, dq_string, py_identifier, snake_case, starts_with_digit, PY_KEYWORDS,
};
use crate::{GeneratedSdk, GeneratorOptions};
use std::collections::{BTreeMap, BTreeSet};

const FASTAPI_PARAM_RESERVED: &[&str] = &[
    "self",
    "cls",
    "router",
    "Path",
    "Query",
    "Header",
    "Cookie",
    "Body",
    "Form",
    "File",
    "UploadFile",
    "Security",
    "Depends",
    "HTTPException",
    "Response",
    "status",
    "token",
];

pub fn generate(ir: &Ir, opts: &GeneratorOptions) -> Result<GeneratedSdk> {
    let pkg = package_name(opts);
    let py = Py::new(ir, &pkg, PyLibrary::PydanticV2);
    let mut files = BTreeMap::new();
    let banner = py.banner();

    let src_root = format!("src/{pkg}");

    // Helper serde module (used by Pydantic union models)
    files.insert(
        format!("{src_root}/serde.py"),
        SERDE_PY.replace("{{BANNER}}", &banner),
    );

    // Security dependencies module
    files.insert(
        format!("{src_root}/security_api.py"),
        security_api_file(&py),
    );

    // Implementation auto-discovery namespace package
    let mut impl_init = Code::new("    ");
    py.header(&mut impl_init);
    impl_init.line("# Place your Base<Tag>Api subclass implementations in this package.");
    files.insert(format!("{src_root}/impl/__init__.py"), impl_init.finish());

    // Pydantic v2 models
    let mut models_init = Code::new("    ");
    py.header(&mut models_init);
    models_init.line("from __future__ import annotations");
    models_init.blank();
    let mut model_exports = Vec::new();
    for (ir_name, model) in &ir.models {
        let cls = py.model_name(ir_name);
        let module = py.model_module(ir_name);
        let content = py.model_file(&cls, model);
        files.insert(format!("{src_root}/models/{module}.py"), content);
        models_init.line(format!("from {pkg}.models.{module} import {cls}"));
        model_exports.push(cls);
    }
    models_init.blank();
    models_init.line("__all__ = [");
    models_init.indent();
    for cls in &model_exports {
        models_init.line(format!("{},", dq_string(cls)));
    }
    models_init.dedent();
    models_init.line("]");
    files.insert(
        format!("{src_root}/models/__init__.py"),
        models_init.finish(),
    );

    // APIs (APIRouter + abstract Base<Tag>Api per tag)
    let groups = ir.operations_by_tag();
    let mut used_api_mods = BTreeSet::new();
    let mut used_api_cls: BTreeSet<String> = py.names.values().cloned().collect();
    let mut api_meta: BTreeMap<String, (String, String)> = BTreeMap::new();
    for tag in groups.keys() {
        let cls = dedupe(&api_class_name(tag), &mut used_api_cls);
        let module = dedupe(&api_module_name(tag), &mut used_api_mods);
        api_meta.insert(tag.clone(), (cls, module));
    }
    let api_enum_owner = py.api_enum_owners(&groups, &api_meta);

    let mut operations = BTreeMap::new();
    let mut apis_init = Code::new("    ");
    py.header(&mut apis_init);
    apis_init.line("from __future__ import annotations");
    apis_init.blank();
    let mut api_exports = Vec::new();

    for (tag, ops) in &groups {
        let (cls, module) = api_meta
            .get(tag)
            .cloned()
            .unwrap_or_else(|| ("DefaultApi".to_string(), "default_api".to_string()));
        let base_cls = format!("Base{cls}");
        let (base_src, router_src, methods) =
            emit_tag_api_files(&py, tag, &cls, &base_cls, &module, ops, &api_enum_owner);
        for (op_id, mname) in methods {
            operations.insert(op_id, mname);
        }
        files.insert(format!("{src_root}/apis/{module}_base.py"), base_src);
        files.insert(format!("{src_root}/apis/{module}.py"), router_src);
        apis_init.line(format!("from {pkg}.apis.{module}_base import {base_cls}"));
        apis_init.line(format!(
            "from {pkg}.apis.{module} import router as {module}_router"
        ));
        api_exports.push(base_cls);
        api_exports.push(format!("{module}_router"));
    }

    apis_init.blank();
    apis_init.line("__all__ = [");
    apis_init.indent();
    for sym in &api_exports {
        apis_init.line(format!("{},", dq_string(sym)));
    }
    apis_init.dedent();
    apis_init.line("]");
    files.insert(format!("{src_root}/apis/__init__.py"), apis_init.finish());

    // main.py (FastAPI application wiring all tag routers)
    files.insert(
        format!("{src_root}/main.py"),
        main_app_file(&py, &groups, &api_meta),
    );

    // Top-level package __init__.py
    let mut root_init = Code::new("    ");
    py.header(&mut root_init);
    root_init.line("from __future__ import annotations");
    root_init.blank();
    root_init.line(format!("from {pkg}.main import app"));
    root_init.blank();
    root_init.line("__all__ = [\"app\"]");
    files.insert(format!("{src_root}/__init__.py"), root_init.finish());

    files.insert("pyproject.toml".to_string(), pyproject_toml(ir, &pkg));
    files.insert("requirements.txt".to_string(), requirements_txt());
    files.insert("README.md".to_string(), readme_file(ir, &pkg, &api_meta));

    Ok(GeneratedSdk {
        target: "python-fastapi".to_string(),
        files,
        models: py.names.clone(),
        operations,
        warnings: Vec::new(),
    })
}

fn package_name(opts: &GeneratorOptions) -> String {
    let raw = opts
        .package_name
        .as_deref()
        .or_else(|| opts.get("packageName"))
        .unwrap_or("openapi_server");
    let mut name = snake_case(raw);
    if name.is_empty() {
        name = "openapi_server".to_string();
    }
    if starts_with_digit(&name) || PY_KEYWORDS.contains(&name.as_str()) {
        name = format!("pkg_{name}");
    }
    name
}

fn fastapi_param_name(raw: &str, is_path: bool, used: &mut BTreeSet<String>) -> String {
    let valid_raw = is_path
        && !raw.is_empty()
        && !starts_with_digit(raw)
        && raw.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !PY_KEYWORDS.contains(&raw)
        && !FASTAPI_PARAM_RESERVED.contains(&raw);
    let candidate = if valid_raw {
        raw.to_string()
    } else {
        let mut p = py_identifier(raw);
        if FASTAPI_PARAM_RESERVED.contains(&p.as_str()) {
            p = format!("param_{p}");
        }
        p
    };
    dedupe(&candidate, used)
}

fn plan_security_dep_names(ir: &Ir) -> BTreeMap<String, String> {
    let mut used = BTreeSet::new();
    let mut out = BTreeMap::new();
    for name in ir.security_schemes.keys() {
        let fn_name = dedupe(&format!("get_token_{}", py_identifier(name)), &mut used);
        out.insert(name.clone(), fn_name);
    }
    out
}

fn security_dep_name(ir: &Ir, scheme_name: &str) -> String {
    plan_security_dep_names(ir)
        .get(scheme_name)
        .cloned()
        .unwrap_or_else(|| format!("get_token_{}", py_identifier(scheme_name)))
}

fn security_api_file(py: &Py<'_>) -> String {
    let mut c = Code::new("    ");
    py.header(&mut c);
    c.line("from __future__ import annotations");
    c.blank();
    c.line("import typing as _t");
    c.line("from fastapi import Depends, Security");
    c.line("from fastapi.security import (");
    c.indent();
    c.line("APIKeyCookie,");
    c.line("APIKeyHeader,");
    c.line("APIKeyQuery,");
    c.line("HTTPAuthorizationCredentials,");
    c.line("HTTPBasic,");
    c.line("HTTPBasicCredentials,");
    c.line("HTTPBearer,");
    c.line("OAuth2PasswordBearer,");
    c.dedent();
    c.line(")");
    c.line("from fastapi.security.api_key import APIKeyBase");
    c.line("from pydantic import BaseModel");
    c.blank();
    c.blank();
    c.line("class TokenModel(BaseModel):");
    c.indent();
    c.line("\"\"\"Authenticated principal / credential extracted by FastAPI security dependencies.\"\"\"");
    c.line("sub: _t.Optional[str] = None");
    c.line("token: _t.Optional[str] = None");
    c.line("scopes: _t.List[str] = []");
    c.dedent();
    c.blank();

    let dep_names = plan_security_dep_names(py.ir);
    let mut used_vars = BTreeSet::new();
    for (name, scheme) in &py.ir.security_schemes {
        let fn_name = dep_names
            .get(name)
            .cloned()
            .unwrap_or_else(|| format!("get_token_{}", py_identifier(name)));
        let scheme_var = dedupe(&format!("_scheme_{}", py_identifier(name)), &mut used_vars);
        match scheme {
            SecurityScheme::Bearer { .. } => {
                c.line(format!("{scheme_var} = HTTPBearer(auto_error=False)"));
                c.blank();
                c.line(format!(
                    "def {fn_name}(credentials: _t.Optional[HTTPAuthorizationCredentials] = Security({scheme_var})) -> _t.Optional[TokenModel]:"
                ));
                c.indent();
                c.line("if credentials is None:");
                c.indent();
                c.line("return None");
                c.dedent();
                c.line("return TokenModel(token=credentials.credentials)");
                c.dedent();
                c.blank();
            }
            SecurityScheme::Basic => {
                c.line(format!("{scheme_var} = HTTPBasic(auto_error=False)"));
                c.blank();
                c.line(format!(
                    "def {fn_name}(credentials: _t.Optional[HTTPBasicCredentials] = Depends({scheme_var})) -> _t.Optional[TokenModel]:"
                ));
                c.indent();
                c.line("if credentials is None:");
                c.indent();
                c.line("return None");
                c.dedent();
                c.line("return TokenModel(sub=credentials.username, token=credentials.password)");
                c.dedent();
                c.blank();
            }
            SecurityScheme::ApiKey {
                name: key_name,
                location,
            } => {
                let ctor = match location {
                    ParamLocation::Query => "APIKeyQuery",
                    ParamLocation::Cookie => "APIKeyCookie",
                    _ => "APIKeyHeader",
                };
                c.line(format!(
                    "{scheme_var}: APIKeyBase = {ctor}(name={}, auto_error=False)",
                    dq_string(key_name)
                ));
                c.blank();
                c.line(format!(
                    "def {fn_name}(api_key: _t.Optional[str] = Security({scheme_var})) -> _t.Optional[TokenModel]:"
                ));
                c.indent();
                c.line("if api_key is None:");
                c.indent();
                c.line("return None");
                c.dedent();
                c.line("return TokenModel(token=api_key)");
                c.dedent();
                c.blank();
            }
            SecurityScheme::OAuth2 | SecurityScheme::OpenIdConnect => {
                c.line(format!(
                    "{scheme_var} = OAuth2PasswordBearer(tokenUrl=\"/token\", auto_error=False)"
                ));
                c.blank();
                c.line(format!(
                    "def {fn_name}(token: _t.Optional[str] = Security({scheme_var})) -> _t.Optional[TokenModel]:"
                ));
                c.indent();
                c.line("if token is None:");
                c.indent();
                c.line("return None");
                c.dedent();
                c.line("return TokenModel(token=token)");
                c.dedent();
                c.blank();
            }
        }
    }

    c.finish()
}

struct FastApiParamPlan {
    py_name: String,
    type_ann: String,
    fastapi_default: String,
}

fn return_type_annotation(py: &Py<'_>, op: &Operation) -> String {
    match &op.success {
        Some(r) => match r.kind {
            ResponseKind::Empty => "None".to_string(),
            ResponseKind::Binary => "bytes".to_string(),
            ResponseKind::Text => "str".to_string(),
            ResponseKind::Json => {
                r.ty.as_ref()
                    .map(|t| py.py_type(t))
                    .unwrap_or_else(|| "_t.Any".to_string())
            }
        },
        None => "None".to_string(),
    }
}

fn emit_tag_api_files(
    py: &Py<'_>,
    tag: &str,
    _cls: &str,
    base_cls: &str,
    module: &str,
    ops: &[&Operation],
    api_enum_owner: &BTreeMap<String, (String, InlineEnum)>,
) -> (String, String, Vec<(String, String)>) {
    // Collect all referenced types for imports
    let mut all_types: Vec<&TypeRef> = Vec::new();
    for op in ops {
        for p in &op.params {
            all_types.push(&p.ty);
        }
        if let Some(rb) = &op.body {
            if let Some(t) = &rb.ty {
                all_types.push(t);
            }
            for ff in &rb.form_fields {
                all_types.push(&ff.ty);
            }
        }
        if let Some(r) = &op.success {
            if let Some(t) = &r.ty {
                all_types.push(t);
            }
        }
        for e in &op.errors {
            if let Some(t) = &e.ty {
                all_types.push(t);
            }
        }
    }
    let (model_refs, foreign_model_enums) = py.collect_model_imports_for_types(&all_types, None);

    let mut own_api_enums: BTreeMap<String, &InlineEnum> = BTreeMap::new();
    let mut other_api_enums: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for t in &all_types {
        let mut found = Vec::new();
        t.inline_enums(&mut found);
        for e in found {
            if py.enum_owner.contains_key(&e.name) {
                continue;
            }
            if let Some((owner_mod, _)) = api_enum_owner.get(&e.name) {
                if owner_mod == module {
                    own_api_enums.insert(e.name.clone(), e);
                } else {
                    other_api_enums
                        .entry(owner_mod.clone())
                        .or_default()
                        .insert(e.name.clone());
                }
            }
        }
    }

    // Collect security schemes referenced by operations in this tag
    let mut used_security: BTreeSet<String> = BTreeSet::new();
    for op in ops {
        for s in &op.security {
            if py.ir.security_schemes.contains_key(s) {
                used_security.insert(s.clone());
            }
        }
    }

    // Plan each operation's method name and parameters
    let mut used_methods = BTreeSet::new();
    let mut method_map = Vec::new();
    struct OpPlan<'a> {
        op: &'a Operation,
        fn_name: String,
        params: Vec<FastApiParamPlan>,
        ret_ty: String,
    }
    let mut op_plans: Vec<OpPlan<'_>> = Vec::new();

    for op in ops {
        let fn_name = dedupe(&method_name(&op.operation_id), &mut used_methods);
        method_map.push((op.operation_id.clone(), fn_name.clone()));

        let mut used_params = BTreeSet::new();
        let mut params = Vec::new();

        for p in &op.params {
            let is_path = p.location == ParamLocation::Path;
            let py_name = fastapi_param_name(&p.name, is_path, &mut used_params);
            let raw_ty = py.py_type(&p.ty);
            let type_ann = if p.required || raw_ty.starts_with("_t.Optional[") || raw_ty == "_t.Any"
            {
                raw_ty
            } else {
                format!("_t.Optional[{raw_ty}]")
            };
            let ctor = match p.location {
                ParamLocation::Path => "Path",
                ParamLocation::Query => "Query",
                ParamLocation::Header => "Header",
                ParamLocation::Cookie => "Cookie",
            };
            let default_val = if p.required { "..." } else { "None" };
            let mut kw = vec![default_val.to_string()];
            if let Some(d) = &p.description {
                kw.push(format!("description={}", dq_string(&comment_text(d))));
            }
            if py_name != p.name {
                kw.push(format!("alias={}", dq_string(&p.name)));
            }
            params.push(FastApiParamPlan {
                py_name,
                type_ann,
                fastapi_default: format!("{ctor}({})", kw.join(", ")),
            });
        }

        if let Some(rb) = &op.body {
            match rb.kind {
                BodyKind::Multipart | BodyKind::FormUrlEncoded => {
                    for ff in &rb.form_fields {
                        let py_name = fastapi_param_name(&ff.name, false, &mut used_params);
                        let raw_ty = if ff.is_file {
                            "UploadFile".to_string()
                        } else {
                            py.py_type(&ff.ty)
                        };
                        let type_ann = if ff.required
                            || raw_ty.starts_with("_t.Optional[")
                            || raw_ty == "_t.Any"
                        {
                            raw_ty
                        } else {
                            format!("_t.Optional[{raw_ty}]")
                        };
                        let ctor = if ff.is_file { "File" } else { "Form" };
                        let default_val = if ff.required { "..." } else { "None" };
                        let mut kw = vec![default_val.to_string()];
                        if py_name != ff.name {
                            kw.push(format!("alias={}", dq_string(&ff.name)));
                        }
                        params.push(FastApiParamPlan {
                            py_name,
                            type_ann,
                            fastapi_default: format!("{ctor}({})", kw.join(", ")),
                        });
                    }
                }
                BodyKind::Json | BodyKind::Binary | BodyKind::Text => {
                    let py_name = fastapi_param_name(&rb.param_name, false, &mut used_params);
                    let raw_ty = match rb.kind {
                        BodyKind::Binary => "bytes".to_string(),
                        BodyKind::Text => "str".to_string(),
                        _ => rb
                            .ty
                            .as_ref()
                            .map(|t| py.py_type(t))
                            .unwrap_or_else(|| "_t.Any".to_string()),
                    };
                    let type_ann = if rb.required
                        || raw_ty.starts_with("_t.Optional[")
                        || raw_ty == "_t.Any"
                    {
                        raw_ty
                    } else {
                        format!("_t.Optional[{raw_ty}]")
                    };
                    let default_val = if rb.required { "..." } else { "None" };
                    let mut kw = vec![default_val.to_string()];
                    if let Some(d) = &rb.description {
                        kw.push(format!("description={}", dq_string(&comment_text(d))));
                    }
                    params.push(FastApiParamPlan {
                        py_name,
                        type_ann,
                        fastapi_default: format!("Body({})", kw.join(", ")),
                    });
                }
            }
        }

        // Security dependencies (first applicable scheme if declared)
        for sec_name in &op.security {
            if py.ir.security_schemes.contains_key(sec_name) {
                let sec_param =
                    fastapi_param_name(&format!("token_{sec_name}"), false, &mut used_params);
                let dep = security_dep_name(py.ir, sec_name);
                params.push(FastApiParamPlan {
                    py_name: sec_param,
                    type_ann: "_t.Optional[TokenModel]".to_string(),
                    fastapi_default: format!("Security({dep})"),
                });
                break;
            }
        }

        let ret_ty = return_type_annotation(py, op);
        op_plans.push(OpPlan {
            op,
            fn_name,
            params,
            ret_ty,
        });
    }

    // 1. Emit abstract base service interface: `<tag>_api_base.py`
    let mut base = Code::new("    ");
    py.header(&mut base);
    base.line("from __future__ import annotations");
    base.blank();
    base.line("import abc");
    base.line("import datetime as _datetime");
    base.line("import decimal as _decimal");
    base.line("import enum as _enum");
    base.line("import typing as _t");
    base.blank();
    base.line("from fastapi import UploadFile");
    if !used_security.is_empty() {
        base.line(format!("from {}.security_api import TokenModel", py.pkg));
    }
    for r in &model_refs {
        base.line(format!(
            "from {}.models.{} import {}",
            py.pkg,
            py.model_module(r),
            py.model_name(r)
        ));
    }
    for (owner, names) in &foreign_model_enums {
        let list: Vec<&str> = names.iter().map(String::as_str).collect();
        base.line(format!(
            "from {}.models.{} import {}",
            py.pkg,
            py.model_module(owner),
            list.join(", ")
        ));
    }
    for (owner_mod, names) in &other_api_enums {
        let list: Vec<&str> = names.iter().map(String::as_str).collect();
        base.line(format!(
            "from {}.apis.{owner_mod}_base import {}",
            py.pkg,
            list.join(", ")
        ));
    }
    base.blank();

    for (ename, e) in &own_api_enums {
        py.enum_decl(&mut base, ename, &e.values, None);
    }

    base.line(format!("class {base_cls}(abc.ABC):"));
    base.indent();
    base.line(format!(
        "\"\"\"Abstract FastAPI service interface for `{tag}` operations.\"\"\""
    ));
    base.line(format!(
        "subclasses: _t.ClassVar[_t.Tuple[_t.Type[{base_cls}], ...]] = ()"
    ));
    base.blank();
    base.line("def __init_subclass__(cls, **kwargs: _t.Any) -> None:");
    base.indent();
    base.line("super().__init_subclass__(**kwargs)");
    base.line(format!(
        "{base_cls}.subclasses = {base_cls}.subclasses + (cls,)"
    ));
    base.dedent();
    base.blank();

    for plan in &op_plans {
        base.line("@abc.abstractmethod");
        base.line(format!("async def {}(", plan.fn_name));
        base.indent();
        base.line("self,");
        for p in &plan.params {
            base.line(format!("{}: {},", p.py_name, p.type_ann));
        }
        base.dedent();
        base.line(format!(") -> {}:", plan.ret_ty));
        base.indent();
        if let Some(s) = plan
            .op
            .summary
            .as_deref()
            .or(plan.op.description.as_deref())
        {
            base.line(format!("\"\"\"{}\"\"\"", comment_text(s)));
        }
        base.line("raise NotImplementedError");
        base.dedent();
        base.blank();
    }
    base.dedent();

    // 2. Emit FastAPI router module: `<tag>_api.py`
    let mut router = Code::new("    ");
    py.header(&mut router);
    router.line("from __future__ import annotations");
    router.blank();
    router.line("import datetime as _datetime");
    router.line("import decimal as _decimal");
    router.line("import importlib");
    router.line("import pkgutil");
    router.line("import typing as _t");
    router.blank();
    router.line("from fastapi import (  # noqa: F401");
    router.indent();
    router.line("APIRouter,");
    router.line("Body,");
    router.line("Cookie,");
    router.line("Depends,");
    router.line("File,");
    router.line("Form,");
    router.line("Header,");
    router.line("HTTPException,");
    router.line("Path,");
    router.line("Query,");
    router.line("Response,");
    router.line("Security,");
    router.line("UploadFile,");
    router.line("status,");
    router.dedent();
    router.line(")");
    router.blank();
    router.line(format!("import {}.impl as _impl_pkg", py.pkg));
    let mut base_imports = vec![base_cls.to_string()];
    for ename in own_api_enums.keys() {
        base_imports.push(ename.clone());
    }
    router.line(format!(
        "from {}.apis.{module}_base import {}",
        py.pkg,
        base_imports.join(", ")
    ));
    if !used_security.is_empty() {
        let mut sec_syms = vec!["TokenModel".to_string()];
        for s in &used_security {
            sec_syms.push(security_dep_name(py.ir, s));
        }
        router.line(format!(
            "from {}.security_api import {}",
            py.pkg,
            sec_syms.join(", ")
        ));
    }
    for r in &model_refs {
        router.line(format!(
            "from {}.models.{} import {}",
            py.pkg,
            py.model_module(r),
            py.model_name(r)
        ));
    }
    for (owner, names) in &foreign_model_enums {
        let list: Vec<&str> = names.iter().map(String::as_str).collect();
        router.line(format!(
            "from {}.models.{} import {}",
            py.pkg,
            py.model_module(owner),
            list.join(", ")
        ));
    }
    for (owner_mod, names) in &other_api_enums {
        let list: Vec<&str> = names.iter().map(String::as_str).collect();
        router.line(format!(
            "from {}.apis.{owner_mod}_base import {}",
            py.pkg,
            list.join(", ")
        ));
    }
    router.blank();
    router.line("router = APIRouter()");
    router.blank();
    router.line("for _, _mod_name, _ in pkgutil.iter_modules(_impl_pkg.__path__, _impl_pkg.__name__ + \".\"):");
    router.indent();
    router.line("importlib.import_module(_mod_name)");
    router.dedent();
    router.blank();

    for plan in &op_plans {
        let http_method = plan.op.method.to_ascii_lowercase();
        let status_code = plan
            .op
            .success
            .as_ref()
            .and_then(|r| r.status.parse::<u16>().ok())
            .unwrap_or(200);

        router.line(format!("@router.{http_method}("));
        router.indent();
        router.line(format!("{},", dq_string(&plan.op.path)));
        router.line(format!("status_code={status_code},"));
        router.line("responses={");
        router.indent();
        let mut all_resps: Vec<&ResponseInfo> = Vec::new();
        if let Some(s) = &plan.op.success {
            all_resps.push(s);
        }
        for e in &plan.op.errors {
            all_resps.push(e);
        }
        for r in all_resps {
            let key = if let Ok(code) = r.status.parse::<u16>() {
                code.to_string()
            } else {
                dq_string(&r.status)
            };
            let desc = dq_string(&comment_text(r.description.as_deref().unwrap_or("")));
            if r.kind == ResponseKind::Json {
                if let Some(t) = &r.ty {
                    let mty = py.py_type(t);
                    router.line(format!(
                        "{key}: {{\"model\": {mty}, \"description\": {desc}}},"
                    ));
                    continue;
                }
            }
            router.line(format!("{key}: {{\"description\": {desc}}},"));
        }
        router.dedent();
        router.line("},");
        router.line(format!("tags=[{}],", dq_string(tag)));
        if let Some(sum) = &plan.op.summary {
            router.line(format!("summary={},", dq_string(&comment_text(sum))));
        }
        router.line("response_model_by_alias=True,");
        router.dedent();
        router.line(")");

        router.line(format!("async def {}(", plan.fn_name));
        router.indent();
        for p in &plan.params {
            router.line(format!(
                "{}: {} = {},",
                p.py_name, p.type_ann, p.fastapi_default
            ));
        }
        router.dedent();
        router.line(format!(") -> {}:", plan.ret_ty));
        router.indent();
        if let Some(desc) = &plan.op.description {
            router.line(format!("\"\"\"{}\"\"\"", comment_text(desc)));
        }
        router.line(format!("if not {base_cls}.subclasses:"));
        router.indent();
        router.line("raise HTTPException(status_code=501, detail=\"Not implemented\")");
        router.dedent();
        let call_args: Vec<String> = plan
            .params
            .iter()
            .map(|p| format!("{}={}", p.py_name, p.py_name))
            .collect();
        router.line(format!(
            "return await {base_cls}.subclasses[0]().{}({})",
            plan.fn_name,
            call_args.join(", ")
        ));
        router.dedent();
        router.blank();
    }

    (base.finish(), router.finish(), method_map)
}

fn main_app_file(
    py: &Py<'_>,
    groups: &BTreeMap<String, Vec<&Operation>>,
    api_meta: &BTreeMap<String, (String, String)>,
) -> String {
    let mut c = Code::new("    ");
    py.header(&mut c);
    c.line("from __future__ import annotations");
    c.blank();
    c.line("from fastapi import FastAPI");
    c.blank();
    for tag in groups.keys() {
        if let Some((cls, module)) = api_meta.get(tag) {
            c.line(format!(
                "from {}.apis.{module} import router as {cls}Router",
                py.pkg
            ));
        }
    }
    c.blank();
    c.line("app = FastAPI(");
    c.indent();
    c.line(format!("title={},", dq_string(&py.ir.title)));
    c.line(format!(
        "description={},",
        dq_string(py.ir.description.as_deref().unwrap_or(""))
    ));
    c.line(format!("version={},", dq_string(&py.ir.version)));
    c.dedent();
    c.line(")");
    c.blank();
    for tag in groups.keys() {
        if let Some((cls, _)) = api_meta.get(tag) {
            c.line(format!("app.include_router({cls}Router)"));
        }
    }
    c.finish()
}

fn pyproject_toml(ir: &Ir, pkg: &str) -> String {
    format!(
        "[build-system]\nrequires = [\"setuptools>=61\"]\nbuild-backend = \"setuptools.build_meta\"\n\n[project]\nname = {}\nversion = {}\ndescription = {}\nrequires-python = \">=3.10\"\ndependencies = [\n    \"fastapi>=0.111.0\",\n    \"pydantic>=2.0.0\",\n    \"uvicorn[standard]>=0.30.0\",\n]\n\n[tool.setuptools.packages.find]\nwhere = [\"src\"]\n",
        dq_string(pkg),
        dq_string(&ir.version),
        dq_string(&ir.title),
    )
}

fn requirements_txt() -> String {
    "fastapi>=0.111.0\npydantic>=2.0.0\nuvicorn[standard]>=0.30.0\npython-multipart>=0.0.9\n"
        .to_string()
}

fn readme_file(ir: &Ir, pkg: &str, api_meta: &BTreeMap<String, (String, String)>) -> String {
    let mut c = Code::new("    ");
    c.line(format!("# {} (Python FastAPI Server Stubs)", ir.title));
    c.blank();
    if let Some(d) = &ir.description {
        c.line(d);
        c.blank();
    }
    c.line(format!(
        "Generated by `openapi-generator-rs` {} (`python-fastapi` target).",
        env!("CARGO_PKG_VERSION")
    ));
    c.blank();
    c.line("## Running Locally");
    c.blank();
    c.line("```bash");
    c.line("pip install -r requirements.txt");
    c.line(format!("PYTHONPATH=src uvicorn {pkg}.main:app --reload"));
    c.line("```");
    c.blank();
    if !api_meta.is_empty() {
        c.line("## Abstract Service Interfaces");
        c.blank();
        for (cls, module) in api_meta.values() {
            c.line(format!(
                "- `{pkg}.apis.{module}_base.Base{cls}` (mounted via `{pkg}.apis.{module}.router`)"
            ));
        }
        c.blank();
    }
    c.finish()
}

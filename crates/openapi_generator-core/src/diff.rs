//! Breaking-change API diff engine (`openapi-generator-rs diff <old_spec> <new_spec>`).
//!
//! Compares two Swagger 2.0 or OpenAPI 3.0/3.1 specifications at the lowered IR level and
//! classifies every structural change as **breaking** or **non-breaking** in deterministic order.

use crate::bundle::{load_spec_from_path, LoadOptions};
use crate::error::Result;
use crate::ir::*;
use crate::lower::build_ir;
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ChangeSeverity {
    Breaking,
    NonBreaking,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ApiChange {
    pub severity: ChangeSeverity,
    pub code: String,
    pub location: String,
    pub message: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct DiffReport {
    pub breaking: Vec<ApiChange>,
    pub non_breaking: Vec<ApiChange>,
}

impl DiffReport {
    pub fn has_breaking(&self) -> bool {
        !self.breaking.is_empty()
    }

    fn push_breaking(
        &mut self,
        code: impl Into<String>,
        location: impl Into<String>,
        message: impl Into<String>,
    ) {
        self.breaking.push(ApiChange {
            severity: ChangeSeverity::Breaking,
            code: code.into(),
            location: location.into(),
            message: message.into(),
        });
    }

    fn push_non_breaking(
        &mut self,
        code: impl Into<String>,
        location: impl Into<String>,
        message: impl Into<String>,
    ) {
        self.non_breaking.push(ApiChange {
            severity: ChangeSeverity::NonBreaking,
            code: code.into(),
            location: location.into(),
            message: message.into(),
        });
    }

    pub fn to_sarif(&self, artifact_uri: &str) -> Value {
        crate::governance::diff_report_to_sarif(self, artifact_uri)
    }

    pub fn format_text(&self) -> String {
        let mut out = String::new();
        if self.breaking.is_empty() && self.non_breaking.is_empty() {
            out.push_str("No API contract changes detected.\n");
            return out;
        }
        if !self.breaking.is_empty() {
            out.push_str(&format!("Breaking changes ({}):\n", self.breaking.len()));
            for c in &self.breaking {
                out.push_str(&format!(
                    "  [BREAKING] [{}] {}: {}\n",
                    c.code, c.location, c.message
                ));
            }
        }
        if !self.non_breaking.is_empty() {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(&format!(
                "Non-breaking changes ({}):\n",
                self.non_breaking.len()
            ));
            for c in &self.non_breaking {
                out.push_str(&format!(
                    "  [INFO] [{}] {}: {}\n",
                    c.code, c.location, c.message
                ));
            }
        }
        out
    }
}

/// Compare two OpenAPI/Swagger documents on disk (supporting multi-file `$ref` and Swagger 2.0).
pub fn diff_paths(old_path: &Path, new_path: &Path, load_opts: &LoadOptions) -> Result<DiffReport> {
    let old_doc = load_spec_from_path(old_path, load_opts)?;
    let new_doc = load_spec_from_path(new_path, load_opts)?;
    diff_docs(&old_doc, &new_doc)
}

/// Compare two parsed OpenAPI/Swagger documents.
pub fn diff_docs(old_doc: &Value, new_doc: &Value) -> Result<DiffReport> {
    let old_ir = build_ir(old_doc)?;
    let new_ir = build_ir(new_doc)?;
    let mut report = diff_ir(&old_ir, &new_ir);
    crate::governance::diff_raw_security_requirements(old_doc, new_doc, &mut report);
    Ok(report)
}

/// Compare two lowered IRs and return all breaking and non-breaking contract changes.
pub fn diff_ir(old: &Ir, new: &Ir) -> DiffReport {
    let mut report = DiffReport::default();
    diff_operations(old, new, &mut report);
    diff_models(old, new, &mut report);
    diff_security_schemes(old, new, &mut report);
    report
}

fn op_key(op: &Operation) -> (String, String, bool) {
    (op.path.clone(), op.method.clone(), op.is_webhook)
}

fn op_label(op: &Operation) -> String {
    if op.is_webhook {
        format!("WEBHOOK {} {}", op.method, op.path)
    } else {
        format!("{} {}", op.method, op.path)
    }
}

fn describe_type(ty: &TypeRef) -> String {
    let base = match &ty.kind {
        TypeKind::String => "string".to_string(),
        TypeKind::Integer => "integer(int32)".to_string(),
        TypeKind::Long => "integer(int64)".to_string(),
        TypeKind::Float => "number(float)".to_string(),
        TypeKind::Double => "number(double)".to_string(),
        TypeKind::Number => "number".to_string(),
        TypeKind::Boolean => "boolean".to_string(),
        TypeKind::Date => "string(date)".to_string(),
        TypeKind::DateTime => "string(date-time)".to_string(),
        TypeKind::Uuid => "string(uuid)".to_string(),
        TypeKind::Decimal => "string(decimal)".to_string(),
        TypeKind::Binary => "binary".to_string(),
        TypeKind::Any => "any".to_string(),
        TypeKind::FreeFormObject => "object".to_string(),
        TypeKind::Array(inner) => format!("array<{}>", describe_type(inner)),
        TypeKind::Tuple(items) => {
            let parts: Vec<String> = items.iter().map(describe_type).collect();
            format!("tuple<{}>", parts.join(", "))
        }
        TypeKind::Map(inner) => format!("map<{}>", describe_type(inner)),
        TypeKind::Model(name) => name.clone(),
        TypeKind::Enum(e) => {
            let vals: Vec<String> = e.values.values.iter().map(EnumLiteral::as_text).collect();
            format!("enum[{}]", vals.join(","))
        }
        TypeKind::Const(lit) => format!("const({})", lit.as_text()),
    };
    if ty.nullable {
        format!("{base}|null")
    } else {
        base
    }
}

fn diff_operations(old: &Ir, new: &Ir, report: &mut DiffReport) {
    let old_ops: BTreeMap<(String, String, bool), &Operation> =
        old.operations.iter().map(|o| (op_key(o), o)).collect();
    let new_ops: BTreeMap<(String, String, bool), &Operation> =
        new.operations.iter().map(|o| (op_key(o), o)).collect();

    for (key, old_op) in &old_ops {
        let loc = op_label(old_op);
        let Some(new_op) = new_ops.get(key) else {
            report.push_breaking(
                "endpoint-removed",
                loc,
                format!("endpoint `{}` was removed", old_op.operation_id),
            );
            continue;
        };

        if old_op.operation_id != new_op.operation_id {
            report.push_breaking(
                "operation-id-changed",
                &loc,
                format!(
                    "operationId changed from `{}` to `{}` (breaks generated SDK method names)",
                    old_op.operation_id, new_op.operation_id
                ),
            );
        }

        diff_params(&loc, &old_op.params, &new_op.params, report);
        diff_request_body(&loc, old_op.body.as_ref(), new_op.body.as_ref(), report);
        diff_response(
            &loc,
            old_op.success.as_ref(),
            new_op.success.as_ref(),
            report,
        );

        if old_op.security.is_empty() && !new_op.security.is_empty() {
            report.push_breaking(
                "security-required-added",
                &loc,
                format!(
                    "authentication became required (added schemes: {})",
                    new_op.security.join(", ")
                ),
            );
        }
    }

    for (key, new_op) in &new_ops {
        if !old_ops.contains_key(key) {
            report.push_non_breaking(
                "endpoint-added",
                op_label(new_op),
                format!("new endpoint `{}` added", new_op.operation_id),
            );
        }
    }
}

fn diff_params(
    loc: &str,
    old_params: &[Parameter],
    new_params: &[Parameter],
    report: &mut DiffReport,
) {
    let old_map: BTreeMap<(ParamLocation, String), &Parameter> = old_params
        .iter()
        .map(|p| ((p.location, p.name.clone()), p))
        .collect();
    let new_map: BTreeMap<(ParamLocation, String), &Parameter> = new_params
        .iter()
        .map(|p| ((p.location, p.name.clone()), p))
        .collect();

    for (k, op) in &old_map {
        let ploc = format!("{loc} param {}({})", op.name, op.location.as_str());
        let Some(np) = new_map.get(k) else {
            report.push_breaking(
                "param-removed",
                ploc,
                format!(
                    "{} parameter `{}` was removed",
                    op.location.as_str(),
                    op.name
                ),
            );
            continue;
        };
        if !op.required && np.required {
            report.push_breaking(
                "param-became-required",
                &ploc,
                format!("optional parameter `{}` became required", op.name),
            );
        } else if op.required && !np.required {
            report.push_non_breaking(
                "param-made-optional",
                &ploc,
                format!("required parameter `{}` became optional", op.name),
            );
        }
        diff_type_ref(
            &ploc,
            &format!("parameter `{}`", op.name),
            &op.ty,
            &np.ty,
            "param-type-changed",
            "param-nullability-changed",
            report,
        );
        if op.collection_format() != np.collection_format()
            && matches!(op.ty.kind, TypeKind::Array(_))
        {
            report.push_breaking(
                "param-serialization-changed",
                &ploc,
                format!(
                    "array parameter `{}` serialization changed from `{}` to `{}`",
                    op.name,
                    op.collection_format(),
                    np.collection_format()
                ),
            );
        }
    }

    for (k, np) in &new_map {
        if !old_map.contains_key(k) {
            let ploc = format!("{loc} param {}({})", np.name, np.location.as_str());
            if np.required {
                report.push_breaking(
                    "param-required-added",
                    ploc,
                    format!(
                        "new required {} parameter `{}` added",
                        np.location.as_str(),
                        np.name
                    ),
                );
            } else {
                report.push_non_breaking(
                    "param-optional-added",
                    ploc,
                    format!(
                        "new optional {} parameter `{}` added",
                        np.location.as_str(),
                        np.name
                    ),
                );
            }
        }
    }
}

fn diff_request_body(
    loc: &str,
    old_body: Option<&RequestBody>,
    new_body: Option<&RequestBody>,
    report: &mut DiffReport,
) {
    match (old_body, new_body) {
        (None, Some(nb)) => {
            if nb.required {
                report.push_breaking(
                    "body-required-added",
                    format!("{loc} requestBody"),
                    format!("new required `{}` request body added", nb.content_type),
                );
            } else {
                report.push_non_breaking(
                    "body-optional-added",
                    format!("{loc} requestBody"),
                    format!("new optional `{}` request body added", nb.content_type),
                );
            }
        }
        (Some(ob), None) => {
            report.push_breaking(
                "body-removed",
                format!("{loc} requestBody"),
                format!("request body (`{}`) was removed", ob.content_type),
            );
        }
        (Some(ob), Some(nb)) => {
            let bloc = format!("{loc} requestBody");
            if !ob.required && nb.required {
                report.push_breaking(
                    "body-became-required",
                    &bloc,
                    "optional request body became required",
                );
            } else if ob.required && !nb.required {
                report.push_non_breaking(
                    "body-made-optional",
                    &bloc,
                    "required request body became optional",
                );
            }
            if ob.kind != nb.kind {
                report.push_breaking(
                    "body-content-type-changed",
                    &bloc,
                    format!(
                        "request body content type changed from `{}` to `{}`",
                        ob.content_type, nb.content_type
                    ),
                );
            } else if ob.ty != nb.ty {
                report.push_breaking(
                    "body-type-changed",
                    &bloc,
                    format!(
                        "request body type changed from `{}` to `{}`",
                        ob.ty
                            .as_ref()
                            .map(describe_type)
                            .unwrap_or_else(|| "none".into()),
                        nb.ty
                            .as_ref()
                            .map(describe_type)
                            .unwrap_or_else(|| "none".into()),
                    ),
                );
            }
            if !ob.form_fields.is_empty() || !nb.form_fields.is_empty() {
                let old_ff: BTreeMap<&str, &FormField> = ob
                    .form_fields
                    .iter()
                    .map(|f| (f.name.as_str(), f))
                    .collect();
                let new_ff: BTreeMap<&str, &FormField> = nb
                    .form_fields
                    .iter()
                    .map(|f| (f.name.as_str(), f))
                    .collect();
                for (name, of) in &old_ff {
                    match new_ff.get(name) {
                        None => report.push_breaking(
                            "form-field-removed",
                            format!("{bloc}.{name}"),
                            format!("form field `{name}` was removed"),
                        ),
                        Some(nf) => {
                            if !of.required && nf.required {
                                report.push_breaking(
                                    "form-field-became-required",
                                    format!("{bloc}.{name}"),
                                    format!("optional form field `{name}` became required"),
                                );
                            } else if of.required && !nf.required {
                                report.push_non_breaking(
                                    "form-field-made-optional",
                                    format!("{bloc}.{name}"),
                                    format!("required form field `{name}` became optional"),
                                );
                            }
                            diff_type_ref(
                                &format!("{bloc}.{name}"),
                                &format!("form field `{name}`"),
                                &of.ty,
                                &nf.ty,
                                "form-field-type-changed",
                                "form-field-nullability-changed",
                                report,
                            );
                        }
                    }
                }
                for (name, nf) in &new_ff {
                    if !old_ff.contains_key(name) {
                        if nf.required {
                            report.push_breaking(
                                "form-field-required-added",
                                format!("{bloc}.{name}"),
                                format!("new required form field `{name}` added"),
                            );
                        } else {
                            report.push_non_breaking(
                                "form-field-optional-added",
                                format!("{bloc}.{name}"),
                                format!("new optional form field `{name}` added"),
                            );
                        }
                    }
                }
            }
        }
        (None, None) => {}
    }
}

fn diff_response(
    loc: &str,
    old_resp: Option<&ResponseInfo>,
    new_resp: Option<&ResponseInfo>,
    report: &mut DiffReport,
) {
    match (old_resp, new_resp) {
        (Some(or), None) => {
            report.push_breaking(
                "response-removed",
                format!("{loc} response"),
                format!("success response ({}) was removed", or.status),
            );
        }
        (None, Some(nr)) => {
            report.push_non_breaking(
                "response-added",
                format!("{loc} response"),
                format!("success response ({}) added", nr.status),
            );
        }
        (Some(or), Some(nr)) => {
            let rloc = format!("{loc} response");
            if or.status != nr.status {
                report.push_breaking(
                    "response-status-changed",
                    &rloc,
                    format!(
                        "success HTTP status changed from `{}` to `{}`",
                        or.status, nr.status
                    ),
                );
            }
            if or.kind != nr.kind || or.ty != nr.ty {
                report.push_breaking(
                    "response-type-changed",
                    &rloc,
                    format!(
                        "success response payload changed from `{}` to `{}`",
                        or.ty
                            .as_ref()
                            .map(describe_type)
                            .unwrap_or_else(|| "empty".into()),
                        nr.ty
                            .as_ref()
                            .map(describe_type)
                            .unwrap_or_else(|| "empty".into()),
                    ),
                );
            }
        }
        (None, None) => {}
    }
}

fn diff_models(old: &Ir, new: &Ir, report: &mut DiffReport) {
    for (name, old_model) in &old.models {
        let mloc = format!("model {name}");
        let Some(new_model) = new.models.get(name) else {
            report.push_breaking(
                "model-removed",
                mloc,
                format!("schema model `{name}` was removed"),
            );
            continue;
        };

        match (&old_model.kind, &new_model.kind) {
            (ModelKind::Object(oo), ModelKind::Object(no)) => {
                diff_object_model(&mloc, oo, no, report);
            }
            (ModelKind::Enum(oe), ModelKind::Enum(ne)) => {
                if oe.base != ne.base {
                    report.push_breaking(
                        "enum-base-type-changed",
                        &mloc,
                        format!(
                            "enum `{name}` base type changed from `{:?}` to `{:?}`",
                            oe.base, ne.base
                        ),
                    );
                }
                diff_enum_values(&mloc, oe, ne, report);
            }
            (ModelKind::Union(ou), ModelKind::Union(nu)) => {
                for v in &ou.variants {
                    if !nu.variants.contains(v) {
                        report.push_breaking(
                            "union-variant-removed",
                            &mloc,
                            format!(
                                "union variant `{}` was removed from `{name}`",
                                describe_type(v)
                            ),
                        );
                    }
                }
                for v in &nu.variants {
                    if !ou.variants.contains(v) {
                        report.push_non_breaking(
                            "union-variant-added",
                            &mloc,
                            format!("union variant `{}` added to `{name}`", describe_type(v)),
                        );
                    }
                }
            }
            _ => {
                report.push_breaking(
                    "model-kind-changed",
                    &mloc,
                    format!("model `{name}` changed schema kind (object/enum/union)"),
                );
            }
        }
    }

    for name in new.models.keys() {
        if !old.models.contains_key(name) {
            report.push_non_breaking(
                "model-added",
                format!("model {name}"),
                format!("new schema model `{name}` added"),
            );
        }
    }
}

fn diff_object_model(
    mloc: &str,
    old_obj: &ObjectModel,
    new_obj: &ObjectModel,
    report: &mut DiffReport,
) {
    let old_props: BTreeMap<&str, &Property> = old_obj
        .properties
        .iter()
        .map(|p| (p.name.as_str(), p))
        .collect();
    let new_props: BTreeMap<&str, &Property> = new_obj
        .properties
        .iter()
        .map(|p| (p.name.as_str(), p))
        .collect();

    for (pname, op) in &old_props {
        let floc = format!("{mloc}.{pname}");
        let Some(np) = new_props.get(pname) else {
            if op.required {
                report.push_breaking(
                    "required-field-removed",
                    floc,
                    format!("required property `{pname}` was removed or renamed"),
                );
            } else {
                report.push_breaking(
                    "field-removed",
                    floc,
                    format!("property `{pname}` was removed"),
                );
            }
            continue;
        };
        if !op.required && np.required {
            report.push_breaking(
                "field-became-required",
                &floc,
                format!("optional property `{pname}` became required"),
            );
        } else if op.required && !np.required {
            report.push_breaking(
                "required-field-made-optional",
                &floc,
                format!("required property `{pname}` became optional"),
            );
        }
        diff_type_ref(
            &floc,
            &format!("property `{pname}`"),
            &op.ty,
            &np.ty,
            "field-type-changed",
            "field-nullability-changed",
            report,
        );
    }

    for (pname, np) in &new_props {
        if !old_props.contains_key(pname) {
            let floc = format!("{mloc}.{pname}");
            if np.required {
                report.push_breaking(
                    "required-field-added",
                    floc,
                    format!("new required property `{pname}` added"),
                );
            } else {
                report.push_non_breaking(
                    "optional-field-added",
                    floc,
                    format!("new optional property `{pname}` added"),
                );
            }
        }
    }

    if old_obj.additional_properties != new_obj.additional_properties {
        match (
            &old_obj.additional_properties,
            &new_obj.additional_properties,
        ) {
            (Some(_), None) => report.push_breaking(
                "additional-properties-removed",
                mloc,
                "additionalProperties dictionary support was removed",
            ),
            (None, Some(ty)) => report.push_non_breaking(
                "additional-properties-added",
                mloc,
                format!("additionalProperties ({}) added", describe_type(ty)),
            ),
            (Some(ot), Some(nt)) => report.push_breaking(
                "additional-properties-type-changed",
                mloc,
                format!(
                    "additionalProperties value type changed from `{}` to `{}`",
                    describe_type(ot),
                    describe_type(nt)
                ),
            ),
            (None, None) => {}
        }
    }
}

fn diff_type_ref(
    loc: &str,
    label: &str,
    old_ty: &TypeRef,
    new_ty: &TypeRef,
    type_code: &str,
    null_code: &str,
    report: &mut DiffReport,
) {
    if old_ty == new_ty {
        return;
    }
    match (&old_ty.kind, &new_ty.kind) {
        (TypeKind::Enum(oe), TypeKind::Enum(ne)) => {
            if oe.values.base != ne.values.base {
                report.push_breaking(
                    type_code,
                    loc,
                    format!(
                        "{label} enum base type changed from `{:?}` to `{:?}`",
                        oe.values.base, ne.values.base
                    ),
                );
            } else {
                diff_enum_values(loc, &oe.values, &ne.values, report);
            }
            if old_ty.nullable != new_ty.nullable {
                report.push_breaking(
                    null_code,
                    loc,
                    format!(
                        "{label} nullability changed from `{}` to `{}`",
                        old_ty.nullable, new_ty.nullable
                    ),
                );
            }
        }
        (TypeKind::Array(oi), TypeKind::Array(ni)) | (TypeKind::Map(oi), TypeKind::Map(ni)) => {
            if old_ty.nullable != new_ty.nullable {
                report.push_breaking(
                    null_code,
                    loc,
                    format!(
                        "{label} nullability changed from `{}` to `{}`",
                        old_ty.nullable, new_ty.nullable
                    ),
                );
            }
            diff_constraints(
                loc,
                label,
                old_ty.constraints_ref(),
                new_ty.constraints_ref(),
                report,
            );
            diff_type_ref(loc, label, oi, ni, type_code, null_code, report);
        }
        (ok, nk) if ok == nk => {
            if old_ty.nullable != new_ty.nullable {
                report.push_breaking(
                    null_code,
                    loc,
                    format!(
                        "{label} nullability changed from `{}` to `{}`",
                        old_ty.nullable, new_ty.nullable
                    ),
                );
            }
            diff_constraints(
                loc,
                label,
                old_ty.constraints_ref(),
                new_ty.constraints_ref(),
                report,
            );
        }
        _ => {
            report.push_breaking(
                type_code,
                loc,
                format!(
                    "{label} type changed from `{}` to `{}`",
                    describe_type(old_ty),
                    describe_type(new_ty)
                ),
            );
        }
    }
}

fn diff_constraints(
    loc: &str,
    label: &str,
    old_c: Option<&SchemaConstraints>,
    new_c: Option<&SchemaConstraints>,
    report: &mut DiffReport,
) {
    let default_c = SchemaConstraints::default();
    let o = old_c.unwrap_or(&default_c);
    let n = new_c.unwrap_or(&default_c);
    if o == n {
        return;
    }

    // Lower bounds (minLength, minItems): increasing or adding is breaking; decreasing/removing is widening.
    diff_lower_u64(loc, label, "minLength", o.min_length, n.min_length, report);
    diff_lower_u64(loc, label, "minItems", o.min_items, n.min_items, report);

    // Upper bounds (maxLength, maxItems): decreasing or adding is breaking; increasing/removing is widening.
    diff_upper_u64(loc, label, "maxLength", o.max_length, n.max_length, report);
    diff_upper_u64(loc, label, "maxItems", o.max_items, n.max_items, report);

    // Numeric bounds
    diff_lower_num(
        loc,
        label,
        "minimum",
        o.minimum.as_deref(),
        n.minimum.as_deref(),
        report,
    );
    diff_lower_num(
        loc,
        label,
        "exclusiveMinimum",
        o.exclusive_minimum.as_deref(),
        n.exclusive_minimum.as_deref(),
        report,
    );
    diff_upper_num(
        loc,
        label,
        "maximum",
        o.maximum.as_deref(),
        n.maximum.as_deref(),
        report,
    );
    diff_upper_num(
        loc,
        label,
        "exclusiveMaximum",
        o.exclusive_maximum.as_deref(),
        n.exclusive_maximum.as_deref(),
        report,
    );

    if o.pattern != n.pattern {
        match (&o.pattern, &n.pattern) {
            (Some(old_p), None) => report.push_non_breaking(
                "constraint-widened",
                loc,
                format!("{label} removed pattern constraint `{old_p}`"),
            ),
            (None, Some(new_p)) => report.push_breaking(
                "constraint-narrowed",
                loc,
                format!("{label} added pattern constraint `{new_p}`"),
            ),
            (Some(old_p), Some(new_p)) => report.push_breaking(
                "constraint-narrowed",
                loc,
                format!("{label} pattern changed from `{old_p}` to `{new_p}`"),
            ),
            (None, None) => {}
        }
    }

    if o.unique_items != n.unique_items {
        if n.unique_items {
            report.push_breaking(
                "constraint-narrowed",
                loc,
                format!("{label} added `uniqueItems: true` constraint"),
            );
        } else {
            report.push_non_breaking(
                "constraint-widened",
                loc,
                format!("{label} relaxed `uniqueItems` constraint"),
            );
        }
    }
}

fn diff_lower_u64(
    loc: &str,
    label: &str,
    name: &str,
    old_v: Option<u64>,
    new_v: Option<u64>,
    report: &mut DiffReport,
) {
    match (old_v, new_v) {
        (None, Some(n)) => report.push_breaking(
            "constraint-narrowed",
            loc,
            format!("{label} added `{name}: {n}` constraint"),
        ),
        (Some(o), None) => report.push_non_breaking(
            "constraint-widened",
            loc,
            format!("{label} removed `{name}: {o}` constraint"),
        ),
        (Some(o), Some(n)) if n > o => report.push_breaking(
            "constraint-narrowed",
            loc,
            format!("{label} tightened `{name}` from {o} to {n}"),
        ),
        (Some(o), Some(n)) if n < o => report.push_non_breaking(
            "constraint-widened",
            loc,
            format!("{label} relaxed `{name}` from {o} to {n}"),
        ),
        _ => {}
    }
}

fn diff_upper_u64(
    loc: &str,
    label: &str,
    name: &str,
    old_v: Option<u64>,
    new_v: Option<u64>,
    report: &mut DiffReport,
) {
    match (old_v, new_v) {
        (None, Some(n)) => report.push_breaking(
            "constraint-narrowed",
            loc,
            format!("{label} added `{name}: {n}` constraint"),
        ),
        (Some(o), None) => report.push_non_breaking(
            "constraint-widened",
            loc,
            format!("{label} removed `{name}: {o}` constraint"),
        ),
        (Some(o), Some(n)) if n < o => report.push_breaking(
            "constraint-narrowed",
            loc,
            format!("{label} tightened `{name}` from {o} to {n}"),
        ),
        (Some(o), Some(n)) if n > o => report.push_non_breaking(
            "constraint-widened",
            loc,
            format!("{label} relaxed `{name}` from {o} to {n}"),
        ),
        _ => {}
    }
}

fn diff_lower_num(
    loc: &str,
    label: &str,
    name: &str,
    old_v: Option<&str>,
    new_v: Option<&str>,
    report: &mut DiffReport,
) {
    match (old_v, new_v) {
        (None, Some(n)) => report.push_breaking(
            "constraint-narrowed",
            loc,
            format!("{label} added `{name}: {n}` constraint"),
        ),
        (Some(o), None) => report.push_non_breaking(
            "constraint-widened",
            loc,
            format!("{label} removed `{name}: {o}` constraint"),
        ),
        (Some(o), Some(n)) if o != n => {
            let narrowed = match (o.parse::<f64>(), n.parse::<f64>()) {
                (Ok(ov), Ok(nv)) => nv > ov,
                _ => true,
            };
            if narrowed {
                report.push_breaking(
                    "constraint-narrowed",
                    loc,
                    format!("{label} tightened `{name}` from {o} to {n}"),
                );
            } else {
                report.push_non_breaking(
                    "constraint-widened",
                    loc,
                    format!("{label} relaxed `{name}` from {o} to {n}"),
                );
            }
        }
        _ => {}
    }
}

fn diff_upper_num(
    loc: &str,
    label: &str,
    name: &str,
    old_v: Option<&str>,
    new_v: Option<&str>,
    report: &mut DiffReport,
) {
    match (old_v, new_v) {
        (None, Some(n)) => report.push_breaking(
            "constraint-narrowed",
            loc,
            format!("{label} added `{name}: {n}` constraint"),
        ),
        (Some(o), None) => report.push_non_breaking(
            "constraint-widened",
            loc,
            format!("{label} removed `{name}: {o}` constraint"),
        ),
        (Some(o), Some(n)) if o != n => {
            let narrowed = match (o.parse::<f64>(), n.parse::<f64>()) {
                (Ok(ov), Ok(nv)) => nv < ov,
                _ => true,
            };
            if narrowed {
                report.push_breaking(
                    "constraint-narrowed",
                    loc,
                    format!("{label} tightened `{name}` from {o} to {n}"),
                );
            } else {
                report.push_non_breaking(
                    "constraint-widened",
                    loc,
                    format!("{label} relaxed `{name}` from {o} to {n}"),
                );
            }
        }
        _ => {}
    }
}

fn diff_enum_values(
    loc: &str,
    old_enum: &EnumModel,
    new_enum: &EnumModel,
    report: &mut DiffReport,
) {
    let old_set: BTreeSet<&EnumLiteral> = old_enum.values.iter().collect();
    let new_set: BTreeSet<&EnumLiteral> = new_enum.values.iter().collect();

    for removed in old_set.difference(&new_set) {
        report.push_breaking(
            "enum-value-removed",
            loc,
            format!("enum value `{}` was removed", removed.as_text()),
        );
    }
    for added in new_set.difference(&old_set) {
        report.push_non_breaking(
            "enum-value-added",
            loc,
            format!("enum value `{}` added", added.as_text()),
        );
    }
}

fn diff_security_schemes(old: &Ir, new: &Ir, report: &mut DiffReport) {
    for (name, old_scheme) in &old.security_schemes {
        let loc = format!("securityScheme {name}");
        match new.security_schemes.get(name) {
            None => report.push_breaking(
                "security-scheme-removed",
                loc,
                format!("security scheme `{name}` was removed"),
            ),
            Some(new_scheme) if old_scheme != new_scheme => report.push_breaking(
                "security-scheme-changed",
                loc,
                format!("security scheme `{name}` changed definition"),
            ),
            Some(_) => {}
        }
    }
    for name in new.security_schemes.keys() {
        if !old.security_schemes.contains_key(name) {
            report.push_non_breaking(
                "security-scheme-added",
                format!("securityScheme {name}"),
                format!("new security scheme `{name}` added"),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn base_spec() -> Value {
        json!({
            "openapi": "3.0.3",
            "info": { "title": "Demo", "version": "1.0.0" },
            "components": {
                "schemas": {
                    "Status": {
                        "type": "string",
                        "enum": ["available", "pending", "sold"]
                    },
                    "Pet": {
                        "type": "object",
                        "required": ["id", "name"],
                        "properties": {
                            "id": { "type": "integer", "format": "int64" },
                            "name": { "type": "string" },
                            "status": { "$ref": "#/components/schemas/Status" }
                        }
                    }
                }
            },
            "paths": {
                "/pets": {
                    "get": {
                        "operationId": "listPets",
                        "responses": {
                            "200": {
                                "description": "ok",
                                "content": {
                                    "application/json": {
                                        "schema": { "type": "array", "items": { "$ref": "#/components/schemas/Pet" } }
                                    }
                                }
                            }
                        }
                    }
                },
                "/pets/{id}": {
                    "get": {
                        "operationId": "getPet",
                        "parameters": [
                            { "name": "id", "in": "path", "required": true, "schema": { "type": "integer", "format": "int64" } }
                        ],
                        "responses": {
                            "200": {
                                "description": "ok",
                                "content": {
                                    "application/json": { "schema": { "$ref": "#/components/schemas/Pet" } }
                                }
                            }
                        }
                    }
                }
            }
        })
    }

    #[test]
    fn identical_specs_have_no_changes() {
        let doc = base_spec();
        let r = diff_docs(&doc, &doc).unwrap();
        assert!(!r.has_breaking());
        assert!(r.non_breaking.is_empty());
    }

    #[test]
    fn additive_changes_are_non_breaking() {
        let old = base_spec();
        let mut new = base_spec();
        new["components"]["schemas"]["Status"]["enum"] =
            json!(["available", "pending", "sold", "reserved"]);
        new["components"]["schemas"]["Pet"]["properties"]["nickname"] = json!({"type": "string"});
        new["paths"]["/health"] = json!({
            "get": {
                "operationId": "healthCheck",
                "responses": { "200": { "description": "ok" } }
            }
        });
        let r = diff_docs(&old, &new).unwrap();
        assert!(!r.has_breaking(), "breaking: {:?}", r.breaking);
        assert!(r.non_breaking.iter().any(|c| c.code == "endpoint-added"));
        assert!(r.non_breaking.iter().any(|c| c.code == "enum-value-added"));
        assert!(r
            .non_breaking
            .iter()
            .any(|c| c.code == "optional-field-added"));
    }

    #[test]
    fn detects_removed_endpoint_field_narrowed_enum_and_type_change() {
        let old = base_spec();
        let mut new = base_spec();
        // Remove endpoint
        new["paths"].as_object_mut().unwrap().remove("/pets/{id}");
        // Narrow enum
        new["components"]["schemas"]["Status"]["enum"] = json!(["available", "pending"]);
        // Rename/remove required field & change type of `id`
        let pet = new["components"]["schemas"]["Pet"].as_object_mut().unwrap();
        pet["required"] = json!(["id", "fullName"]);
        let props = pet["properties"].as_object_mut().unwrap();
        props.remove("name");
        props.insert("fullName".into(), json!({"type": "string"}));
        props.insert("id".into(), json!({"type": "string"}));

        let r = diff_docs(&old, &new).unwrap();
        assert!(r.has_breaking());
        let codes: BTreeSet<&str> = r.breaking.iter().map(|c| c.code.as_str()).collect();
        assert!(codes.contains("endpoint-removed"));
        assert!(codes.contains("enum-value-removed"));
        assert!(codes.contains("required-field-removed"));
        assert!(codes.contains("required-field-added"));
        assert!(codes.contains("field-type-changed"));
    }
}

#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum GeneratorError {
    #[error("invalid openapi specification: {0}")]
    InvalidSpec(String),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GeneratedSdk {
    pub target: String,
    pub files: BTreeMap<String, String>,
    pub models: Vec<String>,
    pub operations: Vec<String>,
}

fn schema_to_ts(schema: &Value) -> String {
    if let Some(r) = schema.get("$ref").and_then(Value::as_str) {
        return r.rsplit('/').next().unwrap_or("unknown").to_string();
    }
    if let Some(arr) = schema.get("enum").and_then(Value::as_array) {
        let vals: Vec<String> = arr
            .iter()
            .filter_map(Value::as_str)
            .map(|s| format!("'{s}'"))
            .collect();
        if !vals.is_empty() {
            return vals.join(" | ");
        }
    }
    if let Some(ty_arr) = schema.get("type").and_then(Value::as_array) {
        let parts: Vec<String> = ty_arr
            .iter()
            .filter_map(Value::as_str)
            .map(|t| match t {
                "string" => "string",
                "integer" | "number" => "number",
                "boolean" => "boolean",
                "null" => "null",
                _ => "unknown",
            })
            .map(String::from)
            .collect();
        if !parts.is_empty() {
            return parts.join(" | ");
        }
    }
    match schema.get("type").and_then(Value::as_str) {
        Some("string") => "string".into(),
        Some("integer") | Some("number") => "number".into(),
        Some("boolean") => "boolean".into(),
        Some("array") => {
            let inner = schema
                .get("items")
                .map(schema_to_ts)
                .unwrap_or_else(|| "unknown".into());
            format!("Array<{inner}>")
        }
        _ => "unknown".into(),
    }
}

pub fn generate_typescript_fetch(spec: &Value) -> Result<GeneratedSdk, GeneratorError> {
    let mut files = BTreeMap::new();
    let mut models = Vec::new();
    let mut operations = Vec::new();

    if let Some(schemas) = spec
        .get("components")
        .and_then(|c| c.get("schemas"))
        .and_then(Value::as_object)
    {
        let mut sorted: Vec<(&String, &Value)> = schemas.iter().collect();
        sorted.sort_by_key(|(k, _)| *k);
        for (name, schema) in sorted {
            models.push(name.clone());
            let mut code = String::new();
            if schema.get("enum").is_some() {
                code.push_str(&format!("export type {name} = {};\n", schema_to_ts(schema)));
            } else {
                let required: Vec<&str> = schema
                    .get("required")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(Value::as_str).collect())
                    .unwrap_or_default();
                code.push_str(&format!("export interface {name} {{\n"));
                if let Some(props) = schema.get("properties").and_then(Value::as_object) {
                    let mut pvec: Vec<(&String, &Value)> = props.iter().collect();
                    pvec.sort_by_key(|(k, _)| *k);
                    for (pname, pschema) in pvec {
                        let opt = if required.contains(&pname.as_str()) {
                            ""
                        } else {
                            "?"
                        };
                        code.push_str(&format!("  {pname}{opt}: {};\n", schema_to_ts(pschema)));
                    }
                }
                code.push_str("}\n");
            }
            files.insert(format!("models/{name}.ts"), code);
        }
    }

    let mut api_code = String::from(
        "export class DefaultApi {\n  constructor(private readonly baseUrl: string) {}\n",
    );
    if let Some(paths) = spec.get("paths").and_then(Value::as_object) {
        let mut pvec: Vec<(&String, &Value)> = paths.iter().collect();
        pvec.sort_by_key(|(k, _)| *k);
        for (path, methods) in pvec {
            if let Some(mobj) = methods.as_object() {
                let mut mvec: Vec<(&String, &Value)> = mobj.iter().collect();
                mvec.sort_by_key(|(k, _)| *k);
                for (method, op) in mvec {
                    let op_id = op
                        .get("operationId")
                        .and_then(Value::as_str)
                        .unwrap_or("unnamedOperation")
                        .to_string();
                    operations.push(op_id.clone());
                    api_code.push_str(&format!(
                        "  async {op_id}(): Promise<Response> {{ return fetch(`${{this.baseUrl}}{path}`, {{ method: '{}' }}); }}\n",
                        method.to_uppercase()
                    ));
                }
            }
        }
    }
    api_code.push_str("}\n");
    files.insert("apis/DefaultApi.ts".into(), api_code);

    Ok(GeneratedSdk {
        target: "typescript-fetch".into(),
        files,
        models,
        operations,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn generates_petstore_models_and_ops() {
        let spec: Value = serde_json::json!({
            "openapi": "3.0.3",
            "paths": {"/pets": {"get": {"operationId": "listPets"}}},
            "components": {"schemas": {"Pet": {"type": "object", "required": ["id"], "properties": {"id": {"type": "integer"}}}}}
        });
        let sdk = generate_typescript_fetch(&spec).expect("valid");
        assert_eq!(sdk.models, vec!["Pet"]);
        assert_eq!(sdk.operations, vec!["listPets"]);
        assert!(sdk.files["models/Pet.ts"].contains("id: number;"));
    }

    proptest! {
        #[test]
        fn deterministic_on_arbitrary_json(title in "[a-zA-Z0-9]{1,20}") {
            let spec = serde_json::json!({"openapi": "3.0.3", "info": {"title": title}});
            let a = generate_typescript_fetch(&spec).expect("ok");
            let b = generate_typescript_fetch(&spec).expect("ok");
            prop_assert_eq!(a, b);
        }
    }
}

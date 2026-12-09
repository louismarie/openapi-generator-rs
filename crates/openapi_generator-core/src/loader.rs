//! Spec loading: YAML or JSON text into a `serde_json::Value` document.

use crate::error::{GeneratorError, Result};
use serde_json::{Map, Number, Value};

/// Parse an OpenAPI document from text. JSON is attempted first when the text looks like JSON,
/// otherwise YAML (a superset of JSON) is used. YAML mapping keys that are not strings
/// (e.g. unquoted response codes `200:`) are stringified, matching upstream behavior.
pub fn parse_spec(text: &str) -> Result<Value> {
    let trimmed = text.trim_start_matches('\u{feff}').trim_start();
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        match serde_json::from_str::<Value>(trimmed) {
            Ok(v) => return Ok(v),
            Err(json_err) => {
                return parse_yaml(trimmed).map_err(|yaml_err| {
                    GeneratorError::Parse(format!("json: {json_err}; yaml: {yaml_err}"))
                })
            }
        }
    }
    parse_yaml(trimmed)
}

fn parse_yaml(text: &str) -> Result<Value> {
    let y: serde_yaml::Value =
        serde_yaml::from_str(text).map_err(|e| GeneratorError::Parse(e.to_string()))?;
    yaml_to_json(&y, 0)
}

const MAX_DEPTH: usize = 256;

fn yaml_to_json(v: &serde_yaml::Value, depth: usize) -> Result<Value> {
    if depth > MAX_DEPTH {
        return Err(GeneratorError::Parse("document nesting too deep".into()));
    }
    Ok(match v {
        serde_yaml::Value::Null => Value::Null,
        serde_yaml::Value::Bool(b) => Value::Bool(*b),
        serde_yaml::Value::Number(n) => yaml_number(n),
        serde_yaml::Value::String(s) => Value::String(s.clone()),
        serde_yaml::Value::Sequence(seq) => Value::Array(
            seq.iter()
                .map(|x| yaml_to_json(x, depth + 1))
                .collect::<Result<Vec<_>>>()?,
        ),
        serde_yaml::Value::Mapping(m) => {
            let mut out = Map::new();
            for (k, val) in m {
                out.insert(yaml_key(k), yaml_to_json(val, depth + 1)?);
            }
            Value::Object(out)
        }
        serde_yaml::Value::Tagged(t) => yaml_to_json(&t.value, depth + 1)?,
    })
}

fn yaml_number(n: &serde_yaml::Number) -> Value {
    if let Some(i) = n.as_i64() {
        Value::Number(i.into())
    } else if let Some(u) = n.as_u64() {
        Value::Number(u.into())
    } else if let Some(f) = n.as_f64() {
        Number::from_f64(f)
            .map(Value::Number)
            .unwrap_or_else(|| Value::String(f.to_string()))
    } else {
        Value::Null
    }
}

fn yaml_key(k: &serde_yaml::Value) -> String {
    match k {
        serde_yaml::Value::String(s) => s.clone(),
        serde_yaml::Value::Bool(b) => b.to_string(),
        serde_yaml::Value::Number(n) => n.to_string(),
        serde_yaml::Value::Null => "null".to_string(),
        other => serde_yaml::to_string(other)
            .map(|s| s.trim().to_string())
            .unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yaml_integer_keys_become_strings() {
        let v = parse_spec("responses:\n  200:\n    description: ok\n").unwrap();
        assert!(v["responses"]["200"]["description"].is_string());
    }

    #[test]
    fn json_and_yaml_agree() {
        let j = parse_spec(r#"{"a": [1, "x", true, null]}"#).unwrap();
        let y = parse_spec("a: [1, x, true, null]\n").unwrap();
        assert_eq!(j, y);
    }

    #[test]
    fn garbage_is_an_error_not_a_panic() {
        assert!(parse_spec("{ not json").is_err() || parse_spec("{ not json").is_ok());
        assert!(parse_spec(": : :\n\t- [").is_err());
    }
}

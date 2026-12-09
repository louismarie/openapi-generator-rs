//! RFC 6901 JSON Pointer resolution for same-document `$ref`s, with cycle detection.

use crate::error::{GeneratorError, Result};
use serde_json::Value;
use std::collections::BTreeSet;

/// Maximum number of `$ref` hops followed when chasing ref-to-ref chains.
pub const MAX_REF_HOPS: usize = 64;

/// Decode a single JSON-pointer token (`~1` → `/`, `~0` → `~`, plus %-decoding used by
/// URI fragments).
fn decode_token(raw: &str) -> String {
    let pct = percent_decode(raw);
    pct.replace("~1", "/").replace("~0", "~")
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes.get(i).copied().unwrap_or(b'%');
        if b == b'%' {
            let hi = bytes.get(i + 1).and_then(|c| (*c as char).to_digit(16));
            let lo = bytes.get(i + 2).and_then(|c| (*c as char).to_digit(16));
            if let (Some(h), Some(l)) = (hi, lo) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(b);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_string())
}

/// Resolve a `$ref` string against the root document. Only same-document refs (`#/...`) are
/// supported; anything else yields [`GeneratorError::ExternalRef`].
pub fn resolve_pointer<'a>(root: &'a Value, reference: &str) -> Result<&'a Value> {
    let Some(fragment) = reference.strip_prefix('#') else {
        return Err(GeneratorError::ExternalRef(reference.to_string()));
    };
    if fragment.is_empty() {
        return Ok(root);
    }
    let Some(path) = fragment.strip_prefix('/') else {
        return Err(GeneratorError::UnresolvedRef(reference.to_string()));
    };
    let mut cur = root;
    for raw in path.split('/') {
        let token = decode_token(raw);
        cur = match cur {
            Value::Object(m) => m.get(&token),
            Value::Array(a) => token.parse::<usize>().ok().and_then(|i| a.get(i)),
            _ => None,
        }
        .ok_or_else(|| GeneratorError::UnresolvedRef(reference.to_string()))?;
    }
    Ok(cur)
}

/// Follow a chain of `$ref` objects (e.g. a parameter that refs a parameter that refs ...)
/// until a non-ref value is reached. Cycles are reported as [`GeneratorError::RefCycle`].
pub fn deref_chain<'a>(root: &'a Value, value: &'a Value) -> Result<&'a Value> {
    let mut cur = value;
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for _ in 0..MAX_REF_HOPS {
        match cur.get("$ref").and_then(Value::as_str) {
            Some(r) => {
                if !seen.insert(r.to_string()) {
                    return Err(GeneratorError::RefCycle(r.to_string()));
                }
                cur = resolve_pointer(root, r)?;
            }
            None => return Ok(cur),
        }
    }
    Err(GeneratorError::RefCycle(
        "ref chain exceeds hop limit".into(),
    ))
}

/// Extract the component name from `#/components/schemas/<Name>`.
pub fn schema_component_name(reference: &str) -> Option<String> {
    let rest = reference.strip_prefix("#/components/schemas/")?;
    if rest.is_empty() || rest.contains('/') {
        return None;
    }
    Some(decode_token(rest))
}

/// Collect every `$ref` string in the document, in deterministic document order.
pub fn collect_refs(root: &Value) -> Vec<String> {
    collect_refs_with_paths(root)
        .into_iter()
        .map(|(_, r)| r)
        .collect()
}

/// Collect every `(location_path, $ref)` pair in deterministic document order.
pub fn collect_refs_with_paths(root: &Value) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut stack: Vec<(String, &Value)> = vec![("#".to_string(), root)];
    while let Some((path, v)) = stack.pop() {
        match v {
            Value::Object(m) => {
                if let Some(r) = m.get("$ref").and_then(Value::as_str) {
                    out.push((path.clone(), r.to_string()));
                }
                for (k, child) in m.iter().rev() {
                    let child_path = if path == "#" {
                        format!("#/{k}")
                    } else {
                        format!("{path}/{k}")
                    };
                    stack.push((child_path, child));
                }
            }
            Value::Array(a) => {
                for (idx, child) in a.iter().enumerate().rev() {
                    let child_path = format!("{path}/{idx}");
                    stack.push((child_path, child));
                }
            }
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn resolves_escaped_tokens() {
        let doc = json!({"paths": {"/a/b": {"get": {"x~y": 1}}}});
        let v = resolve_pointer(&doc, "#/paths/~1a~1b/get/x~0y").unwrap();
        assert_eq!(v, &json!(1));
    }

    #[test]
    fn resolves_array_index_and_percent() {
        let doc = json!({"a": [{"b c": 2}]});
        assert_eq!(resolve_pointer(&doc, "#/a/0/b%20c").unwrap(), &json!(2));
    }

    #[test]
    fn missing_and_external_refs_error() {
        let doc = json!({});
        assert!(matches!(
            resolve_pointer(&doc, "#/nope"),
            Err(GeneratorError::UnresolvedRef(_))
        ));
        assert!(matches!(
            resolve_pointer(&doc, "other.yaml#/x"),
            Err(GeneratorError::ExternalRef(_))
        ));
    }

    #[test]
    fn detects_ref_cycles() {
        let doc = json!({"a": {"$ref": "#/b"}, "b": {"$ref": "#/a"}});
        let start = resolve_pointer(&doc, "#/a").unwrap();
        assert!(matches!(
            deref_chain(&doc, start),
            Err(GeneratorError::RefCycle(_))
        ));
    }

    #[test]
    fn component_names() {
        assert_eq!(
            schema_component_name("#/components/schemas/Pet").as_deref(),
            Some("Pet")
        );
        assert_eq!(schema_component_name("#/components/schemas/a/b"), None);
    }
}

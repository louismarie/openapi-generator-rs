//! Identifier casing and per-language keyword escaping. These mirror upstream
//! openapi-generator's `camelize` / `underscore` semantics so generated symbol names match.

/// Split on every non-alphanumeric character, dropping empty segments.
fn segments(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|seg| !seg.is_empty())
        .map(str::to_string)
        .collect()
}

fn upper_first(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(f) => f.to_ascii_uppercase().to_string() + chars.as_str(),
        None => String::new(),
    }
}

fn lower_first(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(f) => f.to_ascii_lowercase().to_string() + chars.as_str(),
        None => String::new(),
    }
}

/// `pet_type` → `PetType`, `kebab-case` → `KebabCase`, `HTTPError` → `HTTPError`.
pub fn pascal_case(s: &str) -> String {
    segments(s).iter().map(|seg| upper_first(seg)).collect()
}

/// Upstream `camelize(.., LOWERCASE_FIRST_LETTER)`: Pascal case, then lowercase the first char.
pub fn camel_case(s: &str) -> String {
    lower_first(&pascal_case(s))
}

/// Upstream `underscore`: `petType` → `pet_type`, `HTTPError` → `http_error`,
/// `ListProducts200Response` → `list_products200_response`.
pub fn snake_case(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len() + 4);
    for (i, &c) in chars.iter().enumerate() {
        if !c.is_ascii_alphanumeric() {
            out.push('_');
            continue;
        }
        if c.is_ascii_uppercase() && i > 0 {
            let prev = chars.get(i - 1).copied().unwrap_or('_');
            let next = chars.get(i + 1).copied().unwrap_or('_');
            let boundary = prev.is_ascii_lowercase()
                || prev.is_ascii_digit()
                || (prev.is_ascii_uppercase() && next.is_ascii_lowercase());
            if boundary {
                out.push('_');
            }
        }
        out.push(c.to_ascii_lowercase());
    }
    let collapsed: Vec<&str> = out.split('_').filter(|p| !p.is_empty()).collect();
    collapsed.join("_")
}

pub fn screaming_snake_case(s: &str) -> String {
    snake_case(s).to_ascii_uppercase()
}

pub fn starts_with_digit(s: &str) -> bool {
    s.chars().next().is_some_and(|c| c.is_ascii_digit())
}

/// A valid identifier in TypeScript / Python / Go (ASCII subset).
pub fn is_identifier(s: &str) -> bool {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' || c == '$' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
}

/// Escape a string for a single-quoted JS/TS literal.
pub fn ts_string(s: &str) -> String {
    let mut out = String::from("'");
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('\'');
    out
}

/// Escape a string for a double-quoted Python / Go / JSON literal (ASCII-safe).
pub fn dq_string(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || (c as u32) == 0x7f => {
                out.push_str(&format!("\\u{:04x}", c as u32))
            }
            c if (c as u32) > 0x7f && (c as u32) <= 0xffff => {
                out.push_str(&format!("\\u{:04x}", c as u32))
            }
            c if (c as u32) > 0xffff => out.push_str(&format!("\\U{:08x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Make free text safe inside a `/* ... */` or `//` comment / docstring line.
pub fn comment_text(s: &str) -> String {
    s.replace("*/", "* /")
        .replace("\"\"\"", "'''")
        .replace('\\', "\\\\")
        .lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join(" ")
}

/// Upstream `AbstractTypeScriptClientCodegen` reserved words (property / parameter names get
/// a `_` prefix).
pub const TS_RESERVED: &[&str] = &[
    "abstract",
    "arguments",
    "await",
    "boolean",
    "break",
    "byte",
    "case",
    "catch",
    "char",
    "class",
    "const",
    "continue",
    "debugger",
    "default",
    "delete",
    "do",
    "double",
    "else",
    "enum",
    "eval",
    "export",
    "extends",
    "false",
    "final",
    "finally",
    "float",
    "for",
    "formParams",
    "function",
    "goto",
    "headerParams",
    "if",
    "implements",
    "import",
    "in",
    "instanceof",
    "int",
    "interface",
    "let",
    "long",
    "native",
    "new",
    "null",
    "package",
    "private",
    "protected",
    "public",
    "queryParameters",
    "requestOptions",
    "return",
    "short",
    "static",
    "super",
    "switch",
    "synchronized",
    "this",
    "throw",
    "transient",
    "true",
    "try",
    "typeof",
    "useFormData",
    "var",
    "varLocalDeferred",
    "varLocalPath",
    "void",
    "volatile",
    "while",
    "with",
    "yield",
];

/// Upstream TypeScript language-specific primitives: model names matching these are renamed to
/// `Model<Name>` (e.g. `Error` → `ModelError`).
pub const TS_PRIMITIVE_MODEL_NAMES: &[&str] = &[
    "Array",
    "Blob",
    "Boolean",
    "Date",
    "Double",
    "Error",
    "File",
    "Float",
    "Integer",
    "Long",
    "Map",
    "Object",
    "ReadonlyArray",
    "Set",
    "String",
];

/// Python hard keywords (soft keywords like `match`/`type` are legal identifiers).
pub const PY_KEYWORDS: &[&str] = &[
    "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class", "continue",
    "def", "del", "elif", "else", "except", "finally", "for", "from", "global", "if", "import",
    "in", "is", "lambda", "nonlocal", "not", "or", "pass", "raise", "return", "try", "while",
    "with", "yield",
];

/// Names that would shadow generated-module internals in Python.
pub const PY_RESERVED_EXTRA: &[&str] = &["self", "cls", "api_client"];

pub const GO_KEYWORDS: &[&str] = &[
    "break",
    "case",
    "chan",
    "const",
    "continue",
    "default",
    "defer",
    "else",
    "fallthrough",
    "for",
    "func",
    "go",
    "goto",
    "if",
    "import",
    "interface",
    "map",
    "package",
    "range",
    "return",
    "select",
    "struct",
    "switch",
    "type",
    "var",
];

/// TypeScript property / parameter identifier for a JSON name (upstream camelCase naming).
pub fn ts_property_name(json_name: &str) -> String {
    let mut name = camel_case(json_name);
    if name.is_empty() {
        name = "empty".to_string();
    }
    if starts_with_digit(&name) || TS_RESERVED.contains(&name.as_str()) {
        name = format!("_{name}");
    }
    name
}

/// Quote a TS property key if it is not a plain identifier.
pub fn ts_key(name: &str) -> String {
    if is_identifier(name) {
        name.to_string()
    } else {
        ts_string(name)
    }
}

/// Python snake_case identifier, escaping keywords with a `var_` prefix like upstream.
pub fn py_identifier(json_name: &str) -> String {
    let mut name = snake_case(json_name);
    if name.is_empty() {
        name = "empty".to_string();
    }
    if starts_with_digit(&name)
        || PY_KEYWORDS.contains(&name.as_str())
        || PY_RESERVED_EXTRA.contains(&name.as_str())
    {
        name = format!("var_{name}");
    }
    name
}

/// Go exported identifier.
pub fn go_exported(json_name: &str) -> String {
    let mut name = pascal_case(json_name);
    if name.is_empty() {
        name = "Empty".to_string();
    }
    if starts_with_digit(&name) {
        name = format!("Var{name}");
    }
    name
}

/// Predeclared Go identifiers and standard library packages imported by generated Go code
/// that would shadow types or package references if used as parameter/local names.
pub const GO_LOCAL_RESERVED: &[&str] = &[
    "any",
    "append",
    "base64",
    "bool",
    "byte",
    "bytes",
    "cap",
    "clear",
    "close",
    "comparable",
    "complex",
    "complex128",
    "complex64",
    "context",
    "copy",
    "delete",
    "error",
    "errors",
    "false",
    "float32",
    "float64",
    "fmt",
    "http",
    "imag",
    "int",
    "int16",
    "int32",
    "int64",
    "int8",
    "io",
    "iota",
    "json",
    "len",
    "make",
    "max",
    "min",
    "multipart",
    "new",
    "nil",
    "panic",
    "print",
    "println",
    "real",
    "recover",
    "reflect",
    "rune",
    "string",
    "strings",
    "time",
    "true",
    "uint",
    "uint16",
    "uint32",
    "uint64",
    "uint8",
    "uintptr",
    "url",
];

/// Go unexported identifier (for locals / parameters), keyword-safe.
pub fn go_local(json_name: &str) -> String {
    let mut name = camel_case(json_name);
    if name.is_empty() {
        name = "empty".to_string();
    }
    if starts_with_digit(&name)
        || GO_KEYWORDS.contains(&name.as_str())
        || GO_LOCAL_RESERVED.contains(&name.as_str())
    {
        name = format!("var{}", upper_first(&name));
    }
    name
}

/// Enum member name: TypeScript upstream style (`in_stock` → `InStock`, `0` → `NUMBER_0`).
pub fn enum_member_pascal(value: &str, numeric: bool) -> String {
    if numeric {
        let v = value.replace('-', "MINUS_").replace('.', "_DOT_");
        return format!("NUMBER_{v}");
    }
    let p = pascal_case(value);
    if p.is_empty() {
        "Empty".to_string()
    } else if starts_with_digit(&p) {
        format!("_{p}")
    } else {
        p
    }
}

/// Python enum member name (`in_stock` → `IN_STOCK`, `0` → `NUMBER_0`).
pub fn enum_member_screaming(value: &str, numeric: bool) -> String {
    if numeric {
        let v = value.replace('-', "MINUS_").replace('.', "_DOT_");
        return format!("NUMBER_{v}");
    }
    let s = screaming_snake_case(value);
    if s.is_empty() {
        "EMPTY".to_string()
    } else if starts_with_digit(&s) || PY_KEYWORDS.contains(&s.as_str()) {
        format!("VALUE_{s}")
    } else {
        s
    }
}

/// Deduplicate a name against a set of already-used names by appending a counter.
pub fn dedupe(base: &str, used: &mut std::collections::BTreeSet<String>) -> String {
    if used.insert(base.to_string()) {
        return base.to_string();
    }
    let mut i = 1usize;
    loop {
        let candidate = format!("{base}{i}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
        i += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn casing_matches_upstream() {
        assert_eq!(pascal_case("pet_type"), "PetType");
        assert_eq!(pascal_case("kebab-case-field"), "KebabCaseField");
        assert_eq!(camel_case("snake_case_field"), "snakeCaseField");
        assert_eq!(camel_case("None"), "none");
        assert_eq!(camel_case("X-Request-ID"), "xRequestID");
        assert_eq!(snake_case("petType"), "pet_type");
        assert_eq!(snake_case("HTTPError"), "http_error");
        assert_eq!(snake_case("XRequestID"), "x_request_id");
        assert_eq!(
            snake_case("ListProducts200Response"),
            "list_products200_response"
        );
        assert_eq!(snake_case("kebab-case"), "kebab_case");
    }

    #[test]
    fn keyword_escaping() {
        assert_eq!(ts_property_name("class"), "_class");
        assert_eq!(ts_property_name("type"), "type");
        assert_eq!(ts_property_name("from"), "from");
        assert_eq!(py_identifier("from"), "var_from");
        assert_eq!(py_identifier("match"), "match");
        assert_eq!(go_local("type"), "varType");
        assert_eq!(go_exported("type"), "Type");
    }

    #[test]
    fn enum_members() {
        assert_eq!(enum_member_pascal("wrong-item", false), "WrongItem");
        assert_eq!(enum_member_pascal("0", true), "NUMBER_0");
        assert_eq!(enum_member_screaming("in_stock", false), "IN_STOCK");
    }

    #[test]
    fn string_literals_escape() {
        assert_eq!(ts_string("it's"), "'it\\'s'");
        assert_eq!(dq_string("a\"b\\"), "\"a\\\"b\\\\\"");
        assert_eq!(dq_string("é"), "\"\\u00e9\"");
    }
}

//! A small JSON-schema check for final answers (`run --output-schema`, GRAFT-0101).
//! Supports what scripts usually need: `type` (one name or a list), `required`, `properties`, `items`,
//! `enum`. Anything else in the schema is ignored rather than rejected.

use serde_json::Value;

/// Parse the answer (a bare JSON object, optionally inside a ```json fence) and
/// list what doesn't match `schema`. Empty = valid.
pub fn check_answer(answer: &str, schema: &Value) -> Vec<String> {
    let text = unfence(answer);
    match serde_json::from_str::<Value>(text) {
        Ok(v) => {
            let mut problems = Vec::new();
            check(&v, schema, "$", &mut problems);
            problems
        }
        Err(e) => vec![format!("the answer is not valid JSON ({e})")],
    }
}

/// The answer as compact JSON, if it parses (fences removed).
pub fn normalise(answer: &str) -> Option<String> {
    let text = unfence(answer);
    serde_json::from_str::<Value>(text).ok().map(|v| v.to_string())
}

/// Strip a ``` or ```json fence (any case) around the answer.
fn unfence(answer: &str) -> &str {
    let text = answer.trim();
    let Some(inner) = text.strip_prefix("```").and_then(|t| t.strip_suffix("```")) else { return text };
    let inner = if inner.get(..4).is_some_and(|tag| tag.eq_ignore_ascii_case("json")) { &inner[4..] } else { inner };
    inner.trim()
}

fn check(v: &Value, schema: &Value, at: &str, problems: &mut Vec<String>) {
    if problems.len() >= 10 {
        return;
    }
    // `type` is one name or a list of them, any of which may match
    // (`["integer", "null"]` for an optional field; SPEC-0006 AC308).
    let types: Vec<&str> = match schema.get("type") {
        Some(Value::String(t)) => vec![t.as_str()],
        Some(Value::Array(ts)) => ts.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    };
    if !types.is_empty() && !types.iter().any(|t| is_type(v, t)) {
        problems.push(format!("{at} should be {}", types.join(" or ")));
        return;
    }
    if let Some(options) = schema.get("enum").and_then(Value::as_array)
        && !options.contains(v)
    {
        problems.push(format!("{at} must be one of {}", Value::Array(options.clone())));
    }
    if let Some(obj) = v.as_object() {
        for key in schema.get("required").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
            if !obj.contains_key(key) {
                problems.push(format!("{at}.{key} is required"));
            }
        }
        if let Some(props) = schema.get("properties").and_then(Value::as_object) {
            for (key, sub) in props {
                if let Some(child) = obj.get(key) {
                    check(child, sub, &format!("{at}.{key}"), problems);
                }
            }
        }
    }
    if let (Some(items), Some(arr)) = (schema.get("items"), v.as_array()) {
        for (i, child) in arr.iter().enumerate() {
            check(child, items, &format!("{at}[{i}]"), problems);
        }
    }
}

/// Whether `v` is of JSON Schema type `t`. A number with a zero fractional
/// part (`1.0`) is an integer, as JSON Schema counts it. An unknown name
/// matches anything.
fn is_type(v: &Value, t: &str) -> bool {
    match t {
        "object" => v.is_object(),
        "array" => v.is_array(),
        "string" => v.is_string(),
        "integer" => v.is_i64() || v.is_u64() || v.as_f64().is_some_and(|f| f.is_finite() && f.fract() == 0.0),
        "number" => v.is_number(),
        "boolean" => v.is_boolean(),
        "null" => v.is_null(),
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn checks_answers_against_a_schema() {
        let schema = json!({"type": "object", "required": ["summary", "files"], "properties": {
            "summary": {"type": "string"},
            "files": {"type": "array", "items": {"type": "string"}},
            "risk": {"enum": ["low", "high"]}
        }});
        assert!(check_answer(r#"{"summary": "ok", "files": ["a.rs"]}"#, &schema).is_empty());
        assert!(check_answer("```json\n{\"summary\": \"ok\", \"files\": []}\n```", &schema).is_empty());
        let p = check_answer(r#"{"files": [1], "risk": "medium"}"#, &schema);
        assert!(p.iter().any(|x| x.contains("$.summary is required")), "{p:?}");
        assert!(p.iter().any(|x| x.contains("$.files[0] should be string")), "{p:?}");
        assert!(p.iter().any(|x| x.contains("$.risk must be one of")), "{p:?}");
        assert!(check_answer("Here you go: {}", &schema)[0].contains("not valid JSON"));
        assert_eq!(normalise("```json\n{\"a\": 1}\n```").as_deref(), Some(r#"{"a":1}"#));
        assert_eq!(normalise("```JSON\n{\"a\": 1}\n```").as_deref(), Some(r#"{"a":1}"#));
    }

    // SPEC-0006 AC308: a union `type` is checked (any of its names), and an
    // integral number such as 1.0 is an integer.
    #[test]
    fn union_types_and_integral_numbers() {
        let union = json!({"type": "object", "properties": {"n": {"type": ["integer", "null"]}}});
        let p = check_answer(r#"{"n": "not a number"}"#, &union);
        assert_eq!(p, vec!["$.n should be integer or null".to_string()]);
        assert!(check_answer(r#"{"n": null}"#, &union).is_empty());
        assert!(check_answer(r#"{"n": 3}"#, &union).is_empty());
        let int = json!({"type": "object", "properties": {"n": {"type": "integer"}}});
        assert!(check_answer(r#"{"n": 1.0}"#, &int).is_empty());
        assert!(check_answer(r#"{"n": -2e3}"#, &int).is_empty());
        assert_eq!(check_answer(r#"{"n": 1.5}"#, &int), vec!["$.n should be integer".to_string()]);
    }
}

//! `null` for arguments whose schema forbids it (GRAFT-0044, iteration 342,
//! after vtcode's argument preflight; clean-room).
//!
//! Models often send `"field": null` for an optional argument they mean to
//! leave out, and many providers do not enforce the schema, so a tool would
//! fail on a value it never asked for. Only top-level properties with a plain
//! `type` that excludes `null` are touched; `$ref`, `anyOf`, `oneOf`, `allOf`,
//! untyped, `nullable` and null-including schemas keep their nulls, since null
//! may mean something there.

use serde_json::Value;

/// Whether `schema` (one property's schema) plainly rejects `null`.
fn rejects_null(schema: &Value) -> bool {
    let Some(object) = schema.as_object() else { return false };
    if ["$ref", "anyOf", "oneOf", "allOf", "not", "if"].iter().any(|k| object.contains_key(*k))
        || object.get("nullable").and_then(Value::as_bool) == Some(true)
        || object.get("enum").and_then(Value::as_array).is_some_and(|e| e.contains(&Value::Null))
        || object.get("const").is_some_and(Value::is_null)
    {
        return false;
    }
    match object.get("type") {
        Some(Value::String(t)) => t != "null",
        Some(Value::Array(types)) => !types.is_empty() && types.iter().all(|t| t.as_str().is_some_and(|t| t != "null")),
        _ => false,
    }
}

fn required(schema: &Value) -> impl Iterator<Item = &str> {
    schema["required"].as_array().into_iter().flatten().filter_map(Value::as_str)
}

/// Required fields of `input` sent as `null` although their schema rejects it:
/// treated as missing, so the model is asked again naming them.
pub(crate) fn null_required<'a>(input: &Value, schema: &'a Value) -> Vec<&'a str> {
    required(schema)
        .filter(|f| input.get(*f).is_some_and(Value::is_null) && rejects_null(&schema["properties"][*f]))
        .collect()
}

/// `input` without the optional properties sent as `null` whose schema
/// rejects it, or `None` when nothing is dropped (the input is used as sent).
pub(crate) fn drop_rejected_nulls(input: &Value, schema: &Value) -> Option<Value> {
    let object = input.as_object()?;
    let required: Vec<&str> = required(schema).collect();
    let drop = |k: &String, v: &Value| {
        v.is_null() && !required.contains(&k.as_str()) && rejects_null(&schema["properties"][k.as_str()])
    };
    if !object.iter().any(|(k, v)| drop(k, v)) {
        return None;
    }
    Some(Value::Object(object.iter().filter(|(k, v)| !drop(k, v)).map(|(k, v)| (k.clone(), v.clone())).collect()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn schema() -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {"type": "string"},
                "limit": {"type": "integer"},
                "either": {"type": ["string", "integer"]},
                "nullable_list": {"type": ["string", "null"]},
                "openapi": {"type": "string", "nullable": true},
                "untyped": {"description": "anything"},
                "referenced": {"$ref": "#/$defs/x"},
                "any": {"anyOf": [{"type": "string"}, {"type": "null"}]},
                "one": {"oneOf": [{"type": "string"}]},
                "enum_null": {"type": "string", "enum": ["a", null]},
                "null_only": {"type": "null"}
            },
            "required": ["path"]
        })
    }

    #[test]
    fn null_truth_table() {
        // GRAFT-0044 (iteration 342, after vtcode 65c87e4), SPEC-0003 AC95:
        // which optional nulls are dropped and which are kept.
        let s = schema();
        for (field, dropped) in [
            ("limit", true),
            ("either", true),
            ("nullable_list", false),
            ("openapi", false),
            ("untyped", false),
            ("referenced", false),
            ("any", false),
            ("one", false),
            ("enum_null", false),
            ("null_only", false),
            ("not_in_schema", false),
        ] {
            let input = json!({"path": "a.rs", field: null});
            let out = drop_rejected_nulls(&input, &s);
            if dropped {
                assert_eq!(out, Some(json!({"path": "a.rs"})), "{field}");
            } else {
                assert_eq!(out, None, "{field}");
            }
        }
    }

    #[test]
    fn values_and_required_fields_are_never_dropped() {
        // GRAFT-0044, SPEC-0003 AC95/AC96.
        let s = schema();
        assert_eq!(drop_rejected_nulls(&json!({"path": "a", "limit": 3}), &s), None);
        // A required null is not dropped: it is reported as missing instead.
        assert_eq!(drop_rejected_nulls(&json!({"path": null}), &s), None);
        assert_eq!(null_required(&json!({"path": null}), &s), vec!["path"]);
        assert!(null_required(&json!({"path": "a"}), &s).is_empty());
        assert!(null_required(&json!({}), &s).is_empty());
        // A required field whose schema allows null, or says nothing, may be null.
        let s = json!({"properties": {"x": {"type": ["string", "null"]}, "y": {}}, "required": ["x", "y"]});
        assert!(null_required(&json!({"x": null, "y": null}), &s).is_empty());
        // Not an object, or no properties: untouched.
        assert_eq!(drop_rejected_nulls(&json!("text"), &s), None);
        assert_eq!(drop_rejected_nulls(&json!({"a": null}), &json!({"type": "object"})), None);
        // Several dropped at once, the other fields kept.
        let s = schema();
        assert_eq!(
            drop_rejected_nulls(&json!({"path": "p", "limit": null, "either": null, "untyped": null}), &s),
            Some(json!({"path": "p", "untyped": null}))
        );
    }
}

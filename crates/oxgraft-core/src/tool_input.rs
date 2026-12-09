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

/// Parameter aliases of the built-in tools (GRAFT-0204): `(tool, alias,
/// canonical)`, names other harnesses use for the same argument. Applied only
/// when the tool's schema has the canonical property and not the alias, the
/// input lacks the canonical name, and exactly one alias of it was sent.
const ALIASES: &[(&str, &str, &str)] = &[
    ("read", "file_path", "path"),
    ("read", "filePath", "path"),
    ("write", "file_path", "path"),
    ("write", "filePath", "path"),
    ("write", "contents", "content"),
    ("edit", "file_path", "path"),
    ("edit", "filePath", "path"),
    ("bash", "cmd", "command"),
    ("grep", "query", "pattern"),
    ("grep", "regex", "pattern"),
];

/// The single plain `type` of a property schema, or `None` when it has none,
/// several, or uses composition or value keywords (then nothing is coerced).
fn plain_type(schema: &Value) -> Option<&str> {
    let object = schema.as_object()?;
    if ["$ref", "anyOf", "oneOf", "allOf", "not", "if", "enum", "const"].iter().any(|k| object.contains_key(*k)) {
        return None;
    }
    object.get("type")?.as_str()
}

/// The JSON type name of a value, as JSON Schema spells it.
fn type_of(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(n) if n.is_i64() || n.is_u64() => "integer",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// A string that is exactly a decimal number (`-12`, `3.5`; no exponent,
/// sign or spaces besides a leading `-`), as a JSON number.
fn exact_number(text: &str) -> Option<Value> {
    let digits = text.strip_prefix('-').unwrap_or(text);
    let (whole, frac) = digits.split_once('.').unwrap_or((digits, "0"));
    let digits_only = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !digits_only(whole) || !digits_only(frac) {
        return None;
    }
    match text.parse::<i64>() {
        Ok(n) if n.to_string() == text => Some(Value::from(n)),
        _ => {
            text.parse::<f64>().ok().filter(|f| f.is_finite()).and_then(serde_json::Number::from_f64).map(Value::Number)
        }
    }
}

/// `value` coerced to the property's plain `type`, with a note, when the slip is
/// unambiguous: a JSON string holding exactly an array or object, a string that
/// is exactly an integer, a decimal number or `true`/`false`, or a lone scalar
/// for an array whose `items` have that scalar's type. A value of the right
/// type is never touched, nor is a string-typed property, so a path or a
/// command is never rewritten.
fn coerce(field: &str, value: &Value, schema: &Value) -> Option<(Value, String)> {
    let want = plain_type(schema)?;
    let have = type_of(value);
    if have == want || (want == "number" && have == "integer") || have == "null" {
        return None;
    }
    let text = value.as_str();
    let repaired = match want {
        "array" | "object" => match text {
            // Anything that looks like JSON is parsed or left alone, never wrapped.
            Some(t) if t.trim_start().starts_with(['[', '{']) => {
                serde_json::from_str::<Value>(t).ok().filter(|v| type_of(v) == want)
            }
            _ if want == "array" && have != "object" => {
                let items = plain_type(&schema["items"])?;
                (items == have || (items == "number" && have == "integer")).then(|| Value::Array(vec![value.clone()]))
            }
            _ => None,
        },
        "integer" => text.and_then(|t| t.parse::<i64>().ok().filter(|n| n.to_string() == t)).map(Value::from),
        "number" => text.and_then(exact_number),
        "boolean" => match text {
            Some("true") => Some(Value::Bool(true)),
            Some("false") => Some(Value::Bool(false)),
            _ => None,
        },
        _ => None,
    }?;
    let note = match (have, want) {
        ("string", "array" | "object") => format!("`{field}` was a JSON string; parsed as an {want}"),
        (_, "array") => format!("`{field}` was a single value; wrapped in an array"),
        _ => format!("`{field}` was the string {value}; read as the {want} {repaired}"),
    };
    Some((repaired, note))
}

/// The repair pass (GRAFT-0204, after Command Code's tool-argument repair;
/// clean room, from its docs): `input` with unambiguous slips fixed and one
/// short note per repair, or `None` when nothing needed repair (the input is
/// used as sent, so a valid call is never changed). Only top-level properties
/// are looked at; aliases only for the built-in tools in [`ALIASES`].
pub(crate) fn repair(tool: &str, input: &Value, schema: &Value) -> Option<(Value, Vec<String>)> {
    let object = input.as_object()?;
    let properties = schema.get("properties")?.as_object()?;
    let mut out = object.clone();
    let mut notes = Vec::new();
    for canonical in properties.keys() {
        if out.contains_key(canonical) {
            continue;
        }
        let sent: Vec<&str> = ALIASES
            .iter()
            .filter(|(t, alias, c)| *t == tool && c == canonical && !properties.contains_key(*alias))
            .map(|(_, alias, _)| *alias)
            .filter(|alias| out.contains_key(*alias))
            .collect();
        if let [alias] = sent[..]
            && let Some(value) = out.remove(alias)
        {
            out.insert(canonical.clone(), value);
            notes.push(format!("`{alias}` renamed to `{canonical}`"));
        }
    }
    for (field, property) in properties {
        let Some(value) = out.get(field) else { continue };
        if let Some((value, note)) = coerce(field, value, property) {
            out.insert(field.clone(), value);
            notes.push(note);
        }
    }
    (!notes.is_empty()).then_some((Value::Object(out), notes))
}

/// What a tool receives: `input` without the optional nulls its schema rejects
/// (GRAFT-0044) and, with `argument_repair`, repaired (GRAFT-0204); the notes
/// name each repair. `None` when the call is used exactly as sent.
pub(crate) fn preflight(tool: &str, input: &Value, schema: &Value, repair_on: bool) -> Option<(Value, Vec<String>)> {
    let dropped = drop_rejected_nulls(input, schema);
    let base = dropped.as_ref().unwrap_or(input);
    match repair_on.then(|| repair(tool, base, schema)).flatten() {
        Some(repaired) => Some(repaired),
        None => dropped.map(|v| (v, Vec::new())),
    }
}

/// The note put before a repaired call's result (GRAFT-0204), so the model
/// sees what was changed and can send the canonical shape next time.
pub(crate) fn repair_note(notes: &[String]) -> String {
    format!("[Arguments repaired before the call: {}. Send them in this form next time.]\n", notes.join("; "))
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

    fn typed() -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {"type": "string"},
                "command": {"type": "string"},
                "limit": {"type": "integer"},
                "ratio": {"type": "number"},
                "background": {"type": "boolean"},
                "edits": {"type": "array", "items": {"type": "object"}},
                "names": {"type": "array", "items": {"type": "string"}},
                "untyped_list": {"type": "array"},
                "options": {"type": "object"},
                "mode": {"type": "string", "enum": ["a", "b"]},
                "either": {"type": ["integer", "string"]},
                "any": {"anyOf": [{"type": "integer"}, {"type": "string"}]}
            },
            "required": ["path"]
        })
    }

    #[test]
    fn repair_truth_table() {
        // GRAFT-0204, SPEC-0003 AC162: each slip that is repaired, and the
        // look-alikes that are left alone (the call then fails or is re-asked
        // as before).
        let s = typed();
        let repaired = |field: &str, sent: Value| {
            repair("custom", &json!({"path": "a", field: sent}), &s).map(|(v, _)| v[field].clone())
        };
        for (field, sent, want) in [
            ("limit", json!("5"), Some(json!(5))),
            ("limit", json!("-3"), Some(json!(-3))),
            ("ratio", json!("1.5"), Some(json!(1.5))),
            ("ratio", json!("2"), Some(json!(2))),
            ("background", json!("true"), Some(json!(true))),
            ("background", json!("false"), Some(json!(false))),
            ("edits", json!("[{\"old_string\": \"a\"}]"), Some(json!([{"old_string": "a"}]))),
            ("options", json!(" {\"x\": 1}"), Some(json!({"x": 1}))),
            ("names", json!("one"), Some(json!(["one"]))),
            // Left alone: not exact, not the declared type, or not a plain schema.
            ("limit", json!("5.0"), None),
            ("limit", json!("05"), None),
            ("limit", json!(" 5"), None),
            ("limit", json!("five"), None),
            ("limit", json!(5.5), None),
            ("ratio", json!("1e3"), None),
            ("ratio", json!("NaN"), None),
            ("ratio", json!(".5"), None),
            ("background", json!("True"), None),
            ("background", json!("yes"), None),
            ("background", json!(1), None),
            ("edits", json!("[not json"), None),
            ("edits", json!("{\"a\": 1}"), None),
            ("edits", json!({"old_string": "a"}), None),
            ("options", json!("[1]"), None),
            ("names", json!(5), None),
            ("names", json!("[oops"), None),
            ("untyped_list", json!("x"), None),
            ("mode", json!(5), None),
            ("either", json!(true), None),
            ("any", json!("5"), None),
            ("not_in_schema", json!("5"), None),
            // A string property is never changed, whatever it holds.
            ("command", json!(["ls", "-la"]), None),
            ("command", json!(5), None),
        ] {
            assert_eq!(repaired(field, sent.clone()), want, "{field}: {sent}");
        }
    }

    #[test]
    fn valid_calls_are_never_repaired() {
        // GRAFT-0204 hypothesis, SPEC-0003 AC162: valid input is used as sent.
        let s = typed();
        for input in [
            json!({"path": "a"}),
            json!({"path": "5", "command": "true", "limit": 5, "ratio": 2, "background": false}),
            json!({"path": "a", "ratio": 0.5, "edits": [], "names": ["x"], "options": {}, "mode": "a"}),
            json!({"path": "a", "either": "5", "any": "5", "extra": "1"}),
        ] {
            assert_eq!(repair("bash", &input, &s), None, "{input}");
            assert_eq!(repair("read", &input, &s), None, "{input}");
        }
        assert_eq!(repair("read", &json!("text"), &s), None);
        assert_eq!(repair("read", &json!({"path": "a"}), &json!({"type": "object"})), None);
    }

    #[test]
    fn aliases_are_renamed_only_when_unambiguous() {
        // GRAFT-0204, SPEC-0003 AC163.
        let read =
            json!({"properties": {"path": {"type": "string"}, "limit": {"type": "integer"}}, "required": ["path"]});
        let (input, notes) = repair("read", &json!({"file_path": "src/a.rs", "limit": "10"}), &read).unwrap();
        assert_eq!(input, json!({"path": "src/a.rs", "limit": 10}));
        assert_eq!(
            notes,
            vec!["`file_path` renamed to `path`", "`limit` was the string \"10\"; read as the integer 10"]
        );
        let bash = json!({"properties": {"command": {"type": "string"}}, "required": ["command"]});
        assert_eq!(repair("bash", &json!({"cmd": "ls"}), &bash).unwrap().0, json!({"command": "ls"}));
        // The canonical name was sent too: nothing is renamed or dropped.
        assert_eq!(repair("read", &json!({"path": "a", "file_path": "b"}), &read), None);
        // Two aliases of one name: ambiguous, left for the re-ask.
        assert_eq!(repair("read", &json!({"file_path": "a", "filePath": "b"}), &read), None);
        // Another tool's alias, or a tool that is not built in (MCP, custom).
        assert_eq!(repair("write", &json!({"cmd": "ls"}), &bash), None);
        assert_eq!(repair("mcp__fs__read", &json!({"file_path": "a"}), &read), None);
        // The schema has the alias as a real property: never renamed.
        let both = json!({"properties": {"path": {"type": "string"}, "file_path": {"type": "string"}}});
        assert_eq!(repair("read", &json!({"file_path": "a"}), &both), None);
        // The schema lacks the canonical name: nothing to rename to.
        assert_eq!(repair("read", &json!({"file_path": "a"}), &json!({"properties": {"x": {}}})), None);
    }

    #[test]
    fn preflight_drops_nulls_then_repairs_only_when_on() {
        // GRAFT-0044 + GRAFT-0204, SPEC-0003 AC162: off, only nulls are dropped.
        let read =
            json!({"properties": {"path": {"type": "string"}, "limit": {"type": "integer"}}, "required": ["path"]});
        let sent = json!({"file_path": "a", "limit": "3", "offset": null});
        assert_eq!(preflight("read", &sent, &read, false), None);
        let (input, notes) = preflight("read", &sent, &read, true).unwrap();
        assert_eq!(input, json!({"path": "a", "limit": 3, "offset": null}));
        assert_eq!(notes.len(), 2);
        let nulls = json!({"path": "a", "limit": null});
        assert_eq!(preflight("read", &nulls, &read, false), Some((json!({"path": "a"}), Vec::new())));
        assert_eq!(preflight("read", &nulls, &read, true), Some((json!({"path": "a"}), Vec::new())));
        assert!(
            repair_note(&notes).starts_with("[Arguments repaired before the call: `file_path` renamed to `path`; ")
        );
    }
}

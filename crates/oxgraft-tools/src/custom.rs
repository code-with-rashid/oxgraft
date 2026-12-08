//! Declarative shell-backed custom tools (GRAFT-0166, clean-room from Crush's
//! documented custom tools; SPEC-0005 AC14-AC17).
//!
//! The user (or a trusted workspace) declares a tool in config:
//!
//! ```toml
//! [[tools]]
//! name = "run_migrations"
//! description = "Apply database migrations"
//! command = "make migrate DB={db}"
//! [tools.params]
//! db = { type = "string", description = "Target database", enum = ["dev", "test"] }
//! ```
//!
//! The model sees an ordinary tool with a JSON schema. A call is validated
//! against that schema (types, enums, no unknown parameters), each value is
//! shell-quoted into the template, and the result runs exactly like a `bash`
//! call: same sandbox, timeout, output caps and secret stripping. The approval
//! action is `bash` on the expanded command, so rules, risk rails and the
//! sandbox auto-allow judge what will actually run.
//!
//! Why quoting rather than environment variables: the expanded command is the
//! approval resource. With environment variables the resource would read
//! `make migrate DB="$db"` and no rule or risk rail could see the value; with
//! quoting it is byte for byte what the shell runs. Quoting is only sound for a
//! placeholder in an unquoted position, so templates with a placeholder inside
//! quotes, backticks or next to a quote (under POSIX or PowerShell rules), or
//! after a here-document, are refused when the config loads.

use std::collections::{BTreeMap, BTreeSet};

use oxgraft_seams::{Action, EditFormat, Tool, ToolContext, ToolOutput, ToolSpec};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::bash::{Bash, DEFAULT_TIMEOUT_SECS, MAX_TIMEOUT_SECS, ShellKind, shell_kind};

/// Longest parameter value accepted (characters).
const MAX_VALUE_CHARS: usize = 4_096;

/// A tool as written in config.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ToolDef {
    pub name: String,
    pub description: String,
    /// Command template; `{param}` is replaced by the shell-quoted value.
    pub command: String,
    #[serde(default)]
    pub params: BTreeMap<String, ParamDef>,
    /// Timeout in seconds (default and maximum as for `bash`).
    pub timeout_secs: Option<u64>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ParamDef {
    #[serde(rename = "type", default)]
    pub kind: ParamType,
    #[serde(default)]
    pub description: String,
    /// Allowed values.
    #[serde(rename = "enum")]
    pub choices: Option<Vec<Value>>,
    /// Used when the model leaves the parameter out; without one it is required.
    pub default: Option<Value>,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ParamType {
    #[default]
    String,
    Integer,
    Number,
    Boolean,
}

impl ParamType {
    fn as_str(self) -> &'static str {
        match self {
            Self::String => "string",
            Self::Integer => "integer",
            Self::Number => "number",
            Self::Boolean => "boolean",
        }
    }

    fn accepts(self, v: &Value) -> bool {
        match self {
            Self::String => v.is_string(),
            Self::Integer => v.is_i64() || v.is_u64(),
            Self::Number => v.is_number(),
            Self::Boolean => v.is_boolean(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Segment {
    Text(String),
    Param(String),
}

/// A validated custom tool.
#[derive(Debug, Clone, PartialEq)]
pub struct CustomTool {
    def: ToolDef,
    template: Vec<Segment>,
}

/// Names a custom tool may not take: the built-in tools plus `skill` and
/// `diagnostics`, and the names core handles itself (`task`, `tool_search`,
/// `recall`, `remember`; C4 review fix: a custom tool with one of those was
/// sent twice, silently dropped, or treated as read-only).
pub fn reserved_names() -> Vec<String> {
    let mut names: Vec<String> = crate::builtin().iter().map(|t| t.action(&json!({})).tool).collect();
    names.extend(["skill", "diagnostics", "task", "tool_search", "recall", "remember"].map(String::from));
    names
}

/// The prefix of MCP tool names (`mcp__<server>__<tool>`). Core treats such
/// calls as MCP calls, so a custom tool may not use it.
const MCP_PREFIX: &str = "mcp__";

fn is_ident(s: &str) -> bool {
    let mut chars = s.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn valid_name(s: &str) -> bool {
    s.len() <= 64
        && s.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// Split a template into text and placeholders, refusing placeholders either
/// shell could read as anything but one quoted word. Which shell runs a tool is
/// only known at run time (on Windows it depends on whether `sh.exe` is found),
/// so the template must be sound under POSIX and PowerShell rules alike
/// (review fix 252).
fn parse_template(command: &str, params: &BTreeMap<String, ParamDef>) -> Result<Vec<Segment>, String> {
    let segments = parse_template_as(command, params, false)?;
    parse_template_as(command, params, true).map_err(|e| format!("under PowerShell: {e}"))?;
    Ok(segments)
}

/// [`parse_template`] under one shell's rules. POSIX: `\` escapes, `'…'`, `"…"`
/// and backticks quote, and a here-document (`<<`, not `<<<`) body is expanded,
/// so no placeholder may follow one. PowerShell: `` ` `` escapes, `\` is
/// literal, typographic quotes are quotes and `@"…"@`/`@'…'@` are here-strings.
fn parse_template_as(
    command: &str,
    params: &BTreeMap<String, ParamDef>,
    powershell: bool,
) -> Result<Vec<Segment>, String> {
    #[derive(PartialEq, Clone, Copy)]
    enum State {
        Plain,
        Single,
        Double,
        Backtick,
        HereString,
    }
    let single = |c: char| c == '\'' || (powershell && matches!(c, '\u{2018}' | '\u{2019}' | '\u{201a}' | '\u{201b}'));
    let double = |c: char| c == '"' || (powershell && matches!(c, '\u{201c}' | '\u{201d}' | '\u{201e}'));
    let escape = if powershell { '`' } else { '\\' };
    let mut here_doc = false;
    let chars: Vec<char> = command.chars().collect();
    let mut out = Vec::new();
    let mut text = String::new();
    let mut state = State::Plain;
    let mut i = 0;
    let quote = |c: Option<&char>| {
        matches!(
            c,
            Some(
                '\'' | '"'
                    | '`'
                    | '\u{2018}'
                    | '\u{2019}'
                    | '\u{201a}'
                    | '\u{201b}'
                    | '\u{201c}'
                    | '\u{201d}'
                    | '\u{201e}'
            )
        )
    };
    while i < chars.len() {
        let c = chars[i];
        // `{name}` at this position?
        if c == '{' && (i == 0 || chars[i - 1] != '$') {
            let close = chars[i + 1..].iter().position(|&c| c == '}').map(|p| i + 1 + p);
            if let Some(end) = close {
                let name: String = chars[i + 1..end].iter().collect();
                if is_ident(&name) {
                    let declared = params.contains_key(&name);
                    match state {
                        State::Plain if declared && here_doc => {
                            return Err(format!(
                                "placeholder {{{name}}} follows a here-document (`<<`), whose body can expand `$(…)` in the value; pass it as an argument instead"
                            ));
                        }
                        State::Plain if declared => {
                            let before = if i == 0 { None } else { chars.get(i - 1) };
                            let after = chars.get(end + 1);
                            if quote(before)
                                || quote(after)
                                || matches!(out.last(), Some(Segment::Param(_)) if text.is_empty())
                            {
                                return Err(format!(
                                    "placeholder {{{name}}} touches a quote or another placeholder; put it in its own unquoted place (it is quoted for you)"
                                ));
                            }
                            if !text.is_empty() {
                                out.push(Segment::Text(std::mem::take(&mut text)));
                            }
                            out.push(Segment::Param(name));
                            i = end + 1;
                            continue;
                        }
                        State::Plain => {
                            return Err(format!("placeholder {{{name}}} is not a declared parameter"));
                        }
                        _ if declared => {
                            return Err(format!(
                                "placeholder {{{name}}} is inside quotes or backticks; write it unquoted (values are quoted for you)"
                            ));
                        }
                        _ => {}
                    }
                }
            }
        }
        if matches!(state, State::Plain | State::Double) && c == escape {
            text.push(c);
            if let Some(&n) = chars.get(i + 1) {
                text.push(n);
                i += 1;
            }
            i += 1;
            continue;
        }
        let next = chars.get(i + 1).copied();
        match state {
            State::Plain if powershell && c == '@' && next.is_some_and(|n| n == '"' || n == '\'') => {
                state = State::HereString;
                text.push(c);
                text.extend(next);
                i += 2;
                continue;
            }
            State::Plain
                if !powershell
                    && c == '<'
                    && next == Some('<')
                    && chars.get(i + 2) != Some(&'<')
                    && (i == 0 || chars[i - 1] != '<') =>
            {
                here_doc = true;
            }
            State::Plain if single(c) => state = State::Single,
            State::Plain if double(c) => state = State::Double,
            State::Plain if !powershell && c == '`' => state = State::Backtick,
            State::Single if single(c) => state = State::Plain,
            State::Double if double(c) => state = State::Plain,
            State::Backtick if c == '`' => state = State::Plain,
            State::HereString if (c == '"' || c == '\'') && next == Some('@') => {
                state = State::Plain;
                text.push(c);
                text.push('@');
                i += 2;
                continue;
            }
            _ => {}
        }
        text.push(c);
        i += 1;
    }
    if !text.is_empty() {
        out.push(Segment::Text(text));
    }
    for name in params.keys() {
        if !out.iter().any(|s| *s == Segment::Param(name.clone())) {
            return Err(format!("parameter `{name}` is declared but `command` never uses {{{name}}}"));
        }
    }
    Ok(out)
}

fn check_def(def: &ToolDef) -> Result<Vec<Segment>, String> {
    if !valid_name(&def.name) || def.name.starts_with("mcp__") {
        return Err(
            "names are 1-64 letters, digits, `_` or `-`, start with a letter, and don't start with `mcp__`".into()
        );
    }
    if def.description.trim().is_empty() {
        return Err("`description` is empty".into());
    }
    if def.command.trim().is_empty() {
        return Err("`command` is empty".into());
    }
    if let Some(t) = def.timeout_secs
        && !(1..=MAX_TIMEOUT_SECS).contains(&t)
    {
        return Err(format!("`timeout_secs` must be 1 to {MAX_TIMEOUT_SECS}"));
    }
    for (name, p) in &def.params {
        if !is_ident(name) {
            return Err(format!("parameter name `{name}` must be letters, digits and `_`"));
        }
        if let Some(choices) = &p.choices {
            if choices.is_empty() {
                return Err(format!("parameter `{name}`: `enum` is empty"));
            }
            if let Some(bad) = choices.iter().find(|c| !p.kind.accepts(c)) {
                return Err(format!("parameter `{name}`: enum value {bad} is not a {}", p.kind.as_str()));
            }
        }
        if let Some(d) = &p.default {
            check_value(name, p, d).map_err(|e| format!("default: {e}"))?;
        }
    }
    parse_template(&def.command, &def.params)
}

/// Validate one value against its declaration.
fn check_value(name: &str, p: &ParamDef, v: &Value) -> Result<(), String> {
    if !p.kind.accepts(v) {
        return Err(format!("`{name}` must be a {}, got {v}", p.kind.as_str()));
    }
    if let Some(choices) = &p.choices {
        if !choices.contains(v) {
            let list: Vec<String> = choices.iter().map(Value::to_string).collect();
            return Err(format!("`{name}` must be one of {}, got {v}", list.join(", ")));
        }
        return Ok(());
    }
    if let Some(s) = v.as_str() {
        if s.chars().count() > MAX_VALUE_CHARS {
            return Err(format!("`{name}` is longer than {MAX_VALUE_CHARS} characters"));
        }
        if s.chars().any(char::is_control) {
            return Err(format!("`{name}` contains control characters (newlines, tabs, escapes)"));
        }
        // Quoting keeps a value one word; it can't stop that word being an
        // option. A value that should be an option belongs in an enum.
        if s.starts_with('-') {
            return Err(format!("`{name}` may not start with `-` (it would be read as an option)"));
        }
    }
    Ok(())
}

/// Characters that never need quoting in either shell. `=` (assignments),
/// `,` (PowerShell arrays), `~`, `@`, `%` and globs are left out on purpose.
fn bare(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '/' | ':' | '+' | '-'))
}

/// Quote `value` as one literal word for `kind`.
pub fn quote(kind: &ShellKind, value: &str) -> String {
    if bare(value) {
        return value.to_string();
    }
    match kind {
        ShellKind::Posix(_) => format!("'{}'", value.replace('\'', "'\\''")),
        ShellKind::PowerShell => {
            let mut out = String::from("'");
            for c in value.chars() {
                // PowerShell also closes single quotes on the typographic ones.
                if matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201a}' | '\u{201b}') {
                    out.push(c);
                }
                out.push(c);
            }
            out.push('\'');
            out
        }
    }
}

fn text_of(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

impl CustomTool {
    /// Validate a declaration (name, types, enums, defaults, template).
    pub fn new(def: ToolDef) -> Result<Self, String> {
        let template = check_def(&def).map_err(|e| format!("custom tool `{}`: {e}", def.name))?;
        Ok(Self { def, template })
    }

    pub fn name(&self) -> &str {
        &self.def.name
    }

    /// The command line a call would run in `kind`, or why the input is refused.
    pub fn expand_for(&self, kind: &ShellKind, input: &Value) -> Result<String, String> {
        let empty = Map::new();
        let object = match input {
            Value::Object(o) => o,
            Value::Null => &empty,
            _ => return Err("input must be a JSON object".into()),
        };
        if let Some(unknown) = object.keys().find(|k| !self.def.params.contains_key(*k)) {
            let known: Vec<&str> = self.def.params.keys().map(String::as_str).collect();
            return Err(format!(
                "unknown parameter `{unknown}`; {} accepts: {}",
                self.def.name,
                if known.is_empty() { "none".to_string() } else { known.join(", ") }
            ));
        }
        let mut values = BTreeMap::new();
        for (name, p) in &self.def.params {
            let v = match (object.get(name), &p.default) {
                (Some(v), _) => v,
                (None, Some(d)) => d,
                (None, None) => return Err(format!("missing required parameter `{name}`")),
            };
            check_value(name, p, v)?;
            values.insert(name.as_str(), quote(kind, &text_of(v)));
        }
        Ok(self
            .template
            .iter()
            .map(|s| match s {
                Segment::Text(t) => t.as_str(),
                Segment::Param(p) => values[p.as_str()].as_str(),
            })
            .collect())
    }
}

impl Tool for CustomTool {
    fn spec(&self, _: &dyn EditFormat) -> ToolSpec {
        let mut properties = Map::new();
        let mut required = Vec::new();
        for (name, p) in &self.def.params {
            let mut prop = json!({"type": p.kind.as_str()});
            if !p.description.is_empty() {
                prop["description"] = json!(p.description);
            }
            if let Some(c) = &p.choices {
                prop["enum"] = json!(c);
            }
            match &p.default {
                Some(d) => prop["default"] = d.clone(),
                None => required.push(name.clone()),
            }
            properties.insert(name.clone(), prop);
        }
        ToolSpec {
            name: self.def.name.clone(),
            description: format!(
                "{} (Configured shell tool; runs `{}` in the workspace and returns the exit code and output.)",
                self.def.description.trim(),
                self.def.command
            ),
            input_schema: json!({
                "type": "object",
                "properties": properties,
                "required": required,
                "additionalProperties": false
            }),
        }
    }

    /// `bash` on the expanded command, so every shell rule and risk rail sees
    /// what will run. Input that fails validation is named by the tool instead
    /// (nothing runs; `run` refuses it).
    fn action(&self, input: &Value) -> Action {
        match self.expand_for(&shell_kind(), input) {
            Ok(command) => Action { tool: "bash".into(), resource: command },
            Err(e) => Action { tool: self.def.name.clone(), resource: format!("(not run: {e})") },
        }
    }

    fn run(&self, input: &Value, ctx: &ToolContext<'_>) -> ToolOutput {
        let command = match self.expand_for(&shell_kind(), input) {
            Ok(c) => c,
            Err(e) => return ToolOutput::error(format!("{e}. Nothing was run.")),
        };
        let timeout = self.def.timeout_secs.unwrap_or(DEFAULT_TIMEOUT_SECS);
        Bash.run_with(&json!({"command": command, "timeout_secs": timeout}), ctx, false)
    }
}

/// Validate declarations in order (user config first, then a trusted
/// workspace's), refusing bad ones, built-in names and repeated names with a
/// warning each. `reserved` is normally [`reserved_names`].
pub fn compile(defs: Vec<(String, ToolDef)>, reserved: &[String]) -> (Vec<CustomTool>, Vec<String>) {
    let mut tools: Vec<CustomTool> = Vec::new();
    let mut warnings = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for (source, def) in defs {
        let name = def.name.clone();
        if reserved.iter().any(|r| r.eq_ignore_ascii_case(&name)) {
            warnings.push(format!("ignoring custom tool `{name}` in {source}: a built-in tool has that name"));
            continue;
        }
        if name.to_ascii_lowercase().starts_with(MCP_PREFIX) {
            warnings.push(format!("ignoring custom tool `{name}` in {source}: `{MCP_PREFIX}` names are for MCP tools"));
            continue;
        }
        if !seen.insert(name.to_ascii_lowercase()) {
            warnings.push(format!("ignoring custom tool `{name}` in {source}: another custom tool has that name"));
            continue;
        }
        match CustomTool::new(def) {
            Ok(t) => tools.push(t),
            Err(e) => warnings.push(format!("ignoring {e} (in {source})")),
        }
    }
    (tools, warnings)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use crate::testing::Fixture;

    fn def(toml_text: &str) -> ToolDef {
        toml::from_str(toml_text).unwrap()
    }

    fn migrations() -> CustomTool {
        CustomTool::new(def(r#"
            name = "run_migrations"
            description = "Apply migrations"
            command = "make migrate DB={db} STEPS={steps}"
            [params]
            db = { type = "string", description = "Database", enum = ["dev", "test"] }
            steps = { type = "integer", default = 1 }
        "#))
        .unwrap()
    }

    fn sh() -> ShellKind {
        ShellKind::Posix("sh".into())
    }

    // GRAFT-0166 / SPEC-0005 AC14: the schema the model sees.
    #[test]
    fn spec_is_a_strict_json_schema() {
        let spec = migrations().spec(&oxgraft_strategies::edit::SearchReplace);
        assert_eq!(spec.name, "run_migrations");
        let s = &spec.input_schema;
        assert_eq!(s["additionalProperties"], false);
        assert_eq!(s["required"], json!(["db"]));
        assert_eq!(s["properties"]["db"]["enum"], json!(["dev", "test"]));
        assert_eq!(s["properties"]["steps"]["default"], 1);
        assert!(spec.description.contains("make migrate DB={db}"));
    }

    // SPEC-0005 AC15: validation against the declared schema.
    #[test]
    fn input_is_validated_against_the_declaration() {
        let t = migrations();
        assert_eq!(t.expand_for(&sh(), &json!({"db": "dev"})).unwrap(), "make migrate DB=dev STEPS=1");
        assert_eq!(t.expand_for(&sh(), &json!({"db": "test", "steps": 3})).unwrap(), "make migrate DB=test STEPS=3");
        let err = |input: Value| t.expand_for(&sh(), &input).unwrap_err();
        assert!(err(json!({"db": "prod"})).contains("must be one of"), "enum");
        assert!(err(json!({})).contains("missing required parameter `db`"));
        assert!(err(json!({"db": "dev", "force": true})).contains("unknown parameter `force`"));
        assert!(err(json!({"db": "dev", "steps": "3"})).contains("must be a integer"));
        assert!(err(json!({"db": "dev", "steps": 1.5})).contains("must be a integer"));
        assert!(err(json!("dev")).contains("JSON object"));
    }

    // SPEC-0005 AC15: values are quoted so they are data, never code.
    #[test]
    fn values_are_quoted_and_cannot_inject() {
        let t = CustomTool::new(def(r#"
            name = "greet"
            description = "Say hello"
            command = "echo hello {who}"
            [params]
            who = { type = "string" }
        "#))
        .unwrap();
        let x = |v: &str| t.expand_for(&sh(), &json!({"who": v}));
        assert_eq!(x("world").unwrap(), "echo hello world");
        assert_eq!(x("a b").unwrap(), "echo hello 'a b'");
        assert_eq!(x("$(touch pwned); `id`").unwrap(), "echo hello '$(touch pwned); `id`'");
        assert_eq!(x("it's").unwrap(), "echo hello 'it'\\''s'");
        assert_eq!(x("PATH=/tmp").unwrap(), "echo hello 'PATH=/tmp'");
        assert_eq!(x("").unwrap(), "echo hello ''");
        assert!(x("--force").unwrap_err().contains("may not start with `-`"));
        assert!(x("a\nrm -rf ~").unwrap_err().contains("control characters"));
        assert!(x(&"a".repeat(MAX_VALUE_CHARS + 1)).unwrap_err().contains("longer than"));
        assert_eq!(quote(&ShellKind::PowerShell, "it's $(x)"), "'it''s $(x)'");
        assert_eq!(quote(&ShellKind::PowerShell, "a\u{2019}b"), "'a\u{2019}\u{2019}b'");
        assert_eq!(quote(&ShellKind::PowerShell, "a,b"), "'a,b'");
    }

    // The quoted value really reaches the command as one literal argument.
    #[cfg(unix)]
    #[test]
    fn a_hostile_value_runs_as_data() {
        let f = Fixture::new("custom-run");
        let t = CustomTool::new(def(r#"
            name = "show"
            description = "Print a value"
            command = "printf '%s|' {v}"
            [params]
            v = { type = "string" }
        "#))
        .unwrap();
        let out = f.run(&t, json!({"v": "x; touch pwned $(touch pwned2)"}));
        assert!(!out.is_error, "{}", out.content);
        assert!(out.content.contains("exit code: 0"), "{}", out.content);
        assert!(out.content.contains("x; touch pwned $(touch pwned2)|"), "{}", out.content);
        assert!(!f.dir.join("pwned").exists() && !f.dir.join("pwned2").exists());
        let refused = f.run(&t, json!({"v": "a", "w": "b"}));
        assert!(refused.is_error && refused.content.contains("Nothing was run"), "{}", refused.content);
    }

    // SPEC-0005 AC19: bash semantics, including the declared timeout (killed,
    // not moved to the background) and the secret-free environment.
    #[cfg(unix)]
    #[test]
    fn runs_with_bash_timeout_and_environment() {
        let f = Fixture::new("custom-timeout");
        let t = CustomTool::new(def(r#"
            name = "wait"
            description = "Sleep"
            command = "sleep {n}"
            timeout_secs = 1
            [params]
            n = { type = "integer" }
        "#))
        .unwrap();
        let out = f.run(&t, json!({"n": 5}));
        assert!(out.is_error && out.content.contains("timed out after 1s"), "{}", out.content);
        let env = CustomTool::new(def(r#"
            name = "env"
            description = "Show the environment"
            command = "echo ox=$OXGRAFT pager=$PAGER"
        "#))
        .unwrap();
        let out = f.run(&env, json!({}));
        assert!(out.content.contains("ox=1 pager=cat"), "{}", out.content);
    }

    // SPEC-0005 AC16: the approval action is the expanded `bash` command.
    #[test]
    fn action_is_bash_on_the_expanded_command() {
        let t = migrations();
        let a = t.action(&json!({"db": "dev"}));
        assert_eq!(a.tool, "bash");
        assert!(a.resource.starts_with("make migrate DB=dev"), "{}", a.resource);
        let bad = t.action(&json!({"db": "prod"}));
        assert_eq!(bad.tool, "run_migrations");
        assert!(bad.resource.starts_with("(not run:"), "{}", bad.resource);
    }

    // Risk rails and deny rules see the expanded command, not the template.
    #[test]
    fn risk_rails_see_the_expanded_command() {
        use oxgraft_seams::{ApprovalPolicy, Decision};
        use oxgraft_strategies::approval::{OrderedRules, Rule};
        let t = CustomTool::new(def(r#"
            name = "clean"
            description = "Remove a path"
            command = "rm -rf {path}"
            [params]
            path = { type = "string" }
        "#))
        .unwrap();
        let policy = OrderedRules::with_extra(vec![
            Rule::new("bash", "rm -rf *", Decision::Allow),
            Rule::new("bash", "rm -rf src*", Decision::Deny),
            Rule::new("bash", "git checkout main", Decision::Allow),
        ]);
        assert_eq!(policy.decide(&t.action(&json!({"path": "src"}))), Decision::Deny);
        // An allow rule can't wave a forced recursive delete through.
        assert_eq!(policy.decide(&t.action(&json!({"path": "build"}))), Decision::Ask);
        let checkout = CustomTool::new(def(r#"
            name = "checkout"
            description = "Switch branch"
            command = "git checkout {branch}"
            [params]
            branch = { type = "string" }
        "#))
        .unwrap();
        assert_eq!(policy.decide(&checkout.action(&json!({"branch": "main"}))), Decision::Allow);
        assert_eq!(policy.decide(&checkout.action(&json!({"branch": "dev"}))), Decision::Ask);
        // `rm -rf /` is a risk rail: asked every time, never auto-allowed.
        let root = t.action(&json!({"path": "/"}));
        assert_eq!(root.resource, "rm -rf /");
        assert!(policy.needs_fresh_yes(&root).is_some(), "risk rail must apply");
    }

    // Declarations that could not be expanded safely are refused at load.
    #[test]
    fn unsafe_or_broken_declarations_are_refused() {
        let bad = |extra: &str, command: &str| {
            let text = format!(
                "name = \"t\"\ndescription = \"d\"\ncommand = '''{command}'''\n{extra}\n[params]\nx = {{ type = \"string\" }}\n"
            );
            CustomTool::new(def(&text)).unwrap_err()
        };
        assert!(bad("", "echo \"{x}\"").contains("inside quotes"));
        assert!(bad("", "echo '{x}'").contains("inside quotes"));
        assert!(bad("", "echo `{x}`").contains("inside quotes"));
        assert!(bad("", "echo a'b'{x}").contains("touches a quote"));
        assert!(bad("", "echo {x}{x}").contains("touches"));
        assert!(bad("", "echo {y} {x}").contains("not a declared parameter"));
        assert!(bad("", "echo hi").contains("never uses {x}"));
        assert!(bad("timeout_secs = 0", "echo {x}").contains("timeout_secs"));
        let named = |name: &str| {
            CustomTool::new(def(&format!("name = \"{name}\"\ndescription = \"d\"\ncommand = \"true\""))).unwrap_err()
        };
        assert!(named("mcp__x__y").contains("names are"));
        assert!(named("has space").contains("names are"));
        let typed = CustomTool::new(def(
            "name = \"t\"\ndescription = \"d\"\ncommand = \"echo {n}\"\n[params]\nn = { type = \"integer\", enum = [1, \"two\"] }\n",
        ))
        .unwrap_err();
        assert!(typed.contains("is not a integer"), "{typed}");
        assert!(
            toml::from_str::<ToolDef>("name = \"t\"\ndescription = \"d\"\ncommand = \"x\"\nskip_permission = true\n")
                .is_err()
        );
        // Literal braces that aren't parameters stay as they are.
        let ok = CustomTool::new(def(
            "name = \"t\"\ndescription = \"d\"\ncommand = '''find . -name {x} -exec echo {} \\; ; echo ${HOME} '{a,b}' '''\n[params]\nx = { type = \"string\" }\n",
        ))
        .unwrap();
        assert_eq!(
            ok.expand_for(&sh(), &json!({"x": "*.rs"})).unwrap(),
            "find . -name '*.rs' -exec echo {} \\; ; echo ${HOME} '{a,b}' "
        );
    }

    // Review fix 252, SPEC-0005 AC40: a template must be sound under both POSIX and
    // PowerShell rules, and a placeholder can't follow a here-document.
    #[test]
    fn templates_unsafe_in_powershell_or_in_here_documents_are_refused() {
        let check = |command: &str| {
            let text = format!(
                "name = \"t\"\ndescription = \"d\"\ncommand = '''{command}'''\n[params]\nx = {{ type = \"string\" }}\n"
            );
            CustomTool::new(def(&text))
        };
        for (command, why) in [
            // `\` is literal in PowerShell: `{x}` lands inside an expandable string.
            ("echo \\\" {x} \\\"", "PowerShell"),
            ("echo \\' {x} \\'", "PowerShell"),
            // Typographic quotes are quotes to PowerShell.
            ("echo \u{201c} {x} \u{201d}", "PowerShell"),
            ("echo \u{2018} {x} \u{2019}", "PowerShell"),
            // A here-string.
            ("echo @\"\nfoo \" {x} \"\n\"@", "PowerShell"),
            ("echo @'\n{x}\n'@", "inside quotes"),
            ("echo @'\n' {x} '\n'@", "PowerShell"),
            // An unquoted here-document body expands `$(…)` in the value.
            ("cat <<EOF\n{x}\nEOF", "here-document"),
            ("cat <<-EOF\n\t{x}\nEOF", "here-document"),
            ("cat <<'EOF'\n{x}\nEOF", "here-document"),
            ("cat<<EOF\n{x}\nEOF", "here-document"),
        ] {
            let err = check(command).unwrap_err();
            assert!(err.contains(why), "{command:?}: {err}");
        }
        // Here-strings and POSIX-only constructs that are sound in both still load.
        for command in ["cat <<< {x}", "grep -n {x} src", "echo `date` {x}", "echo \"a\" {x} 'b'", "Write-Output {x}"] {
            check(command).unwrap_or_else(|e| panic!("{command:?}: {e}"));
        }
        // What a hostile value becomes in PowerShell stays one literal word.
        let ok = check("echo {x}").unwrap();
        assert_eq!(ok.expand_for(&ShellKind::PowerShell, &json!({"x": "$(calc)"})).unwrap(), "echo '$(calc)'");
    }

    // SPEC-0005 AC17: built-in names and repeats are refused with a warning.
    #[test]
    fn clashes_are_refused_with_warnings() {
        let mk = |name: &str| ToolDef {
            name: name.into(),
            description: "d".into(),
            command: "true".into(),
            params: BTreeMap::new(),
            timeout_secs: None,
        };
        let reserved = reserved_names();
        assert!(["bash", "task", "tool_search"].iter().all(|n| reserved.iter().any(|r| r == n)));
        let (tools, warnings) = compile(
            vec![
                ("user".into(), mk("bash")),
                ("user".into(), mk("deploy")),
                ("ws".into(), mk("Deploy")),
                ("ws".into(), mk("bad name")),
                ("ws".into(), mk("lint")),
            ],
            &reserved,
        );
        let names: Vec<&str> = tools.iter().map(CustomTool::name).collect();
        assert_eq!(names, ["deploy", "lint"]);
        assert_eq!(warnings.len(), 3, "{warnings:?}");
        assert!(warnings[0].contains("`bash`") && warnings[0].contains("built-in"));
        assert!(warnings[1].contains("`Deploy` in ws") && warnings[1].contains("another custom tool"));
        assert!(warnings[2].contains("bad name"));
    }

    // SPEC-0005 AC46 (C4 review fix): names core handles itself, the LSP tool's
    // name and the MCP prefix are refused with a warning.
    #[test]
    fn core_handled_names_are_refused() {
        let mk = |name: &str| ToolDef {
            name: name.into(),
            description: "d".into(),
            command: "true".into(),
            params: BTreeMap::new(),
            timeout_secs: None,
        };
        let names = ["recall", "remember", "diagnostics", "Recall", "tool_search", "mcp__gh__x", "MCP__a", "skill"];
        let (tools, warnings) =
            compile(names.iter().map(|n| ("ws".to_string(), mk(n))).collect(), &reserved_names());
        assert!(tools.is_empty(), "{:?}", tools.iter().map(CustomTool::name).collect::<Vec<_>>());
        assert_eq!(warnings.len(), names.len(), "{warnings:?}");
        assert!(warnings[5].contains("MCP tools"), "{warnings:?}");
    }
}

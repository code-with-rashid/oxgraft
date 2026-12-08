//! Deferred tool schemas (GRAFT-0167, after Hermes Agent's Tool Search and
//! VT Code's `search_tools`): MCP tool schemas stay out of requests until the
//! model finds them with `tool_search`, which cuts the tool-list tokens of
//! large MCP catalogs. Built-in tools are never deferred: Hermes measured a
//! regression when an interactive tool (`clarify`) was deferred, and VT Code
//! un-deferred its search tools after shell-out blowups.

use std::collections::HashSet;

use oxgraft_seams::{Block, Message, ToolSpec};
use serde_json::{Value, json};

/// The search tool's name.
pub const TOOL_SEARCH: &str = "tool_search";

/// Tools whose schema is deferred when deferral is on.
pub fn is_deferred(name: &str) -> bool {
    name.starts_with("mcp__")
}

/// Deferred tools the history has already called: they stay visible, so the
/// model can see the schema of a call it made in an earlier user turn.
pub fn used_in(messages: &[Message]) -> HashSet<String> {
    messages
        .iter()
        .flat_map(|m| &m.content)
        .filter_map(|b| match b {
            Block::ToolUse { name, .. } if is_deferred(name) => Some(name.clone()),
            _ => None,
        })
        .collect()
}

/// What to send: every tool except deferred ones not yet found or used, plus
/// `tool_search` while anything is still deferred.
pub fn visible(all: &[ToolSpec], found: &HashSet<String>) -> Vec<ToolSpec> {
    let hidden = all.iter().filter(|s| is_deferred(&s.name) && !found.contains(&s.name)).count();
    let mut out: Vec<ToolSpec> =
        all.iter().filter(|s| !is_deferred(&s.name) || found.contains(&s.name)).cloned().collect();
    if hidden > 0 {
        out.push(search_spec(hidden));
    }
    out
}

/// The `tool_search` tool, mentioning how many tools it can find.
pub fn search_spec(hidden: usize) -> ToolSpec {
    ToolSpec {
        name: TOOL_SEARCH.into(),
        description: format!(
            "Find more tools. {hidden} MCP tool(s) are available but not listed, to save context. Search \
             them by name or by what you need (e.g. \"github issue\", \"query database\"); the matches \
             become callable from your next step. Use it before saying a capability is missing."
        ),
        input_schema: json!({
            "type": "object",
            "properties": {"query": {"type": "string", "description": "Words to match against tool names and descriptions"}},
            "required": ["query"]
        }),
    }
}

/// Run `tool_search`: score deferred tools by matched query words, record the
/// best (up to 5) in `found`, and describe them.
pub fn search(all: &[ToolSpec], input: &Value, found: &mut HashSet<String>) -> String {
    let query = input.get("query").and_then(Value::as_str).unwrap_or("").to_lowercase();
    let words: Vec<&str> = query.split(|c: char| !c.is_alphanumeric()).filter(|w| w.len() > 1).collect();
    let mut scored: Vec<(usize, &ToolSpec)> = all
        .iter()
        .filter(|s| is_deferred(&s.name))
        .map(|s| {
            let hay = format!("{} {}", s.name, s.description).to_lowercase();
            (words.iter().filter(|w| hay.contains(**w)).count(), s)
        })
        .filter(|(score, _)| *score > 0)
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.name.cmp(&b.1.name)));
    if scored.is_empty() {
        let names: Vec<&str> = all.iter().filter(|s| is_deferred(&s.name)).map(|s| s.name.as_str()).take(100).collect();
        return format!(
            "No tool matched {query:?}. Deferred tools: {}. Search again with words from a name.",
            if names.is_empty() { "none".to_string() } else { names.join(", ") }
        );
    }
    let mut out = String::from("These tools are now available; call them directly:\n");
    for (_, spec) in scored.into_iter().take(5) {
        found.insert(spec.name.clone());
        let description: String = spec.description.chars().take(300).collect();
        out.push_str(&format!("\n- {}: {}\n  input schema: {}", spec.name, description.trim(), spec.input_schema));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(name: &str, description: &str) -> ToolSpec {
        ToolSpec { name: name.into(), description: description.into(), input_schema: json!({"type": "object"}) }
    }

    fn names(specs: &[ToolSpec]) -> Vec<&str> {
        specs.iter().map(|s| s.name.as_str()).collect()
    }

    // GRAFT-0167, SPEC-0005 AC20: built-ins stay; MCP tools hide behind tool_search until found.
    #[test]
    fn mcp_tools_are_hidden_until_found() {
        let all = vec![
            spec("read", "Read a file"),
            spec("mcp__gh__create_issue", "Create a GitHub issue"),
            spec("mcp__db__query", "Run a SQL query"),
        ];
        let mut found = HashSet::new();
        assert_eq!(names(&visible(&all, &found)), ["read", "tool_search"]);
        let text = search(&all, &json!({"query": "github issue"}), &mut found);
        assert!(text.contains("mcp__gh__create_issue") && !text.contains("mcp__db__query"), "{text}");
        assert_eq!(names(&visible(&all, &found)), ["read", "mcp__gh__create_issue", "tool_search"]);
        search(&all, &json!({"query": "sql"}), &mut found);
        assert_eq!(names(&visible(&all, &found)), ["read", "mcp__gh__create_issue", "mcp__db__query"]);
        let none = search(&all, &json!({"query": "weather"}), &mut HashSet::new());
        assert!(none.contains("No tool matched") && none.contains("mcp__db__query"), "{none}");
    }

    #[test]
    fn tools_used_in_history_stay_visible() {
        let messages = vec![Message::assistant(vec![
            Block::ToolUse { id: "1".into(), name: "mcp__db__query".into(), input: json!({}) },
            Block::ToolUse { id: "2".into(), name: "read".into(), input: json!({}) },
        ])];
        assert_eq!(used_in(&messages), HashSet::from(["mcp__db__query".to_string()]));
        assert!(visible(&[spec("read", "")], &HashSet::new()).iter().all(|s| s.name != TOOL_SEARCH));
    }
}

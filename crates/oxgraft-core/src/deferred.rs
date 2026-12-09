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

/// Why a `tool_search` call fails in a session that sends its MCP catalog
/// whole (GRAFT-0203 review fix C7): clearer than "unknown tool".
pub const NOT_NEEDED: &str =
    "`tool_search` is not needed in this session: every MCP tool is already listed; call the tool directly";

/// Whether the history has a `tool_search` call: such a session was deferring
/// (GRAFT-0203 review fix C7, for sessions saved before `mcp_tools_eager`).
pub fn searched_in(messages: &[Message]) -> bool {
    messages.iter().flat_map(|m| &m.content).any(|b| matches!(b, Block::ToolUse { name, .. } if name == TOOL_SEARCH))
}

/// At most this many deferred tools are sent eagerly (GRAFT-0203, after Deep
/// Agents' Talon, whose traces showed deferring catalogs of up to 10 tools was
/// a net loss).
pub const EAGER_MAX_TOOLS: usize = 10;

/// Default for `defer_mcp_tools_eager_bytes` (GRAFT-0203): a deferred catalog
/// whose schemas serialize to at most this many bytes (about 2,000 tokens) is
/// sent whole. A `tool_search` step re-sends the whole context and adds its own
/// schema, so hiding less than this costs more than it saves.
pub const EAGER_MAX_BYTES: u64 = 8 * 1024;

/// Whether to send every deferred tool eagerly, decided from the catalog
/// (GRAFT-0203): `None` while there is nothing to defer (decide later);
/// otherwise eager when at most [`EAGER_MAX_TOOLS`] tools whose serialized
/// schemas total at most `max_bytes`. `max_bytes == 0` always defers.
pub fn eager(all: &[ToolSpec], max_bytes: u64) -> Option<bool> {
    let deferred: Vec<&ToolSpec> = all.iter().filter(|s| is_deferred(&s.name)).collect();
    if deferred.is_empty() {
        return None;
    }
    // Checked on every request of an eager session (review fix C6): a large
    // catalog is answered without serializing it.
    if deferred.len() > EAGER_MAX_TOOLS {
        return Some(false);
    }
    let bytes: u64 = deferred
        .iter()
        .map(|s| serde_json::to_string(s).map_or(u64::MAX, |j| j.len() as u64))
        .fold(0, u64::saturating_add);
    Some(max_bytes > 0 && deferred.len() <= EAGER_MAX_TOOLS && bytes <= max_bytes)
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

    // GRAFT-0203, SPEC-0005 AC62, AC64: a small catalog is sent eagerly; one
    // over the count or byte limit is deferred; 0 always defers; with no MCP
    // tool there is nothing to decide yet.
    #[test]
    fn small_catalogs_are_eager() {
        let mcp = |n: usize, description: &str| -> Vec<ToolSpec> {
            (0..n).map(|i| spec(&format!("mcp__s__t{i}"), description)).collect()
        };
        assert_eq!(eager(&[spec("read", "Read a file")], EAGER_MAX_BYTES), None);
        assert_eq!(eager(&mcp(2, "small"), EAGER_MAX_BYTES), Some(true));
        assert_eq!(eager(&mcp(EAGER_MAX_TOOLS, "small"), EAGER_MAX_BYTES), Some(true));
        assert_eq!(eager(&mcp(EAGER_MAX_TOOLS + 1, "small"), EAGER_MAX_BYTES), Some(false), "count cap");
        let big = "x".repeat(EAGER_MAX_BYTES as usize);
        assert_eq!(eager(&mcp(1, &big), EAGER_MAX_BYTES), Some(false), "byte limit");
        let exact = serde_json::to_string(&spec("mcp__s__t0", "small")).unwrap().len() as u64;
        assert_eq!(eager(&mcp(1, "small"), exact), Some(true), "at the limit");
        assert_eq!(eager(&mcp(1, "small"), exact - 1), Some(false));
        assert_eq!(eager(&mcp(1, "small"), 0), Some(false), "0 always defers");
    }

    #[test]
    fn tools_used_in_history_stay_visible() {
        let messages = vec![Message::assistant(vec![
            Block::ToolUse { id: "1".into(), name: "mcp__db__query".into(), input: json!({}) },
            Block::ToolUse { id: "2".into(), name: "read".into(), input: json!({}) },
        ])];
        assert_eq!(used_in(&messages), HashSet::from(["mcp__db__query".to_string()]));
        // SPEC-0005 AC69: a `tool_search` call in the history is found.
        assert!(!searched_in(&messages));
        let searched = vec![Message::assistant(vec![Block::ToolUse {
            id: "3".into(),
            name: TOOL_SEARCH.into(),
            input: json!({"query": "db"}),
        }])];
        assert!(searched_in(&searched));
        assert!(visible(&[spec("read", "")], &HashSet::new()).iter().all(|s| s.name != TOOL_SEARCH));
    }
}

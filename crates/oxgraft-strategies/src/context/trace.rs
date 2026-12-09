//! Compaction without a model call (GRAFT-0159, after Forge Code; ADR 0012).
//!
//! The oldest span of the history is replaced by a trace rendered from a fixed
//! template: what the user and the assistant wrote, the commands run, todo
//! changes and other tool calls in order, then the last operation on each file.
//! Tool outputs are not in the trace, so facts seen only in them are lost; the
//! trace says so and tells the model to re-read or re-run.

use std::collections::HashMap;

use oxgraft_seams::{
    Block, ContextItem, ContextStrategy, Message, ModelFreeCompaction, Origin, Provenance, Role, Seam, Strategy,
    StrategyInfo,
};

use super::PinnedThenInOrder;

/// The last this-many messages are never traced.
pub const RETAIN_MESSAGES: usize = 6;
/// `trace_compaction` traces about this share of the history (percent of
/// estimated tokens), from the oldest message on.
pub const EVICT_PERCENT: usize = 20;
/// Tool inputs shown for calls that are neither file operations nor commands
/// are cut to this many characters.
const MAX_INPUT_CHARS: usize = 160;
/// What the user and the assistant wrote is cut to this many characters per
/// message, so a trace is always smaller than the span it replaces (review
/// fix, SPEC-0006 AC320).
pub const MAX_TEXT_CHARS: usize = 2_000;
/// The earlier work carried from a previous compaction keeps at most this many
/// characters (its newest steps), so repeated compaction stays bounded (review
/// fix, SPEC-0006 AC324).
pub const MAX_CARRIED_CHARS: usize = 8_000;

/// Compact by tracing the oldest ~20% of the history, with no model call.
#[derive(Debug, Clone, Copy, Default)]
pub struct TraceCompaction;

static TRACE: StrategyInfo = StrategyInfo {
    id: "trace_compaction",
    seam: Seam::Context,
    summary: "Compact without a model call: the oldest ~20% of the history becomes a trace of text, files, \
              commands and todos.",
    provenance: Provenance {
        origin: Origin::CleanRoom,
        harness: Some("forgecode"),
        license: Some("Apache-2.0"),
        graft: Some("GRAFT-0159"),
        notes: "Re-implemented from Forge Code's documented behaviour at v2.14.0 (eviction window of 20% of tokens, \
                6-message retention, last operation per file); no source read. Forge's carry-over of the last \
                reasoning block is not grafted: history is append-only and kept messages keep their own blocks.",
    },
};

impl Strategy for TraceCompaction {
    fn info(&self) -> &StrategyInfo {
        &TRACE
    }
}

impl ContextStrategy for TraceCompaction {
    fn select(&self, items: &[ContextItem], budget: usize) -> Vec<String> {
        PinnedThenInOrder.select(items, budget)
    }

    fn compact_without_model(&self, messages: &[Message]) -> Option<ModelFreeCompaction> {
        trace(messages, EVICT_PERCENT)
    }

    fn prefers_model_free_compaction(&self) -> bool {
        true
    }
}

/// Compact with the model's summary as before; if that fails, trace every
/// message but the last few instead of keeping the full history.
#[derive(Debug, Clone, Copy, Default)]
pub struct SummaryWithTraceFallback;

static FALLBACK: StrategyInfo = StrategyInfo {
    id: "summary_with_trace_fallback",
    seam: Seam::Context,
    summary: "Model summary at compaction; when it fails, a trace of all but the last few messages, with no \
              model call.",
    provenance: Provenance {
        origin: Origin::CleanRoom,
        harness: Some("forgecode"),
        license: Some("Apache-2.0"),
        graft: Some("GRAFT-0159"),
        notes: "Forge Code's template trace (re-implemented from behaviour, no source read) used as the fallback \
                when the summary call errors or the reply is cut off, empty or a tool call.",
    },
};

impl Strategy for SummaryWithTraceFallback {
    fn info(&self) -> &StrategyInfo {
        &FALLBACK
    }
}

impl ContextStrategy for SummaryWithTraceFallback {
    fn select(&self, items: &[ContextItem], budget: usize) -> Vec<String> {
        PinnedThenInOrder.select(items, budget)
    }

    fn compact_without_model(&self, messages: &[Message]) -> Option<ModelFreeCompaction> {
        trace(messages, 100)
    }
}

/// Trace the oldest `percent` of `messages` (estimated tokens), never the last
/// [`RETAIN_MESSAGES`], and end the span just before an assistant message so a
/// tool call and its result stay on the same side. `None` if nothing can go.
pub fn trace(messages: &[Message], percent: usize) -> Option<ModelFreeCompaction> {
    let keep_from = cut(messages, percent)?;
    Some(ModelFreeCompaction { summary: render(&messages[..keep_from]), keep_from })
}

fn tokens(message: &Message) -> usize {
    message
        .content
        .iter()
        .map(|b| match b {
            Block::Text { text } => text.len(),
            Block::ToolUse { name, input, .. } => name.len() + input.to_string().len(),
            Block::ToolResult { content, images, .. } => content.len() + images.len() * 6_400,
            // About 1,600 tokens per image (GRAFT-0177), counted as 4 bytes each.
            Block::Image { .. } => 6_400,
            Block::Opaque { raw, .. } => raw.to_string().len(),
        })
        .sum::<usize>()
        .div_ceil(4)
}

fn cut(messages: &[Message], percent: usize) -> Option<usize> {
    let last = messages.len().checked_sub(RETAIN_MESSAGES)?;
    let total: usize = messages.iter().map(tokens).sum();
    let target = (total * percent).div_ceil(100);
    let mut evicted = 0;
    let mut best = None;
    for k in 1..=last {
        evicted += tokens(&messages[k - 1]);
        if messages[k].role == Role::Assistant {
            best = Some(k);
            if evicted >= target {
                break;
            }
        }
    }
    best
}

fn one_line(text: &str, max: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match flat.char_indices().nth(max) {
        Some((at, _)) => format!("{}…", &flat[..at]),
        None => flat,
    }
}

/// `text` cut to `max` characters (on a character boundary), marked as cut.
fn cut_text(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((at, _)) => format!("{}…[cut]", &text[..at]),
        None => text.to_string(),
    }
}

fn str_field<'a>(input: &'a serde_json::Value, key: &str) -> &'a str {
    input.get(key).and_then(serde_json::Value::as_str).unwrap_or("?")
}

/// How core joins the task and the summary in a compacted history's first
/// message (`[Context was compacted. …]`), and how that message ends.
const COMPACTED: &str = "\n\n[Context was compacted.";
const CONTINUE: &str = "Continue the task from where you left off.";
/// What core adds after the summary or trace and regenerates at every
/// compaction: the file lists (GRAFT-0209) and the scratchpad manifest
/// (GRAFT-0205); the archive note (GRAFT-0169) is found by [`archive_note`].
/// A carried trace leaves them out so they are never nested (review fix,
/// SPEC-0006 AC324).
const REGENERATED: [&str; 3] =
    ["\n\n[Files you modified so far", "\n\n[Files you read and did not modify", "\n[Your scratchpad "];

/// Where the archive note (`[The N messages this replaced are archived …]`) starts.
fn archive_note(body: &str) -> Option<usize> {
    let mut from = 0;
    while let Some(at) = body[from..].find("\n\n[The ") {
        let start = from + at;
        let rest = &body[start + "\n\n[The ".len()..];
        let digits = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
        if digits > 0 && rest[digits..].starts_with(" messages this replaced are archived") {
            return Some(start);
        }
        from = start + 2;
    }
    None
}

/// The earlier work a previous compaction's first message carries (its trace
/// or summary, without the task before it, the closing line, or the parts
/// core regenerates), or `None` for any other message. Rendering only this
/// keeps repeated compaction from copying the task again each time (review
/// fix, SPEC-0006 AC292) or nesting the file lists (AC324).
fn carried(text: &str) -> Option<&str> {
    let at = text.find(COMPACTED)?;
    let rest = &text[at + 2..];
    let body = rest.split_once("]\n").map_or(rest, |(_, body)| body);
    let body = body.rfind(CONTINUE).map_or(body, |end| &body[..end]);
    let end = REGENERATED.iter().filter_map(|m| body.find(m)).chain(archive_note(body)).min().unwrap_or(body.len());
    Some(body[..end].trim())
}

/// The newest [`MAX_CARRIED_CHARS`] characters of carried work, cut at a line
/// start, with a note saying how much was left out (review fix, SPEC-0006 AC324).
fn bounded(earlier: &str) -> String {
    let total = earlier.chars().count();
    if total <= MAX_CARRIED_CHARS {
        return earlier.to_string();
    }
    let (start, _) = earlier.char_indices().nth(total - MAX_CARRIED_CHARS).unwrap_or((0, ' '));
    let start = earlier[start..].find('\n').map_or(start, |nl| start + nl + 1);
    format!(
        "(… {start} earlier bytes of this trace omitted; `recall` can read the archived messages)\n{}",
        &earlier[start..]
    )
}

/// Render the trace of `span`: steps in order, then the last operation on each file.
fn render(span: &[Message]) -> String {
    let failed: HashMap<&str, bool> = span
        .iter()
        .flat_map(|m| &m.content)
        .filter_map(|b| match b {
            Block::ToolResult { tool_use_id, is_error, .. } => Some((tool_use_id.as_str(), *is_error)),
            _ => None,
        })
        .collect();
    let mut steps = Vec::new();
    // (path, operation), most recent last; one entry per path.
    let mut files: Vec<(String, &str)> = Vec::new();
    for message in span {
        let has_results = message.content.iter().any(|b| matches!(b, Block::ToolResult { .. }));
        let text = message.text();
        match message.role {
            Role::User if !has_results && !text.trim().is_empty() => match carried(&text) {
                Some(earlier) => {
                    steps.push(format!("Earlier work, from a previous compaction:\n{}", bounded(earlier)));
                }
                None => steps.push(format!("User: {}", cut_text(text.trim(), MAX_TEXT_CHARS))),
            },
            Role::Assistant if !text.trim().is_empty() => {
                steps.push(format!("Assistant: {}", cut_text(text.trim(), MAX_TEXT_CHARS)));
            }
            _ => {}
        }
        for (id, name, input) in message.tool_uses() {
            let failed = failed.get(id).copied().unwrap_or(false);
            let note = if failed { " (failed)" } else { "" };
            let op = match name {
                "read" => Some("Read"),
                "write" | "edit" => Some("Update"),
                _ => None,
            };
            if let Some(op) = op {
                // A failed read or edit did not happen; keep the last one that did.
                if !failed {
                    let path = str_field(input, "path").to_string();
                    files.retain(|(p, _)| *p != path);
                    files.push((path, op));
                }
                continue;
            }
            match name {
                "bash" => steps.push(format!("Ran `{}`{note}", one_line(str_field(input, "command"), 400))),
                "todo" => {
                    let items: Vec<String> = input
                        .get("items")
                        .and_then(serde_json::Value::as_array)
                        .map(|items| {
                            items
                                .iter()
                                .map(|i| {
                                    let mark = match i.get("status").and_then(serde_json::Value::as_str) {
                                        Some("done") => "[x]",
                                        Some("in_progress") => "[>]",
                                        _ => "[ ]",
                                    };
                                    format!("{mark} {}", one_line(str_field(i, "text"), MAX_INPUT_CHARS))
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    let list = if items.is_empty() { "(cleared)".to_string() } else { items.join("; ") };
                    steps.push(format!("Todo: {list}"));
                }
                other => steps.push(format!("Called {other} {}{note}", one_line(&input.to_string(), MAX_INPUT_CHARS))),
            }
        }
    }
    let mut out = format!(
        "Trace of the {} earliest messages, recorded without a model call. Tool outputs are not included: \
         re-read a file or re-run a command if you need its content.\n",
        span.len()
    );
    if !steps.is_empty() {
        out.push_str("\nSteps:\n");
        for step in &steps {
            out.push_str(&format!("- {step}\n"));
        }
    }
    if !files.is_empty() {
        out.push_str("\nFiles (last operation on each):\n");
        for (path, op) in &files {
            out.push_str(&format!("- {op}: {path}\n"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn call(id: &str, name: &str, input: serde_json::Value) -> Block {
        Block::ToolUse { id: id.into(), name: name.into(), input }
    }

    fn result(id: &str, content: &str, is_error: bool) -> Message {
        Message { role: Role::User, content: vec![Block::tool_result(id, content, is_error)] }
    }

    /// task, then `turns` x (assistant tool call, user result), then a final answer.
    fn history(turns: usize, bytes: usize) -> Vec<Message> {
        let mut messages = vec![Message::user("fix the bug")];
        for t in 0..turns {
            let id = format!("t{t}");
            messages.push(Message::assistant(vec![
                Block::text(format!("step {t}")),
                call(&id, "read", json!({ "path": format!("f{t}.rs") })),
            ]));
            messages.push(result(&id, &"x".repeat(bytes), false));
        }
        messages
    }

    // SPEC-0006 AC18: the oldest ~20% of tokens goes, the last six messages
    // stay, and the span ends before an assistant message (never between a
    // tool call and its result).
    #[test]
    fn traces_the_oldest_fifth_and_keeps_tool_pairs_together() {
        let messages = history(20, 4_000);
        let c = TraceCompaction.compact_without_model(&messages).unwrap();
        assert_eq!(messages[c.keep_from].role, Role::Assistant);
        assert!(c.keep_from <= messages.len() - RETAIN_MESSAGES);
        let total: usize = messages.iter().map(tokens).sum();
        let evicted: usize = messages[..c.keep_from].iter().map(tokens).sum();
        assert!(evicted * 100 >= total * EVICT_PERCENT, "{evicted} of {total}");
        assert!(evicted * 100 < total * (EVICT_PERCENT + 10), "only about a fifth: {evicted} of {total}");
        // Every tool call left in the history still has its result after it.
        for (i, m) in messages[c.keep_from..].iter().enumerate() {
            for (id, _, _) in m.tool_uses() {
                let next = &messages[c.keep_from + i + 1];
                assert!(
                    next.content
                        .iter()
                        .any(|b| matches!(b, Block::ToolResult { tool_use_id, .. } if tool_use_id == id))
                );
            }
        }
        assert!(c.summary.contains("User: fix the bug"), "{}", c.summary);
        assert!(c.summary.contains("Assistant: step 0"), "{}", c.summary);
        assert!(c.summary.contains("- Read: f0.rs"), "{}", c.summary);
        assert!(!c.summary.contains("xxxx"), "tool outputs are not in the trace");
    }

    // SPEC-0006 AC18: a history no longer than the retention window plus one
    // has nothing to trace.
    #[test]
    fn short_histories_have_nothing_to_trace() {
        let messages = history(3, 100); // 7 messages: only index 1 could be cut, and it must be >= 1
        assert_eq!(TraceCompaction.compact_without_model(&messages).map(|c| c.keep_from), Some(1));
        let messages = history(2, 100); // 5 messages
        assert_eq!(TraceCompaction.compact_without_model(&messages), None);
        assert_eq!(SummaryWithTraceFallback.compact_without_model(&messages), None);
        assert_eq!(TraceCompaction.compact_without_model(&[]), None);
    }

    // SPEC-0006 AC18: the trace lists commands, todo changes and other calls in
    // order, failed calls marked, and only the last successful operation per file.
    #[test]
    fn renders_commands_todos_and_the_last_operation_per_file() {
        let mut messages = vec![Message::user("task")];
        let turns = [
            (call("a", "read", json!({"path": "src/lib.rs"})), false),
            (call("b", "edit", json!({"path": "src/lib.rs", "edit": "..."})), false),
            (call("c", "read", json!({"path": "README.md"})), false),
            (call("d", "edit", json!({"path": "README.md", "edit": "..."})), true),
            (call("e", "bash", json!({"command": "cargo test\n  --quiet"})), true),
            (
                call(
                    "f",
                    "todo",
                    json!({"items": [{"text": "fix", "status": "done"}, {"text": "test", "status": "in_progress"}]}),
                ),
                false,
            ),
            (call("g", "grep", json!({"pattern": "fn main"})), false),
            (call("h", "write", json!({"path": "new.txt", "content": "hi"})), false),
        ];
        for (block, failed) in turns {
            let Block::ToolUse { id, .. } = &block else { unreachable!() };
            let id = id.clone();
            messages.push(Message::assistant(vec![block]));
            messages.push(result(&id, "RESULT-BODY", failed));
        }
        let summary = render(&messages);
        assert!(summary.contains("- Ran `cargo test --quiet` (failed)\n"), "{summary}");
        assert!(summary.contains("- Todo: [x] fix; [>] test\n"), "{summary}");
        assert!(summary.contains("- Called grep {\"pattern\":\"fn main\"}\n"), "{summary}");
        let files = summary.split("Files (last operation on each):\n").nth(1).unwrap();
        assert_eq!(files, "- Update: src/lib.rs\n- Read: README.md\n- Update: new.txt\n");
        assert!(!summary.contains("RESULT-BODY"), "tool outputs are not in the trace");
    }

    // SPEC-0006 AC19: the fallback traces everything but the retention window.
    #[test]
    fn the_fallback_traces_all_but_the_last_messages() {
        let messages = history(20, 4_000);
        let c = SummaryWithTraceFallback.compact_without_model(&messages).unwrap();
        assert_eq!(c.keep_from, messages.len() - RETAIN_MESSAGES);
        assert_eq!(messages[c.keep_from].role, Role::Assistant);
        assert!(!SummaryWithTraceFallback.prefers_model_free_compaction());
        assert!(TraceCompaction.prefers_model_free_compaction());
    }

    // SPEC-0006 AC292: a previous compaction's first message is carried as
    // its trace, without the task in front of it, so tracing it again keeps
    // one copy of the task.
    #[test]
    fn a_previous_compaction_is_carried_once() {
        let first = "TASKMARK\n\n[Context was compacted. The earlier work, as a trace:]\nTrace of the 3 earliest \
                     messages.\n\nSteps:\n- User: TASKMARK\n- Ran `make`\n\nContinue the task from where you left off.";
        let mut messages = vec![Message::user(first)];
        messages.extend(history(10, 100).into_iter().skip(1));
        let c = TraceCompaction.compact_without_model(&messages).unwrap();
        assert_eq!(c.summary.matches("TASKMARK").count(), 1, "{}", c.summary);
        assert!(c.summary.contains("- Earlier work, from a previous compaction:\nTrace of the 3"), "{}", c.summary);
        assert!(c.summary.contains("- Ran `make`") && !c.summary.contains("Continue the task"), "{}", c.summary);
        let summary = "TASKMARK\n\n[Context was compacted. Your handover summary of the work so far:]\nDid X.\n\n\
                       Continue the task from where you left off.";
        assert_eq!(carried(summary), Some("Did X."));
        assert_eq!(carried("plain task"), None);
    }

    // SPEC-0006 AC324: a carried trace leaves out what core regenerates at
    // every compaction (file lists, archive note, scratchpad manifest), and
    // keeps only its newest MAX_CARRIED_CHARS characters.
    #[test]
    fn carried_work_drops_regenerated_parts_and_is_bounded() {
        let first = "T\n\n[Context was compacted. The earlier work, as a trace:]\nTrace of the 3 earliest messages.\n\
                     - Ran `make`\n\n[Files you modified so far, newest first:]\n<modified-files>\na.rs\n\
                     </modified-files>\n\n[Files you read and did not modify, newest first (a reminder only):]\n\
                     <read-files>\nb.rs\n</read-files>\n\n[The 7 messages this replaced are archived as #0-#6. Call \
                     `recall`.]\nArchive anchors:\n- user messages: #0\n[Your scratchpad /tmp/s still holds 1 \
                     file(s): x (1 B).]\nContinue the task from where you left off. The most recent messages follow \
                     unchanged.";
        assert_eq!(carried(first), Some("Trace of the 3 earliest messages.\n- Ran `make`"));
        let summary = "T\n\n[Context was compacted. Your handover summary of the work so far:]\nDid X.\n\n[The 12 \
                       messages this replaced are archived as #0-#11.]\n\n[Your scratchpad /tmp/s still holds 1 \
                       file(s).]\n\nContinue the task from where you left off.";
        assert_eq!(carried(summary), Some("Did X."));
        assert_eq!(carried("T\n\n[Context was compacted. x:]\nSee [The plan] here."), Some("See [The plan] here."));

        let long: String = (0..2_000).map(|i| format!("- Ran `step {i}`\n")).collect();
        let kept = bounded(&long);
        assert!(kept.chars().count() < MAX_CARRIED_CHARS + 200, "{}", kept.len());
        assert!(kept.starts_with("(… ") && kept.ends_with("- Ran `step 1999`\n"), "{kept}");
        assert!(kept.lines().nth(1).unwrap().starts_with("- Ran `step "), "cut at a line start: {kept}");
        assert_eq!(bounded("short"), "short");
    }

    // SPEC-0006 AC320: what the user and the assistant wrote is cut, so a
    // trace of one large message is smaller than the message.
    #[test]
    fn long_texts_are_cut() {
        let big = "é".repeat(10_000);
        let mut messages = vec![Message::user(big.clone()), Message::assistant(vec![Block::text(big.clone())])];
        messages.push(Message::user("next"));
        let summary = render(&messages);
        assert!(summary.len() < big.len() / 2, "{}", summary.len());
        assert!(summary.contains(&format!("- User: {}…[cut]\n", "é".repeat(MAX_TEXT_CHARS))), "{summary}");
        assert!(summary.contains(&format!("- Assistant: {}…[cut]\n", "é".repeat(MAX_TEXT_CHARS))), "{summary}");
    }

    #[test]
    fn long_inputs_are_cut_on_a_character_boundary() {
        assert_eq!(one_line("é".repeat(10).as_str(), 3), "ééé…");
        assert_eq!(one_line("a\n b", 10), "a b");
    }
}

//! Tool-output pruning through the context seam (ADR 0008).
//!
//! The stored history is append-only. What goes to the model is a *view* of it
//! in which the content of some older tool results is replaced by a short stub.
//! The context strategy decides which tool results stay; core only offers them
//! newest first, with the recent ones pinned.
//!
//! Decisions are sticky (kept in `Session::elided_outputs`) and made only when
//! the view grows past [`PRUNE_TRIGGER`], and then down to [`PRUNE_TARGET`], so
//! the request prefix changes rarely and provider prompt caches stay warm.

use std::collections::BTreeSet;

use oxgraft_seams::{Block, ContextItem, ContextStrategy, Message, Role};

/// Tool results in the last this-many user messages are always kept.
pub const KEEP_RECENT_USER_MESSAGES: usize = 3;
/// All results of the last this-many assistant turns that called tools are
/// always kept, however many user messages followed them (GRAFT-0155, after
/// VT Code): the model is usually still working with its latest batches.
pub const KEEP_RECENT_TOOL_BATCHES: usize = 2;
/// Tool results smaller than this (estimated tokens, so about 1 KiB) are not
/// worth a stub: the saving is a few hundred bytes, but the request prefix
/// changes and the model may re-run the tool (GRAFT-0155).
pub const MIN_ELIDE_TOKENS: usize = 256;
/// Prune when the view exceeds this share of the context window (percent).
pub const PRUNE_TRIGGER: u64 = 60;
/// ... and aim for this share once pruning (percent).
pub const PRUNE_TARGET: u64 = 40;

/// Rough token estimate: about four bytes per token.
pub fn estimate_tokens(text: &str) -> usize {
    text.len().div_ceil(4)
}

fn stub(tokens: usize) -> String {
    format!("[Older tool output elided to save context (about {tokens} tokens). Run the tool again if you need it.]")
}

/// Rough tokens for one image: Anthropic's estimate for a 1.15 megapixel image.
pub const IMAGE_TOKENS: usize = 1_600;

/// `messages` with each image replaced by a short text note, for a request to
/// a model that can't take images (compaction summaries, GRAFT-0177).
pub fn images_as_text(mut messages: Vec<Message>) -> Vec<Message> {
    for block in messages.iter_mut().flat_map(|m| m.content.iter_mut()) {
        if let Block::Image { media_type, .. } = block {
            *block = Block::text(format!("[The user attached an image ({media_type}); it is not shown here.]"));
        }
    }
    tool_images_as_text(messages)
}

/// `messages` with the images inside tool results replaced by a line in the
/// result's text naming each one (type, size), for a request to a model that
/// can't take images (ADR 0016, GRAFT-0181): after `/model` switches to a
/// text-only model, or for its compaction summary. The history keeps them.
pub fn tool_images_as_text(mut messages: Vec<Message>) -> Vec<Message> {
    for block in messages.iter_mut().flat_map(|m| m.content.iter_mut()) {
        if let Block::ToolResult { content, images, .. } = block {
            for image in std::mem::take(images) {
                content.push_str(&format!(
                    "\n[The tool returned an image ({}, {} bytes); it is not shown here: this model does not take \
                     images.]",
                    image.media_type,
                    image.size()
                ));
            }
        }
    }
    messages
}

fn result_tokens(content: &str, images: &[oxgraft_seams::ToolImage]) -> usize {
    estimate_tokens(content) + images.len() * IMAGE_TOKENS
}

fn block_tokens(block: &Block) -> usize {
    match block {
        Block::Text { text } => estimate_tokens(text),
        Block::Image { .. } => IMAGE_TOKENS,
        Block::ToolUse { name, input, .. } => estimate_tokens(name) + estimate_tokens(&input.to_string()),
        Block::ToolResult { content, images, .. } => result_tokens(content, images),
        Block::Opaque { raw, .. } => estimate_tokens(&raw.to_string()),
    }
}

/// Estimated tokens of the view of `messages` with `elided` tool results stubbed.
pub fn view_tokens(messages: &[Message], elided: &BTreeSet<String>) -> usize {
    messages
        .iter()
        .flat_map(|m| &m.content)
        .map(|b| match b {
            Block::ToolResult { tool_use_id, content, .. } if elided.contains(tool_use_id) => {
                estimate_tokens(&stub(estimate_tokens(content)))
            }
            other => block_tokens(other),
        })
        .sum()
}

/// The messages to send: `messages` with the content of `elided` tool results
/// replaced by a stub. Everything else, including opaque provider blocks, is
/// passed through unchanged.
pub fn view(messages: &[Message], elided: &BTreeSet<String>) -> Vec<Message> {
    if elided.is_empty() {
        return messages.to_vec();
    }
    messages
        .iter()
        .map(|m| Message {
            role: m.role,
            content: m
                .content
                .iter()
                .map(|b| match b {
                    Block::ToolResult { tool_use_id, content, is_error, .. } if elided.contains(tool_use_id) => {
                        // An elided result drops its images too (GRAFT-0181): the stub says
                        // to run the tool again.
                        Block::tool_result(tool_use_id.clone(), stub(estimate_tokens(content)), *is_error)
                    }
                    other => other.clone(),
                })
                .collect(),
        })
        .collect()
}

/// Tool results to elide now, if the view has grown past the trigger. Returns
/// the newly elided ids (empty when nothing needs to change).
pub fn plan(
    strategy: &dyn ContextStrategy,
    messages: &[Message],
    elided: &BTreeSet<String>,
    window: u64,
) -> Vec<String> {
    let window = usize::try_from(window).unwrap_or(usize::MAX);
    let total = view_tokens(messages, elided);
    if total <= window / 100 * PRUNE_TRIGGER as usize {
        return Vec::new();
    }
    // Index of the first user message counted as recent.
    let user_positions: Vec<usize> =
        messages.iter().enumerate().filter(|(_, m)| m.role == Role::User).map(|(i, _)| i).collect();
    let recent_from = user_positions.len().checked_sub(KEEP_RECENT_USER_MESSAGES).map_or(0, |k| user_positions[k]);
    let latest_batches = recent_batch_ids(messages);

    let mut items = Vec::new();
    let mut candidates_tokens = 0;
    for (index, message) in messages.iter().enumerate().rev() {
        for block in message.content.iter().rev() {
            if let Block::ToolResult { tool_use_id, content, images, .. } = block
                && !elided.contains(tool_use_id)
            {
                let tokens = result_tokens(content, images);
                candidates_tokens += tokens;
                items.push(ContextItem {
                    id: tool_use_id.clone(),
                    tokens,
                    pinned: index >= recent_from
                        || tokens < MIN_ELIDE_TOKENS
                        || latest_batches.contains(tool_use_id.as_str()),
                });
            }
        }
    }
    let others = total - candidates_tokens;
    let budget = (window / 100 * PRUNE_TARGET as usize).saturating_sub(others);
    let Some(keep) = strategy.keep_tool_outputs(&items, budget) else { return Vec::new() };
    let keep: BTreeSet<String> = keep.into_iter().collect();
    items.into_iter().filter(|i| !i.pinned && !keep.contains(&i.id)).map(|i| i.id).collect()
}

/// Tool-call ids of the last [`KEEP_RECENT_TOOL_BATCHES`] assistant messages
/// that called tools.
fn recent_batch_ids(messages: &[Message]) -> BTreeSet<&str> {
    messages
        .iter()
        .rev()
        .filter(|m| m.role == Role::Assistant && m.content.iter().any(|b| matches!(b, Block::ToolUse { .. })))
        .take(KEEP_RECENT_TOOL_BATCHES)
        .flat_map(|m| &m.content)
        .filter_map(|b| match b {
            Block::ToolUse { id, .. } => Some(id.as_str()),
            _ => None,
        })
        .collect()
}

/// Whether a provider error says the request is larger than the model's
/// context window (GRAFT-0131, after pi, OpenCode and Qwen Code). Rate-limit
/// look-alikes ("too many tokens per minute") don't count, nor does any
/// HTTP 429 or 402: those are rate or billing limits whatever they say.
/// `near_window` ([`near_window`]): whether the request that failed was
/// large, which a gateway's `400 … read body failed` needs to count
/// (SPEC-0001 AC140).
pub fn is_context_overflow(err: &oxgraft_seams::ProviderError, near_window: bool) -> bool {
    use oxgraft_seams::ErrorKind;
    if !matches!(err.kind, ErrorKind::BadRequest | ErrorKind::Protocol) && err.status != Some(413) {
        return false;
    }
    if err.status == Some(413) {
        return true;
    }
    // Review of oh-my-pi v19.4.10 (its error flags): rate and billing limits
    // are never an overflow, even when worded like one (SPEC-0001 AC139).
    if matches!(err.status, Some(402 | 429)) {
        return false;
    }
    let m = err.message.to_lowercase();
    if ["per minute", "per day", "rate limit", "rate_limit", "quota", "tpm"].iter().any(|p| m.contains(p)) {
        return false;
    }
    // A gateway that cannot take in a request body this large answers
    // `400 … read body failed` (after oh-my-pi v19.4.10). Only on a 400: the
    // same words with another status are some other failure (SPEC-0001 AC139).
    // Review fix (AC140): and only for a large request; a small one whose
    // upload the network cut is a plain error, not worth a lossy compaction.
    if err.status == Some(400) && m.contains("read body failed") {
        return near_window;
    }
    [
        "prompt is too long",
        "context length",
        "context_length",
        "context window",
        "maximum context",
        "exceeds the context",
        "exceed context",
        "longer than the model",
        "too many tokens",
        "input is too long",
        "request too large",
        "reduce the length",
        "token limit",
        "maximum prompt length",
        "num_ctx",
    ]
    .iter()
    .any(|p| m.contains(p))
}

/// The share of the context window (percent) a request must fill for a
/// gateway's `400 … read body failed` to count as an overflow (SPEC-0001
/// AC140). Half: below it the request is one the context management keeps
/// well clear of the window (pruning starts at [`PRUNE_TRIGGER`] percent and
/// aims at [`PRUNE_TARGET`]), so compacting it would lose history to cure
/// what is far more likely a cut upload; above it the body is large enough
/// that a gateway's size limit is a plausible cause, and compaction (which
/// shrinks it well below that) is the one cure that can work.
pub const READ_BODY_OVERFLOW_SHARE: u64 = 50;

/// Estimated tokens of `request` as its body carries it (about four bytes
/// per token): the system prompt, the tool definitions and every block,
/// images by their encoded size rather than [`IMAGE_TOKENS`], since a body
/// limit counts bytes.
pub fn body_tokens(request: &oxgraft_seams::CompletionRequest) -> usize {
    let images = |list: &[oxgraft_seams::ToolImage]| list.iter().map(|i| estimate_tokens(&i.data)).sum::<usize>();
    let blocks: usize = request
        .messages
        .iter()
        .flat_map(|m| &m.content)
        .map(|b| match b {
            Block::Image { data, .. } => estimate_tokens(data),
            Block::ToolResult { content, images: list, .. } => estimate_tokens(content) + images(list),
            other => block_tokens(other),
        })
        .sum();
    estimate_tokens(&request.system)
        + estimate_tokens(&serde_json::to_string(&request.tools).unwrap_or_default())
        + blocks
}

/// Whether `request` fills at least [`READ_BODY_OVERFLOW_SHARE`] percent of
/// `window` ([`body_tokens`]); with no window known, never (SPEC-0001 AC140).
pub fn near_window(request: &oxgraft_seams::CompletionRequest, window: Option<u64>) -> bool {
    window.is_some_and(|w| {
        (body_tokens(request) as u64).saturating_mul(100) >= w.saturating_mul(READ_BODY_OVERFLOW_SHARE)
    })
}

/// Ids of every tool result outside the last few user messages: what to stub
/// when even the compaction request is too large.
pub fn all_but_recent(messages: &[Message]) -> BTreeSet<String> {
    let users: Vec<usize> = messages.iter().enumerate().filter(|(_, m)| m.role == Role::User).map(|(i, _)| i).collect();
    let recent_from = users.len().checked_sub(KEEP_RECENT_USER_MESSAGES).map_or(0, |k| users[k]);
    messages[..recent_from]
        .iter()
        .flat_map(|m| &m.content)
        .filter_map(|b| match b {
            Block::ToolResult { tool_use_id, .. } => Some(tool_use_id.clone()),
            _ => None,
        })
        .collect()
}

/// Characters of each tool result a summary request keeps when it overflows
/// even with the older output stubbed (review fix, SPEC-0006 AC321).
pub const SUMMARY_RESULT_CHARS: usize = 1_000;

/// `messages` with every tool result cut to its first `max` characters and
/// its images left out, each cut marked: for a compaction summary request
/// that the newest results made too large. The history is not changed.
pub fn cut_results(mut messages: Vec<Message>, max: usize) -> Vec<Message> {
    for block in messages.iter_mut().flat_map(|m| m.content.iter_mut()) {
        if let Block::ToolResult { content, images, .. } = block {
            if let Some((at, _)) = content.char_indices().nth(max) {
                let more = content[at..].chars().count();
                content.truncate(at);
                content.push_str(&format!(
                    "\n[… {more} more characters cut from this request: the output was too large to summarise in \
                     full. Read it again in smaller pieces if you need the rest.]"
                ));
            }
            let dropped = std::mem::take(images).len();
            if dropped > 0 {
                content.push_str(&format!("\n[{dropped} image(s) left out of this request.]"));
            }
        }
    }
    messages
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxgraft_seams::{Provenance, Seam, Strategy, StrategyInfo};

    // GRAFT-0177: an image counts as a fixed estimate, not its base64 length, and
    // a summary request for a text-only model names images instead of sending them.
    #[test]
    fn images_are_estimated_and_can_be_named_as_text() {
        let image = Block::Image { media_type: "image/png".into(), data: "A".repeat(400_000) };
        let messages = vec![Message { role: Role::User, content: vec![image, Block::text("look")] }];
        assert_eq!(view_tokens(&messages, &BTreeSet::new()), IMAGE_TOKENS + 1);
        let named = images_as_text(messages.clone());
        assert!(!named[0].has_images());
        assert!(named[0].text().contains("attached an image (image/png)"), "{}", named[0].text());
        assert!(messages[0].has_images(), "the history itself is untouched");
    }

    // SPEC-0001 AC56-AC57 (GRAFT-0181): a tool result's image counts as an
    // image in estimates; for a text-only model it becomes a line in the
    // result's text naming its type and size; an elided result drops it.
    #[test]
    fn tool_result_images_are_estimated_named_and_elided() {
        let image = oxgraft_seams::ToolImage { media_type: "image/gif".into(), data: "R0lGODlh".into() };
        let result = Block::ToolResult {
            tool_use_id: "t1".into(),
            content: "a".repeat(400),
            is_error: false,
            images: vec![image],
        };
        let messages = vec![Message { role: Role::User, content: vec![result] }];
        assert_eq!(view_tokens(&messages, &BTreeSet::new()), 100 + IMAGE_TOKENS);
        for named in [tool_images_as_text(messages.clone()), images_as_text(messages.clone())] {
            assert!(!named[0].has_tool_images());
            let Block::ToolResult { content, .. } = &named[0].content[0] else { panic!() };
            assert!(content.ends_with("[The tool returned an image (image/gif, 6 bytes); it is not shown here: this model does not take images.]"), "{content}");
        }
        assert!(messages[0].has_tool_images(), "the history itself is untouched");
        let elided = view(&messages, &BTreeSet::from(["t1".to_string()]));
        assert!(!elided[0].has_tool_images(), "an elided result drops its images");
    }

    // SPEC-0006 AC321: a summary request that the newest results made too
    // large cuts every result short (on a character boundary, marked) and
    // leaves its images out; short results and the history are unchanged.
    #[test]
    fn cut_results_shortens_every_large_result() {
        let image = oxgraft_seams::ToolImage { media_type: "image/png".into(), data: "AAAA".into() };
        let messages = vec![Message {
            role: Role::User,
            content: vec![
                Block::ToolResult {
                    tool_use_id: "a".into(),
                    content: "é".repeat(50),
                    is_error: false,
                    images: vec![image],
                },
                Block::tool_result("b", "short", false),
                Block::text("not a result ".repeat(10)),
            ],
        }];
        let cut = cut_results(messages.clone(), 10);
        let Block::ToolResult { content, images, .. } = &cut[0].content[0] else { panic!() };
        assert!(content.starts_with(&format!("{}\n[… 40 more characters cut", "é".repeat(10))), "{content}");
        assert!(content.ends_with("[1 image(s) left out of this request.]") && images.is_empty(), "{content}");
        assert_eq!(cut[0].content[1..], messages[0].content[1..]);
        assert!(messages[0].has_tool_images(), "the history itself is untouched");
    }

    /// Keeps pinned items, then the rest in the order offered while they fit.
    struct InOrder;
    static INFO: StrategyInfo =
        StrategyInfo { id: "in_order", seam: Seam::Context, summary: "", provenance: Provenance::original("test") };
    impl Strategy for InOrder {
        fn info(&self) -> &StrategyInfo {
            &INFO
        }
    }
    impl ContextStrategy for InOrder {
        fn select(&self, items: &[ContextItem], budget: usize) -> Vec<String> {
            let mut used: usize = items.iter().filter(|i| i.pinned).map(|i| i.tokens).sum();
            let mut out = Vec::new();
            for i in items {
                if i.pinned || used + i.tokens <= budget {
                    used += if i.pinned { 0 } else { i.tokens };
                    out.push(i.id.clone());
                }
            }
            out
        }
        fn keep_tool_outputs(&self, items: &[ContextItem], budget: usize) -> Option<Vec<String>> {
            Some(self.select(items, budget))
        }
    }

    /// Declares no tool-output pruning (the trait default).
    struct KeepAll;
    impl Strategy for KeepAll {
        fn info(&self) -> &StrategyInfo {
            &INFO
        }
    }
    impl ContextStrategy for KeepAll {
        fn select(&self, items: &[ContextItem], _: usize) -> Vec<String> {
            items.iter().map(|i| i.id.clone()).collect()
        }
    }

    /// A history of `turns` tool calls, each returning `bytes` bytes.
    fn history(turns: usize, bytes: usize) -> Vec<Message> {
        let mut messages = vec![Message::user("task")];
        for t in 0..turns {
            messages.push(Message::assistant(vec![Block::ToolUse {
                id: format!("t{t}"),
                name: "read".into(),
                input: serde_json::json!({ "path": "f" }),
            }]));
            messages.push(Message {
                role: Role::User,
                content: vec![Block::ToolResult {
                    tool_use_id: format!("t{t}"),
                    content: "x".repeat(bytes),
                    is_error: false,
                    images: Vec::new(),
                }],
            });
        }
        messages
    }

    #[test]
    fn nothing_changes_below_the_trigger() {
        let messages = history(5, 4_000); // ~5k tokens
        assert!(plan(&InOrder, &messages, &BTreeSet::new(), 100_000).is_empty());
        assert_eq!(view(&messages, &BTreeSet::new()), messages);
    }

    #[test]
    fn prunes_oldest_outputs_down_to_the_target_and_keeps_recent_ones() {
        let messages = history(10, 40_000); // ~100k tokens of output in a 100k window
        let elided: BTreeSet<String> = plan(&InOrder, &messages, &BTreeSet::new(), 100_000).into_iter().collect();
        assert!(elided.contains("t0"), "oldest output goes first: {elided:?}");
        for recent in ["t7", "t8", "t9"] {
            assert!(!elided.contains(recent), "{recent} is in the last three user messages");
        }
        let after = view_tokens(&messages, &elided);
        assert!(after <= 40_000, "view shrinks to the target: {after}");
        // Sticky: the next plan with the same history changes nothing.
        assert!(plan(&InOrder, &messages, &elided, 100_000).is_empty());
    }

    #[test]
    fn view_only_rewrites_elided_tool_results() {
        let mut messages = history(2, 2_000);
        messages[1]
            .content
            .push(Block::Opaque { provider: "anthropic".into(), raw: serde_json::json!({"type": "thinking"}) });
        let elided = BTreeSet::from(["t0".to_string()]);
        let v = view(&messages, &elided);
        assert_eq!(v.len(), messages.len());
        assert_eq!(v[1], messages[1], "assistant blocks, opaque included, pass through unchanged");
        assert_eq!(v[4], messages[4]);
        let Block::ToolResult { content, tool_use_id, .. } = &v[2].content[0] else { panic!() };
        assert_eq!(tool_use_id, "t0");
        assert!(content.starts_with("[Older tool output elided"), "{content}");
    }

    #[test]
    fn strategies_without_pruning_never_elide() {
        let messages = history(10, 40_000);
        assert!(plan(&KeepAll, &messages, &BTreeSet::new(), 100_000).is_empty());
    }

    // GRAFT-0131: overflow wording from several providers is recognised;
    // rate limits and other bad requests are not.
    #[test]
    fn recognises_context_overflow_errors() {
        use oxgraft_seams::{ErrorKind, ProviderError};
        let bad = |m: &str| ProviderError::new("p", ErrorKind::BadRequest, m);
        for m in [
            "HTTP 400: prompt is too long: 210000 tokens > 200000 maximum",
            "This model's maximum context length is 128000 tokens",
            "Input is longer than the model's context length",
            "the request exceeds the context window",
        ] {
            assert!(is_context_overflow(&bad(m), false), "{m}");
        }
        for m in ["Too many tokens per minute", "invalid tool schema", "rate limit: too many tokens"] {
            assert!(!is_context_overflow(&bad(m), true), "{m}");
        }
        let mut too_large = ProviderError::new("p", ErrorKind::BadRequest, "Payload Too Large");
        too_large.status = Some(413);
        assert!(is_context_overflow(&too_large, false));
        assert!(!is_context_overflow(&ProviderError::new("p", ErrorKind::Transient, "prompt is too long"), true));
    }

    // SPEC-0001 AC139: a gateway's `400 … read body failed` is an overflow, only
    // as a 400; overflow wording on a 429 or 402 never is.
    #[test]
    fn gateway_read_body_failure_is_an_overflow_only_on_400() {
        use oxgraft_seams::{ErrorKind, ProviderError};
        let with = |kind, status: Option<u16>, m: &str| ProviderError { status, ..ProviderError::new("p", kind, m) };
        let gateway = "HTTP 400: upstream: read body failed: http: request body too large";
        assert!(is_context_overflow(&with(ErrorKind::BadRequest, Some(400), gateway), true));
        assert!(is_context_overflow(&with(ErrorKind::BadRequest, Some(400), "HTTP 400: Read Body Failed"), true));
        for status in [None, Some(404), Some(422), Some(502)] {
            let kind = if status == Some(502) { ErrorKind::Transient } else { ErrorKind::BadRequest };
            assert!(!is_context_overflow(&with(kind, status, "read body failed"), true), "{status:?}");
        }
        for status in [402, 429] {
            for kind in [ErrorKind::BadRequest, ErrorKind::Transient] {
                for m in ["read body failed", "prompt is too long", "maximum context length exceeded"] {
                    assert!(!is_context_overflow(&with(kind, Some(status), m), true), "{status} {kind:?} {m}");
                }
            }
        }
        // A 400 with ordinary overflow wording still counts, large or not.
        assert!(is_context_overflow(&with(ErrorKind::BadRequest, Some(400), "prompt is too long"), false));
    }

    // SPEC-0001 AC140 (review fix 10): a `400 … read body failed` counts as
    // an overflow only for a request that fills half the window or more
    // (its body size, images by their encoded length); a small one is a
    // plain error (its upload was cut), as is any with no window known.
    #[test]
    fn read_body_failure_is_an_overflow_only_near_the_window() {
        use oxgraft_seams::{CompletionRequest, ErrorKind, ProviderError};
        let err =
            ProviderError { status: Some(400), ..ProviderError::new("p", ErrorKind::BadRequest, "read body failed") };
        let request = |text: usize, image: usize| CompletionRequest {
            model: "m".into(),
            system: String::new(),
            messages: vec![Message {
                role: Role::User,
                content: vec![
                    Block::text("x".repeat(text)),
                    Block::Image { media_type: "image/png".into(), data: "A".repeat(image) },
                ],
            }],
            tools: Vec::new(),
            max_tokens: 1,
            session_id: None,
        };
        let window = Some(1_000);
        let small = request(400, 0);
        assert!(!near_window(&small, window) && !is_context_overflow(&err, near_window(&small, window)));
        let half = request(2_000, 0);
        assert!(near_window(&half, window) && is_context_overflow(&err, near_window(&half, window)));
        assert!(!near_window(&request(1_990, 0), window), "just under half");
        // An image counts by its size in the body, not the fixed estimate
        // (`IMAGE_TOKENS`, which alone fills most of this window).
        assert!(!near_window(&request(0, 400), Some(2_000)));
        assert!(near_window(&request(0, 4_000), Some(2_000)));
        assert!(!near_window(&half, None));
    }

    #[test]
    fn all_but_recent_leaves_the_last_three_user_messages() {
        let messages = history(5, 10);
        let ids = all_but_recent(&messages);
        assert_eq!(ids, BTreeSet::from(["t0".to_string(), "t1".to_string()]));
    }

    #[test]
    fn small_outputs_are_never_stubbed() {
        let messages = history(400, 400); // 100 tokens each, over the trigger in a 50k window
        assert!(plan(&InOrder, &messages, &BTreeSet::new(), 50_000).is_empty());
        // GRAFT-0155: nothing under about 1 KiB is stubbed either.
        let messages = history(200, 1_000); // 250 tokens each, over the trigger in a 50k window
        assert!(plan(&InOrder, &messages, &BTreeSet::new(), 50_000).is_empty());
        let messages = history(200, 1_100); // just over 1 KiB: these may go
        assert!(!plan(&InOrder, &messages, &BTreeSet::new(), 50_000).is_empty());
    }

    // GRAFT-0155: the results of the last two tool-call batches survive pruning
    // even when several user messages (nudges, chat turns) came after them.
    #[test]
    fn the_last_two_tool_batches_survive_pruning() {
        let mut messages = vec![Message::user("task")];
        for t in 0..10 {
            messages.push(Message::assistant(vec![
                Block::ToolUse { id: format!("t{t}a"), name: "read".into(), input: serde_json::json!({}) },
                Block::ToolUse { id: format!("t{t}b"), name: "grep".into(), input: serde_json::json!({}) },
            ]));
            messages.push(Message {
                role: Role::User,
                content: ["a", "b"]
                    .iter()
                    .map(|s| Block::ToolResult {
                        tool_use_id: format!("t{t}{s}"),
                        content: "x".repeat(60_000),
                        is_error: false,
                        images: Vec::new(),
                    })
                    .collect(),
            });
            messages.push(Message::assistant(vec![Block::text("thinking aloud")]));
            messages.push(Message::user("[nudge]"));
            messages.push(Message::assistant(vec![Block::text("ok")]));
            messages.push(Message::user("and another note"));
        }
        let elided: BTreeSet<String> = plan(&InOrder, &messages, &BTreeSet::new(), 100_000).into_iter().collect();
        assert!(elided.contains("t0a"), "old batches still go: {elided:?}");
        for kept in ["t8a", "t8b", "t9a", "t9b"] {
            assert!(!elided.contains(kept), "{kept} is in the last two batches: {elided:?}");
        }
    }
}

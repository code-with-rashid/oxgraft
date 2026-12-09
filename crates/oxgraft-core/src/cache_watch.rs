//! Prompt-cache miss detection (GRAFT-0188, clean-room after jcode's KV-cache
//! monitor): before each top-level request a cheap signature of what the
//! provider caches by prefix (route, system prompt, tool definitions, one hash
//! per message) is kept; after the response, when the provider read clearly
//! less from its cache than the previous request made cacheable, the miss is
//! reported with the likely cause. Reporting only: nothing about the request
//! changes. Providers that never report a cache read are never flagged.

use std::hash::Hasher;
use std::time::{Duration, Instant};

use oxgraft_protocol::Event;
use oxgraft_seams::{CompletionRequest, Usage};

use crate::Session;

/// How long a provider keeps an unused prompt cache: Anthropic's default
/// (OpenAI's automatic cache lasts five to ten minutes). A longer gap is
/// reported as `expired`.
pub const CACHE_TTL: Duration = Duration::from_secs(5 * 60);

/// Tokens a request may read short of what the previous one made cacheable
/// before it counts as a miss. Anthropic-style breakpoints cache up to the end
/// of the previous request; OpenAI caches in 128-token steps and Gemini's
/// implicit cache often leaves the previous request's tail out, so those get
/// more room (jcode uses the same floors).
pub fn floor(provider: &str) -> u64 {
    match provider {
        "anthropic" | "bedrock" | "vertex" | "mock" => 1_024,
        "gemini" => 3_072,
        _ => 2_048,
    }
}

/// Why a request read less from the prompt cache than expected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// The provider or model changed (`/model`): caches are per model.
    ModelSwitch,
    /// Longer than [`CACHE_TTL`] since the previous request.
    Expired,
    /// The context was compacted: the history was replaced on purpose.
    Compaction,
    /// The system prompt changed (rebuilt with new git status, date or
    /// instructions; `pin_system_prompt` keeps it).
    SystemChanged,
    /// The built-in tool definitions changed.
    ToolsChanged,
    /// Only MCP tools (or `tool_search`) were added, removed or changed.
    McpToolsChanged,
    /// Older tool outputs were elided from the request (ADR 0008) on purpose.
    ContextPruned,
    /// A message the previous request sent was changed or dropped.
    HistoryEdited,
    /// Nothing Oxgraft can see changed: the provider evicted or rerouted it.
    Unknown,
}

impl Reason {
    pub fn as_str(self) -> &'static str {
        match self {
            Reason::ModelSwitch => "model_switch",
            Reason::Expired => "expired",
            Reason::Compaction => "compaction",
            Reason::SystemChanged => "system_changed",
            Reason::ToolsChanged => "tools_changed",
            Reason::McpToolsChanged => "mcp_tools_changed",
            Reason::ContextPruned => "context_pruned",
            Reason::HistoryEdited => "history_edited",
            Reason::Unknown => "unknown",
        }
    }

    /// Oxgraft changed the cached prefix where nothing asked it to: a cost
    /// regression to fix, not a trade made on purpose (compaction, pruning,
    /// MCP tools found) or one outside its control (model, idle time, provider).
    pub fn harness_caused(self) -> bool {
        matches!(self, Reason::SystemChanged | Reason::ToolsChanged | Reason::HistoryEdited)
    }
}

/// What a request's cacheable prefix is made of, as hashes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signature {
    route: String,
    system: u64,
    tools: Vec<(String, u64)>,
    messages: Vec<u64>,
    compactions: u32,
    elided: usize,
}

/// Feeds serialized JSON straight into a hasher, without building the string.
struct HashWriter<'a>(&'a mut std::hash::DefaultHasher);

impl std::io::Write for HashWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.write(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn hash_json<T: serde::Serialize + ?Sized>(value: &T) -> u64 {
    let mut h = std::hash::DefaultHasher::new();
    let _ = serde_json::to_writer(HashWriter(&mut h), value);
    h.finish()
}

impl Signature {
    /// The signature of `request` as sent to `provider`; `compactions` and
    /// `elided` are the session's counts, which name deliberate prefix changes.
    pub fn of(provider: &str, request: &CompletionRequest, compactions: u32, elided: usize) -> Self {
        Signature {
            route: format!("{provider}/{}", request.model),
            system: hash_json(&request.system),
            tools: request.tools.iter().map(|t| (t.name.clone(), hash_json(t))).collect(),
            messages: request.messages.iter().map(hash_json).collect(),
            compactions,
            elided,
        }
    }
}

/// A detected miss.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Miss {
    pub reason: Reason,
    /// What the previous request made cacheable (its input tokens).
    pub expected: u64,
    pub cached: u64,
    /// Specifics, and any other causes seen at the same time.
    pub detail: String,
}

#[derive(Debug, Clone)]
struct Previous {
    signature: Signature,
    sent: Instant,
    input_tokens: u64,
}

/// The watcher kept on a session between its top-level requests (not saved:
/// a resumed session starts unarmed).
#[derive(Debug, Clone, Default)]
pub struct CacheWatch {
    previous: Option<Previous>,
    /// The provider has reported a cache read in this session, so a missing
    /// one means something; until then nothing is flagged.
    armed: bool,
}

impl CacheWatch {
    /// Record a completed request (sent at `sent`) and say whether it missed
    /// the cache the previous request should have left.
    pub fn observe(&mut self, provider: &str, signature: Signature, sent: Instant, usage: Usage) -> Option<Miss> {
        self.armed |= usage.cached_input_tokens > 0;
        let previous = self.previous.take();
        let miss = previous.filter(|_| self.armed).and_then(|previous| {
            let floor = floor(provider);
            let expected = previous.input_tokens;
            if expected < floor || expected.saturating_sub(usage.cached_input_tokens) <= floor {
                return None;
            }
            let (reason, detail) = classify(&previous, &signature, sent);
            Some(Miss { reason, expected, cached: usage.cached_input_tokens, detail })
        });
        self.previous = Some(Previous { signature, sent, input_tokens: usage.input_tokens });
        miss
    }
}

fn classify(previous: &Previous, current: &Signature, sent: Instant) -> (Reason, String) {
    let before = &previous.signature;
    let mut causes: Vec<(Reason, String)> = Vec::new();
    if before.route != current.route {
        causes.push((Reason::ModelSwitch, format!("{} -> {}", before.route, current.route)));
    }
    let idle = sent.saturating_duration_since(previous.sent);
    if idle > CACHE_TTL {
        causes.push((Reason::Expired, format!("{}s since the previous request", idle.as_secs())));
    }
    let compacted = before.compactions != current.compactions;
    if compacted {
        causes.push((Reason::Compaction, String::new()));
    }
    if before.system != current.system {
        causes.push((Reason::SystemChanged, "`pin_system_prompt = true` keeps it stable".into()));
    }
    if before.tools != current.tools {
        let names = |s: &Signature| s.tools.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>();
        let (old, new) = (names(before), names(current));
        let mut changed: Vec<String> = new.iter().filter(|n| !old.contains(n)).map(|n| format!("+{n}")).collect();
        changed.extend(old.iter().filter(|n| !new.contains(n)).map(|n| format!("-{n}")));
        changed.extend(
            current
                .tools
                .iter()
                .filter(|t| before.tools.iter().any(|b| b.0 == t.0 && b.1 != t.1))
                .map(|t| format!("~{}", t.0)),
        );
        let reordered = changed.is_empty();
        let mcp_only = !reordered
            && changed.iter().all(|c| c[1..].starts_with("mcp__") || &c[1..] == crate::deferred::TOOL_SEARCH);
        let reason = if mcp_only { Reason::McpToolsChanged } else { Reason::ToolsChanged };
        let detail = if reordered { "reordered".to_string() } else { changed.join(" ") };
        causes.push((reason, detail));
    }
    let pruned = !compacted && before.elided != current.elided;
    if pruned {
        causes.push((Reason::ContextPruned, format!("{} tool output(s) elided", current.elided)));
    }
    if !compacted && !pruned {
        let first = before
            .messages
            .iter()
            .zip(&current.messages)
            .position(|(a, b)| a != b)
            .or_else(|| (current.messages.len() < before.messages.len()).then_some(current.messages.len()));
        if let Some(i) = first {
            causes.push((Reason::HistoryEdited, format!("message {} of {} differs", i + 1, before.messages.len())));
        }
    }
    if causes.is_empty() {
        return (Reason::Unknown, "the prefix Oxgraft sent is unchanged".into());
    }
    let (reason, detail) = causes.remove(0);
    let also: Vec<&str> = causes.iter().map(|(r, _)| r.as_str()).collect();
    let detail = match (detail.is_empty(), also.is_empty()) {
        (_, true) => detail,
        (true, false) => format!("also {}", also.join(", ")),
        (false, false) => format!("{detail}; also {}", also.join(", ")),
    };
    (reason, detail)
}

/// Watch one top-level request of `session` (GRAFT-0188): count a miss on
/// the session and return its `cache_miss` event.
pub(crate) fn observe(
    session: &mut Session,
    provider: &str,
    request: &CompletionRequest,
    sent: Instant,
    usage: Usage,
) -> Option<Event> {
    let signature = Signature::of(provider, request, session.compactions, session.elided_outputs.len());
    let miss = session.cache_watch.observe(provider, signature, sent, usage)?;
    session.cache_misses += 1;
    if miss.reason.harness_caused() {
        session.harness_cache_misses += 1;
    }
    Some(Event::CacheMiss {
        reason: miss.reason.as_str().into(),
        harness_caused: miss.reason.harness_caused(),
        expected_tokens: miss.expected,
        cached_tokens: miss.cached,
        detail: miss.detail,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxgraft_seams::{Message, ToolSpec};

    fn tool(name: &str) -> ToolSpec {
        ToolSpec { name: name.into(), description: format!("{name} tool"), input_schema: serde_json::json!({}) }
    }

    fn request(model: &str, system: &str, tools: &[&str], messages: &[&str]) -> CompletionRequest {
        CompletionRequest {
            model: model.into(),
            system: system.into(),
            messages: messages.iter().map(|m| Message::user(*m)).collect(),
            tools: tools.iter().map(|t| tool(t)).collect(),
            max_tokens: 100,
            session_id: None,
        }
    }

    fn usage(input: u64, cached: u64) -> Usage {
        Usage { input_tokens: input, output_tokens: 10, cached_input_tokens: cached }
    }

    /// Two requests: the first (input 10k, cached `first_cached`), then
    /// `second` sent `after` later reading `cached`.
    fn pair(second: &CompletionRequest, after: Duration, cached: u64, counts: (u32, usize)) -> Option<Miss> {
        let mut watch = CacheWatch::default();
        let start = Instant::now();
        let first = request("m", "sys", &["read", "edit"], &["a", "b"]);
        assert!(
            watch.observe("anthropic", Signature::of("anthropic", &first, 0, 0), start, usage(10_000, 5_000)).is_none()
        );
        watch.observe(
            "anthropic",
            Signature::of("anthropic", second, counts.0, counts.1),
            start + after,
            usage(12_000, cached),
        )
    }

    const SOON: Duration = Duration::from_secs(10);

    // GRAFT-0188, SPEC-0001 AC105: an append that reads what the previous request left is no miss.
    #[test]
    fn an_append_that_reads_the_cache_is_no_miss() {
        let next = request("m", "sys", &["read", "edit"], &["a", "b", "c"]);
        assert_eq!(pair(&next, SOON, 9_500, (0, 0)), None, "within the floor");
        assert_eq!(pair(&next, SOON, 10_000, (0, 0)), None);
    }

    // GRAFT-0188, SPEC-0001 AC105: a provider that never reports a cache read is never flagged.
    #[test]
    fn a_provider_without_cache_reads_is_never_flagged() {
        let mut watch = CacheWatch::default();
        let t = Instant::now();
        for (i, system) in ["one", "two", "three"].iter().enumerate() {
            let r = request("m", system, &[], &["a"]);
            let at = t + Duration::from_secs(i as u64);
            assert!(watch.observe("ollama", Signature::of("ollama", &r, 0, 0), at, usage(50_000, 0)).is_none());
        }
    }

    // GRAFT-0188, SPEC-0001 AC106: each cause is named; harness-caused ones are flagged.
    #[test]
    fn names_the_cause_of_a_miss() {
        type Case = (CompletionRequest, Duration, (u32, usize), &'static str, bool);
        let cases: [Case; 9] = [
            (request("m", "sys2", &["read", "edit"], &["a", "b", "c"]), SOON, (0, 0), "system_changed", true),
            (request("m", "sys", &["read"], &["a", "b", "c"]), SOON, (0, 0), "tools_changed", true),
            (request("m", "sys", &["edit", "read"], &["a", "b", "c"]), SOON, (0, 0), "tools_changed", true),
            (
                request("m", "sys", &["read", "edit", "mcp__gh__issue"], &["a", "b"]),
                SOON,
                (0, 0),
                "mcp_tools_changed",
                false,
            ),
            (request("m", "sys", &["read", "edit"], &["a", "B", "c"]), SOON, (0, 0), "history_edited", true),
            (
                request("m", "sys", &["read", "edit"], &["a", "b", "c"]),
                Duration::from_secs(400),
                (0, 0),
                "expired",
                false,
            ),
            (request("m2", "sys2", &["read", "edit"], &["a", "b", "c"]), SOON, (0, 0), "model_switch", false),
            (request("m", "sys2", &["read", "edit"], &["summary"]), SOON, (1, 0), "compaction", false),
            (request("m", "sys", &["read", "edit"], &["a", "[elided]", "c"]), SOON, (0, 1), "context_pruned", false),
        ];
        for (next, after, counts, reason, harness) in cases {
            let miss = pair(&next, after, 0, counts).unwrap_or_else(|| panic!("{reason}: no miss"));
            assert_eq!(miss.reason.as_str(), reason, "{miss:?}");
            assert_eq!(miss.reason.harness_caused(), harness, "{reason}");
            assert_eq!((miss.expected, miss.cached), (10_000, 0));
        }
        let unknown = pair(&request("m", "sys", &["read", "edit"], &["a", "b", "c"]), SOON, 2_000, (0, 0)).unwrap();
        assert_eq!(unknown.reason, Reason::Unknown);
        assert!(!unknown.reason.harness_caused());
    }

    // GRAFT-0188, SPEC-0001 AC106: other causes seen at once are listed in the detail.
    #[test]
    fn lists_the_other_causes() {
        let next = request("m", "sys2", &["read", "edit"], &["a", "b", "c"]);
        let miss = pair(&next, Duration::from_secs(600), 0, (0, 0)).unwrap();
        assert_eq!(miss.reason, Reason::Expired);
        assert_eq!(miss.detail, "600s since the previous request; also system_changed");
        let dropped = pair(&request("m", "sys", &["read", "edit"], &["a"]), SOON, 0, (0, 0)).unwrap();
        assert_eq!((dropped.reason, dropped.detail.as_str()), (Reason::HistoryEdited, "message 2 of 2 differs"));
        let tools = pair(&request("m", "sys", &["read", "write"], &["a", "b"]), SOON, 0, (0, 0)).unwrap();
        assert_eq!(tools.detail, "+write -edit");
    }

    // GRAFT-0188: a previous request too small to cache sets no expectation.
    #[test]
    fn a_small_previous_request_sets_no_expectation() {
        let mut watch = CacheWatch::default();
        let t = Instant::now();
        let r = request("m", "sys", &[], &["a"]);
        watch.observe("anthropic", Signature::of("anthropic", &r, 0, 0), t, usage(3_000, 2_000));
        let small = watch.observe("anthropic", Signature::of("anthropic", &r, 0, 0), t, usage(900, 0));
        assert_eq!(small.map(|m| m.reason), Some(Reason::Unknown), "3k expected, none read");
        assert!(watch.observe("anthropic", Signature::of("anthropic", &r, 0, 0), t, usage(5_000, 0)).is_none());
        assert_eq!(floor("openai"), 2_048);
        assert_eq!(floor("gemini"), 3_072);
    }
}

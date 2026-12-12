//! What a request carries whatever the history (the system prompt and the
//! tool definitions), when it is what doesn't fit (GRAFT-0224, SPEC-0006
//! AC438-AC440).

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

use oxgraft_core::{Agent, AgentConfig, Answer, Available, Fixed, Outcome, Profile, Session, Status, Toolkit};
use oxgraft_protocol::Event;
use oxgraft_providers::mock::{Mock, Script};
use oxgraft_seams::{Block, Completion, CompletionRequest, Message, Provider, ProviderError};
use serde_json::json;

struct Ws(PathBuf);

impl Ws {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("oxgraft-fixed-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("AGENTS.md"), "Always run the MARKER-42 check.\n".repeat(200)).unwrap();
        Ws(dir.canonicalize().unwrap())
    }
}

impl Drop for Ws {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn toolkit() -> Toolkit {
    let profile = Profile::from_toml(
        "name = \"test\"\n[strategies]\nedit_format = \"search_replace\"\ncontext = \"pinned_then_in_order\"\napproval = \"allow_all\"\nsandbox = \"none\"\n",
    )
    .unwrap();
    let available = Available {
        edit_formats: oxgraft_strategies::edit_formats(),
        contexts: oxgraft_strategies::contexts(),
        approvals: oxgraft_strategies::approvals(),
        sandboxes: oxgraft_strategies::sandboxes(),
    };
    Toolkit::assemble(profile, available).unwrap()
}

/// The mock provider, counting requests.
struct Counting {
    inner: Mock,
    calls: AtomicUsize,
}

impl Counting {
    fn new(turns: serde_json::Value) -> Self {
        let script: Script = serde_json::from_value(json!({ "turns": turns })).unwrap();
        Counting { inner: Mock::new(script), calls: AtomicUsize::new(0) }
    }
}

impl Provider for Counting {
    fn id(&self) -> &str {
        self.inner.id()
    }
    fn complete(&self, r: &CompletionRequest) -> Result<Completion, ProviderError> {
        self.calls.fetch_add(1, SeqCst);
        self.inner.complete(r)
    }
}

fn run(ws: &Ws, provider: &Counting, config: AgentConfig, session: &mut Session) -> (Outcome, Vec<Event>) {
    let toolkit = toolkit();
    let approver = Fixed(Answer::Yes);
    let mut agent = Agent::new(&toolkit, provider, oxgraft_tools::builtin(), &approver, config);
    agent.sleep = |_| {};
    let _ = ws;
    let mut events = Vec::new();
    let out = agent.run(session, "task", &mut |e| events.push(e.clone()));
    (out, events)
}

fn failed(status: &Status) -> &str {
    match status {
        Status::Failed(reason) => reason,
        other => panic!("expected a failure, got {other:?}"),
    }
}

// SPEC-0006 AC438: an overflow on a new run's first turn is not compacted:
// one request in all (no summary request), and the reason names what is
// large, with the task and the instruction file among the parts.
#[test]
fn a_first_turn_overflow_is_not_compacted_and_names_the_parts() {
    let ws = Ws::new("first");
    let provider = Counting::new(json!([
        {"error": "context_overflow"},
        {"text": "SUMMARY that must never be asked for"},
        {"text": "done"}
    ]));
    let mut session = Session::new("mock", "t", &ws.0);
    let (out, events) = run(&ws, &provider, AgentConfig::new("mock", ws.0.clone()), &mut session);
    let reason = failed(&out.status);
    assert_eq!(provider.calls.load(SeqCst), 1, "{reason}");
    assert!(reason.contains("prompt is too long"), "the provider's error comes first: {reason}");
    assert!(reason.contains("nothing to compact yet"), "{reason}");
    assert!(reason.contains(oxgraft_core::context::FIXED_PART_MARKER), "{reason}");
    assert!(reason.contains("instruction file AGENTS.md ~"), "{reason}");
    assert!(reason.contains("built-in and custom tools ("), "{reason}");
    assert!(reason.contains("the task ~"), "{reason}");
    assert!(!events.iter().any(|e| matches!(e, Event::ContextCompacted { .. })));
    assert!(
        !events.iter().any(|e| matches!(e, Event::Warning { message } if message.contains("compacting and retrying")))
    );
}

// SPEC-0006 AC438: a history with a model reply is compacted as before
// (AC307 and GRAFT-0131 cover the rest of that path).
#[test]
fn a_history_with_a_reply_is_still_compacted() {
    let ws = Ws::new("resumed");
    let provider = Counting::new(json!([
        {"error": "context_overflow"},
        {"text": "SUMMARY: earlier work"},
        {"text": "done"}
    ]));
    let mut session = Session::new("mock", "t", &ws.0);
    session.messages.push(Message::user("earlier"));
    session.messages.push(Message::assistant(vec![Block::text("ok")]));
    let (out, events) = run(&ws, &provider, AgentConfig::new("mock", ws.0.clone()), &mut session);
    assert_eq!(out.status, Status::Done, "{events:?}");
    assert_eq!(provider.calls.load(SeqCst), 3);
    assert!(events.iter().any(|e| matches!(e, Event::ContextCompacted { reason, .. } if reason == "overflow")));
}

// SPEC-0006 AC439: an overflow compaction did not cure, where the system
// prompt and tool definitions are most of the request, says so.
#[test]
fn an_overflow_after_compaction_names_the_fixed_part() {
    let ws = Ws::new("again");
    let provider = Counting::new(json!([
        {"tool_calls": [{"name": "ls", "input": {}}]},
        {"error": "context_overflow"},
        {"text": "SUMMARY: listed files"},
        {"error": "context_overflow"}
    ]));
    let mut session = Session::new("mock", "t", &ws.0);
    let (out, _) = run(&ws, &provider, AgentConfig::new("mock", ws.0.clone()), &mut session);
    let reason = failed(&out.status);
    assert!(reason.contains("the system prompt and tool definitions alone are ~"), "{reason}");
    assert!(reason.contains(oxgraft_core::context::FIXED_PART_MARKER), "{reason}");
    assert!(reason.contains("instruction file AGENTS.md ~"), "{reason}");
    assert_eq!(provider.calls.load(SeqCst), 4);
}

// SPEC-0006 AC440: with a known window, a fixed part of half of it or more
// is warned about once, before the first request; a large window is not.
#[test]
fn a_fixed_part_over_half_the_window_is_warned_about_once() {
    let warnings = |window: u64| {
        let ws = Ws::new(&format!("warn-{window}"));
        let provider = Counting::new(json!([
            {"tool_calls": [{"name": "ls", "input": {}}]},
            {"text": "done"}
        ]));
        let mut config = AgentConfig::new("mock", ws.0.clone());
        config.context_window = Some(window);
        let mut session = Session::new("mock", "t", &ws.0);
        let (out, events) = run(&ws, &provider, config, &mut session);
        assert_eq!(out.status, Status::Done, "{events:?}");
        events
            .iter()
            .filter_map(|e| match e {
                Event::Warning { message } if message.contains("tool definitions alone are") => Some(message.clone()),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let small = warnings(4_000);
    assert_eq!(small.len(), 1, "{small:?}");
    assert!(small[0].contains("of the 4000-token context window"), "{}", small[0]);
    assert!(small[0].contains("instruction file AGENTS.md ~"), "{}", small[0]);
    assert!(small[0].contains("defer_mcp_tools"), "{}", small[0]);
    assert!(warnings(1_000_000).is_empty());
}

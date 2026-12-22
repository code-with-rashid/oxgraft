//! Context compaction against a provider with a real window (SPEC-0006
//! AC320-AC326, review fixes of iterations 670-676).

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};

use oxgraft_core::{Agent, AgentConfig, Answer, Available, Fixed, Profile, Session, Status, Toolkit};
use oxgraft_protocol::Event;
use oxgraft_providers::mock::{Mock, Script};
use oxgraft_seams::{
    Block, Completion, CompletionRequest, ErrorKind, Message, Provider, ProviderError, Role, StopReason, Usage,
};
use serde_json::json;

struct Ws(PathBuf);

impl Ws {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("oxgraft-ctx-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Ws(dir.canonicalize().unwrap())
    }
}

impl Drop for Ws {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn toolkit(context: &str) -> Toolkit {
    let profile = Profile::from_toml(&format!(
        "name = \"t\"\n[strategies]\nedit_format = \"search_replace\"\ncontext = \"{context}\"\napproval = \
         \"allow_all\"\nsandbox = \"none\"\n"
    ))
    .unwrap();
    let available = Available {
        edit_formats: oxgraft_strategies::edit_formats(),
        contexts: oxgraft_strategies::contexts(),
        approvals: oxgraft_strategies::approvals(),
        sandboxes: oxgraft_strategies::sandboxes(),
    };
    Toolkit::assemble(profile, available).unwrap()
}

fn script(turns: serde_json::Value) -> Script {
    serde_json::from_value(json!({ "turns": turns })).unwrap()
}

/// Like a real provider with a fixed window: a request whose messages are
/// over `limit` estimated tokens is refused as a context overflow (the
/// scripted turn is not used), and so is a tool call without its result
/// right after it (as Anthropic does). With `summaries`, a compaction summary
/// request that fits is answered without using the script.
struct Windowed {
    inner: Mock,
    limit: usize,
    calls: AtomicUsize,
    overflows: AtomicUsize,
    cancel_on_call: Option<(usize, Arc<AtomicBool>)>,
    summaries: bool,
}

impl Windowed {
    fn new(limit: usize, turns: serde_json::Value) -> Self {
        Windowed {
            inner: Mock::new(script(turns)),
            limit,
            calls: AtomicUsize::new(0),
            overflows: AtomicUsize::new(0),
            cancel_on_call: None,
            summaries: false,
        }
    }
}

fn orphan(messages: &[Message]) -> Option<String> {
    for (i, m) in messages.iter().enumerate() {
        for (id, _, _) in m.tool_uses() {
            let answered = messages.get(i + 1).is_some_and(|n| {
                n.role == Role::User
                    && n.content.iter().any(|b| matches!(b, Block::ToolResult { tool_use_id, .. } if tool_use_id == id))
            });
            if !answered {
                return Some(id.to_string());
            }
        }
    }
    None
}

impl Provider for Windowed {
    fn id(&self) -> &str {
        self.inner.id()
    }

    fn complete(&self, r: &CompletionRequest) -> Result<Completion, ProviderError> {
        let n = self.calls.fetch_add(1, SeqCst) + 1;
        if let Some((at, cancel)) = &self.cancel_on_call
            && *at == n
        {
            cancel.store(true, SeqCst);
            return Err(ProviderError::new("mock", ErrorKind::Transient, "connection reset"));
        }
        if let Some(id) = orphan(&r.messages) {
            return Err(ProviderError::new(
                "mock",
                ErrorKind::BadRequest,
                format!("tool_use ids were found without tool_result blocks immediately after: {id}"),
            ));
        }
        let size: usize = r.messages.iter().map(|m| serde_json::to_string(m).unwrap().len()).sum::<usize>() / 4;
        if size > self.limit {
            self.overflows.fetch_add(1, SeqCst);
            return Err(ProviderError::new(
                "mock",
                ErrorKind::BadRequest,
                format!("prompt is too long: {size} tokens > {} maximum", self.limit),
            ));
        }
        if self.summaries && r.messages.last().is_some_and(|m| m.text().contains("Write a handover summary")) {
            return Ok(Completion {
                content: vec![Block::text("SUMMARY: work so far")],
                stop: StopReason::EndTurn,
                usage: Usage { input_tokens: size as u64, output_tokens: 10, cached_input_tokens: 0 },
            });
        }
        self.inner.complete(r)
    }
}

fn compacted(events: &[Event]) -> Vec<(String, u64, u64)> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::ContextCompacted { reason, tokens_before, tokens_after, .. } => {
                Some((reason.clone(), *tokens_before, *tokens_after))
            }
            _ => None,
        })
        .collect()
}

fn warnings(events: &[Event]) -> Vec<String> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::Warning { message } => Some(message.clone()),
            _ => None,
        })
        .collect()
}

const LOG_LINE: &str = "error: something failed at line 42\n";

// SPEC-0006 AC320: with trace_compaction, a large task is in the compacted
// first message once (core puts it in front; the trace points to it), so the
// compaction makes the history smaller.
#[test]
fn trace_compaction_keeps_one_copy_of_a_large_task() {
    let ws = Ws::new("ac320");
    let toolkit = toolkit("trace_compaction");
    let provider = Mock::new(script(json!([])));
    let approver = Fixed(Answer::Yes);
    let agent =
        Agent::new(&toolkit, &provider, oxgraft_tools::builtin(), &approver, AgentConfig::new("mock", ws.0.clone()));
    let mut session = Session::new("mock", "t", &ws.0);
    session.latest_task = Some(format!("Fix the failing build. Here is the log:\n{}", LOG_LINE.repeat(1_200)));
    session.messages.push(Message::user(session.latest_task.clone().unwrap()));
    for i in 0..10 {
        let id = format!("r{i}");
        session.messages.push(Message::assistant(vec![
            Block::text(format!("reading f{i}")),
            Block::ToolUse { id: id.clone(), name: "read".into(), input: json!({"path": format!("f{i}.txt")}) },
        ]));
        session
            .messages
            .push(Message { role: Role::User, content: vec![Block::tool_result(id, "y".repeat(2_000), false)] });
    }
    let mut events = Vec::new();
    assert!(agent.compact_session(&mut session, &mut |e| events.push(e.clone())));
    let c = compacted(&events);
    assert!(c[0].2 < c[0].1, "the compaction grew the history: {c:?}");
    let first = session.messages[0].text();
    assert_eq!(first.matches(LOG_LINE).count(), 1_200, "the task once");
    assert!(first.contains("- User: (the request stated at the top of this message)"), "{first}");
}

// SPEC-0006 AC320: a run with a task that is most of the window finishes:
// a trace that would not make the history smaller is not used, and the
// model summary is asked for instead.
#[test]
fn a_large_task_with_trace_compaction_finishes() {
    let ws = Ws::new("ac320b");
    for i in 0..8 {
        std::fs::write(ws.0.join(format!("f{i}.txt")), format!("{}\n", "z".repeat(99)).repeat(60)).unwrap();
    }
    let toolkit = toolkit("trace_compaction");
    let turns: Vec<_> = (0..8)
        .map(|i| json!({"tool_calls": [{"name": "read", "input": {"path": format!("f{i}.txt")}}]}))
        .chain([json!({"text": "done"})])
        .collect();
    let mut provider = Windowed::new(20_000, json!(turns));
    provider.summaries = true;
    let approver = Fixed(Answer::Yes);
    let mut config = AgentConfig::new("mock", ws.0.clone());
    config.context_window = Some(20_000);
    let mut agent = Agent::new(&toolkit, &provider, oxgraft_tools::builtin(), &approver, config);
    agent.sleep = |_| {};
    let task = format!("Fix the failing build. Log:\n{}", LOG_LINE.repeat(1_100));
    let mut session = Session::new("mock", "t", &ws.0);
    let mut events = Vec::new();
    let out = agent.run(&mut session, &task, &mut |e| events.push(e.clone()));
    assert_eq!(out.status, Status::Done, "{:?} {:#?}", compacted(&events), warnings(&events));
    for (_, before, after) in compacted(&events) {
        assert!(after < before, "{:?}", compacted(&events));
    }
    assert!(
        warnings(&events).iter().any(|w| w.starts_with("ignored a model-free compaction: it would not make")),
        "{:#?}",
        warnings(&events)
    );
}

// SPEC-0006 AC321: an overflow caused by the newest tool results is
// recovered: the summary request cuts those results short, the summary
// replaces the history, and the run goes on.
#[test]
fn an_overflow_from_the_latest_batch_is_recovered() {
    let ws = Ws::new("ac321");
    for i in 0..4 {
        std::fs::write(ws.0.join(format!("big{i}.txt")), format!("{}\n", "q".repeat(100)).repeat(270)).unwrap();
    }
    let calls: Vec<_> = (0..4).map(|i| json!({"name": "read", "input": {"path": format!("big{i}.txt")}})).collect();
    let provider = Windowed::new(
        20_000,
        json!([
            {"text": "reading", "tool_calls": calls},
            {"text": "SUMMARY: read four files"},
            {"text": "done"}
        ]),
    );
    let toolkit = toolkit("pinned_then_in_order");
    let approver = Fixed(Answer::Yes);
    let mut config = AgentConfig::new("mock", ws.0.clone());
    config.context_window = Some(20_000);
    let mut agent = Agent::new(&toolkit, &provider, oxgraft_tools::builtin(), &approver, config);
    agent.sleep = |_| {};
    let mut session = Session::new("mock", "t", &ws.0);
    let mut events = Vec::new();
    let out = agent.run(&mut session, "summarise the four files", &mut |e| events.push(e.clone()));
    assert_eq!(out.status, Status::Done, "{:#?}", warnings(&events));
    assert_eq!(out.final_text, "done");
    assert_eq!(compacted(&events).len(), 1);
    assert!(session.messages[0].text().contains("SUMMARY: read four files"));
}

// SPEC-0006 AC322: Ctrl-C while the overflow compaction's summary request
// is failing ends the run interrupted by the user, not failed.
#[test]
fn ctrl_c_during_overflow_compaction_is_an_interruption() {
    let ws = Ws::new("ac322");
    let mut config = AgentConfig::new("mock", ws.0.clone());
    config.context_window = Some(200_000);
    let mut provider = Windowed::new(1_000_000, json!([{"error": "context_overflow"}, {"text": "never"}]));
    provider.cancel_on_call = Some((2, config.cancel.clone()));
    let toolkit = toolkit("pinned_then_in_order");
    let approver = Fixed(Answer::Yes);
    let mut agent = Agent::new(&toolkit, &provider, oxgraft_tools::builtin(), &approver, config);
    agent.sleep = |_| {};
    let mut session = Session::new("mock", "t", &ws.0);
    session.messages.push(Message::user("earlier"));
    session.messages.push(Message::assistant(vec![Block::text("ok")]));
    let out = agent.run(&mut session, "task", &mut |_| {});
    assert_eq!(out.status, Status::Stopped("interrupted by the user".into()));
}

// SPEC-0006 AC323: a manual /compact in a chat puts the latest run's task
// in front, says it may be done, and not the first run's task.
#[test]
fn manual_compact_uses_the_latest_task() {
    let ws = Ws::new("ac323");
    let provider = Mock::new(script(json!([
        {"text": "Renamed foo."},
        {"text": "Added tests for bar."},
        {"text": "SUMMARY-TEXT"}
    ])));
    let toolkit = toolkit("pinned_then_in_order");
    let approver = Fixed(Answer::Yes);
    let agent =
        Agent::new(&toolkit, &provider, oxgraft_tools::builtin(), &approver, AgentConfig::new("mock", ws.0.clone()));
    let mut session = Session::new("mock", "t", &ws.0);
    assert_eq!(agent.run(&mut session, "TASK-A: rename foo", &mut |_| {}).status, Status::Done);
    assert_eq!(agent.run(&mut session, "TASK-B: add tests for bar", &mut |_| {}).status, Status::Done);
    assert!(agent.compact_session(&mut session, &mut |_| {}));
    let first = session.messages[0].text();
    assert!(
        first.starts_with("[The latest request in this session (it may already be done):]\nTASK-B: add tests for bar"),
        "{first}"
    );
    assert!(!first.contains("TASK-A"), "{first}");
    assert!(
        first.ends_with("If that request is already done, do not start it again: wait for the user's next message.")
    );
}

// SPEC-0006 AC323: a session saved before the latest task was kept uses the
// latest user request in its history.
#[test]
fn manual_compact_of_an_older_session_uses_the_latest_request() {
    let ws = Ws::new("ac323b");
    let provider = Mock::new(script(json!([{"text": "SUMMARY-TEXT"}])));
    let toolkit = toolkit("pinned_then_in_order");
    let approver = Fixed(Answer::Yes);
    let agent =
        Agent::new(&toolkit, &provider, oxgraft_tools::builtin(), &approver, AgentConfig::new("mock", ws.0.clone()));
    let mut session = Session::new("mock", "t", &ws.0);
    session.messages.push(Message::user("TASK-A: rename foo"));
    session.messages.push(Message::assistant(vec![Block::text("Renamed foo.")]));
    session.messages.push(Message::user("TASK-B: add tests for bar"));
    session.messages.push(Message::assistant(vec![Block::ToolUse {
        id: "c1".into(),
        name: "ls".into(),
        input: json!({}),
    }]));
    session.messages.push(Message { role: Role::User, content: vec![Block::tool_result("c1", "bar.rs", false)] });
    assert!(agent.compact_session(&mut session, &mut |_| {}));
    let first = session.messages[0].text();
    assert!(first.contains("TASK-B") && !first.contains("TASK-A"), "{first}");
}

// SPEC-0006 AC324: with trace_compaction and the file lists, each round
// carries one (the latest) set of file lists, and the first message stays
// bounded however many rounds there are.
#[test]
fn repeated_trace_compaction_stays_bounded() {
    let ws = Ws::new("ac324");
    let toolkit = toolkit("trace_compaction");
    let provider = Mock::new(script(json!([])));
    let approver = Fixed(Answer::Yes);
    let mut config = AgentConfig::new("mock", ws.0.clone());
    config.compaction_file_lists = true;
    config.checkpoints = false;
    let agent = Agent::new(&toolkit, &provider, oxgraft_tools::builtin(), &approver, config);
    let mut session = Session::new("mock", "t", &ws.0);
    session.latest_task = Some("TASKMARK".into());
    session.messages.push(Message::user("TASKMARK"));
    let add = |s: &mut Session, from: usize| {
        for i in from..from + 10 {
            let id = format!("r{i}");
            s.messages.push(Message::assistant(vec![
                Block::text(format!("reading f{i}")),
                Block::ToolUse {
                    id: id.clone(),
                    name: "read".into(),
                    input: json!({"path": format!("f{}.txt", i % 7)}),
                },
            ]));
            s.messages
                .push(Message { role: Role::User, content: vec![Block::tool_result(id, "y".repeat(2_000), false)] });
        }
    };
    add(&mut session, 0);
    let mut sizes = Vec::new();
    for round in 0..30 {
        assert!(agent.compact_session(&mut session, &mut |_| {}), "round {round}");
        let first = session.messages[0].text();
        assert_eq!(first.matches("<read-files>").count(), 1, "round {round}: {first}");
        assert_eq!(first.matches("TASKMARK").count(), 1, "round {round}: {first}");
        sizes.push(first.len());
        add(&mut session, 100 * (round + 1));
    }
    let max = *sizes.iter().max().unwrap();
    assert!(max < 12_000, "first-message bytes per round: {sizes:?}");
}

// SPEC-0006 AC325: with summary_with_trace_fallback, Ctrl-C during the
// summary request leaves the history as it was (no trace).
#[test]
fn ctrl_c_during_the_summary_does_not_trace() {
    let ws = Ws::new("ac325");
    let toolkit = toolkit("summary_with_trace_fallback");
    let config = AgentConfig::new("mock", ws.0.clone());
    let mut provider = Windowed::new(1_000_000, json!([]));
    provider.cancel_on_call = Some((1, config.cancel.clone()));
    let approver = Fixed(Answer::Yes);
    let mut agent = Agent::new(&toolkit, &provider, oxgraft_tools::builtin(), &approver, config);
    agent.sleep = |_| {};
    let mut session = Session::new("mock", "t", &ws.0);
    session.messages.push(Message::user("task"));
    for i in 0..10 {
        let id = format!("r{i}");
        session.messages.push(Message::assistant(vec![Block::ToolUse {
            id: id.clone(),
            name: "ls".into(),
            input: json!({"path": format!("d{i}")}),
        }]));
        session.messages.push(Message { role: Role::User, content: vec![Block::tool_result(id, "y", false)] });
    }
    let before = session.messages.clone();
    assert!(!agent.compact_session(&mut session, &mut |_| {}));
    assert_eq!(session.messages, before);
}

// SPEC-0006 AC326: /compact on a resumed session whose last message is an
// unanswered tool call closes the call first, so the summary request is valid.
#[test]
fn manual_compact_repairs_an_unanswered_tool_call() {
    let ws = Ws::new("ac326");
    let provider = Windowed::new(1_000_000, json!([{"text": "SUMMARY"}]));
    let toolkit = toolkit("pinned_then_in_order");
    let approver = Fixed(Answer::Yes);
    let agent =
        Agent::new(&toolkit, &provider, oxgraft_tools::builtin(), &approver, AgentConfig::new("mock", ws.0.clone()));
    let mut session = Session::new("mock", "t", &ws.0);
    session.messages.push(Message::user("task"));
    session.messages.push(Message::assistant(vec![Block::ToolUse {
        id: "c1".into(),
        name: "ls".into(),
        input: json!({}),
    }]));
    let mut events = Vec::new();
    let ok = agent.compact_session(&mut session, &mut |e| events.push(e.clone()));
    assert!(ok, "{:?}", warnings(&events));
    assert!(warnings(&events).iter().any(|w| w.starts_with("closed 1 unanswered tool call")));
    assert!(session.messages[0].text().contains("SUMMARY"));
}

// SPEC-0006 AC320: with trace_compaction and saved notes, the compacted
// first message holds the opening notes block once (core carries it; the
// trace leaves it out) and the task once.
#[test]
fn trace_compaction_keeps_the_opening_notes_once() {
    let ws = Ws::new("ac320-notes");
    let store = ws.0.with_extension("memory.json");
    let memory = oxgraft_core::memory::Memory::at(store.clone(), "global");
    memory.add("user prefers tabs").unwrap();
    let toolkit = toolkit("trace_compaction");
    let provider = Mock::new(script(json!([{"text": "first answer"}])));
    let approver = Fixed(Answer::Yes);
    let mut config = AgentConfig::new("mock", ws.0.clone());
    config.memory = Some(memory);
    let agent = Agent::new(&toolkit, &provider, oxgraft_tools::builtin(), &approver, config);
    let mut session = Session::new("mock", "t", &ws.0);
    assert_eq!(agent.run(&mut session, "a question", &mut |_| {}).status, Status::Done);
    for i in 0..10 {
        let id = format!("r{i}");
        session.messages.push(Message::assistant(vec![
            Block::text(format!("reading f{i}")),
            Block::ToolUse { id: id.clone(), name: "read".into(), input: json!({"path": format!("f{i}.txt")}) },
        ]));
        session
            .messages
            .push(Message { role: Role::User, content: vec![Block::tool_result(id, "y".repeat(2_000), false)] });
    }
    assert!(agent.compact_session(&mut session, &mut |_| {}));
    let first = session.messages[0].text();
    assert!(first.contains("recorded without a model call"), "{first}");
    assert_eq!(first.matches("<user_notes").count(), 1, "{first}");
    assert_eq!(first.matches("user prefers tabs").count(), 1, "{first}");
    assert_eq!(first.matches("a question").count(), 1, "{first}");
    let _ = std::fs::remove_file(&store);
}

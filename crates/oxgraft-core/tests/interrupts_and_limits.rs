//! Ctrl-C, run limits and the run's bookkeeping in the agent loop
//! (SPEC-0006 AC300-AC308, review fixes of iterations 589-594).

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};

use oxgraft_core::{Agent, AgentConfig, Answer, Available, Fixed, Outcome, Profile, Session, Status, Toolkit};
use oxgraft_protocol::Event;
use oxgraft_providers::mock::{Mock, Script};
use oxgraft_seams::{Completion, CompletionRequest, Provider, ProviderError};
use serde_json::json;

struct Ws(PathBuf);

impl Ws {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("oxgraft-limits-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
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

fn script(turns: serde_json::Value) -> Script {
    serde_json::from_value(json!({ "turns": turns })).unwrap()
}

/// A provider that counts requests and may set the cancel flag (Ctrl-C)
/// while the first request is in flight.
struct Counting {
    inner: Mock,
    calls: AtomicUsize,
    cancel_on_first: Option<Arc<AtomicBool>>,
}

impl Counting {
    fn new(turns: serde_json::Value) -> Self {
        Counting { inner: Mock::new(script(turns)), calls: AtomicUsize::new(0), cancel_on_first: None }
    }
    fn calls(&self) -> usize {
        self.calls.load(SeqCst)
    }
}

impl Provider for Counting {
    fn id(&self) -> &str {
        self.inner.id()
    }
    fn complete(&self, r: &CompletionRequest) -> Result<Completion, ProviderError> {
        self.calls.fetch_add(1, SeqCst);
        if let Some(cancel) = &self.cancel_on_first {
            cancel.store(true, SeqCst);
        }
        self.inner.complete(r)
    }
}

/// Run `task` against `provider` in `ws`; `on_event` sees each event with
/// the run's cancel flag.
fn run(
    ws: &Ws,
    provider: &dyn Provider,
    config: AgentConfig,
    on_event: &mut dyn FnMut(&Event, &AtomicBool),
) -> (Outcome, Vec<Event>, Session) {
    let toolkit = toolkit();
    let approver = Fixed(Answer::Yes);
    let cancel = config.cancel.clone();
    let mut agent = Agent::new(&toolkit, provider, oxgraft_tools::builtin(), &approver, config);
    agent.sleep = |_| {};
    let mut session = Session::new("mock", "test", &ws.0);
    let mut events = Vec::new();
    let out = agent.run(&mut session, "task", &mut |e| {
        on_event(e, &cancel);
        events.push(e.clone());
    });
    (out, events, session)
}

fn go(name: &str, configure: &dyn Fn(&mut AgentConfig), turns: serde_json::Value) -> (Status, Vec<Event>, Session) {
    let ws = Ws::new(name);
    let provider = Mock::new(script(turns));
    let mut config = AgentConfig::new("mock", ws.0.clone());
    configure(&mut config);
    let (out, events, session) = run(&ws, &provider, config, &mut |_, _| {});
    (out.status, events, session)
}

fn interrupted() -> Status {
    Status::Stopped("interrupted by the user".into())
}

// SPEC-0006 AC300: Ctrl-C while a request is failing ends the retries: one
// request, and the run stops as interrupted.
#[test]
fn ctrl_c_during_a_failing_request_stops_the_retries() {
    let ws = Ws::new("retry-cancel");
    let mut turns: Vec<_> = (0..5).map(|_| json!({"error": "transient"})).collect();
    turns.push(json!({"text": "hi"}));
    let config = AgentConfig::new("mock", ws.0.clone());
    let mut provider = Counting::new(json!(turns));
    provider.cancel_on_first = Some(config.cancel.clone());
    let (out, _, _) = run(&ws, &provider, config, &mut |_, _| {});
    assert_eq!(provider.calls(), 1, "status {:?}", out.status);
    assert_eq!(out.status, interrupted());
}

// SPEC-0006 AC301: Ctrl-C during a tool call leaves no work after the turn:
// the threshold compaction (a summary request) doesn't run.
#[test]
fn ctrl_c_mid_tool_does_not_compact() {
    let ws = Ws::new("ctrlc-compact");
    let provider = Counting::new(json!([
        {"text": "y".repeat(4_000), "tool_calls": [{"name": "ls", "input": {"path": "."}}]},
        {"text": "summary of the work so far"},
        {"text": "unused"}
    ]));
    let mut config = AgentConfig::new("mock", ws.0.clone());
    config.context_window = Some(1_000);
    let (out, events, _) = run(&ws, &provider, config, &mut |e, cancel| {
        if matches!(e, Event::ToolCall { .. }) {
            cancel.store(true, SeqCst);
        }
    });
    assert_eq!(provider.calls(), 1, "{:?}", out.status);
    assert!(!events.iter().any(|e| matches!(e, Event::ContextCompacted { .. })));
    assert_eq!(out.status, interrupted());
}

// SPEC-0006 AC301: ... nor the automatic verify command, which would record
// a failed check the model never sees.
#[cfg(unix)]
#[test]
fn ctrl_c_mid_tool_does_not_run_the_verify_command() {
    let ws = Ws::new("ctrlc-verify");
    let marker = ws.0.join("verified");
    let provider = Counting::new(json!([
        {"tool_calls": [{"name": "write", "input": {"path": "b.txt", "content": "two\n"}}]},
        {"text": "unused"}
    ]));
    let mut config = AgentConfig::new("mock", ws.0.clone());
    config.verify_command = Some(format!("touch {}", marker.display()));
    let (out, _, session) = run(&ws, &provider, config, &mut |e, cancel| {
        if matches!(e, Event::ToolResult { .. }) {
            cancel.store(true, SeqCst);
        }
    });
    assert_eq!(out.status, interrupted());
    assert!(!marker.exists(), "the verify command ran after Ctrl-C");
    let last = session.messages.last().unwrap();
    assert!(!last.text().contains("Automatic check"), "{:?}", last.text());
    assert_eq!(provider.calls(), 1);
}

// SPEC-0006 AC302: Ctrl-C while the final answer arrives with an open todo
// item: the answer stands (as SPEC-0003 AC91 gives for the checklist), and no
// reminder the model never sees is appended.
#[test]
fn ctrl_c_on_the_final_answer_with_an_open_todo_keeps_the_answer() {
    let ws = Ws::new("todo-ctrlc");
    let provider = Counting::new(json!([
        {"tool_calls": [{"name": "todo", "input": {"items": [{"text": "write docs", "status": "pending"}]}}]},
        {"text": "Done."},
        {"text": "unused"}
    ]));
    let config = AgentConfig::new("mock", ws.0.clone());
    let (out, _, session) = run(&ws, &provider, config, &mut |e, cancel| {
        if matches!(e, Event::Message { text, .. } if text == "Done.") {
            cancel.store(true, SeqCst);
        }
    });
    let last = session.messages.last().unwrap().text();
    assert_eq!(out.status, Status::Done, "last message: {last:?}");
    assert_eq!(out.final_text, "Done.");
    assert_eq!(last, "Done.");
    assert_eq!(provider.calls(), 2);
}

// SPEC-0006 AC302: with an output schema, an answer that doesn't match ends
// the run stopped (fail closed) without asking again; a reply cut off at
// max_tokens is not continued and ends interrupted.
#[test]
fn ctrl_c_on_a_final_answer_never_asks_again() {
    let ws = Ws::new("schema-ctrlc");
    let provider = Counting::new(json!([{"text": "not json"}, {"text": "{}"}]));
    let mut config = AgentConfig::new("mock", ws.0.clone());
    config.output_schema = Some(json!({"type": "object"}));
    let (out, _, session) = run(&ws, &provider, config, &mut |e, cancel| {
        if matches!(e, Event::Message { .. }) {
            cancel.store(true, SeqCst);
        }
    });
    assert!(matches!(&out.status, Status::Stopped(r) if r.contains("output schema")), "{:?}", out.status);
    assert_eq!(session.messages.last().unwrap().text(), "not json");
    assert_eq!(provider.calls(), 1);

    let ws = Ws::new("cutoff-ctrlc");
    let provider = Counting::new(json!([{"text": "half an answ", "stop": "max_tokens"}, {"text": "er"}]));
    let config = AgentConfig::new("mock", ws.0.clone());
    let (out, _, session) = run(&ws, &provider, config, &mut |e, cancel| {
        if matches!(e, Event::Message { .. }) {
            cancel.store(true, SeqCst);
        }
    });
    assert_eq!(out.status, interrupted());
    assert_eq!(session.messages.last().unwrap().text(), "half an answ");
    assert_eq!(provider.calls(), 1);
}

fn many_ls(n: usize) -> Vec<serde_json::Value> {
    (0..n).map(|i| json!({"name": "ls", "input": {"path": format!("./{}", ".".repeat(i % 2))}})).collect()
}

// SPEC-0006 AC303: 44 valid calls in one turn: the 12 past the per-turn cap
// are refused by the harness, which is no mistake of the model's.
#[test]
fn per_turn_cap_refusals_are_not_mistakes() {
    let (status, _, _) = go("cap-mistakes", &|_| {}, json!([{"tool_calls": many_ls(44)}, {"text": "x"}]));
    assert_eq!(status, Status::Done);
}

// SPEC-0006 AC303: Ctrl-C in a turn with 14 calls is reported as the
// interrupt, not as "12 consecutive tool errors", and no mistake nudge is
// added; the same with the parallel batch.
#[test]
fn ctrl_c_in_a_long_turn_reports_the_interrupt() {
    for parallel in [false, true] {
        let ws = Ws::new(&format!("ctrlc-mistakes-{parallel}"));
        let provider = Counting::new(json!([{"tool_calls": many_ls(14)}, {"text": "x"}]));
        let mut config = AgentConfig::new("mock", ws.0.clone());
        config.parallel_reads = parallel;
        let (out, _, session) = run(&ws, &provider, config, &mut |e, cancel| {
            if matches!(e, Event::ToolCall { .. }) {
                cancel.store(true, SeqCst);
            }
        });
        assert_eq!(out.status, interrupted(), "parallel {parallel}");
        assert!(!session.messages.last().unwrap().text().contains("tool calls in a row have failed"));
    }
}

// SPEC-0006 AC304 (SPEC-0003 AC99): reads run as a parallel batch after the
// pre-finish checklist withdraw the earlier answer as sequential ones do.
#[test]
fn parallel_reads_after_the_checklist_withdraw_the_earlier_answer() {
    let two_reads = json!({"tool_calls": [
        {"name": "read", "input": {"path": "b.txt"}},
        {"name": "read", "input": {"path": "a.txt"}}
    ]});
    let run = |name: &str, parallel: bool| {
        go(
            name,
            &|c| {
                c.finish_checklist = Some(oxgraft_core::finish_checklist::Checklist::BuiltIn);
                c.max_turns = 4;
                c.parallel_reads = parallel;
            },
            json!([
                {"tool_calls": [{"name": "write", "input": {"path": "b.txt", "content": "two\n"}}]},
                {"text": "Done."},
                two_reads.clone(),
                two_reads.clone()
            ]),
        )
        .0
    };
    let seq = run("cl-seq", false);
    assert_eq!(seq, Status::Stopped("reached max turns (4)".into()));
    assert_eq!(run("cl-par", true), seq);
}

// SPEC-0006 AC305: what a subagent spends counts toward its parent run's
// usage and `max_session_tokens`, once in the session's totals.
#[test]
fn subagent_tokens_count_toward_the_run_budget() {
    let ws = Ws::new("sub-budget");
    let provider = Counting::new(json!([
        {"tool_calls": [{"name": "task", "input": {"description": "d", "prompt": "look"}}]},
        // the subagent (~2,000 output tokens in the mock)
        {"text": "x".repeat(8_000), "tool_calls": [{"name": "ls", "input": {"path": "."}}]},
        {"text": "report"},
        // the parent, which should not get this far
        {"tool_calls": [{"name": "ls", "input": {"path": "."}}]},
        {"text": "done"}
    ]));
    let mut config = AgentConfig::new("mock", ws.0.clone());
    config.subagents = true;
    config.max_session_tokens = Some(3_000);
    let (out, events, session) = run(&ws, &provider, config, &mut |_, _| {});
    let session_total: u64 = session.usage_by_model.values().map(|u| u.input_tokens + u.output_tokens).sum();
    let run_total = out.usage.input_tokens + out.usage.output_tokens;
    assert!(session_total > 3_000, "the subagent did spend past the budget: {session_total}");
    assert_eq!(out.status, Status::Stopped("token budget exhausted (3000 tokens)".into()));
    assert_eq!(provider.calls(), 3);
    // One run, so the run's usage is the session's: nothing counted twice.
    assert_eq!(run_total, session_total);
    let finished = events.iter().rev().find_map(|e| match e {
        Event::SessionFinished { input_tokens, output_tokens, .. } => Some(input_tokens + output_tokens),
        _ => None,
    });
    assert_eq!(finished, Some(session_total));
}

// SPEC-0006 AC305: the subagent gets only what is left of its parent's
// budget, so one subagent can't spend a whole budget of its own.
#[test]
fn a_subagent_gets_what_is_left_of_the_budget() {
    let ws = Ws::new("sub-left");
    let long = "x".repeat(8_000);
    let provider = Counting::new(json!([
        // the parent spends ~2,000 tokens, then starts a subagent
        {"text": long, "tool_calls": [{"name": "task", "input": {"description": "d", "prompt": "look"}}]},
        // the subagent: its second request would be past what the parent left
        {"text": long, "tool_calls": [{"name": "ls", "input": {"path": "."}}]},
        {"text": long, "tool_calls": [{"name": "ls", "input": {"path": "."}}]},
        {"text": "report"},
        {"text": "done"}
    ]));
    let mut config = AgentConfig::new("mock", ws.0.clone());
    config.subagents = true;
    config.max_session_tokens = Some(3_000);
    let (out, events, _) = run(&ws, &provider, config, &mut |_, _| {});
    let task_result = events.iter().find_map(|e| match e {
        Event::ToolResult { output, .. } if output.contains("subagent stopped early") => Some(output.clone()),
        _ => None,
    });
    assert!(task_result.is_some_and(|o| o.contains("token budget exhausted")), "{events:?}");
    assert_eq!(out.status, Status::Stopped("token budget exhausted (3000 tokens)".into()));
    assert_eq!(provider.calls(), 2);
}

// SPEC-0006 AC307: a context overflow on the last turn compacts and sends
// the request again within that turn, instead of paying for the summary and
// ending "reached max turns". The last turn follows a model reply: with none
// yet there is nothing to compact (AC438, GRAFT-0224).
#[test]
fn an_overflow_on_the_last_turn_is_retried_within_it() {
    let ws = Ws::new("overflow-last");
    let provider = Counting::new(json!([
        {"tool_calls": [{"name": "ls", "input": {}}]},
        {"error": "context_overflow"},
        {"text": "summary"},
        {"text": "the answer"}
    ]));
    let mut config = AgentConfig::new("mock", ws.0.clone());
    config.max_turns = 2;
    let (out, _, _) = run(&ws, &provider, config, &mut |_, _| {});
    assert_eq!(out.status, Status::Done, "calls {}", provider.calls());
    assert_eq!(out.final_text, "the answer");
    assert_eq!(provider.calls(), 4);
}

// SPEC-0006 AC307: so is a request whose raised output limit the provider
// rejected, once, with the configured limit.
#[test]
fn a_rejected_raised_limit_on_the_last_turn_is_retried_within_it() {
    let (status, _, session) = go(
        "raised-last",
        &|c| c.max_turns = 2,
        json!([
            {"text": "", "stop": "max_tokens"},
            {"error": "max_tokens_too_large"},
            {"text": "the answer"}
        ]),
    );
    assert_eq!(status, Status::Done);
    assert_eq!(session.messages.last().unwrap().text(), "the answer");
}

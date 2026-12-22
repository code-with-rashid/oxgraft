//! Replies the provider reports as cut off (SPEC-0001 AC131, AC132): the
//! real response parsers feed the agent loop, so a stop reason mapped wrong
//! shows up as a tool call that ran.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Mutex;

use oxgraft_core::{Agent, AgentConfig, Answer, Available, Fixed, Profile, Session, Toolkit};
use oxgraft_protocol::Event;
use oxgraft_seams::{Block, Completion, CompletionRequest, Provider, ProviderError, StopReason, Usage};
use serde_json::{Value, json};

struct Ws(PathBuf);

impl Ws {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("oxgraft-cutoff-{name}-{}", std::process::id()));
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

/// Serves `first`, then a plain "done" answer; counts the requests.
struct Replay {
    replies: Mutex<VecDeque<Completion>>,
    requests: Mutex<usize>,
}

impl Provider for Replay {
    fn id(&self) -> &str {
        "replay"
    }
    fn complete(&self, _: &CompletionRequest) -> Result<Completion, ProviderError> {
        *self.requests.lock().unwrap() += 1;
        Ok(self.replies.lock().unwrap().pop_front().unwrap_or_else(|| Completion {
            content: vec![Block::Text { text: "done".into() }],
            stop: StopReason::EndTurn,
            usage: Usage::default(),
        }))
    }
}

/// Run one task whose first reply is `first`. Returns whether `a.txt` was
/// written, the number of requests and the events.
fn run(name: &str, first: Completion) -> (bool, usize, Vec<Event>) {
    let ws = Ws::new(name);
    let provider = Replay { replies: Mutex::new(VecDeque::from([first])), requests: Mutex::new(0) };
    let toolkit = toolkit();
    let approver = Fixed(Answer::Yes);
    let config = AgentConfig::new("replay", ws.0.clone());
    let mut agent = Agent::new(&toolkit, &provider, oxgraft_tools::builtin(), &approver, config);
    agent.sleep = |_| {};
    let mut session = Session::new("replay", "test", &ws.0);
    let mut events = Vec::new();
    agent.run(&mut session, "task", &mut |e| events.push(e.clone()));
    let written = ws.0.join("a.txt").exists();
    let requests = *provider.requests.lock().unwrap();
    (written, requests, events)
}

fn write_call(id: &str, arguments: &str) -> Value {
    json!({"id": id, "type": "function", "function": {"name": "write", "arguments": arguments}})
}

fn refused_as_cut_off(events: &[Event]) -> bool {
    events
        .iter()
        .any(|e| matches!(e, Event::ToolResult { ok: false, output, .. } if output.contains("output token limit")))
}

fn re_asked(events: &[Event]) -> bool {
    events.iter().any(|e| matches!(e, Event::Warning { message } if message.contains("malformed")))
}

// SPEC-0001 AC131 (review fix, iteration 615): an Anthropic reply the
// context window cut off doesn't run its tool calls.
#[test]
fn a_context_window_cut_off_does_not_run_the_call() {
    let reply = oxgraft_providers::anthropic::parse_response(&json!({
        "content": [{"type": "tool_use", "id": "t", "name": "write", "input": {"path": "a.txt", "content": "x"}}],
        "stop_reason": "model_context_window_exceeded",
        "usage": {}
    }))
    .unwrap();
    let (written, _, events) = run("anthropic-window", reply);
    assert!(!written, "the cut-off call ran");
    assert!(refused_as_cut_off(&events), "{events:?}");
}

// SPEC-0001 AC132 (review fix, iteration 615): an OpenAI-compatible reply
// cut off at `length` doesn't run a call that happens to be whole.
#[test]
fn an_openai_length_cut_off_does_not_run_a_whole_call() {
    let reply = oxgraft_providers::openai::parse_response(
        "openai",
        &json!({"choices": [{"message": {"content": null, "tool_calls": [
            write_call("a", r#"{"path":"a.txt","content":"x"}"#)
        ]}, "finish_reason": "length"}]}),
    )
    .unwrap();
    let (written, _, events) = run("openai-length", reply);
    assert!(!written, "the cut-off call ran");
    assert!(refused_as_cut_off(&events), "{events:?}");
}

// SPEC-0001 AC132 (review fix, iteration 615): a cut-off last call is
// reported as cut off, not re-asked as malformed.
#[test]
fn an_openai_length_cut_off_is_not_re_asked_as_malformed() {
    let reply = oxgraft_providers::openai::parse_response(
        "openai",
        &json!({"choices": [{"message": {"content": null, "tool_calls": [
            write_call("a", r#"{"path":"a.txt","content":"x"}"#),
            write_call("b", r#"{"path":"b.txt","cont"#)
        ]}, "finish_reason": "length"}]}),
    )
    .unwrap();
    let (written, requests, events) = run("openai-length-cut", reply);
    assert!(!written, "a call of the cut-off reply ran");
    assert!(!re_asked(&events), "{events:?}");
    assert!(refused_as_cut_off(&events), "{events:?}");
    assert_eq!(requests, 2, "the cut-off reply, then the answer");
}

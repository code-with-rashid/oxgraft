//! Ctrl-C, run limits and the run's bookkeeping in the agent loop
//! (SPEC-0006 AC299-AC307, review fixes of iterations 589-594).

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

// SPEC-0006 AC299: Ctrl-C while a request is failing ends the retries: one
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

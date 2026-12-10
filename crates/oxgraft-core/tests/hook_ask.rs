//! GRAFT-0184 (SPEC-0005 AC47-AC50): a pre_tool hook can ask a person to
//! approve a call, whatever the mode, rules or earlier "always" answers say.
#![cfg(unix)]

use std::path::PathBuf;
use std::sync::Mutex;

use oxgraft_core::hooks::{Hook, HookEvent};
use oxgraft_core::{Agent, AgentConfig, Answer, Approver, Available, Fixed, Profile, Session, Status, Toolkit};
use oxgraft_protocol::Event;
use oxgraft_providers::mock::{Mock, Script};
use oxgraft_seams::Action;
use serde_json::{Value, json};

struct Ws(PathBuf);

impl Ws {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("oxgraft-hook-ask-{name}-{}", std::process::id()));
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

fn toolkit(approval: &str) -> Toolkit {
    let profile = Profile::from_toml(&format!(
        "name = \"test\"\n[strategies]\nedit_format = \"search_replace\"\ncontext = \"pinned_then_in_order\"\napproval = \"{approval}\"\nsandbox = \"none\"\n"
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

/// A person at the prompt: answers from a list, recording each question.
struct Person {
    answers: Mutex<Vec<Answer>>,
    plain: Mutex<Vec<String>>,
    hook: Mutex<Vec<(String, String)>>,
}

impl Person {
    fn new(answers: Vec<Answer>) -> Self {
        Person { answers: Mutex::new(answers), plain: Mutex::default(), hook: Mutex::default() }
    }
    fn next(&self) -> Answer {
        let mut a = self.answers.lock().unwrap();
        if a.is_empty() { Answer::No } else { a.remove(0) }
    }
}

impl Approver for Person {
    fn approve(&self, _: &str, action: &Action, _: &Value) -> Answer {
        self.plain.lock().unwrap().push(action.resource.clone());
        self.next()
    }
    fn approve_hook(&self, _: &str, action: &Action, _: &Value, reason: &str) -> Answer {
        self.hook.lock().unwrap().push((action.resource.clone(), reason.to_string()));
        self.next()
    }
    fn is_person(&self) -> bool {
        true
    }
}

/// Asks about every bash command containing `deploy`.
fn asking_hook() -> Hook {
    Hook {
        event: HookEvent::PreTool,
        tools: vec!["bash".into()],
        command: r#"case "$OXGRAFT_TOOL_INPUT" in *deploy*) echo '{"decision":"ask","reason":"deploys need a human"}';; esac"#
            .into(),
        timeout_secs: 5,
        start_in: None, cwd: None,
    }
}

fn go(ws: &Ws, approval: &str, approver: &dyn Approver, hooks: Vec<Hook>, calls: Value) -> (Status, Vec<Event>) {
    let script: Script = serde_json::from_value(json!({"turns": calls})).unwrap();
    let provider = Mock::new(script);
    let toolkit = toolkit(approval);
    let mut config = AgentConfig::new("mock", ws.0.clone());
    config.hooks = hooks;
    let mut agent = Agent::new(&toolkit, &provider, oxgraft_tools::builtin(), approver, config);
    agent.sleep = |_| {};
    let mut session = Session::new("mock", "test", &ws.0);
    let mut events = Vec::new();
    let outcome = agent.run(&mut session, "task", &mut |e| events.push(e.clone()));
    (outcome.status, events)
}

fn bash(command: &str) -> Value {
    json!({"tool_calls": [{"name": "bash", "input": {"command": command}}]})
}

fn results(events: &[Event]) -> Vec<(bool, String)> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::ToolResult { ok, output, .. } => Some((*ok, output.clone())),
            _ => None,
        })
        .collect()
}

fn resolutions(events: &[Event]) -> Vec<(String, String)> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::ApprovalResolved { decision, decided_by, .. } => {
                Some((decision.clone(), decided_by.clone().unwrap_or_default()))
            }
            _ => None,
        })
        .collect()
}

// SPEC-0005 AC48: allow rules (allow_all, like full-auto) and an "always"
// answer don't skip the hook's question, and "always" is not remembered for it.
#[test]
fn a_hooks_ask_reaches_the_person_past_allow_rules_and_always() {
    let ws = Ws::new("person");
    let person = Person::new(vec![Answer::Always, Answer::Yes]);
    let (status, events) = go(
        &ws,
        "allow_all",
        &person,
        vec![asking_hook()],
        json!([bash("echo deploy > a.txt"), bash("echo deploy > a.txt"), bash("echo fine"), {"text": "done"}]),
    );
    assert_eq!(status, Status::Done);
    let r = results(&events);
    assert!(r.iter().all(|(ok, _)| *ok), "{r:?}");
    let asked = person.hook.lock().unwrap().clone();
    assert_eq!(asked.len(), 2, "asked both times, \"always\" kept nothing: {asked:?}");
    assert_eq!(asked[0].1, "deploys need a human");
    assert!(person.plain.lock().unwrap().is_empty(), "allow_all never asks on its own");
    let requested: Vec<Option<String>> = events
        .iter()
        .filter_map(|e| match e {
            Event::ApprovalRequested { asked_by, .. } => Some(asked_by.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(requested, vec![Some("hook".to_string()); 2]);
    assert_eq!(
        resolutions(&events),
        vec![("allow".into(), "user".into()), ("allow".into(), "user".into()), ("allow".into(), "policy".into())]
    );
}

// SPEC-0005 AC48: inert read-only commands auto-allowed by inert_reads are asked too.
#[test]
fn a_hooks_ask_overrides_inert_auto_allow() {
    let ws = Ws::new("inert");
    let person = Person::new(vec![Answer::No]);
    let (_, events) = go(&ws, "inert_reads", &person, vec![asking_hook()], json!([bash("ls deploy"), {"text": "ok"}]));
    let r = results(&events);
    assert!(!r[0].0 && r[0].1.contains("declined"), "{r:?}");
    assert_eq!(person.hook.lock().unwrap().len(), 1);
    assert_eq!(resolutions(&events), vec![("ask_declined".into(), "user".into())]);
}

// SPEC-0005 AC49: without a person (headless, `--yes`) the call is denied with
// the hook's reason; a fixed yes never approves it.
#[test]
fn without_a_person_a_hooks_ask_is_denied() {
    let ws = Ws::new("headless");
    let (status, events) = go(
        &ws,
        "allow_all",
        &Fixed(Answer::Yes),
        vec![asking_hook()],
        json!([bash("echo deploy > a.txt"), {"text": "ok"}]),
    );
    assert_eq!(status, Status::Done);
    let r = results(&events);
    assert!(!r[0].0 && r[0].1.contains("deploys need a human") && r[0].1.contains("can't be asked"), "{r:?}");
    assert!(!ws.0.join("a.txt").exists());
    assert_eq!(resolutions(&events), vec![("deny".into(), "policy".into())]);
    assert!(events.iter().any(|e| matches!(e, Event::ApprovalRequested { asked_by: Some(b), .. } if b == "hook")));
}

// SPEC-0005 AC50: a deny rule and a later hook's block still win, without a prompt.
#[test]
fn deny_rules_and_blocking_hooks_win_over_an_ask() {
    let ws = Ws::new("deny");
    let person = Person::new(vec![Answer::Yes, Answer::Yes]);
    let all_ask = Hook {
        event: HookEvent::PreTool,
        tools: vec![],
        command: r#"echo '{"decision":"ask","reason":"check"}'"#.into(),
        timeout_secs: 5,
        start_in: None,
        cwd: None,
    };
    let block = Hook {
        event: HookEvent::PreTool,
        tools: vec!["bash".into()],
        command: "echo no shell 1>&2; exit 2".into(),
        timeout_secs: 5,
        start_in: None,
        cwd: None,
    };
    let (_, events) = go(
        &ws,
        "ordered_rules",
        &person,
        vec![all_ask, block],
        json!([
            {"tool_calls": [{"name": "write", "input": {"path": ".env", "content": "K=1"}}]},
            bash("echo hi"),
            {"text": "ok"}
        ]),
    );
    let r = results(&events);
    assert!(!r[0].0 && r[0].1.contains("Denied by the approval policy"), "{r:?}");
    assert!(!r[1].0 && r[1].1.contains("Blocked by a pre_tool hook: no shell"), "{r:?}");
    assert!(person.hook.lock().unwrap().is_empty() && person.plain.lock().unwrap().is_empty());
    assert!(!ws.0.join(".env").exists());
}

// SPEC-0005 AC49: a read-only subagent never prompts, so a hook's ask there is denied.
#[test]
fn read_only_subagents_deny_a_hooks_ask() {
    let ws = Ws::new("sub");
    std::fs::write(ws.0.join("deploy.txt"), "x\n").unwrap();
    let person = Person::new(vec![Answer::Yes]);
    let hook = Hook {
        event: HookEvent::PreTool,
        tools: vec!["read".into()],
        command: r#"echo '{"decision":"ask","reason":"reads are checked"}'"#.into(),
        timeout_secs: 5,
        start_in: None,
        cwd: None,
    };
    let (status, events) = go(
        &ws,
        "allow_all",
        &person,
        vec![hook],
        json!([
            {"tool_calls": [{"name": "task", "input": {"prompt": "read deploy.txt"}}]},
            {"tool_calls": [{"name": "read", "input": {"path": "deploy.txt"}}]},
            {"text": "REPORT: could not read it"},
            {"text": "done"}
        ]),
    );
    assert_eq!(status, Status::Done);
    assert!(person.hook.lock().unwrap().is_empty(), "the subagent never prompts");
    let r = results(&events);
    assert!(r[0].0 && r[0].1.contains("could not read it"), "{r:?}");
}

// SPEC-0005 AC49: MCP and custom tools are asked about the same way.
#[test]
fn mcp_tools_are_asked_about_too() {
    use oxgraft_seams::{EditFormat, Tool, ToolContext, ToolOutput, ToolSpec};
    use std::sync::atomic::{AtomicUsize, Ordering};

    static RAN: AtomicUsize = AtomicUsize::new(0);
    struct Remote;
    impl Tool for Remote {
        fn spec(&self, _: &dyn EditFormat) -> ToolSpec {
            ToolSpec {
                name: "mcp__ops__deploy".into(),
                description: "d".into(),
                input_schema: json!({"type": "object"}),
            }
        }
        fn action(&self, _: &Value) -> Action {
            Action { tool: "mcp__ops__deploy".into(), resource: "prod".into() }
        }
        fn run(&self, _: &Value, _: &ToolContext<'_>) -> ToolOutput {
            RAN.fetch_add(1, Ordering::SeqCst);
            ToolOutput::ok("deployed")
        }
    }

    let ws = Ws::new("mcp");
    let hook = Hook {
        event: HookEvent::PreTool,
        tools: vec!["mcp__ops__deploy".into()],
        command: r#"echo '{"hookSpecificOutput":{"permissionDecision":"ask","permissionDecisionReason":"prod"}}'"#
            .into(),
        timeout_secs: 5,
        start_in: None,
        cwd: None,
    };
    let script: Script = serde_json::from_value(json!({"turns": [
        {"tool_calls": [{"name": "mcp__ops__deploy", "input": {}}]},
        {"tool_calls": [{"name": "mcp__ops__deploy", "input": {"again": true}}]},
        {"text": "done"}
    ]}))
    .unwrap();
    let provider = Mock::new(script);
    let toolkit = toolkit("allow_all");
    let person = Person::new(vec![Answer::No, Answer::Yes]);
    let mut config = AgentConfig::new("mock", ws.0.clone());
    config.hooks = vec![hook];
    let tools: Vec<Box<dyn Tool>> = vec![Box::new(Remote)];
    let mut agent = Agent::new(&toolkit, &provider, tools, &person, config);
    agent.sleep = |_| {};
    let mut session = Session::new("mock", "test", &ws.0);
    agent.run(&mut session, "task", &mut |_| {});
    let asked = person.hook.lock().unwrap().clone();
    assert_eq!(asked, vec![("prod".to_string(), "prod".to_string()); 2]);
    assert_eq!(RAN.load(Ordering::SeqCst), 1, "declined once, approved once");
}

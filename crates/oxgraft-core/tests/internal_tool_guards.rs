//! SPEC-0005 AC114 (review fix, iteration 729): the tools the agent runs
//! itself (`task`, `tool_search`, `recall`) meet pre_tool and post_tool hooks
//! and deny rules like any tool; a pre_tool hook's `ask` on `task` goes to a
//! person.
#![cfg(unix)]

use std::path::PathBuf;
use std::sync::Mutex;

use oxgraft_core::hooks::{Hook, HookEvent};
use oxgraft_core::{Agent, AgentConfig, Answer, Approver, Available, Fixed, Profile, Session, Toolkit};
use oxgraft_protocol::Event;
use oxgraft_providers::mock::{Mock, Script};
use oxgraft_seams::{Action, ApprovalPolicy, Decision, Strategy, StrategyInfo, Tool};
use serde_json::{Value, json};

struct Ws(PathBuf);

impl Ws {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("oxgraft-internal-guard-{name}-{}", std::process::id()));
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

/// The approval policy with one tool denied by name, as `--deny-tool NAME`.
struct DenyNamed {
    inner: Box<dyn ApprovalPolicy>,
    name: &'static str,
}

impl Strategy for DenyNamed {
    fn info(&self) -> &StrategyInfo {
        self.inner.info()
    }
}

impl ApprovalPolicy for DenyNamed {
    fn decide(&self, action: &Action) -> Decision {
        if action.tool == self.name { Decision::Deny } else { self.inner.decide(action) }
    }
}

/// A person at the prompt who answers hook questions from a list.
struct Person {
    answers: Mutex<Vec<Answer>>,
    asked: Mutex<Vec<(String, String)>>,
}

impl Approver for Person {
    fn approve(&self, _: &str, _: &Action, _: &Value) -> Answer {
        Answer::No
    }
    fn approve_hook(&self, tool: &str, _: &Action, _: &Value, reason: &str) -> Answer {
        self.asked.lock().unwrap().push((tool.to_string(), reason.to_string()));
        let mut a = self.answers.lock().unwrap();
        if a.is_empty() { Answer::No } else { a.remove(0) }
    }
    fn is_person(&self) -> bool {
        true
    }
}

/// A stand-in MCP tool, so `tool_search` has something to find.
struct FakeMcp;

impl Tool for FakeMcp {
    fn spec(&self, _: &dyn oxgraft_seams::EditFormat) -> oxgraft_seams::ToolSpec {
        oxgraft_seams::ToolSpec {
            name: "mcp__gh__create_issue".into(),
            description: "Create a GitHub issue".into(),
            input_schema: json!({"type": "object", "properties": {"title": {"type": "string"}}}),
        }
    }
    fn action(&self, _: &Value) -> Action {
        Action { tool: "mcp__gh__create_issue".into(), resource: "gh".into() }
    }
    fn run(&self, _: &Value, _: &oxgraft_seams::ToolContext<'_>) -> oxgraft_seams::ToolOutput {
        oxgraft_seams::ToolOutput::ok("created")
    }
}

fn hook(event: HookEvent, tool: &str, command: &str) -> Hook {
    Hook { event, tools: vec![tool.into()], command: command.into(), timeout_secs: 5, start_in: None, cwd: None }
}

#[derive(Clone, Copy, PartialEq)]
enum Setup {
    ToolSearch,
    Recall,
    Task,
}

/// One run with `hooks`, `deny` denied by name, and `calls` from the model.
fn go(
    ws: &Ws,
    setup: Setup,
    hooks: Vec<Hook>,
    deny: Option<&'static str>,
    approver: &dyn Approver,
    calls: Value,
) -> Vec<Event> {
    let script: Script = serde_json::from_value(json!({"turns": calls})).unwrap();
    let provider = Mock::new(script);
    let mut toolkit = toolkit();
    if let Some(name) = deny {
        toolkit.approval = Box::new(DenyNamed { inner: self::toolkit().approval, name });
    }
    let mut config = AgentConfig::new("mock", ws.0.clone());
    config.hooks = hooks;
    let mut tools = oxgraft_tools::builtin();
    let session = Session::new("mock", "test", &ws.0);
    match setup {
        Setup::ToolSearch => {
            config.defer_mcp_tools = true;
            config.defer_mcp_tools_eager_bytes = 0;
            tools.push(Box::new(FakeMcp));
        }
        Setup::Recall => {
            config.recall = true;
            let note = oxgraft_seams::Message::user("the build flag is ZEBRA-4417");
            oxgraft_core::archive::append(&oxgraft_core::archive::path(&session), &[note]).unwrap();
        }
        Setup::Task => {}
    }
    let mut session = session;
    let mut agent = Agent::new(&toolkit, &provider, tools, approver, config);
    agent.sleep = |_| {};
    let mut events = Vec::new();
    agent.run(&mut session, "task", &mut |e| events.push(e.clone()));
    events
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

fn calls_of(events: &[Event], name: &str) -> usize {
    events.iter().filter(|e| matches!(e, Event::ToolCall { tool, .. } if tool == name)).count()
}

/// The pre-hook block, the post-hook feedback and a deny rule, for `name`.
fn check_guards(setup: Setup, name: &'static str, input: Value, found: &str) {
    let call = json!({"tool_calls": [{"name": name, "input": input}]});
    let ws = Ws::new(&format!("{name}-pre"));
    let pre = hook(HookEvent::PreTool, name, "echo not today >&2; exit 2");
    let events = go(&ws, setup, vec![pre], None, &Fixed(Answer::Yes), json!([call, {"text": "done"}]));
    let r = results(&events);
    assert!(!r[0].0 && r[0].1.contains("not today") && !r[0].1.contains(found), "{name}: {r:?}");

    let ws = Ws::new(&format!("{name}-post"));
    let post = hook(HookEvent::PostTool, name, "echo post-ran >&2; exit 2");
    let events = go(&ws, setup, vec![post], None, &Fixed(Answer::Yes), json!([call, {"text": "done"}]));
    let r = results(&events);
    assert!(r[0].1.contains(found) && r[0].1.contains("post-ran"), "{name}: {r:?}");

    // Denied by name: not offered, so the call is never run.
    let ws = Ws::new(&format!("{name}-deny"));
    let events = go(&ws, setup, Vec::new(), Some(name), &Fixed(Answer::Yes), json!([call, {"text": "done"}]));
    assert_eq!(calls_of(&events, name), 0, "{name}: {events:?}");
    assert!(!results(&events).iter().any(|(_, out)| out.contains(found)), "{name}: {events:?}");
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::Warning { message } if message.contains(&format!("unknown tool `{name}`")))),
        "{name}: {events:?}"
    );
}

#[test]
fn tool_search_meets_hooks_and_deny_rules() {
    check_guards(Setup::ToolSearch, "tool_search", json!({"query": "github issue"}), "mcp__gh__create_issue");
}

#[test]
fn recall_meets_hooks_and_deny_rules() {
    check_guards(Setup::Recall, "recall", json!({"query": "zebra-4417"}), "ZEBRA-4417");
}

#[test]
fn task_meets_hooks_and_deny_rules() {
    let input = json!({"description": "x", "prompt": "say hi"});
    let ws = Ws::new("task-deny");
    let call = json!({"tool_calls": [{"name": "task", "input": input}]});
    let events = go(&ws, Setup::Task, Vec::new(), Some("task"), &Fixed(Answer::Yes), json!([call, {"text": "done"}]));
    assert_eq!(calls_of(&events, "task"), 0, "{events:?}");
}

// A pre_tool hook answering `ask` on `task` sends it to a person: a yes runs
// the subagent, a no declines it, and without a person it is denied.
#[test]
fn a_pre_tool_ask_on_task_goes_to_a_person() {
    let ask = || hook(HookEvent::PreTool, "task", r#"echo '{"decision":"ask","reason":"subagents cost money"}'"#);
    let calls = || {
        json!([
            {"tool_calls": [{"name": "task", "input": {"description": "x", "prompt": "say hi"}}]},
            {"text": "SUBAGENT REPORT"},
            {"text": "done"}
        ])
    };
    let ws = Ws::new("task-ask-yes");
    let person = Person { answers: Mutex::new(vec![Answer::Yes]), asked: Mutex::default() };
    let events = go(&ws, Setup::Task, vec![ask()], None, &person, calls());
    let r = results(&events);
    assert!(r[0].0 && r[0].1.contains("SUBAGENT REPORT"), "{r:?}");
    assert_eq!(*person.asked.lock().unwrap(), vec![("task".to_string(), "subagents cost money".to_string())]);
    assert!(events.iter().any(
        |e| matches!(e, Event::ApprovalRequested { tool, asked_by: Some(b), .. } if tool == "task" && b == "hook")
    ));

    let ws = Ws::new("task-ask-no");
    let person = Person { answers: Mutex::new(vec![Answer::No]), asked: Mutex::default() };
    let events = go(
        &ws,
        Setup::Task,
        vec![ask()],
        None,
        &person,
        json!([{"tool_calls": [{"name": "task", "input": {"description": "x", "prompt": "say hi"}}]}, {"text": "done"}]),
    );
    let r = results(&events);
    assert!(!r[0].0 && r[0].1.contains("declined"), "{r:?}");
    assert_eq!(person.asked.lock().unwrap().len(), 1);

    let ws = Ws::new("task-ask-headless");
    let events = go(
        &ws,
        Setup::Task,
        vec![ask()],
        None,
        &Fixed(Answer::Yes),
        json!([{"tool_calls": [{"name": "task", "input": {"description": "x", "prompt": "say hi"}}]}, {"text": "done"}]),
    );
    let r = results(&events);
    assert!(!r[0].0 && r[0].1.contains("subagents cost money") && r[0].1.contains("can't be asked"), "{r:?}");
}

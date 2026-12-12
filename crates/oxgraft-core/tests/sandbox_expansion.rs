//! Sandbox expansion on denial (GRAFT-0178, SPEC-0006 AC130-AC139), against
//! the scripted mock provider and a fake `bash` whose "sandbox" refuses writes
//! outside the writable roots the confinement names.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use oxgraft_core::sandbox_expansion::{Answer as Expand, Grant, Request, Settings};
use oxgraft_core::{Agent, AgentConfig, Answer, Approver, Available, Fixed, Profile, Session, Toolkit};
use oxgraft_protocol::Event;
use oxgraft_providers::mock::{Mock, Script};
use oxgraft_seams::{Action, Confinement, SandboxDenial, Tool, ToolContext, ToolOutput};
use serde_json::{Value, json};

/// A workspace and, beside it, a directory outside it (`outside`).
struct Dirs(PathBuf);

impl Dirs {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("oxgraft-expansion-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("ws")).unwrap();
        std::fs::create_dir_all(dir.join("outside")).unwrap();
        std::fs::create_dir_all(dir.join("home")).unwrap();
        Dirs(dir.canonicalize().unwrap())
    }
    fn ws(&self) -> PathBuf {
        self.0.join("ws")
    }
    fn outside(&self) -> PathBuf {
        self.0.join("outside")
    }
    fn settings(&self) -> Settings {
        Settings { home: Some(self.0.join("home")), protected: Vec::new() }
    }
}

impl Drop for Dirs {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `bash` whose command `touch PATH` succeeds only when the confinement makes
/// PATH's directory writable, and `fetch HOST` only when the egress proxy lets
/// HOST through; otherwise it fails as a sandbox refusal does. Records the
/// writable roots (`touch`) or proxied hosts (`fetch`) of every run.
struct FakeBash(std::sync::Arc<Mutex<Vec<Vec<String>>>>);

impl Tool for FakeBash {
    fn spec(&self, _: &dyn oxgraft_seams::EditFormat) -> oxgraft_seams::ToolSpec {
        oxgraft_seams::ToolSpec {
            name: "bash".into(),
            description: "run".into(),
            input_schema: json!({"type": "object", "properties": {"command": {"type": "string"}}}),
        }
    }
    fn action(&self, input: &Value) -> Action {
        Action { tool: "bash".into(), resource: input["command"].as_str().unwrap_or_default().into() }
    }
    fn run(&self, input: &Value, ctx: &ToolContext<'_>) -> ToolOutput {
        let command = input["command"].as_str().unwrap_or_default();
        let probe = oxgraft_seams::Command { program: "shell".into(), args: vec![command.into()] };
        if let Some(host) = command.strip_prefix("fetch ") {
            let hosts = match ctx.sandbox.confinement(&probe) {
                Confinement::Restricted { allowed_hosts, .. } => allowed_hosts,
                Confinement::None => vec![host.into()],
            };
            self.0.lock().unwrap().push(hosts.clone());
            if hosts.iter().any(|h| h == host) {
                return ToolOutput::ok("exit code: 0");
            }
            let mut out = ToolOutput::ok(format!("exit code: 1\nproxy refused {host}\n"));
            out.sandbox_denial = Some(SandboxDenial { paths: Vec::new(), hosts: vec![host.into()] });
            return out;
        }
        let target = command.strip_prefix("touch ").unwrap_or_default();
        let writable = match ctx.sandbox.confinement(&probe) {
            Confinement::Restricted { writable, .. } => writable,
            Confinement::None => vec!["/".into()],
        };
        self.0.lock().unwrap().push(writable.clone());
        // A root the sandbox can't be set up with (as when it can't make its
        // read-only placeholders there): nothing runs.
        if writable.iter().any(|w| w.ends_with("nosetup")) {
            return ToolOutput::failed(
                oxgraft_seams::ToolErrorKind::SandboxUnavailable,
                "sandbox unavailable, command not run: cannot create a read-only placeholder",
            );
        }
        if writable.iter().any(|w| Path::new(target).starts_with(w)) {
            std::fs::write(target, "").unwrap();
            return ToolOutput::ok("exit code: 0");
        }
        let mut out = ToolOutput::ok(format!(
            "exit code: 1\n--- stderr ---\ntouch: cannot touch '{target}': Read-only file system\n"
        ));
        out.sandbox_denial = Some(SandboxDenial { paths: vec![target.into()], hosts: Vec::new() });
        out
    }
}

/// A person at the prompt: answers calls with `calls` in order (then yes) and
/// expansions with `expansions` in order (then no), recording expansion requests.
struct Person {
    calls: Mutex<Vec<Answer>>,
    expansions: Mutex<Vec<Expand>>,
    asked: Mutex<Vec<Request>>,
    call_prompts: Mutex<usize>,
}

impl Person {
    fn new(calls: Vec<Answer>, expansions: Vec<Expand>) -> Self {
        Self {
            calls: Mutex::new(calls),
            expansions: Mutex::new(expansions),
            asked: Mutex::new(Vec::new()),
            call_prompts: Mutex::new(0),
        }
    }
}

impl Approver for Person {
    fn is_person(&self) -> bool {
        true
    }
    fn approve(&self, _: &str, _: &Action, _: &Value) -> Answer {
        *self.call_prompts.lock().unwrap() += 1;
        let mut calls = self.calls.lock().unwrap();
        if calls.is_empty() { Answer::Yes } else { calls.remove(0) }
    }
    fn approve_expansion(&self, request: &Request) -> Expand {
        self.asked.lock().unwrap().push(request.clone());
        let mut e = self.expansions.lock().unwrap();
        if e.is_empty() { Expand::No } else { e.remove(0) }
    }
}

fn toolkit(approval: &str) -> Toolkit {
    let profile = Profile::from_toml(&format!(
        "name = \"test\"\n[strategies]\nedit_format = \"search_replace\"\ncontext = \"pinned_then_in_order\"\n\
         approval = \"{approval}\"\nsandbox = \"workspace_write\"\n"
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

struct Run {
    events: Vec<Event>,
    results: Vec<(bool, String)>,
    writable: Vec<Vec<String>>,
    /// Every request's messages, as JSON (what the model saw, subagents' too).
    requests: Vec<String>,
}

/// The mock provider, recording every request's messages.
struct Recording {
    inner: Mock,
    seen: Mutex<Vec<String>>,
}

impl oxgraft_seams::Provider for Recording {
    fn id(&self) -> &str {
        "mock"
    }

    fn complete(
        &self,
        req: &oxgraft_seams::CompletionRequest,
    ) -> Result<oxgraft_seams::Completion, oxgraft_seams::ProviderError> {
        self.seen.lock().unwrap().push(serde_json::to_string(&req.messages).unwrap());
        self.inner.complete(req)
    }
}

/// Run `commands` (one `bash` call per turn) in `session` with `approver`.
fn run(
    d: &Dirs,
    approval: &str,
    approver: &dyn Approver,
    expansion: bool,
    session: &mut Session,
    commands: &[String],
) -> Run {
    let mut turns: Vec<Value> =
        commands.iter().map(|c| json!({"tool_calls": [{"name": "bash", "input": {"command": c}}]})).collect();
    turns.push(json!({"text": "done"}));
    run_turns(d, approval, approver, expansion, session, turns, false)
}

/// Run the scripted `turns` (with writing subagents on when `writing`).
fn run_turns(
    d: &Dirs,
    approval: &str,
    approver: &dyn Approver,
    expansion: bool,
    session: &mut Session,
    turns: Vec<Value>,
    writing: bool,
) -> Run {
    run_turns_with(d, approval, approver, expansion, session, turns, writing, |_| {})
}

/// [`run_turns`], with `configure` changing the agent's configuration first.
#[allow(clippy::too_many_arguments)]
fn run_turns_with(
    d: &Dirs,
    approval: &str,
    approver: &dyn Approver,
    expansion: bool,
    session: &mut Session,
    turns: Vec<Value>,
    writing: bool,
    configure: impl FnOnce(&mut AgentConfig),
) -> Run {
    let script: Script = serde_json::from_value(json!({ "turns": turns })).unwrap();
    let provider = Recording { inner: Mock::new(script), seen: Mutex::new(Vec::new()) };
    let toolkit = toolkit(approval);
    let mut config = AgentConfig::new("mock", d.ws());
    config.max_turns = 10;
    config.checkpoints = false;
    config.writing_subagents = writing;
    if expansion {
        config.sandbox_expansion = Some(d.settings());
    }
    configure(&mut config);
    let seen = std::sync::Arc::new(Mutex::new(Vec::new()));
    let tools: Vec<Box<dyn Tool>> = vec![Box::new(FakeBash(seen.clone()))];
    let mut agent = Agent::new(&toolkit, &provider, tools, approver, config);
    agent.sleep = |_| {};
    let mut events = Vec::new();
    agent.run(session, "do it", &mut |e| events.push(e.clone()));
    let results = events
        .iter()
        .filter_map(|e| match e {
            Event::ToolResult { ok, output, .. } => Some((*ok, output.clone())),
            _ => None,
        })
        .collect();
    let writable = seen.lock().unwrap().clone();
    let requests = provider.seen.lock().unwrap().clone();
    Run { events, results, writable, requests }
}

/// The `expansion` field of approval events: (kind, decision or "", decided_by, expansion).
fn expansion_events(events: &[Event]) -> Vec<(String, String, String)> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::ApprovalRequested { expansion: Some(x), .. } => {
                Some(("requested".to_string(), String::new(), x.clone()))
            }
            Event::ApprovalResolved { decision, decided_by, expansion: Some(x), .. } => {
                Some((decision.clone(), decided_by.clone().unwrap_or_default(), x.clone()))
            }
            _ => None,
        })
        .collect()
}

fn touch(dir: &Path, name: &str) -> String {
    format!("touch {}", dir.join(name).display())
}

// SPEC-0006 AC130, AC131, AC133, AC135: a refused write is offered as exactly
// its directory, a person's "yes" re-runs that one command with it writable,
// the events say who decided and what was expanded, and the next command
// runs with the sandbox as it was.
#[test]
fn a_person_can_rerun_one_command_with_the_denied_path_writable() {
    let d = Dirs::new("once");
    let person = Person::new(vec![], vec![Expand::Once]);
    let mut session = Session::new("mock", "test", &d.ws());
    session.ephemeral = true;
    let cmds = [touch(&d.outside(), "a"), touch(&d.outside(), "b")];
    let r = run(&d, "allow_all", &person, true, &mut session, &cmds);
    let dir = d.outside().display().to_string();
    let asked = person.asked.lock().unwrap().clone();
    assert_eq!(asked.len(), 2, "asked again for the second command: once means once");
    assert_eq!(asked[0].grant, Grant::Write(d.outside()));
    assert_eq!(asked[0].denied, d.outside().join("a").display().to_string());
    assert_eq!(asked[0].command, cmds[0]);
    assert!(d.outside().join("a").exists() && !d.outside().join("b").exists());
    // Original run, the re-run with the grant, the next command without it.
    assert_eq!(r.writable, vec![vec![], vec![dir.clone()], Vec::<String>::new()]);
    assert!(r.results[0].0, "{:?}", r.results);
    assert!(r.results[0].1.contains("for this command only") && r.results[0].1.contains("exit code: 0"));
    assert!(r.results[1].1.contains("the user declined"), "{:?}", r.results[1]);
    let want = format!("write {dir}");
    assert_eq!(
        expansion_events(&r.events),
        vec![
            ("requested".into(), String::new(), want.clone()),
            ("allow".into(), "user".into(), want.clone()),
            ("requested".into(), String::new(), want.clone()),
            ("ask_declined".into(), "user".into(), want),
        ]
    );
    assert!(session.sandbox_grants.is_empty());
}

// SPEC-0006 AC136: "always for this session" keeps the path writable for the
// session's later commands without asking, and ends with the session: a new
// session and a reloaded one start without it.
#[test]
fn a_session_grant_lasts_until_the_session_ends() {
    let d = Dirs::new("session");
    let person = Person::new(vec![], vec![Expand::Session]);
    let mut session = Session::new("mock", "test", &d.ws());
    let cmds = [touch(&d.outside(), "a"), touch(&d.outside(), "b")];
    let r = run(&d, "allow_all", &person, true, &mut session, &cmds);
    let dir = d.outside().display().to_string();
    assert_eq!(person.asked.lock().unwrap().len(), 1);
    assert!(d.outside().join("a").exists() && d.outside().join("b").exists());
    assert_eq!(r.writable, vec![vec![], vec![dir.clone()], vec![dir.clone()]]);
    assert!(r.results[0].1.contains("for the rest of this session"), "{:?}", r.results[0]);
    assert_eq!(session.sandbox_grants.writable, vec![dir.clone()]);

    // A later run of the same session keeps it.
    let r = run(&d, "allow_all", &person, true, &mut session, &[touch(&d.outside(), "c")]);
    assert_eq!(r.writable, vec![vec![dir.clone()]]);
    assert!(d.outside().join("c").exists());

    // Never saved: the reloaded session (resume) has no grant; nor has a new one (/clear).
    let saved = Session::load(&d.ws(), &session.id).unwrap();
    assert!(saved.sandbox_grants.is_empty());
    assert!(!std::fs::read_to_string(session.path()).unwrap().contains("sandbox_grants"));
    let mut fresh = Session::new("mock", "test", &d.ws());
    fresh.ephemeral = true;
    let r = run(&d, "allow_all", &person, true, &mut fresh, &[touch(&d.outside(), "d")]);
    assert_eq!(r.writable, vec![Vec::<String>::new()]);
    assert!(!d.outside().join("d").exists());
    assert_eq!(person.asked.lock().unwrap().len(), 2, "asked again in the new session");
}

// SPEC-0006 AC133: `--yes` (a fixed answer, not a person) never approves an
// expansion: it is declined without asking and reported, decided by policy.
#[test]
fn fixed_answers_never_approve_an_expansion() {
    let d = Dirs::new("yes");
    for answer in [Answer::Yes, Answer::Always] {
        let approver = Fixed(answer);
        let mut session = Session::new("mock", "test", &d.ws());
        session.ephemeral = true;
        let r = run(&d, "ordered_rules", &approver, true, &mut session, &[touch(&d.outside(), "a")]);
        assert_eq!(r.writable.len(), 1, "not re-run");
        assert!(!d.outside().join("a").exists());
        assert!(r.results[0].1.contains("--yes never approves it"), "{:?}", r.results);
        assert_eq!(
            expansion_events(&r.events),
            vec![("deny".into(), "policy".into(), format!("write {}", d.outside().display()))]
        );
        assert!(session.sandbox_grants.is_empty());
    }
}

// SPEC-0006 AC132: protected and over-broad paths are refused with a reason
// before anyone is asked.
#[cfg(unix)] // Unix paths; Windows has no OS sandbox to expand.
#[test]
fn unsafe_expansions_are_refused_without_asking() {
    let d = Dirs::new("refused");
    std::fs::create_dir_all(d.outside().join(".git")).unwrap();
    let person = Person::new(vec![], vec![Expand::Session]);
    let mut session = Session::new("mock", "test", &d.ws());
    session.ephemeral = true;
    let home = d.0.join("home");
    let cmds = [touch(&d.outside().join(".git"), "config"), touch(&home, "x"), "touch /etc/x".to_string()];
    let r = run(&d, "allow_all", &person, true, &mut session, &cmds);
    assert!(person.asked.lock().unwrap().is_empty());
    assert_eq!(r.writable.len(), 3, "nothing re-run");
    assert!(r.results[0].1.contains("protected path"), "{:?}", r.results[0]);
    assert!(r.results[1].1.contains("home directory"), "{:?}", r.results[1]);
    assert!(r.results[2].1.contains("top-level"), "{:?}", r.results[2]);
    let events = expansion_events(&r.events);
    assert_eq!(events.len(), 3);
    assert!(events.iter().all(|(decision, by, _)| decision == "deny" && by == "policy"), "{events:?}");
}

// SPEC-0006 AC134: the re-run goes through every approval rule again: with a
// policy that asks about commands, the user is asked about the command again
// and can decline it, and then nothing is re-run.
#[test]
fn the_rerun_is_approved_again() {
    let d = Dirs::new("again");
    let person = Person::new(vec![Answer::Yes, Answer::No], vec![Expand::Once]);
    let mut session = Session::new("mock", "test", &d.ws());
    session.ephemeral = true;
    let r = run(&d, "ordered_rules", &person, true, &mut session, &[touch(&d.outside(), "a")]);
    assert_eq!(*person.call_prompts.lock().unwrap(), 2, "asked about the command, then about its re-run");
    assert_eq!(r.writable.len(), 1, "the declined re-run never ran");
    assert!(!d.outside().join("a").exists());
    assert!(!r.results[0].0 && r.results[0].1.contains("The user declined"), "{:?}", r.results);

    // Asked and allowed: it runs.
    let person = Person::new(vec![Answer::Yes, Answer::Yes], vec![Expand::Once]);
    let r = run(&d, "ordered_rules", &person, true, &mut session, &[touch(&d.outside(), "b")]);
    assert_eq!(*person.call_prompts.lock().unwrap(), 2);
    assert!(d.outside().join("b").exists(), "{:?}", r.results);
}

// SPEC-0006 AC130: off by default: a refusal is reported as before, and no one is asked.
#[test]
fn off_by_default() {
    assert!(AgentConfig::new("mock", PathBuf::from(".")).sandbox_expansion.is_none());
    let d = Dirs::new("off");
    let person = Person::new(vec![], vec![Expand::Session]);
    let mut session = Session::new("mock", "test", &d.ws());
    session.ephemeral = true;
    let r = run(&d, "allow_all", &person, false, &mut session, &[touch(&d.outside(), "a")]);
    assert!(person.asked.lock().unwrap().is_empty());
    assert_eq!(r.writable.len(), 1);
    assert!(expansion_events(&r.events).is_empty());
    assert!(!r.results[0].1.contains("[note"), "{:?}", r.results);
}

// Review fix C3 (iteration 317, SPEC-0006 AC144): the re-run is the same call,
// already counted by the loop guard, so it is neither counted nor blocked
// again: after "no", "no", the third identical call's "yes" runs it.
#[test]
fn the_loop_guard_never_blocks_the_rerun() {
    let d = Dirs::new("loop");
    let person = Person::new(vec![], vec![Expand::No, Expand::No, Expand::Once]);
    let mut session = Session::new("mock", "test", &d.ws());
    session.ephemeral = true;
    let c = touch(&d.outside(), "a");
    let r = run(&d, "allow_all", &person, true, &mut session, &[c.clone(), c.clone(), c]);
    assert_eq!(person.asked.lock().unwrap().len(), 3);
    assert!(d.outside().join("a").exists(), "{:?}", r.results[2]);
    assert!(r.results[2].0 && !r.results[2].1.contains("Blocked"), "{:?}", r.results[2]);
    assert!(r.results[2].1.contains("for this command only"), "{:?}", r.results[2]);
}

/// Every approval id with its `approval_resolved` count, and the
/// `approval_requested` ids.
#[cfg(unix)]
fn resolutions(events: &[Event]) -> (std::collections::BTreeMap<String, usize>, Vec<String>) {
    let mut resolved = std::collections::BTreeMap::new();
    let mut requested = Vec::new();
    for e in events {
        match e {
            Event::ApprovalResolved { id, .. } => *resolved.entry(id.clone()).or_insert(0) += 1,
            Event::ApprovalRequested { id, .. } => requested.push(id.clone()),
            _ => {}
        }
    }
    (resolved, requested)
}

// Review fix M2 (iteration 319, SPEC-0006 AC146): a policy refusal names the
// entry in the `write <path>` / `network <host>` form, and one approval id
// gets exactly one `approval_resolved`: expansion decisions have ids of
// their own (`<call id>:expansion-<n>`) and the re-run's checks
// `<call id>:rerun`.
#[cfg(unix)] // Unix paths; Windows has no OS sandbox to expand.
#[test]
fn one_approval_id_gets_one_resolution() {
    let d = Dirs::new("ids");
    std::fs::create_dir_all(d.outside().join(".git")).unwrap();
    let person = Person::new(vec![], vec![]);
    let mut session = Session::new("mock", "test", &d.ws());
    session.ephemeral = true;
    let git = d.outside().join(".git/config");
    let r = run(&d, "allow_all", &person, true, &mut session, &[format!("touch {}", git.display())]);
    let want = format!("write {}", git.display());
    assert_eq!(expansion_events(&r.events), vec![("deny".into(), "policy".into(), want)]);
    let (resolved, _) = resolutions(&r.events);
    assert!(resolved.values().all(|n| *n == 1), "{resolved:?}");
    let call = resolved.keys().find(|k| !k.contains(':')).unwrap().clone();
    assert!(resolved.contains_key(&format!("{call}:expansion-1")), "{resolved:?}");

    // Asked about the call, the expansion and the re-run: three ids, one
    // resolution each, and each request is answered under its own id.
    std::fs::remove_dir_all(d.outside().join(".git")).unwrap();
    let person = Person::new(vec![Answer::Yes, Answer::Yes], vec![Expand::Once]);
    let r = run(&d, "ordered_rules", &person, true, &mut session, &[touch(&d.outside(), "a")]);
    assert!(d.outside().join("a").exists(), "{:?}", r.results);
    let (resolved, requested) = resolutions(&r.events);
    assert_eq!(resolved.len(), 3, "{resolved:?}");
    assert!(resolved.values().all(|n| *n == 1), "{resolved:?}");
    let call = resolved.keys().find(|k| !k.contains(':')).unwrap().clone();
    let ids = [call.clone(), format!("{call}:expansion-1"), format!("{call}:rerun")];
    assert_eq!(requested, ids.to_vec());
    assert!(ids.iter().all(|i| resolved.contains_key(i)), "{resolved:?}");
}

// Review fix M1 (iteration 318, SPEC-0006 AC145): "always for this session"
// is kept only when the re-run runs: declined at its own approval prompt, it
// leaves no grant, and the result says nothing was kept.
#[test]
fn a_session_grant_is_kept_only_when_the_rerun_runs() {
    let d = Dirs::new("keep");
    let person = Person::new(vec![Answer::Yes, Answer::No], vec![Expand::Session]);
    let mut session = Session::new("mock", "test", &d.ws());
    session.ephemeral = true;
    let r = run(&d, "ordered_rules", &person, true, &mut session, &[touch(&d.outside(), "a")]);
    assert!(session.sandbox_grants.is_empty(), "{:?}", session.sandbox_grants);
    assert!(r.results[0].1.contains("nothing was kept"), "{:?}", r.results[0]);
    assert!(!r.results[0].1.contains("for the rest of this session"), "{:?}", r.results[0]);

    // Allowed, it runs and the grant stays.
    let person = Person::new(vec![Answer::Yes, Answer::Yes], vec![Expand::Session]);
    run(&d, "ordered_rules", &person, true, &mut session, &[touch(&d.outside(), "b")]);
    assert_eq!(session.sandbox_grants.writable, vec![d.outside().display().to_string()]);
}

// Review fix M3 (iteration 320, SPEC-0006 AC134, AC147): a host grant reaches the
// egress proxy: the re-run's confinement lets exactly that host through, and
// the next command's doesn't.
#[test]
fn a_host_grant_reaches_the_proxy_on_the_rerun() {
    let d = Dirs::new("host");
    let person = Person::new(vec![], vec![Expand::Once]);
    let mut session = Session::new("mock", "test", &d.ws());
    session.ephemeral = true;
    let cmds = ["fetch pypi.org".to_string(), "fetch pypi.org".to_string()];
    let r = run(&d, "allow_all", &person, true, &mut session, &cmds);
    assert_eq!(person.asked.lock().unwrap()[0].grant, Grant::Host("pypi.org".into()));
    assert_eq!(r.writable, vec![vec![], vec!["pypi.org".to_string()], Vec::<String>::new()]);
    assert!(r.results[0].0 && r.results[0].1.contains("network pypi.org"), "{:?}", r.results[0]);
    // The model saw the re-run's result, not the refusal.
    assert!(
        r.requests[1].contains("network pypi.org") && !r.requests[1].contains("proxy refused"),
        "{}",
        r.requests[1]
    );
}

/// A git repository in `d`'s workspace (writing subagents need one), or
/// false without git.
#[cfg(unix)]
fn git_init(d: &Dirs) -> bool {
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(d.ws())
            .output()
            .is_ok_and(|o| o.status.success())
    };
    if !git(&["init", "-q"]) {
        return false;
    }
    std::fs::write(d.ws().join("a.txt"), "one\n").unwrap();
    git(&["add", "."]) && git(&["commit", "-q", "-m", "init"])
}

// Review fix M3 (iteration 320, SPEC-0006 AC131, AC147): a subagent's call is never
// offered an expansion (its sandbox is its worktree): a writing subagent's
// refused write is reported as it is, no one is asked, and no expansion
// event is emitted.
#[cfg(unix)] // Writing subagents need an OS sandbox (none on Windows).
#[test]
fn subagents_are_never_offered_an_expansion() {
    let d = Dirs::new("subagent");
    if !git_init(&d) {
        return;
    }
    let person = Person::new(vec![], vec![Expand::Session]);
    let mut session = Session::new("mock", "test", &d.ws());
    session.ephemeral = true;
    let turns = vec![
        json!({"tool_calls": [{"name": "task", "input": {"prompt": "run", "isolation": "worktree"}}]}),
        json!({"tool_calls": [{"name": "bash", "input": {"command": touch(&d.outside(), "a")}}]}),
        json!({"text": "REPORT"}),
        json!({"text": "done"}),
    ];
    let r = run_turns(&d, "allow_all", &person, true, &mut session, turns, true);
    assert_eq!(r.writable.len(), 1, "the subagent's command ran once: {:?}", r.writable);
    assert!(person.asked.lock().unwrap().is_empty());
    assert!(expansion_events(&r.events).is_empty(), "{:?}", expansion_events(&r.events));
    // What the subagent saw: the refusal as it was, with no expansion note.
    let child = &r.requests[2];
    assert!(child.contains("Read-only file system") && !child.contains("expanded"), "{child}");
    assert!(!d.outside().join("a").exists());
    assert!(session.sandbox_grants.is_empty());
}

// Review fix C1 (iteration 326, SPEC-0006 AC151): when the sandbox can't be
// set up with the grant, the re-run never ran: "always" keeps nothing, the
// result says the command did not run (not "Result of the re-run"), and the
// next command runs with the sandbox as it was.
#[test]
fn a_rerun_whose_sandbox_cant_be_set_up_keeps_nothing() {
    let d = Dirs::new("nosetup");
    let dir = d.0.join("nosetup");
    std::fs::create_dir_all(&dir).unwrap();
    let person = Person::new(vec![], vec![Expand::Session]);
    let mut session = Session::new("mock", "test", &d.ws());
    session.ephemeral = true;
    let cmds = [touch(&dir, "a"), touch(&d.outside(), "b")];
    let r = run(&d, "allow_all", &person, true, &mut session, &cmds);
    assert!(session.sandbox_grants.is_empty(), "{:?}", session.sandbox_grants);
    let first = &r.results[0];
    assert!(!first.0, "{first:?}");
    assert!(
        first.1.contains("could not be set up with it, so the command did not run and nothing was kept"),
        "{first:?}"
    );
    assert!(
        !first.1.contains("Result of the re-run") && !first.1.contains("for the rest of this session"),
        "{first:?}"
    );
    // The next command's confinement has no grant.
    assert_eq!(r.writable[2], Vec::<String>::new(), "{:?}", r.writable);
    assert!(!dir.join("a").exists());
}

// Review fix C2 (iteration 327, SPEC-0006 AC152): a command edited at the
// re-run's approval prompt is a new call: it runs without the expansion just
// approved and is never offered one of its own (no nested expansion, no
// grant), and the note says what happened.
#[cfg(unix)]
#[test]
fn an_edit_at_the_reruns_prompt_opens_no_second_expansion() {
    let d = Dirs::new("edit-rerun");
    let other = d.0.join("other");
    std::fs::create_dir_all(&other).unwrap();
    let edited = touch(&other, "y");
    let person =
        Person::new(vec![Answer::Yes, Answer::Edit(edited.clone()), Answer::Yes], vec![Expand::Once, Expand::Session]);
    let mut session = Session::new("mock", "test", &d.ws());
    session.ephemeral = true;
    let r = run(&d, "ordered_rules", &person, true, &mut session, &[touch(&d.outside(), "a")]);
    assert_eq!(person.asked.lock().unwrap().len(), 1, "asked about one expansion only");
    assert!(session.sandbox_grants.is_empty(), "{:?}", session.sandbox_grants);
    assert!(!other.join("y").exists() && !d.outside().join("a").exists());
    // The original run, then the edited command with the sandbox as it was.
    assert_eq!(r.writable, vec![Vec::<String>::new(), Vec::new()], "{:?}", r.writable);
    let out = &r.results[0].1;
    assert!(out.contains("edited the command at the re-run's approval prompt"), "{out}");
    assert!(out.contains("without the expansion, and nothing was kept"), "{out}");
    assert!(!out.contains("for the rest of this session") && !out.contains("Result of the re-run"), "{out}");
    let (_, requested) = resolutions(&r.events);
    assert!(!requested.iter().any(|i| i.contains(":rerun:")), "{requested:?}");
}

/// A person who answers "always" to an expansion, after its closure changed
/// the file system while the prompt was open.
#[cfg(unix)]
struct Racer(Box<dyn Fn() + Send + Sync>);

#[cfg(unix)]
impl Approver for Racer {
    fn is_person(&self) -> bool {
        true
    }
    fn approve(&self, _: &str, _: &Action, _: &Value) -> Answer {
        Answer::Yes
    }
    fn approve_expansion(&self, _: &Request) -> Expand {
        (self.0)();
        Expand::Session
    }
}

// Review fix M2 (iteration 330, SPEC-0006 AC155): a grant is checked again
// once the prompt has closed: a repository that appeared in the directory
// while it was open refuses it, nothing is re-run or kept, and the decision
// is the guard's.
#[cfg(unix)]
#[test]
fn a_grant_is_checked_again_when_the_prompt_closes() {
    let d = Dirs::new("recheck-prompt");
    let git = d.outside().join("clone/.git");
    let racer = Racer(Box::new(move || std::fs::create_dir_all(&git).unwrap()));
    let mut session = Session::new("mock", "test", &d.ws());
    session.ephemeral = true;
    let r = run(&d, "allow_all", &racer, true, &mut session, &[touch(&d.outside(), "a")]);
    assert_eq!(r.writable.len(), 1, "not re-run: {:?}", r.writable);
    assert!(session.sandbox_grants.is_empty(), "{:?}", session.sandbox_grants);
    assert!(!d.outside().join("a").exists());
    let out = &r.results[0].1;
    assert!(out.contains("changed while the prompt was open") && out.contains("it holds"), "{out}");
    let want = format!("write {}", d.outside().display());
    assert_eq!(
        expansion_events(&r.events),
        vec![("requested".into(), String::new(), want.clone()), ("deny".into(), "guard".into(), want)]
    );
}

// Review fix M2 (iteration 330, SPEC-0006 AC155): a session grant is checked
// again before each later use: once a repository has appeared in it, the
// grant is dropped with a warning and a note, and the command runs without it.
#[cfg(unix)]
#[test]
fn a_session_grant_is_dropped_when_a_repository_appears_in_it() {
    let d = Dirs::new("recheck-later");
    let person = Person::new(vec![], vec![Expand::Session]);
    let mut session = Session::new("mock", "test", &d.ws());
    session.ephemeral = true;
    run(&d, "allow_all", &person, true, &mut session, &[touch(&d.outside(), "a")]);
    let dir = d.outside().display().to_string();
    assert_eq!(session.sandbox_grants.writable, vec![dir.clone()]);
    // A bare repository is moved in by someone outside the sandbox.
    let bare = d.outside().join("proj.git");
    for sub in ["objects", "refs", "hooks"] {
        std::fs::create_dir_all(bare.join(sub)).unwrap();
    }
    std::fs::write(bare.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    let r = run(&d, "allow_all", &person, true, &mut session, &[touch(&bare.join("hooks"), "post-receive")]);
    assert!(session.sandbox_grants.is_empty(), "{:?}", session.sandbox_grants);
    assert_eq!(r.writable, vec![Vec::<String>::new()], "ran without the grant");
    assert!(!bare.join("hooks/post-receive").exists());
    let out = &r.results[0].1;
    assert!(out.contains(&format!("`write {dir}`")) && out.contains("was dropped"), "{out}");
    assert!(out.contains("git repository's internals"), "{out}");
    assert!(
        r.events
            .iter()
            .any(|e| matches!(e, Event::Warning { message } if message.contains("dropped the sandbox expansion"))),
        "{:?}",
        r.events
    );
}

// SPEC-0005 AC133 (review-regress5, iteration 745): hooks run outside the
// sandbox, and their files are pinned only where the agent could write when
// the session started. An expansion (once or for the session) that would make
// a file a hook runs writable, unpinned, is refused without asking.
#[test]
fn an_expansion_over_an_unpinned_hook_file_is_refused() {
    let d = Dirs::new("hookfile");
    std::fs::write(d.outside().join("lint.sh"), "exit 0\n").unwrap();
    let hook = oxgraft_core::hooks::Hook {
        event: oxgraft_core::hooks::HookEvent::PostTool,
        tools: vec!["bash".into()],
        // As a Windows user writes it for `sh` (where `\` is an escape): no
        // `\\?\` prefix, forward slashes.
        command: format!(
            "sh {}",
            d.outside().join("lint.sh").display().to_string().trim_start_matches(r"\\?\").replace('\\', "/")
        ),
        timeout_secs: 5,
        start_in: None,
        cwd: None,
    };
    let pins = oxgraft_core::hooks::Pins::take(&[hook], &d.ws(), &[], true, oxgraft_core::hooks::ShellSyntax::Sh);
    for answer in [Expand::Once, Expand::Session] {
        let person = Person::new(vec![], vec![answer]);
        let mut session = Session::new("mock", "test", &d.ws());
        session.ephemeral = true;
        let turns = vec![
            json!({"tool_calls": [{"name": "bash", "input": {"command": touch(&d.outside(), "a")}}]}),
            json!({"text": "done"}),
        ];
        let pins = std::sync::Arc::new(pins.clone());
        let r = run_turns_with(&d, "allow_all", &person, true, &mut session, turns, false, |c| c.hook_pins = pins);
        assert!(person.asked.lock().unwrap().is_empty(), "not offered");
        assert_eq!(r.writable.len(), 1, "not re-run");
        assert!(!d.outside().join("a").exists());
        assert!(r.results[0].1.contains("lint.sh") && r.results[0].1.contains("hook"), "{:?}", r.results);
        let want = format!("write {}", d.outside().display());
        assert_eq!(expansion_events(&r.events), vec![("deny".into(), "policy".into(), want)]);
        assert!(session.sandbox_grants.is_empty());
    }
}

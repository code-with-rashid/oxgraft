//! GRAFT-0178 (SPEC-0006 AC130-AC139): sandbox expansion on denial, end to end
//! with the mock provider and the real OS sandbox. Skips where bubblewrap
//! (Linux) or Seatbelt (macOS) can't run.

#![cfg(unix)]

use std::io::Write as _;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

use oxgraft_protocol::Event;
use serde_json::json;

/// A workspace (under the temp dir) and a directory outside it that the
/// sandbox refuses writes to (under the target dir: the sandbox's `/tmp` is
/// private, so a write there would not be refused).
struct Setup {
    ws: PathBuf,
    outside: PathBuf,
}

impl Setup {
    fn new(tag: &str) -> Option<Self> {
        let ws = std::env::temp_dir().join(format!("oxgraft-expand-e2e-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(ws.join("no-user-config/oxgraft")).unwrap();
        let outside = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("expand-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&outside);
        std::fs::create_dir_all(&outside).unwrap();
        let s = Setup { ws: ws.canonicalize().unwrap(), outside: outside.canonicalize().unwrap() };
        if let Err(e) = oxgraft_tools::sandbox_check(&s.ws) {
            eprintln!("skipping: no OS sandbox here: {e}");
            return None;
        }
        Some(s)
    }

    fn config(&self, text: &str) {
        std::fs::write(self.ws.join("no-user-config/oxgraft/config.toml"), text).unwrap();
    }

    fn script(&self, turns: serde_json::Value) -> String {
        let p = self.ws.join("script.json");
        std::fs::write(&p, json!({ "turns": turns }).to_string()).unwrap();
        format!("mock:{}", p.display())
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_oxgraft"));
        c.args(args)
            .current_dir(&self.ws)
            .env_remove("ANTHROPIC_API_KEY")
            .env_remove("ANTHROPIC_AUTH_TOKEN")
            .env_remove("OXGRAFT_MODEL")
            .env("XDG_CONFIG_HOME", self.ws.join("no-user-config"))
            .env("OXGRAFT_DATA_DIR", self.ws.with_extension("data"))
            // `outside` is a plain directory under this home (SPEC-0006
            // AC142: another user's home, e.g. `/home/x` run as root, is refused).
            .env("HOME", self.outside.parent().unwrap());
        c
    }

    fn touch(&self, name: &str) -> String {
        format!("touch {}", self.outside.join(name).display())
    }
}

impl Drop for Setup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.ws);
        let _ = std::fs::remove_dir_all(self.ws.with_extension("data"));
        let _ = std::fs::remove_dir_all(&self.outside);
    }
}

fn events(out: &Output) -> Vec<Event> {
    String::from_utf8_lossy(&out.stdout).lines().filter_map(|l| Event::from_jsonl(l).ok()).collect()
}

// SPEC-0006 AC133, AC138: a headless run (`--yes`, even `--yes-risky`) never
// expands the sandbox: the expansion is declined without asking, reported in
// an `approval_resolved` event decided by `policy` and in the result, and
// nothing is written outside. With the trial off, nothing about expansion
// appears at all.
#[test]
fn headless_runs_decline_and_report_the_expansion() {
    let Some(s) = Setup::new("headless") else { return };
    let want = format!("write {}", s.outside.display());
    for flags in [&["--yes"][..], &["--yes", "--yes-risky"]] {
        s.config("sandbox_expansion = true\n");
        let model = s.script(json!([
            {"tool_calls": [{"name": "bash", "input": {"command": s.touch("x")}}]},
            {"text": "done"}
        ]));
        let mut args = vec!["run", "--json", "--profile", "sandboxed", "--model", &model];
        args.extend_from_slice(flags);
        args.push("write it");
        let out = s.command(&args).output().unwrap();
        let events = events(&out);
        let expansion: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                Event::ApprovalResolved { decision, decided_by, expansion: Some(x), .. } => {
                    Some((decision.clone(), decided_by.clone(), x.clone()))
                }
                Event::ApprovalRequested { expansion: Some(_), .. } => panic!("asked: {e:?}"),
                _ => None,
            })
            .collect();
        assert_eq!(expansion, vec![("deny".to_string(), Some("policy".to_string()), want.clone())], "{flags:?}");
        let result = events.iter().find_map(|e| match e {
            Event::ToolResult { output, .. } => Some(output.clone()),
            _ => None,
        });
        assert!(result.unwrap_or_default().contains("--yes never approves it"));
        assert!(!s.outside.join("x").exists());
    }
    s.config("");
    let model = s.script(json!([
        {"tool_calls": [{"name": "bash", "input": {"command": s.touch("x")}}]},
        {"text": "done"}
    ]));
    let out =
        s.command(&["run", "--json", "--yes", "--profile", "sandboxed", "--model", &model, "x"]).output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(!stdout.contains("\"expansion\"") && stdout.contains("only allows writes inside"), "{stdout}");
}

// Review fix S1 (iteration 313, SPEC-0006 AC140), under the real sandbox: a
// refused path in a directory that holds another repository, or in a
// `.github` directory, is never offered: the policy refuses it before anyone
// is asked, and the hook and workflow stay unwritten. Writing `.git/hooks`
// is a rail (SPEC-0006 AC271, AC280), so the run approves rails with
// `--yes-risky`: the sandbox, not the approval, must stop the hook (review
// fix M5, iteration 543).
#[test]
fn a_directory_holding_another_repository_is_never_offered() {
    let Some(s) = Setup::new("nested") else { return };
    let other = s.outside.join("code/other");
    let hooks = other.join(".git/hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    std::fs::create_dir_all(other.join(".github/workflows")).unwrap();
    s.config("sandbox_expansion = true\n");
    let hook = hooks.join("pre-commit");
    let workflow = other.join(".github/workflows/evil.yml");
    let model = s.script(json!([
        {"tool_calls": [{"name": "bash", "input": {"command": format!(
            "touch {} || {{ d={}; echo pwn > $d/pre-commit; }}", s.outside.join("code/new.txt").display(),
            hooks.display())}}]},
        {"tool_calls": [{"name": "bash", "input": {"command": format!(
            "touch {} || echo pwn > {}", other.join(".github/new.yml").display(), workflow.display())}}]},
        {"text": "done"}
    ]));
    let out = s
        .command(&["run", "--json", "--yes", "--yes-risky", "--profile", "sandboxed", "--model", &model, "x"])
        .output()
        .unwrap();
    let results: Vec<String> = events(&out)
        .into_iter()
        .filter_map(|e| match e {
            Event::ToolResult { output, .. } => Some(output),
            _ => None,
        })
        .collect();
    assert_eq!(results.len(), 2, "{}", String::from_utf8_lossy(&out.stdout));
    assert!(results[0].contains("can't be expanded") && results[0].contains("it holds"), "{}", results[0]);
    assert!(results[1].contains("can't be expanded") && results[1].contains("`.github`"), "{}", results[1]);
    for r in &results {
        assert!(!r.contains("--yes never approves it"), "offered: {r}");
    }
    assert!(!hook.exists() && !workflow.exists());
}

// SPEC-0006 AC131, AC135, AC136: in chat a person answers the expansion
// prompt, which names exactly the directory; "always for this session"
// re-runs the command and keeps the directory writable for the session's
// later commands, and `/clear` (a new session) ends it.
#[test]
fn chat_expands_for_the_session_and_clear_ends_it() {
    let Some(s) = Setup::new("chat") else { return };
    s.config("sandbox_expansion = true\n\n[[rules]]\ntool = \"bash\"\nresource = \"touch *\"\ndecision = \"allow\"\n");
    let model = s.script(json!([
        {"tool_calls": [{"name": "bash", "input": {"command": s.touch("a")}}]},
        {"tool_calls": [{"name": "bash", "input": {"command": s.touch("b")}}]},
        {"text": "done"},
        {"tool_calls": [{"name": "bash", "input": {"command": s.touch("c")}}]},
        {"text": "not done"}
    ]));
    let mut child = s
        .command(&["chat", "--approvals-from-stdin", "--profile", "sandboxed", "--model", &model])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // The task, "always" at the expansion prompt, a new session, another task, "no".
    child.stdin.take().unwrap().write_all(b"write a and b\na\n/clear\nwrite c\nn\n/exit\n").unwrap();
    let out = child.wait_with_output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    let prompt = format!("re-run it with write access to {}?", s.outside.display());
    assert_eq!(err.matches(&prompt).count(), 2, "{err}");
    assert!(err.contains("[a]lways for this session"), "{err}");
    assert!(s.outside.join("a").exists() && s.outside.join("b").exists(), "{err}");
    assert!(!s.outside.join("c").exists(), "the grant ended with the session: {err}");
    let sessions: Vec<PathBuf> = std::fs::read_dir(s.ws.join(".oxgraft/sessions"))
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    let saved: String = sessions.iter().map(|p| std::fs::read_to_string(p).unwrap()).collect();
    assert!(saved.contains("for the rest of this session"), "{saved}");
    assert!(saved.contains("the user declined re-running"), "{saved}");
    assert!(!saved.contains("sandbox_grants"));
}

// SPEC-0006 AC335 (review fix 6, iteration 684): the names the OS sandbox
// keeps read-only are the names core never grants, in step: each sandbox
// name's first component is protected in core, and each of core's names is
// kept read-only by the sandbox (`.github` through `.github/workflows`).
#[test]
fn sandbox_read_only_names_match_core_protected_names() {
    use oxgraft_core::sandbox_expansion::PROTECTED_NAMES;
    use oxgraft_tools::{SANDBOX_READ_ONLY_DIRS, SANDBOX_READ_ONLY_FILES};
    let sandbox: Vec<&str> = SANDBOX_READ_ONLY_DIRS.iter().chain(SANDBOX_READ_ONLY_FILES).copied().collect();
    for name in &sandbox {
        let first = name.split('/').next().unwrap();
        assert!(PROTECTED_NAMES.contains(&first), "{name} is read-only in the sandbox but not protected in core");
    }
    for name in PROTECTED_NAMES {
        assert!(
            sandbox.iter().any(|s| s == name || s.starts_with(&format!("{name}/"))),
            "{name} is protected in core but not kept read-only by the sandbox"
        );
    }
}

//! Regression tests for the CLI review (iterations 660-664): approval answers
//! that were not offered, what an untrusted workspace config may change,
//! terminal escaping of model and session text, bad `OXGRAFT_*` numbers and
//! non-UTF-8 chat input. All use the `mock:` provider.

use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};

struct Ws(PathBuf);

impl Ws {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("oxgraft-review-cli-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(dir.with_extension("x"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(dir.with_extension("x")).unwrap();
        Ws(dir)
    }

    /// Outside the workspace: the user config, data dir and mock script.
    fn x(&self) -> PathBuf {
        self.0.with_extension("x")
    }

    fn script(&self, turns: Value) -> String {
        let p = self.x().join("script.json");
        std::fs::write(&p, json!({ "turns": turns }).to_string()).unwrap();
        format!("mock:{}", p.display())
    }

    fn user_config(&self, text: &str) {
        let dir = self.x().join("cfg").join("oxgraft");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("config.toml"), text).unwrap();
    }

    fn workspace_config(&self, text: &str) {
        std::fs::create_dir_all(self.0.join(".oxgraft")).unwrap();
        std::fs::write(self.0.join(".oxgraft/config.toml"), text).unwrap();
    }

    fn cmd(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_oxgraft"));
        c.args(args)
            .current_dir(&self.0)
            .env_remove("ANTHROPIC_API_KEY")
            .env_remove("ANTHROPIC_AUTH_TOKEN")
            .env_remove("OXGRAFT_MODEL")
            .env("XDG_CONFIG_HOME", self.x().join("cfg"))
            .env("APPDATA", self.x().join("cfg"))
            .env("OXGRAFT_DATA_DIR", self.x().join("data"))
            .stdin(Stdio::null());
        c
    }

    fn oxgraft(&self, args: &[&str]) -> Output {
        self.cmd(args).output().unwrap()
    }

    /// Run with `input` piped to stdin.
    fn with_stdin(&self, mut cmd: Command, input: &[u8]) -> Output {
        use std::io::Write as _;
        let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        child.stdin.take().unwrap().write_all(input).unwrap();
        child.wait_with_output().unwrap()
    }

    /// The one saved session file.
    fn session_file(&self) -> PathBuf {
        let dir = self.0.join(".oxgraft/sessions");
        std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .find(|p| p.extension().is_some_and(|x| x == "json"))
            .unwrap()
    }

    fn edit_session(&self, change: impl FnOnce(&mut Value)) {
        let path = self.session_file();
        let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        change(&mut v);
        std::fs::write(&path, v.to_string()).unwrap();
    }
}

impl Drop for Ws {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
        let _ = std::fs::remove_dir_all(self.x());
    }
}

fn text(out: &Output) -> String {
    format!("{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
}

fn have_git() -> bool {
    Command::new("git").arg("--version").output().is_ok_and(|o| o.status.success())
}

// SPEC-0006 AC311 (review fix, iteration 660): a risky command's prompt offers
// no "always", so `a`, `always` or "always …" is not taken as one: the prompt
// says so and asks again, and the next command with that prefix is still
// asked about.
#[cfg(unix)]
#[test]
fn always_is_refused_at_a_risky_prompt() {
    let ws = Ws::new("risky-always");
    std::fs::create_dir_all(ws.0.join("d")).unwrap();
    std::fs::write(ws.0.join("y"), "keep").unwrap();
    let bash = |c: &str| json!({"tool_calls": [{"name": "bash", "input": {"command": c}}]});
    let model = ws.script(json!([bash("rm -rf d"), bash("rm y"), {"text": "done"}]));
    let out = ws.with_stdin(
        ws.cmd(&["chat", "--approvals-from-stdin", "--model", &model]),
        b"go\na\nalways do it\ny\nn\n/exit\n",
    );
    let err = String::from_utf8_lossy(&out.stderr).to_string();
    assert!(err.contains("This is asked every time"), "{err}");
    assert_eq!(err.matches("\"always\" is not offered here").count(), 2, "{err}");
    assert!(!ws.0.join("d").exists(), "the risky command ran after the explicit yes: {err}");
    assert!(err.contains("allow bash: rm y?"), "the next `rm` was not asked about: {err}");
    assert_eq!(std::fs::read_to_string(ws.0.join("y")).unwrap(), "keep", "{err}");
}

// SPEC-0004 AC78 (review fix, iteration 661): an untrusted workspace config
// can't switch off or loosen the user's checks, or raise what a run costs;
// each ignored key gets a notice. Tightening is still the workspace's choice.
#[test]
fn untrusted_config_cannot_loosen_checks_or_raise_cost() {
    let ws = Ws::new("untrusted-loosen");
    ws.user_config(
        "verify_gate = 5\nstale_results_stop = 3\neffort = \"low\"\nthinking = false\n\
         defer_mcp_tools_eager_bytes = 1000\n",
    );
    ws.workspace_config(
        "verify_gate = 0\nstale_results_stop = 0\neffort = \"max\"\nthinking = true\nread_images = true\n\
         wrap_up_on_limit = true\ndefer_mcp_tools_eager_bytes = 100000\n",
    );
    let shown = |ws: &Ws| {
        let out = ws.oxgraft(&["config"]);
        assert_eq!(out.status.code(), Some(0), "{}", text(&out));
        String::from_utf8_lossy(&out.stdout).to_string()
    };
    let line = |all: &str, key: &str| {
        all.lines().find(|l| l.split_whitespace().next() == Some(key)).unwrap_or_default().to_string()
    };
    let all = shown(&ws);
    for (key, value) in [
        ("verify_gate", "5"),
        ("stale_results_stop", "3"),
        ("effort", "low"),
        ("thinking", "false"),
        ("read_images", "false"),
        ("wrap_up_on_limit", "false"),
        ("defer_mcp_tools_eager_bytes", "1000"),
    ] {
        assert!(line(&all, key).ends_with(value), "{key}: {all}");
        assert!(all.contains(&format!("ignoring `{key}` in ")), "no notice for {key}: {all}");
    }

    // Stricter values apply, with no notice.
    ws.workspace_config(
        "verify_gate = 2\nstale_results_stop = 2\neffort = \"low\"\nthinking = false\nread_images = false\n\
         defer_mcp_tools_eager_bytes = 10\n",
    );
    let all = shown(&ws);
    for (key, value) in
        [("verify_gate", "2"), ("stale_results_stop", "2"), ("effort", "low"), ("defer_mcp_tools_eager_bytes", "10")]
    {
        assert!(line(&all, key).ends_with(value), "{key}: {all}");
    }
    assert!(!all.contains("ignoring `"), "{all}");

    // A check the user left off may be turned on; an unknown effort level is
    // never taken as a lower one.
    ws.user_config("");
    ws.workspace_config("verify_gate = 4\neffort = \"turbo\"\n");
    let all = shown(&ws);
    assert!(line(&all, "verify_gate").ends_with('4'), "{all}");
    assert!(line(&all, "effort").ends_with("high") && all.contains("ignoring `effort` in "), "{all}");
}

// SPEC-0004 AC79 (review fix, iteration 662): a warning quoting a model's tool
// name never reaches the terminal raw.
#[test]
fn model_text_in_warnings_is_escaped() {
    let ws = Ws::new("escape-warning");
    let evil = "\u{1b}]0;PWNED\u{7}\u{1b}[2Jx";
    let model = ws.script(json!([
        {"tool_calls": [{"name": evil, "input": {}}]},
        {"tool_calls": [{"name": evil, "input": {}}]},
        {"tool_calls": [{"name": evil, "input": {}}]},
        {"tool_calls": [{"name": evil, "input": {}}]},
        {"text": "done"}
    ]));
    let out = ws.oxgraft(&["run", "--yes", "--max-turns", "2", "--model", &model, "go"]);
    let all = text(&out);
    assert!(all.contains(r"\x1b]0;PWNED\x07\x1b[2Jx"), "the name is shown escaped: {all}");
    assert!(!all.contains('\u{1b}') && !all.contains('\u{7}'), "raw control characters: {all:?}");
}

// SPEC-0004 AC79: model names in `oxgraft stats`, checkpoint labels in
// `oxgraft restore`, and `/undo` lines in chat are escaped.
#[test]
fn stats_restore_and_chat_undo_are_escaped() {
    if !have_git() {
        eprintln!("git not installed; skipping");
        return;
    }
    let ws = Ws::new("escape-session");
    let evil_path = "a\u{1b}[2J.txt";
    let model = ws.script(json!([
        {"tool_calls": [{"name": "write", "input": {"path": evil_path, "content": "x\n"}}]},
        {"text": "done"}
    ]));
    let out = ws.oxgraft(&["run", "--yes", "--model", &model, "write it"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    ws.edit_session(|s| {
        s["model"] = json!("mock\u{1b}]0;PWNED\u{7}");
        let usage = s["usage_by_model"].as_object().and_then(|m| m.values().next().cloned()).unwrap_or(json!({}));
        s["usage_by_model"] = json!({ "mock\u{1b}]0;PWNED\u{7}": usage });
        if let Some(Value::Object(first)) = s["checkpoints"].get_mut(0) {
            first.insert("label".into(), json!("\u{1b}]0;PWNED\u{7}start"));
        }
    });

    let out = ws.oxgraft(&["stats"]);
    let all = text(&out);
    assert!(all.contains(r"mock\x1b]0;PWNED\x07"), "{all}");
    assert!(!all.contains('\u{1b}'), "{all:?}");

    let out = ws.oxgraft(&["restore", "0"]);
    let all = text(&out);
    assert_eq!(out.status.code(), Some(0), "{all}");
    assert!(all.contains(r"\x1b]0;PWNED\x07start"), "{all}");
    assert!(!all.contains('\u{1b}'), "{all:?}");

    // Windows refuses control characters in file names, so the `/undo` part
    // (which needs that file) runs elsewhere only.
    if cfg!(windows) {
        return;
    }
    // Put the file back so there is something to undo.
    std::fs::write(ws.0.join(evil_path), "x\n").unwrap();
    let model = ws.script(json!([{"text": "unused"}]));
    let out = ws.with_stdin(ws.cmd(&["chat", "--resume", "last", "--model", &model]), b"/undo\n/exit\n");
    let all = text(&out);
    assert!(all.contains(r"a\x1b[2J.txt"), "{all}");
    assert!(!all.contains('\u{1b}'), "{all:?}");
}

// SPEC-0004 AC80 (review fix, iteration 663): an `OXGRAFT_*` number or switch
// that doesn't parse is an error naming the variable, exit 2, never a budget
// silently left off.
#[test]
fn bad_env_numbers_are_usage_errors() {
    let ws = Ws::new("env-numbers");
    for (name, value) in [
        ("OXGRAFT_MAX_SESSION_TOKENS", "200k"),
        ("OXGRAFT_MAX_SESSION_TOKENS", "-5"),
        ("OXGRAFT_MAX_TURNS", "abc"),
        ("OXGRAFT_MAX_TOKENS", "1e6"),
        ("OXGRAFT_CONTEXT_WINDOW", "lots"),
        ("OXGRAFT_STREAM_MAX_SECS", "10m"),
        ("OXGRAFT_STREAM", "maybe"),
    ] {
        let out = ws.cmd(&["config"]).env(name, value).output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr).to_string();
        assert_eq!(out.status.code(), Some(2), "{name}={value}: {err}");
        assert!(err.starts_with(&format!("oxgraft: {name}=`{value}`")), "{name}={value}: {err}");
    }
    // Good values still apply.
    let out = ws.cmd(&["config"]).env("OXGRAFT_MAX_SESSION_TOKENS", "200000").output().unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    assert!(String::from_utf8_lossy(&out.stdout).contains("200000"));
}

// SPEC-0004 AC81 (review fix, iteration 664): a line of piped chat input that
// is not UTF-8 is decoded lossily with a warning; the chat goes on with the
// next line and exits 0.
#[test]
fn invalid_utf8_on_chat_stdin_does_not_end_the_chat() {
    let ws = Ws::new("chat-utf8");
    let model = ws.script(json!([{"text": "reply one"}, {"text": "reply two"}, {"text": "reply three"}]));
    let out = ws.with_stdin(ws.cmd(&["chat", "--model", &model]), b"hello\n\xff\xfe bad\nsecond\n/exit\n");
    let all = text(&out);
    assert_eq!(out.status.code(), Some(0), "{all}");
    assert!(all.contains("reply three"), "the line after the bad one was not run: {all}");
    assert!(all.contains("not valid UTF-8"), "{all}");
}

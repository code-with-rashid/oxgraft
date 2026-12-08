//! User hooks around tool calls (GRAFT-0018, after Claude Code's hooks).
//!
//! ```toml
//! [[hooks]]
//! event = "post_tool"        # pre_tool | post_tool | session_end
//! tools = ["edit", "write"]  # empty = every tool
//! command = "cargo fmt --all"
//! ```
//!
//! The command runs in the workspace with `OXGRAFT_HOOK_EVENT`, `OXGRAFT_TOOL`,
//! `OXGRAFT_TOOL_INPUT` (JSON) and, for post_tool, `OXGRAFT_TOOL_OUTPUT`.
//! Exit code 2 is feedback for the model: a pre_tool hook blocks the call with its
//! stderr as the reason; a post_tool hook's stderr is appended to the tool result.
//! Other failures (non-zero exit, timeout, cannot start) of a pre_tool hook block the
//! call (fail closed, GRAFT-0033); for post_tool and session_end they are warnings.
//!
//! A pre_tool hook that exits 0 may print a decision as JSON on stdout
//! (GRAFT-0184, after Qwen Code's PreToolUse `ask`): `{"decision": "ask",
//! "reason": "…"}` sends the call to a person at the approval prompt whatever the
//! mode or rules say (headless: denied); `"deny"`/`"block"` blocks it like exit 2;
//! `"allow"`/`"approve"` changes nothing (the approval policy still decides). The
//! Claude Code shape `{"hookSpecificOutput": {"permissionDecision": "ask",
//! "permissionDecisionReason": "…"}}` is read too; when both are given the strictest
//! wins. Plain stdout that names no decision is ignored, as before; an unknown
//! decision, or a decision that is not exactly one JSON object, blocks (fail closed).

use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use serde::Deserialize;
use wait_timeout::ChildExt;

/// How to run a command line: `program args… <line>`. The CLI sets this to the
/// shell the `bash` tool uses (Git Bash `sh` or PowerShell on Windows), so hooks,
/// `verify_command` and model commands all behave the same.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shell {
    pub program: std::path::PathBuf,
    pub args: Vec<String>,
}

impl Default for Shell {
    fn default() -> Self {
        if cfg!(windows) {
            Self { program: "cmd".into(), args: vec!["/C".into()] }
        } else {
            Self { program: "sh".into(), args: vec!["-c".into()] }
        }
    }
}

impl Shell {
    pub fn command(&self, line: &str) -> Command {
        let mut c = Command::new(&self.program);
        c.args(&self.args).arg(line);
        c
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HookEvent {
    PreTool,
    PostTool,
    SessionEnd,
    /// Before a task reaches the model (GRAFT-0062). Exit 2 blocks it; stdout is
    /// added to the task as context. `OXGRAFT_PROMPT` holds the task.
    UserPrompt,
    /// When a new session starts (GRAFT-0098): stdout is added to the first task as
    /// context (e.g. the current ticket or branch notes). Exit 2 stops the run.
    SessionStart,
    /// When the model wants to finish (GRAFT-0062). Exit 2 sends stderr back as
    /// feedback and the run continues. `OXGRAFT_FINAL_MESSAGE` holds its reply.
    Stop,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hook {
    pub event: HookEvent,
    #[serde(default)]
    pub tools: Vec<String>,
    pub command: String,
    #[serde(default = "default_timeout")]
    pub timeout_secs: u64,
}

fn default_timeout() -> u64 {
    60
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HookResult {
    Ok,
    /// `user_prompt` hooks only: text the hook printed, to add to the task.
    Context(String),
    /// Exit code 2: stderr is feedback for the model.
    Feedback(String),
    /// Hook failed to run or exited non-zero (not 2).
    Failed(String),
    /// `pre_tool` hooks only (GRAFT-0184): the hook asks a person to decide,
    /// with this reason.
    Ask(String),
}

impl Hook {
    pub fn matches(&self, event: HookEvent, tool: &str) -> bool {
        self.event == event && (self.tools.is_empty() || self.tools.iter().any(|t| t == tool))
    }

    pub fn run(
        &self,
        shell: &Shell,
        workspace: &Path,
        event: HookEvent,
        tool: &str,
        input: &str,
        output: Option<&str>,
    ) -> HookResult {
        let mut cmd = shell.command(&self.command);
        let event_name = match event {
            HookEvent::PreTool => "pre_tool",
            HookEvent::PostTool => "post_tool",
            HookEvent::SessionEnd => "session_end",
            HookEvent::UserPrompt => "user_prompt",
            HookEvent::Stop => "stop",
            HookEvent::SessionStart => "session_start",
        };
        let capture = matches!(event, HookEvent::UserPrompt | HookEvent::SessionStart);
        let decides = event == HookEvent::PreTool;
        cmd.current_dir(workspace)
            .stdin(Stdio::null())
            .stdout(if capture || decides { Stdio::piped() } else { Stdio::null() })
            .stderr(Stdio::piped())
            .env("OXGRAFT_HOOK_EVENT", event_name)
            .env("OXGRAFT_TOOL", tool);
        let text: String = input.chars().take(100_000).collect();
        match event {
            HookEvent::UserPrompt => cmd.env("OXGRAFT_PROMPT", text),
            HookEvent::Stop => cmd.env("OXGRAFT_FINAL_MESSAGE", text),
            _ => cmd.env("OXGRAFT_TOOL_INPUT", text),
        };
        if let Some(out) = output {
            cmd.env("OXGRAFT_TOOL_OUTPUT", out.chars().take(100_000).collect::<String>());
        }
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => return HookResult::Failed(format!("hook `{}` could not start: {e}", self.command)),
        };
        let started = Instant::now();
        let err_pipe = PipeReader::spawn(child.stderr.take());
        let out_pipe = PipeReader::spawn(child.stdout.take());
        let timeout = Duration::from_secs(self.timeout_secs.max(1));
        let status = match child.wait_timeout(timeout) {
            Ok(Some(s)) => s,
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return HookResult::Failed(format!("hook `{}` timed out after {}s", self.command, self.timeout_secs));
            }
            Err(e) => return HookResult::Failed(format!("hook `{}`: {e}", self.command)),
        };
        // A process the hook left in the background may still hold its stdout or
        // stderr open: wait for the pipes only until the hook's timeout runs out
        // (review fix 346, SPEC-0005 AC53), then go on with what was read. A
        // pre_tool hook whose output is incomplete blocks the call (fail closed).
        let deadline = (started + timeout).max(Instant::now() + PIPE_GRACE);
        let (err_bytes, err_done) = err_pipe.finish(deadline);
        let (out_bytes, out_done) = out_pipe.finish(deadline);
        if decides && !(err_done && out_done) {
            return HookResult::Failed(format!(
                "hook `{}` exited, but a process it started still held its output open after {}s \
                 (redirect a background command's output, e.g. `cmd >/dev/null 2>&1 &`)",
                self.command, self.timeout_secs
            ));
        }
        // Hook output goes to the model: keep the end of very long output (GRAFT-0093,
        // after Claude Code 2.1.332 shortening hook text over ~50,000 characters).
        // Bytes that are not UTF-8 are replaced, never dropped (review fix 344).
        let err = keep_tail(String::from_utf8_lossy(&err_bytes).trim(), MAX_HOOK_OUTPUT);
        let raw = String::from_utf8_lossy(&out_bytes);
        let out: String = raw.trim().chars().take(20_000).collect();
        match status.code() {
            Some(0) if decides => self.decision(raw.trim()),
            Some(0) if capture && !out.is_empty() => HookResult::Context(out),
            Some(0) => HookResult::Ok,
            Some(2) => {
                HookResult::Feedback(if err.is_empty() { format!("blocked by hook `{}`", self.command) } else { err })
            }
            code => HookResult::Failed(format!("hook `{}` exited with {code:?}: {err}", self.command)),
        }
    }
}

impl Hook {
    /// A pre_tool hook's decision printed on stdout (GRAFT-0184, SPEC-0005
    /// AC47). Plain text that names no decision is `Ok`, as before decisions
    /// existed. Output that looks like a decision but is not exactly one JSON
    /// object (a log line around it, a truncated object) blocks the call, and
    /// when both the legacy `decision` and `permissionDecision` are given the
    /// strictest wins (review fix 344, SPEC-0005 AC51-AC52).
    fn decision(&self, stdout: &str) -> HookResult {
        let v = match serde_json::from_str::<serde_json::Value>(stdout) {
            Ok(serde_json::Value::Object(v)) => v,
            _ if stdout.starts_with('{')
                || stdout.contains("\"decision\"")
                || stdout.contains("\"permissionDecision\"") =>
            {
                return HookResult::Failed(format!(
                    "hook `{}` printed a decision that is not one JSON object; the call is blocked \
                     (print only the JSON object on stdout, logs on stderr)",
                    self.command
                ));
            }
            _ => return HookResult::Ok,
        };
        let specific = v.get("hookSpecificOutput");
        let candidates = [
            (v.get("decision"), v.get("reason")),
            (
                specific.and_then(|s| s.get("permissionDecision")),
                specific.and_then(|s| s.get("permissionDecisionReason")),
            ),
        ];
        // Strictness: unknown (fails closed) > deny > ask > allow.
        let mut strictest: Option<(u8, HookResult)> = None;
        for (decision, reason) in candidates {
            let Some(decision) = decision else { continue };
            let reason = reason.and_then(serde_json::Value::as_str).map(str::trim).filter(|r| !r.is_empty());
            let reason = |fallback: String| reason.map_or(fallback, |r| keep_tail(r, MAX_HOOK_OUTPUT));
            let judged = match decision.as_str() {
                Some("allow" | "approve") => (0, HookResult::Ok),
                Some("ask") => (1, HookResult::Ask(reason(format!("hook `{}` asks for your approval", self.command)))),
                Some("deny" | "block") => {
                    (2, HookResult::Feedback(reason(format!("blocked by hook `{}`", self.command))))
                }
                _ => (
                    3,
                    HookResult::Failed(format!(
                        "hook `{}` printed an unknown decision {decision} (expected ask, deny or allow)",
                        self.command
                    )),
                ),
            };
            if strictest.as_ref().is_none_or(|(rank, _)| judged.0 > *rank) {
                strictest = Some(judged);
            }
        }
        strictest.map_or(HookResult::Ok, |(_, result)| result)
    }
}

/// How long to wait for a hook's pipes after it exits when its timeout has
/// already run out.
const PIPE_GRACE: Duration = Duration::from_millis(250);

/// Reads a child's pipe on a thread, keeping what it has read where the caller
/// can take it without waiting for the end of the stream (review fix 346).
struct PipeReader {
    buf: Arc<Mutex<Vec<u8>>>,
    done: mpsc::Receiver<()>,
}

impl PipeReader {
    fn spawn(pipe: Option<impl std::io::Read + Send + 'static>) -> Self {
        let buf = Arc::new(Mutex::new(Vec::new()));
        let (tx, done) = mpsc::channel();
        let shared = Arc::clone(&buf);
        std::thread::spawn(move || {
            if let Some(mut pipe) = pipe {
                let mut chunk = [0u8; 8192];
                loop {
                    match pipe.read(&mut chunk) {
                        Ok(0) => break,
                        Ok(n) => shared
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .extend_from_slice(&chunk[..n]),
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                        Err(_) => break,
                    }
                }
            }
            let _ = tx.send(());
        });
        Self { buf, done }
    }

    /// What was read by `deadline`, and whether the pipe reached its end.
    fn finish(self, deadline: Instant) -> (Vec<u8>, bool) {
        let wait = deadline.saturating_duration_since(Instant::now());
        let done = self.done.recv_timeout(wait).is_ok();
        let bytes = std::mem::take(&mut *self.buf.lock().unwrap_or_else(std::sync::PoisonError::into_inner));
        (bytes, done)
    }
}

/// Most hook output (stderr feedback) passed to the model.
const MAX_HOOK_OUTPUT: usize = 20_000;

/// The last `max` characters of `text`, with a note when something was cut.
fn keep_tail(text: &str, max: usize) -> String {
    let count = text.chars().count();
    if count <= max {
        return text.to_string();
    }
    let tail: String = text.chars().skip(count - max).collect();
    format!(
        "[… {} earlier characters of hook output omitted]
{tail}",
        count - max
    )
}

/// Run a verification command (build, lint, tests) in the workspace. Returns whether it
/// passed and its combined output (tail-truncated), with a timeout.
/// Environment variables that look like secrets (names containing KEY, TOKEN,
/// SECRET, PASSWORD, PASSWD or CREDENTIAL), except those in OXGRAFT_SHELL_ENV_KEEP.
/// Same rule as the bash tool (GRAFT-0094).
pub fn secret_env_names() -> Vec<String> {
    let keep: Vec<String> = std::env::var("OXGRAFT_SHELL_ENV_KEEP")
        .unwrap_or_default()
        .split(',')
        .map(|s| s.trim().to_ascii_uppercase())
        .filter(|s| !s.is_empty())
        .collect();
    std::env::vars_os()
        .filter_map(|(k, _)| k.into_string().ok())
        .filter(|k| {
            let n = k.to_ascii_uppercase();
            ["KEY", "TOKEN", "SECRET", "PASSWORD", "PASSWD", "CREDENTIAL"].iter().any(|p| n.contains(p))
                && !keep.contains(&n)
        })
        .collect()
}

/// Run a check command. `scrub` hides secret-looking environment variables: use
/// it whenever the command runs code the model may have written (verify_command,
/// `--until`), not for the user's own commands.
///
/// On Unix the check runs in its own process group, and the whole group is
/// stopped when the check ends, times out or `cancel` is set, so a command it
/// left in the background (`npm run dev &`) does not outlive it; on Windows
/// the process tree is ended with `taskkill /T` at a timeout or cancel, while
/// the shell still runs (review fix 355, SPEC-0003 AC102-AC103). Its own
/// group no longer gets the terminal's Ctrl-C, so `cancel` is polled instead.
pub fn run_check(
    shell: &Shell,
    command: &str,
    workspace: &Path,
    timeout_secs: u64,
    scrub: bool,
    cancel: &AtomicBool,
) -> (bool, String) {
    let mut cmd = shell.command(command);
    if scrub {
        for name in secret_env_names() {
            cmd.env_remove(name);
        }
    }
    cmd.current_dir(workspace).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return (false, format!("could not start `{command}`: {e}")),
    };
    let pid = child.id();
    track_check(pid, true);
    let started = Instant::now();
    let out_pipe = PipeReader::spawn(child.stdout.take());
    let err_pipe = PipeReader::spawn(child.stderr.take());
    let timeout = Duration::from_secs(timeout_secs.max(1));
    // Wait in short slices so an interrupt stops the check promptly.
    let waited = loop {
        match child.wait_timeout(CANCEL_POLL) {
            Ok(Some(status)) => break Ok(status),
            Ok(None) if cancel.load(Ordering::SeqCst) => break Err(format!("`{command}` was interrupted")),
            Ok(None) if started.elapsed() >= timeout => {
                break Err(format!("`{command}` timed out after {timeout_secs}s"));
            }
            Ok(None) => {}
            Err(e) => break Err(e.to_string()),
        }
    };
    let ok = match waited {
        Ok(status) => status.success(),
        Err(message) => {
            // The whole tree, while the shell still runs (its pid can't be reused yet).
            stop_check_tree(pid);
            let _ = child.kill();
            let _ = child.wait();
            track_check(pid, false);
            return (false, message);
        }
    };
    // On Windows the shell's pid may be reused once it was reaped: forget it now.
    #[cfg(not(unix))]
    track_check(pid, false);
    // A process the check left in the background may still hold its stdout or
    // stderr open: wait for the pipes only until the check's timeout runs out
    // (at least PIPE_GRACE after exit), then go on with what was read. A check
    // whose output was cut off fails (fail closed; review fix 349, SPEC-0003 AC101).
    let deadline = (started + timeout).max(Instant::now() + PIPE_GRACE);
    let (out_bytes, out_done) = out_pipe.finish(deadline);
    let (err_bytes, err_done) = err_pipe.finish(deadline);
    // Then whatever it left running is stopped. The group can't have been
    // reused: its id stays taken while any member lives (as the bash tool's
    // foreground-only commands, SPEC-0003 AC71).
    #[cfg(unix)]
    {
        stop_check_tree(pid);
        track_check(pid, false);
    }
    let mut text = String::from_utf8_lossy(&out_bytes).into_owned();
    text.push_str(&String::from_utf8_lossy(&err_bytes));
    let cut_off = !(out_done && err_done);
    if cut_off {
        text = format!(
            "{}\n[`{command}` exited, but a process it started still held its output open after \
             {}s; output was cut off and the check counts as failed (redirect a \
             background command's output, e.g. `cmd >/dev/null 2>&1 &`)]",
            text.trim_end(),
            timeout.as_secs()
        );
    }
    let ok = ok && !cut_off;
    let chars: Vec<char> = text.trim_end().chars().collect();
    let tail: String = chars[chars.len().saturating_sub(8_000)..].iter().collect();
    (ok, tail)
}

/// How often a running check looks at its cancel flag.
const CANCEL_POLL: Duration = Duration::from_millis(100);

/// Checks running now: their process groups (Unix) or shell pids (Windows,
/// only while the shell runs), so an exit can stop them first.
static RUNNING_CHECKS: Mutex<Vec<u32>> = Mutex::new(Vec::new());

fn track_check(pid: u32, running: bool) {
    let mut checks = RUNNING_CHECKS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    checks.retain(|p| *p != pid);
    if running {
        checks.push(pid);
    }
}

/// Stop every check running now and whatever it started. Call it before the
/// process exits without unwinding (a second Ctrl-C), as the checks no longer
/// share the terminal's process group.
pub fn stop_running_checks() {
    let checks = RUNNING_CHECKS.lock().map(|c| c.clone()).unwrap_or_default();
    for pid in checks {
        stop_check_tree(pid);
    }
}

/// Kill a check's process tree: its process group on Unix (with the `kill`
/// command: no `unsafe`, as the bash tool does), the tree under its shell
/// with `taskkill /T` on Windows.
fn stop_check_tree(pid: u32) {
    #[cfg(unix)]
    let mut kill = {
        let mut c = Command::new("kill");
        c.args(["-s", "KILL", "--", &format!("-{pid}")]);
        c
    };
    #[cfg(not(unix))]
    let mut kill = {
        let mut c = Command::new("taskkill");
        c.args(["/T", "/F", "/PID", &pid.to_string()]);
        c
    };
    let _ = kill.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    static NEVER: AtomicBool = AtomicBool::new(false);

    fn hook(command: &str) -> Hook {
        Hook { event: HookEvent::PreTool, tools: vec!["bash".into()], command: command.into(), timeout_secs: 5 }
    }

    #[test]
    fn matching_and_exit_codes() {
        let ws = std::env::temp_dir();
        assert!(hook("x").matches(HookEvent::PreTool, "bash"));
        assert!(!hook("x").matches(HookEvent::PreTool, "read"));
        assert!(!hook("x").matches(HookEvent::PostTool, "bash"));
        assert_eq!(hook("exit 0").run(&Shell::default(), &ws, HookEvent::PreTool, "bash", "{}", None), HookResult::Ok);
        let blocked = hook("echo no rm please 1>&2 && exit 2").run(
            &Shell::default(),
            &ws,
            HookEvent::PreTool,
            "bash",
            "{}",
            None,
        );
        assert_eq!(blocked, HookResult::Feedback("no rm please".into()));
        assert!(matches!(
            hook("exit 1").run(&Shell::default(), &ws, HookEvent::PreTool, "bash", "{}", None),
            HookResult::Failed(_)
        ));
    }

    // GRAFT-0184, SPEC-0005 AC47: a pre_tool hook's decision on stdout.
    #[cfg(unix)]
    #[test]
    fn pre_tool_hooks_can_ask_on_stdout() {
        let ws = std::env::temp_dir();
        let run = |command: &str| hook(command).run(&Shell::default(), &ws, HookEvent::PreTool, "bash", "{}", None);
        assert_eq!(run(r#"echo '{"decision":"ask","reason":"touches prod"}'"#), HookResult::Ask("touches prod".into()));
        assert_eq!(
            run(r#"echo '{"hookSpecificOutput":{"permissionDecision":"ask","permissionDecisionReason":"why not"}}'"#),
            HookResult::Ask("why not".into())
        );
        assert!(
            matches!(run(r#"echo '{"decision":"ask"}'"#), HookResult::Ask(r) if r.contains("asks for your approval"))
        );
        assert_eq!(run(r#"echo '{"decision":"deny","reason":"no"}'"#), HookResult::Feedback("no".into()));
        assert_eq!(run(r#"echo '{"decision":"allow"}'"#), HookResult::Ok);
        // Backward compatible: stdout that names no decision changes nothing.
        assert_eq!(run("echo checked"), HookResult::Ok);
        assert_eq!(run(r#"echo '{"note":"hi"}'"#), HookResult::Ok);
        // Fail closed on a decision we don't know.
        assert!(
            matches!(run(r#"echo '{"decision":"maybe"}'"#), HookResult::Failed(m) if m.contains("unknown decision"))
        );
        // A non-zero exit is judged by its code, whatever stdout says.
        assert!(matches!(run(r#"echo '{"decision":"allow"}'; exit 1"#), HookResult::Failed(_)));
        // Other events never ask.
        let post = hook(r#"echo '{"decision":"ask"}'"#).run(
            &Shell::default(),
            &ws,
            HookEvent::PostTool,
            "bash",
            "{}",
            Some(""),
        );
        assert_eq!(post, HookResult::Ok);
    }

    // Review fix 344, SPEC-0005 AC51-AC52: a deny can't be lost on the way.
    #[cfg(unix)]
    #[test]
    fn a_hooks_deny_is_never_ignored() {
        let ws = std::env::temp_dir();
        let run = |command: &str| hook(command).run(&Shell::default(), &ws, HookEvent::PreTool, "bash", "{}", None);
        // SPEC-0005 AC51: stdout that is not UTF-8 is still read.
        assert!(
            matches!(run(r#"printf '{"decision":"deny","reason":"caf\351"}'"#), HookResult::Feedback(r) if r.starts_with("caf")),
        );
        // SPEC-0005 AC52: the strictest of `decision` and `permissionDecision` wins.
        let both = |legacy: &str, specific: &str| {
            run(&format!(
                r#"echo '{{"decision":"{legacy}","reason":"legacy","hookSpecificOutput":{{"permissionDecision":"{specific}","permissionDecisionReason":"specific"}}}}'"#
            ))
        };
        assert_eq!(both("approve", "deny"), HookResult::Feedback("specific".into()));
        assert_eq!(both("deny", "allow"), HookResult::Feedback("legacy".into()));
        assert_eq!(both("allow", "ask"), HookResult::Ask("specific".into()));
        assert_eq!(both("ask", "block"), HookResult::Feedback("specific".into()));
        assert!(matches!(both("deny", "maybe"), HookResult::Failed(_)));
        assert_eq!(both("allow", "approve"), HookResult::Ok);
        // SPEC-0005 AC51: a decision with anything else on stdout blocks.
        let blocked =
            |command: &str| matches!(run(command), HookResult::Failed(m) if m.contains("not one JSON object"));
        assert!(blocked(r#"echo '{"decision":"deny"}'; echo checked"#));
        assert!(blocked(r#"echo checking; echo '{"decision":"deny"}'"#));
        assert!(blocked(r#"echo '{"hookSpecificOutput":{"permissionDecision":"deny"}}' ; echo '{}'"#));
        assert!(blocked(r#"printf '{"decision":'"#));
        // Plain text is still ignored.
        assert_eq!(run("echo all good"), HookResult::Ok);
    }

    // Review fix 346, SPEC-0005 AC53: a background process holding the hook's
    // output open doesn't stall the call past the hook's timeout.
    #[cfg(unix)]
    #[test]
    fn a_background_process_holding_output_cannot_stall_a_hook() {
        let ws = std::env::temp_dir();
        let mut h = hook(r#"sleep 30 & echo '{"decision":"allow"}'"#);
        h.timeout_secs = 1;
        let started = Instant::now();
        let result = h.run(&Shell::default(), &ws, HookEvent::PreTool, "bash", "{}", None);
        assert!(started.elapsed() < Duration::from_secs(10), "took {:?}", started.elapsed());
        assert!(matches!(result, HookResult::Failed(m) if m.contains("still held its output open")));
        // Other events go on with what was read.
        let mut h = hook("sleep 30 & echo context");
        h.timeout_secs = 1;
        h.event = HookEvent::UserPrompt;
        let started = Instant::now();
        let result = h.run(&Shell::default(), &ws, HookEvent::UserPrompt, "", "task", None);
        assert!(started.elapsed() < Duration::from_secs(10), "took {:?}", started.elapsed());
        assert_eq!(result, HookResult::Context("context".into()));
        // A redirected background command is fine.
        let mut h = hook("sleep 30 >/dev/null 2>&1 & exit 0");
        h.timeout_secs = 1;
        assert_eq!(h.run(&Shell::default(), &ws, HookEvent::PreTool, "bash", "{}", None), HookResult::Ok);
    }

    // Review fix 349, SPEC-0003 AC101: a background process holding a check's
    // output open (verify_command, `--until`) doesn't stall the run past the
    // check's timeout; the check fails closed with a note.
    #[cfg(unix)]
    #[test]
    fn a_background_process_holding_output_cannot_stall_a_check() {
        let ws = std::env::temp_dir();
        let started = Instant::now();
        let (ok, text) = run_check(&Shell::default(), "sleep 5 & echo checked; exit 0", &ws, 1, true, &NEVER);
        assert!(started.elapsed() < Duration::from_secs(4), "took {:?}", started.elapsed());
        assert!(!ok, "a check whose output was cut off must fail: {text}");
        assert!(text.contains("checked") && text.contains("still held its output open"), "{text}");
        // A redirected background command passes, and output is kept.
        let (ok, text) =
            run_check(&Shell::default(), "sleep 5 >/dev/null 2>&1 & echo fine; echo warn 1>&2", &ws, 1, true, &NEVER);
        assert!(ok, "{text}");
        assert_eq!(text, "fine\nwarn");
        // A failing check still fails with its output.
        let (ok, text) = run_check(&Shell::default(), "echo broken; exit 3", &ws, 5, true, &NEVER);
        assert!(!ok && text == "broken", "{text}");
    }

    /// Whether `pid` is a live process (not a zombie), waiting up to 3 s for it to end.
    #[cfg(unix)]
    fn still_running(pid: &str) -> bool {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let alive = if Path::new("/proc/self/stat").exists() {
                std::fs::read_to_string(format!("/proc/{pid}/stat"))
                    .is_ok_and(|s| s.rsplit_once(')').is_some_and(|(_, rest)| !rest.trim_start().starts_with('Z')))
            } else {
                Command::new("kill").args(["-0", pid]).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
            };
            if !alive || Instant::now() >= deadline {
                return alive;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    // Review fix 355, SPEC-0003 AC102: whatever a check started in the
    // background is stopped with it, whether the check timed out or exited.
    #[cfg(unix)]
    #[test]
    fn a_check_leaves_nothing_running() {
        let ws = std::env::temp_dir().join(format!("oxgraft-check-group-{}", std::process::id()));
        std::fs::create_dir_all(&ws).unwrap();
        for (name, command, timeout, passes) in [
            ("timeout", "sleep 5 >/dev/null 2>&1 & echo $! > bg.pid; sleep 5", 1, false),
            ("exit", "sleep 5 >/dev/null 2>&1 & echo $! > bg.pid; echo done", 5, true),
        ] {
            let started = Instant::now();
            let (ok, text) = run_check(&Shell::default(), command, &ws, timeout, true, &NEVER);
            assert_eq!(ok, passes, "{name}: {text}");
            assert!(started.elapsed() < Duration::from_secs(4), "{name} took {:?}", started.elapsed());
            let pid = std::fs::read_to_string(ws.join("bg.pid")).unwrap().trim().to_string();
            let leaked = still_running(&pid);
            let _ = Command::new("kill").args(["-KILL", &pid]).stderr(Stdio::null()).status();
            assert!(!leaked, "{name}: the background process {pid} outlived the check");
        }
        let _ = std::fs::remove_dir_all(&ws);
    }

    // Review fix 355, SPEC-0003 AC103: a check in its own process group
    // doesn't get the terminal's Ctrl-C, so the interrupt flag stops it (and
    // what it started) promptly; one already interrupted doesn't run on.
    #[cfg(unix)]
    #[test]
    fn an_interrupt_stops_a_check() {
        let ws = std::env::temp_dir().join(format!("oxgraft-check-cancel-{}", std::process::id()));
        std::fs::create_dir_all(&ws).unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&cancel);
        let setter = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(500));
            flag.store(true, Ordering::SeqCst);
        });
        let started = Instant::now();
        let command = "sleep 5 >/dev/null 2>&1 & echo $! > bg.pid; sleep 5";
        let (ok, text) = run_check(&Shell::default(), command, &ws, 30, true, &cancel);
        setter.join().unwrap();
        assert!(!ok && text.contains("was interrupted"), "{text}");
        assert!(started.elapsed() < Duration::from_secs(3), "took {:?}", started.elapsed());
        let pid = std::fs::read_to_string(ws.join("bg.pid")).unwrap().trim().to_string();
        let leaked = still_running(&pid);
        let _ = Command::new("kill").args(["-KILL", &pid]).stderr(Stdio::null()).status();
        assert!(!leaked, "the background process {pid} outlived the interrupted check");
        let _ = std::fs::remove_dir_all(&ws);
    }

    #[test]
    fn parses_config() {
        #[derive(Deserialize)]
        struct C {
            hooks: Vec<Hook>,
        }
        let c: C = toml::from_str("[[hooks]]\nevent = \"post_tool\"\ncommand = \"fmt\"\n").unwrap();
        assert_eq!(c.hooks[0].event, HookEvent::PostTool);
        assert_eq!(c.hooks[0].timeout_secs, 60);
    }

    #[test]
    fn long_hook_output_is_shortened() {
        assert_eq!(keep_tail("short", 10), "short");
        let long = "x".repeat(30) + "END";
        let kept = keep_tail(&long, 5);
        assert!(kept.ends_with("xxEND") && kept.contains("28 earlier characters"), "{kept}");
    }
}

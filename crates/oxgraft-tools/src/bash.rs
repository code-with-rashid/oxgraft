use std::collections::VecDeque;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use oxgraft_seams::{
    Action, Confinement, EditFormat, SandboxDenial, Tool, ToolContext, ToolErrorKind, ToolOutput, ToolSpec,
};
use serde_json::{Value, json};
use wait_timeout::ChildExt;

use crate::util::{opt_u64, str_field, truncate};

pub const DEFAULT_TIMEOUT_SECS: u64 = 120;
/// Input field the agent sets on a writing subagent's commands (never shown to
/// the model): no move to the background, and the command's process group is
/// stopped when it ends. Read under the same name in `oxgraft-core` (`agent.rs`).
pub const FOREGROUND_ONLY: &str = "_oxgraft_foreground_only";
pub const MAX_TIMEOUT_SECS: u64 = 600;
/// Output of one stream kept in memory while a command runs (GRAFT-0129): the
/// first half and the newest half; the middle is dropped and counted, and
/// streamed to a file under `.oxgraft/outputs/` when that can be created.
const STREAM_BUDGET: usize = 8 << 20;
/// Most bytes of one stream saved to its file (review fix): `yes` would
/// otherwise fill the disk. Past it the stream is still drained and counted.
const SPILL_CAP: u64 = 256 << 20;
/// Bytes being written to stream copies by all commands of this process
/// together, bounded by `util::SAVED_OUTPUTS_CAP` (review C4): twenty noisy
/// background commands can't each write `SPILL_CAP` per stream.
static LIVE_SPILL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// How long to wait for the pipes once the shell has exited: a child it left
/// running may hold them open.
const DRAIN_GRACE: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, Default)]
pub struct Bash;

/// Which shell runs commands. On Windows, models write POSIX shell far more often
/// than cmd syntax, so prefer Git Bash's `sh` when present, then PowerShell
/// (GRAFT-0030, as Codex uses PowerShell and Claude Code uses Git Bash on Windows).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellKind {
    Posix(std::path::PathBuf),
    PowerShell,
}

pub fn shell_kind() -> ShellKind {
    if !cfg!(windows) {
        return ShellKind::Posix("sh".into());
    }
    if let Some(sh) = std::env::var_os("OXGRAFT_SHELL").map(std::path::PathBuf::from) {
        return ShellKind::Posix(sh);
    }
    let cwd = std::env::current_dir().ok();
    let in_path = std::env::var_os("PATH").and_then(|p| sh_on_path(&p, cwd.as_deref()));
    let git_bash = ["C:\\Program Files\\Git\\bin\\sh.exe", "C:\\Program Files (x86)\\Git\\bin\\sh.exe"]
        .iter()
        .map(std::path::PathBuf::from)
        .find(|p| p.is_file());
    match in_path.or(git_bash) {
        Some(sh) => ShellKind::Posix(sh),
        None => ShellKind::PowerShell,
    }
}

/// The first `sh.exe` in an absolute `PATH` directory outside `cwd` (where
/// Oxgraft runs, normally the workspace): a relative entry (`.`, `bin`) or one
/// inside would let the repository plant the shell every command runs in
/// (SPEC-0002 AC142), as MCP servers (`mcp::path_outside`) and header helpers
/// skip them. Not `cfg`-gated, so it is tested everywhere.
fn sh_on_path(path: &std::ffi::OsStr, cwd: Option<&std::path::Path>) -> Option<std::path::PathBuf> {
    std::env::split_paths(path)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("sh.exe"))
        .find(|sh| sh.is_file() && !cwd.is_some_and(|cwd| crate::util::reaches(cwd, sh)))
}

/// The program and leading arguments that run one command line in this shell.
/// Hooks and `verify_command` use the same shell.
pub fn shell_program() -> (std::path::PathBuf, Vec<String>) {
    shell_program_for(&shell_kind())
}

/// [`shell_program`] for a shell already found: a caller that also needs to
/// know the shell's language (hook pinning, SPEC-0005 AC148) finds the kind
/// once and derives both, so they can't disagree.
pub fn shell_program_for(kind: &ShellKind) -> (std::path::PathBuf, Vec<String>) {
    match kind {
        ShellKind::Posix(sh) => (sh.clone(), vec!["-c".into()]),
        ShellKind::PowerShell => {
            ("powershell".into(), vec!["-NoProfile".into(), "-NonInteractive".into(), "-Command".into()])
        }
    }
}

/// Environment variable that carries the command line to a POSIX shell on
/// Windows (GRAFT-0143, after Pi): Git Bash, MSYS2 and Cygwin cut `-c`
/// arguments longer than about 8 KB, so the command travels in the
/// environment and a fixed script runs it.
pub const COMMAND_VAR: &str = "OXGRAFT_SHELL_COMMAND";

/// Reads the command, removes it from the environment (so the commands it
/// starts don't inherit it), and runs it. The leading space keeps `eval` from
/// reading a command that starts with `-` as an option.
const EVAL_SCRIPT: &str =
    "__oxgraft_command=$OXGRAFT_SHELL_COMMAND; unset OXGRAFT_SHELL_COMMAND; eval \" $__oxgraft_command\"";

/// How to run `command` in `kind`: program, arguments, and an environment
/// variable to set. With `via_env` (Windows), a POSIX shell gets the command
/// in `COMMAND_VAR` instead of as its `-c` argument.
fn invocation(
    kind: &ShellKind,
    command: &str,
    via_env: bool,
) -> (PathBuf, Vec<String>, Option<(&'static str, String)>) {
    match kind {
        ShellKind::Posix(sh) if via_env => {
            (sh.clone(), vec!["-c".into(), EVAL_SCRIPT.into()], Some((COMMAND_VAR, command.to_string())))
        }
        ShellKind::Posix(sh) => (sh.clone(), vec!["-c".into(), command.to_string()], None),
        ShellKind::PowerShell => {
            let (program, mut args) = shell_program_for(kind);
            args.push(command.to_string());
            (program, args, None)
        }
    }
}

/// Wait up to one slice for the shell; with `unreaped` (GRAFT-0211, Unix)
/// without reaping it, so its pid, the group id, stays taken.
fn wait_slice(child: &mut std::process::Child, unreaped: bool) -> std::io::Result<Option<std::process::ExitStatus>> {
    #[cfg(unix)]
    if unreaped {
        return crate::background::wait_unreaped(child, Duration::from_millis(200));
    }
    #[cfg(not(unix))]
    let _ = unreaped;
    child.wait_timeout(Duration::from_millis(200))
}

fn shell(command: &str) -> Command {
    let (program, args, env) = invocation(&shell_kind(), command, cfg!(windows));
    let mut c = Command::new(program);
    c.args(args);
    if let Some((name, value)) = env {
        c.env(name, value);
    }
    c
}

impl Tool for Bash {
    fn spec(&self, _: &dyn EditFormat) -> ToolSpec {
        let shell = match shell_kind() {
            ShellKind::Posix(_) => "POSIX sh",
            ShellKind::PowerShell => "Windows PowerShell; use PowerShell syntax",
        };
        ToolSpec {
            name: "bash".into(),
            description: format!(
                "Run a shell command ({shell}) in the workspace directory. Returns the exit code, stdout and \
                 stderr. Non-interactive: no prompts, no pagers. Default timeout {DEFAULT_TIMEOUT_SECS}s, max \
                 {MAX_TIMEOUT_SECS}s; a command still running at its timeout moves to the background. Use \
                 `background: true` for servers and watchers. Prefer the read/grep/glob tools \
                 for looking at files."
            ),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "command": {"type": "string", "description": "The command line"},
                    "timeout_secs": {"type": "integer", "description": "Timeout in seconds", "minimum": 1},
                    "background": {"type": "boolean", "description": "Start it and return at once (dev servers, watchers); read its output with bash_output"}
                },
                "required": ["command"]
            }),
        }
    }

    fn action(&self, input: &Value) -> Action {
        Action { tool: "bash".into(), resource: input.get("command").and_then(Value::as_str).unwrap_or("").into() }
    }

    fn run(&self, input: &Value, ctx: &ToolContext<'_>) -> ToolOutput {
        self.run_with(input, ctx, true)
    }
}

impl Bash {
    /// `promote`: a command still running at its timeout may move to the
    /// background (GRAFT-0141) instead of being killed.
    pub(crate) fn run_with(&self, input: &Value, ctx: &ToolContext<'_>, promote: bool) -> ToolOutput {
        let command = match str_field(input, "command") {
            Ok(c) if c.trim().is_empty() => return ToolOutput::error("`command` is empty"),
            Ok(c) => c,
            Err(e) => return ToolOutput::error(e),
        };
        let timeout = match opt_u64(input, "timeout_secs") {
            Ok(t) => t.unwrap_or(DEFAULT_TIMEOUT_SECS).clamp(1, MAX_TIMEOUT_SECS),
            Err(e) => return ToolOutput::error(e),
        };
        let parts = oxgraft_seams::Command { program: "shell".into(), args: vec![command.into()] };
        let mut sandboxed = None;
        // Read-only placeholders for missing protected paths: held until the command ends.
        let mut placeholders = None;
        // This command's way to the egress proxy, when the sandbox allows some
        // hosts (GRAFT-0174): it collects the hosts refused to this command
        // only (review fix C6 of iterations 265-281).
        let mut proxy: Option<crate::sandbox_net::Session> = None;
        let mut cmd = match ctx.sandbox.confinement(&parts) {
            Confinement::None => shell(command),
            Confinement::Restricted { writable, network, allowed_hosts } => {
                sandboxed = Some(network);
                let built = if !network && !allowed_hosts.is_empty() {
                    crate::sandbox_net::confined_proxied(command, ctx.workspace, &writable, &allowed_hosts).map(
                        |(c, held, p)| {
                            proxy = Some(p);
                            (c, held)
                        },
                    )
                } else {
                    crate::sandbox::confined(command, ctx.workspace, &writable, network)
                };
                match built {
                    Ok((c, held)) => {
                        placeholders = Some(held);
                        c
                    }
                    // Fail closed: never fall back to running unconfined.
                    // Its own kind, so core knows the command never ran (GRAFT-0178
                    // review fix C1: no sandbox expansion is kept for it).
                    Err(e) => {
                        return ToolOutput::failed(
                            ToolErrorKind::SandboxUnavailable,
                            format!("sandbox unavailable, command not run: {e}"),
                        );
                    }
                }
            }
        };
        // A proxied command's stdin is the forwarder's channel to the proxy
        // (Linux); the forwarder gives the command `/dev/null`.
        if proxy.is_none() || !cfg!(target_os = "linux") {
            cmd.stdin(Stdio::null());
        }
        cmd.current_dir(ctx.workspace)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            // Keep tools non-interactive and output plain (lesson shared by Codex, Claude Code, SWE-agent).
            .env("PAGER", "cat")
            .env("GIT_PAGER", "cat")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("NO_COLOR", "1")
            .env("TERM", "dumb")
            .env("OXGRAFT", "1");
        hide_shell_startup(&mut cmd);
        // Secrets stay out of model-run commands (GRAFT-0094, after Codex's
        // shell_environment_policy): `env | curl …` can't leak your API keys.
        for name in secret_env_names() {
            cmd.env_remove(name);
        }
        let background = input.get("background").and_then(Value::as_bool).unwrap_or(false);
        // A writing subagent's command (review fix C1 of iterations 282-296):
        // never in the background, and whatever it started is stopped when it
        // ends, so nothing writes to its worktree after the subagent finished.
        let foreground_only = input.get(FOREGROUND_ONLY).and_then(Value::as_bool) == Some(true);
        if foreground_only && background {
            return ToolOutput::error("background commands are not available here; run the command in the foreground");
        }
        // Every command gets its own process group, so stopping it also stops
        // whatever it started (a dev server under `npm run dev`, for example):
        // a background command when it is stopped, a foreground one at its
        // timeout or on Ctrl-C, sandboxed or not, a custom tool's included
        // (review fix, SPEC-0002 AC114). An unconfined foreground command may
        // instead move to the background at its timeout (GRAFT-0141).
        let promote = promote && sandboxed.is_none() && !foreground_only;
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        // Sandboxed: through the placeholders guard, which hands bubblewrap the
        // descriptors it reads (the seccomp filter, review fix S2).
        let spawned = match placeholders.as_mut() {
            Some(held) => held.spawn(&mut cmd),
            None => cmd.spawn(),
        };
        let mut child = match spawned {
            Ok(c) => c,
            Err(e) => return ToolOutput::error(format!("could not start shell: {e}")),
        };
        if background && input.get("background").and_then(Value::as_bool).unwrap_or(false) {
            return match crate::background::start(child, command, placeholders, ctx.mask) {
                Ok(id) => {
                    // Hosts refused to it show in its own output (review fix C6).
                    if let Some(session) = proxy {
                        session.forward_denied(move |host| {
                            crate::background::note(id, &crate::sandbox_net::denied_note(&[host.to_string()]))
                        });
                        crate::background::keep(id, Box::new(session));
                    }
                    ToolOutput::ok(format!(
                        "started background command {id}; read its output with bash_output {{\"id\": {id}}} (it is \
                         stopped when the run ends)"
                    ))
                }
                Err(e) => ToolOutput::error(e),
            };
        }
        let pid = child.id();
        if promote {
            crate::background::track_foreground(pid, true);
        }

        // Stream the pipes on threads (GRAFT-0129): a chatty process can't
        // deadlock us or use unbounded memory, and a child that keeps a pipe open
        // can't cost us the output that already arrived.
        let (done_tx, done_rx) = mpsc::channel::<()>();
        let mut captures = Vec::new();
        for (name, pipe) in [
            ("stdout", child.stdout.take().map(|p| Box::new(p) as Box<dyn std::io::Read + Send>)),
            ("stderr", child.stderr.take().map(|p| Box::new(p) as Box<dyn std::io::Read + Send>)),
        ] {
            let capture = Arc::new(Mutex::new(Capture::new(STREAM_BUDGET).masked(ctx.mask.map(|m| m.stream()))));
            captures.push(capture.clone());
            if let Some(mut pipe) = pipe {
                let done = done_tx.clone();
                let workspace = ctx.workspace.to_path_buf();
                // `--ephemeral` writes nothing (ADR 0011): the output is only truncated.
                let save = ctx.save_outputs;
                std::thread::spawn(move || {
                    let spill = || if save { new_output_file(&workspace, &format!("-{name}")) } else { None };
                    let mut buf = [0u8; 64 * 1024];
                    loop {
                        let n = match pipe.read(&mut buf) {
                            Ok(0) => break,
                            Ok(n) => n,
                            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                            Err(_) => break,
                        };
                        match capture.lock() {
                            Ok(mut c) => c.push(&buf[..n], &spill),
                            Err(_) => break,
                        }
                    }
                    // A command moved to the background counts this pipe as
                    // open until here (review fix 273).
                    let mut guard = capture.lock().unwrap_or_else(|e| e.into_inner());
                    let c = &mut *guard;
                    c.finish_mask(&spill);
                    c.ended = true;
                    if let Some(buffer) = &c.forward {
                        buffer.lock().unwrap_or_else(|e| e.into_inner()).close_pipe(&mut c.carry);
                    }
                    drop(guard);
                    let _ = done.send(());
                });
            } else {
                capture.lock().unwrap_or_else(|e| e.into_inner()).ended = true;
                let _ = done_tx.send(());
            }
        }
        drop(done_tx);

        // Wait in short slices so a user interrupt (Ctrl-C) stops the command promptly.
        let deadline = std::time::Instant::now() + Duration::from_secs(timeout);
        let mut interrupted = false;
        let mut moved = None;
        // GRAFT-0211 (trial, SPEC-0002 AC125-AC130): an unconfined foreground
        // command's shell is waited for without being reaped, and what it left
        // running in its group is kept to stop at session end. A sandboxed
        // command's leftovers end with it (bubblewrap's PID namespace); a
        // writing subagent's are stopped below.
        let track = cfg!(unix) && crate::background::tracking_leftovers() && sandboxed.is_none() && !foreground_only;
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut left: Vec<u32> = Vec::new();
        let status = loop {
            match wait_slice(&mut child, track) {
                Ok(Some(status)) => {
                    #[cfg(unix)]
                    if track {
                        left = crate::background::keep_leftovers(child);
                    }
                    break Some(status);
                }
                Ok(None) => {
                    let cancelled = ctx.cancel.load(std::sync::atomic::Ordering::Relaxed);
                    if cancelled || std::time::Instant::now() >= deadline {
                        // Still running at its timeout: keep it running in the
                        // background when there is room (GRAFT-0141).
                        if !cancelled && promote {
                            // Hold the streams while the command moves, so a pipe
                            // closing meanwhile is counted exactly once: the exit
                            // is reported only after the pipes still open now
                            // are drained (review fix 273, as for `start`).
                            let mut streams: Vec<_> =
                                captures.iter().map(|c| c.lock().unwrap_or_else(|e| e.into_inner())).collect();
                            let open = streams.iter().filter(|c| !c.ended).count();
                            match crate::background::adopt(child, command, &mut placeholders, open) {
                                Ok((id, buffer)) => {
                                    for c in &mut streams {
                                        c.forward_to(buffer.clone());
                                    }
                                    moved = Some(id);
                                    break None;
                                }
                                Err(back) => child = back,
                            }
                        }
                        interrupted = cancelled;
                        // The whole group (process tree on Windows), so nothing
                        // it started outlives it (SPEC-0002 AC114).
                        #[cfg(unix)]
                        crate::background::signal_pgid(pid, "KILL");
                        #[cfg(windows)]
                        let _ = Command::new(crate::background::taskkill_program())
                            .args(["/T", "/F", "/PID", &pid.to_string()])
                            .stdout(Stdio::null())
                            .stderr(Stdio::null())
                            .status();
                        let _ = child.kill();
                        let _ = child.wait();
                        break None;
                    }
                }
                Err(e) => {
                    crate::background::track_foreground(pid, false);
                    return ToolOutput::error(format!("waiting for command failed: {e}"));
                }
            }
        };
        if promote {
            crate::background::track_foreground(pid, false);
        }
        // Whatever a foreground-only command left running (`server &`, a
        // daemonized child still in its group) is stopped now. The group can't
        // have been reused: its id stays taken while any member lives.
        #[cfg(unix)]
        if foreground_only && moved.is_none() {
            crate::background::signal_pgid(pid, "KILL");
        }

        // Grandchildren may keep pipes open; take what has arrived after a grace
        // period. A command moved to the background keeps its pipes.
        let grace = std::time::Instant::now() + if moved.is_some() { Duration::ZERO } else { DRAIN_GRACE };
        for _ in 0..2 {
            if done_rx.recv_timeout(grace.saturating_duration_since(std::time::Instant::now())).is_err() {
                break;
            }
        }
        let snapshot = |c: &Arc<Mutex<Capture>>, name: &str| {
            let mut c = c.lock().unwrap_or_else(|e| e.into_inner());
            // A pipe still open (a child kept it) gives up what its masker
            // holds back now. One moved to the background keeps masking
            // what it forwards there.
            if moved.is_none() {
                let save = ctx.save_outputs;
                c.seal(&|| if save { new_output_file(ctx.workspace, &format!("-{name}")) } else { None });
            }
            (c.text(), c.spilled().map(|rel| (rel.to_string(), c.spill_written, c.spill_dropped)))
        };
        let (stdout, stdout_file) = snapshot(&captures[0], "stdout");
        let (stderr, stderr_file) = snapshot(&captures[1], "stderr");
        let mut out = String::new();
        match status {
            Some(s) => out.push_str(&format!("exit code: {}\n", exit_description(s))),
            None if interrupted => out.push_str("interrupted by the user; process killed\n"),
            None if let Some(id) = moved => out.push_str(&format!(
                "still running after {timeout}s; moved to background id {id}: check it with bash_output \
                 {{\"id\": {id}}} (or stop it with `kill: true`), and don't start another copy\n"
            )),
            None => out.push_str(&format!("timed out after {timeout}s; process killed\n")),
        }
        if !stdout.trim().is_empty() {
            out.push_str(&format!("--- stdout ---\n{}\n", stdout.trim_end()));
        }
        if !stderr.trim().is_empty() {
            out.push_str(&format!("--- stderr ---\n{}\n", stderr.trim_end()));
        }
        if !left.is_empty() {
            out.push_str(&crate::background::leftover_note(&left));
        }
        let failed = status.is_some_and(|s| !s.success());
        let denied = proxy.as_ref().map(|p| p.take_denied()).unwrap_or_default();
        if !denied.is_empty() {
            out.push_str(&crate::sandbox_net::denied_note(&denied));
        }
        if denied.is_empty()
            && let Some(network) = sandboxed
            && failed
            && let Some(hint) = sandbox_hint(&stderr, network)
        {
            out.push_str(hint);
        }
        let mut out = if out.chars().count() > ctx.max_output_chars {
            // Keep the whole output where the model can read or grep it (GRAFT-0060),
            // unless the run is `--ephemeral` (ADR 0011).
            let saved = if ctx.save_outputs { save_full_output(ctx.workspace, &out) } else { None };
            let mut short = truncate(&out, ctx.max_output_chars);
            if let Some(rel) = saved {
                short.push_str(&format!("\n[full output saved to {rel}; use `read` or `grep` on it]\n"));
            }
            short
        } else {
            out
        };
        for (name, file) in [("stdout", stdout_file), ("stderr", stderr_file)] {
            if let Some((rel, kept, dropped)) = file {
                out.push_str(&saved_note(name, &rel, kept, dropped));
            }
        }
        let mut result = if status.is_none() && moved.is_none() { ToolOutput::error(out) } else { ToolOutput::ok(out) };
        // GRAFT-0178 (ADR 0015): what the sandbox refused this failed command,
        // for core to offer the user a one-command expansion. Never acted on here.
        if failed && let Some(network) = sandboxed {
            let denial = sandbox_denial(&stderr, &denied, network, proxy.is_some());
            if !denial.is_empty() {
                result.sandbox_denial = Some(denial);
            }
        }
        result
    }
}

/// Phrases with which an OS sandbox refuses a write outside its writable roots:
/// bubblewrap's read-only bind (`EROFS`) and Seatbelt (`EPERM`). Plain
/// "permission denied" is left out: that is usually the file's own mode, which
/// no sandbox expansion changes.
const WRITE_DENIALS: &[&str] = &["read-only file system", "operation not permitted"];

/// What the sandbox refused a failed command (GRAFT-0178): absolute paths named
/// on stderr lines that report a write refusal, and hosts the egress proxy
/// refused (`proxy_denied`) or, with no proxy and no network, hosts a client
/// could not resolve. Hosts are given in `sandbox_network` entry form; names
/// that aren't valid entries (IP addresses, `localhost`) are dropped. Read from
/// the command's own output, so the command chooses what is named: core checks
/// every entry and asks the user before anything is widened.
pub fn sandbox_denial(stderr: &str, proxy_denied: &[String], network: bool, proxied: bool) -> SandboxDenial {
    let mut denial = SandboxDenial::default();
    for line in stderr.lines() {
        let lower = line.to_ascii_lowercase();
        if WRITE_DENIALS.iter().any(|p| lower.contains(p)) {
            for path in named_paths(line) {
                if !denial.paths.contains(&path) {
                    denial.paths.push(path);
                }
            }
        }
    }
    let mut hosts: Vec<String> = proxy_denied.to_vec();
    if !network && !proxied {
        hosts.extend(stderr.lines().filter_map(unresolved_host));
    }
    for h in hosts {
        if let Ok(entry) = crate::sandbox_net::normalize_entry(&h)
            && !entry.starts_with("*.")
            && !denial.hosts.contains(&entry)
        {
            denial.hosts.push(entry);
        }
    }
    denial
}

/// Absolute paths on one error line: quoted ones (`'…'`, `‘…’`, `"…"`, `` `…' ``)
/// and otherwise the `: `-separated fields that hold one (`sh: 1: cannot
/// create /etc/x: Read-only file system`, `touch: /x: Operation not
/// permitted`). Relative paths are left out: they are inside the workspace.
fn named_paths(line: &str) -> Vec<String> {
    let mut found = Vec::new();
    for (open, close) in [('\'', '\''), ('‘', '’'), ('"', '"'), ('`', '\'')] {
        let mut rest = line;
        while let Some(i) = rest.find(open) {
            let after = &rest[i + open.len_utf8()..];
            let Some(j) = after.find(close) else { break };
            let inner = &after[..j];
            if inner.starts_with('/') && !found.iter().any(|f: &String| f == inner) {
                found.push(inner.to_string());
            }
            rest = &after[j + close.len_utf8()..];
        }
    }
    if found.is_empty() {
        for field in line.split(": ") {
            let field = field.trim();
            // The path starts at the first `/` that begins a word.
            let start = field.char_indices().find(|&(i, c)| c == '/' && (i == 0 || field[..i].ends_with(' ')));
            if let Some((i, _)) = start {
                let path = field[i..].trim_end_matches(':');
                if path.len() > 1 && !found.iter().any(|f: &String| f == path) {
                    found.push(path.to_string());
                }
            }
        }
    }
    found
}

/// The host a client could not resolve, from its usual messages: curl's
/// `Could not resolve host: NAME` and Node's `getaddrinfo ENOTFOUND NAME`.
fn unresolved_host(line: &str) -> Option<String> {
    let lower = line.to_ascii_lowercase();
    let rest = ["could not resolve host: ", "getaddrinfo enotfound "]
        .iter()
        .find_map(|p| lower.find(p).map(|i| &line[i + p.len()..]))?;
    let host: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')).collect();
    (!host.is_empty()).then_some(host)
}

/// What follows `exit code: ` (GRAFT-0196, after Claude Code 2.1.340 reporting a
/// killed `grep` as "No matches found"): a command ended by a signal names it and
/// says its output may be incomplete, and on Unix a shell status of 129-159
/// (128+N, how a shell reports a child killed by signal N) says which signal it
/// probably was. Windows has no signals, so there such a status is only a
/// number (review fix 410).
fn exit_description(status: std::process::ExitStatus) -> String {
    #[cfg(unix)]
    if let Some(sig) = std::os::unix::process::ExitStatusExt::signal(&status) {
        return format!(
            "signal {sig}{}: killed, output may be incomplete",
            signal_name(sig).map_or(String::new(), |n| format!(" ({n})"))
        );
    }
    match status.code() {
        #[cfg(unix)]
        Some(code @ 129..=159) => {
            let n = code - 128;
            let by = signal_name(n).map_or_else(|| format!("signal {n}"), str::to_string);
            format!("{code} (128+{n}: probably killed by {by}; output may be incomplete)")
        }
        Some(code) => code.to_string(),
        None => "signal".into(),
    }
}

/// Signal numbers that are the same on Linux and macOS.
#[cfg(unix)]
fn signal_name(sig: i32) -> Option<&'static str> {
    Some(match sig {
        1 => "SIGHUP",
        2 => "SIGINT",
        3 => "SIGQUIT",
        4 => "SIGILL",
        5 => "SIGTRAP",
        6 => "SIGABRT",
        8 => "SIGFPE",
        9 => "SIGKILL",
        11 => "SIGSEGV",
        13 => "SIGPIPE",
        14 => "SIGALRM",
        15 => "SIGTERM",
        _ => return None,
    })
}

/// Where a stream's copy was saved, and whether the copy stopped at the cap.
fn saved_note(name: &str, rel: &str, kept: u64, dropped: u64) -> String {
    if dropped == 0 {
        format!("[full {name} saved to {rel}; use `read` or `grep` on it]\n")
    } else {
        format!(
            "[{name} saved to {rel}, truncated at {kept} bytes ({dropped} later bytes dropped); use `read` or `grep` on it]\n"
        )
    }
}

/// Variables that change where `cd` goes without the command line showing it:
/// an inherited `CDPATH` can send `cd sub` outside the workspace, which the
/// risk rails read as a step down inside it (review fix 402, SPEC-0006
/// AC195), and a non-interactive `bash` (or `sh`, `ENV`) first runs the file
/// `BASH_ENV` names, which may set it (review fix 421, SPEC-0006 AC207).
const SHELL_STARTUP_VARS: &[&str] = &["CDPATH", "BASH_ENV", "ENV"];

/// Removes [`SHELL_STARTUP_VARS`] from what `cmd` inherits.
fn hide_shell_startup(cmd: &mut Command) {
    for name in SHELL_STARTUP_VARS {
        cmd.env_remove(name);
    }
}

/// Environment variables hidden from commands the model runs: names containing
/// KEY, TOKEN, SECRET, PASSWORD, PASSWD or CREDENTIAL (any case), except those
/// listed in `OXGRAFT_SHELL_ENV_KEEP` (comma-separated), e.g. `GITHUB_TOKEN`.
///
/// git's `GIT_CONFIG_COUNT`/`GIT_CONFIG_KEY_<n>`/`GIT_CONFIG_VALUE_<n>` are
/// one unit (review fix, SPEC-0002 AC113): git refuses to start when part of
/// it is missing. They are all kept, or all hidden when one entry may hold a
/// credential (see [`git_config_holds_secret`]); listing `GIT_CONFIG_COUNT`
/// in `OXGRAFT_SHELL_ENV_KEEP` keeps them all.
pub fn secret_env_names() -> Vec<String> {
    let keep: Vec<String> = std::env::var("OXGRAFT_SHELL_ENV_KEEP")
        .unwrap_or_default()
        .split(',')
        .map(|s| s.trim().to_ascii_uppercase())
        .filter(|s| !s.is_empty())
        .collect();
    let vars: Vec<(String, String)> = std::env::vars_os()
        .filter_map(|(k, v)| Some((k.into_string().ok()?, v.to_string_lossy().into_owned())))
        .collect();
    hidden_env_names(&vars, &keep)
}

/// [`secret_env_names`] over `vars`, with `keep` already upper-cased.
fn hidden_env_names(vars: &[(String, String)], keep: &[String]) -> Vec<String> {
    let kept = |k: &str| keep.contains(&k.to_ascii_uppercase());
    let mut hidden: Vec<String> = vars
        .iter()
        .map(|(k, _)| k)
        .filter(|k| !is_git_config_var(k) && is_secret_name(k) && !kept(k))
        .cloned()
        .collect();
    if !kept("GIT_CONFIG_COUNT") && git_config_holds_secret(vars) {
        hidden.extend(vars.iter().map(|(k, _)| k).filter(|k| is_git_config_var(k)).cloned());
    }
    hidden
}

/// `GIT_CONFIG_COUNT`, `GIT_CONFIG_KEY_<n>` or `GIT_CONFIG_VALUE_<n>`.
fn is_git_config_var(name: &str) -> bool {
    let n = name.to_ascii_uppercase();
    n == "GIT_CONFIG_COUNT"
        || ["GIT_CONFIG_KEY_", "GIT_CONFIG_VALUE_"]
            .iter()
            .any(|p| n.strip_prefix(p).is_some_and(|i| !i.is_empty() && i.bytes().all(|b| b.is_ascii_digit())))
}

/// Whether a `GIT_CONFIG_KEY_<n>`/`GIT_CONFIG_VALUE_<n>` entry may carry a
/// credential: a key such as `http.extraHeader`, `credential.helper` (any
/// `credential.*` but `interactive` and `useHttpPath`), or one whose last part
/// names a token, secret or password (`sendemail.smtpPass`); or a key or value
/// holding a URL with a user name and password, or any user name on http(s)
/// (`https://<token>@host/`).
fn git_config_holds_secret(vars: &[(String, String)]) -> bool {
    vars.iter().any(|(name, value)| {
        let n = name.to_ascii_uppercase();
        if !(n.starts_with("GIT_CONFIG_KEY_") || n.starts_with("GIT_CONFIG_VALUE_")) || !is_git_config_var(&n) {
            return false;
        }
        if url_with_userinfo(value) {
            return true;
        }
        if !n.starts_with("GIT_CONFIG_KEY_") {
            return false;
        }
        let key = value.to_ascii_lowercase();
        let section = key.split('.').next().unwrap_or_default();
        let last = key.rsplit('.').next().unwrap_or_default();
        last == "extraheader"
            || (section == "credential" && !matches!(last, "interactive" | "usehttppath"))
            || ["token", "secret", "pass", "credential"].iter().any(|p| last.contains(p))
    })
}

/// Whether `text` holds `scheme://user:password@…`, or `http(s)://user@…`.
fn url_with_userinfo(text: &str) -> bool {
    let mut rest = text;
    while let Some(at) = rest.find("://") {
        let scheme = rest[..at].rsplit(|c: char| !c.is_ascii_alphanumeric()).next();
        let after = &rest[at + 3..];
        let authority = after.split(['/', '?', '#', ' ', '"', '\'']).next().unwrap_or_default();
        if let Some((userinfo, _)) = authority.rsplit_once('@')
            && (userinfo.contains(':')
                || scheme.is_some_and(|s| s.eq_ignore_ascii_case("http") || s.eq_ignore_ascii_case("https")))
        {
            return true;
        }
        rest = after;
    }
    false
}

fn is_secret_name(name: &str) -> bool {
    let n = name.to_ascii_uppercase();
    ["KEY", "TOKEN", "SECRET", "PASSWORD", "PASSWD", "CREDENTIAL"].iter().any(|p| n.contains(p))
}

/// Write `text` to `.oxgraft/outputs/bash-<stamp>.log` in the workspace.
/// Returns the workspace-relative path.
fn save_full_output(workspace: &Path, text: &str) -> Option<String> {
    let (mut file, path, rel) = new_output_file(workspace, "")?;
    if file.write_all(text.as_bytes()).is_err() {
        let _ = std::fs::remove_file(path);
        return None;
    }
    Some(rel)
}

/// Create `.oxgraft/outputs/bash-<stamp><suffix>.log` in the workspace, keeping
/// the 20 newest such files. Returns the file, its path and its
/// workspace-relative path.
fn new_output_file(workspace: &Path, suffix: &str) -> Option<(std::fs::File, PathBuf, String)> {
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos();
    crate::util::new_output_file(workspace, &format!("bash-{stamp}{suffix}.log"), |n| {
        n.starts_with("bash-") && n.ends_with(".log")
    })
}

/// One output stream of a running command, bounded in memory (GRAFT-0129,
/// after goose's head-and-tail shell output buffer): the first half of the
/// budget, then the newest bytes; what falls in between is counted. Once the
/// stream outgrows the budget, everything (including what is still in memory)
/// goes to a file as it arrives, so a full copy survives, up to `spill_cap`
/// bytes; beyond that the bytes are only counted.
struct Capture {
    budget: usize,
    head: Vec<u8>,
    tail: VecDeque<u8>,
    dropped: u64,
    spill: Spill,
    /// Once the command moved to the background (GRAFT-0141), its output goes
    /// there (and still to the complete copy, if one is being written).
    forward: Option<Arc<Mutex<crate::background::Buffer>>>,
    /// The start of a character cut off at the end of the last read, held
    /// until the rest arrives (or the pipe ends) once output is forwarded
    /// (SPEC-0002 AC119).
    carry: Vec<u8>,
    /// The stream's reader reached end of file (or there is no pipe).
    ended: bool,
    spill_cap: u64,
    /// Bytes written to the spill file.
    spill_written: u64,
    /// Bytes not written to the spill file because it reached `spill_cap`.
    spill_dropped: u64,
    /// Hides known secrets in the stream before anything is kept, forwarded
    /// or saved, so one split across reads or cut by the head/tail gap or the
    /// byte cap leaves no fragment (ADR 0021, SPEC-0003 AC180-AC181). `None`
    /// keeps bytes as they arrive.
    mask: Option<Box<dyn oxgraft_seams::SecretStream>>,
    /// The start of a UTF-8 character cut off at the end of the last read,
    /// held until its rest arrives, so the masker gets whole text.
    undecoded: Vec<u8>,
    /// The result was taken while the pipe was still open and the masker
    /// gave up what it held back: later output is not kept, so a secret
    /// can't be split between what was shown and what comes after.
    sealed: bool,
}

enum Spill {
    None,
    File(std::fs::File, PathBuf, String),
    Failed,
}

impl Drop for Capture {
    /// The stream ended (or its command was forgotten): give its bytes back to
    /// the process-wide budget, close the copy, and apply the byte cap to the
    /// saved outputs again now that it may be deleted (review C4).
    fn drop(&mut self) {
        LIVE_SPILL.fetch_sub(self.spill_written, std::sync::atomic::Ordering::AcqRel);
        if let Spill::File(file, path, _) = std::mem::replace(&mut self.spill, Spill::Failed) {
            drop(file);
            crate::util::prune_saved_outputs(&path);
        }
    }
}

impl Capture {
    fn new(budget: usize) -> Self {
        Self::with_spill_cap(budget, SPILL_CAP)
    }

    fn with_spill_cap(budget: usize, spill_cap: u64) -> Self {
        Capture {
            budget,
            head: Vec::new(),
            tail: VecDeque::new(),
            dropped: 0,
            spill: Spill::None,
            forward: None,
            carry: Vec::new(),
            ended: false,
            spill_cap,
            spill_written: 0,
            spill_dropped: 0,
            mask: None,
            undecoded: Vec::new(),
            sealed: false,
        }
    }

    /// Mask the stream with `mask` (ADR 0021).
    fn masked(mut self, mask: Option<Box<dyn oxgraft_seams::SecretStream>>) -> Self {
        self.mask = mask;
        self
    }

    /// Take a chunk read from the pipe: decoded and masked first when there
    /// is a masker (each chunk through the stream masker, SPEC-0003 AC180),
    /// then kept, forwarded and saved.
    fn push(&mut self, bytes: &[u8], open: &dyn Fn() -> Option<(std::fs::File, PathBuf, String)>) {
        if self.sealed {
            return;
        }
        let Some(mask) = self.mask.as_mut() else { return self.keep(bytes, open) };
        self.undecoded.extend_from_slice(bytes);
        let whole = crate::util::utf8_complete_prefix(&self.undecoded);
        let text = String::from_utf8_lossy(&self.undecoded[..whole]).into_owned();
        self.undecoded.drain(..whole);
        let out = mask.push(&text);
        if !out.is_empty() {
            self.keep(out.as_bytes(), open);
        }
    }

    /// The pipe ended: keep what the masker still holds back.
    fn finish_mask(&mut self, open: &dyn Fn() -> Option<(std::fs::File, PathBuf, String)>) {
        let Some(mut mask) = self.mask.take() else { return };
        let rest = String::from_utf8_lossy(&std::mem::take(&mut self.undecoded)).into_owned();
        let mut out = mask.push(&rest);
        out.push_str(&mask.finish());
        if !out.is_empty() {
            self.keep(out.as_bytes(), open);
        }
    }

    /// The result is being taken while the pipe is still open (a child kept
    /// it): keep what the masker holds back, and nothing after it.
    fn seal(&mut self, open: &dyn Fn() -> Option<(std::fs::File, PathBuf, String)>) {
        if self.mask.is_some() {
            self.finish_mask(open);
            self.sealed = true;
        }
    }

    fn keep(&mut self, bytes: &[u8], open: &dyn Fn() -> Option<(std::fs::File, PathBuf, String)>) {
        if let Some(buffer) = self.forward.clone() {
            // The copy being written keeps growing only up to the cap (review fix).
            if matches!(self.spill, Spill::File(..)) {
                self.spill_bytes(bytes, open);
            }
            buffer.lock().unwrap_or_else(|e| e.into_inner()).push_from(&mut self.carry, bytes);
            return;
        }
        self.spill_bytes(bytes, open);
        let half = self.budget / 2;
        let mut rest = bytes;
        if self.head.len() < half {
            let n = (half - self.head.len()).min(rest.len());
            self.head.extend_from_slice(&rest[..n]);
            rest = &rest[n..];
        }
        let cap = self.budget - half;
        if rest.len() >= cap {
            self.dropped += (self.tail.len() + rest.len() - cap) as u64;
            self.tail.clear();
            self.tail.extend(&rest[rest.len() - cap..]);
        } else {
            let over = (self.tail.len() + rest.len()).saturating_sub(cap);
            self.tail.drain(..over);
            self.dropped += over as u64;
            self.tail.extend(rest);
        }
    }

    /// Send further output to the background command's `buffer`. A character
    /// cut off at the end of what is kept here goes there with its rest, so
    /// neither this result nor the first `bash_output` shows U+FFFD for it.
    /// A stream that has already ended keeps everything here (review fix,
    /// SPEC-0002 AC131): its pipe was closed, so nothing would flush a cut
    /// character from the background buffer's carry.
    fn forward_to(&mut self, buffer: Arc<Mutex<crate::background::Buffer>>) {
        if self.ended {
            return;
        }
        // The last bytes kept, across head and tail when nothing between them
        // was dropped (they are one stream then).
        let head: &[u8] = if self.dropped == 0 { &self.head } else { &[] };
        let mut last: Vec<u8> = head.iter().chain(self.tail.iter()).rev().take(4).copied().collect();
        last.reverse();
        let mut cut = last.len() - crate::util::utf8_complete_prefix(&last);
        let mut carry = Vec::with_capacity(cut);
        while cut > 0 {
            match self.tail.pop_back().or_else(|| self.head.pop()) {
                Some(b) => carry.push(b),
                None => break,
            }
            cut -= 1;
        }
        carry.reverse();
        self.carry = carry;
        self.forward = Some(buffer);
    }

    fn spill_bytes(&mut self, bytes: &[u8], open: &dyn Fn() -> Option<(std::fs::File, PathBuf, String)>) {
        let (cap, written, dropped) = (self.spill_cap, &mut self.spill_written, &mut self.spill_dropped);
        // Write what fits under this stream's cap and the process-wide budget
        // (review C4); count the rest.
        let mut write = |file: &mut std::fs::File, part: &[u8]| {
            let want = cap.saturating_sub(*written).min(part.len() as u64);
            let room = crate::util::reserve_spill(&LIVE_SPILL, crate::util::SAVED_OUTPUTS_CAP, want) as usize;
            *dropped += (part.len() - room) as u64;
            *written += room as u64;
            room == 0 || file.write_all(&part[..room]).is_ok()
        };
        let ok = match &mut self.spill {
            Spill::Failed => return,
            Spill::File(file, ..) => write(file, bytes),
            Spill::None => {
                if self.head.len() + self.tail.len() + bytes.len() <= self.budget {
                    return;
                }
                // Nothing has been dropped yet: start the file with all of it.
                let Some((mut file, path, rel)) = open() else {
                    self.spill = Spill::Failed;
                    return;
                };
                let (a, b) = self.tail.as_slices();
                let ok = [&self.head[..], a, b, bytes].iter().all(|part| write(&mut file, part));
                self.spill = Spill::File(file, path, rel);
                ok
            }
        };
        if !ok {
            // An incomplete copy would claim to be the full output: remove it.
            if let Spill::File(_, path, _) = std::mem::replace(&mut self.spill, Spill::Failed) {
                let _ = std::fs::remove_file(path);
            }
        }
    }

    /// Workspace-relative path of the complete copy, if one is being written.
    fn spilled(&self) -> Option<&str> {
        match &self.spill {
            Spill::File(_, _, rel) => Some(rel),
            _ => None,
        }
    }

    /// The kept output as text. With nothing dropped, head and tail are one
    /// stream and are decoded together; otherwise each is cut back to whole
    /// UTF-8 characters at the gap, so a character split there is not turned
    /// into U+FFFD (review fix, SPEC-0002 AC117).
    fn text(&self) -> String {
        let (a, b) = self.tail.as_slices();
        if self.dropped == 0 {
            return String::from_utf8_lossy(&[&self.head[..], a, b].concat()).into_owned();
        }
        let head = &self.head[..crate::util::utf8_complete_prefix(&self.head)];
        let mut text = String::from_utf8_lossy(head).into_owned();
        text.push_str(&format!("\n[… {} bytes dropped]\n", self.dropped));
        let tail = [a, b].concat();
        let start = crate::util::utf8_cut_lead(&tail);
        text.push_str(&String::from_utf8_lossy(&tail[start..]));
        text
    }
}

/// When a sandboxed command fails in a way the sandbox causes, say so, so the
/// model stops retrying and tells the user instead (after Gemini CLI's sandbox
/// denial handling; here only a hint, never an automatic expansion).
pub fn sandbox_hint(stderr: &str, network: bool) -> Option<&'static str> {
    let s = stderr.to_ascii_lowercase();
    let write_denied =
        ["read-only file system", "permission denied", "operation not permitted"].iter().any(|p| s.contains(p));
    let net_denied = !network
        && [
            "could not resolve host",
            "temporary failure in name resolution",
            "network is unreachable",
            "name or service not known",
        ]
        .iter()
        .any(|p| s.contains(p));
    // The seccomp filter's errno (review fix C4 of iterations 282-296).
    if s.contains("address family not supported") {
        return Some(
            "[note: this command ran in the sandbox, which refuses all unix sockets, the host's and the command's \
             own (socket files, Python multiprocessing's `forkserver` start method); the failure above is likely \
             the sandbox. Use pipes instead where you can (multiprocessing: the `spawn` start method); otherwise \
             don't retry, tell the user what needs to run outside the sandbox.]\n",
        );
    }
    if net_denied {
        Some(
            "[note: this command ran in the sandbox, which has no network access; the failure above is likely the \
             sandbox. Don't retry it; tell the user what needs the network.]\n",
        )
    } else if write_denied {
        Some(
            "[note: this command ran in the sandbox, which only allows writes inside the workspace and /tmp; the \
             failure above is likely the sandbox. Don't retry it; tell the user what needs to write elsewhere.]\n",
        )
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Fixture;

    // GRAFT-0129: a child left holding the pipes doesn't cost the output that
    // already arrived.
    #[test]
    fn output_survives_a_child_holding_the_pipe() {
        if !matches!(shell_kind(), ShellKind::Posix(_)) {
            return;
        }
        let f = Fixture::new("pipe-held");
        let started = std::time::Instant::now();
        let out = f.run(&Bash, json!({"command": "echo visible-output; sleep 30 &"}));
        assert!(started.elapsed() < Duration::from_secs(6), "{:?}", started.elapsed());
        assert!(out.content.contains("visible-output"), "{}", out.content);
    }

    // GRAFT-0129: a stream keeps its head and newest tail within the budget,
    // counts what it dropped, and streams everything to a file once it outgrows
    // the budget.
    #[test]
    fn capture_keeps_head_and_tail_within_budget() {
        let no_file = || None;
        let mut c = Capture::new(10);
        c.push(b"abc", &no_file);
        assert_eq!(c.text(), "abc");
        c.push(b"defgh", &no_file);
        assert_eq!((c.text().as_str(), c.dropped), ("abcdefgh", 0));
        c.push(b"ijklmnop", &no_file);
        assert_eq!(c.head, b"abcde");
        assert_eq!(c.tail.iter().copied().collect::<Vec<u8>>(), b"lmnop");
        assert_eq!(c.dropped, 6);
        assert_eq!(c.text(), "abcde\n[… 6 bytes dropped]\nlmnop");
        c.push(b"0123456789", &no_file);
        assert_eq!(c.dropped, 16);
        assert_eq!(c.text(), "abcde\n[… 16 bytes dropped]\n56789");
        assert!(c.spilled().is_none());

        let dir = std::env::temp_dir().join(format!("oxgraft-capture-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let open = || new_output_file(&dir, "-stdout");
        let mut c = Capture::new(4);
        c.push(b"abc", &open);
        assert!(c.spilled().is_none());
        c.push(b"defg", &open);
        c.push(b"hij", &open);
        let rel = c.spilled().unwrap().to_string();
        assert_eq!(std::fs::read_to_string(dir.join(rel)).unwrap(), "abcdefghij");
        assert_eq!(c.text(), "ab\n[… 6 bytes dropped]\nij");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // GRAFT-0129 review fix: the saved copy stops at the cap, while the stream
    // keeps being drained and counted (`yes` can't fill the disk).
    #[test]
    fn spill_file_is_capped() {
        let dir = std::env::temp_dir().join(format!("oxgraft-spillcap-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let open = || new_output_file(&dir, "-stdout");
        let mut c = Capture::with_spill_cap(8, 100);
        // A generated stream of 10 000 bytes, in chunks of 7.
        let stream: Vec<u8> = (0..10_000u32).map(|i| b'a' + (i % 26) as u8).collect();
        for chunk in stream.chunks(7) {
            c.push(chunk, &open);
        }
        let rel = c.spilled().unwrap().to_string();
        assert_eq!(std::fs::read(dir.join(&rel)).unwrap(), &stream[..100]);
        assert_eq!((c.spill_written, c.spill_dropped), (100, 9_900));
        // Moved to the background (GRAFT-0141): the copy stays capped.
        c.forward = Some(Arc::default());
        c.push(&stream[..50], &open);
        assert_eq!(std::fs::metadata(dir.join(&rel)).unwrap().len(), 100);
        assert_eq!(c.spill_dropped, 9_950);
        // Memory still holds the head and the newest tail.
        assert_eq!(c.text(), format!("abcd\n[… 9992 bytes dropped]\n{}", String::from_utf8_lossy(&stream[9_996..])));
        // A first spill larger than the cap is cut too.
        let mut c = Capture::with_spill_cap(4, 3);
        c.push(b"abcdefgh", &open);
        let rel = c.spilled().unwrap().to_string();
        assert_eq!(std::fs::read(dir.join(rel)).unwrap(), b"abc");
        assert_eq!(c.spill_dropped, 5);
        assert_eq!(
            saved_note("stdout", "x.log", 3, 5),
            "[stdout saved to x.log, truncated at 3 bytes (5 later bytes dropped); use `read` or `grep` on it]\n"
        );
        assert!(saved_note("stdout", "x.log", 3, 0).starts_with("[full stdout saved to x.log;"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    // GRAFT-0129: `yes` can't fill memory: at most the budget per stream is held,
    // and the full stream is saved.
    #[test]
    fn huge_output_is_bounded_in_memory() {
        if !matches!(shell_kind(), ShellKind::Posix(_)) {
            return;
        }
        let f = Fixture::new("huge-output");
        let out = f.run(&Bash, json!({"command": "yes | head -c 50000000"}));
        assert!(!out.is_error, "{}", out.content);
        let dropped = 50_000_000 - STREAM_BUDGET;
        let saved = out.content.split("[full output saved to ").nth(1).unwrap().split(';').next().unwrap();
        let shown = f.read(saved);
        assert!(shown.contains(&format!("[… {dropped} bytes dropped]")), "{}", &shown[..200]);
        assert!(shown.len() < STREAM_BUDGET + 1000, "{}", shown.len());
        let full = out.content.split("[full stdout saved to ").nth(1).unwrap().split(';').next().unwrap();
        assert_eq!(std::fs::metadata(f.dir.join(full)).unwrap().len(), 50_000_000);
    }

    // SPEC-0002 AC13 (GRAFT-0060): long output is cut, and saved in full.
    #[test]
    fn long_output_is_saved_in_full() {
        if !matches!(shell_kind(), ShellKind::Posix(_)) {
            return; // the loop below is POSIX sh
        }
        let f = Fixture::new("longout");
        let cmd = "i=0; while [ $i -lt 1500 ]; do echo line$i; i=$((i+1)); done";
        let out = f.run(&Bash, json!({"command": cmd}));
        assert!(
            out.content.contains("truncated") && out.content.contains("full output saved to .oxgraft/outputs/"),
            "{}",
            out.content
        );
        let rel = out.content.split("saved to ").nth(1).unwrap().split(';').next().unwrap();
        let full = f.read(rel);
        assert!(full.contains("line0") && full.contains("line777") && full.contains("line1499"));
        let short = f.run(&Bash, json!({"command": "echo short"}));
        assert!(!short.content.contains("saved to"));

        // A planted symlink is never followed, and other .log files are never deleted.
        #[cfg(unix)]
        {
            let elsewhere = f.dir.with_extension("elsewhere");
            std::fs::create_dir_all(&elsewhere).unwrap();
            std::fs::write(elsewhere.join("keep.log"), "precious").unwrap();
            let g = Fixture::new("longout-planted");
            std::fs::create_dir_all(g.dir.join(".oxgraft")).unwrap();
            std::os::unix::fs::symlink(&elsewhere, g.dir.join(".oxgraft/outputs")).unwrap();
            let out = g.run(&Bash, json!({"command": cmd}));
            assert!(!out.content.contains("saved to"), "{}", out.content);
            assert!(elsewhere.join("keep.log").exists());
            assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 1);
            let _ = std::fs::remove_dir_all(&elsewhere);
        }
    }

    // Review C4, SPEC-0002 AC50 (ADR 0011): `--ephemeral` makes bash write nothing
    // either: neither the cut output nor a stream copy is saved.
    #[test]
    fn ephemeral_bash_writes_no_output_files() {
        if !matches!(shell_kind(), ShellKind::Posix(_)) {
            return;
        }
        let f = Fixture::new("bash-ephemeral");
        let ctx = ToolContext {
            workspace: &f.dir,
            edit_format: &oxgraft_strategies::edit::SearchReplace,
            sandbox: &oxgraft_strategies::sandbox::NoSandbox,
            snapshots: &f.snapshots,
            max_output_chars: 2_000,
            cancel: &f.cancel,
            save_outputs: false,
            read_images: false,
            mask: None,
        };
        // Past the in-memory budget, so a stream copy would be started.
        let size = STREAM_BUDGET + 100_000;
        let out = Bash.run_with(&json!({"command": format!("yes | head -c {size}")}), &ctx, false);
        assert!(!out.is_error, "{}", out.content);
        assert!(out.content.contains("truncated") && !out.content.contains("saved to"), "{}", out.content);
        assert!(!f.dir.join(".oxgraft").exists());
    }

    // GRAFT-0174 (SPEC-0006 AC87): when the proxied network can't be set up
    // (here: no forwarder is registered in this test binary), the command is
    // refused, not run with the host's network or without the allowlist.
    #[cfg(target_os = "linux")]
    #[test]
    fn proxied_sandbox_fails_closed_without_a_forwarder() {
        let f = Fixture::new("bash-proxy-closed");
        let sandbox = oxgraft_strategies::sandbox::NetworkAllowlist::wrap(
            Box::new(oxgraft_strategies::sandbox::WorkspaceWrite),
            &["crates.io".to_string()],
        );
        let ctx = ToolContext {
            workspace: &f.dir,
            edit_format: &oxgraft_strategies::edit::SearchReplace,
            sandbox: sandbox.as_ref(),
            snapshots: &f.snapshots,
            max_output_chars: 2_000,
            cancel: &f.cancel,
            save_outputs: false,
            read_images: false,
            mask: None,
        };
        let out = Bash.run_with(&json!({"command": "touch ran.txt"}), &ctx, false);
        assert!(out.is_error && out.content.contains("command not run"), "{}", out.content);
        assert!(!f.dir.join("ran.txt").exists());
        let bad = oxgraft_strategies::sandbox::NetworkAllowlist::wrap(
            Box::new(oxgraft_strategies::sandbox::WorkspaceWrite),
            &["10.0.0.1".to_string()],
        );
        let ctx = ToolContext { sandbox: bad.as_ref(), ..ctx };
        let out = Bash.run_with(&json!({"command": "touch ran.txt"}), &ctx, false);
        assert!(out.is_error && out.content.contains("could not start"), "{}", out.content);
        assert!(!f.dir.join("ran.txt").exists());
    }

    // Review C4, SPEC-0002 AC50: stream copies of all commands together share one
    // budget; a stream gets only what is left of it.
    #[test]
    fn live_stream_copies_share_one_budget() {
        use std::sync::atomic::{AtomicU64, Ordering};
        let live = AtomicU64::new(0);
        assert_eq!(crate::util::reserve_spill(&live, 100, 60), 60);
        assert_eq!(crate::util::reserve_spill(&live, 100, 60), 40, "only what is left");
        assert_eq!(crate::util::reserve_spill(&live, 100, 1), 0);
        assert_eq!(live.load(Ordering::Acquire), 100);
    }

    // Review fix 421, SPEC-0006 AC207: no inherited `CDPATH`, and no startup
    // file (`BASH_ENV`, `ENV`) that could set one.
    #[test]
    fn shell_startup_variables_are_not_inherited() {
        let mut cmd = Command::new("sh");
        hide_shell_startup(&mut cmd);
        let removed: Vec<_> = cmd.get_envs().filter(|(_, v)| v.is_none()).map(|(k, _)| k.to_owned()).collect();
        for name in ["CDPATH", "BASH_ENV", "ENV"] {
            assert!(removed.iter().any(|k| k == name), "{name} should be removed");
        }
    }

    // GRAFT-0094
    #[test]
    fn secret_looking_variables_are_hidden() {
        for name in [
            "ANTHROPIC_API_KEY",
            "github_token",
            "AWS_SECRET_ACCESS_KEY",
            "DB_PASSWORD",
            "GOOGLE_APPLICATION_CREDENTIALS",
        ] {
            assert!(is_secret_name(name), "{name}");
        }
        for name in ["PATH", "HOME", "LANG", "CARGO_HOME", "MONKEY_ISLAND_PATH_X"] {
            // (MONKEY contains KEY: hidden too; conservative by design)
            assert_eq!(is_secret_name(name), name.contains("KEY"), "{name}");
        }
        // The test process has PATH; a secret-looking variable in it is never passed on.
        if let Some(path) = std::env::vars().find(|(k, _)| is_secret_name(k)).map(|(k, _)| k) {
            assert!(secret_env_names().contains(&path));
        }
        let f = Fixture::new("envscrub");
        if matches!(shell_kind(), ShellKind::Posix(_)) {
            let out = f.run(&Bash, json!({"command": "env"}));
            assert!(!out.content.lines().any(|l| l.split('=').next().is_some_and(is_secret_name)), "{}", out.content);
        }
    }

    // SPEC-0006 AC7
    #[test]
    fn sandbox_failures_get_a_hint() {
        assert!(sandbox_hint("touch: /etc/x: Read-only file system", false).unwrap().contains("writes inside"));
        assert!(sandbox_hint("curl: (6) Could not resolve host: x.dev", false).unwrap().contains("no network"));
        assert!(sandbox_hint("curl: (6) Could not resolve host: x.dev", true).is_none(), "network allowed");
        assert!(sandbox_hint("error[E0425]: cannot find value", false).is_none());
        // SPEC-0006 AC122: a refused unix socket is named as such, with or without network.
        let unix = "OSError: [Errno 97] Address family not supported by protocol";
        for network in [false, true] {
            assert!(sandbox_hint(unix, network).unwrap().contains("refuses all unix sockets"));
        }
    }

    // GRAFT-0178 (SPEC-0006 AC137): the paths named on write-refusal lines,
    // the proxy's refused hosts in entry form, and (with no proxy and no
    // network) hosts a client could not resolve; nothing else.
    #[test]
    fn sandbox_denials_name_the_refused_paths_and_hosts() {
        let stderr = "sh: 1: cannot create /opt/out/a.txt: Read-only file system\n\
                      touch: cannot touch '/home/me/.cache/x': Read-only file system\n\
                      mkdir: cannot create directory ‘/srv/data’: Read-only file system\n\
                      OSError: [Errno 30] Read-only file system: '/var/lib/app/db'\n\
                      touch: /Users/me/Library/x: Operation not permitted\n\
                      cat: /root/secret: Permission denied\n\
                      touch: cannot touch 'rel/x': Read-only file system\n\
                      sh: 1: cannot create /opt/out/a.txt: Read-only file system\n";
        let d = sandbox_denial(stderr, &[], false, false);
        assert_eq!(
            d.paths,
            ["/opt/out/a.txt", "/home/me/.cache/x", "/srv/data", "/var/lib/app/db", "/Users/me/Library/x"]
        );
        assert!(d.hosts.is_empty());
        let curl = "curl: (6) Could not resolve host: PyPI.org\nnpm ERR! getaddrinfo ENOTFOUND registry.npmjs.org";
        assert_eq!(sandbox_denial(curl, &[], false, false).hosts, ["pypi.org", "registry.npmjs.org"]);
        assert!(sandbox_denial(curl, &[], true, false).hosts.is_empty(), "network on: not the sandbox");
        assert!(sandbox_denial(curl, &[], false, true).hosts.is_empty(), "proxied: only the proxy's refusals");
        let proxy = ["Crates.io".to_string(), "registry.corp:8443".into(), "10.0.0.1".into(), "localhost".into()];
        assert_eq!(sandbox_denial("", &proxy, false, true).hosts, ["crates.io", "registry.corp:8443"]);
        assert!(sandbox_denial("error: no such file", &[], false, false).is_empty());
    }

    // GRAFT-0178 (SPEC-0006 AC137): in the real sandbox, a failed write
    // outside the workspace is reported to core with its path; with that
    // directory writable the same command succeeds; an unconfined command
    // reports nothing.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_sandboxed_write_outside_is_reported_as_a_denial() {
        struct Writable(Vec<String>);
        static INFO: oxgraft_seams::StrategyInfo = oxgraft_seams::StrategyInfo {
            id: "test",
            seam: oxgraft_seams::Seam::Sandbox,
            summary: "test",
            provenance: oxgraft_seams::Provenance::original("test"),
        };
        impl oxgraft_seams::Strategy for Writable {
            fn info(&self) -> &oxgraft_seams::StrategyInfo {
                &INFO
            }
        }
        impl oxgraft_seams::Sandbox for Writable {
            fn confinement(&self, _: &oxgraft_seams::Command) -> Confinement {
                Confinement::Restricted { writable: self.0.clone(), network: false, allowed_hosts: Vec::new() }
            }
        }
        let f = Fixture::new("expand-denial");
        if crate::sandbox::check(&f.dir).is_err() {
            eprintln!("skipping: no OS sandbox here");
            return;
        }
        // Outside the sandbox's private /tmp, so the write really is refused.
        // Next to the test binary (the build's target directory).
        let Some(bin_dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)) else {
            return;
        };
        let outside = bin_dir.join(format!("expand-denial-{}", std::process::id()));
        let outside = match std::fs::create_dir_all(&outside).and_then(|_| outside.canonicalize()) {
            // Under /tmp the sandbox's private /tmp would take the write.
            Ok(o) if !o.starts_with("/tmp") => o,
            _ => return,
        };
        let target = outside.join("out.txt");
        let input = json!({"command": format!("touch '{}'", target.display())});
        let run = |sandbox: &dyn oxgraft_seams::Sandbox| {
            let ctx = ToolContext {
                workspace: &f.dir,
                edit_format: &oxgraft_strategies::edit::SearchReplace,
                sandbox,
                snapshots: &f.snapshots,
                max_output_chars: 2_000,
                save_outputs: false,
                read_images: false,
                mask: None,
                cancel: &f.cancel,
            };
            Bash.run(&input, &ctx)
        };
        let out = run(&Writable(Vec::new()));
        let denial = out.sandbox_denial.clone().unwrap_or_else(|| panic!("no denial: {}", out.content));
        assert_eq!(denial.paths, [target.display().to_string()], "{}", out.content);
        assert!(!target.exists());
        let out = run(&Writable(vec![outside.display().to_string()]));
        assert!(out.content.starts_with("exit code: 0") && out.sandbox_denial.is_none(), "{}", out.content);
        assert!(target.exists());
        let _ = std::fs::remove_dir_all(&outside);
    }

    // SPEC-0002 AC4
    #[test]
    fn runs_in_workspace_and_reports_exit_codes() {
        let f = Fixture::new("bash");
        f.file("hello.txt", "hi");
        let cmd = match shell_kind() {
            ShellKind::Posix(_) => "cat hello.txt",
            ShellKind::PowerShell => "Get-Content hello.txt",
        };
        let out = f.run(&Bash, json!({"command": cmd}));
        assert!(out.content.contains("exit code: 0"), "{}", out.content);
        assert!(out.content.contains("hi"));
        let out = f.run(&Bash, json!({"command": "exit 3"}));
        assert!(out.content.contains("exit code: 3"));
        assert!(f.run(&Bash, json!({"command": "  "})).is_error);
    }

    // SPEC-0002 AC87, AC88 (GRAFT-0196)
    #[test]
    fn a_killed_command_names_the_signal() {
        let f = Fixture::new("bash-signal");
        // Only Unix has signals: Git Bash on Windows reports `kill -9 $$` as
        // an ordinary exit status.
        if let (true, ShellKind::Posix(_)) = (cfg!(unix), shell_kind()) {
            let out = f.run(&Bash, json!({"command": "echo partial; kill -9 $$"}));
            assert!(
                out.content.starts_with("exit code: signal 9 (SIGKILL): killed, output may be incomplete\n"),
                "{}",
                out.content
            );
            assert!(out.content.contains("partial"));
        }
        let out = f.run(&Bash, json!({"command": "exit 137"}));
        // SPEC-0002 AC89: only on Unix is 128+N a signal (review fix 410).
        if cfg!(unix) {
            assert!(
                out.content
                    .starts_with("exit code: 137 (128+9: probably killed by SIGKILL; output may be incomplete)\n"),
                "{}",
                out.content
            );
            let out = f.run(&Bash, json!({"command": "exit 150"}));
            assert!(out.content.contains("(128+22: probably killed by signal 22;"), "{}", out.content);
        } else {
            assert!(out.content.starts_with("exit code: 137\n"), "{}", out.content);
        }
        let out = f.run(&Bash, json!({"command": "exit 128"}));
        assert!(out.content.starts_with("exit code: 128\n"), "{}", out.content);
    }

    /// Run without moving a timed-out command to the background, as when
    /// the registry is full or the command is sandboxed.
    #[cfg(unix)]
    fn run_killing(f: &Fixture, input: Value) -> ToolOutput {
        let ctx = ToolContext {
            workspace: &f.dir,
            edit_format: &oxgraft_strategies::edit::SearchReplace,
            sandbox: &oxgraft_strategies::sandbox::NoSandbox,
            snapshots: &f.snapshots,
            max_output_chars: 2_000,
            cancel: &f.cancel,
            save_outputs: true,
            read_images: false,
            mask: None,
        };
        Bash.run_with(&input, &ctx, false)
    }

    #[cfg(unix)]
    #[test]
    fn times_out_without_hanging() {
        let f = Fixture::new("timeout");
        let start = std::time::Instant::now();
        let out = run_killing(&f, json!({"command": "sleep 30", "timeout_secs": 1}));
        assert!(out.is_error && out.content.contains("timed out"), "{}", out.content);
        assert!(start.elapsed() < Duration::from_secs(10));
    }

    // SPEC-0003 AC62 (foreground only), AC71 (review fix C1 of iterations 282-296): a writing
    // subagent's command (`FOREGROUND_ONLY`) is killed at its timeout, even
    // unsandboxed, never moved to the background; what it left running is
    // stopped when it ends; `background: true` is refused.
    #[cfg(unix)]
    #[test]
    fn foreground_only_commands_never_outlive_their_call() {
        let f = Fixture::new("foreground-only");
        let out = f.run(&Bash, json!({"command": "sleep 30", "timeout_secs": 1, FOREGROUND_ONLY: true}));
        assert!(out.is_error && out.content.contains("timed out after 1s; process killed"), "{}", out.content);
        assert!(!out.content.contains("background"), "{}", out.content);
        // Left running by a command that exited, and by one that timed out.
        let out = f.run(
            &Bash,
            json!({"command": "(sleep 1; touch late1.txt) >/dev/null 2>&1 & echo started", FOREGROUND_ONLY: true}),
        );
        assert!(out.content.contains("exit code: 0"), "{}", out.content);
        let out = f.run(
            &Bash,
            json!({"command": "(sleep 2; touch late2.txt) >/dev/null 2>&1 & sleep 30", "timeout_secs": 1, FOREGROUND_ONLY: true}),
        );
        assert!(out.content.contains("timed out"), "{}", out.content);
        let out = f.run(&Bash, json!({"command": "sleep 30", "background": true, FOREGROUND_ONLY: true}));
        assert!(out.is_error && out.content.contains("not available"), "{}", out.content);
        std::thread::sleep(Duration::from_secs(3));
        assert!(!f.dir.join("late1.txt").exists() && !f.dir.join("late2.txt").exists(), "a leftover process ran");
        // Without the marker, the same leftover does run (the test can see it).
        f.run(&Bash, json!({"command": "(sleep 1; touch late3.txt) >/dev/null 2>&1 &"}));
        std::thread::sleep(Duration::from_secs(2));
        assert!(f.dir.join("late3.txt").exists());
    }

    // GRAFT-0141: a command still running at its timeout moves to the
    // background instead of being killed; its later output and exit are there.
    #[test]
    fn timed_out_commands_move_to_the_background() {
        if !matches!(shell_kind(), ShellKind::Posix(_)) {
            return;
        }
        let f = Fixture::new("timeout-moves");
        let start = std::time::Instant::now();
        let out = f.run(&Bash, json!({"command": "echo before; sleep 2; echo after", "timeout_secs": 1}));
        assert!(start.elapsed() < Duration::from_secs(2), "{:?}", start.elapsed());
        assert!(!out.is_error, "{}", out.content);
        assert!(out.content.contains("still running after 1s; moved to background id "), "{}", out.content);
        assert!(out.content.contains("don't start another copy") && out.content.contains("before"), "{}", out.content);
        assert!(!out.content.contains("\nafter"), "{}", out.content);
        let id: u64 = out.content.split("background id ").nth(1).unwrap().split(':').next().unwrap().parse().unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let mut seen = String::new();
        while !seen.contains("exited with 0") {
            assert!(std::time::Instant::now() < deadline, "{seen}");
            std::thread::sleep(Duration::from_millis(100));
            seen.push_str(&f.run(&crate::background::BashOutput, json!({"id": id})).content);
        }
        assert!(seen.contains("\nafter") && !seen.contains("before"), "{seen}");
        f.run(&crate::background::BashOutput, json!({"id": id, "kill": true}));
    }

    // SPEC-0002 AC65 (review fix 273): a command moved to the background at its
    // timeout reports its exit only after its pipes are drained, like one
    // started with `background: true`: here a child still writes after the
    // shell has exited, and that line is there when the exit is.
    #[test]
    fn moved_commands_report_their_exit_after_the_output() {
        if !matches!(shell_kind(), ShellKind::Posix(_)) {
            return;
        }
        let f = Fixture::new("timeout-moves-drain");
        let command = "sleep 1.5; (sleep 0.25; echo late) & exit 0";
        let out = f.run(&Bash, json!({"command": command, "timeout_secs": 1}));
        assert!(out.content.contains("moved to background id "), "{}", out.content);
        let id: u64 = out.content.split("background id ").nth(1).unwrap().split(':').next().unwrap().parse().unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let mut seen = String::new();
        while !seen.contains("exited with 0") {
            assert!(std::time::Instant::now() < deadline, "{seen}");
            std::thread::sleep(Duration::from_millis(20));
            seen.push_str(&f.run(&crate::background::BashOutput, json!({"id": id})).content);
        }
        assert!(seen.contains("late"), "exit reported before the output drained: {seen}");
        f.run(&crate::background::BashOutput, json!({"id": id, "kill": true}));
    }

    // GRAFT-0143: on Windows a POSIX shell gets the command through the
    // environment; elsewhere, as its `-c` argument.
    #[test]
    fn long_commands_go_through_the_environment_on_windows() {
        let sh = ShellKind::Posix("sh".into());
        let (program, args, env) = invocation(&sh, "echo hi", false);
        assert_eq!((program, args, env), (PathBuf::from("sh"), vec!["-c".to_string(), "echo hi".into()], None));
        let (program, args, env) = invocation(&sh, "echo hi", true);
        assert_eq!(program, PathBuf::from("sh"));
        assert_eq!(args, vec!["-c".to_string(), EVAL_SCRIPT.into()]);
        assert_eq!(env, Some((COMMAND_VAR, "echo hi".to_string())));
        let (_, args, env) = invocation(&ShellKind::PowerShell, "Get-Date", true);
        assert_eq!((args.last().map(String::as_str), env), (Some("Get-Date"), None));

        // The script itself runs any command line, and hides the variable.
        if cfg!(unix) {
            let body = "x".repeat(20_000);
            let command = format!("-n 2>/dev/null; cat <<'EOF' | wc -c\n{body}\nEOF\necho \"[${COMMAND_VAR}]\"");
            let (program, args, env) = invocation(&sh, &command, true);
            let (name, value) = env.unwrap();
            let out = Command::new(program).args(args).env(name, value).output().unwrap();
            let text = String::from_utf8_lossy(&out.stdout);
            assert_eq!(text.split_whitespace().collect::<Vec<_>>(), vec!["20001", "[]"], "{text}");
        }
    }

    // GRAFT-0143: a 20 KB heredoc runs in Git Bash / MSYS2 / Cygwin.
    #[cfg(windows)]
    #[test]
    fn long_commands_run_in_a_posix_shell_on_windows() {
        if !matches!(shell_kind(), ShellKind::Posix(_)) {
            return;
        }
        let f = Fixture::new("long-command");
        let body = "x".repeat(20_000);
        let out = f.run(&Bash, json!({"command": format!("cat <<'EOF' | wc -c\n{body}\nEOF")}));
        assert!(out.content.contains("exit code: 0") && out.content.contains("20001"), "{}", out.content);
    }

    #[test]
    fn output_is_truncated() {
        let f = Fixture::new("big");
        let cmd = match shell_kind() {
            ShellKind::Posix(_) => "i=0; while [ $i -lt 3000 ]; do echo line$i; i=$((i+1)); done",
            ShellKind::PowerShell => "1..3000 | ForEach-Object { \"line$_\" }",
        };
        let out = f.run(&Bash, json!({"command": cmd}));
        assert!(out.content.contains("characters truncated"), "{}", &out.content[..200.min(out.content.len())]);
    }

    fn vars(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    fn sorted(mut names: Vec<String>) -> Vec<String> {
        names.sort();
        names
    }

    // SPEC-0002 AC113 (review fix): git's GIT_CONFIG_COUNT/KEY_n/VALUE_n are
    // kept or hidden as one unit; `GIT_CONFIG_KEY_0` is not a secret name.
    #[test]
    fn git_config_variables_are_kept_or_hidden_together() {
        let plain = vars(&[
            ("GIT_CONFIG_COUNT", "2"),
            ("GIT_CONFIG_KEY_0", "credential.interactive"),
            ("GIT_CONFIG_VALUE_0", "false"),
            ("GIT_CONFIG_KEY_1", "url.https://github.com/.insteadOf"),
            ("GIT_CONFIG_VALUE_1", "git@github.com:"),
            ("ANTHROPIC_API_KEY", "x"),
        ]);
        assert_eq!(hidden_env_names(&plain, &[]), vec!["ANTHROPIC_API_KEY".to_string()]);
        let family =
            ["GIT_CONFIG_COUNT", "GIT_CONFIG_KEY_0", "GIT_CONFIG_VALUE_0", "GIT_CONFIG_KEY_1", "GIT_CONFIG_VALUE_1"];
        for (key, value) in [
            ("http.https://example.com/.extraHeader", "AUTHORIZATION: bearer abc"),
            ("credential.helper", "!f() { echo password=abc; }; f"),
            ("sendemail.smtpPass", "abc"),
            ("remote.origin.url", "https://ghp_abc@github.com/o/r.git"),
            ("url.https://user:pw@example.com/.insteadOf", "https://example.com/"),
            ("url.https://ghp_abc@github.com/.insteadOf", "https://github.com/"),
            ("url.https://example.com/.insteadOf", "ssh://u:pw@example.com/"),
        ] {
            let mut v = plain.clone();
            v[3].1 = key.into();
            v[4].1 = value.into();
            let mut want: Vec<String> = family.iter().map(|s| s.to_string()).collect();
            want.push("ANTHROPIC_API_KEY".into());
            assert_eq!(sorted(hidden_env_names(&v, &[])), sorted(want), "{key} = {value}");
            // Kept on purpose: the whole family stays.
            assert_eq!(hidden_env_names(&v, &["GIT_CONFIG_COUNT".into()]), vec!["ANTHROPIC_API_KEY".to_string()]);
        }
        // Not credentials: an ssh user name, a key id.
        for (key, value) in [("url.ssh://git@github.com/.insteadOf", "https://github.com/"), ("user.signingKey", "ABC")]
        {
            let mut v = plain.clone();
            v[3].1 = key.into();
            v[4].1 = value.into();
            assert_eq!(hidden_env_names(&v, &[]), vec!["ANTHROPIC_API_KEY".to_string()], "{key}");
        }
        assert!(!is_git_config_var("GIT_CONFIG_KEY_") && !is_git_config_var("GIT_CONFIG_KEY_X"));
        assert!(is_git_config_var("GIT_CONFIG_VALUE_12"));
    }

    // SPEC-0002 AC113: with the variables filtered, git still starts.
    #[cfg(unix)]
    #[test]
    fn git_runs_with_the_filtered_config_environment() {
        if Command::new("git").arg("--version").output().is_err() {
            return;
        }
        let f = Fixture::new("git-config-env");
        let path = std::env::var("PATH").unwrap_or_default();
        for (key, value, visible) in
            [("user.name", "Ada", true), ("http.extraHeader", "Authorization: Bearer abc", false)]
        {
            let env = vars(&[
                ("GIT_CONFIG_COUNT", "1"),
                ("GIT_CONFIG_KEY_0", key),
                ("GIT_CONFIG_VALUE_0", value),
                ("PATH", &path),
                ("HOME", f.dir.to_str().unwrap()),
            ]);
            let mut cmd = Command::new("git");
            cmd.args(["config", "--list"]).current_dir(&f.dir).env_clear().envs(env.iter().cloned());
            for name in hidden_env_names(&env, &[]) {
                cmd.env_remove(name);
            }
            let out = cmd.output().unwrap();
            let stdout = String::from_utf8_lossy(&out.stdout);
            assert!(out.status.success(), "{key}: {}", String::from_utf8_lossy(&out.stderr));
            assert_eq!(stdout.contains(&key.to_ascii_lowercase()), visible, "{key}: {stdout}");
        }
        // And through the tool, in whatever environment the tests run in.
        if std::env::var_os("GIT_CONFIG_COUNT").is_some() {
            let out = f.run(&Bash, json!({"command": "git config --list >/dev/null"}));
            assert!(out.content.starts_with("exit code: 0"), "{}", out.content);
        }
    }

    /// A custom tool's command: killed at its timeout, never moved.
    #[cfg(unix)]
    fn custom_tool_ctx(f: &Fixture) -> ToolContext<'_> {
        ToolContext {
            workspace: &f.dir,
            edit_format: &oxgraft_strategies::edit::SearchReplace,
            sandbox: &oxgraft_strategies::sandbox::NoSandbox,
            snapshots: &f.snapshots,
            max_output_chars: 2_000,
            cancel: &f.cancel,
            save_outputs: false,
            read_images: false,
            mask: None,
        }
    }

    // SPEC-0002 AC114 (review fix): a command run without moving to the
    // background (a custom tool's) stops everything it started at its timeout
    // and on Ctrl-C, not only the shell.
    #[cfg(unix)]
    #[test]
    fn killed_commands_take_their_children_with_them() {
        let f = Fixture::new("kill-tree");
        let input = json!({"command": "(sleep 2; touch late1.txt) & wait", "timeout_secs": 1});
        let out = Bash.run_with(&input, &custom_tool_ctx(&f), false);
        assert!(out.content.contains("timed out after 1s; process killed"), "{}", out.content);
        let input = json!({"command": "(sleep 2; touch late2.txt) & wait", "timeout_secs": 30});
        std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::sleep(Duration::from_millis(400));
                f.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            });
            let out = Bash.run_with(&input, &custom_tool_ctx(&f), false);
            assert!(out.content.contains("interrupted by the user"), "{}", out.content);
        });
        std::thread::sleep(Duration::from_secs(3));
        assert!(!f.dir.join("late1.txt").exists(), "a child outlived the timeout");
        assert!(!f.dir.join("late2.txt").exists(), "a child outlived Ctrl-C");
    }

    /// Whether process `pid` is alive (not gone, not a zombie).
    #[cfg(unix)]
    fn alive(pid: &str) -> bool {
        let out = Command::new("ps").args(["-o", "stat=", "-p", pid]).output().unwrap();
        let stat = String::from_utf8_lossy(&out.stdout);
        !stat.trim().is_empty() && !stat.trim_start().starts_with('Z')
    }

    /// Whether process `pid` exists at all, a zombie included.
    #[cfg(unix)]
    fn exists(pid: &str) -> bool {
        !String::from_utf8_lossy(&Command::new("ps").args(["-o", "stat=", "-p", pid]).output().unwrap().stdout)
            .trim()
            .is_empty()
    }

    /// The pids a command wrote to `name`, one per line.
    #[cfg(unix)]
    fn pids(f: &Fixture, name: &str) -> Vec<String> {
        f.read(name).lines().map(str::to_string).collect()
    }

    // SPEC-0002 AC125-AC130 (GRAFT-0211): with the trial on, what a
    // foreground command left in its process group (`&`, `nohup … &`) keeps
    // running between calls, is named in the result and is stopped by
    // `stop_leftovers_now`; the shell stays a zombie until then, so the group
    // id can't be reused. A command that leaves nothing gets no note and its
    // shell is reaped. `setsid` escapes, as documented. Off by default.
    // One test: stopping is global, so parallel cases would stop each other's.
    #[cfg(unix)]
    #[test]
    fn leftovers_are_kept_named_and_stopped_at_session_end() {
        let f = Fixture::new("leftovers");
        // Off (the default): no note, nothing kept.
        let out = f.run(&Bash, json!({"command": "sleep 30 >/dev/null 2>&1 & echo $! > off.pid"}));
        assert!(!out.content.contains("left running"), "{}", out.content);
        let off = pids(&f, "off.pid");
        crate::background::TEST_STOP_LEFTOVERS.with(|c| c.set(true));
        // Nothing left: no note, the shell is reaped.
        let out = f.run(&Bash, json!({"command": "echo $$ > none.pid"}));
        assert!(!out.content.contains("left running"), "{}", out.content);
        assert!(!exists(&pids(&f, "none.pid")[0]), "a shell that left nothing was not reaped");
        // `&` and `nohup … &`: named in the result, still running after it.
        let cmd = "echo $$ > shell.pid; sleep 30 >/dev/null 2>&1 & echo $! > left.pid; \
                   nohup sleep 30 >/dev/null 2>&1 & echo $! >> left.pid";
        let out = f.run(&Bash, json!({"command": cmd}));
        let left = pids(&f, "left.pid");
        assert_eq!(left.len(), 2);
        assert!(out.content.contains("[left running in its process group: 2 processes (pid "), "{}", out.content);
        for pid in &left {
            assert!(out.content.contains(pid.as_str()), "{pid}: {}", out.content);
            assert!(alive(pid), "{pid} was stopped before the session ended");
        }
        let shell = pids(&f, "shell.pid").remove(0);
        assert!(exists(&shell) && !alive(&shell), "the shell {shell} must stay a zombie, holding the group id");
        // `setsid` leaves the group (and session): out of reach, as documented.
        // (macOS has no `setsid` command.)
        let mut escaped = Vec::new();
        if cfg!(target_os = "linux") {
            let cmd = "setsid sleep 30 >/dev/null 2>&1 & echo $! > escaped.pid; sleep 0.3";
            let out = f.run(&Bash, json!({ "command": cmd }));
            escaped = pids(&f, "escaped.pid");
            assert!(!out.content.contains(&format!("pid {}", escaped[0])), "{}", out.content);
        }
        // Session end.
        let started = std::time::Instant::now();
        crate::background::stop_leftovers_now();
        assert!(started.elapsed() < Duration::from_secs(3));
        std::thread::sleep(Duration::from_millis(100));
        for pid in &left {
            assert!(!alive(pid), "{pid} outlived the session");
        }
        assert!(!exists(&shell), "the shell {shell} was not reaped after its group was stopped");
        for pid in &escaped {
            assert!(alive(pid), "setsid is documented as out of reach");
        }
        assert!(alive(&off[0]), "with the trial off nothing is kept");
        crate::background::TEST_STOP_LEFTOVERS.with(|c| c.set(false));
        for pid in escaped.iter().chain(&off) {
            let _ = Command::new("kill").args(["-KILL", pid]).status();
        }
        // Nothing kept: returns at once.
        let started = std::time::Instant::now();
        crate::background::stop_leftovers_now();
        assert!(started.elapsed() < Duration::from_millis(100));
    }

    #[test]
    fn leftover_notes_name_count_and_pids() {
        let one = crate::background::leftover_note(&[42]);
        assert!(one.starts_with("[left running in its process group: 1 process (pid 42); it is kept"), "{one}");
        let many: Vec<u32> = (1..=12).collect();
        let note = crate::background::leftover_note(&many);
        assert!(note.contains("12 processes (pid 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, …); they are"), "{note}");
    }

    // SPEC-0002 AC117 (review fix): a character split between the kept head
    // and tail is decoded whole when nothing was dropped, and cut cleanly at
    // the gap when bytes were.
    #[test]
    fn capture_never_splits_a_character() {
        let no_file = || None;
        let mut c = Capture::new(8);
        c.push("aaaé".as_bytes(), &no_file); // é straddles the 4-byte head
        c.push(b"bb", &no_file);
        assert_eq!((c.text().as_str(), c.dropped), ("aaaébb", 0));
        c.push("c€dd".as_bytes(), &no_file); // the tail keeps the last 4 bytes: 2 of €, then dd
        assert!(c.dropped > 0);
        let text = c.text();
        assert!(!text.contains('\u{FFFD}'), "{text:?}");
        assert!(text.starts_with("aaa\n[…") && text.ends_with("]\ndd"), "{text:?}");
        assert_eq!(crate::util::utf8_complete_prefix("a€".as_bytes()), 4);
        assert_eq!(crate::util::utf8_complete_prefix(&"a€".as_bytes()[..3]), 1);
        assert_eq!(crate::util::utf8_complete_prefix(&"😀".as_bytes()[..3]), 0);
        assert_eq!(crate::util::utf8_complete_prefix(b""), 0);
    }

    // SPEC-0002 AC119: a command moved to the background mid-character
    // (GRAFT-0141): the foreground result ends before the character, and the
    // background output starts with all of it.
    #[test]
    fn a_character_split_at_the_move_to_the_background_stays_whole() {
        let no_file = || None;
        let euro = "€".as_bytes();
        for budget in [64, 4] {
            // The cut character is kept in the head, then (budget 4) in the tail.
            let mut c = Capture::new(budget);
            c.push(&[b'a', b'b', b'c', euro[0]], &no_file);
            let buffer: Arc<Mutex<crate::background::Buffer>> = Arc::default();
            c.forward_to(buffer.clone());
            c.push(&euro[1..], &no_file);
            c.push(b"!", &no_file);
            assert_eq!(c.text(), "abc", "budget {budget}");
            assert_eq!(buffer.lock().unwrap().text(), "€!");
        }
        // A character split between the head and the tail.
        let mut c = Capture::new(4);
        c.push(&[b'a', euro[0]], &no_file);
        c.push(&euro[1..2], &no_file);
        let buffer: Arc<Mutex<crate::background::Buffer>> = Arc::default();
        c.forward_to(buffer.clone());
        c.push(&[euro[2], b'!'], &no_file);
        assert_eq!((c.text().as_str(), buffer.lock().unwrap().text().as_str()), ("a", "€!"));
    }

    // SPEC-0002 AC131 (review fix 8): a stream that had already ended when
    // the command moved to the background keeps its last bytes, a cut
    // character included, in this result: nothing would ever flush them
    // from the background buffer's carry.
    #[test]
    fn an_ended_stream_keeps_its_last_bytes_at_the_move_to_the_background() {
        let no_file = || None;
        let euro = "€".as_bytes();
        for budget in [64, 4] {
            let mut c = Capture::new(budget);
            c.push(&[b'a', b'b', euro[0], euro[1]], &no_file);
            c.ended = true;
            let buffer: Arc<Mutex<crate::background::Buffer>> = Arc::default();
            c.forward_to(buffer.clone());
            assert_eq!(c.text(), "ab\u{FFFD}", "budget {budget}");
            assert_eq!(buffer.lock().unwrap().text(), "");
        }
    }

    const KEY42: &str = "QZk-ant-0123456789abcdefghijklmnopqrstuvwx";

    fn no_prefix_of_key(out: &str) {
        for n in 1..=KEY42.len() {
            assert!(!out.contains(&KEY42[..n]), "{n} characters of the key leaked: {out}");
        }
    }

    // SPEC-0003 AC180-AC181 (ADR 0021): a key split across two reads of the
    // pipe, at every split, and across the head/tail gap and the saved copy,
    // leaves no fragment: chunks go through the stream masker before they
    // are kept or saved. The cap counts masked bytes.
    #[test]
    fn capture_masks_a_secret_split_across_chunks() {
        let mask = crate::testing::Masker(KEY42);
        let no_file = || None;
        for split in 0..=KEY42.len() {
            let mut c = Capture::new(1 << 20).masked(Some(oxgraft_seams::SecretMask::stream(&mask)));
            c.push(format!("key: {}", &KEY42[..split]).as_bytes(), &no_file);
            c.push(format!("{} é done", &KEY42[split..]).as_bytes(), &no_file);
            c.finish_mask(&no_file);
            assert_eq!(c.text(), "key: <secret-hidden> é done", "split at {split}");
        }
        // A character split between reads still decodes whole.
        let mut c = Capture::new(1 << 20).masked(Some(oxgraft_seams::SecretMask::stream(&mask)));
        c.push(&"é".as_bytes()[..1], &no_file);
        c.push(&"é".as_bytes()[1..], &no_file);
        c.finish_mask(&no_file);
        assert_eq!(c.text(), "é");

        // Over the budget: the key lands across the head/tail gap and in the
        // saved copy, split in chunks of 7.
        let dir = std::env::temp_dir().join(format!("oxgraft-capture-mask-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let open = || new_output_file(&dir, "-stdout");
        let stream = format!("{}{KEY42}{}", ".".repeat(30), ".".repeat(300));
        let mut c = Capture::with_spill_cap(64, 1_000).masked(Some(oxgraft_seams::SecretMask::stream(&mask)));
        for chunk in stream.as_bytes().chunks(7) {
            c.push(chunk, &open);
        }
        c.finish_mask(&open);
        no_prefix_of_key(&c.text());
        let rel = c.spilled().unwrap().to_string();
        let saved = std::fs::read_to_string(dir.join(rel)).unwrap();
        assert_eq!(saved, format!("{}<secret-hidden>{}", ".".repeat(30), ".".repeat(300)));
        assert_eq!(c.spill_written, saved.len() as u64, "the cap counts masked bytes");
        // Without a masker the bytes are kept as they arrive.
        let mut c = Capture::new(1 << 20);
        c.push(&KEY42.as_bytes()[..5], &no_file);
        assert_eq!(c.text(), &KEY42[..5]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // SPEC-0003 AC180-AC181 (ADR 0021): a command that prints a key in two
    // writes, around a pause (two reads of its pipe), and enough output to be
    // cut and saved, shows no fragment of it, and its saved copies hold the
    // placeholder.
    #[test]
    fn bash_masks_a_secret_split_across_reads_and_saved() {
        if !matches!(shell_kind(), ShellKind::Posix(_)) {
            return;
        }
        let f = Fixture::new("bash-mask");
        let (a, b) = KEY42.split_at(20);
        let cmd = format!("printf 'key: {a}'; sleep 0.3; printf '{b} done\\n'");
        let out = f.run_masked(&Bash, json!({"command": cmd}), KEY42, 2_000);
        assert!(out.content.contains("key: <secret-hidden> done"), "{}", out.content);
        no_prefix_of_key(&out.content);
        // Long enough to be cut at 100 characters and saved in full.
        let cmd =
            format!("i=0; while [ $i -lt 40 ]; do echo line$i; i=$((i+1)); done; printf '{a}'; sleep 0.3; echo '{b}'");
        let out = f.run_masked(&Bash, json!({"command": cmd}), KEY42, 100);
        assert!(out.content.contains("full output saved to"), "{}", out.content);
        no_prefix_of_key(&out.content);
        let rel = out.content.split("saved to ").nth(1).unwrap().split(';').next().unwrap();
        let saved = f.read(rel);
        assert!(saved.contains("<secret-hidden>") && !saved.contains(a) && !saved.contains(b), "{saved}");
    }

    // ADR 0021: a pipe a child keeps open still shows what arrived; output
    // without a secret isn't held back.
    #[test]
    fn masked_output_survives_a_child_holding_the_pipe() {
        if !matches!(shell_kind(), ShellKind::Posix(_)) {
            return;
        }
        let f = Fixture::new("bash-mask-held");
        let cmd = format!("printf 'visible {}'; sleep 30 &", &KEY42[..10]);
        let out = f.run_masked(&Bash, json!({"command": cmd}), KEY42, 2_000);
        assert!(out.content.contains(&format!("visible {}", &KEY42[..10])), "{}", out.content);
    }

    // SPEC-0002 AC142: Windows looks for `sh.exe` only in absolute `PATH`
    // directories outside where Oxgraft runs; relative and workspace entries
    // could plant the shell.
    #[test]
    fn sh_on_path_skips_relative_and_workspace_entries() {
        let root = std::env::temp_dir().join(format!("oxgraft-sh-on-path-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (ws, outside) = (root.join("ws"), root.join("git").join("bin"));
        for dir in [ws.join("bin"), outside.clone()] {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("sh.exe"), "").unwrap();
        }
        let path = |dirs: &[std::path::PathBuf]| std::env::join_paths(dirs).unwrap();
        let relative = std::path::PathBuf::from("bin");
        // A relative entry names `ws/bin` when Oxgraft runs in `ws`; it is never used.
        let all = path(&[relative.clone(), ws.join("bin"), ws.join("bin").join(".."), outside.clone()]);
        assert_eq!(sh_on_path(&all, Some(&ws)), Some(outside.join("sh.exe")));
        assert_eq!(sh_on_path(&path(&[relative, ws.join("bin")]), Some(&ws)), None);
        // Outside the workspace it is found as before.
        assert_eq!(sh_on_path(&path(&[ws.join("bin")]), Some(&outside)), Some(ws.join("bin").join("sh.exe")));
        let _ = std::fs::remove_dir_all(&root);
    }
}

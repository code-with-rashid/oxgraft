//! `diagnostics` tool (GRAFT-0165, after oh-my-pi's `lsp` tool; clean room):
//! errors and warnings for one file from a language server, as
//! `path:line:col severity message` lines.
//!
//! Safety (SPEC-0002 AC41-AC44):
//! - Servers come only from the user's own config (`[lsp_servers.<name>]` in
//!   the user config dir; the CLI ignores workspace config). The program must be
//!   an absolute path or a bare name found on `PATH`; relative paths, relative
//!   `PATH` entries and anything resolving inside the workspace are refused, so a
//!   repository can't plant the binary that runs.
//! - The server gets the same confinement as a shell command: when the profile's
//!   sandbox restricts shell commands, the server runs inside it (language
//!   servers run project code: build scripts, proc macros, plugins), and if the
//!   sandbox can't be applied the call fails; it never runs unconfined then.
//! - Its environment is the MCP allowlist (no provider keys) plus `env`/`env_vars`.
//! - Every call has a deadline; output is capped; the server and everything it
//!   started is killed when the tool is dropped (process group on Unix,
//!   `taskkill /T` on Windows) and the process is reaped.
//!
//! Diagnostics after edits (GRAFT-0175, SPEC-0002 AC70-AC74): with
//! `diagnostics_after_edit` on, the CLI wraps `edit` and `write` with
//! [`diagnose_edits`]; after a successful change to a file a configured server
//! handles, the wrapper waits a bounded time for that server's errors and
//! appends them to the result. It shares the `diagnostics` tool's servers
//! ([`Lsp`]) and their confinement; any failure or timeout adds nothing.
//! Each edit asks a gate (the live approval policy, from the CLI) first: only
//! when `diagnostics` is allowed outright does it start or use a server
//! (SPEC-0002 AC80). A server that fails to start or initialize is not
//! retried by later edits (AC82). Servers lead their own process group and are
//! registered with [`crate::background::kill_all`], so a second Ctrl-C or
//! SIGTERM stops them too (AC81).

mod fixture;
pub mod framing;

use std::collections::{BTreeMap, HashMap};
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, TryLockError};
use std::time::{Duration, Instant};

use oxgraft_seams::{Action, Confinement, EditFormat, Tool, ToolContext, ToolOutput, ToolSpec};
use serde::Deserialize;
use serde_json::{Value, json};

pub use fixture::{serve, serve_fixture};

/// Default and largest per-call deadline (starting and indexing included).
const DEFAULT_TIMEOUT_SECS: u64 = 30;
const MAX_TIMEOUT_SECS: u64 = 120;
/// After the first diagnostics for the file, wait this long for later ones
/// (servers often publish an empty list first, then the real one).
const SETTLE: Duration = Duration::from_millis(300);
/// Largest file sent to a server.
const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
/// Most diagnostic lines returned; messages are clipped to one line of this many characters.
const MAX_LINES: usize = 100;
const MAX_MESSAGE_CHARS: usize = 200;
/// Files looked at when checking whether the workspace has any file a server handles.
const SCAN_LIMIT: usize = 20_000;
/// Diagnostics after an edit (GRAFT-0175): default and largest wait, and caps on what is appended.
pub const AFTER_EDIT_DEFAULT_MS: u64 = 2_000;
pub const AFTER_EDIT_MAX_MS: u64 = 10_000;
const AFTER_EDIT_MAX_LINES: usize = 10;
const AFTER_EDIT_MAX_CHARS: usize = 2_000;

/// One `[lsp_servers.<name>]` entry in the user config.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq, Default)]
#[serde(deny_unknown_fields)]
pub struct LspServerConfig {
    /// Absolute path, or a program name looked up on `PATH` (outside the workspace).
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    /// File extensions this server handles, e.g. `["rs"]`.
    #[serde(default)]
    pub extensions: Vec<String>,
    /// LSP language id; by default derived from the extension (`rs` → `rust`).
    #[serde(default)]
    pub language_id: Option<String>,
    /// Extra environment variables for the server.
    #[serde(default)]
    pub env: HashMap<String, String>,
    /// Variables passed through from Oxgraft's environment beyond the basic set.
    #[serde(default)]
    pub env_vars: Vec<String>,
    /// Deadline per call in seconds (default 30, at most 120).
    #[serde(default)]
    pub timeout_secs: Option<u64>,
}

fn normalize_ext(e: &str) -> String {
    e.trim().trim_start_matches('.').to_ascii_lowercase()
}

/// The LSP language id for a file extension when the config names none.
fn language_id(ext: &str) -> &str {
    match ext {
        "rs" => "rust",
        "py" | "pyi" => "python",
        "ts" | "mts" | "cts" => "typescript",
        "tsx" => "typescriptreact",
        "js" | "mjs" | "cjs" => "javascript",
        "jsx" => "javascriptreact",
        "c" | "h" => "c",
        "cc" | "cpp" | "cxx" | "hpp" | "hh" | "hxx" => "cpp",
        "cs" => "csharp",
        "rb" => "ruby",
        "sh" | "bash" => "shellscript",
        "md" => "markdown",
        "yml" => "yaml",
        "kt" | "kts" => "kotlin",
        other => other,
    }
}

/// Find the program for `command` without letting the workspace supply it
/// (SPEC-0002 AC42). Returns the path to spawn (symlinks kept, so multi-call
/// binaries such as rustup proxies still see their name).
pub fn resolve_program(command: &str, workspace: &Path, path_var: Option<&std::ffi::OsStr>) -> Result<PathBuf, String> {
    let command = command.trim();
    if command.is_empty() {
        return Err("`command` is empty".into());
    }
    // Inside as for a hook's `PATH` (SPEC-0005 AC126, AC135): as written, resolved,
    // or through a link in the workspace that a sandboxed command could replace.
    let inside = |p: &Path| crate::util::reaches(workspace, p);
    let given = Path::new(command);
    let found = if given.is_absolute() {
        if !given.is_file() {
            return Err(format!("`{command}` does not exist"));
        }
        given.to_path_buf()
    } else if given.components().count() > 1 || command.contains('/') || command.contains('\\') {
        return Err(format!(
            "`{command}` is a relative path; use an absolute path or a program name on PATH (a relative path could point into the repository)"
        ));
    } else {
        let names: Vec<String> = if cfg!(windows) && given.extension().is_none() {
            let exts = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
            exts.split(';').filter(|e| !e.is_empty()).map(|e| format!("{command}{}", e.to_ascii_lowercase())).collect()
        } else {
            vec![command.to_string()]
        };
        path_var
            .map(|p| std::env::split_paths(p).collect::<Vec<_>>())
            .unwrap_or_default()
            .into_iter()
            // A relative PATH entry (`.`, `bin`) or one inside the workspace (`./node_modules/.bin`)
            // would let the repository choose the program.
            .filter(|dir| dir.is_absolute() && !inside(dir))
            .find_map(|dir| names.iter().map(|n| dir.join(n)).find(|p| p.is_file()))
            .ok_or_else(|| format!("`{command}` was not found on PATH (entries inside the workspace are skipped)"))?
    };
    if inside(&found) {
        return Err(format!("`{}` is inside the workspace; the program must be installed outside it", found.display()));
    }
    Ok(found)
}

/// POSIX single-quoting, for running the server under the shell sandbox.
fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// A running language server connection.
struct Server {
    child: Option<Child>,
    out: Option<Sender<Value>>,
    inbox: Receiver<Value>,
    next_id: i64,
    /// Version last sent for each open document.
    versions: HashMap<String, i64>,
    /// Confinement it was started under; a different one restarts it.
    confinement: Confinement,
    dead: bool,
    /// `initialize` was sent (with this id, at this time) and not answered yet.
    pending_init: Option<(i64, Instant)>,
    settle: Duration,
    /// Sandbox placeholders, kept until the server is gone.
    _held: Option<crate::sandbox::Placeholders>,
}

impl Server {
    fn start(config: &LspServerConfig, workspace: &Path, confinement: &Confinement) -> Result<Server, String> {
        let program = resolve_program(&config.command, workspace, std::env::var_os("PATH").as_deref())?;
        let (mut cmd, mut held) = match confinement {
            Confinement::None => {
                let mut c = Command::new(&program);
                c.args(&config.args);
                (c, None)
            }
            // Language servers get no proxied network (ADR 0013): `allowed_hosts` is for shell commands.
            Confinement::Restricted { writable, network, .. } => {
                let line = std::iter::once(program.to_string_lossy().to_string())
                    .chain(config.args.iter().cloned())
                    .map(|a| sh_quote(&a))
                    .collect::<Vec<_>>()
                    .join(" ");
                // Fail closed: never fall back to running the server unconfined.
                let (c, held) = crate::sandbox::confined(&format!("exec {line}"), workspace, writable, *network)
                    .map_err(|e| format!("sandbox unavailable, language server not started: {e}"))?;
                (c, Some(held))
            }
        };
        let parent = std::env::vars_os().filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)));
        cmd.env_clear()
            .envs(crate::mcp::server_env(&config.env, &config.env_vars, parent))
            .current_dir(workspace)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        // Its own process group, so stopping it stops what it started too.
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        let spawned = match held.as_mut() {
            Some(h) => h.spawn(&mut cmd),
            None => cmd.spawn(),
        };
        let mut child = spawned.map_err(|e| format!("cannot start `{}`: {e}", program.display()))?;
        // `kill_all` (second Ctrl-C, SIGTERM, SIGHUP) stops its group too: `exit`
        // runs no destructors (SPEC-0002 AC81). Untracked again in `kill_tree`.
        crate::background::track_foreground(child.id(), true);
        let (stdin, stdout) = match (child.stdin.take(), child.stdout.take()) {
            (Some(i), Some(o)) => (i, o),
            _ => {
                kill_tree(&mut child);
                return Err("language server has no stdio".into());
            }
        };
        let mut server = Server::over(stdout, stdin, confinement.clone());
        server.child = Some(child);
        server._held = held;
        Ok(server)
    }

    /// A connection over any byte streams (a child's pipes, or in-process pipes in tests).
    fn over(
        reader: impl Read + Send + 'static,
        mut writer: impl Write + Send + 'static,
        confinement: Confinement,
    ) -> Server {
        let (in_tx, inbox) = channel();
        std::thread::spawn(move || {
            let mut r = BufReader::new(reader);
            while let Ok(Some(msg)) = framing::read_message(&mut r) {
                if in_tx.send(msg).is_err() {
                    break;
                }
            }
        });
        // Writes go through a thread so a server that stops reading can't block a call past its deadline.
        let (out, out_rx) = channel::<Value>();
        std::thread::spawn(move || {
            for msg in out_rx {
                if framing::write_message(&mut writer, &msg).is_err() {
                    break;
                }
            }
        });
        Server {
            child: None,
            out: Some(out),
            inbox,
            next_id: 1,
            versions: HashMap::new(),
            confinement,
            dead: false,
            pending_init: None,
            settle: SETTLE,
            _held: None,
        }
    }

    fn send(&mut self, msg: Value) -> Result<(), String> {
        let sent = self.out.as_ref().is_some_and(|o| o.send(msg).is_ok());
        if !sent {
            self.dead = true;
            return Err("language server exited".into());
        }
        Ok(())
    }

    fn notify(&mut self, method: &str, params: Value) -> Result<(), String> {
        self.send(json!({"jsonrpc": "2.0", "method": method, "params": params}))
    }

    /// Answer a request from the server. We advertise no client features
    /// beyond configuration (answered with nulls: "use your defaults").
    fn answer(&mut self, id: Value, method: &str, msg: &Value) -> Result<(), String> {
        let reply = match method {
            "workspace/configuration" => {
                let n = msg.pointer("/params/items").and_then(Value::as_array).map_or(0, Vec::len);
                json!({"jsonrpc": "2.0", "id": id, "result": vec![Value::Null; n]})
            }
            "client/registerCapability"
            | "client/unregisterCapability"
            | "window/workDoneProgress/create"
            | "window/showMessageRequest"
            | "workspace/diagnostic/refresh" => json!({"jsonrpc": "2.0", "id": id, "result": null}),
            _ => json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "not supported by oxgraft"}}),
        };
        self.send(reply)
    }

    /// The next message other than a server request (those are answered here),
    /// or `None` once `until` passes.
    fn next(&mut self, until: Instant, cancel: &AtomicBool) -> Result<Option<Value>, String> {
        loop {
            if cancel.load(Ordering::SeqCst) {
                return Err("interrupted".into());
            }
            let now = Instant::now();
            if now >= until {
                return Ok(None);
            }
            match self.inbox.recv_timeout((until - now).min(Duration::from_millis(100))) {
                Ok(msg) => {
                    if let (Some(method), Some(id)) = (msg.get("method").and_then(Value::as_str), msg.get("id")) {
                        let (method, id) = (method.to_string(), id.clone());
                        self.answer(id, &method, &msg)?;
                        continue;
                    }
                    return Ok(Some(msg));
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    self.dead = true;
                    return Err("language server exited".into());
                }
            }
        }
    }

    #[cfg(test)]
    fn initialize(&mut self, root: &Path, deadline: Instant, cancel: &AtomicBool) -> Result<(), String> {
        self.begin_initialize(root)?;
        if self.finish_initialize(deadline, cancel)? {
            Ok(())
        } else {
            Err("language server did not answer `initialize` in time".into())
        }
    }

    /// Send `initialize`; [`Server::finish_initialize`] waits for the answer.
    fn begin_initialize(&mut self, root: &Path) -> Result<(), String> {
        let root_uri = file_uri(root)?;
        let name = root.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let id = self.next_id;
        self.next_id += 1;
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": "initialize", "params": {
            "processId": std::process::id(),
            "clientInfo": {"name": "oxgraft", "version": env!("CARGO_PKG_VERSION")},
            "rootUri": root_uri,
            "rootPath": root.to_string_lossy(),
            "workspaceFolders": [{"uri": root_uri, "name": name}],
            "capabilities": {
                "workspace": {"configuration": true, "workspaceFolders": true},
                "textDocument": {
                    "synchronization": {"dynamicRegistration": false},
                    "publishDiagnostics": {"versionSupport": true}
                },
                "general": {"positionEncodings": ["utf-16"]}
            }
        }}))?;
        self.pending_init = Some((id, Instant::now()));
        Ok(())
    }

    /// Wait until `until` for the answer to `initialize`: `Ok(true)` once the
    /// server is ready, `Ok(false)` if it hasn't answered yet (it may later).
    fn finish_initialize(&mut self, until: Instant, cancel: &AtomicBool) -> Result<bool, String> {
        let Some((id, _)) = self.pending_init else { return Ok(true) };
        loop {
            match self.next(until, cancel)? {
                None => return Ok(false),
                Some(msg) if msg.get("id") == Some(&json!(id)) => {
                    if let Some(e) = msg.get("error") {
                        let why = e.get("message").and_then(Value::as_str).unwrap_or("error");
                        return Err(format!("language server refused `initialize`: {why}"));
                    }
                    break;
                }
                Some(_) => {}
            }
        }
        self.pending_init = None;
        self.notify("initialized", json!({}))?;
        Ok(true)
    }

    /// Handle what already arrived (answering server requests), so results for
    /// an earlier version, left over from a call that timed out, are not
    /// mistaken for new ones.
    fn drain(&mut self) -> Result<(), String> {
        loop {
            match self.inbox.try_recv() {
                Ok(msg) => {
                    if let (Some(method), Some(id)) = (msg.get("method").and_then(Value::as_str), msg.get("id")) {
                        let (method, id) = (method.to_string(), id.clone());
                        self.answer(id, &method, &msg)?;
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => return Ok(()),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.dead = true;
                    return Err("language server exited".into());
                }
            }
        }
    }

    /// Open (or update) `path` with `text` and collect its diagnostics. `None`
    /// when none arrived before the deadline.
    fn diagnostics(
        &mut self,
        path: &Path,
        language: &str,
        text: &str,
        deadline: Instant,
        cancel: &AtomicBool,
    ) -> Result<Option<Vec<Value>>, String> {
        let uri = file_uri(path)?;
        self.drain()?;
        let version = match self.versions.get(&uri) {
            Some(v) => {
                let v = v + 1;
                self.notify(
                    "textDocument/didChange",
                    json!({"textDocument": {"uri": uri, "version": v}, "contentChanges": [{"text": text}]}),
                )?;
                v
            }
            None => {
                self.notify(
                    "textDocument/didOpen",
                    json!({"textDocument": {"uri": uri, "languageId": language, "version": 1, "text": text}}),
                )?;
                1
            }
        };
        self.versions.insert(uri.clone(), version);
        let mut latest = None;
        let mut until = deadline;
        while let Some(msg) = self.next(until, cancel)? {
            if msg.get("method").and_then(Value::as_str) != Some("textDocument/publishDiagnostics") {
                continue;
            }
            let Some(params) = msg.get("params") else { continue };
            let for_us = params.get("uri").and_then(Value::as_str).is_some_and(|u| same_uri(u, &uri));
            let stale = params.get("version").and_then(Value::as_i64).is_some_and(|v| v < version);
            if !for_us || stale {
                continue;
            }
            latest = Some(params.get("diagnostics").and_then(Value::as_array).cloned().unwrap_or_default());
            until = deadline.min(Instant::now() + self.settle);
        }
        Ok(latest)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        // Closing stdin first lets a well-behaved server exit by itself.
        self.out = None;
        if let Some(child) = self.child.as_mut() {
            kill_tree(child);
        }
    }
}

/// Stop a server and everything it started, then reap it (no zombies).
pub(crate) fn kill_tree(child: &mut Child) {
    crate::background::track_foreground(child.id(), false);
    // Unix: the child leads its own process group and is not reaped yet, so the
    // group id can't have been reused.
    #[cfg(unix)]
    crate::background::signal_pgid(child.id(), "KILL");
    #[cfg(windows)]
    if matches!(child.try_wait(), Ok(None)) {
        let _ = Command::new(crate::background::taskkill_program())
            .args(["/T", "/F", "/PID", &child.id().to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn file_uri(path: &Path) -> Result<String, String> {
    url::Url::from_file_path(path)
        .map(String::from)
        .map_err(|_| format!("cannot make a file URI for {}", path.display()))
}

/// Servers may spell a URI differently (percent-encoding, drive-letter case).
fn same_uri(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    let path = |u: &str| url::Url::parse(u).ok().and_then(|u| u.to_file_path().ok());
    match (path(a), path(b)) {
        (Some(x), Some(y)) if cfg!(windows) => x.to_string_lossy().to_lowercase() == y.to_string_lossy().to_lowercase(),
        (Some(x), Some(y)) => x == y,
        _ => false,
    }
}

/// Compact text for a file's diagnostics (SPEC-0002 AC40): a summary line, then
/// `path:line:col severity message [code]`, sorted by position, at most
/// [`MAX_LINES`] lines; line and column are 1-based (columns count UTF-16 units).
pub fn format(path: &str, diagnostics: &[Value]) -> String {
    if diagnostics.is_empty() {
        return format!("{path}: no diagnostics");
    }
    let mut rows: Vec<(u64, u64, u64, String)> = diagnostics
        .iter()
        .map(|d| {
            let pos = |k: &str| d.pointer(&format!("/range/start/{k}")).and_then(Value::as_u64).unwrap_or(0);
            let severity = d.get("severity").and_then(Value::as_u64).unwrap_or(1);
            let raw = d.get("message").and_then(Value::as_str).unwrap_or("");
            let first = raw.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
            let mut message: String = first.chars().take(MAX_MESSAGE_CHARS).collect();
            if first.chars().count() > MAX_MESSAGE_CHARS || raw.trim().lines().count() > 1 {
                message.push('…');
            }
            let code = match d.get("code") {
                Some(Value::String(s)) => format!(" [{s}]"),
                Some(Value::Number(n)) => format!(" [{n}]"),
                _ => String::new(),
            };
            (pos("line"), pos("character"), severity, format!("{message}{code}"))
        })
        .collect();
    rows.sort_by_key(|r| (r.0, r.1, r.2));
    let count = |s: u64| rows.iter().filter(|r| r.2 == s).count();
    let plural = |n: usize, word: &str| format!("{n} {word}{}", if n == 1 { "" } else { "s" });
    let mut summary = vec![plural(count(1), "error"), plural(count(2), "warning")];
    let other = rows.len() - count(1) - count(2);
    if other > 0 {
        summary.push(format!("{other} info/hint"));
    }
    let mut out = format!("{path}: {}", summary.join(", "));
    for (line, col, severity, message) in rows.iter().take(MAX_LINES) {
        let severity = match severity {
            1 => "error",
            2 => "warning",
            3 => "info",
            _ => "hint",
        };
        out.push_str(&format!("\n{path}:{}:{} {severity} {message}", line + 1, col + 1));
    }
    if rows.len() > MAX_LINES {
        out.push_str(&format!("\n… {} more not shown", rows.len() - MAX_LINES));
    }
    out
}

struct Configured {
    name: String,
    config: LspServerConfig,
    extensions: Vec<String>,
}

/// The configured language servers. Servers start on first use and stay up
/// for the session, shared by the `diagnostics` tool and diagnostics after
/// edits; dropping the last handle stops them.
pub struct Lsp {
    servers: Vec<Configured>,
    /// The workspace the servers are rooted in (canonical). Calls from any
    /// other one, a writing subagent's worktree, get no diagnostics: a shared
    /// server would otherwise be rooted in a worktree that is later removed,
    /// or be sent files outside its root (review fix C5 of iterations 282-296).
    root: PathBuf,
    running: Mutex<HashMap<usize, Server>>,
    /// Servers that failed to start or initialize; edits don't retry them
    /// (SPEC-0002 AC82). A successful `diagnostics` call clears the mark.
    failed: Mutex<std::collections::HashSet<usize>>,
}

impl std::fmt::Debug for Lsp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Lsp").field("servers", &self.handled()).finish_non_exhaustive()
    }
}

/// A file ready to send to its server.
struct Target {
    index: usize,
    path: PathBuf,
    text: String,
    language: String,
    confinement: Confinement,
    /// The server's own per-call deadline, in seconds.
    timeout: u64,
}

fn extension(path: &Path) -> String {
    path.extension().map(|e| normalize_ext(&e.to_string_lossy())).unwrap_or_default()
}

impl Lsp {
    /// Whether `ctx` is the workspace these servers are for (SPEC-0003 AC73).
    fn serves(&self, ctx: &ToolContext<'_>) -> bool {
        ctx.workspace.canonicalize().unwrap_or_else(|_| ctx.workspace.to_path_buf()) == self.root
    }

    fn server_for(&self, ext: &str) -> Option<usize> {
        self.servers.iter().position(|s| s.extensions.iter().any(|e| e == ext))
    }

    fn handled(&self) -> String {
        self.servers
            .iter()
            .map(|s| {
                let exts: Vec<String> = s.extensions.iter().map(|e| format!(".{e}")).collect();
                format!("`{}` for {}", s.name, exts.join(" "))
            })
            .collect::<Vec<_>>()
            .join("; ")
    }

    /// Read `path` for server `index` and work out how to run that server.
    fn target(&self, index: usize, path: PathBuf, rel: &str, ctx: &ToolContext<'_>) -> Result<Target, String> {
        let meta = std::fs::metadata(&path).map_err(|e| format!("{rel}: {e}"))?;
        if !meta.is_file() {
            return Err(format!("`{rel}` is not a file"));
        }
        if meta.len() > MAX_FILE_BYTES {
            return Err(format!("`{rel}` is over {} MB; not sent to the language server", MAX_FILE_BYTES >> 20));
        }
        let text = std::fs::read_to_string(&path).map_err(|e| format!("{rel}: {e}"))?;
        let server = &self.servers[index];
        let timeout = server.config.timeout_secs.unwrap_or(DEFAULT_TIMEOUT_SECS).clamp(1, MAX_TIMEOUT_SECS);
        let probe = oxgraft_seams::Command { program: server.config.command.clone(), args: server.config.args.clone() };
        let confinement = ctx.sandbox.confinement(&probe);
        let language = server.config.language_id.clone().unwrap_or_else(|| language_id(&extension(&path)).to_string());
        Ok(Target { index, path, text, language, confinement, timeout })
    }

    /// Make sure server `t.index` runs under `t.confinement` and has answered
    /// `initialize`, waiting until `deadline`. `Ok(false)`: still starting.
    /// Unless `patient`, a server that hasn't answered by then is stopped (as
    /// is a patient one once its own `timeout_secs` has passed since it started).
    /// A failure marks the server so edits stop retrying it; success clears that.
    fn ready(
        &self,
        running: &mut HashMap<usize, Server>,
        t: &Target,
        ctx: &ToolContext<'_>,
        deadline: Instant,
        patient: bool,
    ) -> Result<bool, String> {
        if running.get(&t.index).is_some_and(|s| s.dead || s.confinement != t.confinement) {
            running.remove(&t.index); // dropping it stops it
        }
        let result = self.start_ready(running, t, ctx, deadline, patient);
        let mut failed = self.failed.lock().unwrap_or_else(|e| e.into_inner());
        match &result {
            Ok(true) => drop(failed.remove(&t.index)),
            Ok(false) => {}
            Err(_) => drop(failed.insert(t.index)),
        }
        result
    }

    fn start_ready(
        &self,
        running: &mut HashMap<usize, Server>,
        t: &Target,
        ctx: &ToolContext<'_>,
        deadline: Instant,
        patient: bool,
    ) -> Result<bool, String> {
        let server = &self.servers[t.index];
        let named = |e: String| format!("language server `{}`: {e}", server.name);
        let s = match running.entry(t.index) {
            std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::hash_map::Entry::Vacant(e) => {
                let mut s = Server::start(&server.config, ctx.workspace, &t.confinement).map_err(named)?;
                let root = ctx.workspace.canonicalize().unwrap_or_else(|_| ctx.workspace.to_path_buf());
                // A server that fails to start is dropped here, which stops it.
                s.begin_initialize(&root).map_err(named)?;
                e.insert(s)
            }
        };
        match s.finish_initialize(deadline, ctx.cancel) {
            Ok(true) => Ok(true),
            Ok(false) => {
                let overdue = s.pending_init.is_some_and(|(_, at)| at.elapsed() >= Duration::from_secs(t.timeout));
                if patient && !overdue {
                    return Ok(false);
                }
                running.remove(&t.index);
                Err(named("did not answer `initialize` in time".into()))
            }
            Err(e) => {
                running.remove(&t.index);
                Err(named(e))
            }
        }
    }

    fn check(&self, input: &Value, ctx: &ToolContext<'_>) -> Result<String, String> {
        let rel = crate::util::str_field(input, "path")?;
        if !self.serves(ctx) {
            return Err(format!(
                "language servers run for the workspace {} only; no diagnostics in {}",
                self.root.display(),
                ctx.workspace.display()
            ));
        }
        let path = crate::util::resolve(ctx.workspace, rel)?;
        let index = self
            .server_for(&extension(&path))
            .ok_or_else(|| format!("no language server is configured for `{rel}` (configured: {})", self.handled()))?;
        let t = self.target(index, path, rel, ctx)?;
        let server = &self.servers[index];
        let deadline = Instant::now() + Duration::from_secs(t.timeout);

        let mut running = self.running.lock().unwrap_or_else(|e| e.into_inner());
        self.ready(&mut running, &t, ctx, deadline, false)?;
        let Some(s) = running.get_mut(&index) else { return Err("language server is gone".into()) };
        let result = s.diagnostics(&t.path, &t.language, &t.text, deadline, ctx.cancel);
        if result.is_err() && s.dead {
            running.remove(&index);
        }
        let shown = crate::util::display(ctx.workspace, &t.path);
        match result.map_err(|e| format!("language server `{}`: {e}", server.name))? {
            Some(d) => Ok(format(&shown, &d)),
            None => Err(format!(
                "no diagnostics from language server `{}` for {shown} within {} s (it may still be indexing; try again later)",
                server.name, t.timeout
            )),
        }
    }

    /// Errors for `rel` after an edit (GRAFT-0175, SPEC-0002 AC71-AC73), as a
    /// note to append to the edit's result, or `None`: no server for the file,
    /// no errors, or nothing usable within `wait` (start-up, failure, timeout,
    /// interrupt). Never longer than about `wait`; a server still starting is
    /// kept, so later edits get results.
    pub fn after_edit(&self, rel: &str, ctx: &ToolContext<'_>, wait: Duration) -> Option<String> {
        let deadline = Instant::now() + wait;
        // A writing subagent's worktree: no server is started or sent its files (SPEC-0003 AC73).
        if !self.serves(ctx) {
            return None;
        }
        let path = crate::util::resolve(ctx.workspace, rel).ok()?;
        let index = self.server_for(&extension(&path))?;
        // A server that already failed is not respawned on every edit (AC82).
        if self.failed.lock().unwrap_or_else(|e| e.into_inner()).contains(&index) {
            return None;
        }
        let t = self.target(index, path, rel, ctx).ok()?;
        // Don't queue behind a slow `diagnostics` call past the bound.
        let mut running = loop {
            match self.running.try_lock() {
                Ok(guard) => break guard,
                Err(TryLockError::Poisoned(p)) => break p.into_inner(),
                Err(TryLockError::WouldBlock) if Instant::now() >= deadline => return None,
                Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(10)),
            }
        };
        if !self.ready(&mut running, &t, ctx, deadline, true).ok()? {
            return None;
        }
        let s = running.get_mut(&index)?;
        let result = s.diagnostics(&t.path, &t.language, &t.text, deadline, ctx.cancel);
        if s.dead {
            running.remove(&index);
        }
        after_edit_note(&crate::util::display(ctx.workspace, &t.path), &result.ok()??)
    }
}

/// The note appended after an edit (SPEC-0002 AC72): errors only, at most
/// [`AFTER_EDIT_MAX_LINES`] lines and about [`AFTER_EDIT_MAX_CHARS`]
/// characters; `None` when there are no errors.
pub fn after_edit_note(path: &str, diagnostics: &[Value]) -> Option<String> {
    // A diagnostic without a severity counts as an error, as in `format`.
    let errors: Vec<Value> =
        diagnostics.iter().filter(|d| d.get("severity").and_then(Value::as_u64).unwrap_or(1) == 1).cloned().collect();
    if errors.is_empty() {
        return None;
    }
    let n = errors.len();
    let mut out = format!("[diagnostics after edit: {n} error{}]", if n == 1 { "" } else { "s" });
    let mut shown = 0;
    let prefix = format!("{path}:");
    for line in format(path, &errors).lines().skip(1).filter(|l| l.starts_with(&prefix)) {
        if shown == AFTER_EDIT_MAX_LINES || out.chars().count() + line.chars().count() + 1 > AFTER_EDIT_MAX_CHARS {
            break;
        }
        out.push('\n');
        out.push_str(line);
        shown += 1;
    }
    if shown < n {
        out.push_str(&format!("\n… {} more not shown", n - shown));
    }
    Some(out)
}

/// The `diagnostics` tool.
pub struct Diagnostics {
    lsp: Arc<Lsp>,
}

impl std::fmt::Debug for Diagnostics {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Diagnostics").field("servers", &self.lsp.handled()).finish_non_exhaustive()
    }
}

impl Tool for Diagnostics {
    fn spec(&self, _: &dyn EditFormat) -> ToolSpec {
        ToolSpec {
            name: "diagnostics".into(),
            description: format!(
                "Compiler and linter diagnostics (errors, warnings) for one file from a language server the user configured ({}). \
                 Returns a summary line, then `path:line:col severity message` per diagnostic. Use it after editing a file to check it; \
                 the first call can be slow while the server starts and indexes.",
                self.lsp.handled()
            ),
            input_schema: json!({
                "type": "object",
                "properties": {"path": {"type": "string", "description": "File to check, relative to the workspace"}},
                "required": ["path"]
            }),
        }
    }

    fn action(&self, input: &Value) -> Action {
        Action { tool: "diagnostics".into(), resource: input.get("path").and_then(Value::as_str).unwrap_or("").into() }
    }

    fn run(&self, input: &Value, ctx: &ToolContext<'_>) -> ToolOutput {
        match self.lsp.check(input, ctx) {
            Ok(text) => ToolOutput::ok(crate::util::cap_output(ctx, "diagnostics", &text)),
            Err(e) => ToolOutput::error(e),
        }
    }
}

/// Whether the workspace has a file with one of `exts` (bounded scan, ignore files honoured).
fn workspace_has(workspace: &Path, exts: &[String]) -> bool {
    let mut builder = ignore::WalkBuilder::new(workspace);
    // An ignore file that is a pipe would block the walk (SPEC-0006 AC297).
    if crate::util::guarded_walk(&mut builder, workspace).is_err() {
        return false;
    }
    builder
        .build()
        .flatten()
        .take(SCAN_LIMIT)
        .filter(|e| e.file_type().is_some_and(|t| t.is_file()))
        .any(|e| e.path().extension().is_some_and(|x| exts.contains(&normalize_ext(&x.to_string_lossy()))))
}

/// Add the `diagnostics` tool when a configured server handles a file type
/// present in the workspace (SPEC-0002 AC43). Returns warnings for entries
/// that were skipped.
pub fn register(
    tools: &mut Vec<Box<dyn Tool>>,
    servers: &BTreeMap<String, LspServerConfig>,
    workspace: &Path,
) -> Vec<String> {
    register_shared(tools, servers, workspace).1
}

/// [`register`], also returning the servers (when any entry is usable) for
/// [`diagnose_edits`], whether or not the tool was added: an edit may create
/// the workspace's first file of a type.
pub fn register_shared(
    tools: &mut Vec<Box<dyn Tool>>,
    servers: &BTreeMap<String, LspServerConfig>,
    workspace: &Path,
) -> (Option<Arc<Lsp>>, Vec<String>) {
    let mut warnings = Vec::new();
    let mut configured: Vec<Configured> = Vec::new();
    for (name, config) in servers {
        if config.command.trim().is_empty() {
            warnings.push(format!("LSP server `{name}` skipped: `command` is empty"));
            continue;
        }
        let mut extensions = Vec::new();
        for e in config.extensions.iter().map(|e| normalize_ext(e)) {
            if e.is_empty() || e.contains(['/', '\\', '*']) {
                warnings.push(format!("LSP server `{name}`: extension {e:?} ignored"));
            } else if let Some(other) = configured.iter().find(|c| c.extensions.contains(&e)) {
                warnings.push(format!("LSP server `{name}`: .{e} is already handled by `{}`", other.name));
            } else if !extensions.contains(&e) {
                extensions.push(e);
            }
        }
        if extensions.is_empty() {
            warnings.push(format!("LSP server `{name}` skipped: no `extensions`"));
            continue;
        }
        configured.push(Configured { name: name.clone(), config: config.clone(), extensions });
    }
    if configured.is_empty() {
        return (None, warnings);
    }
    let all: Vec<String> = configured.iter().flat_map(|c| c.extensions.clone()).collect();
    let root = workspace.canonicalize().unwrap_or_else(|_| workspace.to_path_buf());
    let lsp =
        Arc::new(Lsp { servers: configured, root, running: Mutex::new(HashMap::new()), failed: Mutex::default() });
    if !workspace_has(workspace, &all) {
        return (Some(lsp), warnings);
    }
    if tools.iter().any(|t| t.action(&json!({})).tool == "diagnostics") {
        warnings.push("`diagnostics` tool not added: another tool already has that name".into());
        return (Some(lsp), warnings);
    }
    tools.push(Box::new(Diagnostics { lsp: lsp.clone() }));
    (Some(lsp), warnings)
}

/// Wrap `edit` and `write` so a successful change is followed by the file's
/// errors from its language server (GRAFT-0175, SPEC-0002 AC70-AC73), waiting
/// at most `wait`. Wraps whatever tool has those names, so it composes with
/// other wrappers (the hashline profile's): call it last to append after them.
///
/// `gate` is asked before each edit's check, with the edited path: `true` only
/// when the approval policy in effect for that call allows `diagnostics`
/// outright (SPEC-0002 AC80). An edit never prompts, so anything else skips it.
pub fn diagnose_edits(tools: &mut [Box<dyn Tool>], lsp: &Arc<Lsp>, wait: Duration, gate: EditGate) {
    for slot in tools.iter_mut() {
        if !matches!(slot.action(&json!({})).tool.as_str(), "edit" | "write") {
            continue;
        }
        let inner = std::mem::replace(slot, Box::new(Placeholder));
        *slot = Box::new(AfterEdit { inner, lsp: lsp.clone(), wait, gate: gate.clone() });
    }
}

struct Placeholder;

impl Tool for Placeholder {
    fn spec(&self, _: &dyn EditFormat) -> ToolSpec {
        ToolSpec { name: String::new(), description: String::new(), input_schema: Value::Null }
    }
    fn action(&self, _: &Value) -> Action {
        Action { tool: String::new(), resource: String::new() }
    }
    fn run(&self, _: &Value, _: &ToolContext<'_>) -> ToolOutput {
        ToolOutput::error("unavailable")
    }
}

/// Whether diagnostics after an edit of this path may run now (see [`diagnose_edits`]).
pub type EditGate = Arc<dyn Fn(&str) -> bool + Send + Sync>;

struct AfterEdit {
    inner: Box<dyn Tool>,
    lsp: Arc<Lsp>,
    wait: Duration,
    gate: EditGate,
}

impl Tool for AfterEdit {
    fn spec(&self, edit_format: &dyn EditFormat) -> ToolSpec {
        self.inner.spec(edit_format)
    }

    fn action(&self, input: &Value) -> Action {
        self.inner.action(input)
    }

    fn notices(&self) -> Vec<String> {
        self.inner.notices()
    }

    fn run(&self, input: &Value, ctx: &ToolContext<'_>) -> ToolOutput {
        let mut out = self.inner.run(input, ctx);
        if out.is_error {
            return out;
        }
        if let Some(path) = input.get("path").and_then(Value::as_str)
            && (self.gate)(path)
            && let Some(note) = self.lsp.after_edit(path, ctx, self.wait)
        {
            out.content.push_str("\n\n");
            out.content.push_str(&note);
        }
        out
    }
}

#[cfg(test)]
mod tests;

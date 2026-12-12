//! Background shell commands (GRAFT-0104, after Claude Code's `run_in_background`
//! with BashOutput/KillShell): dev servers and watchers keep running while the
//! agent works; `bash_output` reads what they printed since the last look, or
//! stops them. Everything still running is stopped when the run ends.

use std::collections::BTreeMap;
use std::io::Read;
use std::process::Child;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use oxgraft_seams::{Action, EditFormat, Tool, ToolContext, ToolOutput, ToolSpec};
use serde_json::{Value, json};

/// Output kept per process; older output is dropped.
const MAX_BUFFER: usize = 1_000_000;
const MAX_PROCESSES: usize = 8;
/// Commands kept, running or finished; the oldest finished ones are stopped and
/// forgotten beyond this (review fix), so their buffers don't pile up.
const MAX_ENTRIES: usize = 32;

struct Process {
    child: Child,
    output: Arc<Mutex<Buffer>>,
    /// Total bytes (including dropped ones) already shown to the model.
    shown: usize,
    command: String,
    /// How the shell exited, once seen.
    exit: Option<String>,
    /// The shell has been reaped (review fix). Until then it stays a zombie, so
    /// its pid (the process group id) can't be reused by an unrelated process;
    /// after that its group is never signalled again.
    reaped: bool,
    /// The model has been told that it exited (GRAFT-0142).
    notified: bool,
    /// When the shell was first seen to have exited while its output was
    /// still being copied (see [`Process::exit`]).
    exit_seen: Option<std::time::Instant>,
    /// Read-only placeholders the OS sandbox made for this command; removed
    /// when the process is forgotten (after it was stopped).
    _placeholders: Option<crate::sandbox::Placeholders>,
    /// Kept alive with the process: its way to the sandbox proxy (review fix C6).
    kept: Vec<Box<dyn std::any::Any + Send>>,
}

impl Process {
    /// How the shell exited, or None while it runs. Never reaps it on Unix.
    ///
    /// An exit counts once the output readers have drained the pipes, so a
    /// notice or listing never misses the command's last lines; a pipe still
    /// held open by something the command left running delays it by at most
    /// [`DRAIN_GRACE`].
    fn exit(&mut self) -> Result<Option<String>, String> {
        if self.exit.is_none()
            && let Some(exit) = peek_exit(&mut self.child)?
        {
            let drained = self.output.lock().map_or(true, |o| o.open_pipes == 0);
            let seen = *self.exit_seen.get_or_insert_with(std::time::Instant::now);
            if drained || seen.elapsed() >= DRAIN_GRACE {
                self.exit = Some(exit);
            }
        }
        Ok(self.exit.clone())
    }

    fn running(&mut self) -> bool {
        matches!(self.exit(), Ok(None))
    }
}

fn describe_exit(code: Option<i32>) -> String {
    format!("exited with {}", code.map_or("a signal".into(), |c| c.to_string()))
}

/// Whether the shell exited, without reaping it (`waitid` with `WNOWAIT`).
#[cfg(unix)]
fn peek_exit(child: &mut Child) -> Result<Option<String>, String> {
    use rustix::process::{Pid, WaitId, WaitIdOptions, waitid};
    let options = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
    match waitid(WaitId::Pid(Pid::from_child(child)), options) {
        Ok(None) => Ok(None),
        Ok(Some(s)) => Ok(Some(describe_exit(s.exit_status()))),
        Err(e) => Err(e.to_string()),
    }
}

/// Windows keeps a process id reserved while its handle is open, so reaping
/// is harmless there.
#[cfg(not(unix))]
fn peek_exit(child: &mut Child) -> Result<Option<String>, String> {
    child.try_wait().map(|s| s.map(|s| describe_exit(s.code()))).map_err(|e| e.to_string())
}

/// Stop and forget the oldest finished commands while there are too many.
fn prune(reg: &mut BTreeMap<u32, Process>) {
    while reg.len() >= MAX_ENTRIES {
        let Some(id) = reg.iter_mut().find_map(|(id, p)| (!p.running()).then_some(*id)) else { return };
        if let Some(mut p) = reg.remove(&id) {
            stop_all(&mut [&mut p]);
        }
    }
}

/// The newest output of a process. Trimmed by the reader threads as output
/// arrives (review fix), so a chatty watcher can't grow it without limit.
#[derive(Default)]
pub(crate) struct Buffer {
    data: Vec<u8>,
    /// Bytes dropped from the front so far.
    dropped: usize,
    /// Pipes of a background command whose reader has not reached end of file.
    open_pipes: usize,
}

/// How long an exited command's output may still be copied before its exit is
/// reported anyway (a background child can keep the pipe open forever).
const DRAIN_GRACE: std::time::Duration = std::time::Duration::from_millis(500);

impl Buffer {
    /// One of the command's pipes reached end of file.
    pub(crate) fn pipe_closed(&mut self) {
        self.open_pipes = self.open_pipes.saturating_sub(1);
    }

    /// Add what one pipe read. A character cut off at its end waits in that
    /// pipe's `carry` for its next read, so the stdout and stderr chunks
    /// that share this buffer never split a character (SPEC-0002 AC119).
    pub(crate) fn push_from(&mut self, carry: &mut Vec<u8>, bytes: &[u8]) {
        carry.extend_from_slice(bytes);
        let whole = crate::util::utf8_complete_prefix(carry);
        self.push(&carry[..whole]);
        carry.drain(..whole);
    }

    /// One pipe reached end of file: what it held back goes in as it is.
    pub(crate) fn close_pipe(&mut self, carry: &mut Vec<u8>) {
        self.push(carry);
        carry.clear();
        self.pipe_closed();
    }

    #[cfg(test)]
    pub(crate) fn text(&self) -> String {
        String::from_utf8_lossy(&self.data).into_owned()
    }

    pub(crate) fn push(&mut self, bytes: &[u8]) {
        self.data.extend_from_slice(bytes);
        // Trim in chunks, so the copy happens once per quarter-buffer of output.
        if self.data.len() > MAX_BUFFER + MAX_BUFFER / 4 {
            let drop = self.data.len() - MAX_BUFFER;
            self.data.drain(..drop);
            self.dropped += drop;
        }
    }
}

fn registry() -> &'static Mutex<BTreeMap<u32, Process>> {
    static R: OnceLock<Mutex<BTreeMap<u32, Process>>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(BTreeMap::new()))
}

static NEXT_ID: AtomicU32 = AtomicU32::new(1);

/// Register a spawned child whose stdout/stderr are piped; returns its id.
/// `placeholders` (from the OS sandbox) are kept until the process is stopped and forgotten.
/// With `mask`, each pipe's output goes through a stream masker before it is
/// kept, so a known secret split across reads, or across two `bash_output`
/// looks, leaves no fragment (ADR 0021, SPEC-0003 AC180).
pub fn start(
    mut child: Child,
    command: &str,
    placeholders: Option<crate::sandbox::Placeholders>,
    mask: Option<&dyn oxgraft_seams::SecretMask>,
) -> Result<u32, String> {
    let mut reg = registry().lock().map_err(|_| "background registry poisoned")?;
    prune(&mut reg);
    let running = reg.values_mut().map(Process::running).filter(|r| *r).count();
    if running >= MAX_PROCESSES {
        let _ = child.kill();
        let _ = child.wait();
        return Err(format!("at most {MAX_PROCESSES} background processes; stop one with bash_output kill"));
    }
    let output = Arc::new(Mutex::new(Buffer::default()));
    let pipes: Vec<Box<dyn Read + Send>> = [
        child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>),
        child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>),
    ]
    .into_iter()
    .flatten()
    .collect();
    if let Ok(mut o) = output.lock() {
        o.open_pipes = pipes.len();
    }
    for mut pipe in pipes {
        let out = output.clone();
        let mut masker = mask.map(|m| m.stream());
        std::thread::spawn(move || {
            let mut buf = [0u8; 8192];
            let mut carry = Vec::new();
            // Bytes of a character cut off at the end of a read, before masking.
            let mut undecoded = Vec::new();
            while let Ok(n) = pipe.read(&mut buf) {
                if n == 0 {
                    break;
                }
                let masked;
                let bytes = match masker.as_mut() {
                    Some(m) => {
                        undecoded.extend_from_slice(&buf[..n]);
                        let whole = crate::util::utf8_complete_prefix(&undecoded);
                        masked = m.push(&String::from_utf8_lossy(&undecoded[..whole]));
                        undecoded.drain(..whole);
                        masked.as_bytes()
                    }
                    None => &buf[..n],
                };
                if let Ok(mut o) = out.lock() {
                    o.push_from(&mut carry, bytes);
                }
            }
            if let Ok(mut o) = out.lock() {
                if let Some(m) = masker.as_mut() {
                    let mut rest = m.push(&String::from_utf8_lossy(&undecoded));
                    rest.push_str(&m.finish());
                    o.push_from(&mut carry, rest.as_bytes());
                }
                o.close_pipe(&mut carry);
            }
        });
    }
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    reg.insert(
        id,
        Process {
            child,
            output,
            shown: 0,
            command: command.to_string(),
            exit: None,
            reaped: false,
            notified: false,
            exit_seen: None,
            _placeholders: placeholders,
            kept: Vec::new(),
        },
    );
    Ok(id)
}

/// Take over a foreground command still running at its timeout (GRAFT-0141,
/// after OpenCode's timed-out shell commands that keep running). Its pipes are
/// already being read: the caller forwards further output into the returned
/// buffer. On Unix the child must lead its own process group. Gives the child
/// back when the registry is full.
/// The sandbox's `placeholders` move with it on success (they must outlive the process).
pub(crate) fn adopt(
    child: Child,
    command: &str,
    placeholders: &mut Option<crate::sandbox::Placeholders>,
    open_pipes: usize,
) -> Result<(u32, Arc<Mutex<Buffer>>), Child> {
    let Ok(mut reg) = registry().lock() else { return Err(child) };
    prune(&mut reg);
    if reg.values_mut().map(Process::running).filter(|r| *r).count() >= MAX_PROCESSES {
        return Err(child);
    }
    // The caller's readers call `pipe_closed` at end of file (review fix 273).
    let output = Arc::new(Mutex::new(Buffer { open_pipes, ..Buffer::default() }));
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let process = Process {
        child,
        output: output.clone(),
        shown: 0,
        command: command.to_string(),
        exit: None,
        reaped: false,
        notified: false,
        exit_seen: None,
        _placeholders: placeholders.take(),
        kept: Vec::new(),
    };
    reg.insert(id, process);
    Ok((id, output))
}

/// Add `text` to the output of background command `id`, as if it printed it.
pub(crate) fn note(id: u32, text: &str) {
    if let Ok(reg) = registry().lock()
        && let Some(p) = reg.get(&id)
        && let Ok(mut o) = p.output.lock()
    {
        o.push(text.as_bytes());
    }
}

/// Keep `value` until background command `id` is forgotten.
pub(crate) fn keep(id: u32, value: Box<dyn std::any::Any + Send>) {
    if let Ok(mut reg) = registry().lock()
        && let Some(p) = reg.get_mut(&id)
    {
        p.kept.push(value);
    }
}

/// Process groups of foreground commands now running (GRAFT-0141: they lead
/// their own group so they can move to the background), stopped by `kill_all`
/// on SIGTERM, SIGHUP and a second Ctrl-C.
fn foreground() -> &'static Mutex<Vec<u32>> {
    static F: OnceLock<Mutex<Vec<u32>>> = OnceLock::new();
    F.get_or_init(|| Mutex::new(Vec::new()))
}

pub(crate) fn track_foreground(pid: u32, running: bool) {
    let mut f = foreground().lock().unwrap_or_else(|e| e.into_inner());
    f.retain(|p| *p != pid);
    if running {
        f.push(pid);
    }
}

/// Send `signal` to the process group led by `child` (Unix). The group is
/// signalled even when the shell itself has exited, since commands like
/// `server &` leave the real work running in the group.
#[cfg(unix)]
fn signal_group(child: &Child, signal: &str) {
    signal_pgid(child.id(), signal);
}

#[cfg(unix)]
pub(crate) fn signal_pgid(pgid: u32, signal: &str) {
    let _ = std::process::Command::new(kill_program())
        .args(["-s", signal, "--", &format!("-{pgid}")])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

/// The `kill` program at a fixed system path, so a `kill` earlier on `PATH`
/// can't stand in for it (review fix 363); on `PATH` only where neither
/// exists (NixOS). Checks and hooks find it the same way.
#[cfg(unix)]
fn kill_program() -> &'static str {
    ["/bin/kill", "/usr/bin/kill"].into_iter().find(|p| std::path::Path::new(p).is_file()).unwrap_or("kill")
}

/// `%SystemRoot%\System32\taskkill.exe`, else `taskkill` on `PATH` (review
/// fix 363).
#[cfg(windows)]
pub(crate) fn taskkill_program() -> std::path::PathBuf {
    std::env::var_os("SystemRoot")
        .map(|root| std::path::Path::new(&root).join("System32").join("taskkill.exe"))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| "taskkill".into())
}

/// Stop background processes and everything they started (review fix): on Unix
/// the process group gets TERM, then KILL after a short grace period; on Windows
/// the process tree is ended with `taskkill /T` while the shell still runs.
/// Shells are reaped only after their group was signalled, and a reaped one's
/// group is never signalled (its pid may belong to something else by then).
fn stop_all(procs: &mut [&mut Process]) {
    let mut live: Vec<&mut Process> = procs.iter_mut().filter(|p| !p.reaped).map(|p| &mut **p).collect();
    #[cfg(unix)]
    {
        for p in live.iter() {
            signal_group(&p.child, "TERM");
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(500);
        while std::time::Instant::now() < deadline && live.iter_mut().any(|p| p.running()) {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        for p in live.iter() {
            signal_group(&p.child, "KILL");
        }
    }
    #[cfg(windows)]
    for p in live.iter_mut() {
        if p.running() {
            let _ = std::process::Command::new(taskkill_program())
                .args(["/T", "/F", "/PID", &p.child.id().to_string()])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        }
    }
    for p in live.iter_mut() {
        let _ = p.child.kill();
        if let Ok(status) = p.child.wait() {
            p.exit.get_or_insert_with(|| describe_exit(status.code()));
        }
        p.reaped = true;
    }
}

/// One line per background command that exited since the model last heard
/// about it (GRAFT-0142, after Crush's notice when a background job finishes):
/// "[background K exited with code C; last lines: …]". Each command once; one
/// whose exit `bash_output` already showed is skipped.
pub fn exit_notices() -> Vec<String> {
    let Ok(mut reg) = registry().lock() else { return Vec::new() };
    let mut notes = Vec::new();
    for (id, p) in reg.iter_mut() {
        if p.notified {
            continue;
        }
        let Ok(Some(exit)) = p.exit() else { continue };
        p.notified = true;
        let tail = match p.output.lock() {
            Ok(out) => last_lines(&String::from_utf8_lossy(&out.data), 3, 300),
            Err(_) => String::new(),
        };
        let exit = match exit.strip_prefix("exited with ") {
            Some(code) if code.parse::<i32>().is_ok() => format!("exited with code {code}"),
            _ => exit,
        };
        let tail = if tail.is_empty() { "no output".to_string() } else { format!("last lines: {tail}") };
        notes.push(format!("[background {id} {exit}; {tail}]"));
    }
    notes
}

/// The last `n` non-empty lines, joined with " ⏎ ", at most `max` characters
/// (the end is kept).
fn last_lines(text: &str, n: usize, max: usize) -> String {
    let lines: Vec<&str> = text.lines().map(str::trim_end).filter(|l| !l.trim().is_empty()).collect();
    let joined = lines[lines.len().saturating_sub(n)..].join(" ⏎ ");
    let count = joined.chars().count();
    if count <= max { joined } else { format!("…{}", joined.chars().skip(count - max).collect::<String>()) }
}

/// Stop every background process (called when a run or chat ends, and on exit).
pub fn kill_all() {
    // A poisoned lock still holds the children; stop them anyway.
    let mut reg = registry().lock().unwrap_or_else(|e| e.into_inner());
    let mut procs: Vec<&mut Process> = reg.values_mut().collect();
    stop_all(&mut procs);
    reg.clear();
    drop(reg);
    let groups = std::mem::take(&mut *foreground().lock().unwrap_or_else(|e| e.into_inner()));
    #[cfg(unix)]
    for pgid in groups {
        signal_pgid(pgid, "KILL");
    }
    #[cfg(not(unix))]
    drop(groups);
    stop_leftovers_now();
}

// ------------------------------------------------- leftovers (GRAFT-0211)

/// GRAFT-0211 (trial, SPEC-0002 AC125-AC130): keep track of what a
/// foreground command left running in its process group (`server &`,
/// `nohup … &`, `disown`), and stop it when the session ends. Off by
/// default; the binary turns it on for `chat` from `stop_leftovers`.
static STOP_LEFTOVERS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(test)]
thread_local! {
    /// Tests turn the trial on for their own thread only.
    pub(crate) static TEST_STOP_LEFTOVERS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Turn leftover tracking (GRAFT-0211) on or off for later foreground commands.
pub fn set_stop_leftovers(on: bool) {
    STOP_LEFTOVERS.store(on, Ordering::SeqCst);
}

/// Whether foreground commands' leftovers are tracked now.
pub(crate) fn tracking_leftovers() -> bool {
    #[cfg(test)]
    if TEST_STOP_LEFTOVERS.with(std::cell::Cell::get) {
        return true;
    }
    STOP_LEFTOVERS.load(Ordering::SeqCst)
}

/// A foreground command whose process group still had members when its
/// shell exited. The shell is kept unreaped (a zombie) until the group is
/// stopped: its pid is the group id, so no other process or group can get
/// that id meanwhile, and signalling the group can only reach what the
/// command started (SPEC-0002 AC128).
#[cfg(unix)]
struct Leftover {
    child: Child,
    pgid: u32,
}

#[cfg(unix)]
fn leftovers() -> &'static Mutex<Vec<Leftover>> {
    static L: OnceLock<Mutex<Vec<Leftover>>> = OnceLock::new();
    L.get_or_init(|| Mutex::new(Vec::new()))
}

/// Wait up to `slice` for `child` to exit without reaping it (`waitid` with
/// `WNOWAIT`), so its pid stays taken; the exit status, once it has exited.
#[cfg(unix)]
pub(crate) fn wait_unreaped(
    child: &mut Child,
    slice: std::time::Duration,
) -> std::io::Result<Option<std::process::ExitStatus>> {
    use rustix::process::{Pid, WaitId, WaitIdOptions, waitid};
    use std::os::unix::process::ExitStatusExt as _;
    let options = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
    let deadline = std::time::Instant::now() + slice;
    loop {
        if let Some(s) = waitid(WaitId::Pid(Pid::from_child(child)), options)? {
            // The raw wait status std understands: the code in the second
            // byte, or the signal (with 0x80 for a core dump).
            let raw = match (s.exit_status(), s.terminating_signal()) {
                (Some(code), _) => (code & 0xff) << 8,
                (None, Some(sig)) => (sig & 0x7f) | if s.dumped() { 0x80 } else { 0 },
                (None, None) => 0,
            };
            return Ok(Some(std::process::ExitStatus::from_raw(raw)));
        }
        if std::time::Instant::now() >= deadline {
            return Ok(None);
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// The live (not zombie) processes in process group `pgid`, or `None` when
/// that can't be told: Linux reads `/proc`, other Unix systems ask `ps`.
#[cfg(unix)]
pub(crate) fn group_members(pgid: u32) -> Option<Vec<u32>> {
    let mut found = Vec::new();
    if cfg!(target_os = "linux") {
        for entry in std::fs::read_dir("/proc").ok()?.flatten() {
            let Some(pid) = entry.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
            // Gone since the listing: not a member.
            let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) else { continue };
            // `pid (comm) state ppid pgrp …`; the name may hold spaces and parentheses.
            let Some((_, rest)) = stat.rsplit_once(')') else { continue };
            let fields: Vec<&str> = rest.split_whitespace().collect();
            if fields.get(2).and_then(|g| g.parse::<u32>().ok()) == Some(pgid) && fields.first() != Some(&"Z") {
                found.push(pid);
            }
        }
        return Some(found);
    }
    let ps = ["/bin/ps", "/usr/bin/ps"].into_iter().find(|p| std::path::Path::new(p).is_file())?;
    let out = std::process::Command::new(ps)
        .args(["-A", "-o", "pid=", "-o", "pgid=", "-o", "stat="])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        if let [pid, group, stat, ..] = f.as_slice()
            && group.parse::<u32>().ok() == Some(pgid)
            && !stat.starts_with('Z')
            && let Ok(pid) = pid.parse::<u32>()
        {
            found.push(pid);
        }
    }
    Some(found)
}

/// After a foreground command's shell exited (unreaped, [`wait_unreaped`]):
/// if its process group still has members, keep the shell unreaped and the
/// group to stop at session end, and return the members (SPEC-0002 AC125,
/// AC127); otherwise reap the shell. When membership can't be told, the
/// group is kept without a note: stopping it later is still safe.
#[cfg(unix)]
pub(crate) fn keep_leftovers(mut child: Child) -> Vec<u32> {
    let pgid = child.id();
    let members = group_members(pgid);
    if members.as_ref().is_some_and(Vec::is_empty) {
        let _ = child.wait();
        return Vec::new();
    }
    let mut kept = leftovers().lock().unwrap_or_else(|e| e.into_inner());
    // Groups that have emptied since: reap their shells, so zombies don't pile up.
    kept.retain_mut(|l| {
        if group_members(l.pgid).is_some_and(|m| m.is_empty()) {
            let _ = l.child.wait();
            return false;
        }
        true
    });
    kept.push(Leftover { child, pgid });
    members.unwrap_or_default()
}

/// The line a foreground command's result gets when it left `members`
/// running (SPEC-0002 AC127).
pub(crate) fn leftover_note(members: &[u32]) -> String {
    const SHOWN: usize = 10;
    let mut pids: Vec<String> = members.iter().take(SHOWN).map(u32::to_string).collect();
    if members.len() > SHOWN {
        pids.push("…".into());
    }
    format!(
        "[left running in its process group: {} process{} (pid {}); {} kept between turns and stopped when the \
         session ends; stop {} sooner with `kill` if no longer needed]\n",
        members.len(),
        if members.len() == 1 { "" } else { "es" },
        pids.join(", "),
        if members.len() == 1 { "it is" } else { "they are" },
        if members.len() == 1 { "it" } else { "them" },
    )
}

/// Stop every kept group (SPEC-0002 AC126): TERM, then KILL after a short
/// grace period (at once when the groups are empty), then reap the shells.
/// Nothing kept (the trial off, or nothing left): returns at once.
pub fn stop_leftovers_now() {
    #[cfg(unix)]
    {
        let mut kept = std::mem::take(&mut *leftovers().lock().unwrap_or_else(|e| e.into_inner()));
        if kept.is_empty() {
            return;
        }
        for l in &kept {
            signal_pgid(l.pgid, "TERM");
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(500);
        while std::time::Instant::now() < deadline
            && kept.iter().any(|l| group_members(l.pgid).is_none_or(|m| !m.is_empty()))
        {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        for l in &mut kept {
            signal_pgid(l.pgid, "KILL");
            let _ = l.child.wait();
        }
    }
}

/// Stops stdio MCP servers (gracefully, [`crate::mcp::stop_servers`]) and
/// every background process when dropped, so early returns and panics
/// in a run or chat don't leave them running.
#[derive(Debug)]
pub struct StopOnDrop;

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        // Stdio MCP servers first, gracefully and in parallel (GRAFT-0218):
        // `kill_all` would send their groups `SIGKILL` at once.
        crate::mcp::stop_servers();
        kill_all();
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct BashOutput;

impl Tool for BashOutput {
    fn notices(&self) -> Vec<String> {
        exit_notices()
    }

    fn spec(&self, _: &dyn EditFormat) -> ToolSpec {
        ToolSpec {
            name: "bash_output".into(),
            description: "Read new output from a background command started with `bash` and `background: true`, \
                or stop it with `kill: true`. Without `id`, lists background commands."
                .into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "id": {"type": "integer", "description": "Background command id"},
                    "kill": {"type": "boolean", "description": "Stop the command"},
                    "filter": {"type": "string", "description": "Regex: return only new lines that match (the rest are still marked read)"}
                },
                "required": []
            }),
        }
    }

    fn action(&self, input: &Value) -> Action {
        Action { tool: "bash_output".into(), resource: input.get("id").map(Value::to_string).unwrap_or_default() }
    }

    fn run(&self, input: &Value, ctx: &ToolContext<'_>) -> ToolOutput {
        // GRAFT-0109 (after Claude Code's BashOutput `filter`): only matching lines.
        let filter = match input.get("filter").and_then(Value::as_str).filter(|f| !f.is_empty()) {
            None => None,
            Some(f) => match regex::RegexBuilder::new(f).size_limit(1 << 20).build() {
                Ok(re) => Some(re),
                Err(e) => return ToolOutput::error(format!("invalid filter regex: {e}")),
            },
        };
        let Ok(mut reg) = registry().lock() else { return ToolOutput::error("background registry poisoned") };
        let Some(id) = input.get("id").and_then(Value::as_u64) else {
            if reg.is_empty() {
                return ToolOutput::ok("no background commands");
            }
            let lines: Vec<String> = reg
                .iter_mut()
                .map(|(id, p)| {
                    let state = status(p);
                    p.notified |= p.exit.is_some();
                    format!("{id}: {} ({state})", p.command)
                })
                .collect();
            return ToolOutput::ok(lines.join("\n"));
        };
        let Some(p) = reg.get_mut(&(id as u32)) else {
            return ToolOutput::error(format!("no background command {id}"));
        };
        if input.get("kill").and_then(Value::as_bool).unwrap_or(false) {
            stop_all(&mut [p]);
        }
        let state = status(p);
        // The model sees the exit here; no separate notice (GRAFT-0142).
        p.notified |= p.exit.is_some();
        let (skipped, new) = {
            let Ok(out) = p.output.lock() else { return ToolOutput::error("output buffer poisoned") };
            unread(&out, &mut p.shown, p.exit.is_some())
        };
        let new = match &filter {
            Some(re) => {
                let total = new.lines().count();
                let kept: Vec<&str> = new.lines().filter(|l| re.is_match(l)).collect();
                if kept.is_empty() && total > 0 {
                    format!("(none of {total} new lines matched)")
                } else {
                    kept.join("\n")
                }
            }
            None => new,
        };
        let mut body = if new.trim().is_empty() { "(no new output)".to_string() } else { new };
        // After filtering, so a filter can't hide it (review fix).
        if skipped > 0 {
            body = format!("[… {skipped} earlier bytes dropped]\n{body}");
        }
        ToolOutput::ok(crate::util::cap_output(ctx, "bash_output", &format!("[{id}: {state}]\n{body}")))
    }
}

/// The output not shown yet, and how many bytes of it were dropped before it
/// could be. Advances `shown` past what is returned.
///
/// A UTF-8 character cut off at the end (at most 3 bytes) is held back until
/// the next look, when the rest has arrived, or until the command `ended`,
/// when it is decoded as it is; the rest of a character whose start was
/// dropped is skipped (counted as dropped). So a character split between two
/// reads never comes back as U+FFFD (SPEC-0002 AC119).
fn unread(out: &Buffer, shown: &mut usize, ended: bool) -> (usize, String) {
    let mut skipped = out.dropped.saturating_sub(*shown);
    let mut start = shown.saturating_sub(out.dropped).min(out.data.len());
    if skipped > 0 {
        let cut = crate::util::utf8_cut_lead(&out.data[start..]);
        start += cut;
        skipped += cut;
    }
    let rest = &out.data[start..];
    let end = if ended { rest.len() } else { crate::util::utf8_complete_prefix(rest) };
    *shown = out.dropped + start + end;
    (skipped, String::from_utf8_lossy(&rest[..end]).into_owned())
}

fn status(p: &mut Process) -> String {
    match p.exit() {
        Ok(None) => "running".into(),
        Ok(Some(s)) => s,
        Err(e) => format!("unknown ({e})"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Fixture;

    // GRAFT-0104
    #[test]
    fn background_commands_run_report_and_stop() {
        if !matches!(crate::shell_kind(), crate::ShellKind::Posix(_)) {
            return;
        }
        let f = Fixture::new("background");
        let out = f.run(&crate::Bash, json!({"command": "echo started; sleep 30", "background": true}));
        assert!(!out.is_error && out.content.contains("started background command"), "{}", out.content);
        let id: u64 = out.content.split_whitespace().nth(3).unwrap().trim_end_matches(';').parse().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(500));
        let first = f.run(&BashOutput, json!({"id": id}));
        assert!(first.content.contains("running") && first.content.contains("started"), "{}", first.content);
        let again = f.run(&BashOutput, json!({"id": id}));
        assert!(again.content.contains("(no new output)"), "{}", again.content);
        let stopped = f.run(&BashOutput, json!({"id": id, "kill": true}));
        assert!(stopped.content.contains("exited"), "{}", stopped.content);
        assert!(f.run(&BashOutput, json!({"id": 999_999})).is_error);
        assert!(f.run(&BashOutput, json!({})).content.contains("echo started"));
    }

    // SPEC-0003 AC180 (ADR 0021): a background command that prints a key in
    // two writes shows no fragment of it in the look between them, and the
    // placeholder in the look after; plain output before it shows at once.
    #[test]
    fn a_secret_split_across_bash_output_looks_leaves_no_fragment() {
        if !matches!(crate::shell_kind(), crate::ShellKind::Posix(_)) {
            return;
        }
        const KEY: &str = "QZk-ant-0123456789abcdefghijklmnopqrstuvwx";
        let f = Fixture::new("background-mask");
        let (a, b) = KEY.split_at(20);
        let cmd = format!("echo ready; printf 'key: {a}'; sleep 1; printf '{b} done\\n'; sleep 30");
        let out = f.run_masked(&crate::Bash, json!({"command": cmd, "background": true}), KEY, 2_000);
        let id: u64 = out.content.split_whitespace().nth(3).unwrap().trim_end_matches(';').parse().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(400));
        let first = f.run(&BashOutput, json!({"id": id}));
        assert!(first.content.contains("ready\nkey: ") && !first.content.contains(&a[..2]), "{}", first.content);
        std::thread::sleep(std::time::Duration::from_millis(1_200));
        let second = f.run(&BashOutput, json!({"id": id, "kill": true}));
        assert!(second.content.contains("<secret-hidden> done"), "{}", second.content);
        for n in 1..=KEY.len() {
            assert!(!second.content.contains(&KEY[..n]), "{n} characters leaked: {}", second.content);
        }
    }

    // SPEC-0002 AC119: a character split across two polls arrives whole in the
    // second one; an incomplete one is flushed (lossily) once the command ended.
    #[test]
    fn a_character_split_across_polls_is_not_replaced() {
        let mut out = Buffer::default();
        let mut shown = 0;
        let text = "naïve → 日本 🎉";
        let bytes = text.as_bytes();
        // Cut inside "→" (3 bytes) and inside "🎉" (4 bytes).
        let arrow = text.find('→').unwrap() + 1;
        let party = text.find('🎉').unwrap() + 2;
        let mut got = String::new();
        for part in [&bytes[..arrow], &bytes[arrow..party], &bytes[party..]] {
            out.push(part);
            let (skipped, new) = unread(&out, &mut shown, false);
            assert_eq!(skipped, 0);
            assert!(!new.contains('\u{FFFD}'), "{new:?}");
            got.push_str(&new);
        }
        assert_eq!(got, text);
        assert_eq!(unread(&out, &mut shown, false).1, "");
        // An incomplete sequence is held while the command runs, then flushed.
        out.push(&[b'x', 0xE2, 0x86]);
        assert_eq!(unread(&out, &mut shown, false).1, "x");
        assert_eq!(unread(&out, &mut shown, false).1, "");
        assert_eq!(unread(&out, &mut shown, true).1, "\u{FFFD}");
        assert_eq!(unread(&out, &mut shown, true).1, "");
        // Invalid bytes that can't start a longer character are not held.
        out.push(&[b'y', 0xFF]);
        assert_eq!(unread(&out, &mut shown, false).1, "y\u{FFFD}");
    }

    // SPEC-0002 AC119: stdout and stderr share the buffer; a character one of
    // them split between two reads is not broken up by the other's output.
    #[test]
    fn interleaved_pipes_do_not_split_characters() {
        let mut out = Buffer { open_pipes: 2, ..Buffer::default() };
        let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
        let euro = "€".as_bytes();
        out.push_from(&mut stdout, &[b'a', euro[0]]);
        out.push_from(&mut stderr, b"E\n");
        out.push_from(&mut stdout, &euro[1..]);
        assert_eq!(out.text(), "aE\n€");
        // What a pipe still holds when it ends goes in as it is.
        out.push_from(&mut stderr, &euro[..2]);
        out.close_pipe(&mut stderr);
        assert_eq!((out.text().as_str(), out.open_pipes), ("aE\n€\u{FFFD}", 1));
        assert!(stderr.is_empty());
    }

    // SPEC-0002 AC119: output trimmed in the middle of a character does not
    // start the next poll with U+FFFD.
    #[test]
    fn output_dropped_mid_character_starts_at_a_whole_one() {
        let mut out = Buffer::default();
        let mut shown = 0;
        // '→' is 3 bytes and the kept size is not a multiple of 3, so the
        // trim cuts a character.
        out.push("→".repeat(MAX_BUFFER / 2).as_bytes());
        out.push(b"!");
        assert!(out.dropped > 0 && out.data[0] & 0xC0 == 0x80);
        let (skipped, new) = unread(&out, &mut shown, false);
        assert!(skipped > 0);
        assert!(new.starts_with('→') && new.ends_with("→!") && !new.contains('\u{FFFD}'));
    }

    // GRAFT-0109
    #[test]
    fn output_can_be_filtered() {
        if !matches!(crate::shell_kind(), crate::ShellKind::Posix(_)) {
            return;
        }
        let f = Fixture::new("background-filter");
        let out = f.run(
            &crate::Bash,
            json!({"command": "echo ok one; echo ERROR two; echo ok three; sleep 30", "background": true}),
        );
        let id: u64 = out.content.split_whitespace().nth(3).unwrap().trim_end_matches(';').parse().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(500));
        let got = f.run(&BashOutput, json!({"id": id, "filter": "ERROR"}));
        assert!(got.content.contains("ERROR two") && !got.content.contains("ok one"), "{}", got.content);
        assert!(f.run(&BashOutput, json!({"id": id, "filter": "("})).is_error);
        f.run(&BashOutput, json!({"id": id, "kill": true}));
    }

    // Review fix: a filter keeps the "earlier bytes dropped" marker.
    #[test]
    fn filtered_output_still_reports_dropped_bytes() {
        if !matches!(crate::shell_kind(), crate::ShellKind::Posix(_)) {
            return;
        }
        let f = Fixture::new("background-filter-dropped");
        let cmd = "head -c 1400000 /dev/zero | tr '\\0' x; echo; echo ERROR end; sleep 30";
        let id: u64 = f
            .run(&crate::Bash, json!({"command": cmd, "background": true}))
            .content
            .split_whitespace()
            .nth(3)
            .unwrap()
            .trim_end_matches(';')
            .parse()
            .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut seen = false;
        while !seen && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(50));
            let r = registry().lock().unwrap();
            let o = r.get(&(id as u32)).unwrap().output.lock().unwrap();
            seen = o.data.ends_with(b"ERROR end\n");
        }
        let got = f.run(&BashOutput, json!({"id": id, "filter": "ERROR"}));
        assert!(got.content.contains("earlier bytes dropped]") && got.content.contains("ERROR end"), "{}", got.content);
        f.run(&BashOutput, json!({"id": id, "kill": true}));
    }

    // GRAFT-0142: an exited background command is reported once, with its
    // last lines; one whose exit bash_output showed is not.
    #[test]
    fn exits_are_noticed_once() {
        if !matches!(crate::shell_kind(), crate::ShellKind::Posix(_)) {
            return;
        }
        let f = Fixture::new("background-notice");
        let start = |cmd: &str| -> u64 {
            let out = f.run(&crate::Bash, json!({"command": cmd, "background": true}));
            out.content.split_whitespace().nth(3).unwrap().trim_end_matches(';').parse().unwrap()
        };
        let noisy = start("echo one; echo two; echo three; echo four; exit 3");
        let shown = start("exit 0");
        let running = start("sleep 30");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let exited =
            |list: &str, id: u64| list.lines().any(|l| l.starts_with(&format!("{id}: ")) && l.contains("(exited"));
        while !{
            let list = f.run(&BashOutput, json!({})).content;
            exited(&list, noisy) && exited(&list, shown)
        } {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        // Listing showed both exits; reset one to check the notice itself.
        registry().lock().unwrap().get_mut(&(noisy as u32)).unwrap().notified = false;
        let notes = BashOutput.notices();
        let mine: Vec<&String> = notes.iter().filter(|n| n.starts_with(&format!("[background {noisy} "))).collect();
        assert_eq!(
            mine,
            vec![&format!("[background {noisy} exited with code 3; last lines: two ⏎ three ⏎ four]")],
            "{notes:?}"
        );
        assert!(!notes.iter().any(|n| n.starts_with(&format!("[background {shown} "))), "{notes:?}");
        assert!(!notes.iter().any(|n| n.starts_with(&format!("[background {running} "))), "{notes:?}");
        assert!(!BashOutput.notices().iter().any(|n| n.starts_with(&format!("[background {noisy} "))));
        assert_eq!(last_lines("a\n\nb\n", 3, 300), "a ⏎ b");
        assert_eq!(last_lines("abcdef", 3, 3), "…def");
        f.run(&BashOutput, json!({"id": running, "kill": true}));
    }

    // Review fix: output is capped as it arrives, and dropped bytes are reported.
    #[test]
    fn buffer_is_capped_as_output_arrives() {
        let mut b = Buffer::default();
        for _ in 0..300 {
            b.push(&[b'x'; 8192]);
        }
        assert!(b.data.len() <= MAX_BUFFER + MAX_BUFFER / 4, "{}", b.data.len());
        assert_eq!(b.dropped + b.data.len(), 300 * 8192);
    }

    #[cfg(unix)]
    fn bg_id(out: &ToolOutput) -> u64 {
        out.content.split_whitespace().nth(3).unwrap().trim_end_matches(';').parse().unwrap()
    }

    /// The process exists, possibly as a zombie.
    #[cfg(unix)]
    fn exists(pid: &str) -> bool {
        std::process::Command::new("kill").args(["-0", pid]).status().unwrap().success()
    }

    /// Whether a process is gone. A zombie counts as gone: an orphan stays one
    /// where pid 1 doesn't reap (as in some containers).
    #[cfg(unix)]
    fn process_gone(pid: &str) -> bool {
        if cfg!(target_os = "linux") {
            // The state follows the parenthesised command name in /proc/<pid>/stat.
            return match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
                Err(_) => true,
                Ok(stat) => stat.rsplit_once(')').is_none_or(|(_, rest)| rest.trim_start().starts_with('Z')),
            };
        }
        let out = std::process::Command::new("ps").args(["-o", "stat=", "-p", pid]).output().unwrap();
        let stat = String::from_utf8_lossy(&out.stdout);
        stat.trim().is_empty() || stat.trim_start().starts_with('Z')
    }

    // Review fix: a finished shell stays unreaped (a zombie) until its group has
    // been signalled, so its pid, the group id, can't be reused by an unrelated
    // process group that would then be killed.
    #[cfg(unix)]
    #[test]
    fn finished_shells_are_not_reaped_before_their_group_is_stopped() {
        let f = Fixture::new("background-reap");
        let id = bg_id(&f.run(&crate::Bash, json!({"command": "exit 3", "background": true})));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let got = f.run(&BashOutput, json!({"id": id}));
            if got.content.contains("exited with 3") {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "{}", got.content);
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(f.run(&BashOutput, json!({})).content.contains("exit 3 (exited with 3)"));
        let pid = registry().lock().unwrap().get(&(id as u32)).unwrap().child.id().to_string();
        assert!(exists(&pid), "the shell {pid} was reaped before its group was stopped");
        let stopped = f.run(&BashOutput, json!({"id": id, "kill": true}));
        assert!(stopped.content.contains("exited with 3"), "{}", stopped.content);
        assert!(!exists(&pid));
        assert!(registry().lock().unwrap().get(&(id as u32)).unwrap().reaped);
    }

    // Review fix: finished commands don't pile up; the oldest finished ones are
    // stopped and forgotten, running ones are kept.
    // GRAFT-0142 fix: an exit is reported only after the output is copied (or
    // after the grace period), so the exit notice can't miss the last lines.
    #[cfg(unix)]
    #[test]
    fn exit_waits_for_the_output_to_drain() {
        let child = std::process::Command::new("sh").args(["-c", "exit 3"]).spawn().unwrap();
        let output: Arc<Mutex<Buffer>> = Arc::default();
        output.lock().unwrap().open_pipes = 1;
        let mut p = Process {
            child,
            output: output.clone(),
            shown: 0,
            command: "exit 3".into(),
            exit: None,
            reaped: false,
            notified: false,
            exit_seen: None,
            _placeholders: None,
            kept: Vec::new(),
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while p.exit_seen.is_none() {
            assert_eq!(p.exit().unwrap(), None, "reported before the pipe drained");
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        output.lock().unwrap().open_pipes = 0;
        assert_eq!(p.exit().unwrap().as_deref(), Some("exited with 3"));
        // A pipe that never closes delays the exit by the grace period only.
        let child = std::process::Command::new("sh").args(["-c", "exit 4"]).spawn().unwrap();
        let stuck: Arc<Mutex<Buffer>> = Arc::default();
        stuck.lock().unwrap().open_pipes = 1;
        let mut q = Process { child, output: stuck, exit: None, exit_seen: None, ..p };
        let start = std::time::Instant::now();
        while q.exit().unwrap().is_none() {
            assert!(start.elapsed() < DRAIN_GRACE + std::time::Duration::from_secs(5));
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(q.exit.as_deref(), Some("exited with 4"));
    }

    #[cfg(unix)]
    #[test]
    fn finished_commands_are_pruned() {
        use std::os::unix::process::CommandExt as _;
        let spawn = |script: &str| {
            let child = std::process::Command::new("sh").args(["-c", script]).process_group(0).spawn().unwrap();
            Process {
                child,
                output: Arc::default(),
                shown: 0,
                command: script.into(),
                exit: None,
                reaped: false,
                notified: false,
                exit_seen: None,
                _placeholders: None,
                kept: Vec::new(),
            }
        };
        let mut reg = BTreeMap::new();
        reg.insert(0, spawn("sleep 30"));
        for id in 1..MAX_ENTRIES as u32 {
            reg.insert(id, spawn("exit 0"));
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while reg.values_mut().filter(|p| p.command == "exit 0").any(Process::running) {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        prune(&mut reg);
        assert_eq!(reg.len(), MAX_ENTRIES - 1);
        assert!(reg.contains_key(&0) && !reg.contains_key(&1));
        let mut all: Vec<&mut Process> = reg.values_mut().collect();
        stop_all(&mut all);
    }

    // Review fix: a child the shell left running in the group is stopped too.
    #[cfg(unix)]
    #[test]
    fn stopping_ends_the_whole_process_group() {
        let f = Fixture::new("background-group");
        let marker = f.dir.join("pid");
        let cmd = format!("sleep 30 & echo $! > {}; echo spawned", marker.display());
        let out = f.run(&crate::Bash, json!({"command": cmd, "background": true}));
        let id: u64 = out.content.split_whitespace().nth(3).unwrap().trim_end_matches(';').parse().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !marker.exists() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
        let pid = std::fs::read_to_string(&marker).unwrap().trim().to_string();
        f.run(&BashOutput, json!({"id": id, "kill": true}));
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert!(process_gone(&pid), "the backgrounded sleep {pid} was left running");
    }
}

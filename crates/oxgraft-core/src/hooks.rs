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
//! `OXGRAFT_TOOL_INPUT` (JSON) and, for post_tool, `OXGRAFT_TOOL_OUTPUT`. A
//! value longer than 64 KiB (16 KiB on Windows) is cut on a char boundary and
//! the whole text is in the file named by `OXGRAFT_TOOL_INPUT_FILE` /
//! `OXGRAFT_TOOL_OUTPUT_FILE` (likewise `OXGRAFT_PROMPT_FILE`,
//! `OXGRAFT_FINAL_MESSAGE_FILE`), removed when the hook ends.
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
//! wins. Plain stdout that names no decision is ignored, as before, and so is
//! a `null` decision; an unknown decision, or a decision that is not exactly
//! one JSON object, blocks (fail closed).
//!
//! Hooks run outside any sandbox: a hook whose script the agent could have
//! changed since the configuration loaded is not run ([`Pins`]), and a
//! writing subagent's hooks start in its parent's workspace without secrets
//! ([`HookEnv`]).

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

/// The language of the shell that runs hooks, as the CLI found it with the
/// same call that picked [`Shell`] (SPEC-0005 AC148). Core can't look: the
/// shell is chosen by `oxgraft-tools`. [`Pins::take`] models only `sh`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ShellSyntax {
    /// A POSIX `sh` (Git Bash's on Windows).
    #[default]
    Sh,
    /// Windows PowerShell: no `sh` was found.
    PowerShell,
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
    /// Where the hook starts instead of the workspace: set by the CLI for the
    /// user's own hooks in an untrusted workspace (review fix, SPEC-0005 AC75,
    /// AC76), so the repository can't supply what a hook runs (`python3 -m x`,
    /// `npx x`). Whenever it is set, `PATH` loses relative and workspace entries.
    /// Never read from config.
    #[serde(skip)]
    pub start_in: Option<std::path::PathBuf>,
    /// `cwd = "workspace"` (user config only, SPEC-0005 AC78): start in the
    /// workspace even when it is untrusted; the user accepts that the repository
    /// can then supply what the hook runs.
    #[serde(default)]
    pub cwd: Option<StartCwd>,
}

/// Where a hook or MCP server from the user config starts in an untrusted
/// workspace, when the user opts out of the private start directory
/// (SPEC-0005 AC78). Only `"workspace"` is accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StartCwd {
    Workspace,
}

/// A private, empty directory created for one run, outside the workspace, for
/// the user's hooks and MCP servers to start in when the workspace is untrusted
/// (review fix, SPEC-0005 AC76). It is never the home directory (a `"."` there
/// would widen a server's scope to all of it) and never the workspace. Created
/// `0700` under the system temporary directory, or else Oxgraft's data
/// directory, whichever is outside the workspace; removed when dropped.
#[derive(Debug)]
pub struct PrivateStartDir(std::path::PathBuf);

impl PrivateStartDir {
    pub fn create(workspace: &Path) -> Result<Self, String> {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let ws = workspace.canonicalize().unwrap_or_else(|_| workspace.to_path_buf());
        let bases = [Some(std::env::temp_dir()), crate::checkpoint::data_dir()];
        for base in bases.into_iter().flatten().filter(|b| b.is_absolute()) {
            if base.canonicalize().is_ok_and(|real| real.starts_with(&ws)) {
                continue;
            }
            let _ = std::fs::create_dir_all(&base);
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let nanos =
                std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
            let dir = base.join(format!("oxgraft-start-{}-{n}-{nanos}", std::process::id()));
            #[cfg(unix)]
            let builder = {
                use std::os::unix::fs::DirBuilderExt;
                let mut b = std::fs::DirBuilder::new();
                b.mode(0o700);
                b
            };
            // Under the per-user temporary or data directory, private by default.
            #[cfg(not(unix))]
            let builder = std::fs::DirBuilder::new();
            // `create`, not `create_all`: a directory that already exists (planted) is refused.
            if builder.create(&dir).is_err() {
                continue;
            }
            match dir.canonicalize() {
                Ok(real) if real.is_dir() && !real.starts_with(&ws) => return Ok(Self(real)),
                _ => {
                    let _ = std::fs::remove_dir(&dir);
                }
            }
        }
        Err("no private directory outside the workspace could be created (the temporary and data directories are \
             inside it or not writable)"
            .into())
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for PrivateStartDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `path` (a `PATH` value) without relative entries and entries inside
/// `workspace` (SPEC-0005 AC75): inside by the rule of [`Roots::reach`], so
/// an entry that is a link in the workspace (a symlinked `node_modules/.bin`)
/// or runs through one is removed too (AC126).
pub fn path_outside(workspace: &Path, path: &std::ffi::OsStr) -> std::ffi::OsString {
    let roots = Roots::new(workspace, &[]);
    let kept: Vec<std::path::PathBuf> =
        std::env::split_paths(path).filter(|dir| dir.is_absolute() && !roots.reach(dir)).collect();
    std::env::join_paths(kept).unwrap_or_default()
}

/// The places the agent can write, as given and with links resolved
/// (SPEC-0005 AC113, AC126).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Roots {
    given: Vec<std::path::PathBuf>,
    real: Vec<std::path::PathBuf>,
}

impl Roots {
    fn new(workspace: &Path, roots: &[std::path::PathBuf]) -> Self {
        let given: Vec<std::path::PathBuf> =
            std::iter::once(workspace.to_path_buf()).chain(roots.iter().cloned()).map(|p| lexical(&p)).collect();
        let real = given.iter().map(|p| p.canonicalize().unwrap_or_else(|_| p.clone())).collect();
        Self { given, real }
    }

    /// Whether `dir` is a root itself, as given or with links resolved.
    fn is_top(&self, dir: &Path) -> bool {
        let real = dir.canonicalize().unwrap_or_else(|_| lexical(dir));
        self.given.contains(&lexical(dir)) || self.real.contains(&real)
    }

    /// Whether `dir` lies in a root, as given or with links resolved.
    fn holds(&self, dir: &Path) -> bool {
        let real = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
        self.given.iter().chain(&self.real).any(|r| dir.starts_with(r) || real.starts_with(r))
    }

    /// Whether a command that can write the roots can change what `path`
    /// (as the shell opens it) names (SPEC-0005 AC126): the path as written,
    /// with `.` and `..` taken lexically, lies in a root; or it does once
    /// its links are resolved; or a link met on the way (the file itself, a
    /// directory above it, or a link a link points to) sits in a directory
    /// inside a root, where the command could replace it with a directory or
    /// file of its own; or the path goes up (`..`) from a directory inside a
    /// root other than the root itself, which the command could replace
    /// with a link to choose where `..` leads (AC141). This is the rule
    /// `repo_paths` in `oxgraft-tools`' sandbox applies to git config files.
    fn reach(&self, path: &Path) -> bool {
        let lex = lexical(path);
        self.given.iter().chain(&self.real).any(|r| lex.starts_with(r))
            || self.holds(&resolve(path))
            || links_on_the_way(path).iter().any(|dir| self.holds(dir))
            || self.up_from_inside(path)
    }

    /// Whether `path` takes a `..` right after a directory inside a root
    /// that is not the root itself (SPEC-0005 AC141).
    fn up_from_inside(&self, path: &Path) -> bool {
        let mut at = std::path::PathBuf::new();
        for c in path.components() {
            if c == std::path::Component::ParentDir {
                let dir = lexical(&at);
                let real = dir.canonicalize().unwrap_or_else(|_| dir.clone());
                if !self.given.contains(&dir) && !self.real.contains(&real) && self.holds(&dir) {
                    return true;
                }
            }
            at.push(c);
        }
        false
    }
}

/// `path` with `.` dropped and `..` taking off the name before it, as text.
fn lexical(path: &Path) -> std::path::PathBuf {
    use std::path::Component;
    let mut out = std::path::PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push(c);
                }
            }
            c => out.push(c),
        }
    }
    out
}

/// The directories holding each link met while `path` is opened, links a
/// link points to included, in the order the system meets them.
fn links_on_the_way(path: &Path) -> Vec<std::path::PathBuf> {
    use std::path::Component;
    // Push the start of `p` onto `out` (when it is absolute) and its names onto `todo`, next one last.
    fn add(p: &Path, out: &mut std::path::PathBuf, todo: &mut Vec<std::ffi::OsString>) {
        if p.has_root() {
            *out = std::path::PathBuf::new();
        }
        let mut names = Vec::new();
        for c in p.components() {
            match c {
                Component::Prefix(_) | Component::RootDir => out.push(c),
                c => names.push(c.as_os_str().to_os_string()),
            }
        }
        todo.extend(names.into_iter().rev());
    }
    let mut dirs = Vec::new();
    let mut out = std::path::PathBuf::new();
    let mut todo = Vec::new();
    add(path, &mut out, &mut todo);
    let mut hops = 0;
    while let Some(name) = todo.pop() {
        if name == "." {
            continue;
        }
        if name == ".." {
            out.pop();
            continue;
        }
        let next = out.join(&name);
        // Nothing there: the rest are names, not links.
        let Ok(meta) = next.symlink_metadata() else { break };
        if !meta.file_type().is_symlink() {
            out = next;
            continue;
        }
        dirs.push(out.clone());
        hops += 1;
        let Ok(target) = std::fs::read_link(&next) else { break };
        if hops > 40 {
            break;
        }
        add(&target, &mut out, &mut todo);
    }
    dirs
}

/// How [`Hook::run_in`] runs a hook beyond its own settings.
#[derive(Debug, Clone, Copy, Default)]
pub struct HookEnv<'a> {
    /// Where a hook with no `start_in` starts instead of the workspace (a
    /// writing subagent's hooks start in its parent's workspace, not its
    /// worktree; SPEC-0005 AC112). `PATH` then loses relative entries and
    /// entries inside the workspace, as for `start_in`.
    pub start: Option<&'a Path>,
    /// Hide secret-looking environment variables ([`secret_env_names`]), as
    /// checks do (SPEC-0005 AC112).
    pub hide_secrets: bool,
    /// Refuse a hook whose script changed since these were taken
    /// (SPEC-0005 AC113).
    pub pins: Option<&'a Pins>,
}

/// The content of the files hook commands run ([`crate::hook_scan`]) that
/// lie inside a place the agent can write (the workspace, the temporary
/// directory, the sandbox's writable paths), taken when the configuration
/// loads (SPEC-0005 AC113, AC120-AC122, AC124-AC125). A hook runs outside any sandbox, so
/// a script the sandboxed model rewrote would run its text unconfined: a
/// hook whose script changed (or appeared, or went away) since is refused
/// instead, and one whose files changed while it ran is reported (AC123).
#[derive(Debug, Default)]
pub struct Pins {
    // A hook's command is shared by its entries, not copied into each, so
    // a long hook with many names is pinned in time proportional to it
    // (SPEC-0005 AC194).
    /// (command, file as the shell opens it, digest).
    pins: Vec<(HookCommand, std::path::PathBuf, String)>,
    /// Files pinned as not a file that the hook itself made while it ran
    /// (`go build -o app`, `make tags`), with what they held when it ended:
    /// (command, file, digest). A later run checks they still hold it
    /// (SPEC-0005 AC172).
    made: std::sync::Mutex<Vec<(String, std::path::PathBuf, String)>>,
    /// Names pinned as not a file that the command declares as what its
    /// program writes: (command, path). Only these are taken as the hook's
    /// output (SPEC-0005 AC182).
    outputs: Vec<(HookCommand, std::path::PathBuf)>,
    /// Hooks not run at all: (command, why).
    refused: Vec<(String, String)>,
    warnings: Vec<String>,
    /// Files hooks run (or paths given to a program Oxgraft doesn't know)
    /// that no root reached when the pins were taken, so they are not
    /// pinned: (command, path). A sandbox expansion that would reach one is
    /// refused ([`Self::unpinned_in`], SPEC-0005 AC133).
    unpinned: Vec<(HookCommand, std::path::PathBuf)>,
}

impl Clone for Pins {
    fn clone(&self) -> Self {
        let made = self.made.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
        Self {
            pins: self.pins.clone(),
            made: std::sync::Mutex::new(made),
            outputs: self.outputs.clone(),
            refused: self.refused.clone(),
            warnings: self.warnings.clone(),
            unpinned: self.unpinned.clone(),
        }
    }
}

/// A hook's command, shared by the entries [`Pins`] keeps for it.
type HookCommand = std::sync::Arc<str>;

/// What the files a hook runs were like just before it started: compared
/// again when it ends ([`Pins::recheck`]), with how each is pinned.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PinStamps(Vec<(std::path::PathBuf, Stamp, Pinned)>);

/// How a path in [`PinStamps`] is pinned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pinned {
    /// A file the hook runs.
    File,
    /// A name pinned as not a file (SPEC-0005 AC157).
    NotAFile,
    /// One the command declares as what its program writes (`-o app`, a
    /// `make` target): a file made there while the hook runs is its output
    /// (SPEC-0005 AC172, AC182).
    Output,
}

/// [`stamp`]'s view of a path.
type Stamp = Vec<Option<[i64; 7]>>;

impl Pins {
    /// Pin the scripts of `hooks`, each read as it will run (from its
    /// `start_in`, else `workspace`, with the `PATH` it will get), that lie
    /// inside `workspace` or `roots`. A hook whose command can't be read for
    /// sure where it could run a file gets a warning ([`Self::warnings`]);
    /// with `strict` (an untrusted workspace, or commands that run in an OS
    /// sandbox) it is not run at all (SPEC-0005 AC121).
    ///
    /// A file is inside when a command that can write there can change what
    /// its path names ([`Roots::reach`], AC126). With `strict`, a path given
    /// to a program Oxgraft doesn't know that lies inside, a directory too
    /// unless the program only collects tests from it, also makes the hook
    /// unreadable (AC132, AC156); a bare word given to one that names no
    /// file is pinned as not a file (AC157); and `git` run below a root's
    /// top makes it unreadable (AC155).
    ///
    /// The scan reads commands as `sh` does. When hooks run through another
    /// shell (`syntax`), no hook is modelled: each is refused with `strict`
    /// and warned about otherwise (AC148).
    pub fn take(
        hooks: &[Hook],
        workspace: &Path,
        roots: &[std::path::PathBuf],
        strict: bool,
        syntax: ShellSyntax,
    ) -> Self {
        if syntax != ShellSyntax::Sh {
            return Self::unmodelled_shell(hooks, strict);
        }
        let roots = Roots::new(workspace, roots);
        // A secret-looking variable is hidden from a writing subagent's hooks,
        // so its value then is not the one seen now.
        let secrets = secret_env_names();
        let lookup = |name: &str| -> Option<Option<String>> {
            (!secrets.iter().any(|s| s == name)).then(|| std::env::var(name).ok())
        };
        let path = std::env::var_os("PATH");
        let mut out = Self::default();
        // One shared copy of each command: hooks with the same command share
        // their entries, as `check` finds them by command.
        let mut commands: std::collections::HashMap<&str, HookCommand> = std::collections::HashMap::new();
        for hook in hooks {
            let command = commands.entry(hook.command.as_str()).or_insert_with(|| hook.command.as_str().into()).clone();
            let start = hook.start_in.as_deref().unwrap_or(workspace);
            let path = match &path {
                Some(p) if hook.start_in.is_some() => Some(path_outside(workspace, p)),
                p => p.clone(),
            };
            let env = crate::hook_scan::ScanEnv {
                start,
                workspace,
                path: path.map(|p| p.to_string_lossy().into_owned()),
                lookup: &lookup,
            };
            let mut found = crate::hook_scan::scan(&hook.command, &env);
            for file in found.files {
                if !roots.reach(&file) {
                    out.unpin(&command, file);
                    continue;
                }
                // Kept once each when all hooks are read (SPEC-0005 AC194).
                out.pins.push((command.clone(), file.clone(), content_digest(&file)));
            }
            if strict {
                found.unreadable.append(&mut found.strict_unreadable);
            }
            // A pinned script decides what it does with its arguments, as an
            // interpreter's script does.
            let pinned = |given: &crate::hook_scan::Given| {
                !given.program_files.is_empty() && given.program_files.iter().all(|p| roots.reach(p))
            };
            for given in found.args {
                // A directory is no exception: a program may run what it
                // holds (`run-parts ./hooks`, `go run ./cmd`); the scan
                // leaves out the programs that only collect tests or
                // sources from one (SPEC-0005 AC156).
                if pinned(&given) {
                    continue;
                }
                if !roots.reach(&given.path) {
                    out.unpin(&command, given.path);
                } else if strict {
                    let what = if given.path.is_dir() { "the directory " } else { "" };
                    found.unreadable.push(format!(
                        "`{}` is given {what}{}, which the agent can write, and Oxgraft doesn't know whether it runs \
                         it",
                        given.program,
                        given.path.display()
                    ));
                }
            }
            if strict {
                // A bare word that names no file now (`mytool hook`) is
                // pinned as not a file: one the agent puts there later is
                // refused (AC157).
                let outputs: std::collections::HashSet<&Path> = found.outputs.iter().map(|p| p.as_path()).collect();
                for name in found.names.iter().filter(|n| !pinned(n) && roots.reach(&n.path)) {
                    out.pins.push((command.clone(), name.path.clone(), NOT_A_FILE.to_string()));
                    if outputs.contains(name.path.as_path()) {
                        out.outputs.push((command.clone(), name.path.clone()));
                    }
                }
                // Only the `.git` at a writable root's top is protected; one
                // below it (`git -C sub`, `cd sub && git …`) the agent can
                // make, with a `core.fsmonitor` or hooks of its own (AC155).
                for dir in &found.git_dirs {
                    if !roots.is_top(dir) && roots.reach(&dir.join(".git")) {
                        found.unreadable.push(format!(
                            "`git` runs in {}, below the top of a directory the agent can write, where a `.git` it \
                             makes (its configuration, its hooks) decides what git runs",
                            dir.display()
                        ));
                    }
                }
                // git looks programs up on `PATH` that no scan sees: what
                // its configuration names (`git-lfs`, a credential helper,
                // an editor), `gpg`, `ssh` (AC165).
                if let Some(dir) = found.git_path.iter().find(|d| roots.reach(&d.join("gpg"))) {
                    found.unreadable.push(format!(
                        "`git` looks programs up on a `PATH` holding {}, which the agent can write: a program it \
                         puts there (`gpg`, `ssh`, a credential helper, one git's configuration names) would run",
                        dir.display()
                    ));
                }
            }
            if found.unreadable.is_empty() {
                continue;
            }
            let why = found.unreadable.join("; ");
            if strict {
                out.warnings.push(format!(
                    "hook `{}` is not run in this session: Oxgraft can't tell which files it runs ({why}), so it \
                     can't check that the agent didn't change them, and hooks run outside the sandbox. Strict \
                     hooks run only what Oxgraft models completely: put the logic in a script file and call it as \
                     `sh ./script.sh`, naming files with literal paths or `$OXGRAFT_WORKSPACE`",
                    hook.command
                ));
                out.refused.push((
                    hook.command.clone(),
                    format!(
                        "hook `{}` was not run: Oxgraft can't tell which files it runs ({why}), and a hook runs \
                         outside the sandbox",
                        hook.command
                    ),
                ));
            } else {
                out.warnings.push(format!(
                    "hook `{}`: Oxgraft can't tell which files it runs ({why}), so a change the agent makes to \
                     them is not caught",
                    hook.command
                ));
            }
        }
        // Each kept once, in order, with a set keyed by the shared command
        // (one per text): a long hook is pinned in time proportional to it
        // (SPEC-0005 AC194).
        dedupe(&mut out.pins, |(c, p, d)| (c.as_ptr() as usize, p.clone(), d.clone()));
        dedupe(&mut out.outputs, |(c, p)| (c.as_ptr() as usize, p.clone()));
        dedupe(&mut out.unpinned, |(c, p)| (c.as_ptr() as usize, p.clone()));
        out
    }

    /// Every hook unmodelled, as hooks run through PowerShell and the scan
    /// reads only `sh` (SPEC-0005 AC148): read as `sh`, a PowerShell command
    /// could pass the scan while it runs a file the agent wrote.
    fn unmodelled_shell(hooks: &[Hook], strict: bool) -> Self {
        let mut out = Self::default();
        for hook in hooks {
            let command = &hook.command;
            if strict {
                out.warnings.push(format!(
                    "hook `{command}` is not run in this session: hooks run through PowerShell here, and strict \
                     mode can only check sh hooks (which files a hook runs, so that the agent can't change them; \
                     hooks run outside the sandbox). Install Git Bash (or set OXGRAFT_SHELL to an sh) or trust the \
                     workspace"
                ));
                out.refused.push((
                    command.clone(),
                    format!(
                        "hook `{command}` was not run: hooks run through PowerShell here; strict mode can only \
                         check sh hooks; install Git Bash or trust the workspace"
                    ),
                ));
            } else {
                out.warnings.push(format!(
                    "hook `{command}`: hooks run through PowerShell here and Oxgraft can only read sh hooks, so it \
                     can't tell which files this one runs, and a change the agent makes to them is not caught"
                ));
            }
        }
        out
    }

    /// Kept once when all hooks are read ([`dedupe`]).
    fn unpin(&mut self, command: &HookCommand, path: std::path::PathBuf) {
        self.unpinned.push((command.clone(), path));
    }

    /// A file a hook runs that is not pinned (no root reached it when the
    /// pins were taken) but that a command able to write `dir` could change,
    /// as (command, file): a sandbox expansion that makes `dir` writable
    /// would let the agent rewrite what that hook runs outside the sandbox,
    /// so it is refused (SPEC-0005 AC133).
    pub fn unpinned_in(&self, dir: &Path) -> Option<(&str, &Path)> {
        let roots = Roots::new(dir, &[]);
        let refused = |c: &str| self.refused.iter().any(|(r, _)| r == c);
        self.unpinned.iter().find(|(c, p)| !refused(c) && roots.reach(p)).map(|(c, p)| (&**c, p.as_path()))
    }

    /// `Err` naming the first pinned script of `hook` that changed; else
    /// how its files are now, for [`Self::recheck`] after it runs.
    pub fn check(&self, hook: &Hook) -> Result<PinStamps, String> {
        if let Some((_, why)) = self.refused.iter().find(|(c, _)| *c == hook.command) {
            return Err(why.clone());
        }
        let mut stamps = Vec::new();
        // Looked up in sets, so a hook with many names is checked in time
        // proportional to it (SPEC-0005 AC194).
        let outputs: std::collections::HashSet<&Path> =
            self.outputs.iter().filter(|(c, _)| **c == *hook.command).map(|(_, p)| p.as_path()).collect();
        let made: std::collections::HashMap<std::path::PathBuf, String> = self
            .made
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .filter(|(c, _, _)| *c == hook.command)
            .map(|(_, p, d)| (p.clone(), d.clone()))
            .collect();
        for (command, path, digest) in self.of(hook) {
            if digest == NOT_A_FILE {
                // A bare word given to a program Oxgraft doesn't know: a
                // directory made there (a build's output) is still data, and
                // so is a file the hook made itself, while it holds what the
                // hook left (AC172).
                let made = made.get(path);
                match made {
                    Some(made) if path.is_file() && content_digest(path) != *made => {
                        return Err(format!(
                            "hook `{command}` was not run: it gives a program Oxgraft doesn't know the word {}, a \
                             file the hook made when it last ran, which changed since, and the agent can write \
                             there; the program may run it outside the sandbox. Review the file, then start \
                             Oxgraft again",
                            path.display()
                        ));
                    }
                    None if path.is_file() => {
                        return Err(format!(
                            "hook `{command}` was not run: it gives a program Oxgraft doesn't know the word {}, \
                             which named no file when Oxgraft started and names one the agent can write now; the \
                             program may run it outside the sandbox. Review the file, then start Oxgraft again",
                            path.display()
                        ));
                    }
                    _ => {}
                }
                let output = outputs.contains(path.as_path());
                stamps.push((path.clone(), stamp(path), if output { Pinned::Output } else { Pinned::NotAFile }));
                continue;
            }
            let before = stamp(path);
            if content_digest(path) != *digest {
                return Err(format!(
                    "hook `{command}` was not run: the file it runs, {}, changed since Oxgraft started, and the \
                     agent can write there; a hook runs outside the sandbox, so the changed file is not run. \
                     Review the file, then start Oxgraft again to run the new version",
                    path.display()
                ));
            }
            stamps.push((path.clone(), before, Pinned::File));
        }
        Ok(PinStamps(stamps))
    }

    /// `Err` when a file of `hook` changed (was written, replaced or
    /// renamed, even back to what it held) between [`Self::check`] and now:
    /// the hook may have run a file the agent swapped in (SPEC-0005 AC123).
    pub fn recheck(&self, hook: &Hook, before: &PinStamps) -> Result<(), String> {
        // Outputs the hook changed, recorded together in one pass (AC194).
        let mut changed = std::collections::HashSet::new();
        let result = self.recheck_files(hook, before, &mut changed);
        if !changed.is_empty() {
            let mut made = self.made.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            made.retain(|(c, p, _)| !(*c == hook.command && changed.contains(p.as_path())));
            for path in changed.into_iter().filter(|p| p.is_file()) {
                made.push((hook.command.clone(), path.to_path_buf(), content_digest(path)));
            }
        }
        result
    }

    /// [`Self::recheck`]; the outputs that changed are put in `changed`.
    fn recheck_files<'b>(
        &self,
        hook: &Hook,
        before: &'b PinStamps,
        changed: &mut std::collections::HashSet<&'b Path>,
    ) -> Result<(), String> {
        for (path, stamps, pinned) in &before.0 {
            if *pinned == Pinned::Output {
                // A name the command declares as its program's output that
                // became a file while the hook ran is the hook's output (`go
                // build -o app`): what it holds now is what a later run
                // checks (AC172, AC182).
                if stamp(path) != *stamps {
                    changed.insert(path.as_path());
                }
                continue;
            }
            if *pinned == Pinned::NotAFile {
                // Any other name that became a file while the hook ran may
                // be one the agent put there for the program to run: it is
                // not taken as output, and the next run is refused (AC182).
                if stamp(path) != *stamps && path.is_file() {
                    return Err(format!(
                        "hook `{}`: it gives a program Oxgraft doesn't know the word {}, which named no file when \
                         the hook started and names one now; the command does not declare it as an output (`go build \
                         -o`, `cc -o`, `curl --output`, a `make` target) or also gives it to another program, so a \
                         program may have run a file the agent put there outside the sandbox. Check the file and what the hook did; the hook is refused while the \
                         file is there",
                        hook.command,
                        path.display()
                    ));
                }
                continue;
            }

            if stamp(path) != *stamps {
                return Err(format!(
                    "hook `{}`: the file it runs, {}, changed while the hook ran, so the hook may have run a \
                     changed file outside the sandbox. Check the file and what the hook did; it is refused until \
                     the file holds what it held when Oxgraft started",
                    hook.command,
                    path.display()
                ));
            }
        }
        Ok(())
    }

    fn of<'s>(&'s self, hook: &'s Hook) -> impl Iterator<Item = &'s (HookCommand, std::path::PathBuf, String)> {
        self.pins.iter().filter(move |(c, _, _)| **c == *hook.command)
    }

    /// What to tell the user when the configuration loads.
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    pub fn is_empty(&self) -> bool {
        self.pins.is_empty() && self.refused.is_empty()
    }
}

/// How `path` is on disk: the file it names (following links), the name
/// itself, and each directory above it (device and inode only). A file
/// written, replaced or renamed changes its change time or inode even when
/// its content is put back; a directory swapped and put back is not seen.
fn stamp(path: &Path) -> Stamp {
    #[cfg(unix)]
    fn full(m: std::fs::Metadata) -> [i64; 7] {
        use std::os::unix::fs::MetadataExt;
        [m.dev() as i64, m.ino() as i64, m.ctime(), m.ctime_nsec(), m.mtime(), m.mtime_nsec(), m.size() as i64]
    }
    #[cfg(not(unix))]
    fn full(m: std::fs::Metadata) -> [i64; 7] {
        let nanos = |t: std::io::Result<std::time::SystemTime>| {
            t.ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos() as i64)
        };
        [nanos(m.modified()), nanos(m.created()), m.len() as i64, 0, 0, 0, 0]
    }
    let mut out = vec![std::fs::metadata(path).ok().map(full), std::fs::symlink_metadata(path).ok().map(full)];
    for dir in path.ancestors().skip(1) {
        out.push(std::fs::symlink_metadata(dir).ok().map(full).map(|f| [f[0], f[1], 0, 0, 0, 0, 0]));
    }
    out
}

/// `path` with links resolved: the path itself when it exists, else its
/// deepest existing ancestor's real path and the rest, with `.` and `..`
/// taken lexically.
fn resolve(path: &Path) -> std::path::PathBuf {
    if let Ok(real) = path.canonicalize() {
        return real;
    }
    for base in path.ancestors().skip(1) {
        let Ok(real) = base.canonicalize() else { continue };
        let Ok(rest) = path.strip_prefix(base) else { break };
        let mut out = real;
        for c in rest.components() {
            match c {
                std::path::Component::ParentDir => {
                    out.pop();
                }
                std::path::Component::CurDir => {}
                c => out.push(c),
            }
        }
        return out;
    }
    path.to_path_buf()
}

/// The digest of a pin that only asks that no file be there (SPEC-0005
/// AC157); never a SHA-256.
const NOT_A_FILE: &str = "not-a-file";

/// `list` with each item kept only where its `key` first appears.
fn dedupe<T, K: std::hash::Hash + Eq>(list: &mut Vec<T>, key: impl Fn(&T) -> K) {
    let mut seen = std::collections::HashSet::new();
    list.retain(|item| seen.insert(key(item)));
}

/// SHA-256 of what `path` holds now, or `absent` / `unreadable:<kind>`.
fn content_digest(path: &Path) -> String {
    use sha2::{Digest, Sha256};
    match std::fs::read(path) {
        Ok(bytes) => Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => "absent".into(),
        Err(e) => format!("unreadable:{:?}", e.kind()),
    }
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

    /// Run the hook. `cancel` is the run's interrupt flag: one set while the
    /// hook runs stops it and what it started (review fix 358, SPEC-0005 AC54).
    #[allow(clippy::too_many_arguments)]
    pub fn run(
        &self,
        shell: &Shell,
        workspace: &Path,
        event: HookEvent,
        tool: &str,
        input: &str,
        output: Option<&str>,
        cancel: &AtomicBool,
    ) -> HookResult {
        self.run_in(&HookEnv::default(), shell, workspace, event, tool, input, output, cancel)
    }

    /// [`Self::run`] with `env`: where a hook that has no `start_in` starts,
    /// and whether secrets are hidden from it (a writing subagent's hooks,
    /// SPEC-0005 AC112).
    #[allow(clippy::too_many_arguments)]
    pub fn run_in(
        &self,
        env: &HookEnv<'_>,
        shell: &Shell,
        workspace: &Path,
        event: HookEvent,
        tool: &str,
        input: &str,
        output: Option<&str>,
        cancel: &AtomicBool,
    ) -> HookResult {
        let Some(pins) = env.pins else {
            return self.run_unpinned(env, shell, workspace, event, tool, input, output, cancel);
        };
        let stamps = match pins.check(self) {
            Ok(stamps) => stamps,
            Err(why) => return HookResult::Failed(why),
        };
        let result = self.run_unpinned(env, shell, workspace, event, tool, input, output, cancel);
        // The check above and the shell opening the file are two steps: a file
        // swapped in between (and put back) is caught here, after the fact
        // (review fix, iteration 731, SPEC-0005 AC123).
        match pins.recheck(self, &stamps) {
            Ok(()) => result,
            Err(why) => HookResult::Failed(why),
        }
    }

    /// [`Self::run_in`] without the pin checks.
    #[allow(clippy::too_many_arguments)]
    fn run_unpinned(
        &self,
        env: &HookEnv<'_>,
        shell: &Shell,
        workspace: &Path,
        event: HookEvent,
        tool: &str,
        input: &str,
        output: Option<&str>,
        cancel: &AtomicBool,
    ) -> HookResult {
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
        // Only an interrupt that comes while the hook runs stops it: a
        // session_end hook that runs after Ctrl-C ended the turn still runs.
        // Decided before the hook starts, so an interrupt that comes while it
        // is starting (which can take a while on a busy machine) still counts.
        let cancel = (!cancel.load(Ordering::SeqCst)).then_some(cancel);
        // Each text goes in a variable cut by bytes on a char boundary, well under
        // the OS limit for one environment string (128 KiB on Linux; E2BIG kept
        // pre_tool hooks from starting and blocked the call). When it is cut, the
        // whole text is in a private temporary file named by `<VAR>_FILE`, removed
        // when the hook is done (review fix, SPEC-0005 AC74).
        let input_var = match event {
            HookEvent::UserPrompt => "OXGRAFT_PROMPT",
            HookEvent::Stop => "OXGRAFT_FINAL_MESSAGE",
            _ => "OXGRAFT_TOOL_INPUT",
        };
        let mut spilled = Spilled::default();
        let mut vars = Vec::new();
        for (var, text) in [(input_var, Some(input)), ("OXGRAFT_TOOL_OUTPUT", output)] {
            let Some(text) = text else { continue };
            let cut = cut_at_bytes(text, MAX_HOOK_ENV_BYTES);
            vars.push((var.to_string(), cut.to_string()));
            if cut.len() < text.len() {
                match spilled.write(text) {
                    Ok(path) => vars.push((format!("{var}_FILE"), path.to_string_lossy().into_owned())),
                    Err(e) => {
                        return HookResult::Failed(format!(
                            "hook `{}` could not start: cannot write its {} to a temporary file: {e}",
                            self.command,
                            if var == "OXGRAFT_TOOL_OUTPUT" { "tool output" } else { "input" }
                        ));
                    }
                }
            }
        }
        // Its own process group, stopped at a timeout or interrupt, and after
        // exit only if something it left behind still held its output open
        // (review fix 358, SPEC-0005 AC54); never waiting on the terminal
        // (review fix 362, SPEC-0005 AC56).
        let spawned = spawn_tracked(shell, &self.command, true, |cmd| {
            if let Some(dir) = self.start_in.as_deref().or(env.start) {
                // SPEC-0005 AC75: outside the untrusted workspace, with no PATH entry inside it.
                // SPEC-0005 AC112: a writing subagent's hooks start in its parent's
                // workspace, with no PATH entry inside its worktree.
                let path = std::env::var_os("PATH").unwrap_or_default();
                cmd.current_dir(dir).env("PATH", path_outside(workspace, &path));
            } else {
                cmd.current_dir(workspace);
            }
            if env.hide_secrets {
                for name in secret_env_names() {
                    cmd.env_remove(name);
                }
            }
            // A writing subagent's hooks are told the parent's workspace, where
            // they start and where their files were pinned, not the worktree
            // the subagent writes (review fix, iteration 730, SPEC-0005 AC122).
            cmd.env("OXGRAFT_WORKSPACE", env.start.unwrap_or(workspace))
                .stdout(if capture || decides { Stdio::piped() } else { Stdio::null() })
                .stderr(Stdio::piped())
                .env("OXGRAFT_HOOK_EVENT", event_name)
                .env("OXGRAFT_TOOL", tool)
                .envs(vars);
        });
        let mut tracked = match spawned {
            Ok(c) => c,
            Err(e) => return HookResult::Failed(format!("hook `{}` could not start: {e}", self.command)),
        };
        let started = Instant::now();
        let mut err_pipe = PipeReader::spawn(tracked.child.stderr.take());
        let mut out_pipe = PipeReader::spawn(tracked.child.stdout.take());
        let timeout = Duration::from_secs(self.timeout_secs.max(1));
        let status = match wait_tracked(&mut tracked, started, timeout, cancel) {
            Ok(s) => s,
            Err(Stopped::TimedOut) => {
                return HookResult::Failed(format!("hook `{}` timed out after {}s", self.command, self.timeout_secs));
            }
            Err(Stopped::Interrupted) => return HookResult::Failed(format!("hook `{}` was interrupted", self.command)),
            Err(Stopped::Error(e)) => return HookResult::Failed(format!("hook `{}`: {e}", self.command)),
        };
        // A process the hook left in the background may still hold its stdout or
        // stderr open: wait for the pipes only until the hook's timeout runs out
        // (review fix 346, SPEC-0005 AC53), then go on with what was read. A
        // pre_tool hook whose output is incomplete blocks the call (fail closed).
        // An interrupt during that wait stops it and the hook's group (review
        // fix 359, SPEC-0005 AC55).
        let deadline = (started + timeout).max(Instant::now() + PIPE_GRACE);
        let Ok(ended) = wait_pipes(&mut [&mut err_pipe, &mut out_pipe], deadline, cancel) else {
            end_tracked(tracked, true);
            return HookResult::Failed(format!("hook `{}` was interrupted", self.command));
        };
        let (err_bytes, out_bytes) = (err_pipe.take(), out_pipe.take());
        // What still held the output open has overstayed the hook's timeout and
        // is stopped with its group; a background command whose output was
        // redirected (`daemon >/dev/null 2>&1 &`, as the message below advises)
        // is the hook's to keep, and keeps running (review fix 358, SPEC-0005 AC54).
        end_tracked(tracked, !ended);
        if decides && !ended {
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
            // A JSON `null` (Python's `None`) names no decision, like a missing key
            // (review fix, iteration 707, SPEC-0005 AC111).
            let Some(decision) = decision.filter(|d| !d.is_null()) else { continue };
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
    /// The pipe reached its end.
    ended: bool,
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
        Self { buf, done, ended: false }
    }

    /// What was read so far.
    fn take(self) -> Vec<u8> {
        std::mem::take(&mut *self.buf.lock().unwrap_or_else(std::sync::PoisonError::into_inner))
    }
}

/// Wait until every pipe reached its end or `deadline` passed, in
/// [`CANCEL_POLL`] slices, so an interrupt (`cancel`) is seen promptly even
/// while a process left in the background holds a pipe open (review fix 359,
/// SPEC-0003 AC104). Whether all pipes ended, or `Interrupted`.
fn wait_pipes(pipes: &mut [&mut PipeReader], deadline: Instant, cancel: Option<&AtomicBool>) -> Result<bool, Stopped> {
    loop {
        let Some(open) = pipes.iter_mut().find(|p| !p.ended) else { return Ok(true) };
        if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
            return Err(Stopped::Interrupted);
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(false);
        }
        open.ended = open.done.recv_timeout(left.min(CANCEL_POLL)).is_ok();
    }
}

/// Most hook output (stderr feedback) passed to the model.
const MAX_HOOK_OUTPUT: usize = 20_000;

/// The most bytes of one text passed in an environment variable (SPEC-0005
/// AC74): well under Linux's 128 KiB per string, and under Windows' 32,767
/// characters per variable.
const MAX_HOOK_ENV_BYTES: usize = if cfg!(windows) { 16 * 1024 } else { 64 * 1024 };

/// The longest prefix of `text` of at most `max` bytes that ends on a char boundary.
fn cut_at_bytes(text: &str, max: usize) -> &str {
    let mut end = max.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// Temporary files holding texts too long for a variable, removed on drop.
#[derive(Default)]
struct Spilled(Vec<std::path::PathBuf>);

impl Spilled {
    /// Write `text` to a new file only this user can read.
    fn write(&mut self, text: &str) -> std::io::Result<std::path::PathBuf> {
        use std::io::Write as _;
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
        let path = std::env::temp_dir().join(format!("oxgraft-hook-{}-{n}-{nanos}.txt", std::process::id()));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&path)?;
        self.0.push(path.clone());
        file.write_all(text.as_bytes())?;
        Ok(path)
    }
}

impl Drop for Spilled {
    fn drop(&mut self) {
        for path in &self.0 {
            let _ = std::fs::remove_file(path);
        }
    }
}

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
/// Same rule as the bash tool (GRAFT-0094), git's `GIT_CONFIG_COUNT`/
/// `GIT_CONFIG_KEY_<n>`/`GIT_CONFIG_VALUE_<n>` included: kept or hidden as one
/// unit (SPEC-0002 AC113). Kept in step with `oxgraft-tools`' `bash.rs`,
/// which core can't depend on.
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
    let secret = |k: &str| {
        let n = k.to_ascii_uppercase();
        ["KEY", "TOKEN", "SECRET", "PASSWORD", "PASSWD", "CREDENTIAL"].iter().any(|p| n.contains(p))
    };
    let mut hidden: Vec<String> =
        vars.iter().map(|(k, _)| k).filter(|k| !is_git_config_var(k) && secret(k) && !kept(k)).cloned().collect();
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

/// Whether a git config entry from the environment may carry a credential
/// (same rule as `bash.rs`): `http.extraHeader`, `credential.*` but
/// `interactive` and `useHttpPath`, a last key part naming a token, secret or
/// password, or a URL with a password (any user name on http(s)).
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

/// Whose command [`run_check`] runs (review fix 362, SPEC-0003 AC107).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckKind {
    /// A check Oxgraft runs itself (`verify_command`, `--until`, the finish
    /// check), which runs code the model may have written: secret-looking
    /// environment variables are hidden, and it runs isolated from the
    /// terminal in its own process group (see [`spawn_tracked`]).
    Check,
    /// A `!command` the user typed in chat: their own action, run as a command
    /// typed at the terminal is. Nothing is hidden, and on Unix it stays in
    /// Oxgraft's process group, the terminal's foreground job, so it can prompt
    /// there (`sudo`, an ssh passphrase) and gets the terminal's Ctrl-C itself.
    UserCommand,
}

/// Run a check command (see [`CheckKind`]).
///
/// On Unix a [`CheckKind::Check`] runs in its own process group, and the
/// whole group is stopped when the check ends, times out or `cancel` is set,
/// so a command it left in the background (`npm run dev &`) does not outlive
/// it; on Windows the process tree is ended with `taskkill /T` at a timeout or
/// cancel, while the shell still runs (review fix 355, SPEC-0003
/// AC102-AC103). Its own group no longer gets the terminal's Ctrl-C, so
/// `cancel` is polled instead. A [`CheckKind::UserCommand`] on Unix has no
/// group of its own: at a timeout or cancel only its shell is killed.
///
/// A [`CheckKind::Check`] runs with `set -o pipefail` where the shell supports
/// it ([`pipefail_supported`]), so a failing stage of a pipeline fails the
/// check: `cargo test | tail -20` can't pass while tests fail (GRAFT-0193,
/// SPEC-0003 AC112). A `!command` runs as typed.
pub fn run_check(
    shell: &Shell,
    command: &str,
    workspace: &Path,
    timeout_secs: u64,
    kind: CheckKind,
    cancel: &AtomicBool,
) -> (bool, String) {
    let isolated = kind == CheckKind::Check;
    // On a line of its own, so the command's text is parsed as it was given.
    let line =
        if isolated && pipefail_supported(shell) { format!("set -o pipefail\n{command}") } else { command.to_string() };
    let spawned = spawn_tracked(shell, &line, isolated, |cmd| {
        if isolated {
            for name in secret_env_names() {
                cmd.env_remove(name);
            }
        }
        cmd.current_dir(workspace).stdout(Stdio::piped()).stderr(Stdio::piped());
    });
    let mut tracked = match spawned {
        Ok(c) => c,
        Err(e) => return (false, format!("could not start `{command}`: {e}")),
    };
    let started = Instant::now();
    let mut out_pipe = PipeReader::spawn(tracked.child.stdout.take());
    let mut err_pipe = PipeReader::spawn(tracked.child.stderr.take());
    let timeout = Duration::from_secs(timeout_secs.max(1));
    let ok = match wait_tracked(&mut tracked, started, timeout, Some(cancel)) {
        Ok(status) => status.success(),
        Err(Stopped::Interrupted) => return (false, format!("`{command}` was interrupted")),
        Err(Stopped::TimedOut) => return (false, format!("`{command}` timed out after {timeout_secs}s")),
        Err(Stopped::Error(e)) => return (false, e),
    };
    // A process the check left in the background may still hold its stdout or
    // stderr open: wait for the pipes only until the check's timeout runs out
    // (at least PIPE_GRACE after exit), then go on with what was read. A check
    // whose output was cut off fails (fail closed; review fix 349, SPEC-0003 AC101).
    // An interrupt during that wait stops it (review fix 359, SPEC-0003 AC104).
    let deadline = (started + timeout).max(Instant::now() + PIPE_GRACE);
    let ended = wait_pipes(&mut [&mut out_pipe, &mut err_pipe], deadline, Some(cancel));
    // Then whatever it left running is stopped (SPEC-0003 AC102).
    end_tracked(tracked, true);
    let Ok(ended) = ended else { return (false, format!("`{command}` was interrupted")) };
    let mut text = String::from_utf8_lossy(&out_pipe.take()).into_owned();
    text.push_str(&String::from_utf8_lossy(&err_pipe.take()));
    let cut_off = !ended;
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

/// What [`pipefail_supported`] runs: a shell that applies `set -o pipefail`
/// exits with the failing stage's 7; one that rejects it exits with its own
/// error (`set` is a special builtin: dash exits 2), one that ignores it 0.
const PIPEFAIL_PROBE: &str = "set -o pipefail; (exit 7) | true";

/// Shells already probed for `set -o pipefail`, with the answer.
static PIPEFAIL: Mutex<Vec<(Shell, bool)>> = Mutex::new(Vec::new());

/// Whether `shell` runs `set -o pipefail` (bash, zsh, ksh, BusyBox ash;
/// macOS's `/bin/sh` and Git Bash's `sh.exe` are bash), found
/// by running [`PIPEFAIL_PROBE`] once per process and shell rather than from
/// the shell's name, as `sh` is dash on Debian and Ubuntu (0.5.12 lacks it).
/// `cmd` and PowerShell are never probed: they have no such option. A probe
/// that can't start, or takes over 5 s, means no (GRAFT-0193, SPEC-0003 AC112).
pub fn pipefail_supported(shell: &Shell) -> bool {
    let mut known = PIPEFAIL.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((_, supported)) = known.iter().find(|(s, _)| s == shell) {
        return *supported;
    }
    let supported = probe_pipefail(shell);
    known.push((shell.clone(), supported));
    supported
}

fn probe_pipefail(shell: &Shell) -> bool {
    let stem = shell.program.file_stem().and_then(std::ffi::OsStr::to_str).unwrap_or_default().to_ascii_lowercase();
    if ["cmd", "powershell", "pwsh"].contains(&stem.as_str()) {
        return false;
    }
    let mut probe = shell.command(PIPEFAIL_PROBE);
    probe.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    let Ok(mut child) = probe.spawn() else { return false };
    match child.wait_timeout(Duration::from_secs(5)) {
        Ok(Some(status)) => status.code() == Some(7),
        _ => {
            let _ = child.kill();
            let _ = child.wait();
            false
        }
    }
}

/// Whether a warning that checks can't see a pipeline's earlier stages was given.
static PIPELINE_WARNED: AtomicBool = AtomicBool::new(false);

/// Whether a warning that a check pipes into a reader that stops early was given.
static SIGPIPE_WARNED: AtomicBool = AtomicBool::new(false);

/// A warning, given once per process, that `command`, a check Oxgraft runs
/// itself, has a pipeline that `shell` can't make fail on an earlier stage
/// (no `set -o pipefail`: [`pipefail_supported`]), so it passes or fails on
/// its last command alone (GRAFT-0193, SPEC-0003 AC113). Where the shell has
/// pipefail, a warning, also given once, that a check piping into a reader
/// that stops early (`head`, `grep -q`, `grep -m N`) can fail although its
/// command passed: the writer then dies of SIGPIPE (exit 141), which pipefail
/// reports (review fix 378, SPEC-0003 AC129).
pub fn pipeline_warning(shell: &Shell, command: &str) -> Option<String> {
    pipeline_warning_once(shell, command, &PIPELINE_WARNED, &SIGPIPE_WARNED)
}

fn pipeline_warning_once(
    shell: &Shell,
    command: &str,
    warned: &AtomicBool,
    sigpipe_warned: &AtomicBool,
) -> Option<String> {
    // `a || b` is no pipeline; a quoted `|` may warn needlessly, never wrongly pass.
    let piped = command.replace("||", "").contains('|');
    if !piped {
        return None;
    }
    if pipefail_supported(shell) {
        let reader = early_reader(command)?;
        if sigpipe_warned.swap(true, Ordering::SeqCst) {
            return None;
        }
        return Some(format!(
            "the check `{command}` pipes into `{reader}`, which can stop reading before the command before it \
             is done; with `set -o pipefail` that command then fails (SIGPIPE, exit 141) and so does the check, \
             even when it passed. Pipe into `tail` instead, or write the output to a file and read that"
        ));
    }
    if warned.swap(true, Ordering::SeqCst) {
        return None;
    }
    Some(format!(
        "the check `{command}` has a pipeline, and `{}` has no `set -o pipefail`: the check passes or fails \
         on the last command of a pipeline alone, so a failure earlier in it can go unnoticed",
        shell.program.display()
    ))
}

/// The first stage after a `|` in `command` that may stop reading early:
/// `head`, or `grep` (also `egrep`, `fgrep`, `rg`) with `-q`, `--quiet`,
/// `--silent`, `-m N` or `--max-count`. A rough reading of the text: a quoted
/// `|` may warn needlessly.
fn early_reader(command: &str) -> Option<&'static str> {
    command.replace("||", "\n").split(['\n', ';', '&']).find_map(|list| {
        list.split('|').skip(1).find_map(|stage| {
            let mut words = stage.split_whitespace().skip_while(|w| w.contains('=') && !w.starts_with('-'));
            let name = words.next()?.rsplit(['/', '\\']).next()?.trim_end_matches(".exe");
            match name {
                "head" => Some("head"),
                "grep" | "egrep" | "fgrep" | "rg" => {
                    let early = words.any(|w| {
                        matches!(w, "--quiet" | "--silent")
                            || w.starts_with("--max-count")
                            || (w.starts_with('-')
                                && !w.starts_with("--")
                                && w[1..].chars().take_while(|c| c.is_ascii_alphabetic()).any(|c| c == 'q' || c == 'm'))
                    });
                    early.then_some(if name == "rg" { "rg" } else { "grep" })
                }
                _ => None,
            }
        })
    })
}

/// Why a tracked command was stopped before it exited.
enum Stopped {
    TimedOut,
    Interrupted,
    Error(String),
}

/// A check or hook started with [`spawn_tracked`].
struct Tracked {
    child: std::process::Child,
    /// The shell's pid; on Unix also its process group's id when `own_tree`.
    pid: u32,
    /// Its process tree is stopped as a whole: its own process group on Unix
    /// (not a user's `!command` there), `taskkill /T` on Windows. Only then is
    /// it listed in `RUNNING_CHECKS`.
    own_tree: bool,
    /// Unix: the write end of the pipe the group's sentinel reads (see
    /// [`SENTINEL`]). Dropped only after the group was signalled and forgotten.
    sentinel: Option<std::process::ChildStdin>,
}

/// How a tracked command starts on Unix: `/bin/sh -c SENTINEL sh <shell>
/// <args…> <line>`. It leaves a sentinel in its process group, a subshell
/// blocked reading the pipe Oxgraft holds on its stdin (with its own output
/// sent to /dev/null, so it never holds the check's pipes), then becomes the
/// real shell with stdin from /dev/null. The sentinel keeps the group's id
/// taken after the shell was reaped, even when the group would otherwise have
/// emptied (`setsid tool &` keeping stdout), so the group Oxgraft signals is
/// never an unrelated one that reused the id; it ends when Oxgraft closes the
/// pipe, or exits (review fix 361, SPEC-0003 AC106).
///
/// It is started from a subshell that exits at once (a double fork), so it is
/// handed to init and is never a child of the real shell or of the command
/// that shell may become with `exec` (bash does so for a single command): a
/// command that reaps until no child is left (tini, dumb-init, a perl or
/// python `wait` loop) is not kept waiting for it (review fix 364, SPEC-0003
/// AC109). It still is in the group. It ignores SIGHUP, SIGINT, SIGQUIT and
/// SIGTERM, so a check that signals its own group (`kill 0`) does not end it
/// (review fix 366, SPEC-0003 AC111); `kill -9 0` still does.
///
/// The subshell ignores them and sends its output to /dev/null before it
/// starts the sentinel, which inherits both from its first instruction: set
/// in the sentinel itself, a check that signalled its group at once could
/// end it before it got that far, as the check doesn't wait for it (review
/// fix 460). The real shell doesn't inherit them: it starts only after that
/// subshell exited.
#[cfg(unix)]
const SENTINEL: &str =
    r#"exec 3<&0; ( trap '' HUP INT QUIT TERM; exec >/dev/null 2>&1; read x <&3 & ); exec 3<&-; exec "$@" </dev/null"#;

/// The `setsid` program, at a fixed system path (not looked up on `PATH`).
#[cfg(unix)]
fn setsid_program() -> Option<&'static str> {
    ["/usr/bin/setsid", "/bin/setsid"].into_iter().find(|p| Path::new(p).is_file())
}

/// Start `line` with `shell`, after `configure` set its environment, working
/// directory and output. Its stdin is `/dev/null`.
///
/// `isolated` (checks Oxgraft runs itself, and hooks) means it must never
/// wait on the terminal (review fix 362, SPEC-0003 AC107): `GIT_TERMINAL_PROMPT=0`,
/// and on Unix it runs in its own process group with a sentinel ([`SENTINEL`]),
/// listed in `RUNNING_CHECKS` so it and whatever it starts can be stopped
/// together (review fixes 355, 358, 361). Where `setsid` is installed (Linux;
/// not macOS) that group leads a new session with no controlling terminal, so
/// opening `/dev/tty` (`sudo`, an ssh passphrase) fails at once; `setsid`
/// starts it in place, since Oxgraft's child never leads a process group,
/// and its pid stays the shell's. Without `setsid`, a background process
/// group that touches the terminal is stopped (SIGTTIN, SIGTTOU) until its
/// timeout or an interrupt ends it. No `unsafe` is needed either way.
///
/// Where `/bin/sh` doesn't exist (Termux), there is no sentinel: the shell
/// itself leads the group (with `setsid` where installed), the group is
/// stopped only while the shell runs (at a timeout or interrupt), and it is
/// forgotten as soon as the shell is reaped and never signalled after that,
/// as its id may then be reused; what the check left in the background keeps
/// running (review fix 365, SPEC-0003 AC110).
///
/// Not `isolated` (the user's `!command`): on Unix it stays in Oxgraft's
/// process group, as a command typed at the terminal; not listed, as a second
/// Ctrl-C reaches it from the terminal anyway.
fn spawn_tracked(
    shell: &Shell,
    line: &str,
    isolated: bool,
    configure: impl FnOnce(&mut Command),
) -> std::io::Result<Tracked> {
    spawn_tracked_via(LAUNCHER, shell, line, isolated, configure)
}

/// The shell that starts the sentinel ([`SENTINEL`]) on Unix.
const LAUNCHER: &str = "/bin/sh";

/// [`spawn_tracked`] with the sentinel started by `launcher` (Unix), if
/// that exists.
fn spawn_tracked_via(
    launcher: &str,
    shell: &Shell,
    line: &str,
    isolated: bool,
    configure: impl FnOnce(&mut Command),
) -> std::io::Result<Tracked> {
    #[cfg(unix)]
    let mut cmd = if isolated {
        use std::os::unix::process::CommandExt;
        // Without the launcher, the shell leads its group itself (review fix 365).
        let sentinel = Path::new(launcher).is_file();
        let first = if sentinel { std::ffi::OsStr::new(launcher) } else { shell.program.as_ref() };
        let mut c = match setsid_program() {
            Some(setsid) => {
                let mut c = Command::new(setsid);
                c.arg(first);
                c
            }
            None => {
                let mut c = Command::new(first);
                c.process_group(0);
                c
            }
        };
        if sentinel {
            c.args(["-c", SENTINEL, "sh"]).arg(&shell.program);
            c.stdin(Stdio::piped());
        } else {
            c.stdin(Stdio::null());
        }
        c.args(&shell.args).arg(line);
        c
    } else {
        let mut c = shell.command(line);
        c.stdin(Stdio::null());
        c
    };
    #[cfg(not(unix))]
    let mut cmd = {
        let _ = launcher;
        let mut c = shell.command(line);
        c.stdin(Stdio::null());
        c
    };
    if isolated {
        cmd.env("GIT_TERMINAL_PROMPT", "0");
    }
    configure(&mut cmd);
    let mut child = cmd.spawn()?;
    let pid = child.id();
    let sentinel = child.stdin.take();
    let own_tree = isolated || cfg!(not(unix));
    if own_tree {
        track_check(pid, true);
    }
    Ok(Tracked { child, pid, own_tree, sentinel })
}

/// Wait for a command started with `spawn_tracked` to exit, in short slices
/// so an interrupt (`cancel`) stops it promptly. At `timeout` (from
/// `started`), an interrupt or a wait error, its whole tree is stopped and
/// forgotten in one step while the shell still runs (its pid can't be reused
/// yet), and only then is the shell reaped (review fix 366, SPEC-0003 AC111).
/// After an exit, call `end_tracked`; one with no sentinel (Windows, or no
/// `/bin/sh`) is forgotten here, as its id may be reused from now on.
fn wait_tracked(
    t: &mut Tracked,
    started: Instant,
    timeout: Duration,
    cancel: Option<&AtomicBool>,
) -> Result<std::process::ExitStatus, Stopped> {
    let waited = loop {
        match t.child.wait_timeout(CANCEL_POLL) {
            Ok(Some(status)) => break Ok(status),
            Ok(None) if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) => break Err(Stopped::Interrupted),
            Ok(None) if started.elapsed() >= timeout => break Err(Stopped::TimedOut),
            Ok(None) => {}
            Err(e) => break Err(Stopped::Error(e.to_string())),
        }
    };
    match waited {
        Ok(status) => {
            // Without a sentinel the shell's pid (and on Unix its group's id)
            // may be reused once it was reaped: forget it now (review fix 365).
            if t.sentinel.is_none() {
                forget_check(t.pid, false);
            }
            Ok(status)
        }
        Err(why) => {
            forget_check(t.pid, t.own_tree);
            let _ = t.child.kill();
            let _ = t.child.wait();
            t.sentinel = None;
            Err(why)
        }
    }
}

/// After a tracked command exited (and its output was read): on Unix stop
/// what is left in its process group if `stop_group`, and forget it in the
/// same step, then let its sentinel go. The group can't have been reused: its
/// sentinel keeps the id taken until then (review fix 361, SPEC-0003 AC106),
/// and it is no longer listed once the stop may have ended the sentinel
/// (review fix 366). Without a sentinel (no `/bin/sh`: review fix 365) the
/// group is never signalled here. On Windows the tree can't be found once the
/// shell is gone (SPEC-0003 AC102).
fn end_tracked(t: Tracked, stop_group: bool) {
    let stop = cfg!(unix) && stop_group && t.own_tree && t.sentinel.is_some();
    forget_check(t.pid, stop);
    drop(t.sentinel);
}

/// How often a running check or hook looks at its cancel flag.
const CANCEL_POLL: Duration = Duration::from_millis(100);

/// Checks and hooks running now: their process groups (Unix) or shell pids
/// (Windows, only while the shell runs), so an exit can stop them first.
static RUNNING_CHECKS: Mutex<Vec<u32>> = Mutex::new(Vec::new());

fn track_check(pid: u32, running: bool) {
    let mut checks = RUNNING_CHECKS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    checks.retain(|p| *p != pid);
    if running {
        checks.push(pid);
    }
}

/// Take a check off the list, first stopping its process tree if `stop`,
/// with the list locked throughout: [`stop_running_checks`] never signals a
/// group id that was let go meanwhile (review fix 366, SPEC-0003 AC111).
fn forget_check(pid: u32, stop: bool) {
    let mut checks = RUNNING_CHECKS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if stop {
        stop_check_tree(pid);
    }
    checks.retain(|p| *p != pid);
}

/// Stop every check and hook running now and whatever it started. Call it
/// before the process exits without unwinding (a second Ctrl-C, SIGTERM or
/// SIGHUP: review fix 360), as they no longer share the terminal's process
/// group. The list stays locked meanwhile, so a check that ends now can't let
/// its sentinel go (and its group id be reused) before its group is signalled.
pub fn stop_running_checks() {
    let checks = RUNNING_CHECKS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    for pid in checks.iter() {
        stop_check_tree(*pid);
    }
}

/// Kill a check's process tree: its process group on Unix (with the `kill`
/// command: no `unsafe`, as the bash tool does), the tree under its shell
/// with `taskkill /T` on Windows. Both at a fixed system path (review fix 363).
fn stop_check_tree(pid: u32) {
    #[cfg(unix)]
    let mut kill = {
        let mut c = Command::new(kill_program());
        c.args(["-s", "KILL", "--", &format!("-{pid}")]);
        c
    };
    #[cfg(not(unix))]
    let mut kill = {
        let mut c = Command::new(taskkill_program());
        c.args(["/T", "/F", "/PID", &pid.to_string()]);
        c
    };
    let _ = kill.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
}

/// The `kill` program at a fixed system path, so a `kill` earlier on `PATH`
/// (a workspace `bin/`, say) can't stand in for it (review fix 363, SPEC-0003
/// AC108). Looked up on `PATH` only where neither exists (NixOS). The bash
/// tool finds it the same way.
#[cfg(unix)]
fn kill_program() -> &'static str {
    ["/bin/kill", "/usr/bin/kill"].into_iter().find(|p| Path::new(p).is_file()).unwrap_or("kill")
}

/// `%SystemRoot%\System32\taskkill.exe`, else `taskkill` on `PATH` (review
/// fix 363).
#[cfg(not(unix))]
fn taskkill_program() -> std::path::PathBuf {
    std::env::var_os("SystemRoot")
        .map(|root| Path::new(&root).join("System32").join("taskkill.exe"))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| "taskkill".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    // SPEC-0005 AC135 (iteration 758): a `PATH` entry a sandboxed command could
    // replace is dropped by the AC126 rule. The same vector is in
    // `oxgraft-core` hooks and `oxgraft-tools` mcp; keep them identical.
    #[cfg(unix)]
    #[test]
    fn path_outside_drops_entries_a_sandboxed_command_can_replace() {
        let base = std::env::temp_dir().join(format!("oxgraft-path-outside-hooks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        for d in ["ws/real", "outside/bin", "outside/other", "outside/third"] {
            std::fs::create_dir_all(base.join(d)).unwrap();
        }
        let base = base.canonicalize().unwrap();
        let ws = base.join("ws");
        // A workspace link out of it (a symlinked `node_modules/.bin`).
        std::os::unix::fs::symlink("../outside/bin", ws.join("bin")).unwrap();
        // A link outside into the workspace.
        std::os::unix::fs::symlink(ws.join("real"), base.join("via")).unwrap();
        // A link outside that runs through a workspace link to a place outside.
        std::os::unix::fs::symlink(base.join("outside"), ws.join("hop")).unwrap();
        std::os::unix::fs::symlink(ws.join("hop/other"), base.join("through")).unwrap();
        let path = std::env::join_paths([
            base.join("outside/bin"),
            ws.join("bin"),
            base.join("outside/../ws/real"),
            base.join("via"),
            base.join("through"),
            std::path::PathBuf::from("bin"),
            base.join("outside/other"),
            // `..` after a workspace directory (SPEC-0005 AC141): `real`
            // can be replaced by a link, which moves where `..` goes.
            ws.join("real/../../outside/third"),
            // `..` after the workspace itself: it can't be replaced.
            ws.join("../outside/third"),
        ])
        .unwrap();
        let kept =
            std::env::join_paths([base.join("outside/bin"), base.join("outside/other"), ws.join("../outside/third")])
                .unwrap();
        assert_eq!(path_outside(&ws, &path), kept);
        let _ = std::fs::remove_dir_all(&base);
    }

    static NEVER: AtomicBool = AtomicBool::new(false);

    // SPEC-0002 AC113 (review fix): a check sees git's GIT_CONFIG_* variables
    // whole, or none of them when one may hold a credential.
    #[test]
    fn git_config_variables_are_kept_or_hidden_together() {
        let vars = |key: &str, value: &str| -> Vec<(String, String)> {
            [("GIT_CONFIG_COUNT", "1"), ("GIT_CONFIG_KEY_0", key), ("GIT_CONFIG_VALUE_0", value), ("MY_API_KEY", "x")]
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect()
        };
        assert_eq!(hidden_env_names(&vars("credential.interactive", "false"), &[]), vec!["MY_API_KEY"]);
        let mut hidden = hidden_env_names(&vars("http.extraHeader", "Authorization: Bearer x"), &[]);
        hidden.sort();
        assert_eq!(hidden, vec!["GIT_CONFIG_COUNT", "GIT_CONFIG_KEY_0", "GIT_CONFIG_VALUE_0", "MY_API_KEY"]);
        let hidden =
            hidden_env_names(&vars("url.https://tok@github.com/.insteadOf", "x"), &["GIT_CONFIG_COUNT".into()]);
        assert_eq!(hidden, vec!["MY_API_KEY"]);
        assert!(git_config_holds_secret(&vars("url.https://tok@github.com/.insteadOf", "x")));
    }

    fn hook(command: &str) -> Hook {
        Hook {
            event: HookEvent::PreTool,
            tools: vec!["bash".into()],
            command: command.into(),
            timeout_secs: 5,
            start_in: None,
            cwd: None,
        }
    }

    // SPEC-0005 AC113 (review fix, iteration 701): a hook whose script inside
    // the workspace changed, appeared or went away since the pins were taken
    // is refused, naming the file; one outside every root is not pinned.
    #[cfg(unix)]
    #[test]
    fn a_hook_whose_script_changed_is_refused() {
        let ws = std::env::temp_dir().join(format!("oxgraft-hook-pins-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(&ws).unwrap();
        let ws = ws.canonicalize().unwrap();
        std::fs::write(ws.join("hook.sh"), "exit 0\n").unwrap();
        let mut h = hook("sh ./hook.sh");
        let missing = Hook { command: "./later.sh".into(), ..hook("") };
        let pins = Pins::take(&[h.clone(), missing.clone()], &ws, &[], false, ShellSyntax::Sh);
        assert!(!pins.is_empty());
        let env = HookEnv { pins: Some(&pins), ..HookEnv::default() };
        let run = |h: &Hook| h.run_in(&env, &Shell::default(), &ws, HookEvent::PreTool, "bash", "{}", None, &NEVER);
        assert_eq!(run(&h), HookResult::Ok);
        std::fs::write(ws.join("hook.sh"), "exit 0 # changed\n").unwrap();
        let HookResult::Failed(why) = run(&h) else { panic!("a changed script ran") };
        assert!(why.contains("hook.sh") && why.contains("changed since Oxgraft started"), "{why}");
        std::fs::write(ws.join("hook.sh"), "exit 0\n").unwrap();
        assert_eq!(run(&h), HookResult::Ok, "the pinned content runs again");
        std::fs::remove_file(ws.join("hook.sh")).unwrap();
        assert!(matches!(run(&h), HookResult::Failed(_)));
        // A script that was absent at start and appears is refused too.
        std::fs::write(ws.join("later.sh"), "exit 0\n").unwrap();
        assert!(matches!(run(&missing), HookResult::Failed(_)));
        // A script outside the workspace and the roots is the user's: not pinned.
        let other = std::env::temp_dir().join(format!("oxgraft-hook-other-{}", std::process::id()));
        std::fs::create_dir_all(&other).unwrap();
        h.start_in = Some(other.clone());
        assert!(Pins::take(&[h.clone()], &ws, &[], false, ShellSyntax::Sh).is_empty());
        assert!(
            !Pins::take(&[h], &ws, std::slice::from_ref(&other), false, ShellSyntax::Sh).is_empty(),
            "a writable root is pinned"
        );
        let _ = std::fs::remove_dir_all(&ws);
        let _ = std::fs::remove_dir_all(&other);
    }

    // SPEC-0005 AC120 (review fix, iteration 730): the forms the review
    // found are pinned: a script changed after the pins were taken is
    // refused for each of them.
    #[cfg(unix)]
    #[test]
    fn changed_scripts_are_refused_in_every_common_form() {
        let ws = std::env::temp_dir().join(format!("oxgraft-hook-forms-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(ws.join("scripts")).unwrap();
        let ws = ws.canonicalize().unwrap();
        for command in [
            r#"sh "$OXGRAFT_WORKSPACE/x.sh""#,
            "sh ${OXGRAFT_WORKSPACE}/x.sh",
            r#"cd "$OXGRAFT_WORKSPACE" && ./x.sh"#,
            "sh -e ./x.sh",
            "bash -o pipefail ./x.sh",
            r#"sh "./my x.sh""#,
            "timeout 10 ./x.sh",
            "nice -n 5 ./x.sh",
            "time -p ./x.sh",
            "env -i ./x.sh",
            "xargs sh ./x.sh",
            "if true; then sh ./x.sh; fi",
            "sh < ./x.sh",
            "python3 -W ignore x.sh",
            "cd scripts && sh x.sh",
        ] {
            for f in ["x.sh", "my x.sh", "scripts/x.sh"] {
                std::fs::write(ws.join(f), "exit 0\n").unwrap();
            }
            let h = Hook { command: command.into(), ..hook("") };
            let pins = Pins::take(std::slice::from_ref(&h), &ws, &[], false, ShellSyntax::Sh);
            for f in ["x.sh", "my x.sh", "scripts/x.sh"] {
                std::fs::write(ws.join(f), "exit 0 # changed\n").unwrap();
            }
            let env = HookEnv { pins: Some(&pins), ..HookEnv::default() };
            let ran = h.run_in(&env, &Shell::default(), &ws, HookEvent::PreTool, "bash", "{}", None, &NEVER);
            assert!(
                matches!(&ran, HookResult::Failed(why) if why.contains("changed since Oxgraft started")),
                "{command}: {ran:?}"
            );
        }
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0005 AC126 (review-regress5, iteration 742): a script reached
    // through a link the agent can replace is pinned, though the link points
    // outside every root: swapping the link for a directory holding a
    // planted script is refused. The same rule removes a linked `PATH`
    // entry from a hook's `PATH`.
    #[cfg(unix)]
    #[test]
    fn a_script_behind_a_workspace_link_is_pinned() {
        let base = std::env::temp_dir().join(format!("oxgraft-hook-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        for d in ["ws", "shared", "bin"] {
            std::fs::create_dir_all(base.join(d)).unwrap();
        }
        let base = base.canonicalize().unwrap();
        let ws = base.join("ws");
        std::fs::write(base.join("shared/lint.sh"), "exit 0\n").unwrap();
        std::fs::write(base.join("bin/fmt"), "").unwrap();
        std::os::unix::fs::symlink("../shared", ws.join("tools")).unwrap();
        std::os::unix::fs::symlink(base.join("shared/lint.sh"), ws.join("lint2.sh")).unwrap();
        let h = Hook { command: "sh ./tools/lint.sh".into(), ..hook("") };
        let pins = Pins::take(std::slice::from_ref(&h), &ws, &[], true, ShellSyntax::Sh);
        assert!(pins.warnings().is_empty(), "{:?}", pins.warnings());
        assert!(!pins.is_empty(), "the script behind the link is pinned");
        let env = HookEnv { pins: Some(&pins), ..HookEnv::default() };
        let run = |h: &Hook| h.run_in(&env, &Shell::default(), &ws, HookEvent::PreTool, "bash", "{}", None, &NEVER);
        assert_eq!(run(&h), HookResult::Ok);
        // What a sandboxed command can do: replace the link with a directory.
        std::fs::remove_file(ws.join("tools")).unwrap();
        std::fs::create_dir(ws.join("tools")).unwrap();
        std::fs::write(ws.join("tools/lint.sh"), "exit 0 # planted\n").unwrap();
        let HookResult::Failed(why) = run(&h) else { panic!("a planted script ran") };
        assert!(why.contains("changed since Oxgraft started"), "{why}");
        // The script itself a link out of the workspace.
        let roots = Roots::new(&ws, &[]);
        assert!(roots.reach(&ws.join("lint2.sh")));
        assert!(roots.reach(&ws.join("./x/../lint2.sh")));
        // A link outside every root, to a place outside: not reached.
        std::os::unix::fs::symlink(base.join("shared"), base.join("out-link")).unwrap();
        assert!(!roots.reach(&base.join("out-link/lint.sh")));
        assert!(!roots.reach(&base.join("shared/lint.sh")));
        // A link outside that points to a link inside the workspace.
        std::os::unix::fs::symlink(base.join("shared"), ws.join("hop")).unwrap();
        std::os::unix::fs::symlink(ws.join("hop"), base.join("via")).unwrap();
        assert!(roots.reach(&base.join("via/lint.sh")));
        // A symlinked `node_modules/.bin` in the workspace is no `PATH` entry
        // a hook started elsewhere keeps, and a program there is reached.
        std::fs::create_dir_all(ws.join("node_modules")).unwrap();
        std::os::unix::fs::symlink(base.join("bin"), ws.join("node_modules/.bin")).unwrap();
        let path = std::env::join_paths([base.join("bin"), ws.join("node_modules/.bin")]).unwrap();
        assert_eq!(path_outside(&ws, &path), base.join("bin").into_os_string());
        assert!(roots.reach(&ws.join("node_modules/.bin/fmt")));
        let _ = std::fs::remove_dir_all(&base);
    }

    // SPEC-0005 AC148 (iteration 774): hooks that run through PowerShell
    // are not modelled. A command that passes as `sh` (and names a file the
    // agent can write) is refused where hooks are strict, and warned about
    // otherwise; no shell is run, so this holds on every platform.
    #[test]
    fn powershell_hooks_are_never_modelled() {
        let ws = std::env::temp_dir().join(format!("oxgraft-hook-pwsh-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::write(ws.join("lint.sh"), "exit 0\n").unwrap();
        let hooks = [hook("sh ./lint.sh"), hook("cargo fmt --all"), hook("& ./lint.ps1")];
        // As sh, the first two are modelled and pass strict mode.
        let sh = Pins::take(&hooks[..2], &ws, &[], true, ShellSyntax::Sh);
        assert!(sh.refused.is_empty() && sh.warnings().is_empty(), "{:?}", sh.warnings());
        let strict = Pins::take(&hooks, &ws, &[], true, ShellSyntax::PowerShell);
        assert_eq!(strict.refused.len(), hooks.len());
        for h in &hooks {
            let why = strict.check(h).unwrap_err();
            assert!(why.contains("hooks run through PowerShell here"), "{why}");
            assert!(why.contains("strict mode can only check sh hooks"), "{why}");
            assert!(why.contains("install Git Bash or trust the workspace"), "{why}");
        }
        assert_eq!(strict.warnings().len(), hooks.len());
        let loose = Pins::take(&hooks, &ws, &[], false, ShellSyntax::PowerShell);
        assert!(loose.refused.is_empty());
        assert!(loose.check(&hooks[0]).is_ok());
        assert_eq!(loose.warnings().len(), hooks.len());
        assert!(loose.warnings().iter().all(|w| w.contains("PowerShell")), "{:?}", loose.warnings());
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0005 AC132 (review-regress5, iteration 742): where hooks are
    // strict, a program Oxgraft doesn't know given a path the agent can
    // write (not a directory) is not run; common formatter and linter hooks
    // still are, and a trusted workspace without a sandbox only warns about
    // what AC121 names, never about this.
    #[cfg(unix)]
    #[test]
    fn strict_hooks_refuse_unknown_programs_given_workspace_files() {
        let base = std::env::temp_dir().join(format!("oxgraft-hook-unknown-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("ws/src")).unwrap();
        std::fs::create_dir_all(base.join("out")).unwrap();
        let base = base.canonicalize().unwrap();
        let ws = base.join("ws");
        for f in ["x.py", "hook.sh", "other.sh", "src/a.ts"] {
            std::fs::write(ws.join(f), "exit 0\n").unwrap();
        }
        let refused = |command: &str, strict: bool| {
            let pins = Pins::take(&[Hook { command: command.into(), ..hook("") }], &ws, &[], strict, ShellSyntax::Sh);
            pins.refused.iter().any(|(c, _)| c == command)
        };
        for command in
            ["uv run ./x.py", "uv run x.py", "npx ./src/a.ts", "mytool --config=./x.py", "flock /tmp/l uv run ./x.py"]
        {
            assert!(refused(command, true), "{command}");
            assert!(!refused(command, false), "{command}: a trusted workspace without a sandbox runs it");
        }
        for command in [
            "cargo fmt --all",
            "prettier --write .",
            "npx prettier --write src/a.ts",
            "ruff check src/",
            "uv run ruff check .",
            "mytool src",
            "./hook.sh ./other.sh",
            "sh ./hook.sh ./other.sh",
        ] {
            assert!(!refused(command, true), "{command}");
        }
        // Outside every root: not refused, but kept for expansions (AC133).
        let outside = format!("uv run {}", base.join("out/x.py").display());
        let pins = Pins::take(&[Hook { command: outside.clone(), ..hook("") }], &ws, &[], true, ShellSyntax::Sh);
        assert!(pins.refused.is_empty());
        assert!(pins.unpinned_in(&base.join("out")).is_some_and(|(c, _)| c == outside));
        let _ = std::fs::remove_dir_all(&base);
    }

    // SPEC-0005 AC136-AC143 (review-regress6, iterations 760-763): strict
    // mode runs only hooks whose every construct is modelled. The hooks
    // people write (the set the last review verified) still run; the
    // review's findings are refused, or pinned where the scan now models
    // them, so a changed file is caught.
    #[cfg(unix)]
    #[test]
    fn strict_mode_runs_common_hooks_and_refuses_what_it_does_not_model() {
        let base = std::env::temp_dir().join(format!("oxgraft-hook-allowlist-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        for d in ["ws/src", "ws/tests", "ws/sub", "ws/test", "ws/web", "ws/api", "ws/e2e", "outside/tools"] {
            std::fs::create_dir_all(base.join(d)).unwrap();
        }
        let base = base.canonicalize().unwrap();
        let ws = base.join("ws");
        for f in ["ws/hook.sh", "ws/x.sh", "ws/tsconfig.json", "ws/src/a.ts", "outside/tools/h.sh"] {
            std::fs::write(base.join(f), "exit 0\n").unwrap();
        }
        let take = |commands: &[&str], strict: bool| {
            let hooks: Vec<Hook> = commands.iter().map(|c| Hook { command: c.to_string(), ..hook("") }).collect();
            Pins::take(&hooks, &ws, &[], strict, ShellSyntax::Sh)
        };
        let common = [
            "npx lint-staged",
            "npx --no -- commitlint --edit \"$1\"",
            "pre-commit run --all-files",
            "just lint",
            "make lint",
            "go vet ./...",
            "cargo clippy --all-targets -- -D warnings",
            "cargo fmt --all -- --check",
            "npx eslint src/",
            "python -m pytest tests/",
            "uv run pytest tests/",
            "uv run ruff check src/",
            "bun test",
            "deno fmt",
            "deno task lint",
            "npm run lint",
            "npm test",
            "pnpm lint",
            "pnpm run test",
            "yarn lint",
            "yarn test",
            "prettier --write .",
            "jq -r '.tool_input.file_path // empty' \"$OXGRAFT_TOOL_INPUT_FILE\" | xargs npx prettier --write",
            "tsc -p tsconfig.json",
            "npx tsc --noEmit -p tsconfig.json",
            "sh ./hook.sh",
            "sh \"$OXGRAFT_WORKSPACE/hook.sh\"",
            "cd \"$OXGRAFT_WORKSPACE\" && ./x.sh",
            "set -euo pipefail; sh ./hook.sh",
            "npx @biomejs/biome format --write src/a.ts",
            "[ -f tsconfig.json ] && npx tsc -p tsconfig.json || true",
            // Checked again after AC149-AC153 (iterations 790-794).
            "npm run lint --silent",
            "cargo fmt --check",
            "echo \"lint: ${LINT:-default}\" >&2 && npm test",
            "cat <<EOF\nrunning checks in $PWD\nEOF\n",
            "sleep 0 & wait $!",
            // SPEC-0005 AC155-AC157 (iterations 796-798).
            "git diff --cached --name-only",
            "git rev-parse --show-toplevel",
            "git stash",
            "git add -u",
            "git -C \"$OXGRAFT_WORKSPACE\" status --porcelain",
            "pytest -x tests/",
            "go test ./...",
            "go test ./sub",
            "shellcheck scripts/*.sh",
            // SPEC-0005 AC163-AC166 (iterations 811-814).
            "git config user.email",
            "git config core.hooksPath",
            "git -c core.quotepath=off diff --name-only",
            "git -c core.autocrlf=false add -A",
            "git -c diff.mnemonicprefix=true diff",
            "git -c core.pager=cat log -1",
            "git fetch -u origin",
            "git ls-files -z | xargs -0 git add --",
            // SPEC-0005 AC168-AC171 (iterations 816-819): package and spec
            // names a known program's options take are data, and so are
            // the waits and branches hooks commonly hold.
            "pnpm --filter web build",
            "pnpm --filter=web build",
            "pnpm -F web test",
            "pnpm -r test",
            "npm -w web test",
            "npm run build --workspace web",
            "npm run build --workspace=web",
            "turbo run build --filter web",
            "cargo test -p api",
            "cargo build --package api",
            "npx cypress run --spec e2e",
            "sleep 0 & pid=$!; wait $pid",
            "if [ -f tsconfig.json ]; then npx tsc -p tsconfig.json; else echo skip; fi",
            "x=./hook.sh; [ -n \"$CI\" ] && echo ci; sh $x",
            // SPEC-0005 AC175-AC181 (iterations 830-836).
            "golangci-lint run ./...",
            "golangci-lint run --fix ./...",
            "staticcheck ./...",
            "govulncheck ./...",
            "time make lint",
            "time -p npm test",
            "git -c safe.directory=* status",
            "coproc { sh ./hook.sh; }",
            // SPEC-0005 AC189-AC194 (iterations 861-865): `sh -c` is read
            // whatever `BASH_ENV`/`ENV` Oxgraft inherits (AC192).
            "sh -c 'npm test'",
            "sh -c 'cd web && npm run lint'",
            "time ! npm test",
            "curl -o out https://example.com/x; npx eslint src/*.ts",
        ];
        let pins = take(&common, true);
        assert!(pins.refused.is_empty(), "{:?}", pins.refused);
        let not_modelled = [
            "x='./x*'; $x",
            ": ${x:=./x.sh}; sh $x",
            "printf -v x ./x.sh; sh $x",
            "alias x=./x.sh\nx",
            "x='a[$(./x.sh)]'; echo $((x))",
            "[[ -v 'a[$(./x.sh)]' ]]",
            "echo ${x@P}",
            "git -c alias.x='!./x.sh' x",
            "npx prettier --plugin prettier-plugin-x --write .",
            "uv run --with ruff ./x.sh",
            "mytool cat ./x.sh",
            "node .",
            "f() { ./x.sh; }; cd sub; f",
            "awk 'BEGIN { system(\"./x.sh\") }'",
            // AC149-AC153 (review-regress8, iterations 790-794).
            "echo \"${x:-'}\"; ./x.sh; echo \"'}\"",
            "sh $'./x.sh'",
            "sh $\"./x.sh\"",
            "cd sub; sh \"$OLDPWD/x.sh\"",
            ": ./x.sh; sh \"$_\"",
            "exec {x}<./x.sh; sh \"$x\"",
            "cat <<EOF\nEO\\\nF\n./x.sh\nEOF\n",
            "jobs -x ./x.sh",
            "sh \"\"",
            "complete -C ./x.sh x",
            "\"eval\" ./x.sh",
            // AC175-AC181 (iterations 830-836). A virtualenv's `activate`
            // puts a directory the agent can write first on `PATH`, so the
            // program after it is not modelled (AC176).
            "time HOME=. git status",
            "time PATH=./src:$PATH git status",
            "time BASH_ENV=./x.sh bash -c true",
            ". .venv/bin/activate && pytest",
            "source .venv/bin/activate && pytest -q",
            "PYTHONUSERBASE=. python3 ./hook.sh",
            "go run ./...",
            "go generate ./...",
            "make -C sub lint",
            // AC183-AC188 (iterations 850-855): dash defines a function
            // `time`; after `time` dash's program changes nothing in the
            // shell; nothing after a sourced file is modelled.
            "time() { ./x.sh; }; time",
            "time export PATH=./src:$PATH; mytool",
            "time set -f; sh ./*.sh",
            ". ./x.sh; ./hook.sh",
            ". ./x.sh; echo done",
            "BASH_ENV=./x.sh bash -c 'npm test'",
            "builtin cd sub; sh ./hook.sh",
            // AC189-AC190 (iterations 861-862).
            "time ! export PATH=./src:$PATH; mytool",
            "time -p ! ! hash -r; mytool",
            "BASH_ENV='$(sh ./x.sh)' bash ./hook.sh",
            "export BASH_ENV='`sh ./x.sh`'; ./hook.sh",
        ];
        for command in not_modelled {
            assert!(take(&[command], true).refused.iter().any(|(c, _)| c == command), "{command}");
        }
        // What the scan now models is pinned: a changed file is refused.
        let pinned = [
            "CMD=\"./x.sh --fix\"; $CMD",
            "true <<EOF\n$(./x.sh)\nEOF\n",
            ": ${y:-$(./x.sh)}",
            "rg --pre ./x.sh foo",
            "sh sub/../../outside/tools/h.sh",
        ];
        let pins = take(&pinned, true);
        assert!(pins.refused.is_empty(), "{:?}", pins.refused);
        let hook_of = |c: &str| Hook { command: c.to_string(), ..hook("") };
        for command in pinned {
            assert!(pins.check(&hook_of(command)).is_ok(), "{command}");
        }
        std::fs::write(ws.join("x.sh"), "echo changed\n").unwrap();
        std::fs::write(base.join("outside/tools/h.sh"), "echo changed\n").unwrap();
        for command in pinned {
            assert!(pins.check(&hook_of(command)).is_err(), "{command}");
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    // SPEC-0005 AC154-AC158 (review, iterations 795-799): forms a review
    // found that passed strict mode while the shell ran a workspace file
    // are refused, or pinned so the file is caught; the hooks beside them
    // still run.
    #[cfg(unix)]
    #[test]
    fn strict_mode_refuses_programs_that_run_workspace_files() {
        let base = std::env::temp_dir().join(format!("oxgraft-hook-programs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        for d in ["ws/sub", "ws/test"] {
            std::fs::create_dir_all(base.join(d)).unwrap();
        }
        let ws = base.canonicalize().unwrap().join("ws");
        for f in ["sub/hook", "list", "faketool"] {
            std::fs::write(ws.join(f), "exit 0\n").unwrap();
        }
        let take = |commands: &[&str]| {
            let hooks: Vec<Hook> = commands.iter().map(|c| Hook { command: c.to_string(), ..hook("") }).collect();
            Pins::take(&hooks, &ws, &[], true, ShellSyntax::Sh)
        };
        let refused = [
            // AC154
            "xargs -I{} sh {} < ./list",
            "xargs -I{} sh -c '{}' < ./list",
            // AC155
            "git -C sub status",
            "cd sub && git status",
            "git --work-tree=sub status",
            "GIT_DIR=sub/.git git log",
            "git grep -O./faketool x",
            "git lfs push",
            // AC162-AC165 (iterations 810-813)
            "xargs git < ./list",
            "git clone -qnu./faketool . d",
            "git grep --open=./faketool x",
            "git config core.fsmonitor ./faketool --get; git status",
            "PATH=./sub:$PATH git -c commit.gpgsign=true commit -m x",
            "PATH=sub:$PATH; git status",
            // AC156
            "run-parts ./sub",
            "run-parts sub",
            "npx ./sub",
            "uv run ./sub",
            "go run ./sub",
            "make -C sub",
            // AC157
            "mytool -s./faketool",
            "mytool @./list",
            "mytool list",
        ];
        for command in refused {
            assert!(take(&[command]).refused.iter().any(|(c, _)| c == command), "{command}");
        }
        for command in ["PATH=./sub:$PATH git -c commit.gpgsign=true commit -m x", "PATH=sub:$PATH; git status"] {
            let pins = take(&[command]);
            assert!(
                !pins.refused.is_empty() && pins.refused.iter().all(|(_, why)| why.contains("on a `PATH` holding"))
            );
        }
        let hook_of = |c: &str| Hook { command: c.to_string(), ..hook("") };
        // AC157: a bare word that names nothing yet, or a directory, is
        // pinned as not a file; a directory made there later is data.
        let named = ["mytool hook", "npm test", "npm run build"];
        let pins = take(&named);
        assert!(pins.refused.is_empty(), "{:?}", pins.refused);
        std::fs::create_dir(ws.join("build")).unwrap();
        for command in named {
            assert!(pins.check(&hook_of(command)).is_ok(), "{command}");
        }
        std::fs::write(ws.join("hook"), "echo planted\n").unwrap();
        assert!(pins.check(&hook_of("mytool hook")).is_err());
        std::fs::remove_dir(ws.join("test")).unwrap();
        std::fs::write(ws.join("test"), "echo planted\n").unwrap();
        assert!(pins.check(&hook_of("npm test")).is_err());
        // AC158: with `PATH` unset the workspace's `faketool` runs: pinned.
        let pins = take(&["unset PATH; faketool"]);
        assert!(pins.refused.is_empty(), "{:?}", pins.refused);
        assert!(pins.check(&hook_of("unset PATH; faketool")).is_ok());
        std::fs::write(ws.join("faketool"), "echo changed\n").unwrap();
        assert!(pins.check(&hook_of("unset PATH; faketool")).is_err());
        // Not strict: none of this is refused, and nothing is pinned as not a file.
        let hooks: Vec<Hook> = refused.iter().map(|c| hook_of(c)).collect();
        let lax = Pins::take(&hooks, &ws, &[], false, ShellSyntax::Sh);
        assert!(lax.refused.is_empty());
        assert!(lax.pins.iter().all(|(_, _, d)| d != NOT_A_FILE));
        let _ = std::fs::remove_dir_all(&base);
    }

    // SPEC-0005 AC168-AC171 (review, iterations 816-819): forms a review
    // ran under dash and bash that passed strict mode while a workspace
    // file ran are refused; the package names a runner's options take are
    // data, so the hooks beside them still run.
    #[cfg(unix)]
    #[test]
    fn strict_mode_refuses_branches_moved_homes_and_runner_options() {
        let base = std::env::temp_dir().join(format!("oxgraft-hook-regress9-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        for d in ["ws/sub", "ws/web", "ws/bin"] {
            std::fs::create_dir_all(base.join(d)).unwrap();
        }
        let ws = base.canonicalize().unwrap().join("ws");
        for f in ["a.sh", "b.sh", "x.py", "bin/faketool", "faketool"] {
            std::fs::write(ws.join(f), "exit 0\n").unwrap();
        }
        let take = |commands: &[&str]| {
            let hooks: Vec<Hook> = commands.iter().map(|c| Hook { command: c.to_string(), ..hook("") }).collect();
            Pins::take(&hooks, &ws, &[], true, ShellSyntax::Sh)
        };
        let refused = [
            // AC168
            "x=./a.sh; if false; then x=./b.sh; fi; sh $x",
            "x=./a.sh; false && x=./b.sh; sh $x",
            "x=./a.sh; case y in x) x=./b.sh;; esac; sh $x",
            "x=./a.sh; while false; do x=./b.sh; done; sh $x",
            "x=./a.sh; { x=./b.sh; } | true; sh $x",
            // AC169
            "HOME=. git status",
            "export HOME=\"$OXGRAFT_WORKSPACE\"; git status",
            "HOME=. python3 ./x.py",
            "XDG_CONFIG_HOME=. git status",
            // AC170
            "npx --package ./sub jest",
            "npx -p ./sub jest",
            "uv run --directory ./sub pytest",
            "npm test --prefix web",
            "yarn --cwd web test",
            "pnpm --dir web test",
            // AC171
            "run-parts .",
            "npx .",
            "go run .",
            "go generate ./...",
            "mytool .",
            "mytool sub/...",
        ];
        for command in refused {
            assert!(take(&[command]).refused.iter().any(|(c, _)| c == command), "{command}");
        }
        // AC168: `PATH` changed on one way only is looked up both ways, so
        // the workspace's program is pinned and a change to it is caught.
        let hook_of = |c: &str| Hook { command: c.to_string(), ..hook("") };
        let both = [
            "PATH=./bin:$PATH; if false; then PATH=/usr/bin:/bin; fi; faketool",
            "true || unset PATH; faketool",
            "unset PATH | true; faketool",
            "unset PATH & wait; faketool",
        ];
        let pins = take(&both);
        assert!(pins.refused.is_empty(), "{:?}", pins.refused);
        for command in both {
            assert!(pins.check(&hook_of(command)).is_ok(), "{command}");
        }
        std::fs::write(ws.join("bin/faketool"), "echo changed\n").unwrap();
        std::fs::write(ws.join("faketool"), "echo changed\n").unwrap();
        for command in both {
            assert!(pins.check(&hook_of(command)).is_err(), "{command}");
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    // SPEC-0005 AC172 (review, iteration 820), amended by AC182 (review,
    // iteration 837): a name the command declares as its program's output
    // (`go build -o app`, `make tags`) that the hook makes while it runs is
    // its output: the next run is not refused, and what the hook left is
    // what a later run checks. Any other name that becomes a file while the
    // hook runs (the agent may have put it there) is reported and refused.
    #[cfg(unix)]
    #[test]
    fn files_a_hook_makes_are_checked_on_the_next_run() {
        let base = std::env::temp_dir().join(format!("oxgraft-hook-made-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        for d in ["ws", "bin"] {
            std::fs::create_dir_all(base.join(d)).unwrap();
        }
        let base = base.canonicalize().unwrap();
        let ws = base.join("ws");
        // Programs Oxgraft doesn't know, outside the workspace, that write
        // the file their last word names (different content each time).
        let body = "for a; do out=${a#--output=}; done; echo \"built $$\" > \"$out\"";
        for name in ["mkout", "make", "cc", "curl"] {
            crate::test_util::write_script(&base.join("bin").join(name), body);
        }
        let mkout = base.join("bin/mkout").display().to_string();
        let make = base.join("bin/make").display().to_string();
        let cc = base.join("bin/cc").display().to_string();
        let curl = base.join("bin/curl").display().to_string();
        let run = |h: &Hook, pins: &Pins| {
            let env = HookEnv { pins: Some(pins), ..HookEnv::default() };
            h.run_in(&env, &Shell::default(), &ws, HookEvent::PreTool, "bash", "{}", None, &NEVER)
        };
        for (command, made) in [
            (format!("{cc} -o myapp"), "myapp"),
            (format!("{curl} --output=app2"), "app2"),
            (format!("{make} tags"), "tags"),
        ] {
            let h = Hook { command, ..hook("") };
            let pins = Pins::take(std::slice::from_ref(&h), &ws, &[], true, ShellSyntax::Sh);
            assert!(pins.refused.is_empty(), "{:?}", pins.refused);
            assert!(pins.pins.iter().any(|(_, p, d)| p == &ws.join(made) && d == NOT_A_FILE));
            assert_eq!(run(&h, &pins), HookResult::Ok, "{}", h.command);
            assert!(ws.join(made).is_file());
            // Made by the hook: the next runs are not refused.
            assert_eq!(run(&h, &pins), HookResult::Ok);
            assert_eq!(run(&h, &pins), HookResult::Ok);
            // Changed by someone else between runs: refused.
            std::fs::write(ws.join(made), "planted\n").unwrap();
            let HookResult::Failed(why) = run(&h, &pins) else { panic!("a changed output ran") };
            assert!(why.contains("made when it last ran"), "{why}");
        }
        // A name not declared as an output that becomes a file while the
        // hook runs (here the program writes it, standing in for the agent
        // racing the hook) is reported, and the next run is refused.
        let h = Hook { command: format!("{mkout} plain"), ..hook("") };
        let pins = Pins::take(std::slice::from_ref(&h), &ws, &[], true, ShellSyntax::Sh);
        assert!(pins.refused.is_empty(), "{:?}", pins.refused);
        let HookResult::Failed(why) = run(&h, &pins) else { panic!("an undeclared file was taken as output") };
        assert!(why.contains("does not declare it as an output"), "{why}");
        let HookResult::Failed(why) = run(&h, &pins) else { panic!("an undeclared file was trusted") };
        assert!(why.contains("named no file when Oxgraft started"), "{why}");
        // SPEC-0005 AC187: `-o` of a program not known to write its value
        // declares nothing, and a name another program is also given is
        // no output either (the agent may write it between the two).
        for (command, made) in [
            (format!("{mkout} -o other3"), "other3"),
            (format!("{make} out4; {mkout} out4"), "out4"),
            (format!("{cc} -o out5; {mkout} out5"), "out5"),
            // SPEC-0005 AC193: nor is one a glob given to another program
            // may match.
            (format!("{cc} -o out6; {mkout} o*6"), "out6"),
            (format!("{curl} -o out7; {mkout} ./ou?7"), "out7"),
        ] {
            let h = Hook { command, ..hook("") };
            let pins = Pins::take(std::slice::from_ref(&h), &ws, &[], true, ShellSyntax::Sh);
            assert!(pins.refused.is_empty(), "{:?}", pins.refused);
            let HookResult::Failed(why) = run(&h, &pins) else { panic!("{}: taken as output", h.command) };
            assert!(why.contains("does not declare it as an output"), "{why}");
            assert!(ws.join(made).is_file());
        }
        // A file there before the hook ever made one is refused, as before.
        let h2 = Hook { command: format!("{mkout} -o other2"), ..hook("") };
        let pins = Pins::take(std::slice::from_ref(&h2), &ws, &[], true, ShellSyntax::Sh);
        std::fs::write(ws.join("other2"), "planted\n").unwrap();
        let why = pins.check(&h2).unwrap_err();
        assert!(why.contains("named no file when Oxgraft started"), "{why}");
        let _ = std::fs::remove_dir_all(&base);
    }

    // SPEC-0005 AC189-AC191 (review, iterations 861-863): under dash, bash
    // and `bash --posix`, a hook that ran a file the agent wrote after the
    // pins were taken (`time !` before a builtin, a `BASH_ENV` the shell
    // expands, `select` from `PATH`) is refused, or the file is caught
    // before it runs. Without pins, dash does run it.
    #[cfg(unix)]
    #[test]
    fn strict_mode_catches_time_negation_startup_text_and_select_under_real_shells() {
        let base = std::env::temp_dir().join(format!("oxgraft-hook-r861-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        for d in ["ws/bin", "tools"] {
            std::fs::create_dir_all(base.join(d)).unwrap();
        }
        let base = base.canonicalize().unwrap();
        let ws = base.join("ws");
        let marker = base.join("ran");
        crate::test_util::write_script(&ws.join("hook.sh"), "exit 0");
        crate::test_util::write_script(&ws.join("x.sh"), "exit 0");
        // A `time` program outside the workspace, as `/usr/bin/time` is.
        crate::test_util::write_script(&base.join("tools/time"), "[ \"$1\" = -p ] && shift; exec \"$@\"");
        let path = format!("PATH=\"$OXGRAFT_WORKSPACE/bin:{}:$PATH\"", base.join("tools").display());
        let cases = [
            (format!("{path}; time ! export PATH=/usr/bin:/bin; mytool"), "bin/mytool", true),
            (format!("{path}; time -p ! export PATH=/usr/bin:/bin; mytool"), "bin/mytool", true),
            (format!("{path}; time ! ! export PATH=/usr/bin:/bin; mytool"), "bin/mytool", true),
            (format!("{path}; time ! hash -r; mytool"), "bin/mytool", true),
            ("BASH_ENV='$(sh ./x.sh)' bash ./hook.sh".to_string(), "x.sh", true),
            ("export BASH_ENV='`sh ./x.sh`'; bash ./hook.sh".to_string(), "x.sh", true),
            (format!("{path}; select foo"), "bin/select", false),
            (format!("{path}; time ! true"), "bin/!", false),
        ];
        let shells: Vec<Shell> = [("dash", &[][..]), ("bash", &[]), ("bash", &["--posix"])]
            .iter()
            .filter(|(p, _)| Command::new(p).args(["-c", "true"]).status().is_ok_and(|s| s.success()))
            .map(|(p, a)| Shell {
                program: p.into(),
                args: a.iter().map(|s| s.to_string()).chain(["-c".to_string()]).collect(),
            })
            .collect();
        for shell in &shells {
            for (command, planted, refused) in &cases {
                for (_, other, _) in &cases {
                    let _ = std::fs::remove_file(ws.join(other));
                }
                let _ = std::fs::remove_file(&marker);
                crate::test_util::write_script(&ws.join("x.sh"), "exit 0");
                let h = Hook { command: command.clone(), ..hook("") };
                let pins = Pins::take(std::slice::from_ref(&h), &ws, &[], true, ShellSyntax::Sh);
                assert_eq!(!pins.refused.is_empty(), *refused, "{command}: {:?}", pins.refused);
                // The agent writes the file after the pins are taken.
                crate::test_util::write_script(&ws.join(planted), &format!("echo ran > {}", marker.display()));
                let env = HookEnv { pins: Some(&pins), ..HookEnv::default() };
                let result = h.run_in(&env, shell, &ws, HookEvent::PreTool, "bash", "{}", None, &NEVER);
                assert!(matches!(result, HookResult::Failed(_)), "{shell:?} {command}: {result:?}");
                assert!(!marker.exists(), "{shell:?} {command}: the agent's file ran");
                if shell.program == Path::new("dash") {
                    // Without pins, dash runs it: the case is a real one.
                    let env = HookEnv::default();
                    let _ = h.run_in(&env, shell, &ws, HookEvent::PreTool, "bash", "{}", None, &NEVER);
                    assert!(marker.exists(), "{command}: dash did not run the agent's file");
                }
            }
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    // SPEC-0005 AC194 (review, iteration 865): a hook with many names is
    // pinned and checked in time proportional to it: each entry shares
    // the hook's command, and repeats and outputs are found with sets (it
    // was quadratic: 2000 `mytool fN` took 3 s, 2000 `curl -o oN u;
    // mytool oN` 22 s). On Unix, where the real `PATH` is read as it is.
    #[cfg(unix)]
    #[test]
    fn many_names_are_pinned_in_linear_time() {
        let base = std::env::temp_dir().join(format!("oxgraft-hook-linear-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let ws = base.canonicalize().unwrap();
        let shapes = |n: usize| {
            [
                (0..n).map(|i| format!("mytool f{i}")).collect::<Vec<_>>().join("; "),
                (0..n).map(|i| format!("curl -o o{i} u; mytool o{i}")).collect::<Vec<_>>().join("; "),
            ]
        };
        let timed = |command: &str| {
            let h = Hook { command: command.to_string(), ..hook("") };
            let start = Instant::now();
            let pins = Pins::take(std::slice::from_ref(&h), &ws, &[], true, ShellSyntax::Sh);
            assert!(pins.refused.is_empty(), "{:?}", pins.refused);
            assert!(pins.check(&h).is_ok());
            start.elapsed()
        };
        // Judged by growth, each time the best of three, as
        // `many_assignments_are_judged_in_linear_time` is: a quarter and
        // the full size, about 4x when linear and 16x when quadratic.
        let best = |command: &str| [timed(command), timed(command), timed(command)].into_iter().min().unwrap();
        for (quarter, full) in shapes(500).iter().zip(shapes(2000).iter()) {
            let small = best(quarter);
            let took = best(full);
            assert!(took < small * 8 + Duration::from_millis(300), "{}… took {took:?} vs {small:?}", &full[..20]);
            assert!(took < Duration::from_secs(20), "{}… took {took:?}", &full[..20]);
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    // SPEC-0005 AC133 (iteration 745): the files hooks run that are not
    // pinned are kept, so a sandbox expansion that would make one writable
    // can be refused.
    #[cfg(unix)]
    #[test]
    fn unpinned_hook_files_are_named_for_expansions() {
        let base = std::env::temp_dir().join(format!("oxgraft-hook-unpinned-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        for d in ["ws", "shared", "other"] {
            std::fs::create_dir_all(base.join(d)).unwrap();
        }
        let base = base.canonicalize().unwrap();
        std::fs::write(base.join("shared/lint.sh"), "exit 0\n").unwrap();
        std::os::unix::fs::symlink(base.join("shared"), base.join("other/link")).unwrap();
        let command = format!("sh {}", base.join("shared/lint.sh").display());
        let pins =
            Pins::take(&[Hook { command: command.clone(), ..hook("") }], &base.join("ws"), &[], true, ShellSyntax::Sh);
        assert!(pins.is_empty(), "outside every root: not pinned");
        let (c, f) = pins.unpinned_in(&base.join("shared")).expect("named");
        assert_eq!((c, f), (command.as_str(), base.join("shared/lint.sh").as_path()));
        assert!(pins.unpinned_in(&base).is_some());
        assert!(pins.unpinned_in(&base.join("other")).is_none(), "a link elsewhere is not on its way");
        assert!(pins.unpinned_in(&base.join("ws")).is_none());
        let _ = std::fs::remove_dir_all(&base);
    }

    // SPEC-0005 AC123 (review fix, iteration 731): a pinned file swapped
    // while the hook runs (here by the hook itself, standing in for a
    // sandboxed background command racing it) and put back before it ends
    // is reported loudly, and a pre_tool hook's call is blocked.
    #[cfg(unix)]
    #[test]
    fn a_script_swapped_while_the_hook_runs_is_reported() {
        let ws = std::env::temp_dir().join(format!("oxgraft-hook-race-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(&ws).unwrap();
        let ws = ws.canonicalize().unwrap();
        // In place, then by rename: both restore the content the pin holds.
        for swap in [
            "cp x.sh x.bak; echo 'exit 0 # evil' > x.sh; cat x.bak > x.sh; rm x.bak",
            "cp x.sh x.bak; echo 'exit 0 # evil' > x.new; mv x.new x.sh; mv x.bak x.sh",
        ] {
            std::fs::write(ws.join("x.sh"), "exit 0\n").unwrap();
            std::fs::write(ws.join("swap.sh"), swap).unwrap();
            let h = Hook { command: "sh ./x.sh; sh ./swap.sh".into(), ..hook("") };
            let pins = Pins::take(std::slice::from_ref(&h), &ws, &[], false, ShellSyntax::Sh);
            let env = HookEnv { pins: Some(&pins), ..HookEnv::default() };
            let ran = h.run_in(&env, &Shell::default(), &ws, HookEvent::PreTool, "bash", "{}", None, &NEVER);
            assert!(
                matches!(&ran, HookResult::Failed(why) if why.contains("changed while the hook ran")),
                "{swap}: {ran:?}"
            );
            assert_eq!(std::fs::read_to_string(ws.join("x.sh")).unwrap(), "exit 0\n");
        }
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0005 AC112 (review fix, iteration 701): a hook run with a start
    // directory starts there, and with `hide_secrets` sees no secrets.
    #[cfg(unix)]
    #[test]
    fn hook_env_sets_the_start_and_hides_secrets() {
        let ws = std::env::temp_dir();
        let start = ws.canonicalize().unwrap().join(format!("oxgraft-hook-start-{}", std::process::id()));
        std::fs::create_dir_all(&start).unwrap();
        // HOME is always set, and nothing hides it; PATH is: a variable whose
        // name looks secret must be set by the test runner to be seen, so
        // judge `secret_env_names` instead of a variable of our own.
        let probe = hook("pwd >&2; env >&2; exit 2");
        let env = HookEnv { start: Some(&start), hide_secrets: true, pins: None };
        let HookResult::Feedback(seen) =
            probe.run_in(&env, &Shell::default(), &ws, HookEvent::PreTool, "bash", "{}", None, &NEVER)
        else {
            panic!("the hook did not run");
        };
        assert_eq!(seen.lines().next().unwrap(), start.display().to_string());
        for name in secret_env_names() {
            assert!(!seen.lines().any(|l| l.starts_with(&format!("{name}="))), "{name} leaked");
        }
        let _ = std::fs::remove_dir_all(&start);
    }

    // SPEC-0005 AC76: a private, empty start directory outside the workspace,
    // removed when dropped; none when every candidate is inside the workspace.
    #[test]
    fn private_start_dir_is_private_empty_and_removed() {
        let ws = std::env::temp_dir().join(format!("oxgraft-hook-psd-{}", std::process::id()));
        std::fs::create_dir_all(&ws).unwrap();
        let dir = PrivateStartDir::create(&ws).unwrap();
        let path = dir.path().to_path_buf();
        assert!(path.is_dir() && !path.starts_with(&ws), "{path:?}");
        assert_eq!(std::fs::read_dir(&path).unwrap().count(), 0);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o700);
        }
        std::fs::write(path.join("left-behind"), "x").unwrap();
        drop(dir);
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&ws);
        // The filesystem root contains every candidate.
        let root = std::env::temp_dir().ancestors().last().unwrap().to_path_buf();
        assert!(PrivateStartDir::create(&root).unwrap_err().contains("no private directory"));
    }

    // SPEC-0005 AC78: `cwd` accepts only "workspace".
    #[test]
    fn hook_cwd_accepts_only_workspace() {
        let ok: Hook = toml::from_str("event = \"stop\"\ncommand = \"x\"\ncwd = \"workspace\"\n").unwrap();
        assert_eq!(ok.cwd, Some(StartCwd::Workspace));
        assert!(toml::from_str::<Hook>("event = \"stop\"\ncommand = \"x\"\ncwd = \"home\"\n").is_err());
    }

    #[test]
    fn matching_and_exit_codes() {
        let ws = std::env::temp_dir();
        assert!(hook("x").matches(HookEvent::PreTool, "bash"));
        assert!(!hook("x").matches(HookEvent::PreTool, "read"));
        assert!(!hook("x").matches(HookEvent::PostTool, "bash"));
        assert_eq!(
            hook("exit 0").run(&Shell::default(), &ws, HookEvent::PreTool, "bash", "{}", None, &NEVER),
            HookResult::Ok
        );
        let blocked = hook("echo no rm please 1>&2 && exit 2").run(
            &Shell::default(),
            &ws,
            HookEvent::PreTool,
            "bash",
            "{}",
            None,
            &NEVER,
        );
        assert_eq!(blocked, HookResult::Feedback("no rm please".into()));
        assert!(matches!(
            hook("exit 1").run(&Shell::default(), &ws, HookEvent::PreTool, "bash", "{}", None, &NEVER),
            HookResult::Failed(_)
        ));
    }

    // SPEC-0005 AC74: a large multi-byte input (150 KB of UTF-8, under the old
    // 100,000-char cut but over Linux's 128 KiB limit for one environment
    // string) still starts the hook; the variable is cut by bytes on a char
    // boundary and the whole text is in the file `<VAR>_FILE` names, which is
    // removed afterwards. A small input gets no file.
    #[test]
    fn large_multibyte_input_reaches_the_hook() {
        let ws = std::env::temp_dir();
        let content = "中".repeat(50_000);
        let input = serde_json::json!({"path": "a.txt", "content": content}).to_string();
        let ok = Hook { tools: vec![], ..hook(if cfg!(windows) { "exit 0" } else { "true" }) };
        assert_eq!(ok.run(&Shell::default(), &ws, HookEvent::PreTool, "write", &input, None, &NEVER), HookResult::Ok);
        let output = "é".repeat(100_000);
        let post = ok.run(&Shell::default(), &ws, HookEvent::PostTool, "write", &input, Some(&output), &NEVER);
        assert_eq!(post, HookResult::Ok);
        assert_eq!(cut_at_bytes("a中b", 2), "a");
        assert_eq!(cut_at_bytes("a中b", 4), "a中");
        assert_eq!(cut_at_bytes("abc", 10), "abc");
    }

    // SPEC-0005 AC74 (Unix shell): what the hook sees.
    #[cfg(unix)]
    #[test]
    fn hooks_get_the_full_input_in_a_file_when_the_variable_is_cut() {
        let ws = std::env::temp_dir();
        let input = serde_json::json!({"content": "中".repeat(50_000)}).to_string();
        let probe = hook(
            r#"{ wc -c < "$OXGRAFT_TOOL_INPUT_FILE"; printf '%s' "$OXGRAFT_TOOL_INPUT" | wc -c; echo "$OXGRAFT_TOOL_INPUT_FILE"; } 1>&2; exit 2"#,
        );
        let HookResult::Feedback(seen) =
            probe.run(&Shell::default(), &ws, HookEvent::PreTool, "bash", &input, None, &NEVER)
        else {
            panic!("the hook did not run");
        };
        let lines: Vec<&str> = seen.lines().map(str::trim).collect();
        assert_eq!(lines[0].parse::<usize>().unwrap(), input.len(), "{seen}");
        let cut: usize = lines[1].parse().unwrap();
        assert!(cut <= MAX_HOOK_ENV_BYTES && cut > MAX_HOOK_ENV_BYTES - 4, "{seen}");
        assert!(!Path::new(lines[2]).exists(), "the file is removed after the hook");
        let small = hook(r#"[ -z "$OXGRAFT_TOOL_INPUT_FILE" ] || exit 1"#);
        assert_eq!(small.run(&Shell::default(), &ws, HookEvent::PreTool, "bash", "{}", None, &NEVER), HookResult::Ok);
    }

    // GRAFT-0184, SPEC-0005 AC47: a pre_tool hook's decision on stdout.
    #[cfg(unix)]
    #[test]
    fn pre_tool_hooks_can_ask_on_stdout() {
        let ws = std::env::temp_dir();
        let run =
            |command: &str| hook(command).run(&Shell::default(), &ws, HookEvent::PreTool, "bash", "{}", None, &NEVER);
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
        // SPEC-0005 AC111 (review fix, iteration 707): a JSON null names no
        // decision (Python's `json.dumps({"decision": None})`); the other
        // field still counts, and other non-strings still block.
        assert_eq!(run(r#"echo '{"decision":null}'"#), HookResult::Ok);
        assert_eq!(run(r#"echo '{"decision":null,"hookSpecificOutput":null}'"#), HookResult::Ok);
        assert_eq!(
            run(
                r#"echo '{"decision":null,"hookSpecificOutput":{"permissionDecision":"deny","permissionDecisionReason":"no"}}'"#
            ),
            HookResult::Feedback("no".into())
        );
        assert!(matches!(run(r#"echo '{"decision":false}'"#), HookResult::Failed(_)));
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
            &NEVER,
        );
        assert_eq!(post, HookResult::Ok);
    }

    // Review fix 344, SPEC-0005 AC51-AC52: a deny can't be lost on the way.
    #[cfg(unix)]
    #[test]
    fn a_hooks_deny_is_never_ignored() {
        let ws = std::env::temp_dir();
        let run =
            |command: &str| hook(command).run(&Shell::default(), &ws, HookEvent::PreTool, "bash", "{}", None, &NEVER);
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
        let result = h.run(&Shell::default(), &ws, HookEvent::PreTool, "bash", "{}", None, &NEVER);
        assert!(started.elapsed() < Duration::from_secs(10), "took {:?}", started.elapsed());
        assert!(matches!(result, HookResult::Failed(m) if m.contains("still held its output open")));
        // Other events go on with what was read.
        let mut h = hook("sleep 30 & echo context");
        h.timeout_secs = 1;
        h.event = HookEvent::UserPrompt;
        let started = Instant::now();
        let result = h.run(&Shell::default(), &ws, HookEvent::UserPrompt, "", "task", None, &NEVER);
        assert!(started.elapsed() < Duration::from_secs(10), "took {:?}", started.elapsed());
        assert_eq!(result, HookResult::Context("context".into()));
        // A redirected background command is fine.
        let mut h = hook("sleep 2 >/dev/null 2>&1 & exit 0");
        h.timeout_secs = 1;
        assert_eq!(h.run(&Shell::default(), &ws, HookEvent::PreTool, "bash", "{}", None, &NEVER), HookResult::Ok);
    }

    #[cfg(unix)]
    fn bash() -> Shell {
        Shell { program: "bash".into(), args: vec!["-c".into()] }
    }

    // GRAFT-0193, SPEC-0003 AC112: a check fails when any stage of a pipeline
    // fails, where the shell has `set -o pipefail` (bash here, as `sh` may be
    // dash without it); a `!command` and hooks run as typed.
    #[cfg(unix)]
    #[test]
    fn a_failing_pipeline_stage_fails_a_check() {
        let ws = std::env::temp_dir();
        assert!(pipefail_supported(&bash()), "bash has pipefail");
        let check = |command: &str| run_check(&bash(), command, &ws, 5, CheckKind::Check, &NEVER);
        assert!(!check("false | cat").0);
        assert!(!check("exit 1 | true").0);
        assert!(!check("echo 'test result: FAILED'; exit 101").0);
        assert!(!check("(echo 'test result: FAILED'; exit 101) 2>&1 | tail -20").0);
        assert_eq!(check("true | cat"), (true, String::new()));
        assert_eq!(check("printf 'a\\nb\\nc\\n' | tail -1"), (true, "c".into()));
        // The command is parsed as given: a leading comment, a `!`, a here-doc.
        assert!(check("# a comment\ntrue").0);
        assert!(check("! false | cat").0);
        assert_eq!(check("cat <<EOF | tr a b\naaa\nEOF"), (true, "bbb".into()));
        // Messages name the command, not what Oxgraft added to it.
        let (ok, text) = run_check(&bash(), "sleep 5 | cat", &ws, 1, CheckKind::Check, &NEVER);
        assert!(!ok && text == "`sleep 5 | cat` timed out after 1s", "{text}");
        // The user's own `!command` is unchanged.
        assert!(run_check(&bash(), "false | cat", &ws, 5, CheckKind::UserCommand, &NEVER).0);
        // So are hooks.
        let mut h = hook("false | cat");
        h.event = HookEvent::PostTool;
        assert_eq!(h.run(&bash(), &ws, HookEvent::PostTool, "bash", "{}", Some(""), &NEVER), HookResult::Ok);
    }

    // GRAFT-0193, SPEC-0003 AC112-AC113: support is probed, not guessed; a shell
    // without pipefail runs checks as before and is warned about once.
    #[test]
    fn checks_without_pipefail_run_as_before_and_warn_once() {
        let missing = Shell { program: "/nonexistent/oxgraft-sh".into(), args: vec!["-c".into()] };
        assert!(!pipefail_supported(&missing));
        let pwsh = Shell { program: "pwsh".into(), args: vec!["-Command".into()] };
        assert!(!pipefail_supported(&pwsh));
        let (warned, sigpipe) = (AtomicBool::new(false), AtomicBool::new(false));
        assert_eq!(pipeline_warning_once(&missing, "cargo test || exit 1", &warned, &sigpipe), None);
        let first = pipeline_warning_once(&missing, "cargo test | tail", &warned, &sigpipe);
        assert!(first.is_some_and(|w| w.contains("`cargo test | tail`") && w.contains("pipefail")));
        assert_eq!(pipeline_warning_once(&missing, "cargo test | tail", &warned, &sigpipe), None);
        // Without pipefail an early reader is harmless: no SIGPIPE warning.
        let fresh = AtomicBool::new(true);
        assert_eq!(pipeline_warning_once(&missing, "cargo test | head", &fresh, &sigpipe), None);
        assert!(!sigpipe.load(Ordering::SeqCst));
        #[cfg(unix)]
        {
            let never = || AtomicBool::new(false);
            assert_eq!(pipeline_warning_once(&bash(), "cargo test | tail", &never(), &never()), None);
            // dash 0.5.12 (Debian, Ubuntu `sh`) rejects the option: the check runs as before.
            let dash = Shell { program: "dash".into(), args: vec!["-c".into()] };
            if Command::new("dash")
                .args(["-c", "set -o pipefail"])
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|s| !s.success())
            {
                assert!(!pipefail_supported(&dash));
                let ws = std::env::temp_dir();
                assert_eq!(run_check(&dash, "false | cat", &ws, 5, CheckKind::Check, &NEVER), (true, String::new()));
            }
        }
    }

    // Review fix 378, SPEC-0003 AC129: under pipefail a check that pipes into
    // a reader that stops early can fail although its command passed (SIGPIPE,
    // 141); a warning, given once, says so.
    #[cfg(unix)]
    #[test]
    fn early_readers_under_pipefail_are_warned_about_once() {
        let ws = std::env::temp_dir();
        // The failure the warning is about: `yes` passes, but `head` closes the pipe.
        let (ok, _) = run_check(&bash(), "yes | head -1", &ws, 5, CheckKind::Check, &NEVER);
        assert!(!ok, "the writer's SIGPIPE fails the check under pipefail");
        let (warned, sigpipe) = (AtomicBool::new(false), AtomicBool::new(false));
        let first = pipeline_warning_once(&bash(), "cargo test 2>&1 | head -50", &warned, &sigpipe);
        assert!(first.as_deref().is_some_and(|w| w.contains("`head`") && w.contains("SIGPIPE")), "{first:?}");
        assert_eq!(pipeline_warning_once(&bash(), "cargo test 2>&1 | head -50", &warned, &sigpipe), None, "once");
        assert!(!warned.load(Ordering::SeqCst), "the no-pipefail warning is a separate one");
    }

    // Review fix 378, SPEC-0003 AC129: which readers stop early.
    #[test]
    fn early_readers_are_head_and_quiet_or_bounded_greps() {
        for (command, reader) in [
            ("cargo test 2>&1 | head -50", "head"),
            ("cargo test | /usr/bin/head", "head"),
            ("cargo test | grep -q 'test result: ok'", "grep"),
            ("cargo test | grep -qE ok", "grep"),
            ("cargo test | grep -m1 ok", "grep"),
            ("cargo test | grep -m 1 ok", "grep"),
            ("cargo test | grep --quiet ok", "grep"),
            ("cargo test | grep --max-count=1 ok", "grep"),
            ("make; cargo test | LC_ALL=C grep -q ok", "grep"),
            ("cargo test | rg -q ok", "rg"),
        ] {
            assert_eq!(early_reader(command), Some(reader), "{command}");
        }
        for command in [
            "cargo test | tail -20",
            "cargo test | grep -v warning",
            "cargo test | grep -c ok",
            "cargo test || head -1 log",
            "head -1 x | wc -l",
            "cargo test 2>&1 | tee log",
        ] {
            assert_eq!(early_reader(command), None, "{command}");
        }
    }

    // Review fix 349, SPEC-0003 AC101: a background process holding a check's
    // output open (verify_command, `--until`) doesn't stall the run past the
    // check's timeout; the check fails closed with a note.
    #[cfg(unix)]
    #[test]
    fn a_background_process_holding_output_cannot_stall_a_check() {
        let ws = std::env::temp_dir();
        let started = Instant::now();
        let (ok, text) =
            run_check(&Shell::default(), "sleep 5 & echo checked; exit 0", &ws, 1, CheckKind::Check, &NEVER);
        assert!(started.elapsed() < Duration::from_secs(4), "took {:?}", started.elapsed());
        assert!(!ok, "a check whose output was cut off must fail: {text}");
        assert!(text.contains("checked") && text.contains("still held its output open"), "{text}");
        // A redirected background command passes, and output is kept.
        let (ok, text) = run_check(
            &Shell::default(),
            "sleep 5 >/dev/null 2>&1 & echo fine; echo warn 1>&2",
            &ws,
            1,
            CheckKind::Check,
            &NEVER,
        );
        assert!(ok, "{text}");
        assert_eq!(text, "fine\nwarn");
        // A failing check still fails with its output.
        let (ok, text) = run_check(&Shell::default(), "echo broken; exit 3", &ws, 5, CheckKind::Check, &NEVER);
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
            let (ok, text) = run_check(&Shell::default(), command, &ws, timeout, CheckKind::Check, &NEVER);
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
        let (ok, text) = run_check(&Shell::default(), command, &ws, 30, CheckKind::Check, &cancel);
        setter.join().unwrap();
        assert!(!ok && text.contains("was interrupted"), "{text}");
        assert!(started.elapsed() < Duration::from_secs(3), "took {:?}", started.elapsed());
        let pid = std::fs::read_to_string(ws.join("bg.pid")).unwrap().trim().to_string();
        let leaked = still_running(&pid);
        let _ = Command::new("kill").args(["-KILL", &pid]).stderr(Stdio::null()).status();
        assert!(!leaked, "the background process {pid} outlived the interrupted check");
        let _ = std::fs::remove_dir_all(&ws);
    }

    // Review fix 358, SPEC-0005 AC54: a hook that overstays its timeout, or
    // leaves a process holding its output open past it, is stopped with
    // everything it started; a background command whose output it redirected
    // before exiting on time is its to keep.
    #[cfg(unix)]
    #[test]
    fn a_hook_that_overstays_leaves_nothing_running() {
        let ws = std::env::temp_dir().join(format!("oxgraft-hook-group-{}", std::process::id()));
        std::fs::create_dir_all(&ws).unwrap();
        let pid_of = |ws: &Path| std::fs::read_to_string(ws.join("bg.pid")).unwrap().trim().to_string();
        let stopped = [
            ("timeout", HookEvent::PreTool, "sleep 5 >/dev/null 2>&1 & echo $! > bg.pid; sleep 5", "timed out"),
            ("held pre_tool", HookEvent::PreTool, "sleep 5 & echo $! > bg.pid; exit 0", "still held its output open"),
            ("held post_tool", HookEvent::PostTool, "sleep 5 & echo $! > bg.pid; exit 0", ""),
            ("held user_prompt", HookEvent::UserPrompt, "sleep 5 & echo $! > bg.pid; echo hi", ""),
        ];
        for (name, event, command, message) in stopped {
            let mut h = hook(command);
            h.event = event;
            h.timeout_secs = 1;
            let started = Instant::now();
            let result = h.run(&Shell::default(), &ws, event, "bash", "{}", Some(""), &NEVER);
            assert!(started.elapsed() < Duration::from_secs(4), "{name} took {:?}", started.elapsed());
            match &result {
                HookResult::Failed(m) => assert!(!message.is_empty() && m.contains(message), "{name}: {m}"),
                other => assert!(message.is_empty(), "{name}: {other:?}"),
            }
            let pid = pid_of(&ws);
            let leaked = still_running(&pid);
            let _ = Command::new("kill").args(["-KILL", &pid]).stderr(Stdio::null()).status();
            assert!(!leaked, "{name}: the background process {pid} outlived the hook");
        }
        // Detached with its output redirected, by a hook that exits on time: kept.
        let mut h = hook("sleep 5 >/dev/null 2>&1 & echo $! > bg.pid; exit 0");
        h.event = HookEvent::SessionStart;
        assert_eq!(h.run(&Shell::default(), &ws, HookEvent::SessionStart, "", "", None, &NEVER), HookResult::Ok);
        let pid = pid_of(&ws);
        let kept = still_running(&pid);
        let _ = Command::new("kill").args(["-KILL", &pid]).stderr(Stdio::null()).status();
        assert!(kept, "a detached, redirected background process {pid} was stopped after an on-time exit");
        let _ = std::fs::remove_dir_all(&ws);
    }

    // Review fix 358, SPEC-0005 AC54: in its own process group a hook no
    // longer gets the terminal's Ctrl-C, so an interrupt while it runs stops it
    // and its group; a hook started after the interrupt (session_end) runs.
    #[cfg(unix)]
    #[test]
    fn an_interrupt_stops_a_running_hook() {
        let ws = std::env::temp_dir().join(format!("oxgraft-hook-cancel-{}", std::process::id()));
        std::fs::create_dir_all(&ws).unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&cancel);
        let _ = std::fs::remove_file(ws.join("bg.pid"));
        let marker = ws.join("bg.pid");
        // Interrupt only once the hook is running: an interrupt that comes
        // before a hook starts lets it run (see above), and a slow CI runner
        // can take longer than a fixed delay to start one.
        let setter = std::thread::spawn(move || {
            let waited = Instant::now();
            while !marker.exists() && waited.elapsed() < Duration::from_secs(20) {
                std::thread::sleep(Duration::from_millis(20));
            }
            std::thread::sleep(Duration::from_millis(200));
            flag.store(true, Ordering::SeqCst);
        });
        let mut h = hook("sleep 5 >/dev/null 2>&1 & echo $! > bg.pid; sleep 5");
        h.timeout_secs = 30;
        let started = Instant::now();
        let result = h.run(&Shell::default(), &ws, HookEvent::PreTool, "bash", "{}", None, &cancel);
        setter.join().unwrap();
        assert!(matches!(&result, HookResult::Failed(m) if m.contains("was interrupted")), "{result:?}");
        assert!(started.elapsed() < Duration::from_millis(4500), "took {:?}", started.elapsed());
        let pid = std::fs::read_to_string(ws.join("bg.pid")).unwrap().trim().to_string();
        let leaked = still_running(&pid);
        let _ = Command::new("kill").args(["-KILL", &pid]).stderr(Stdio::null()).status();
        assert!(!leaked, "the background process {pid} outlived the interrupted hook");
        // The flag is still set: a session_end hook run now isn't cut short.
        let mut h = hook("sleep 0.5; echo cleaned up 1>&2; exit 2");
        h.event = HookEvent::SessionEnd;
        let result = h.run(&Shell::default(), &ws, HookEvent::SessionEnd, "", "{}", None, &cancel);
        assert_eq!(result, HookResult::Feedback("cleaned up".into()));
        let _ = std::fs::remove_dir_all(&ws);
    }

    // Review fix 359, SPEC-0003 AC104 and SPEC-0005 AC55: an interrupt that
    // comes after the shell exited, while something it left in the background
    // still holds its output open, stops the wait (and the group) promptly.
    #[cfg(unix)]
    #[test]
    fn an_interrupt_stops_the_wait_for_held_output() {
        let ws = std::env::temp_dir().join(format!("oxgraft-held-cancel-{}", std::process::id()));
        std::fs::create_dir_all(&ws).unwrap();
        let interrupt_soon = || {
            let cancel = Arc::new(AtomicBool::new(false));
            let flag = Arc::clone(&cancel);
            let setter = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(500));
                flag.store(true, Ordering::SeqCst);
            });
            (cancel, setter)
        };
        let command = "sleep 5 & echo $! > bg.pid; echo started";
        let (cancel, setter) = interrupt_soon();
        let started = Instant::now();
        let (ok, text) = run_check(&Shell::default(), command, &ws, 4, CheckKind::Check, &cancel);
        setter.join().unwrap();
        let took = started.elapsed();
        let pid = std::fs::read_to_string(ws.join("bg.pid")).unwrap().trim().to_string();
        let leaked = still_running(&pid);
        let _ = Command::new("kill").args(["-KILL", &pid]).stderr(Stdio::null()).status();
        assert!(took < Duration::from_secs(3), "check took {took:?}");
        assert!(!ok && text.contains("was interrupted"), "{text}");
        assert!(!leaked, "the background process {pid} outlived the interrupted check");

        let mut h = hook("sleep 5 & echo $! > bg.pid; exit 0");
        h.event = HookEvent::PostTool;
        h.timeout_secs = 4;
        let (cancel, setter) = interrupt_soon();
        let started = Instant::now();
        let result = h.run(&Shell::default(), &ws, HookEvent::PostTool, "bash", "{}", Some(""), &cancel);
        setter.join().unwrap();
        let took = started.elapsed();
        let pid = std::fs::read_to_string(ws.join("bg.pid")).unwrap().trim().to_string();
        let leaked = still_running(&pid);
        let _ = Command::new("kill").args(["-KILL", &pid]).stderr(Stdio::null()).status();
        assert!(took < Duration::from_secs(3), "hook took {took:?}");
        assert!(matches!(&result, HookResult::Failed(m) if m.contains("was interrupted")), "{result:?}");
        assert!(!leaked, "the background process {pid} outlived the interrupted hook");
        let _ = std::fs::remove_dir_all(&ws);
    }

    /// Whether process group `pgid` has a member (a zombie leader counts).
    #[cfg(unix)]
    fn group_exists(pgid: u32) -> bool {
        Command::new("kill")
            .args(["-s", "0", "--", &format!("-{pgid}")])
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }

    // Review fix 361, SPEC-0003 AC106: once the shell exited and was reaped,
    // its process group id stays taken (by a sentinel member) until the check
    // ends, so signalling the group can't hit an unrelated group that reused
    // the id; after it ends, nothing of it is left.
    #[cfg(unix)]
    #[test]
    fn a_checks_group_stays_reserved_until_it_ends() {
        let mut tracked = spawn_tracked(&Shell::default(), "exit 3", true, |cmd| {
            cmd.stdout(Stdio::null()).stderr(Stdio::null());
        })
        .unwrap();
        let pid = tracked.pid;
        let status = wait_tracked(&mut tracked, Instant::now(), Duration::from_secs(5), None).ok().unwrap();
        assert_eq!(status.code(), Some(3), "the shell's own exit status is seen");
        let reserved = group_exists(pid);
        end_tracked(tracked, true);
        assert!(reserved, "the group {pid} emptied before the check ended: its id could be reused");
        let deadline = Instant::now() + Duration::from_secs(3);
        while group_exists(pid) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!group_exists(pid), "the group {pid} outlived the check");
    }

    /// Fields 5 (process group) and 6 (session) of `/proc/<pid>/stat`.
    #[cfg(target_os = "linux")]
    fn group_and_session(stat: &str) -> (String, String) {
        let rest: Vec<&str> = stat.rsplit_once(')').unwrap().1.split_whitespace().collect();
        (rest[2].to_string(), rest[3].to_string())
    }

    // Review fix 362, SPEC-0003 AC107 and SPEC-0005 AC56: checks and hooks
    // can't stop on the terminal (SIGTTIN/SIGTTOU, a silent hang): their stdin
    // is /dev/null, git won't prompt, and where `setsid` is installed they run
    // in a session of their own, with no controlling terminal at all.
    #[cfg(target_os = "linux")]
    #[test]
    fn checks_and_hooks_never_wait_on_the_terminal() {
        let ws = std::env::temp_dir();
        let probe = r#"read -r s < /proc/$$/stat; set -- $s; echo "$$ $5 $6 ${GIT_TERMINAL_PROMPT-unset}"; [ -t 0 ] && echo stdin-is-a-tty; exit 0"#;
        let isolated = Path::new("/usr/bin/setsid").exists() || Path::new("/bin/setsid").exists();
        let judge = |out: &str| {
            let f: Vec<&str> = out.split_whitespace().collect();
            assert_eq!(f.len(), 4, "{out}");
            assert_eq!(f[0], f[1], "not the leader of its own group: {out}");
            if isolated {
                assert_eq!(f[0], f[2], "not in a session of its own: {out}");
            }
            assert_eq!(f[3], "0", "GIT_TERMINAL_PROMPT: {out}");
        };
        let (ok, out) = run_check(&Shell::default(), probe, &ws, 5, CheckKind::Check, &NEVER);
        assert!(ok, "{out}");
        judge(&out);
        let mut h = hook(probe);
        h.event = HookEvent::UserPrompt;
        match h.run(&Shell::default(), &ws, HookEvent::UserPrompt, "", "task", None, &NEVER) {
            HookResult::Context(out) => judge(&out),
            other => panic!("{other:?}"),
        }
    }

    // Review fix 362, SPEC-0003 AC107: the user's own `!command` runs as
    // before 355, in Oxgraft's process group (the terminal's foreground job),
    // so it can prompt at the terminal (`sudo`, an ssh passphrase).
    #[cfg(target_os = "linux")]
    #[test]
    fn the_users_own_command_stays_in_the_foreground() {
        let ws = std::env::temp_dir();
        let ours = group_and_session(&std::fs::read_to_string("/proc/self/stat").unwrap());
        let probe = r#"read -r s < /proc/$$/stat; set -- $s; echo "$5 $6""#;
        let (ok, out) = run_check(&Shell::default(), probe, &ws, 5, CheckKind::UserCommand, &NEVER);
        assert!(ok, "{out}");
        assert_eq!(out, format!("{} {}", ours.0, ours.1), "the user's command left Oxgraft's process group");
    }

    // Review fix 364, SPEC-0003 AC109 and SPEC-0005 AC57: the sentinel is
    // not a child of the command, so a command that reaps until no child is
    // left (tini, dumb-init, a perl or python wait loop) ends when its work
    // does, not at its timeout.
    #[cfg(unix)]
    #[test]
    fn a_command_that_reaps_every_child_is_not_held_by_the_sentinel() {
        let Some(perl) = ["/usr/bin/perl", "/bin/perl"].into_iter().find(|p| Path::new(p).is_file()) else {
            return;
        };
        let ws = std::env::temp_dir();
        let line = format!(r#"exec {perl} -e '1 while wait() != -1; print "reaped\n"'"#);
        let started = Instant::now();
        let (ok, out) = run_check(&Shell::default(), &line, &ws, 3, CheckKind::Check, &NEVER);
        let took = started.elapsed();
        assert!(ok && out == "reaped", "{out}");
        assert!(took < Duration::from_secs(2), "the check took {took:?}");
        let mut h = hook(&line);
        h.event = HookEvent::UserPrompt;
        h.timeout_secs = 3;
        let started = Instant::now();
        let result = h.run(&Shell::default(), &ws, HookEvent::UserPrompt, "", "task", None, &NEVER);
        let took = started.elapsed();
        assert_eq!(result, HookResult::Context("reaped".into()));
        assert!(took < Duration::from_secs(2), "the hook took {took:?}");
    }

    // Review fix 365, SPEC-0003 AC110 and SPEC-0005 AC57: without `/bin/sh`
    // (Termux) a check or hook still runs, as the leader of its own process
    // group but with no sentinel; it is forgotten once its shell is reaped,
    // and that group is never signalled afterwards (its id may be reused),
    // so what it left in the background keeps running.
    #[cfg(unix)]
    #[test]
    fn without_bin_sh_a_check_runs_without_a_sentinel() {
        use std::io::Read;
        let line = "sleep 4 >/dev/null 2>&1 & echo \"$$ $(ps -o pgid= -p $$) $!\"; exit 4";
        let mut tracked = spawn_tracked_via("/nonexistent/oxgraft-365/sh", &Shell::default(), line, true, |cmd| {
            cmd.stdout(Stdio::piped()).stderr(Stdio::null());
        })
        .expect("a check starts without /bin/sh");
        let pid = tracked.pid;
        assert!(tracked.sentinel.is_none());
        let listed = |pid: u32| RUNNING_CHECKS.lock().unwrap_or_else(std::sync::PoisonError::into_inner).contains(&pid);
        assert!(listed(pid), "a running check is listed");
        let status = wait_tracked(&mut tracked, Instant::now(), Duration::from_secs(4), None).ok().unwrap();
        assert_eq!(status.code(), Some(4));
        assert!(!listed(pid), "a reaped leader's group is still listed: its id may be reused");
        let mut out = String::new();
        tracked.child.stdout.take().unwrap().read_to_string(&mut out).unwrap();
        end_tracked(tracked, true);
        let f: Vec<&str> = out.split_whitespace().collect();
        assert_eq!(f.len(), 3, "{out}");
        let background = f[2].to_string();
        let left_alone = still_running_now(&background);
        let _ = Command::new("kill").args(["-KILL", &background]).stderr(Stdio::null()).status();
        assert_eq!(f[0], pid.to_string(), "{out}");
        assert_eq!(f[0], f[1], "not the leader of its own group: {out}");
        assert!(left_alone, "the group of a reaped leader was signalled");
    }

    /// Whether `pid` is a live process right now.
    #[cfg(unix)]
    fn still_running_now(pid: &str) -> bool {
        Command::new("kill").args(["-0", pid]).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
    }

    // Review fix 366, SPEC-0003 AC111: a check is forgotten (taken off the
    // list `stop_running_checks` signals) under the list's lock in the same
    // step as its group is stopped, and before its shell is reaped, so while
    // the list is held a listed group's id is still taken.
    #[cfg(unix)]
    #[test]
    fn a_listed_checks_group_stays_taken_while_the_list_is_held() {
        let quiet = |cmd: &mut Command| {
            cmd.stdout(Stdio::null()).stderr(Stdio::null());
        };
        let hold = || RUNNING_CHECKS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        // At a timeout: the shell is not reaped while the list is held. The
        // list is taken before the check can time out (not after a pause a
        // loaded machine may stretch past the timeout) and kept until well
        // after it; the check can't end before it is let go.
        let timeout = Duration::from_millis(500);
        let mut tracked = spawn_tracked(&Shell::default(), "sleep 30", true, quiet).unwrap();
        let pid = tracked.pid;
        let held = hold();
        let (tx, started) = std::sync::mpsc::channel();
        let waiter = std::thread::spawn(move || {
            let start = Instant::now();
            tx.send(start).unwrap();
            let timed_out = matches!(wait_tracked(&mut tracked, start, timeout, None), Err(Stopped::TimedOut));
            let returned = Instant::now();
            end_tracked(tracked, true);
            (timed_out, returned)
        });
        let started = started.recv_timeout(Duration::from_secs(30)).expect("the waiter did not start");
        let past = started + timeout + 2 * CANCEL_POLL + Duration::from_millis(300);
        std::thread::sleep(past.saturating_duration_since(Instant::now()));
        let shell_unreaped = still_running_now(&pid.to_string());
        let released = Instant::now();
        drop(held);
        let (timed_out, returned) = waiter.join().unwrap();
        assert!(timed_out, "the check did not time out");
        assert!(returned >= released, "the check ended while the list was held");
        assert!(shell_unreaped, "the shell {pid} was reaped while its group was still listed");
        // After an exit: the sentinel is not stopped while the list is held.
        #[cfg(target_os = "linux")]
        {
            let mut tracked = spawn_tracked(&Shell::default(), "exit 0", true, quiet).unwrap();
            let pid = tracked.pid;
            assert!(wait_tracked(&mut tracked, Instant::now(), Duration::from_secs(30), None).is_ok());
            let held = hold();
            let ender = std::thread::spawn(move || {
                end_tracked(tracked, true);
                Instant::now()
            });
            // Time for the ender to reach the list; it can't get past it.
            std::thread::sleep(Duration::from_millis(400));
            let live_member = live_group_member(pid);
            let released = Instant::now();
            drop(held);
            let ended = ender.join().unwrap();
            assert!(ended >= released, "the check ended while the list was held");
            assert!(live_member, "the group {pid} lost its sentinel while it was still listed");
            // A check that signals its own group (`kill 0`) at once leaves the
            // sentinel: it ignores the signal from its start (review fix 460;
            // before, `kill 0` could come first). `kill 0` ends the shell too,
            // so each round is quick.
            for _ in 0..20 {
                let mut tracked = spawn_tracked(&Shell::default(), "kill 0; sleep 2", true, quiet).unwrap();
                let pid = tracked.pid;
                let ended = wait_tracked(&mut tracked, Instant::now(), Duration::from_secs(30), None);
                let reserved = live_group_member(pid);
                end_tracked(tracked, true);
                assert!(ended.is_ok_and(|s| !s.success()), "`kill 0` did not end the check");
                assert!(reserved, "a check that signalled its own group let its id go");
            }
        }
    }

    /// Whether process group `pgid` has a member that is not a zombie.
    #[cfg(target_os = "linux")]
    fn live_group_member(pgid: u32) -> bool {
        std::fs::read_dir("/proc").unwrap().flatten().any(|e| {
            std::fs::read_to_string(e.path().join("stat")).is_ok_and(|stat| {
                stat.rsplit_once(')').is_some_and(|(_, rest)| {
                    let f: Vec<&str> = rest.split_whitespace().collect();
                    f.len() > 2 && f[0] != "Z" && f[2] == pgid.to_string()
                })
            })
        })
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

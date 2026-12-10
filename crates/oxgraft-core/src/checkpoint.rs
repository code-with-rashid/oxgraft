//! Per-turn workspace checkpoints in a private git repository (GRAFT-0046, after
//! Cline's and Kilo Code's shadow-git checkpoints; clean-room).
//!
//! The repository uses the workspace as its work tree, so it sees every change
//! (including ones made by shell commands) but never touches the user's own
//! `.git`, index, branches or history. `.gitignore` rules in the workspace apply,
//! plus a few heavy directories excluded by default.
//!
//! Security: the repository lives in the user's data directory, never inside the
//! workspace, so a cloned repo can't plant a git dir with hooks or config of its
//! choosing. Git runs with only Oxgraft's own config: system and global config
//! are ignored (no filters, fsmonitor or hooks from anywhere else), hooks point
//! at an empty directory and fsmonitor is off.

use std::path::{Path, PathBuf};
use std::process::Command;

/// Directories never snapshotted, in addition to the workspace's `.gitignore`.
const EXCLUDES: &[&str] =
    &[".oxgraft/", "node_modules/", "target/", ".venv/", "venv/", "__pycache__/", "dist/", "build/", ".next/"];

/// `$GIT_DIR/info/attributes` of the checkpoint repo: no conversion of any kind.
/// `diff` is left alone so `git diff` still shows text files as text.
const RAW_ATTRIBUTES: &str = "* -text -eol -ident -filter -working-tree-encoding\n";

/// How long a checkpoint git command that lists files (`ls-files`,
/// `check-ignore`) may take, and how long any other may (SPEC-0004 AC57).
/// On a timeout the snapshot fails with a warning (SPEC-0004 AC73) and the
/// lock file the killed git left is removed (AC72).
const LIST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);
const TIMEOUT: std::time::Duration = std::time::Duration::from_secs(600);

/// Oxgraft's own lock file in the checkpoint git dir (SPEC-0004 AC72,
/// GRAFT-0210). Every snapshot and restore holds an exclusive advisory lock
/// on it ([`try_lock_file`]), so while one is held no other Oxgraft git command can be running
/// in the repository, and a git lock file found then was left by a git that
/// was killed or crashed. Not named `*.lock`, so it is never taken for one.
const REPO_LOCK: &str = "oxgraft-repo.flock";

/// How long a snapshot or restore waits for another Oxgraft process's
/// snapshot or restore of the same workspace to finish.
const LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(60);

/// Directory in the checkpoint git dir holding one stat cache per nested
/// repository (SPEC-0004 AC65).
const STAT_CACHE_DIR: &str = "oxgraft-stat";

/// A file whose mtime is this close to the start of a snapshot (or later) is
/// not trusted from the stat cache: it may still be changing within the
/// file system's timestamp granularity (git's "racily clean" case; 2 s
/// covers FAT).
const RACY: std::time::Duration = std::time::Duration::from_secs(2);

/// The stat data a nested repository's file is matched on, like the stat
/// data in git's index (SPEC-0004 AC65): size, mtime and mode everywhere;
/// on Unix also ctime (which a write moves even when the mtime is put
/// back), inode and device. On other platforms size, mtime, creation time
/// and the read-only flag: a same-size edit in place whose mtime is put back
/// (as Windows `copy` over an existing file does) is missed there, as it is
/// by git.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stat {
    size: u64,
    mtime: i128,
    ctime: i128,
    ino: u64,
    dev: u64,
    mode: u32,
}

/// Nanoseconds since the Unix epoch (negative before it).
fn nanos(time: std::time::SystemTime) -> Option<i128> {
    match time.duration_since(std::time::UNIX_EPOCH) {
        Ok(d) => i128::try_from(d.as_nanos()).ok(),
        Err(e) => i128::try_from(e.duration().as_nanos()).ok().map(|n| -n),
    }
}

impl Stat {
    fn of(meta: &std::fs::Metadata) -> Option<Self> {
        let mtime = nanos(meta.modified().ok()?)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let ctime = i128::from(meta.ctime()) * 1_000_000_000 + i128::from(meta.ctime_nsec());
            Some(Self { size: meta.len(), mtime, ctime, ino: meta.ino(), dev: meta.dev(), mode: meta.mode() })
        }
        #[cfg(not(unix))]
        {
            // The creation time stands in for the ctime: it usually moves
            // when a new file replaces the old one (SPEC-0004 AC70).
            let created = meta.created().ok().and_then(nanos).unwrap_or(0);
            let mode = u32::from(meta.permissions().readonly());
            Some(Self { size: meta.len(), mtime, ctime: created, ino: 0, dev: 0, mode })
        }
    }

    fn line(&self, blob: &str, path: &str) -> String {
        let Self { size, mtime, ctime, ino, dev, mode } = self;
        format!("{blob} {size} {mtime} {ctime} {ino} {dev} {mode}\t{path}\n")
    }

    /// One line of a stat cache file: (path, (stat, blob)).
    fn parse(line: &str) -> Option<(String, (Self, String))> {
        let (fields, path) = line.split_once('\t')?;
        let f: Vec<&str> = fields.split(' ').collect();
        let [blob, size, mtime, ctime, ino, dev, mode] = f.as_slice() else { return None };
        let stat = Self {
            size: size.parse().ok()?,
            mtime: mtime.parse().ok()?,
            ctime: ctime.parse().ok()?,
            ino: ino.parse().ok()?,
            dev: dev.parse().ok()?,
            mode: mode.parse().ok()?,
        };
        Some((path.to_string(), (stat, blob.to_string())))
    }
}

/// The most bytes of one ignore rule file read for the stat cache's rule
/// fingerprint (SPEC-0004 AC67); a larger one makes the fingerprint unknown.
const RULE_FILE_CAP: u64 = 1024 * 1024;

/// The rule files git opens in each workspace directory it walks.
const RULE_FILES: [&str; 2] = [".gitignore", ".gitattributes"];

/// A rule file in `dir` that is neither a regular file nor a directory (a
/// named pipe, socket or device, which a tarball can carry): git would block
/// opening it (SPEC-0004 AC57).
fn special_rule_file(dir: &Path) -> Option<PathBuf> {
    RULE_FILES
        .iter()
        .map(|name| dir.join(name))
        .find(|p| std::fs::metadata(p).is_ok_and(|m| !m.is_file() && !m.is_dir()))
}

fn special(path: &Path) -> String {
    format!("{} is not a regular file (a pipe, socket or device)", path.display())
}

/// Whether a checkpoint with this label ends an interval of the agent's own
/// work (a turn that may change files, or the state its final answer left
/// for the rubric grader). Every other label (`start`, `pre-restore`, ...)
/// ends an interval in which someone else may have changed the workspace.
pub fn is_agent_label(label: &str) -> bool {
    label == "rubric"
        || label.strip_prefix("turn ").is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// What [`Checkpoints::restore_agent_changes`] did (GRAFT-0208).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentRestore {
    /// The safety checkpoint taken first (recorded as `pre-restore`).
    pub safety: String,
    /// Paths put back to their state at the target checkpoint.
    pub restored: Vec<String>,
    /// Paths the agent created after the target checkpoint, removed.
    pub removed: Vec<String>,
    /// Paths someone else changed too, restored only because of `force`.
    pub forced: Vec<String>,
    /// Nested repositories that the target or a later checkpoint holds only
    /// as a commit id (saved before iteration 567): counted as conflicts and,
    /// with `force`, left as they are (SPEC-0004 AC64).
    pub left_alone: Vec<String>,
}

/// What [`Checkpoints::restore`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Restored {
    /// The safety checkpoint taken first, so the restore can be undone.
    pub safety: String,
    /// Nested repositories the target holds only as a commit id (saved
    /// before iteration 567): their files were left as they are, not
    /// restored (SPEC-0004 AC64).
    pub left_alone: Vec<String>,
}

/// Whether `path` is `dir` or below it (both relative, with `/`).
fn under(path: &str, dir: &str) -> bool {
    path.strip_prefix(dir).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

#[derive(Debug, Clone)]
pub struct Checkpoints {
    git_dir: PathBuf,
    workspace: PathBuf,
    /// A git command of the latest snapshot was killed at its timeout
    /// (SPEC-0006 AC352): [`Self::snapshot_timed_out`].
    timed_out: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

/// Where Oxgraft keeps per-user data: `OXGRAFT_DATA_DIR`, else the platform data dir.
pub fn data_dir() -> Option<PathBuf> {
    let var = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    if let Some(d) = var("OXGRAFT_DATA_DIR") {
        return Some(d);
    }
    if cfg!(windows) {
        return var("LOCALAPPDATA").or_else(|| var("APPDATA")).map(|d| d.join("oxgraft"));
    }
    if cfg!(target_os = "macos") {
        return var("HOME").map(|h| h.join("Library/Application Support/oxgraft"));
    }
    var("XDG_DATA_HOME").or_else(|| var("HOME").map(|h| h.join(".local/share"))).map(|d| d.join("oxgraft"))
}

/// `\\?\C:\x` → `C:\x`: Git for Windows mishandles verbatim paths from `canonicalize`.
pub fn plain_path(path: &Path) -> PathBuf {
    let s = path.to_string_lossy();
    match s.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
        _ => path.to_path_buf(),
    }
}

/// Canonicalize the longest existing prefix of `path` and re-append the rest.
pub(crate) fn canonical_prefix(path: &Path) -> PathBuf {
    let mut existing = path.to_path_buf();
    let mut rest = Vec::new();
    while !existing.exists() {
        match (existing.file_name().map(|n| n.to_os_string()), existing.parent()) {
            (Some(name), Some(parent)) => {
                rest.push(name);
                existing = parent.to_path_buf();
            }
            _ => return path.to_path_buf(),
        }
    }
    let mut real = existing.canonicalize().unwrap_or(existing);
    for name in rest.into_iter().rev() {
        real.push(name);
    }
    real
}

/// Whether `text` is a checkpoint commit id as git prints it: 40 (SHA-1) or
/// 64 (SHA-256) lowercase hex digits. A session file is workspace content
/// (SPEC-0004 AC49), so its `commit` strings are checked before they reach
/// git, where one such as `--output=<path>` would be an option (review fix,
/// SPEC-0004 AC74, AC77).
pub fn is_commit_id(text: &str) -> bool {
    matches!(text.len(), 40 | 64) && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// `text` if it is a commit id ([`is_commit_id`]), else an error naming it
/// (shortened and escaped): nothing is passed to git.
pub fn check_commit_id(text: &str) -> Result<&str, String> {
    if is_commit_id(text) {
        return Ok(text);
    }
    let shown: String = text.chars().take(80).collect();
    Err(format!("{shown:?} is not a checkpoint commit id (40 or 64 lowercase hex digits); nothing was passed to git"))
}

/// FNV-1a: a stable name for a workspace's checkpoint repo across runs and builds.
pub(crate) fn fnv(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
}

impl Checkpoints {
    /// Whether checkpoints can work in `workspace`, without creating anything.
    pub fn check(workspace: &Path) -> Result<(), String> {
        Self::refuse_dangerous(workspace)?;
        data_dir().ok_or("no data directory (set OXGRAFT_DATA_DIR)")?;
        match Command::new("git").arg("--version").output() {
            Ok(o) if o.status.success() => Ok(()),
            _ => Err("git is not installed".into()),
        }
    }

    fn refuse_dangerous(workspace: &Path) -> Result<(), String> {
        if let Some(home) = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
            && same(workspace, Path::new(&home))
        {
            return Err("checkpoints are off when the workspace is the home directory".into());
        }
        if workspace.parent().is_none() {
            return Err("checkpoints are off when the workspace is a filesystem root".into());
        }
        Ok(())
    }

    /// The checkpoint repo for `workspace`, under the data dir.
    pub fn location(workspace: &Path) -> Result<PathBuf, String> {
        let root = data_dir().ok_or("no data directory (set OXGRAFT_DATA_DIR)")?;
        let ws = plain_path(&workspace.canonicalize().unwrap_or_else(|_| workspace.to_path_buf()));
        let name: String = ws
            .file_name()
            .map(|n| n.to_string_lossy().chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(40).collect())
            .unwrap_or_default();
        Ok(root.join("checkpoints").join(format!("{name}-{:016x}.git", fnv(&ws.to_string_lossy()))))
    }

    /// Open (creating if needed) the checkpoint repository for `workspace`.
    pub fn open(workspace: &Path) -> Result<Self, String> {
        Self::refuse_dangerous(workspace)?;
        Self::open_at(workspace, &Self::location(workspace)?)
    }

    /// Open (creating if needed) a checkpoint repository at `git_dir`, which must be
    /// outside `workspace`.
    pub fn open_at(workspace: &Path, git_dir: &Path) -> Result<Self, String> {
        let workspace = plain_path(&workspace.canonicalize().unwrap_or_else(|_| workspace.to_path_buf()));
        // Compare real paths: symlinks (/var -> /private/var) and Windows short names
        // (RUNNER~1) must not let a git dir inside the workspace look outside it.
        let cp = Self { git_dir: plain_path(&canonical_prefix(git_dir)), workspace, timed_out: Default::default() };
        if cp.git_dir.starts_with(&cp.workspace) {
            return Err("the checkpoint repository must be outside the workspace".into());
        }
        if !cp.git_dir.join("HEAD").is_file() {
            std::fs::create_dir_all(&cp.git_dir).map_err(|e| format!("cannot create checkpoint repo: {e}"))?;
            cp.locked(|| {
                // Another process may have made it while this one waited.
                if cp.git_dir.join("HEAD").is_file() {
                    return Ok(());
                }
                cp.git(&["init", "-q"])?;
                for (key, value) in [
                    ("user.name", "oxgraft"),
                    ("user.email", "checkpoints@oxgraft.invalid"),
                    ("core.autocrlf", "false"),
                    ("commit.gpgsign", "false"),
                    ("gc.auto", "0"),
                ] {
                    cp.git(&["config", key, value])?;
                }
                let info = cp.git_dir.join("info");
                std::fs::create_dir_all(&info).map_err(|e| e.to_string())?;
                std::fs::write(info.join("exclude"), EXCLUDES.join("\n") + "\n").map_err(|e| e.to_string())
            })?;
        }
        // Store and restore exact bytes: the workspace's own `.gitattributes`
        // (`* text=auto`, `eol=crlf`, `ident`, `working-tree-encoding`) must not
        // convert anything. `info/attributes` outranks in-tree files; written on
        // every open so repos made before this fix get it too (review fix,
        // SPEC-0004 AC46).
        let info = cp.git_dir.join("info");
        std::fs::create_dir_all(&info).map_err(|e| e.to_string())?;
        std::fs::write(info.join("attributes"), RAW_ATTRIBUTES).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(cp.git_dir.join("oxgraft-no-hooks")).map_err(|e| e.to_string())?;
        std::fs::write(cp.git_dir.join("oxgraft-empty.gitconfig"), "").map_err(|e| e.to_string())?;
        Ok(cp)
    }

    fn git(&self, args: &[&str]) -> Result<String, String> {
        self.git_with_input(args, None)
    }

    /// Run `work` holding Oxgraft's lock on the checkpoint repository
    /// (SPEC-0004 AC72, GRAFT-0210, after Freehand v0.1.5's changelog;
    /// clean-room). With the lock held, no other Oxgraft git command runs in
    /// the repository (every one that writes runs inside this), so a git
    /// lock file present (`index.lock`, `HEAD.lock`, `refs/**.lock`) was left
    /// by a git that was killed (a timeout, AC57) or crashed with the
    /// process that ran it: it is removed before `work` runs, and again if
    /// `work` fails, which is when a timed-out git was just killed.
    ///
    /// Fail closed: a lock held by another Oxgraft process is waited for (up
    /// to [`LOCK_WAIT`]) and never cleared. Where the lock can't be taken
    /// (no file locks on the platform or file system), `work` runs as
    /// before and no git lock file is ever removed, since a live git may
    /// own it.
    fn locked<T>(&self, work: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
        let path = self.git_dir.join(REPO_LOCK);
        let start = std::time::Instant::now();
        #[cfg(test)]
        let wait = tests::LOCK_WAIT_FOR.with(std::cell::Cell::get).unwrap_or(LOCK_WAIT);
        #[cfg(not(test))]
        let wait = LOCK_WAIT;
        let lock = loop {
            match try_lock_file(&path) {
                Ok(Some(file)) => break Some(file),
                Ok(None) if start.elapsed() < wait => std::thread::sleep(std::time::Duration::from_millis(50)),
                Ok(None) => {
                    return Err(format!(
                        "another oxgraft has been taking or restoring a checkpoint of this workspace for over {} s",
                        wait.as_secs()
                    ));
                }
                // No file lock here: go on as before, never clearing a git lock file.
                Err(_) => break None,
            }
        };
        let held = lock.is_some();
        if held {
            self.clear_stale_git_locks();
        }
        let out = work();
        if held && out.is_err() {
            self.clear_stale_git_locks();
        }
        drop(lock); // releases the lock, after any git it ran has been reaped
        out
    }

    /// Remove the lock files git leaves in the checkpoint repository when it
    /// is killed: `*.lock` at the top of the git dir (`index.lock`,
    /// `HEAD.lock`, `config.lock`, the restore index's) and anywhere below
    /// `refs/`. Only regular files; a symlink is never followed. Call only
    /// while holding the repository lock ([`Self::locked`]).
    fn clear_stale_git_locks(&self) {
        fn sweep(dir: &Path, deep: bool) {
            let Ok(entries) = std::fs::read_dir(dir) else { return };
            for entry in entries.flatten() {
                let Ok(kind) = entry.file_type() else { continue };
                let path = entry.path();
                if kind.is_dir() && deep {
                    sweep(&path, true);
                } else if kind.is_file() && entry.file_name().to_string_lossy().ends_with(".lock") {
                    let _ = std::fs::remove_file(&path);
                }
            }
        }
        sweep(&self.git_dir, false);
        sweep(&self.git_dir.join("refs"), true);
    }

    /// Run git with `input` (if any) on its stdin.
    fn git_with_input(&self, args: &[&str], input: Option<&[u8]>) -> Result<String, String> {
        self.git_in(args, input, None)
    }

    /// Run git with `input` (if any) on its stdin and, if given, `index` as
    /// the index file in place of the checkpoint repo's own.
    fn git_in(&self, args: &[&str], input: Option<&[u8]>, index: Option<&Path>) -> Result<String, String> {
        let out = self.run_git(args, input, index)?;
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout);
            // NUL-separated output is exact: trimming would eat a leading or
            // trailing space of a path (` a` read as `a`).
            Ok(if args.contains(&"-z") { text.into_owned() } else { text.trim().to_string() })
        } else {
            Err(format!("git {} failed: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim()))
        }
    }

    /// Run git as [`Self::git_in`] does, returning its output whatever its
    /// exit status (an error only when it could not run or timed out).
    fn run_git(
        &self,
        args: &[&str],
        input: Option<&[u8]>,
        index: Option<&Path>,
    ) -> Result<std::process::Output, String> {
        #[cfg(test)]
        {
            tests::GIT_CALLS.with(|c| c.set(c.get() + 1));
            if tests::FAIL_GIT.with(std::cell::Cell::get).is_some_and(|f| args.contains(&f)) {
                return Err(format!("git {} failed: injected by a test", args.join(" ")));
            }
        }
        let hooks = self.git_dir.join("oxgraft-no-hooks");
        // The shared hardening (GRAFT-0125), with hooks pointed at our own empty dir.
        let mut cmd = Command::new("git");
        crate::git::harden(&mut cmd)
            .arg("-c")
            .arg(format!("core.hooksPath={}", hooks.display()))
            .arg("--git-dir")
            .arg(&self.git_dir)
            .arg("--work-tree")
            .arg(&self.workspace)
            .args(args)
            .current_dir(&self.workspace)
            // The user's environment must not redirect these commands to their repo,
            // and no system or global config (filters, hooks, aliases) may apply.
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("GIT_CONFIG")
            .env_remove("GIT_CONFIG_PARAMETERS")
            .env_remove("GIT_CONFIG_COUNT")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", self.git_dir.join("oxgraft-empty.gitconfig"))
            .env("GIT_TERMINAL_PROMPT", "0");
        if let Some(index) = index {
            cmd.env("GIT_INDEX_FILE", index);
        }
        // Bounded (review fix, SPEC-0004 AC57): git opens the workspace's
        // `.gitignore` and `.gitattributes` files, and one that is a named pipe
        // (a tarball can carry one) would block it, and the session, for good.
        let command = args.first().copied().unwrap_or("");
        let timeout = if matches!(command, "ls-files" | "check-ignore") { LIST_TIMEOUT } else { TIMEOUT };
        #[cfg(test)]
        let timeout = tests::GIT_TIMEOUT.with(std::cell::Cell::get).unwrap_or(timeout);
        match crate::git::output_with_input(&mut cmd, input, timeout) {
            Ok(out) => Ok(out),
            Err(crate::git::RunError::Spawn(e)) => Err(format!("git is not available: {e}")),
            Err(crate::git::RunError::TimedOut) => {
                self.timed_out.store(true, std::sync::atomic::Ordering::Relaxed);
                Err(format!(
                    "git {command} took longer than {} s (is a .gitignore or .gitattributes file a pipe?)",
                    timeout.as_secs()
                ))
            }
        }
    }

    /// Record the current state of the workspace. Returns the commit id; if nothing
    /// changed since the last checkpoint, returns that checkpoint's id.
    pub fn snapshot(&self, message: &str) -> Result<String, String> {
        self.timed_out.store(false, std::sync::atomic::Ordering::Relaxed);
        self.locked(|| self.snapshot_locked(message))
    }

    /// Whether the latest [`Self::snapshot`] failed because one of its git
    /// commands ran past its timeout (review-regress3 6, iteration 697,
    /// SPEC-0006 AC352). A snapshot that took that long will take as long
    /// next time, so the caller switches checkpoints off at once rather
    /// than retrying (a stall of up to 10 minutes each).
    pub fn snapshot_timed_out(&self) -> bool {
        self.timed_out.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// [`Self::snapshot`], with the repository lock already held.
    fn snapshot_locked(&self, message: &str) -> Result<String, String> {
        // `git add` treats a directory with its own `.git` as an embedded repo: it
        // fails on one with no commit yet and records only a commit id for one
        // with commits, so edits inside were never captured. Such directories
        // are left out of `add` and their files added by content instead
        // (review fix, SPEC-0004 AC47).
        let nested = self.nested_repos()?;
        let excludes: Vec<String> = nested.iter().map(|r| format!(":(exclude,literal){r}")).collect();
        let mut args = vec!["add", "-A", "--ignore-errors", "--", "."];
        args.extend(excludes.iter().map(String::as_str));
        self.git(&args)?;
        for repo in &nested {
            self.add_by_content(repo)?;
        }
        self.prune_stat_caches(&nested);
        let has_head = self.git(&["rev-parse", "-q", "--verify", "HEAD"]).is_ok();
        let unchanged =
            has_head && self.git(&["diff", "--no-ext-diff", "--no-textconv", "--cached", "--quiet"]).is_ok();
        if !unchanged {
            self.git(&["commit", "-q", "--no-verify", "--allow-empty", "-m", message])?;
        }
        self.git(&["rev-parse", "HEAD"])
    }

    /// Put the workspace back to `commit`. Takes a safety checkpoint first, so the
    /// restore itself can be undone. Files the checkpoints never saw (ignored
    /// ones) are left alone, and so are nested repositories the checkpoint
    /// holds only as a commit id (named in the result, SPEC-0004 AC64).
    pub fn restore(&self, commit: &str) -> Result<Restored, String> {
        let commit = check_commit_id(commit)?;
        self.locked(|| self.restore_locked(commit))
    }

    fn restore_locked(&self, commit: &str) -> Result<Restored, String> {
        let (_, gitlinks) = self.restorable(commit)?;
        let safety = self.snapshot_locked("before restore")?;
        let target =
            if gitlinks.is_empty() { commit.to_string() } else { self.keep_nested(commit, &safety, &gitlinks)? };
        self.git(&["reset", "-q", "--hard", &target])?;
        Ok(Restored { safety, left_alone: gitlinks })
    }

    /// A commit with the tree of `commit`, except that at each of `gitlinks`
    /// it holds what `current` holds there, so `reset --hard` to it puts
    /// back every other path and leaves those directories as they are. A
    /// checkpoint taken before iteration 567 holds a nested repository with
    /// commits (a submodule, a cloned repo) only as a commit id, which can't
    /// be put back; refusing the whole restore for it made every older
    /// checkpoint of such a workspace useless (review fix, SPEC-0004 AC64).
    /// Built in a separate index, so the checkpoint repo's own (and its stat
    /// data) is untouched.
    fn keep_nested(&self, commit: &str, current: &str, gitlinks: &[String]) -> Result<String, String> {
        let index = self.git_dir.join("oxgraft-restore-index");
        let _ = std::fs::remove_file(&index);
        let built = (|| {
            self.git_in(&["read-tree", commit], None, Some(&index))?;
            let mut info = Vec::new();
            for link in gitlinks {
                info.extend_from_slice(format!("0 {}\t{link}\0", "0".repeat(40)).as_bytes());
            }
            let now = self.git(&["ls-tree", "-r", "-z", "--full-tree", current])?;
            for (meta, path) in now.split('\0').filter_map(|e| e.split_once('\t')) {
                if gitlinks.iter().any(|link| under(path, link)) {
                    info.extend_from_slice(format!("{meta}\t{path}\0").as_bytes());
                }
            }
            self.git_in(&["update-index", "-z", "--index-info"], Some(&info), Some(&index))?;
            let tree = self.git_in(&["write-tree"], None, Some(&index))?;
            let message = format!("restore {commit}, nested repositories saved as commit ids left as they are");
            self.git(&["commit-tree", &tree, "-p", commit, "-m", &message])
        })();
        let _ = std::fs::remove_file(&index);
        built
    }

    /// The paths in checkpoint `commit` and the nested repositories it holds
    /// only as commit ids (gitlinks), after checking it exists.
    fn restorable(&self, commit: &str) -> Result<(std::collections::HashSet<String>, Vec<String>), String> {
        self.git(&["rev-parse", "-q", "--verify", &format!("{commit}^{{commit}}")])
            .map_err(|_| format!("no checkpoint `{commit}`"))?;
        let tree = self.git(&["ls-tree", "-r", "-z", "--full-tree", commit])?;
        let entries = || tree.split('\0').filter_map(|e| e.split_once('\t'));
        let gitlinks = entries().filter(|(meta, _)| meta.starts_with("160000 ")).map(|(_, p)| p.to_string()).collect();
        Ok((entries().map(|(_, p)| p.to_string()).collect(), gitlinks))
    }

    /// Put back only the paths the agent's own turns changed after checkpoint
    /// `number` of `records` (GRAFT-0208, after OpenCode's step-attributed
    /// rollback): each returns to its state at that checkpoint, and one that
    /// did not exist then is removed. Paths only the user changed (between
    /// runs, before a restore, or since the last checkpoint) are left alone.
    ///
    /// Attribution comes from the checkpoints: the interval ending at a
    /// `turn N` or `rubric` checkpoint is the agent's, any other interval, and
    /// the changes since the last checkpoint, are not. A path changed in both
    /// is a conflict: without `force` the restore is refused, listing them,
    /// and nothing changes (fail closed). With it, conflicts are restored too.
    ///
    /// Takes a safety checkpoint first and, once it goes ahead, appends it to
    /// `records` as `pre-restore`, so the restore can itself be undone.
    pub fn restore_agent_changes(
        &self,
        records: &mut Vec<crate::session::CheckpointRecord>,
        number: usize,
        force: bool,
    ) -> Result<AgentRestore, String> {
        // Every record is read as a commit below: none may be an option (SPEC-0004 AC77).
        for record in records.iter() {
            check_commit_id(&record.commit)?;
        }
        self.locked(|| self.restore_agent_changes_locked(records, number, force))
    }

    fn restore_agent_changes_locked(
        &self,
        records: &mut Vec<crate::session::CheckpointRecord>,
        number: usize,
        force: bool,
    ) -> Result<AgentRestore, String> {
        let target = records.get(number).ok_or_else(|| format!("no checkpoint {number}"))?.commit.clone();
        let (in_target, mut gitlinks) = self.restorable(&target)?;
        let (mut agent, mut others) = (std::collections::BTreeSet::new(), std::collections::BTreeSet::new());
        for i in number + 1..records.len() {
            let changes = self.changes(&records[i - 1].commit, &records[i].commit)?;
            // Checkpoints saved before iteration 567 hold a nested repository
            // with commits only as a commit id: what changed inside it can't
            // be told or put back, so it is a conflict (review fix, SPEC-0004
            // AC64). One in a later checkpoint is either in the target or
            // added by the diff from the checkpoint before it, so the diffs
            // read here find them all without listing each later tree
            // (review fix, SPEC-0004 AC69).
            gitlinks.extend(changes.iter().filter(|(_, link)| *link).map(|(p, _)| p.clone()));
            let changed = changes.into_iter().map(|(p, _)| p);
            if !is_agent_label(&records[i].label) {
                others.extend(changed);
                continue;
            }
            // Within an agent interval, a path counts as only the agent's when
            // one of the turn's file tools changed it or a tool that can
            // change any path ran (a shell command, say). Any other path was
            // changed by someone else while the turn ran, or the checkpoint
            // doesn't say (recorded before this was tracked, or `rubric`):
            // it counts for both sides, so it is a conflict (fail closed,
            // review fix, SPEC-0004 AC60).
            for path in changed {
                let own = records[i].touched.as_ref().is_some_and(|t| t.any || t.paths.contains(&path));
                if !own {
                    others.insert(path.clone());
                }
                agent.insert(path);
            }
        }
        gitlinks.sort();
        gitlinks.dedup();
        let safety = self.snapshot_locked("before restore")?;
        let last = &records.last().ok_or("no checkpoints")?.commit;
        others.extend(self.changed_files(last, &safety)?);
        agent.retain(|p| !gitlinks.iter().any(|link| under(p, link)));
        let conflicts: Vec<String> = agent.intersection(&others).cloned().collect();
        if (!conflicts.is_empty() || !gitlinks.is_empty()) && !force {
            let mut error = Vec::new();
            if !conflicts.is_empty() {
                error.push(format!(
                    "{} path(s) were changed both by the agent and by someone else (between runs, while the \
                     agent's turn ran but not by its tools, or since the last checkpoint; or the checkpoint does \
                     not record which tools ran): {}",
                    conflicts.len(),
                    conflicts.join(", ")
                ));
            }
            if !gitlinks.is_empty() {
                error.push(format!(
                    "{} nested git repositor{} saved by an older version only as a commit id, so what changed \
                     inside can't be told or restored: {}",
                    gitlinks.len(),
                    if gitlinks.len() == 1 { "y was" } else { "ies were" },
                    gitlinks.join(", ")
                ));
            }
            return Err(format!(
                "{}; nothing was restored. Pass --force to restore {}, or restore the whole workspace without \
                 --only-agent",
                error.join("; "),
                if gitlinks.is_empty() { "them too" } else { "the rest (nested repositories are left as they are)" }
            ));
        }
        records.push(crate::session::CheckpointRecord {
            label: "pre-restore".into(),
            commit: safety.clone(),
            touched: None,
        });
        let (restored, removed): (Vec<String>, Vec<String>) = agent.into_iter().partition(|p| in_target.contains(p));
        // Removals first: a file the agent turned into a directory comes back
        // once the files it made inside are gone.
        for path in &removed {
            self.remove_file(path)?;
        }
        if !restored.is_empty() {
            let list: Vec<u8> = restored.iter().flat_map(|p| format!(":(literal){p}\0").into_bytes()).collect();
            self.git_with_input(
                &["checkout", "-q", &target, "--pathspec-from-file=-", "--pathspec-file-nul"],
                Some(&list),
            )?;
        }
        let forced = if force { conflicts } else { Vec::new() };
        Ok(AgentRestore { safety, restored, removed, forced, left_alone: gitlinks })
    }

    /// Remove the workspace file at `rel` (a path from a checkpoint diff) and
    /// the directories it leaves empty. Refuses a path through a symlink, so
    /// nothing outside the workspace is ever removed.
    fn remove_file(&self, rel: &str) -> Result<(), String> {
        let path = self.workspace.join(rel);
        let mut dir = path.parent();
        if !path.starts_with(&self.workspace) || rel.split('/').any(|c| c == ".." || c.is_empty()) {
            return Err(format!("{rel} is not a path inside the workspace; nothing was removed there"));
        }
        while let Some(d) = dir.filter(|d| *d != self.workspace) {
            if std::fs::symlink_metadata(d).is_ok_and(|m| m.file_type().is_symlink()) {
                return Err(format!("{rel} is below a symbolic link; nothing was removed there"));
            }
            dir = d.parent();
        }
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("cannot remove {rel}: {e}")),
        }
        let mut dir = path.parent();
        while let Some(d) = dir.filter(|d| *d != self.workspace && d.starts_with(&self.workspace)) {
            if std::fs::remove_dir(d).is_err() {
                break; // not empty (or gone): stop
            }
            dir = d.parent();
        }
        Ok(())
    }

    /// Paths changed between two checkpoints, relative to the workspace. A
    /// rename lists both its source and its destination (`--no-renames`):
    /// with rename detection git names only the destination, so an
    /// agent-only restore would never bring the source back and a user's
    /// rename of an agent-edited file would not show as a conflict (review
    /// fix, SPEC-0004 AC59).
    pub fn changed_files(&self, from: &str, to: &str) -> Result<Vec<String>, String> {
        let (from, to) = (check_commit_id(from)?, check_commit_id(to)?);
        let out = self.git(&[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--name-only",
            "-z",
            "--end-of-options",
            from,
            to,
        ])?;
        Ok(out.split('\0').filter(|s| !s.is_empty()).map(str::to_string).collect())
    }

    /// Like [`Self::changed_files`], with whether `to` holds each path as a
    /// gitlink (a nested repository saved only as a commit id).
    fn changes(&self, from: &str, to: &str) -> Result<Vec<(String, bool)>, String> {
        // `--ignore-submodules=none` beats the hardening's
        // `diff.ignoreSubmodules=all`, which would hide gitlinks; between two
        // commits it only compares their ids.
        let (from, to) = (check_commit_id(from)?, check_commit_id(to)?);
        let args = [
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--ignore-submodules=none",
            "--raw",
            "-z",
            "--end-of-options",
        ];
        let out = self.git(&[&args[..], &[from, to]].concat())?;
        // `:<old mode> <new mode> <old id> <new id> <status>\0<path>\0` per path.
        let mut fields = out.split('\0');
        let mut changes = Vec::new();
        while let Some(meta) = fields.next() {
            if meta.is_empty() {
                continue;
            }
            let path = fields.next().ok_or_else(|| format!("git diff --raw: no path after `{meta}`"))?;
            changes.push((path.to_string(), meta.split(' ').nth(1) == Some("160000")));
        }
        Ok(changes)
    }

    /// The patch between two checkpoints (GRAFT-0088).
    /// Both must be commit ids ([`is_commit_id`]); `--end-of-options` keeps
    /// them revisions in any case (SPEC-0004 AC77).
    pub fn diff_patch(&self, from: &str, to: &str) -> Result<String, String> {
        let (from, to) = (check_commit_id(from)?, check_commit_id(to)?);
        self.git(&["diff", "--no-ext-diff", "--no-textconv", "--no-color", "--end-of-options", from, to])
    }

    /// `git diff --stat` between two checkpoints, which must be commit ids
    /// (SPEC-0004 AC77).
    pub fn diff_stat(&self, from: &str, to: &str) -> Result<String, String> {
        let (from, to) = (check_commit_id(from)?, check_commit_id(to)?);
        self.git(&["diff", "--no-ext-diff", "--no-textconv", "--stat", "--end-of-options", from, to])
    }

    /// Directories below the workspace root that hold their own `.git` (a
    /// directory or a gitdir file) and aren't ignored, relative with `/`. The
    /// walk skips ignored directories (as git lists them), the default
    /// excludes, `.git` itself and symlinks.
    ///
    /// A `.gitignore` or `.gitattributes` that is a pipe or device in any
    /// directory walked is an error (SPEC-0004 AC57): `git add` would block
    /// on it. One the walk can't reach before `ls-files` reads it (a
    /// `.gitignore` below the top) ends `ls-files` at [`LIST_TIMEOUT`].
    fn nested_repos(&self) -> Result<Vec<String>, String> {
        if let Some(p) = special_rule_file(&self.workspace) {
            return Err(special(&p));
        }
        let ignored = self.git(&["ls-files", "-z", "-o", "-i", "--exclude-standard", "--directory"])?;
        let ignored: std::collections::HashSet<&str> =
            ignored.split('\0').filter_map(|p| p.strip_suffix('/')).collect();
        let excluded: Vec<&str> = EXCLUDES.iter().map(|e| e.trim_end_matches('/')).collect();
        let mut found = Vec::new();
        let mut stack = vec![(self.workspace.clone(), String::new())];
        while let Some((dir, rel)) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else { continue };
            for entry in entries.flatten() {
                let Ok(kind) = entry.file_type() else { continue };
                let Some(name) = entry.file_name().to_str().map(str::to_string) else { continue };
                if !kind.is_dir() || name == ".git" || excluded.contains(&name.as_str()) {
                    continue;
                }
                let child = if rel.is_empty() { name } else { format!("{rel}/{name}") };
                if ignored.contains(child.as_str()) {
                    continue;
                }
                if let Some(p) = special_rule_file(&entry.path()) {
                    return Err(special(&p));
                }
                if std::fs::symlink_metadata(entry.path().join(".git")).is_ok() {
                    found.push(child);
                    continue; // repos inside it are captured with it (`.git` entries skipped)
                }
                stack.push((entry.path(), child));
            }
        }
        found.sort();
        Ok(found)
    }

    /// The stat cache file of nested repository `repo`.
    fn stat_cache(&self, repo: &str) -> PathBuf {
        self.git_dir.join(STAT_CACHE_DIR).join(format!("{:016x}", fnv(repo)))
    }

    /// Remove the stat caches of nested repositories that are gone.
    fn prune_stat_caches(&self, nested: &[String]) {
        let keep: std::collections::HashSet<PathBuf> = nested.iter().map(|r| self.stat_cache(r)).collect();
        let Ok(entries) = std::fs::read_dir(self.git_dir.join(STAT_CACHE_DIR)) else { return };
        for entry in entries.flatten() {
            if !keep.contains(&entry.path()) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }

    /// A fingerprint of the ignore rules that apply to the files of nested
    /// repository `repo`: the path and contents of every rule file
    /// `check-ignore` reads for them (`.gitignore` in the workspace
    /// directories above it and `found` below it, the checkpoint repo's
    /// `info/exclude` and git's default global excludes file). Contents, not
    /// stat data: rule files are small, and a just-written one is then never
    /// racily clean. `None` when one can't be read, is not a regular file or
    /// is over [`RULE_FILE_CAP`] (read no further: fail closed, every file is
    /// then checked). A symlinked rule file in the workspace is fingerprinted
    /// as a link, never followed: git does not read it either, and following
    /// it could read a huge or endless file (review fix, SPEC-0004 AC67).
    fn rules_fingerprint(&self, repo: &str, found: Vec<PathBuf>) -> Option<String> {
        // (path, in the work tree): git follows a symlinked `info/exclude` or
        // global excludes file, but not a `.gitignore` in the work tree.
        let mut found: Vec<(PathBuf, bool)> = found.into_iter().map(|f| (f, true)).collect();
        let mut dir = self.workspace.clone();
        found.push((dir.join(".gitignore"), true));
        let mut parts: Vec<&str> = repo.split('/').collect();
        parts.pop();
        for part in parts {
            dir.push(part);
            found.push((dir.join(".gitignore"), true));
        }
        found.push((self.git_dir.join("info/exclude"), false));
        let var = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
        found.extend(var("XDG_CONFIG_HOME").map(|d| (d.join("git/ignore"), false)));
        found.extend(var("HOME").map(|d| (d.join(".config/git/ignore"), false)));
        found.sort();
        let mut bytes = Vec::new();
        for (file, in_tree) in &found {
            let in_tree = *in_tree;
            bytes.extend_from_slice(file.to_string_lossy().as_bytes());
            let meta = if in_tree { std::fs::symlink_metadata(file) } else { std::fs::metadata(file) };
            match meta {
                Ok(meta) if in_tree && meta.file_type().is_symlink() => bytes.extend_from_slice(b"\0link\0"),
                Ok(meta) if meta.is_file() => {
                    // Capped: a "regular" file such as `/proc/self/pagemap`
                    // reports size 0 and never ends.
                    let mut content = Vec::new();
                    let opened = std::fs::File::open(file).ok()?;
                    std::io::Read::read_to_end(&mut std::io::Read::take(opened, RULE_FILE_CAP + 1), &mut content)
                        .ok()?;
                    if content.len() as u64 > RULE_FILE_CAP {
                        return None;
                    }
                    bytes.extend_from_slice(format!("\0{}\0", content.len()).as_bytes());
                    bytes.extend_from_slice(&content);
                }
                Ok(_) => return None,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => bytes.extend_from_slice(b"\0-\0"),
                Err(_) => return None,
            }
        }
        let hash =
            bytes.iter().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3));
        Some(format!("{hash:016x}"))
    }

    /// Put the files of the nested repository `repo` into the index by content,
    /// as ordinary files: every regular file below it except `.git` entries and
    /// what the workspace's or its own ignore rules exclude. Index entries
    /// under it that are gone (or an old gitlink for it) are dropped.
    ///
    /// A file whose stat data (see [`Stat`]) matches what the stat cache
    /// recorded when it was last hashed, and whose index entry still holds
    /// that blob, is not read again: without this every snapshot re-read
    /// every byte of every nested repository (review fix, SPEC-0004 AC65).
    /// Git never runs inside the nested repository. Returns how many files
    /// were hashed.
    fn add_by_content(&self, repo: &str) -> Result<usize, String> {
        let start = nanos(std::time::SystemTime::now()).unwrap_or(i128::MAX);
        let trusted_before = start.saturating_sub(i128::try_from(RACY.as_nanos()).unwrap_or(i128::MAX));
        let excluded: Vec<&str> = EXCLUDES.iter().map(|e| e.trim_end_matches('/')).collect();
        let mut files: Vec<(String, bool, Option<Stat>)> = Vec::new();
        let mut rule_files = Vec::new();
        let mut stack = vec![(self.workspace.join(repo), repo.to_string())];
        while let Some((dir, rel)) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else { continue };
            for entry in entries.flatten() {
                let Ok(meta) = std::fs::symlink_metadata(entry.path()) else { continue };
                // Names git can't take through --stdin-paths (a newline ends
                // the line, a carriage return before it is dropped) or that
                // aren't UTF-8 are left out, consistently on every snapshot
                // (SPEC-0004 AC68); so are links and special files.
                let Some(name) = entry.file_name().to_str().map(str::to_string) else { continue };
                if name == ".git" || name.contains(['\n', '\r']) {
                    continue;
                }
                let child = format!("{rel}/{name}");
                if meta.is_dir() {
                    if !excluded.contains(&name.as_str()) {
                        stack.push((entry.path(), child));
                    }
                } else if meta.is_file() {
                    if name == ".gitignore" {
                        rule_files.push(entry.path());
                    }
                    files.push((child, executable(&meta), Stat::of(&meta)));
                }
            }
        }
        let cache_file = self.stat_cache(repo);
        let text = std::fs::read_to_string(&cache_file).unwrap_or_default();
        let (first, rest) = text.split_once('\n').unwrap_or_default();
        // Split on `\n` only: `lines()` would also drop a `\r` (AC68).
        let cache: std::collections::HashMap<String, (Stat, String)> =
            rest.split('\n').filter_map(Stat::parse).collect();
        let mut rules = self.rules_fingerprint(repo, rule_files);
        // A path in the cache was not ignored when it was cached; under the
        // same rule files it still isn't, so only the others are checked.
        let rules_unchanged = rules.as_deref().is_some_and(|r| first.strip_prefix("rules ") == Some(r));
        let check: Vec<&str> =
            files.iter().map(|(p, ..)| p.as_str()).filter(|p| !rules_unchanged || !cache.contains_key(*p)).collect();
        if !check.is_empty() {
            // With `-z` the paths are taken as they are (no C-unquoting), and
            // `./` first stops a name like `:(top)lib` being read as pathspec
            // magic (which `check-ignore` refuses, so nothing was ignored;
            // it refuses `--literal-pathspecs` too); git echoes each path as
            // given (SPEC-0004 AC66).
            let list: Vec<u8> =
                check.iter().flat_map(|p| b"./".iter().chain(p.as_bytes()).chain(&[0])).copied().collect();
            let out = self.run_git(&["check-ignore", "--no-index", "-z", "--stdin"], Some(&list), None);
            // `check-ignore` exits 0 when some path is ignored, 1 when none is.
            match out {
                Ok(out) if matches!(out.status.code(), Some(0 | 1)) => {
                    let ignored = String::from_utf8_lossy(&out.stdout);
                    let ignored: std::collections::HashSet<&str> =
                        ignored.split('\0').filter_map(|p| p.strip_prefix("./")).collect();
                    files.retain(|(p, ..)| !ignored.contains(p.as_str()));
                }
                // The files are captured this time, but the cache must not
                // vouch for them: with no rule fingerprint the next snapshot
                // checks every file again (review fix, SPEC-0004 AC70).
                _ => rules = None,
            }
        }
        let mut info = Vec::new();
        let literal = format!(":(literal){repo}");
        // `<mode> <blob> <stage>\t<path>` per entry.
        let indexed = self.git(&["ls-files", "-s", "-z", "--", &literal])?;
        let indexed: std::collections::HashMap<&str, (&str, &str)> = indexed
            .split('\0')
            .filter_map(|e| e.split_once('\t'))
            .filter_map(|(meta, path)| {
                let mut f = meta.split(' ');
                Some((path, (f.next()?, f.next()?)))
            })
            .collect();
        let keep: std::collections::HashSet<&str> = files.iter().map(|(p, ..)| p.as_str()).collect();
        for gone in indexed.keys().filter(|p| !keep.contains(*p)) {
            info.extend_from_slice(format!("0 {}\t{gone}\0", "0".repeat(40)).as_bytes());
        }
        let mode_of = |exec: bool| if exec { "100755" } else { "100644" };
        // Each file's blob: from the cache when its stat data and index entry
        // still match, else hashed below.
        let mut blobs: Vec<Option<String>> = files
            .iter()
            .map(|(path, exec, stat)| {
                let (cached_stat, blob) = cache.get(path)?;
                let fresh = stat.as_ref().is_some_and(|s| s == cached_stat && s.mtime < trusted_before);
                (fresh && indexed.get(path.as_str()) == Some(&(mode_of(*exec), blob.as_str()))).then(|| blob.clone())
            })
            .collect();
        let todo: Vec<usize> = (0..files.len()).filter(|&i| blobs[i].is_none()).collect();
        if !todo.is_empty() {
            // `./` first: git C-unquotes a `--stdin-paths` line that starts
            // with `"`, which could name any file outside the workspace
            // (review fix, SPEC-0004 AC66); it never unquotes this one.
            let paths: Vec<u8> =
                todo.iter().flat_map(|&i| b"./".iter().chain(files[i].0.as_bytes()).chain(b"\n")).copied().collect();
            let hashes = self.git_with_input(&["hash-object", "-w", "--no-filters", "--stdin-paths"], Some(&paths))?;
            let hashes: Vec<&str> = hashes.lines().collect();
            if hashes.len() != todo.len() {
                return Err(format!("git hash-object returned {} ids for {} files", hashes.len(), todo.len()));
            }
            for (&i, hash) in todo.iter().zip(hashes) {
                let (path, exec, _) = &files[i];
                info.extend_from_slice(format!("{} {hash}\t{path}\0", mode_of(*exec)).as_bytes());
                blobs[i] = Some(hash.to_string());
            }
        }
        if !info.is_empty() {
            self.git_with_input(&["update-index", "-z", "--index-info"], Some(&info))?;
        }
        // Only files old enough not to be racily clean go in the cache.
        let mut lines = format!("rules {}\n", rules.as_deref().unwrap_or("-"));
        for ((path, _, stat), blob) in files.iter().zip(&blobs) {
            if let (Some(stat), Some(blob)) = (stat, blob)
                && stat.mtime < trusted_before
            {
                lines.push_str(&stat.line(blob, path));
            }
        }
        // Best effort: without a cache the next snapshot only hashes again.
        let _ = std::fs::create_dir_all(self.git_dir.join(STAT_CACHE_DIR));
        let tmp = cache_file.with_extension("tmp");
        if std::fs::write(&tmp, lines).and_then(|()| std::fs::rename(&tmp, &cache_file)).is_err() {
            let _ = std::fs::remove_file(&cache_file);
        }
        Ok(todo.len())
    }
}

/// One try at Oxgraft's lock on a checkpoint repository (SPEC-0004 AC72):
/// `Ok(Some(file))` holds it until `file` is dropped (or the process ends,
/// however it ends), `Ok(None)` means someone else holds it, and `Err` means
/// it can't be taken here. On Unix an exclusive `flock`; on Windows the
/// file opened with no sharing, which no other handle can open meanwhile.
#[cfg(unix)]
fn try_lock_file(path: &Path) -> std::io::Result<Option<std::fs::File>> {
    let file = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(path)?;
    loop {
        match rustix::fs::flock(&file, rustix::fs::FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => return Ok(Some(file)),
            Err(rustix::io::Errno::WOULDBLOCK) => return Ok(None),
            Err(rustix::io::Errno::INTR) => {}
            Err(e) => return Err(e.into()),
        }
    }
}

#[cfg(windows)]
fn try_lock_file(path: &Path) -> std::io::Result<Option<std::fs::File>> {
    use std::os::windows::fs::OpenOptionsExt as _;
    const ERROR_SHARING_VIOLATION: i32 = 32;
    match std::fs::OpenOptions::new().create(true).truncate(false).write(true).share_mode(0).open(path) {
        Ok(file) => Ok(Some(file)),
        Err(e) if e.raw_os_error() == Some(ERROR_SHARING_VIOLATION) => Ok(None),
        Err(e) => Err(e),
    }
}

#[cfg(not(any(unix, windows)))]
fn try_lock_file(_: &Path) -> std::io::Result<Option<std::fs::File>> {
    Err(std::io::ErrorKind::Unsupported.into())
}

#[cfg(unix)]
fn executable(meta: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn executable(_: &std::fs::Metadata) -> bool {
    false
}

fn same(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::Touched;

    thread_local! {
        /// git commands run on this thread.
        pub(super) static GIT_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
        /// A git argument (say a subcommand) whose commands fail on this thread.
        pub(super) static FAIL_GIT: std::cell::Cell<Option<&'static str>> = const { std::cell::Cell::new(None) };
        /// A timeout for every git command on this thread, in place of the real ones.
        pub(super) static GIT_TIMEOUT: std::cell::Cell<Option<std::time::Duration>> =
            const { std::cell::Cell::new(None) };
        /// How long a snapshot on this thread waits for the repository lock.
        pub(super) static LOCK_WAIT_FOR: std::cell::Cell<Option<std::time::Duration>> =
            const { std::cell::Cell::new(None) };
    }

    fn git_available() -> bool {
        Command::new("git").arg("--version").output().is_ok_and(|o| o.status.success())
    }

    // SPEC-0004 AC7
    #[test]
    fn snapshots_and_restores_without_touching_the_users_repo() {
        if !git_available() {
            eprintln!("git not installed; skipping");
            return;
        }
        let ws = std::env::temp_dir().join(format!("oxgraft-cp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(ws.join("src")).unwrap();
        std::fs::create_dir_all(ws.join("node_modules/x")).unwrap();
        std::fs::write(ws.join("src/a.txt"), "one\n").unwrap();
        std::fs::write(ws.join("src/old.txt"), "old\n").unwrap();
        std::fs::write(ws.join(".gitignore"), "secret.log\n").unwrap();
        std::fs::write(ws.join("secret.log"), "keep me\n").unwrap();
        std::fs::write(ws.join("node_modules/x/big.js"), "x").unwrap();

        let git_dir = std::env::temp_dir().join(format!("oxgraft-cp-git-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&git_dir);
        let cp = Checkpoints::open_at(&ws, &git_dir).unwrap();
        let base = cp.snapshot("turn 0").unwrap();
        assert_eq!(cp.snapshot("turn 0 again").unwrap(), base, "no change, no new checkpoint");

        // Changes made any way (edits, new files, deletes) are captured.
        std::fs::write(ws.join("src/a.txt"), "two\n").unwrap();
        std::fs::write(ws.join("src/new.txt"), "new\n").unwrap();
        std::fs::remove_file(ws.join("src/old.txt")).unwrap();
        let after = cp.snapshot("turn 1").unwrap();
        assert_ne!(after, base);
        assert!(cp.diff_stat(&base, &after).unwrap().contains("a.txt"));

        let safety = cp.restore(&base).unwrap().safety;
        assert_eq!(std::fs::read_to_string(ws.join("src/a.txt")).unwrap(), "one\n");
        assert!(!ws.join("src/new.txt").exists(), "files added after the checkpoint are removed");
        assert!(ws.join("src/old.txt").exists(), "deleted files come back");
        assert_eq!(std::fs::read_to_string(ws.join("secret.log")).unwrap(), "keep me\n", "ignored files untouched");
        assert!(ws.join("node_modules/x/big.js").exists());
        assert!(!ws.join(".git").exists(), "the user's repo is never created or touched");

        // The restore can itself be undone.
        cp.restore(&safety).unwrap();
        assert_eq!(std::fs::read_to_string(ws.join("src/a.txt")).unwrap(), "two\n");
        assert!(cp.restore("nonexistent").is_err());
        let _ = std::fs::remove_dir_all(&ws);
        let _ = std::fs::remove_dir_all(&git_dir);
    }

    // SPEC-0004 AC7: a repository can't plant the checkpoint repo or its hooks.
    #[test]
    fn checkpoint_repo_is_never_inside_the_workspace() {
        if !git_available() {
            return;
        }
        let ws = std::env::temp_dir().join(format!("oxgraft-cp-planted-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        // What an attacker would ship: an old-style repo whose config runs a command.
        let planted = ws.join(".oxgraft/checkpoints.git");
        std::fs::create_dir_all(planted.join("hooks")).unwrap();
        std::fs::write(planted.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(planted.join("config"), "[core]\n\tfsmonitor = touch PWNED\n").unwrap();
        std::fs::write(ws.join("a.txt"), "a").unwrap();
        assert!(Checkpoints::open_at(&ws, &planted).is_err(), "a git dir inside the workspace is refused");
        let location = Checkpoints::location(&ws).unwrap();
        assert!(!location.starts_with(&ws), "{}", location.display());

        let git_dir = std::env::temp_dir().join(format!("oxgraft-cp-planted-git-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&git_dir);
        let cp = Checkpoints::open_at(&ws, &git_dir).unwrap();
        cp.snapshot("start").unwrap();
        assert!(!ws.join("PWNED").exists());
        let _ = std::fs::remove_dir_all(&ws);
        let _ = std::fs::remove_dir_all(&git_dir);
    }

    fn fresh(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("oxgraft-cp-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d.canonicalize().unwrap()
    }

    // SPEC-0004 AC46: restore gives back the exact bytes whatever the
    // workspace's `.gitattributes` says, also for a repo made before the fix.
    #[test]
    fn restore_keeps_exact_bytes_under_gitattributes() {
        if !git_available() {
            return;
        }
        let (ws, git_dir) = (fresh("eol"), fresh("eol-git"));
        std::fs::write(ws.join(".gitattributes"), "* text=auto\n*.txt eol=lf ident\n").unwrap();
        std::fs::write(ws.join("a.txt"), "one\r\ntwo\r\n$Id$\r\n").unwrap();
        let cp = Checkpoints::open_at(&ws, &git_dir).unwrap();
        let base = cp.snapshot("t0").unwrap();
        std::fs::write(ws.join("a.txt"), "changed\r\n").unwrap();
        cp.snapshot("t1").unwrap();
        // An existing repo without the attributes file gets it on open.
        std::fs::remove_file(git_dir.join("info/attributes")).unwrap();
        let cp = Checkpoints::open_at(&ws, &git_dir).unwrap();
        cp.restore(&base).unwrap();
        let got = std::fs::read(ws.join("a.txt")).unwrap();
        let _ = std::fs::remove_dir_all(&ws);
        let _ = std::fs::remove_dir_all(&git_dir);
        assert_eq!(
            String::from_utf8_lossy(&got),
            "one\r\ntwo\r\n$Id$\r\n",
            "restore did not give back the exact bytes"
        );
    }

    // SPEC-0004 AC71 (review fix, iteration 629): NUL-separated git output is
    // read exactly, so a changed path starting with a space keeps it.
    #[test]
    fn changed_paths_keep_a_leading_space() {
        let (ws, git_dir) = (fresh("space"), fresh("space-git"));
        std::fs::write(ws.join(" a"), "one\n").unwrap();
        std::fs::write(ws.join("b"), "one\n").unwrap();
        let cp = Checkpoints::open_at(&ws, &git_dir).unwrap();
        let t0 = cp.snapshot("turn 1").unwrap();
        std::fs::write(ws.join(" a"), "two\n").unwrap();
        std::fs::write(ws.join("b"), "two\n").unwrap();
        let t1 = cp.snapshot("turn 2").unwrap();
        let changed = cp.changed_files(&t0, &t1).unwrap();
        let _ = std::fs::remove_dir_all(&ws);
        let _ = std::fs::remove_dir_all(&git_dir);
        assert_eq!(changed, vec![" a".to_string(), "b".to_string()]);
    }

    // SPEC-0004 AC47: nested git repositories, with no commit yet or with
    // commits, don't break snapshots, and the files inside them are captured
    // and restored like any others (`.git` and ignored files left alone).
    #[test]
    fn files_in_nested_repos_are_captured_and_restored() {
        if !git_available() {
            return;
        }
        for committed in [false, true] {
            let (ws, git_dir) = (fresh("nested"), fresh("nested-git"));
            let lib = ws.join("vendor/lib");
            std::fs::create_dir_all(&lib).unwrap();
            let g = |args: &[&str]| {
                let ok = Command::new("git")
                    .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"])
                    .args(args)
                    .current_dir(&lib)
                    .output()
                    .unwrap();
                assert!(ok.status.success(), "{}", String::from_utf8_lossy(&ok.stderr));
            };
            g(&["init", "-q"]);
            std::fs::write(lib.join("x.c"), "original\n").unwrap();
            std::fs::write(lib.join(".gitignore"), "*.o\n").unwrap();
            std::fs::write(lib.join("junk.o"), "build output\n").unwrap();
            std::fs::write(ws.join("top.txt"), "top\n").unwrap();
            if committed {
                g(&["add", "x.c", ".gitignore"]);
                g(&["commit", "-qm", "x"]);
            }
            let cp = Checkpoints::open_at(&ws, &git_dir).unwrap();
            let base = cp.snapshot("t0").unwrap();
            std::fs::write(lib.join("x.c"), "broken by the agent\n").unwrap();
            std::fs::write(lib.join("new.c"), "new\n").unwrap();
            std::fs::write(lib.join("junk.o"), "rebuilt\n").unwrap();
            let after = cp.snapshot("t1").unwrap();
            assert_ne!(after, base, "an edit inside a nested repo is a change");
            assert_eq!(cp.changed_files(&base, &after).unwrap(), ["vendor/lib/new.c", "vendor/lib/x.c"]);
            cp.restore(&base).unwrap();
            let got = std::fs::read_to_string(lib.join("x.c")).unwrap();
            let (new_gone, junk) = (!lib.join("new.c").exists(), std::fs::read_to_string(lib.join("junk.o")).unwrap());
            let head_ok = lib.join(".git/HEAD").is_file();
            let _ = std::fs::remove_dir_all(&ws);
            let _ = std::fs::remove_dir_all(&git_dir);
            assert_eq!(
                got, "original\n",
                "undo did not restore a file inside a nested git repo (committed: {committed})"
            );
            assert!(new_gone && head_ok, "committed: {committed}");
            assert_eq!(junk, "rebuilt\n", "ignored files are left alone");
        }
    }

    // SPEC-0004 AC57: a `.gitignore` or `.gitattributes` that is a named pipe,
    // at the top or below it, makes a snapshot fail at once (checkpoints go
    // off) instead of blocking `git add` for good.
    #[cfg(unix)]
    #[test]
    fn fifo_rule_files_fail_the_snapshot_without_blocking() {
        if !git_available() {
            return;
        }
        for fifo in [".gitignore", ".gitattributes", "sub/.gitattributes"] {
            let d = fresh(&format!("fifo-{}", fifo.replace(['.', '/'], "_")));
            let (ws, store) = (d.join("ws"), d.join("store"));
            std::fs::create_dir_all(ws.join("sub")).unwrap();
            std::fs::write(ws.join("sub/a.txt"), "a\n").unwrap();
            assert!(Command::new("mkfifo").arg(ws.join(fifo)).status().unwrap().success());
            let cp = Checkpoints::open_at(&ws, &store.join("cp.git")).unwrap();
            let start = std::time::Instant::now();
            let err = cp.snapshot("start").unwrap_err();
            assert!(err.contains("not a regular file"), "{fifo}: {err}");
            assert!(start.elapsed() < LIST_TIMEOUT, "{fifo}: took {:?}", start.elapsed());
            let _ = std::fs::remove_dir_all(&d);
        }
    }

    // SPEC-0004 AC47, AC64: a checkpoint that holds a nested repo only as a
    // commit id (taken before the fix) restores the rest and names it.
    #[test]
    fn checkpoints_with_gitlinks_restore_the_rest() {
        if !git_available() {
            return;
        }
        let (ws, git_dir) = (fresh("gitlink"), fresh("gitlink-git"));
        std::fs::write(ws.join("a.txt"), "a\n").unwrap();
        let cp = Checkpoints::open_at(&ws, &git_dir).unwrap();
        cp.snapshot("t0").unwrap();
        let blob = cp.git(&["rev-parse", "HEAD"]).unwrap();
        cp.git(&["update-index", "--add", "--cacheinfo", &format!("160000,{blob},sub")]).unwrap();
        cp.git(&["commit", "-q", "-m", "old style"]).unwrap();
        let old = cp.git(&["rev-parse", "HEAD"]).unwrap();
        std::fs::write(ws.join("a.txt"), "changed\n").unwrap();
        let done = cp.restore(&old);
        let a = std::fs::read_to_string(ws.join("a.txt")).unwrap();
        let _ = std::fs::remove_dir_all(&ws);
        let _ = std::fs::remove_dir_all(&git_dir);
        assert_eq!(done.unwrap().left_alone, ["sub"]);
        assert_eq!(a, "a\n");
    }

    /// Record a checkpoint; a `turn N` one as a turn that ran a shell command.
    fn record(cp: &Checkpoints, records: &mut Vec<crate::session::CheckpointRecord>, label: &str) {
        let touched = is_agent_label(label).then(|| Touched { paths: Vec::new(), any: true });
        record_with(cp, records, label, touched);
    }

    fn record_with(
        cp: &Checkpoints,
        records: &mut Vec<crate::session::CheckpointRecord>,
        label: &str,
        touched: Option<Touched>,
    ) {
        let commit = cp.snapshot(label).unwrap();
        if records.last().is_none_or(|r: &crate::session::CheckpointRecord| r.commit != commit) {
            records.push(crate::session::CheckpointRecord { label: label.into(), commit, touched });
        }
    }

    /// A turn whose only tools were file tools that changed `paths`.
    fn named(paths: &[&str]) -> Option<Touched> {
        Some(Touched { paths: paths.iter().map(|p| p.to_string()).collect(), any: false })
    }

    // SPEC-0004 AC60 (review fix R7): with a `pre-turn` checkpoint before the
    // tools run, a user's edit made while the model was thinking is the
    // user's; one made while the tools ran, to a path no file tool of the
    // turn changed and with no shell command in the turn, is a conflict; a
    // checkpoint that doesn't record its tools makes every path a conflict.
    #[test]
    fn user_edits_made_while_a_turn_runs_are_not_the_agents() {
        if !git_available() {
            return;
        }
        let setup = |name: &str| {
            let (ws, git_dir) = (fresh(name), fresh(&format!("{name}-git")));
            std::fs::write(ws.join("a.txt"), "a0\n").unwrap();
            std::fs::write(ws.join("notes.txt"), "n0\n").unwrap();
            let cp = Checkpoints::open_at(&ws, &git_dir).unwrap();
            let mut records = Vec::new();
            record(&cp, &mut records, "start");
            (ws, git_dir, cp, records)
        };
        let user = "n1: an hour of the user's work in their editor\n";
        let cleanup = |ws: &Path, git_dir: &Path| {
            let notes = std::fs::read_to_string(ws.join("notes.txt")).unwrap();
            let a = std::fs::read_to_string(ws.join("a.txt")).unwrap();
            let _ = std::fs::remove_dir_all(ws);
            let _ = std::fs::remove_dir_all(git_dir);
            (a, notes)
        };

        // While the model thinks: the pre-turn checkpoint takes the user's edit.
        let (ws, git_dir, cp, mut records) = setup("r7-think");
        std::fs::write(ws.join("notes.txt"), user).unwrap();
        record_with(&cp, &mut records, "pre-turn 1", None);
        std::fs::write(ws.join("a.txt"), "a1 agent\n").unwrap();
        record_with(&cp, &mut records, "turn 1", named(&["a.txt"]));
        let done = cp.restore_agent_changes(&mut records, 0, false).unwrap();
        assert_eq!(done.restored, ["a.txt"]);
        assert_eq!(cleanup(&ws, &git_dir), ("a0\n".to_string(), user.to_string()));

        // While the tools run, with no shell command: a conflict, until --force.
        let (ws, git_dir, cp, mut records) = setup("r7-tools");
        std::fs::write(ws.join("notes.txt"), user).unwrap();
        std::fs::write(ws.join("a.txt"), "a1 agent\n").unwrap();
        record_with(&cp, &mut records, "turn 1", named(&["a.txt"]));
        let err = cp.restore_agent_changes(&mut records, 0, false).unwrap_err();
        assert!(err.contains("notes.txt") && !err.contains("a.txt"), "{err}");
        assert_eq!(cleanup(&ws, &git_dir), ("a1 agent\n".to_string(), user.to_string()), "refused: unchanged");

        // A checkpoint that doesn't record its tools: every path is a conflict.
        let (ws, git_dir, cp, mut records) = setup("r7-legacy");
        std::fs::write(ws.join("a.txt"), "a1 agent\n").unwrap();
        record_with(&cp, &mut records, "turn 1", None);
        let err = cp.restore_agent_changes(&mut records, 0, false).unwrap_err();
        let forced = cp.restore_agent_changes(&mut records, 0, true).unwrap();
        assert!(err.contains("a.txt") && err.contains("does not record"), "{err}");
        assert_eq!(forced.forced, ["a.txt"]);
        assert_eq!(cleanup(&ws, &git_dir).0, "a0\n");
    }

    // SPEC-0004 AC58 (GRAFT-0208): an agent-only restore puts back what the
    // agent's turns changed (edits, files it created or deleted, shell-made
    // or not, exact bytes) and leaves what only the user changed, between
    // runs or since the last checkpoint, alone.
    #[test]
    fn agent_only_restore_keeps_the_users_changes() {
        if !git_available() {
            return;
        }
        let (ws, git_dir) = (fresh("agent-only"), fresh("agent-only-git"));
        std::fs::write(ws.join(".gitattributes"), "* text=auto\n").unwrap();
        std::fs::write(ws.join("a.txt"), "a0\r\n").unwrap();
        std::fs::write(ws.join("b.txt"), "b0\n").unwrap();
        std::fs::write(ws.join("del.txt"), "del\n").unwrap();
        std::fs::write(ws.join("u.txt"), "u0\n").unwrap();
        let cp = Checkpoints::open_at(&ws, &git_dir).unwrap();
        let mut records = Vec::new();
        record(&cp, &mut records, "start");
        // Run 1: the agent edits, creates (in a new directory) and deletes.
        std::fs::write(ws.join("a.txt"), "a1\n").unwrap();
        std::fs::create_dir_all(ws.join("made/deep")).unwrap();
        std::fs::write(ws.join("made/deep/new.txt"), "new\n").unwrap();
        std::fs::remove_file(ws.join("del.txt")).unwrap();
        record(&cp, &mut records, "turn 1");
        // Between runs: the user edits a file and adds one.
        std::fs::write(ws.join("u.txt"), "u1 by the user\n").unwrap();
        std::fs::write(ws.join("mine.txt"), "mine\n").unwrap();
        record(&cp, &mut records, "start");
        // Run 2: the agent edits again.
        std::fs::write(ws.join("b.txt"), "b1\n").unwrap();
        record(&cp, &mut records, "turn 1");
        // After the last checkpoint: the user again.
        std::fs::write(ws.join("late.txt"), "late\n").unwrap();

        let done = cp.restore_agent_changes(&mut records, 0, false).unwrap();
        let read = |p: &str| std::fs::read(ws.join(p)).map(|b| String::from_utf8_lossy(&b).to_string()).ok();
        let got = (read("a.txt"), read("b.txt"), read("del.txt"), read("u.txt"), read("mine.txt"), read("late.txt"));
        let made_gone = !ws.join("made").exists();
        let _ = std::fs::remove_dir_all(&ws);
        let _ = std::fs::remove_dir_all(&git_dir);
        assert_eq!(done.restored, ["a.txt", "b.txt", "del.txt"]);
        assert_eq!(done.removed, ["made/deep/new.txt"]);
        assert!(done.forced.is_empty());
        assert_eq!(records.last().map(|r| (r.label.as_str(), r.commit.as_str())), Some(("pre-restore", &*done.safety)));
        assert_eq!(got.0.as_deref(), Some("a0\r\n"), "exact bytes");
        assert_eq!(got.1.as_deref(), Some("b0\n"));
        assert_eq!(got.2.as_deref(), Some("del\n"), "a file the agent deleted comes back");
        assert_eq!(got.3.as_deref(), Some("u1 by the user\n"), "the user's edit between runs is kept");
        assert_eq!(got.4.as_deref(), Some("mine\n"));
        assert_eq!(got.5.as_deref(), Some("late\n"), "changes since the last checkpoint are kept");
        assert!(made_gone, "a file the agent created is removed, with the directories it leaves empty");
    }

    // SPEC-0004 AC58 (GRAFT-0208): a path changed by the agent and by the user
    // (between runs, or since the last checkpoint) is a conflict: listed,
    // nothing restored, no record added; `force` restores it too.
    #[test]
    fn agent_only_restore_refuses_conflicts_unless_forced() {
        if !git_available() {
            return;
        }
        for late in [false, true] {
            let (ws, git_dir) = (fresh("agent-conflict"), fresh("agent-conflict-git"));
            std::fs::write(ws.join("a.txt"), "a0\n").unwrap();
            std::fs::write(ws.join("b.txt"), "b0\n").unwrap();
            let cp = Checkpoints::open_at(&ws, &git_dir).unwrap();
            let mut records = Vec::new();
            record(&cp, &mut records, "start");
            std::fs::write(ws.join("a.txt"), "a1 agent\n").unwrap();
            std::fs::write(ws.join("b.txt"), "b1 agent\n").unwrap();
            record(&cp, &mut records, "turn 1");
            std::fs::write(ws.join("a.txt"), "a2 user\n").unwrap();
            if !late {
                record(&cp, &mut records, "start");
            }
            let n = records.len();
            let err = cp.restore_agent_changes(&mut records, 0, false).unwrap_err();
            let untouched = (std::fs::read_to_string(ws.join("a.txt")).unwrap(), records.len());
            let done = cp.restore_agent_changes(&mut records, 0, true).unwrap();
            let forced = (
                std::fs::read_to_string(ws.join("a.txt")).unwrap(),
                std::fs::read_to_string(ws.join("b.txt")).unwrap(),
            );
            let _ = std::fs::remove_dir_all(&ws);
            let _ = std::fs::remove_dir_all(&git_dir);
            assert!(err.contains("a.txt") && !err.contains("b.txt") && err.contains("--force"), "{err}");
            assert_eq!(untouched, ("a2 user\n".to_string(), n), "refused: nothing changed (late: {late})");
            assert_eq!(done.forced, ["a.txt"]);
            assert_eq!(forced, ("a0\n".to_string(), "b0\n".to_string()));
        }
    }

    // SPEC-0004 AC58 (GRAFT-0208), AC64: files inside a nested repository
    // are restored and removed like any others (its `.git` kept), and a
    // checkpoint holding a nested repo only as a commit id is a conflict.
    #[test]
    fn agent_only_restore_handles_nested_repos() {
        if !git_available() {
            return;
        }
        let (ws, git_dir) = (fresh("agent-nested"), fresh("agent-nested-git"));
        let lib = ws.join("vendor/lib");
        std::fs::create_dir_all(&lib).unwrap();
        assert!(Command::new("git").args(["init", "-q"]).current_dir(&lib).status().unwrap().success());
        std::fs::write(lib.join("x.c"), "original\n").unwrap();
        let cp = Checkpoints::open_at(&ws, &git_dir).unwrap();
        let mut records = Vec::new();
        record(&cp, &mut records, "start");
        std::fs::write(lib.join("x.c"), "broken\n").unwrap();
        std::fs::write(lib.join("new.c"), "new\n").unwrap();
        record(&cp, &mut records, "turn 1");
        let done = cp.restore_agent_changes(&mut records, 0, false).unwrap();
        let got = (
            std::fs::read_to_string(lib.join("x.c")).unwrap(),
            lib.join("new.c").exists(),
            lib.join(".git/HEAD").is_file(),
        );

        let blob = cp.git(&["rev-parse", "HEAD"]).unwrap();
        cp.git(&["update-index", "--add", "--cacheinfo", &format!("160000,{blob},sub")]).unwrap();
        cp.git(&["commit", "-q", "-m", "old style"]).unwrap();
        let old = cp.git(&["rev-parse", "HEAD"]).unwrap();
        let mut old_records =
            vec![crate::session::CheckpointRecord { label: "start".into(), commit: old, touched: None }];
        let err = cp.restore_agent_changes(&mut old_records, 0, false).unwrap_err();
        let forced = cp.restore_agent_changes(&mut old_records, 0, true).map(|d| d.left_alone);
        let _ = std::fs::remove_dir_all(&ws);
        let _ = std::fs::remove_dir_all(&git_dir);
        assert_eq!(forced, Ok(vec!["sub".to_string()]));
        assert_eq!(
            (done.restored, done.removed),
            (vec!["vendor/lib/x.c".to_string()], vec!["vendor/lib/new.c".to_string()])
        );
        assert_eq!(got, ("original\n".to_string(), false, true));
        assert!(err.contains("nothing was restored") && err.contains("sub"), "{err}");
    }

    // SPEC-0004 AC59 (review fix R6): a rename by the agent, plain or with an
    // edit, is undone: the source comes back and the destination is removed.
    #[test]
    fn agent_only_restore_undoes_an_agent_rename() {
        if !git_available() {
            return;
        }
        for edited in [false, true] {
            let (ws, git_dir) = (fresh("r6"), fresh("r6-git"));
            let text = "the user's precious content\nline 2\nline 3\nline 4\nline 5\n";
            std::fs::write(ws.join("a.txt"), text).unwrap();
            let cp = Checkpoints::open_at(&ws, &git_dir).unwrap();
            let mut records = Vec::new();
            record(&cp, &mut records, "start");
            std::fs::rename(ws.join("a.txt"), ws.join("b.txt")).unwrap(); // agent: mv a.txt b.txt
            if edited {
                std::fs::write(ws.join("b.txt"), format!("{text}line 6\n")).unwrap();
            }
            record(&cp, &mut records, "turn 1");
            let done = cp.restore_agent_changes(&mut records, 0, false);
            let got = (std::fs::read_to_string(ws.join("a.txt")).ok(), ws.join("b.txt").exists());
            let _ = std::fs::remove_dir_all(&ws);
            let _ = std::fs::remove_dir_all(&git_dir);
            let done = done.unwrap();
            assert_eq!((done.restored, done.removed), (vec!["a.txt".to_string()], vec!["b.txt".to_string()]));
            assert_eq!(got, (Some(text.to_string()), false), "edited: {edited}");
        }
    }

    // SPEC-0004 AC59 (review fix R6b): a rename by the user of a file the
    // agent changed, or of one the agent itself renamed, is a conflict.
    #[test]
    fn a_user_rename_of_an_agent_file_is_a_conflict() {
        if !git_available() {
            return;
        }
        for agent_renamed in [false, true] {
            let (ws, git_dir) = (fresh("r6b"), fresh("r6b-git"));
            std::fs::write(ws.join("a.txt"), "one\ntwo\nthree\nfour\n").unwrap();
            let cp = Checkpoints::open_at(&ws, &git_dir).unwrap();
            let mut records = Vec::new();
            record(&cp, &mut records, "start");
            let agent_file = if agent_renamed {
                std::fs::rename(ws.join("a.txt"), ws.join("b.txt")).unwrap();
                "b.txt"
            } else {
                std::fs::write(ws.join("a.txt"), "one\ntwo\nthree\nfour\nfive\n").unwrap();
                "a.txt"
            };
            record(&cp, &mut records, "turn 1");
            std::fs::rename(ws.join(agent_file), ws.join("c.txt")).unwrap(); // the user, between runs
            record(&cp, &mut records, "start");
            let done = cp.restore_agent_changes(&mut records, 0, false);
            let back = (ws.join("a.txt").exists(), ws.join("c.txt").exists());
            let _ = std::fs::remove_dir_all(&ws);
            let _ = std::fs::remove_dir_all(&git_dir);
            let err = done.unwrap_err();
            assert!(err.contains(agent_file) && err.contains("--force"), "{err}");
            assert_eq!(back, (false, true), "refused: nothing changed (agent renamed: {agent_renamed})");
        }
    }

    // SPEC-0006 AC299, SPEC-0004 AC58 (GRAFT-0209, GRAFT-0208): only turn and
    // rubric checkpoints end an interval of the agent's own work.
    #[test]
    fn agent_labels_are_turns_and_the_rubric() {
        for label in ["turn 1", "turn 42", "rubric"] {
            assert!(is_agent_label(label), "{label}");
        }
        for label in ["start", "pre-restore", "turn ", "turn x", "turn 1 ", "returned", ""] {
            assert!(!is_agent_label(label), "{label}");
        }
    }

    /// Run git in `dir` with only the test's own identity and no system config.
    fn sh(dir: &Path, args: &[&str]) {
        let ok = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"])
            .args(["-c", "protocol.file.allow=always", "-c", "init.defaultBranch=main"])
            .args(args)
            .current_dir(dir)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(ok.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&ok.stderr));
    }

    /// What `snapshot` did before iteration 567: `git add -A`, so a nested
    /// repository with commits went in as a gitlink (its commit id only).
    fn old_snapshot(cp: &Checkpoints, message: &str) -> String {
        cp.git(&["add", "-A", "--ignore-errors", "."]).unwrap();
        cp.git(&["commit", "-q", "--allow-empty", "-m", message]).unwrap();
        cp.git(&["rev-parse", "HEAD"]).unwrap()
    }

    /// A workspace with `main.rs` and a submodule `vendor/lib` (holding
    /// `lib.txt`), plus its checkpoint repo.
    fn with_submodule(name: &str) -> (PathBuf, PathBuf, PathBuf, Checkpoints) {
        let (ws, git_dir, up) = (fresh(name), fresh(&format!("{name}-git")), fresh(&format!("{name}-up")));
        sh(&up, &["init", "-q"]);
        std::fs::write(up.join("lib.txt"), "lib\n").unwrap();
        sh(&up, &["add", "."]);
        sh(&up, &["commit", "-q", "-m", "lib"]);
        sh(&ws, &["init", "-q"]);
        std::fs::write(ws.join("main.rs"), "v1\n").unwrap();
        // git can't clone from a Windows verbatim path (`\\?\C:\...`); give it a plain one.
        let up_url = up.to_str().unwrap().trim_start_matches(r"\\?\").replace('\\', "/");
        sh(&ws, &["submodule", "add", "-q", &up_url, "vendor/lib"]);
        sh(&ws, &["add", "."]);
        sh(&ws, &["commit", "-q", "-m", "init"]);
        let cp = Checkpoints::open_at(&ws, &git_dir).unwrap();
        (ws, git_dir, up, cp)
    }

    // SPEC-0004 AC64 (review fix, iteration 613): a checkpoint saved before
    // iteration 567, holding a submodule as a gitlink, still restores the
    // workspace's own files; the submodule's files are left as they are and
    // named, never reported restored.
    #[test]
    fn old_checkpoints_with_a_submodule_restore_the_workspace_files() {
        if !git_available() {
            return;
        }
        let (ws, git_dir, up, cp) = with_submodule("oldcp");
        std::fs::write(ws.join("extra.rs"), "e\n").unwrap();
        let old = old_snapshot(&cp, "turn 1");
        assert!(
            cp.git(&["ls-tree", "-r", &old]).unwrap().contains("160000 commit"),
            "the old checkpoint has a gitlink"
        );
        std::fs::write(ws.join("main.rs"), "v2 broken by the agent\n").unwrap();
        std::fs::remove_file(ws.join("extra.rs")).unwrap();
        std::fs::write(ws.join("added.rs"), "added later\n").unwrap();
        std::fs::write(ws.join("vendor/lib/lib.txt"), "edited inside the submodule\n").unwrap();
        std::fs::write(ws.join("vendor/lib/new.txt"), "new inside the submodule\n").unwrap();
        let got = cp.restore(&old);
        let read = |p: &str| std::fs::read_to_string(ws.join(p)).ok();
        let state = (
            read("main.rs"),
            read("extra.rs"),
            read("added.rs"),
            read("vendor/lib/lib.txt"),
            read("vendor/lib/new.txt"),
        );
        let git_kept = ws.join("vendor/lib/.git").exists();
        let undo = got.as_ref().ok().map(|r| cp.restore(&r.safety));
        let undone = (read("main.rs"), read("vendor/lib/lib.txt"));
        for d in [&ws, &git_dir, &up] {
            let _ = std::fs::remove_dir_all(d);
        }
        let got = got.unwrap();
        assert_eq!(got.left_alone, ["vendor/lib"]);
        assert_eq!(state.0.as_deref(), Some("v1\n"), "the workspace's own file is restored");
        assert_eq!(state.1.as_deref(), Some("e\n"), "a deleted file comes back");
        assert_eq!(state.2, None, "a file added after the checkpoint is removed");
        assert_eq!(state.3.as_deref(), Some("edited inside the submodule\n"), "the submodule is left as it is");
        assert_eq!(state.4.as_deref(), Some("new inside the submodule\n"));
        assert!(git_kept);
        assert!(undo.is_some_and(|u| u.is_ok()));
        assert_eq!(undone, (Some("v2 broken by the agent\n".into()), Some("edited inside the submodule\n".into())));
    }

    // SPEC-0004 AC64 (review fix, iteration 613): `--only-agent` counts a
    // nested repository held as a commit id as a conflict: refused without
    // `force`; with it, the other paths are restored and the nested repo is
    // left as it is and named (not listed as restored or forced).
    #[test]
    fn agent_only_restore_counts_old_gitlinks_as_conflicts() {
        if !git_available() {
            return;
        }
        let (ws, git_dir, up, cp) = with_submodule("oldcp-agent");
        let mut records = vec![crate::session::CheckpointRecord {
            label: "start".into(),
            commit: old_snapshot(&cp, "start"),
            touched: None,
        }];
        std::fs::write(ws.join("main.rs"), "v2 agent\n").unwrap();
        std::fs::write(ws.join("vendor/lib/lib.txt"), "agent edit in the submodule\n").unwrap();
        record(&cp, &mut records, "turn 1");
        let n = records.len();
        let err = cp.restore_agent_changes(&mut records, 0, false).unwrap_err();
        let refused = (std::fs::read_to_string(ws.join("main.rs")).unwrap(), records.len());
        let done = cp.restore_agent_changes(&mut records, 0, true);
        let main = std::fs::read_to_string(ws.join("main.rs")).unwrap();
        let lib = std::fs::read_to_string(ws.join("vendor/lib/lib.txt")).unwrap();
        for d in [&ws, &git_dir, &up] {
            let _ = std::fs::remove_dir_all(d);
        }
        assert!(err.contains("vendor/lib") && err.contains("--force") && err.contains("commit id"), "{err}");
        assert_eq!(refused, ("v2 agent\n".to_string(), n), "refused: nothing changed");
        let done = done.unwrap();
        assert_eq!(done.restored, ["main.rs"]);
        assert_eq!(done.left_alone, ["vendor/lib"]);
        assert!(done.forced.is_empty() && done.removed.is_empty(), "{done:?}");
        assert_eq!((main.as_str(), lib.as_str()), ("v1\n", "agent edit in the submodule\n"));
    }

    /// Average time of three unchanged snapshots of `n` files of 32 KiB under
    /// `third_party/big`, a nested repository or a plain directory. The files
    /// are a minute old, as a checked-out dependency is (not racily clean).
    fn unchanged_snapshot_secs(name: &str, n: usize, nested: bool) -> f64 {
        let (ws, git_dir) = (fresh(name), fresh(&format!("{name}-git")));
        let d = ws.join("third_party/big");
        let body = "x".repeat(32 * 1024);
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
        for i in 0..n {
            let sub = d.join(format!("d{}", i / 200));
            std::fs::create_dir_all(&sub).unwrap();
            let file = sub.join(format!("f{i}.c"));
            std::fs::write(&file, format!("{i}{body}")).unwrap();
            std::fs::File::options().write(true).open(&file).unwrap().set_modified(old).unwrap();
        }
        if nested {
            sh(&d, &["init", "-q"]);
            sh(&d, &["add", "."]);
            sh(&d, &["commit", "-q", "-m", "x"]);
        }
        let cp = Checkpoints::open_at(&ws, &git_dir).unwrap();
        let first = cp.snapshot("start").unwrap();
        // The fastest of three, so one snapshot slowed by other tests
        // running in parallel doesn't skew the comparison.
        let mut secs = f64::MAX;
        for i in 0..3 {
            let t = std::time::Instant::now();
            assert_eq!(cp.snapshot(&format!("turn {i}")).unwrap(), first, "unchanged");
            secs = secs.min(t.elapsed().as_secs_f64());
        }
        let _ = std::fs::remove_dir_all(&ws);
        let _ = std::fs::remove_dir_all(&git_dir);
        secs
    }

    // SPEC-0004 AC65 (review fix, iteration 614): an unchanged snapshot of
    // a nested repository costs about what plain files cost (a stat cache,
    // not a re-read of every byte), at n and at 16n files.
    #[test]
    fn unchanged_nested_repo_snapshots_do_not_reread_every_byte() {
        if !git_available() {
            return;
        }
        let n = 200;
        let plain = unchanged_snapshot_secs("growth-plain", 16 * n, false);
        let small = unchanged_snapshot_secs("growth-nested-n", n, true);
        let big = unchanged_snapshot_secs("growth-nested-16n", 16 * n, true);
        eprintln!("unchanged snapshot: plain 16n {plain:.3} s; nested n {small:.3} s, 16n {big:.3} s");
        // Generous bounds for loaded CI machines (here: plain 16n 0.06 s;
        // nested 16n 0.12 s with the cache, 0.6 s re-reading every byte).
        assert!(big < plain * 2.0 + 0.15, "nested 16n {big:.3} s vs plain 16n {plain:.3} s");
        // Re-reading every byte costs about 5x small here; macOS CI once took
        // 0.22 s at n and 0.44 s at 16n with the cache.
        assert!(big < small * 2.0 + 0.15, "nested n {small:.3} s, 16n {big:.3} s");
    }

    // SPEC-0004 AC65 (review fix, iteration 614): the stat cache skips only
    // files whose size, mtime, mode (and on Unix ctime, inode and device)
    // are unchanged; a same-size edit with the mtime put back is still
    // captured (ctime moves), and a recent file is never trusted from it.
    #[test]
    fn nested_repo_stat_cache_hashes_only_changed_files() {
        if !git_available() {
            return;
        }
        let (ws, git_dir) = (fresh("statcache"), fresh("statcache-git"));
        let lib = ws.join("vendor/lib");
        std::fs::create_dir_all(&lib).unwrap();
        sh(&lib, &["init", "-q"]);
        for i in 0..5 {
            std::fs::write(lib.join(format!("f{i}.c")), format!("file {i}\n")).unwrap();
        }
        // Old enough that the cache may trust them (not racily clean).
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
        let age = |p: &Path, t: std::time::SystemTime| {
            std::fs::File::options().write(true).open(p).unwrap().set_modified(t).unwrap();
        };
        for i in 0..5 {
            age(&lib.join(format!("f{i}.c")), old);
        }
        let cp = Checkpoints::open_at(&ws, &git_dir).unwrap();
        let hashed = |cp: &Checkpoints| cp.add_by_content("vendor/lib").unwrap();
        let first = (hashed(&cp), cp.snapshot("t0").unwrap());
        let again = hashed(&cp);
        // Same size, mtime put back: only the ctime (and on Windows nothing) moves.
        std::fs::write(lib.join("f1.c"), "FILE 1\n").unwrap();
        age(&lib.join("f1.c"), old);
        let after_edit = hashed(&cp);
        let after = cp.snapshot("t1").unwrap();
        let changed = cp.changed_files(&first.1, &after).unwrap();
        // A file with a recent mtime is hashed every time until it is old.
        std::fs::write(lib.join("f2.c"), "fresh\n").unwrap();
        let recent = (hashed(&cp), hashed(&cp));
        // A new ignore rule (old mtime, so trusted) still drops a cached file.
        std::fs::write(lib.join(".gitignore"), "f3.c\n").unwrap();
        age(&lib.join(".gitignore"), old);
        let before_rule = cp.snapshot("t2").unwrap();
        let after_rule = cp.snapshot("t3").unwrap();
        std::fs::write(lib.join(".gitignore"), "# now f4\nf4.c\n").unwrap();
        age(&lib.join(".gitignore"), old);
        let rule_changed = cp.snapshot("t4").unwrap();
        let ignored = (cp.changed_files(&after, &after_rule).unwrap(), cp.changed_files(&after_rule, &rule_changed));
        let _ = std::fs::remove_dir_all(&ws);
        let _ = std::fs::remove_dir_all(&git_dir);
        assert_eq!(first.0, 5, "first snapshot hashes everything");
        assert_eq!(again, 0, "unchanged files are not re-read");
        if cfg!(unix) {
            assert_eq!(after_edit, 1, "a same-size edit with the old mtime is caught by its ctime");
            assert_eq!(changed, ["vendor/lib/f1.c"]);
        }
        assert_eq!(recent, (1, 1), "a racily clean file is re-hashed");
        assert_eq!(before_rule, after_rule, "unchanged");
        assert_eq!(ignored.0, ["vendor/lib/.gitignore", "vendor/lib/f2.c", "vendor/lib/f3.c"]);
        assert_eq!(
            ignored.1.unwrap(),
            ["vendor/lib/.gitignore", "vendor/lib/f3.c", "vendor/lib/f4.c"],
            "an edited rule file is seen even when the cache holds the files"
        );
    }

    #[test]
    fn verbatim_windows_paths_are_simplified() {
        assert_eq!(plain_path(Path::new(r"\\?\C:\x\y")), PathBuf::from(r"C:\x\y"));
        assert_eq!(plain_path(Path::new(r"\\?\UNC\srv\x")), PathBuf::from(r"\\?\UNC\srv\x"));
        assert_eq!(plain_path(Path::new("/tmp/x")), PathBuf::from("/tmp/x"));
    }

    /// The paths in the last checkpoint, in order.
    fn head_paths(cp: &Checkpoints) -> Vec<String> {
        let out = cp.git(&["ls-tree", "-r", "-z", "--name-only", "--full-tree", "HEAD"]).unwrap();
        out.split('\0').filter(|p| !p.is_empty()).map(str::to_string).collect()
    }

    /// A nested repository at `rel` in `ws` (a `.git` file is enough).
    fn nested_at(ws: &Path, rel: &str) -> PathBuf {
        let dir = ws.join(rel);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(".git"), "gitdir: nowhere\n").unwrap();
        dir
    }

    fn set_old(path: &Path) {
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
        std::fs::File::options().write(true).open(path).unwrap().set_modified(old).unwrap();
    }

    // SPEC-0004 AC66 (review fix, iteration 624): a nested-repo path that
    // git would C-unquote (`"\057tmp\057...`) is hashed as the workspace
    // file it names, never as a file outside the workspace, and a restore
    // never writes outside content into the workspace.
    #[cfg(unix)]
    #[test]
    fn quoted_nested_paths_never_read_outside_the_workspace() {
        if !git_available() {
            return;
        }
        let (ws, git_dir, outside) = (fresh("quoted"), fresh("quoted-git"), fresh("quoted-outside"));
        std::fs::write(outside.join("s.txt"), "TOP SECRET outside the workspace\n").unwrap();
        let dir = format!("\"{}", outside.to_str().unwrap().replace('/', "\\057"));
        let lib = nested_at(&ws, &dir);
        std::fs::write(lib.join("s.txt\""), "harmless\n").unwrap();
        let cp = Checkpoints::open_at(&ws, &git_dir).unwrap();
        let first = cp.snapshot("t0");
        let blob = cp.git(&["cat-file", "blob", &format!("HEAD:{dir}/s.txt\"")]);
        std::fs::write(lib.join("s.txt\""), "changed\n").unwrap();
        let restored = first.as_ref().map(|c| cp.restore(c));
        let after = std::fs::read_to_string(lib.join("s.txt\""));
        for d in [&ws, &git_dir, &outside] {
            let _ = std::fs::remove_dir_all(d);
        }
        assert!(first.is_ok(), "{first:?}");
        assert_eq!(blob.as_deref(), Ok("harmless"), "the checkpoint holds the workspace file");
        assert!(restored.is_ok_and(|r| r.is_ok()));
        assert_eq!(after.unwrap(), "harmless\n");
    }

    // SPEC-0004 AC66 (review fix, iteration 624): a nested repository whose
    // name looks like pathspec magic (`:lib`) is matched against its ignore
    // rules literally, so an ignored file inside it stays out.
    #[cfg(unix)]
    #[test]
    fn nested_repo_names_are_not_pathspec_magic() {
        if !git_available() {
            return;
        }
        for name in [":lib", ":(top)lib", ":!lib", "*lib"] {
            let (ws, git_dir) = (fresh("magic"), fresh("magic-git"));
            let lib = nested_at(&ws, name);
            std::fs::write(lib.join(".gitignore"), "/secret\n").unwrap();
            std::fs::write(lib.join("secret"), "ignored\n").unwrap();
            std::fs::write(lib.join("kept"), "kept\n").unwrap();
            let cp = Checkpoints::open_at(&ws, &git_dir).unwrap();
            let got = cp.snapshot("t0").map(|_| head_paths(&cp));
            let _ = std::fs::remove_dir_all(&ws);
            let _ = std::fs::remove_dir_all(&git_dir);
            assert_eq!(got.unwrap(), [format!("{name}/.gitignore"), format!("{name}/kept")], "{name}");
        }
    }

    // SPEC-0004 AC67 (review fix, iteration 625): a symlinked `.gitignore`
    // in the workspace (which git does not follow) is never read for the
    // rule fingerprint; a rule file over the size cap is not read whole and
    // makes the fingerprint unknown (fail closed: every file is checked).
    #[test]
    fn rule_fingerprint_does_not_follow_links_or_read_huge_files() {
        if !git_available() {
            return;
        }
        let (ws, git_dir) = (fresh("rulecap"), fresh("rulecap-git"));
        nested_at(&ws, "vendor/lib");
        let cp = Checkpoints::open_at(&ws, &git_dir).unwrap();
        let cap = 1024 * 1024;
        let small = cp.rules_fingerprint("vendor/lib", Vec::new());
        let huge = std::fs::File::create(ws.join(".gitignore")).unwrap();
        huge.set_len(cap + 1).unwrap();
        drop(huge);
        let big = cp.rules_fingerprint("vendor/lib", Vec::new());
        let at_cap = std::fs::File::options().write(true).open(ws.join(".gitignore")).unwrap();
        at_cap.set_len(cap).unwrap();
        drop(at_cap);
        let capped = cp.rules_fingerprint("vendor/lib", Vec::new());
        #[cfg(unix)]
        let linked = {
            let target = git_dir.join("elsewhere");
            std::fs::write(&target, "one\n").unwrap();
            std::fs::remove_file(ws.join(".gitignore")).unwrap();
            std::os::unix::fs::symlink(&target, ws.join(".gitignore")).unwrap();
            let a = cp.rules_fingerprint("vendor/lib", Vec::new());
            // Changing (or growing) the target changes nothing: it is never read.
            std::fs::File::options().write(true).open(&target).unwrap().set_len(64 << 20).unwrap();
            let b = cp.rules_fingerprint("vendor/lib", Vec::new());
            (a, b)
        };
        let _ = std::fs::remove_dir_all(&ws);
        let _ = std::fs::remove_dir_all(&git_dir);
        assert!(small.is_some());
        assert_eq!(big, None, "a rule file over the cap is not trusted");
        assert!(capped.is_some_and(|c| Some(&c) != small.as_ref()));
        #[cfg(unix)]
        {
            assert!(linked.0.is_some());
            assert_eq!(linked.0, linked.1, "a symlinked .gitignore is not followed");
        }
    }

    // SPEC-0004 AC68 (review fix, iteration 626): in a nested repository, a
    // name with a carriage return is left out (as one with a newline is): a
    // snapshot never fails on it, never files another file's content under
    // it, and never lets an ignored file in through the stat cache.
    #[cfg(unix)]
    #[test]
    fn carriage_return_names_in_nested_repos_are_left_out() {
        if !git_available() {
            return;
        }
        // `x\r` alone, then with `x`.
        let (ws, git_dir) = (fresh("cr"), fresh("cr-git"));
        let lib = nested_at(&ws, "vendor/lib");
        std::fs::write(ws.join("top.txt"), "top\n").unwrap();
        std::fs::write(lib.join("x\r"), "carriage\n").unwrap();
        std::fs::write(lib.join("y\rz"), "middle\n").unwrap();
        let cp = Checkpoints::open_at(&ws, &git_dir).unwrap();
        let alone = cp.snapshot("t0").map(|_| head_paths(&cp));
        std::fs::write(lib.join("x"), "plain\n").unwrap();
        let pair = cp.snapshot("t1").map(|_| head_paths(&cp));
        let x = cp.git(&["cat-file", "blob", "HEAD:vendor/lib/x"]);
        let _ = std::fs::remove_dir_all(&ws);
        let _ = std::fs::remove_dir_all(&git_dir);
        assert_eq!(alone.unwrap(), ["top.txt"], "only the skipped names in the nested repo");
        assert_eq!(pair.unwrap(), ["top.txt", "vendor/lib/x"]);
        assert_eq!(x.as_deref(), Ok("plain"));

        // An ignored `a` next to `a\r` stays out on every snapshot.
        let (ws, git_dir) = (fresh("cr-ign"), fresh("cr-ign-git"));
        let lib = nested_at(&ws, "vendor/lib");
        for (name, body) in [(".gitignore", "/a\n"), ("a", "SECRET ignored\n"), ("a\r", "other\n")] {
            std::fs::write(lib.join(name), body).unwrap();
            set_old(&lib.join(name));
        }
        let cp = Checkpoints::open_at(&ws, &git_dir).unwrap();
        let snaps: Vec<_> = (0..3).map(|i| cp.snapshot(&format!("t{i}")).map(|_| head_paths(&cp))).collect();
        let _ = std::fs::remove_dir_all(&ws);
        let _ = std::fs::remove_dir_all(&git_dir);
        for snap in snaps {
            assert_eq!(snap.unwrap(), ["vendor/lib/.gitignore"]);
        }
    }

    // SPEC-0004 AC69 (review fix, iteration 627): `--only-agent` finds
    // nested repositories held as commit ids in later checkpoints from the
    // diffs it reads anyway, not by listing every later checkpoint's whole
    // tree; one that appears only in a later checkpoint is still a conflict.
    #[test]
    fn agent_only_restore_does_not_list_every_later_tree() {
        if !git_available() {
            return;
        }
        let (ws, git_dir) = (fresh("scan"), fresh("scan-git"));
        for i in 0..20 {
            std::fs::write(ws.join(format!("f{i}.txt")), "v0\n").unwrap();
        }
        let cp = Checkpoints::open_at(&ws, &git_dir).unwrap();
        let mut records = Vec::new();
        record(&cp, &mut records, "start");
        for i in 0..20 {
            std::fs::write(ws.join(format!("f{i}.txt")), "agent\n").unwrap();
            record(&cp, &mut records, &format!("turn {}", i + 1));
        }
        let later = records.len() - 1;
        GIT_CALLS.with(|c| c.set(0));
        let done = cp.restore_agent_changes(&mut records, 0, false);
        let calls = GIT_CALLS.with(std::cell::Cell::get);
        // A later checkpoint with a gitlink (saved before iteration 567).
        std::fs::write(ws.join("f0.txt"), "agent again\n").unwrap();
        let head = cp.snapshot("t").unwrap();
        cp.git(&["update-index", "--add", "--cacheinfo", &format!("160000,{head},sub")]).unwrap();
        cp.git(&["commit", "-q", "-m", "turn 99"]).unwrap();
        let commit = cp.git(&["rev-parse", "HEAD"]).unwrap();
        let touched = Some(Touched { paths: Vec::new(), any: true });
        records.push(crate::session::CheckpointRecord { label: "turn 99".into(), commit, touched });
        let refused = cp.restore_agent_changes(&mut records, 0, false);
        let _ = std::fs::remove_dir_all(&ws);
        let _ = std::fs::remove_dir_all(&git_dir);
        assert_eq!(done.unwrap().restored.len(), 20);
        // One diff per later checkpoint plus a constant, not three commands each.
        assert!(calls <= later + 25, "{calls} git commands for {later} later checkpoints");
        let err = refused.unwrap_err();
        assert!(err.contains("sub") && err.contains("commit id"), "{err}");
    }

    // SPEC-0004 AC70 (review fix, iteration 628): when `check-ignore` fails,
    // the files it should have checked are captured for that snapshot but
    // the cache does not vouch for them, so the next snapshot checks them
    // again and an ignored file drops out.
    #[test]
    fn a_failed_ignore_check_is_not_cached() {
        if !git_available() {
            return;
        }
        let (ws, git_dir) = (fresh("ignfail"), fresh("ignfail-git"));
        let lib = nested_at(&ws, "vendor/lib");
        for (name, body) in [(".gitignore", "/a\n"), ("a", "SECRET ignored\n"), ("b", "kept\n")] {
            std::fs::write(lib.join(name), body).unwrap();
            set_old(&lib.join(name));
        }
        let cp = Checkpoints::open_at(&ws, &git_dir).unwrap();
        FAIL_GIT.with(|f| f.set(Some("check-ignore")));
        let failed = cp.snapshot("t0").map(|_| head_paths(&cp));
        FAIL_GIT.with(|f| f.set(None));
        let next = cp.snapshot("t1").map(|_| head_paths(&cp));
        let _ = std::fs::remove_dir_all(&ws);
        let _ = std::fs::remove_dir_all(&git_dir);
        assert_eq!(failed.unwrap(), ["vendor/lib/.gitignore", "vendor/lib/a", "vendor/lib/b"]);
        assert_eq!(next.unwrap(), ["vendor/lib/.gitignore", "vendor/lib/b"]);
    }

    /// Git lock files as a killed git leaves them, in `git_dir`.
    fn plant_git_locks(git_dir: &Path) -> Vec<PathBuf> {
        std::fs::create_dir_all(git_dir.join("refs/heads/feature")).unwrap();
        let locks = ["index.lock", "HEAD.lock", "refs/heads/master.lock", "refs/heads/feature/x.lock"];
        locks
            .iter()
            .map(|l| {
                let path = git_dir.join(l);
                std::fs::write(&path, "").unwrap();
                path
            })
            .collect()
    }

    // SPEC-0004 AC72 (GRAFT-0210): git lock files a killed git left in the
    // checkpoint repository no longer break every later snapshot and
    // restore, in this run or the next.
    #[test]
    fn stale_git_locks_are_cleared_and_checkpoints_recover() {
        if !git_available() {
            return;
        }
        let (ws, git_dir) = (fresh("stale-lock"), fresh("stale-lock-git"));
        std::fs::write(ws.join("a.txt"), "one\n").unwrap();
        let cp = Checkpoints::open_at(&ws, &git_dir).unwrap();
        let base = cp.snapshot("t0").unwrap();
        let locks = plant_git_locks(&git_dir);
        std::fs::write(ws.join("a.txt"), "two\n").unwrap();
        let after = cp.snapshot("t1");
        let left: Vec<_> = locks.iter().filter(|l| l.exists()).collect();
        // The next run: a new handle on the same repository.
        plant_git_locks(&git_dir);
        let next = Checkpoints::open_at(&ws, &git_dir).unwrap();
        let restored = next.restore(&base).map(|_| std::fs::read_to_string(ws.join("a.txt")).unwrap());
        plant_git_locks(&git_dir);
        let records =
            &mut vec![crate::session::CheckpointRecord { label: "start".into(), commit: base, touched: None }];
        let agent = next.restore_agent_changes(records, 0, false);
        let own_lock = git_dir.join(REPO_LOCK).is_file();
        let _ = std::fs::remove_dir_all(&ws);
        let _ = std::fs::remove_dir_all(&git_dir);
        assert!(after.is_ok(), "{after:?}");
        assert!(left.is_empty(), "{left:?}");
        assert_eq!(restored.unwrap(), "one\n");
        assert!(agent.is_ok(), "{agent:?}");
        assert!(own_lock, "Oxgraft's own lock file is kept");
    }

    // SPEC-0004 AC72: while another Oxgraft holds the repository (a second
    // session in the same workspace), its git's lock is never removed: the
    // snapshot waits, and fails if the other does not finish in time.
    #[test]
    fn a_git_lock_held_by_another_oxgraft_is_never_cleared() {
        if !git_available() {
            return;
        }
        let (ws, git_dir) = (fresh("live-lock"), fresh("live-lock-git"));
        std::fs::write(ws.join("a.txt"), "one\n").unwrap();
        let cp = Checkpoints::open_at(&ws, &git_dir).unwrap();
        cp.snapshot("t0").unwrap();
        // The other process: holds the repository lock, its git holds index.lock.
        // A child forked by a parallel test can hold a copy of the lock's
        // descriptor until it execs, so the lock may be busy for a moment.
        let other = (0..200)
            .find_map(|_| {
                let got = try_lock_file(&git_dir.join(REPO_LOCK)).unwrap();
                if got.is_none() {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                got
            })
            .expect("the repository lock is free");
        std::fs::write(git_dir.join("index.lock"), "").unwrap();
        std::fs::write(ws.join("a.txt"), "two\n").unwrap();
        LOCK_WAIT_FOR.with(|w| w.set(Some(std::time::Duration::from_millis(300))));
        let busy = cp.snapshot("t1");
        let kept = git_dir.join("index.lock").exists();
        // It finishes (its git removed its lock) while this one waits.
        let release = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(200));
            drop(other);
        });
        std::fs::remove_file(git_dir.join("index.lock")).unwrap();
        LOCK_WAIT_FOR.with(|w| w.set(Some(std::time::Duration::from_secs(30))));
        let waited = cp.snapshot("t1");
        LOCK_WAIT_FOR.with(|w| w.set(None));
        release.join().unwrap();
        let _ = std::fs::remove_dir_all(&ws);
        let _ = std::fs::remove_dir_all(&git_dir);
        let err = busy.unwrap_err();
        assert!(err.contains("another oxgraft"), "{err}");
        assert!(kept, "a lock a live git may hold is never removed");
        assert!(waited.is_ok(), "{waited:?}");
    }

    // SPEC-0004 AC72: a git killed at its timeout (AC57) leaves `index.lock`
    // behind; it is removed as soon as the failed command returns, so the
    // next snapshot works.
    #[cfg(unix)]
    #[test]
    fn a_git_killed_at_its_timeout_leaves_no_lock() {
        if !git_available() {
            return;
        }
        let (ws, git_dir) = (fresh("killed"), fresh("killed-git"));
        std::fs::create_dir_all(ws.join("sub")).unwrap();
        std::fs::write(ws.join("a.txt"), "one\n").unwrap();
        let cp = Checkpoints::open_at(&ws, &git_dir).unwrap();
        cp.snapshot("t0").unwrap();
        // `git add` takes the index lock, then blocks on the pipe until killed.
        assert!(Command::new("mkfifo").arg(ws.join("sub/.gitignore")).status().unwrap().success());
        GIT_TIMEOUT.with(|t| t.set(Some(std::time::Duration::from_millis(500))));
        let killed = cp.locked(|| cp.git(&["add", "-A", "--", "."]));
        GIT_TIMEOUT.with(|t| t.set(None));
        let left = git_dir.join("index.lock").exists();
        std::fs::remove_file(ws.join("sub/.gitignore")).unwrap();
        let next = cp.snapshot("t1");
        let _ = std::fs::remove_dir_all(&ws);
        let _ = std::fs::remove_dir_all(&git_dir);
        assert!(killed.unwrap_err().contains("took longer"));
        assert!(!left, "the killed git's index.lock is removed");
        assert!(next.is_ok(), "{next:?}");
    }

    // SPEC-0006 AC352 (review-regress3 6, iteration 697): a snapshot whose
    // git ran past its timeout says so, so the run switches checkpoints off
    // at once; one that failed otherwise, or worked, doesn't.
    #[test]
    fn a_snapshot_that_timed_out_says_so() {
        if !git_available() {
            return;
        }
        let (ws, git_dir) = (fresh("timed-out"), fresh("timed-out-git"));
        std::fs::write(ws.join("a.txt"), "one\n").unwrap();
        let cp = Checkpoints::open_at(&ws, &git_dir).unwrap();
        GIT_TIMEOUT.with(|t| t.set(Some(std::time::Duration::from_nanos(1))));
        let slow = cp.snapshot("t0");
        let slow_flag = cp.snapshot_timed_out();
        GIT_TIMEOUT.with(|t| t.set(None));
        FAIL_GIT.with(|f| f.set(Some("ls-files")));
        let failed = cp.snapshot("t1");
        let failed_flag = cp.snapshot_timed_out();
        FAIL_GIT.with(|f| f.set(None));
        let worked = cp.snapshot("t2");
        let worked_flag = cp.snapshot_timed_out();
        let _ = std::fs::remove_dir_all(&ws);
        let _ = std::fs::remove_dir_all(&git_dir);
        assert!(slow.unwrap_err().contains("took longer"));
        assert!(slow_flag);
        assert!(failed.unwrap_err().contains("injected") && !failed_flag);
        assert!(worked.is_ok() && !worked_flag, "{worked:?}");
    }

    // SPEC-0004 AC74, AC77: a commit id is exactly 40 or 64 lowercase hex digits.
    #[test]
    fn commit_ids_are_hex_of_git_lengths() {
        assert!(is_commit_id(&"a".repeat(40)) && is_commit_id(&"0123456789abcdef".repeat(4)));
        for bad in [
            String::new(),
            "a".repeat(39),
            "a".repeat(41),
            "A".repeat(40),
            "g".repeat(40),
            format!("--output={}", "a".repeat(31)),
            "aaaaaaaaa\u{e9}".into(),
            "HEAD".into(),
        ] {
            assert!(!is_commit_id(&bad), "{bad:?}");
            assert!(check_commit_id(&bad).unwrap_err().contains("not a checkpoint commit id"), "{bad:?}");
        }
    }

    // SPEC-0004 AC77: no checkpoint API passes a string that is not a commit
    // id to git, so `--output=<file>` from a planted session writes nothing.
    #[test]
    fn options_are_never_passed_to_git_as_commits() {
        if !git_available() {
            return;
        }
        let (ws, git_dir, out) = (fresh("option"), fresh("option-git"), fresh("option-out"));
        std::fs::write(ws.join("a.txt"), "a\n").unwrap();
        let cp = Checkpoints::open_at(&ws, &git_dir).unwrap();
        let base = cp.snapshot("start").unwrap();
        std::fs::write(ws.join("a.txt"), "b\n").unwrap();
        let now = cp.snapshot("turn 1").unwrap();
        let target = out.join("written");
        let evil = format!("--output={}", target.display());
        let calls = GIT_CALLS.with(std::cell::Cell::get);
        let results = [
            cp.diff_patch(&evil, &now).err(),
            cp.diff_patch(&base, &evil).err(),
            cp.diff_stat(&evil, &now).err(),
            cp.diff_stat(&base, &evil).err(),
            cp.changed_files(&evil, &now).err(),
            cp.changes(&base, &evil).err(),
            cp.restore(&evil).err(),
        ];
        let mut records = vec![
            crate::session::CheckpointRecord { label: "start".into(), commit: base.clone(), touched: None },
            crate::session::CheckpointRecord { label: "turn 1".into(), commit: evil.clone(), touched: None },
        ];
        let agent = cp.restore_agent_changes(&mut records, 0, true).err();
        let ran = GIT_CALLS.with(std::cell::Cell::get) - calls;
        let written = target.exists();
        let fine = cp.diff_stat(&base, &now);
        let _ = std::fs::remove_dir_all(&ws);
        let _ = std::fs::remove_dir_all(&git_dir);
        let _ = std::fs::remove_dir_all(&out);
        for e in results.iter().chain([&agent]) {
            assert!(e.as_deref().is_some_and(|e| e.contains("not a checkpoint commit id")), "{e:?}");
        }
        assert_eq!(ran, 0, "no git command ran");
        assert!(!written, "git wrote the file the planted commit named");
        assert_eq!(records.len(), 2, "nothing was recorded");
        assert!(fine.unwrap().contains("1 file changed"), "real commit ids still work");
    }
}

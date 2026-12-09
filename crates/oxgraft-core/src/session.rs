//! A persisted conversation (SPEC-0004 AC3).

use std::path::{Path, PathBuf};

use oxgraft_seams::{Message, Usage};
use serde::{Deserialize, Serialize};

/// A file a session changed, and where its original content is backed up.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UndoRecord {
    pub path: PathBuf,
    /// Backup file name inside the session's backup dir; `None` = file did not exist.
    pub backup: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Session {
    pub id: String,
    pub created: String,
    pub model: String,
    pub profile: String,
    pub workspace: PathBuf,
    #[serde(default)]
    pub title: String,
    pub messages: Vec<Message>,
    #[serde(default)]
    pub usage: Usage,
    /// Size of the last top-level request (input + output tokens): how full the
    /// context is (GRAFT-0099).
    #[serde(default)]
    pub context_tokens: u64,
    /// The same tokens split by model (subagents and `/model` switches use others).
    #[serde(default)]
    pub usage_by_model: std::collections::BTreeMap<String, Usage>,
    #[serde(default)]
    pub changed_files: Vec<UndoRecord>,
    /// How many times the context was compacted, and how many messages were summarised away.
    #[serde(default)]
    pub compactions: u32,
    #[serde(default)]
    pub archived_messages: usize,
    /// Files read and modified, carried across compactions (GRAFT-0209, opt-in
    /// `compaction_file_lists`).
    #[serde(default, skip_serializing_if = "crate::compaction_files::CompactionFiles::is_unused")]
    pub compaction_files: crate::compaction_files::CompactionFiles,
    /// Tool results whose content is sent as a stub (ADR 0008, GRAFT-0111). The
    /// history itself keeps them in full; cleared when the context is compacted.
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub elided_outputs: std::collections::BTreeSet<String>,
    /// Workspace checkpoints taken during the session (GRAFT-0046), oldest first.
    #[serde(default)]
    pub checkpoints: Vec<CheckpointRecord>,
    /// Index in `checkpoints` of the current run's starting state (not saved).
    #[serde(skip)]
    pub run_start: Option<usize>,
    /// Never written to disk (`run --ephemeral`, GRAFT-0108).
    #[serde(skip)]
    pub ephemeral: bool,
    /// A save was refused because the session grew past
    /// [`MAX_SESSION_FILE_BYTES`] and the user was told (once; SPEC-0004 AC63).
    #[serde(skip)]
    pub too_large_to_save: bool,
    /// The session this one was forked from (GRAFT-0049).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forked_from: Option<String>,
    /// When the session was last saved, in Unix milliseconds (GRAFT-0116): `last`,
    /// listings and `prune` go by this, not by when the session started. 0 in
    /// sessions saved before it existed; the file's modification time stands in.
    #[serde(default)]
    pub updated: u64,
    /// Restrictions it was started with, kept on resume and fork (GRAFT-0139).
    #[serde(default, skip_serializing_if = "crate::Restrictions::is_empty")]
    pub restrictions: crate::Restrictions,
    /// With `pin_system_prompt` (GRAFT-0160): the system prompt built at the
    /// session's first turn, reused byte for byte so the prompt cache holds.
    /// Cleared when the context is compacted, so the next turn pins afresh;
    /// kept by a fork where it is still valid (GRAFT-0202, [`Session::fork`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_prompt: Option<String>,
    /// The project instructions as the model last saw them (pinned, plus
    /// updates sent since); the next update is a diff against this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shown_instructions: Option<String>,
    /// With `defer_mcp_tools`: whether this session sends its (small) MCP
    /// catalog whole instead of behind `tool_search` (GRAFT-0203), decided at
    /// its first request with MCP tools and kept, so the tool list is stable.
    /// `true` turns `false` once if the catalog outgrows the limits; `false`
    /// is final (review fix C6).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_tools_eager: Option<bool>,
    /// Ids of tool calls the user approved at a prompt (yes or always), so
    /// `oxgraft approvals suggest` counts only those (GRAFT-0164, C6 review
    /// fix). Empty in sessions saved before it existed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub approved_by_hand: Vec<String>,
    /// Sandbox expansions the user allowed "for this session" (GRAFT-0178).
    /// Never saved: a resumed or forked session starts without them.
    #[serde(skip)]
    pub sandbox_grants: crate::sandbox_expansion::Grants,
    /// With `scratchpad` (GRAFT-0205): this session's scratchpad directory,
    /// planned at the start of each run (never saved; the path is the same
    /// every time). Writing subagents get their parent's.
    #[serde(skip)]
    pub scratchpad: Option<PathBuf>,
    /// Top-level requests that missed the prompt cache (GRAFT-0188), and how
    /// many of those Oxgraft caused by changing the cached prefix.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub cache_misses: u32,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub harness_cache_misses: u32,
    /// What the previous top-level request looked like (never saved).
    #[serde(skip)]
    pub cache_watch: crate::cache_watch::CacheWatch,
    /// The task of the latest top-level run, as the user gave it: what a
    /// manual `/compact` puts in front of the summary (review fix, SPEC-0006
    /// AC323). Sessions saved before it was kept fall back to the latest
    /// user request in the history.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_task: Option<String>,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// When a session was last saved: its `updated` stamp, clamped to its file's
/// mtime (plus [`MTIME_SLACK_MS`] for coarse filesystem clocks) and to now;
/// the mtime alone when there is no stamp. The stamp is the file's own
/// claim, and a session file can be planted by a cloned repository, so it
/// may order sessions saved together but never lift one past when its file
/// was written (review fix, SPEC-0004 AC49).
fn last_saved(session: &Session, file: &Path) -> u64 {
    let mtime = std::fs::metadata(file)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_millis() as u64)
        .min(now_ms());
    if session.updated > 0 { session.updated.min(mtime.saturating_add(MTIME_SLACK_MS)).min(now_ms()) } else { mtime }
}

/// How far a session's `updated` stamp may be ahead of its file's mtime.
const MTIME_SLACK_MS: u64 = 2_000;

/// The largest session file Oxgraft reads (review fix, SPEC-0004 AC57) and,
/// so that every saved session can be resumed, writes (SPEC-0004 AC63).
pub const MAX_SESSION_FILE_BYTES: u64 = 256 * 1024 * 1024;

/// A session file's text, read only if it is a regular file of at most
/// [`MAX_SESSION_FILE_BYTES`]: a named pipe or device (which a tarball can
/// carry) is refused without blocking (SPEC-0004 AC57).
fn read_session_file(path: &Path) -> Result<String, String> {
    match crate::prompt::read_regular_prefix(path, MAX_SESSION_FILE_BYTES)? {
        (text, false) => Ok(text),
        (_, true) => Err(format!("larger than {} MiB", MAX_SESSION_FILE_BYTES / (1024 * 1024))),
    }
}

/// Whether `id` can name a session's files (`<id>.json`, `<id>.lock`, the
/// backup directory `<id>/`, the archive and the scratchpad): what
/// [`Session::new`] makes is ASCII letters, digits and `-`, so a plain name
/// is 1 to 64 of those or `_`, and never a path (review fix, SPEC-0004 AC75).
pub fn is_plain_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Items with a time in milliseconds since the epoch.
type Stamped<T> = Vec<(u64, T)>;

/// Sessions read from `dir` with their last-save time, most recently saved first
/// (ties by id, newest first), and a warning for each `*.json` that was not
/// read because it is not a regular file or is too large (SPEC-0004 AC57),
/// with that file's mtime (SPEC-0004 AC63).
/// Files that don't parse as sessions are left out silently, as before.
fn by_recency(dir: &Path) -> (Stamped<Session>, Stamped<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return (Vec::new(), Vec::new()) };
    let mut skipped = Vec::new();
    let mut sessions: Vec<(u64, Session)> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .filter_map(|p| {
            let mtime = || {
                std::fs::symlink_metadata(&p)
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_millis() as u64)
            };
            let text = match read_session_file(&p) {
                Ok(text) => text,
                Err(e) if e.starts_with("not a regular file") || e.starts_with("larger than") => {
                    skipped.push((mtime(), format!("session file {} skipped: {e}", p.display())));
                    return None;
                }
                Err(_) => return None,
            };
            let s = serde_json::from_str::<Session>(&text).ok()?;
            // The id must name the file, or prune would delete the wrong one.
            if p.file_stem()? != s.id.as_str() {
                return None;
            }
            // A session that names its file but holds what must never reach
            // git or a path is skipped with a warning, so `last` refuses to
            // resume an older one in its place (SPEC-0004 AC74, AC75).
            if let Err(e) = s.check_stored() {
                skipped.push((mtime(), format!("session file {} skipped: {e}", p.display())));
                return None;
            }
            Some((last_saved(&s, &p), s))
        })
        .collect();
    sessions.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.id.cmp(&a.1.id)));
    (sessions, skipped)
}

fn refused(path: &Path, what: &str) -> std::io::Error {
    std::io::Error::other(format!(
        "refusing to write Oxgraft's files through {} ({what}): it may point outside the workspace",
        path.display()
    ))
}

/// Check, and with `create` make, the directory `dir` under a workspace's
/// `.oxgraft/` (the nearest `.oxgraft` above it) for Oxgraft's own files
/// (review fix, SPEC-0004 AC53): `.oxgraft` and every directory below it on
/// the way to `dir` must be a real directory, never a symlink, so a planted
/// `.oxgraft -> ~` or `.oxgraft/sessions -> /etc/cron.d` can't make Oxgraft
/// write, or chmod, outside the workspace. `.oxgraft/.gitignore` (`*`) is
/// created only where nothing, not even a dangling link, has that name.
fn state_dir(dir: &Path, create: bool) -> std::io::Result<()> {
    let anchor = dir
        .ancestors()
        .find(|a| a.file_name().is_some_and(|n| n == ".oxgraft"))
        .ok_or_else(|| std::io::Error::other(format!("{} is not under .oxgraft", dir.display())))?;
    let mut chain: Vec<&Path> = dir.ancestors().take_while(|a| *a != anchor).collect();
    chain.push(anchor);
    for step in chain.into_iter().rev() {
        match std::fs::symlink_metadata(step) {
            Ok(m) if m.file_type().is_symlink() => return Err(refused(step, "a symbolic link")),
            Ok(m) if !m.is_dir() => return Err(refused(step, "not a directory")),
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && create => match std::fs::create_dir(step) {
                Ok(()) => {}
                // Made by another process meanwhile: check it again.
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    if !std::fs::symlink_metadata(step).is_ok_and(|m| m.is_dir()) {
                        return Err(refused(step, "not a directory"));
                    }
                }
                Err(e) => return Err(e),
            },
            Err(e) => return Err(e),
        }
    }
    if create {
        // Keep Oxgraft's files out of git without asking the user to edit .gitignore.
        let ignore = anchor.join(".gitignore");
        if std::fs::symlink_metadata(&ignore).is_err() {
            use std::io::Write as _;
            let _ = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&ignore)
                .and_then(|mut f| f.write_all(b"*\n"));
        }
    }
    Ok(())
}

/// Make the directory `dir` under `.oxgraft/` for Oxgraft's own files,
/// refusing symlinks on the way (SPEC-0004 AC53).
pub fn prepare_state_dir(dir: &Path) -> std::io::Result<()> {
    state_dir(dir, true)
}

/// Make the directory of `file` under `.oxgraft/`, refusing symlinks on the
/// way and a symlink at `file` itself (SPEC-0004 AC53).
pub fn prepare_state_file(file: &Path) -> std::io::Result<()> {
    state_dir(file.parent().ok_or_else(|| refused(file, "no parent directory"))?, true)?;
    if std::fs::symlink_metadata(file).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(refused(file, "a symbolic link"));
    }
    Ok(())
}

/// Write `bytes` to a new file at `path`, replacing what is there without
/// following it (a planted symlink is removed, not written through).
fn write_fresh(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    std::fs::OpenOptions::new().write(true).create_new(true).open(path)?.write_all(bytes)
}

/// Sessions hold prompts, file contents and command output: on Unix, make the
/// file readable by its owner only and the folder private (GRAFT-0095).
#[cfg(unix)]
pub(crate) fn private(file: &Path, dir: Option<&Path>) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o600))?;
    if let Some(dir) = dir {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

#[cfg(not(unix))]
pub(crate) fn private(_file: &Path, _dir: Option<&Path>) -> std::io::Result<()> {
    Ok(())
}

/// Whether `message` brings the model a `<context_update>` of the project
/// instructions (GRAFT-0160), which moves the session's instruction snapshot.
fn carries_instruction_update(message: &Message) -> bool {
    message.role == oxgraft_seams::Role::User
        && message
            .content
            .iter()
            .any(|b| matches!(b, oxgraft_seams::Block::Text { text } if text.starts_with("<context_update>")))
}

/// One workspace checkpoint: the state after `label`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckpointRecord {
    pub label: String,
    pub commit: String,
    /// For a `turn N` checkpoint: what the turn's tools could have changed
    /// (SPEC-0004 AC60). Absent in checkpoints recorded before it existed,
    /// and for any other label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub touched: Option<Touched>,
}

/// What one turn's tool calls could have changed in the workspace, so an
/// agent-only restore can tell the agent's changes from the user's made
/// while the turn ran (review fix, SPEC-0004 AC60).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Touched {
    /// Workspace-relative paths that a `write` or `edit` call of the turn
    /// changed (its result was not an error).
    #[serde(default)]
    pub paths: Vec<String>,
    /// A shell command, a hook, the verify command, or another tool whose
    /// changes can't be named ran: any path may be the agent's.
    #[serde(default)]
    pub any: bool,
}

impl Session {
    pub fn new(model: &str, profile: &str, workspace: &Path) -> Self {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        let secs = now.as_secs();
        let id = format!(
            "{}-{:02}{:02}{:02}-{:04x}",
            crate::prompt::civil_date(secs).replace('-', ""),
            (secs / 3600) % 24,
            (secs / 60) % 60,
            secs % 60,
            now.subsec_nanos() & 0xffff
        );
        Self {
            id,
            created: crate::prompt::civil_date(secs),
            model: model.into(),
            profile: profile.into(),
            workspace: workspace.to_path_buf(),
            title: String::new(),
            messages: Vec::new(),
            usage: Usage::default(),
            usage_by_model: Default::default(),
            context_tokens: 0,
            changed_files: Vec::new(),
            compactions: 0,
            archived_messages: 0,
            compaction_files: Default::default(),
            elided_outputs: Default::default(),
            checkpoints: Vec::new(),
            forked_from: None,
            updated: 0,
            restrictions: Default::default(),
            pinned_prompt: None,
            shown_instructions: None,
            mcp_tools_eager: None,
            approved_by_hand: Vec::new(),
            sandbox_grants: Default::default(),
            scratchpad: None,
            cache_misses: 0,
            harness_cache_misses: 0,
            cache_watch: Default::default(),
            latest_task: None,
            run_start: None,
            ephemeral: false,
            too_large_to_save: false,
        }
    }

    /// Directory holding sessions for a workspace.
    pub fn dir(workspace: &Path) -> PathBuf {
        workspace.join(".oxgraft").join("sessions")
    }

    pub fn path(&self) -> PathBuf {
        Self::dir(&self.workspace).join(format!("{}.json", self.id))
    }

    pub fn backup_dir(&self) -> PathBuf {
        Self::dir(&self.workspace).join(&self.id)
    }

    /// Atomic save: write a temp file, then rename over the old one.
    pub fn save(&self) -> std::io::Result<()> {
        self.save_within(MAX_SESSION_FILE_BYTES)
    }

    /// [`Self::save`], refusing a file over `limit` bytes.
    fn save_within(&self, limit: u64) -> std::io::Result<()> {
        if self.ephemeral {
            return Ok(());
        }
        // The id names the file: never a path (SPEC-0004 AC75).
        if !is_plain_id(&self.id) {
            return Err(std::io::Error::other(format!(
                "refusing to save: session id {:?} is not a plain name",
                self.id
            )));
        }
        let path = self.path();
        // No planted symlink on the way (SPEC-0004 AC53); this also writes `.oxgraft/.gitignore`.
        prepare_state_file(&path)?;
        let tmp = path.with_extension("json.tmp");
        // Stamp the save time without needing `&mut self` (GRAFT-0116).
        let mut value = serde_json::to_value(self).map_err(std::io::Error::other)?;
        value["updated"] = serde_json::json!(now_ms().max(self.updated));
        let json = serde_json::to_vec_pretty(&value).map_err(std::io::Error::other)?;
        // Never write what `load` won't read (SPEC-0004 AC63): the last save stays
        // on disk, so the session can still be resumed from there.
        if json.len() as u64 > limit {
            return Err(std::io::Error::new(
                std::io::ErrorKind::FileTooLarge,
                format!(
                    "session {} would be {} MiB, over the {} MiB a session can be resumed from, so this turn and later \
                     ones are not saved (the last save, which can be resumed, is kept); use /compact, or start a new \
                     session",
                    self.id,
                    json.len() / (1024 * 1024),
                    limit / (1024 * 1024)
                ),
            ));
        }
        write_fresh(&tmp, &json)?;
        // Best effort: some filesystems refuse chmod. The folder is a real one (checked above).
        let _ = private(&tmp, path.parent());
        std::fs::rename(&tmp, &path)
    }

    /// Read session `id`. Refused (fail closed, review fix, SPEC-0004 AC74,
    /// AC75): an `id` that is not a plain name ([`is_plain_id`]), so it can't
    /// lead outside the sessions directory; a file whose own `id` is not
    /// `id`, since that id names where it is saved and locked; and a file
    /// with a checkpoint that is not a commit id or a `forked_from` that is
    /// not a plain name. Sessions Oxgraft saved always pass.
    pub fn load(workspace: &Path, id: &str) -> std::io::Result<Self> {
        if !is_plain_id(id) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("{id:?} is not a session id (letters, digits, `-` and `_`); `oxgraft sessions` lists them"),
            ));
        }
        let path = Self::dir(workspace).join(format!("{id}.json"));
        // A pipe or device there is an error, never a hang (SPEC-0004 AC57).
        if let Err(e) = std::fs::metadata(&path) {
            return Err(std::io::Error::new(e.kind(), format!("session {id} not found at {}: {e}", path.display())));
        }
        let text = read_session_file(&path)
            .map_err(|e| std::io::Error::other(format!("session {id} can't be read from {}: {e}", path.display())))?;
        let session: Self =
            serde_json::from_str(&text).map_err(|e| std::io::Error::other(format!("session {id} is corrupt: {e}")))?;
        if session.id != id {
            return Err(std::io::Error::other(format!(
                "refusing session {id}: the file {} says its id is {:?}, which is where it would be saved and \
                 locked; a session file must hold its own name",
                path.display(),
                session.id.chars().take(80).collect::<String>()
            )));
        }
        session.check_stored().map_err(|e| std::io::Error::other(format!("refusing session {id}: {e}")))?;
        Ok(session)
    }

    /// What a session read from disk must hold before any of it reaches git
    /// or a path: a plain id, a plain `forked_from` (it names the archive a
    /// fork copies) and checkpoints that are commit ids (SPEC-0004 AC74, AC75).
    fn check_stored(&self) -> Result<(), String> {
        if !is_plain_id(&self.id) {
            return Err(format!("its id {:?} is not a plain name", self.id.chars().take(80).collect::<String>()));
        }
        if let Some(from) = &self.forked_from
            && !is_plain_id(from)
        {
            return Err(format!("`forked_from` {:?} is not a session id", from.chars().take(80).collect::<String>()));
        }
        for (n, record) in self.checkpoints.iter().enumerate() {
            crate::checkpoint::check_commit_id(&record.commit).map_err(|e| format!("checkpoint {n}: {e}"))?;
        }
        Ok(())
    }

    /// Delete all but the `keep` most recently saved sessions (and their undo backups) in a
    /// workspace (GRAFT-0074). Files that aren't sessions are left alone. Returns
    /// the ids removed (or that would be, with `dry_run`).
    pub fn prune(workspace: &Path, keep: usize, dry_run: bool) -> std::io::Result<Vec<String>> {
        let scratch = crate::scratchpad::Settings::for_current_user();
        Self::prune_in(workspace, keep, dry_run, scratch.as_ref()).map(|(ids, _)| ids)
    }

    /// [`Self::prune`], with the scratchpads under `scratch` (GRAFT-0205)
    /// removed too, best effort: the second list says what could not be
    /// removed, and pruning goes on (review fix M3, iteration 504).
    pub fn prune_in(
        workspace: &Path,
        keep: usize,
        dry_run: bool,
        scratch: Option<&crate::scratchpad::Settings>,
    ) -> std::io::Result<(Vec<String>, Vec<String>)> {
        let dir = Self::dir(workspace);
        // Never delete through a planted symlink (SPEC-0004 AC53).
        match state_dir(&dir, false) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((Vec::new(), Vec::new())),
            other => other?,
        }
        let mut problems = Vec::new();
        let candidates = by_recency(&dir).0.into_iter().skip(keep).map(|(_, s)| s.id);
        if dry_run {
            // Never delete a session another process is using (GRAFT-0126).
            let old = candidates.filter(|id| crate::lock::holder(&dir.join(format!("{id}.lock"))).is_none()).collect();
            return Ok((old, problems));
        }
        let mut old = Vec::new();
        for id in candidates {
            // Take the session's lock while deleting it (SPEC-0004 AC45): a
            // session in use is kept, nobody can open it between the check
            // and the delete, and a dead process's stale lock is reclaimed and
            // then released, so no `<id>.lock` is left behind.
            let Ok(lock) = crate::lock::acquire(&dir, &id) else { continue };
            std::fs::remove_file(dir.join(format!("{id}.json")))?;
            // The compacted history `recall` reads (GRAFT-0169).
            let archive = dir.join(format!("{id}.archive.jsonl"));
            if archive.exists() {
                std::fs::remove_file(archive)?;
            }
            // Its scratchpad (GRAFT-0205), wherever the data dir is.
            if let Some(settings) = scratch {
                problems.extend(crate::scratchpad::remove(settings, &id, workspace));
            }
            let backups = dir.join(&id);
            if backups.is_dir() {
                std::fs::remove_dir_all(backups)?;
            }
            drop(lock);
            old.push(id);
        }
        Ok((old, problems))
    }

    /// Whether this session can be saved in its workspace: when `.oxgraft` or
    /// `.oxgraft/sessions` is a symlink (planted by a repository), the session
    /// becomes ephemeral and the reason is returned as a warning (SPEC-0004 AC53).
    pub fn check_storage(&mut self) -> Option<String> {
        if self.ephemeral {
            return None;
        }
        let err = prepare_state_dir(&Self::dir(&self.workspace)).err()?;
        self.ephemeral = true;
        Some(format!("{err}; this session is not saved"))
    }

    /// Take this session's lock so no other process drives it at the same time
    /// (GRAFT-0126). `None` for ephemeral sessions, which write nothing.
    pub fn lock(&self) -> Result<Option<crate::lock::SessionLock>, String> {
        if self.ephemeral {
            return Ok(None);
        }
        if !is_plain_id(&self.id) {
            return Err(format!("refusing to lock: session id {:?} is not a plain name (SPEC-0004 AC75)", self.id));
        }
        let dir = Self::dir(&self.workspace);
        prepare_state_dir(&dir).map_err(|e| e.to_string())?;
        crate::lock::acquire(&dir, &self.id).map(Some)
    }

    /// All sessions in a workspace, most recently saved first (GRAFT-0116), so
    /// `last` is the session the user worked in last, not the newest-started one.
    pub fn list(workspace: &Path) -> Vec<Session> {
        Self::list_reporting(workspace).0
    }

    /// [`Self::list`], with a warning for each session file skipped because it
    /// is not a regular file or is too large (SPEC-0004 AC57).
    pub fn list_reporting(workspace: &Path) -> (Vec<Session>, Vec<String>) {
        let (sessions, skipped) = by_recency(&Self::dir(workspace));
        let sessions = sessions
            .into_iter()
            .map(|(_, s)| s)
            // Subagent runs are internal; `last` must mean the user's session.
            .filter(|s| s.profile != "subagent")
            .collect();
        (sessions, skipped.into_iter().map(|(_, w)| w).collect())
    }

    /// The most recently saved session (`--resume` with no id, `-c`), with a
    /// warning for each session file skipped (SPEC-0004 AC57). When a skipped
    /// file was saved after that session, an older session is never resumed in
    /// its place: that is an error naming the skipped file (SPEC-0004 AC63).
    pub fn last(workspace: &Path) -> Result<(Session, Vec<String>), String> {
        let (sessions, skipped) = by_recency(&Self::dir(workspace));
        let first = sessions.into_iter().find(|(_, s)| s.profile != "subagent");
        // File times can lag a fine clock by a coarse tick, so a skipped file
        // stamped within the slack of that session counts as newer (fail
        // closed: when the order is unclear, nothing is resumed in its place).
        let newer = |t: &u64| first.as_ref().is_none_or(|(at, _)| t.saturating_add(MTIME_SLACK_MS) >= *at);
        if let Some((_, why)) = skipped.iter().filter(|(t, _)| newer(t)).max_by_key(|(t, _)| *t) {
            return Err(format!(
                "{why}; it was saved after every session that can be read, so no older session is resumed in its \
                 place: pass a session id to resume another one (`oxgraft sessions` lists them)"
            ));
        }
        let warnings = skipped.into_iter().map(|(_, w)| w).collect();
        match first {
            Some((_, s)) => Ok((s, warnings)),
            None => Err("no saved sessions in this workspace".into()),
        }
    }

    /// Count tokens used by `model` in this session.
    pub fn add_usage(&mut self, model: &str, usage: Usage) {
        self.usage.add(usage);
        self.usage_by_model.entry(model.to_string()).or_default().add(usage);
    }

    /// A readable Markdown transcript (GRAFT-0066): task, replies, tool calls and
    /// shortened results. Provider-specific blocks (thinking) are left out.
    pub fn to_markdown(&self) -> String {
        use oxgraft_seams::{Block, Role};
        let short = |s: &str, n: usize| -> String {
            let t: String = s.chars().take(n).collect();
            if s.chars().count() > n { format!("{t}\n… ({} more characters)", s.chars().count() - n) } else { t }
        };
        let mut out = format!(
            "# {}\n\nSession `{}` · {} · model `{}` · profile `{}` · {} in / {} out tokens\n",
            if self.title.is_empty() { "Oxgraft session" } else { &self.title },
            self.id,
            self.created,
            self.model,
            self.profile,
            self.usage.input_tokens,
            self.usage.output_tokens
        );
        if let Some(from) = &self.forked_from {
            out.push_str(&format!("\nForked from `{from}`.\n"));
        }
        for m in &self.messages {
            for b in &m.content {
                match (m.role, b) {
                    (Role::User, Block::Text { text }) => out.push_str(&format!("\n## User\n\n{}\n", text.trim())),
                    // The transcript names attached images; their bytes stay in the session (GRAFT-0177).
                    (_, Block::Image { media_type, data }) => out
                        .push_str(&format!("\n*[image: {media_type}, {} KiB]*\n", (data.len() * 3 / 4).div_ceil(1024))),
                    (Role::Assistant, Block::Text { text }) if !text.trim().is_empty() => {
                        out.push_str(&format!("\n## Oxgraft\n\n{}\n", text.trim()))
                    }
                    (_, Block::ToolUse { name, input, .. }) => {
                        let input = serde_json::to_string(input).unwrap_or_default();
                        out.push_str(&format!("\n**→ {name}** `{}`\n", short(&input, 300).replace('`', "'")));
                    }
                    (_, Block::ToolResult { content, is_error, .. }) => {
                        let mark = if *is_error { "✗" } else { "✓" };
                        out.push_str(&format!(
                            "\n{mark}\n\n```text\n{}\n```\n",
                            short(content.trim(), 1_500).replace("```", "~~~")
                        ));
                    }
                    _ => {}
                }
            }
        }
        out
    }

    /// Message counts at which the history can be cut for a fork: right after a
    /// model reply that made no tool calls (a finished answer).
    pub fn fork_points(&self) -> Vec<usize> {
        self.messages
            .iter()
            .enumerate()
            .filter(|(_, m)| m.role == oxgraft_seams::Role::Assistant && m.tool_uses().is_empty())
            .map(|(i, _)| i + 1)
            .collect()
    }

    /// A new session continuing from this one's history (GRAFT-0049, after Pi's
    /// session tree and Goose's forks). `keep` = number of messages to copy (a fork
    /// point); `None` copies everything. The original session is not changed.
    pub fn fork(&self, keep: Option<usize>) -> Result<Session, String> {
        let keep = match keep {
            None => self.messages.len(),
            Some(n) if self.fork_points().contains(&n) => n,
            Some(n) => {
                let points: Vec<String> = self.fork_points().iter().map(usize::to_string).collect();
                return Err(format!(
                    "session {} can't be forked at message {n}; fork points (after a finished reply): {}",
                    self.id,
                    if points.is_empty() { "none".into() } else { points.join(", ") }
                ));
            }
        };
        let mut fork = Session::new(&self.model, &self.profile, &self.workspace);
        if fork.id == self.id {
            fork.id.push_str("-f");
        }
        fork.title = format!("fork of {}: {}", self.id, self.title);
        fork.messages = self.messages[..keep].to_vec();
        fork.compactions = self.compactions;
        fork.archived_messages = self.archived_messages;
        // GRAFT-0209: the lists carry over; the fork has no checkpoints of its own yet.
        fork.compaction_files =
            crate::compaction_files::CompactionFiles { checkpoints_seen: 0, ..self.compaction_files.clone() };
        fork.forked_from = Some(self.id.clone());
        // GRAFT-0203: the fork sends the same tool list as its source.
        fork.mcp_tools_eager = self.mcp_tools_eager;
        // GRAFT-0202 (after OpenCode's instruction state at a fork boundary):
        // keep the pinned system prompt, so the fork's first request reuses
        // the cached prefix. The instruction snapshot is the one the model saw
        // at the fork point only if no `<context_update>` came after it; else
        // the fork pins afresh, as before (a cache miss, never a wrong view).
        // The re-pin rules of `pin_system_prompt` (other base instructions)
        // still apply at the fork's first turn.
        if !self.messages[keep..].iter().any(carries_instruction_update) {
            fork.pinned_prompt = self.pinned_prompt.clone();
            fork.shown_instructions = self.shown_instructions.clone();
        }
        Ok(fork)
    }

    /// Make the history valid after a crash or interrupt: every tool call in the last
    /// assistant message must be followed by a result. Returns how many were closed.
    pub fn repair(&mut self) -> usize {
        let Some(last) = self.messages.last() else { return 0 };
        if last.role != oxgraft_seams::Role::Assistant {
            return 0;
        }
        let ids: Vec<String> = last.tool_uses().into_iter().map(|(id, _, _)| id.to_string()).collect();
        if ids.is_empty() {
            return 0;
        }
        let results = ids
            .iter()
            .map(|id| {
                oxgraft_seams::Block::tool_result(id.clone(), "Not executed: the previous run was interrupted.", true)
            })
            .collect();
        self.messages.push(Message { role: oxgraft_seams::Role::User, content: results });
        ids.len()
    }

    /// Record a file's original content before its first change in this session.
    pub fn record_original(&mut self, path: &Path, original: Option<&[u8]>) -> std::io::Result<()> {
        // An ephemeral session leaves nothing on disk, so it keeps no undo backups
        // (copies of edited files could hold secrets; review fix).
        if self.ephemeral || self.changed_files.iter().any(|r| r.path == path) {
            return Ok(());
        }
        let backup = match original {
            Some(bytes) => {
                let name = format!("{}.bak", self.changed_files.len());
                prepare_state_dir(&self.backup_dir())?;
                write_fresh(&self.backup_dir().join(&name), bytes)?;
                Some(name)
            }
            None => None,
        };
        self.changed_files.push(UndoRecord { path: path.to_path_buf(), backup });
        Ok(())
    }

    /// Restore every changed file to its pre-session state (SPEC-0004 AC4).
    ///
    /// The session file is workspace content and may have been planted by a
    /// cloned repository, so nothing in it is trusted (review fix, SPEC-0004
    /// AC50): the session must belong to `workspace`, every path it writes or
    /// deletes must lie inside `workspace` (lexically and, for what exists,
    /// after resolving symlinks), and backups are read only from the
    /// session's own backup directory, by plain `<n>.bak` names. If any
    /// record fails a check, nothing is changed and `Err` says why.
    pub fn undo(&self, workspace: &Path) -> Result<Vec<String>, String> {
        let plan = self.undo_plan(workspace)?;
        let mut report = Vec::new();
        for (path, backup) in plan {
            let shown = path.display();
            let result = match backup {
                Some(file) => std::fs::read(&file)
                    .and_then(|bytes| std::fs::write(&path, bytes))
                    .map(|_| format!("restored {shown}")),
                None => match std::fs::remove_file(&path) {
                    Ok(()) => Ok(format!("removed {shown} (created by the session)")),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(format!("{shown} already gone")),
                    Err(e) => Err(e),
                },
            };
            report.push(result.unwrap_or_else(|e| format!("FAILED to restore {shown}: {e}")));
        }
        Ok(report)
    }

    /// What [`Self::undo`] would write or delete, newest change first, each
    /// path checked; `Err` if any one is refused.
    fn undo_plan(&self, workspace: &Path) -> Result<Vec<(PathBuf, Option<PathBuf>)>, String> {
        let root = workspace
            .canonicalize()
            .map_err(|e| format!("refusing to undo: workspace {} is not accessible: {e}", workspace.display()))?;
        let stored = self.workspace.canonicalize().unwrap_or_else(|_| self.workspace.clone());
        if stored != root {
            return Err(format!(
                "refusing to undo: session {} belongs to {}, not this workspace ({})",
                self.id,
                self.workspace.display(),
                root.display()
            ));
        }
        if !is_plain_id(&self.id) {
            return Err(format!("refusing to undo: session id `{}` is not a plain name", self.id));
        }
        let backups = Self::dir(&root).join(&self.id);
        let mut plan = Vec::new();
        for record in self.changed_files.iter().rev() {
            let path = inside(&root, &record.path)
                .map_err(|why| format!("refusing to undo: {}: {why}", record.path.display()))?;
            let backup = match &record.backup {
                None => None,
                Some(name) => {
                    let plain = name
                        .strip_suffix(".bak")
                        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
                    if !plain {
                        return Err(format!("refusing to undo: backup name `{name}` is not `<n>.bak`"));
                    }
                    let file = backups.join(name);
                    // No symlinked directory or file may lead the read elsewhere.
                    let real = file
                        .canonicalize()
                        .map_err(|e| format!("refusing to undo: backup {} is not readable: {e}", file.display()))?;
                    let plain_file = std::fs::symlink_metadata(&file).is_ok_and(|m| m.is_file());
                    if !plain_file || real != file {
                        return Err(format!(
                            "refusing to undo: backup {} is not a plain file in the session's backup directory",
                            file.display()
                        ));
                    }
                    Some(real)
                }
            };
            plan.push((path, backup));
        }
        Ok(plan)
    }
}

/// `path` (absolute, or relative to `root`, which is canonical) lexically
/// normalised and resolved through symlinks as far as it exists, if that
/// lies inside `root` (review fix, SPEC-0004 AC50).
pub(crate) fn inside(root: &Path, path: &Path) -> Result<PathBuf, String> {
    use std::path::Component;
    let joined = if path.is_absolute() { path.to_path_buf() } else { root.join(path) };
    let mut normal = PathBuf::new();
    for c in joined.components() {
        match c {
            Component::ParentDir => {
                if !normal.pop() {
                    return Err("the path climbs above the filesystem root".into());
                }
            }
            Component::CurDir => {}
            other => normal.push(other.as_os_str()),
        }
    }
    // Resolve the deepest part that exists (the path itself, if it does)
    // through any links, then put the missing rest back on.
    let mut probe = normal.as_path();
    let mut rest = Vec::new();
    while std::fs::symlink_metadata(probe).is_err() {
        rest.push(probe.file_name().ok_or("no part of the path exists")?);
        probe = probe.parent().ok_or("no part of the path exists")?;
    }
    let mut real = probe.canonicalize().map_err(|e| format!("can't resolve {}: {e}", probe.display()))?;
    real.extend(rest.iter().rev());
    if real == root || !real.starts_with(root) {
        return Err(format!("outside the workspace {} (resolves to {})", root.display(), real.display()));
    }
    Ok(real)
}

#[cfg(test)]
mod tests {
    use super::*;

    // SPEC-0004 AC3, AC4
    #[test]
    fn saves_loads_and_undoes() {
        let ws = std::env::temp_dir().join(format!("oxgraft-session-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(&ws).unwrap();
        let mut s = Session::new("mock/x", "default", &ws);
        s.messages.push(Message::user("hello"));
        let existing = ws.join("a.txt");
        std::fs::write(&existing, "old").unwrap();
        s.record_original(&existing, Some(b"old")).unwrap();
        let created = ws.join("new.txt");
        s.record_original(&created, None).unwrap();
        s.save().unwrap();
        std::fs::write(&existing, "new").unwrap();
        std::fs::write(&created, "x").unwrap();

        let loaded = Session::load(&ws, &s.id).unwrap();
        assert_eq!(loaded.messages.len(), 1);
        assert_eq!(Session::list(&ws).len(), 1);
        let report = loaded.undo(&ws).unwrap();
        assert_eq!(report.len(), 2, "{report:?}");
        assert_eq!(std::fs::read_to_string(&existing).unwrap(), "old");
        assert!(!created.exists());
        assert!(ws.join(".oxgraft/.gitignore").exists());
        assert!(Session::load(&ws, "missing").is_err());
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0004 AC50: a planted session's records can't make undo write,
    // delete or read outside the workspace; one bad record refuses them all.
    #[test]
    fn undo_refuses_paths_outside_the_workspace() {
        let base = std::env::temp_dir().join(format!("oxgraft-undo-out-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let ws = base.join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        let outside = base.join("outside.txt");
        let inner = ws.join("inner.txt");
        let fresh = || {
            std::fs::write(&outside, "original\n").unwrap();
            std::fs::write(&inner, "changed\n").unwrap();
        };
        let mut s = Session::new("m", "default", &ws);
        s.record_original(&inner, Some(b"before\n")).unwrap();
        std::fs::write(s.backup_dir().join("7.bak"), "payload\n").unwrap();
        let attempts: Vec<(&str, UndoRecord)> = vec![
            ("absolute outside", UndoRecord { path: outside.clone(), backup: Some("7.bak".into()) }),
            ("dot-dot", UndoRecord { path: ws.join("../outside.txt"), backup: None }),
            ("relative dot-dot", UndoRecord { path: "../outside.txt".into(), backup: None }),
            ("backup escapes", UndoRecord { path: inner.clone(), backup: Some("../../../../outside.txt".into()) }),
            ("backup not n.bak", UndoRecord { path: inner.clone(), backup: Some("x".into()) }),
            ("the workspace itself", UndoRecord { path: ws.clone(), backup: None }),
        ];
        for (what, bad) in attempts {
            fresh();
            let mut planted = s.clone();
            planted.changed_files.push(bad);
            let got = planted.undo(&ws);
            assert!(got.as_ref().is_err_and(|e| e.starts_with("refusing to undo")), "{what}: {got:?}");
            assert_eq!(std::fs::read_to_string(&outside).unwrap(), "original\n", "{what}");
            // The good record before it was not applied either.
            assert_eq!(std::fs::read_to_string(&inner).unwrap(), "changed\n", "{what}");
        }
        // A symlink inside the workspace that leads out.
        #[cfg(unix)]
        {
            fresh();
            std::os::unix::fs::symlink(&base, ws.join("link")).unwrap();
            let mut planted = s.clone();
            planted.changed_files.push(UndoRecord { path: ws.join("link/outside.txt"), backup: None });
            assert!(planted.undo(&ws).is_err());
            assert!(outside.exists());
            // A symlinked backup directory is refused too.
            let mut linked = s.clone();
            linked.id = "linked".into();
            std::os::unix::fs::symlink(&base, Session::dir(&ws).join("linked")).unwrap();
            std::fs::write(base.join("0.bak"), "payload\n").unwrap();
            linked.changed_files = vec![UndoRecord { path: inner.clone(), backup: Some("0.bak".into()) }];
            assert!(linked.undo(&ws).is_err());
            assert_eq!(std::fs::read_to_string(&inner).unwrap(), "changed\n");
        }
        // A session saved for another workspace is refused as a whole.
        fresh();
        let mut other = s.clone();
        other.workspace = base.clone();
        assert!(other.undo(&ws).unwrap_err().contains("belongs to"));
        // The genuine record alone still works.
        fresh();
        assert_eq!(s.undo(&ws).unwrap().len(), 1);
        assert_eq!(std::fs::read_to_string(&inner).unwrap(), "before\n");
        let _ = std::fs::remove_dir_all(&base);
    }
}

#[cfg(test)]
mod fork_tests {
    use super::*;
    use oxgraft_seams::Block;

    // SPEC-0004 AC9
    #[test]
    fn forks_copy_history_up_to_a_finished_reply() {
        let ws = std::env::temp_dir();
        let mut s = Session::new("m", "default", &ws);
        s.title = "original".into();
        s.messages = vec![
            Message::user("task 1"),
            Message::assistant(vec![Block::ToolUse {
                id: "t".into(),
                name: "ls".into(),
                input: serde_json::json!({}),
            }]),
            Message { role: oxgraft_seams::Role::User, content: vec![Block::tool_result("t", "a", false)] },
            Message::assistant(vec![Block::text("answer 1")]),
            Message::user("task 2"),
            Message::assistant(vec![Block::text("answer 2")]),
        ];
        assert_eq!(s.fork_points(), vec![4, 6]);
        let f = s.fork(Some(4)).unwrap();
        assert_eq!(f.messages.len(), 4);
        assert_eq!(f.forked_from.as_deref(), Some(s.id.as_str()));
        assert_ne!(f.id, s.id);
        assert!(f.title.contains("original"));
        assert_eq!(s.fork(None).unwrap().messages.len(), 6);
        let err = s.fork(Some(2)).unwrap_err();
        assert!(err.contains("fork points") && err.contains("4, 6"), "{err}");
        assert_eq!(s.messages.len(), 6, "the original is unchanged");
    }

    // SPEC-0006 AC299 (GRAFT-0209): the file lists survive save/load and a
    // fork; the fork starts its own checkpoint count.
    #[test]
    fn compaction_file_lists_survive_resume_and_fork() {
        let mut s = Session::new("m", "default", &std::env::temp_dir());
        let json = serde_json::to_string(&s).unwrap();
        assert!(!json.contains("compaction_files"), "left out while unused");
        s.compaction_files.merge(&["r.txt".into()], &["m.txt".into()]);
        s.compaction_files.checkpoints_seen = 3;
        let back: Session = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.compaction_files, s.compaction_files);
        let f = s.fork(None).unwrap();
        assert_eq!(
            (f.compaction_files.read.clone(), f.compaction_files.modified.clone()),
            (vec!["r.txt".to_string()], vec!["m.txt".to_string()])
        );
        assert_eq!(f.compaction_files.checkpoints_seen, 0);
    }

    // SPEC-0003 AC157, AC158 (GRAFT-0202): the pinned prompt and instruction
    // snapshot are copied unless a `<context_update>` follows the fork point.
    #[test]
    fn forks_keep_the_pin_valid_at_the_fork_point() {
        let mut s = Session::new("m", "default", &std::env::temp_dir());
        s.pinned_prompt = Some("pinned".into());
        s.shown_instructions = Some("rules v2".into());
        s.messages = vec![
            Message::user("task 1"),
            Message::assistant(vec![Block::text("answer 1")]),
            Message {
                role: oxgraft_seams::Role::User,
                content: vec![Block::text("<context_update>\n+ v2</context_update>"), Block::text("task 2")],
            },
            Message::assistant(vec![Block::text("answer 2")]),
        ];
        for keep in [None, Some(4)] {
            let f = s.fork(keep).unwrap();
            assert_eq!(
                (f.pinned_prompt.as_deref(), f.shown_instructions.as_deref()),
                (Some("pinned"), Some("rules v2"))
            );
        }
        let f = s.fork(Some(2)).unwrap();
        assert_eq!((f.pinned_prompt, f.shown_instructions), (None, None), "pinned afresh");
        // An assistant quoting the tag moves nothing.
        s.messages.push(Message::user("task 3"));
        s.messages.push(Message::assistant(vec![Block::text("<context_update> is a tag")]));
        assert_eq!(s.fork(Some(4)).unwrap().pinned_prompt.as_deref(), Some("pinned"));
    }
}

#[cfg(test)]
mod prune_tests {
    use super::*;

    // SPEC-0004 AC16 (GRAFT-0074)
    #[test]
    fn prune_keeps_the_newest_sessions() {
        let ws = std::env::temp_dir().join(format!("oxgraft-prune-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(&ws).unwrap();
        let mut ids = Vec::new();
        for i in 0..4 {
            let mut s = Session::new("m", "default", &ws);
            s.id = format!("20261125-00000{i}-aaaa");
            s.save().unwrap();
            std::fs::create_dir_all(s.backup_dir()).unwrap();
            crate::archive::append(&crate::archive::path(&s), &[Message::user("old")]).unwrap();
            ids.push(s.id);
        }
        std::fs::write(Session::dir(&ws).join("notes.json"), "not a session").unwrap();
        let would = Session::prune(&ws, 2, true).unwrap();
        assert_eq!(would, vec![ids[1].clone(), ids[0].clone()]);
        assert_eq!(Session::list(&ws).len(), 4, "dry run deletes nothing");
        Session::prune(&ws, 2, false).unwrap();
        let left: Vec<String> = Session::list(&ws).into_iter().map(|s| s.id).collect();
        assert_eq!(left, vec![ids[3].clone(), ids[2].clone()]);
        assert!(!Session::dir(&ws).join(&ids[0]).exists(), "backups go too");
        // SPEC-0006 AC43 (GRAFT-0169): so does the archive of compacted history.
        assert!(!Session::dir(&ws).join(format!("{}.archive.jsonl", ids[0])).exists());
        assert!(Session::dir(&ws).join(format!("{}.archive.jsonl", ids[3])).exists());
        assert!(Session::dir(&ws).join("notes.json").exists(), "non-session files stay");
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0004 AC45 (review fix, iteration 558): prune takes each old
    // session's lock while it deletes it, so a dead process's stale lock goes
    // with the session, and a session in use is kept with its lock.
    #[test]
    fn prune_removes_stale_locks_and_keeps_sessions_in_use() {
        let ws = std::env::temp_dir().join(format!("oxgraft-prune-lock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(&ws).unwrap();
        let mut ids = Vec::new();
        for i in 0..3 {
            let mut s = Session::new("m", "default", &ws);
            s.id = format!("20261125-00000{i}-bbbb");
            s.save().unwrap();
            ids.push(s.id);
        }
        let dir = Session::dir(&ws);
        let stale = dir.join(format!("{}.lock", ids[0]));
        std::fs::write(&stale, format!("4000000000 {} gone\n", crate::lock::hostname())).unwrap();
        let held = crate::lock::acquire(&dir, &ids[1]).unwrap();
        assert_eq!(Session::prune(&ws, 1, true).unwrap(), vec![ids[0].clone()]);
        assert!(stale.exists(), "a dry run deletes nothing");
        assert_eq!(Session::prune(&ws, 1, false).unwrap(), vec![ids[0].clone()]);
        assert!(!stale.exists(), "the stale lock of a pruned session is removed");
        assert!(!dir.join(format!("{}.json", ids[0])).exists());
        assert!(dir.join(format!("{}.json", ids[1])).exists(), "a session in use is kept");
        assert!(dir.join(format!("{}.lock", ids[1])).exists(), "with its lock");
        drop(held);
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.contains(".lock"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0003 AC168 (GRAFT-0205, review fix M3, iteration 504): prune finds
    // a session's scratchpad by its id whatever its hash, and one that can't
    // be removed is reported while the rest is pruned. SPEC-0003 AC169
    // (review fix C3, iteration 510): only one marked as this workspace's.
    #[test]
    fn prune_removes_scratchpads_best_effort() {
        let base = std::env::temp_dir().join(format!("oxgraft-prune-pad-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (ws, root) = (base.join("ws"), base.join("data/scratchpad"));
        std::fs::create_dir_all(&ws).unwrap();
        let mut ids = Vec::new();
        for i in 0..3 {
            let mut s = Session::new("m", "default", &ws);
            s.id = format!("20261125-00000{i}-aaaa");
            s.save().unwrap();
            ids.push(s.id);
        }
        let marked = |dir: &Path, ws: &Path| {
            crate::scratchpad::ensure(dir, ws).unwrap();
            assert!(dir.join(crate::scratchpad::MARKER).is_file());
        };
        std::fs::create_dir_all(&root).unwrap();
        // Another hash, marked as this workspace's.
        marked(&root.join(format!("{}-0badf00d", ids[0])), &ws);
        std::fs::create_dir_all(root.join(format!("{}-0badf00d/sub", ids[0]))).unwrap();
        let stuck = root.join(format!("{}-0123abcd", ids[1]));
        marked(&stuck, &ws);
        std::fs::create_dir_all(stuck.join("locked")).unwrap();
        std::fs::write(stuck.join("locked/f"), "x").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(stuck.join("locked"), std::fs::Permissions::from_mode(0o500)).unwrap();
        }
        // A copy of the workspace has the same session ids: pruning there
        // leaves the original's scratchpads alone.
        let copy = base.join("copy");
        std::fs::create_dir_all(Session::dir(&copy)).unwrap();
        for entry in std::fs::read_dir(Session::dir(&ws)).unwrap().flatten() {
            if entry.path().is_file() {
                std::fs::copy(entry.path(), Session::dir(&copy).join(entry.file_name())).unwrap();
            }
        }
        let settings = crate::scratchpad::Settings { root: root.clone() };
        let (removed, notes) = Session::prune_in(&copy, 1, false, Some(&settings)).unwrap();
        assert_eq!(removed, vec![ids[1].clone(), ids[0].clone()]);
        assert!(root.join(format!("{}-0badf00d/sub", ids[0])).is_dir(), "the original's is kept");
        assert!(notes.iter().any(|n| n.contains("not marked as this workspace's")), "{notes:?}");
        let (removed, problems) = Session::prune_in(&ws, 1, false, Some(&settings)).unwrap();
        assert_eq!(removed, vec![ids[1].clone(), ids[0].clone()]);
        assert!(!root.join(format!("{}-0badf00d", ids[0])).exists(), "found by its id");
        assert_eq!(Session::list(&ws).len(), 1, "every old session is pruned");
        // Only a user without root's override can't remove it.
        if stuck.exists() {
            assert!(problems.iter().any(|p| p.contains("could not remove the scratchpad")), "{problems:?}");
        } else {
            assert!(problems.is_empty(), "{problems:?}");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(stuck.join("locked"), std::fs::Permissions::from_mode(0o700));
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    // SPEC-0004 AC63: save never writes a file load won't read; the last save
    // is kept, so the session can still be resumed from it.
    #[test]
    fn a_session_too_large_to_resume_is_not_saved_over_the_last_save() {
        let ws = std::env::temp_dir().join(format!("oxgraft-session-cap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(&ws).unwrap();
        let mut s = Session::new("m", "default", &ws);
        s.messages.push(Message::user("small"));
        s.save_within(64 * 1024).unwrap();
        s.messages.push(Message::user("y".repeat(128 * 1024)));
        let err = s.save_within(64 * 1024).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::FileTooLarge);
        assert!(err.to_string().contains("not saved") && err.to_string().contains("/compact"), "{err}");
        let back = Session::load(&ws, &s.id).unwrap();
        assert_eq!(back.messages.len(), 1, "the last save is intact and resumable");
        assert_eq!(MAX_SESSION_FILE_BYTES, 256 * 1024 * 1024, "save and load share one limit");
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0004 AC63: `last` never resumes an older session when a newer
    // session file was skipped (here a pipe planted under a session name).
    #[cfg(unix)]
    #[test]
    fn last_refuses_an_older_session_when_the_newest_was_skipped() {
        let ws = std::env::temp_dir().join(format!("oxgraft-session-last-skip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(&ws).unwrap();
        let old = Session::new("m", "default", &ws);
        old.save().unwrap();
        // Saved an hour ago: its `updated` stamp is cleared so the file's mtime counts.
        let back_then = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        let mut stamp = serde_json::to_value(&old).unwrap();
        stamp["updated"] = serde_json::json!(0);
        std::fs::write(old.path(), stamp.to_string()).unwrap();
        std::fs::File::options().write(true).open(old.path()).unwrap().set_modified(back_then).unwrap();
        assert_eq!(Session::last(&ws).unwrap().0.id, old.id);
        let pipe = Session::dir(&ws).join("20991231-000000-newr.json");
        assert!(std::process::Command::new("mkfifo").arg(&pipe).status().unwrap().success());
        let err = Session::last(&ws).unwrap_err();
        assert!(err.contains("20991231-000000-newr.json") && err.contains("no older session is resumed"), "{err}");
        // One stamped just before that session (a coarse file clock) still
        // counts as newer.
        let _ = std::fs::remove_file(&pipe);
        let tie = Session::dir(&ws).join("20991231-000000-tier.json");
        let mut bad = stamp.clone();
        bad["id"] = serde_json::json!("20991231-000000-tier");
        bad["checkpoints"] = serde_json::json!([{"label": "start", "commit": "--output=x"}]);
        std::fs::write(&tie, bad.to_string()).unwrap();
        let just_before = back_then - std::time::Duration::from_millis(500);
        std::fs::File::options().write(true).open(&tie).unwrap().set_modified(just_before).unwrap();
        let err = Session::last(&ws).unwrap_err();
        assert!(err.contains("20991231-000000-tier.json"), "{err}");
        let _ = std::fs::remove_file(&tie);
        // An older skipped file only warns.
        let older = Session::dir(&ws).join("20000101-000000-oldr.json");
        assert!(std::process::Command::new("mkfifo").arg(&older).status().unwrap().success());
        assert!(
            std::process::Command::new("touch").args(["-t", "200101010000"]).arg(&older).status().unwrap().success()
        );
        let (s, warnings) = Session::last(&ws).unwrap();
        assert_eq!(s.id, old.id);
        assert!(warnings.iter().any(|w| w.contains("20000101-000000-oldr.json")), "{warnings:?}");
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0004 AC75: a session file whose `id` is not its own name, or not
    // a plain name, is refused, so nothing is saved, locked or backed up
    // outside the sessions directory; so is a requested id that is a path.
    #[test]
    fn a_session_id_must_be_its_plain_file_name() {
        let ws = std::env::temp_dir().join(format!("oxgraft-session-id-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(&ws).unwrap();
        let good = Session::new("m", "default", &ws);
        good.save().unwrap();
        assert!(is_plain_id(&good.id), "{}", good.id);
        assert!(Session::load(&ws, &good.id).is_ok(), "a session Oxgraft saved loads");
        let plant = |stem: &str, edit: &dyn Fn(&mut serde_json::Value)| {
            let mut value = serde_json::to_value(&good).unwrap();
            value["id"] = serde_json::json!(stem);
            edit(&mut value);
            std::fs::write(Session::dir(&ws).join(format!("{stem}.json")), value.to_string()).unwrap();
        };
        plant("20261209-180638-5c7d", &|v| v["id"] = serde_json::json!("../../../ESCAPED"));
        let err = Session::load(&ws, "20261209-180638-5c7d").unwrap_err().to_string();
        assert!(err.contains("ESCAPED") && err.contains("its own name"), "{err}");
        plant("20261209-180638-aaaa", &|v| v["id"] = serde_json::json!("20261209-180638-bbbb"));
        assert!(Session::load(&ws, "20261209-180638-aaaa").is_err(), "an id that names another file");
        plant("20261209-180638-cccc", &|v| v["forked_from"] = serde_json::json!("../../secret"));
        let err = Session::load(&ws, "20261209-180638-cccc").unwrap_err().to_string();
        assert!(err.contains("forked_from"), "{err}");
        for typed in ["../../x", "..", "a/b", "a\\b", "", "x.json"] {
            let err = Session::load(&ws, typed).unwrap_err();
            assert!(err.to_string().contains("is not a session id"), "{typed:?}: {err}");
        }
        // Never saved or locked under a path, whatever made the session.
        let mut escaped = good.clone();
        escaped.id = "../../../ESCAPED".into();
        assert!(escaped.save().is_err() && escaped.lock().is_err());
        assert!(!ws.parent().unwrap().join("ESCAPED.json").exists());
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0004 AC74: a session file whose checkpoint `commit` is not a
    // commit id is refused by `load`, and `last` and listings skip it with a
    // warning, so it never reaches git; `last` refuses an older one in its place.
    #[test]
    fn a_session_with_a_bad_checkpoint_commit_is_refused() {
        let ws = std::env::temp_dir().join(format!("oxgraft-session-commit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(&ws).unwrap();
        let mut old = Session::new("m", "default", &ws);
        old.id = "20000101-000000-good".into();
        old.checkpoints.push(CheckpointRecord { label: "start".into(), commit: "a".repeat(40), touched: None });
        old.checkpoints.push(CheckpointRecord { label: "turn 1".into(), commit: "b".repeat(64), touched: None });
        old.save().unwrap();
        assert_eq!(Session::load(&ws, &old.id).unwrap().checkpoints.len(), 2, "SHA-1 and SHA-256 ids load");
        let back_then = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        std::fs::File::options().write(true).open(old.path()).unwrap().set_modified(back_then).unwrap();
        for (n, commit) in ["--output=/tmp/x", "aaaaaaaaa\u{e9}", "HEAD"].into_iter().enumerate() {
            let mut bad = old.clone();
            bad.id = format!("20991231-00000{n}-evil");
            bad.updated = 0;
            bad.checkpoints[1].commit = commit.into();
            std::fs::write(bad.path(), serde_json::to_string(&bad).unwrap()).unwrap();
            let err = Session::load(&ws, &bad.id).unwrap_err().to_string();
            assert!(err.contains("checkpoint 1") && err.contains("not a checkpoint commit id"), "{err}");
            let last = Session::last(&ws).unwrap_err();
            assert!(last.contains(&bad.id) && last.contains("no older session is resumed"), "{last}");
            let (listed, warnings) = Session::list_reporting(&ws);
            assert_eq!(listed.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), [old.id.as_str()]);
            assert!(warnings.iter().any(|w| w.contains(&bad.id)), "{warnings:?}");
            std::fs::remove_file(bad.path()).unwrap();
        }
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0004 AC3, AC16 (GRAFT-0116): `last`, listings and prune follow the most recent save, not the start time.
    #[test]
    fn most_recently_saved_session_comes_first() {
        let ws = std::env::temp_dir().join(format!("oxgraft-recency-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(&ws).unwrap();
        let mut older = Session::new("m", "default", &ws);
        older.id = "20261201-000000-aaaa".into();
        let mut newer = Session::new("m", "default", &ws);
        newer.id = "20261202-000000-aaaa".into();
        older.save().unwrap();
        newer.save().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        // The older session is resumed and saved again: it is now `last`.
        older.save().unwrap();
        let ids: Vec<String> = Session::list(&ws).into_iter().map(|s| s.id).collect();
        assert_eq!(ids, vec![older.id.clone(), newer.id.clone()]);
        assert!(Session::load(&ws, &older.id).unwrap().updated > 0);
        assert_eq!(Session::prune(&ws, 1, true).unwrap(), vec![newer.id.clone()]);
        // A session saved before `updated` existed falls back to its file's mtime.
        let legacy = Session::dir(&ws).join("20261203-000000-aaaa.json");
        let newer_file = Session::dir(&ws).join(format!("{}.json", newer.id));
        let mut text: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(newer_file).unwrap()).unwrap();
        text["id"] = "20261203-000000-aaaa".into();
        text.as_object_mut().unwrap().remove("updated");
        std::fs::write(&legacy, text.to_string()).unwrap();
        let old_time = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        std::fs::File::options().write(true).open(&legacy).unwrap().set_modified(old_time).unwrap();
        let ids: Vec<String> = Session::list(&ws).into_iter().map(|s| s.id).collect();
        assert_eq!(ids.last().map(String::as_str), Some("20261203-000000-aaaa"), "{ids:?}");
        // SPEC-0004 AC49: a stamp far in the future (a planted file) counts
        // only as its file's mtime, so the user's next save is `last` again.
        let planted = Session::dir(&ws).join("zzzz-planted.json");
        text["id"] = "zzzz-planted".into();
        text["updated"] = serde_json::json!(u64::MAX);
        std::fs::write(&planted, text.to_string()).unwrap();
        let earlier = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
        std::fs::File::options().write(true).open(&planted).unwrap().set_modified(earlier).unwrap();
        let ids: Vec<String> = Session::list(&ws).into_iter().map(|s| s.id).collect();
        assert_eq!(ids.first(), Some(&older.id), "{ids:?}");
        let _ = std::fs::remove_dir_all(&ws);
    }
}

#[cfg(all(test, unix))]
mod permission_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    // GRAFT-0095
    #[test]
    fn session_files_are_private() {
        let ws = std::env::temp_dir().join(format!("oxgraft-perm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(&ws).unwrap();
        let s = Session::new("m", "default", &ws);
        s.save().unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&s.path()), 0o600);
        assert_eq!(mode(&Session::dir(&ws)), 0o700);
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0004 AC53: planted `.oxgraft`, `.oxgraft/sessions`, backup-dir,
    // temp-file and `.gitignore` links never make a save, lock, backup,
    // archive or prune touch anything outside the workspace.
    #[cfg(unix)]
    #[test]
    fn planted_state_links_are_refused() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let base = std::env::temp_dir().join(format!("oxgraft-statelinks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (ws, outside) = (base.join("ws"), base.join("outside"));
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::set_permissions(&outside, std::fs::Permissions::from_mode(0o755)).unwrap();
        let empty = |d: &Path| std::fs::read_dir(d).unwrap().next().is_none();
        let mut s = Session::new("m", "default", &ws);
        // `.oxgraft` itself, then `.oxgraft/sessions`, as links.
        for link in [ws.join(".oxgraft"), Session::dir(&ws)] {
            std::fs::create_dir_all(link.parent().unwrap()).unwrap();
            symlink(&outside, &link).unwrap();
            assert!(s.save().is_err(), "{}", link.display());
            assert!(s.lock().is_err());
            assert!(s.record_original(Path::new("a.txt"), Some(b"x")).is_err());
            assert!(crate::archive::writable(&crate::archive::path(&s)).is_err());
            assert!(Session::prune_in(&ws, 0, false, None).is_err());
            assert!(empty(&outside), "wrote through {}", link.display());
            assert_eq!(std::fs::metadata(&outside).unwrap().permissions().mode() & 0o777, 0o755);
            let mut probe = s.clone();
            assert!(probe.check_storage().is_some() && probe.ephemeral);
            std::fs::remove_file(&link).unwrap();
        }
        // A dangling `.gitignore` link is left alone; a planted temp file or
        // backup link is replaced, not written through.
        std::fs::create_dir_all(Session::dir(&ws)).unwrap();
        symlink(outside.join("created"), ws.join(".oxgraft/.gitignore")).unwrap();
        symlink(outside.join("tmp"), s.path().with_extension("json.tmp")).unwrap();
        std::fs::create_dir_all(s.backup_dir()).unwrap();
        symlink(outside.join("bak"), s.backup_dir().join("0.bak")).unwrap();
        s.record_original(Path::new("a.txt"), Some(b"x")).unwrap();
        s.save().unwrap();
        assert!(empty(&outside), "wrote outside: {:?}", std::fs::read_dir(&outside).unwrap().collect::<Vec<_>>());
        assert_eq!(std::fs::read(s.backup_dir().join("0.bak")).unwrap(), b"x");
        assert!(s.check_storage().is_none() && !s.ephemeral);
        let _ = std::fs::remove_dir_all(&base);
    }
}

//! Git worktrees Oxgraft makes for isolated work: `run --worktree` (GRAFT-0102)
//! and writing subagents (GRAFT-0176, after Claude Code's `isolation: worktree`
//! subagents).
//!
//! A writing subagent's worktree lives at `.oxgraft/worktrees/<id>` on branch
//! `oxgraft/<id>`, made from the workspace's HEAD plus its uncommitted changes
//! (tracked changes as a patch, untracked files copied), committed as the
//! worktree's *base*. What the subagent changes is committed on top, so
//! `base..HEAD` is exactly its work. Nothing is merged back automatically:
//! [`apply`] applies that diff to the workspace (refusing if it doesn't apply
//! cleanly), [`discard`] removes the worktree and its branch. A small record,
//! `.oxgraft/worktrees/<id>.json`, remembers the base.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Untracked files copied into a new worktree, at most (fail closed above it).
const MAX_UNTRACKED_FILES: usize = 2_000;
/// Total size of the untracked files copied, at most.
const MAX_UNTRACKED_BYTES: u64 = 64 * 1024 * 1024;
/// Pathspec that keeps Oxgraft's own state out of a worktree's commits.
const NOT_OXGRAFT: &str = ":(exclude).oxgraft";

/// A worktree made for a writing subagent, as recorded next to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    pub id: String,
    pub branch: String,
    /// The commit the subagent started from (HEAD plus the workspace's
    /// uncommitted changes); its work is `base..branch`.
    pub base: String,
    /// The `task` label, for listings.
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub created: String,
}

/// A file a subagent changed, with added and removed lines (`None`: binary).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileChange {
    pub path: String,
    pub added: Option<u64>,
    pub removed: Option<u64>,
}

/// What a finished subagent left in its worktree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Changes {
    pub record: Record,
    /// The worktree's root (the whole repository is checked out there).
    pub path: PathBuf,
    /// Files changed inside the workspace, relative to it.
    pub files: Vec<FileChange>,
    /// Paths changed outside the workspace (when it is a subdirectory of its
    /// repository), relative to the repository root. [`apply`] refuses a
    /// worktree with any (SPEC-0003 AC172).
    pub outside: Vec<String>,
}

impl Changes {
    /// One line per file (`path +A -R`) and a total, for the parent model and listings.
    pub fn summary(&self) -> String {
        let (mut added, mut removed) = (0, 0);
        let mut lines = Vec::new();
        for f in &self.files {
            added += f.added.unwrap_or(0);
            removed += f.removed.unwrap_or(0);
            lines.push(match (f.added, f.removed) {
                (Some(a), Some(r)) => format!("  {} +{a} -{r}", f.path),
                _ => format!("  {} (binary)", f.path),
            });
        }
        let mut text = format!("{} file(s) changed, +{added} -{removed}\n{}", self.files.len(), lines.join("\n"));
        if !self.outside.is_empty() {
            text.push_str(&format!(
                "\n{} path(s) changed outside the workspace (relative to the repository root), so `apply` \
                 refuses this worktree:\n  {}",
                self.outside.len(),
                self.outside.join("\n  ")
            ));
        }
        text
    }
}

/// `.oxgraft/worktrees` under `ws`.
pub fn root(ws: &Path) -> PathBuf {
    ws.join(".oxgraft").join("worktrees")
}

/// Where the worktree `id` is checked out.
pub fn path(ws: &Path, id: &str) -> PathBuf {
    root(ws).join(id)
}

fn record_path(ws: &Path, id: &str) -> PathBuf {
    root(ws).join(format!("{id}.json"))
}

/// Run git in `dir` (hardened, see [`crate::git::command`]); stdout on success.
/// Every git command here is bounded by a timeout (SPEC-0006 AC298).
fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    git_bytes(dir, args).map(|out| String::from_utf8_lossy(&out).trim_end().to_string())
}

/// Run git in `dir` with `input` on stdin.
fn git_stdin(dir: &Path, args: &[&str], input: &[u8]) -> Result<(), String> {
    let out = crate::git::run(dir, args, Some(input))?;
    if out.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&out.stderr).trim().to_string()) }
}

/// The options every patch-producing `git diff` here carries, so the user's
/// diff config (`diff.noprefix`, `diff.srcPrefix`/`dstPrefix`,
/// `diff.mnemonicPrefix`, `diff.relative`, `color.ui=always`, external diff
/// drivers and textconv) can't change the patch's paths or format: a patch
/// read with the wrong prefix lands in the wrong file (SPEC-0003 AC175).
/// `-U3` overrides `diff.context`: a patch with no context lines is refused by
/// `git apply`, and one with less would apply in more places (SPEC-0003 AC176).
const PATCH_DIFF: [&str; 9] = [
    "--binary",
    "-U3",
    "--no-ext-diff",
    "--no-textconv",
    "--no-color",
    "--no-relative",
    "--src-prefix=a/",
    "--dst-prefix=b/",
    "--full-index",
];

/// The options every `git apply` here carries: the `a/`/`b/` prefix that
/// [`PATCH_DIFF`] writes, and no whitespace "fixing" from `apply.whitespace`,
/// which would change the content applied (SPEC-0003 AC175).
const PATCH_APPLY: [&str; 3] = ["--binary", "-p1", "--whitespace=nowarn"];

/// Raw stdout of a git command (patches are bytes, not text).
fn git_bytes(dir: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let out = crate::git::run(dir, args, None)?;
    if out.status.success() { Ok(out.stdout) } else { Err(String::from_utf8_lossy(&out.stderr).trim().to_string()) }
}

/// Where the workspace `ws` sits in its repository (`git rev-parse
/// --show-prefix`): `""` at the top level, else `"sub/dir/"` (SPEC-0003 AC172).
pub fn prefix(ws: &Path) -> Result<String, String> {
    git(&crate::checkpoint::plain_path(ws), &["rev-parse", "--show-prefix"])
}

/// The workspace's own directory inside the worktree `wt`: the worktree holds
/// the whole repository, so a workspace that is a subdirectory of it is the
/// same subdirectory there (SPEC-0003 AC172).
pub fn workspace_in(wt: &Path, prefix: &str) -> PathBuf {
    let mut dir = wt.to_path_buf();
    dir.extend(prefix.split('/').filter(|p| !p.is_empty()));
    dir
}

/// Make sure `.oxgraft/` is ignored by the user's own git (status, diff, add).
/// Also makes `.oxgraft/worktrees`, refusing a planted symlink on the way (SPEC-0004 AC53).
fn ignore_state_dir(ws: &Path) -> Result<(), String> {
    crate::session::prepare_state_dir(&root(ws)).map_err(|e| e.to_string())
}

/// A new worktree on branch `oxgraft/<id>` from HEAD, at `.oxgraft/worktrees/<id>`
/// (GRAFT-0102). Needs a git repository with at least one commit; `what` names
/// the feature in that error.
pub fn add(ws: &Path, what: &str) -> Result<(PathBuf, String, String), String> {
    // Git for Windows mishandles `\\?\` paths from canonicalize (review fix).
    let ws = &crate::checkpoint::plain_path(ws);
    git(ws, &["rev-parse", "--verify", "HEAD"])
        .map_err(|_| format!("{what} needs a git repository with at least one commit"))?;
    let id = crate::Session::new("", "", ws).id;
    let branch = format!("oxgraft/{id}");
    let path = path(ws, &id);
    ignore_state_dir(ws)?;
    git(ws, &["worktree", "add", "-q", "-b", &branch, &path.to_string_lossy(), "HEAD"])
        .map_err(|e| format!("git worktree add failed: {e}"))?;
    Ok((path, branch, id))
}

/// Commit everything in the worktree at `path` except `.oxgraft/` (Oxgraft's own
/// sessions and outputs). Ok(false) = nothing to commit. Uses the user's git
/// identity, falling back to a neutral one; repo hooks never run.
pub fn commit_all(path: &Path, title: &str) -> Result<bool, String> {
    git(path, &["add", "-A", "--", ".", NOT_OXGRAFT])?;
    let staged = crate::git::run(
        path,
        &["diff", "--no-ext-diff", "--no-textconv", "--cached", "--quiet", crate::git::NO_SUBMODULES],
        None,
    )?;
    if staged.status.success() {
        return Ok(false);
    }
    let message = format!("oxgraft: {}", if title.trim().is_empty() { "changes" } else { title.trim() });
    if git(path, &["commit", "-q", "--no-verify", "-m", &message]).is_err() {
        // No identity configured: commit as a neutral author rather than fail.
        git(
            path,
            &[
                "-c",
                "user.name=oxgraft",
                "-c",
                "user.email=oxgraft@localhost",
                "commit",
                "-q",
                "--no-verify",
                "-m",
                &message,
            ],
        )?;
    }
    Ok(true)
}

/// Remove a worktree and its branch, ignoring what is already gone.
fn remove(ws: &Path, path: &Path, branch: &str) {
    let _ = git(ws, &["worktree", "remove", "--force", &path.to_string_lossy()]);
    if path.exists() {
        let _ = std::fs::remove_dir_all(path);
        let _ = git(ws, &["worktree", "prune"]);
    }
    let _ = git(ws, &["branch", "-D", branch]);
}

/// Copy the workspace's uncommitted changes into the new worktree `wt`: tracked
/// changes (staged or not) as a binary patch against HEAD, untracked files that
/// aren't ignored as copies. Symlinks and oversized sets are refused. The
/// patch's paths are relative to the repository root, so it applies at the
/// worktree's root; untracked files are listed relative to `ws` and copied to
/// the workspace's place in the worktree (`prefix`), so a workspace that is a
/// subdirectory of its repository finds them where they belong (SPEC-0003
/// AC173).
fn copy_uncommitted(ws: &Path, wt: &Path, prefix: &str) -> Result<(), String> {
    let patch = git_bytes(ws, &[&["diff"][..], &PATCH_DIFF[..], &[crate::git::NO_SUBMODULES, "HEAD"][..]].concat())?;
    if !patch.is_empty() {
        git_stdin(wt, &[&["apply"][..], &PATCH_APPLY[..], &["-"][..]].concat(), &patch)
            .map_err(|e| format!("could not copy the workspace's uncommitted changes: {e}"))?;
    }
    let listing = git_bytes(ws, &["ls-files", "--others", "--exclude-standard", "-z"])?;
    let files: Vec<&[u8]> = listing.split(|b| *b == 0).filter(|f| !f.is_empty()).collect();
    if files.len() > MAX_UNTRACKED_FILES {
        return Err(format!(
            "the workspace has {} untracked files (more than {MAX_UNTRACKED_FILES}); commit, ignore or remove some first",
            files.len()
        ));
    }
    let mut total = 0;
    for rel in files {
        let rel = String::from_utf8_lossy(rel).into_owned();
        let from = ws.join(&rel);
        let meta = std::fs::symlink_metadata(&from).map_err(|e| format!("{rel}: {e}"))?;
        if !meta.is_file() {
            return Err(format!(
                "untracked `{rel}` is not a regular file (a symlink?), so it can't be copied safely; commit or remove it first"
            ));
        }
        total += meta.len();
        if total > MAX_UNTRACKED_BYTES {
            return Err("the workspace's untracked files are over 64 MiB; commit, ignore or remove some first".into());
        }
        let to = workspace_in(wt, prefix).join(&rel);
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{rel}: {e}"))?;
        }
        std::fs::copy(&from, &to).map_err(|e| format!("{rel}: {e}"))?;
    }
    Ok(())
}

/// Why writing subagents can't run with `sandbox` in workspace `ws`, if they
/// can't (review fix C2 of iterations 282-296, SPEC-0003 AC72). The file tools
/// are confined to the worktree by path, but a shell is confined only by an OS
/// sandbox: without one, `cd ..`, an absolute path or `git config` reach the
/// user's checkout. So a writer needs shell commands to run in an OS sandbox
/// whose writable root is the worktree, with no extra writable path that holds
/// or lies inside the workspace (fail closed).
pub fn sandbox_refusal(sandbox: &dyn oxgraft_seams::Sandbox, ws: &Path) -> Option<String> {
    let probe = oxgraft_seams::Command { program: "shell".into(), args: vec![String::new()] };
    let oxgraft_seams::Confinement::Restricted { writable, .. } = sandbox.confinement(&probe) else {
        return Some(format!(
            "writing subagents need shell commands to run in an OS sandbox, so their commands can't reach the \
             workspace outside their worktree, and the `{}` sandbox runs them unconfined. Use a profile with an \
             OS sandbox (e.g. `--profile sandboxed`; Linux needs bubblewrap, macOS has Seatbelt; Windows has none)",
            sandbox.info().id
        ));
    };
    let plain = crate::checkpoint::plain_path(ws);
    let ws = plain.canonicalize().unwrap_or(plain);
    for w in &writable {
        let w = Path::new(w).canonicalize().unwrap_or_else(|_| PathBuf::from(w));
        if ws.starts_with(&w) || w.starts_with(&ws) {
            return Some(format!(
                "writing subagents need the workspace to be read-only for their commands, and the sandbox makes {} \
                 writable",
                w.display()
            ));
        }
    }
    None
}

/// A worktree for a writing subagent (GRAFT-0176): HEAD plus the workspace's
/// uncommitted changes, committed as its base. Fails closed: not a git
/// repository, no commit yet, or changes that can't be copied faithfully.
pub fn create_for_subagent(ws: &Path, label: &str) -> Result<(PathBuf, Record), String> {
    let ws = &crate::checkpoint::plain_path(ws);
    let (path, branch, id) = add(ws, "a writing subagent (`isolation: \"worktree\"`)")?;
    let made = (|| {
        let prefix = prefix(ws)?;
        copy_uncommitted(ws, &path, &prefix)?;
        // The subagent works in the workspace's place in the worktree; its
        // sessions and outputs (`.oxgraft/` there) stay out of its commits.
        let inner = workspace_in(&path, &prefix);
        std::fs::create_dir_all(&inner).map_err(|e| e.to_string())?;
        ignore_state_dir(&inner)?;
        commit_all(&path, "uncommitted changes from the workspace")?;
        let base = git(&path, &["rev-parse", "HEAD"])?;
        let created = crate::prompt::civil_date(
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs(),
        );
        let record = Record { id: id.clone(), branch: branch.clone(), base, label: label.to_string(), created };
        let json = serde_json::to_string_pretty(&record).map_err(|e| e.to_string())?;
        std::fs::write(record_path(ws, &id), json).map_err(|e| e.to_string())?;
        Ok(record)
    })();
    match made {
        Ok(record) => Ok((path, record)),
        Err(e) => {
            remove(ws, &path, &branch);
            Err(e)
        }
    }
}

/// Refuse to touch a worktree whose `.git` pointer no longer leads to its own
/// branch: a command run in it could have redirected git elsewhere (the
/// pointer is a protected path for the file tools, not for every shell).
fn intact(path: &Path, record: &Record) -> Result<(), String> {
    match git(path, &["symbolic-ref", "-q", "HEAD"]) {
        Ok(head) if head == format!("refs/heads/{}", record.branch) => Ok(()),
        _ => Err(format!(
            "worktree `{}` is no longer on its branch {} (was its .git file changed?); left as it is",
            record.id, record.branch
        )),
    }
}

/// The subagent's work in a worktree: `base..HEAD` after committing what is
/// left uncommitted, as `--numstat`: the files inside the workspace (at
/// `prefix` in the repository) relative to it, and every path changed outside
/// it relative to the repository root (both paths of a rename count).
fn changes_of(path: &Path, record: &Record, prefix: &str) -> Result<(Vec<FileChange>, Vec<String>), String> {
    let stat = git(
        path,
        &["diff", "--numstat", "--no-ext-diff", "--no-textconv", "-z", crate::git::NO_SUBMODULES, &record.base, "HEAD"],
    )?;
    let mut files = Vec::new();
    let mut parts = stat.split('\0').filter(|p| !p.is_empty());
    while let Some(entry) = parts.next() {
        let mut cols = entry.splitn(3, '\t');
        let (added, removed, name) = (cols.next(), cols.next(), cols.next().unwrap_or(""));
        // A rename has an empty name here, then the old and new paths.
        let name = if name.is_empty() {
            let _old = parts.next();
            parts.next().unwrap_or("").to_string()
        } else {
            name.to_string()
        };
        let Some(inside) = name.strip_prefix(prefix) else { continue };
        files.push(FileChange {
            path: inside.to_string(),
            added: added.and_then(|a| a.parse().ok()),
            removed: removed.and_then(|r| r.parse().ok()),
        });
    }
    let names =
        git(path, &["diff", "--name-only", "--no-renames", "-z", crate::git::NO_SUBMODULES, &record.base, "HEAD"])?;
    let outside = names.split('\0').filter(|p| !p.is_empty() && !p.starts_with(prefix)).map(str::to_string).collect();
    Ok((files, outside))
}

/// After a writing subagent: commit its work in the worktree and summarise it.
/// A worktree with no changes is removed (`Ok(None)`); one with changes is kept
/// until [`apply`] or [`discard`].
pub fn finish(ws: &Path, path: &Path, record: &Record) -> Result<Option<Changes>, String> {
    let ws = &crate::checkpoint::plain_path(ws);
    let title = if record.label.is_empty() { "subagent changes".to_string() } else { record.label.clone() };
    intact(path, record)?;
    commit_all(path, &title)?;
    let (files, outside) = changes_of(path, record, &prefix(ws)?)?;
    if files.is_empty() && outside.is_empty() {
        remove(ws, path, &record.branch);
        let _ = std::fs::remove_file(record_path(ws, &record.id));
        return Ok(None);
    }
    Ok(Some(Changes { record: record.clone(), path: path.to_path_buf(), files, outside }))
}

/// Ids are what [`crate::Session::new`] makes: digits, dashes and hex.
fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// The record of the writing-subagent worktree `id`.
pub fn load(ws: &Path, id: &str) -> Result<Record, String> {
    if !valid_id(id) {
        return Err(format!("no subagent worktree `{id}`"));
    }
    let text = std::fs::read_to_string(record_path(ws, id)).map_err(|_| format!("no subagent worktree `{id}`"))?;
    let record: Record = serde_json::from_str(&text).map_err(|e| format!("{id}: {e}"))?;
    if record.id != id || !record.branch.starts_with("oxgraft/") {
        return Err(format!("{id}: the worktree record does not match"));
    }
    Ok(record)
}

/// Writing-subagent worktrees kept in `ws`, oldest first, with their changes
/// (anything the user changed in them since is committed first).
pub fn list(ws: &Path) -> Vec<Result<Changes, (String, String)>> {
    let ws = &crate::checkpoint::plain_path(ws);
    let mut ids: Vec<String> = std::fs::read_dir(root(ws))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.strip_suffix(".json").map(str::to_string))
        .collect();
    ids.sort();
    ids.into_iter()
        .map(|id| {
            let record = load(ws, &id).map_err(|e| (id.clone(), e))?;
            let path = path(ws, &id);
            if !path.is_dir() {
                return Err((id, "its worktree directory is missing; `discard` it".into()));
            }
            intact(&path, &record).and_then(|_| commit_all(&path, "changes")).map_err(|e| (id.clone(), e))?;
            let (files, outside) =
                prefix(ws).and_then(|p| changes_of(&path, &record, &p)).map_err(|e| (id.clone(), e))?;
            Ok(Changes { record, path, files, outside })
        })
        .collect()
}

/// Apply the subagent's work in worktree `id` to the workspace (`git apply` of
/// `base..HEAD`, checked first, so nothing is half-applied), then remove the
/// worktree. If it doesn't apply cleanly the workspace and the worktree are
/// left as they were. Returns the changes applied (paths relative to the
/// workspace). A worktree that changed anything outside the workspace (one
/// that is a subdirectory of its repository) is refused and kept: `git apply`
/// would silently skip those paths (SPEC-0003 AC172).
pub fn apply(ws: &Path, id: &str) -> Result<Changes, String> {
    let ws = &crate::checkpoint::plain_path(ws);
    let record = load(ws, id)?;
    let path = path(ws, id);
    if !path.is_dir() {
        return Err(format!("worktree `{id}` is missing; `oxgraft worktree discard {id}` removes its record"));
    }
    intact(&path, &record)?;
    commit_all(&path, "changes")?;
    let (files, outside) = changes_of(&path, &record, &prefix(ws)?)?;
    if !outside.is_empty() {
        return Err(format!(
            "worktree `{id}` changed {} path(s) outside the workspace (relative to the repository root: {}), \
             so nothing was applied. It is kept at {} on branch {}: merge it from the repository root with git, \
             or `oxgraft worktree discard {id}`",
            outside.len(),
            outside.join(", "),
            path.display(),
            record.branch
        ));
    }
    let patch = git_bytes(
        &path,
        &[&["diff"][..], &PATCH_DIFF[..], &[crate::git::NO_SUBMODULES, record.base.as_str(), "HEAD"][..]].concat(),
    )?;
    if !patch.is_empty() {
        git_stdin(ws, &[&["apply", "--check"][..], &PATCH_APPLY[..], &["-"][..]].concat(), &patch).map_err(|e| {
            format!("the changes in worktree `{id}` don't apply cleanly to the workspace (nothing was changed): {e}")
        })?;
        git_stdin(ws, &[&["apply"][..], &PATCH_APPLY[..], &["-"][..]].concat(), &patch)
            .map_err(|e| format!("git apply failed: {e}"))?;
    }
    let changes = Changes { record: record.clone(), path: path.clone(), files, outside };
    remove(ws, &path, &record.branch);
    let _ = std::fs::remove_file(record_path(ws, id));
    Ok(changes)
}

/// Remove the subagent worktree `id`, its branch and its record, unapplied.
pub fn discard(ws: &Path, id: &str) -> Result<(), String> {
    let ws = &crate::checkpoint::plain_path(ws);
    let record = load(ws, id)?;
    remove(ws, &path(ws, id), &record.branch);
    std::fs::remove_file(record_path(ws, id)).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Plain git for test fixtures.
    fn sh(dir: &Path, args: &[&str]) {
        let ok = std::process::Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(ok.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&ok.stderr));
    }

    fn repo(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("oxgraft-wt-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let dir = dir.canonicalize().unwrap();
        sh(&dir, &["init", "-q"]);
        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
        sh(&dir, &["add", "a.txt"]);
        sh(&dir, &["commit", "-q", "-m", "init"]);
        dir
    }

    // GRAFT-0176 (SPEC-0003 AC61): the worktree starts from HEAD plus the
    // workspace's uncommitted changes, and its base excludes them from the diff.
    #[test]
    fn subagent_worktrees_carry_uncommitted_changes_and_diff_from_them() {
        let ws = repo("carry");
        std::fs::write(ws.join("a.txt"), "one\ntwo\n").unwrap();
        std::fs::write(ws.join("new.txt"), "fresh\n").unwrap();
        let (path, record) = create_for_subagent(&ws, "carry").unwrap();
        assert_eq!(std::fs::read_to_string(path.join("a.txt")).unwrap(), "one\ntwo\n");
        assert_eq!(std::fs::read_to_string(path.join("new.txt")).unwrap(), "fresh\n");
        assert!(ws.join(".oxgraft/.gitignore").exists(), "the worktree stays out of the user's status");
        // No work yet: the worktree is removed.
        assert_eq!(finish(&ws, &path, &record).unwrap(), None);
        assert!(!path.exists() && load(&ws, &record.id).is_err());

        let (path, record) = create_for_subagent(&ws, "work").unwrap();
        std::fs::write(path.join("a.txt"), "one\ntwo\nthree\n").unwrap();
        std::fs::create_dir_all(path.join(".oxgraft/sessions")).unwrap();
        std::fs::write(path.join(".oxgraft/sessions/x.json"), "{}").unwrap();
        let changes = finish(&ws, &path, &record).unwrap().expect("changes kept");
        assert_eq!(changes.files, vec![FileChange { path: "a.txt".into(), added: Some(1), removed: Some(0) }]);
        assert!(changes.summary().starts_with("1 file(s) changed, +1 -0"));
        assert_eq!(std::fs::read_to_string(ws.join("a.txt")).unwrap(), "one\ntwo\n", "nothing merged back");
        assert_eq!(list(&ws).len(), 1);

        let applied = apply(&ws, &record.id).unwrap();
        assert_eq!(applied.files.len(), 1);
        assert_eq!(std::fs::read_to_string(ws.join("a.txt")).unwrap(), "one\ntwo\nthree\n");
        assert!(!path.exists() && list(&ws).is_empty(), "applied worktrees are removed");
        let _ = std::fs::remove_dir_all(&ws);
    }

    // GRAFT-0176 (SPEC-0003 AC63): a patch that no longer applies changes
    // nothing and keeps the worktree; discard removes it and its branch.
    #[test]
    fn conflicting_apply_changes_nothing_and_discard_cleans_up() {
        let ws = repo("conflict");
        let (path, record) = create_for_subagent(&ws, "c").unwrap();
        std::fs::write(path.join("a.txt"), "sub\n").unwrap();
        finish(&ws, &path, &record).unwrap().unwrap();
        std::fs::write(ws.join("a.txt"), "user\n").unwrap();
        let err = apply(&ws, &record.id).unwrap_err();
        assert!(err.contains("don't apply cleanly"), "{err}");
        assert_eq!(std::fs::read_to_string(ws.join("a.txt")).unwrap(), "user\n");
        assert!(path.exists());
        discard(&ws, &record.id).unwrap();
        assert!(!path.exists());
        assert!(git(&ws, &["rev-parse", "--verify", &record.branch]).is_err(), "branch deleted");
        assert!(load(&ws, "../x").is_err() && discard(&ws, "nope").is_err());
        let _ = std::fs::remove_dir_all(&ws);
    }

    // GRAFT-0176 (SPEC-0003 AC61): fail closed when the workspace isn't a git
    // repository or holds an untracked symlink.
    #[test]
    fn refuses_what_it_cannot_copy_faithfully() {
        let dir = std::env::temp_dir().join(format!("oxgraft-wt-nogit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let err = create_for_subagent(&dir, "x").unwrap_err();
        assert!(err.contains("needs a git repository"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
        #[cfg(unix)]
        {
            let ws = repo("symlink");
            std::os::unix::fs::symlink("/etc/passwd", ws.join("link")).unwrap();
            let err = create_for_subagent(&ws, "x").unwrap_err();
            assert!(err.contains("not a regular file"), "{err}");
            assert!(list(&ws).is_empty() && !root(&ws).read_dir().unwrap().any(|_| true), "nothing left behind");
            let _ = std::fs::remove_dir_all(&ws);
        }
    }

    /// A repository whose workspace is its subdirectory `pkg` (holding `a.txt`).
    fn repo_with_subdir(name: &str) -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("oxgraft-wt-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("pkg")).unwrap();
        let dir = dir.canonicalize().unwrap();
        sh(&dir, &["init", "-q"]);
        std::fs::write(dir.join("pkg/a.txt"), "one\n").unwrap();
        sh(&dir, &["add", "."]);
        sh(&dir, &["commit", "-q", "-m", "init"]);
        (dir.clone(), dir.join("pkg"))
    }

    // SPEC-0003 AC172 (review fix, iteration 553): from a repository
    // subdirectory, a worktree that changed paths outside the workspace is
    // refused, not reported as applied; the worktree and branch are kept.
    #[test]
    fn apply_refuses_changes_outside_a_subdirectory_workspace_and_keeps_them() {
        let (root, ws) = repo_with_subdir("escape");
        assert_eq!(prefix(&ws).unwrap(), "pkg/");
        let (path, record) = create_for_subagent(&ws, "x").unwrap();
        assert!(workspace_in(&path, "pkg/").join("a.txt").is_file(), "the workspace's place in the worktree");
        std::fs::write(path.join("outside.txt"), "planted\n").unwrap();
        std::fs::write(path.join("pkg/a.txt"), "one\ntwo\n").unwrap();
        let changes = finish(&ws, &path, &record).unwrap().expect("kept");
        assert_eq!(changes.files, vec![FileChange { path: "a.txt".into(), added: Some(1), removed: Some(0) }]);
        assert_eq!(changes.outside, ["outside.txt"]);
        assert!(changes.summary().contains("outside the workspace"), "{}", changes.summary());
        let err = apply(&ws, &record.id).unwrap_err();
        assert!(err.contains("outside.txt") && err.contains("nothing was applied") && err.contains(&record.branch));
        assert!(!root.join("outside.txt").exists());
        assert_eq!(std::fs::read_to_string(ws.join("a.txt")).unwrap(), "one\n", "all or nothing");
        assert!(path.join("outside.txt").exists() && load(&ws, &record.id).is_ok(), "the worktree is kept");
        assert!(git(&ws, &["rev-parse", "--verify", &record.branch]).is_ok(), "the branch is kept");
        assert_eq!(list(&ws)[0].as_ref().unwrap().outside, ["outside.txt"]);
        discard(&ws, &record.id).unwrap();

        // Changes inside the workspace apply, reported relative to it.
        let (path, record) = create_for_subagent(&ws, "y").unwrap();
        std::fs::write(path.join("pkg/b.txt"), "bee\n").unwrap();
        finish(&ws, &path, &record).unwrap().expect("kept");
        let applied = apply(&ws, &record.id).unwrap();
        assert_eq!(applied.files, vec![FileChange { path: "b.txt".into(), added: Some(1), removed: Some(0) }]);
        assert!(applied.outside.is_empty());
        assert_eq!(std::fs::read_to_string(ws.join("b.txt")).unwrap(), "bee\n");
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    // SPEC-0003 AC173 (review fix, iteration 554): from a repository
    // subdirectory, untracked files are copied to the workspace's place in the
    // worktree, not its root.
    #[test]
    fn untracked_files_of_a_subdirectory_workspace_land_in_its_place() {
        let (root, ws) = repo_with_subdir("subdir");
        std::fs::create_dir_all(ws.join("d")).unwrap();
        std::fs::write(ws.join("new.txt"), "fresh\n").unwrap();
        std::fs::write(ws.join("d/deep.txt"), "deep\n").unwrap();
        let (path, record) = create_for_subagent(&ws, "x").unwrap();
        assert!(!path.join("new.txt").exists(), "not at the worktree's root");
        assert_eq!(std::fs::read_to_string(path.join("pkg/new.txt")).unwrap(), "fresh\n");
        assert_eq!(std::fs::read_to_string(path.join("pkg/d/deep.txt")).unwrap(), "deep\n");
        // They are part of the base, and the subagent's own `.oxgraft/` is not its work.
        std::fs::create_dir_all(path.join("pkg/.oxgraft/sessions")).unwrap();
        std::fs::write(path.join("pkg/.oxgraft/sessions/s.json"), "{}").unwrap();
        assert_eq!(finish(&ws, &path, &record).unwrap(), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    // SPEC-0003 AC175 (review fix, iteration 703): the user's diff config
    // (`diff.noprefix`, other prefixes, `diff.relative`, `color.ui=always`,
    // `apply.whitespace=fix`) can't move a subagent's change into another
    // file, nor a subdirectory workspace's uncommitted edit, nor alter it.
    #[test]
    fn patches_ignore_the_users_diff_config() {
        let configs: [&[(&str, &str)]; 6] = [
            &[("diff.noprefix", "true")],
            &[("diff.mnemonicPrefix", "true")],
            &[("diff.srcPrefix", "x/y/"), ("diff.dstPrefix", "z/w/")],
            &[("color.ui", "always"), ("color.diff", "always")],
            &[("diff.relative", "true"), ("apply.whitespace", "fix")],
            // SPEC-0003 AC176 (review fix): no context lines would let a hunk
            // apply anywhere, and `git apply` refuses one without context.
            &[("diff.context", "0")],
        ];
        for (n, config) in configs.iter().enumerate() {
            let (root, ws) = repo_with_subdir(&format!("cfg{n}"));
            std::fs::write(root.join("a.txt"), "one\n").unwrap();
            std::fs::create_dir_all(ws.join("src")).unwrap();
            std::fs::write(ws.join("src/a.txt"), "one\n").unwrap();
            sh(&root, &["add", "."]);
            sh(&root, &["commit", "-q", "-m", "more"]);
            for (key, value) in config.iter() {
                sh(&root, &["config", key, value]);
            }
            // An uncommitted edit in the subdirectory workspace (trailing
            // whitespace too) reaches the same file in the worktree, unchanged.
            std::fs::write(ws.join("a.txt"), "one\nuser edit  \n").unwrap();
            let (path, record) = create_for_subagent(&ws, "x").unwrap();
            assert_eq!(std::fs::read_to_string(path.join("pkg/a.txt")).unwrap(), "one\nuser edit  \n", "{config:?}");
            assert_eq!(std::fs::read_to_string(path.join("a.txt")).unwrap(), "one\n", "{config:?}");
            // The subagent's change applies to the file it changed.
            std::fs::write(path.join("pkg/src/a.txt"), "one\ntwo  \n").unwrap();
            finish(&ws, &path, &record).unwrap().expect("kept");
            let applied = apply(&ws, &record.id).unwrap_or_else(|e| panic!("{config:?}: {e}"));
            assert_eq!(applied.files.len(), 1, "{config:?}: {:?}", applied.files);
            assert_eq!(applied.files[0].path, "src/a.txt", "{config:?}");
            assert_eq!(std::fs::read_to_string(ws.join("src/a.txt")).unwrap(), "one\ntwo  \n", "{config:?}");
            assert_eq!(std::fs::read_to_string(ws.join("a.txt")).unwrap(), "one\nuser edit  \n", "{config:?}");
            assert_eq!(std::fs::read_to_string(root.join("a.txt")).unwrap(), "one\n", "{config:?}");
            let _ = std::fs::remove_dir_all(&root);
        }
    }

    /// A sandbox with a fixed confinement, for [`sandbox_refusal`].
    struct Fixed(oxgraft_seams::StrategyInfo, oxgraft_seams::Confinement);

    impl oxgraft_seams::Strategy for Fixed {
        fn info(&self) -> &oxgraft_seams::StrategyInfo {
            &self.0
        }
    }

    impl oxgraft_seams::Sandbox for Fixed {
        fn confinement(&self, _: &oxgraft_seams::Command) -> oxgraft_seams::Confinement {
            self.1.clone()
        }
    }

    // SPEC-0003 AC62 (sandbox root), AC72 (review fix C2 of iterations 282-296): writing subagents
    // need an OS sandbox whose only writable place in the workspace is the
    // worktree (the sandbox root): no sandbox, or an extra writable path that
    // holds or lies inside the workspace, refuses them.
    #[test]
    fn writers_need_a_sandbox_rooted_in_their_worktree() {
        use oxgraft_seams::{Confinement, Provenance, Seam, StrategyInfo};
        let ws = std::env::temp_dir().join(format!("oxgraft-wt-sbx-{}", std::process::id()));
        std::fs::create_dir_all(ws.join("sub")).unwrap();
        let info = |id| StrategyInfo { id, seam: Seam::Sandbox, summary: "", provenance: Provenance::original("test") };
        let restricted =
            |writable: Vec<String>| Confinement::Restricted { writable, network: true, allowed_hosts: Vec::new() };
        let none = Fixed(info("none"), Confinement::None);
        let why = sandbox_refusal(&none, &ws).expect("refused");
        assert!(why.contains("OS sandbox") && why.contains("`none`"), "{why}");
        let plain = Fixed(info("workspace_write"), restricted(Vec::new()));
        assert_eq!(sandbox_refusal(&plain, &ws), None);
        let elsewhere =
            Fixed(info("w"), restricted(vec![std::env::temp_dir().join("oxgraft-elsewhere").display().to_string()]));
        assert_eq!(sandbox_refusal(&elsewhere, &ws), None);
        for w in [ws.parent().unwrap().to_path_buf(), ws.clone(), ws.join("sub")] {
            let s = Fixed(info("w"), restricted(vec![w.display().to_string()]));
            let why = sandbox_refusal(&s, &ws).unwrap_or_else(|| panic!("{} must refuse", w.display()));
            assert!(why.contains("writable"), "{why}");
        }
        let _ = std::fs::remove_dir_all(&ws);
    }
}

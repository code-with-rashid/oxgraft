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
use std::process::{Command, Stdio};

/// Directories never snapshotted, in addition to the workspace's `.gitignore`.
const EXCLUDES: &[&str] =
    &[".oxgraft/", "node_modules/", "target/", ".venv/", "venv/", "__pycache__/", "dist/", "build/", ".next/"];

/// `$GIT_DIR/info/attributes` of the checkpoint repo: no conversion of any kind.
/// `diff` is left alone so `git diff` still shows text files as text.
const RAW_ATTRIBUTES: &str = "* -text -eol -ident -filter -working-tree-encoding\n";

#[derive(Debug, Clone)]
pub struct Checkpoints {
    git_dir: PathBuf,
    workspace: PathBuf,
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
        let cp = Self { git_dir: plain_path(&canonical_prefix(git_dir)), workspace };
        if cp.git_dir.starts_with(&cp.workspace) {
            return Err("the checkpoint repository must be outside the workspace".into());
        }
        if !cp.git_dir.join("HEAD").is_file() {
            std::fs::create_dir_all(&cp.git_dir).map_err(|e| format!("cannot create checkpoint repo: {e}"))?;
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
            std::fs::write(info.join("exclude"), EXCLUDES.join("\n") + "\n").map_err(|e| e.to_string())?;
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

    /// Run git with `input` (if any) on its stdin.
    fn git_with_input(&self, args: &[&str], input: Option<&[u8]>) -> Result<String, String> {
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
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd.spawn().map_err(|e| format!("git is not available: {e}"))?;
        // Written from a thread so a large input can't deadlock against git's output.
        let writer = match (input, child.stdin.take()) {
            (Some(bytes), Some(mut stdin)) => {
                let bytes = bytes.to_vec();
                Some(std::thread::spawn(move || {
                    use std::io::Write as _;
                    let _ = stdin.write_all(&bytes);
                }))
            }
            _ => None,
        };
        let out = child.wait_with_output().map_err(|e| format!("git is not available: {e}"))?;
        if let Some(w) = writer {
            let _ = w.join();
        }
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
        } else {
            Err(format!("git {} failed: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim()))
        }
    }

    /// Record the current state of the workspace. Returns the commit id; if nothing
    /// changed since the last checkpoint, returns that checkpoint's id.
    pub fn snapshot(&self, message: &str) -> Result<String, String> {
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
        let has_head = self.git(&["rev-parse", "-q", "--verify", "HEAD"]).is_ok();
        let unchanged =
            has_head && self.git(&["diff", "--no-ext-diff", "--no-textconv", "--cached", "--quiet"]).is_ok();
        if !unchanged {
            self.git(&["commit", "-q", "--no-verify", "--allow-empty", "-m", message])?;
        }
        self.git(&["rev-parse", "HEAD"])
    }

    /// Put the workspace back to `commit`. Takes a safety checkpoint first, so the
    /// restore itself can be undone; returns that checkpoint's id. Files the
    /// checkpoints never saw (ignored ones) are left alone.
    pub fn restore(&self, commit: &str) -> Result<String, String> {
        self.git(&["rev-parse", "-q", "--verify", &format!("{commit}^{{commit}}")])
            .map_err(|_| format!("no checkpoint `{commit}`"))?;
        // A checkpoint taken before nested repos were captured by content holds
        // only their commit ids, which `reset` can't put back: refuse rather than
        // report a restore that left them as they are (SPEC-0004 AC47).
        let tree = self.git(&["ls-tree", "-r", "-z", "--full-tree", commit])?;
        let gitlinks: Vec<&str> = tree
            .split('\0')
            .filter(|e| e.starts_with("160000 "))
            .filter_map(|e| e.split_once('\t').map(|x| x.1))
            .collect();
        if !gitlinks.is_empty() {
            return Err(format!(
                "checkpoint `{commit}` holds nested git repositories only as commit ids ({}); \
                 their files can't be restored, so nothing was restored",
                gitlinks.join(", ")
            ));
        }
        let safety = self.snapshot("before restore")?;
        self.git(&["reset", "-q", "--hard", commit])?;
        Ok(safety)
    }

    /// Paths changed between two checkpoints, relative to the workspace.
    pub fn changed_files(&self, from: &str, to: &str) -> Result<Vec<String>, String> {
        let out = self.git(&["diff", "--no-ext-diff", "--no-textconv", "--name-only", "-z", from, to])?;
        Ok(out.split('\0').filter(|s| !s.is_empty()).map(str::to_string).collect())
    }

    /// The patch between two checkpoints (GRAFT-0088).
    pub fn diff_patch(&self, from: &str, to: &str) -> Result<String, String> {
        self.git(&["diff", "--no-ext-diff", "--no-textconv", "--no-color", from, to])
    }

    /// `git diff --stat` between two checkpoints.
    pub fn diff_stat(&self, from: &str, to: &str) -> Result<String, String> {
        self.git(&["diff", "--no-ext-diff", "--no-textconv", "--stat", from, to])
    }

    /// Directories below the workspace root that hold their own `.git` (a
    /// directory or a gitdir file) and aren't ignored, relative with `/`. The
    /// walk skips ignored directories (as git lists them), the default
    /// excludes, `.git` itself and symlinks.
    fn nested_repos(&self) -> Result<Vec<String>, String> {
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

    /// Put the files of the nested repository `repo` into the index by content,
    /// as ordinary files: every regular file below it except `.git` entries and
    /// what the workspace's or its own ignore rules exclude. Index entries
    /// under it that are gone (or an old gitlink for it) are dropped.
    fn add_by_content(&self, repo: &str) -> Result<(), String> {
        let excluded: Vec<&str> = EXCLUDES.iter().map(|e| e.trim_end_matches('/')).collect();
        let mut files: Vec<(String, bool)> = Vec::new();
        let mut stack = vec![(self.workspace.join(repo), repo.to_string())];
        while let Some((dir, rel)) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else { continue };
            for entry in entries.flatten() {
                let Ok(meta) = std::fs::symlink_metadata(entry.path()) else { continue };
                // Names git can't take through --stdin-paths (newlines) or that
                // aren't UTF-8 are left out; so are links and special files.
                let Some(name) = entry.file_name().to_str().map(str::to_string) else { continue };
                if name == ".git" || name.contains('\n') {
                    continue;
                }
                let child = format!("{rel}/{name}");
                if meta.is_dir() {
                    if !excluded.contains(&name.as_str()) {
                        stack.push((entry.path(), child));
                    }
                } else if meta.is_file() {
                    files.push((child, executable(&meta)));
                }
            }
        }
        if !files.is_empty() {
            let list: Vec<u8> = files.iter().flat_map(|(p, _)| p.bytes().chain([0])).collect();
            // `check-ignore` exits 1 when nothing is ignored.
            let ignored =
                self.git_with_input(&["check-ignore", "--no-index", "-z", "--stdin"], Some(&list)).unwrap_or_default();
            let ignored: std::collections::HashSet<&str> = ignored.split('\0').collect();
            files.retain(|(p, _)| !ignored.contains(p.as_str()));
        }
        let mut info = Vec::new();
        let literal = format!(":(literal){repo}");
        let indexed = self.git(&["ls-files", "-z", "--", &literal])?;
        let keep: std::collections::HashSet<&str> = files.iter().map(|(p, _)| p.as_str()).collect();
        for gone in indexed.split('\0').filter(|p| !p.is_empty() && !keep.contains(p)) {
            info.extend_from_slice(format!("0 {}\t{gone}\0", "0".repeat(40)).as_bytes());
        }
        if !files.is_empty() {
            let paths: Vec<u8> = files.iter().flat_map(|(p, _)| p.bytes().chain(*b"\n")).collect();
            let hashes = self.git_with_input(&["hash-object", "-w", "--no-filters", "--stdin-paths"], Some(&paths))?;
            let hashes: Vec<&str> = hashes.lines().collect();
            if hashes.len() != files.len() {
                return Err(format!("git hash-object returned {} ids for {} files", hashes.len(), files.len()));
            }
            for ((path, exec), hash) in files.iter().zip(hashes) {
                let mode = if *exec { "100755" } else { "100644" };
                info.extend_from_slice(format!("{mode} {hash}\t{path}\0").as_bytes());
            }
        }
        if !info.is_empty() {
            self.git_with_input(&["update-index", "-z", "--index-info"], Some(&info))?;
        }
        Ok(())
    }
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

        let safety = cp.restore(&base).unwrap();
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

    // SPEC-0004 AC47: a checkpoint that holds a nested repo only as a commit id
    // (taken before the fix) is not restored, and says why.
    #[test]
    fn checkpoints_with_gitlinks_refuse_to_restore() {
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
        let err = cp.restore(&old).unwrap_err();
        let _ = std::fs::remove_dir_all(&ws);
        let _ = std::fs::remove_dir_all(&git_dir);
        assert!(err.contains("sub") && err.contains("nothing was restored"), "{err}");
    }

    #[test]
    fn verbatim_windows_paths_are_simplified() {
        assert_eq!(plain_path(Path::new(r"\\?\C:\x\y")), PathBuf::from(r"C:\x\y"));
        assert_eq!(plain_path(Path::new(r"\\?\UNC\srv\x")), PathBuf::from(r"\\?\UNC\srv\x"));
        assert_eq!(plain_path(Path::new("/tmp/x")), PathBuf::from("/tmp/x"));
    }
}

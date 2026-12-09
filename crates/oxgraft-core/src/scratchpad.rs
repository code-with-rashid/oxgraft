//! A per-session scratchpad directory outside the workspace (GRAFT-0205,
//! after Command Code's session scratchpad; clean room, from its docs only).
//!
//! With the `scratchpad` trial on, each session gets
//! `<data dir>/scratchpad/<session id>-<workspace hash>`, a private (`0700`)
//! directory for throwaway scripts, notes and intermediate output that should
//! not land in the project. The system prompt names it once (the path is
//! fixed for the session, so the prompt stays cache-stable); writing
//! subagents of the session get the same path; after a compaction the
//! history's new first message lists what it holds (names and sizes, capped).
//! The directory is created lazily, by the first tool call that names it.
//!
//! Fail closed, where the donor fails open: the scratchpad is offered only
//! when it lies outside the workspace (and the workspace outside it), its
//! path goes through no protected name, and its root is not under a path
//! the OS sandbox already lets commands write (review fix C1). Under an OS
//! sandbox it joins the writable paths of each call through the same wrapper
//! as a sandbox expansion (GRAFT-0178), which adds it to any confined
//! sandbox and leaves an unconfined one unconfined. Otherwise the session
//! runs without it and a warning says why; shell commands are never run
//! unconfined for it.
//!
//! Cleanup: removed with its session (`oxgraft sessions prune`) when its
//! [`MARKER`] names the workspace, and any scratchpad untouched for
//! [`MAX_AGE`] is swept when a session starts one.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use oxgraft_seams::{Command, Confinement, Sandbox};

use crate::sandbox_expansion::PROTECTED_NAMES;

/// Scratchpads not modified for this long are removed (Command Code's 30 days).
pub const MAX_AGE: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// Entries named in the post-compaction listing.
const MANIFEST_ENTRIES: usize = 20;
/// How deep and how many entries the listing walks at most.
const MANIFEST_DEPTH: usize = 4;
const MANIFEST_SCAN: usize = 2000;

/// The `scratchpad` trial's settings (off when `AgentConfig` has none).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// Where the scratchpads live: `<data dir>/scratchpad`.
    pub root: PathBuf,
}

impl Settings {
    /// Under Oxgraft's per-user data directory, if there is one.
    pub fn for_current_user() -> Option<Self> {
        crate::checkpoint::data_dir().map(|d| Self { root: d.join("scratchpad") })
    }
}

/// A callback told the session's scratchpad, or `None`, whenever a
/// top-level run plans it (review fix M2): the binary hands it to its
/// approval rails, which core can't reach.
#[derive(Clone)]
pub struct Notify(pub std::sync::Arc<NotifyFn>);

/// What a [`Notify`] calls.
pub type NotifyFn = dyn Fn(Option<&Path>) + Send + Sync;

impl std::fmt::Debug for Notify {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Notify")
    }
}

/// FNV-1a: a stable hash (unlike `DefaultHasher`) for directory names.
fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3))
}

/// The scratchpad's directory name for a session: `<id>-<8 hex digits of the
/// workspace path>`, so sessions of different workspaces never share one.
/// `None` for an id that can't safely name a directory.
pub fn dir_name(session_id: &str, workspace: &Path) -> Option<String> {
    let plain = !session_id.is_empty()
        && session_id.len() <= 64
        && session_id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if !plain {
        return None;
    }
    let ws = workspace.canonicalize().unwrap_or_else(|_| workspace.to_path_buf());
    Some(format!("{session_id}-{:08x}", fnv(ws.to_string_lossy().as_bytes()) as u32))
}

/// Whether `name` looks like a scratchpad's (what the sweep may remove).
fn is_scratchpad_name(name: &str) -> bool {
    let Some((id, hash)) = name.rsplit_once('-') else { return false };
    hash.len() == 8
        && hash.bytes().all(|b| b.is_ascii_hexdigit())
        && !id.is_empty()
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

#[cfg(unix)]
fn make_private_dir(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().mode(0o700).create(path)
}

#[cfg(not(unix))]
fn make_private_dir(path: &Path) -> std::io::Result<()> {
    std::fs::create_dir(path)
}

/// The user id of this process, from the owner of a file it creates (no
/// `unsafe` `geteuid`); `None` if that fails (then nothing passes).
#[cfg(unix)]
fn current_uid() -> Option<u32> {
    use std::os::unix::fs::MetadataExt;
    static UID: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
    *UID.get_or_init(|| {
        let probe = std::env::temp_dir().join(format!(
            "oxgraft-uid-{}-{}",
            std::process::id(),
            SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_nanos())
        ));
        let file = std::fs::OpenOptions::new().write(true).create_new(true).open(&probe).ok()?;
        let uid = file.metadata().ok().map(|m| m.uid());
        let _ = std::fs::remove_file(&probe);
        uid
    })
}

/// Why `path` (with `meta`) is not this user's alone: owned by someone else,
/// or open to others through `open` permission bits. `None`: it is.
#[cfg(unix)]
fn foreign(path: &Path, meta: &std::fs::Metadata, open: u32) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    match current_uid() {
        Some(uid) if meta.uid() == uid => {
            (meta.mode() & open != 0).then(|| format!("{} is open to other users", path.display()))
        }
        Some(_) => Some(format!("{} belongs to another user", path.display())),
        None => Some(format!("{} can't be checked: this process's user is unknown", path.display())),
    }
}

/// The scratchpad path for a session, checked but not created (see
/// [`ensure`]); `Err` says why the session runs without one. Also sweeps
/// scratchpads older than [`MAX_AGE`] (best effort).
pub fn plan(settings: &Settings, session_id: &str, workspace: &Path, sandbox: &dyn Sandbox) -> Result<PathBuf, String> {
    let root = &settings.root;
    if !root.is_absolute() {
        return Err(format!("its directory {} is not an absolute path", root.display()));
    }
    let name = dir_name(session_id, workspace)
        .ok_or_else(|| format!("the session id `{session_id}` can't name a directory"))?;
    if !root.is_dir() {
        std::fs::create_dir_all(root).map_err(|e| format!("could not create {}: {e}", root.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700));
        }
    }
    let root = root.canonicalize().map_err(|e| format!("{} is not accessible: {e}", root.display()))?;
    // Review fix M1 (iteration 502, SPEC-0006 AC246): a root another user
    // owns, or one others may write, lets them make this session's
    // scratchpad first (its name is guessable) or swap it.
    #[cfg(unix)]
    {
        let meta = std::fs::metadata(&root).map_err(|e| format!("{} is not accessible: {e}", root.display()))?;
        if let Some(why) = foreign(&root, &meta, 0o022) {
            return Err(why);
        }
    }
    let ws =
        workspace.canonicalize().map_err(|e| format!("workspace {} is not accessible: {e}", workspace.display()))?;
    if root.starts_with(&ws) || ws.starts_with(&root) {
        return Err(format!(
            "{} and the workspace {} overlap; it must be outside the workspace",
            root.display(),
            ws.display()
        ));
    }
    let dir = root.join(name);
    if let Some(p) = dir.iter().filter_map(|c| c.to_str()).find(|c| PROTECTED_NAMES.contains(c)) {
        return Err(format!("its path {} goes through `{p}`, which stays read-only", dir.display()));
    }
    let probe = Command { program: "shell".into(), args: vec![String::new()] };
    // Review fix C1 (iteration 499, SPEC-0006 AC244): a root that sandboxed
    // commands may write lets one of them swap the scratchpad for a link
    // between the check before a call and the sandbox binding it, and
    // bubblewrap follows the link. Coarse: no scratchpad under any of the
    // sandbox's own writable paths.
    if let Confinement::Restricted { writable, .. } = sandbox.confinement(&probe)
        && let Some(w) = writable.iter().map(PathBuf::from).find(|w| {
            let w = w.canonicalize().unwrap_or_else(|_| w.clone());
            root.starts_with(&w)
        })
    {
        return Err(format!(
            "{} lies under {}, which sandboxed commands may write, so one could replace it with a link",
            root.display(),
            w.display()
        ));
    }
    sweep(&root, &dir, SystemTime::now());
    Ok(dir)
}

/// The file a scratchpad gets when it is made, naming the workspace it was
/// made for (its canonical path), so `sessions prune` removes only this
/// workspace's (review fix C3, iteration 510).
pub const MARKER: &str = ".oxgraft-scratchpad";

/// The canonical path of `workspace` as [`MARKER`] records it.
fn marker_text(workspace: &Path) -> String {
    workspace.canonicalize().unwrap_or_else(|_| workspace.to_path_buf()).to_string_lossy().to_string()
}

/// The most of a [`MARKER`] prune reads: a workspace path and a newline.
const MARKER_CAP: u64 = 4096;

/// What `dir`'s [`MARKER`] says, read only if it is a plain file (not a
/// link, pipe or device: a command in the sandbox can replace it), opened
/// without following links or blocking (Unix), and at most [`MARKER_CAP`]
/// bytes (review fix M1, iteration 516). `None` otherwise.
fn read_marker(dir: &Path) -> Option<String> {
    use std::io::Read as _;
    let path = dir.join(MARKER);
    let before = std::fs::symlink_metadata(&path).ok().filter(|m| m.is_file())?;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use rustix::fs::OFlags;
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::NOCTTY).bits() as i32);
    }
    let file = options.open(&path).ok()?;
    let after = file.metadata().ok().filter(|m| m.is_file())?;
    // Swapped for another file between the two looks.
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (before.dev(), before.ino()) != (after.dev(), after.ino()) {
            return None;
        }
    }
    #[cfg(not(unix))]
    let _ = (before, after);
    let mut text = String::new();
    file.take(MARKER_CAP).read_to_string(&mut text).ok()?;
    Some(text)
}

/// Create `dir` (`0700`) if it is missing, the first time a call names it,
/// with a [`MARKER`] naming `workspace` (best effort: without one, prune
/// leaves it to the sweep). An existing one must be a plain directory (not
/// a link) that only its owner can use; otherwise `Err` and it is not used.
pub fn ensure(dir: &Path, workspace: &Path) -> Result<(), String> {
    match std::fs::symlink_metadata(dir) {
        Ok(m) if m.file_type().is_symlink() || !m.is_dir() => {
            Err(format!("{} is not a plain directory", dir.display()))
        }
        Ok(m) => {
            // Review fix M1 (iteration 502, SPEC-0006 AC246): another user may
            // have made it first, private to them.
            #[cfg(unix)]
            if let Some(why) = foreign(dir, &m, 0o077) {
                return Err(why);
            }
            #[cfg(not(unix))]
            let _ = m;
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            make_private_dir(dir).map_err(|e| format!("could not create {}: {e}", dir.display()))?;
            let _ = std::fs::write(dir.join(MARKER), marker_text(workspace) + "\n");
            Ok(())
        }
        Err(e) => Err(format!("{} is not accessible: {e}", dir.display())),
    }
}

/// `dir` as a shell command can use it: without Windows' verbatim prefix
/// (`\\?\C:\…`, which `canonicalize` adds and bash can't read) and, on
/// Windows, with forward slashes (backslashes are escapes in bash).
pub fn shell_path(dir: &Path) -> String {
    let text = dir.to_string_lossy();
    let text = match text.strip_prefix(r"\\?\") {
        Some(rest) => rest.strip_prefix("UNC\\").map_or_else(|| rest.to_string(), |unc| format!(r"\\{unc}")),
        None => text.to_string(),
    };
    if cfg!(windows) { text.replace('\\', "/") } else { text }
}

/// Whether any string in `input` names `dir` (so the call may use it), as
/// given or as [`shell_path`] spells it (either slash on Windows).
pub fn mentioned(input: &serde_json::Value, dir: &Path) -> bool {
    let shown = shell_path(dir);
    let spellings = [dir.to_string_lossy().to_string(), shown.replace('/', "\\"), shown.replace('\\', "/"), shown];
    names(input, &spellings)
}

fn names(input: &serde_json::Value, spellings: &[String]) -> bool {
    match input {
        serde_json::Value::String(s) => spellings.iter().any(|d| s.contains(d.as_str())),
        serde_json::Value::Array(items) => items.iter().any(|v| names(v, spellings)),
        serde_json::Value::Object(map) => map.values().any(|v| names(v, spellings)),
        _ => false,
    }
}

/// How many entries the sweep's age check looks at per scratchpad at most;
/// past it the scratchpad counts as in use and stays.
const SWEEP_SCAN: usize = 10_000;

/// When anything in `dir` was last modified: the newest mtime of the
/// directory and everything below it, links not followed (review fix M4,
/// iteration 505: a file changed in a subdirectory doesn't touch the
/// top-level directory's mtime). `None` when it can't be told within
/// [`SWEEP_SCAN`] entries.
fn last_modified(dir: &Path) -> Option<SystemTime> {
    let mut newest = std::fs::symlink_metadata(dir).ok()?.modified().ok()?;
    let mut stack = vec![dir.to_path_buf()];
    let mut scanned = 0;
    while let Some(at) = stack.pop() {
        for entry in std::fs::read_dir(&at).ok()?.flatten() {
            scanned += 1;
            if scanned > SWEEP_SCAN {
                return None;
            }
            let meta = std::fs::symlink_metadata(entry.path()).ok()?;
            newest = newest.max(meta.modified().ok()?);
            if meta.is_dir() && !meta.file_type().is_symlink() {
                stack.push(entry.path());
            }
        }
    }
    Some(newest)
}

/// Remove scratchpads under `root` with nothing in them modified since
/// `now - MAX_AGE` ([`last_modified`]), except `keep`. Only directories
/// (never links) with a scratchpad's name.
fn sweep(root: &Path, keep: &Path, now: SystemTime) {
    let Ok(entries) = std::fs::read_dir(root) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        if path == keep || !name.to_str().is_some_and(is_scratchpad_name) {
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
        if !meta.is_dir() || meta.file_type().is_symlink() {
            continue;
        }
        let old = last_modified(&path).and_then(|m| now.duration_since(m).ok()).is_some_and(|age| age > MAX_AGE);
        if old {
            let _ = std::fs::remove_dir_all(&path);
        }
    }
}

/// Remove a session's scratchpads (with the session): every directory (never
/// a link) under the root named `<session id>-<8 hex digits>`, whatever
/// workspace hash it has (review fix M3, iteration 504), whose [`MARKER`]
/// names `workspace` (review fix C3, iteration 510: a copied workspace, or
/// a session file a repository ships, has the ids of another workspace's
/// live sessions). One without a marker, or with another workspace's, is
/// kept, with a note; the 30-day sweep still takes it. Best effort: what
/// could not be removed or was kept is returned, one line each, and the
/// rest is still removed.
pub fn remove(settings: &Settings, session_id: &str, workspace: &Path) -> Vec<String> {
    if dir_name(session_id, Path::new("/")).is_none() {
        return Vec::new();
    }
    let Ok(entries) = std::fs::read_dir(&settings.root) else { return Vec::new() };
    let mut problems = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let ours = is_scratchpad_name(name) && name.rsplit_once('-').is_some_and(|(id, _)| id == session_id);
        let path = entry.path();
        if !ours || !std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink()) {
            continue;
        }
        let marked = read_marker(&path);
        if marked.as_deref().map(str::trim_end) != Some(marker_text(workspace).as_str()) {
            problems.push(format!(
                "kept the scratchpad {}: it is not marked as this workspace's (removed after 30 days unused)",
                path.display()
            ));
            continue;
        }
        if let Err(e) = std::fs::remove_dir_all(&path) {
            problems.push(format!("could not remove the scratchpad {}: {e}", path.display()));
        }
    }
    problems
}

fn size(bytes: u64) -> String {
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..1_048_576 => format!("{:.1} KB", bytes as f64 / 1024.0),
        _ => format!("{:.1} MB", bytes as f64 / 1_048_576.0),
    }
}

/// What `dir` holds, for the first message after a compaction: at most
/// [`MANIFEST_ENTRIES`] files with their sizes, by path. Names and sizes
/// only, never contents. `None` when it is missing or empty.
pub fn manifest(dir: &Path) -> Option<String> {
    let mut files: Vec<(String, u64)> = Vec::new();
    let mut stack = vec![(dir.to_path_buf(), 0usize)];
    let mut scanned = 0;
    while let Some((at, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&at) else { continue };
        for entry in entries.flatten() {
            scanned += 1;
            if scanned > MANIFEST_SCAN {
                break;
            }
            let Ok(meta) = std::fs::symlink_metadata(entry.path()) else { continue };
            if meta.is_dir() && !meta.file_type().is_symlink() {
                if depth + 1 < MANIFEST_DEPTH {
                    stack.push((entry.path(), depth + 1));
                }
                continue;
            }
            let rel =
                entry.path().strip_prefix(dir).map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or_default();
            if rel != MARKER {
                files.push((rel, meta.len()));
            }
        }
    }
    if files.is_empty() {
        return None;
    }
    files.sort();
    let total = files.len();
    let shown: Vec<String> = files.iter().take(MANIFEST_ENTRIES).map(|(n, s)| format!("{n} ({})", size(*s))).collect();
    let more =
        if total > MANIFEST_ENTRIES { format!(", and {} more", total - MANIFEST_ENTRIES) } else { String::new() };
    Some(format!("\n\n[Your scratchpad {} still holds {total} file(s): {}{more}.]", shell_path(dir), shown.join(", ")))
}

/// The system prompt's note about the scratchpad (the same for every turn).
pub fn prompt_note(dir: &Path) -> String {
    format!(
        "\nScratchpad: {} is this session's scratch directory, outside the workspace, for throwaway scripts, notes \
         and intermediate output that should not end up in the project. Use it from bash commands with this \
         absolute path (the file tools only reach the workspace); bash may write there even in the sandbox. Your \
         writing subagents share it. It is deleted with the session or after 30 days unused, so never put \
         deliverables there: anything the user asked for belongs in the workspace.\n",
        shell_path(dir)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sandbox_expansion::{Expanded, Grants};
    use oxgraft_seams::{Strategy, StrategyInfo};

    struct Tmp(PathBuf);
    impl Tmp {
        fn new(name: &str) -> Self {
            let d = std::env::temp_dir().join(format!("oxgraft-scratch-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(d.join("ws")).unwrap();
            Tmp(d.canonicalize().unwrap())
        }
        fn settings(&self) -> Settings {
            Settings { root: self.0.join("data/scratchpad") }
        }
        fn ws(&self) -> PathBuf {
            self.0.join("ws")
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    struct Fixed(Confinement);
    static INFO: StrategyInfo = StrategyInfo {
        id: "fixed",
        seam: oxgraft_seams::Seam::Sandbox,
        summary: "",
        provenance: oxgraft_seams::Provenance::original("test"),
    };
    impl Strategy for Fixed {
        fn info(&self) -> &StrategyInfo {
            &INFO
        }
    }
    impl Sandbox for Fixed {
        fn confinement(&self, _: &Command) -> Confinement {
            self.0.clone()
        }
    }
    fn closed() -> Fixed {
        Fixed(Confinement::Restricted { writable: Vec::new(), network: false, allowed_hosts: Vec::new() })
    }

    #[test]
    fn plans_a_private_dir_outside_the_workspace_created_lazily() {
        // GRAFT-0205, SPEC-0006 AC240.
        let t = Tmp::new("plan");
        let dir = plan(&t.settings(), "20261209-101010-abcd", &t.ws(), &closed()).unwrap();
        assert!(dir.starts_with(t.0.join("data/scratchpad")) && !dir.starts_with(t.ws()), "{}", dir.display());
        assert!(dir.file_name().unwrap().to_str().unwrap().starts_with("20261209-101010-abcd-"));
        assert!(!dir.exists(), "created lazily, not when planned");
        // Same session and workspace: same path; another workspace: another one.
        assert_eq!(plan(&t.settings(), "20261209-101010-abcd", &t.ws(), &closed()).unwrap(), dir);
        std::fs::create_dir_all(t.0.join("ws2")).unwrap();
        assert_ne!(plan(&t.settings(), "20261209-101010-abcd", &t.0.join("ws2"), &closed()).unwrap(), dir);
        ensure(&dir, &t.ws()).unwrap();
        assert!(dir.is_dir());
        // SPEC-0003 AC169: marked with the workspace it was made for.
        let marked = std::fs::read_to_string(dir.join(MARKER)).unwrap();
        assert_eq!(marked.trim_end(), t.ws().canonicalize().unwrap().to_string_lossy());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
        }
        ensure(&dir, &t.ws()).unwrap();
    }

    #[test]
    fn refuses_unsafe_places() {
        // GRAFT-0205, SPEC-0006 AC241: fail closed.
        let t = Tmp::new("refuse");
        let id = "20261209-101010-abcd";
        // Inside the workspace, or holding it.
        let inside = Settings { root: t.ws().join("scratch") };
        assert!(plan(&inside, id, &t.ws(), &closed()).unwrap_err().contains("outside the workspace"));
        let holding = Settings { root: t.0.clone() };
        assert!(plan(&holding, id, &t.ws(), &closed()).unwrap_err().contains("overlap"));
        // Relative root, odd session id, protected names on the way.
        assert!(plan(&Settings { root: "rel".into() }, id, &t.ws(), &closed()).unwrap_err().contains("absolute"));
        assert!(plan(&t.settings(), "../x", &t.ws(), &closed()).unwrap_err().contains("can't name"));
        let git = Settings { root: t.0.join(".git/scratch") };
        assert!(plan(&git, id, &t.ws(), &closed()).unwrap_err().contains("`.git`"));
        // SPEC-0006 AC244 (review fix C1, iteration 499): under a path the
        // sandbox itself lets commands write, be it the root or above it.
        for writable in [t.0.join("data"), t.0.join("data/scratchpad"), t.0.clone()] {
            let open = Fixed(Confinement::Restricted {
                writable: vec![writable.to_string_lossy().to_string()],
                network: false,
                allowed_hosts: Vec::new(),
            });
            let why = plan(&t.settings(), id, &t.ws(), &open).unwrap_err();
            assert!(why.contains("which sandboxed commands may write"), "{why}");
        }
        let beside = Fixed(Confinement::Restricted {
            writable: vec![t.0.join("other").to_string_lossy().to_string()],
            network: false,
            allowed_hosts: Vec::new(),
        });
        assert!(plan(&t.settings(), id, &t.ws(), &beside).is_ok(), "a writable path beside it is fine");
        // A link or a file in its place, or a directory open to others, is not used.
        let dir = plan(&t.settings(), id, &t.ws(), &closed()).unwrap();
        std::fs::write(&dir, "x").unwrap();
        assert!(ensure(&dir, &t.ws()).unwrap_err().contains("not a plain directory"));
        std::fs::remove_file(&dir).unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(t.ws(), &dir).unwrap();
            assert!(ensure(&dir, &t.ws()).unwrap_err().contains("not a plain directory"));
            std::fs::remove_file(&dir).unwrap();
            use std::os::unix::fs::PermissionsExt;
            std::fs::create_dir(&dir).unwrap();
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert!(ensure(&dir, &t.ws()).unwrap_err().contains("open to other users"));
            // SPEC-0006 AC246 (review fix M1, iteration 502): another user's
            // directory, or a root others may write, is not used.
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
            ensure(&dir, &t.ws()).unwrap();
            let root = t.0.join("data/scratchpad");
            std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o777)).unwrap();
            assert!(plan(&t.settings(), id, &t.ws(), &closed()).unwrap_err().contains("open to other users"));
            std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert!(plan(&t.settings(), id, &t.ws(), &closed()).is_ok(), "readable by others is fine for the root");
            // Changing owners needs root: checked where the tests run as root.
            if current_uid() == Some(0) {
                use std::os::unix::fs::chown;
                chown(&dir, Some(65534), None).unwrap();
                assert!(ensure(&dir, &t.ws()).unwrap_err().contains("belongs to another user"));
                chown(&dir, Some(0), None).unwrap();
                chown(&root, Some(65534), None).unwrap();
                assert!(plan(&t.settings(), id, &t.ws(), &closed()).unwrap_err().contains("belongs to another user"));
                chown(&root, Some(0), None).unwrap();
            }
        }
    }

    #[test]
    fn the_sandbox_gets_the_scratchpad_as_a_writable_path() {
        // GRAFT-0205, SPEC-0006 AC240: the scratchpad is added through the
        // sandbox's writable paths, besides the sandbox's own.
        let t = Tmp::new("sandbox");
        let id = "20261209-101010-abcd";
        assert!(plan(&t.settings(), id, &t.ws(), &closed()).is_ok());
        assert!(plan(&t.settings(), id, &t.ws(), &Fixed(Confinement::None)).is_ok());
        // What commands get: the sandbox's own writable paths plus the scratchpad.
        let dir = plan(&t.settings(), id, &t.ws(), &closed()).unwrap();
        let grants = Grants { writable: vec![dir.to_string_lossy().to_string()], hosts: Vec::new() };
        let probe = Command { program: "shell".into(), args: vec!["true".into()] };
        let inner = Fixed(Confinement::Restricted {
            writable: vec!["/elsewhere".into()],
            network: false,
            allowed_hosts: Vec::new(),
        });
        assert_eq!(
            Expanded::new(&inner, grants).confinement(&probe),
            Confinement::Restricted {
                writable: vec!["/elsewhere".into(), dir.to_string_lossy().to_string()],
                network: false,
                allowed_hosts: Vec::new()
            }
        );
    }

    // SPEC-0003 AC165 (GRAFT-0205): the path the model is shown is one bash
    // can use (no `\\?\` prefix; forward slashes on Windows), and a call
    // that spells it either way counts as naming the scratchpad.
    #[test]
    fn the_shown_path_is_one_a_shell_can_use() {
        assert_eq!(shell_path(Path::new("/data/scratchpad/s-1")), "/data/scratchpad/s-1");
        let verbatim = shell_path(Path::new(r"\\?\C:\Users\me\scratchpad\s-1"));
        let unc = shell_path(Path::new(r"\\?\UNC\host\share\s-1"));
        if cfg!(windows) {
            assert_eq!(verbatim, "C:/Users/me/scratchpad/s-1");
            assert_eq!(unc, "//host/share/s-1");
        } else {
            assert_eq!(verbatim, r"C:\Users\me\scratchpad\s-1");
            assert_eq!(unc, r"\\host\share\s-1");
        }
        let dir = Path::new(r"\\?\C:\Users\me\scratchpad\s-1");
        for command in [
            r"cat C:\Users\me\scratchpad\s-1\a",
            "cat C:/Users/me/scratchpad/s-1/a",
            r"cat \\?\C:\Users\me\scratchpad\s-1",
        ] {
            assert!(mentioned(&serde_json::json!({ "command": command }), dir), "{command}");
        }
        assert!(!mentioned(&serde_json::json!({ "command": "cat C:/Users/me/other" }), dir));
    }

    #[test]
    fn sweeps_old_scratchpads_only() {
        // GRAFT-0205, SPEC-0006 AC242.
        let t = Tmp::new("sweep");
        let root = t.0.join("data/scratchpad");
        std::fs::create_dir_all(&root).unwrap();
        for name in ["20250101-000000-aaaa-0123abcd", "notes", "20250101-000000-bbbb-0123abcd"] {
            std::fs::create_dir_all(root.join(name)).unwrap();
        }
        std::fs::write(root.join("20250101-000000-cccc-0123abcd"), "a file").unwrap();
        let keep = root.join("20250101-000000-bbbb-0123abcd");
        sweep(&root, &keep, SystemTime::now() + MAX_AGE + Duration::from_secs(60));
        assert!(!root.join("20250101-000000-aaaa-0123abcd").exists(), "old: swept");
        assert!(root.join("notes").exists(), "not a scratchpad's name: kept");
        assert!(keep.exists(), "the session's own: kept");
        assert!(root.join("20250101-000000-cccc-0123abcd").exists(), "not a directory: kept");
        // Recent ones stay.
        std::fs::create_dir_all(root.join("20250101-000000-dddd-0123abcd")).unwrap();
        sweep(&root, &keep, SystemTime::now());
        assert!(root.join("20250101-000000-dddd-0123abcd").exists());
        // SPEC-0006 AC248 (review fix M4, iteration 505): one whose top-level
        // directory is old but which holds a file changed lately (deep down)
        // is in use and stays; a link inside is not followed.
        let used = root.join("20250101-000000-gggg-0123abcd");
        std::fs::create_dir_all(used.join("a/b")).unwrap();
        let later = SystemTime::now() + MAX_AGE;
        std::fs::write(used.join("a/b/data.csv"), "1").unwrap();
        std::fs::File::options().write(true).open(used.join("a/b/data.csv")).unwrap().set_modified(later).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&keep, used.join("link")).unwrap();
        sweep(&root, &keep, later + Duration::from_secs(60));
        assert!(used.join("a/b/data.csv").exists(), "changed a minute ago: kept");
        assert!(!root.join("20250101-000000-dddd-0123abcd").exists(), "nothing recent inside: swept");
        sweep(&root, &keep, later + MAX_AGE + Duration::from_secs(60));
        assert!(!used.exists() && keep.exists(), "old at last, and the link's target stays");
        // Removed with its session.
        let s = Settings { root: root.clone() };
        let dir = plan(&s, "20261209-101010-eeee", &t.ws(), &closed()).unwrap();
        ensure(&dir, &t.ws()).unwrap();
        std::fs::write(dir.join("x.py"), "print(1)").unwrap();
        assert!(remove(&s, "20261209-101010-eeee", &t.ws()).is_empty());
        assert!(!dir.exists());
        assert!(remove(&s, "20261209-101010-eeee", &t.ws()).is_empty());
        // SPEC-0003 AC168 (review fix M3, iteration 504): found by the session
        // id whatever its hash; another session's, a link and an odd id are
        // left alone.
        let mark = |name: &str, ws: &Path| {
            std::fs::create_dir_all(root.join(name).join("sub")).unwrap();
            std::fs::write(root.join(name).join(MARKER), marker_text(ws) + "\n").unwrap();
        };
        for name in ["20261209-101010-ffff-0123abcd", "20261209-101010-ffff-89abcdef", "20261209-101010-ffffx-0123abcd"]
        {
            mark(name, &t.ws());
        }
        // SPEC-0003 AC169 (review fix C3, iteration 510): one marked as another
        // workspace's (a copied workspace has the same session ids) or not
        // marked at all is kept, with a note.
        std::fs::create_dir_all(t.0.join("other")).unwrap();
        mark("20261209-101010-ffff-0000beef", &t.0.join("other"));
        std::fs::create_dir_all(root.join("20261209-101010-ffff-0000cafe")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(t.ws(), root.join("20261209-101010-ffff-00000000")).unwrap();
        let notes = remove(&s, "20261209-101010-ffff", &t.ws());
        assert!(!root.join("20261209-101010-ffff-0123abcd").exists());
        assert!(!root.join("20261209-101010-ffff-89abcdef").exists());
        assert!(root.join("20261209-101010-ffffx-0123abcd").exists(), "another session's");
        assert!(t.ws().exists(), "a link is not followed");
        assert!(root.join("20261209-101010-ffff-0000beef/sub").is_dir(), "another workspace's");
        assert!(root.join("20261209-101010-ffff-0000cafe").is_dir(), "unmarked");
        assert_eq!(notes.len(), 2, "{notes:?}");
        assert!(notes.iter().all(|n| n.contains("not marked as this workspace's")), "{notes:?}");
        assert!(remove(&s, "../x", &t.ws()).is_empty() && remove(&s, "", &t.ws()).is_empty());
    }

    // SPEC-0003 AC171 (review fix M1, iteration 516): prune reads a marker
    // only if it is a plain file, without following a link, blocking on a
    // pipe or reading past 4 KiB; any other is kept as unmarked.
    #[cfg(unix)]
    #[test]
    fn prune_reads_only_a_plain_small_marker() {
        let t = Tmp::new("marker-kinds");
        let root = t.0.join("scratchpad");
        let s = Settings { root: root.clone() };
        let id = "20261209-111111-aaaa";
        let pad = |hash: &str| {
            let dir = root.join(format!("{id}-{hash}"));
            std::fs::create_dir_all(&dir).unwrap();
            dir
        };
        // A link to a file that names the workspace, a link to an endless
        // device, a named pipe, and a marker padded past the cap.
        let named = t.0.join("named");
        std::fs::write(&named, marker_text(&t.ws()) + "\n").unwrap();
        std::os::unix::fs::symlink(&named, pad("00000001").join(MARKER)).unwrap();
        std::os::unix::fs::symlink("/dev/zero", pad("00000002").join(MARKER)).unwrap();
        let fifo = pad("00000003").join(MARKER);
        assert!(std::process::Command::new("mkfifo").arg(&fifo).status().is_ok_and(|s| s.success()));
        let padded = marker_text(&t.ws()) + &"x".repeat(1 << 20) + "\n";
        std::fs::write(pad("00000004").join(MARKER), padded).unwrap();
        std::fs::write(pad("00000005").join(MARKER), marker_text(&t.ws()) + "\n").unwrap();
        let start = std::time::Instant::now();
        let notes = remove(&s, id, &t.ws());
        assert!(start.elapsed() < Duration::from_secs(5));
        assert_eq!(notes.len(), 4, "{notes:?}");
        assert!(notes.iter().all(|n| n.contains("not marked as this workspace's")), "{notes:?}");
        for hash in ["00000001", "00000002", "00000003", "00000004"] {
            assert!(root.join(format!("{id}-{hash}")).is_dir(), "{hash} kept");
        }
        assert!(!root.join(format!("{id}-00000005")).exists(), "a plain marker still works");
        assert!(named.exists());
    }

    #[test]
    fn manifest_lists_names_and_sizes_capped() {
        // GRAFT-0205, SPEC-0003 AC166.
        let t = Tmp::new("manifest");
        let dir = t.0.join("pad");
        assert_eq!(manifest(&dir), None);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        assert_eq!(manifest(&dir), None, "empty");
        std::fs::write(dir.join("a.py"), "print(1)\n").unwrap();
        std::fs::write(dir.join("sub/data.csv"), vec![b'x'; 2048]).unwrap();
        let m = manifest(&dir).unwrap();
        assert!(m.contains("holds 2 file(s): a.py (9 B), sub/data.csv (2.0 KB)."), "{m}");
        // SPEC-0003 AC169: the marker is not listed.
        std::fs::write(dir.join(MARKER), "/ws\n").unwrap();
        assert_eq!(manifest(&dir).unwrap(), m);
        for i in 0..25 {
            std::fs::write(dir.join(format!("f{i:02}.txt")), "").unwrap();
        }
        let m = manifest(&dir).unwrap();
        assert!(m.contains("holds 27 file(s)") && m.ends_with(", and 7 more.]"), "{m}");
        assert!(!m.contains("print(1)"), "names and sizes only");
    }

    #[test]
    fn names_and_mentions() {
        // GRAFT-0205.
        assert!(is_scratchpad_name("20261209-101010-abcd-0123abcd"));
        assert!(!is_scratchpad_name("notes") && !is_scratchpad_name("x-0123abc") && !is_scratchpad_name("-0123abcd"));
        assert_eq!(dir_name("a/b", Path::new("/")), None);
        assert_eq!(dir_name("", Path::new("/")), None);
        let dir = Path::new("/data/scratchpad/s-0123abcd");
        assert!(mentioned(&serde_json::json!({"command": "python3 /data/scratchpad/s-0123abcd/a.py"}), dir));
        assert!(mentioned(&serde_json::json!({"x": ["/data/scratchpad/s-0123abcd"]}), dir));
        assert!(!mentioned(&serde_json::json!({"command": "ls /data/scratchpad"}), dir));
        assert!(prompt_note(dir).contains("/data/scratchpad/s-0123abcd is this session's scratch directory"));
    }
}

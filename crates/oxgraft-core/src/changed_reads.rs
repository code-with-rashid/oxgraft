//! Tell the model which files it read were changed by a command or a
//! `post_tool` hook (GRAFT-0185, iteration 343; opt-in `report_changed_files`).
//!
//! vtcode adopts files rewritten by the agent's own command (a formatter,
//! codegen, `sed -i`) as agent writes, so the next edit sees no conflict; but
//! the model still holds the pre-command content and an exact-match edit can
//! fail or rest on stale assumptions. Oxgraft keeps its stale-file guard and
//! instead says, in the tool result, which read files changed underneath.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Names listed before "and N more".
pub(crate) const MAX_LISTED: usize = 10;

/// What the model saw of a file on disk: its modification time, size and, on
/// Unix, device and inode. The mtime alone misses a rewrite within one tick
/// of a coarse-timestamp filesystem (review fix 347, SPEC-0003 AC100); the size
/// catches most of those and the inode an atomic replace (write and rename).
/// Used by `report_changed_files` and by the stale-file guard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Stamp {
    modified: Option<SystemTime>,
    len: u64,
    #[cfg(unix)]
    file: (u64, u64),
}

/// The file's [`Stamp`], `None` when it can't be read (missing).
pub(crate) fn stamp(path: &Path) -> Option<Stamp> {
    let meta = std::fs::metadata(path).ok()?;
    Some(Stamp {
        modified: meta.modified().ok(),
        len: meta.len(),
        #[cfg(unix)]
        file: {
            use std::os::unix::fs::MetadataExt;
            (meta.dev(), meta.ino())
        },
    })
}

/// What [`fresh`] returns: tracked files whose disk stamp matched what the
/// model saw before the command, so a later difference is the command's doing.
pub(crate) type Fresh = Vec<(PathBuf, Option<Stamp>)>;

/// Tracked files (`seen`: path to the stamp the model saw) still unchanged on
/// disk. Files already stale are left out: this command did not change them,
/// and the stale-file guard covers them.
pub(crate) fn fresh(seen: &HashMap<PathBuf, Option<Stamp>>) -> Fresh {
    seen.iter().filter(|(path, saw)| stamp(path) == **saw).map(|(p, s)| (p.clone(), *s)).collect()
}

/// The note to append to the tool result, when any of `before` (taken just
/// before the command) changed on disk since. `by` says what ran ("this
/// command", "a post_tool hook"). `own` is the file the call itself wrote or
/// read, with its stamp right after the tool ran: a hook that rewrote it
/// (a formatter after `edit`) is reported too.
pub(crate) fn note(before: &Fresh, own: Option<(&Path, Option<Stamp>)>, workspace: &Path, by: &str) -> Option<String> {
    let mut changed: Vec<String> = before
        .iter()
        .map(|(p, saw)| (p.as_path(), *saw))
        .chain(own)
        .filter(|(path, saw)| stamp(path) != *saw)
        .map(|(path, _)| {
            let root = workspace.canonicalize().unwrap_or_else(|_| workspace.to_path_buf());
            path.strip_prefix(&root).unwrap_or(path).display().to_string()
        })
        .collect();
    changed.sort();
    changed.dedup();
    if changed.is_empty() {
        return None;
    }
    let (pronoun, more) = (if changed.len() == 1 { "it" } else { "them" }, changed.len().saturating_sub(MAX_LISTED));
    changed.truncate(MAX_LISTED);
    let mut list = changed.join(", ");
    if more > 0 {
        list.push_str(&format!(" and {more} more"));
    }
    Some(format!("\n\n[Files you read that were changed by {by}: {list} (read {pronoun} again before editing).]"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ws(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("oxgraft-changed-reads-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.canonicalize().unwrap()
    }

    fn touch_later(path: &Path) {
        // A different mtime without sleeping: set it explicitly.
        let f = std::fs::File::options().write(true).open(path).unwrap();
        let later = std::fs::metadata(path).unwrap().modified().unwrap() + std::time::Duration::from_secs(5);
        f.set_modified(later).unwrap();
    }

    #[test]
    fn only_files_fresh_before_and_changed_since_are_named() {
        // GRAFT-0185, SPEC-0003 AC97.
        let dir = ws("named");
        let mut seen = HashMap::new();
        for name in ["a.rs", "b.rs", "stale.rs"] {
            std::fs::write(dir.join(name), name).unwrap();
            seen.insert(dir.join(name), stamp(&dir.join(name)));
        }
        touch_later(&dir.join("stale.rs"));
        let before = fresh(&seen);
        assert_eq!(before.len(), 2, "an already stale file is not fresh");
        assert_eq!(note(&before, None, &dir, "this command"), None, "nothing changed");
        touch_later(&dir.join("b.rs"));
        touch_later(&dir.join("stale.rs"));
        assert_eq!(
            note(&before, None, &dir, "this command").as_deref(),
            Some("\n\n[Files you read that were changed by this command: b.rs (read it again before editing).]")
        );
        // A deleted file counts as changed.
        std::fs::remove_file(dir.join("a.rs")).unwrap();
        let n = note(&before, None, &dir, "a post_tool hook").unwrap();
        assert!(n.contains("a post_tool hook: a.rs, b.rs (read them again"), "{n}");
    }

    #[test]
    fn a_rewrite_keeping_the_mtime_still_counts() {
        // Review fix 347, SPEC-0003 AC100: coarse timestamps don't hide a change.
        let dir = ws("same-mtime");
        let file = dir.join("a.rs");
        std::fs::write(&file, "one").unwrap();
        let mut seen = HashMap::new();
        seen.insert(file.clone(), stamp(&file));
        let before = fresh(&seen);
        let keep_mtime = |path: &Path, when: SystemTime| {
            std::fs::File::options().write(true).open(path).unwrap().set_modified(when).unwrap();
        };
        let when = std::fs::metadata(&file).unwrap().modified().unwrap();
        std::fs::write(&file, "three").unwrap();
        keep_mtime(&file, when);
        assert!(note(&before, None, &dir, "this command").is_some(), "a new size");
        #[cfg(unix)]
        {
            // Same size and mtime, but another file renamed over it.
            std::fs::write(&file, "one").unwrap();
            keep_mtime(&file, when);
            let before = fresh(&HashMap::from([(file.clone(), stamp(&file))]));
            let other = dir.join(".new");
            std::fs::write(&other, "two").unwrap();
            keep_mtime(&other, when);
            std::fs::rename(&other, &file).unwrap();
            assert!(note(&before, None, &dir, "this command").is_some(), "a new inode");
        }
    }

    #[test]
    fn the_calls_own_file_rewritten_by_a_hook_is_named() {
        // GRAFT-0185, SPEC-0003 AC97: a formatter hook after `edit`.
        let dir = ws("own");
        let file = dir.join("src.rs");
        std::fs::write(&file, "x").unwrap();
        let after_edit = stamp(&file);
        assert_eq!(note(&Vec::new(), Some((&file, after_edit)), &dir, "a post_tool hook"), None);
        touch_later(&file);
        let n = note(&Vec::new(), Some((&file, after_edit)), &dir, "a post_tool hook").unwrap();
        assert!(n.contains(": src.rs (read it again"), "{n}");
    }

    #[test]
    fn the_list_is_capped() {
        // GRAFT-0185, SPEC-0003 AC97: at most ten names, then "and N more".
        let dir = ws("cap");
        let mut seen = HashMap::new();
        for i in 0..13 {
            let p = dir.join(format!("f{i:02}.rs"));
            std::fs::write(&p, "x").unwrap();
            seen.insert(p.clone(), stamp(&p));
        }
        let before = fresh(&seen);
        for (p, _) in &before {
            touch_later(p);
        }
        let n = note(&before, None, &dir, "this command").unwrap();
        assert!(n.contains("f00.rs, f01.rs") && n.contains("f09.rs and 3 more (read them"), "{n}");
        assert!(!n.contains("f10.rs"), "{n}");
    }
}

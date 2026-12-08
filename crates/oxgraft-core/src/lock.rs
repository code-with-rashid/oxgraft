//! One process per session (GRAFT-0126, after Kilo Code 626e551): two processes
//! resuming the same session would each append to their own copy of the history
//! and the last save would silently drop the other's turns.
//!
//! The lock is `<sessions dir>/<id>.lock`, holding `<pid> <host> <nonce>`,
//! created whole and without clobbering (hard link of a finished temp file). It
//! is removed when the [`SessionLock`] is dropped. A lock left by a process that
//! died on this host is reclaimed, by one process at a time (review fix); a lock
//! held by a live process, or by any process on another host (its pid can't be
//! checked), is refused.

use std::io::Write;
use std::path::{Path, PathBuf};

/// A held session lock; dropping it releases the lock.
#[derive(Debug)]
pub struct SessionLock {
    path: PathBuf,
    /// What we wrote, unique to this lock: only a file that still says exactly
    /// this is ours to remove.
    content: String,
}

impl Drop for SessionLock {
    fn drop(&mut self) {
        // Only remove our own lock (a reclaim by another process replaced it otherwise).
        if std::fs::read_to_string(&self.path).is_ok_and(|c| c == self.content) {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// This machine's name, for telling our own locks from other hosts' (network drives).
pub fn hostname() -> String {
    ["/proc/sys/kernel/hostname", "/etc/hostname"]
        .iter()
        .find_map(|p| std::fs::read_to_string(p).ok())
        .or_else(|| std::env::var("COMPUTERNAME").ok())
        .or_else(|| std::env::var("HOSTNAME").ok())
        .map(|h| h.trim().to_string())
        .filter(|h| !h.is_empty() && !h.contains(char::is_whitespace))
        .unwrap_or_else(|| "localhost".into())
}

/// Whether process `pid` on this host is running. Errs toward "not running"
/// when it can't tell, so a stale lock never blocks a session for good.
pub fn pid_alive(pid: u32) -> bool {
    if pid == std::process::id() {
        return true;
    }
    if Path::new("/proc/self/stat").exists() {
        // A zombie (state `Z` after the parenthesised name) has exited: not running.
        return std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .is_ok_and(|stat| stat.rsplit_once(')').is_some_and(|(_, rest)| !rest.trim_start().starts_with('Z')));
    }
    if cfg!(windows) {
        return std::process::Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/NH"])
            .output()
            .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).split_whitespace().any(|w| w == pid.to_string()));
    }
    std::process::Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn read_owner(path: &Path) -> Option<(u32, String)> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut parts = text.split_whitespace();
    Some((parts.next()?.parse().ok()?, parts.next()?.to_string()))
}

/// Who holds the lock at `path`, if a live process does (or one on another host).
pub fn holder(path: &Path) -> Option<(u32, String)> {
    let (pid, host) = read_owner(path)?;
    (host != hostname() || pid_alive(pid)).then_some((pid, host))
}

/// What an existing lock means for us.
enum Existing {
    /// Its owner is gone (or the file is): remove it and try again.
    Stale,
    /// Held: the message says by whom.
    Held(String),
}

/// How long an unreadable lock, or a takeover marker, must be left alone
/// before it counts as abandoned.
const STALE_AFTER: std::time::Duration = std::time::Duration::from_secs(10);

fn age(path: &Path) -> std::time::Duration {
    std::fs::metadata(path).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).unwrap_or_default()
}

/// Judge the lock at `path` for session `id`. A file that vanished while being
/// read counts as being opened (held), never as stale.
fn judge(path: &Path, id: &str) -> Existing {
    match read_owner(path) {
        Some((pid, host)) if host != hostname() || pid_alive(pid) => {
            let on = if host == hostname() { String::new() } else { format!(" on {host}") };
            Existing::Held(format!(
                "session {id} is in use by pid {pid}{on}; use --fork {id} to continue in a copy \
                 (or delete {} if that process is gone)",
                path.display()
            ))
        }
        Some(_) => Existing::Stale,
        // Unreadable: one written in place (no hard links, or an older version)
        // may be half-written this instant. Only reclaim it once it stays that way.
        None if age(path) < STALE_AFTER => {
            Existing::Held(format!("session {id} is being opened by another process; try again"))
        }
        None => Existing::Stale,
    }
}

/// A value no other lock attempt shares.
fn nonce() -> String {
    static COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    format!("{}-{nanos:x}-{:x}", std::process::id(), COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
}

/// `path` with `suffix` appended to its file name.
fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    path.with_file_name(format!("{name}{suffix}"))
}

/// Create `path` holding `content` only if it doesn't exist, never visible
/// half-written: the content goes to a unique file that is hard-linked into
/// place (which never clobbers). Where hard links aren't supported, falls back
/// to `create_new` and a write.
fn publish(path: &Path, content: &str, nonce: &str) -> std::io::Result<()> {
    let tmp = sibling(path, &format!(".{nonce}.tmp"));
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .and_then(|mut f| f.write_all(content.as_bytes()));
    let linked = written.and_then(|()| std::fs::hard_link(&tmp, path));
    let _ = std::fs::remove_file(&tmp);
    match linked {
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => {
            let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(path)?;
            file.write_all(content.as_bytes())
        }
        other => other,
    }
}

/// Remove the stale lock at `path`, one process at a time (review fix: two
/// processes that both saw it stale could each remove it, the second removing
/// the fresh lock the first had just taken). Only the process that creates the
/// takeover marker may remove the lock, and only after judging it stale again
/// while holding the marker; a fresh lock is never stale. Ok means "try again".
fn remove_stale(path: &Path, id: &str) -> Result<(), String> {
    let marker = sibling(path, ".takeover");
    match std::fs::OpenOptions::new().write(true).create_new(true).open(&marker) {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            // A live process holds it for microseconds: one this old was left by a crash.
            if age(&marker) >= STALE_AFTER {
                let _ = std::fs::remove_file(&marker);
            }
            return Err(format!("session {id} is being opened by another process; try again"));
        }
        Err(e) => return Err(format!("cannot create {}: {e}", marker.display())),
    }
    // While we hold the marker, nobody else removes a stale lock, and a lock is
    // only ever created where none exists: so a lock we judge stale here is still
    // the same file when we remove it. If it is already gone, remove nothing.
    let result = match judge(path, id) {
        _ if std::fs::symlink_metadata(path).is_err() => Ok(()),
        Existing::Stale => {
            let _ = std::fs::remove_file(path);
            Ok(())
        }
        Existing::Held(why) => Err(why),
    };
    let _ = std::fs::remove_file(&marker);
    result
}

/// Take the lock for session `id` in `dir`.
pub fn acquire(dir: &Path, id: &str) -> Result<SessionLock, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let path = dir.join(format!("{id}.lock"));
    let nonce = nonce();
    let content = format!("{} {} {nonce}\n", std::process::id(), hostname());
    for _ in 0..3 {
        match publish(&path, &content, &nonce) {
            // Re-read the owner: the lock is ours only while the file says so.
            Ok(()) if std::fs::read_to_string(&path).is_ok_and(|c| c == content) => {
                return Ok(SessionLock { path, content });
            }
            Ok(()) => {}
            // Released since: try again.
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && std::fs::symlink_metadata(&path).is_err() => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => match judge(&path, id) {
                Existing::Held(why) => return Err(why),
                Existing::Stale => remove_stale(&path, id)?,
            },
            Err(e) => return Err(format!("cannot create {}: {e}", path.display())),
        }
    }
    Err(format!("could not take the lock for session {id}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    // GRAFT-0126
    #[test]
    fn a_session_is_locked_once_and_stale_locks_are_reclaimed() {
        let dir = std::env::temp_dir().join(format!("oxgraft-lock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let lock = acquire(&dir, "s1").unwrap();
        let path = dir.join("s1.lock");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with(&format!("{} {} ", std::process::id(), hostname())), "{text}");
        let err = acquire(&dir, "s1").unwrap_err();
        assert!(err.contains(&format!("in use by pid {}", std::process::id())) && err.contains("--fork s1"), "{err}");
        assert_eq!(holder(&path), Some((std::process::id(), hostname())));
        drop(lock);
        assert!(!path.exists(), "released on drop");

        // A lock left by a process that is gone is taken over.
        let mut child = std::process::Command::new(std::env::current_exe().unwrap()).arg("--list").spawn().unwrap();
        let dead = child.id();
        child.wait().unwrap();
        std::fs::write(&path, format!("{dead} {}\n", hostname())).unwrap();
        assert_eq!(holder(&path), None);
        let lock = acquire(&dir, "s1").unwrap();
        drop(lock);

        // Another host's lock can't be checked: refused.
        std::fs::write(&path, "1 some-other-host\n").unwrap();
        assert!(acquire(&dir, "s1").unwrap_err().contains("on some-other-host"));
        // A half-written lock is only reclaimed once it is old.
        std::fs::write(&path, "").unwrap();
        assert!(acquire(&dir, "s1").unwrap_err().contains("being opened"));
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(old).unwrap();
        drop(acquire(&dir, "s1").unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }

    // GRAFT-0126 review fix: racers taking over the same stale lock: exactly one
    // wins, every round, and nothing is left behind once it is released.
    #[test]
    fn racing_takeovers_of_a_stale_lock_have_one_winner() {
        let dir = std::env::temp_dir().join(format!("oxgraft-lock-race-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap()).arg("--list").spawn().unwrap();
        let dead = child.id();
        child.wait().unwrap();
        let path = dir.join("s.lock");
        for round in 0..100 {
            std::fs::write(&path, format!("{dead} {}\n", hostname())).unwrap();
            let barrier = std::sync::Arc::new(std::sync::Barrier::new(4));
            let racers: Vec<_> = (0..4)
                .map(|_| {
                    let (dir, barrier) = (dir.clone(), barrier.clone());
                    std::thread::spawn(move || {
                        barrier.wait();
                        acquire(&dir, "s")
                    })
                })
                .collect();
            let results: Vec<_> = racers.into_iter().map(|r| r.join().unwrap()).collect();
            let winners = results.iter().filter(|r| r.is_ok()).count();
            assert_eq!(winners, 1, "round {round}: {results:?}");
            drop(results);
            let left: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name()).collect();
            assert!(left.is_empty(), "round {round}: {left:?}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

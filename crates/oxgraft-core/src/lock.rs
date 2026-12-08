//! One process per session (GRAFT-0126, after Kilo Code 626e551): two processes
//! resuming the same session would each append to their own copy of the history
//! and the last save would silently drop the other's turns.
//!
//! The lock is `<sessions dir>/<id>.lock`, created with `create_new` and holding
//! `<pid> <host>`. It is removed when the [`SessionLock`] is dropped. A lock left
//! by a process that died on this host is reclaimed; a lock held by a live
//! process, or by any process on another host (its pid can't be checked), is
//! refused.

use std::io::Write;
use std::path::{Path, PathBuf};

/// A held session lock; dropping it releases the lock.
#[derive(Debug)]
pub struct SessionLock {
    path: PathBuf,
}

impl Drop for SessionLock {
    fn drop(&mut self) {
        // Only remove our own lock (a reclaim by another process replaced it otherwise).
        if read_owner(&self.path).is_some_and(|(pid, host)| pid == std::process::id() && host == hostname()) {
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

/// Take the lock for session `id` in `dir`.
pub fn acquire(dir: &Path, id: &str) -> Result<SessionLock, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let path = dir.join(format!("{id}.lock"));
    for _ in 0..3 {
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                writeln!(file, "{} {}", std::process::id(), hostname())
                    .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
                return Ok(SessionLock { path });
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                match read_owner(&path) {
                    Some((pid, host)) if host != hostname() || pid_alive(pid) => {
                        let on = if host == hostname() { String::new() } else { format!(" on {host}") };
                        return Err(format!(
                            "session {id} is in use by pid {pid}{on}; use --fork {id} to continue in a copy \
                             (or delete {} if that process is gone)",
                            path.display()
                        ));
                    }
                    Some(_) => {}
                    // Unreadable: another process may be writing it this instant. Only
                    // reclaim when it has stayed that way for a while.
                    None => {
                        let age = std::fs::metadata(&path)
                            .and_then(|m| m.modified())
                            .ok()
                            .and_then(|t| t.elapsed().ok())
                            .unwrap_or_default();
                        if age < std::time::Duration::from_secs(10) {
                            return Err(format!("session {id} is being opened by another process; try again"));
                        }
                    }
                }
                // Stale: its process is gone. Remove it and try again.
                let _ = std::fs::remove_file(&path);
            }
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
        assert_eq!(std::fs::read_to_string(&path).unwrap(), format!("{} {}\n", std::process::id(), hostname()));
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
}

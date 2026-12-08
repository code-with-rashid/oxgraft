//! Running git for Oxgraft's own bookkeeping (repo state for the prompt, doctor).

use std::io::Read;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

/// How long a git command for the session-start context may take (GRAFT-0115).
pub const CONTEXT_TIMEOUT: Duration = Duration::from_secs(5);

/// The null device, for config values that must point nowhere.
pub const NULL_DEVICE: &str = if cfg!(windows) { "NUL" } else { "/dev/null" };

/// Make a git command safe to run in a repository Oxgraft didn't create
/// (GRAFT-0125, after Crush e594ced): a repo's `.git/config` can name programs
/// git runs on its own (fsmonitor, hooks, pager, external diff), so those are
/// switched off on the command line, which beats any config file, and system
/// config and credential prompts are ignored. Global config still applies (the
/// user's identity for commits). Add the options before the subcommand; pass
/// `--no-ext-diff` to `diff`/`log -p` yourself. Filter drivers (`filter.*.clean`)
/// can't be switched off by name and remain a known gap.
pub fn harden(cmd: &mut Command) -> &mut Command {
    cmd.args(["-c", "core.fsmonitor=false"])
        .arg("-c")
        .arg(format!("core.hooksPath={NULL_DEVICE}"))
        .args(["-c", "core.pager=cat", "-c", "diff.external=", "-c", "core.untrackedCache=false"])
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_PAGER", "cat")
        .env_remove("GIT_EXTERNAL_DIFF")
}

/// `git -C <dir>` with [`harden`] applied: the way Oxgraft runs git in the user's repo.
pub fn command(dir: &std::path::Path) -> Command {
    let mut cmd = Command::new("git");
    harden(&mut cmd).arg("-C").arg(dir);
    cmd
}

/// Why [`output_with_timeout`] produced no output.
#[derive(Debug)]
pub enum RunError {
    /// The program could not be started.
    Spawn(std::io::Error),
    /// It ran longer than the timeout and was killed.
    TimedOut,
}

/// Run `cmd` to completion, but kill it after `timeout` (GRAFT-0115, after Claude
/// Code 2.1.333 bounding its start-up `git status`). Stdout and stderr are read on
/// their own threads so a chatty command can't block on a full pipe; stdin is null.
pub fn output_with_timeout(cmd: &mut Command, timeout: Duration) -> Result<Output, RunError> {
    let mut child =
        cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(RunError::Spawn)?;
    let drain = |pipe: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut p) = pipe {
                let _ = p.read_to_end(&mut buf);
            }
            buf
        })
    };
    let stdout = drain(child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let stderr = drain(child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            // Timed out (or can't be polled): kill it, reap it, and don't wait for
            // the readers, which a grandchild holding the pipe could keep open.
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(RunError::TimedOut);
            }
        }
    };
    Ok(Output { status, stdout: stdout.join().unwrap_or_default(), stderr: stderr.join().unwrap_or_default() })
}

// The tests run shell commands, so they are Unix-only.
#[cfg(all(test, unix))]
mod tests {
    use super::*;

    // GRAFT-0115
    #[test]
    fn slow_commands_are_killed_and_fast_ones_return_output() {
        let start = Instant::now();
        let out = output_with_timeout(Command::new("sh").args(["-c", "sleep 30"]), Duration::from_millis(200));
        assert!(matches!(out, Err(RunError::TimedOut)), "{out:?}");
        assert!(start.elapsed() < Duration::from_secs(5));
        // A large output doesn't deadlock on the pipe.
        let out = output_with_timeout(
            Command::new("sh").args(["-c", "head -c 300000 /dev/zero; echo err >&2"]),
            Duration::from_secs(10),
        )
        .unwrap();
        assert!(out.status.success() && out.stdout.len() == 300_000 && out.stderr == b"err\n");
        assert!(matches!(
            output_with_timeout(&mut Command::new("/nonexistent/oxgraft-git"), CONTEXT_TIMEOUT),
            Err(RunError::Spawn(_))
        ));
    }
}

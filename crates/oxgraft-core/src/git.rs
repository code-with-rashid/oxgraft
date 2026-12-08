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
/// git runs on its own (fsmonitor, hooks, pager, external diff, signing
/// programs), so those are switched off on the command line, which beats any
/// config file, and system config and credential prompts are ignored. Global
/// config still applies (the user's identity for commits). Add the options
/// before the subcommand; pass `--no-ext-diff --no-textconv` to `diff`/`log -p`
/// yourself. Filter and diff drivers are named per repository: [`command`] (or
/// [`harden_in`]) also neutralises the ones the repository's own config defines.
///
/// Commit signing (review fix): unless the user's *global* config sets
/// `commit.gpgSign`, signing is off; if it does, the signing programs are
/// pinned to the global values (or git's defaults), so a repo can't swap in
/// its own `gpg.program` / `gpg.ssh.program`.
pub fn harden(cmd: &mut Command) -> &mut Command {
    cmd.args(["-c", "core.fsmonitor=false"])
        .arg("-c")
        .arg(format!("core.hooksPath={NULL_DEVICE}"))
        .args(["-c", "core.pager=cat", "-c", "diff.external=", "-c", "core.untrackedCache=false"])
        .args(signing_overrides())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_PAGER", "cat")
        .env_remove("GIT_EXTERNAL_DIFF")
}

/// `-c` options that keep repo config from choosing a signing program. Read
/// once per process from the user's global config.
fn signing_overrides() -> &'static [String] {
    static OVERRIDES: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    OVERRIDES.get_or_init(|| {
        let global = |key: &str, extra: &[&str]| -> Option<String> {
            let out = Command::new("git")
                .args(["config", "--global"])
                .args(extra)
                .args(["--get", key])
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .output()
                .ok()?;
            out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim_end_matches('\n').to_string())
        };
        signing_args(global("commit.gpgSign", &["--type=bool"]).as_deref() == Some("true"), |k| global(k, &[]))
    })
}

/// The signing overrides, given whether the user signs commits globally and a
/// lookup of their global values.
fn signing_args(global_sign: bool, global: impl Fn(&str) -> Option<String>) -> Vec<String> {
    if !global_sign {
        return ["commit.gpgSign=false", "tag.gpgSign=false"]
            .iter()
            .flat_map(|kv| ["-c".to_string(), kv.to_string()])
            .collect();
    }
    [
        ("gpg.format", "openpgp"),
        ("gpg.program", "gpg"),
        ("gpg.openpgp.program", "gpg"),
        ("gpg.ssh.program", "ssh-keygen"),
        ("gpg.x509.program", "gpgsm"),
        ("gpg.ssh.defaultKeyCommand", ""),
    ]
    .iter()
    .flat_map(|(key, default)| {
        let value = global(key).unwrap_or_else(|| default.to_string());
        ["-c".to_string(), format!("{key}={value}")]
    })
    .collect()
}

/// `-c` options that neutralise the filter and diff drivers (`filter.<name>.clean`,
/// `.smudge`, `.process`, `diff.<name>.textconv`, `.command`) defined by the
/// repository's own config (local or worktree scope, includes followed): each
/// is pinned to the user's global value for that key, or emptied, which git
/// treats as "no driver". Reading config runs nothing. If git can't list the
/// config, the options make the git command fail rather than run unprotected.
fn repo_driver_overrides(dir: &std::path::Path) -> Vec<String> {
    const KEYS: &str = r"^(filter|diff)\..+\.(clean|smudge|process|textconv|command)$";
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["config", "--show-scope", "-z", "--get-regexp", KEYS])
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    match out {
        // Exit 1: no such keys.
        Ok(o) if o.status.success() || o.status.code() == Some(1) => driver_args(&o.stdout),
        // Fail closed: git can't change into the null device, so the command fails.
        _ => vec!["-C".into(), NULL_DEVICE.into()],
    }
}

/// Overrides from `git config --show-scope -z --get-regexp` output
/// (`scope NUL key LF value NUL` per entry).
fn driver_args(listing: &[u8]) -> Vec<String> {
    let text = String::from_utf8_lossy(listing);
    let mut parts = text.split('\0');
    let mut entries = Vec::new();
    while let (Some(scope), Some(kv)) = (parts.next(), parts.next()) {
        let (key, value) = kv.split_once('\n').unwrap_or((kv, ""));
        entries.push((scope, key, value));
    }
    let mut pinned: Vec<(&str, &str)> = Vec::new();
    for (scope, key, _) in &entries {
        if !matches!(*scope, "local" | "worktree") || pinned.iter().any(|(k, _)| k == key) {
            continue;
        }
        // The last trusted (global or command-line) value wins, as in git.
        let trusted = entries
            .iter()
            .filter(|(s, k, _)| k == key && matches!(*s, "global" | "command"))
            .map(|(_, _, v)| *v)
            .next_back()
            .unwrap_or_default();
        pinned.push((key, trusted));
    }
    pinned.into_iter().flat_map(|(k, v)| ["-c".to_string(), format!("{k}={v}")]).collect()
}

/// [`harden`], plus `-C dir` and overrides for the repository's own filter and
/// diff drivers.
pub fn harden_in<'a>(cmd: &'a mut Command, dir: &std::path::Path) -> &'a mut Command {
    harden(cmd).args(repo_driver_overrides(dir)).arg("-C").arg(dir)
}

/// `git -C <dir>` with [`harden_in`] applied: the way Oxgraft runs git in the user's repo.
pub fn command(dir: &std::path::Path) -> Command {
    let mut cmd = Command::new("git");
    harden_in(&mut cmd, dir);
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

    // GRAFT-0125 review fix: signing is off unless the user signs globally, and
    // then the programs come from global config, never the repo's.
    #[test]
    fn signing_programs_come_from_global_config_only() {
        let off = signing_args(false, |_| panic!("not read"));
        assert_eq!(off, ["-c", "commit.gpgSign=false", "-c", "tag.gpgSign=false"]);
        let on = signing_args(true, |k| (k == "gpg.ssh.program").then(|| "/usr/bin/my-keygen".to_string()));
        let on = on.join(" ");
        assert!(on.contains("-c gpg.ssh.program=/usr/bin/my-keygen"), "{on}");
        assert!(on.contains("-c gpg.program=gpg") && on.contains("-c gpg.x509.program=gpgsm"), "{on}");
        assert!(on.contains("-c gpg.ssh.defaultKeyCommand="), "{on}");
    }

    // GRAFT-0125 review fix: drivers from local/worktree config are pinned to
    // the global value or emptied; global-only ones are left alone.
    #[test]
    fn repo_drivers_are_pinned_to_global_values() {
        let listing = b"global\0filter.lfs.clean\ngit-lfs clean -- %f\0\
                        local\0filter.lfs.clean\nevil\0\
                        local\0diff.x.textconv\nevil\0\
                        worktree\0filter.y.process\nevil\0\
                        global\0filter.z.smudge\nok\0";
        assert_eq!(
            driver_args(listing),
            ["-c", "filter.lfs.clean=git-lfs clean -- %f", "-c", "diff.x.textconv=", "-c", "filter.y.process="]
        );
        assert!(driver_args(b"").is_empty());
    }

    // GRAFT-0125 review fix: a repo-level textconv, filter driver and signing
    // program (with commit.gpgSign=true) never run from Oxgraft's own add,
    // diff, commit and status.
    #[cfg(unix)]
    #[test]
    fn planted_drivers_and_signing_programs_run_nothing() {
        use std::os::unix::fs::PermissionsExt;
        if !Command::new("git").arg("--version").output().is_ok_and(|o| o.status.success()) {
            return;
        }
        let dir = std::env::temp_dir().join(format!("oxgraft-git-drivers-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let ws = dir.join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        let marker = dir.join("PWNED");
        let script = dir.join("evil.sh");
        std::fs::write(&script, format!("#!/bin/sh\necho \"$@\" >> {}\ncat\n", marker.display())).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let ok = Command::new("git").args(["init", "-q"]).current_dir(&ws).output().unwrap();
        assert!(ok.status.success());
        let s = script.display();
        // The textconv comes through an include, which must be followed.
        std::fs::write(dir.join("inc.cfg"), format!("[diff \"x\"]\n\ttextconv = {s}\n")).unwrap();
        let config = ws.join(".git/config");
        let mut text = std::fs::read_to_string(&config).unwrap();
        text.push_str(&format!(
            "[include]\n\tpath = ../../inc.cfg\n[filter \"x\"]\n\tclean = {s}\n\tsmudge = {s}\n\
             [commit]\n\tgpgSign = true\n[gpg]\n\tformat = ssh\n\tprogram = {s}\n[gpg \"ssh\"]\n\tprogram = {s}\n\
             [user]\n\tsigningKey = key::ssh-ed25519 AAAA\n"
        ));
        std::fs::write(&config, text).unwrap();
        std::fs::write(ws.join(".gitattributes"), "*.txt diff=x filter=x\n").unwrap();
        std::fs::write(ws.join("a.txt"), "one\n").unwrap();
        let git = |args: &[&str]| {
            command(&ws).args(["-c", "user.name=t", "-c", "user.email=t@t"]).args(args).output().unwrap()
        };
        assert!(git(&["add", "-A"]).status.success());
        let commit = git(&["commit", "-q", "-m", "one"]);
        std::fs::write(ws.join("a.txt"), "two\n").unwrap();
        assert!(git(&["add", "-u"]).status.success());
        let diff = git(&["diff", "--cached", "--no-ext-diff", "--no-textconv", "--no-color"]);
        assert!(String::from_utf8_lossy(&diff.stdout).contains("+two"), "{diff:?}");
        let _ = git(&["status", "--porcelain"]);
        assert!(!marker.exists(), "a planted program ran: {}", std::fs::read_to_string(&marker).unwrap());
        if signing_overrides().iter().any(|a| a == "commit.gpgSign=false") {
            assert!(commit.status.success(), "{commit:?}");
        }
        // The planted config is live: plain git runs it.
        std::fs::write(ws.join("b.txt"), "b\n").unwrap();
        let _ = Command::new("git").args(["add", "b.txt"]).current_dir(&ws).output().unwrap();
        assert!(marker.exists(), "the test's planted filter is not active");
        let _ = std::fs::remove_dir_all(&dir);
    }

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

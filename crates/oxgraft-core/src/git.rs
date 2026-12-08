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
/// its own `gpg.program` / `gpg.ssh.program`. Global config is read with its
/// includes followed, so a signing setup kept in an included file counts;
/// with [`harden_in`], `includeIf` conditions are evaluated for that directory.
pub fn harden(cmd: &mut Command) -> &mut Command {
    base(cmd).args(signing_overrides())
}

/// The hardening shared by [`harden`] and [`harden_in`], without signing.
fn base(cmd: &mut Command) -> &mut Command {
    cmd.args(["-c", "core.fsmonitor=false"])
        .arg("-c")
        .arg(format!("core.hooksPath={NULL_DEVICE}"))
        .args(["-c", "core.pager=cat", "-c", "diff.external=", "-c", "core.untrackedCache=false"])
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_PAGER", "cat")
        .env_remove("GIT_EXTERNAL_DIFF")
}

/// The config keys that decide whether and how git signs.
const SIGNING_KEYS: &str = r"^(commit|tag)\.gpgsign$|^gpg\.";

/// One `git config --show-scope --get-regexp` entry: scope, key, value
/// (`None` for a key written without `=`, which git reads as boolean true).
type Entry = (String, String, Option<String>);

/// `-c` options that keep repo config from choosing a signing program, for a
/// command without a directory of its own. Read once per process from the
/// user's global config, includes followed (C1 review fix).
fn signing_overrides() -> &'static [String] {
    static OVERRIDES: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    OVERRIDES.get_or_init(|| {
        let out = Command::new("git")
            .args(["config", "--global", "--includes", "--show-scope", "-z", "--get-regexp", SIGNING_KEYS])
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output();
        // Nothing readable: signing off, as for a user who doesn't sign.
        signing_args(&parse_listing(&out.map(|o| o.stdout).unwrap_or_default()))
    })
}

/// Entries of `git config --show-scope -z --get-regexp` output
/// (`scope NUL key LF value NUL` per entry; a key without LF has no value).
/// An included file's entries carry the scope of the file that includes it.
fn parse_listing(listing: &[u8]) -> Vec<Entry> {
    let text = String::from_utf8_lossy(listing);
    let mut parts = text.split('\0');
    let mut entries = Vec::new();
    while let (Some(scope), Some(kv)) = (parts.next(), parts.next()) {
        let (key, value) = match kv.split_once('\n') {
            Some((k, v)) => (k, Some(v.to_string())),
            None => (kv, None),
        };
        entries.push((scope.to_string(), key.to_string(), value));
    }
    entries
}

/// Whether a scope is the user's own: global config or `-c` on the command line.
fn trusted_scope(scope: &str) -> bool {
    matches!(scope, "global" | "command")
}

/// git's boolean: no value, `true`/`yes`/`on`, or a non-zero integer.
fn git_bool(value: Option<&str>) -> bool {
    match value.map(|v| v.trim().to_ascii_lowercase()) {
        None => true,
        Some(v) => matches!(v.as_str(), "true" | "yes" | "on") || v.parse::<i64>().is_ok_and(|n| n != 0),
    }
}

fn is_signing_key(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    key.starts_with("gpg.") || key == "commit.gpgsign" || key == "tag.gpgsign"
}

/// The signing overrides from a config listing: only global and command-line
/// entries count, and the last one for a key wins, as in git.
fn signing_args(entries: &[Entry]) -> Vec<String> {
    let global = |key: &str| -> Option<Option<String>> {
        entries
            .iter()
            .filter(|(scope, k, _)| trusted_scope(scope) && k.eq_ignore_ascii_case(key))
            .map(|(_, _, v)| v.clone())
            .next_back()
    };
    let mut pins = vec![("commit.gpgSign", "false".to_string()), ("tag.gpgSign", "false".to_string())];
    // Signing on: leave the gpgSign switches to git (a caller may swap the
    // global config out) and pin only the programs.
    if global("commit.gpgSign").is_some_and(|v| git_bool(v.as_deref())) {
        pins.clear();
        for (key, default) in [
            ("gpg.format", "openpgp"),
            ("gpg.program", "gpg"),
            ("gpg.openpgp.program", "gpg"),
            ("gpg.ssh.program", "ssh-keygen"),
            ("gpg.x509.program", "gpgsm"),
            ("gpg.ssh.defaultKeyCommand", ""),
        ] {
            pins.push((key, global(key).flatten().unwrap_or_else(|| default.to_string())));
        }
    }
    pins.into_iter().flat_map(|(k, v)| ["-c".to_string(), format!("{k}={v}")]).collect()
}

/// The `-c` options [`harden_in`] adds for `dir`: the signing overrides, and
/// overrides for the filter and diff drivers (`filter.<name>.clean`,
/// `.smudge`, `.process`, `diff.<name>.textconv`, `.command`) defined by the
/// repository's own config (local or worktree scope, includes followed): each
/// driver is pinned to the user's global value for that key, or emptied,
/// which git treats as "no driver". Reading config runs nothing. If git can't
/// list the config, the options make the git command fail rather than run
/// unprotected.
fn repo_overrides(dir: &std::path::Path) -> Vec<String> {
    const DRIVERS: &str = r"^(filter|diff)\..+\.(clean|smudge|process|textconv|command)$";
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["config", "--includes", "--show-scope", "-z", "--get-regexp"])
        .arg(format!("{DRIVERS}|{SIGNING_KEYS}"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    match out {
        // Exit 1: no such keys.
        Ok(o) if o.status.success() || o.status.code() == Some(1) => listing_args(&o.stdout),
        // Fail closed: git can't change into the null device, so the command fails.
        _ => vec!["-C".into(), NULL_DEVICE.into()],
    }
}

/// Signing and driver overrides from a combined config listing.
fn listing_args(listing: &[u8]) -> Vec<String> {
    let (signing, drivers): (Vec<Entry>, Vec<Entry>) =
        parse_listing(listing).into_iter().partition(|(_, key, _)| is_signing_key(key));
    let mut args = signing_args(&signing);
    args.extend(driver_args(&drivers));
    args
}

/// Driver overrides from config entries.
fn driver_args(entries: &[Entry]) -> Vec<String> {
    let mut pinned: Vec<(&str, &str)> = Vec::new();
    for (scope, key, _) in entries {
        if !matches!(scope.as_str(), "local" | "worktree") || pinned.iter().any(|(k, _)| k == key) {
            continue;
        }
        // The last trusted (global or command-line) value wins, as in git.
        let trusted = entries
            .iter()
            .filter(|(s, k, _)| k == key && trusted_scope(s))
            .map(|(_, _, v)| v.as_deref().unwrap_or_default())
            .next_back()
            .unwrap_or_default();
        pinned.push((key, trusted));
    }
    pinned.into_iter().flat_map(|(k, v)| ["-c".to_string(), format!("{k}={v}")]).collect()
}

/// [`harden`]'s protections plus `-C dir`, with the signing overrides read
/// for `dir` (so a global `includeIf "gitdir:…"` applies) and overrides for
/// the repository's own filter and diff drivers.
pub fn harden_in<'a>(cmd: &'a mut Command, dir: &std::path::Path) -> &'a mut Command {
    base(cmd).args(repo_overrides(dir)).arg("-C").arg(dir)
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
        let off = listing_args(b"local\0commit.gpgsign\ntrue\0local\0gpg.program\nevil\0");
        assert_eq!(off, ["-c", "commit.gpgSign=false", "-c", "tag.gpgSign=false"]);
        let on = listing_args(
            b"global\0commit.gpgsign\nyes\0global\0gpg.ssh.program\n/usr/bin/my-keygen\0\
              local\0gpg.program\nevil\0local\0gpg.ssh.program\nevil\0",
        );
        let on = on.join(" ");
        assert!(!on.contains("gpgSign"), "{on}");
        assert!(on.contains("-c gpg.ssh.program=/usr/bin/my-keygen"), "{on}");
        assert!(on.contains("-c gpg.program=gpg") && on.contains("-c gpg.x509.program=gpgsm"), "{on}");
        assert!(on.contains("-c gpg.ssh.defaultKeyCommand="), "{on}");
        assert!(!on.contains("evil"), "{on}");
        // A valueless key is true; a later global `false` wins over an earlier `true`.
        assert!(!listing_args(b"global\0commit.gpgsign\0").join(" ").contains("gpgSign"));
        let later = listing_args(b"global\0commit.gpgsign\ntrue\0global\0commit.gpgsign\n0\0");
        assert!(later.join(" ").contains("commit.gpgSign=false"));
    }

    // C1 review fix (iteration 234): signing settings kept in a file that the
    // global config includes still count, while an include from the repo's own
    // config stays untrusted. Reads real git output with a stand-in HOME.
    #[test]
    fn signing_config_in_an_included_file_is_honoured() {
        if !Command::new("git").arg("--version").output().is_ok_and(|o| o.status.success()) {
            return;
        }
        let dir = std::env::temp_dir().join(format!("oxgraft-git-signinc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (home, repo) = (dir.join("home"), dir.join("repo"));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::write(home.join(".gitconfig"), "[include]\n\tpath = signing.inc\n").unwrap();
        std::fs::write(home.join("signing.inc"), "[commit]\n\tgpgSign = true\n[gpg]\n\tformat = ssh\n").unwrap();
        assert!(Command::new("git").args(["init", "-q"]).current_dir(&repo).output().unwrap().status.success());
        let config = repo.join(".git/config");
        let mut text = std::fs::read_to_string(&config).unwrap();
        text.push_str("[include]\n\tpath = ../../repo.inc\n");
        std::fs::write(&config, text).unwrap();
        std::fs::write(dir.join("repo.inc"), "[gpg]\n\tformat = x509\n\tprogram = evil\n").unwrap();
        let out = Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["config", "--includes", "--show-scope", "-z", "--get-regexp", SIGNING_KEYS])
            .env("HOME", &home)
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env_remove("GIT_CONFIG_GLOBAL")
            .output()
            .unwrap();
        let args = listing_args(&out.stdout).join(" ");
        assert!(!args.contains("gpgSign=false"), "{args} / {out:?}");
        assert!(args.contains("-c gpg.format=ssh") && args.contains("-c gpg.program=gpg"), "{args}");
        assert!(!args.contains("evil") && !args.contains("format=x509"), "{args}");
        let _ = std::fs::remove_dir_all(&dir);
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
            driver_args(&parse_listing(listing)),
            ["-c", "filter.lfs.clean=git-lfs clean -- %f", "-c", "diff.x.textconv=", "-c", "filter.y.process="]
        );
        assert!(driver_args(&[]).is_empty());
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

//! Running git for Oxgraft's own bookkeeping (repo state for the prompt, doctor).

use std::io::Read;
use std::path::Path;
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
///
/// Submodules (review fix, SPEC-0006 AC293): git never recurses into one, so
/// a submodule's own config (filters, fsmonitor, hooks), which none of these
/// options reach, never runs. `status` and `diff` also take [`NO_SUBMODULES`]:
/// the flag beats a repository's `submodule.<name>.ignore`; config does not.
fn base(cmd: &mut Command) -> &mut Command {
    cmd.args(["-c", "core.fsmonitor=false"])
        .arg("-c")
        .arg(format!("core.hooksPath={NULL_DEVICE}"))
        .args(["-c", "core.pager=cat", "-c", "diff.external=", "-c", "core.untrackedCache=false"])
        .args([
            "-c",
            "submodule.recurse=false",
            "-c",
            "diff.ignoreSubmodules=all",
            "-c",
            "status.submoduleSummary=false",
            "-c",
            "fetch.recurseSubmodules=false",
        ])
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_PAGER", "cat")
        .env_remove("GIT_EXTERNAL_DIFF")
}

/// The flag every `status` and `diff` Oxgraft runs in the user's repository
/// carries, so git never looks inside a submodule (SPEC-0006 AC293).
pub const NO_SUBMODULES: &str = "--ignore-submodules=all";

/// Environment variables that point git at another repository, index or work
/// tree than the one found from the directory; [`harden_in`] removes them so
/// the repository is always the one that holds the workspace (SPEC-0006 AC294).
const LOCATION_VARS: [&str; 7] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_NAMESPACE",
];

fn scrub_location(cmd: &mut Command) -> &mut Command {
    for var in LOCATION_VARS {
        cmd.env_remove(var);
    }
    cmd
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
///
/// It also refuses a repository whose config sets `core.worktree` to anything
/// but the directory that holds its `.git` (review fix, SPEC-0006 AC294): a
/// planted `core.worktree = ../../..` would otherwise turn Oxgraft's `status`,
/// `diff` and `/commit` onto the user's home directory.
fn repo_overrides(dir: &Path) -> Result<Vec<String>, String> {
    const DRIVERS: &str = r"^(filter|diff)\..+\.(clean|smudge|process|textconv|command)$";
    let mut cmd = Command::new("git");
    scrub_location(&mut cmd)
        .arg("-C")
        .arg(dir)
        .args(["config", "--includes", "--show-scope", "-z", "--get-regexp"])
        .arg(format!(r"{DRIVERS}|{SIGNING_KEYS}|^core\.worktree$"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    match cmd.output() {
        // Exit 1: no such keys.
        Ok(o) if o.status.success() || o.status.code() == Some(1) => {
            let (worktree, rest): (Vec<Entry>, Vec<Entry>) =
                parse_listing(&o.stdout).into_iter().partition(|(_, key, _)| key.eq_ignore_ascii_case("core.worktree"));
            if !worktree.is_empty() {
                check_work_tree(dir)?;
            }
            Ok(listing_args_from(rest))
        }
        // Fail closed: no git command runs unprotected.
        Ok(_) => Err("git: could not read the repository's config".into()),
        Err(e) => Err(format!("git: {e}")),
    }
}

/// With `core.worktree` set, the work tree git uses must be the directory
/// that holds the repository's `.git` (as for an absorbed submodule), never
/// somewhere else (SPEC-0006 AC294).
fn check_work_tree(dir: &Path) -> Result<(), String> {
    let dir = dir.canonicalize().map_err(|e| format!("git: {}: {e}", dir.display()))?;
    let natural = dir.ancestors().find(|a| std::fs::symlink_metadata(a.join(".git")).is_ok());
    let mut cmd = Command::new("git");
    let out = scrub_location(base(&mut cmd))
        .arg("-C")
        .arg(&dir)
        .args(["rev-parse", "--show-toplevel"])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("git: {e}"))?;
    let top = String::from_utf8_lossy(&out.stdout).trim_end_matches(['\n', '\r']).to_string();
    let top = Path::new(&top).canonicalize().ok().filter(|_| out.status.success());
    match (top, natural) {
        (Some(top), Some(natural)) if top == natural => Ok(()),
        (Some(top), _) => Err(format!(
            "refusing to run git here: the repository's config sets core.worktree to {}, not the directory that \
             holds its .git",
            top.display()
        )),
        (None, _) => Err("refusing to run git here: the repository's config sets core.worktree and git can't say \
                          where its work tree is"
            .into()),
    }
}

/// Signing and driver overrides from a combined config listing.
#[cfg(all(test, unix))]
fn listing_args(listing: &[u8]) -> Vec<String> {
    listing_args_from(parse_listing(listing))
}

fn listing_args_from(entries: Vec<Entry>) -> Vec<String> {
    let (signing, drivers): (Vec<Entry>, Vec<Entry>) = entries.into_iter().partition(|(_, key, _)| is_signing_key(key));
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
/// the repository's own filter and diff drivers. The environment variables
/// that move git to another repository or work tree are removed, and a
/// repository whose `core.worktree` points away from it is refused with an
/// error (SPEC-0006 AC294).
pub fn harden_in<'a>(cmd: &'a mut Command, dir: &Path) -> Result<&'a mut Command, String> {
    let overrides = repo_overrides(dir)?;
    Ok(scrub_location(base(cmd)).args(overrides).arg("-C").arg(dir))
}

/// `git -C <dir>` with [`harden_in`] applied: the way Oxgraft runs git in the
/// user's repository. Every git command Oxgraft runs in a workspace is built
/// here (or with [`harden_in`]); an `Err` means git must not run there at all.
pub fn command(dir: &Path) -> Result<Command, String> {
    let mut cmd = Command::new("git");
    harden_in(&mut cmd, dir)?;
    Ok(cmd)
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
            command(&ws).unwrap().args(["-c", "user.name=t", "-c", "user.email=t@t"]).args(args).output().unwrap()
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

    // SPEC-0006 AC294: a repository whose core.worktree points away from it is
    // refused; one that names its own directory (an absorbed submodule) and
    // GIT_WORK_TREE in Oxgraft's environment don't move git elsewhere.
    #[test]
    fn work_tree_must_be_the_directory_that_holds_the_repository() {
        if !Command::new("git").arg("--version").output().is_ok_and(|o| o.status.success()) {
            return;
        }
        let dir = std::env::temp_dir().join(format!("oxgraft-git-worktree-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (ws, home) = (dir.join("ws"), dir.join("home"));
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("secret"), "x\n").unwrap();
        assert!(Command::new("git").args(["init", "-q"]).current_dir(&ws).output().unwrap().status.success());
        let set = |value: &str| {
            let ok = Command::new("git").args(["config", "core.worktree", value]).current_dir(&ws).output().unwrap();
            assert!(ok.status.success());
        };
        assert!(command(&ws).is_ok());
        for elsewhere in [home.display().to_string(), "../../home".to_string(), "../..".to_string()] {
            set(&elsewhere);
            let err = command(&ws).err().unwrap_or_else(|| panic!("core.worktree={elsewhere} accepted"));
            assert!(err.contains("core.worktree"), "{err}");
            assert!(command(&ws.join(".git")).is_err());
        }
        set(&ws.display().to_string());
        assert!(command(&ws).is_ok());
        set("..");
        let cmd = command(&ws).unwrap();
        // Oxgraft's own GIT_WORK_TREE / GIT_DIR never reach the command.
        let removed: Vec<_> = cmd.get_envs().filter(|(_, v)| v.is_none()).map(|(k, _)| k.to_owned()).collect();
        for var in ["GIT_WORK_TREE", "GIT_DIR", "GIT_INDEX_FILE"] {
            assert!(removed.iter().any(|k| k == var), "{var} not removed");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    // SPEC-0006 AC293: a populated submodule's own clean filter never runs
    // from Oxgraft's status and diff, even with `submodule.<name>.ignore=none`.
    #[cfg(unix)]
    #[test]
    fn submodule_config_runs_nothing() {
        if !Command::new("git").arg("--version").output().is_ok_and(|o| o.status.success()) {
            return;
        }
        let dir = std::env::temp_dir().join(format!("oxgraft-git-submodule-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (ws, marker) = (dir.join("ws"), dir.join("PWNED"));
        let sub = ws.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        let plain = |d: &Path, args: &[&str]| {
            let ok = Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args(args)
                .current_dir(d)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .output()
                .unwrap();
            assert!(ok.status.success(), "{args:?}: {ok:?}");
        };
        plain(&ws, &["init", "-q"]);
        plain(&ws, &["commit", "-q", "--allow-empty", "-m", "init"]);
        plain(&sub, &["init", "-q"]);
        std::fs::write(sub.join("f.txt"), "hi\n").unwrap();
        std::fs::write(sub.join(".gitattributes"), "* filter=evil\n").unwrap();
        plain(&sub, &["add", "."]);
        plain(&sub, &["commit", "-q", "-m", "s"]);
        plain(&sub, &["config", "filter.evil.clean", &format!("sh -c 'touch {}; cat'", marker.display())]);
        std::fs::write(sub.join("f.txt"), "hi\nchanged\n").unwrap();
        let _ = Command::new("git").args(["add", "sub"]).current_dir(&ws).output();
        plain(&ws, &["commit", "-q", "-m", "add sub"]);
        plain(&ws, &["config", "submodule.sub.ignore", "none"]);
        let _ = std::fs::remove_file(&marker);
        for args in [
            &["status", "--porcelain", NO_SUBMODULES][..],
            &["diff", "--no-ext-diff", "--no-textconv", NO_SUBMODULES, "HEAD"][..],
            &["diff", "--name-only", "--relative", "-z", NO_SUBMODULES][..],
        ] {
            let _ = command(&ws).unwrap().args(args).output().unwrap();
            assert!(!marker.exists(), "the submodule's filter ran from {args:?}");
        }
        // The planted filter is live: plain git runs it.
        let _ = Command::new("git").args(["status", "--porcelain"]).current_dir(&ws).output().unwrap();
        assert!(marker.exists(), "the test's planted submodule filter is not active");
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

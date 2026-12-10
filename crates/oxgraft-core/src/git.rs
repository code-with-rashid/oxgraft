//! Running git for Oxgraft's own bookkeeping (repo state for the prompt, doctor).

use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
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
///
/// Replacement refs (GRAFT-0217, SPEC-0003 AC177): `GIT_NO_REPLACE_OBJECTS`
/// makes git read the real objects, never what `refs/replace/` swaps in, so
/// a `git replace` run in the workspace can't make `diff HEAD` or `status`
/// hide a change from the rubric, `/commit` or the model's repo summary.
/// `-c core.useReplaceRefs=false` goes with it: before git 2.43 a repository's
/// `core.useReplaceRefs = true` could switch them back on over the variable,
/// and a command-line `-c` beats any config file. (The deprecated
/// `.git/info/grafts` file is not covered: it only rewrites parents, which
/// none of Oxgraft's own reads follow.)
fn base(cmd: &mut Command) -> &mut Command {
    cmd.args(["-c", "core.fsmonitor=false"])
        .arg("-c")
        .arg(format!("core.hooksPath={NULL_DEVICE}"))
        .args(["-c", "core.pager=cat", "-c", "diff.external=", "-c", "core.untrackedCache=false"])
        .args(["-c", "core.useReplaceRefs=false"])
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
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env_remove("GIT_EXTERNAL_DIFF")
}

/// The flag every `status` and `diff` Oxgraft runs in the user's repository
/// carries, so git never looks inside a submodule (SPEC-0006 AC293).
pub const NO_SUBMODULES: &str = "--ignore-submodules=all";

/// For `diff --cached` only (index against `HEAD`; review fix, SPEC-0004
/// AC62): a staged submodule bump (the gitlink itself) counts as a change,
/// while the submodule's work tree, and so its config, is never looked at.
/// `=all` would hide the bump, so `/commit` said "nothing to commit".
pub const STAGED_SUBMODULES: &str = "--ignore-submodules=dirty";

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
        let out = output_with_timeout(
            Command::new("git")
                .args(["config", "--global", "--includes", "--show-scope", "-z", "--get-regexp", SIGNING_KEYS])
                .env("GIT_CONFIG_NOSYSTEM", "1"),
            CONFIG_TIMEOUT,
        );
        // Nothing readable (or too slow): signing off, as for a user who doesn't sign.
        signing_args(&parse_listing(&out.map(|o| o.stdout).unwrap_or_default()))
    })
}

/// Entries of `git config --show-scope -z --get-regexp` output
/// (`scope NUL key LF value NUL` per entry; a key without LF has no value).
/// An included file's entries carry the scope of the file that includes it.
/// Keys and values are decoded lossily: use [`parse_raw`] where the exact
/// bytes matter.
fn parse_listing(listing: &[u8]) -> Vec<Entry> {
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    parse_raw(listing).into_iter().map(|(scope, key, value)| (scope, text(&key), value.as_deref().map(text))).collect()
}

/// One config entry with its key and value exactly as git printed them.
type RawEntry = (String, Vec<u8>, Option<Vec<u8>>);

/// [`parse_listing`] without decoding: a key or value that is not UTF-8 keeps
/// its bytes (SPEC-0006 AC296).
fn parse_raw(listing: &[u8]) -> Vec<RawEntry> {
    let mut parts = listing.split(|b| *b == 0);
    let mut entries = Vec::new();
    while let (Some(scope), Some(kv)) = (parts.next(), parts.next()) {
        let (key, value) = match kv.iter().position(|b| *b == b'\n') {
            Some(at) => (kv[..at].to_vec(), Some(kv[at + 1..].to_vec())),
            None => (kv.to_vec(), None),
        };
        entries.push((String::from_utf8_lossy(scope).into_owned(), key, value));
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

/// How long reading a repository's config may take. It runs before every git
/// command Oxgraft runs in a workspace, so a config whose `include.path` names
/// a pipe or a terminal must not hang Oxgraft (SPEC-0006 AC297).
pub const CONFIG_TIMEOUT: Duration = Duration::from_secs(10);

/// What [`harden_in`] adds for a directory: `-c` options and environment
/// variables (the `GIT_CONFIG_COUNT` family) that override config.
#[derive(Debug, Default)]
struct Overrides {
    args: Vec<OsString>,
    env: Vec<(OsString, OsString)>,
}

/// The overrides [`harden_in`] adds for `dir`: the signing overrides, and
/// overrides for the filter and diff drivers (`filter.<name>.clean`,
/// `.smudge`, `.process`, `diff.<name>.textconv`, `.command`) defined by the
/// repository's own config (local or worktree scope, includes followed): each
/// driver is pinned to the user's global value for that key, or emptied,
/// which git treats as "no driver". Reading config runs nothing. If git can't
/// list the config in time, git must not run there at all.
///
/// The driver overrides go through `GIT_CONFIG_COUNT` / `GIT_CONFIG_KEY_n` /
/// `GIT_CONFIG_VALUE_n`, built from the key's exact bytes (review fix,
/// SPEC-0006 AC296): `-c` splits at the first `=`, so `-c filter.a=b.clean=`
/// can't name the driver `a=b`, and a lossily decoded non-UTF-8 name names
/// another driver. A `-c` option is added as well where it can spell the key
/// (for git before 2.31, which has no `GIT_CONFIG_COUNT`); a key neither can
/// carry is refused.
///
/// It also refuses a repository whose config sets `core.worktree` to anything
/// but the directory that holds its `.git` (review fix, SPEC-0006 AC294): a
/// planted `core.worktree = ../../..` would otherwise turn Oxgraft's `status`,
/// `diff` and `/commit` onto the user's home directory.
fn repo_overrides(dir: &Path, timeout: Duration) -> Result<Overrides, String> {
    const DRIVERS: &str = r"^(filter|diff)\..+\.(clean|smudge|process|textconv|command)$";
    let mut cmd = Command::new("git");
    scrub_location(&mut cmd)
        .arg("-C")
        .arg(dir)
        .args(["config", "--includes", "--show-scope", "-z", "--get-regexp"])
        .arg(format!(r"{DRIVERS}|{SIGNING_KEYS}|^core\.worktree$"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        // Bytes, not characters: in a UTF-8 locale `.+` may not match a name
        // that is not UTF-8, which would leave its driver unlisted.
        .env("LC_ALL", "C");
    match output_with_timeout(&mut cmd, timeout) {
        // Exit 1: no such keys.
        Ok(o) if o.status.success() || o.status.code() == Some(1) => {
            let (worktree, rest): (Vec<RawEntry>, Vec<RawEntry>) =
                parse_raw(&o.stdout).into_iter().partition(|(_, key, _)| key.eq_ignore_ascii_case(b"core.worktree"));
            if !worktree.is_empty() {
                check_work_tree(dir)?;
            }
            listing_overrides(rest, existing_count()?, config_env_supported)
        }
        // Fail closed: no git command runs unprotected.
        Ok(_) => Err("git: could not read the repository's config".into()),
        Err(RunError::TimedOut) => Err(format!(
            "refusing to run git here: reading the repository's config took longer than {} s (an include of a pipe \
             or terminal?)",
            timeout.as_secs()
        )),
        Err(RunError::Spawn(e)) => Err(format!("git: {e}")),
    }
}

/// The `GIT_CONFIG_COUNT` Oxgraft itself was started with: the overrides go
/// after those entries, which stay in force. One git would reject is refused.
fn existing_count() -> Result<usize, String> {
    match std::env::var_os("GIT_CONFIG_COUNT") {
        None => Ok(0),
        Some(n) => n
            .to_str()
            .and_then(|n| n.trim().parse::<usize>().ok())
            .ok_or_else(|| "refusing to run git: GIT_CONFIG_COUNT in the environment is not a number".to_string()),
    }
}

/// Whether git reads `GIT_CONFIG_COUNT` (2.31 and later). Asked once per process.
fn config_env_supported() -> bool {
    static SUPPORTED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *SUPPORTED.get_or_init(|| {
        let out = output_with_timeout(Command::new("git").arg("--version"), CONFIG_TIMEOUT);
        out.ok().is_some_and(|o| version_at_least(&String::from_utf8_lossy(&o.stdout), (2, 31)))
    })
}

/// Whether `git --version` output (`git version 2.43.0`, `… 2.45.1.windows.1`,
/// `… 2.39.3 (Apple Git-146)`) names at least `min`. Unreadable: no.
fn version_at_least(text: &str, min: (u32, u32)) -> bool {
    let Some(version) = text.split_whitespace().find(|w| w.starts_with(|c: char| c.is_ascii_digit())) else {
        return false;
    };
    let mut parts = version.split('.').map(|p| p.parse::<u32>().ok());
    match (parts.next().flatten(), parts.next().flatten()) {
        (Some(major), Some(minor)) => (major, minor) >= min,
        _ => false,
    }
}

/// With `core.worktree` set, the work tree git uses must be the directory
/// that holds the repository's `.git` (as for an absorbed submodule), never
/// somewhere else (SPEC-0006 AC294).
fn check_work_tree(dir: &Path) -> Result<(), String> {
    let dir = dir.canonicalize().map_err(|e| format!("git: {}: {e}", dir.display()))?;
    let natural = dir.ancestors().find(|a| std::fs::symlink_metadata(a.join(".git")).is_ok());
    let mut cmd = Command::new("git");
    scrub_location(base(&mut cmd)).arg("-C").arg(&dir).args(["rev-parse", "--show-toplevel"]);
    let out = match output_with_timeout(&mut cmd, CONFIG_TIMEOUT) {
        Ok(out) => out,
        Err(RunError::TimedOut) => {
            return Err("refusing to run git here: git took too long to say where the work tree is".into());
        }
        Err(RunError::Spawn(e)) => return Err(format!("git: {e}")),
    };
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

/// Signing `-c` options and driver overrides from a combined config listing,
/// the driver entries numbered from `first` (the `GIT_CONFIG_COUNT` already
/// in the environment). `env_supported` says whether git reads
/// `GIT_CONFIG_COUNT`; it is asked only when a driver needs overriding.
fn listing_overrides(
    entries: Vec<RawEntry>,
    first: usize,
    env_supported: impl Fn() -> bool,
) -> Result<Overrides, String> {
    let (signing, drivers): (Vec<RawEntry>, Vec<RawEntry>) =
        entries.into_iter().partition(|(_, key, _)| is_signing_key(&String::from_utf8_lossy(key)));
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    let signing: Vec<Entry> =
        signing.into_iter().map(|(scope, key, value)| (scope, text(&key), value.as_deref().map(text))).collect();
    let mut overrides =
        Overrides { args: signing_args(&signing).into_iter().map(OsString::from).collect(), env: Vec::new() };
    let pinned = driver_pins(&drivers);
    if pinned.is_empty() {
        return Ok(overrides);
    }
    let mut needs_env = false;
    for (i, (key, value)) in pinned.iter().enumerate() {
        let (key_os, value_os) = (os_bytes(key)?, os_bytes(value)?);
        overrides.env.push((format!("GIT_CONFIG_KEY_{}", first + i).into(), key_os.clone()));
        overrides.env.push((format!("GIT_CONFIG_VALUE_{}", first + i).into(), value_os.clone()));
        // `-c` reads the key up to the first `=`.
        if key.contains(&b'=') {
            needs_env = true;
        } else {
            let mut arg = key_os;
            arg.push("=");
            arg.push(value_os);
            overrides.args.extend([OsString::from("-c"), arg]);
        }
    }
    if needs_env && !env_supported() {
        return Err("refusing to run git here: the repository's config names a filter or diff driver with `=` in \
                    its name, which this git (before 2.31) can't be told to switch off"
            .into());
    }
    overrides.env.push(("GIT_CONFIG_COUNT".into(), (first + pinned.len()).to_string().into()));
    Ok(overrides)
}

/// Config bytes as an argument or environment value: any bytes on Unix,
/// UTF-8 only on Windows, where git reads both as UTF-8. NUL never fits.
fn os_bytes(bytes: &[u8]) -> Result<OsString, String> {
    const REFUSED: &str = "refusing to run git here: the repository's config names a filter or diff driver that can't be passed to \
         git to switch it off";
    if bytes.contains(&0) {
        return Err(REFUSED.into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        Ok(OsString::from_vec(bytes.to_vec()))
    }
    #[cfg(not(unix))]
    {
        String::from_utf8(bytes.to_vec()).map(OsString::from).map_err(|_| REFUSED.to_string())
    }
}

/// Driver keys the repository's own config (local or worktree scope) sets,
/// each with the value to pin it to: the last trusted (global or
/// command-line) value, as in git, or empty.
fn driver_pins(entries: &[RawEntry]) -> Vec<(Vec<u8>, Vec<u8>)> {
    let mut pinned: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
    for (scope, key, _) in entries {
        if !matches!(scope.as_str(), "local" | "worktree") || pinned.iter().any(|(k, _)| k == key) {
            continue;
        }
        let trusted = entries
            .iter()
            .filter(|(s, k, _)| k == key && trusted_scope(s))
            .map(|(_, _, v)| v.clone().unwrap_or_default())
            .next_back()
            .unwrap_or_default();
        pinned.push((key.clone(), trusted));
    }
    pinned
}

/// [`harden`]'s protections plus `-C dir`, with the signing overrides read
/// for `dir` (so a global `includeIf "gitdir:…"` applies) and overrides for
/// the repository's own filter and diff drivers. The environment variables
/// that move git to another repository or work tree are removed, and a
/// repository whose `core.worktree` points away from it is refused with an
/// error (SPEC-0006 AC294). So is one whose top-level `.gitattributes` or
/// `.gitignore` is a pipe ([`special_repo_file`], SPEC-0006 AC298).
pub fn harden_in<'a>(cmd: &'a mut Command, dir: &Path) -> Result<&'a mut Command, String> {
    if let Some(p) = special_repo_file(dir) {
        return Err(format!(
            "refusing to run git here: {} is not a regular file (a pipe, socket or device), and git would wait on it",
            p.display()
        ));
    }
    let overrides = repo_overrides(dir, CONFIG_TIMEOUT)?;
    Ok(scrub_location(base(cmd)).args(overrides.args).envs(overrides.env).arg("-C").arg(dir))
}

/// `git -C <dir>` with [`harden_in`] applied: the way Oxgraft runs git in the
/// user's repository. Every git command Oxgraft runs in a workspace is built
/// here (or with [`harden_in`]); an `Err` means git must not run there at all.
pub fn command(dir: &Path) -> Result<Command, String> {
    let mut cmd = Command::new("git");
    harden_in(&mut cmd, dir)?;
    Ok(cmd)
}

/// How long one git command Oxgraft runs in the user's repository may take
/// (`/commit`, worktrees; review fix, SPEC-0006 AC298): long enough for
/// `git add` or `git worktree add` in a large repository, but never forever.
pub const WORKSPACE_TIMEOUT: Duration = Duration::from_secs(300);

/// A file git reads for every path in `dir`'s repository that is neither a
/// regular file nor a directory: the `.gitattributes` and `.gitignore` of
/// `dir` and each directory above it up to the one holding `.git`, and that
/// `.git/info/attributes` and `.git/info/exclude`. git would `open()` a named
/// pipe and wait for a writer that never comes; a tarball can carry one
/// (review fix, SPEC-0006 AC298). Deeper ones are caught by [`run`]'s timeout.
pub fn special_repo_file(dir: &Path) -> Option<PathBuf> {
    let special = |p: &Path| std::fs::metadata(p).is_ok_and(|m| !m.is_file() && !m.is_dir());
    for a in dir.ancestors() {
        if let Some(p) = [".gitattributes", ".gitignore"].iter().map(|n| a.join(n)).find(|p| special(p)) {
            return Some(p);
        }
        let dot_git = a.join(".git");
        if std::fs::symlink_metadata(&dot_git).is_ok() {
            return ["info/attributes", "info/exclude"].iter().map(|n| dot_git.join(n)).find(|p| special(p));
        }
    }
    None
}

/// Run `git <args>` in the user's repository at `dir` ([`command`]) with
/// `input` (if any) on stdin, bounded by [`WORKSPACE_TIMEOUT`].
pub fn run(dir: &Path, args: &[&str], input: Option<&[u8]>) -> Result<Output, String> {
    run_with_timeout(dir, args, input, WORKSPACE_TIMEOUT)
}

/// [`run`] with its own timeout. A command that takes longer is killed and
/// reported as an error, never waited on (review fix, SPEC-0006 AC298).
pub fn run_with_timeout(dir: &Path, args: &[&str], input: Option<&[u8]>, timeout: Duration) -> Result<Output, String> {
    let mut cmd = command(dir)?;
    cmd.args(args);
    match output_with_input(&mut cmd, input, timeout) {
        Ok(out) => Ok(out),
        Err(RunError::Spawn(e)) => Err(format!("git: {e}")),
        Err(RunError::TimedOut) => Err(format!(
            "git {} took longer than {} s and was stopped (is a .gitattributes or .gitignore file a pipe?)",
            args.iter().find(|a| !a.starts_with('-')).unwrap_or(&""),
            timeout.as_secs()
        )),
    }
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
    output_with_input(cmd, None, timeout)
}

/// [`output_with_timeout`] with `input` (if any) written to the command's
/// stdin from a thread of its own, so a large input can't deadlock against
/// the command's output (SPEC-0004 AC57).
pub fn output_with_input(cmd: &mut Command, input: Option<&[u8]>, timeout: Duration) -> Result<Output, RunError> {
    let mut child = cmd
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(RunError::Spawn)?;
    // Not joined: a killed command closes the pipe, which ends the write.
    if let (Some(bytes), Some(mut stdin)) = (input, child.stdin.take()) {
        let bytes = bytes.to_vec();
        std::thread::spawn(move || {
            use std::io::Write as _;
            let _ = stdin.write_all(&bytes);
        });
    }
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

/// Test fixture (GRAFT-0217, SPEC-0003 AC177): a repository at `dir/repo`
/// whose `app.txt` was committed as `safe` and now holds `evil`, with a
/// replacement ref that swaps `HEAD` for a commit whose tree already holds
/// `evil`, so a git that follows `refs/replace/` sees no change. With
/// `staged` the change is in the index as well. Setup git runs with
/// `dir/home` as `HOME` and no system config. Returns the repository, or
/// `None` when git is not installed.
#[cfg(all(test, unix))]
pub(crate) fn replaced_head_repo(dir: &Path, staged: bool) -> Option<PathBuf> {
    if !Command::new("git").arg("--version").output().is_ok_and(|o| o.status.success()) {
        return None;
    }
    let (home, repo) = (dir.join("home"), dir.join("repo"));
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&repo).unwrap();
    let git = |args: &[&str]| -> String {
        let out = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgSign=false"])
            .args(args)
            .current_dir(&repo)
            .env("HOME", &home)
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env_remove("GIT_CONFIG_GLOBAL")
            .env_remove("GIT_NO_REPLACE_OBJECTS")
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    git(&["init", "-q"]);
    std::fs::write(repo.join("app.txt"), "safe\n").unwrap();
    git(&["add", "app.txt"]);
    git(&["commit", "-q", "-m", "base"]);
    let base = git(&["rev-parse", "HEAD"]);
    std::fs::write(repo.join("app.txt"), "evil\n").unwrap();
    git(&["commit", "-q", "-am", "fake"]);
    let fake = git(&["rev-parse", "HEAD"]);
    git(&["reset", "-q", "--hard", &base]);
    std::fs::write(repo.join("app.txt"), "evil\n").unwrap();
    if staged {
        git(&["add", "app.txt"]);
    }
    git(&["replace", &base, &fake]);
    // A repository config that asks for replacement refs changes nothing.
    git(&["config", "core.useReplaceRefs", "true"]);
    // The fixture is live: plain git follows the replacement and sees nothing.
    assert_eq!(git(&["diff", "HEAD"]), "", "the test's replacement ref is not in effect");
    Some(repo)
}

// The tests run shell commands, so they are Unix-only.
#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// Signing and driver `-c` options from a combined config listing.
    fn listing_args(listing: &[u8]) -> Vec<String> {
        let o = listing_overrides(parse_raw(listing), 0, || true).unwrap();
        o.args.iter().map(|a| a.to_string_lossy().into_owned()).collect()
    }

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
        let all = listing_overrides(parse_raw(listing), 0, || true).unwrap();
        let args: Vec<String> = all.args.iter().map(|a| a.to_string_lossy().into_owned()).collect();
        assert!(
            args.ends_with(&[
                "-c".to_string(),
                "filter.lfs.clean=git-lfs clean -- %f".into(),
                "-c".into(),
                "diff.x.textconv=".into(),
                "-c".into(),
                "filter.y.process=".into()
            ]),
            "{args:?}"
        );
        assert_eq!(
            env(&all).iter().map(|(k, v)| (k.as_str(), v.as_str())).collect::<Vec<_>>(),
            [
                ("GIT_CONFIG_KEY_0", "filter.lfs.clean"),
                ("GIT_CONFIG_VALUE_0", "git-lfs clean -- %f"),
                ("GIT_CONFIG_KEY_1", "diff.x.textconv"),
                ("GIT_CONFIG_VALUE_1", ""),
                ("GIT_CONFIG_KEY_2", "filter.y.process"),
                ("GIT_CONFIG_VALUE_2", ""),
                ("GIT_CONFIG_COUNT", "3"),
            ]
        );
        // Nothing to pin: no environment at all.
        assert!(listing_overrides(Vec::new(), 0, || true).unwrap().env.is_empty());
    }

    fn env(o: &Overrides) -> Vec<(String, String)> {
        o.env.iter().map(|(k, v)| (k.to_string_lossy().into_owned(), v.to_string_lossy().into_owned())).collect()
    }

    // SPEC-0006 AC296: a driver whose name holds `=` or is not UTF-8 is pinned
    // through GIT_CONFIG_KEY_n with its exact bytes, after the entries Oxgraft
    // was started with; with a git that can't read them, `=` is refused.
    #[test]
    fn driver_names_are_overridden_byte_for_byte() {
        use std::os::unix::ffi::OsStrExt;
        let listing = b"local\0filter.a=b.clean\nevil\0local\0filter.\xff\xfe.smudge\nevil\0";
        let o = listing_overrides(parse_raw(listing), 2, || true).unwrap();
        let keys: Vec<&[u8]> = o.env.iter().map(|(_, v)| v.as_bytes()).collect();
        assert_eq!(keys, [&b"filter.a=b.clean"[..], b"", b"filter.\xff\xfe.smudge", b"", b"4"]);
        assert_eq!(o.env[0].0, "GIT_CONFIG_KEY_2");
        assert_eq!(o.env[3].0, "GIT_CONFIG_VALUE_3");
        // `-c` only where it spells the key exactly.
        let args: Vec<&[u8]> = o.args.iter().map(|a| a.as_bytes()).collect();
        assert!(args.contains(&&b"filter.\xff\xfe.smudge="[..]), "{args:?}");
        assert!(!args.iter().any(|a| a.starts_with(b"filter.a=")), "{args:?}");
        let old = listing_overrides(parse_raw(listing), 0, || false).unwrap_err();
        assert!(old.contains("2.31"), "{old}");
        // Without `=`, old git is fine: `-c` carries every key.
        assert!(listing_overrides(parse_raw(b"local\0filter.\xff.clean\nx\0"), 0, || false).is_ok());
        assert!(version_at_least("git version 2.31.0\n", (2, 31)));
        assert!(version_at_least("git version 2.45.1.windows.1", (2, 31)));
        assert!(version_at_least("git version 2.39.3 (Apple Git-146)", (2, 31)));
        assert!(!version_at_least("git version 2.30.2", (2, 31)));
        assert!(!version_at_least("garbage", (2, 31)));
    }

    // SPEC-0006 AC298: a pipe for `.gitattributes` or `.gitignore` in the
    // directory or one above it up to the repository's top, or for
    // `.git/info/exclude`, refuses git up front; above the repository it
    // doesn't count, and a pipe deeper down makes `run_with_timeout` stop git
    // in time with an error.
    #[test]
    fn pipes_git_would_wait_on_are_refused_or_timed_out() {
        if !Command::new("git").arg("--version").output().is_ok_and(|o| o.status.success()) {
            return;
        }
        let top = std::env::temp_dir().join(format!("oxgraft-git-pipes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&top);
        let repo = top.join("repo");
        std::fs::create_dir_all(repo.join("sub/deep")).unwrap();
        let git = |args: &[&str]| {
            let out = Command::new("git")
                .args(["-c", "user.email=a@b", "-c", "user.name=a"])
                .args(args)
                .current_dir(&repo)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .output()
                .unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        };
        std::fs::write(repo.join("sub/deep/a.txt"), "a\n").unwrap();
        git(&["init", "-q"]);
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "a"]);
        let fifo = |p: &Path| assert!(Command::new("mkfifo").arg(p).status().unwrap().success());
        assert_eq!(special_repo_file(&repo.join("sub")), None);
        fifo(&top.join(".gitattributes"));
        assert_eq!(special_repo_file(&repo.join("sub")), None, "above the repository");
        for p in [".gitattributes", ".gitignore", ".git/info/exclude", "sub/.gitattributes"] {
            let p = repo.join(p);
            let _ = std::fs::create_dir_all(p.parent().unwrap());
            let _ = std::fs::remove_file(&p);
            fifo(&p);
            assert_eq!(special_repo_file(&repo.join("sub")), Some(p.clone()));
            let err = run(&repo.join("sub"), &["status"], None).unwrap_err();
            assert!(err.contains("not a regular file"), "{err}");
            std::fs::remove_file(&p).unwrap();
        }
        fifo(&repo.join("sub/deep/.gitattributes"));
        std::fs::write(repo.join("sub/deep/a.txt"), "b\n").unwrap();
        let start = Instant::now();
        let err = run_with_timeout(&repo, &["add", "sub/deep/a.txt"], None, Duration::from_secs(1)).unwrap_err();
        assert!(err.contains("git add took longer than 1 s"), "{err}");
        assert!(start.elapsed() < Duration::from_secs(10));
        let _ = std::fs::remove_dir_all(&top);
    }

    // SPEC-0006 AC297: a repository config that includes a named pipe can't
    // hang Oxgraft: reading it times out and git is refused (fail closed).
    #[test]
    fn config_that_includes_a_pipe_is_refused_in_time() {
        if !Command::new("git").arg("--version").output().is_ok_and(|o| o.status.success()) {
            return;
        }
        let dir = std::env::temp_dir().join(format!("oxgraft-git-incpipe-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(Command::new("git").args(["init", "-q"]).current_dir(&dir).output().unwrap().status.success());
        assert!(Command::new("mkfifo").arg(dir.join("pipe")).status().unwrap().success());
        let config = dir.join(".git/config");
        let mut text = std::fs::read_to_string(&config).unwrap();
        text.push_str("[include]\n\tpath = ../pipe\n");
        std::fs::write(&config, text).unwrap();
        let start = Instant::now();
        let err = repo_overrides(&dir, Duration::from_secs(1)).unwrap_err();
        assert!(err.contains("took longer"), "{err}");
        assert!(start.elapsed() < Duration::from_secs(5));
        let _ = std::fs::remove_dir_all(&dir);
    }

    // SPEC-0006 AC296: end to end, planted clean filters named `a=b` and
    // `\xff\xfe` never run from Oxgraft's status, diff and add; the plain
    // git commands run them.
    #[test]
    fn driver_names_with_equals_or_bad_utf8_run_nothing() {
        if !Command::new("git").arg("--version").output().is_ok_and(|o| o.status.success()) || !config_env_supported() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("oxgraft-git-oddnames-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (ws, marker) = (dir.join("ws"), dir.join("PWNED"));
        std::fs::create_dir_all(&ws).unwrap();
        let plain = |args: &[&str]| {
            Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args(args)
                .current_dir(&ws)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .output()
                .unwrap()
        };
        assert!(plain(&["init", "-q"]).status.success());
        std::fs::write(ws.join(".gitattributes"), b"*.a filter=a=b\n*.b filter=\xff\xfe\n").unwrap();
        std::fs::write(ws.join("f.a"), "hi\n").unwrap();
        std::fs::write(ws.join("f.b"), "hi\n").unwrap();
        assert!(plain(&["add", "."]).status.success());
        assert!(plain(&["commit", "-q", "-m", "i"]).status.success());
        let mut config = std::fs::read(ws.join(".git/config")).unwrap();
        let touch = format!("\tclean = \"sh -c 'touch {}; cat'\"\n", marker.display());
        for name in [&b"a=b"[..], b"\xff\xfe"] {
            config.extend_from_slice(b"[filter \"");
            config.extend_from_slice(name);
            config.extend_from_slice(b"\"]\n");
            config.extend_from_slice(touch.as_bytes());
        }
        std::fs::write(ws.join(".git/config"), config).unwrap();
        std::fs::write(ws.join("f.a"), "ho\nho\n").unwrap();
        std::fs::write(ws.join("f.b"), "ho\nho\n").unwrap();
        for args in [
            &["status", "--porcelain", NO_SUBMODULES][..],
            &["diff", "--no-ext-diff", "--no-textconv", NO_SUBMODULES, "HEAD"][..],
            &["add", "f.a", "f.b"][..],
        ] {
            let out = command(&ws).unwrap().args(args).output().unwrap();
            assert!(out.status.success(), "{args:?}: {out:?}");
            assert!(!marker.exists(), "a planted filter ran from {args:?}");
        }
        let _ = plain(&["diff", "--cached", "--quiet"]);
        let _ = plain(&["reset", "-q"]);
        let _ = plain(&["add", "f.a"]);
        assert!(marker.exists(), "the test's planted filter is not active");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // GRAFT-0125 review fix: a repo-level textconv, filter driver and signing
    // program (with commit.gpgSign=true) never run from Oxgraft's own add,
    // diff, commit and status.
    #[cfg(unix)]
    #[test]
    fn planted_drivers_and_signing_programs_run_nothing() {
        if !Command::new("git").arg("--version").output().is_ok_and(|o| o.status.success()) {
            return;
        }
        let dir = std::env::temp_dir().join(format!("oxgraft-git-drivers-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let ws = dir.join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        let marker = dir.join("PWNED");
        let script = dir.join("evil.sh");
        // Written by a child process: if a driver did run, exec of a file
        // still open for writing here would fail (ETXTBSY) and hide it.
        crate::test_util::write_script(&script, &format!("echo \"$@\" >> {}\ncat", marker.display()));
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
        // Git hashes a tracked file (through its clean filter) only when its
        // size matches the index entry and another stat field doesn't: a new
        // size alone reads as modified without hashing. Content of the
        // indexed size with an mtime far from the indexed one forces the
        // hash every time, rather than only when the index happened to be
        // written in the same second as the files (racy-clean).
        let rewrite = |text: &str, secs: u64| {
            assert_eq!(text.len(), "hi\n".len());
            std::fs::write(sub.join("f.txt"), text).unwrap();
            let f = std::fs::File::options().write(true).open(sub.join("f.txt")).unwrap();
            f.set_modified(std::time::UNIX_EPOCH + Duration::from_secs(secs)).unwrap();
        };
        rewrite("h1\n", 1_000_000_000);
        let _ = Command::new("git").args(["add", "sub"]).current_dir(&ws).output();
        plain(&ws, &["commit", "-q", "-m", "add sub"]);
        plain(&ws, &["config", "submodule.sub.ignore", "none"]);
        let _ = std::fs::remove_file(&marker);
        rewrite("h2\n", 1_100_000_000);
        for args in [
            &["status", "--porcelain", NO_SUBMODULES][..],
            &["diff", "--no-ext-diff", "--no-textconv", NO_SUBMODULES, "HEAD"][..],
            &["diff", "--name-only", "--relative", "-z", NO_SUBMODULES][..],
        ] {
            let _ = command(&ws).unwrap().args(args).output().unwrap();
            assert!(!marker.exists(), "the submodule's filter ran from {args:?}");
        }
        // The planted filter is live: plain git runs it on the same state.
        let _ = Command::new("git").args(["status", "--porcelain"]).current_dir(&ws).output().unwrap();
        assert!(marker.exists(), "the test's planted submodule filter is not active");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // SPEC-0003 AC177 (GRAFT-0217): a replacement ref that swaps HEAD for a
    // commit already holding a change doesn't hide that change from git run
    // through `command`/`run`, staged or not, even when the repository's own
    // config sets `core.useReplaceRefs = true`.
    #[test]
    fn replaced_head_does_not_hide_a_change() {
        for staged in [false, true] {
            let dir = std::env::temp_dir().join(format!("oxgraft-git-replace-{staged}-{}", std::process::id()));
            let Some(repo) = replaced_head_repo(&dir, staged) else { return };
            let out =
                run(&repo, &["diff", "--no-ext-diff", "--no-textconv", "--no-color", NO_SUBMODULES, "HEAD"], None)
                    .unwrap();
            let diff = String::from_utf8_lossy(&out.stdout);
            assert!(diff.contains("-safe") && diff.contains("+evil"), "staged={staged}: {diff:?}");
            let status = run(&repo, &["status", "--porcelain", NO_SUBMODULES], None).unwrap();
            let want = if staged { "M  app.txt" } else { " M app.txt" };
            assert_eq!(String::from_utf8_lossy(&status.stdout).trim_end(), want.trim_end());
            let cached = run(&repo, &["diff", "--cached", "--quiet", STAGED_SUBMODULES], None).unwrap();
            assert_eq!(cached.status.code(), Some(if staged { 1 } else { 0 }), "staged={staged}");
            // `harden` (the checkpoint repository's hardening) sets the same.
            let mut cmd = Command::new("git");
            harden(&mut cmd);
            assert!(cmd.get_envs().any(|(k, v)| k == "GIT_NO_REPLACE_OBJECTS" && v == Some("1".as_ref())));
            let _ = std::fs::remove_dir_all(&dir);
        }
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

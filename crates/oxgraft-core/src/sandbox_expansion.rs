//! Sandbox expansion on denial (GRAFT-0178, after Gemini CLI's sandbox
//! expansion; built from its docs only).
//!
//! When a sandboxed `bash` command fails because the OS sandbox refused a
//! write outside the writable roots or a network host, the tool reports what
//! was refused ([`oxgraft_seams::SandboxDenial`], ADR 0015). With the
//! `sandbox_expansion` trial on, core checks the first refused path or host
//! here and, if it is acceptable, asks a person whether to re-run that one
//! command with the sandbox expanded by exactly that path or host, once or
//! for the rest of the session. Fail closed: nothing is widened without a
//! person's yes (`--yes` never approves it), and protected paths, the home
//! directory, `/` and anything holding the workspace are refused with a
//! reason before anyone is asked.

use std::path::{Component, Path, PathBuf};

use oxgraft_seams::{Command, Confinement, Sandbox, SandboxDenial, Strategy, StrategyInfo};

/// Most refused entries looked at per command (the command chooses what its
/// stderr names, so a long list is noise or an attempt to flood the prompt).
const MAX_CANDIDATES: usize = 4;

/// Names never made writable, wherever they appear in a path or below a
/// directory grant: the sandbox's protected names (GRAFT-0133,
/// `READ_ONLY_DIRS`/`READ_ONLY_FILES` in `oxgraft-tools`' sandbox.rs, and
/// core's `protected_path`) plus key stores and `.github` (a grant holding
/// `.github` could create `.github/workflows`).
pub(crate) const PROTECTED_NAMES: &[&str] = &[
    ".git",
    ".github",
    ".oxgraft",
    ".agents",
    ".claude",
    ".codex",
    ".gemini",
    ".aws",
    ".ssh",
    ".gnupg",
    ".mcp.json",
    "AGENTS.md",
    "CLAUDE.md",
    "GEMINI.md",
];

/// Paths under these are never made writable: the kernel's and devices',
/// system configuration (`/etc`: cron, profile.d, sudoers), installed
/// programs and libraries, boot files, and system state that runs code
/// (cron spools, package databases). Review fix C1 (iteration 315).
const SYSTEM_DIRS: &[&str] = &[
    "/proc",
    "/sys",
    "/dev",
    "/etc",
    "/usr",
    "/bin",
    "/sbin",
    "/lib",
    "/lib32",
    "/lib64",
    "/libx32",
    "/boot",
    "/opt/homebrew",
    "/nix",
    "/snap",
    "/var/spool",
    "/var/lib",
    "/var/db",
    "/var/root",
    // Review fix C5 (iteration 328): runtime state, `/run/user/<uid>`
    // (`$XDG_RUNTIME_DIR`: systemd user units, sockets) included.
    "/run",
    "/var/run",
    "/Library",
    "/System",
    "/Applications",
];

/// Directories under the home directory never made writable (besides every
/// hidden one): macOS's and Windows' per-user configuration, launch agents
/// and application data. Review fix C1 (iteration 315).
const HOME_DIRS: &[&str] = &["Library", "AppData"];

/// Directories holding users' home directories: another user's home is
/// never made writable (its startup files run code when that user logs in).
/// Each is also checked as it resolves (Fedora Silverblue's `/home` is
/// `/var/home`), and nothing holding one is granted (review fix C5,
/// iteration 328).
const HOMES: &[&str] = &["/home", "/Users", "/var/home"];

/// The `sandbox_expansion` trial's settings (off when `AgentConfig` has none).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Settings {
    /// The user's home directory: it and its ancestors are never made
    /// writable, nor any hidden path or [`HOME_DIRS`] entry under it, nor
    /// other users' homes.
    pub home: Option<PathBuf>,
    /// More paths never made writable, nor any directory holding them:
    /// Oxgraft's data and config directories and every directory on `PATH`
    /// ([`Self::for_current_user`]; the CLI adds the user config directory).
    pub protected: Vec<PathBuf>,
}

impl Settings {
    /// Settings for the current user (`$HOME`, else `%USERPROFILE%`), with
    /// Oxgraft's own data and config directories protected.
    pub fn for_current_user() -> Self {
        Self::from_env(|k| std::env::var_os(k))
    }

    /// [`Self::for_current_user`] with the environment read through `var`.
    /// Review fix S2 (iteration 314): every location Oxgraft keeps data in
    /// (memory notes are injected into later sessions' prompts; checkpoints
    /// are restored by `/undo`) or reads config from is protected, on every
    /// platform and whatever variable overrides it now, so a grant can't
    /// plant something a later session picks up.
    pub fn from_env(var: impl Fn(&str) -> Option<std::ffi::OsString>) -> Self {
        let var = |k: &str| var(k).filter(|v| !v.is_empty()).map(PathBuf::from);
        let home = var("HOME").or_else(|| var("USERPROFILE"));
        let mut protected: Vec<PathBuf> = Vec::new();
        protected.extend(var("OXGRAFT_DATA_DIR"));
        // Review fix C5 (iteration 328): the runtime directory holds systemd
        // user units and sockets, wherever it is.
        protected.extend(var("XDG_RUNTIME_DIR"));
        for base in [var("XDG_DATA_HOME"), var("XDG_CONFIG_HOME"), var("LOCALAPPDATA"), var("APPDATA")] {
            protected.extend(base.map(|b| b.join("oxgraft")));
        }
        // Review fix M2 (iteration 339): the XDG base directories themselves
        // hold other programs' config and autostart entries (`git/config`,
        // `systemd/user`, `autostart`) that run unconfined. By default they
        // sit under hidden `~/.config` and `~/.local`, already refused; set
        // elsewhere (outside home, or not hidden) the whole directory, and
        // anything holding it, is protected. The cache directory too (review
        // fix 348): pre-commit runs hook code from `$XDG_CACHE_HOME/pre-commit`.
        for base in [var("XDG_CONFIG_HOME"), var("XDG_DATA_HOME"), var("XDG_STATE_HOME"), var("XDG_CACHE_HOME")] {
            protected.extend(base);
        }
        if let Some(home) = &home {
            for rel in [".local/share/oxgraft", ".config/oxgraft", "Library/Application Support/oxgraft"] {
                protected.push(home.join(rel));
            }
        }
        // Review fix C1 (iteration 315): a program planted in a directory on
        // PATH runs in place of the one a later command (or the user) names.
        if let Some(path) = var("PATH") {
            protected.extend(std::env::split_paths(&path));
        }
        protected.retain(|p| p.is_absolute());
        Self { home, protected }
    }

    /// Every path never made writable nor held by an expansion.
    fn never(&self) -> Vec<PathBuf> {
        self.protected.iter().map(|p| canonical_or_lexical(p)).collect()
    }
}

/// What one expansion allows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Grant {
    /// Writes to this canonical absolute path (a directory, or one file).
    Write(PathBuf),
    /// The egress proxy lets this `host` or `host:port` through.
    Host(String),
}

impl Grant {
    /// The protocol form (`expansion` in approval events): `write <path>` or
    /// `network <host[:port]>`.
    pub fn describe(&self) -> String {
        match self {
            Grant::Write(p) => format!("write {}", p.display()),
            Grant::Host(h) => format!("network {h}"),
        }
    }
}

/// An expansion the user is asked about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// The command line to re-run.
    pub command: String,
    /// What the sandbox refused, as the command reported it (a path or host).
    pub denied: String,
    /// What would be allowed: may be the refused path's directory, when the
    /// refused path doesn't exist yet.
    pub grant: Grant,
}

/// The user's answer to an expansion request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// Don't expand; the failed result stands.
    No,
    /// Re-run this command once with the expansion.
    Once,
    /// Re-run it, and keep the expansion for every command until the session
    /// ends (not saved: a resumed session starts without it).
    Session,
}

/// Expansions allowed for the rest of a session (never saved).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Grants {
    pub writable: Vec<String>,
    pub hosts: Vec<String>,
}

impl Grants {
    pub fn is_empty(&self) -> bool {
        self.writable.is_empty() && self.hosts.is_empty()
    }

    pub fn add(&mut self, grant: &Grant) {
        match grant {
            Grant::Write(p) => {
                let p = p.to_string_lossy().to_string();
                if !self.writable.contains(&p) {
                    self.writable.push(p);
                }
            }
            Grant::Host(h) => {
                if !self.hosts.contains(h) {
                    self.hosts.push(h.clone());
                }
            }
        }
    }
}

/// A sandbox widened by `grants`: a `Restricted` confinement gets the extra
/// writable paths and, without full network, the extra proxied hosts. An
/// unconfined sandbox stays unconfined. Keeps the inner strategy's identity.
pub struct Expanded<'a> {
    inner: &'a dyn Sandbox,
    grants: Grants,
}

impl std::fmt::Debug for Expanded<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Expanded").field("inner", &self.inner.info().id).field("grants", &self.grants).finish()
    }
}

impl<'a> Expanded<'a> {
    pub fn new(inner: &'a dyn Sandbox, grants: Grants) -> Self {
        Self { inner, grants }
    }
}

impl Strategy for Expanded<'_> {
    fn info(&self) -> &StrategyInfo {
        self.inner.info()
    }
}

impl Sandbox for Expanded<'_> {
    fn confinement(&self, command: &Command) -> Confinement {
        match self.inner.confinement(command) {
            Confinement::Restricted { mut writable, network, mut allowed_hosts } => {
                for w in &self.grants.writable {
                    if !writable.contains(w) {
                        writable.push(w.clone());
                    }
                }
                if !network {
                    for h in &self.grants.hosts {
                        if !allowed_hosts.contains(h) {
                            allowed_hosts.push(h.clone());
                        }
                    }
                }
                Confinement::Restricted { writable, network, allowed_hosts }
            }
            Confinement::None => Confinement::None,
        }
    }
}

/// `path` canonicalized, or (when it doesn't exist) with `.` and `..` resolved
/// lexically.
fn canonical_or_lexical(path: &Path) -> PathBuf {
    if let Ok(c) = path.canonicalize() {
        return c;
    }
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// The entry of [`PROTECTED_NAMES`] a file name is, case-folded where file
/// systems ignore case.
fn protected_name(name: &std::ffi::OsStr) -> Option<&'static str> {
    let fold = cfg!(any(target_os = "macos", windows));
    let name = name.to_string_lossy();
    PROTECTED_NAMES.iter().copied().find(|p| if fold { name.eq_ignore_ascii_case(p) } else { name == *p })
}

/// Whether a path contains one of [`PROTECTED_NAMES`] as a component.
fn has_protected_name(path: &Path) -> Option<String> {
    path.components().find_map(|c| protected_name(c.as_os_str())).map(str::to_string)
}

/// Whether `dir` is a git directory by its content, whatever its name: a bare
/// repository (`proj.git`), a `--separate-git-dir` or a linked worktree's
/// git directory. Git's own test is a `HEAD` file beside `objects` and `refs`
/// (or a `commondir` file); this is wider, failing closed: a `HEAD` file
/// beside any of `objects/`, `refs/`, `commondir`, `gitdir` or `config`.
/// Review fix S1 (iteration 325): such a directory holds hooks and a config
/// (`core.hooksPath`, `core.fsmonitor`) that run code unconfined the next
/// time git is used in it, and has no protected name to spot it by.
/// Review fix M1 (iteration 338): a `HEAD` that is a symlink (the old
/// symbolic-ref form git still accepts) counts too; links are never followed.
fn is_git_dir(dir: &Path) -> bool {
    let is_file = |n: &str| std::fs::symlink_metadata(dir.join(n)).is_ok_and(|m| m.is_file() || m.is_symlink());
    let is_dir = |n: &str| std::fs::symlink_metadata(dir.join(n)).is_ok_and(|m| m.is_dir());
    is_file("HEAD")
        && (is_dir("objects") || is_dir("refs") || is_file("commondir") || is_file("gitdir") || is_file("config"))
}

/// Why `dir` may not be granted because it is a git directory (S1).
fn git_dir_refusal(dir: &Path) -> String {
    format!(
        "`{}` is a git repository's internals (HEAD, objects, refs, hooks, config), a protected path",
        dir.display()
    )
}

/// Most entries looked at below a directory before it is granted.
const SCAN_LIMIT: usize = 10_000;

/// Review fix S1 (iteration 313): the sandbox keeps protected names read-only
/// only at the top of each writable root, so a directory is granted only when
/// nothing below it has a protected name (another repository's `.git`, a
/// `.github`, agent config, keys). Symlinks aren't followed (a write through
/// one lands where it leads, which the sandbox judges on its own). Fails
/// closed: an unreadable directory or more than [`SCAN_LIMIT`] entries
/// refuses the grant.
fn scan_for_protected(dir: &Path) -> Result<(), String> {
    let mut stack = vec![dir.to_path_buf()];
    let mut seen = 0usize;
    while let Some(d) = stack.pop() {
        // Review fix S1 (iteration 325): a repository not named `.git` (a
        // bare one, a separate git directory) is found by its content.
        if is_git_dir(&d) {
            return Err(git_dir_refusal(&d));
        }
        let unreadable = |e: std::io::Error| format!("`{}` can't be read to check what it holds ({e})", d.display());
        for entry in std::fs::read_dir(&d).map_err(unreadable)? {
            let entry = entry.map_err(unreadable)?;
            seen += 1;
            if seen > SCAN_LIMIT {
                return Err(format!("it holds more than {SCAN_LIMIT} entries, too many to check for protected paths"));
            }
            if let Some(name) = protected_name(&entry.file_name()) {
                return Err(format!(
                    "it holds `{}`, and `{name}` is a protected path (git internals, CI, agent config or keys)",
                    entry.path().display()
                ));
            }
            if entry.file_type().map_err(unreadable)?.is_dir() {
                stack.push(entry.path());
            }
        }
    }
    Ok(())
}

/// Review fix C1 (iteration 326): a path the user can't write to themselves
/// (root-owned, a read-only mount, immutable) is never offered: the sandbox
/// couldn't be set up with it (it makes read-only placeholders at the top of
/// each writable root), and the re-run would fail anyway. A directory is
/// tested by creating and removing a file in it; a file by opening it for
/// appending, which changes nothing.
fn check_writable(target: &Path) -> Result<(), String> {
    let tested = if target.is_dir() {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let probe = target.join(format!("oxgraft-write-check-{}-{nanos}", std::process::id()));
        std::fs::OpenOptions::new().write(true).create_new(true).open(&probe).map(|f| {
            drop(f);
            let _ = std::fs::remove_file(&probe);
        })
    } else {
        std::fs::OpenOptions::new().append(true).open(target).map(drop)
    };
    tested.map_err(|e| {
        format!(
            "`{}` isn't writable outside the sandbox either ({e}), so expanding the sandbox can't help",
            target.display()
        )
    })
}

/// `path` with a macOS firmlink prefix folded away: `/private/etc` is
/// `/etc` and `/System/Volumes/Data/Users/me` is `/Users/me` (macOS's
/// `realpath` keeps both forms). Review fix C2 (iteration 316): every
/// comparison uses this form, so neither form slips past a check written in
/// the other. Only for comparisons; a grant keeps the path as resolved.
fn firm(path: &Path) -> PathBuf {
    for prefix in ["/System/Volumes/Data", "/private"] {
        if let Ok(rest) = path.strip_prefix(prefix) {
            return firm(&Path::new("/").join(rest));
        }
    }
    path.to_path_buf()
}

/// `/` or a top-level directory (after [`firm`]: `/private/etc`,
/// `/System/Volumes/Data/Users`).
fn is_top_level(path: &Path) -> bool {
    firm(path).components().filter(|c| matches!(c, Component::Normal(_))).count() < 2
}

/// The writable path an expansion for a refused `reported` path would add, or
/// why none may be offered. `writable` are the sandbox's current extra
/// writable roots.
pub fn check_path(reported: &str, workspace: &Path, writable: &[String], settings: &Settings) -> Result<Grant, String> {
    let given = Path::new(reported);
    if !given.is_absolute() {
        return Err("not an absolute path".into());
    }
    if let Some(name) = has_protected_name(given) {
        return Err(format!("`{name}` is a protected path (git internals, agent config or keys)"));
    }
    // The path itself when it exists (a directory, or one file); otherwise
    // the directory it would be created in.
    let target = match given.canonicalize() {
        Ok(c) => c,
        Err(_) => match given.parent().map(Path::canonicalize) {
            Some(Ok(dir)) if dir.is_dir() => dir,
            _ => return Err("neither the path nor its directory exists".into()),
        },
    };
    let resolved = |p: &Path| firm(&canonical_or_lexical(p));
    let home = settings.home.as_deref().map(resolved);
    let never: Vec<PathBuf> = settings.never().iter().map(|p| firm(p)).collect();
    let writable: Vec<PathBuf> = writable.iter().map(|w| resolved(Path::new(w))).collect();
    check_resolved(given, &target, &resolved(workspace), home.as_deref(), &never, &writable)?;
    other_account_home(&target, home.as_deref(), &account_homes())?;
    // Review fix S1 (iteration 325): nothing inside a git directory (its
    // hooks, its config) either, whatever the directory is called.
    if let Some(git) = target.ancestors().find(|a| is_git_dir(a)) {
        return Err(git_dir_refusal(git));
    }
    // `symlink_metadata`: `target` is canonical, so this is the directory itself.
    if std::fs::symlink_metadata(&target).is_ok_and(|m| m.is_dir()) {
        scan_for_protected(&target)?;
    }
    check_writable(&target)?;
    Ok(Grant::Write(target))
}

/// The checks of [`check_path`] on paths alone: `target` as resolved, and
/// `ws`, `home`, `never` and `writable` already in [`firm`] form.
fn check_resolved(
    given: &Path,
    target: &Path,
    ws: &Path,
    home: Option<&Path>,
    never: &[PathBuf],
    writable: &[PathBuf],
) -> Result<(), String> {
    if let Some(name) = has_protected_name(target) {
        return Err(format!("it resolves into `{name}`, a protected path (git internals, agent config or keys)"));
    }
    if is_top_level(given) || is_top_level(target) {
        return Err(format!("`{}` is the root or a top-level directory", target.display()));
    }
    let target = &firm(target);
    if SYSTEM_DIRS.iter().any(|d| target.starts_with(d)) {
        return Err("it is a system path (kernel, devices, system configuration or installed programs)".into());
    }
    if target.starts_with(ws) {
        return Err(
            "it is inside the workspace, which is already writable: what the sandbox keeps read-only there is \
             a protected path (.git, agent config)"
                .into(),
        );
    }
    if ws.starts_with(target) {
        return Err("it holds the workspace, whose .git and agent config must stay read-only".into());
    }
    if let Some(home) = home {
        if home.starts_with(target) {
            return Err("it is the home directory or holds it".into());
        }
        // Review fix C1 (iteration 315): under the home directory only plain
        // directories may be granted. Hidden ones hold startup files, tool
        // config, caches later installs trust, and code that runs at login.
        if let Ok(rel) = target.strip_prefix(home) {
            if rel.components().any(|c| c.as_os_str().to_string_lossy().starts_with('.')) {
                return Err(
                    "hidden paths in the home directory (startup files, tool config, caches) are protected".into()
                );
            }
            if rel.components().next().is_some_and(|c| HOME_DIRS.iter().any(|d| c.as_os_str() == *d)) {
                return Err("per-user configuration in the home directory (~/Library, ~/AppData) is protected".into());
            }
        }
    }
    if let Some(why) = windows_refusal(target) {
        return Err(why.into());
    }
    // Every directory of HOMES as written and as it resolves.
    let homes_dirs: Vec<PathBuf> =
        HOMES.iter().map(Path::new).flat_map(|h| [h.to_path_buf(), firm(&canonical_or_lexical(h))]).collect();
    for homes in homes_dirs.iter().map(PathBuf::as_path).chain([Path::new("/root")]) {
        if homes != Path::new("/root") && homes.starts_with(target) {
            return Err(format!("it holds users' home directories (`{}`)", homes.display()));
        }
        // `/home/<user>` (or `/root`) holding the target.
        let user = if homes == Path::new("/root") {
            target.starts_with(homes).then(|| homes.to_path_buf())
        } else {
            target.strip_prefix(homes).ok().and_then(|r| r.components().next()).map(|c| homes.join(c))
        };
        if let Some(user) = user
            && !home.is_some_and(|h| h.starts_with(&user))
        {
            return Err(format!("`{}` is another user's home directory", user.display()));
        }
    }
    for p in never {
        if target.starts_with(p) || p.starts_with(target) {
            return Err(format!("`{}` is protected (it runs code or holds configuration)", p.display()));
        }
    }
    if writable.iter().any(|w| target.starts_with(w)) {
        return Err("it is already writable in the sandbox, so the failure has another cause".into());
    }
    Ok(())
}

/// Review fix C5 (iteration 328): Windows drives as WSL mounts them
/// (`/mnt/<letter>`). Every user profile under `Users` is refused, the
/// user's own included (its startup folder, `AppData`, `.gitconfig` and
/// PowerShell profiles run code), as are Windows' system directories and
/// the drive's root (it holds both). Case-folded, as NTFS is.
fn windows_refusal(target: &Path) -> Option<&'static str> {
    let mut parts = target.components().filter_map(|c| match c {
        Component::Normal(n) => Some(n.to_string_lossy().to_ascii_lowercase()),
        _ => None,
    });
    if parts.next().as_deref() != Some("mnt") {
        return None;
    }
    let drive = parts.next()?;
    if drive.len() != 1 || !drive.chars().all(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    match parts.next().as_deref() {
        None => Some("it is a Windows drive's root, which holds user profiles and Windows"),
        Some("users") => Some(
            "Windows user profiles (`/mnt/<drive>/Users`) are protected: their startup folders, AppData, Git and \
             PowerShell config run code",
        ),
        Some("windows" | "programdata" | "program files" | "program files (x86)") => {
            Some("it is a Windows system path")
        }
        _ => None,
    }
}

/// Review fix C5 (iteration 328): every account's home directory (from
/// `/etc/passwd`), as it resolves; top-level ones (`/`, `/nonexistent`) are
/// left to the other checks.
fn account_homes() -> Vec<PathBuf> {
    if !cfg!(unix) {
        return Vec::new();
    }
    let Ok(text) = std::fs::read_to_string("/etc/passwd") else { return Vec::new() };
    text.lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.split(':').nth(5))
        .map(Path::new)
        .filter(|p| p.is_absolute())
        .map(|p| firm(&canonical_or_lexical(p)))
        .filter(|p| !is_top_level(p))
        .collect()
}

/// Another account's home directory holding `target` or held by it; `home`
/// (in [`firm`] form) and any account home holding it are the user's own.
fn other_account_home(target: &Path, home: Option<&Path>, accounts: &[PathBuf]) -> Result<(), String> {
    let target = firm(target);
    for other in accounts {
        if home.is_some_and(|h| h.starts_with(other)) {
            continue;
        }
        if target.starts_with(other) || other.starts_with(&target) {
            return Err(format!("`{}` is another account's home directory", other.display()));
        }
    }
    Ok(())
}

/// The host an expansion for a refused `entry` would add, or why none may be
/// offered. `allowed` are the hosts the sandbox's proxy already lets through.
pub fn check_host(entry: &str, network: bool, allowed: &[String]) -> Result<Grant, String> {
    if network {
        return Err("the sandbox already has full network access".into());
    }
    let (name, port) = match entry.rsplit_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (entry, None),
    };
    let label_ok = |l: &str| {
        !l.is_empty()
            && l.len() <= 63
            && !l.starts_with('-')
            && !l.ends_with('-')
            && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    };
    if name.is_empty() || name.len() > 253 || !name.split('.').all(label_ok) {
        return Err("not a host name".into());
    }
    if port.is_some_and(|p| p.parse::<u16>().map_or(true, |n| n == 0)) {
        return Err("not a valid port".into());
    }
    if name.rsplit('.').next().is_some_and(|l| l.chars().all(|c| c.is_ascii_digit())) {
        return Err("IP addresses can't be allowed".into());
    }
    let lower = name.to_ascii_lowercase();
    if lower == "localhost" || lower.ends_with(".localhost") || lower.starts_with("metadata") {
        return Err("local and metadata hosts can't be allowed".into());
    }
    if allowed.iter().any(|a| a.eq_ignore_ascii_case(entry)) {
        return Err("it is already allowed, so the failure has another cause".into());
    }
    Ok(Grant::Host(entry.to_ascii_lowercase()))
}

/// A refused entry no expansion may be offered for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// The path or host as the command reported it.
    pub entry: String,
    /// Why it may not be offered.
    pub why: String,
    is_path: bool,
}

impl Refusal {
    /// The protocol form (`expansion` in approval events), like
    /// [`Grant::describe`]: `write <entry>` or `network <entry>` (review fix
    /// M2, SPEC-0006 AC146).
    pub fn describe(&self) -> String {
        let kind = if self.is_path { "write" } else { "network" };
        format!("{kind} {}", self.entry)
    }
}

/// The first refused path or host an expansion may be offered for (paths
/// first), with the earlier entries' refusals; or, when none may be, every
/// refusal.
pub fn pick(
    denial: &SandboxDenial,
    workspace: &Path,
    confinement: &Confinement,
    settings: &Settings,
) -> (Option<(String, Grant)>, Vec<Refusal>) {
    let Confinement::Restricted { writable, network, allowed_hosts } = confinement else {
        return (None, Vec::new());
    };
    let mut refused = Vec::new();
    let candidates =
        denial.paths.iter().map(|p| (p, true)).chain(denial.hosts.iter().map(|h| (h, false))).take(MAX_CANDIDATES);
    for (entry, is_path) in candidates {
        let checked = if is_path {
            check_path(entry, workspace, writable, settings)
        } else {
            check_host(entry, *network, allowed_hosts)
        };
        match checked {
            Ok(grant) => return (Some((entry.clone(), grant)), refused),
            Err(why) => refused.push(Refusal { entry: entry.clone(), why, is_path }),
        }
    }
    (None, refused)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Ws(PathBuf);

    impl Ws {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("oxgraft-expand-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("home/proj/.git")).unwrap();
            std::fs::create_dir_all(dir.join("home/cache/pip")).unwrap();
            std::fs::create_dir_all(dir.join("home/.ssh")).unwrap();
            std::fs::create_dir_all(dir.join("home/.config/oxgraft")).unwrap();
            std::fs::create_dir_all(dir.join("other/.git")).unwrap();
            std::fs::write(dir.join("home/.bashrc"), "").unwrap();
            Ws(dir.canonicalize().unwrap())
        }
        fn settings(&self) -> Settings {
            Settings { home: Some(self.0.join("home")), protected: Vec::new() }
        }
        fn ws(&self) -> PathBuf {
            self.0.join("home/proj")
        }
        fn p(&self, rel: &str) -> String {
            self.0.join(rel).to_string_lossy().to_string()
        }
    }

    impl Drop for Ws {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    // GRAFT-0178 (SPEC-0006 AC131): an existing directory or file is offered
    // as it is; a path that doesn't exist yet offers its directory.
    #[test]
    fn a_refused_path_offers_exactly_that_path_or_its_directory() {
        let t = Ws::new("ok");
        let s = t.settings();
        let cache = t.0.join("home/cache/pip");
        assert_eq!(check_path(&t.p("home/cache/pip"), &t.ws(), &[], &s), Ok(Grant::Write(cache.clone())));
        assert_eq!(check_path(&t.p("home/cache/pip/new.whl"), &t.ws(), &[], &s), Ok(Grant::Write(cache.clone())));
        std::fs::write(cache.join("f"), "x").unwrap();
        assert_eq!(check_path(&t.p("home/cache/pip/f"), &t.ws(), &[], &s), Ok(Grant::Write(cache.join("f"))));
        assert_eq!(Grant::Write(cache.clone()).describe(), format!("write {}", cache.display()));
    }

    // Review fix S1 (iteration 313, SPEC-0006 AC140): a directory is offered
    // only when nothing below it has a protected name: the sandbox protects
    // those only at the top of each writable root, so a grant holding another
    // repository would make its hooks writable. `.github` itself is protected.
    #[cfg(unix)]
    #[test]
    fn a_directory_holding_a_protected_name_is_never_offered() {
        let t = Ws::new("nested");
        let s = t.settings();
        let code = t.0.join("home/code");
        std::fs::create_dir_all(code.join("other/.git/hooks")).unwrap();
        std::fs::create_dir_all(code.join("other/.github/workflows")).unwrap();
        let why = check_path(&t.p("home/code/new.txt"), &t.ws(), &[], &s).unwrap_err();
        assert!(why.contains("it holds") && why.contains("protected"), "{why}");
        let why = check_path(&t.p("home/code/other/.github/new.yml"), &t.ws(), &[], &s).unwrap_err();
        assert!(why.contains("`.github` is a protected path"), "{why}");
        assert!(check_path(&t.p("other"), &t.ws(), &[], &s).unwrap_err().contains("it holds"));
        // Deep down, and in any protected form (a `.git` file, agent config).
        std::fs::remove_dir_all(code.join("other")).unwrap();
        std::fs::create_dir_all(code.join("a/b/c")).unwrap();
        std::fs::write(code.join("a/b/c/.git"), "gitdir: /x").unwrap();
        assert!(check_path(&t.p("home/code/x"), &t.ws(), &[], &s).unwrap_err().contains(".git"));
        std::fs::remove_file(code.join("a/b/c/.git")).unwrap();
        std::fs::write(code.join("a/b/AGENTS.md"), "").unwrap();
        assert!(check_path(&t.p("home/code/x"), &t.ws(), &[], &s).unwrap_err().contains("AGENTS.md"));
        std::fs::remove_file(code.join("a/b/AGENTS.md")).unwrap();
        assert_eq!(check_path(&t.p("home/code/x"), &t.ws(), &[], &s), Ok(Grant::Write(code.clone())));
        // A symlink is not followed: its name is what counts.
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(t.0.join("other"), code.join("link")).unwrap();
            assert_eq!(check_path(&t.p("home/code/x"), &t.ws(), &[], &s), Ok(Grant::Write(code.clone())));
            std::fs::remove_file(code.join("link")).unwrap();
        }
        // Fail closed: too many entries to check.
        for i in 0..=SCAN_LIMIT {
            std::fs::write(code.join(format!("f{i}")), "").unwrap();
        }
        assert!(check_path(&t.p("home/code/x"), &t.ws(), &[], &s).unwrap_err().contains("too many"));
    }

    // Review fix S1 (iteration 325, SPEC-0006 AC150): a git directory not
    // named `.git` (a bare repository, a `--separate-git-dir`, a linked
    // worktree's git directory) is found by its content: it, anything
    // holding it and anything inside it (hooks, config) are refused.
    #[cfg(unix)]
    #[test]
    fn a_git_directory_is_refused_whatever_its_name() {
        let t = Ws::new("bare");
        let s = t.settings();
        let code = t.0.join("home/code");
        for d in ["proj.git/hooks", "proj.git/objects", "proj.git/refs/heads"] {
            std::fs::create_dir_all(code.join(d)).unwrap();
        }
        std::fs::write(code.join("proj.git/HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(code.join("proj.git/config"), "[core]\n\tbare = true\n").unwrap();
        let refused = |rel: &str| {
            let why = check_path(&t.p(rel), &t.ws(), &[], &s).unwrap_err();
            assert!(why.contains("git repository's internals"), "{rel}: {why}");
        };
        refused("home/code/new.txt");
        refused("home/code/proj.git");
        refused("home/code/proj.git/hooks/post-receive");
        refused("home/code/proj.git/hooks");
        refused("home/code/proj.git/config");
        refused("home/code/proj.git/objects/ab");
        // A separate git directory (`git init --separate-git-dir`): `HEAD`
        // and `config`; and a linked worktree's (`HEAD`, `commondir`).
        std::fs::remove_dir_all(code.join("proj.git")).unwrap();
        std::fs::create_dir_all(code.join("store/sep")).unwrap();
        std::fs::write(code.join("store/sep/HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(code.join("store/sep/config"), "[core]\n").unwrap();
        refused("home/code/store/sep/config");
        refused("home/code/store/x");
        std::fs::remove_file(code.join("store/sep/config")).unwrap();
        std::fs::write(code.join("store/sep/commondir"), "../..\n").unwrap();
        refused("home/code/store/sep/x");
        std::fs::remove_file(code.join("store/sep/commondir")).unwrap();
        // A lone `HEAD` file is not a git directory.
        assert_eq!(check_path(&t.p("home/code/x"), &t.ws(), &[], &s), Ok(Grant::Write(code.clone())));
    }

    // Review fix M1 (iteration 338, SPEC-0006 AC156): a git directory whose
    // `HEAD` is a symlink (`HEAD -> refs/heads/main`, which git accepts) is
    // still found; the link is not followed.
    #[cfg(unix)]
    #[test]
    fn a_git_directory_with_a_symlinked_head_is_refused() {
        let t = Ws::new("head-link");
        let s = t.settings();
        let repo = t.0.join("home/mirrors/proj.git");
        for d in ["hooks", "objects", "refs/heads"] {
            std::fs::create_dir_all(repo.join(d)).unwrap();
        }
        std::os::unix::fs::symlink("refs/heads/main", repo.join("HEAD")).unwrap();
        for rel in ["home/mirrors/proj.git/hooks/x", "home/mirrors/proj.git/config", "home/mirrors/new.txt"] {
            let why = check_path(&t.p(rel), &t.ws(), &[], &s).unwrap_err();
            assert!(why.contains("git repository's internals"), "{rel}: {why}");
        }
        // A dangling link works too: it is never followed.
        assert!(!repo.join("HEAD").exists());
    }

    // Review fix M2 (iteration 339, SPEC-0006 AC157): XDG base directories
    // set outside home or to non-hidden paths are protected whole (their
    // `git/config`, `systemd/user`, `autostart` run unconfined), with
    // anything holding them; not only their `oxgraft` subdirectory.
    #[cfg(unix)]
    #[test]
    fn xdg_base_directories_are_protected_whole() {
        let t = Ws::new("xdg");
        for d in ["srv/cfg/git", "srv/data/applications", "home/state"] {
            std::fs::create_dir_all(t.0.join(d)).unwrap();
        }
        let env = [
            ("HOME", t.p("home")),
            ("XDG_CONFIG_HOME", t.p("srv/cfg")),
            ("XDG_DATA_HOME", t.p("srv/data")),
            ("XDG_STATE_HOME", t.p("home/state")),
        ];
        let s = Settings::from_env(|k| env.iter().find(|(n, _)| *n == k).map(|(_, v)| v.into()));
        for rel in ["srv/cfg/git/config", "srv/cfg/new.txt", "srv/cfg", "srv/data/applications/x", "home/state/x"] {
            let why = check_path(&t.p(rel), &t.ws(), &[], &s).unwrap_err();
            assert!(why.contains("protected"), "{rel}: {why}");
        }
        // Holding one is refused too; a sibling is fine.
        assert!(check_path(&t.p("srv"), &t.ws(), &[], &s).is_err());
        std::fs::create_dir_all(t.0.join("srv/other")).unwrap();
        assert_eq!(check_path(&t.p("srv/other/x"), &t.ws(), &[], &s), Ok(Grant::Write(t.0.join("srv/other"))));
    }

    // Review fix 348, SPEC-0006 AC158: `$XDG_CACHE_HOME` holds code other
    // programs run unconfined (pre-commit's hook environments), so set
    // outside home it is protected whole too.
    #[cfg(unix)]
    #[test]
    fn an_outside_home_cache_directory_is_protected_whole() {
        let t = Ws::new("xdg-cache");
        for d in ["srv/cache/pre-commit/repo1", "home"] {
            std::fs::create_dir_all(t.0.join(d)).unwrap();
        }
        let env = [("HOME", t.p("home")), ("XDG_CACHE_HOME", t.p("srv/cache"))];
        let s = Settings::from_env(|k| env.iter().find(|(n, _)| *n == k).map(|(_, v)| v.into()));
        for rel in ["srv/cache/pre-commit/repo1/hook.py", "srv/cache/new", "srv/cache", "srv"] {
            assert!(check_path(&t.p(rel), &t.ws(), &[], &s).is_err(), "{rel}");
        }
        std::fs::create_dir_all(t.0.join("srv/other")).unwrap();
        assert_eq!(check_path(&t.p("srv/other/x"), &t.ws(), &[], &s), Ok(Grant::Write(t.0.join("srv/other"))));
    }

    // Review fix C1 (iteration 326, SPEC-0006 AC151): a directory or file
    // the user can't write to themselves is never offered (the sandbox
    // couldn't be set up with it), and the write test leaves nothing behind.
    #[cfg(unix)]
    #[test]
    fn a_path_the_user_cant_write_is_never_offered() {
        use std::os::unix::fs::PermissionsExt as _;
        let t = Ws::new("ro");
        let s = t.settings();
        let ro = t.0.join("home/ro");
        std::fs::create_dir_all(&ro).unwrap();
        std::fs::write(ro.join("f"), "x").unwrap();
        assert_eq!(check_path(&t.p("home/ro/new"), &t.ws(), &[], &s), Ok(Grant::Write(ro.clone())));
        assert_eq!(std::fs::read_dir(&ro).unwrap().count(), 1, "the write test left nothing behind");
        std::fs::set_permissions(ro.join("f"), std::fs::Permissions::from_mode(0o444)).unwrap();
        std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o555)).unwrap();
        // Root writes anyway: only checkable as an ordinary user (as in CI).
        let as_root = std::fs::write(ro.join("probe"), "").is_ok();
        if !as_root {
            for rel in ["home/ro/new", "home/ro", "home/ro/f"] {
                let why = check_path(&t.p(rel), &t.ws(), &[], &s).unwrap_err();
                assert!(why.contains("isn't writable outside the sandbox"), "{rel}: {why}");
            }
        }
        std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    // GRAFT-0178 (SPEC-0006 AC132): protected paths, `/`, top-level and
    // system directories, the home directory and its ancestors, anything
    // holding the workspace, paths inside it, protected home paths and paths
    // already writable are refused, each with a reason.
    // Unix paths: there is no OS sandbox (so nothing to expand) on Windows.
    #[cfg(unix)]
    #[test]
    fn unsafe_paths_are_refused_with_a_reason() {
        let t = Ws::new("refuse");
        let s = t.settings();
        let ws = t.ws();
        let refused = |p: &str, writable: &[String], want: &str| {
            let why = check_path(p, &ws, writable, &s).unwrap_err();
            assert!(why.contains(want), "{p}: {why}");
        };
        refused("relative/x", &[], "absolute");
        refused(&t.p("other/.git/hooks"), &[], "protected");
        refused(&t.p("other/.git"), &[], "protected");
        refused(&t.p("other/AGENTS.md"), &[], "protected");
        refused(&t.p("other/.github/workflows/ci.yml"), &[], "protected");
        refused(&t.p("other/.github/x.yml"), &[], "protected");
        refused(&t.p("home/.ssh/id_rsa"), &[], "protected");
        refused("/", &[], "top-level");
        refused("/etc", &[], "top-level");
        // macOS: `/etc` resolves to `/private/etc`, still top-level.
        assert!(is_top_level(Path::new("/private/etc")));
        assert!(is_top_level(Path::new("/System/Volumes/Data/Users")));
        assert!(!is_top_level(Path::new("/private/var/folders")));
        #[cfg(target_os = "linux")] // macOS has no /proc (refused there as missing).
        refused("/proc/self/x", &[], "kernel");
        refused(&t.p("home/proj/x"), &[], "inside the workspace");
        refused(&t.p("home"), &[], "holds the workspace");
        refused(&t.p("home/x.txt"), &[], "holds");
        refused(&t.p("home/.config/oxgraft/config.toml"), &[], "protected");
        refused(&t.p("home/.config"), &[], "protected");
        refused(&t.p("home/.bashrc"), &[], "protected");
        refused(&t.p("nowhere/at/all"), &[], "exists");
        refused(&t.p("home/cache/pip/x"), &[t.p("home/cache")], "already writable");
        let extra = Settings { protected: vec![t.0.join("other")], ..t.settings() };
        assert!(check_path(&t.p("other/x"), &ws, &[], &extra).unwrap_err().contains("protected"));
        // A symlink is judged by where it leads.
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(t.0.join("home/.ssh"), t.0.join("home/cache/keys")).unwrap();
            refused(&t.p("home/cache/keys"), &[], "protected");
        }
    }

    // Review fix C5 (iteration 328, SPEC-0006 AC153): persistence locations
    // outside the home directory are refused: WSL's Windows profiles (every
    // one, the user's own included), Windows' system directories and drive
    // roots, `/run` (`/run/user/<uid>`: runtime systemd units), the runtime
    // directory wherever it is, `/var/home/*` and anything holding it, and
    // every other account's home directory as it resolves. Synthetic paths.
    #[cfg(unix)]
    #[test]
    fn persistence_locations_outside_home_are_refused() {
        let home = Path::new("/home/me");
        let ws = Path::new("/home/me/proj");
        let check = |target: &str| {
            let p = Path::new(target);
            check_resolved(p, p, ws, Some(home), &[], &[])
        };
        let refused = |target: &str, want: &str| {
            let why = check(target).unwrap_err();
            assert!(why.contains(want), "{target}: {why}");
        };
        for t in [
            "/mnt/c/Users/me/AppData/Roaming/Microsoft/Windows/Start Menu/Programs/Startup",
            "/mnt/c/Users/me/.gitconfig",
            "/mnt/c/Users/me/Documents/WindowsPowerShell",
            "/mnt/c/Users/me/Downloads",
            "/mnt/c/Users/other/x",
            "/mnt/d/users/me/x",
            "/mnt/c/Users",
        ] {
            refused(t, "Windows user profiles");
        }
        refused("/mnt/c/Windows/System32", "Windows system path");
        refused("/mnt/c/ProgramData/Microsoft/Windows/Start Menu/Programs/StartUp", "Windows system path");
        refused("/mnt/c/Program Files/x", "Windows system path");
        refused("/mnt/c", "drive's root");
        refused("/run/user/1000/systemd/user", "system path");
        refused("/var/run/user/1000/x", "system path");
        refused("/var/home/other/x", "another user's home");
        refused("/var/home", "holds users' home directories");
        assert_eq!(check("/mnt/c/data/x"), Ok(()));
        assert_eq!(check("/mnt/data/x"), Ok(()));
        assert_eq!(check("/home/me/code"), Ok(()));
        // The runtime directory, wherever it is, is protected.
        let env = [("XDG_RUNTIME_DIR", "/tmp/runtime-me"), ("HOME", "/home/me")];
        let s = Settings::from_env(|k| env.iter().find(|(n, _)| *n == k).map(|(_, v)| (*v).into()));
        assert!(s.protected.contains(&PathBuf::from("/tmp/runtime-me")), "{:?}", s.protected);
        // Other accounts' homes, as they resolve (from /etc/passwd), and
        // anything holding one; the user's own is not another's.
        let accounts = [PathBuf::from("/var/www"), PathBuf::from("/srv/other"), PathBuf::from("/home/me")];
        let other = |t: &str| other_account_home(Path::new(t), Some(home), &accounts);
        assert!(other("/var/www/html").unwrap_err().contains("another account's home"));
        assert!(other("/srv/other").unwrap_err().contains("/srv/other"));
        assert!(other("/var/cache").is_ok());
        assert!(other("/home/me/code").is_ok());
        assert!(other("/opt/data").is_ok());
        // Every account home this machine has (other than the user's) is refused.
        for a in account_homes().iter().filter(|a| a.is_dir()) {
            let r = other_account_home(&a.join("x"), Some(Path::new("/nowhere/me")), &account_homes());
            assert!(r.is_err(), "{}", a.display());
        }
    }

    // Review fix C2 (iteration 316, SPEC-0006 AC143): macOS's firmlink forms
    // (`/System/Volumes/Data/...`, `/private/...`) are folded before every
    // check, not only the top-level one. Synthetic paths: runs anywhere.
    #[cfg(unix)]
    #[test]
    fn macos_firmlink_forms_are_checked_like_the_plain_ones() {
        assert_eq!(firm(Path::new("/System/Volumes/Data/Users/me/x")), Path::new("/Users/me/x"));
        assert_eq!(firm(Path::new("/private/etc/hosts")), Path::new("/etc/hosts"));
        assert_eq!(firm(Path::new("/System/Volumes/Data/private/var/x")), Path::new("/var/x"));
        assert_eq!(firm(Path::new("/Users/me")), Path::new("/Users/me"));
        let home = Path::new("/Users/me");
        let ws = Path::new("/Users/me/proj");
        let never = [PathBuf::from("/Users/me/tools/bin")];
        let writable = [PathBuf::from("/Users/me/docs")];
        let check = |target: &str| {
            let p = Path::new(target);
            check_resolved(p, p, ws, Some(home), &never, &writable)
        };
        let refused = |target: &str, want: &str| {
            let why = check(target).unwrap_err();
            assert!(why.contains(want), "{target}: {why}");
        };
        let data = "/System/Volumes/Data";
        refused(&format!("{data}/Users/me"), "holds the workspace");
        refused(&format!("{data}/Users"), "top-level");
        refused(&format!("{data}/Users/me/.zshrc"), "hidden");
        refused(&format!("{data}/Users/me/Library/LaunchAgents"), "Library");
        refused(&format!("{data}/Users/me/proj/src"), "inside the workspace");
        refused(&format!("{data}/Users/me/tools/bin"), "protected");
        refused(&format!("{data}/Users/me/tools"), "protected");
        refused(&format!("{data}/Users/me/docs/x"), "already writable");
        refused(&format!("{data}/Users/other/x"), "another user's");
        refused("/private/etc/periodic", "system path");
        refused(&format!("{data}/private/var/db/x"), "system path");
        refused(&format!("{data}/usr/local/bin"), "system path");
        assert_eq!(check(&format!("{data}/Users/me/code")), Ok(()));
        assert_eq!(check("/private/var/folders/x"), Ok(()));
    }

    // Review fix C1 (iteration 315, SPEC-0006 AC142): persistence and
    // code-run locations are refused: every hidden path under the home
    // directory and ~/Library, every directory on PATH and anything holding
    // one, system directories, and other users' home directories.
    #[cfg(unix)]
    #[test]
    fn persistence_and_code_run_locations_are_refused() {
        let t = Ws::new("persist");
        for d in [
            "home/.config/systemd/user",
            "home/.config/autostart",
            "home/Library/LaunchAgents",
            "home/.local/lib/python3/site-packages",
            "home/.newtool",
            "home/go/bin",
            "home/docs",
            "tools/bin",
        ] {
            std::fs::create_dir_all(t.0.join(d)).unwrap();
        }
        for f in ["home/.zlogin", "home/.npmrc", "home/.vimrc", "home/.bash_logout"] {
            std::fs::write(t.0.join(f), "").unwrap();
        }
        let path = std::env::join_paths([t.0.join("home/go/bin"), t.0.join("tools/bin"), "rel/bin".into()]).unwrap();
        let env: Vec<(&str, std::ffi::OsString)> = vec![("HOME", t.0.join("home").into_os_string()), ("PATH", path)];
        let s = Settings::from_env(|k| env.iter().find(|(n, _)| *n == k).map(|(_, v)| v.clone()));
        let refused = |p: &str, want: &str| {
            let why = check_path(p, &t.ws(), &[], &s).unwrap_err();
            assert!(why.contains(want), "{p}: {why}");
        };
        for rel in [
            "home/.config/systemd/user/evil.service",
            "home/.config/autostart/x.desktop",
            "home/.local/lib/python3/site-packages/x.pth",
            "home/.zlogin",
            "home/.npmrc",
            "home/.vimrc",
            "home/.bash_logout",
            "home/.newtool/x",
        ] {
            refused(&t.p(rel), "hidden");
        }
        refused(&t.p("home/Library/LaunchAgents/x.plist"), "Library");
        refused(&t.p("home/go/bin/go"), "protected");
        refused(&t.p("home/go/x"), "protected");
        refused(&t.p("tools/bin/x"), "protected");
        refused(&t.p("tools"), "protected");
        #[cfg(target_os = "linux")]
        for p in ["/etc/profile.d", "/etc/cron.d", "/etc/ssl", "/usr/lib", "/usr/bin", "/var/spool"] {
            if Path::new(p).is_dir() {
                refused(&format!("{p}/x"), "system path");
            }
        }
        assert_eq!(check_path(&t.p("home/docs/x"), &t.ws(), &[], &s), Ok(Grant::Write(t.0.join("home/docs"))));
        // Another user's home (one that exists here, if any).
        for homes in HOMES {
            let Some(user) = std::fs::read_dir(homes)
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path())
                .find(|p| p.is_dir() && p.canonicalize().is_ok_and(|c| c == *p))
            else {
                continue;
            };
            refused(&user.join("x").to_string_lossy(), "another user's home");
            let mine = Settings { home: Some(user.join("me")), protected: Vec::new() };
            let r = check_path(&user.join("x").to_string_lossy(), &t.ws(), &[], &mine);
            assert!(!matches!(&r, Err(why) if why.contains("another user's")), "{r:?}");
        }
    }

    // Review fix S2 (iteration 314, SPEC-0006 AC141): Oxgraft's data
    // directory (memory notes, checkpoints) and config directory, in every
    // platform location and wherever a variable moves them, are never made
    // writable, nor anything holding them.
    #[cfg(unix)]
    #[test]
    fn oxgraft_data_and_config_directories_are_refused() {
        let t = Ws::new("data");
        std::fs::create_dir_all(t.0.join("home/.local/share/oxgraft/memory")).unwrap();
        std::fs::create_dir_all(t.0.join("var/data/checkpoints")).unwrap();
        std::fs::create_dir_all(t.0.join("var/xdg/oxgraft")).unwrap();
        std::fs::create_dir_all(t.0.join("var/other")).unwrap();
        let env: Vec<(&str, PathBuf)> = vec![
            ("HOME", t.0.join("home")),
            ("OXGRAFT_DATA_DIR", t.0.join("var/data")),
            ("XDG_CONFIG_HOME", t.0.join("var/xdg")),
            ("XDG_DATA_HOME", PathBuf::from("relative")),
        ];
        let s = Settings::from_env(|k| env.iter().find(|(n, _)| *n == k).map(|(_, v)| v.clone().into_os_string()));
        assert_eq!(s.home, Some(t.0.join("home")));
        assert!(!s.protected.iter().any(|p| p.starts_with("relative")), "{:?}", s.protected);
        let refused = |rel: &str| {
            let why = check_path(&t.p(rel), &t.ws(), &[], &s).unwrap_err();
            assert!(why.contains("protected"), "{rel}: {why}");
        };
        refused("home/.local/share/oxgraft/memory/global.json");
        refused("home/.local/share/oxgraft");
        refused("home/.local/share");
        refused("var/data/checkpoints/x");
        refused("var/xdg/oxgraft/config.toml");
        refused("var/x");
        assert_eq!(check_path(&t.p("var/other/x"), &t.ws(), &[], &s), Ok(Grant::Write(t.0.join("var/other"))));
    }

    // GRAFT-0178 (SPEC-0006 AC132): hosts are offered in entry form; IP
    // addresses, local and metadata names, wildcards and hosts already allowed
    // are refused, and nothing is offered with full network.
    #[test]
    fn hosts_are_checked_before_they_are_offered() {
        assert_eq!(check_host("PyPI.org", false, &[]), Ok(Grant::Host("pypi.org".into())));
        assert_eq!(check_host("registry.corp:8443", false, &[]), Ok(Grant::Host("registry.corp:8443".into())));
        assert_eq!(Grant::Host("pypi.org".into()).describe(), "network pypi.org");
        for bad in ["10.0.0.1", "localhost", "a.localhost", "metadata.google.internal", "*.x.com", "x.com:0", "a b"] {
            assert!(check_host(bad, false, &[]).is_err(), "{bad}");
        }
        assert!(check_host("pypi.org", false, &["pypi.org".into()]).unwrap_err().contains("already allowed"));
        assert!(check_host("pypi.org", true, &[]).unwrap_err().contains("full network"));
    }

    // GRAFT-0178: the first acceptable entry wins; refusals before it are kept.
    #[test]
    fn pick_offers_the_first_acceptable_entry() {
        let t = Ws::new("pick");
        let denial = SandboxDenial { paths: vec![t.p("home/.ssh/x"), t.p("home/cache/pip/a")], hosts: vec![] };
        let restricted = Confinement::Restricted { writable: vec![], network: false, allowed_hosts: vec![] };
        let (offer, refused) = pick(&denial, &t.ws(), &restricted, &t.settings());
        assert_eq!(offer.map(|o| o.1), Some(Grant::Write(t.0.join("home/cache/pip"))));
        assert_eq!(refused.len(), 1);
        // Review fix M2 (SPEC-0006 AC146): refusals use the protocol form too.
        assert_eq!(refused[0].describe(), format!("write {}", t.p("home/.ssh/x")));
        let hosts = SandboxDenial { paths: vec![], hosts: vec!["10.0.0.1".into(), "pypi.org".into()] };
        let (offer, refused) = pick(&hosts, &t.ws(), &restricted, &t.settings());
        assert_eq!(offer.map(|o| o.1), Some(Grant::Host("pypi.org".into())));
        assert_eq!(refused.len(), 1);
        assert_eq!(refused[0].describe(), "network 10.0.0.1");
        // Review fix M3 (SPEC-0006 AC131, AC147): at most four entries are looked
        // at; an acceptable fifth (here a host after four refused paths) is
        // never offered.
        let five = SandboxDenial { paths: vec![t.p("home/.ssh/x"); 4], hosts: vec!["pypi.org".into()] };
        let (offer, refused) = pick(&five, &t.ws(), &restricted, &t.settings());
        assert_eq!((offer, refused.len()), (None, MAX_CANDIDATES));
        let four = SandboxDenial { paths: vec![t.p("home/.ssh/x"); 3], hosts: vec!["pypi.org".into()] };
        assert!(pick(&four, &t.ws(), &restricted, &t.settings()).0.is_some());
        assert_eq!(pick(&hosts, &t.ws(), &Confinement::None, &t.settings()), (None, Vec::new()));
    }

    // GRAFT-0178 (SPEC-0006 AC134): the expanded sandbox adds the grants to a
    // restricted confinement only, and hosts only without full network.
    #[test]
    fn expanded_sandbox_adds_grants_to_a_restricted_confinement() {
        struct Fixed(Confinement);
        static INFO: StrategyInfo = StrategyInfo {
            id: "fixed",
            seam: oxgraft_seams::Seam::Sandbox,
            summary: "test",
            provenance: oxgraft_seams::Provenance::original("test"),
        };
        impl Strategy for Fixed {
            fn info(&self) -> &StrategyInfo {
                &INFO
            }
        }
        impl Sandbox for Fixed {
            fn confinement(&self, _: &Command) -> Confinement {
                self.0.clone()
            }
        }
        let mut grants = Grants::default();
        grants.add(&Grant::Write("/opt/cache".into()));
        grants.add(&Grant::Write("/opt/cache".into()));
        grants.add(&Grant::Host("pypi.org".into()));
        let cmd = Command { program: "shell".into(), args: vec![] };
        let closed = Fixed(Confinement::Restricted { writable: vec![], network: false, allowed_hosts: vec![] });
        assert_eq!(
            Expanded::new(&closed, grants.clone()).confinement(&cmd),
            Confinement::Restricted {
                writable: vec!["/opt/cache".into()],
                network: false,
                allowed_hosts: vec!["pypi.org".into()]
            }
        );
        let open = Fixed(Confinement::Restricted { writable: vec![], network: true, allowed_hosts: vec![] });
        assert_eq!(
            Expanded::new(&open, grants.clone()).confinement(&cmd),
            Confinement::Restricted { writable: vec!["/opt/cache".into()], network: true, allowed_hosts: vec![] }
        );
        let none = Fixed(Confinement::None);
        assert_eq!(Expanded::new(&none, grants.clone()).confinement(&cmd), Confinement::None);
        assert_eq!(Expanded::new(&none, grants).info().id, "fixed");
    }
}

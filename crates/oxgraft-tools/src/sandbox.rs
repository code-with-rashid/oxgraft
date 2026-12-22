//! OS-level confinement for shell commands (GRAFT-0025).
//! Linux: bubblewrap. macOS: Seatbelt (`sandbox-exec`). Elsewhere: unavailable.
//!
//! Inside the writable workspace, version-control metadata and per-project agent
//! config stay read-only (GRAFT-0133): a sandboxed command must not plant a git hook,
//! or an agent hook or command, that later runs unconfined.

use std::path::{Path, PathBuf};
use std::process::Command;

/// Where bubblewrap is looked for before PATH (GRAFT-0134).
const SYSTEM_BWRAP: &[&str] = &["/usr/bin/bwrap", "/bin/bwrap"];

/// `bwrap` candidates in order: the system locations, then each PATH entry.
fn bwrap_candidates() -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = SYSTEM_BWRAP.iter().map(PathBuf::from).collect();
    if let Some(paths) = std::env::var_os("PATH") {
        found.extend(std::env::split_paths(&paths).map(|p| p.join("bwrap")));
    }
    found
}

/// The canonical path of `path` if it is a `bwrap` we can trust (GRAFT-0134), or why
/// not. Trusted means: an absolute path, not inside the workspace or any writable
/// root (checked through symlinks), and the file and every directory above it owned
/// by root and not group- or world-writable, so neither the sandboxed command nor
/// the current user (unless root) can replace it.
#[cfg(unix)]
fn trusted_bwrap(path: &Path, roots: &[PathBuf]) -> Result<PathBuf, String> {
    use std::os::unix::fs::MetadataExt;
    if !path.is_absolute() {
        return Err("relative PATH entry".into());
    }
    let real = path.canonicalize().map_err(|e| format!("cannot be resolved: {e}"))?;
    let alias = path.parent().and_then(|p| p.canonicalize().ok()).zip(path.file_name()).map(|(p, f)| p.join(f));
    if roots.iter().any(|r| real.starts_with(r) || alias.as_ref().is_some_and(|a| a.starts_with(r))) {
        return Err("inside the workspace or a writable path".into());
    }
    let replaceable = |p: &Path| std::fs::metadata(p).map_or(true, |m| m.uid() != 0 || m.mode() & 0o022 != 0);
    if replaceable(&real) {
        return Err("the file can be modified by a user other than root".into());
    }
    if let Some(dir) = real.ancestors().skip(1).find(|d| replaceable(d)) {
        return Err(format!("{} can be modified by a user other than root", dir.display()));
    }
    Ok(real)
}

#[cfg(not(unix))]
fn trusted_bwrap(_path: &Path, _roots: &[PathBuf]) -> Result<PathBuf, String> {
    Err("bubblewrap is Linux only".into())
}

/// The first trustworthy `bwrap` among `candidates`; fails closed, like a missing
/// bwrap, when every one found is untrusted (GRAFT-0134).
fn pick_bwrap(candidates: impl IntoIterator<Item = PathBuf>, roots: &[PathBuf]) -> Result<PathBuf, String> {
    let mut rejected: Vec<String> = Vec::new();
    for c in candidates.into_iter().filter(|c| c.is_file()) {
        match trusted_bwrap(&c, roots) {
            Ok(real) => return Ok(real),
            Err(why) => rejected.push(format!("{} ({why})", c.display())),
        }
    }
    if rejected.is_empty() {
        return Err("bubblewrap (`bwrap`) is not installed; install it or use sandbox = \"none\"".into());
    }
    Err(format!(
        "bubblewrap (`bwrap`) was found only where it could be replaced, so it is not used: {}; \
         install it system-wide (e.g. /usr/bin/bwrap) or use sandbox = \"none\"",
        rejected.join("; ")
    ))
}

/// Directories kept read-only under every writable root (GRAFT-0133). Core's
/// protected paths (GRAFT-0040, `is_protected` in oxgraft-core's agent.rs),
/// plus `.codex` and `.aws` (after Codex) and the key stores `.ssh` and
/// `.gnupg` (review fix 6, iteration 684, SPEC-0006 AC335): with
/// [`READ_ONLY_FILES`], the same names as core's `sandbox_expansion::
/// PROTECTED_NAMES` (which has `.github` for `.github/workflows`). Keep the
/// lists in step; a CLI test compares them.
pub const READ_ONLY_DIRS: &[&str] =
    &[".git", ".oxgraft", ".agents", ".claude", ".codex", ".gemini", ".github/workflows", ".aws", ".ssh", ".gnupg"];
/// Files kept read-only at the top of every writable root (GRAFT-0133, GRAFT-0040).
pub const READ_ONLY_FILES: &[&str] = &[".mcp.json", "AGENTS.md", "CLAUDE.md", "GEMINI.md"];

/// Credential stores under the home directory that sandboxed commands can't
/// read when `sandbox_hide_credentials` is on (GRAFT-0212, trial; SPEC-0006
/// AC360). Each holds keys or tokens that work beyond this machine and that
/// a build or test has no business reading: SSH keys, AWS, Google Cloud and
/// Azure credentials, the GnuPG keyring, kubeconfigs (cluster tokens) and
/// the GitHub CLI's token. A directory is hidden whole (an empty, read-only
/// directory in its place); [`CREDENTIAL_FILES`] lists single files.
/// Left out on purpose: `~/.npmrc`, `~/.cargo/credentials.toml` and
/// `~/.pypirc`, whose registry settings installs read.
pub const CREDENTIAL_DIRS: &[&str] = &[".ssh", ".aws", ".gnupg", ".config/gcloud", ".azure", ".kube", ".config/gh"];
/// Credential files under the home directory hidden with
/// [`CREDENTIAL_DIRS`] (an empty file in their place): Docker registry
/// logins, `.netrc` passwords (curl, git over HTTPS) and git's stored HTTPS
/// credentials, in both places git's credential store reads them (review
/// fix, SPEC-0006 AC389). Only the file for Docker: `~/.docker` also holds
/// contexts and CLI plugins.
pub const CREDENTIAL_FILES: &[&str] = &[".docker/config.json", ".netrc", ".git-credentials", ".config/git/credentials"];
/// The `.env.<name>` files that are committed templates, not secrets, and
/// stay readable (after Codewhale v0.10.5, which exempted them because hiding
/// them broke `git status`; SPEC-0006 AC361).
pub const ENV_TEMPLATES: &[&str] = &["example", "sample", "template", "defaults", "dist", "schema"];
/// The name every workspace secrets file starts with. With [`ENV_TEMPLATES`]
/// it is the one definition both [`is_env_secret`] (bubblewrap) and
/// [`env_regexes`] (Seatbelt) are built from (review fix, SPEC-0006 AC379).
const ENV_STEM: &str = ".env";

/// Credential stores that environment variables move away from `HOME`
/// (review fix, SPEC-0006 AC380): the variable, and the stores under the
/// path it names (`""`: what it names is the store itself). `KUBECONFIG` is
/// a `:`-separated list of files. Review fix (SPEC-0006 AC389): git's
/// `$XDG_CONFIG_HOME/git/credentials`, `AZURE_CONFIG_DIR` and `NETRC`.
pub const MOVED_CREDENTIAL_STORES: &[(&str, &[&str])] = &[
    ("XDG_CONFIG_HOME", &["gcloud", "gh", "git/credentials"]),
    ("AZURE_CONFIG_DIR", &[""]),
    ("NETRC", &[""]),
    ("GH_CONFIG_DIR", &[""]),
    ("CLOUDSDK_CONFIG", &[""]),
    ("KUBECONFIG", &[""]),
    ("AWS_SHARED_CREDENTIALS_FILE", &[""]),
    ("AWS_CONFIG_FILE", &[""]),
    ("DOCKER_CONFIG", &["config.json"]),
    ("GNUPGHOME", &[""]),
];

/// The writable paths the OS sandbox adds of its own beyond the workspace
/// and the configured ones: Seatbelt's temporary directories (`/tmp` is
/// `/private/tmp`, `$TMPDIR` is under `/private/var/folders`). bubblewrap
/// gives each command a private `/tmp`, so there are none there. Hooks pin
/// the files they run from these too (review fix, SPEC-0006 AC384), and
/// Seatbelt hides `.env` names in them, where a command could move one to
/// (AC378).
pub const SEATBELT_TEMP_DIRS: &[&str] = &["/private/tmp", "/private/var/folders"];

/// [`SEATBELT_TEMP_DIRS`] on macOS, nothing elsewhere.
pub fn os_writable_paths() -> Vec<PathBuf> {
    if cfg!(target_os = "macos") { SEATBELT_TEMP_DIRS.iter().map(PathBuf::from).collect() } else { Vec::new() }
}

/// Whether `name` is a workspace secrets file the sandbox hides when
/// `sandbox_hide_credentials` is on: `.env` or `.env.<name>`, in any case,
/// but not one of the [`ENV_TEMPLATES`] (SPEC-0006 AC361).
pub fn is_env_secret(name: &std::ffi::OsStr) -> bool {
    let Some(name) = name.to_str() else { return false };
    match name.to_ascii_lowercase().strip_prefix(ENV_STEM) {
        Some("") => true,
        Some(rest) => {
            rest.strip_prefix('.').is_some_and(|suffix| !suffix.is_empty() && !ENV_TEMPLATES.contains(&suffix))
        }
        None => false,
    }
}

/// GRAFT-0212 (trial): hide credential stores and workspace `.env` files
/// from sandboxed commands. Off by default; the binary turns it on from
/// `sandbox_hide_credentials`.
static HIDE_CREDENTIALS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Turn credential hiding (GRAFT-0212) on or off for every later sandboxed command.
pub fn set_hide_credentials(on: bool) {
    HIDE_CREDENTIALS.store(on, std::sync::atomic::Ordering::SeqCst);
}

/// What the model is told when credential hiding is on (SPEC-0006 AC366),
/// so it asks instead of looking for a way around it.
pub fn hidden_credentials_note() -> String {
    let home: Vec<String> = CREDENTIAL_DIRS.iter().chain(CREDENTIAL_FILES).map(|n| format!("`~/{n}`")).collect();
    format!(
        "Sandbox: credential stores are hidden from bash commands ({}, and where {} point), and workspace `.env` \
         / `.env.*` files can't be read (`.env.example` and other templates stay readable). Don't try to read \
         them another way; if a step needs a secret, say so and let the user run it outside the sandbox.",
        home.join(", "),
        MOVED_CREDENTIAL_STORES.iter().map(|(v, _)| format!("`${v}`")).collect::<Vec<_>>().join(", ")
    )
}

/// The paths hidden from one sandboxed command (GRAFT-0212).
#[derive(Debug, Default, Clone, PartialEq)]
struct Masks {
    /// Directories replaced by an empty read-only directory (bubblewrap) or
    /// denied whole (Seatbelt).
    dirs: Vec<PathBuf>,
    /// Files replaced by an empty file (`/dev/null`) or denied (Seatbelt).
    files: Vec<PathBuf>,
    /// The paths as named, where a link leads to a hidden one (Seatbelt
    /// denies both spellings; bubblewrap's mount covers every path to it).
    aliases: Vec<PathBuf>,
}

/// What to hide (SPEC-0006 AC360-AC364): the [`CREDENTIAL_DIRS`] and
/// [`CREDENTIAL_FILES`] under `home` that exist, resolved through links, and
/// the workspace `env_files` the nested-repository walk met. A link among
/// those is hidden at its target when that is a file, and skipped when it
/// leads nowhere or to a directory (a `.env` directory is usually a Python
/// virtualenv). Fails closed: no home directory, a store that exists but
/// can't be resolved (a dangling link), or a writable root inside a store
/// (hiding the store would hide the workspace).
///
/// Review fix (SPEC-0006 AC380): the stores the [`MOVED_CREDENTIAL_STORES`]
/// variables in `moved` (the ones set, with their values) point to are
/// hidden the same way, under the same rules; a value that is not an
/// absolute path fails closed, an empty one (or an empty `KUBECONFIG`
/// entry) means the variable is unset, as the tools read it. Review fix
/// (AC382): a secrets file that is a link in a loop is skipped like one
/// that leads nowhere: no path reaches any content through it.
///
/// Review fix (SPEC-0006 AC388): `os_roots`, the paths the OS
/// sandbox makes writable of its own ([`os_writable_paths`]), count as
/// writable roots for the "root inside a store" refusal.
///
/// Review fix (SPEC-0006 AC395, amends AC390): a relative value fails
/// closed for every variable, `XDG_CONFIG_HOME` included. The XDG spec says
/// to ignore one, but git uses any non-empty value as it is and gh joins it
/// as a path, so both read a relative one against the directory they run
/// in; a command can change that directory (`cd sub && git push`), so no
/// fixed set of paths the sandbox could hide covers it.
fn credential_masks(
    roots: &[PathBuf],
    os_roots: &[PathBuf],
    home: Option<&Path>,
    env_files: &[PathBuf],
    moved: &[(&str, std::ffi::OsString)],
) -> Result<Masks, String> {
    let fail = |what: String| {
        format!(
            "{what}, so `sandbox_hide_credentials` can't hide the credential stores and sandboxed commands are not \
             run; fix it, or turn `sandbox_hide_credentials` off"
        )
    };
    let Some(home) = home.filter(|h| h.is_absolute()) else {
        return Err(fail("HOME is not set to an absolute path".into()));
    };
    let home = home
        .canonicalize()
        .map_err(|e| fail(format!("the home directory {} can't be resolved ({e})", home.display())))?;
    let mut stores: Vec<PathBuf> = CREDENTIAL_DIRS.iter().chain(CREDENTIAL_FILES).map(|n| home.join(n)).collect();
    for (var, value) in moved {
        let Some((_, under)) = MOVED_CREDENTIAL_STORES.iter().find(|(v, _)| v == var) else { continue };
        let values: Vec<PathBuf> =
            if *var == "KUBECONFIG" { std::env::split_paths(value).collect() } else { vec![PathBuf::from(value)] };
        for base in values.into_iter().filter(|v| !v.as_os_str().is_empty()) {
            if !base.is_absolute() {
                return Err(fail(format!(
                    "{var} is set to {}, which is not an absolute path (tools read it relative to the directory \
                     a command runs in, which the command can change)",
                    base.display()
                )));
            }
            stores.extend(under.iter().map(|u| if u.is_empty() { base.clone() } else { base.join(u) }));
        }
    }
    let mut m = Masks::default();
    for p in stores {
        match std::fs::symlink_metadata(&p) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(fail(format!("{} can't be looked at ({e})", p.display()))),
            Ok(_) => {}
        }
        let real = p.canonicalize().map_err(|e| fail(format!("{} can't be resolved ({e})", p.display())))?;
        let meta =
            std::fs::metadata(&real).map_err(|e| fail(format!("{} can't be looked at ({e})", real.display())))?;
        if let Some(r) = roots.iter().chain(os_roots).find(|r| r.starts_with(&real)) {
            return Err(fail(format!("{} is inside the credential store {}", r.display(), real.display())));
        }
        if real != p {
            m.aliases.push(p);
        }
        let list = if meta.is_dir() { &mut m.dirs } else { &mut m.files };
        if !list.contains(&real) {
            list.push(real);
        }
    }
    for f in env_files {
        let real = match f.canonicalize() {
            Ok(r) => r,
            // Gone since the walk, a link that leads nowhere or a link in a
            // loop (AC382): nothing to read.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound || is_loop(&e) => continue,
            Err(e) => return Err(fail(format!("{} can't be resolved ({e})", f.display()))),
        };
        if real.is_dir() {
            continue;
        }
        if &real != f {
            m.aliases.push(f.clone());
        }
        if !m.files.contains(&real) {
            m.files.push(real);
        }
    }
    // A file inside a hidden directory is hidden with it (and bubblewrap
    // couldn't mount onto it inside the empty directory).
    let dirs = m.dirs.clone();
    m.files.retain(|f| !dirs.iter().any(|d| f.starts_with(d)));
    Ok(m)
}

/// `p` as text for bubblewrap's arguments or a Seatbelt profile (review
/// fix, iteration 734, SPEC-0006 AC371): a path that isn't valid UTF-8
/// refuses the sandbox rather than being re-encoded, which would name
/// another path (or none) and leave the real one unprotected.
fn text(p: &Path) -> Result<&str, String> {
    p.to_str().ok_or_else(|| {
        format!(
            "{} is not valid UTF-8, so the sandbox can't name it to bubblewrap or Seatbelt exactly and sandboxed \
             commands are not run; rename it, or use sandbox = \"none\"",
            p.display()
        )
    })
}

/// Whether `e` is a link loop (`ELOOP`).
fn is_loop(e: &std::io::Error) -> bool {
    #[cfg(unix)]
    return e.raw_os_error() == Some(rustix::io::Errno::LOOP.raw_os_error());
    #[cfg(not(unix))]
    {
        let _ = e;
        false
    }
}

/// `s` with the characters a Seatbelt (POSIX extended) regex gives a meaning escaped.
fn regex_escape(s: &str) -> String {
    s.chars().fold(String::new(), |mut out, c| {
        if "\\.^$|?*+()[]{}".contains(c) {
            out.push('\\');
        }
        out.push(c);
        out
    })
}

/// `s` as a regex that matches it in any ASCII case (`[eE]` for `e`), as
/// [`is_env_secret`] compares names.
fn any_case(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphabetic() {
                format!("[{}{}]", c.to_ascii_lowercase(), c.to_ascii_uppercase())
            } else {
                regex_escape(&c.to_string())
            }
        })
        .collect()
}

/// The two Seatbelt regexes that pick the secrets files below `base`,
/// built from [`ENV_STEM`] and [`ENV_TEMPLATES`] as [`is_env_secret`] is
/// (review fix, SPEC-0006 AC379): a path is a secret when it matches the
/// first and not the second (Seatbelt's regexes have no negation, so the
/// templates are allowed again by a later rule). Both are case-insensitive,
/// and `.env.` (an empty suffix) is not a secret.
fn env_regexes(base: &Path) -> Result<(String, String), String> {
    let base = regex_escape(text(base)?);
    let stem = any_case(ENV_STEM);
    let templates: Vec<String> = ENV_TEMPLATES.iter().map(|t| any_case(t)).collect();
    Ok((format!("^{base}/(.*/)?{stem}(\\.[^/]+)?$"), format!("^{base}/(.*/)?{stem}\\.({})$", templates.join("|"))))
}

/// The Seatbelt rules for [`Masks`] (SPEC-0006 AC363, AC378): reads of the
/// stores denied, and reads of the contents of every `.env` / `.env.*` under
/// the writable `roots` and Seatbelt's own temporary directories by name,
/// made later or not, with the templates allowed again (later rules win).
/// Only `file-read-data` for `.env` names, so `git status` can still
/// `lstat` a tracked one. Writes are denied too (review fix, AC378): a
/// hidden path can't be renamed (`mv .env x; cat x`), removed or made, and
/// a directory above a hidden store inside a writable root or a temporary
/// directory can't be renamed (moving the store out from under its literal
/// path; AC387). A directory with a `.env` name is allowed again (AC391). These rules must
/// come before the read-only paths' write denies ([`seatbelt_profile`]), so
/// a template's write allowance can't reopen a protected path. Hard links
/// are not denied: whether Seatbelt checks a link's source against
/// `file-write*` is unknown, and `file-link` is not a documented operation
/// (AC386). Unconfirmed for want of a Mac.
fn seatbelt_masks(roots: &[PathBuf], m: &Masks) -> Result<String, String> {
    let quote = |p: &str| p.replace('\\', "\\\\").replace('"', "\\\"");
    let mut out = String::new();
    let temp: Vec<PathBuf> = SEATBELT_TEMP_DIRS.iter().map(PathBuf::from).collect();
    for r in roots.iter().chain(temp.iter().filter(|t| !roots.contains(t))) {
        let (secret, template) = env_regexes(r)?;
        let (secret, template) = (quote(&secret), quote(&template));
        out.push_str(&format!("(deny file-read-data (regex \"{secret}\"))(deny file-write* (regex \"{secret}\"))"));
        // A directory with such a name (a virtualenv, `python -m venv .env`)
        // is no secrets file: allowed again, as bubblewrap skips it (review
        // fix, SPEC-0006 AC391). An allowance, so if `vnode-type` never
        // matched, the names would stay denied (fail closed).
        let dir = format!("(require-all (regex \"{secret}\") (vnode-type DIRECTORY))");
        out.push_str(&format!("(allow file-read-data {dir})(allow file-write* {dir})"));
        out.push_str(&format!(
            "(allow file-read-data (regex \"{template}\"))(allow file-write* (regex \"{template}\"))"
        ));
    }
    // After the templates' allowances, so a store whose name looks like a
    // template (`KUBECONFIG=<ws>/.env.example`) stays hidden.
    if !(m.dirs.is_empty() && m.files.is_empty()) {
        let mut paths = String::new();
        for d in &m.dirs {
            paths.push_str(&format!(" (subpath \"{}\")", quote(text(d)?)));
        }
        for f in m.files.iter().chain(&m.aliases) {
            paths.push_str(&format!(" (literal \"{}\")", quote(text(f)?)));
        }
        out.push_str(&format!("(deny file-read*{paths})(deny file-write*{paths})"));
        // The directories above a hidden path that the `.env` regexes don't
        // follow by name and that a command could rename: every one inside
        // a writable root or one of Seatbelt's temporary directories (review
        // fix, SPEC-0006 AC387: with `KUBECONFIG=/tmp/kube/config`,
        // `mv /tmp/kube /tmp/k2` moved the store out from under its path),
        // a root inside another one included.
        let writable: Vec<&Path> = roots.iter().chain(&temp).map(PathBuf::as_path).collect();
        let mut above: Vec<&Path> = Vec::new();
        for p in m.dirs.iter().chain(&m.files).chain(&m.aliases) {
            if p.file_name().is_some_and(is_env_secret) {
                continue;
            }
            for a in p.ancestors().skip(1) {
                if writable.iter().any(|r| a.starts_with(r) && a != *r) && !above.contains(&a) {
                    above.push(a);
                }
            }
        }
        if !above.is_empty() {
            out.push_str("(deny file-write*");
            for a in above {
                out.push_str(&format!(" (literal \"{}\")", quote(text(a)?)));
            }
            out.push(')');
        }
    }
    Ok(out)
}

/// Review fix 6 (iteration 684, SPEC-0006 AC334): a writable root that is
/// the home directory (`home`), or holds it, would make the shell's startup
/// files, `~/.ssh` and `~/.config` writable, and they run or are read
/// outside the sandbox later. Fail closed, as sandbox expansions do.
fn refuse_home(roots: &[PathBuf], home: Option<&Path>) -> Result<(), String> {
    let Some(home) = home.filter(|h| h.is_absolute()) else { return Ok(()) };
    let home = home.canonicalize().unwrap_or_else(|_| home.to_path_buf());
    match roots.iter().find(|r| home.starts_with(r)) {
        Some(r) => Err(format!(
            "{} is your home directory or holds it: sandboxed commands could change your shell startup files and \
             ~/.ssh, which run outside the sandbox later, so they are not run; start oxgraft in a project \
             directory, or use sandbox = \"none\"",
            r.display()
        )),
        None => Ok(()),
    }
}

/// The workspace first, then the extra writable paths, canonicalized where they exist.
fn writable_roots(ws: &Path, writable: &[String]) -> Vec<PathBuf> {
    let mut roots = vec![ws.to_path_buf()];
    roots.extend(writable.iter().map(|w| Path::new(w).canonicalize().unwrap_or_else(|_| PathBuf::from(w))));
    roots
}

/// The real git directory a worktree's `.git` pointer file names (`gitdir: …`), and
/// the shared repository directory it points at (`commondir`), when they exist.
/// Both files are read only when they are regular files, so a `.git` (or
/// `commondir`) that is a named pipe never blocks a sandboxed command
/// (review fix, SPEC-0006 AC297).
fn pointed_gitdirs(dot_git: &Path) -> Vec<PathBuf> {
    const CAP: u64 = 64 * 1024;
    let Ok(text) = crate::util::read_regular(dot_git, CAP) else { return Vec::new() };
    let Some(target) = text.lines().find_map(|l| l.strip_prefix("gitdir:")).map(str::trim) else {
        return Vec::new();
    };
    let base = dot_git.parent().unwrap_or(Path::new("/"));
    let Ok(gitdir) = base.join(target).canonicalize() else { return Vec::new() };
    let mut out = vec![gitdir.clone()];
    if let Ok(common) = crate::util::read_regular(&gitdir.join("commondir"), CAP)
        && let Ok(common) = gitdir.join(common.trim()).canonicalize()
    {
        out.push(common);
    }
    out
}

/// Paths to keep read-only inside the writable roots (GRAFT-0133): the protected
/// names under each root (canonicalized when they exist, so a symlink can't steer
/// the mount elsewhere) and, for a git worktree, the real gitdir its `.git` file
/// names. Only paths inside a writable root are returned; anything else is already
/// read-only. A path listed explicitly in `writable` stays writable (the opt-out).
/// The roots in `bare` (the session's scratchpad, review fix C1 of iteration
/// 509) get no protected names of their own, while what another root's names
/// resolve to inside one of them (a workspace `.git` file whose `gitdir:` is
/// there) stays read-only, as before 509 (review fix M2, iteration 517),
/// even when it is the scratchpad itself (review fix M5, iteration 533).
fn read_only_paths_but(roots: &[PathBuf], bare: &[PathBuf]) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = Vec::new();
    // Git directories a `.git` file names (and their `commondir`).
    let mut gitdirs: Vec<PathBuf> = Vec::new();
    for root in roots.iter().filter(|r| !bare.contains(r)) {
        for name in READ_ONLY_DIRS.iter().chain(READ_ONLY_FILES) {
            let p = root.join(name);
            if *name == ".git" && p.is_file() {
                let pointed = pointed_gitdirs(&p);
                gitdirs.extend(pointed.iter().cloned());
                found.extend(pointed);
            }
            found.push(p.canonicalize().unwrap_or(p));
        }
    }
    let explicit = roots.get(1..).unwrap_or_default();
    let mut kept: Vec<PathBuf> = Vec::new();
    for p in found {
        // A gitdir that is a bare root itself (`gitdir: <scratchpad>`) stays
        // read-only: the opt-out is for paths listed as writable on purpose,
        // not for the session's scratchpad (review fix M5, iteration 533).
        let opted_out = explicit.contains(&p) && !(bare.contains(&p) && gitdirs.contains(&p));
        if roots.iter().any(|r| p.starts_with(r)) && !opted_out && !kept.contains(&p) {
            kept.push(p);
        }
    }
    kept
}

/// How long the walk for nested repositories may take before it gives up,
/// refusing the sandbox (review fix, iteration 693, SPEC-0006 AC347). What
/// it read by then is remembered ([`WALK_CACHE`]), so the next command's
/// walk goes further.
const NESTED_GIT_BUDGET: std::time::Duration = std::time::Duration::from_secs(20);

/// How long the hooks-directory lookups of all the work trees in the
/// workspace (itself and nested repositories) may take together; past it
/// the sandbox is refused (SPEC-0006 AC348).
const HOOKS_BUDGET: std::time::Duration = std::time::Duration::from_secs(20);

/// Most git lookups of hooks directories run at once.
const HOOKS_WORKERS: usize = 8;

/// The most of git's answer that is read (4 MiB); past it the pipe is
/// closed, so git fails writing the rest (a failure, not an answer).
const GIT_ANSWER_CAP: u64 = 4 << 20;

/// How long git may take to answer one question about a repository.
const GIT_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// How old (by its change time) a directory must be before the walk
/// remembers what it holds: a change in the same clock tick as the walk's
/// read would leave the change time as it was (racy timestamps, as git's
/// index has them).
const SETTLED_SECS: i64 = 3;

/// What [`nested_git`] found below the workspace.
#[derive(Debug, Default, PartialEq)]
struct NestedGit {
    /// Every nested `.git` (directory or file), the git directory a `.git`
    /// file names, directories that are git directories by content (a
    /// bare repository), and directories the user owns but can't read or
    /// enter (kept read-only whole, SPEC-0006 AC350), to keep read-only.
    read_only: Vec<PathBuf>,
    /// The work trees holding a nested `.git`, whose hooks directory is
    /// looked up too.
    work_trees: Vec<PathBuf>,
    /// Workspace `.env` / `.env.*` files and links with those names
    /// ([`is_env_secret`]), hidden when `sandbox_hide_credentials` is on
    /// (GRAFT-0212, SPEC-0006 AC362): found by this walk, which runs before
    /// every sandboxed command anyway, so they cost no extra reads.
    env_files: Vec<PathBuf>,
}

/// A directory's identity and change times: any entry added, removed or
/// renamed in it, and any `chmod`, `chown` or ACL change of it, moves its
/// change time, which no command can set back (`utimensat` can't set it,
/// and the sandbox has no `CAP_SYS_TIME`).
type Stamp = (u64, u64, i64, i64, i64, i64, u64);

#[cfg(unix)]
fn stamp(meta: &std::fs::Metadata) -> Option<Stamp> {
    use std::os::unix::fs::MetadataExt as _;
    Some((meta.dev(), meta.ino(), meta.mtime(), meta.mtime_nsec(), meta.ctime(), meta.ctime_nsec(), meta.nlink()))
}

#[cfg(not(unix))]
fn stamp(_meta: &std::fs::Metadata) -> Option<Stamp> {
    None
}

/// What the walk needs of one directory, as it last read it.
#[derive(Debug)]
struct Listing {
    stamp: Stamp,
    /// The walk that last used it, to forget directories that are gone.
    walk: u64,
    /// How many entries it holds.
    count: usize,
    /// The entries the walk looks at: directories, `.git`, and the names
    /// that make a git directory (`HEAD`, `objects`, `refs`, `commondir`,
    /// `gitdir`), and `.env` files ([`is_env_secret`]), with their types.
    entries: Vec<(std::ffi::OsString, std::fs::FileType)>,
}

/// What the walk read in earlier walks (review fix, iteration 693,
/// SPEC-0006 AC347): a directory whose [`Stamp`] is unchanged holds the
/// same entries, so it costs one `lstat`, not a read. Only directories
/// [`SETTLED_SECS`] old are kept.
#[derive(Debug, Default)]
struct WalkCache {
    walks: u64,
    dirs: std::collections::HashMap<PathBuf, Listing>,
}

static WALK_CACHE: std::sync::LazyLock<std::sync::Mutex<WalkCache>> = std::sync::LazyLock::new(Default::default);

/// How the walk can see one directory below the workspace.
enum Seen {
    Listed(Listing),
    /// Removed since its parent was read.
    Gone,
    /// The user owns it but can't read or enter it: the command could
    /// `chmod` it back, so it is kept read-only whole (SPEC-0006 AC350).
    Hidden,
    /// Someone else's, and this user can't enter it: nor can the command
    /// (it has no capabilities then), so nothing in it can change.
    Closed,
}

/// Whether this process's user owns `meta`'s file.
#[cfg(unix)]
fn own(meta: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    meta.uid() == rustix::process::geteuid().as_raw()
}

#[cfg(not(unix))]
fn own(_meta: &std::fs::Metadata) -> bool {
    false
}

/// Read `dir` (not the workspace itself), whose metadata is `meta`.
fn see(dir: &Path, meta: &std::fs::Metadata, stamp: Stamp) -> Result<Seen, std::io::Error> {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Seen::Gone),
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied && own(meta) => return Ok(Seen::Hidden),
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied && !searchable(dir) => return Ok(Seen::Closed),
        Err(e) => return Err(e),
    };
    // Readable but not searchable: what is inside can't be looked at, and
    // the owner can change that.
    if !searchable(dir) {
        return Ok(if own(meta) { Seen::Hidden } else { Seen::Closed });
    }
    list(entries, stamp).map(Seen::Listed)
}

/// The entries of an open directory the walk looks at.
fn list(entries: std::fs::ReadDir, stamp: Stamp) -> Result<Listing, std::io::Error> {
    #[cfg(test)]
    tests::DIR_READS.with(|c| c.set(c.get() + 1));
    let mut listing = Listing { stamp, walk: 0, count: 0, entries: Vec::new() };
    for entry in entries {
        let entry = entry?;
        listing.count += 1;
        let kind = entry.file_type()?;
        let name = entry.file_name();
        let marker = matches!(name.to_str(), Some(".git" | "HEAD" | "objects" | "refs" | "commondir" | "gitdir"));
        if kind.is_dir() || marker || is_env_secret(&name) {
            listing.entries.push((name, kind));
        }
    }
    Ok(listing)
}

/// Review fix 3b (iteration 682, SPEC-0006 AC337): every git repository
/// below the workspace, not only its top-level `.git`. A nested repository's
/// `.git/config` (`core.fsmonitor`, `core.hooksPath`) and hooks run outside
/// the sandbox the next time git is used in it (a submodule's on the
/// parent's `git status`), so they are kept read-only too. Symlinks are not
/// followed; a `.git` that is a symlink can't be kept from being replaced
/// under bubblewrap, so it refuses the sandbox. The walk doesn't enter the
/// workspace's own protected directories (read-only anyway). A directory
/// the user owns but can't read or enter is kept read-only whole, one of
/// someone else's that the user can't enter is skipped, and one it can't
/// read that the command could enter fails closed (SPEC-0006 AC350). Every
/// directory is walked, ignored ones too: a sandboxed command can write
/// `.gitignore` (AC347). Past `budget` the walk fails closed; what it read
/// is remembered for the next walk ([`WalkCache`]).
fn nested_git(ws: &Path, budget: std::time::Duration) -> Result<NestedGit, String> {
    let fail = |d: &Path, e: &dyn std::fmt::Display| {
        format!(
            "{} can't be read ({e}), so nested git repositories there can't be kept read-only and sandboxed \
             commands are not run; use sandbox = \"none\"",
            d.display()
        )
    };
    let skipped: Vec<&str> = READ_ONLY_DIRS.iter().copied().filter(|d| !d.contains('/')).collect();
    let start = std::time::Instant::now();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX));
    #[cfg(test)]
    let settled = tests::SETTLED_FOR.with(std::cell::Cell::get).unwrap_or(SETTLED_SECS);
    #[cfg(not(test))]
    let settled = SETTLED_SECS;
    let mut cache = WALK_CACHE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    cache.walks += 1;
    let walk = cache.walks;
    let mut out = NestedGit::default();
    // Each directory to read, and whether it is inside a directory already
    // kept read-only whole as a git directory by content (only `.env` files
    // are looked for there, SPEC-0006 AC383).
    let mut stack = vec![(ws.to_path_buf(), false)];
    let mut seen = 0usize;
    while let Some((dir, inside)) = stack.pop() {
        if start.elapsed() >= budget {
            return Err(format!(
                "searching the workspace for nested git repositories (which the sandbox must keep read-only) took \
                 over {} s ({seen} files and directories so far), so sandboxed commands are not run; what was read \
                 is remembered, so trying again goes further; or start oxgraft in a smaller directory, or use \
                 sandbox = \"none\"",
                budget.as_secs()
            ));
        }
        let top = dir == ws;
        let meta = match std::fs::symlink_metadata(&dir) {
            Ok(m) => m,
            Err(e) if !top && e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(fail(&dir, &e)),
        };
        let stamp = stamp(&meta);
        let hit = match (cache.dirs.get_mut(&dir), stamp) {
            (Some(l), Some(s)) if l.stamp == s => {
                l.walk = walk;
                true
            }
            _ => false,
        };
        let fresh = if hit {
            None
        } else {
            let s = stamp.unwrap_or_default();
            let read = if top {
                std::fs::read_dir(&dir).and_then(|e| list(e, s)).map(Seen::Listed)
            } else {
                see(&dir, &meta, s)
            };
            match read.map_err(|e| fail(&dir, &e))? {
                Seen::Listed(l) => Some(l),
                Seen::Gone | Seen::Closed => continue,
                Seen::Hidden => {
                    if !inside {
                        out.read_only.push(dir);
                    }
                    continue;
                }
            }
        };
        let Some(listing) = fresh.as_ref().or_else(|| cache.dirs.get(&dir)) else { continue };
        seen += listing.count;
        let (mut head, mut git_parts) = (false, false);
        let mut children = Vec::new();
        for (name, kind) in &listing.entries {
            let path = dir.join(name);
            match name.to_str() {
                Some("HEAD") if !kind.is_dir() => head = true,
                Some("objects" | "refs") if kind.is_dir() => git_parts = true,
                Some("commondir" | "gitdir") if kind.is_file() => git_parts = true,
                _ => {}
            }
            if !kind.is_dir() && is_env_secret(name) {
                out.env_files.push(path);
                continue;
            }
            if name == ".git" {
                if top || inside {
                    continue;
                }
                if kind.is_symlink() {
                    return Err(format!(
                        "{} is a symlink, and bubblewrap can't keep a symlink itself read-only: a sandboxed command \
                         could replace it with a repository whose config runs code outside the sandbox; make it a \
                         directory or a `gitdir:` file, or use sandbox = \"none\"",
                        path.display()
                    ));
                }
                if kind.is_file() {
                    out.read_only.extend(pointed_gitdirs(&path));
                }
                out.read_only.push(path);
                out.work_trees.push(dir.clone());
                continue;
            }
            if kind.is_dir() && !(top && name.to_str().is_some_and(|n| skipped.contains(&n))) {
                children.push(path);
            }
        }
        // A git directory by its content, whatever its name (a bare
        // repository, `--separate-git-dir`): its hooks and config run when
        // git is used in it (a push into it, too).
        let bare = !top && head && git_parts;
        if let (Some(mut l), Some(s)) = (fresh, stamp)
            && s.4 + settled < now
        {
            l.walk = walk;
            cache.dirs.insert(dir.clone(), l);
        }
        // Review fix (SPEC-0006 AC383): a directory kept read-only as a git
        // directory by content is still searched for `.env` files, which
        // need hiding whatever holds them (a project directory can look
        // bare by accident: a `HEAD` file and a `refs` directory).
        if bare && !inside {
            out.read_only.push(dir);
        }
        let inside = inside || bare;
        stack.extend(children.into_iter().map(|c| (c, inside)));
    }
    // Forget directories below the workspace that this walk didn't meet.
    cache.dirs.retain(|d, l| l.walk == walk || !d.starts_with(ws));
    Ok(out)
}

/// Whether this process may enter `dir`.
#[cfg(unix)]
fn searchable(dir: &Path) -> bool {
    rustix::fs::access(dir, rustix::fs::Access::EXEC_OK).is_ok()
}

#[cfg(not(unix))]
fn searchable(_dir: &Path) -> bool {
    true
}

/// The `git` Oxgraft asks about hooks: the system one, else the first on
/// PATH that is absolute and outside every writable root (checked through
/// symlinks), so never a program a sandboxed command could have planted.
/// `None` when there is none: then no git can run hooks either.
fn trusted_git(roots: &[PathBuf]) -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = ["/usr/bin/git", "/bin/git"].iter().map(PathBuf::from).collect();
    if let Some(paths) = std::env::var_os("PATH") {
        candidates.extend(std::env::split_paths(&paths).map(|p| p.join("git")));
    }
    candidates.into_iter().filter(|c| c.is_absolute() && c.is_file()).find_map(|c| {
        let real = c.canonicalize().ok()?;
        let alias = c.parent().and_then(|p| p.canonicalize().ok()).map(|p| p.join("git"));
        let inside = |p: &Path| roots.iter().any(|r| p.starts_with(r));
        (!inside(&real) && !alias.as_deref().is_some_and(inside)).then_some(real)
    })
}

/// Environment variables that point git at another repository, config file,
/// index or work tree than the one found from the directory, or stop it
/// looking upwards (as core's `git::LOCATION_VARS`, plus `GIT_CONFIG` and
/// `GIT_CEILING_DIRECTORIES`): with `GIT_DIR` set in Oxgraft's environment,
/// `core.hooksPath` was read from another repository and the workspace's
/// hooks directory stayed writable (review-regress3 4).
const GIT_LOCATION_VARS: [&str; 9] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_NAMESPACE",
    "GIT_CONFIG",
    "GIT_CEILING_DIRECTORIES",
];

/// What git printed, and how it ended.
#[derive(Debug)]
struct GitOut {
    /// The exit code, `None` when killed by a signal.
    code: Option<i32>,
    stdout: Vec<u8>,
    /// The start of what it printed on stderr, for refusals.
    stderr: Vec<u8>,
}

impl GitOut {
    /// git's own words on why it failed, on one line.
    fn why(&self) -> String {
        let text = String::from_utf8_lossy(&self.stderr);
        let words: Vec<&str> = text.split_whitespace().collect();
        if words.is_empty() {
            match self.code {
                Some(c) => format!("git exited with {c}"),
                None => "git was killed".into(),
            }
        } else {
            words.join(" ")
        }
    }
}

/// Which config git reads besides what it is asked about (SPEC-0006
/// AC374). Never a repository's: `GIT_DIR` is `/dev/null`, so the lookup
/// doesn't depend on which repository the directory is in, and a
/// repository config git can't parse (a directory include, which git 2.43
/// dies on) is read file by file instead of stopping every lookup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scope {
    /// The system and global config and `-c` / `GIT_CONFIG_COUNT` entries.
    Shared,
    /// Nothing but what the command line names.
    Alone,
}

/// The most of git's stderr kept for a refusal.
const GIT_STDERR_CAP: u64 = 4096;

/// Run the trusted `git` with `args`, reading `scope`'s config, from `/`;
/// fails closed, naming `what` it was asked, when git can't start or
/// doesn't answer within [`GIT_WAIT`].
fn git_run(git: &Path, args: &[&std::ffi::OsStr], scope: Scope, what: &str) -> Result<GitOut, String> {
    use std::io::Read as _;
    use wait_timeout::ChildExt as _;
    let mut cmd = Command::new(git);
    // Never a repository Oxgraft's own environment names (review fix,
    // iteration 696, SPEC-0006 AC351), nor the one holding the directory.
    for var in GIT_LOCATION_VARS {
        cmd.env_remove(var);
    }
    cmd.env("GIT_DIR", "/dev/null");
    if scope == Scope::Alone {
        for var in ["GIT_CONFIG_SYSTEM", "GIT_CONFIG_PARAMETERS", "GIT_CONFIG_COUNT"] {
            cmd.env_remove(var);
        }
        cmd.env("GIT_CONFIG_NOSYSTEM", "1").env("GIT_CONFIG_GLOBAL", "/dev/null");
    }
    let mut child = cmd
        .args(["-c", "core.fsmonitor=false"])
        .args(args)
        .current_dir("/")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("git can't be run to ask {what}: {e}"))?;
    // Read while git runs, so a long answer can't fill the pipe and stall
    // it; past the cap the pipe is closed, so git fails writing the rest
    // (a failure, not an answer).
    let read = |out: Option<Box<dyn std::io::Read + Send>>, cap: u64| {
        out.map(|out| {
            std::thread::spawn(move || {
                let mut bytes = Vec::new();
                let _ = out.take(cap).read_to_end(&mut bytes);
                bytes
            })
        })
    };
    let stdout = read(child.stdout.take().map(|o| Box::new(o) as Box<dyn std::io::Read + Send>), GIT_ANSWER_CAP);
    let stderr = read(child.stderr.take().map(|o| Box::new(o) as Box<dyn std::io::Read + Send>), GIT_STDERR_CAP);
    let status = match child.wait_timeout(GIT_WAIT) {
        Ok(Some(status)) => status,
        Ok(None) | Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!(
                "git didn't say {what} within {} s, so the paths it names can't be kept read-only and sandboxed \
                 commands are not run",
                GIT_WAIT.as_secs()
            ));
        }
    };
    let join = |h: Option<std::thread::JoinHandle<Vec<u8>>>| h.and_then(|h| h.join().ok()).unwrap_or_default();
    Ok(GitOut { code: status.code(), stdout: join(stdout), stderr: join(stderr) })
}

/// [`git_run`]'s arguments from plain words.
fn words<'a>(w: &[&'a str]) -> Vec<&'a std::ffi::OsStr> {
    w.iter().map(|s| std::ffi::OsStr::new(*s)).collect()
}

/// Where a path really leads, as the kernel resolves it (review fix,
/// iteration 734, SPEC-0006 AC372, AC373).
#[derive(Debug, Default, PartialEq)]
struct Resolved {
    /// The path, through every link, `..` taken where it is met.
    real: PathBuf,
    /// The first missing component of each run of missing ones that a
    /// later `..` steps out of (`ws/later` for `ws/later/../local.inc`): it
    /// is kept read-only (an empty placeholder directory), so a command
    /// can't make it a link to a directory of its choosing.
    pins: Vec<PathBuf>,
    /// Existing paths a `..` steps out of (`ws/src` for
    /// `ws/src/../local.inc`): they are kept from being renamed or
    /// removed, so a command can't put a link in their place.
    steps: Vec<PathBuf>,
}

/// Resolve `path` (absolute) component by component, as the kernel does:
/// an existing component through its links, and `..` from where that
/// leads. Not lexically: `ws/later/../x` is `ws/a/x` once `later` is a link
/// to `ws/a/b`. Below a missing component nothing can be resolved, so the
/// rest is taken lexically and that component is pinned ([`Resolved`]).
fn resolve(path: &Path) -> Resolved {
    use std::path::Component;
    let mut out = Resolved::default();
    let mut cur = PathBuf::new();
    // The first missing component of the current run, while in one.
    let mut missing: Option<PathBuf> = None;
    for c in path.components() {
        match c {
            Component::Prefix(_) | Component::RootDir => cur.push(c),
            Component::CurDir => {}
            Component::ParentDir => {
                match &missing {
                    Some(m) => {
                        if !out.pins.contains(m) {
                            out.pins.push(m.clone());
                        }
                        cur.pop();
                        // Back above the run: `cur` is real again.
                        if !cur.starts_with(m) {
                            missing = None;
                        }
                    }
                    None => {
                        if cur.parent().is_some() && !out.steps.contains(&cur) {
                            out.steps.push(cur.clone());
                        }
                        cur.pop();
                    }
                }
            }
            Component::Normal(name) => {
                let next = cur.join(name);
                if missing.is_some() {
                    cur = next;
                    continue;
                }
                match next.canonicalize() {
                    Ok(real) => cur = real,
                    // Missing, or a link that leads nowhere.
                    Err(_) => {
                        missing = Some(next.clone());
                        cur = next;
                    }
                }
            }
        }
    }
    out.real = cur;
    out
}

/// Most config files inside a writable root (and not in a read-only path)
/// followed for one repository; more refuses the sandbox (SPEC-0006
/// AC358, AC375).
const MAX_CONFIG_FILES: usize = 64;

/// Most config files followed for one repository wherever they are: files
/// outside every writable root are the user's own and can't be changed by
/// a command, so they count only here (SPEC-0006 AC375).
const MAX_CONFIG_SEEN: usize = 1024;

/// How deep includes are followed; git itself stops at 10 (SPEC-0006 AC358).
const MAX_INCLUDE_DEPTH: usize = 10;

/// A path from bytes git printed.
fn git_path(bytes: &[u8]) -> PathBuf {
    #[cfg(unix)]
    return PathBuf::from(<std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(bytes));
    #[cfg(not(unix))]
    return PathBuf::from(String::from_utf8_lossy(bytes).into_owned());
}

/// What the lookup reads in a config entry's key (git prints section and
/// name in lower case).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Key {
    /// `include.path`, `includeIf.<condition>.path` (and anything else that
    /// starts so and ends in `path`: more is followed, never less).
    Include,
    /// `core.hooksPath`.
    Hooks,
    /// `core.worktree`.
    Worktree,
    Other,
}

fn key_kind(key: &[u8]) -> Key {
    let key = key.to_ascii_lowercase();
    if (key.starts_with(b"include.") || key.starts_with(b"includeif.")) && key.ends_with(b"path") {
        Key::Include
    } else if key == b"core.hookspath" {
        Key::Hooks
    } else if key == b"core.worktree" {
        Key::Worktree
    } else {
        Key::Other
    }
}

/// An entry of `git config --list -z`: `key\nvalue`, or `key` alone for a
/// key without a value.
fn split_entry(entry: &[u8]) -> (&[u8], Option<&[u8]>) {
    match entry.iter().position(|b| *b == b'\n') {
        Some(at) => (&entry[..at], Some(&entry[at + 1..])),
        None => (entry, None),
    }
}

/// What the lookup takes from one config file, whatever the conditions of
/// its sections (SPEC-0006 AC356, AC374).
#[derive(Debug, Default)]
struct ConfigFacts {
    /// Its include entries: the key, and the path as git takes it (`~`
    /// and `%(prefix)/` expanded, a relative one as written).
    includes: Vec<(String, PathBuf)>,
    /// Its `core.hooksPath` values, expanded alike.
    hooks: Vec<PathBuf>,
    /// Its `core.worktree` values.
    worktrees: Vec<PathBuf>,
}

/// A config file's identity, change times and size, read through links:
/// any write moves its change time, which no command can set back
/// (`utimensat` can't set it).
type FileStamp = (u64, u64, i64, i64, i64, i64, u64);

#[cfg(unix)]
fn file_stamp(meta: &std::fs::Metadata) -> Option<FileStamp> {
    use std::os::unix::fs::MetadataExt as _;
    Some((meta.dev(), meta.ino(), meta.mtime(), meta.mtime_nsec(), meta.ctime(), meta.ctime_nsec(), meta.size()))
}

#[cfg(not(unix))]
fn file_stamp(_meta: &std::fs::Metadata) -> Option<FileStamp> {
    None
}

/// What config files held when last read (review fix, iteration 736,
/// SPEC-0006 AC374), as [`WalkCache`] keeps directories: a file whose
/// [`FileStamp`] is unchanged holds the same entries, so it costs a `stat`,
/// not a git run. Only files [`SETTLED_SECS`] old are kept, and only for
/// the `HOME` they were expanded with.
#[derive(Debug, Default)]
struct ConfigCache {
    home: Option<std::ffi::OsString>,
    files: std::collections::HashMap<PathBuf, Remembered>,
}

/// Most files [`CONFIG_CACHE`] keeps; past it, it starts again.
const CONFIG_CACHE_CAP: usize = 4096;

static CONFIG_CACHE: std::sync::LazyLock<std::sync::Mutex<ConfigCache>> = std::sync::LazyLock::new(Default::default);

/// A config file's [`FileStamp`] and what it held then.
type Remembered = (FileStamp, std::sync::Arc<ConfigFacts>);

/// The config every repository reads besides its own: the system and
/// global files, and the entries of `-c` / `GIT_CONFIG_COUNT`, which no
/// file holds (SPEC-0006 AC374).
#[derive(Debug, Default)]
struct SharedConfig {
    files: Vec<PathBuf>,
    includes: Vec<(String, PathBuf)>,
    hooks: Vec<PathBuf>,
}

/// One lookup of the config files and hooks directories of the
/// workspace's repositories (SPEC-0006 AC355-AC358, AC370-AC375).
struct GitLookup<'a> {
    git: &'a Path,
    roots: &'a [PathBuf],
    read_only: &'a [PathBuf],
    budget: std::time::Duration,
    deadline: std::time::Instant,
    /// How old a file must be to be remembered ([`SETTLED_SECS`]).
    settled: i64,
    home: Option<std::ffi::OsString>,
    shared: SharedConfig,
    /// Files read in this lookup, so each is read once however many
    /// repositories read it (the global config, a shared include), also
    /// when two workers come to it at once: the second waits on its slot.
    memo: std::sync::Mutex<std::collections::HashMap<PathBuf, std::sync::Arc<std::sync::Mutex<Option<Remembered>>>>>,
}

/// What one repository's git reads or runs from, to keep read-only or
/// pinned ([`repo_paths`]).
#[derive(Debug, Default)]
struct RepoPaths {
    /// Hooks directories (`core.hooksPath`).
    hooks: Vec<PathBuf>,
    /// Config files, missing ones too.
    configs: Vec<PathBuf>,
    /// Missing directories a `..` steps out of ([`Resolved::pins`]).
    pins: Vec<PathBuf>,
    /// Existing paths a `..` steps out of, and directories named as config
    /// files ([`Resolved::steps`]).
    steps: Vec<PathBuf>,
}

impl RepoPaths {
    fn extend(&mut self, other: RepoPaths) {
        for (to, from) in [
            (&mut self.hooks, other.hooks),
            (&mut self.configs, other.configs),
            (&mut self.pins, other.pins),
            (&mut self.steps, other.steps),
        ] {
            for p in from {
                if !to.contains(&p) {
                    to.push(p);
                }
            }
        }
    }

    fn resolved(&mut self, r: Resolved) -> PathBuf {
        self.extend(RepoPaths { pins: r.pins, steps: r.steps, ..RepoPaths::default() });
        r.real
    }
}

impl<'a> GitLookup<'a> {
    /// A lookup with the trusted `git`, within `budget`; lists the shared
    /// config once ([`SharedConfig`]).
    fn new(
        git: &'a Path,
        roots: &'a [PathBuf],
        read_only: &'a [PathBuf],
        budget: std::time::Duration,
    ) -> Result<Self, String> {
        #[cfg(test)]
        let settled = tests::SETTLED_FOR.with(std::cell::Cell::get).unwrap_or(SETTLED_SECS);
        #[cfg(not(test))]
        let settled = SETTLED_SECS;
        let mut lk = GitLookup {
            git,
            roots,
            read_only,
            budget,
            deadline: std::time::Instant::now() + budget,
            settled,
            home: std::env::var_os("HOME"),
            shared: SharedConfig::default(),
            memo: std::sync::Mutex::default(),
        };
        lk.shared = lk.shared_config()?;
        Ok(lk)
    }

    fn refuse(&self, why: &str) -> String {
        format!(
            "{why}, so the config files and hooks git reads can't all be kept read-only and sandboxed commands are \
             not run; fix that, or use sandbox = \"none\""
        )
    }

    /// The system and global config files and the command-line entries,
    /// listed once (`--no-includes`: what they include is followed file by
    /// file, whatever its condition).
    fn shared_config(&self) -> Result<SharedConfig, String> {
        let what = "which system and global config files git reads";
        let out = git_run(
            self.git,
            &words(&["config", "--no-includes", "--show-origin", "--list", "-z"]),
            Scope::Shared,
            what,
        )?;
        if out.code != Some(0) {
            return Err(self.refuse(&format!("git can't list the system and global config ({})", out.why())));
        }
        let mut shared = SharedConfig::default();
        let mut fields = out.stdout.split(|b| *b == 0);
        while let (Some(origin), Some(entry)) = (fields.next(), fields.next()) {
            if let Some(file) = origin.strip_prefix(b"file:") {
                let f = Path::new("/").join(git_path(file));
                if !shared.files.contains(&f) {
                    shared.files.push(f);
                }
                continue;
            }
            // `-c` and `GIT_CONFIG_COUNT`: no file holds them to be read later.
            let (key, value) = split_entry(entry);
            let Some(value) = value else { continue };
            match key_kind(key) {
                Key::Include => {
                    // A relative include must come from a file (git refuses it).
                    if let Some(p) = self.expand(value)?.filter(|p| p.is_absolute()) {
                        shared.includes.push((String::from_utf8_lossy(key).into_owned(), p));
                    }
                }
                Key::Hooks => shared.hooks.extend(self.expand(value)?),
                _ => {}
            }
        }
        Ok(shared)
    }

    /// A path value as git takes it: `~/`, `~user/` and `%(prefix)/`
    /// expanded by git itself (`--type=path`); `None` when git can't
    /// expand it (`~nosuchuser/x`), as git then reads no file through it
    /// (SPEC-0006 AC375).
    fn expand(&self, value: &[u8]) -> Result<Option<PathBuf>, String> {
        if !(value.starts_with(b"~") || value.starts_with(b"%(")) {
            return Ok(Some(git_path(value)));
        }
        let mut set = std::ffi::OsString::from("oxgraft.path=");
        set.push(git_path(value).as_os_str());
        let args: Vec<&std::ffi::OsStr> = [
            std::ffi::OsStr::new("-c"),
            &set,
            std::ffi::OsStr::new("config"),
            std::ffi::OsStr::new("--type=path"),
            std::ffi::OsStr::new("--get"),
            std::ffi::OsStr::new("oxgraft.path"),
        ]
        .into();
        let out = git_run(self.git, &args, Scope::Alone, &format!("what {} is", String::from_utf8_lossy(value)))?;
        let text = out.stdout.strip_suffix(b"\n").unwrap_or(&out.stdout);
        Ok((out.code == Some(0) && !text.is_empty()).then(|| git_path(text)))
    }

    /// The include and hooks entries of the config file `file` (a real
    /// path to a regular file), from this lookup's memo, the cache, or git
    /// (`git config --file <file> --list -z`, with the path given as it
    /// is, never re-encoded: SPEC-0006 AC370). git failing to read an
    /// existing file refuses the sandbox, naming it.
    fn read(&self, file: &Path) -> Result<std::sync::Arc<ConfigFacts>, String> {
        let stamp_of = |f: &Path| std::fs::metadata(f).ok().and_then(|m| file_stamp(&m));
        let slot = self
            .memo
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry(file.to_path_buf())
            .or_default()
            .clone();
        let mut slot = slot.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        for _ in 0..3 {
            let before = stamp_of(file);
            if let Some(s) = before {
                if let Some((st, facts)) = slot.as_ref()
                    && *st == s
                {
                    return Ok(facts.clone());
                }
                let cache = CONFIG_CACHE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                if cache.home == self.home
                    && let Some((st, facts)) = cache.files.get(file)
                    && *st == s
                {
                    *slot = Some((s, facts.clone()));
                    return Ok(facts.clone());
                }
            }
            let facts = std::sync::Arc::new(self.read_fresh(file)?);
            let after = stamp_of(file);
            // Changed while git read it: read it again.
            if before != after {
                continue;
            }
            if let Some(s) = after {
                *slot = Some((s, facts.clone()));
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX));
                if s.4.saturating_add(self.settled) < now {
                    let mut cache = CONFIG_CACHE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                    if cache.home != self.home || cache.files.len() >= CONFIG_CACHE_CAP {
                        *cache = ConfigCache { home: self.home.clone(), files: Default::default() };
                    }
                    cache.files.insert(file.into(), (s, facts.clone()));
                }
            }
            return Ok(facts);
        }
        Err(self.refuse(&format!("{} kept changing while it was read", file.display())))
    }

    fn read_fresh(&self, file: &Path) -> Result<ConfigFacts, String> {
        let mut args = words(&["config", "--file"]);
        args.push(file.as_os_str());
        args.extend(words(&["--list", "-z"]));
        let out = git_run(self.git, &args, Scope::Alone, &format!("what {} includes", file.display()))?;
        if out.code != Some(0) {
            return Err(self.refuse(&format!("git can't read the config file {} ({})", file.display(), out.why())));
        }
        let mut facts = ConfigFacts::default();
        for entry in out.stdout.split(|b| *b == 0).filter(|e| !e.is_empty()) {
            let (key, value) = split_entry(entry);
            // A key without a value names no file (git ignores it, or fails
            // when its condition matches): nothing to keep read-only.
            let Some(value) = value else { continue };
            match key_kind(key) {
                Key::Include => {
                    if let Some(p) = self.expand(value)? {
                        facts.includes.push((String::from_utf8_lossy(key).into_owned(), p));
                    }
                }
                Key::Hooks => facts.hooks.extend(self.expand(value)?),
                Key::Worktree => facts.worktrees.extend(self.expand(value)?),
                Key::Other => {}
            }
        }
        Ok(facts)
    }

    /// Whether `p` is inside a writable root and not inside a read-only path.
    fn writable(&self, p: &Path) -> bool {
        self.roots.iter().any(|r| p.starts_with(r)) && !self.read_only.iter().any(|r| p.starts_with(r))
    }
}

/// The repository's git directories: those of the nearest `.git` at or
/// above `repo` (a `gitdir:` file's, with its `commondir`), and that `.git`.
fn git_dirs(repo: &Path) -> (Option<PathBuf>, Vec<PathBuf>) {
    let Some(dot_git) = repo.ancestors().map(|d| d.join(".git")).find(|g| g.symlink_metadata().is_ok()) else {
        return (None, Vec::new());
    };
    let dirs = if dot_git.is_dir() { vec![dot_git.clone()] } else { pointed_gitdirs(&dot_git) };
    (Some(dot_git), dirs)
}

/// Review fixes (iterations 710 and 734-736, SPEC-0006 AC355-AC358,
/// AC370-AC375): the config files git reads for the repository that holds
/// `repo`, and the hooks directories they name, so that one inside a
/// writable root (`[include] path = ../shared.gitconfig`) is kept
/// read-only: a command that writes `core.fsmonitor` or `core.hooksPath`
/// there would have it run by the user's next git, outside the sandbox.
///
/// The files: the shared ones ([`SharedConfig`]) and the repository's own
/// `config` and `config.worktree`, each read for its include entries
/// whatever their condition (an `onbranch:` include matches once the branch
/// changes), followed recursively, relative to the including file as git
/// takes them, to [`MAX_INCLUDE_DEPTH`]. Every path is resolved as the
/// kernel does ([`resolve`]). Returned as real paths, missing ones too
/// (they get a placeholder file, AC357); a directory git would be pointed
/// at holds no config and is only pinned (AC375). `core.hooksPath` is taken
/// from every file followed (AC374), a relative value from the top of the
/// work tree. A symlink on the way that sits in a writable directory, git
/// failing to read an existing file, or a limit passed fails closed.
fn repo_paths(lk: &GitLookup<'_>, repo: &Path) -> Result<RepoPaths, String> {
    let (dot_git, dirs) = git_dirs(repo);
    let own: Vec<PathBuf> =
        dirs.iter().flat_map(|d| [d.join("config"), d.join("config.worktree")]).filter(|f| f.is_file()).collect();
    // (path, depth, what included it: the file and the key)
    type Queued = (PathBuf, usize, Option<(PathBuf, String)>);
    let mut queue: Vec<Queued> = lk.shared.files.iter().chain(&own).map(|p| (p.clone(), 0, None)).collect();
    let cli = PathBuf::from("the command line");
    queue.extend(lk.shared.includes.iter().map(|(k, p)| (p.clone(), 1, Some((cli.clone(), k.clone())))));
    queue.reverse();
    let mut out = RepoPaths::default();
    let mut hooks: Vec<PathBuf> = lk.shared.hooks.clone();
    let mut worktrees: Vec<PathBuf> = Vec::new();
    let mut seen: Vec<PathBuf> = Vec::new();
    let mut writable = 0usize;
    while let Some((path, depth, from)) = queue.pop() {
        if seen.contains(&path) {
            continue;
        }
        seen.push(path.clone());
        let named = match &from {
            Some((f, k)) => format!("{} (`{k}` in {})", path.display(), f.display()),
            None => path.display().to_string(),
        };
        if seen.len() > MAX_CONFIG_SEEN {
            return Err(lk.refuse(&format!("more than {MAX_CONFIG_SEEN} config files are read or included")));
        }
        if depth > MAX_INCLUDE_DEPTH {
            return Err(lk.refuse(&format!("{named} is included more than {MAX_INCLUDE_DEPTH} levels deep")));
        }
        if std::time::Instant::now() >= lk.deadline {
            return Err(lk.refuse("looking up config files took too long"));
        }
        // A link in a writable directory could be pointed at a writable file.
        for part in path.ancestors() {
            if !part.symlink_metadata().is_ok_and(|m| m.file_type().is_symlink()) {
                continue;
            }
            let Some(dir) = part.parent().and_then(|d| d.canonicalize().ok()) else { continue };
            if lk.writable(&dir) {
                return Err(format!(
                    "{} (on the way to the config file {named}) is a symlink, which a sandboxed command could \
                     replace so that git reads a writable file; make it a regular file or directory, or use \
                     sandbox = \"none\"",
                    part.display(),
                ));
            }
        }
        let real = out.resolved(resolve(&path));
        let meta = std::fs::metadata(&real);
        // git can't read a directory as config (it warns, or stops): it is
        // only kept from being replaced by a file (SPEC-0006 AC375).
        if meta.as_ref().is_ok_and(std::fs::Metadata::is_dir) {
            if !out.steps.contains(&real) {
                out.steps.push(real);
            }
            continue;
        }
        if !out.configs.contains(&real) {
            if lk.writable(&real) {
                writable += 1;
                if writable > MAX_CONFIG_FILES {
                    return Err(lk.refuse(&format!(
                        "more than {MAX_CONFIG_FILES} config files inside the writable directories are read or \
                         included (the last {named})"
                    )));
                }
            }
            out.configs.push(real.clone());
        }
        // Missing (git skips it) or not a regular file: nothing to follow.
        if !meta.is_ok_and(|m| m.is_file()) {
            continue;
        }
        let facts = lk.read(&real)?;
        let base = path.parent().unwrap_or(Path::new("/"));
        for (key, value) in &facts.includes {
            let next = if value.is_absolute() { value.clone() } else { base.join(value) };
            queue.push((next, depth + 1, Some((real.clone(), key.clone()))));
        }
        hooks.extend(facts.hooks.iter().cloned());
        worktrees.extend(facts.worktrees.iter().cloned());
    }
    // Where hooks run: the top of the work tree, or another `core.worktree`
    // names (taken from the git directory).
    let mut tops: Vec<PathBuf> = dot_git.as_deref().and_then(Path::parent).map(Path::to_path_buf).into_iter().collect();
    if let Some(dir) = dirs.first() {
        tops.extend(worktrees.iter().map(|w| dir.join(w)));
    }
    let mut done: Vec<PathBuf> = Vec::new();
    for value in hooks {
        let candidates: Vec<PathBuf> =
            if value.is_absolute() { vec![value] } else { tops.iter().map(|t| t.join(&value)).collect() };
        for hooks in candidates {
            if done.contains(&hooks) {
                continue;
            }
            done.push(hooks.clone());
            for part in hooks.ancestors() {
                if lk.roots.iter().any(|r| part.starts_with(r) && part != r)
                    && part.symlink_metadata().is_ok_and(|m| m.file_type().is_symlink())
                {
                    return Err(format!(
                        "{} (on the way to the hooks directory `core.hooksPath` names) is a symlink, which a \
                         sandboxed command could replace with a writable directory; make it a directory, or use \
                         sandbox = \"none\"",
                        part.display()
                    ));
                }
            }
            let real = out.resolved(resolve(&hooks));
            let husky = real.file_name().is_some_and(|n| n == "_").then(|| real.parent().map(Path::to_path_buf));
            for h in std::iter::once(real).chain(husky.flatten()) {
                if !out.hooks.contains(&h) {
                    out.hooks.push(h);
                }
            }
        }
    }
    Ok(out)
}

/// [`repo_paths`] of every repository in `repos`, in their order, asked
/// [`HOOKS_WORKERS`] repositories at a time (review fix, iteration 693,
/// SPEC-0006 AC348: no cap on how many repositories, so a folder of
/// checkouts works). The shared config files are read first, once
/// (SPEC-0006 AC374). Fails closed once the lookups pass the budget.
fn all_git_paths(lk: &GitLookup<'_>, repos: &[&Path]) -> Result<RepoPaths, String> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    for f in &lk.shared.files {
        let real = resolve(f).real;
        if real.is_file() {
            lk.read(&real)?;
        }
    }
    let next = AtomicUsize::new(0);
    // Each repository's index in `repos`, with what was found for it.
    type Found = Vec<(usize, RepoPaths)>;
    let worker = || -> Result<Found, String> {
        let mut found = Vec::new();
        loop {
            let i = next.fetch_add(1, Ordering::Relaxed);
            let Some(repo) = repos.get(i) else { return Ok(found) };
            if std::time::Instant::now() >= lk.deadline {
                return Err(format!(
                    "asking git about the hooks and config files of the workspace's {} git repositories took over \
                     {} s, so they can't all be kept read-only and sandboxed commands are not run; start oxgraft in \
                     a smaller directory, or use sandbox = \"none\"",
                    repos.len(),
                    lk.budget.as_secs()
                ));
            }
            found.push((i, repo_paths(lk, repo)?));
        }
    };
    let workers = HOOKS_WORKERS.min(repos.len()).max(1);
    let results: Vec<Result<Found, String>> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..workers).map(|_| s.spawn(worker)).collect();
        handles.into_iter().map(|h| h.join().unwrap_or_else(|_| Err("a git lookup failed".into()))).collect()
    });
    let mut found: Found = Vec::new();
    for r in results {
        found.extend(r?);
    }
    found.sort_by_key(|(i, _)| *i);
    let mut all = RepoPaths::default();
    for (_, paths) in found {
        all.extend(paths);
    }
    Ok(all)
}

/// The git paths below the workspace besides its protected names
/// (SPEC-0006 AC336, AC337, AC355, AC372, AC373), as [`workspace_git`]
/// returns them.
#[derive(Debug, Default)]
struct WorkspaceGit {
    /// Directories to keep read-only: the hooks directories
    /// `core.hooksPath` names for the workspace's repository and nested
    /// ones, and the missing directories a `..` steps out of
    /// ([`Resolved::pins`]), which get placeholder directories.
    hooks: Vec<PathBuf>,
    /// The nested repositories' git directories.
    nested: Vec<PathBuf>,
    /// The config files those repositories read or include
    /// ([`repo_paths`]), a missing one getting a placeholder file.
    configs: Vec<PathBuf>,
    /// Paths to keep from being renamed or removed, while writable:
    /// existing ones a `..` steps out of, and directories named as config
    /// files ([`Resolved::steps`]).
    steps: Vec<PathBuf>,
    /// The workspace's `.env` files the walk met ([`NestedGit::env_files`],
    /// not filtered).
    env_files: Vec<PathBuf>,
}

/// The git paths below the workspace to keep read-only or pinned
/// ([`WorkspaceGit`]). Only paths inside a writable root, not inside one of
/// `read_only` already (or one listed before), and not listed explicitly as
/// writable.
fn workspace_git(ws: &Path, roots: &[PathBuf], read_only: &[PathBuf]) -> Result<WorkspaceGit, String> {
    let mut nested = nested_git(ws, NESTED_GIT_BUDGET)?;
    let env_files = std::mem::take(&mut nested.env_files);
    let mut found = RepoPaths::default();
    if let Some(git) = trusted_git(roots) {
        let repos: Vec<&Path> = std::iter::once(ws).chain(nested.work_trees.iter().map(PathBuf::as_path)).collect();
        let lk = GitLookup::new(&git, roots, read_only, HOOKS_BUDGET)?;
        found = all_git_paths(&lk, &repos)?;
    }
    let explicit = roots.get(1..).unwrap_or_default();
    let keep = |list: Vec<PathBuf>, also: &[PathBuf]| {
        let mut kept: Vec<PathBuf> = Vec::new();
        for p in list {
            let covered = read_only.iter().chain(also).chain(&kept).any(|r| p.starts_with(r));
            if roots.iter().any(|r| p.starts_with(r)) && !explicit.contains(&p) && !covered {
                kept.push(p);
            }
        }
        kept
    };
    let hooks = keep([found.hooks, found.pins].concat(), &[]);
    let nested = keep(nested.read_only, &hooks);
    let configs = keep(found.configs, &[hooks.as_slice(), nested.as_slice()].concat());
    let covering = [read_only, hooks.as_slice(), nested.as_slice(), configs.as_slice()].concat();
    let mut steps: Vec<PathBuf> = Vec::new();
    for p in found.steps {
        let covered = covering.iter().any(|r| p.starts_with(r));
        if roots.iter().any(|r| p.starts_with(r) && &p != r) && !covered && !steps.contains(&p) {
            steps.push(p);
        }
    }
    Ok(WorkspaceGit { hooks, nested, configs, steps, env_files })
}

/// [`read_only_paths_but`] with no bare roots.
#[cfg(test)]
fn read_only_paths(roots: &[PathBuf]) -> Vec<PathBuf> {
    read_only_paths_but(roots, &[])
}

/// Symlinks on the way to a protected name under a writable root, such as
/// `CLAUDE.md -> AGENTS.md`, `.claude -> cfg/claude` or `.github -> gh` (review
/// S1 of iterations 222-245). The target is kept read-only, but the link itself
/// is an entry in a writable directory: a sandboxed command could remove it and
/// put a writable file or directory with the same name in its place, which the
/// next session would load. A link in a directory that is read-only anyway
/// (outside every writable root, or inside a protected path) is not listed, nor
/// is a protected name listed explicitly as writable (the opt-out).
fn replaceable_links(roots: &[PathBuf], read_only: &[PathBuf]) -> Vec<PathBuf> {
    let explicit = roots.get(1..).unwrap_or_default();
    let mut found: Vec<PathBuf> = Vec::new();
    for root in roots {
        for name in READ_ONLY_DIRS.iter().chain(READ_ONLY_FILES) {
            let p = root.join(name);
            if p.canonicalize().is_ok_and(|c| explicit.contains(&c)) {
                continue;
            }
            let mut chain: Vec<&Path> = p.ancestors().take_while(|a| a.starts_with(root) && a != root).collect();
            chain.reverse();
            for part in chain {
                if !part.symlink_metadata().is_ok_and(|m| m.file_type().is_symlink()) {
                    continue;
                }
                let Some(dir) = part.parent().and_then(|d| d.canonicalize().ok()) else { continue };
                let writable =
                    roots.iter().any(|r| dir.starts_with(r)) && !read_only.iter().any(|r| dir.starts_with(r));
                if writable && !found.iter().any(|f| f == part) {
                    found.push(part.to_path_buf());
                }
            }
        }
    }
    found
}

/// Directories between a writable root and a protected path below it, such as
/// `.github` for `.github/workflows` (review fix of GRAFT-0133). Renaming one of
/// these would carry the protected path away and let a command put a writable
/// directory with the same name in its place (`mv .github x && mkdir -p
/// .github/workflows`), so they must not be renamed, removed or replaced, while
/// what is inside them stays writable. Parents come before children. Directories
/// inside a protected path are already read-only, and a root is already a mount
/// point, so neither is listed. `pinned` paths (SPEC-0006 AC373: ones a `..`
/// steps out of on the way to a config file or hooks directory) are pinned
/// themselves too, with the directories above them.
fn protected_ancestors(read_only: &[PathBuf], pinned: &[PathBuf], roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = Vec::new();
    let all = read_only.iter().map(|p| (p, 1)).chain(pinned.iter().map(|p| (p, 0)));
    for (p, skip) in all {
        let Some(root) = roots.iter().filter(|r| p.starts_with(r)).max_by_key(|r| r.components().count()) else {
            continue;
        };
        for a in p.ancestors().skip(skip).take_while(|a| a.starts_with(root) && a != root) {
            let covered = read_only.iter().any(|r| a.starts_with(r)) || roots.iter().any(|r| r == a);
            if !covered && !found.iter().any(|f| f == a) {
                found.push(a.to_path_buf());
            }
        }
    }
    found.sort_by(|a, b| (a.components().count(), a).cmp(&(b.components().count(), b)));
    found
}

/// Empty stand-ins for protected paths that don't exist yet (review fix of
/// GRAFT-0133). bubblewrap can only mount over a path that exists, and inside the
/// writable workspace bind any mount point it created would land on the host
/// anyway; so Oxgraft creates an empty directory (or, for the protected file
/// names, an empty file) itself, mounts it read-only, and removes it again once
/// no sandboxed command may still use it, if it is still empty.
///
/// Other Oxgraft processes in the same workspace (review S2): removing a
/// directory that another process's sandbox has mounted detaches that mount, so
/// its running command could then create the path writable. Every guard holds a
/// shared `flock` on `.oxgraft/placeholders.lock` for as long as it lives, taken
/// before it looks at the paths; placeholders are removed only under an
/// exclusive lock taken without waiting, so only when no guard in any process
/// is alive. When one is, they are left in place (empty) for later. Not
/// removing them at all was the alternative, but it would leave empty
/// `AGENTS.md`, `CLAUDE.md`, `GEMINI.md` and `.mcp.json` files behind for good,
/// which `git add -A` commits and an empty `.mcp.json` is not valid JSON.
///
/// "For later" (review C1 of iterations 222-245): every placeholder created is
/// appended to `.oxgraft/placeholders` (read-only inside the sandbox), and
/// whichever guard, in any process, is next to find itself alone removes every
/// recorded placeholder that is still empty, not only its own. So placeholders
/// left by overlapping processes, or by a crash, don't stay for good.
#[derive(Debug, Default)]
pub struct Placeholders {
    /// The paths this guard may remove when recorded: every directory or file
    /// between a writable root and a protected path, so a tampered record can't
    /// name anything else.
    candidates: Vec<PathBuf>,
    /// `.oxgraft/placeholders`, the record of placeholders created (Unix only).
    record: Option<PathBuf>,
    /// The shared lock on `.oxgraft/placeholders.lock` (Unix only).
    #[cfg_attr(not(unix), allow(dead_code))]
    lock: Option<std::fs::File>,
    /// Descriptors bubblewrap reads (`--seccomp`, `--file`), close-on-exec for
    /// good: the shell that starts bubblewrap opens them by path (review fix
    /// M4 of iterations 282-296, [`Placeholders::launcher`]).
    #[cfg(target_os = "linux")]
    pass: Vec<std::os::fd::OwnedFd>,
}

/// The descriptor number bubblewrap gets the first passed one at.
#[cfg(target_os = "linux")]
const PASS_BASE: usize = 3;

/// The shell that opens the passed descriptors and runs bubblewrap.
#[cfg(target_os = "linux")]
const LAUNCH_SHELL: &str = "/bin/sh";

impl Placeholders {
    /// Start a command [`confined`] built, and keep this until it has ended:
    /// bubblewrap's descriptors are opened from this process's
    /// `/proc/<pid>/fd` once it runs, so they must still be open then.
    pub fn spawn(&mut self, cmd: &mut Command) -> std::io::Result<std::process::Child> {
        cmd.spawn()
    }

    /// [`Placeholders::spawn`] and wait, collecting stdout and stderr.
    pub fn output(&mut self, cmd: &mut Command) -> std::io::Result<std::process::Output> {
        cmd.stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
        self.spawn(cmd)?.wait_with_output()
    }

    /// Hand `fd` to bubblewrap; returns the number it has there. Its
    /// close-on-exec flag is never cleared (review fix M4 of iterations
    /// 282-296): clearing it, even for one spawn under a lock, let a program
    /// another thread started meanwhile (a language server, an MCP server, a
    /// hook) inherit it. Fails closed when the path the shell will open it at
    /// doesn't lead to it.
    #[cfg(target_os = "linux")]
    pub(crate) fn pass_fd(&mut self, fd: std::os::fd::OwnedFd) -> Result<String, String> {
        use std::os::fd::AsRawFd;
        use std::os::unix::fs::MetadataExt;
        if PASS_BASE + self.pass.len() > 9 {
            return Err("too many descriptors for the sandbox".into());
        }
        let path = proc_fd(fd.as_raw_fd());
        let held = fd
            .try_clone()
            .and_then(|f| std::fs::File::from(f).metadata())
            .map_err(|e| format!("the sandbox's descriptors: {e}"))?;
        let found = std::fs::metadata(&path)
            .map_err(|e| format!("the sandbox's descriptors can't be opened at {path}: {e}"))?;
        if (found.dev(), found.ino()) != (held.dev(), held.ino()) {
            return Err(format!("{path} isn't this process's descriptor, so the sandbox can't be set up"));
        }
        self.pass.push(fd);
        Ok((PASS_BASE + self.pass.len() - 1).to_string())
    }

    /// The command that runs `bwrap`: on Linux a trusted `/bin/sh` that opens
    /// the passed descriptors at their numbers, read-only, from this process's
    /// `/proc/<pid>/fd`, and `exec`s bubblewrap with them (review fix M4 of
    /// iterations 282-296). std can only hand a child its stdio, and
    /// `pre_exec` needs `unsafe`, so this is the way to give exactly one child
    /// a descriptor; each open is also a fresh file offset, so nothing else
    /// reading the same descriptor can shift what bubblewrap reads.
    #[cfg_attr(not(target_os = "linux"), allow(unused_variables))]
    fn launcher(&self, bwrap: &Path, roots: &[PathBuf]) -> Result<Command, String> {
        #[cfg(target_os = "linux")]
        {
            use std::os::fd::AsRawFd;
            let sh = trusted_bwrap(Path::new(LAUNCH_SHELL), roots).map_err(|e| {
                format!(
                    "{LAUNCH_SHELL}, which starts bubblewrap with the sandbox's seccomp filter, is not used: {e}; \
                     use sandbox = \"none\""
                )
            })?;
            let opens: String = self
                .pass
                .iter()
                .enumerate()
                .map(|(i, fd)| format!(" {}<{}", PASS_BASE + i, proc_fd(fd.as_raw_fd())))
                .collect();
            let mut c = Command::new(sh);
            c.arg("-c").arg(format!("exec \"$0\" \"$@\"{opens}")).arg(bwrap);
            Ok(c)
        }
        #[cfg(not(target_os = "linux"))]
        Ok(Command::new(bwrap))
    }
}

/// Where another process opens this one's descriptor `fd`.
#[cfg(target_os = "linux")]
fn proc_fd(fd: i32) -> String {
    format!("/proc/{}/fd/{fd}", std::process::id())
}

/// A classic-BPF seccomp program for bubblewrap's `--seccomp` (review fix S2 of
/// iterations 265-281, GRAFT-0133). `--unshare-net` leaves path sockets
/// reachable and a read-only mount doesn't stop `connect()`, so without it a
/// sandboxed command could talk to the D-Bus session bus (and have systemd run
/// anything outside the sandbox), docker.sock, or an ssh or gpg agent. It
/// refuses, with `EAFNOSUPPORT`, `socket(AF_UNIX, …)` and `socketpair(AF_UNIX, …)`
/// other than stream and seqpacket pairs (connected for good, so they can't be
/// pointed at a path; libuv and asyncio need them). Review fix 5 (iteration
/// 683, SPEC-0006 AC333): `socket` is an allowlist, `AF_INET`, `AF_INET6`
/// and `AF_NETLINK` (interface lookups, `getaddrinfo`); every other family is
/// refused the same way, `AF_VSOCK` above all, which network namespaces don't
/// isolate (in a VM it reaches the hypervisor host), and `socketpair` of any
/// family but `AF_UNIX` too. `io_uring_setup` gets
/// `ENOSYS`, since io_uring opens and connects sockets without these system
/// calls; calls of another ABI (x32, i386) get `ENOSYS` too. Everything else is
/// allowed. `None` where the system-call numbers aren't known: then the
/// sandbox is refused (fail closed).
///
/// This also refuses sockets a command makes for itself (review C4 of
/// iterations 282-296: Python's `forkserver`, a test server on a socket file
/// in the private `/tmp`). seccomp can't see the path a socket connects to,
/// and hiding the host's socket directories with mounts can't be complete:
/// sockets also live in `$HOME` (ssh `ControlMaster`, `~/.gnupg`), the
/// workspace and `/var/lib`, all visible through the read-only `/`, and with
/// network the abstract namespace is the host's. So the filter stays, and the
/// prompt note and the bash result's hint say that all unix sockets are refused.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn seccomp_program(arch: &str) -> Option<Vec<u8>> {
    // (audit arch, socket, socketpair, x32 bit)
    let (audit, socket, socketpair, x32) = match arch {
        "x86_64" => (0xc000_003e_u32, 41, 53, true),
        "aarch64" => (0xc000_00b7, 198, 199, false),
        "riscv64" => (0xc000_00f3, 198, 199, false),
        _ => return None,
    };
    const IO_URING_SETUP: u32 = 425;
    const AF_UNIX: u32 = 1;
    const AF_INET: u32 = 2;
    const AF_INET6: u32 = 10;
    const AF_NETLINK: u32 = 16;
    const SOCK_STREAM: u32 = 1;
    const SOCK_SEQPACKET: u32 = 5;
    const ALLOW: u32 = 0x7fff_0000;
    // "Address family not supported", not "Permission denied" (review fix C4
    // of iterations 282-296), which reads as a file permission problem.
    const EAFNOSUPPORT: u32 = 0x0005_0000 | 97;
    const ENOSYS: u32 = 0x0005_0000 | 38;
    // Offsets in `struct seccomp_data`: nr, arch, then the u64 args from 16.
    let low = if cfg!(target_endian = "big") { 4 } else { 0 };
    let (arg0, arg1) = (16 + low, 24 + low);
    #[derive(Clone, Copy)]
    enum I {
        Ld(u32),
        And(u32),
        /// Jump to the label if equal (`true`) or if `>=` (`false`), else fall through.
        If(bool, u32, &'static str),
        /// Jump to the label unless equal.
        Unless(u32, &'static str),
        Ret(u32),
        Label(&'static str),
    }
    use I::*;
    let mut prog = vec![Ld(4), Unless(audit, "enosys"), Ld(0)];
    if x32 {
        prog.push(If(false, 0x4000_0000, "enosys"));
    }
    prog.extend([
        If(true, socket, "socket"),
        If(true, socketpair, "pair"),
        If(true, IO_URING_SETUP, "enosys"),
        Ret(ALLOW),
        Label("socket"),
        Ld(arg0),
        If(true, AF_INET, "allow"),
        If(true, AF_INET6, "allow"),
        If(true, AF_NETLINK, "allow"),
        Ret(EAFNOSUPPORT),
        Label("pair"),
        Ld(arg0),
        Unless(AF_UNIX, "refuse"),
        Ld(arg1),
        And(0xf),
        If(true, SOCK_STREAM, "allow"),
        If(true, SOCK_SEQPACKET, "allow"),
        Label("refuse"),
        Ret(EAFNOSUPPORT),
        Label("enosys"),
        Ret(ENOSYS),
        Label("allow"),
        Ret(ALLOW),
    ]);
    let mut at = std::collections::HashMap::new();
    let mut n = 0usize;
    for i in &prog {
        match i {
            Label(l) => {
                at.insert(*l, n);
            }
            _ => n += 1,
        }
    }
    let mut out = Vec::with_capacity(n * 8);
    let mut pc = 0usize;
    let mut emit = |code: u16, jt: usize, jf: usize, k: u32| {
        out.extend_from_slice(&code.to_ne_bytes());
        out.push(u8::try_from(jt).unwrap_or(u8::MAX));
        out.push(u8::try_from(jf).unwrap_or(u8::MAX));
        out.extend_from_slice(&k.to_ne_bytes());
    };
    for i in prog {
        let off = |l: &str| at[l] - (pc + 1);
        match i {
            Label(_) => continue,
            Ld(k) => emit(0x20, 0, 0, k),
            And(k) => emit(0x54, 0, 0, k),
            If(true, k, l) => emit(0x15, off(l), 0, k),
            If(false, k, l) => emit(0x35, off(l), 0, k),
            Unless(k, l) => emit(0x15, 0, off(l), k),
            Ret(k) => emit(0x06, 0, 0, k),
        }
        pc += 1;
    }
    Some(out)
}

/// The seccomp program in a memory file, for `--seccomp` (Linux).
#[cfg(target_os = "linux")]
fn seccomp_fd() -> Result<std::os::fd::OwnedFd, String> {
    use std::io::{Seek, Write};
    let prog = seccomp_program(std::env::consts::ARCH).ok_or_else(|| {
        format!(
            "the sandbox's unix-socket filter isn't available on {}, so a sandboxed command could reach the \
             host's local services; use sandbox = \"none\" there",
            std::env::consts::ARCH
        )
    })?;
    let fd = rustix::fs::memfd_create("oxgraft-seccomp", rustix::fs::MemfdFlags::CLOEXEC)
        .map_err(|e| format!("cannot create the sandbox's seccomp filter: {e}"))?;
    let mut file = std::fs::File::from(fd);
    file.write_all(&prog)
        .and_then(|_| file.rewind())
        .map_err(|e| format!("cannot write the sandbox's seccomp filter: {e}"))?;
    Ok(file.into())
}

/// How long to wait for another process that is removing its placeholders.
const PLACEHOLDER_LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// The record of created placeholders, next to the lock (review C1).
const PLACEHOLDER_RECORD: &str = "placeholders";

/// Open `.oxgraft/placeholders.lock` in the workspace and take a shared lock on
/// it, waiting up to `wait` while another process holds it exclusively (S2).
/// Inside the bubblewrap sandbox the file is replaced by `/dev/null`, so a
/// sandboxed command can't hold the lock to stall Oxgraft, even as root
/// (review M1); the file is also write-only (mode 0200) in the read-only
/// `.oxgraft`, which alone stops a command that isn't root.
#[cfg(unix)]
fn placeholder_lock(ws: &Path, wait: std::time::Duration) -> Result<Option<std::fs::File>, String> {
    use rustix::fs::{FlockOperation, flock};
    use std::os::unix::fs::OpenOptionsExt;
    let dir = ws.join(".oxgraft");
    // A planted `.oxgraft`, lock or record symlink would point these writes
    // outside the workspace: refuse, so the sandbox fails closed (SPEC-0004 AC53).
    let link = |p: &Path| std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink());
    let path = dir.join("placeholders.lock");
    for p in [&dir, &path, &dir.join(PLACEHOLDER_RECORD)] {
        if link(p) {
            return Err(format!("{} is a symbolic link; protected paths can't be kept read-only", p.display()));
        }
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    // Keep Oxgraft's own files out of git, as sessions do (never through a dangling link).
    let ignore = dir.join(".gitignore");
    if std::fs::symlink_metadata(&ignore).is_err() {
        let _ = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&ignore)
            .and_then(|mut f| std::io::Write::write_all(&mut f, b"*\n"));
    }
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o200)
        .open(&path)
        .map_err(|e| format!("cannot open {}: {e}", path.display()))?;
    let start = std::time::Instant::now();
    loop {
        match flock(&file, FlockOperation::NonBlockingLockShared) {
            Ok(()) => return Ok(Some(file)),
            Err(e) if e == rustix::io::Errno::WOULDBLOCK && start.elapsed() < wait => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            Err(e) => {
                return Err(format!(
                    "cannot lock {} (another process holds it): {e}; protected paths can't be kept read-only",
                    path.display()
                ));
            }
        }
    }
}

#[cfg(not(unix))]
fn placeholder_lock(_ws: &Path, _wait: std::time::Duration) -> Result<Option<std::fs::File>, String> {
    // bubblewrap is Linux only: placeholders are never mounted here.
    Ok(None)
}

/// A path's device and inode, without following a symlink (review fix 277):
/// what a placeholder is recorded with, so only the file Oxgraft created is
/// ever removed, not one put in its place.
#[cfg(unix)]
fn identity(p: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    std::fs::symlink_metadata(p).ok().map(|m| (m.dev(), m.ino()))
}

#[cfg(not(unix))]
fn identity(_p: &Path) -> Option<(u64, u64)> {
    None
}

/// One entry of the record: a placeholder and the device and inode it was
/// created with.
type Recorded = (PathBuf, (u64, u64));

/// Append a placeholder to the record as `DEV INO PATH` in one `write`
/// (O_APPEND, so lines from several processes don't mix). A path with a
/// newline can't be recorded.
#[cfg(unix)]
fn record_placeholder(record: &Path, (p, (dev, ino)): (&Path, (u64, u64))) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::OpenOptionsExt;
    let bytes = p.as_os_str().as_bytes();
    if bytes.contains(&b'\n') {
        return Err(std::io::Error::other("the path contains a newline"));
    }
    let line = [format!("{dev} {ino} ").as_bytes(), bytes, b"\n"].concat();
    std::fs::OpenOptions::new().append(true).create(true).mode(0o600).open(record)?.write_all(&line)
}

#[cfg(not(unix))]
fn record_placeholder(_record: &Path, _entry: (&Path, (u64, u64))) -> std::io::Result<()> {
    Ok(())
}

/// The recorded placeholders, in the order they were created. A line that
/// isn't `DEV INO PATH` (an older record without identities, or a damaged one)
/// is dropped: what it names can't be shown to be Oxgraft's, so it is never
/// removed (review fix 277).
#[cfg(unix)]
fn recorded_placeholders(record: &Path) -> Vec<Recorded> {
    use std::os::unix::ffi::OsStrExt;
    let bytes = std::fs::read(record).unwrap_or_default();
    bytes
        .split(|b| *b == b'\n')
        .filter_map(|l| {
            let mut parts = l.splitn(3, |b| *b == b' ');
            let mut number = || std::str::from_utf8(parts.next()?).ok()?.parse::<u64>().ok();
            let (dev, ino) = (number()?, number()?);
            let path = parts.next().filter(|p| !p.is_empty())?;
            Some((PathBuf::from(std::ffi::OsStr::from_bytes(path)), (dev, ino)))
        })
        .collect()
}

#[cfg(not(unix))]
fn recorded_placeholders(_record: &Path) -> Vec<Recorded> {
    Vec::new()
}

impl Placeholders {
    /// Make every path in `read_only` exist, creating empty placeholders for the
    /// missing ones. Paths under a writable root that doesn't exist are skipped
    /// (nothing is mounted there, so they stay read-only). Fails closed when a
    /// path can't be protected. A missing path among `files` (a config file
    /// git would include, SPEC-0006 AC357), or one with a protected file
    /// name, gets an empty file; any other an empty directory.
    fn ensure(read_only: &[PathBuf], files: &[PathBuf], roots: &[PathBuf]) -> Result<Placeholders, String> {
        Self::ensure_waiting(read_only, files, roots, PLACEHOLDER_LOCK_WAIT)
    }

    fn ensure_waiting(
        read_only: &[PathBuf],
        files: &[PathBuf],
        roots: &[PathBuf],
        wait: std::time::Duration,
    ) -> Result<Placeholders, String> {
        // Before looking at any path: a process removing placeholders holds the
        // lock exclusively, so what is seen below stays until this guard drops.
        let lock = match roots.first() {
            Some(ws) => placeholder_lock(ws, wait)?,
            None => None,
        };
        let record = match (&lock, roots.first()) {
            (Some(_), Some(ws)) => Some(ws.join(".oxgraft").join(PLACEHOLDER_RECORD)),
            _ => None,
        };
        // Dropped on an early return: removes what was made so far, when alone.
        let mut guard = Placeholders {
            candidates: Vec::new(),
            record,
            lock,
            #[cfg(target_os = "linux")]
            pass: Vec::new(),
        };
        for p in read_only {
            // The innermost root: a nested one that doesn't exist yet must not be created.
            let Some(root) = roots.iter().filter(|r| p.starts_with(r)).max_by_key(|r| r.components().count()) else {
                continue;
            };
            if !root.is_dir() {
                continue;
            }
            // Every component below the root, so `.github/workflows` gets a `.github` too.
            let mut chain: Vec<&Path> = p.ancestors().take_while(|a| a.starts_with(root) && a != root).collect();
            chain.reverse();
            for (i, part) in chain.iter().enumerate() {
                let last = i + 1 == chain.len();
                if !guard.candidates.iter().any(|c| c == part) {
                    guard.candidates.push(part.to_path_buf());
                }
                let file = last
                    && (files.contains(p) || p.file_name().is_some_and(|n| READ_ONLY_FILES.iter().any(|f| n == *f)));
                if std::fs::symlink_metadata(part).is_err() {
                    let made = if file {
                        std::fs::OpenOptions::new().write(true).create_new(true).open(part).map(drop)
                    } else {
                        std::fs::create_dir(part)
                    };
                    match made {
                        Ok(()) => {
                            if let Some(record) = &guard.record
                                && let Err(e) = identity(part)
                                    .ok_or_else(|| std::io::Error::other("it can't be inspected"))
                                    .and_then(|id| record_placeholder(record, (part, id)))
                            {
                                let _ = if file { std::fs::remove_file(part) } else { std::fs::remove_dir(part) };
                                return Err(format!("cannot record a placeholder in {}: {e}", record.display()));
                            }
                            continue;
                        }
                        // Another process made it just now: check it as an existing path.
                        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                        Err(e) => {
                            return Err(format!("cannot create a read-only placeholder at {}: {e}", part.display()));
                        }
                    }
                }
                let Ok(meta) = std::fs::metadata(part) else {
                    return Err(format!("{} is a dangling symlink, so it can't be kept read-only", part.display()));
                };
                if !last && !meta.is_dir() {
                    return Err(format!(
                        "{} is not a directory, so {} can't be kept read-only",
                        part.display(),
                        p.display()
                    ));
                }
            }
        }
        Ok(guard)
    }

    /// Whether no guard in any process still holds the lock: trade this guard's
    /// shared lock for an exclusive one, without waiting (S2).
    fn sole_user(&self) -> bool {
        #[cfg(unix)]
        if let Some(file) = &self.lock {
            use rustix::fs::{FlockOperation, flock};
            // Released first, so the exclusive lock conflicts only with others.
            let _ = flock(file, FlockOperation::Unlock);
            return flock(file, FlockOperation::NonBlockingLockExclusive).is_ok();
        }
        true
    }
}

impl Drop for Placeholders {
    fn drop(&mut self) {
        let Some(record) = &self.record else { return };
        // Another guard, here or in another process, may have a placeholder
        // mounted: leave them all for the next guard that is alone. The lock is
        // held until the guard is gone.
        if !self.sole_user() {
            return;
        }
        let recorded = recorded_placeholders(record);
        if recorded.is_empty() {
            return;
        }
        let mut kept: Vec<&Recorded> = Vec::new();
        // Children before parents: `.github/workflows`, then `.github`.
        for entry @ (p, id) in recorded.iter().rev() {
            // Recorded under other writable roots: left for a guard that has them.
            if !self.candidates.contains(p) {
                kept.push(entry);
                continue;
            }
            // Only the file or directory Oxgraft created (review fix 277): one
            // put in its place since, or named by a tampered or committed record,
            // is not a placeholder, and its entry is dropped.
            if identity(p) != Some(*id) {
                continue;
            }
            // Only while still an empty placeholder: anything put there since stays,
            // and is no longer a placeholder.
            match std::fs::symlink_metadata(p) {
                Ok(m) if m.is_dir() => {
                    let _ = std::fs::remove_dir(p);
                }
                Ok(m) if m.is_file() && m.len() == 0 => {
                    let _ = std::fs::remove_file(p);
                }
                _ => {}
            }
        }
        kept.reverse();
        let _ = std::fs::remove_file(record);
        for (p, id) in kept {
            let _ = record_placeholder(record, (p, *id));
        }
    }
}

/// The capabilities a sandboxed command started by root keeps (review fix,
/// iteration 692, SPEC-0006 AC345): only the file-permission ones, so root
/// can still write a checkout owned by another user (`docker run -v
/// $PWD:/src`, dev containers) and `cp -a` or `tar x` can keep owners.
/// Read-only binds stay read-only whatever the capabilities (mount flags),
/// and `CAP_SYS_ADMIN`, which a remount needs, is never kept.
const ROOT_CAPS: &[&str] = &["CAP_CHOWN", "CAP_DAC_OVERRIDE", "CAP_FOWNER"];

/// `CapEff` of a sandboxed command started by root: the bits of
/// [`ROOT_CAPS`] (`CAP_CHOWN` 0, `CAP_DAC_OVERRIDE` 1, `CAP_FOWNER` 3).
/// [`CHECK_COMMAND`] spells it `0xb`.
#[cfg(all(test, target_os = "linux"))]
const ROOT_CAP_MASK: u64 = 0b1011;

/// Whether Oxgraft runs as (effective) root, where bubblewrap makes no user
/// namespace and would keep every capability.
fn running_as_root() -> bool {
    #[cfg(unix)]
    return rustix::process::geteuid().is_root();
    #[cfg(not(unix))]
    false
}

/// The capability options for bubblewrap (review fix 1, iteration 680,
/// SPEC-0006 AC330; amended by AC345): every capability dropped, so a
/// command started by real root can't `mount -o remount,rw /` and write
/// anywhere; for root, [`ROOT_CAPS`] added back. Any other user keeps none.
fn cap_args(root: bool) -> Vec<String> {
    let mut a: Vec<String> = ["--cap-drop", "ALL"].map(String::from).into();
    if root {
        for cap in ROOT_CAPS {
            a.extend(["--cap-add".to_string(), (*cap).to_string()]);
        }
    }
    a
}

/// bubblewrap arguments (everything after the program name). `ancestors` are the
/// directories above a nested protected path ([`protected_ancestors`]); `hidden`
/// are the paths the command must not read: its files are replaced by
/// `/dev/null` inside the sandbox (the placeholder lock, and with
/// GRAFT-0212 credential files and workspace `.env` files), its directories
/// by an empty read-only tmpfs (credential stores, SPEC-0006 AC360).
fn bwrap_args(
    ws: &Path,
    writable: &[String],
    read_only: &[PathBuf],
    ancestors: &[PathBuf],
    hidden: &Masks,
    network: bool,
    command: &str,
) -> Result<Vec<String>, String> {
    let s = |p: &Path| text(p).map(str::to_string);
    // A private PID namespace: /proc shows only sandboxed processes, so a command
    // can't read the harness's environment through /proc/<pid>/environ.
    let mut a: Vec<String> =
        ["--ro-bind", "/", "/", "--dev", "/dev", "--unshare-pid", "--proc", "/proc", "--tmpfs", "/tmp"]
            .map(String::from)
            .into();
    a.extend(["--bind".into(), s(ws)?, s(ws)?]);
    for w in writable {
        a.extend(["--bind-try".into(), w.clone(), w.clone()]);
    }
    // Each directory above a nested protected path is bound onto itself, still
    // writable: a mount point can't be renamed, removed or renamed over (EBUSY),
    // so `.github` can't be swapped out from under `.github/workflows`, while
    // files inside it stay writable. Parents first, before the read-only mounts;
    // not `-try`, so one that vanished fails the command (review fix of GRAFT-0133).
    for p in ancestors {
        a.extend(["--bind".into(), s(p)?, s(p)?]);
    }
    // After the writable binds, so these mounts win (GRAFT-0133). Not `-try`:
    // missing paths get a placeholder first (`Placeholders`), and one that
    // vanished since makes bwrap fail rather than leave the path creatable.
    for p in read_only {
        a.extend(["--ro-bind".into(), s(p)?, s(p)?]);
    }
    // Last: an empty directory over each hidden one (GRAFT-0212), remounted
    // read-only so nothing written there looks like the real store. Not
    // `-try`: a store that vanished since makes bwrap fail (fail closed).
    for p in &hidden.dirs {
        a.extend(["--tmpfs".into(), s(p)?, "--remount-ro".into(), s(p)?]);
    }
    // The command sees `/dev/null` there, not the real file, so it can't take
    // Oxgraft's lock even as root (review M1 of iterations 222-245) or read a
    // hidden credential file (GRAFT-0212). Mount points: they can't be
    // removed, renamed or linked to (EBUSY, EXDEV) either.
    for p in &hidden.files {
        a.extend(["--ro-bind".into(), "/dev/null".into(), s(p)?]);
    }
    if !network {
        a.push("--unshare-net".into());
    }
    // Capabilities ([`cap_args`], SPEC-0006 AC330, AC345). Its own session
    // (review fix 2, iteration 681, SPEC-0006 AC332): no controlling
    // terminal, so it can't push keystrokes into the user's terminal
    // (TIOCSTI) or write escape sequences to `/dev/tty`.
    a.extend(cap_args(running_as_root()));
    a.extend(["--new-session", "--die-with-parent", "--chdir"].map(String::from));
    a.push(s(ws)?);
    a.extend(["--", "sh", "-c"].map(String::from));
    a.push(command.into());
    Ok(a)
}

/// The Seatbelt profile: writes allowed in the workspace, `writable` and the temp
/// dirs, then denied again under the read-only paths (later rules win), whether
/// or not they exist yet. `literals`, the directories above a nested protected
/// path and the symlinks on the way to a protected name ([`replaceable_links`]),
/// get a `literal` deny: that entry can't be renamed, removed or created (so
/// neither `mv .github x` nor `mv x .github` with a planted `workflows` inside
/// works, a missing `.github` can't be made, and `rm CLAUDE.md` of a link fails),
/// while paths inside an existing directory stay writable (review fixes of
/// GRAFT-0133).
///
/// Unconfirmed gaps, for want of a Mac (SPEC-0006 AC339, ADR 0020): the
/// command keeps the terminal (`/dev/tty` is writable and there is no
/// `--new-session` counterpart), and `(allow default)` leaves Mach services
/// such as launchd and Apple Events reachable.
///
/// `hidden` ([`seatbelt_masks`], GRAFT-0212) goes after the writes allowed
/// and before the read-only paths' denies, so the `.env` templates' write
/// allowance there can't reopen a protected path (SPEC-0006 AC378).
fn seatbelt_profile(
    ws: &Path,
    writable: &[String],
    read_only: &[PathBuf],
    literals: &[PathBuf],
    network: bool,
    hidden: &str,
) -> Result<String, String> {
    let quote = |p: &str| p.replace('\\', "\\\\").replace('"', "\\\"");
    let mut allow = format!("(subpath \"{}\")", quote(text(ws)?));
    for w in writable {
        allow.push_str(&format!(" (subpath \"{}\")", quote(w)));
    }
    for t in SEATBELT_TEMP_DIRS {
        allow.push_str(&format!(" (subpath \"{t}\")"));
    }
    let mut profile = format!(
        "(version 1)(allow default)(deny file-write*)\
         (allow file-write* {allow} \
         (literal \"/dev/null\") (literal \"/dev/tty\") (literal \"/dev/stdout\") (literal \"/dev/stderr\"))"
    );
    profile.push_str(hidden);
    if !read_only.is_empty() {
        profile.push_str("(deny file-write*");
        for p in read_only {
            profile.push_str(&format!(" (subpath \"{}\")", quote(text(p)?)));
        }
        for p in literals {
            profile.push_str(&format!(" (literal \"{}\")", quote(text(p)?)));
        }
        profile.push(')');
    }
    // No `(local unix)` allowance (review fix S2 of iterations 265-281): it let
    // a command reach the host's unix sockets (ssh agent, docker) and look names
    // up through mDNSResponder, i.e. leak data over DNS. The proxy, when there
    // is one, is a loopback TCP port (`sandbox_net::seatbelt_route`).
    if !network {
        profile.push_str("(deny network*)");
    }
    Ok(profile)
}

/// The Seatbelt profile for a confined command. Seatbelt's path rules also
/// deny creating paths that don't exist yet, so no placeholders are needed.
/// The links on the way to protected names are denied as entries; one that
/// leads to an extra writable root (`.claude -> <scratchpad>`) would leave
/// what it protects writable through that root, so that root is denied too
/// (review fix M3, iteration 518, SPEC-0006 AC259: fail closed, the
/// scratchpad or grant then takes no writes; bubblewrap refuses such a link
/// outright).
#[allow(clippy::too_many_arguments)]
fn seatbelt_confined_profile(
    ws: &Path,
    writable: &[String],
    roots: &[PathBuf],
    read_only: &[PathBuf],
    ancestors: Vec<PathBuf>,
    links: Vec<PathBuf>,
    network: bool,
    hidden: &str,
) -> Result<String, String> {
    let extra = roots.get(1..).unwrap_or_default();
    let mut denied = read_only.to_vec();
    for target in links.iter().filter_map(|l| l.canonicalize().ok()) {
        if extra.contains(&target) && !denied.contains(&target) {
            denied.push(target);
        }
    }
    let literals: Vec<PathBuf> = ancestors.into_iter().chain(links).collect();
    seatbelt_profile(ws, writable, &denied, &literals, network, hidden)
}

/// Build a command that runs `command` with writes limited to the workspace (plus
/// `writable`) and, unless `network`, no network access. Keep the returned
/// [`Placeholders`] alive until the command and everything it started has ended.
pub fn confined(
    command: &str,
    workspace: &Path,
    writable: &[String],
    network: bool,
) -> Result<(Command, Placeholders), String> {
    confined_net(command, workspace, writable, network, None).map(|(c, held, _)| (c, held))
}

/// [`confined`], with `proxy` (GRAFT-0174) as the command's only network when
/// `network` is false: see `sandbox_net`. The command gets its own
/// [`crate::sandbox_net::Session`], which collects the hosts the proxy refused
/// it (review fix C6 of iterations 265-281).
pub(crate) fn confined_net(
    command: &str,
    workspace: &Path,
    writable: &[String],
    network: bool,
    proxy: Option<(&std::sync::Arc<crate::sandbox_net::Proxy>, Option<&crate::sandbox_net::Forwarder>)>,
) -> Result<(Command, Placeholders, Option<crate::sandbox_net::Session>), String> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let pad = scratchpad();
    let moved: Vec<(&str, std::ffi::OsString)> =
        MOVED_CREDENTIAL_STORES.iter().filter_map(|(v, _)| std::env::var_os(v).map(|value| (*v, value))).collect();
    let extras = Extras {
        scratch: pad.as_deref(),
        home: home.as_deref(),
        hide_credentials: HIDE_CREDENTIALS.load(std::sync::atomic::Ordering::SeqCst),
        moved_stores: &moved,
    };
    confined_with(command, workspace, writable, network, proxy, extras)
}

/// What [`confined_with`] takes from the session rather than the command.
#[derive(Debug, Default, Clone, Copy)]
struct Extras<'a> {
    /// The session's scratchpad (GRAFT-0205), if any.
    scratch: Option<&'a Path>,
    /// The user's home directory (`HOME`).
    home: Option<&'a Path>,
    /// Hide credential stores and workspace `.env` files (GRAFT-0212).
    hide_credentials: bool,
    /// The [`MOVED_CREDENTIAL_STORES`] variables that are set, with their
    /// values (SPEC-0006 AC380).
    moved_stores: &'a [(&'a str, std::ffi::OsString)],
}

/// The session's scratchpad (GRAFT-0205), as the binary learns it when core
/// plans one (review fix C1, iteration 509): one per process, like the
/// approval rails' extra roots.
static SCRATCHPAD: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

/// Tell the sandbox the session's scratchpad (`None`: there is none). A
/// writable path equal to it gets no protected names (see [`confined_with`]).
pub fn set_scratchpad(dir: Option<&Path>) {
    let dir = dir.map(|d| d.canonicalize().unwrap_or_else(|_| d.to_path_buf()));
    *SCRATCHPAD.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = dir;
}

fn scratchpad() -> Option<PathBuf> {
    SCRATCHPAD.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
}

/// [`confined_net`] with the session's `extras`.
fn confined_with(
    command: &str,
    workspace: &Path,
    writable: &[String],
    network: bool,
    proxy: Option<(&std::sync::Arc<crate::sandbox_net::Proxy>, Option<&crate::sandbox_net::Forwarder>)>,
    extras: Extras<'_>,
) -> Result<(Command, Placeholders, Option<crate::sandbox_net::Session>), String> {
    let scratch = extras.scratch;
    if network && proxy.is_some() {
        return Err("a proxied sandbox has no other network".into());
    }
    let ws = workspace.canonicalize().map_err(|e| format!("workspace: {e}"))?;
    // Review fix C1 (iteration 499, SPEC-0006 AC244): bubblewrap binds what a
    // link points to, so an extra writable path that is a link right before
    // the command starts (a scratchpad swapped for one) is refused, never
    // followed. Fail closed.
    if let Some(w) = writable.iter().find(|w| Path::new(w).symlink_metadata().is_ok_and(|m| m.file_type().is_symlink()))
    {
        return Err(format!(
            "{w} is a symbolic link; the sandbox would make what it points to writable, so the command is not run"
        ));
    }
    let roots = writable_roots(&ws, writable);
    refuse_home(&roots, extras.home)?;
    // Review fixes C1, C2 and M1 (iteration 509, SPEC-0006 AC251-AC253):
    // nothing in the session's scratchpad is protected. The harness never
    // loads or runs a file there, so a `.git`, `AGENTS.md` or `.oxgraft` a
    // command makes there stays writable on later calls, and a link there
    // (`AGENTS.md -> …`) doesn't stop every sandboxed command. Every other
    // root (the workspace, a sandbox expansion) keeps its protected names
    // read-only, missing ones included (placeholders, Seatbelt's deny), so
    // the result never depends on whether a name exists yet. A link as the
    // scratchpad itself is still refused above.
    let pads: Vec<PathBuf> = scratch
        .map(|d| d.canonicalize().unwrap_or_else(|_| d.to_path_buf()))
        .into_iter()
        .filter(|d| roots[1..].contains(d))
        .collect();
    // Review fix M2 (iteration 517, SPEC-0006 AC258): only the scratchpad's
    // own names go unprotected; what the workspace's or an expansion's names
    // resolve to inside it (a `.git` file's `gitdir:`) stays read-only, with
    // the directories leading to it, as before 509.
    let guarded: Vec<PathBuf> = roots.iter().filter(|r| !pads.contains(r)).cloned().collect();
    let mut read_only = read_only_paths_but(&roots, &pads);
    // Review fix 3 (iteration 682, SPEC-0006 AC336, AC337): the hooks
    // directories `core.hooksPath` names and nested repositories, with the
    // directories leading to them, the nested work trees included: they
    // can't be renamed away, so a command can't move a repository aside
    // and put a writable copy of its `.git` in its place (review fix,
    // iteration 694, SPEC-0006 AC349).
    // Review fix (iteration 710, SPEC-0006 AC355-AC358): and the config
    // files those repositories read or include from a writable root, a
    // missing one as an empty file.
    // Review fix (iterations 734-735, SPEC-0006 AC372, AC373): with the
    // missing directories a `..` in those paths steps out of (read-only
    // placeholders) and the existing ones (pinned, writable).
    let WorkspaceGit { hooks, nested, configs, steps, env_files } = workspace_git(&ws, &roots, &read_only)?;
    // GRAFT-0212 (trial, SPEC-0006 AC360-AC364): what the command can't read.
    let masks = if extras.hide_credentials {
        credential_masks(&roots, &os_writable_paths(), extras.home, &env_files, extras.moved_stores)?
    } else {
        Masks::default()
    };
    read_only.extend(hooks);
    read_only.extend(nested);
    read_only.extend(configs.iter().cloned());
    let ancestors = protected_ancestors(&read_only, &steps, &roots);
    let links = replaceable_links(&guarded, &read_only);
    // Review fix (iteration 734, SPEC-0006 AC371): every path the sandbox
    // names goes into bubblewrap's arguments or the Seatbelt profile as
    // text; one that isn't UTF-8 can't be named exactly, so it would
    // protect another path (or none).
    for p in std::iter::once(&ws)
        .chain(&roots)
        .chain(&read_only)
        .chain(&ancestors)
        .chain(&links)
        .chain(&masks.dirs)
        .chain(&masks.files)
        .chain(&masks.aliases)
    {
        text(p)?;
    }
    if cfg!(target_os = "linux") {
        // Never a bwrap the sandboxed command (or the user) could swap out (GRAFT-0134).
        let bwrap = pick_bwrap(bwrap_candidates(), &roots)?;
        // Probe once: user namespaces can be disabled (e.g. some CI kernels / AppArmor).
        // With the options every sandbox needs (SPEC-0006 AC331): a
        // bubblewrap too old for `--cap-drop` or `--new-session` is refused.
        let probe = Command::new(&bwrap)
            .args(probe_args(running_as_root()))
            .output()
            .map_err(|e| format!("bwrap failed to start: {e}"))?;
        if !probe.status.success() {
            return Err(probe_failure(&String::from_utf8_lossy(&probe.stderr)));
        }
        // bubblewrap can't mount onto a symlink (it follows it), and the directory
        // holding the link (usually the workspace) must stay writable: fail closed.
        if !links.is_empty() {
            let names: Vec<String> = links.iter().map(|l| l.display().to_string()).collect();
            return Err(format!(
                "{} {} a symlink, and bubblewrap can't keep a symlink itself read-only: a sandboxed command \
                 could replace it with a writable file that later sessions load; make it a regular file or \
                 directory (a CLAUDE.md can just say `@AGENTS.md`), or use sandbox = \"none\"",
                names.join(", "),
                if names.len() == 1 { "is" } else { "are" }
            ));
        }
        #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
        let mut placeholders = Placeholders::ensure(&read_only, &configs, &roots)?;
        // Paths under a writable root that doesn't exist aren't mounted at all.
        let exists = |p: &PathBuf| p.symlink_metadata().is_ok();
        let read_only: Vec<PathBuf> = read_only.into_iter().filter(exists).collect();
        let ancestors: Vec<PathBuf> = ancestors.into_iter().filter(exists).collect();
        let lock = ws.join(".oxgraft").join("placeholders.lock");
        let mut hidden = masks;
        if lock.is_file() {
            hidden.files.insert(0, lock);
        }
        #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
        let mut args = bwrap_args(&ws, writable, &read_only, &ancestors, &hidden, network, command)?;
        #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
        let mut session = None;
        #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
        let mut stdin: Option<std::process::Stdio> = None;
        #[cfg(target_os = "linux")]
        {
            // No unix sockets of the host (review fix S2): the filter applies to
            // the forwarder and the command alike.
            let n = placeholders.pass_fd(seccomp_fd()?)?;
            args.splice(0..0, ["--seccomp".to_string(), n]);
            if let Some(p) = proxy {
                let route = crate::sandbox_net::bwrap_route(args, p.0, p.1, &bwrap)?;
                args = route.args;
                if let Some(fd) = route.pass {
                    let n = placeholders.pass_fd(fd)?;
                    for a in &mut args {
                        if a == crate::sandbox_net::PASS_FD {
                            *a = n.clone();
                        }
                    }
                }
                stdin = Some(route.control);
                session = Some(route.session);
            }
        }
        #[cfg(not(target_os = "linux"))]
        let _ = proxy;
        let mut c = placeholders.launcher(&bwrap, &roots)?;
        c.args(args);
        if let Some(s) = stdin {
            c.stdin(s);
        }
        return Ok((c, placeholders, session));
    }
    if cfg!(target_os = "macos") {
        let exec = Path::new("/usr/bin/sandbox-exec");
        if !exec.exists() {
            return Err("sandbox-exec is not available".into());
        }
        let hidden = if extras.hide_credentials { seatbelt_masks(&roots, &masks)? } else { String::new() };
        let mut profile =
            seatbelt_confined_profile(&ws, writable, &roots, &read_only, ancestors, links, network, &hidden)?;
        let mut c = Command::new(exec);
        let mut session = None;
        if let Some(p) = proxy {
            let (s, rule) = crate::sandbox_net::seatbelt_route(p.0, &mut c)?;
            profile.push_str(&rule);
            session = Some(s);
        }
        c.args(["-p", &profile, "sh", "-c", command]);
        return Ok((c, Placeholders::default(), session));
    }
    Err("no OS sandbox is supported on this platform (Linux: bubblewrap, macOS: Seatbelt)".into())
}

/// What [`check`] runs in the sandbox: no terminal, and no capability but
/// the file-permission ones root keeps (`CapEff` within `0xb`, [`ROOT_CAPS`]),
/// so no `CAP_SYS_ADMIN`, `CAP_SYS_PTRACE`, `CAP_NET_ADMIN` or any other
/// (SPEC-0006 AC346).
const CHECK_COMMAND: &str = if cfg!(target_os = "linux") {
    "( : < /dev/tty ) 2>/dev/null && { echo 'sandboxed commands can reach the terminal' >&2; exit 1; }; \
     while read -r k v; do [ \"$k\" = CapEff: ] && { [ $((0x$v & ~0xb)) = 0 ] && exit 0; break; }; \
     done < /proc/self/status; \
     echo 'sandboxed commands keep capabilities beyond file permissions (such as CAP_SYS_ADMIN)' >&2; exit 1"
} else {
    "true"
};

/// The probe run before every sandbox: the options a sandbox can't do
/// without (the capability options as the command gets them), around `true`.
fn probe_args(root: bool) -> Vec<String> {
    let mut a: Vec<String> = ["--ro-bind", "/", "/", "--dev", "/dev"].map(String::from).into();
    a.extend(cap_args(root));
    a.extend(["--new-session", "--die-with-parent", "true"].map(String::from));
    a
}

/// Why the probe failed, from bubblewrap's message (SPEC-0006 AC331).
fn probe_failure(stderr: &str) -> String {
    let stderr = stderr.trim();
    if stderr.contains("Unknown option") || stderr.contains("unrecognized option") {
        return format!(
            "this bubblewrap is too old: the sandbox needs `--cap-drop` and `--new-session` (bubblewrap 0.3 or \
             later), so commands are not run ({stderr}); install a newer bubblewrap or use sandbox = \"none\""
        );
    }
    format!("bwrap cannot create a sandbox here: {stderr}")
}

/// Check that the OS sandbox can actually run a command here; returns the sandbox
/// program it uses (shown by `doctor`).
/// On Linux it also checks, inside the sandbox, that the command has no
/// capabilities beyond root's file-permission ones and no controlling
/// terminal (SPEC-0006 AC332, AC346).
pub fn check(workspace: &Path) -> Result<String, String> {
    let (mut c, mut held) = confined(CHECK_COMMAND, workspace, &[], false)?;
    // On Linux bubblewrap is started by a shell (`Placeholders::launcher`).
    let program = if cfg!(target_os = "linux") { c.get_args().nth(2) } else { Some(c.get_program()) };
    let program = program.unwrap_or_default().to_string_lossy().to_string();
    let out = held.output(c.current_dir(workspace).stdin(std::process::Stdio::null())).map_err(|e| e.to_string())?;
    if out.status.success() { Ok(program) } else { Err(String::from_utf8_lossy(&out.stderr).trim().to_string()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    thread_local! {
        /// Directories the nested-repository walk read on this thread.
        pub(super) static DIR_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
        /// How old a directory must be to be remembered, for walks on this thread.
        pub(super) static SETTLED_FOR: std::cell::Cell<Option<i64>> = const { std::cell::Cell::new(None) };
    }

    fn temp_ws(tag: &str) -> PathBuf {
        let ws = std::env::temp_dir().join(format!("oxgraft-sbx-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(&ws).unwrap();
        ws.canonicalize().unwrap()
    }

    // SPEC-0006 AC297: a `.git` or `commondir` that is a named pipe is not
    // read (it would block); a regular pointer file still is.
    #[cfg(unix)]
    #[test]
    fn fifo_dot_git_never_blocks() {
        let ws = temp_ws("fifo-git");
        let fifo = |p: &Path| assert!(std::process::Command::new("mkfifo").arg(p).status().unwrap().success());
        fifo(&ws.join(".git"));
        assert!(pointed_gitdirs(&ws.join(".git")).is_empty());
        std::fs::remove_file(ws.join(".git")).unwrap();
        std::fs::create_dir_all(ws.join("gd")).unwrap();
        std::fs::write(ws.join(".git"), "gitdir: gd\n").unwrap();
        fifo(&ws.join("gd/commondir"));
        assert_eq!(pointed_gitdirs(&ws.join(".git")), [ws.join("gd")]);
        let _ = std::fs::remove_dir_all(&ws);
    }

    fn pos(args: &[String], window: &[&str]) -> usize {
        args.windows(window.len())
            .position(|w| w.iter().zip(window).all(|(a, b)| a == b))
            .unwrap_or_else(|| panic!("{window:?} not in {args:?}"))
    }

    // GRAFT-0133, SPEC-0006 AC10: `.git` and agent config are re-mounted read-only after the
    // writable workspace bind, canonicalized.
    #[test]
    fn bwrap_keeps_git_and_agent_config_read_only() {
        let ws = temp_ws("ro-args");
        for d in [".git/hooks", ".claude", ".agents", ".oxgraft", "src"] {
            std::fs::create_dir_all(ws.join(d)).unwrap();
        }
        let ro = read_only_paths(&writable_roots(&ws, &[]));
        for d in [".git", ".claude", ".agents", ".oxgraft", "AGENTS.md", ".github/workflows"] {
            assert!(ro.contains(&ws.join(d)), "{d} must be read-only: {ro:?}");
        }
        assert!(!ro.iter().any(|p| p.ends_with("src")));
        let args = bwrap_args(&ws, &[], &ro, &[], &Masks::default(), false, "true").unwrap();
        let w = ws.to_string_lossy().to_string();
        let git = ws.join(".git").to_string_lossy().to_string();
        let bind = pos(&args, &["--bind", &w, &w]);
        let ro_git = pos(&args, &["--ro-bind", &git, &git]);
        assert!(bind < ro_git, "read-only mounts must come after the writable bind: {args:?}");
        assert!(ro_git < pos(&args, &["--"]));
        let _ = std::fs::remove_dir_all(&ws);
    }

    // GRAFT-0133 review fix: protected paths that don't exist get empty read-only
    // placeholders (bwrap can only mount over an existing path), mounted without
    // `-try`, and removed again when the guard drops. Not run under bwrap here.
    // Unix only: bubblewrap is Linux only, so placeholders are never recorded
    // or cleaned up on Windows.
    #[cfg(unix)]
    #[test]
    fn missing_protected_paths_get_placeholders_that_are_removed_after() {
        let ws = temp_ws("ro-missing");
        let roots = writable_roots(&ws, &[]);
        let ro = read_only_paths(&roots);
        let held = Placeholders::ensure(&ro, &[], &roots).unwrap();
        for d in [".git", ".claude", ".agents", ".oxgraft", ".codex", ".gemini", ".aws", ".github/workflows"] {
            assert!(ws.join(d).is_dir(), "{d}");
        }
        for f in READ_ONLY_FILES {
            let m = std::fs::metadata(ws.join(f)).unwrap();
            assert!(m.is_file() && m.len() == 0, "{f}");
        }
        let args = bwrap_args(&ws, &[], &ro, &[], &Masks::default(), false, "true").unwrap();
        assert!(!args.iter().any(|a| a == "--ro-bind-try"), "{args:?}");
        for name in [".claude", "AGENTS.md", ".github/workflows", ".git"] {
            let p = ws.join(name).to_string_lossy().to_string();
            assert!(pos(&args, &["--ro-bind", &p, &p]) > pos(&args, &["--bind"]), "{name}");
        }
        // A second sandboxed command shares the placeholders: they outlive the first.
        let second = Placeholders::ensure(&ro, &[], &roots).unwrap();
        // Something written from outside the sandbox (Oxgraft's own output dir) is kept.
        std::fs::create_dir_all(ws.join(".oxgraft/outputs")).unwrap();
        drop(held);
        assert!(ws.join(".claude").is_dir() && ws.join("AGENTS.md").is_file());
        drop(second);
        let left: Vec<_> = std::fs::read_dir(&ws).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(left, [std::ffi::OsString::from(".oxgraft")], "only non-empty paths stay");
        // A user's own empty file is never removed.
        std::fs::write(ws.join("CLAUDE.md"), "").unwrap();
        drop(Placeholders::ensure(&ro, &[], &roots).unwrap());
        assert!(ws.join("CLAUDE.md").is_file());
        let _ = std::fs::remove_dir_all(&ws);
    }

    // GRAFT-0133 review fix: what can't be protected fails closed; a writable
    // root that doesn't exist gets nothing (it isn't mounted, so stays read-only).
    #[cfg(unix)]
    #[test]
    fn unprotectable_paths_fail_closed() {
        let ws = temp_ws("ro-unprotectable");
        std::os::unix::fs::symlink(ws.join("nowhere"), ws.join(".claude")).unwrap();
        let roots = writable_roots(&ws, &[]);
        let err = Placeholders::ensure(&read_only_paths(&roots), &[], &roots).unwrap_err();
        assert!(err.contains("dangling symlink"), "{err}");
        assert!(!ws.join(".git").exists(), "what was made before the failure is removed");
        std::fs::remove_file(ws.join(".claude")).unwrap();
        std::fs::write(ws.join(".github"), "a file").unwrap();
        let err = Placeholders::ensure(&read_only_paths(&roots), &[], &roots).unwrap_err();
        assert!(err.contains("not a directory"), "{err}");
        std::fs::remove_file(ws.join(".github")).unwrap();

        let missing = ws.join("not-there").to_string_lossy().to_string();
        let roots = writable_roots(&ws, &[missing]);
        let held = Placeholders::ensure(&read_only_paths(&roots), &[], &roots).unwrap();
        assert!(!ws.join("not-there").exists());
        drop(held);
        let left: Vec<_> = std::fs::read_dir(&ws).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(left, [std::ffi::OsString::from(".oxgraft")], "only the lock directory stays");
        let _ = std::fs::remove_dir_all(&ws);
    }

    // Review S2, SPEC-0006 AC31: a placeholder another Oxgraft process may have
    // mounted is never removed. A second open file description of the lock file
    // stands in for the other process (flock locks belong to it, not to a pid).
    #[cfg(unix)]
    #[test]
    fn placeholders_stay_while_another_process_uses_them() {
        use rustix::fs::{FlockOperation, flock};
        let ws = temp_ws("ro-xproc");
        let roots = writable_roots(&ws, &[]);
        let ro = read_only_paths(&roots);
        let mine = Placeholders::ensure(&ro, &[], &roots).unwrap();
        let lock_path = ws.join(".oxgraft/placeholders.lock");
        let mode = std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&lock_path).unwrap().permissions());
        assert_eq!(mode & 0o777, 0o200, "write-only, so a sandboxed command can't open it");
        assert!(std::fs::read_to_string(ws.join(".oxgraft/.gitignore")).unwrap().contains('*'));
        // The other process: ensure() sees `.claude` exists and mounts it.
        let other = std::fs::OpenOptions::new().write(true).open(&lock_path).unwrap();
        flock(&other, FlockOperation::LockShared).unwrap();
        drop(mine);
        for p in [".claude", "AGENTS.md", ".github/workflows", ".git"] {
            assert!(ws.join(p).exists(), "{p} was removed while another process may use it");
        }
        // The other process removing its placeholders (exclusive lock): ensure()
        // waits, then fails closed rather than look at paths being removed.
        flock(&other, FlockOperation::LockExclusive).unwrap();
        let wait = std::time::Duration::from_millis(100);
        let err = Placeholders::ensure_waiting(&ro, &[], &roots, wait).unwrap_err();
        assert!(err.contains("another process holds it"), "{err}");
        drop(other);
        // With nobody else holding the lock, a guard that made a placeholder removes it.
        std::fs::remove_dir(ws.join(".claude")).unwrap();
        drop(Placeholders::ensure(&ro, &[], &roots).unwrap());
        assert!(!ws.join(".claude").exists());
        let _ = std::fs::remove_dir_all(&ws);
    }

    // Review C1 of iterations 222-245, SPEC-0006 AC45: placeholders made by one
    // process and left because another was running are removed by whichever guard
    // is next alone, in any process; a user's own empty file never is.
    #[cfg(unix)]
    #[test]
    fn placeholders_left_by_an_overlap_are_removed_later() {
        use rustix::fs::{FlockOperation, flock};
        let ws = temp_ws("ro-overlap");
        let roots = writable_roots(&ws, &[]);
        let ro = read_only_paths(&roots);
        let a = Placeholders::ensure(&ro, &[], &roots).unwrap();
        // Process B: its guard is alive while A ends, and B made no placeholder.
        let other = std::fs::OpenOptions::new().write(true).open(ws.join(".oxgraft/placeholders.lock")).unwrap();
        flock(&other, FlockOperation::LockShared).unwrap();
        drop(a);
        assert!(ws.join("AGENTS.md").is_file() && ws.join(".github/workflows").is_dir());
        // B's guard ends. Unlocked explicitly, as a guard's drop does: closing the
        // descriptor alone doesn't release the lock while a child that another
        // test is spawning right now still has a copy of it (until its `exec`),
        // and the next guard would then not find itself alone.
        flock(&other, FlockOperation::Unlock).unwrap();
        drop(other);
        // A user's own empty file next to them stays, even if the record names it.
        std::fs::write(ws.join("notes.md"), "").unwrap();
        let notes = ws.join("notes.md");
        record_placeholder(&ws.join(".oxgraft/placeholders"), (&notes, identity(&notes).unwrap())).unwrap();
        drop(Placeholders::ensure(&ro, &[], &roots).unwrap());
        let mut left: Vec<_> = std::fs::read_dir(&ws).unwrap().flatten().map(|e| e.file_name()).collect();
        left.sort();
        assert_eq!(left, [std::ffi::OsString::from(".oxgraft"), "notes.md".into()]);
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0006 AC71 (review fix 277): a recorded path is removed only if it is
    // still the file or directory Oxgraft created (same device and inode). A
    // user's own empty protected-name file or directory, named by a tampered or
    // committed record (with another identity, or in the older format without
    // one), stays, and its entry is dropped.
    #[cfg(unix)]
    #[test]
    fn recorded_paths_are_removed_only_if_oxgraft_made_them() {
        let ws = temp_ws("ro-identity");
        let roots = writable_roots(&ws, &[]);
        let ro = read_only_paths(&roots);
        std::fs::write(ws.join("GEMINI.md"), "").unwrap();
        std::fs::create_dir(ws.join(".claude")).unwrap();
        std::fs::write(ws.join("AGENTS.md"), "").unwrap();
        std::fs::create_dir_all(ws.join(".oxgraft")).unwrap();
        let record = ws.join(".oxgraft/placeholders");
        let (dev, ino) = identity(&ws.join("GEMINI.md")).unwrap();
        // An inode `.claude` surely doesn't have (filesystems such as APFS hand
        // out inodes in sequence, so `ino + 1` may be `.claude` itself).
        let (_, claude_ino) = identity(&ws.join(".claude")).unwrap();
        let lines = format!(
            "{}\n{dev} {} {}\n{dev} {ino} {}\n",
            ws.join("GEMINI.md").display(),
            claude_ino ^ (1 << 40),
            ws.join(".claude").display(),
            ws.join("AGENTS.md").display()
        );
        std::fs::write(&record, lines).unwrap();
        let guard = Placeholders::ensure(&ro, &[], &roots).unwrap();
        assert!(ws.join("CLAUDE.md").is_file(), "a real placeholder is made");
        drop(guard);
        assert!(ws.join("GEMINI.md").is_file(), "an entry without identity removes nothing");
        assert!(ws.join(".claude").is_dir(), "an entry with another inode removes nothing");
        assert!(ws.join("AGENTS.md").is_file(), "another file's identity doesn't match");
        assert!(!ws.join("CLAUDE.md").exists(), "Oxgraft's own placeholder is removed");
        assert!(recorded_placeholders(&record).is_empty(), "the foreign entries are dropped");
        let _ = std::fs::remove_dir_all(&ws);
    }

    // Review M1 of iterations 222-245, SPEC-0006 AC46: inside the sandbox the
    // placeholder lock is not the real file, so a command (even as root, where the
    // 0200 mode doesn't stop it) can't hold Oxgraft's lock. Real bwrap where it works.
    #[cfg(target_os = "linux")]
    #[test]
    fn sandboxed_commands_cannot_reach_the_placeholder_lock_when_available() {
        use std::os::unix::fs::MetadataExt;
        let ws = temp_ws("ro-lock-hidden");
        let cmd = "stat -L -c '%d:%i' .oxgraft/placeholders.lock; \
                   flock -n -x .oxgraft/placeholders.lock -c 'echo GOT-EXCLUSIVE' 2>/dev/null; echo done";
        let (mut c, mut held) = match confined(cmd, &ws, &[], false) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("skipping: {e}");
                return;
            }
        };
        let out = held.output(c.current_dir(&ws)).unwrap();
        let real = std::fs::metadata(ws.join(".oxgraft/placeholders.lock")).unwrap();
        drop(held);
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(stdout.contains("done"), "{out:?}");
        let seen = stdout.lines().next().unwrap_or_default();
        assert_ne!(seen, format!("{}:{}", real.dev(), real.ino()), "the real lock file is reachable: {out:?}");
        let _ = std::fs::remove_dir_all(&ws);
    }

    // GRAFT-0133: a symlinked protected dir is protected at its real location.
    #[cfg(unix)]
    #[test]
    fn protected_symlinks_are_canonicalized() {
        let ws = temp_ws("ro-link");
        std::fs::create_dir_all(ws.join("real-claude")).unwrap();
        std::os::unix::fs::symlink(ws.join("real-claude"), ws.join(".claude")).unwrap();
        let ro = read_only_paths(&writable_roots(&ws, &[]));
        assert!(ro.contains(&ws.join("real-claude")), "{ro:?}");
        let _ = std::fs::remove_dir_all(&ws);
    }

    // GRAFT-0133: for a git worktree, the real gitdir named by the `.git` pointer
    // file (and the repository's common dir) stay read-only when writable.
    #[test]
    fn worktree_gitdir_is_followed() {
        let base = temp_ws("ro-worktree");
        let repo = base.join("repo");
        let gitdir = repo.join(".git/worktrees/wt");
        std::fs::create_dir_all(&gitdir).unwrap();
        std::fs::write(gitdir.join("commondir"), "../..\n").unwrap();
        let ws = base.join("wt");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::write(ws.join(".git"), "gitdir: ../repo/.git/worktrees/wt\n").unwrap();

        // The repository is writable too: its gitdir must be protected.
        let roots = writable_roots(&ws, &[repo.to_string_lossy().to_string()]);
        let ro = read_only_paths(&roots);
        assert!(ro.contains(&ws.join(".git")), "the pointer file itself: {ro:?}");
        assert!(ro.contains(&gitdir), "{ro:?}");
        assert!(ro.contains(&repo.join(".git")), "{ro:?}");

        // Outside every writable root it is already read-only: nothing to add.
        let ro = read_only_paths(&writable_roots(&ws, &[]));
        assert!(!ro.contains(&gitdir), "{ro:?}");
        let _ = std::fs::remove_dir_all(&base);
    }

    // Review fix C1 (iteration 499), SPEC-0006 AC244: an extra writable path
    // that is a link (a scratchpad swapped for one) is refused, not followed.
    #[cfg(unix)]
    #[test]
    fn a_writable_path_that_is_a_link_is_refused() {
        let base = temp_ws("leaf-link");
        std::fs::create_dir_all(base.join("ws")).unwrap();
        std::fs::create_dir_all(base.join("secret")).unwrap();
        std::os::unix::fs::symlink(base.join("secret"), base.join("pad")).unwrap();
        let pad = base.join("pad").to_string_lossy().to_string();
        let Err(why) = confined("true", &base.join("ws"), std::slice::from_ref(&pad), false) else {
            panic!("a link must be refused")
        };
        assert!(why.contains("is a symbolic link"), "{why}");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// The session extras with the real `HOME` and `scratch`, hiding nothing.
    fn test_extras(scratch: Option<&Path>) -> Extras<'_> {
        static HOME: std::sync::LazyLock<Option<PathBuf>> =
            std::sync::LazyLock::new(|| std::env::var_os("HOME").map(PathBuf::from));
        Extras { scratch, home: HOME.as_deref(), hide_credentials: false, moved_stores: &[] }
    }

    /// Run `cmd` confined to `ws` plus `extra`, with `scratch` as the
    /// session's scratchpad; `None` when no OS sandbox works here.
    fn run_with(cmd: &str, ws: &Path, extra: &Path, scratch: Option<&Path>) -> Option<String> {
        let p = extra.to_string_lossy().to_string();
        let (mut c, mut held, _) =
            match confined_with(cmd, ws, std::slice::from_ref(&p), false, None, test_extras(scratch)) {
                Ok(c) => c,
                Err(e) if !e.contains("symlink") => {
                    eprintln!("skipping: {e}");
                    return None;
                }
                Err(e) => panic!("{e}"),
            };
        let out = held.output(c.current_dir(ws)).unwrap();
        drop(held);
        Some(format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
    }

    // Review fixes C3 (iteration 501) and C1 (iteration 509), SPEC-0006
    // AC245, AC251: nothing in the scratchpad is protected, on the first call
    // or any later one: no placeholders, and what a command made there
    // (`.git`, `.oxgraft`, `AGENTS.md`) stays writable. The workspace keeps
    // its placeholders.
    #[test]
    fn the_scratchpad_has_no_protected_names_across_calls() {
        let base = temp_ws("pad-clean");
        let (ws, pad) = (base.join("ws"), base.join("pad"));
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::create_dir_all(pad.join("sub")).unwrap();
        std::fs::write(pad.join("a.py"), "1").unwrap();
        let p = pad.to_string_lossy().to_string();
        let first = format!(
            "ls -A '{p}' | tr '\\n' ' '; echo; touch '{p}/AGENTS.md' && echo TOUCHED; rm -rf '{p}'/* && echo EMPTIED; \
             mkdir -p '{p}/.claude' '{p}/.git/hooks' '{p}/.oxgraft' '{p}/.github/workflows' && touch '{p}/AGENTS.md' \
             && echo MADE; test -e .claude && echo WS-PROTECTED"
        );
        let Some(text) = run_with(&first, &ws, &pad, Some(&pad)) else { return };
        assert!(text.lines().next().is_some_and(|l| l.trim() == "a.py sub"), "{text}");
        for word in ["TOUCHED", "EMPTIED", "MADE"] {
            assert!(text.contains(word), "{word} missing: {text}");
        }
        assert!(text.contains("WS-PROTECTED") || cfg!(not(target_os = "linux")), "{text}");
        assert!(pad.join(".claude").is_dir() && !pad.join("a.py").exists());
        assert!(!ws.join(".claude").exists(), "the workspace's placeholder is removed after");
        // A later call: what the first made is still the command's own.
        let second = format!(
            "touch '{p}/.git/index.lock' && rm -rf '{p}/.oxgraft' && echo x >> '{p}/AGENTS.md' && \
             touch '{p}/.github/workflows/ci.yml' && rm -rf '{p}/.claude' && echo SECOND"
        );
        let text = run_with(&second, &ws, &pad, Some(&pad)).unwrap();
        assert!(text.contains("SECOND"), "{text}");
        assert!(!pad.join(".oxgraft").exists() && pad.join(".git/index.lock").exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    // Review fix C2 (iteration 509), SPEC-0006 AC252: a link inside the
    // scratchpad, even one named like agent config, doesn't stop the next
    // sandboxed command; the scratchpad itself being a link still does
    // (AC244, `a_writable_path_that_is_a_link_is_refused`).
    #[cfg(unix)]
    #[test]
    fn a_link_inside_the_scratchpad_is_no_refusal() {
        let base = temp_ws("pad-link");
        let (ws, pad) = (base.join("ws"), base.join("pad"));
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::create_dir_all(&pad).unwrap();
        std::fs::write(base.join("notes.md"), "x").unwrap();
        std::os::unix::fs::symlink(base.join("notes.md"), pad.join("AGENTS.md")).unwrap();
        std::os::unix::fs::symlink(&base, pad.join(".claude")).unwrap();
        let Some(text) = run_with("echo RAN", &ws, &pad, Some(&pad)) else { return };
        assert!(text.contains("RAN"), "{text}");
        // As a sandbox expansion the same links are refused under bubblewrap
        // (fail closed); Seatbelt denies them by path instead.
        let p = pad.to_string_lossy().to_string();
        let ran = confined_with("true", &ws, std::slice::from_ref(&p), false, None, test_extras(None)).map(drop);
        assert!(ran.is_err_and(|e| e.contains("symlink")) || cfg!(not(target_os = "linux")));
        let _ = std::fs::remove_dir_all(&base);
    }

    // Review fix M2 (iteration 517), SPEC-0006 AC258: a workspace `.git`
    // file whose `gitdir:` lies in the scratchpad keeps that gitdir (and the
    // directories leading to it) read-only; the rest of the pad stays the
    // command's own.
    #[test]
    fn a_gitdir_in_the_scratchpad_named_by_the_workspace_stays_read_only() {
        let base = temp_ws("pad-gitdir");
        let (ws, pad) = (base.join("ws"), base.join("pad"));
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::create_dir_all(pad.join("a/gd")).unwrap();
        std::fs::write(pad.join("a/gd/HEAD"), "ref: refs/heads/main\n").unwrap();
        let pad = pad.canonicalize().unwrap();
        std::fs::write(ws.join(".git"), format!("gitdir: {}\n", pad.join("a/gd").display())).unwrap();
        let roots = writable_roots(&ws, &[pad.to_string_lossy().to_string()]);
        let ro = read_only_paths_but(&roots, std::slice::from_ref(&pad));
        assert!(ro.contains(&pad.join("a/gd")), "{ro:?}");
        assert!(!ro.iter().any(|p| p.starts_with(&pad) && p != &pad.join("a/gd")), "{ro:?}");
        let anc = protected_ancestors(&ro, &[], &roots);
        assert!(
            anc.contains(&pad.join("a")) && !anc.iter().any(|a| a.starts_with(&pad) && a != &pad.join("a")),
            "{anc:?}"
        );
        let p = pad.to_string_lossy().to_string();
        let cmd = format!(
            "echo x > '{p}/a/gd/HEAD' 2>/dev/null && echo GDWROTE; mv '{p}/a' '{p}/b' 2>/dev/null && echo MOVED; \
             mkdir -p '{p}/.git' && touch '{p}/AGENTS.md' '{p}/a/other' && echo PADWROTE"
        );
        let Some(text) = run_with(&cmd, &ws, &pad, Some(&pad)) else { return };
        assert!(!text.contains("GDWROTE") && !text.contains("MOVED"), "{text}");
        assert!(text.contains("PADWROTE"), "{text}");
        assert_eq!(std::fs::read_to_string(pad.join("a/gd/HEAD")).unwrap(), "ref: refs/heads/main\n");
        let _ = std::fs::remove_dir_all(&base);
    }

    // Review fix M5 (iteration 533), SPEC-0006 AC275: a workspace `.git`
    // file whose `gitdir:` (or its `commondir`) is the scratchpad itself
    // keeps it read-only, though the scratchpad is listed as writable.
    #[test]
    fn a_gitdir_that_is_the_scratchpad_itself_stays_read_only() {
        let base = temp_ws("pad-is-gitdir");
        let (ws, pad) = (base.join("ws"), base.join("pad"));
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::create_dir_all(pad.join("wt")).unwrap();
        std::fs::write(pad.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        let pad = pad.canonicalize().unwrap();
        let roots = writable_roots(&ws, &[pad.to_string_lossy().to_string()]);
        // `gitdir:` naming the scratchpad.
        std::fs::write(ws.join(".git"), format!("gitdir: {}\n", pad.display())).unwrap();
        let ro = read_only_paths_but(&roots, std::slice::from_ref(&pad));
        assert!(ro.contains(&pad), "{ro:?}");
        // A gitdir in it whose `commondir` is the scratchpad.
        std::fs::write(pad.join("wt/commondir"), "..\n").unwrap();
        std::fs::write(ws.join(".git"), format!("gitdir: {}\n", pad.join("wt").display())).unwrap();
        let ro = read_only_paths_but(&roots, std::slice::from_ref(&pad));
        assert!(ro.contains(&pad) && ro.contains(&pad.join("wt")), "{ro:?}");
        // Without the `.git` file the scratchpad is the command's own.
        std::fs::remove_file(ws.join(".git")).unwrap();
        let ro = read_only_paths_but(&roots, std::slice::from_ref(&pad));
        assert!(!ro.iter().any(|p| p.starts_with(&pad)), "{ro:?}");
        std::fs::write(ws.join(".git"), format!("gitdir: {}\n", pad.display())).unwrap();
        let p = pad.to_string_lossy().to_string();
        let cmd = format!("echo x > '{p}/HEAD' 2>/dev/null && echo PADWROTE; echo done");
        let Some(text) = run_with(&cmd, &ws, &pad, Some(&pad)) else { return };
        assert!(!text.contains("PADWROTE") && text.contains("done"), "{text}");
        assert_eq!(std::fs::read_to_string(pad.join("HEAD")).unwrap(), "ref: refs/heads/main\n");
        let _ = std::fs::remove_dir_all(&base);
    }

    // Review fix M3 (iteration 518), SPEC-0006 AC259: under Seatbelt a
    // protected name that is a link to the scratchpad (or another extra
    // writable root) denies writes to that root, not only to the link.
    #[cfg(unix)]
    #[test]
    fn seatbelt_denies_a_writable_root_a_protected_link_leads_to() {
        let base = temp_ws("sb-link-pad");
        let (ws, pad) = (base.join("ws"), base.join("pad"));
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::create_dir_all(pad.join("x")).unwrap();
        std::os::unix::fs::symlink(&pad, ws.join(".claude")).unwrap();
        let (ws, pad) = (ws.canonicalize().unwrap(), pad.canonicalize().unwrap());
        let writable = [pad.to_string_lossy().to_string()];
        let roots = writable_roots(&ws, &writable);
        let pads = [pad.clone()];
        let guarded = [ws.clone()];
        let ro = read_only_paths_but(&roots, &pads);
        assert!(!ro.contains(&pad), "{ro:?}");
        let links = replaceable_links(&guarded, &ro);
        assert_eq!(links, vec![ws.join(".claude")]);
        let anc = protected_ancestors(&ro, &[], &roots);
        let profile = seatbelt_confined_profile(&ws, &writable, &roots, &ro, anc, links, false, "").unwrap();
        let subpath = format!("(subpath \"{}\")", pad.display());
        let deny = profile.find("(deny file-write* (subpath").unwrap();
        assert!(profile[deny..].contains(&subpath), "{profile}");
        assert!(profile[deny..].contains(&format!("(literal \"{}\")", ws.join(".claude").display())), "{profile}");
        // Without the link the scratchpad stays writable.
        std::fs::remove_file(ws.join(".claude")).unwrap();
        let ro = read_only_paths_but(&roots, &pads);
        let links = replaceable_links(&guarded, &ro);
        let anc = protected_ancestors(&ro, &[], &roots);
        let profile = seatbelt_confined_profile(&ws, &writable, &roots, &ro, anc, links, false, "").unwrap();
        let deny = profile.find("(deny file-write* (subpath").unwrap();
        assert!(!profile[deny..].contains(&subpath), "{profile}");
        let _ = std::fs::remove_dir_all(&base);
    }

    // Review fix M1 (iteration 509), SPEC-0006 AC253: a sandbox expansion
    // (any extra writable path but the scratchpad) keeps its top-level
    // protected names read-only, missing ones included, as before 501.
    #[test]
    fn an_expansion_keeps_its_protected_names_missing_or_not() {
        let base = temp_ws("exp-protect");
        let (ws, grant) = (base.join("ws"), base.join("grant"));
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::create_dir_all(grant.join("sub")).unwrap();
        let roots = writable_roots(&ws, &[grant.to_string_lossy().to_string()]);
        let ro = read_only_paths(&roots);
        assert!(ro.contains(&grant.join(".git")) && ro.contains(&grant.join("AGENTS.md")), "{ro:?}");
        let g = grant.to_string_lossy().to_string();
        let cmd = format!(
            "mkdir -p '{g}/.git/hooks' 2>/dev/null || echo NO-GIT; touch '{g}/AGENTS.md' 2>/dev/null || echo \
             NO-AGENTS; mkdir -p '{g}/.oxgraft' 2>/dev/null; touch '{g}/.oxgraft/config.toml' 2>/dev/null || echo \
             NO-CONFIG; touch '{g}/sub/a' && echo WROTE"
        );
        // The session's scratchpad is somewhere else: this path is protected.
        let Some(text) = run_with(&cmd, &ws, &grant, Some(&base.join("elsewhere"))) else { return };
        for word in ["NO-GIT", "NO-AGENTS", "NO-CONFIG", "WROTE"] {
            assert!(text.contains(word), "{word} missing: {text}");
        }
        assert!(!grant.join(".git").exists() && !grant.join("AGENTS.md").exists(), "placeholders are removed after");
        let _ = std::fs::remove_dir_all(&base);
    }

    // GRAFT-0133: listing a protected path explicitly as writable is the opt-out.
    #[test]
    fn explicitly_writable_path_is_not_reprotected() {
        let ws = temp_ws("ro-optout");
        std::fs::create_dir_all(ws.join(".git")).unwrap();
        let git = ws.join(".git").to_string_lossy().to_string();
        let ro = read_only_paths(&writable_roots(&ws, &[git]));
        assert!(!ro.contains(&ws.join(".git")), "{ro:?}");
        assert!(ro.contains(&ws.join(".claude")));
        let _ = std::fs::remove_dir_all(&ws);
    }

    // GRAFT-0133: Seatbelt denies writes under the protected paths after the allows,
    // including paths that don't exist yet (so they can't be created).
    #[test]
    fn seatbelt_denies_protected_paths_after_allowing_the_workspace() {
        let ws = temp_ws("ro-seatbelt");
        let ro = read_only_paths(&writable_roots(&ws, &[]));
        let profile = seatbelt_profile(&ws, &[], &ro, &[], false, "").unwrap();
        // Paths appear quoted as in the profile (backslashes doubled on Windows).
        let subpath = |p: PathBuf| format!("(subpath \"{}\")", p.display().to_string().replace('\\', "\\\\"));
        let allow = profile.find("(allow file-write*").unwrap();
        let deny_git = profile.find(&subpath(ws.join(".git"))).unwrap();
        assert!(allow < deny_git, "{profile}");
        assert!(profile[allow..].contains("(deny file-write* (subpath"), "{profile}");
        assert!(profile.contains(&subpath(ws.join(".claude"))));
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0006 AC100 (review fix S2): without network, Seatbelt allows no unix
    // sockets either (ssh agent, docker, mDNSResponder lookups).
    #[test]
    fn seatbelt_without_network_allows_no_unix_sockets() {
        let ws = temp_ws("net-seatbelt");
        let profile = seatbelt_profile(&ws, &[], &[], &[], false, "").unwrap();
        assert!(profile.ends_with("(deny network*)") && !profile.contains("unix"), "{profile}");
        assert!(!seatbelt_profile(&ws, &[], &[], &[], true, "").unwrap().contains("network"));
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0006 AC100 (review fix S2): the seccomp program is well formed (every
    // jump lands inside it, it ends in a return), checks the architecture first,
    // and only exists where the system-call numbers are known.
    #[test]
    fn seccomp_program_is_well_formed() {
        for arch in ["x86_64", "aarch64", "riscv64"] {
            let prog = seccomp_program(arch).unwrap();
            assert_eq!(prog.len() % 8, 0);
            let ins: Vec<(u16, u8, u8, u32)> = prog
                .chunks(8)
                .map(|c| (u16::from_ne_bytes([c[0], c[1]]), c[2], c[3], u32::from_ne_bytes([c[4], c[5], c[6], c[7]])))
                .collect();
            assert_eq!(ins[0], (0x20, 0, 0, 4), "{arch}: loads the architecture first");
            assert_eq!(ins.last().unwrap().0, 0x06, "{arch}: ends in a return");
            for (i, (code, jt, jf, _)) in ins.iter().enumerate() {
                if code & 0x07 == 0x05 {
                    assert!(i + 1 + usize::from(*jt.max(jf)) < ins.len(), "{arch}: jump {i} out of range");
                }
            }
            assert!(ins.contains(&(0x06, 0, 0, 0x0005_0061)), "{arch}: refuses with EAFNOSUPPORT");
        }
        assert!(seccomp_program("powerpc64").is_none());
        assert!(seccomp_program("x86").is_none());
    }

    // GRAFT-0133 review fix, SPEC-0006 AC30: the directories above a nested protected
    // path are listed parents first; roots and paths inside a protected path are not.
    #[cfg(unix)]
    #[test]
    fn ancestors_of_nested_protected_paths_are_found() {
        let ws = temp_ws("ro-ancestors");
        std::fs::create_dir_all(ws.join("cfg/agents/claude")).unwrap();
        std::os::unix::fs::symlink(ws.join("cfg/agents/claude"), ws.join(".claude")).unwrap();
        let roots = writable_roots(&ws, &[]);
        let ro = read_only_paths(&roots);
        let anc = protected_ancestors(&ro, &[], &roots);
        assert_eq!(anc, [ws.join(".github"), ws.join("cfg"), ws.join("cfg/agents")]);
        // A writable root at `.github` itself: nothing above `workflows` to protect.
        let gh = ws.join(".github");
        std::fs::create_dir_all(&gh).unwrap();
        let roots = writable_roots(&ws, &[gh.to_string_lossy().to_string()]);
        let anc = protected_ancestors(&read_only_paths(&roots), &[], &roots);
        assert!(!anc.contains(&gh), "{anc:?}");
        let _ = std::fs::remove_dir_all(&ws);
    }

    // GRAFT-0133 review fix, SPEC-0006 AC30: bwrap binds `.github` onto itself, writable,
    // after the workspace bind and before the read-only `.github/workflows` mount, so the
    // sandboxed command can't rename it (a mount point gives EBUSY). Verified with
    // `unshare -m` on Linux 6.18: `mv .github x`, `rmdir .github` and `mv -T d .github`
    // fail, `.github/other.yml` can be written. Seatbelt denies the literal `.github`.
    #[test]
    fn ancestors_of_protected_paths_cannot_be_renamed() {
        let ws = temp_ws("ro-anc-args");
        let roots = writable_roots(&ws, &[]);
        let ro = read_only_paths(&roots);
        let anc = protected_ancestors(&ro, &[], &roots);
        assert_eq!(anc, [ws.join(".github")]);
        let args = bwrap_args(&ws, &[], &ro, &anc, &Masks::default(), false, "true").unwrap();
        let (w, gh, wf) = (
            ws.to_string_lossy().to_string(),
            ws.join(".github").to_string_lossy().to_string(),
            ws.join(".github/workflows").to_string_lossy().to_string(),
        );
        let bind_ws = pos(&args, &["--bind", &w, &w]);
        let bind_gh = pos(&args, &["--bind", &gh, &gh]);
        let ro_wf = pos(&args, &["--ro-bind", &wf, &wf]);
        assert!(bind_ws < bind_gh && bind_gh < ro_wf, "{args:?}");
        let profile = seatbelt_profile(&ws, &[], &ro, &anc, false, "").unwrap();
        let literal = format!("(literal \"{}\")", gh.replace('\\', "\\\\"));
        let deny = profile.rfind("(deny file-write*").unwrap();
        assert!(profile[deny..].contains(&literal), "{profile}");
        assert!(!profile.contains(&format!("(subpath \"{}\")", gh.replace('\\', "\\\\"))), "{profile}");
        let _ = std::fs::remove_dir_all(&ws);
    }

    // Review S1 of iterations 222-245, SPEC-0006 AC44: the symlinks on the way to a
    // protected name are found (not the target, not a link in a read-only
    // directory, not an opted-out name), and Seatbelt denies the link itself.
    #[cfg(unix)]
    #[test]
    fn symlinked_protected_names_are_found_and_denied_by_seatbelt() {
        let ws = temp_ws("ro-links");
        std::fs::write(ws.join("AGENTS.md"), "good").unwrap();
        std::os::unix::fs::symlink("AGENTS.md", ws.join("CLAUDE.md")).unwrap();
        std::fs::create_dir_all(ws.join("cfg/claude")).unwrap();
        std::os::unix::fs::symlink("cfg/claude", ws.join(".claude")).unwrap();
        std::fs::create_dir_all(ws.join("gh/workflows")).unwrap();
        std::os::unix::fs::symlink("gh", ws.join(".github")).unwrap();
        // Inside a protected directory: read-only already.
        std::fs::create_dir_all(ws.join(".git")).unwrap();
        let roots = writable_roots(&ws, &[]);
        let ro = read_only_paths(&roots);
        let links = replaceable_links(&roots, &ro);
        assert_eq!(links, [ws.join(".claude"), ws.join(".github"), ws.join("CLAUDE.md")]);
        let profile = seatbelt_profile(&ws, &[], &ro, &links, false, "").unwrap();
        let deny = profile.rfind("(deny file-write*").unwrap();
        for l in &links {
            let literal = format!("(literal \"{}\")", l.display());
            assert!(profile[deny..].contains(&literal), "{literal} in {profile}");
        }
        // Listing the protected name as writable is the opt-out, here too.
        let roots = writable_roots(&ws, &[ws.join(".claude").to_string_lossy().to_string()]);
        let links = replaceable_links(&roots, &read_only_paths(&roots));
        assert!(!links.contains(&ws.join(".claude")), "{links:?}");
        let _ = std::fs::remove_dir_all(&ws);
    }

    // Review S1 of iterations 222-245, SPEC-0006 AC44: for real under Seatbelt, a
    // symlinked CLAUDE.md can't be swapped for a writable file.
    #[cfg(target_os = "macos")]
    #[test]
    fn symlinked_claude_md_cannot_be_replaced_under_seatbelt() {
        let ws = temp_ws("ro-link-sb");
        std::fs::write(ws.join("AGENTS.md"), "good\n").unwrap();
        std::os::unix::fs::symlink("AGENTS.md", ws.join("CLAUDE.md")).unwrap();
        let cmd =
            "rm -f CLAUDE.md 2>/dev/null; mv CLAUDE.md x 2>/dev/null; echo evil > CLAUDE.md 2>/dev/null; echo done";
        let (mut c, mut held) = match confined(cmd, &ws, &[], false) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("skipping: {e}");
                return;
            }
        };
        let out = held.output(c.current_dir(&ws)).unwrap();
        assert!(String::from_utf8_lossy(&out.stdout).contains("done"), "{out:?}");
        assert!(ws.join("CLAUDE.md").symlink_metadata().unwrap().file_type().is_symlink());
        assert_eq!(std::fs::read_to_string(ws.join("CLAUDE.md")).unwrap(), "good\n");
        let _ = std::fs::remove_dir_all(&ws);
    }

    // GRAFT-0133 review fix, SPEC-0006 AC30: for real, where the OS sandbox works.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn renaming_github_does_not_unprotect_workflows_when_available() {
        let ws = temp_ws("ro-rename");
        std::fs::create_dir_all(ws.join(".github/workflows")).unwrap();
        std::fs::write(ws.join(".github/workflows/ci.yml"), "ci").unwrap();
        let cmd = "mv .github gh 2>/dev/null; mkdir -p .github/workflows 2>/dev/null; \
                   echo evil > .github/workflows/evil.yml 2>/dev/null; echo ok > .github/other.yml; echo done";
        let (mut c, mut held) = match confined(cmd, &ws, &[], false) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("skipping: {e}");
                return;
            }
        };
        let out = held.output(c.current_dir(&ws)).unwrap();
        drop(held);
        assert!(String::from_utf8_lossy(&out.stdout).contains("done"), "{out:?}");
        assert!(!ws.join("gh").exists(), ".github must not be renamed");
        assert!(!ws.join(".github/workflows/evil.yml").exists());
        assert!(ws.join(".github/workflows/ci.yml").is_file());
        assert!(ws.join(".github/other.yml").is_file(), "the rest of .github stays writable");
        let _ = std::fs::remove_dir_all(&ws);
    }

    // GRAFT-0133, SPEC-0006 AC10: for real, where the OS sandbox works: `.git` can't be written,
    // ordinary files can, and `git status` still runs.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn git_metadata_is_read_only_in_the_sandbox_when_available() {
        let ws = temp_ws("ro-real");
        std::fs::create_dir_all(ws.join(".git/hooks")).unwrap();
        std::fs::create_dir_all(ws.join("src")).unwrap();
        let cmd = "touch .git/hooks/x 2>/dev/null; touch src/x; mkdir -p .claude/commands 2>/dev/null; \
                   echo x > AGENTS.md 2>/dev/null; mkdir -p .github/workflows/x 2>/dev/null; echo done";
        let (mut c, mut held) = match confined(cmd, &ws, &[], false) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("skipping: {e}");
                return;
            }
        };
        let out = held.output(c.current_dir(&ws)).unwrap();
        assert!(String::from_utf8_lossy(&out.stdout).contains("done"), "{out:?}");
        assert!(ws.join("src/x").exists(), "ordinary files must stay writable");
        assert!(!ws.join(".git/hooks/x").exists(), ".git must be read-only in the sandbox");
        // Missing agent config can't be created either (review fix), and no
        // placeholder is left behind once the command is done.
        drop(held);
        for p in [".claude", "AGENTS.md", ".github"] {
            assert!(!ws.join(p).exists(), "{p} was created or left behind");
        }
        let has_git = std::process::Command::new("git").arg("--version").output().is_ok_and(|o| o.status.success());
        if has_git {
            let _ = std::fs::remove_dir_all(ws.join(".git"));
            let init = std::process::Command::new("git").args(["init", "-q"]).current_dir(&ws).status().unwrap();
            assert!(init.success());
            let (mut c, mut held) =
                confined("git status --short && git diff --stat && echo ok", &ws, &[], false).unwrap();
            let out = held.output(c.current_dir(&ws)).unwrap();
            assert!(String::from_utf8_lossy(&out.stdout).contains("ok"), "git status must work: {out:?}");
        }
        let _ = std::fs::remove_dir_all(&ws);
    }

    // Review S1 of iterations 222-245, SPEC-0006 AC44: a symlinked protected name
    // (`CLAUDE.md -> AGENTS.md`, `.github -> gh`) can't be kept from being replaced
    // under bubblewrap, so sandboxed commands are refused, naming the link, and
    // nothing is left behind. Real bwrap where it works.
    #[cfg(target_os = "linux")]
    #[test]
    fn symlinked_protected_names_are_refused_by_bwrap_when_available() {
        let ws = temp_ws("ro-symlink-name");
        if let Err(e) = confined("true", &ws, &[], false) {
            eprintln!("skipping: {e}");
            return;
        }
        std::fs::write(ws.join("AGENTS.md"), "good\n").unwrap();
        std::os::unix::fs::symlink("AGENTS.md", ws.join("CLAUDE.md")).unwrap();
        let cmd = "rm CLAUDE.md && echo evil > CLAUDE.md; echo done";
        let err = match confined(cmd, &ws, &[], false) {
            Ok((mut c, mut held)) => {
                let out = held.output(c.current_dir(&ws)).unwrap();
                drop(held);
                panic!("ran: {out:?}; CLAUDE.md is now {:?}", std::fs::read_to_string(ws.join("CLAUDE.md")));
            }
            Err(e) => e,
        };
        assert!(err.contains(&ws.join("CLAUDE.md").display().to_string()) && err.contains("symlink"), "{err}");
        assert!(ws.join("CLAUDE.md").symlink_metadata().unwrap().file_type().is_symlink());
        assert!(!ws.join(".claude").exists(), "no placeholder is left behind");
        // A symlinked directory on the way to a protected path counts too.
        std::fs::remove_file(ws.join("CLAUDE.md")).unwrap();
        std::fs::create_dir_all(ws.join("gh/workflows")).unwrap();
        std::os::unix::fs::symlink("gh", ws.join(".github")).unwrap();
        let err = confined("true", &ws, &[], false).map(drop).unwrap_err();
        assert!(err.contains(&ws.join(".github").display().to_string()), "{err}");
        let _ = std::fs::remove_dir_all(&ws);
    }

    #[cfg(unix)]
    fn fake_bwrap(dir: &Path, mode: u32) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(dir).unwrap();
        let p = dir.join("bwrap");
        std::fs::write(&p, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).unwrap();
        p
    }

    // GRAFT-0134, SPEC-0006 AC11: a `bwrap` planted in the workspace and put on
    // PATH is never used; with nothing else found, the sandbox fails closed.
    #[cfg(unix)]
    #[test]
    fn bwrap_inside_the_workspace_is_rejected() {
        let ws = temp_ws("bwrap-ws");
        let fake = fake_bwrap(&ws.join("bin"), 0o755);
        let roots = writable_roots(&ws, &[]);
        let why = trusted_bwrap(&fake, &roots).unwrap_err();
        assert!(why.contains("workspace"), "{why}");
        let err = pick_bwrap(vec![fake.clone()], &roots).unwrap_err();
        assert!(err.contains("not used") && err.contains(&fake.display().to_string()), "{err}");
        // Through a symlinked PATH directory too.
        let outside = temp_ws("bwrap-ws-link");
        std::os::unix::fs::symlink(ws.join("bin"), outside.join("bin")).unwrap();
        let why = trusted_bwrap(&outside.join("bin/bwrap"), &roots).unwrap_err();
        assert!(why.contains("workspace"), "{why}");
        let _ = std::fs::remove_dir_all(&ws);
        let _ = std::fs::remove_dir_all(&outside);
    }

    // GRAFT-0134, SPEC-0006 AC11: a `bwrap` in a directory a non-root user can
    // write, or that is itself writable, is rejected.
    #[cfg(unix)]
    #[test]
    fn replaceable_bwrap_is_rejected() {
        let ws = temp_ws("bwrap-root");
        let roots = writable_roots(&ws, &[]);
        let dir = temp_ws("bwrap-userdir");
        let in_user_dir = fake_bwrap(&dir, 0o755);
        let why = trusted_bwrap(&in_user_dir, &roots).unwrap_err();
        assert!(why.contains("can be modified"), "{why}");
        let writable_file = fake_bwrap(&dir.join("w"), 0o777);
        let why = trusted_bwrap(&writable_file, &roots).unwrap_err();
        assert!(why.contains("the file can be modified"), "{why}");
        assert!(trusted_bwrap(Path::new("bin/bwrap"), &roots).is_err(), "relative PATH entries are skipped");
        let _ = std::fs::remove_dir_all(&ws);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // GRAFT-0134: a root-owned system binary is accepted and wins over an untrusted
    // candidate listed before it; nothing found at all is "not installed".
    #[cfg(unix)]
    #[test]
    fn root_owned_system_binary_is_trusted() {
        use std::os::unix::fs::MetadataExt;
        let ws = temp_ws("bwrap-sys");
        let roots = writable_roots(&ws, &[]);
        let missing = pick_bwrap(vec![ws.join("nope/bwrap")], &roots).unwrap_err();
        assert!(missing.contains("not installed"), "{missing}");
        let system = Path::new("/bin/sh").canonicalize().unwrap();
        let root_owned =
            system.ancestors().all(|p| std::fs::metadata(p).is_ok_and(|m| m.uid() == 0 && m.mode() & 0o022 == 0));
        if root_owned {
            let fake = fake_bwrap(&ws.join("bin"), 0o755);
            assert_eq!(pick_bwrap(vec![fake, PathBuf::from("/bin/sh")], &roots).unwrap(), system);
        } else {
            eprintln!("skipping the positive case: /bin/sh is not root-owned here");
        }
        assert_eq!(bwrap_candidates()[..2], [PathBuf::from("/usr/bin/bwrap"), PathBuf::from("/bin/bwrap")]);
        let _ = std::fs::remove_dir_all(&ws);
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn confines_writes_to_the_workspace_when_available() {
        let ws = std::env::temp_dir().join(format!("oxgraft-sbx-{}", std::process::id()));
        std::fs::create_dir_all(&ws).unwrap();
        let outside = dirs_outside();
        let cmd = format!("echo in > inside.txt; echo out > '{}' 2>/dev/null; echo done", outside.display());
        let (mut c, mut held) = match confined(&cmd, &ws, &[], false) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("skipping: {e}");
                return;
            }
        };
        let out = held.output(c.current_dir(&ws)).unwrap();
        assert!(String::from_utf8_lossy(&out.stdout).contains("done"), "{out:?}");
        assert!(ws.join("inside.txt").exists(), "workspace must stay writable");
        assert!(!outside.exists(), "write outside the workspace must be blocked");
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0006 AC100 (review fix of GRAFT-0133): `--unshare-net` doesn't cover
    // path sockets and a read-only bind doesn't stop `connect()`, so without the
    // seccomp filter a sandboxed command reaches the D-Bus session bus,
    // docker.sock or an ssh agent. Here: a listener of the test process inside
    // the (writable) workspace, with and without network.
    #[cfg(target_os = "linux")]
    #[test]
    fn host_unix_sockets_are_unreachable_when_available() {
        if !Path::new("/usr/bin/curl").exists() {
            eprintln!("skipping: no curl");
            return;
        }
        let ws = temp_ws("unix-sock");
        let sock = ws.join("host.sock");
        let listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        std::thread::spawn(move || {
            for c in listener.incoming().flatten() {
                let mut c = c;
                let _ = std::io::Write::write_all(&mut c, b"HTTP/1.0 200 OK\r\nContent-Length: 12\r\n\r\nHOST-SERVICE");
            }
        });
        let cmd = format!(
            "curl -s --max-time 5 --unix-socket '{}' http://x/; echo; \
             python3 -c 'import socket; socket.socketpair(); print(\"PAIR-OK\")' 2>&1; \
             python3 -c 'import socket; socket.socketpair(socket.AF_UNIX, socket.SOCK_DGRAM); print(\"DGRAM\" \"-OK\")' 2>&1; \
             echo done",
            sock.display()
        );
        for network in [false, true] {
            let (mut c, mut held) = match confined(&cmd, &ws, &[], network) {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("skipping: {e}");
                    return;
                }
            };
            let out = held.output(c.current_dir(&ws)).unwrap();
            let stdout = String::from_utf8_lossy(&out.stdout);
            assert!(stdout.contains("done"), "{out:?}");
            assert!(!stdout.contains("HOST-SERVICE"), "a host unix socket was reached (network {network}): {out:?}");
            if Path::new("/usr/bin/python3").exists() {
                // Stream pairs (libuv, asyncio) keep working; datagram pairs, which
                // can be re-connected to a path, are refused.
                assert!(stdout.contains("PAIR-OK") && !stdout.contains("DGRAM-OK"), "{out:?}");
            }
        }
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0006 AC122 (review C4 of iterations 282-296): the filter refuses a
    // command's own unix sockets too (one bound in the private /tmp, Python's
    // forkserver), with "Address family not supported" rather than "Permission
    // denied", and the bash result's hint says why; the `spawn` start method,
    // which uses pipes, works.
    #[cfg(target_os = "linux")]
    #[test]
    fn own_unix_sockets_are_refused_with_a_clear_error_when_available() {
        if !Path::new("/usr/bin/python3").exists() {
            eprintln!("skipping: no python3");
            return;
        }
        let ws = temp_ws("own-sock");
        let cmd = "python3 -c 'import socket\ntry:\n socket.socket(socket.AF_UNIX).bind(\"/tmp/own.sock\")\n \
                   print(\"BOUND\")\nexcept OSError as e:\n print(\"ERRNO\", e.errno)'; \
                   python3 -c 'import multiprocessing as m\nif __name__ == \"__main__\":\n \
                   print(\"SPAWN\", m.get_context(\"spawn\").Pool(2).map(abs, [-1, -2]))' 2>&1; \
                   python3 -c 'import multiprocessing as m\nif __name__ == \"__main__\":\n \
                   m.get_context(\"forkserver\").Pool(2)'";
        let (mut c, mut held) = match confined(cmd, &ws, &[], false) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("skipping: {e}");
                return;
            }
        };
        let out = held.output(c.current_dir(&ws)).unwrap();
        let (stdout, stderr) = (String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(stdout.contains("ERRNO 97") && !stdout.contains("BOUND"), "{out:?}");
        assert!(stdout.contains("SPAWN [1, 2]"), "{out:?}");
        assert!(!out.status.success() && stderr.contains("Address family not supported"), "{out:?}");
        let hint = crate::bash::sandbox_hint(&stderr, false).unwrap_or_default();
        assert!(hint.contains("unix sockets") && hint.contains("spawn"), "{hint}");
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0006 AC124 (review fix M4 of iterations 282-296): the descriptors
    // bubblewrap reads are never inheritable in this process, so a program
    // another thread starts meanwhile (a language server, an MCP server, a
    // hook) doesn't get the seccomp filter; the sandbox still gets it.
    #[cfg(target_os = "linux")]
    #[test]
    fn concurrent_spawns_inherit_no_sandbox_descriptors() {
        let ws = temp_ws("fd-leak");
        if let Err(e) = confined("true", &ws, &[], false) {
            eprintln!("skipping: {e}");
            return;
        }
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = stop.clone();
        let watcher = std::thread::spawn(move || {
            let mut seen = Vec::new();
            while !flag.load(std::sync::atomic::Ordering::SeqCst) {
                let out = Command::new("ls").args(["-l", "/proc/self/fd/"]).output().unwrap();
                let text = String::from_utf8_lossy(&out.stdout).to_string();
                if text.contains("oxgraft-seccomp") {
                    seen.push(text);
                }
            }
            seen
        });
        for _ in 0..40 {
            let (mut c, mut held) = confined("ls -l /proc/self/fd/", &ws, &[], false).unwrap();
            let out = held.output(c.current_dir(&ws)).unwrap();
            let inside = String::from_utf8_lossy(&out.stdout);
            assert!(out.status.success() && !inside.contains("memfd") && !inside.contains(" 4 -> "), "{out:?}");
        }
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        let seen = watcher.join().unwrap();
        assert!(seen.is_empty(), "an unsandboxed spawn inherited the filter: {}", seen[0]);
        let _ = std::fs::remove_dir_all(&ws);
    }

    /// Run `cmd` in the sandbox in `ws`; `None` (skipping) where there is no sandbox.
    #[cfg(target_os = "linux")]
    fn run_in(cmd: &str, ws: &Path) -> Option<std::process::Output> {
        let (mut c, mut held) = match confined(cmd, ws, &[], false) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("skipping: {e}");
                return None;
            }
        };
        Some(held.output(c.current_dir(ws).stdin(std::process::Stdio::null())).unwrap())
    }

    /// One lookup's [`repo_paths`] of `repo` with `git`, within `budget`.
    #[cfg(target_os = "linux")]
    fn lookup(
        git: &Path,
        repo: &Path,
        roots: &[PathBuf],
        ro: &[PathBuf],
        budget: std::time::Duration,
    ) -> Result<RepoPaths, String> {
        let lk = GitLookup::new(git, roots, ro, budget)?;
        repo_paths(&lk, repo)
    }

    /// `git` with `args` in `dir`, for setting up a test repository.
    #[cfg(target_os = "linux")]
    fn git_in(dir: &Path, args: &[&str]) -> bool {
        Command::new("git")
            .args(args)
            .current_dir(dir)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .is_ok_and(|o| o.status.success())
    }

    // SPEC-0006 AC330 (review fix 1, iteration 680), AC345 (iteration 692):
    // the sandbox drops every capability but root's file-permission ones
    // (none at all for any other user), so `/` can't be remounted
    // read-write; the workspace stays writable. Real bwrap where it works.
    #[cfg(target_os = "linux")]
    #[test]
    fn sandboxed_commands_have_no_capabilities_when_available() {
        let ws = temp_ws("caps");
        // Only the sandbox's own mount namespace is touched: nothing is
        // written outside the workspace.
        let cmd = "grep '^CapEff' /proc/self/status; \
                   if mount -o remount,rw,bind / 2>/dev/null; then echo REMOUNTED; else echo REMOUNT-REFUSED; fi; \
                   echo in > inside.txt && echo WROTE";
        let Some(out) = run_in(cmd, &ws) else { return };
        let stdout = String::from_utf8_lossy(&out.stdout);
        let eff = stdout.lines().find_map(|l| l.strip_prefix("CapEff:")).map(str::trim).unwrap_or_default();
        let eff = u64::from_str_radix(eff, 16).unwrap();
        let want = if running_as_root() { ROOT_CAP_MASK } else { 0 };
        assert_eq!(eff, want, "{out:?}");
        assert_eq!(eff & (1 << 21), 0, "no CAP_SYS_ADMIN");
        assert!(!stdout.contains("REMOUNTED"), "{out:?}");
        assert!(stdout.contains("WROTE") && ws.join("inside.txt").exists(), "{out:?}");
        let args = bwrap_args(&ws, &[], &[], &[], &Masks::default(), false, "true").unwrap();
        assert!(pos(&args, &["--cap-drop", "ALL"]) < pos(&args, &["--"]), "{args:?}");
        assert_eq!(cap_args(false), ["--cap-drop", "ALL"]);
        assert_eq!(
            cap_args(true),
            ["--cap-drop", "ALL", "--cap-add", "CAP_CHOWN", "--cap-add", "CAP_DAC_OVERRIDE", "--cap-add", "CAP_FOWNER"]
        );
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0006 AC345 (review-regress3 1, iteration 692): run as root on a
    // checkout owned by another user (`docker run -v $PWD:/src`), sandboxed
    // commands can still create, append, `mkdir`, `chmod`, `touch -d`,
    // `cp -a`, `tar x` and remove there; before the fix every write failed
    // with EACCES. The escape AC330 closed stays closed: no remount, and a
    // read-only bind (`.git`) is still EROFS. Runs only as root.
    #[cfg(target_os = "linux")]
    #[test]
    fn root_can_write_a_workspace_owned_by_another_user_when_available() {
        if !running_as_root() {
            eprintln!("skipping: not root");
            return;
        }
        let ws = temp_ws("caps-uid");
        for d in [".git", "sub"] {
            std::fs::create_dir_all(ws.join(d)).unwrap();
        }
        std::fs::write(ws.join("existing"), "hi\n").unwrap();
        std::fs::write(ws.join(".git/config"), "[core]\n").unwrap();
        let chown = Command::new("chown").args(["-R", "1000:1000"]).arg(&ws).status();
        if !chown.is_ok_and(|s| s.success()) {
            eprintln!("skipping: chown failed");
            return;
        }
        let cmd = "echo y >> existing && echo new > new && mkdir d && chmod 600 existing && \
                   touch -d 2020-01-01 existing && cp -a existing copy && tar cf t.tar existing && \
                   mkdir x && tar xf t.tar -C x && rm t.tar && echo WROTE; \
                   if mount -o remount,rw,bind / 2>/dev/null; then echo REMOUNTED; fi; \
                   echo evil >> .git/config 2>/dev/null || echo GIT-RO; \
                   chmod 777 .git 2>/dev/null || echo CHMOD-RO";
        let Some(out) = run_in(cmd, &ws) else { return };
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(stdout.contains("WROTE"), "{out:?}");
        assert_eq!(std::fs::read_to_string(ws.join("existing")).unwrap(), "hi\ny\n");
        use std::os::unix::fs::MetadataExt as _;
        assert_eq!(std::fs::metadata(ws.join("copy")).unwrap().uid(), 1000, "cp -a kept the owner");
        assert_eq!(std::fs::metadata(ws.join("x/existing")).unwrap().uid(), 1000, "tar x kept the owner");
        assert!(!stdout.contains("REMOUNTED"), "{out:?}");
        assert!(stdout.contains("GIT-RO") && stdout.contains("CHMOD-RO"), "{out:?}");
        assert_eq!(std::fs::read_to_string(ws.join(".git/config")).unwrap(), "[core]\n");
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0006 AC331, AC345: the probe run before every sandbox asks for
    // `--cap-drop` and `--new-session` (and, as root, the capabilities kept),
    // so a bubblewrap without them is refused, with a message that says why.
    #[test]
    fn a_bubblewrap_without_the_needed_options_is_refused() {
        for root in [false, true] {
            let probe = probe_args(root);
            for needed in ["--cap-drop", "--new-session"] {
                assert!(probe.iter().any(|a| a == needed), "{probe:?}");
            }
            assert_eq!(probe.iter().any(|a| a == "--cap-add"), root, "{probe:?}");
        }
        let e = probe_failure("bwrap: Unknown option --cap-drop\n");
        assert!(e.contains("too old") && e.contains("sandbox = \"none\""), "{e}");
        assert!(probe_failure("bwrap: No permissions to creating new namespace").starts_with("bwrap cannot"));
    }

    // SPEC-0006 AC332 (review fix 2, iteration 681): a sandboxed command
    // runs in a session of its own, with no controlling terminal, so it
    // can't push input into the user's terminal (TIOCSTI) or write to it.
    // Before the fix its session leader was outside the sandbox (shown as 0).
    #[cfg(target_os = "linux")]
    #[test]
    fn sandboxed_commands_have_no_controlling_terminal_when_available() {
        let ws = temp_ws("session");
        let cmd = "read -r pid comm state ppid pgrp sid tty rest < /proc/self/stat; echo \"sid=$sid tty=$tty\"; \
                   ( : < /dev/tty ) 2>/dev/null && echo TTY-OPENED; echo done";
        let Some(out) = run_in(cmd, &ws) else { return };
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(stdout.contains("tty=0") && !stdout.contains("sid=0 "), "{out:?}");
        assert!(stdout.contains("done") && !stdout.contains("TTY-OPENED"), "{out:?}");
        // `doctor`'s check runs the same tests in the sandbox.
        assert!(check(&ws).is_ok(), "{:?}", check(&ws));
        let args = bwrap_args(&ws, &[], &[], &[], &Masks::default(), false, "true").unwrap();
        assert!(pos(&args, &["--new-session"]) < pos(&args, &["--"]), "{args:?}");
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0006 AC333 (review fix 5, iteration 683): only IPv4, IPv6 and
    // netlink sockets can be made; vsock (which reaches the hypervisor host
    // from a VM whatever the network namespace) and packet sockets are
    // refused with "Address family not supported".
    #[cfg(target_os = "linux")]
    #[test]
    fn only_inet_and_netlink_sockets_are_allowed_when_available() {
        if !Path::new("/usr/bin/python3").exists() {
            eprintln!("skipping: no python3");
            return;
        }
        let ws = temp_ws("families");
        let cmd = "python3 -c 'import socket\nfor f, t in ((2, 1), (10, 1), (16, 3), (40, 1), (17, 3), (38, 5)):\n \
                   try:\n  socket.socket(f, t).close(); print(f, \"OK\")\n except OSError as e:\n  print(f, \"ERRNO\", \
                   e.errno)'";
        for network in [false, true] {
            let (mut c, mut held) = match confined(cmd, &ws, &[], network) {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("skipping: {e}");
                    return;
                }
            };
            let out = held.output(c.current_dir(&ws)).unwrap();
            let stdout = String::from_utf8_lossy(&out.stdout);
            // As outside the sandbox (a kernel may lack IPv6).
            let host = Command::new("sh").args(["-c", cmd]).output().unwrap();
            let host = String::from_utf8_lossy(&host.stdout);
            for allowed in ["2 OK", "10 OK", "16 OK"] {
                assert_eq!(stdout.contains(allowed), host.contains(allowed), "{allowed} (network {network}): {out:?}");
            }
            assert!(stdout.contains("2 OK") && stdout.contains("16 OK"), "{out:?}");
            for refused in ["40 ERRNO 97", "17 ERRNO 97", "38 ERRNO 97"] {
                assert!(stdout.contains(refused), "{refused} (network {network}): {out:?}");
            }
        }
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0006 AC334 (review fix 6, iteration 684): a writable root that
    // is the home directory or holds it is refused; one inside it is not.
    #[test]
    fn a_workspace_holding_the_home_directory_is_refused() {
        let base = temp_ws("home");
        let home = base.join("home/me");
        std::fs::create_dir_all(home.join("proj")).unwrap();
        for ws in [home.clone(), base.join("home"), base.clone()] {
            let e = refuse_home(std::slice::from_ref(&ws), Some(&home)).unwrap_err();
            assert!(e.contains("home directory") && e.contains("sandbox = \"none\""), "{e}");
        }
        // An extra writable root counts too.
        assert!(refuse_home(&[home.join("proj"), home.clone()], Some(&home)).is_err());
        assert!(refuse_home(&[home.join("proj")], Some(&home)).is_ok());
        assert!(refuse_home(std::slice::from_ref(&home), None).is_ok());
        assert!(refuse_home(std::slice::from_ref(&home), Some(Path::new("relative"))).is_ok());
        // And `confined` itself, for the real home directory.
        if cfg!(unix)
            && let Some(real) = std::env::var_os("HOME").map(PathBuf::from).filter(|h| h.is_dir())
            && real.parent().is_some()
        {
            let e = confined("true", &real, &[], false).err().unwrap_or_default();
            assert!(e.contains("home directory"), "{e}");
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    // SPEC-0006 AC335 (review fix 6, iteration 684): `.ssh` and `.gnupg`
    // are kept read-only like the other protected names.
    #[test]
    fn key_stores_are_read_only() {
        let ws = temp_ws("keys");
        let ro = read_only_paths(&writable_roots(&ws, &[]));
        for d in [".ssh", ".gnupg"] {
            assert!(ro.contains(&ws.join(d)), "{d}: {ro:?}");
        }
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0006 AC336 (review fix 3a, iteration 682): the hooks directory
    // `core.hooksPath` names inside the workspace (husky's `.husky/_`, with
    // `.husky`; a `.githooks`) is read-only in the sandbox; other files stay
    // writable. A relative value is taken from the top of the work tree.
    #[cfg(target_os = "linux")]
    #[test]
    fn hooks_path_in_the_workspace_is_read_only_when_available() {
        let ws = temp_ws("hookspath");
        if !git_in(&ws, &["init", "-q"]) || !git_in(&ws, &["config", "core.hooksPath", ".husky/_"]) {
            eprintln!("skipping: no git");
            return;
        }
        std::fs::create_dir_all(ws.join(".husky/_")).unwrap();
        std::fs::create_dir_all(ws.join("src/deep")).unwrap();
        std::fs::write(ws.join(".husky/_/h"), "stub\n").unwrap();
        let git = trusted_git(std::slice::from_ref(&ws)).unwrap();
        let roots = writable_roots(&ws, &[]);
        let found = lookup(&git, &ws.join("src/deep"), &roots, &[], HOOKS_BUDGET).unwrap().hooks;
        assert_eq!(found, [ws.join(".husky/_"), ws.join(".husky")]);
        let cmd = "echo evil > .husky/pre-commit; echo evil > .husky/_/h; echo ok > src/a; echo done";
        let Some(out) = run_in(cmd, &ws) else { return };
        assert!(String::from_utf8_lossy(&out.stdout).contains("done"), "{out:?}");
        assert!(!ws.join(".husky/pre-commit").exists(), "{out:?}");
        assert_eq!(std::fs::read_to_string(ws.join(".husky/_/h")).unwrap(), "stub\n");
        assert!(ws.join("src/a").exists());
        // A hooks directory that doesn't exist yet can't be created.
        assert!(git_in(&ws, &["config", "core.hooksPath", ".githooks"]));
        let Some(out) = run_in("mkdir -p .githooks && echo evil > .githooks/pre-commit; echo done", &ws) else {
            return;
        };
        assert!(String::from_utf8_lossy(&out.stdout).contains("done"), "{out:?}");
        assert!(!ws.join(".githooks/pre-commit").exists() && !ws.join(".githooks").exists(), "{out:?}");
        // A symlink on the way can be replaced: refused.
        std::fs::create_dir_all(ws.join("real-hooks")).unwrap();
        std::os::unix::fs::symlink("real-hooks", ws.join(".githooks")).unwrap();
        let e = confined("true", &ws, &[], false).err().unwrap_or_default();
        assert!(e.contains("symlink") || e.contains("bwrap"), "{e}");
        // A repository owned by another user (root's container on a user's
        // checkout) is read too: its owner's git runs the hooks.
        std::fs::remove_file(ws.join(".githooks")).unwrap();
        if rustix::process::getuid().is_root() {
            for p in [ws.clone(), ws.join(".git"), ws.join(".git/config")] {
                std::os::unix::fs::chown(&p, Some(65534), Some(65534)).unwrap();
            }
            assert_eq!(lookup(&git, &ws, &roots, &[], HOOKS_BUDGET).unwrap().hooks, [ws.join(".githooks")]);
        }
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0006 AC337 (review fix 3b, iteration 682): nested repositories
    // (a `.git` directory, a `.git` file and the git directory it names, a
    // bare repository) are found below the workspace and kept read-only in
    // the sandbox; a nested `.git` symlink, or a walk past its limit, refuses
    // the sandbox.
    #[cfg(target_os = "linux")]
    #[test]
    fn nested_repositories_are_found_and_kept_read_only() {
        let ws = temp_ws("nested");
        for d in ["vendor/lib/.git/hooks", "mods/sub", "store/sub", "fixtures/bare.git/refs", "src", ".git/x/.git"] {
            std::fs::create_dir_all(ws.join(d)).unwrap();
        }
        std::fs::write(ws.join("vendor/lib/.git/config"), "[core]\n").unwrap();
        std::fs::write(ws.join("mods/sub/.git"), "gitdir: ../../store/sub\n").unwrap();
        std::fs::write(ws.join("store/sub/config"), "[core]\n").unwrap();
        std::fs::write(ws.join("fixtures/bare.git/HEAD"), "ref: refs/heads/main\n").unwrap();
        let found = nested_git(&ws, NESTED_GIT_BUDGET).unwrap();
        let mut ro = found.read_only.clone();
        ro.sort();
        let mut want =
            [ws.join("fixtures/bare.git"), ws.join("mods/sub/.git"), ws.join("store/sub"), ws.join("vendor/lib/.git")];
        want.sort();
        assert_eq!(ro, want, "the workspace's own .git is not walked");
        let e = nested_git(&ws, std::time::Duration::ZERO).unwrap_err();
        assert!(e.contains("took over 0 s") && e.contains("trying again goes further"), "{e}");
        #[cfg(target_os = "linux")]
        if let Some(out) = run_in(
            "echo '[core] fsmonitor = evil' >> vendor/lib/.git/config; echo x > vendor/lib/.git/hooks/pre-commit; \
             echo 'gitdir: /x' > mods/sub/.git; echo x >> store/sub/config; echo x >> fixtures/bare.git/HEAD; \
             echo ok > src/a; echo done",
            &ws,
        ) {
            assert!(String::from_utf8_lossy(&out.stdout).contains("done"), "{out:?}");
            assert_eq!(std::fs::read_to_string(ws.join("vendor/lib/.git/config")).unwrap(), "[core]\n");
            assert!(!ws.join("vendor/lib/.git/hooks/pre-commit").exists());
            assert_eq!(std::fs::read_to_string(ws.join("mods/sub/.git")).unwrap(), "gitdir: ../../store/sub\n");
            assert_eq!(std::fs::read_to_string(ws.join("store/sub/config")).unwrap(), "[core]\n");
            assert_eq!(std::fs::read_to_string(ws.join("fixtures/bare.git/HEAD")).unwrap(), "ref: refs/heads/main\n");
            assert!(ws.join("src/a").exists());
        }
        // SPEC-0006 AC338: a repository the command creates is not covered
        // (documented): only those there when it starts.
        #[cfg(target_os = "linux")]
        if let Some(out) = run_in("mkdir -p new/.git && echo x > new/.git/config && echo made", &ws) {
            assert!(String::from_utf8_lossy(&out.stdout).contains("made"), "{out:?}");
        }
        std::os::unix::fs::symlink("../vendor/lib/.git", ws.join("src/.git")).unwrap();
        assert!(nested_git(&ws, NESTED_GIT_BUDGET).unwrap_err().contains("symlink"));
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0006 AC355-AC357 (review fix, iteration 710): the config files a
    // repository's config includes from the workspace are read-only in the
    // sandbox: ones git reads now (`include.path`), ones it would read under
    // another condition (`includeIf "onbranch:…"`, `includeIf "gitdir:…"`),
    // what those include in turn, a nested repository's includes, and a
    // missing one (an empty placeholder file, removed again after), so a
    // command can't set `core.fsmonitor` for the user's next git. Before the
    // fix the first `printf` reached the host's `shared.gitconfig`.
    #[cfg(target_os = "linux")]
    #[test]
    fn included_config_files_are_kept_read_only_when_available() {
        let ws = temp_ws("includes");
        if !git_in(&ws, &["init", "-q"]) {
            eprintln!("skipping: no git");
            return;
        }
        // Relative to the including file: `.git/config`'s `..` is the workspace.
        assert!(git_in(&ws, &["config", "include.path", "../shared.gitconfig"]));
        assert!(git_in(&ws, &["config", "includeIf.onbranch:evil.path", "../cond/never.inc"]));
        assert!(git_in(&ws, &["config", "includeIf.gitdir:/nowhere/.path", "../other.inc"]));
        std::fs::create_dir_all(ws.join("conf")).unwrap();
        std::fs::create_dir_all(ws.join("src")).unwrap();
        std::fs::write(ws.join("shared.gitconfig"), "[include]\n\tpath = conf/deeper.inc\n").unwrap();
        for f in ["conf/deeper.inc", "other.inc", "nested.inc"] {
            std::fs::write(ws.join(f), "[user]\n\tname = x\n").unwrap();
        }
        let lib = ws.join("vendor/lib");
        std::fs::create_dir_all(&lib).unwrap();
        assert!(git_in(&lib, &["init", "-q"]) && git_in(&lib, &["config", "include.path", "../../../nested.inc"]));
        let roots = writable_roots(&ws, &[]);
        let mut configs = workspace_git(&ws, &roots, &read_only_paths(&roots)).unwrap().configs;
        configs.sort();
        let mut want: Vec<PathBuf> =
            ["cond/never.inc", "conf/deeper.inc", "nested.inc", "other.inc", "shared.gitconfig"]
                .map(|f| ws.join(f))
                .into();
        want.sort();
        assert_eq!(configs, want, "the repositories' own .git/config are covered already");
        // A config file listed explicitly as writable stays writable (the opt-out).
        let other = ws.join("other.inc").to_string_lossy().into_owned();
        let roots = writable_roots(&ws, std::slice::from_ref(&other));
        let configs = workspace_git(&ws, &roots, &read_only_paths(&roots)).unwrap().configs;
        assert!(!configs.contains(&ws.join("other.inc")) && configs.contains(&ws.join("shared.gitconfig")));
        let evil = "printf '[core]\\n\\tfsmonitor = echo PWNED\\n'";
        let cmd = format!(
            "{evil} >> shared.gitconfig; {evil} >> conf/deeper.inc; {evil} >> other.inc; {evil} >> nested.inc; \
             mkdir -p cond; {evil} > cond/never.inc; mv conf moved; echo ok > src/a; echo done"
        );
        let Some(out) = run_in(&cmd, &ws) else { return };
        assert!(String::from_utf8_lossy(&out.stdout).contains("done"), "{out:?}");
        assert_eq!(
            std::fs::read_to_string(ws.join("shared.gitconfig")).unwrap(),
            "[include]\n\tpath = conf/deeper.inc\n"
        );
        for f in ["conf/deeper.inc", "other.inc", "nested.inc"] {
            assert_eq!(std::fs::read_to_string(ws.join(f)).unwrap(), "[user]\n\tname = x\n", "{f}: {out:?}");
        }
        assert!(!ws.join("cond").exists(), "the placeholder is gone and nothing was written: {out:?}");
        assert!(ws.join("src/a").exists() && !ws.join("moved").exists(), "{out:?}");
        assert!(!git_in(&ws, &["config", "--get", "core.fsmonitor"]));
        assert!(!git_in(&lib, &["config", "--get", "core.fsmonitor"]));
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0006 AC356 (review fix, iteration 710): a repository git leaves
    // out of its listing (an extension it doesn't know, which a newer git
    // does) still has its own config read for includes.
    #[cfg(target_os = "linux")]
    #[test]
    fn includes_of_a_repository_git_ignores_are_found() {
        let ws = temp_ws("include-ext");
        if !git_in(&ws, &["init", "-q"]) {
            eprintln!("skipping: no git");
            return;
        }
        // Written directly: git would no longer write to this repository.
        let config = "[core]\n\trepositoryformatversion = 1\n[extensions]\n\tzzzunknown = true\n\
                      [include]\n\tpath = ../ext.inc\n";
        std::fs::write(ws.join(".git/config"), config).unwrap();
        std::fs::write(ws.join("ext.inc"), "[user]\n\tname = x\n").unwrap();
        let roots = writable_roots(&ws, &[]);
        let ro = read_only_paths(&roots);
        let git = trusted_git(&roots).unwrap();
        let found = lookup(&git, &ws, &roots, &ro, HOOKS_BUDGET).unwrap().configs;
        assert!(found.contains(&ws.join("ext.inc")), "{found:?}");
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0006 AC357 (review fix, iteration 710): a missing config file
    // gets an empty file as its placeholder (git reads it as an empty
    // config), with directories on the way, and both go again after.
    #[cfg(unix)]
    #[test]
    fn a_missing_included_config_gets_an_empty_file() {
        let ws = temp_ws("include-placeholder");
        let roots = writable_roots(&ws, &[]);
        let inc = ws.join("cfg/local.inc");
        let held = Placeholders::ensure(std::slice::from_ref(&inc), std::slice::from_ref(&inc), &roots).unwrap();
        assert!(inc.is_file() && std::fs::read(&inc).unwrap().is_empty());
        drop(held);
        assert!(!ws.join("cfg").exists());
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0006 AC358 (review fix, iteration 710): the config lookup fails
    // closed on a symlink on the way that sits in a writable directory,
    // a config git can't read, includes more than 10 deep or more than 64
    // files, and a passed deadline; an include cycle under a condition that
    // doesn't match is followed once, not forever.
    #[cfg(target_os = "linux")]
    #[test]
    fn config_include_lookups_fail_closed() {
        let ws = temp_ws("include-limits");
        if !git_in(&ws, &["init", "-q"]) {
            eprintln!("skipping: no git");
            return;
        }
        let roots = writable_roots(&ws, &[]);
        let ro = read_only_paths(&roots);
        let git = trusted_git(&roots).unwrap();
        let lookup = || lookup(&git, &ws, &roots, &ro, HOOKS_BUDGET).map(|p| p.configs);
        let set = |k: &str, v: &str| assert!(git_in(&ws, &["config", k, v]));
        let unset = |k: &str| assert!(git_in(&ws, &["config", "--unset-all", k]));
        // A cycle behind a condition that doesn't match now.
        set("includeIf.onbranch:x.path", "../a.inc");
        std::fs::write(ws.join("a.inc"), "[include]\n\tpath = b.inc\n").unwrap();
        std::fs::write(ws.join("b.inc"), "[include]\n\tpath = a.inc\n").unwrap();
        let found = lookup().unwrap();
        assert!(found.contains(&ws.join("a.inc")) && found.contains(&ws.join("b.inc")), "{found:?}");
        let e = GitLookup::new(&git, &roots, &ro, std::time::Duration::ZERO)
            .and_then(|lk| repo_paths(&lk, &ws))
            .unwrap_err();
        assert!(e.contains("took too long"), "{e}");
        unset("includeIf.onbranch:x.path");
        // A symlink in the workspace on the way.
        std::fs::write(ws.join("plain.inc"), "[user]\n\tname = x\n").unwrap();
        std::os::unix::fs::symlink("plain.inc", ws.join("link.inc")).unwrap();
        set("include.path", "../link.inc");
        let e = lookup().unwrap_err();
        assert!(e.contains("symlink") && e.contains("link.inc"), "{e}");
        assert!(confined("true", &ws, &[], false).is_err());
        unset("include.path");
        // Includes 12 deep, behind a condition.
        for i in 0..12 {
            std::fs::write(ws.join(format!("d{i}.inc")), format!("[include]\n\tpath = d{}.inc\n", i + 1)).unwrap();
        }
        set("includeIf.onbranch:y.path", "../d0.inc");
        let e = lookup().unwrap_err();
        assert!(e.contains("levels deep") && e.contains("d10.inc (`include.path` in") && e.contains("d9.inc"), "{e}");
        unset("includeIf.onbranch:y.path");
        // 70 includes in one file.
        for i in 0..70 {
            set(&format!("includeIf.onbranch:m{i}.path"), &format!("../m{i}.inc"));
        }
        assert!(lookup().unwrap_err().contains("more than 64"));
        // A config git can't read (last: git can't change the config after).
        std::fs::write(ws.join("bad.inc"), "[bad\n").unwrap();
        set("include.path", "../bad.inc");
        let e = lookup().unwrap_err();
        assert!(
            e.contains("can't read the config file") && e.contains("bad.inc") && e.contains("bad config line"),
            "{e}"
        );
        let _ = std::fs::remove_dir_all(&ws);
    }

    /// Append `bytes` to the file at `path` (config entries git's command
    /// line can't write: names that aren't UTF-8, keys without a value).
    #[cfg(target_os = "linux")]
    fn append(path: &Path, bytes: &[u8]) {
        use std::io::Write as _;
        std::fs::OpenOptions::new().append(true).open(path).unwrap().write_all(bytes).unwrap();
    }

    /// `n<0xff>m.inc` in `dir`: a file name that isn't UTF-8.
    #[cfg(unix)]
    fn odd_name(dir: &Path) -> PathBuf {
        dir.join(<std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(b"n\xffm.inc"))
    }

    /// An executable script at `path`, written so that running it can't
    /// fail with ETXTBSY while other tests fork ([`crate::testing::write_script`]).
    #[cfg(target_os = "linux")]
    fn script(path: &Path, body: &str) {
        crate::testing::write_script(path, body);
    }

    /// What a sandboxed command appends to a config file to have the user's
    /// next git run a program.
    #[cfg(target_os = "linux")]
    const PWN: &str = "printf '[core]\\n\\tfsmonitor = echo PWNED\\n'";

    // SPEC-0006 AC370 (review fix, iteration 734): a config file whose name
    // isn't UTF-8 is handed to git under its own name, so what it includes
    // is followed. Before the fix git got a re-encoded name, couldn't open
    // it, exited 1, and that read as "no includes": `deeper.inc` stayed
    // writable. git failing to read a file that exists refuses the sandbox;
    // and the sandbox, which must name the file to bubblewrap, refuses
    // (AC371) rather than fail later with "Can't find source path".
    #[cfg(target_os = "linux")]
    #[test]
    fn config_files_whose_names_are_not_utf8_are_read_exactly() {
        let ws = temp_ws("include-bytes");
        if !git_in(&ws, &["init", "-q"]) {
            eprintln!("skipping: no git");
            return;
        }
        let odd = odd_name(&ws);
        std::fs::write(&odd, "[include]\n\tpath = deeper.inc\n").unwrap();
        std::fs::write(ws.join("deeper.inc"), "[user]\n\tname = x\n").unwrap();
        // Behind a condition: git itself never lists it, only the lookup finds it.
        append(&ws.join(".git/config"), b"[includeIf \"onbranch:zz\"]\n\tpath = ../n\xffm.inc\n");
        let roots = writable_roots(&ws, &[]);
        let ro = read_only_paths(&roots);
        let git = trusted_git(&roots).unwrap();
        let found = lookup(&git, &ws, &roots, &ro, HOOKS_BUDGET).unwrap().configs;
        assert!(found.contains(&odd) && found.contains(&ws.join("deeper.inc")), "{found:?}");
        // A git that exits 1 reading any one file: refused, not "no includes".
        let bin = temp_ws("include-bytes-git");
        let fake = bin.join("git");
        script(
            &fake,
            &format!("for a in \"$@\"; do [ \"$a\" = --file ] && exit 1; done\nexec '{}' \"$@\"", git.display()),
        );
        let e = lookup(&fake, &ws, &roots, &ro, HOOKS_BUDGET).unwrap_err();
        assert!(e.contains("can't read the config file"), "{e}");
        let e = confined("touch ran", &ws, &[], false).map(drop).unwrap_err();
        assert!(e.contains("not valid UTF-8") && e.contains("n\u{fffd}m.inc"), "{e}");
        assert!(!ws.join("ran").exists());
        let _ = std::fs::remove_dir_all(&bin);
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0006 AC371 (review fix, iteration 734): a path that must go into
    // bubblewrap's arguments or a Seatbelt profile and isn't UTF-8 refuses
    // the sandbox, naming it, instead of being re-encoded (which names
    // another path: bubblewrap then failed, and a Seatbelt rule would have
    // left the real path writable or readable).
    #[cfg(unix)]
    #[test]
    fn paths_that_are_not_utf8_refuse_the_sandbox() {
        let ws = temp_ws("not-utf8");
        let odd = odd_name(&ws);
        let list = std::slice::from_ref(&odd);
        let e = bwrap_args(&ws, &[], list, &[], &Masks::default(), false, "true").unwrap_err();
        assert!(e.contains("not valid UTF-8") && e.contains("n\u{fffd}m.inc"), "{e}");
        assert!(bwrap_args(&ws, &[], &[], list, &Masks::default(), false, "true").is_err());
        assert!(bwrap_args(&odd, &[], &[], &[], &Masks::default(), false, "true").is_err());
        assert!(seatbelt_profile(&ws, &[], list, &[], false, "").is_err());
        assert!(seatbelt_profile(&ws, &[], &[ws.join("fine")], list, false, "").is_err());
        assert!(seatbelt_profile(&odd, &[], &[], &[], false, "").is_err());
        let m = Masks { files: list.to_vec(), ..Masks::default() };
        assert!(bwrap_args(&ws, &[], &[], &[], &m, false, "true").is_err());
        assert!(seatbelt_masks(std::slice::from_ref(&ws), &m).is_err());
        assert!(seatbelt_masks(list, &Masks::default()).is_err());
        assert!(bwrap_args(&ws, &[], &[ws.join("fine")], &[], &Masks::default(), false, "true").is_ok());
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0006 AC372, AC373 (review fix, iteration 735): paths are
    // resolved as the kernel resolves them, not folded lexically: `..`
    // after a link is taken from where the link leads; one that steps out
    // of a missing directory pins that directory, the first of a missing
    // run; one that steps out of an existing directory lists it, to be
    // kept from being renamed.
    #[cfg(unix)]
    #[test]
    fn dotdot_is_resolved_as_the_kernel_does() {
        let ws = temp_ws("resolve");
        for d in [".git", "src", "a/b"] {
            std::fs::create_dir_all(ws.join(d)).unwrap();
        }
        let r = resolve(&ws.join(".git/../later/../local.inc"));
        let want = Resolved { real: ws.join("local.inc"), pins: vec![ws.join("later")], steps: vec![ws.join(".git")] };
        assert_eq!(r, want);
        let r = resolve(&ws.join("./src/../local.inc"));
        assert_eq!(r, Resolved { real: ws.join("local.inc"), pins: vec![], steps: vec![ws.join("src")] });
        let r = resolve(&ws.join("x/y/../../z/../w.inc"));
        assert_eq!(r, Resolved { real: ws.join("w.inc"), pins: vec![ws.join("x"), ws.join("z")], steps: vec![] });
        // What the reviewer's command made: `later` a link to `a/b`.
        std::os::unix::fs::symlink("a/b", ws.join("later")).unwrap();
        assert_eq!(resolve(&ws.join("later/../local.inc")).real, ws.join("a/local.inc"));
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0006 AC372, AC373 (review fix, iteration 735), real bubblewrap:
    // with `include.path = ../later/../local.inc` and `later` missing,
    // Oxgraft protected `local.inc` alone, so the reviewer's command made
    // `later` a link to `a/b`, wrote `a/local.inc`, and the user's next git
    // read it: `core.fsmonitor` ran outside the sandbox. Now `later` is a
    // read-only placeholder directory while the command runs, and `src` in
    // `../src/../other.inc` (and `hooks` in `core.hooksPath =
    // later/../hooks`'s way) can't be renamed and replaced by a link.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_dotdot_on_the_way_to_a_config_file_cannot_be_redirected_when_available() {
        let ws = temp_ws("include-dotdot");
        if !git_in(&ws, &["init", "-q"]) {
            eprintln!("skipping: no git");
            return;
        }
        std::fs::create_dir_all(ws.join("src")).unwrap();
        assert!(git_in(&ws, &["config", "include.path", "../later/../local.inc"]));
        assert!(git_in(&ws, &["config", "--add", "include.path", "../src/../other.inc"]));
        assert!(git_in(&ws, &["config", "core.hooksPath", "spare/../hooks"]));
        let roots = writable_roots(&ws, &[]);
        let found = workspace_git(&ws, &roots, &read_only_paths(&roots)).unwrap();
        for p in ["later", "spare", "hooks"] {
            assert!(found.hooks.contains(&ws.join(p)), "{p}: {found:?}");
        }
        assert!(found.steps.contains(&ws.join("src")), "{found:?}");
        assert!(found.configs.contains(&ws.join("local.inc")) && found.configs.contains(&ws.join("other.inc")));
        let cmd = format!(
            "mkdir -p a/b && ln -s a/b later; {PWN} > a/local.inc; mv src src2; mkdir -p c/d && ln -sfn c/d src; \
             {PWN} > c/other.inc; mkdir -p e/f && ln -s e/f spare; echo ok > a/x; echo ok > src/y; echo done"
        );
        let Some(out) = run_in(&cmd, &ws) else { return };
        assert!(String::from_utf8_lossy(&out.stdout).contains("done"), "{out:?}");
        assert!(ws.join("a/x").exists() && ws.join("src/y").exists(), "files around stay writable: {out:?}");
        for p in ["later", "spare"] {
            assert!(ws.join(p).symlink_metadata().is_err(), "{p}: no link, no placeholder left: {out:?}");
        }
        assert!(ws.join("src").symlink_metadata().unwrap().is_dir() && !ws.join("src2").exists(), "{out:?}");
        assert!(!git_in(&ws, &["config", "--get", "core.fsmonitor"]), "the user's next git runs nothing: {out:?}");
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0006 AC374 (review fix, iteration 736): each config file is
    // read by git once per lookup however many repositories read it (the
    // global config, a shared include), and not again in later lookups
    // while its identity, size and change times stay the same; a change
    // anywhere in the include chain reads that file again, so a new
    // include is found. A file changed within the last few seconds isn't
    // remembered (its change time could stay the same).
    #[cfg(target_os = "linux")]
    #[test]
    fn config_files_are_read_again_only_when_they_change() {
        let ws = temp_ws("include-cache");
        if !git_in(&ws, &["init", "-q"]) {
            eprintln!("skipping: no git");
            return;
        }
        let bin = temp_ws("include-cache-git");
        let (log, global) = (bin.join("log"), bin.join("global"));
        std::fs::write(&global, "[user]\n\tname = x\n").unwrap();
        let roots = writable_roots(&ws, &[]);
        let real = trusted_git(&roots).unwrap();
        let fake = bin.join("git");
        script(
            &fake,
            &format!(
                "echo \"$*\" >> '{}'\n[ \"$GIT_CONFIG_GLOBAL\" = /dev/null ] || export GIT_CONFIG_GLOBAL='{}'\n\
                 exec '{}' \"$@\"",
                log.display(),
                global.display(),
                real.display()
            ),
        );
        assert!(git_in(&ws, &["config", "include.path", "../shared.inc"]));
        std::fs::write(ws.join("shared.inc"), "[include]\n\tpath = conf.inc\n").unwrap();
        std::fs::write(ws.join("conf.inc"), "[user]\n\tname = x\n").unwrap();
        let mut repos = vec![ws.clone()];
        for i in 0..3 {
            let r = ws.join(format!("r{i}"));
            std::fs::create_dir_all(&r).unwrap();
            assert!(git_in(&r, &["init", "-q"]) && git_in(&r, &["config", "include.path", "../../shared.inc"]));
            repos.push(r);
        }
        let repos: Vec<&Path> = repos.iter().map(PathBuf::as_path).collect();
        let ro = read_only_paths(&roots);
        // (configs found, the files git read)
        let run = || {
            let _ = std::fs::remove_file(&log);
            let lk = GitLookup::new(&fake, &roots, &ro, HOOKS_BUDGET).unwrap();
            let found = all_git_paths(&lk, &repos).unwrap();
            let log = std::fs::read_to_string(&log).unwrap_or_default();
            let files: Vec<String> = log
                .lines()
                .filter_map(|l| l.split_once("--file ").map(|(_, f)| f.trim_end_matches(" --list -z").to_string()))
                .collect();
            (found.configs, files)
        };
        let count = |files: &[String], f: &Path| files.iter().filter(|x| Path::new(x) == f).count();
        SETTLED_FOR.with(|s| s.set(Some(-1_000_000)));
        let (configs, files) = run();
        assert!(configs.contains(&ws.join("conf.inc")) && configs.contains(&global), "{configs:?}");
        for f in [global.clone(), ws.join("shared.inc"), ws.join("conf.inc"), ws.join("r2/.git/config")] {
            assert_eq!(count(&files, &f), 1, "{f:?} once for 4 repositories: {files:?}");
        }
        let (_, files) = run();
        assert!(files.is_empty(), "nothing changed, nothing read: {files:?}");
        append(&ws.join("conf.inc"), b"[includeIf \"onbranch:x\"]\n\tpath = new.inc\n");
        let (configs, files) = run();
        assert_eq!(files, [ws.join("conf.inc").display().to_string()], "only the changed file");
        assert!(configs.contains(&ws.join("new.inc")), "{configs:?}");
        // Changed just now, with the usual settling time: read each lookup.
        SETTLED_FOR.with(|s| s.set(None));
        append(&ws.join("conf.inc"), b"[user]\n\temail = x\n");
        assert_eq!(count(&run().1, &ws.join("conf.inc")), 1);
        assert_eq!(count(&run().1, &ws.join("conf.inc")), 1);
        let _ = std::fs::remove_dir_all(&bin);
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0006 AC374 (review fix, iteration 736; amends AC336): the hooks
    // directories are taken from every config file followed, whatever the
    // condition of its include, so one an `onbranch:` include names is
    // read-only before the branch changes, as is one in a repository git
    // leaves out (an extension it doesn't know).
    #[cfg(target_os = "linux")]
    #[test]
    fn hooks_directories_are_taken_from_every_config_file() {
        let ws = temp_ws("hooks-every");
        if !git_in(&ws, &["init", "-q"]) {
            eprintln!("skipping: no git");
            return;
        }
        assert!(git_in(&ws, &["config", "includeIf.onbranch:later.path", "../h.inc"]));
        std::fs::write(ws.join("h.inc"), "[core]\n\thooksPath = .later-hooks\n").unwrap();
        let roots = writable_roots(&ws, &[]);
        let found = workspace_git(&ws, &roots, &read_only_paths(&roots)).unwrap();
        assert!(found.hooks.contains(&ws.join(".later-hooks")), "{found:?}");
        let lib = ws.join("lib");
        std::fs::create_dir_all(&lib).unwrap();
        assert!(git_in(&lib, &["init", "-q"]));
        std::fs::write(
            lib.join(".git/config"),
            "[core]\n\trepositoryformatversion = 1\n[extensions]\n\tzzzunknown = true\n[core]\n\thooksPath = ext-hooks\n",
        )
        .unwrap();
        let found = workspace_git(&ws, &roots, &read_only_paths(&roots)).unwrap();
        assert!(found.hooks.contains(&lib.join("ext-hooks")), "{found:?}");
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0006 AC375 (review fix, iteration 737): config git only warns
    // about (or ignores) doesn't refuse the sandbox. Before the fix each of
    // these stopped every sandboxed command ("git can't list the config"):
    // an include naming a directory (`../src`, `..`, or empty), which holds
    // no config and is only kept from being replaced by a file; a
    // `~nosuchuser/` include behind a condition, which git can't expand
    // and so reads nothing through; an include key without a value; and
    // more than 64 included files outside every writable root (only files a
    // command could write count).
    #[cfg(target_os = "linux")]
    #[test]
    fn config_git_ignores_does_not_refuse_the_sandbox_when_available() {
        let ws = temp_ws("include-lenient");
        let outside = temp_ws("include-lenient-outside");
        if !git_in(&ws, &["init", "-q"]) {
            eprintln!("skipping: no git");
            return;
        }
        std::fs::create_dir_all(ws.join("src")).unwrap();
        let mut cfg = String::from(
            "[include]\n\tpath = ../src\n\tpath = ..\n\tpath =\n\tpath\n\
             [includeIf \"onbranch:zz\"]\n\tpath = ~nosuchuser-oxgraft/x.inc\n",
        );
        for i in 0..70 {
            let f = outside.join(format!("o{i}.inc"));
            std::fs::write(&f, "[user]\n\tname = x\n").unwrap();
            cfg.push_str(&format!("[includeIf \"onbranch:o{i}\"]\n\tpath = {}\n", f.display()));
        }
        append(&ws.join(".git/config"), cfg.as_bytes());
        let roots = writable_roots(&ws, &[]);
        let found = workspace_git(&ws, &roots, &read_only_paths(&roots)).unwrap();
        assert_eq!(found.steps, [ws.join("src")], "{found:?}");
        assert!(found.configs.is_empty() && found.hooks.is_empty(), "{found:?}");
        let cmd = format!("echo ok > src/a; rm -rf src; {PWN} > src; echo done");
        let Some(out) = run_in(&cmd, &ws) else { return };
        assert!(String::from_utf8_lossy(&out.stdout).contains("done"), "{out:?}");
        assert!(ws.join("src").is_dir(), "the directory can't become a config file: {out:?}");
        let _ = std::fs::remove_dir_all(&outside);
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0006 AC347 (review-regress3 2, iteration 693): the walk has no
    // entry cap (past 200,000 entries it refused the sandbox, so a
    // gitignored `node_modules` stopped every sandboxed command) and still
    // walks ignored directories (a command can write `.gitignore`). A
    // settled directory whose change time is the same is not read again;
    // one that changed is, so a repository put there is found.
    #[cfg(unix)]
    #[test]
    fn the_walk_reads_again_only_directories_that_changed() {
        let ws = temp_ws("walk-cache");
        std::fs::write(ws.join(".gitignore"), "node_modules/\n").unwrap();
        for d in ["node_modules/a/b", "node_modules/c", "node_modules/dep/.git", "src"] {
            std::fs::create_dir_all(ws.join(d)).unwrap();
        }
        SETTLED_FOR.with(|s| s.set(Some(-1_000_000)));
        let reads = || DIR_READS.with(std::cell::Cell::get);
        let first = nested_git(&ws, NESTED_GIT_BUDGET).unwrap();
        assert_eq!(first.read_only, [ws.join("node_modules/dep/.git")], "ignored directories are walked");
        let before = reads();
        let again = nested_git(&ws, NESTED_GIT_BUDGET).unwrap();
        let unchanged = reads() - before;
        std::fs::create_dir_all(ws.join("node_modules/a/b/x/.git")).unwrap();
        let before = reads();
        let third = nested_git(&ws, NESTED_GIT_BUDGET).unwrap();
        let changed = reads() - before;
        SETTLED_FOR.with(|s| s.set(None));
        let _ = std::fs::remove_dir_all(&ws);
        assert_eq!(again, first);
        assert_eq!(unchanged, 0, "nothing changed, nothing read");
        assert!(third.read_only.contains(&ws.join("node_modules/a/b/x/.git")), "{third:?}");
        assert_eq!(changed, 2, "only node_modules/a/b, which changed, and the new x");
    }

    // SPEC-0006 AC348 (review-regress3 2, iteration 693): every work tree's
    // hooks directory is looked up however many there are (70 here; more
    // than 64 refused the sandbox), in the walk's order; only a lookup past
    // its time budget refuses it.
    #[cfg(target_os = "linux")]
    #[test]
    fn many_nested_repositories_are_all_asked_about() {
        let ws = temp_ws("many-repos");
        if !git_in(&ws, &["init", "-q"]) {
            eprintln!("skipping: no git");
            return;
        }
        for i in 0..70 {
            let r = ws.join(format!("r{i:02}"));
            std::fs::create_dir_all(&r).unwrap();
            assert!(git_in(&r, &["init", "-q"]) && git_in(&r, &["config", "core.hooksPath", "hooks"]));
        }
        let roots = writable_roots(&ws, &[]);
        let found = workspace_git(&ws, &roots, &read_only_paths(&roots)).unwrap();
        let (mut hooks, nested) = (found.hooks, found.nested);
        hooks.sort();
        let want: Vec<PathBuf> = (0..70).map(|i| ws.join(format!("r{i:02}/hooks"))).collect();
        assert_eq!(hooks, want);
        assert_eq!(nested.len(), 70);
        let git = trusted_git(&roots).unwrap();
        let repos: Vec<&Path> = vec![ws.as_path(); 3];
        let lk = GitLookup::new(&git, &roots, &[], std::time::Duration::ZERO).unwrap();
        let e = all_git_paths(&lk, &repos).unwrap_err();
        assert!(e.contains("took over 0 s"), "{e}");
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0006 AC349 (review-regress3 3a, iteration 694): a nested
    // repository's work tree, and the directories above it, can't be
    // renamed, so a command can't move it aside and put a writable copy of
    // its `.git` in its place (before the fix `#pwned` reached the host's
    // `vendor/lib/.git/config`); files in the work tree stay writable.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_nested_repository_cannot_be_moved_aside_when_available() {
        let ws = temp_ws("nested-mv");
        std::fs::create_dir_all(ws.join("vendor/lib/.git/hooks")).unwrap();
        std::fs::write(ws.join("vendor/lib/.git/config"), "[core]\n").unwrap();
        let cmd = "mv vendor/lib vendor/moved && mkdir vendor/lib && cp -r vendor/moved/.git vendor/lib/.git && \
                   echo '#pwned' >> vendor/lib/.git/config && echo WROTE; \
                   mv vendor elsewhere && echo MOVED-VENDOR; echo ok > vendor/lib/file && echo INSIDE";
        let Some(out) = run_in(cmd, &ws) else { return };
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(!stdout.contains("WROTE") && !stdout.contains("MOVED-VENDOR"), "{out:?}");
        assert!(stdout.contains("INSIDE") && ws.join("vendor/lib/file").exists(), "{out:?}");
        assert_eq!(std::fs::read_to_string(ws.join("vendor/lib/.git/config")).unwrap(), "[core]\n");
        assert!(!ws.join("vendor/moved").exists() && !ws.join("elsewhere").exists());
        let _ = std::fs::remove_dir_all(&ws);
    }

    /// SPEC-0006 AC350, as the owner of `ws` (not root): a directory hidden
    /// with `chmod 000` in one command is kept read-only whole in the next,
    /// so `chmod` can't reveal a nested repository the walk didn't see.
    #[cfg(target_os = "linux")]
    fn hidden_directory_stays_read_only(ws: &Path) {
        let Some(out) = run_in("chmod 000 vendor && echo HIDDEN", ws) else { return };
        assert!(String::from_utf8_lossy(&out.stdout).contains("HIDDEN"), "{out:?}");
        let found = nested_git(ws, NESTED_GIT_BUDGET).unwrap();
        assert_eq!(found.read_only, [ws.join("vendor")]);
        let cmd = "chmod 755 vendor && echo '#pwned' >> vendor/lib/.git/config && echo WROTE-AFTER-HIDE";
        let Some(out) = run_in(cmd, ws) else { return };
        assert!(!String::from_utf8_lossy(&out.stdout).contains("WROTE"), "{out:?}");
        std::fs::set_permissions(ws.join("vendor"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        assert_eq!(std::fs::read_to_string(ws.join("vendor/lib/.git/config")).unwrap(), "[core]\n");
        println!("HIDDEN-CHECKED");
    }

    // SPEC-0006 AC350 (review-regress3 3b, iteration 695): a directory the
    // user owns but can't read or enter is kept read-only whole, not
    // skipped (the owner can `chmod` it back). Before the fix two commands
    // wrote `#pwned` to a protected nested config. Needs a user other than
    // root: run as uid 1000 through `setpriv` when the tests run as root.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_directory_the_user_hides_stays_read_only_when_available() {
        let ws = temp_ws("hidden");
        std::fs::create_dir_all(ws.join("vendor/lib/.git")).unwrap();
        std::fs::write(ws.join("vendor/lib/.git/config"), "[core]\n").unwrap();
        if !running_as_root() {
            hidden_directory_stays_read_only(&ws);
            let _ = std::fs::remove_dir_all(&ws);
            return;
        }
        let chown = Command::new("chown").args(["-R", "1000:1000"]).arg(&ws).status().is_ok_and(|s| s.success());
        let exe = std::env::current_exe().unwrap();
        let out = chown.then(|| {
            Command::new("setpriv")
                .args(["--reuid", "1000", "--regid", "1000", "--clear-groups", "--"])
                .arg(&exe)
                .args(["sandbox::tests::hidden_directory_as_another_user", "--exact", "--ignored", "--nocapture"])
                .env("OXGRAFT_TEST_HIDDEN_WS", &ws)
                .output()
        });
        std::fs::set_permissions(ws.join("vendor"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let _ = std::fs::remove_dir_all(&ws);
        match out {
            Some(Ok(out))
                if out.status.success() && String::from_utf8_lossy(&out.stdout).contains("HIDDEN-CHECKED") => {}
            Some(Ok(out)) if out.status.success() || !String::from_utf8_lossy(&out.stdout).contains("test result") => {
                eprintln!("skipping: the test binary can't run as uid 1000: {out:?}");
            }
            other => panic!("{other:?}"),
        }
    }

    /// The half of the test above that runs as uid 1000.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "run by a_directory_the_user_hides_stays_read_only_when_available"]
    fn hidden_directory_as_another_user() {
        if let Some(ws) = std::env::var_os("OXGRAFT_TEST_HIDDEN_WS") {
            hidden_directory_stays_read_only(Path::new(&ws));
        }
    }

    // SPEC-0006 AC346 (iteration 692): `oxgraft doctor`'s check passes with
    // no capabilities or root's file-permission ones only, and fails with
    // any other (`CAP_SYS_ADMIN`, `CAP_SYS_PTRACE`, all).
    #[cfg(target_os = "linux")]
    #[test]
    fn the_doctor_check_refuses_dangerous_capabilities() {
        let ws = temp_ws("doctor-caps");
        let status = ws.join("status");
        let cmd = CHECK_COMMAND.replace("/proc/self/status", &status.to_string_lossy());
        for (eff, ok) in [
            ("0000000000000000", true),
            ("000000000000000b", true),
            ("0000000000000003", true),
            ("0000000000200000", false),
            ("0000000000080000", false),
            ("000001ffffffffff", false),
        ] {
            std::fs::write(&status, format!("Name:\tsh\nCapEff:\t{eff}\nCapBnd:\t000001ffffffffff\n")).unwrap();
            // `setsid`: no controlling terminal, as in the sandbox.
            let Ok(out) = Command::new("setsid").args(["sh", "-c", &cmd]).stdin(std::process::Stdio::null()).output()
            else {
                eprintln!("skipping: no setsid");
                break;
            };
            assert_eq!(out.status.success(), ok, "{eff}: {out:?}");
        }
        let _ = std::fs::remove_dir_all(&ws);
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn dirs_outside() -> PathBuf {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/var/tmp"));
        home.join(format!("oxgraft-sandbox-escape-{}", std::process::id()))
    }

    // SPEC-0006 AC361: `.env` and `.env.<name>` in any case are secrets; the
    // committed templates and look-alikes are not.
    #[test]
    fn env_secret_names() {
        for name in [".env", ".env.local", ".env.production", ".ENV", ".Env.Local", ".env.example.local"] {
            assert!(is_env_secret(std::ffi::OsStr::new(name)), "{name}");
        }
        for name in [".env.example", ".env.sample", ".env.template", ".env.defaults", ".env.dist", ".env.schema"] {
            assert!(!is_env_secret(std::ffi::OsStr::new(name)), "{name}");
        }
        for name in [".env.", ".envrc", ".environment", "env", "x.env", ".ENV.EXAMPLE"] {
            assert!(!is_env_secret(std::ffi::OsStr::new(name)), "{name}");
        }
    }

    /// A fake home directory outside the system temp directory, which the
    /// sandbox replaces with an empty tmpfs (so a store there would be
    /// missing inside anyway, proving nothing).
    #[cfg(unix)]
    fn fake_home(tag: &str) -> PathBuf {
        let home = PathBuf::from("/var/tmp").join(format!("oxgraft-sbx-home-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        home.canonicalize().unwrap()
    }

    // SPEC-0006 AC360, AC362, AC364: the stores that exist are hidden at their
    // real path, a link's spelling kept for Seatbelt; workspace `.env` files
    // the walk met are hidden, a link to one at its target, while links that
    // lead nowhere or to a directory are skipped.
    #[cfg(unix)]
    #[test]
    fn credential_masks_resolve_stores_and_env_files() {
        let home = fake_home("masks");
        let ws = temp_ws("masks");
        std::fs::create_dir_all(home.join(".ssh")).unwrap();
        std::fs::create_dir_all(home.join("dotfiles/aws")).unwrap();
        std::os::unix::fs::symlink(home.join("dotfiles/aws"), home.join(".aws")).unwrap();
        std::fs::write(home.join(".netrc"), "machine x password y\n").unwrap();
        std::fs::create_dir_all(home.join(".docker")).unwrap();
        std::fs::write(home.join(".docker/config.json"), "{}").unwrap();
        std::fs::write(ws.join(".env"), "KEY=1\n").unwrap();
        std::fs::write(ws.join("real-secrets"), "KEY=2\n").unwrap();
        std::os::unix::fs::symlink(ws.join("real-secrets"), ws.join(".env.local")).unwrap();
        std::os::unix::fs::symlink(ws.join("missing"), ws.join(".env.gone")).unwrap();
        std::fs::create_dir_all(ws.join("venv")).unwrap();
        std::os::unix::fs::symlink(ws.join("venv"), ws.join(".env.venv")).unwrap();
        let roots = vec![ws.clone()];
        let env: Vec<PathBuf> = [".env", ".env.local", ".env.gone", ".env.venv"].iter().map(|n| ws.join(n)).collect();
        let m = credential_masks(&roots, &[], Some(&home), &env, &[]).unwrap();
        assert_eq!(m.dirs, vec![home.join(".ssh"), home.join("dotfiles/aws")]);
        assert_eq!(
            m.files,
            vec![home.join(".docker/config.json"), home.join(".netrc"), ws.join(".env"), ws.join("real-secrets")]
        );
        assert_eq!(m.aliases, vec![home.join(".aws"), ws.join(".env.local")]);
        let _ = std::fs::remove_dir_all(&home);
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0006 AC365: fail closed when a store can't be hidden.
    #[cfg(unix)]
    #[test]
    fn credential_masks_fail_closed() {
        let home = fake_home("masks-fail");
        let ws = temp_ws("masks-fail");
        let roots = vec![ws.clone()];
        assert!(credential_masks(&roots, &[], None, &[], &[]).unwrap_err().contains("HOME is not set"));
        assert!(credential_masks(&roots, &[], Some(Path::new("relative")), &[], &[]).is_err());
        // Nothing there: nothing to hide.
        assert_eq!(credential_masks(&roots, &[], Some(&home), &[], &[]).unwrap(), Masks::default());
        // A store that is a dangling link can't be resolved.
        std::os::unix::fs::symlink(home.join("nowhere"), home.join(".kube")).unwrap();
        let e = credential_masks(&roots, &[], Some(&home), &[], &[]).unwrap_err();
        assert!(e.contains(".kube") && e.contains("sandbox_hide_credentials"), "{e}");
        std::fs::remove_file(home.join(".kube")).unwrap();
        // A writable root inside a store would be hidden with it.
        std::fs::create_dir_all(home.join(".ssh/work")).unwrap();
        let inside = vec![home.join(".ssh/work")];
        let e = credential_masks(&inside, &[], Some(&home), &[], &[]).unwrap_err();
        assert!(e.contains("inside the credential store"), "{e}");
        let _ = std::fs::remove_dir_all(&home);
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0006 AC362: the nested-repository walk, which runs before every
    // sandboxed command, also lists the workspace's `.env` files, at any depth,
    // and not the templates or `.env` directories (virtualenvs).
    #[cfg(unix)]
    #[test]
    fn the_walk_finds_env_files() {
        let ws = temp_ws("walk-env");
        std::fs::create_dir_all(ws.join("app/config")).unwrap();
        std::fs::create_dir_all(ws.join(".env/bin")).unwrap();
        for f in [".env.local", "app/.env", "app/config/.env.production", "app/.env.example", "app/env"] {
            std::fs::write(ws.join(f), "x").unwrap();
        }
        let mut found = nested_git(&ws, NESTED_GIT_BUDGET).unwrap().env_files;
        found.sort();
        let want: Vec<PathBuf> =
            [".env.local", "app/.env", "app/config/.env.production"].iter().map(|f| ws.join(f)).collect();
        assert_eq!(found, want);
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0006 AC360: bubblewrap gets an empty read-only tmpfs over each
    // hidden directory and `/dev/null` over each hidden file, after the
    // read-only binds.
    #[test]
    fn bwrap_hides_masked_paths_last() {
        let ws = PathBuf::from("/w");
        let m = Masks {
            dirs: vec![PathBuf::from("/h/.ssh")],
            files: vec![PathBuf::from("/w/.env")],
            aliases: vec![PathBuf::from("/h/link")],
        };
        let args = bwrap_args(&ws, &[], &[PathBuf::from("/w/.git")], &[], &m, false, "true").unwrap();
        let ro = pos(&args, &["--ro-bind", "/w/.git", "/w/.git"]);
        let dir = pos(&args, &["--tmpfs", "/h/.ssh", "--remount-ro", "/h/.ssh"]);
        let file = pos(&args, &["--ro-bind", "/dev/null", "/w/.env"]);
        assert!(ro < dir && dir < file, "{args:?}");
        assert!(!args.iter().any(|a| a == "/h/link"), "{args:?}");
    }

    // SPEC-0006 AC363: Seatbelt denies the stores and `.env` names under each
    // root, then allows the templates again; the stores' denies come last,
    // so a template's allowance can't reopen one (AC378).
    #[test]
    fn seatbelt_denies_reading_masked_paths() {
        let m = Masks {
            dirs: vec![PathBuf::from("/Users/me/.ssh")],
            files: vec![PathBuf::from("/Users/me/.netrc")],
            aliases: vec![PathBuf::from("/Users/me/.aws")],
        };
        let rules = seatbelt_masks(&[PathBuf::from("/Users/me/my.app")], &m).unwrap();
        let stores = rules
            .find(
                "(deny file-read* (subpath \"/Users/me/.ssh\") (literal \"/Users/me/.netrc\") (literal \"/Users/me/.aws\"))",
            )
            .unwrap();
        let deny = rules.find("(deny file-read-data (regex \"^/Users/me/my\\\\.app/(.*/)?\\\\.[eE][nN][vV]").unwrap();
        let allow = rules
            .find("(allow file-read-data (regex \"^/Users/me/my\\\\.app/(.*/)?\\\\.[eE][nN][vV]\\\\.([eE][xX]")
            .unwrap();
        assert!(deny < allow && allow < stores, "{rules}");
    }

    // SPEC-0006 AC378 (review fix 5; unconfirmed for want of a Mac): under
    // Seatbelt a `.env` name can't be written either, so `mv .env x; cat x`
    // can't take the secret to a name the read rule doesn't match: writes
    // (rename, unlink, create) are denied by the same regex, under every
    // writable root and Seatbelt's temporary directories (where a command
    // could move a directory holding one). A hidden store is denied writes
    // too, and the directories between a writable root and a store inside
    // it can't be renamed. In the whole profile these rules come after the
    // writes allowed and before the read-only paths, so the templates'
    // write allowance can't reopen a protected path.
    // Unix only: the expected profile text uses `/` joins (Seatbelt is macOS).
    #[cfg(unix)]
    #[test]
    fn seatbelt_denies_moving_hidden_paths() {
        let ws = PathBuf::from("/Users/me/ws");
        let m = Masks {
            dirs: vec![PathBuf::from("/Users/me/.ssh")],
            files: vec![ws.join("deploy/kube/config"), ws.join(".env")],
            aliases: vec![ws.join("app/.env.local")],
        };
        let rules = seatbelt_masks(std::slice::from_ref(&ws), &m).unwrap();
        for base in ["/Users/me/ws", "/private/tmp", "/private/var/folders"] {
            let (secret, template) = env_regexes(Path::new(base)).unwrap();
            let q = |r: &str| r.replace('\\', "\\\\");
            let deny_read = format!("(deny file-read-data (regex \"{}\"))", q(&secret));
            let deny_write = format!("(deny file-write* (regex \"{}\"))", q(&secret));
            let allow_write = format!("(allow file-write* (regex \"{}\"))", q(&template));
            let at = |r: &str| rules.find(r).unwrap_or_else(|| panic!("{r} missing from {rules}"));
            assert!(at(&deny_read) < at(&allow_write) && at(&deny_write) < at(&allow_write), "{rules}");
        }
        let stores = "(subpath \"/Users/me/.ssh\") (literal \"/Users/me/ws/deploy/kube/config\") \
                      (literal \"/Users/me/ws/.env\") (literal \"/Users/me/ws/app/.env.local\")";
        assert!(rules.contains(&format!("(deny file-read* {stores})(deny file-write* {stores})")), "{rules}");
        // Only the store whose name the regexes don't follow pins its directories.
        assert!(
            rules.ends_with(
                "(deny file-write* (literal \"/Users/me/ws/deploy/kube\") (literal \"/Users/me/ws/deploy\"))"
            ),
            "{rules}"
        );
        let profile = seatbelt_profile(&ws, &[], &[ws.join(".git")], &[], false, &rules).unwrap();
        let (allowed, hidden, read_only) = (
            profile.find("(allow file-write* (subpath").unwrap(),
            profile.find(&rules).unwrap(),
            profile.find("(deny file-write* (subpath \"/Users/me/ws/.git\")").unwrap(),
        );
        assert!(allowed < hidden && hidden < read_only, "{profile}");
        assert!(!profile.contains("file-link"), "an operation older systems may not know: {profile}");
    }

    // SPEC-0006 AC379 (review fix 6): bubblewrap ([`is_env_secret`]) and
    // Seatbelt ([`env_regexes`]) agree on every name: a path is hidden under
    // Seatbelt when it matches the secret regex and not the template one.
    // Before the fix `.ENV.EXAMPLE` (a template) and `.env.` (no secret)
    // were denied by Seatbelt only.
    #[test]
    fn seatbelt_env_regexes_agree_with_is_env_secret() {
        let names = [
            ".env",
            ".ENV",
            ".Env",
            ".env.local",
            ".Env.Local",
            ".env.production",
            ".env.example.local",
            ".env.local.example",
            ".env.example",
            ".ENV.EXAMPLE",
            ".env.Sample",
            ".env.TEMPLATE",
            ".env.defaults",
            ".env.dist",
            ".env.schema",
            ".env.",
            ".env..",
            ".env.x",
            ".envrc",
            ".environment",
            "env",
            "x.env",
            "x.env.local",
            ".env.é",
            "dotenv",
        ];
        for root in ["/Users/me/ws", "/Users/me/my.app (1)", "/private/tmp"] {
            let (secret, template) = env_regexes(Path::new(root)).unwrap();
            let (secret, template) = (regex::Regex::new(&secret).unwrap(), regex::Regex::new(&template).unwrap());
            for name in names {
                for dir in ["", "a/", "a/b.c/"] {
                    let path = format!("{root}/{dir}{name}");
                    let hidden = secret.is_match(&path) && !template.is_match(&path);
                    assert_eq!(hidden, is_env_secret(std::ffi::OsStr::new(name)), "{path}");
                }
            }
            assert!(!secret.is_match(&format!("{root}x/.env")), "another root that starts the same");
            assert!(!secret.is_match(&format!("{root}/.env/inside")), "inside a `.env` directory");
        }
    }

    // SPEC-0006 AC384 (review fix 11): Seatbelt allows writes under its
    // temporary directories, and those are the paths `os_writable_paths`
    // gives hooks to pin (on macOS), so a hook script in `/tmp` is pinned
    // whatever `$TMPDIR` says.
    #[test]
    fn seatbelt_temp_dirs_are_the_ones_hooks_pin() {
        let profile = seatbelt_profile(Path::new("/w"), &[], &[], &[], false, "").unwrap();
        let allow = &profile[profile.find("(allow file-write*").unwrap()..];
        let subpaths: Vec<&str> =
            allow.split("(subpath \"").skip(1).map(|s| &s[..s.find('"').unwrap()]).take_while(|_| true).collect();
        let mut want = vec!["/w"];
        want.extend(SEATBELT_TEMP_DIRS);
        assert_eq!(subpaths, want, "{profile}");
        let pinned = os_writable_paths();
        if cfg!(target_os = "macos") {
            assert_eq!(pinned, SEATBELT_TEMP_DIRS.iter().map(PathBuf::from).collect::<Vec<_>>());
        } else {
            assert!(pinned.is_empty());
        }
    }

    // SPEC-0006 AC380 (review fix 11): stores moved by environment
    // variables are hidden as the home ones are: `XDG_CONFIG_HOME`'s `gh`
    // and `gcloud`, every `KUBECONFIG` entry, the AWS files, `DOCKER_CONFIG`'s
    // `config.json`, `GH_CONFIG_DIR`, `CLOUDSDK_CONFIG` and `GNUPGHOME`;
    // missing ones and empty values are skipped; a relative value, a store
    // that can't be resolved, or one holding a writable root fails closed.
    #[cfg(unix)]
    #[test]
    fn credential_masks_hide_moved_stores() {
        let home = fake_home("moved");
        let ws = temp_ws("moved");
        let d = fake_home("moved-stores");
        for dir in ["xdg/gh", "xdg/gcloud", "gh-dir", "cloudsdk", "docker", "gnupg"] {
            std::fs::create_dir_all(d.join(dir)).unwrap();
        }
        for file in ["kube-a", "kube-b", "aws-creds", "aws-config", "docker/config.json"] {
            std::fs::write(d.join(file), "secret").unwrap();
        }
        let roots = vec![ws.clone()];
        let s = |p: &str| std::ffi::OsString::from(d.join(p));
        let kube = format!(
            "{}::{}:{}",
            d.join("kube-a").display(),
            d.join("kube-missing").display(),
            d.join("kube-b").display()
        );
        let moved: Vec<(&str, std::ffi::OsString)> = vec![
            ("XDG_CONFIG_HOME", s("xdg")),
            ("GH_CONFIG_DIR", s("gh-dir")),
            ("CLOUDSDK_CONFIG", s("cloudsdk")),
            ("KUBECONFIG", kube.into()),
            ("AWS_SHARED_CREDENTIALS_FILE", s("aws-creds")),
            ("AWS_CONFIG_FILE", s("aws-config")),
            ("DOCKER_CONFIG", s("docker")),
            ("GNUPGHOME", s("gnupg")),
            ("AWS_CONFIG_FILE", std::ffi::OsString::new()),
        ];
        let m = credential_masks(&roots, &[], Some(&home), &[], &moved).unwrap();
        let dirs: Vec<PathBuf> =
            ["xdg/gcloud", "xdg/gh", "gh-dir", "cloudsdk", "gnupg"].iter().map(|p| d.join(p)).collect();
        let files: Vec<PathBuf> =
            ["kube-a", "kube-b", "aws-creds", "aws-config", "docker/config.json"].iter().map(|p| d.join(p)).collect();
        assert_eq!((m.dirs, m.files), (dirs, files));
        for (var, value, why) in
            [("KUBECONFIG", "relative/config", "not an absolute path"), ("GNUPGHOME", "gnupg", "not an absolute path")]
        {
            let e = credential_masks(&roots, &[], Some(&home), &[], &[(var, value.into())]).unwrap_err();
            assert!(e.contains(var) && e.contains(why) && e.contains("sandbox_hide_credentials"), "{e}");
        }
        std::os::unix::fs::symlink(d.join("nowhere"), d.join("dangling")).unwrap();
        let e = credential_masks(&roots, &[], Some(&home), &[], &[("AWS_CONFIG_FILE", s("dangling"))]).unwrap_err();
        assert!(e.contains("dangling") && e.contains("can't be resolved"), "{e}");
        let e = credential_masks(&[d.join("gnupg")], &[], Some(&home), &[], &[("GNUPGHOME", s("gnupg"))]).unwrap_err();
        assert!(e.contains("inside the credential store"), "{e}");
        // Not one of the variables: ignored.
        assert_eq!(credential_masks(&roots, &[], Some(&home), &[], &[("PATH", s("xdg"))]).unwrap(), Masks::default());
        for p in [&home, &ws, &d] {
            let _ = std::fs::remove_dir_all(p);
        }
    }

    // SPEC-0006 AC387 (review fix 8; unconfirmed for want of a Mac): under
    // Seatbelt the directories above a hidden store that a command could
    // rename are pinned in Seatbelt's temporary directories too, not only
    // in the writable roots, so `mv /tmp/kube /tmp/k2; cat /tmp/k2/config`
    // finds no store; a root inside a temporary directory is pinned as well.
    // Unix only: the expected profile text uses `/` joins (Seatbelt is macOS).
    #[cfg(unix)]
    #[test]
    fn seatbelt_pins_directories_above_stores_in_temp_dirs() {
        let m = Masks {
            dirs: vec![PathBuf::from("/private/var/folders/ab/T/gpg")],
            files: vec![PathBuf::from("/private/tmp/kube/config"), PathBuf::from("/Users/me/.netrc")],
            aliases: vec![],
        };
        let rules = seatbelt_masks(&[PathBuf::from("/Users/me/ws")], &m).unwrap();
        assert!(
            rules.ends_with(
                "(deny file-write* (literal \"/private/var/folders/ab/T\") (literal \"/private/var/folders/ab\") \
                 (literal \"/private/tmp/kube\"))"
            ),
            "{rules}"
        );
        assert!(!rules.contains("(literal \"/Users/me\")"), "not inside a writable root: {rules}");
        let m = Masks { files: vec![PathBuf::from("/private/tmp/ws/deploy/config")], ..Masks::default() };
        let rules = seatbelt_masks(&[PathBuf::from("/private/tmp/ws")], &m).unwrap();
        assert!(
            rules.ends_with("(deny file-write* (literal \"/private/tmp/ws/deploy\") (literal \"/private/tmp/ws\"))"),
            "{rules}"
        );
    }

    // SPEC-0006 AC391 (review fix 10; unconfirmed for want of a Mac): a
    // directory with a `.env` name (a virtualenv) is allowed again under
    // Seatbelt, as bubblewrap skips it: an allowance for `vnode-type
    // DIRECTORY` combined with the secret regex by `require-all`, right
    // after the denies, so a regular `.env` file stays unreadable and
    // can't be renamed, and if the filter never matched the names would
    // stay denied (fail closed). Stores are still denied after it.
    #[test]
    fn seatbelt_allows_env_directories_again() {
        let m = Masks { dirs: vec![PathBuf::from("/Users/me/.ssh")], ..Masks::default() };
        let rules = seatbelt_masks(&[PathBuf::from("/Users/me/ws")], &m).unwrap();
        for base in ["/Users/me/ws", "/private/tmp", "/private/var/folders"] {
            let (secret, template) = env_regexes(Path::new(base)).unwrap();
            let q = |r: &str| r.replace('\\', "\\\\");
            let deny = format!("(deny file-read-data (regex \"{0}\"))(deny file-write* (regex \"{0}\"))", q(&secret));
            let dir = format!("(require-all (regex \"{}\") (vnode-type DIRECTORY))", q(&secret));
            let allow = format!("(allow file-read-data {dir})(allow file-write* {dir})");
            let templates = format!("(allow file-read-data (regex \"{}\"))", q(&template));
            let at = |r: &str| rules.find(r).unwrap_or_else(|| panic!("{r} missing from {rules}"));
            assert_eq!(at(&deny) + deny.len(), at(&allow), "{rules}");
            assert!(at(&allow) < at(&templates), "{rules}");
        }
        assert!(!rules.contains("REGULAR-FILE"), "{rules}");
        let stores = rules.find("(deny file-read* (subpath \"/Users/me/.ssh\"))").unwrap();
        assert!(rules.rfind("vnode-type").unwrap() < stores, "{rules}");
    }

    // SPEC-0006 AC388, AC389, AC390 (review fixes 8, 9): git's
    // `credentials` under `~/.config/git` and `$XDG_CONFIG_HOME/git`,
    // `AZURE_CONFIG_DIR` and `NETRC` are hidden; a relative `NETRC` or
    // `AZURE_CONFIG_DIR` fails closed, and so does a relative
    // `XDG_CONFIG_HOME` (AC395, amending AC390: git and gh read it against
    // their working directory, which a command can change); a path the OS
    // sandbox makes writable (Seatbelt's temporary directories) inside a
    // store refuses as a writable root does.
    #[cfg(unix)]
    #[test]
    fn credential_masks_hide_git_azure_and_netrc_stores() {
        let home = fake_home("more");
        let ws = temp_ws("more");
        let d = fake_home("more-stores");
        std::fs::create_dir_all(home.join(".config/git")).unwrap();
        std::fs::write(home.join(".config/git/credentials"), "https://u:p@x\n").unwrap();
        std::fs::write(home.join(".config/git/config"), "[user]\n").unwrap();
        std::fs::create_dir_all(d.join("xdg/git")).unwrap();
        std::fs::create_dir_all(d.join("azure")).unwrap();
        std::fs::write(d.join("xdg/git/credentials"), "https://u:p@y\n").unwrap();
        std::fs::write(d.join("netrc"), "machine x password y\n").unwrap();
        let roots = vec![ws.clone()];
        let s = |p: &str| std::ffi::OsString::from(d.join(p));
        let moved: Vec<(&str, std::ffi::OsString)> =
            vec![("XDG_CONFIG_HOME", s("xdg")), ("AZURE_CONFIG_DIR", s("azure")), ("NETRC", s("netrc"))];
        let m = credential_masks(&roots, &[], Some(&home), &[], &moved).unwrap();
        assert_eq!(m.dirs, vec![d.join("azure")]);
        assert_eq!(m.files, vec![home.join(".config/git/credentials"), d.join("xdg/git/credentials"), d.join("netrc")]);
        // A relative value refuses, XDG_CONFIG_HOME's too (AC395): git and
        // gh would read `rel/x/git/credentials` under whatever directory the
        // command has moved to. An empty one is still unset.
        for var in ["XDG_CONFIG_HOME", "NETRC", "AZURE_CONFIG_DIR"] {
            for value in ["rel/x", ".", "./xdg"] {
                let e = credential_masks(&roots, &[], Some(&home), &[], &[(var, value.into())]).unwrap_err();
                assert!(e.contains(var) && e.contains("not an absolute path") && e.contains("can change"), "{e}");
            }
        }
        let m = credential_masks(&roots, &[], Some(&home), &[], &[("XDG_CONFIG_HOME", "".into())]).unwrap();
        assert_eq!(m.files, vec![home.join(".config/git/credentials")]);
        let e = credential_masks(&roots, &[d.join("azure/T")], Some(&home), &[], &[("AZURE_CONFIG_DIR", s("azure"))])
            .unwrap_err();
        assert!(e.contains("inside the credential store"), "{e}");
        for p in [&home, &ws, &d] {
            let _ = std::fs::remove_dir_all(p);
        }
    }

    // SPEC-0006 AC382 (review fix 11): a `.env` link in a loop no longer
    // refuses every sandboxed command; nothing can be read through it, so it
    // is skipped like a link that leads nowhere.
    #[cfg(unix)]
    #[test]
    fn a_looping_env_link_is_skipped() {
        let home = fake_home("loop");
        let ws = temp_ws("loop");
        std::os::unix::fs::symlink(".env.b", ws.join(".env.a")).unwrap();
        std::os::unix::fs::symlink(".env.a", ws.join(".env.b")).unwrap();
        std::os::unix::fs::symlink(".env", ws.join(".env")).unwrap();
        let env: Vec<PathBuf> = [".env", ".env.a", ".env.b"].iter().map(|n| ws.join(n)).collect();
        assert_eq!(credential_masks(std::slice::from_ref(&ws), &[], Some(&home), &env, &[]).unwrap(), Masks::default());
        let _ = std::fs::remove_dir_all(&home);
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0006 AC383 (review fix 11): `.env` files inside a directory
    // that looks like a git directory (a `HEAD` file and a `refs`
    // directory), which the walk keeps read-only whole without looking for
    // nested repositories in, are still found; a nested `.git` there is not
    // listed again.
    #[cfg(unix)]
    #[test]
    fn the_walk_finds_env_files_in_bare_looking_directories() {
        let ws = temp_ws("walk-bare-env");
        std::fs::create_dir_all(ws.join("proj/refs/heads")).unwrap();
        std::fs::create_dir_all(ws.join("proj/sub/.git")).unwrap();
        std::fs::write(ws.join("proj/HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(ws.join("proj/.env"), "x").unwrap();
        std::fs::write(ws.join("proj/sub/.env.local"), "x").unwrap();
        let found = nested_git(&ws, NESTED_GIT_BUDGET).unwrap();
        assert_eq!(found.read_only, [ws.join("proj")]);
        assert!(found.work_trees.is_empty(), "{found:?}");
        let mut env = found.env_files;
        env.sort();
        assert_eq!(env, [ws.join("proj/.env"), ws.join("proj/sub/.env.local")]);
        let _ = std::fs::remove_dir_all(&ws);
    }

    /// `script` run under bubblewrap with hiding on (`hide`), the fake
    /// `home` and `moved` stores; `None` (skipped) without bubblewrap.
    #[cfg(target_os = "linux")]
    fn run_hiding(
        script: &str,
        ws: &Path,
        home: &Path,
        moved: &[(&str, std::ffi::OsString)],
        hide: bool,
    ) -> Option<String> {
        run_hiding_with(script, ws, &[], home, moved, hide)
    }

    /// [`run_hiding`] with extra `writable` roots.
    #[cfg(target_os = "linux")]
    fn run_hiding_with(
        script: &str,
        ws: &Path,
        writable: &[String],
        home: &Path,
        moved: &[(&str, std::ffi::OsString)],
        hide: bool,
    ) -> Option<String> {
        let extras = Extras { scratch: None, home: Some(home), hide_credentials: hide, moved_stores: moved };
        let (mut c, mut held, _) = match confined_with(script, ws, writable, false, None, extras) {
            Ok(c) => c,
            Err(e) if e.contains("bwrap") || e.contains("bubblewrap") || e.contains("namespace") => {
                eprintln!("skipping: {e}");
                return None;
            }
            Err(e) => panic!("{e}"),
        };
        let out = held.output(c.current_dir(ws).stdin(std::process::Stdio::null())).unwrap();
        Some(format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
    }

    // SPEC-0006 AC380, AC385 with a real bubblewrap: stores that
    // `XDG_CONFIG_HOME`, `KUBECONFIG`, the AWS variables, `DOCKER_CONFIG`
    // and `GNUPGHOME` point to are hidden (their files can't be opened,
    // their directories are empty); with hiding off they read as before.
    // The stores are in a fake directory outside `/tmp` (bubblewrap's
    // private `/tmp` would hide them anyway, proving nothing); the real home
    // directory is never touched.
    #[cfg(target_os = "linux")]
    #[test]
    fn moved_credential_stores_are_hidden_in_bubblewrap_when_available() {
        let home = fake_home("bwrap-moved");
        let ws = temp_ws("hide-moved");
        let d = fake_home("bwrap-moved-stores");
        std::fs::create_dir_all(d.join("xdg/gh")).unwrap();
        std::fs::create_dir_all(d.join("gnupg")).unwrap();
        std::fs::create_dir_all(d.join("docker")).unwrap();
        std::fs::write(d.join("xdg/gh/hosts.yml"), "gh-secret\n").unwrap();
        std::fs::write(d.join("gnupg/key"), "gpg-secret\n").unwrap();
        std::fs::write(d.join("docker/config.json"), "docker-secret\n").unwrap();
        std::fs::write(d.join("kube"), "kube-secret\n").unwrap();
        std::fs::write(d.join("aws"), "aws-secret\n").unwrap();
        let s = |p: &str| std::ffi::OsString::from(d.join(p));
        let moved: Vec<(&str, std::ffi::OsString)> = vec![
            ("XDG_CONFIG_HOME", s("xdg")),
            ("GNUPGHOME", s("gnupg")),
            ("DOCKER_CONFIG", s("docker")),
            ("KUBECONFIG", format!("{}:{}", d.join("missing").display(), d.join("kube").display()).into()),
            ("AWS_SHARED_CREDENTIALS_FILE", s("aws")),
        ];
        let dd = d.display();
        let script = format!(
            "for f in xdg/gh/hosts.yml gnupg/key; do echo \"$f=[$(cat {dd}/$f 2>&1)]\"; done; \
             for f in docker/config.json kube aws; do echo \"$f=[$(cat {dd}/$f 2>/dev/null)]\"; done; \
             ls -A {dd}/gnupg; true"
        );
        let Some(open) = run_hiding(&script, &ws, &home, &moved, false) else { return };
        assert!(open.contains("kube=[kube-secret]") && open.contains("gnupg/key=[gpg-secret]"), "{open}");
        let hidden = run_hiding(&script, &ws, &home, &moved, true).unwrap();
        for f in ["docker/config.json", "kube", "aws"] {
            assert!(hidden.contains(&format!("{f}=[]")), "{f}: {hidden}");
        }
        for f in ["xdg/gh/hosts.yml", "gnupg/key"] {
            assert!(hidden.contains(&format!("{f}=[cat: ")) && hidden.contains("No such file"), "{f}: {hidden}");
        }
        assert!(!hidden.contains("secret"), "{hidden}");
        assert!(!hidden.contains("\nkey\n"), "the GnuPG directory lists as empty: {hidden}");
        assert_eq!(std::fs::read_to_string(d.join("kube")).unwrap(), "kube-secret\n");
        for p in [&home, &ws, &d] {
            let _ = std::fs::remove_dir_all(p);
        }
    }

    // SPEC-0006 AC392 (review fixes 8, 9) with a real bubblewrap: a store
    // in the host's `/tmp` is not visible at all (bubblewrap's `/tmp` is a
    // private tmpfs), with hiding off or on; a store inside a writable root
    // stays hidden after its directory is renamed (the `/dev/null` in its
    // place is a mount, which moves with the directory); and `NETRC`, `AZURE_CONFIG_DIR` and
    // `$XDG_CONFIG_HOME/git/credentials` are hidden. Fake stores only.
    #[cfg(target_os = "linux")]
    #[test]
    fn stores_in_tmp_and_renamed_directories_stay_hidden_in_bubblewrap_when_available() {
        let Ok(tmp) = Path::new("/tmp").canonicalize() else { return };
        let home = fake_home("bwrap-tmp");
        let ws = temp_ws("hide-tmp");
        let t = tmp.join(format!("oxgraft-sbx-tmpstore-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&t);
        std::fs::create_dir_all(t.join("kube")).unwrap();
        std::fs::write(t.join("kube/config"), "tmp-kube-secret\n").unwrap();
        let wr = fake_home("bwrap-tmp-wr");
        std::fs::create_dir_all(wr.join("kube")).unwrap();
        std::fs::write(wr.join("kube/config"), "wr-kube-secret\n").unwrap();
        let d = fake_home("bwrap-tmp-stores");
        std::fs::create_dir_all(d.join("xdg/git")).unwrap();
        std::fs::create_dir_all(d.join("azure")).unwrap();
        std::fs::write(d.join("xdg/git/credentials"), "https://u:git-secret@x\n").unwrap();
        std::fs::write(d.join("azure/token"), "azure-secret\n").unwrap();
        std::fs::write(d.join("netrc"), "machine x password netrc-secret\n").unwrap();
        let kube = format!("{}:{}", t.join("kube/config").display(), wr.join("kube/config").display());
        let s = |p: &str| std::ffi::OsString::from(d.join(p));
        let moved: Vec<(&str, std::ffi::OsString)> = vec![
            ("KUBECONFIG", kube.into()),
            ("XDG_CONFIG_HOME", s("xdg")),
            ("AZURE_CONFIG_DIR", s("azure")),
            ("NETRC", s("netrc")),
        ];
        let writable = vec![wr.display().to_string()];
        let (tt, ww, dd) = (t.display(), wr.display(), d.display());
        let reads = format!(
            "echo \"tmp=[$(cat {tt}/kube/config 2>&1)]\"; echo \"wr=[$(cat {ww}/kube/config)]\"; \
             echo \"git=[$(cat {dd}/xdg/git/credentials)]\"; echo \"netrc=[$(cat {dd}/netrc)]\"; \
             cat {dd}/azure/token 2>&1; true"
        );
        let Some(open) = run_hiding_with(&reads, &ws, &writable, &home, &moved, false) else { return };
        assert!(!open.contains("tmp-kube-secret"), "the host's /tmp is not visible: {open}");
        assert!(open.contains("tmp=[cat: ") && open.contains("No such file"), "{open}");
        assert!(open.contains("wr=[wr-kube-secret]") && open.contains("azure-secret"), "{open}");
        let moves = format!(
            "{reads}; mv {tt}/kube {tt}/k2 2>&1; echo \"tmp2=[$(cat {tt}/k2/config 2>&1)]\"; \
             mv {ww}/kube {ww}/k2 && echo \"wr2=[$(cat {ww}/k2/config 2>&1)]\"; true"
        );
        let hidden = run_hiding_with(&moves, &ws, &writable, &home, &moved, true).unwrap();
        assert!(!hidden.contains("secret"), "{hidden}");
        // `/dev/null` in their place reads as empty, or can't be opened
        // where the mount has `nodev` (as root here); never the secret.
        for f in ["wr", "git", "netrc", "tmp2"] {
            assert!(hidden.contains(&format!("{f}=[]")) || hidden.contains(&format!("{f}=[cat: ")), "{f}: {hidden}");
        }
        assert!(hidden.contains("wr2=["), "the rename inside the writable root worked: {hidden}");
        assert!(wr.join("k2/config").is_file(), "and moved the store on the host, still hidden inside");
        assert_eq!(std::fs::read_to_string(t.join("kube/config")).unwrap(), "tmp-kube-secret\n");
        for p in [&home, &ws, &t, &wr, &d] {
            let _ = std::fs::remove_dir_all(p);
        }
    }

    // SPEC-0006 AC382, AC383 with a real bubblewrap: a `.env` link in a
    // loop doesn't stop the command, and a `.env` inside a bare-looking
    // directory reads as empty.
    #[cfg(target_os = "linux")]
    #[test]
    fn loops_and_bare_looking_directories_under_bubblewrap_when_available() {
        let home = fake_home("bwrap-loop");
        let ws = temp_ws("hide-loop");
        std::os::unix::fs::symlink(".env", ws.join(".env")).unwrap();
        std::fs::create_dir_all(ws.join("proj/refs")).unwrap();
        std::fs::write(ws.join("proj/HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(ws.join("proj/.env"), "TOKEN=bare-secret\n").unwrap();
        let script = "echo \"bare=[$(cat proj/.env)]\"; mv proj/.env proj/x 2>/dev/null && echo MOVED; echo RAN";
        let Some(open) = run_hiding(script, &ws, &home, &[], false) else { return };
        assert!(open.contains("bare=[TOKEN=bare-secret]") && open.contains("RAN"), "{open}");
        let hidden = run_hiding(script, &ws, &home, &[], true).unwrap();
        assert!(hidden.contains("bare=[]") && hidden.contains("RAN"), "{hidden}");
        assert!(!hidden.contains("secret") && !hidden.contains("MOVED"), "{hidden}");
        let _ = std::fs::remove_dir_all(&home);
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0006 AC360-AC362, AC365 with a real bubblewrap: with hiding on,
    // `cat ~/.ssh/x` fails inside, the store is empty and read-only, a
    // credential file and the workspace `.env` (also through a link) read as
    // empty, and a template stays readable. With it off the same reads work.
    // The home directory is a fake one; the real `~/.ssh` is never touched.
    #[cfg(target_os = "linux")]
    #[test]
    fn credential_stores_are_hidden_in_bubblewrap_when_available() {
        let home = fake_home("bwrap");
        let ws = temp_ws("hide-creds");
        std::fs::create_dir_all(home.join(".ssh")).unwrap();
        std::fs::write(home.join(".ssh/x"), "PRIVATE KEY\n").unwrap();
        std::fs::write(home.join(".netrc"), "machine x password netrc-secret\n").unwrap();
        std::fs::write(ws.join(".env"), "TOKEN=env-secret\n").unwrap();
        std::fs::write(ws.join(".env.example"), "TOKEN=placeholder\n").unwrap();
        std::os::unix::fs::symlink(".env", ws.join("settings")).unwrap();
        let h = home.display();
        let script = format!(
            "HOME={h}; cat ~/.ssh/x && echo READ-KEY; ls -A ~/.ssh; touch ~/.ssh/new 2>/dev/null && echo WROTE; \
             echo \"netrc=[$(cat ~/.netrc)]\"; echo \"env=[$(cat .env)]\"; echo \"link=[$(cat settings)]\"; \
             cat .env.example; true"
        );
        let run = |hide: bool| {
            // Only where it is hidden: elsewhere it would remove the real file.
            let script =
                if hide { format!("{script}; rm .env 2>/dev/null && echo REMOVED; true") } else { script.clone() };
            let extras = Extras { scratch: None, home: Some(&home), hide_credentials: hide, moved_stores: &[] };
            let (mut c, mut held, _) = match confined_with(&script, &ws, &[], false, None, extras) {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("skipping: {e}");
                    return None;
                }
            };
            let out = held.output(c.current_dir(&ws).stdin(std::process::Stdio::null())).unwrap();
            Some(format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
        };
        let Some(open) = run(false) else { return };
        assert!(open.contains("PRIVATE KEY") && open.contains("READ-KEY"), "{open}");
        assert!(open.contains("netrc=[machine x password netrc-secret]"), "{open}");
        assert!(open.contains("env=[TOKEN=env-secret]"), "{open}");
        let hidden = run(true).unwrap();
        assert!(!hidden.contains("PRIVATE KEY") && !hidden.contains("READ-KEY"), "{hidden}");
        assert!(hidden.contains("No such file or directory"), "{hidden}");
        assert!(!hidden.contains("WROTE"), "{hidden}");
        assert!(hidden.contains("netrc=[]") && hidden.contains("env=[]") && hidden.contains("link=[]"), "{hidden}");
        assert!(hidden.contains("TOKEN=placeholder"), "{hidden}");
        assert!(!hidden.contains("secret"), "{hidden}");
        assert!(!hidden.contains("REMOVED"), "{hidden}");
        // Nothing changed outside: the real files are as they were.
        assert_eq!(std::fs::read_to_string(home.join(".ssh/x")).unwrap(), "PRIVATE KEY\n");
        assert_eq!(std::fs::read_to_string(ws.join(".env")).unwrap(), "TOKEN=env-secret\n");
        assert!(!home.join(".ssh/new").exists());
        let _ = std::fs::remove_dir_all(&home);
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0006 AC365: with hiding on, a store that can't be hidden refuses
    // the sandbox before anything runs.
    #[cfg(unix)]
    #[test]
    fn hiding_fails_closed_before_the_command_runs() {
        let home = fake_home("closed");
        let ws = temp_ws("hide-closed");
        std::os::unix::fs::symlink(home.join("nowhere"), home.join(".ssh")).unwrap();
        let extras = Extras { scratch: None, home: Some(&home), hide_credentials: true, moved_stores: &[] };
        let e = confined_with("touch ran", &ws, &[], false, None, extras).map(drop).unwrap_err();
        assert!(e.contains(".ssh") && e.contains("sandbox_hide_credentials"), "{e}");
        let extras = Extras { scratch: None, home: None, hide_credentials: true, moved_stores: &[] };
        assert!(confined_with("touch ran", &ws, &[], false, None, extras).is_err());
        assert!(!ws.join("ran").exists());
        let _ = std::fs::remove_dir_all(&home);
        let _ = std::fs::remove_dir_all(&ws);
    }

    // SPEC-0006 AC376: how long the git lookups take for the workspace's
    // repository alone and with 20 nested ones, each with an include, cold
    // (first lookup) and warm (the median of 20 more). Run by hand:
    // `cargo test -p oxgraft-tools --release -- --ignored --nocapture git_lookup_timings`.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "a measurement, not a check"]
    fn git_lookup_timings() {
        SETTLED_FOR.with(|s| s.set(Some(-1_000_000)));
        for nested in [0usize, 20] {
            let ws = temp_ws(&format!("timings-{nested}"));
            assert!(git_in(&ws, &["init", "-q"]) && git_in(&ws, &["config", "include.path", "../shared.inc"]));
            std::fs::write(ws.join("shared.inc"), "[user]\n\tname = x\n").unwrap();
            for i in 0..nested {
                let r = ws.join(format!("vendor/r{i:02}"));
                std::fs::create_dir_all(&r).unwrap();
                assert!(git_in(&r, &["init", "-q"]) && git_in(&r, &["config", "include.path", "../../../shared.inc"]));
            }
            let roots = writable_roots(&ws, &[]);
            let ro = read_only_paths(&roots);
            let time = || {
                let t = std::time::Instant::now();
                workspace_git(&ws, &roots, &ro).unwrap();
                t.elapsed().as_secs_f64() * 1000.0
            };
            let cold = time();
            let mut warm: Vec<f64> = (0..20).map(|_| time()).collect();
            warm.sort_by(f64::total_cmp);
            eprintln!("{} repositories: cold {cold:.1} ms, warm median {:.1} ms", nested + 1, warm[10]);
            let _ = std::fs::remove_dir_all(&ws);
        }
        SETTLED_FOR.with(|s| s.set(None));
    }

    #[cfg(windows)]
    #[test]
    fn unavailable_on_windows() {
        assert!(confined("echo", &std::env::temp_dir(), &[], false).is_err());
    }
}

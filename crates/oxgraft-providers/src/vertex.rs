//! Claude through Google Cloud Vertex AI (GRAFT-0183, SPEC-0001 AC70-AC79;
//! application-default credentials GRAFT-0187, AC93-AC96).
//!
//! `rawPredict` and `streamRawPredict` on
//! `projects/{project}/locations/{region}/publishers/anthropic/models/{model}`
//! take the Anthropic Messages body with `anthropic_version:
//! "vertex-2023-10-16"` and the model in the URL; the stream is the same
//! server-sent events as the Anthropic API. Auth is an OAuth access token from
//! the environment; else one refreshed from application-default credentials
//! of type `authorized_user` (`gcloud auth application-default login`); else
//! one from `gcloud auth print-access-token` (with a timeout). Fetched tokens
//! are cached and fetched again once after a 401.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use oxgraft_seams::{Completion, CompletionRequest, ErrorKind, Provider, ProviderError};
use serde_json::{Value, json};

use crate::anthropic::{StreamState, base_model_id, parse_response_as, platform_body};
use crate::http::{post_json, post_json_bytes, post_sse};
use crate::sigv4::uri_encode;

pub const ID: &str = "vertex";
const ANTHROPIC_VERSION: &str = "vertex-2023-10-16";
/// An example model string for `oxgraft models` and the docs.
pub const EXAMPLE: &str = "vertex/claude-sonnet-4-5@20250929";
/// gcloud tokens live an hour; fetch a new one well before.
const TOKEN_TTL: Duration = Duration::from_secs(45 * 60);
const TOKEN_COMMAND_TIMEOUT: Duration = Duration::from_secs(30);
/// Google's OAuth 2.0 token endpoint, where a refresh token is exchanged.
const GOOGLE_TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const TOKEN_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// The longest `expires_in` believed from the token endpoint, in seconds.
const MAX_ADC_TOKEN_SECS: u64 = 3600;
/// Name of the application-default credentials file in gcloud's config directory.
const ADC_FILE: &str = "application_default_credentials.json";

#[cfg(windows)]
const GCLOUD: &str = "gcloud.cmd";
#[cfg(not(windows))]
const GCLOUD: &str = "gcloud";

enum TokenSource {
    /// `GOOGLE_OAUTH_ACCESS_TOKEN` or `VERTEX_ACCESS_TOKEN`.
    Static(String),
    /// Application-default credentials of type `authorized_user`, whose
    /// refresh token is exchanged for access tokens (GRAFT-0187).
    AuthorizedUser(AuthorizedUser),
    /// A command that prints a token (`gcloud auth print-access-token`).
    /// With `recheck`, the program is a gcloud found by [`find_gcloud`] and
    /// is checked again before every run, against these untrusted roots,
    /// then its canonical file runs under this (link) path as argv[0].
    Command { program: PathBuf, args: Vec<String>, timeout: Duration, recheck: Option<Vec<PathBuf>> },
}

/// An `authorized_user` credentials file (`gcloud auth application-default
/// login`): an OAuth client and a refresh token for it.
struct AuthorizedUser {
    client_id: String,
    client_secret: String,
    refresh_token: String,
    /// The OAuth token endpoint (Google's; a local server in tests).
    token_url: String,
    /// The file it came from, named in errors.
    file: PathBuf,
}

pub struct Vertex {
    project: String,
    region: String,
    base_url: String,
    source: TokenSource,
    /// A fetched token and when it stops being used.
    cached: Mutex<Option<(String, Instant)>>,
    effort: Option<String>,
    thinking: bool,
}

impl std::fmt::Debug for Vertex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Vertex")
            .field("project", &self.project)
            .field("region", &self.region)
            .field("base_url", &self.base_url)
            .finish_non_exhaustive()
    }
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

fn config_error(message: impl Into<String>) -> ProviderError {
    ProviderError::new(ID, ErrorKind::Config, message)
}

fn no_token_error() -> ProviderError {
    config_error(
        "no Google access token: set GOOGLE_OAUTH_ACCESS_TOKEN (e.g. from `gcloud auth print-access-token`), or \
         run `gcloud auth application-default login`, or install the gcloud CLI and run `gcloud auth login`; \
         service-account key files are not read",
    )
}

/// Tokens fetched by running a command, so tool output can mask them like
/// keys from the environment (GRAFT-0145). The last few are kept.
static FETCHED_TOKENS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Secrets read from a credentials file (refresh token, client secret), kept
/// for masking as long as the process runs (GRAFT-0187).
static FILE_SECRETS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Access tokens this process fetched at run time (not from the environment),
/// and the secrets of the application-default credentials file it read.
pub fn fetched_tokens() -> Vec<String> {
    let mut all = FETCHED_TOKENS.lock().map(|t| t.clone()).unwrap_or_default();
    all.extend(FILE_SECRETS.lock().map(|t| t.clone()).unwrap_or_default());
    all
}

fn remember_file_secret(secret: &str) {
    if let Ok(mut secrets) = FILE_SECRETS.lock()
        && !secrets.iter().any(|s| s == secret)
    {
        secrets.push(secret.to_string());
    }
}

fn remember_token(token: &str) {
    if let Ok(mut tokens) = FETCHED_TOKENS.lock()
        && !tokens.iter().any(|t| t == token)
    {
        tokens.push(token.to_string());
        let excess = tokens.len().saturating_sub(4);
        tokens.drain(..excess);
    }
}

/// Directories searched for a trusted gcloud before `PATH`, and the system
/// directories the token command's `PATH` keeps (review fix S1, iteration 335).
#[cfg(unix)]
const SYSTEM_DIRS: &[&str] = &["/usr/local/bin", "/usr/bin", "/bin", "/opt/homebrew/bin", "/snap/bin"];
#[cfg(not(unix))]
const SYSTEM_DIRS: &[&str] = &[];

/// The user id of this process, from the owner of a file it creates (no
/// `unsafe` `getuid`). `None` if that fails: then only root-owned paths pass.
#[cfg(unix)]
fn current_uid() -> Option<u32> {
    use std::os::unix::fs::MetadataExt;
    static UID: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
    *UID.get_or_init(|| {
        let probe = std::env::temp_dir().join(format!(
            "oxgraft-uid-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos())
        ));
        let file = std::fs::OpenOptions::new().write(true).create_new(true).open(&probe).ok()?;
        let uid = file.metadata().ok().map(|m| m.uid());
        let _ = std::fs::remove_file(&probe);
        uid
    })
}

/// Whether `path` (a file or directory) can only be changed by root or this
/// user: owned by one of them and not group- or world-writable.
#[cfg(unix)]
fn owned_safely(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path).is_ok_and(|m| (m.uid() == 0 || Some(m.uid()) == current_uid()) && m.mode() & 0o022 == 0)
}

/// Windows has no owner and mode bits to read without new dependencies: only
/// the location checks apply there (SPEC-0001 AC86, review note 348): a
/// gcloud in a directory other users can write to is not refused.
#[cfg(not(unix))]
fn owned_safely(path: &Path) -> bool {
    path.exists()
}

/// Whether `dir` and every directory above it pass [`owned_safely`].
fn trusted_dir(dir: &Path) -> bool {
    dir.is_absolute() && dir.ancestors().all(owned_safely)
}

/// The canonical path of `path` if it is a gcloud that a sandboxed command
/// can't have planted or replaced (review fix S1, iteration 335; as GRAFT-0134
/// checks `bwrap`), or why not: an absolute path, not inside any `untrusted`
/// root (the workspace, checked through symlinks), and the file, its link's
/// directory and every directory above them owned by root or this user and
/// not group- or world-writable.
fn trusted_program(path: &Path, untrusted: &[PathBuf]) -> Result<PathBuf, String> {
    if !path.is_absolute() {
        return Err("relative or empty PATH entry".into());
    }
    let real = path.canonicalize().map_err(|e| format!("cannot be resolved: {e}"))?;
    let link_dir = path.parent().and_then(|p| p.canonicalize().ok());
    let inside = |p: &Path| untrusted.iter().any(|r| p.starts_with(r));
    if inside(&real) || link_dir.as_deref().is_some_and(inside) {
        return Err("inside the workspace".into());
    }
    if !owned_safely(&real) {
        return Err("the file can be modified by another user".into());
    }
    for dir in real.parent().into_iter().chain(link_dir.as_deref()) {
        if let Some(bad) = dir.ancestors().find(|d| !owned_safely(d)) {
            return Err(format!("{} can be modified by another user", bad.display()));
        }
    }
    Ok(real)
}

/// The roots a gcloud must not come from: the given ones (the workspace) and
/// the current directory, canonicalized where they exist.
fn untrusted_roots(given: &[PathBuf]) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = given.to_vec();
    roots.extend(std::env::current_dir().ok());
    roots.iter().map(|r| r.canonicalize().unwrap_or_else(|_| r.clone())).collect()
}

/// The first trusted gcloud among the system directories and `PATH` (review
/// fix S1, iteration 335). `Ok(None)` when none is installed; an error naming
/// each one found and why it was refused when every one is untrusted.
fn find_gcloud(
    system: &[&str],
    path_var: Option<&std::ffi::OsStr>,
    untrusted: &[PathBuf],
) -> Result<Option<PathBuf>, String> {
    let mut candidates: Vec<PathBuf> = system.iter().map(|d| Path::new(d).join(GCLOUD)).collect();
    if let Some(paths) = path_var {
        candidates.extend(std::env::split_paths(paths).map(|d| d.join(GCLOUD)));
    }
    let mut rejected: Vec<String> = Vec::new();
    // A relative candidate (from an empty or relative PATH entry) is looked
    // up against the current directory only to report it; it is never run.
    for c in candidates.into_iter().filter(|c| c.is_file()) {
        match trusted_program(&c, untrusted) {
            // The path as found, not its target: a link may dispatch on its
            // own name (snap). Each run checks it again (review fix 345).
            Ok(_) => return Ok(Some(c)),
            Err(why) => {
                let shown = format!("{} ({why})", c.display());
                if !rejected.contains(&shown) {
                    rejected.push(shown);
                }
            }
        }
    }
    if rejected.is_empty() {
        return Ok(None);
    }
    Err(format!(
        "the gcloud CLI was found only where a sandboxed command could have planted or replaced it, so it is not \
         run: {}; install it system-wide (e.g. /usr/bin/gcloud) or set GOOGLE_OAUTH_ACCESS_TOKEN (e.g. from \
         `gcloud auth print-access-token`)",
        rejected.join("; ")
    ))
}

/// Environment variables the token command keeps (review fix S1, iteration
/// 335): what gcloud and its Python need (home, locale, proxies and CA
/// bundles, `CLOUDSDK_*`), never API keys, cloud credentials or tokens.
fn kept_for_gcloud(name: &str) -> bool {
    const KEEP: &[&str] = &[
        "HOME",
        "USER",
        "LOGNAME",
        "LANG",
        "LANGUAGE",
        "TZ",
        "TMPDIR",
        "HTTPS_PROXY",
        "HTTP_PROXY",
        "NO_PROXY",
        "ALL_PROXY",
        "REQUESTS_CA_BUNDLE",
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
        "CURL_CA_BUNDLE",
        // Windows: what a .cmd and Python need to start.
        "SYSTEMROOT",
        "WINDIR",
        "COMSPEC",
        "PATHEXT",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "PROGRAMDATA",
        "PROGRAMFILES",
        "PROGRAMFILES(X86)",
        "TEMP",
        "TMP",
        "HOMEDRIVE",
        "HOMEPATH",
        "USERNAME",
    ];
    let upper = name.to_ascii_uppercase();
    KEEP.contains(&upper.as_str()) || upper.starts_with("LC_") || upper.starts_with("CLOUDSDK_")
}

/// The token command's environment: the kept variables from `vars` and a
/// `PATH` of trusted system directories plus the program's own directories
/// (gcloud runs the Python beside it, or one found on `PATH`).
fn token_command_env(
    vars: impl IntoIterator<Item = (OsString, OsString)>,
    program: &Path,
) -> Vec<(OsString, OsString)> {
    let mut env: Vec<(OsString, OsString)> =
        vars.into_iter().filter(|(k, _)| k.to_str().is_some_and(kept_for_gcloud)).collect();
    let mut dirs: Vec<PathBuf> = Vec::new();
    if program.is_absolute() {
        dirs.extend(program.parent().map(Path::to_path_buf));
        dirs.extend(program.canonicalize().ok().and_then(|p| p.parent().map(Path::to_path_buf)));
    }
    dirs.extend(SYSTEM_DIRS.iter().map(PathBuf::from));
    if cfg!(windows)
        && let Some(root) = std::env::var_os("SystemRoot")
    {
        dirs.push(PathBuf::from(&root).join("System32"));
        dirs.push(PathBuf::from(root));
    }
    let mut kept: Vec<PathBuf> = Vec::new();
    for d in dirs {
        if d.is_dir() && trusted_dir(&d) && !kept.contains(&d) {
            kept.push(d);
        }
    }
    if let Ok(path) = std::env::join_paths(&kept) {
        env.push(("PATH".into(), path));
    }
    env
}

/// Where the token command runs: the home directory, never the workspace.
fn token_command_dir() -> PathBuf {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
    match home {
        Some(h) if h.is_absolute() && h.is_dir() => h,
        _ if cfg!(windows) => std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from("C:\\"), PathBuf::from),
        _ => PathBuf::from("/"),
    }
}

/// Project ids and regions become parts of a URL: allow only their alphabets
/// (lowercase letters, digits, `-`; `.` and `:` for domain-scoped projects).
fn valid_name(value: &str, extra: &[u8]) -> bool {
    !value.is_empty()
        && value.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || extra.contains(&b))
}

/// What an application-default credentials file holds.
enum Adc {
    AuthorizedUser(AuthorizedUser),
    /// Another `type` (`service_account`, `external_account`, ...), named.
    Unsupported(String),
}

/// Read an application-default credentials file. Unreadable or invalid JSON,
/// and an `authorized_user` file missing a field, are errors; a `type` Oxgraft
/// can't use is [`Adc::Unsupported`]. Its secrets join the masked set.
fn read_adc(file: &Path, token_url: &str) -> Result<Adc, String> {
    let text = std::fs::read_to_string(file).map_err(|e| format!("{} cannot be read: {e}", file.display()))?;
    // serde_json's messages give a position, never the file's content.
    let v: Value =
        serde_json::from_str(&text).map_err(|e| format!("{} is not a credentials JSON file: {e}", file.display()))?;
    let kind = v.get("type").and_then(Value::as_str).unwrap_or("").to_string();
    if kind != "authorized_user" {
        let kind = if kind.is_empty() { "(no type)".to_string() } else { kind };
        return Ok(Adc::Unsupported(kind));
    }
    let field = |name: &str| {
        v.get(name)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .ok_or_else(|| format!("{} is an `authorized_user` credentials file without `{name}`", file.display()))
    };
    let (client_id, client_secret, refresh_token) =
        (field("client_id")?, field("client_secret")?, field("refresh_token")?);
    remember_file_secret(&refresh_token);
    remember_file_secret(&client_secret);
    Ok(Adc::AuthorizedUser(AuthorizedUser {
        client_id,
        client_secret,
        refresh_token,
        token_url: token_url.to_string(),
        file: file.to_path_buf(),
    }))
}

fn unsupported_adc_error(file: &Path, kind: &str) -> ProviderError {
    config_error(format!(
        "GOOGLE_APPLICATION_CREDENTIALS points to {}, a `{kind}` credentials file, which Oxgraft can't use (only \
         `authorized_user`, from `gcloud auth application-default login`); set GOOGLE_OAUTH_ACCESS_TOKEN (e.g. from \
         `gcloud auth print-access-token`), or unset GOOGLE_APPLICATION_CREDENTIALS to use the gcloud CLI (a \
         service account can be activated there with `gcloud auth activate-service-account`)",
        file.display()
    ))
}

/// The application-default credentials to use (GRAFT-0187, SPEC-0001 AC93,
/// AC94): `explicit` (`GOOGLE_APPLICATION_CREDENTIALS`) must be a usable
/// `authorized_user` file, or it is a configuration error (fail closed: never
/// quietly another identity). Without it, the `well_known` file is used if it
/// is one; a missing, unreadable or other-type well-known file is skipped, so
/// the gcloud CLI is tried next.
fn adc_source(
    explicit: Option<&Path>,
    well_known: Option<&Path>,
    token_url: &str,
) -> Result<Option<AuthorizedUser>, ProviderError> {
    if let Some(file) = explicit {
        return match read_adc(file, token_url) {
            Ok(Adc::AuthorizedUser(user)) => Ok(Some(user)),
            Ok(Adc::Unsupported(kind)) => Err(unsupported_adc_error(file, &kind)),
            Err(why) => Err(config_error(format!(
                "GOOGLE_APPLICATION_CREDENTIALS is set but {why}; point it at the file `gcloud auth \
                 application-default login` writes, or unset it"
            ))),
        };
    }
    match well_known.filter(|f| f.is_file()).map(|f| read_adc(f, token_url)) {
        Some(Ok(Adc::AuthorizedUser(user))) => Ok(Some(user)),
        _ => Ok(None),
    }
}

/// gcloud's well-known application-default credentials file:
/// `$CLOUDSDK_CONFIG/application_default_credentials.json`, else
/// `~/.config/gcloud/…` (Unix) or `%APPDATA%\gcloud\…` (Windows). Only an
/// absolute directory counts: a relative one would name the workspace.
fn well_known_adc_path(get: impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
    let dir = match get("CLOUDSDK_CONFIG") {
        Some(dir) => PathBuf::from(dir),
        None if cfg!(windows) => PathBuf::from(get("APPDATA")?).join("gcloud"),
        None => PathBuf::from(get("HOME")?).join(".config").join("gcloud"),
    };
    dir.is_absolute().then(|| dir.join(ADC_FILE))
}

/// Exchange the refresh token for an access token at the token endpoint
/// (form-encoded `grant_type=refresh_token`). Returns the token and how long
/// to use it: until shortly before `expires_in` runs out.
fn refresh_access_token(user: &AuthorizedUser) -> Result<(String, Duration), ProviderError> {
    let form = format!(
        "grant_type=refresh_token&client_id={}&client_secret={}&refresh_token={}",
        uri_encode(&user.client_id),
        uri_encode(&user.client_secret),
        uri_encode(&user.refresh_token)
    );
    let hint = format!(
        "the application-default credentials in {} may have expired or been revoked: run `gcloud auth \
         application-default login` again, or set GOOGLE_OAUTH_ACCESS_TOKEN",
        user.file.display()
    );
    let headers = [("content-type", "application/x-www-form-urlencoded".to_string())];
    let v =
        post_json_bytes(ID, &user.token_url, &headers, form.as_bytes(), TOKEN_REQUEST_TIMEOUT).map_err(|mut e| {
            // Network errors and 5xx stay transient (retried); the rest is auth.
            if e.kind != ErrorKind::Transient {
                e.kind = ErrorKind::Auth;
            }
            e.message = format!("could not get a Google access token: {} ({hint})", e.message);
            e
        })?;
    // One header-safe line: anything else would corrupt the request.
    let token = v
        .get("access_token")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|t| !t.is_empty() && t.bytes().all(|b| b.is_ascii_graphic()))
        .ok_or_else(|| {
            ProviderError::new(
                ID,
                ErrorKind::Auth,
                format!("the Google token endpoint did not return an access token ({hint})"),
            )
        })?;
    let expires_in = match v.get("expires_in") {
        Some(Value::String(s)) => s.trim().parse().ok(),
        Some(n) => n.as_u64(),
        None => None,
    }
    .unwrap_or(3600)
    // At most an hour (what Google issues for user credentials): a larger or
    // absurd value (u64::MAX) can't overflow the clock or pin a token
    // (review fix 354, SPEC-0001 AC99).
    .min(MAX_ADC_TOKEN_SECS);
    // Stop five minutes early (half the lifetime for short-lived tokens).
    let lifetime = expires_in - (expires_in / 2).min(300);
    Ok((token.to_string(), Duration::from_secs(lifetime)))
}

impl Vertex {
    /// Project: `ANTHROPIC_VERTEX_PROJECT_ID`, else `GOOGLE_CLOUD_PROJECT`.
    /// Region: `CLOUD_ML_REGION` (`global` or a region such as `us-east5`).
    /// Token: `GOOGLE_OAUTH_ACCESS_TOKEN` or `VERTEX_ACCESS_TOKEN`, else
    /// application-default credentials of type `authorized_user`
    /// (`GOOGLE_APPLICATION_CREDENTIALS`, else gcloud's well-known file),
    /// else `gcloud auth print-access-token`; fetched at the first request,
    /// not here (files are only read here). Endpoint:
    /// `ANTHROPIC_VERTEX_BASE_URL`, else Google's for the region.
    pub fn from_env(effort: Option<String>) -> Result<Self, ProviderError> {
        Self::from_env_in(effort, &[])
    }

    /// [`Vertex::from_env`], refusing a gcloud inside `untrusted` (the
    /// workspace) or the current directory (review fix S1, iteration 335).
    pub fn from_env_in(effort: Option<String>, untrusted: &[PathBuf]) -> Result<Self, ProviderError> {
        let project = env("ANTHROPIC_VERTEX_PROJECT_ID").or_else(|| env("GOOGLE_CLOUD_PROJECT")).ok_or_else(|| {
            config_error("no Google Cloud project: set ANTHROPIC_VERTEX_PROJECT_ID (or GOOGLE_CLOUD_PROJECT)")
        })?;
        let region = env("CLOUD_ML_REGION").ok_or_else(|| {
            config_error(
                "no Vertex AI region: set CLOUD_ML_REGION, e.g. `global` or `us-east5` (where the model is offered)",
            )
        })?;
        let explicit = env("GOOGLE_APPLICATION_CREDENTIALS").map(PathBuf::from);
        let source = match env("GOOGLE_OAUTH_ACCESS_TOKEN").or_else(|| env("VERTEX_ACCESS_TOKEN")) {
            Some(token) => TokenSource::Static(token),
            None => match adc_source(explicit.as_deref(), well_known_adc_path(env).as_deref(), GOOGLE_TOKEN_URL)? {
                Some(user) => TokenSource::AuthorizedUser(user),
                None => {
                    let roots = untrusted_roots(untrusted);
                    match find_gcloud(SYSTEM_DIRS, std::env::var_os("PATH").as_deref(), &roots).map_err(config_error)? {
                        Some(program) => TokenSource::Command {
                            program,
                            args: vec!["auth".into(), "print-access-token".into()],
                            timeout: TOKEN_COMMAND_TIMEOUT,
                            recheck: Some(roots),
                        },
                        None => return Err(no_token_error()),
                    }
                }
            },
        };
        let mut vertex = Self::build(&project, &region, env("ANTHROPIC_VERTEX_BASE_URL").as_deref(), source)?;
        vertex.effort = effort;
        Ok(vertex)
    }

    fn build(project: &str, region: &str, base_url: Option<&str>, source: TokenSource) -> Result<Self, ProviderError> {
        if !valid_name(project, b".:") {
            return Err(config_error(format!("`{project}` is not a Google Cloud project id")));
        }
        if !valid_name(region, b"") {
            return Err(config_error(format!("`{region}` is not a Vertex AI region (e.g. global, us-east5)")));
        }
        let base_url = match base_url {
            Some(url) if url.starts_with("https://") || url.starts_with("http://") => {
                url.trim_end_matches('/').to_string()
            }
            Some(url) => return Err(config_error(format!("Vertex endpoint `{url}` must start with https://"))),
            None if region == "global" => "https://aiplatform.googleapis.com".into(),
            None => format!("https://{region}-aiplatform.googleapis.com"),
        };
        Ok(Self {
            project: project.into(),
            region: region.into(),
            base_url,
            source,
            cached: Mutex::new(None),
            effort: None,
            thinking: true,
        })
    }

    /// Explicit construction with a fixed access token (tests, embedding).
    pub fn new(project: &str, region: &str, base_url: Option<&str>, token: &str) -> Result<Self, ProviderError> {
        Self::build(project, region, base_url, TokenSource::Static(token.into()))
    }

    /// Explicit construction with a command that prints an access token.
    pub fn with_token_command(
        project: &str,
        region: &str,
        base_url: Option<&str>,
        program: &str,
        args: &[&str],
        timeout: Duration,
    ) -> Result<Self, ProviderError> {
        let source = TokenSource::Command {
            program: program.into(),
            args: args.iter().map(|a| a.to_string()).collect(),
            timeout,
            recheck: None,
        };
        Self::build(project, region, base_url, source)
    }

    /// Explicit construction from an application-default credentials file of
    /// type `authorized_user`, refreshed at `token_url` (tests, embedding).
    /// Any other type is a configuration error, as for
    /// `GOOGLE_APPLICATION_CREDENTIALS`.
    pub fn with_credentials_file(
        project: &str,
        region: &str,
        base_url: Option<&str>,
        file: &Path,
        token_url: &str,
    ) -> Result<Self, ProviderError> {
        if !(token_url.starts_with("https://") || token_url.starts_with("http://")) {
            return Err(config_error(format!("token endpoint `{token_url}` must start with https://")));
        }
        let user = adc_source(Some(file), None, token_url)?.ok_or_else(no_token_error)?;
        Self::build(project, region, base_url, TokenSource::AuthorizedUser(user))
    }

    /// Turn adaptive thinking on or off (on by default for supporting models).
    pub fn with_thinking(mut self, on: bool) -> Self {
        self.thinking = on;
        self
    }

    pub fn with_effort(mut self, effort: Option<String>) -> Self {
        self.effort = effort;
        self
    }

    pub fn request_body(&self, req: &CompletionRequest) -> Value {
        platform_body(req, ID, ANTHROPIC_VERSION, self.thinking, self.effort.as_deref())
    }

    /// `{base}/v1/projects/{project}/locations/{region}/publishers/anthropic/models/{model}:{action}`.
    pub fn url(&self, model: &str, action: &str) -> String {
        format!(
            "{}/v1/projects/{}/locations/{}/publishers/anthropic/models/{}:{action}",
            self.base_url,
            self.project,
            self.region,
            uri_encode(model).replace("%40", "@")
        )
    }

    /// The access token: the fixed one, or a cached one fetched with the
    /// credentials file's refresh token or the command, kept until it is due
    /// to expire.
    fn token(&self) -> Result<String, ProviderError> {
        let (program, args, timeout, recheck) = match &self.source {
            TokenSource::Static(token) => return Ok(token.clone()),
            TokenSource::AuthorizedUser(user) => {
                let mut cached = self.cached.lock().unwrap_or_else(|e| e.into_inner());
                if let Some((token, until)) = cached.as_ref()
                    && Instant::now() < *until
                {
                    return Ok(token.clone());
                }
                let (token, lifetime) = refresh_access_token(user)?;
                remember_token(&token);
                // An overflow (not reachable after the cap) refreshes next time, never panics.
                let now = Instant::now();
                *cached = Some((token.clone(), now.checked_add(lifetime).unwrap_or(now)));
                return Ok(token);
            }
            TokenSource::Command { program, args, timeout, recheck } => (program, args, *timeout, recheck),
        };
        let mut cached = self.cached.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((token, until)) = cached.as_ref()
            && Instant::now() < *until
        {
            return Ok(token.clone());
        }
        // gcloud is checked again before each run: a directory above it may
        // have changed since the provider was built. The checked canonical
        // file is what runs (a link swapped later changes nothing), under the
        // name it was found by: snap's /snap/bin/gcloud is a link to
        // /usr/bin/snap, which picks the app from argv[0] (review fix 345).
        let (run, arg0) = match recheck {
            Some(roots) => {
                let real = trusted_program(program, roots).map_err(|why| {
                    config_error(format!(
                        "not running {}: {why}; reinstall the gcloud CLI system-wide or set GOOGLE_OAUTH_ACCESS_TOKEN",
                        program.display()
                    ))
                })?;
                (real, Some(program.as_path()))
            }
            None => (program.clone(), None),
        };
        let token = run_token_command(&run, arg0, args, timeout)?;
        remember_token(&token);
        *cached = Some((token.clone(), Instant::now() + TOKEN_TTL));
        Ok(token)
    }

    fn headers(&self, token: &str) -> Vec<(&'static str, String)> {
        vec![("authorization", format!("Bearer {token}")), ("content-type", "application/json; charset=utf-8".into())]
    }

    /// Run `call` with a token; after a 401 with a fetched token, fetch a new
    /// one and try once more (the cached one may have been revoked or expired).
    fn with_token<T>(&self, mut call: impl FnMut(&str) -> Result<T, ProviderError>) -> Result<T, ProviderError> {
        let token = self.token()?;
        match call(&token) {
            Err(e) if e.status == Some(401) && !matches!(self.source, TokenSource::Static(_)) => {
                *self.cached.lock().unwrap_or_else(|e| e.into_inner()) = None;
                let token = self.token()?;
                call(&token).map_err(|e| self.explain(e))
            }
            other => other.map_err(|e| self.explain(e)),
        }
    }

    /// Add what to check to auth and not-found failures.
    fn explain(&self, mut e: ProviderError) -> ProviderError {
        let hint = match (e.kind, e.status) {
            (ErrorKind::Auth, _) => format!(
                "check the access token (`gcloud auth login`; tokens expire after an hour), that project `{}` has \
                 the Vertex AI API enabled and the Claude model enabled in Model Garden",
                self.project
            ),
            (_, Some(404)) => format!(
                "check the model id (e.g. claude-sonnet-4-5@20250929) and that it is offered in region `{}` \
                 (CLOUD_ML_REGION)",
                self.region
            ),
            _ => return e,
        };
        e.message = format!("{} ({hint})", e.message);
        e
    }
}

/// Run the token command with a timeout; its trimmed stdout is the token.
/// It runs outside the workspace with a reduced environment: no secrets, and
/// a `PATH` of trusted directories only (review fix S1, iteration 335).
/// `arg0`, on Unix, is the name the program is started under (the link it was
/// found as); elsewhere it only names the command in messages.
fn run_token_command(
    program: &Path,
    arg0: Option<&Path>,
    args: &[String],
    timeout: Duration,
) -> Result<String, ProviderError> {
    let shown = format!("{} {}", arg0.unwrap_or(program).display(), args.join(" "));
    let auth_error = |message: String| ProviderError::new(ID, ErrorKind::Auth, message);
    let mut command = Command::new(program);
    #[cfg(unix)]
    if let Some(name) = arg0 {
        std::os::unix::process::CommandExt::arg0(&mut command, name);
    }
    let mut child = command
        .args(args)
        .env_clear()
        .envs(token_command_env(std::env::vars_os(), arg0.unwrap_or(program)))
        .current_dir(token_command_dir())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            config_error(format!(
                "could not run `{shown}` to get a Google access token: {e}; install the gcloud CLI or set \
                 GOOGLE_OAUTH_ACCESS_TOKEN"
            ))
        })?;
    // Read both pipes on threads so a chatty command can't block on a full pipe.
    let read = |pipe: Option<Box<dyn std::io::Read + Send>>| {
        std::thread::spawn(move || {
            let mut out = Vec::new();
            if let Some(mut pipe) = pipe {
                let _ = std::io::Read::read_to_end(&mut pipe, &mut out);
            }
            out
        })
    };
    let stdout = read(child.stdout.take().map(|p| Box::new(p) as Box<dyn std::io::Read + Send>));
    let stderr = read(child.stderr.take().map(|p| Box::new(p) as Box<dyn std::io::Read + Send>));
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(auth_error(format!(
                    "`{shown}` did not finish in {} s; run it yourself to check (it may be waiting for a login), \
                     or set GOOGLE_OAUTH_ACCESS_TOKEN",
                    timeout.as_secs_f64()
                )));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => return Err(auth_error(format!("`{shown}` failed: {e}"))),
        }
    };
    let stdout = String::from_utf8_lossy(&stdout.join().unwrap_or_default()).trim().to_string();
    let stderr =
        String::from_utf8_lossy(&stderr.join().unwrap_or_default()).trim().chars().take(500).collect::<String>();
    if !status.success() {
        return Err(auth_error(format!(
            "`{shown}` failed ({status}): {}; run `gcloud auth login`, or set GOOGLE_OAUTH_ACCESS_TOKEN",
            if stderr.is_empty() { "no message" } else { &stderr }
        )));
    }
    // One header-safe line: anything else would corrupt the request.
    if stdout.is_empty() || !stdout.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(auth_error(format!("`{shown}` did not print an access token")));
    }
    Ok(stdout)
}

impl Provider for Vertex {
    fn id(&self) -> &str {
        ID
    }

    fn accepts_images(&self, model: &str) -> bool {
        base_model_id(model).starts_with("claude-")
    }

    fn stream(&self, req: &CompletionRequest, on_text: &mut dyn FnMut(&str)) -> Result<Completion, ProviderError> {
        let mut body = self.request_body(req);
        body["stream"] = json!(true);
        let url = self.url(&req.model, "streamRawPredict");
        self.with_token(|token| {
            let mut state = StreamState::for_provider(ID);
            post_sse(ID, &url, &self.headers(token), &body, Duration::from_secs(600), &mut |_, data| {
                state.apply(data, on_text)
            })?;
            state.finish()
        })
    }

    fn complete(&self, req: &CompletionRequest) -> Result<Completion, ProviderError> {
        let body = self.request_body(req);
        let url = self.url(&req.model, "rawPredict");
        let v = self.with_token(|token| post_json(ID, &url, &self.headers(token), &body, Duration::from_secs(600)))?;
        parse_response_as(&v, ID)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxgraft_seams::{Block, Message, Role, ToolSpec};

    fn req(model: &str) -> CompletionRequest {
        CompletionRequest {
            model: model.into(),
            system: "sys".into(),
            messages: vec![Message::user("hi")],
            tools: vec![ToolSpec {
                name: "read".into(),
                description: "d".into(),
                input_schema: json!({"type": "object"}),
            }],
            max_tokens: 100,
            session_id: None,
        }
    }

    // GRAFT-0183, SPEC-0001 AC70: regional and global endpoints, the model in the URL.
    #[test]
    fn urls_name_project_region_and_model() {
        let v = Vertex::new("my-proj", "us-east5", None, "t").unwrap();
        assert_eq!(
            v.url("claude-sonnet-4-5@20250929", "rawPredict"),
            "https://us-east5-aiplatform.googleapis.com/v1/projects/my-proj/locations/us-east5/publishers/anthropic/\
             models/claude-sonnet-4-5@20250929:rawPredict"
        );
        let g = Vertex::new("my-proj", "global", None, "t").unwrap();
        assert!(g.url("claude-opus-4-6", "streamRawPredict").starts_with(
            "https://aiplatform.googleapis.com/v1/projects/my-proj/locations/global/publishers/anthropic/models/\
             claude-opus-4-6:streamRawPredict"
        ));
        assert!(g.url("../x?y", "rawPredict").contains("models/..%2Fx%3Fy:rawPredict"), "ids can't escape the path");
        assert!(Vertex::new("my-proj", "us-east5.evil.com/x", None, "t").is_err());
        assert!(Vertex::new("My Proj", "us-east5", None, "t").is_err());
        assert!(Vertex::new("example.com:proj", "us-east5", None, "t").is_ok(), "domain-scoped projects");
        assert!(Vertex::new("p", "global", Some("ftp://x"), "t").is_err());
        assert!(v.accepts_images("claude-sonnet-4-5@20250929"));
        assert!(!format!("{v:?}").contains("\"t\""), "Debug never shows the token");
    }

    // GRAFT-0183, SPEC-0001 AC71, AC78, AC79: the Vertex body; thinking from
    // another platform is not sent.
    #[test]
    fn request_body_has_the_vertex_shape() {
        let thinking = json!({"type": "thinking", "thinking": "", "signature": "sig"});
        let mut r = req("claude-opus-4-6@20260205");
        r.messages.push(Message::assistant(vec![
            Block::Opaque { provider: ID.into(), raw: thinking.clone() },
            Block::Opaque { provider: "bedrock".into(), raw: json!({"type": "thinking"}) },
            Block::text("ok"),
        ]));
        r.messages.push(Message { role: Role::User, content: vec![Block::text("more")] });
        let body = Vertex::new("p", "global", None, "t").unwrap().request_body(&r);
        assert_eq!(body["anthropic_version"], "vertex-2023-10-16");
        assert!(body.get("model").is_none() && body.get("fallbacks").is_none());
        assert_eq!(body["thinking"]["type"], "adaptive");
        assert_eq!(body["system"][0]["cache_control"]["type"], "ephemeral");
        assert_eq!(body["messages"][1]["content"], json!([thinking, {"type": "text", "text": "ok"}]));
        assert_eq!(body["messages"][2]["content"][0]["cache_control"]["type"], "ephemeral");
        let off = Vertex::new("p", "global", None, "t").unwrap().with_thinking(false).request_body(&r);
        assert!(off.get("thinking").is_none());
    }

    // GRAFT-0183, SPEC-0001 AC74: auth and not-found errors say what to check.
    #[test]
    fn errors_explain_what_to_check() {
        let v = Vertex::new("p", "us-east5", None, "t").unwrap();
        let mut e = ProviderError::new(ID, ErrorKind::Auth, "HTTP 403: Permission denied");
        e.status = Some(403);
        assert!(v.explain(e).message.contains("Model Garden"));
        let mut e = ProviderError::new(ID, ErrorKind::BadRequest, "HTTP 404: not found");
        e.status = Some(404);
        assert!(v.explain(e).message.contains("region `us-east5`"));
        let e = ProviderError::new(ID, ErrorKind::Transient, "HTTP 429");
        assert_eq!(v.explain(e).message, "HTTP 429");
    }

    // GRAFT-0183, SPEC-0001 AC73: the token command is run once and cached,
    // and a fetched token joins the masked secrets.
    #[cfg(unix)]
    #[test]
    fn token_command_output_is_cached_and_masked() {
        let dir = std::env::temp_dir().join(format!("oxgraft-vertex-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("calls");
        let script = format!("echo x >> '{}'; echo ' ya29.fetched-token-1234 '", log.display());
        let v =
            Vertex::with_token_command("p", "global", None, "sh", &["-c", &script], Duration::from_secs(10)).unwrap();
        assert_eq!(v.token().unwrap(), "ya29.fetched-token-1234");
        assert_eq!(v.token().unwrap(), "ya29.fetched-token-1234");
        assert_eq!(std::fs::read_to_string(&log).unwrap().lines().count(), 1, "cached");
        assert!(fetched_tokens().contains(&"ya29.fetched-token-1234".to_string()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    // GRAFT-0183, SPEC-0001 AC73: a hung, failing, silent or missing command
    // is a clear error, never a request without a token.
    #[cfg(unix)]
    #[test]
    fn token_command_failures_are_clear() {
        let run = |args: &[&str], timeout_ms: u64| {
            Vertex::with_token_command("p", "global", None, "sh", args, Duration::from_millis(timeout_ms))
                .unwrap()
                .token()
                .unwrap_err()
        };
        let started = Instant::now();
        let e = run(&["-c", "sleep 5"], 200);
        assert!(started.elapsed() < Duration::from_secs(3), "the timeout holds");
        assert!(e.message.contains("did not finish"), "{}", e.message);
        assert_eq!(e.kind, ErrorKind::Auth);
        let e = run(&["-c", "echo 'ERROR: (gcloud.auth.print-access-token) not logged in' >&2; exit 1"], 5000);
        assert!(e.message.contains("not logged in") && e.message.contains("gcloud auth login"), "{}", e.message);
        let e = run(&["-c", "true"], 5000);
        assert!(e.message.contains("did not print an access token"), "{}", e.message);
        let e = run(&["-c", "printf 'a\\nb'"], 5000);
        assert!(e.message.contains("did not print an access token"), "{}", e.message);
        let e = Vertex::with_token_command("p", "global", None, "/nonexistent/gcloud", &[], Duration::from_secs(1))
            .unwrap()
            .token()
            .unwrap_err();
        assert_eq!(e.kind, ErrorKind::Config);
        assert!(e.message.contains("GOOGLE_OAUTH_ACCESS_TOKEN"), "{}", e.message);
    }

    /// A scratch directory in a place only this user can write (beside the
    /// test binary), or `None` where that place isn't trusted on this machine.
    #[cfg(unix)]
    fn trusted_scratch(name: &str) -> Option<PathBuf> {
        let base = std::env::current_exe().ok()?.parent()?.join(format!("{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).ok()?;
        let base = base.canonicalize().ok()?;
        if trusted_dir(&base) { Some(base) } else { None }
    }

    #[cfg(unix)]
    fn plant(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        write_script(path, "echo HIJACKED-token");
    }

    /// Write an executable `#!/bin/sh` script with `body` at `path`.
    ///
    /// A child `sh` writes it, never this process. A write descriptor opened
    /// here is inherited by any child another test thread forks while it is
    /// open, and until that child execs, running the script fails with
    /// "Text file busy" (ETXTBSY). Writing elsewhere and renaming doesn't
    /// help: the busy count belongs to the file, not its name.
    #[cfg(unix)]
    fn write_script(path: &Path, body: &str) {
        let status = std::process::Command::new("/bin/sh")
            .args(["-c", "printf '#!/bin/sh\\n%s\\n' \"$2\" > \"$1\" && chmod 755 \"$1\"", "sh"])
            .arg(path)
            .arg(body)
            .status()
            .unwrap();
        assert!(status.success(), "could not write {}", path.display());
    }

    // Review fix S1 (iteration 335), SPEC-0001 AC80: a gcloud planted in the
    // workspace (an activated `.venv/bin`, a relative or empty PATH entry), in
    // a directory others can write, or reached through a link from either is
    // never chosen; a trusted one later on PATH is, by its canonical path.
    #[cfg(unix)]
    #[test]
    fn only_a_trusted_gcloud_is_found() {
        use std::os::unix::fs::PermissionsExt;
        let Some(base) = trusted_scratch("oxgraft-gcloud-find") else {
            eprintln!("skipped: the test binary's directory is not trusted here");
            return;
        };
        let ws = base.join("ws");
        let venv = ws.join(".venv/bin");
        plant(&venv.join("gcloud"));
        plant(&ws.join("gcloud"));
        let shared = base.join("shared");
        plant(&shared.join("gcloud"));
        std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o777)).unwrap();
        let good = base.join("sdk/bin");
        plant(&good.join("gcloud"));
        // A trusted-looking directory whose gcloud is a link into the workspace.
        let linked = base.join("linked");
        std::fs::create_dir_all(&linked).unwrap();
        std::os::unix::fs::symlink(venv.join("gcloud"), linked.join("gcloud")).unwrap();
        let roots = vec![ws.clone()];
        let path = |dirs: &[&Path]| std::env::join_paths(dirs).unwrap();

        let e = find_gcloud(&[], Some(&path(&[&venv, &shared, &linked])), &roots).unwrap_err();
        assert!(e.contains(".venv/bin/gcloud (inside the workspace)"), "{e}");
        assert!(e.contains("shared can be modified by another user"), "{e}");
        assert!(e.contains("linked/gcloud (inside the workspace)"), "{e}");
        assert!(e.contains("GOOGLE_OAUTH_ACCESS_TOKEN"), "{e}");
        let found = find_gcloud(&[], Some(&path(&[&venv, &shared, &linked, &good])), &roots).unwrap();
        assert_eq!(found, Some(good.join("gcloud")), "the trusted one, though later on PATH");
        assert_eq!(find_gcloud(&[], Some(&path(&[&base.join("none")])), &roots).unwrap(), None);
        // An empty or relative PATH entry is never trusted, whatever it holds.
        assert!(trusted_program(Path::new("gcloud"), &roots).unwrap_err().contains("relative"));
        assert!(trusted_program(Path::new("ws/gcloud"), &roots).is_err());
        // A link to the trusted gcloud placed in the workspace is refused too.
        std::os::unix::fs::symlink(good.join("gcloud"), ws.join("gc-link")).unwrap();
        assert!(trusted_program(&ws.join("gc-link"), &roots).unwrap_err().contains("workspace"));
        // A world-writable file is refused even in a trusted directory.
        plant(&good.join("loose"));
        std::fs::set_permissions(good.join("loose"), std::fs::Permissions::from_mode(0o777)).unwrap();
        assert!(trusted_program(&good.join("loose"), &roots).unwrap_err().contains("the file"));
        std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o755)).unwrap();
        let _ = std::fs::remove_dir_all(&base);
    }

    // Review fix 345, SPEC-0001 AC85: a gcloud reached through a link (snap's
    // /snap/bin/gcloud -> /usr/bin/snap, which dispatches on argv[0]) is run
    // as the link's path, though its trust is checked by the canonical one.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_linked_gcloud_runs_under_its_own_name() {
        let Some(base) = trusted_scratch("oxgraft-gcloud-arg0") else {
            eprintln!("skipped: the test binary's directory is not trusted here");
            return;
        };
        let shell = Path::new("/bin/sh");
        if trusted_program(shell, &[]).is_err() {
            eprintln!("skipped: /bin/sh is not trusted here");
            return;
        }
        let bin = base.join("snap/bin");
        std::fs::create_dir_all(&bin).unwrap();
        // `sh -c 'echo $0'` prints the name it was started under, as snap reads it.
        std::os::unix::fs::symlink(shell, bin.join("gcloud")).unwrap();
        let roots = vec![base.join("ws")];
        let found = find_gcloud(&[], Some(&std::env::join_paths([&bin]).unwrap()), &roots).unwrap().unwrap();
        assert_eq!(found, bin.join("gcloud"), "the link as found, not /bin/sh's target");
        let v = Vertex::build(
            "p",
            "global",
            None,
            TokenSource::Command {
                program: found.clone(),
                args: vec!["-c".into(), "echo $0".into()],
                timeout: Duration::from_secs(10),
                recheck: Some(roots.clone()),
            },
        )
        .unwrap();
        assert_eq!(v.token().unwrap(), found.display().to_string());
        // The link is still checked before each run: one moved into the
        // workspace is refused.
        std::fs::create_dir_all(base.join("ws")).unwrap();
        std::os::unix::fs::symlink(shell, base.join("ws/gcloud")).unwrap();
        assert!(trusted_program(&base.join("ws/gcloud"), &roots).unwrap_err().contains("workspace"));
        let _ = std::fs::remove_dir_all(&base);
    }

    // Review fix S1 (iteration 335), SPEC-0001 AC81: the token command gets
    // no secrets and a PATH of trusted directories only.
    #[cfg(unix)]
    #[test]
    fn the_token_command_environment_has_no_secrets() {
        let vars = [
            ("ANTHROPIC_API_KEY", "sk-ant-secret"),
            ("AWS_SECRET_ACCESS_KEY", "aws-secret"),
            ("AWS_ACCESS_KEY_ID", "AKIA"),
            ("GITHUB_TOKEN", "ghp_secret"),
            ("OPENAI_API_KEY", "sk-secret"),
            ("HOME", "/home/u"),
            ("CLOUDSDK_PYTHON", "/usr/bin/python3"),
            ("CLOUDSDK_CONFIG", "/home/u/.config/gcloud"),
            ("LC_ALL", "C.UTF-8"),
            ("LANG", "C.UTF-8"),
            ("HTTPS_PROXY", "http://proxy:3128"),
            ("PATH", ".::/home/u/proj/.venv/bin:/usr/bin"),
        ]
        .map(|(k, v)| (OsString::from(k), OsString::from(v)));
        let env = token_command_env(vars, Path::new("/usr/bin/gcloud"));
        let names: Vec<&str> = env.iter().filter_map(|(k, _)| k.to_str()).collect();
        for kept in ["HOME", "CLOUDSDK_PYTHON", "CLOUDSDK_CONFIG", "LC_ALL", "LANG", "HTTPS_PROXY", "PATH"] {
            assert!(names.contains(&kept), "{kept} kept: {names:?}");
        }
        for secret in
            ["ANTHROPIC_API_KEY", "AWS_SECRET_ACCESS_KEY", "AWS_ACCESS_KEY_ID", "GITHUB_TOKEN", "OPENAI_API_KEY"]
        {
            assert!(!names.contains(&secret), "{secret} removed");
        }
        let path = &env.iter().find(|(k, _)| k == "PATH").unwrap().1;
        for dir in std::env::split_paths(path) {
            assert!(dir.is_absolute() && !dir.starts_with("/home/u"), "{}", dir.display());
            assert!(trusted_dir(&dir), "{}", dir.display());
        }
        assert_eq!(names.iter().filter(|n| **n == "PATH").count(), 1);
    }

    // Review fix S1 (iteration 335), SPEC-0001 AC81: the command runs outside
    // the workspace (here the current directory) with the cleaned environment.
    #[cfg(unix)]
    #[test]
    fn the_token_command_runs_outside_the_workspace() {
        let script = "printf '%s|%s|%s' \"$(pwd)\" \"${CARGO_PKG_NAME:-gone}\" \"$PATH\" | tr -c '[:graph:]' _";
        let v = Vertex::with_token_command("p", "global", None, "/bin/sh", &["-c", script], Duration::from_secs(10))
            .unwrap();
        let out = v.token().unwrap();
        let mut parts = out.split('|');
        let dir = parts.next().unwrap();
        let cwd = std::env::current_dir().unwrap().canonicalize().unwrap();
        assert_ne!(Path::new(dir), cwd, "{out}");
        assert_eq!(parts.next(), Some("gone"), "variables outside the kept set are dropped: {out}");
        let path = parts.next().unwrap();
        assert!(path.split(':').all(|d| d.starts_with('/')), "{out}");
    }

    // Review fix S1 (iteration 335), SPEC-0001 AC80: gcloud is checked again
    // before every run, so one that became replaceable is not run.
    #[cfg(unix)]
    #[test]
    fn gcloud_is_rechecked_before_each_run() {
        use std::os::unix::fs::PermissionsExt;
        let Some(base) = trusted_scratch("oxgraft-gcloud-recheck") else {
            eprintln!("skipped: the test binary's directory is not trusted here");
            return;
        };
        let dir = base.join("bin");
        let program = dir.join("gcloud");
        std::fs::create_dir_all(&dir).unwrap();
        write_script(&program, "echo ya29.ok");
        let source = TokenSource::Command {
            program: program.clone(),
            args: vec![],
            timeout: Duration::from_secs(10),
            recheck: Some(vec![base.join("ws")]),
        };
        let v = Vertex::build("p", "global", None, source).unwrap();
        assert_eq!(v.token().unwrap(), "ya29.ok");
        *v.cached.lock().unwrap() = None;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o777)).unwrap();
        let e = v.token().unwrap_err();
        assert_eq!(e.kind, ErrorKind::Config);
        assert!(e.message.contains("can be modified by another user"), "{}", e.message);
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let _ = std::fs::remove_dir_all(&base);
    }

    fn adc_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("oxgraft-adc-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    // GRAFT-0187, SPEC-0001 AC93: gcloud's well-known file is under
    // CLOUDSDK_CONFIG, else ~/.config/gcloud (Unix) or %APPDATA%\gcloud
    // (Windows); a relative directory is never used.
    #[test]
    fn the_well_known_adc_file_follows_gcloud() {
        let vars = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| pairs.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string())
        };
        let abs = if cfg!(windows) { "C:\\cfg" } else { "/cfg" };
        let with_config = |dir: &str| {
            let dir = dir.to_string();
            well_known_adc_path(move |k: &str| (k == "CLOUDSDK_CONFIG").then(|| dir.clone()))
        };
        assert_eq!(with_config(abs), Some(Path::new(abs).join(ADC_FILE)));
        assert_eq!(with_config("rel/cfg"), None, "relative: would name the workspace");
        if cfg!(windows) {
            assert_eq!(
                well_known_adc_path(vars(&[("APPDATA", "C:\\Users\\u\\AppData\\Roaming"), ("HOME", "C:\\h")])),
                Some(Path::new("C:\\Users\\u\\AppData\\Roaming").join("gcloud").join(ADC_FILE))
            );
        } else {
            assert_eq!(
                well_known_adc_path(vars(&[("HOME", "/home/u"), ("APPDATA", "/x")])),
                Some(PathBuf::from("/home/u/.config/gcloud/application_default_credentials.json"))
            );
        }
        assert_eq!(well_known_adc_path(vars(&[])), None);
    }

    // GRAFT-0187, SPEC-0001 AC93, AC94, AC96: GOOGLE_APPLICATION_CREDENTIALS
    // must be a usable authorized_user file (else a configuration error
    // naming the problem, never a quiet fall-back); an unusable well-known
    // file is skipped so gcloud is tried. The file's secrets are masked.
    #[test]
    fn application_default_credentials_are_chosen_or_refused() {
        let dir = adc_dir("choose");
        let user = dir.join("user.json");
        let user_json = json!({"type": "authorized_user", "client_id": "cid.apps.googleusercontent.com",
               "client_secret": "adc-unit-client-secret", "refresh_token": "1//adc-unit-refresh"});
        std::fs::write(&user, user_json.to_string()).unwrap();
        let sa = dir.join("sa.json");
        std::fs::write(&sa, r#"{"type":"service_account","private_key":"-----BEGIN PRIVATE KEY-----x"}"#).unwrap();
        let ext = dir.join("ext.json");
        std::fs::write(&ext, r#"{"type":"external_account"}"#).unwrap();
        let junk = dir.join("junk.json");
        std::fs::write(&junk, "not json").unwrap();
        let partial = dir.join("partial.json");
        std::fs::write(&partial, r#"{"type":"authorized_user","client_id":"c","client_secret":"s"}"#).unwrap();
        let missing = dir.join("missing.json");
        let url = "http://127.0.0.1:9/token";

        let got = adc_source(Some(&user), None, url).unwrap().unwrap();
        assert_eq!(got.refresh_token, "1//adc-unit-refresh");
        assert_eq!(got.token_url, url);
        // The file's secrets join the masked set as soon as it is read.
        let masked = fetched_tokens();
        assert!(masked.contains(&"1//adc-unit-refresh".to_string()), "{masked:?}");
        assert!(masked.contains(&"adc-unit-client-secret".to_string()), "{masked:?}");

        for (file, wanted) in [
            (&sa, "`service_account`"),
            (&ext, "`external_account`"),
            (&junk, "not a credentials JSON file"),
            (&partial, "without `refresh_token`"),
            (&missing, "cannot be read"),
        ] {
            // Explicit: refused even with a usable well-known file.
            let e = adc_source(Some(file), Some(&user), url).err().unwrap();
            assert_eq!(e.kind, ErrorKind::Config);
            assert!(e.message.contains(wanted), "{}", e.message);
            assert!(e.message.contains("GOOGLE_APPLICATION_CREDENTIALS"), "{}", e.message);
            assert!(!e.message.contains("PRIVATE KEY"), "{}", e.message);
            // Well-known: skipped, gcloud is next.
            assert!(adc_source(None, Some(file), url).unwrap().is_none(), "{}", file.display());
        }
        let e = adc_source(Some(&sa), None, url).err().unwrap();
        assert!(e.message.contains("GOOGLE_OAUTH_ACCESS_TOKEN") && e.message.contains("gcloud"), "{}", e.message);
        assert!(adc_source(None, Some(&user), url).unwrap().is_some(), "a well-known authorized_user file is used");
        assert!(adc_source(None, None, url).unwrap().is_none());
        assert!(
            Vertex::with_credentials_file("p", "global", None, &user, "file:///etc/passwd").is_err(),
            "the token endpoint is http(s)"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

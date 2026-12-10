//! Extra request headers from a user-configured helper command
//! (GRAFT-0214, after Claude Code's `customHeadersHelper`; clean room from
//! its changelog). SPEC-0001 AC144–AC159.
//!
//! The helper prints `Name: value` lines (a gateway's short-lived token, for
//! example). Its headers are cached for a time to live, fetched again once
//! when the server answers 401 or 403, and added to every request of the
//! providers it is configured for. It runs without a shell: the setting is a
//! program and its arguments. Anything that goes wrong (it can't start, fails,
//! hangs past its timeout, prints nothing or a malformed line) fails the
//! request with an error that never quotes its output: a request is never
//! sent without the headers. Values of 8 or more characters (all but those of
//! a few known non-secret headers such as `anthropic-version`, unless they
//! look like a secret) are kept for masking tool output (GRAFT-0145,
//! with their words and encoded forms) and never appear in errors (a
//! server's error text that echoes one, even encoded, cut short or
//! case-changed, is masked); no value appears in events or `Debug` output. The helper runs in its
//! own process group, killed whole on timeout or failure; a process it leaves
//! running after exiting 0 is neither waited for nor killed, and costs no
//! thread here (Unix).

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use oxgraft_seams::{ErrorKind, ProviderError};

/// How long the helper may run before it is stopped and the request fails.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
/// How long fetched headers are reused when the setting gives no TTL.
pub const DEFAULT_TTL: Duration = Duration::from_secs(300);
/// The most output read from the helper; more is an error.
const MAX_OUTPUT: usize = 64 * 1024;
/// The most headers the helper may print.
const MAX_HEADERS: usize = 32;

/// Headers the helper may not set: they describe the message itself, and a
/// wrong one would corrupt the request rather than authenticate it.
const RESERVED: &[&str] = &[
    "host",
    "content-length",
    "content-type",
    "transfer-encoding",
    "connection",
    "keep-alive",
    "upgrade",
    "te",
    "trailer",
    "expect",
];

/// Provider ids that take helper headers: Anthropic and the OpenAI-compatible
/// presets. Bedrock signs its headers and Vertex fetches its own token, so a
/// helper there is refused when the config is read.
pub fn supported(provider: &str) -> bool {
    provider == crate::anthropic::ID || crate::openai::PRESETS.iter().any(|p| p.id == provider)
}

/// Every credential a helper printed in this process (see [`credential`]),
/// and the token after a `Bearer`-style scheme word, for masking tool output
/// (GRAFT-0145) and provider errors.
pub fn fetched_values() -> Vec<String> {
    FETCHED.lock().map(|v| v.clone()).unwrap_or_default()
}

static FETCHED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Parts of a header name that mark its value as a credential (compared
/// without case).
const CREDENTIAL_NAME_PARTS: &[&str] =
    &["key", "token", "secret", "auth", "session", "signature", "credential", "password", "cookie"];

/// Authentication scheme words: not secret themselves, the credential follows.
const SCHEMES: &[&str] = &[
    "bearer",
    "basic",
    "token",
    "digest",
    "negotiate",
    "ntlm",
    "apikey",
    "api-key",
    "key",
    "bot",
    "ssws",
    "splunk",
    "geniekey",
    "dpop",
    "mac",
    "oauth",
    "hoba",
    "mutual",
    "aws4-hmac-sha256",
];

fn scheme_word(w: &str) -> bool {
    SCHEMES.iter().any(|s| s.eq_ignore_ascii_case(w))
}

/// Header names known to carry no secret (compared without case): their
/// values are left readable in errors and tool output unless they look like
/// a secret anyway (SPEC-0001 AC159). Any name ending in `-version` is one
/// too.
const NON_SECRET_NAMES: &[&str] = &[
    "anthropic-version",
    "anthropic-beta",
    "openai-beta",
    "user-agent",
    "accept",
    "content-type",
    "x-org",
    "x-organization",
    "openai-organization",
    "openai-project",
    "x-request-id",
    "x-client-request-id",
];

fn non_secret_name(lower: &str) -> bool {
    NON_SECRET_NAMES.contains(&lower) || lower.ends_with("-version")
}

/// Whether a header is remembered for masking (SPEC-0001 AC157, AC159).
/// Failing closed, every value of 8 or more characters is, whatever its
/// name says (`X-Pwd`, `X-Passphrase`, `X-Access-Code` hold credentials as
/// well as `Authorization`), except under a known non-secret name
/// ([`NON_SECRET_NAMES`], `*-version`); a credential name
/// (`Authorization`, `Cookie`, a name containing `key`, `token`, `secret`,
/// `auth`, `session`, `signature`, `credential` or `password`) or a value
/// that looks like a secret ([`looks_secret`]) is remembered under any name.
/// So `X-Org: platform-engineering` and `anthropic-version: 2023-06-01`
/// stay readable.
fn credential(name: &str, value: &str) -> bool {
    let n = name.to_ascii_lowercase();
    CREDENTIAL_NAME_PARTS.iter().any(|p| n.contains(p))
        || looks_secret(value)
        || (!non_secret_name(&n) && value.trim().len() >= MIN_MASKED_LEN)
}

/// Whether `value` holds a long high-entropy run: 20 or more base64 or hex
/// characters (`A-Za-z0-9+/=-_`) with a part between `-`/`_` separators
/// that either mixes letters and digits over 8 or more characters, or mixes
/// cases (a quarter or more upper case) over 16 or more. Dates, versions and
/// hyphenated words (`prompt-caching-2024-07-31`, `platform-engineering`)
/// do not; random tokens, hex digests and UUIDs do.
fn looks_secret(value: &str) -> bool {
    let b64 = |c: char| c.is_ascii_alphanumeric() || "+/=-_".contains(c);
    value.split(|c: char| !b64(c)).filter(|run| run.len() >= 20).any(|run| {
        run.split(['-', '_']).any(|part| {
            let letters = part.chars().filter(char::is_ascii_alphabetic).count();
            let digits = part.chars().filter(char::is_ascii_digit).count();
            let upper = part.chars().filter(char::is_ascii_uppercase).count();
            (part.len() >= 8 && letters > 0 && digits > 0)
                || (part.len() >= 16 && upper * 4 >= letters && upper < letters)
        })
    })
}

fn remember(headers: &[(String, String)]) {
    let Ok(mut all) = FETCHED.lock() else { return };
    for (_, value) in headers.iter().filter(|(n, v)| credential(n, v)) {
        // `Bearer abc…` → also `abc…`: the scheme word itself is not secret.
        let mut parts = value.splitn(2, char::is_whitespace);
        let (scheme, token) = match (parts.next(), parts.next()) {
            (Some(scheme), Some(rest)) if scheme_word(scheme) && !rest.trim().is_empty() => (scheme, rest.trim()),
            _ => ("", value.split_whitespace().last().unwrap_or(value)),
        };
        let mut found = vec![value.clone(), token.to_string()];
        // `Basic dXNlcjpwYXNz` → also `user:pass` and its parts of 8 or
        // more characters, which a server may echo decoded (AC159). Only the
        // first colon separates them (RFC 7617): `svc:abcd:efgh1` is user
        // `svc` and password `abcd:efgh1` (review fix, iteration 918).
        if scheme.eq_ignore_ascii_case("basic")
            && let Some(plain) = base64_decoded(token)
        {
            found.extend(
                plain
                    .split_once(':')
                    .into_iter()
                    .flat_map(|(user, pass)| [user, pass])
                    .filter(|p| p.len() >= MIN_MASKED_LEN)
                    .map(str::to_string),
            );
            found.push(plain);
        }
        for v in found {
            if !all.contains(&v) {
                all.push(v);
            }
        }
    }
    // Keep the most recent ones: a long session refreshes many times.
    let excess = all.len().saturating_sub(64);
    all.drain(..excess);
}

/// `text` decoded from standard or URL-safe base64 (padding optional), if
/// it is that and decodes to printable ASCII.
fn base64_decoded(text: &str) -> Option<String> {
    let digits = text.trim_end_matches('=');
    let mut bits = 0u32;
    let mut n = 0;
    let mut out = Vec::with_capacity(digits.len() * 3 / 4);
    for b in digits.bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        };
        bits = (bits << 6) | u32::from(v);
        n += 6;
        if n >= 8 {
            n -= 8;
            out.push((bits >> n) as u8);
            bits &= (1 << n) - 1;
        }
    }
    let plain = String::from_utf8(out).ok()?;
    (!plain.is_empty() && plain.bytes().all(|b| b == b' ' || b.is_ascii_graphic())).then_some(plain)
}

struct Fetched {
    at: Instant,
    headers: Vec<(String, String)>,
}

/// `[provider] headers_command`: a program and its arguments whose output
/// becomes request headers for the listed providers.
pub struct HeadersCommand {
    argv: Vec<String>,
    providers: Vec<String>,
    ttl: Duration,
    timeout: Duration,
    /// Where the program must not come from (the workspace, the current
    /// directory): a sandboxed command could have planted or changed it.
    untrusted: Vec<PathBuf>,
    cache: Mutex<Option<Fetched>>,
}

/// Names the program and the providers only, never a header or value.
impl std::fmt::Debug for HeadersCommand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HeadersCommand")
            .field("program", &self.argv.first())
            .field("providers", &self.providers)
            .field("ttl", &self.ttl)
            .finish_non_exhaustive()
    }
}

fn auth_error(provider: &str, message: String) -> ProviderError {
    ProviderError::new(provider, ErrorKind::Auth, message)
}

impl HeadersCommand {
    /// `argv` is run as given, without a shell; `providers` are the provider
    /// ids whose requests get the headers; `ttl` zero runs it for every
    /// request. `workspace` (and the current directory) may not hold the
    /// program.
    pub fn new(
        argv: Vec<String>,
        providers: Vec<String>,
        ttl: Duration,
        workspace: Option<&Path>,
    ) -> Result<Self, ProviderError> {
        if argv.first().is_none_or(|p| p.trim().is_empty()) {
            return Err(ProviderError::new(
                "oxgraft",
                ErrorKind::Config,
                "`[provider] headers_command` needs a program: [\"/path/to/helper\", \"arg\", …]",
            ));
        }
        if let Some(bad) = providers.iter().find(|p| !supported(p)) {
            return Err(ProviderError::new(
                "oxgraft",
                ErrorKind::Config,
                format!(
                    "`[provider] headers_providers`: `{bad}` can't take helper headers (only anthropic and the \
                     OpenAI-compatible presets can)"
                ),
            ));
        }
        let mut untrusted: Vec<PathBuf> = workspace.map(Path::to_path_buf).into_iter().collect();
        untrusted.extend(std::env::current_dir().ok());
        // Keep each root both as given and resolved.
        let untrusted =
            untrusted.iter().flat_map(|r| [r.clone(), r.canonicalize().unwrap_or_else(|_| r.clone())]).collect();
        Ok(Self { argv, providers, ttl, timeout: DEFAULT_TIMEOUT, untrusted, cache: Mutex::new(None) })
    }

    /// Change the helper's timeout (tests; the setting uses [`DEFAULT_TIMEOUT`]).
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Whether requests to `provider` get the helper's headers.
    pub fn applies_to(&self, provider: &str) -> bool {
        self.providers.iter().any(|p| p == provider)
    }

    fn shown(&self) -> &str {
        self.argv.first().map_or("", String::as_str)
    }

    /// The headers: cached ones while younger than the TTL, else the
    /// helper's fresh output.
    fn current(&self, provider: &str) -> Result<Vec<(String, String)>, ProviderError> {
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(f) = cache.as_ref()
            && !self.ttl.is_zero()
            && f.at.elapsed() < self.ttl
        {
            return Ok(f.headers.clone());
        }
        *cache = None;
        let headers = self.run(provider)?;
        remember(&headers);
        *cache = Some(Fetched { at: Instant::now(), headers: headers.clone() });
        Ok(headers)
    }

    fn invalidate(&self) {
        *self.cache.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    /// The program to start: an absolute path, `~/…`, or a name found in an
    /// absolute `PATH` directory; never one inside the workspace or the
    /// current directory.
    fn program(&self, provider: &str) -> Result<PathBuf, ProviderError> {
        let name = self.shown();
        let refuse = |why: &str| {
            auth_error(provider, format!("`[provider] headers_command` program `{name}` is not run: {why}"))
        };
        let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
        let given = match name.strip_prefix("~/") {
            Some(rest) => home.ok_or_else(|| refuse("the home directory is not set"))?.join(rest),
            None => PathBuf::from(name),
        };
        // Compare the path as given and resolved; when the file itself does
        // not exist (yet), resolve its nearest existing ancestor, so a
        // symlinked prefix such as macOS `/var` -> `/private/var` can't hide
        // that it is inside the workspace.
        let inside = |p: &Path| {
            let mut forms = vec![p.to_path_buf()];
            let mut base = p.to_path_buf();
            let mut rest = PathBuf::new();
            loop {
                if let Ok(real) = base.canonicalize() {
                    forms.push(real.join(&rest));
                    break;
                }
                match (base.parent(), base.file_name()) {
                    (Some(parent), Some(file)) => {
                        rest = Path::new(file).join(&rest);
                        base = parent.to_path_buf();
                    }
                    _ => break,
                }
            }
            forms.iter().any(|f| self.untrusted.iter().any(|r| f.starts_with(r)))
        };
        if given.components().count() > 1 || given.is_absolute() {
            if !given.is_absolute() {
                return Err(refuse("give an absolute path, `~/…`, or a program name found on PATH"));
            }
            if inside(&given) {
                return Err(refuse("it is inside the workspace or the current directory"));
            }
            return Ok(given);
        }
        let names: Vec<String> = if cfg!(windows) {
            ["", ".exe", ".cmd", ".bat"].iter().map(|ext| format!("{name}{ext}")).collect()
        } else {
            vec![name.to_string()]
        };
        let path = std::env::var_os("PATH").unwrap_or_default();
        for dir in std::env::split_paths(&path).filter(|d| d.is_absolute()) {
            for n in &names {
                let candidate = dir.join(n);
                if candidate.is_file() && !inside(&candidate) {
                    return Ok(candidate);
                }
            }
        }
        Err(refuse("not found in an absolute PATH directory outside the workspace"))
    }

    /// Run the helper with its timeout and parse its output.
    fn run(&self, provider: &str) -> Result<Vec<(String, String)>, ProviderError> {
        let program = self.program(provider)?;
        let name = self.shown();
        let cwd = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
            .map(PathBuf::from)
            .filter(|h| h.is_absolute() && h.is_dir())
            .unwrap_or_else(std::env::temp_dir);
        let mut cmd = Command::new(&program);
        cmd.args(&self.argv[1..])
            .current_dir(cwd)
            .stdin(Stdio::null())
            // Its messages may hold secrets too: they are neither shown nor kept.
            .stderr(Stdio::null());
        // Its own process group, so a timeout stops what it started too (AC153).
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
            cmd.creation_flags(CREATE_NEW_PROCESS_GROUP);
        }
        let could_not_start = |e: std::io::Error| {
            auth_error(provider, format!("`[provider] headers_command` `{name}` could not start: {e}"))
        };
        let (mut child, mut out) = Output::spawn(cmd).map_err(could_not_start)?;
        let malformed = |why: String| {
            auth_error(provider, format!("`[provider] headers_command` `{name}` {why}; the request was not sent"))
        };
        let deadline = Instant::now() + self.timeout;
        let status = loop {
            if out.full() {
                kill_group(&mut child);
                return Err(malformed(parse(&out.buf).err().unwrap_or_default()));
            }
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if Instant::now() >= deadline => {
                    kill_group(&mut child);
                    return Err(auth_error(
                        provider,
                        format!(
                            "`[provider] headers_command` `{name}` did not finish in {} s; the request was not sent \
                             (run it yourself to check: it may be waiting for a login)",
                            self.timeout.as_secs_f64()
                        ),
                    ));
                }
                Ok(None) => {
                    out.pull(POLL);
                }
                Err(e) => {
                    kill_group(&mut child);
                    return Err(auth_error(provider, format!("`[provider] headers_command` `{name}` failed: {e}")));
                }
            }
        };
        if !status.success() {
            // Whatever it started goes with it (AC156). It is reaped, but a
            // process left in its group keeps the group id from being reused.
            kill_group(&mut child);
            return Err(auth_error(
                provider,
                format!(
                    "`[provider] headers_command` `{name}` failed ({status}); the request was not sent (its output \
                     is not shown: run it yourself to see why)"
                ),
            ));
        }
        // The helper has exited, so what it wrote is waiting to be read. A
        // process it left running may hold the output open: the output is
        // taken at end of file, once it ends in a newline and nothing more is
        // waiting, or after a short grace, whichever comes first (AC152, AC156).
        let grace = Instant::now() + OUTPUT_GRACE;
        while !out.eof && !out.full() {
            if !out.pull(POLL) && ((out.direct() && out.buf.ends_with(b"\n")) || Instant::now() >= grace) {
                break;
            }
        }
        parse(&out.buf).map_err(malformed)
    }
}

/// How long output is still read after the helper exited 0, for what is left
/// while a process it started keeps the output open.
const OUTPUT_GRACE: Duration = Duration::from_millis(250);
/// How long one wait for output (or for the helper to exit) lasts.
const POLL: Duration = Duration::from_millis(10);

/// The helper's output as it arrives (SPEC-0001 AC152, AC156). On Unix its
/// standard output is one end of a socket pair that this thread reads with a
/// timeout, so a process the helper leaves holding it open costs no thread
/// here. On Windows a reader thread passes the pipe's output on; it ends when
/// the pipe is closed.
struct Output {
    #[cfg(unix)]
    socket: std::os::unix::net::UnixStream,
    #[cfg(windows)]
    chunks: std::sync::mpsc::Receiver<Vec<u8>>,
    buf: Vec<u8>,
    eof: bool,
}

impl Output {
    #[cfg(unix)]
    fn spawn(mut cmd: Command) -> std::io::Result<(std::process::Child, Self)> {
        let (socket, theirs) = std::os::unix::net::UnixStream::pair()?;
        cmd.stdout(Stdio::from(std::os::fd::OwnedFd::from(theirs)));
        let child = cmd.spawn()?;
        // `cmd` holds the helper's end: drop it, or end of file never comes.
        drop(cmd);
        Ok((child, Self { socket, buf: Vec::new(), eof: false }))
    }

    #[cfg(windows)]
    fn spawn(mut cmd: Command) -> std::io::Result<(std::process::Child, Self)> {
        let mut child = cmd.stdout(Stdio::piped()).spawn()?;
        let (tx, chunks) = std::sync::mpsc::channel::<Vec<u8>>();
        let stdout = child.stdout.take();
        std::thread::spawn(move || {
            let Some(mut pipe) = stdout else { return };
            let mut total = 0usize;
            let mut chunk = [0u8; 8192];
            while total <= MAX_OUTPUT {
                match std::io::Read::read(&mut pipe, &mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        total += n;
                        if tx.send(chunk[..n].to_vec()).is_err() {
                            break;
                        }
                    }
                }
            }
        });
        Ok((child, Self { chunks, buf: Vec::new(), eof: false }))
    }

    /// Whether a read sees all the exited helper wrote without waiting
    /// (Unix); a reader thread may still be passing it on (Windows).
    fn direct(&self) -> bool {
        cfg!(unix)
    }

    /// More than the output limit arrived: no need to read on.
    fn full(&self) -> bool {
        self.buf.len() > MAX_OUTPUT
    }

    /// Wait at most `wait` for more output; whether any arrived.
    fn pull(&mut self, wait: Duration) -> bool {
        if self.eof || self.full() {
            std::thread::sleep(wait);
            return false;
        }
        #[cfg(unix)]
        {
            use std::io::{ErrorKind as Io, Read};
            let mut chunk = [0u8; 8192];
            if self.socket.set_read_timeout(Some(wait.max(Duration::from_millis(1)))).is_err() {
                self.eof = true;
                return false;
            }
            match self.socket.read(&mut chunk) {
                Ok(0) => self.eof = true,
                Ok(n) => {
                    self.buf.extend_from_slice(&chunk[..n]);
                    return true;
                }
                Err(e) if matches!(e.kind(), Io::WouldBlock | Io::TimedOut | Io::Interrupted) => {}
                Err(_) => self.eof = true,
            }
            false
        }
        #[cfg(windows)]
        {
            use std::sync::mpsc::RecvTimeoutError;
            match self.chunks.recv_timeout(wait) {
                Ok(chunk) => {
                    self.buf.extend_from_slice(&chunk);
                    true
                }
                Err(RecvTimeoutError::Timeout) => false,
                Err(RecvTimeoutError::Disconnected) => {
                    self.eof = true;
                    false
                }
            }
        }
    }
}

/// Stop a helper that is still running and everything it started: on Unix
/// its process group (it leads it and is not reaped yet, so the group id
/// can't have been reused), on Windows its process tree. Same pattern as the
/// tools crate's `kill_tree`, which this crate may not depend on.
fn kill_group(child: &mut std::process::Child) {
    #[cfg(unix)]
    {
        // A fixed system path, so a `kill` earlier on PATH can't stand in.
        let kill = ["/bin/kill", "/usr/bin/kill"].into_iter().find(|p| Path::new(p).is_file()).unwrap_or("kill");
        let _ = Command::new(kill)
            .args(["-s", "KILL", "--", &format!("-{}", child.id())])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(windows)]
    {
        let taskkill = std::env::var_os("SystemRoot")
            .map(|root| Path::new(&root).join("System32").join("taskkill.exe"))
            .filter(|p| p.is_file())
            .unwrap_or_else(|| "taskkill".into());
        let _ = Command::new(taskkill)
            .args(["/T", "/F", "/PID", &child.id().to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn token_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b)
}

/// `Name: value` lines (blank lines ignored) as headers. Errors say what is
/// wrong and on which line, never what the line holds.
fn parse(out: &[u8]) -> Result<Vec<(String, String)>, String> {
    if out.len() > MAX_OUTPUT {
        return Err(format!("printed more than {} KiB", MAX_OUTPUT / 1024));
    }
    let text = std::str::from_utf8(out).map_err(|_| "printed something that is not UTF-8 text".to_string())?;
    let mut headers: Vec<(String, String)> = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let n = i + 1;
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.trim().is_empty() {
            continue;
        }
        let Some((name, value)) = line.split_once(':') else {
            return Err(format!("printed line {n} without a `Name: value` form"));
        };
        if name.is_empty() || !name.bytes().all(token_char) {
            return Err(format!("printed line {n} whose header name is not a valid HTTP header name"));
        }
        let value = value.trim_matches([' ', '\t']);
        if value.is_empty() {
            return Err(format!("printed line {n} with an empty value"));
        }
        if !value.bytes().all(|b| b == b' ' || b == b'\t' || b.is_ascii_graphic()) {
            return Err(format!("printed line {n} whose value has control or non-ASCII characters"));
        }
        let lower = name.to_ascii_lowercase();
        if RESERVED.contains(&lower.as_str()) {
            return Err(format!("printed line {n} setting `{name}`, which describes the request itself"));
        }
        if headers.iter().any(|(k, _)| k.eq_ignore_ascii_case(name)) {
            return Err(format!("printed `{name}` twice (line {n})"));
        }
        headers.push((name.to_string(), value.to_string()));
    }
    if headers.is_empty() {
        return Err("printed no headers".into());
    }
    if headers.len() > MAX_HEADERS {
        return Err(format!("printed more than {MAX_HEADERS} headers"));
    }
    Ok(headers)
}

/// `base` with `extra` added; an extra header replaces a base one of the
/// same name (case-insensitive).
fn merge<'a>(base: &'a [(&'static str, String)], extra: &'a [(String, String)]) -> Vec<(&'a str, String)> {
    let mut out: Vec<(&str, String)> = base
        .iter()
        .filter(|(k, _)| !extra.iter().any(|(e, _)| e.eq_ignore_ascii_case(k)))
        .map(|(k, v)| (*k, v.clone()))
        .collect();
    out.extend(extra.iter().map(|(k, v)| (k.as_str(), v.clone())));
    out
}

/// What a masked value is replaced with: the same text core's tool-output
/// masking uses (GRAFT-0145).
const PLACEHOLDER: &str = "<secret-hidden>";
/// Shorter values are not masked, as in core: short strings occur in
/// ordinary text.
const MIN_MASKED_LEN: usize = 8;

/// Every form a fetched value may be printed in, for exact-match masking of
/// tool output (GRAFT-0145, SPEC-0001 AC155): each value and each of its
/// words (a `k1=…; k2=…` value), their standard and URL-safe base64
/// encodings (also as part of a longer encoded string, such as `user:token`
/// inside a `Basic` credential), JSON-escaped (`\/`) and percent-encoded.
/// Core drops forms shorter than its length floor.
pub fn secret_forms() -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for v in fetched_values() {
        let mut plain: Vec<String> = vec![v.clone()];
        plain.extend(words(&v).map(str::to_string));
        let mut forms = plain.clone();
        for p in &plain {
            forms.extend(base64_forms(p.as_bytes()));
            forms.push(p.replace('/', "\\/"));
            forms.push(percent_encoded(p, false));
            forms.push(percent_encoded(p, true));
        }
        for f in forms {
            if !out.contains(&f) {
                out.push(f);
            }
        }
    }
    out
}

/// The words of `value` long enough to be masked on their own.
/// A scheme word (`Negotiate`) is not one.
fn words(value: &str) -> impl Iterator<Item = &str> {
    value.split_whitespace().filter(|w| w.len() >= MIN_MASKED_LEN && !scheme_word(w))
}

/// `s` percent-encoded: every byte but an unreserved one as `%XX`.
fn percent_encoded(s: &str, lower: bool) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                (b as char).to_string()
            } else if lower {
                format!("%{b:02x}")
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

/// Unpadded base64 of `bytes`, standard or URL-safe alphabet.
fn base64(bytes: &[u8], url: bool) -> String {
    const STD: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(c.get(1).copied().unwrap_or(0)) << 8)
            | u32::from(c.get(2).copied().unwrap_or(0));
        for k in 0..=c.len() {
            let ch = STD[(n >> (18 - 6 * k)) as usize & 63];
            out.push(match (url, ch) {
                (true, b'+') => '-',
                (true, b'/') => '_',
                _ => ch as char,
            });
        }
    }
    out
}

/// The base64 text `bytes` show up as, in both alphabets and at the three
/// offsets they can start at inside a longer encoded string (characters that
/// depend on the neighbouring bytes dropped).
fn base64_forms(bytes: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    for url in [false, true] {
        out.push(base64(bytes, url));
        for (pad, skip) in [(1usize, 2usize), (2, 3)] {
            let mut shifted = vec![0u8; pad];
            shifted.extend_from_slice(bytes);
            let enc = base64(&shifted, url);
            let keep = if shifted.len() % 3 == 0 { enc.len() } else { enc.len() - 1 };
            if keep > skip + MIN_MASKED_LEN {
                out.push(enc[skip..keep].to_string());
            }
        }
    }
    out
}

/// One view of a text: each byte with the span of the original text it was
/// decoded from.
type Form = Vec<(u8, usize, usize)>;

fn hex_digit(b: u8) -> Option<u32> {
    (b as char).to_digit(16)
}

/// `form` with JSON string escapes undone (`\/`, `\\`, `\"`, and `\uXXXX`
/// for ASCII), so a value a server echoed inside JSON text matches.
fn json_unescaped(form: &[(u8, usize, usize)]) -> Form {
    let mut out = Vec::with_capacity(form.len());
    let mut i = 0;
    while i < form.len() {
        let (b, s, e) = form[i];
        if b == b'\\'
            && let Some(&(n, _, ne)) = form.get(i + 1)
        {
            if matches!(n, b'/' | b'\\' | b'"') {
                out.push((n, s, ne));
                i += 2;
                continue;
            }
            if n == b'u'
                && let Some(code) = form
                    .get(i + 2..i + 6)
                    .and_then(|h| h.iter().try_fold(0u32, |acc, &(d, _, _)| Some(acc * 16 + hex_digit(d)?)))
                && code < 0x80
            {
                out.push((code as u8, s, form[i + 5].2));
                i += 6;
                continue;
            }
        }
        out.push((b, s, e));
        i += 1;
    }
    out
}

/// `form` with `%XX` escapes of ASCII bytes decoded.
fn percent_decoded(form: &[(u8, usize, usize)]) -> Form {
    let mut out = Vec::with_capacity(form.len());
    let mut i = 0;
    while i < form.len() {
        let (b, s, e) = form[i];
        if b == b'%'
            && let (Some(&(h, _, _)), Some(&(l, _, le))) = (form.get(i + 1), form.get(i + 2))
            && let (Some(h), Some(l)) = (hex_digit(h), hex_digit(l))
            && h < 8
        {
            out.push(((h * 16 + l) as u8, s, le));
            i += 3;
            continue;
        }
        out.push((b, s, e));
        i += 1;
    }
    out
}

/// Characters a token (or its base64) is made of: a match is masked on to
/// the end of such a run, so an echo that changes the token's tail still
/// hides it.
fn run_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"-._~+/=".contains(&b)
}

/// `text` with every value a helper printed (see [`fetched_values`]) hidden
/// by [`PLACEHOLDER`] (SPEC-0001 AC154, AC155). The text is searched as
/// given, JSON-unescaped and percent-decoded (masking the original span),
/// ignoring ASCII case. Each word of [`MIN_MASKED_LEN`] or more characters
/// of a value, and each base64 form of a value or word, is a token: any
/// [`MIN_MASKED_LEN`] characters of it in a row (a cut-short echo, a
/// suffix) are masked as far as the text keeps matching it and then to the
/// end of the run of token characters. A value with spaces is also masked
/// whole. Overlapping or touching occurrences are masked as one.
fn mask(text: &str) -> String {
    let values: Vec<String> = fetched_values().into_iter().filter(|v| v.len() >= MIN_MASKED_LEN).collect();
    if values.is_empty() {
        return text.to_string();
    }
    // Helper values are ASCII (`parse`), so bytes are characters.
    let mut tokens: Vec<Vec<u8>> = Vec::new();
    let mut whole: Vec<Vec<u8>> = Vec::new();
    for v in &values {
        if v.contains([' ', '\t']) {
            whole.push(v.to_ascii_lowercase().into_bytes());
        }
        let mut forms: Vec<String> = words(v).map(str::to_string).collect();
        forms.extend(base64_forms(v.as_bytes()));
        for w in words(v) {
            forms.extend(base64_forms(w.as_bytes()));
        }
        for f in forms {
            let f = f.to_ascii_lowercase().into_bytes();
            if !tokens.contains(&f) {
                tokens.push(f);
            }
        }
    }
    // Every window of MIN_MASKED_LEN bytes of every token: where it starts.
    let mut windows: std::collections::HashMap<&[u8], Vec<(usize, usize)>> = std::collections::HashMap::new();
    for (t, tok) in tokens.iter().enumerate() {
        for q in 0..=tok.len().saturating_sub(MIN_MASKED_LEN) {
            if let Some(w) = tok.get(q..q + MIN_MASKED_LEN) {
                windows.entry(w).or_default().push((t, q));
            }
        }
    }
    let given: Form = text.bytes().enumerate().map(|(i, b)| (b, i, i + 1)).collect();
    let json = json_unescaped(&given);
    let mut forms = vec![percent_decoded(&given), percent_decoded(&json), json, given];
    forms.dedup();
    let mut spans: Vec<(usize, usize)> = Vec::new();
    for form in &forms {
        let lower: Vec<u8> = form.iter().map(|(b, _, _)| b.to_ascii_lowercase()).collect();
        // Where the run of token characters at each position ends, computed
        // once: extending a match to it is a lookup, so a text that repeats
        // a token many times in one run is masked in linear time (AC158).
        let mut run_end = vec![lower.len(); lower.len() + 1];
        for k in (0..lower.len()).rev() {
            run_end[k] = if run_char(lower[k]) { run_end[k + 1] } else { k };
        }
        // How far this form is masked already: a match that ends no further
        // adds nothing.
        let mut covered = 0;
        let mut mark = |from: usize, to: usize| spans.push((form[from].1, form[to - 1].2));
        for i in 0..lower.len().saturating_sub(MIN_MASKED_LEN - 1) {
            let Some(hits) = windows.get(&lower[i..i + MIN_MASKED_LEN]) else { continue };
            for &(t, q) in hits {
                let tok = &tokens[t];
                // Masked through its end already (a run that repeats the
                // token): nothing to look at.
                if i + (tok.len() - q) <= covered {
                    continue;
                }
                // Only from where the match starts: a later window of the
                // same match adds nothing.
                if i > 0 && q > 0 && lower[i - 1] == tok[q - 1] {
                    continue;
                }
                let mut end = i + MIN_MASKED_LEN;
                while end < lower.len() && q + (end - i) < tok.len() && lower[end] == tok[q + (end - i)] {
                    end += 1;
                }
                end = run_end[end];
                if end > covered {
                    covered = end;
                    mark(i, end);
                }
            }
        }
        for w in &whole {
            for i in (0..lower.len()).filter(|&i| lower[i..].starts_with(w)) {
                mark(i, i + w.len());
            }
        }
    }
    if spans.is_empty() {
        return text.to_string();
    }
    spans.sort_unstable();
    let mut runs: Vec<(usize, usize)> = Vec::with_capacity(spans.len());
    for (s, e) in spans {
        match runs.last_mut() {
            Some(last) if s <= last.1 => last.1 = last.1.max(e),
            _ => runs.push((s, e)),
        }
    }
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for (s, e) in runs {
        out.push_str(&text[at..s]);
        out.push_str(PLACEHOLDER);
        at = e;
    }
    out.push_str(&text[at..]);
    out
}

fn mask_error(mut e: ProviderError) -> ProviderError {
    e.message = mask(&e.message);
    e
}

/// The headers one request is sent with.
type Headers<'a> = &'a [(&'a str, String)];

/// Send a request with `base` headers and, when `helper` is set, its headers.
/// A 401 or 403 runs the helper again and repeats the request once, if
/// `may_retry` (nothing of a streamed answer was shown yet).
pub(crate) fn send<T>(
    helper: Option<&HeadersCommand>,
    provider: &str,
    base: &[(&'static str, String)],
    call: &mut dyn FnMut(Headers<'_>) -> Result<T, ProviderError>,
    may_retry: &dyn Fn() -> bool,
) -> Result<T, ProviderError> {
    let Some(helper) = helper else {
        let headers: Vec<(&str, String)> = base.iter().map(|(k, v)| (*k, v.clone())).collect();
        return call(&headers);
    };
    // A server may echo a header back in its error (a gateway quoting the
    // token in a 401 body): no fetched value leaves the provider (AC154).
    let mut call = |headers: Headers<'_>| call(headers).map_err(mask_error);
    let refused = |e: &ProviderError| matches!(e.status, Some(401 | 403));
    let extra = helper.current(provider)?;
    match call(&merge(base, &extra)) {
        Err(e) if refused(&e) && may_retry() => {
            helper.invalidate();
            let extra = helper.current(provider)?;
            call(&merge(base, &extra)).map_err(|mut e| {
                if refused(&e) {
                    helper.invalidate();
                    e.message = format!(
                        "{} (the headers from `[provider] headers_command` were fetched again and still refused)",
                        e.message
                    );
                }
                e
            })
        }
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // SPEC-0001 AC146: the output format; errors never quote the output.
    #[test]
    fn output_is_parsed_strictly() {
        let ok = parse(b"Authorization: Bearer tok-123\r\n\nX-Gateway-Team:  infra \n").unwrap();
        assert_eq!(
            ok,
            vec![
                ("Authorization".to_string(), "Bearer tok-123".to_string()),
                ("X-Gateway-Team".into(), "infra".into())
            ]
        );
        for (out, wanted) in [
            (&b""[..], "no headers"),
            (b"\n\n", "no headers"),
            (b"tok-secret-123", "line 1 without"),
            (b"A: 1\nBad Name: tok-secret-123", "line 2 whose header name"),
            (b"A:", "empty value"),
            (b"A: tok-secret-\x01", "control"),
            (b"A: tok-secret-\xc3\xa9", "control or non-ASCII"),
            (b"\xff", "not UTF-8"),
            (b"Content-Length: 5", "describes the request"),
            (b"Host: evil", "describes the request"),
            (b"A: 1\na: 2", "twice"),
        ] {
            let e = parse(out).unwrap_err();
            assert!(e.contains(wanted), "{e} for {:?}", String::from_utf8_lossy(out));
            assert!(!e.contains("tok-secret"), "{e}");
        }
        let many: String = (0..33).map(|i| format!("H{i}: v\n")).collect();
        assert!(parse(many.as_bytes()).unwrap_err().contains("more than 32"));
        assert!(parse(&vec![b'a'; MAX_OUTPUT + 1]).unwrap_err().contains("KiB"));
    }

    // SPEC-0001 AC147: helper headers replace same-named built-in ones.
    #[test]
    fn helper_headers_replace_built_in_ones() {
        let base = [("authorization", "Bearer env-key".to_string()), ("anthropic-version", "v".into())];
        let extra = [("Authorization".to_string(), "Bearer helper".to_string()), ("X-Team".into(), "a".into())];
        let merged = merge(&base, &extra);
        assert_eq!(
            merged,
            vec![
                ("anthropic-version", "v".to_string()),
                ("Authorization", "Bearer helper".into()),
                ("X-Team", "a".into())
            ]
        );
    }

    // SPEC-0001 AC145, AC150: the setting is checked, and Debug output names
    // the program, never a value.
    #[test]
    fn settings_are_checked_and_debug_shows_no_values() {
        let e = HeadersCommand::new(vec![], vec!["anthropic".into()], DEFAULT_TTL, None).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Config);
        for bad in ["bedrock", "vertex", "mock", "nope"] {
            let e = HeadersCommand::new(vec!["x".into()], vec![bad.into()], DEFAULT_TTL, None).unwrap_err();
            assert!(e.message.contains(bad), "{e}");
        }
        let h =
            HeadersCommand::new(vec!["helper".into(), "--secret-arg".into()], vec!["openai".into()], DEFAULT_TTL, None)
                .unwrap();
        assert!(h.applies_to("openai") && !h.applies_to("anthropic"));
        *h.cache.lock().unwrap() =
            Some(Fetched { at: Instant::now(), headers: vec![("A".into(), "tok-cached-999".into())] });
        let shown = format!("{h:?}");
        assert!(shown.contains("helper") && !shown.contains("tok-cached") && !shown.contains("secret-arg"), "{shown}");
    }

    // SPEC-0001 AC154: fetched values are masked in provider errors, whole,
    // overlapping, or (a token) cut short at the end of a shortened message;
    // a scheme word alone and short values are left alone.
    #[test]
    fn fetched_values_are_masked_in_errors() {
        remember(&[("Authorization".into(), "Bearer tok-mask-0123456789".into()), ("X-Team".into(), "infra".into())]);
        let e = mask_error(ProviderError::new(
            "anthropic",
            ErrorKind::Auth,
            "HTTP 401: bad Bearer token `Bearer tok-mask-0123456789` for infra; got tok-mask-0123",
        ));
        assert_eq!(e.message, "HTTP 401: bad Bearer token `<secret-hidden>` for infra; got <secret-hidden>");
        assert_eq!(mask("tok-mask"), "<secret-hidden>");
        assert_eq!(mask("tok-mas"), "tok-mas");
        assert_eq!(mask("nothing here"), "nothing here");
    }

    // SPEC-0001 AC155: encoded, case-changed, partial and spaced echoes of a
    // fetched value are masked whole; ordinary words are not.
    #[test]
    fn encoded_and_partial_echoes_are_masked() {
        let tok = "abcDEF12/xyz+QRSTuvw==";
        let odd = "zz?>?>?>tok-9876543210";
        remember(&[
            ("X-Tok".into(), tok.into()),
            ("X-Odd-Token".into(), odd.into()),
            ("X-Multi-Session".into(), "k1=aaaaBBBB1111; k2=ccccDDDD2222".into()),
        ]);
        let cases = [
            // JSON-escaped, URL-encoded (both cases of hex), case-changed.
            (r#"{"got":"abcDEF12\/xyz+QRSTuvw=="}"#, r#"{"got":"<secret-hidden>"}"#),
            (r#"{"got":"abcDEF12/xyz+QRSTuvw=="}"#, r#"{"got":"<secret-hidden>"}"#),
            ("t=abcDEF12%2Fxyz%2BQRSTuvw%3D%3D&x=1", "t=<secret-hidden>&x=1"),
            ("t=abcDEF12%2fxyz%2bQRSTuvw%3d%3d&x=1", "t=<secret-hidden>&x=1"),
            ("echo ABCDEF12/XYZ+qrstUVW== done", "echo <secret-hidden> done"),
            // A suffix only, a middle, and a prefix whose tail was changed.
            ("tail xyz+QRSTuvw== end", "tail <secret-hidden> end"),
            ("mid F12/xyz+QRS end", "mid <secret-hidden> end"),
            ("got abcDEF12-changed+tail== end", "got <secret-hidden> end"),
            // Standard and URL-safe base64 of the value, alone or inside a longer string.
            ("b64 YWJjREVGMTIveHl6K1FSU1R1dnc9PQ== end", "b64 <secret-hidden> end"),
            ("b64 eno/Pj8+Pz50b2stOTg3NjU0MzIxMA== end", "b64 <secret-hidden> end"),
            ("b64 eno_Pj8-Pz50b2stOTg3NjU0MzIxMA end", "b64 <secret-hidden> end"),
            ("Basic dXNlcjp6ej8+Pz4/PnRvay05ODc2NTQzMjEw", "Basic dXNlcjp<secret-hidden>"),
            ("x YWJ6ej8-Pz4_PnRvay05ODc2NTQzMjEw", "x YWJ<secret-hidden>"),
            // Each word of a spaced value, and the value whole.
            ("only k2=ccccDDDD2222 here", "only <secret-hidden> here"),
            ("only k1=aaaaBBBB1111; here", "only <secret-hidden> here"),
            ("all k1=aaaaBBBB1111; k2=ccccDDDD2222.", "all <secret-hidden>"),
            // Fewer than 8 characters of a value, and ordinary text, stay.
            ("short abcDEF1 xyz+QRS", "short abcDEF1 xyz+QRS"),
            ("plain words, 100% fine \\/ ok", "plain words, 100% fine \\/ ok"),
        ];
        for (text, wanted) in cases {
            assert_eq!(mask(text), wanted, "{text}");
        }
        // The same forms are offered to tool-output masking, which matches exactly.
        let forms = secret_forms();
        for f in [
            tok,
            r"abcDEF12\/xyz+QRSTuvw==",
            "abcDEF12%2Fxyz%2BQRSTuvw%3D%3D",
            "abcDEF12%2fxyz%2bqrstuvw%3d%3d".replace("qrstuvw", "QRSTuvw").as_str(),
            "YWJjREVGMTIveHl6K1FSU1R1dnc9PQ",
            "eno_Pj8-Pz50b2stOTg3NjU0MzIxMA",
            "k2=ccccDDDD2222",
        ] {
            assert!(forms.iter().any(|v| v == f), "{f} missing");
        }
        assert!(forms.iter().any(|v| "dXNlcjp6ej8+Pz4/PnRvay05ODc2NTQzMjEw".contains(v.as_str()) && v.len() > 20));
    }

    // SPEC-0001 AC157, AC159: known non-secret headers are not remembered
    // for masking, so ordinary words, dates and URLs in error text stay; credential
    // names and a high-entropy value under any name are still masked in
    // every AC155 form.
    #[test]
    fn only_credential_headers_are_masked() {
        let bearer = "tok/ac157+Bearer0123456789";
        let api_key = "sk-ac157/apikey-abcdefgh12345";
        let opaque = "Zq8xR2mK9vT4/wL7pN3sB5";
        remember(&[
            ("X-Org".into(), "platform-engineering".into()),
            ("anthropic-version".into(), "2023-06-01".into()),
            ("anthropic-beta".into(), "prompt-caching-2024-07-31".into()),
            ("Authorization".into(), format!("Negotiate {bearer}")),
            ("X-Api-Key".into(), api_key.into()),
            ("X-Request-Tag".into(), opaque.into()),
        ]);
        let plain = "GET https://gw.example/platform-engineering/v1 on 2023-06-01 failed: \
                     prompt-caching-2024-07-31 unsupported (negotiate failed)";
        assert_eq!(mask(plain), plain);
        let values = fetched_values();
        let forms = secret_forms();
        for ordinary in ["platform-engineering", "2023-06-01", "prompt-caching-2024-07-31"] {
            assert!(!values.iter().any(|v| v.contains(ordinary)), "{ordinary} remembered");
            assert!(!forms.iter().any(|v| v.contains(ordinary)), "{ordinary} offered to tool-output masking");
        }
        assert!(!forms.iter().any(|v| v == "Negotiate"), "the scheme word is not a secret");
        for secret in [bearer, api_key, opaque] {
            assert!(forms.iter().any(|v| v == secret), "{secret} missing from tool-output forms");
            for form in [
                secret.to_string(),
                secret.replace('/', "\\/"),
                percent_encoded(secret, false),
                secret.to_ascii_uppercase(),
                secret[5..].to_string(),
                base64(secret.as_bytes(), false),
                base64(secret.as_bytes(), true),
            ] {
                assert_eq!(mask(&format!("got {form} here")), "got <secret-hidden> here", "{secret} as {form}");
            }
        }
        assert_eq!(mask(&format!("bad `Negotiate {bearer}`")), "bad `<secret-hidden>`");
    }

    // SPEC-0001 AC159: failing closed, a credential under a neutral name is
    // masked whatever its characters; only known non-secret names are left
    // readable, and even they not when the value looks like a secret. A
    // `Basic` credential is masked decoded too.
    #[test]
    fn neutral_names_are_masked_unless_known_non_secret() {
        let neutral = [
            ("X-Pwd", "hunter2hunter2"),
            ("X-Gateway-Pass", "CorrectHorseBatteryStaple"),
            ("X-Passphrase", "zebra-violin-orbit-carpet"),
            ("X-Access-Code", "7Hq2pLx9Wz"),
            ("X-Team-Name", "QuasarNebulaGroup"),
            ("X-Gw-Lower", "qwertyuiopasdfghjk"),
            ("X-Gw-Digits", "86753091122334455"),
            ("X-Gw-Upper", "ZXCVBNMLKJHGFDSAQ"),
        ];
        let allowed = [
            ("User-Agent", "oxgraft-gateway/1.2.3 (linux)"),
            ("Accept", "application/json"),
            ("openai-organization", "org-platformteam"),
            ("OpenAI-Project", "proj_research"),
            ("X-Organization", "researchgroup"),
            ("X-Client-Request-Id", "client-request-alpha"),
            ("X-Gateway-Version", "2024-10-01-preview"),
            ("openai-beta", "assistants=v2"),
        ];
        let request_id = "123e4567-e89b-12d3-a456-426614174999";
        let basic_user = "svc-gateway-user";
        // A colon inside the password: only the first one separates them
        // (review fix, iteration 918).
        let basic_pass = "Tr0ub:4dor-3xyz-pw";
        let basic = base64(format!("{basic_user}:{basic_pass}").as_bytes(), false);
        let mut headers: Vec<(String, String)> =
            neutral.iter().chain(allowed.iter()).map(|(n, v)| (n.to_string(), v.to_string())).collect();
        headers.push(("x-request-id".into(), request_id.into()));
        headers.push(("Proxy-Authorization".into(), format!("Basic {basic}")));
        headers.push(("X-Short".into(), "abc1234".into()));
        remember(&headers);
        let forms = secret_forms();
        for (name, secret) in neutral.iter().copied().chain([
            ("x-request-id", request_id),
            ("Basic user", basic_user),
            ("Basic password", basic_pass),
        ]) {
            assert!(forms.iter().any(|v| v == secret), "{name}: {secret} missing from tool-output forms");
            for form in [
                secret.to_string(),
                secret.to_ascii_uppercase(),
                percent_encoded(secret, false),
                base64(secret.as_bytes(), true),
            ] {
                assert_eq!(mask(&format!("got {form} here")), "got <secret-hidden> here", "{name} as {form}");
            }
        }
        let pair = format!("{basic_user}:{basic_pass}");
        assert_eq!(mask(&format!("login {pair} denied")), "login <secret-hidden> denied");
        let values = fetched_values();
        for (name, ordinary) in allowed {
            assert!(!values.iter().any(|v| v.contains(ordinary)), "{name}: {ordinary} remembered");
            assert!(!forms.iter().any(|v| v.contains(ordinary)), "{name}: {ordinary} offered to tool-output masking");
        }
        assert!(!values.iter().any(|v| v == "abc1234"), "a value under 8 characters is not remembered");
        assert!(credential("X-Pwd", "hunter2hunter2") && !credential("X-Pwd", "short"));
        assert!(!credential("anthropic-version", "2023-06-01") && !credential("x-org", "platform-engineering"));
        assert!(credential("X-Org", "Zq8xR2mK9vT4wL7pN3sB"), "a non-secret name with a secret-looking value");
        assert_eq!(base64_decoded(&basic).as_deref(), Some(pair.as_str()));
        assert_eq!(base64_decoded("not base64!"), None);
    }

    // SPEC-0001 AC157: what looks like a secret under a name that says nothing.
    #[test]
    fn high_entropy_values_look_secret() {
        for secret in [
            "Zq8xR2mK9vT4wL7pN3sB",
            "123e4567-e89b-12d3-a456-426614174000",
            "d41d8cd98f00b204e9800998ecf8427e",
            "ZqXrMkVtWlNsBpQyRtUvAb",
            "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.c2lnbmF0dXJl",
        ] {
            assert!(looks_secret(secret), "{secret}");
        }
        for ordinary in [
            "platform-engineering",
            "2023-06-01",
            "prompt-caching-2024-07-31",
            "claude-3-5-sonnet-20241022",
            "PlatformEngineeringTeam",
            "infra",
            "application/json; charset=utf-8",
        ] {
            assert!(!looks_secret(ordinary), "{ordinary}");
        }
    }

    // SPEC-0001 AC158: a run that repeats a token is masked in time linear in
    // its length (380 KB took 47 s when each match was extended through the
    // whole run).
    #[test]
    fn a_repeated_token_is_masked_in_linear_time() {
        let tok = "tok-perf-ac158-0123456789abcdefXYZ";
        remember(&[("Authorization".into(), format!("Bearer {tok}"))]);
        let text = |n: usize| format!("echo: {} end", tok.repeat(n));
        let timed = |t: &str| {
            let start = Instant::now();
            let out = mask(t);
            (out, start.elapsed())
        };
        // Judged by growth (best of three each, so one sample slowed by other
        // tests running in parallel doesn't skew it): linear is about 4x,
        // quadratic about 16x.
        let best = |t: &str| {
            let runs = [timed(t), timed(t), timed(t)];
            (runs[0].0.clone(), runs.iter().map(|r| r.1).min().unwrap())
        };
        let n = 380_000 / tok.len();
        let (_, small) = best(&text(n / 4));
        let (out, took) = best(&text(n));
        assert_eq!(out, "echo: <secret-hidden> end");
        assert!(took < small * 8 + Duration::from_millis(300), "took {took:?} vs {small:?}");
        assert!(took < Duration::from_secs(8), "took {took:?}");
    }

    // SPEC-0001 AC145: where the program may come from.
    #[test]
    fn programs_in_the_workspace_or_relative_are_refused() {
        let ws = std::env::temp_dir().join(format!("oxgraft-headers-ws-{}", std::process::id()));
        std::fs::create_dir_all(&ws).unwrap();
        let make =
            |p: &str| HeadersCommand::new(vec![p.into()], vec!["anthropic".into()], DEFAULT_TTL, Some(&ws)).unwrap();
        let e = make("bin/helper").program("anthropic").unwrap_err();
        assert!(e.message.contains("absolute path"), "{e}");
        let inside = ws.join("helper");
        let e = make(&inside.display().to_string()).program("anthropic").unwrap_err();
        assert!(e.message.contains("inside the workspace"), "{e}");
        // A missing file under a symlinked prefix of the workspace is still
        // inside it (macOS temp dirs live under `/var` -> `/private/var`).
        #[cfg(unix)]
        {
            let link = std::env::temp_dir().join(format!("oxgraft-headers-link-{}", std::process::id()));
            let _ = std::fs::remove_file(&link);
            std::os::unix::fs::symlink(ws.canonicalize().unwrap(), &link).unwrap();
            let e = make(&link.join("not-yet").join("helper").display().to_string()).program("anthropic").unwrap_err();
            assert!(e.message.contains("inside the workspace"), "{e}");
            let _ = std::fs::remove_file(&link);
        }
        let e = make("oxgraft-no-such-helper-xyz").program("anthropic").unwrap_err();
        assert!(e.message.contains("not found"), "{e}");
        let _ = std::fs::remove_dir_all(&ws);
    }
}

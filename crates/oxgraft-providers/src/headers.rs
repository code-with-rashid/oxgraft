//! Extra request headers from a user-configured helper command
//! (GRAFT-0214, after Claude Code's `customHeadersHelper`; clean room from
//! its changelog). SPEC-0001 AC144–AC151.
//!
//! The helper prints `Name: value` lines (a gateway's short-lived token, for
//! example). Its headers are cached for a time to live, fetched again once
//! when the server answers 401 or 403, and added to every request of the
//! providers it is configured for. It runs without a shell: the setting is a
//! program and its arguments. Anything that goes wrong (it can't start, fails,
//! hangs past its timeout, prints nothing or a malformed line) fails the
//! request with an error that never quotes its output: a request is never
//! sent without the headers. Values are kept for masking tool output
//! (GRAFT-0145) and never appear in errors, events or `Debug` output.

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

/// Every value a helper printed in this process (and the token after a
/// `Bearer `-style scheme word), for masking tool output (GRAFT-0145).
pub fn fetched_values() -> Vec<String> {
    FETCHED.lock().map(|v| v.clone()).unwrap_or_default()
}

static FETCHED: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn remember(headers: &[(String, String)]) {
    let Ok(mut all) = FETCHED.lock() else { return };
    for (_, value) in headers {
        let token = value.split_whitespace().last().unwrap_or(value);
        for v in [value.as_str(), token] {
            if !all.iter().any(|s| s == v) {
                all.push(v.to_string());
            }
        }
    }
    // Keep the most recent ones: a long session refreshes many times.
    let excess = all.len().saturating_sub(64);
    all.drain(..excess);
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
        let mut child = Command::new(&program)
            .args(&self.argv[1..])
            .current_dir(cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            // Its messages may hold secrets too: they are neither shown nor kept.
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| auth_error(provider, format!("`[provider] headers_command` `{name}` could not start: {e}")))?;
        let mut stdout = child.stdout.take();
        let reader = std::thread::spawn(move || {
            let mut out = Vec::new();
            if let Some(pipe) = stdout.as_mut() {
                let _ = std::io::Read::read_to_end(&mut std::io::Read::take(pipe, MAX_OUTPUT as u64 + 1), &mut out);
            }
            out
        });
        let deadline = Instant::now() + self.timeout;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if Instant::now() >= deadline => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(auth_error(
                        provider,
                        format!(
                            "`[provider] headers_command` `{name}` did not finish in {} s; the request was not sent \
                             (run it yourself to check: it may be waiting for a login)",
                            self.timeout.as_secs_f64()
                        ),
                    ));
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(10)),
                Err(e) => {
                    return Err(auth_error(provider, format!("`[provider] headers_command` `{name}` failed: {e}")));
                }
            }
        };
        if !status.success() {
            return Err(auth_error(
                provider,
                format!(
                    "`[provider] headers_command` `{name}` failed ({status}); the request was not sent (its output \
                     is not shown: run it yourself to see why)"
                ),
            ));
        }
        // The helper has exited; a child it left holding the pipe could keep
        // the reader waiting, so it gets the rest of the timeout at most.
        let out = join_until(reader, deadline + Duration::from_secs(1)).ok_or_else(|| {
            auth_error(
                provider,
                format!(
                    "`[provider] headers_command` `{name}` exited but its output did not end; the request was not sent"
                ),
            )
        })?;
        parse(&out).map_err(|why| {
            auth_error(provider, format!("`[provider] headers_command` `{name}` {why}; the request was not sent"))
        })
    }
}

/// The thread's result if it finishes by `deadline`.
fn join_until<T>(handle: std::thread::JoinHandle<T>, deadline: Instant) -> Option<T> {
    while !handle.is_finished() {
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    handle.join().ok()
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

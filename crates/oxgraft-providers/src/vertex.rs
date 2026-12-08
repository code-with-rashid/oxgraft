//! Claude through Google Cloud Vertex AI (GRAFT-0183, SPEC-0001 AC70-AC79).
//!
//! `rawPredict` and `streamRawPredict` on
//! `projects/{project}/locations/{region}/publishers/anthropic/models/{model}`
//! take the Anthropic Messages body with `anthropic_version:
//! "vertex-2023-10-16"` and the model in the URL; the stream is the same
//! server-sent events as the Anthropic API. Auth is an OAuth access token from
//! the environment, or from `gcloud auth print-access-token` (with a timeout,
//! cached, fetched again once after a 401).

use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use oxgraft_seams::{Completion, CompletionRequest, ErrorKind, Provider, ProviderError};
use serde_json::{Value, json};

use crate::anthropic::{StreamState, base_model_id, parse_response_as, platform_body};
use crate::http::{post_json, post_sse};
use crate::sigv4::uri_encode;

pub const ID: &str = "vertex";
const ANTHROPIC_VERSION: &str = "vertex-2023-10-16";
/// An example model string for `oxgraft models` and the docs.
pub const EXAMPLE: &str = "vertex/claude-sonnet-4-5@20250929";
/// gcloud tokens live an hour; fetch a new one well before.
const TOKEN_TTL: Duration = Duration::from_secs(45 * 60);
const TOKEN_COMMAND_TIMEOUT: Duration = Duration::from_secs(30);

#[cfg(windows)]
const GCLOUD: &str = "gcloud.cmd";
#[cfg(not(windows))]
const GCLOUD: &str = "gcloud";

enum TokenSource {
    /// `GOOGLE_OAUTH_ACCESS_TOKEN` or `VERTEX_ACCESS_TOKEN`.
    Static(String),
    /// A command that prints a token (`gcloud auth print-access-token`).
    Command { program: String, args: Vec<String>, timeout: Duration },
}

pub struct Vertex {
    project: String,
    region: String,
    base_url: String,
    source: TokenSource,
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

/// Tokens fetched by running a command, so tool output can mask them like
/// keys from the environment (GRAFT-0145). The last few are kept.
static FETCHED_TOKENS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Access tokens this process fetched at run time (not from the environment).
pub fn fetched_tokens() -> Vec<String> {
    FETCHED_TOKENS.lock().map(|t| t.clone()).unwrap_or_default()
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

/// Whether `program` is an executable file on `PATH`.
fn on_path(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|paths| std::env::split_paths(&paths).any(|dir| dir.join(program).is_file()))
}

/// Project ids and regions become parts of a URL: allow only their alphabets
/// (lowercase letters, digits, `-`; `.` and `:` for domain-scoped projects).
fn valid_name(value: &str, extra: &[u8]) -> bool {
    !value.is_empty()
        && value.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || extra.contains(&b))
}

impl Vertex {
    /// Project: `ANTHROPIC_VERTEX_PROJECT_ID`, else `GOOGLE_CLOUD_PROJECT`.
    /// Region: `CLOUD_ML_REGION` (`global` or a region such as `us-east5`).
    /// Token: `GOOGLE_OAUTH_ACCESS_TOKEN` or `VERTEX_ACCESS_TOKEN`, else
    /// `gcloud auth print-access-token` at the first request. Endpoint:
    /// `ANTHROPIC_VERTEX_BASE_URL`, else Google's for the region.
    pub fn from_env(effort: Option<String>) -> Result<Self, ProviderError> {
        let project = env("ANTHROPIC_VERTEX_PROJECT_ID").or_else(|| env("GOOGLE_CLOUD_PROJECT")).ok_or_else(|| {
            config_error("no Google Cloud project: set ANTHROPIC_VERTEX_PROJECT_ID (or GOOGLE_CLOUD_PROJECT)")
        })?;
        let region = env("CLOUD_ML_REGION").ok_or_else(|| {
            config_error(
                "no Vertex AI region: set CLOUD_ML_REGION, e.g. `global` or `us-east5` (where the model is offered)",
            )
        })?;
        let source = match env("GOOGLE_OAUTH_ACCESS_TOKEN").or_else(|| env("VERTEX_ACCESS_TOKEN")) {
            Some(token) => TokenSource::Static(token),
            None if on_path(GCLOUD) => TokenSource::Command {
                program: GCLOUD.into(),
                args: vec!["auth".into(), "print-access-token".into()],
                timeout: TOKEN_COMMAND_TIMEOUT,
            },
            None => {
                return Err(config_error(
                    "no Google access token: set GOOGLE_OAUTH_ACCESS_TOKEN (e.g. from `gcloud auth \
                     print-access-token`), or install the gcloud CLI and run `gcloud auth login`; \
                     service-account key files and Application Default Credentials are not read",
                ));
            }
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
        };
        Self::build(project, region, base_url, source)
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

    /// The access token: the fixed one, or a cached one from the command.
    fn token(&self) -> Result<String, ProviderError> {
        let (program, args, timeout) = match &self.source {
            TokenSource::Static(token) => return Ok(token.clone()),
            TokenSource::Command { program, args, timeout } => (program, args, *timeout),
        };
        let mut cached = self.cached.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((token, at)) = cached.as_ref()
            && at.elapsed() < TOKEN_TTL
        {
            return Ok(token.clone());
        }
        let token = run_token_command(program, args, timeout)?;
        remember_token(&token);
        *cached = Some((token.clone(), Instant::now()));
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
            Err(e) if e.status == Some(401) && matches!(self.source, TokenSource::Command { .. }) => {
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
fn run_token_command(program: &str, args: &[String], timeout: Duration) -> Result<String, ProviderError> {
    let shown = format!("{program} {}", args.join(" "));
    let auth_error = |message: String| ProviderError::new(ID, ErrorKind::Auth, message);
    let mut child = Command::new(program)
        .args(args)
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
}

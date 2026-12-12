//! Claude through Amazon Bedrock Runtime (GRAFT-0182, SPEC-0001 AC60-AC69).
//!
//! `InvokeModel` (`POST /model/{modelId}/invoke`) and
//! `InvokeModelWithResponseStream` (`.../invoke-with-response-stream`) take the
//! Anthropic Messages body with `anthropic_version: "bedrock-2023-05-31"` and
//! the model in the URL. Requests are signed with SigV4 (in-crate, no AWS SDK)
//! from the standard environment variables or the static keys of a profile in
//! the shared AWS files (GRAFT-0186), or carry a Bedrock API key as a
//! bearer token. The stream is AWS event-stream framing whose `chunk` events
//! hold base64 Anthropic stream events, so the rest is the Anthropic parser.

use std::sync::Mutex;
use std::time::Duration;

use oxgraft_seams::{Completion, CompletionRequest, ErrorKind, Provider, ProviderError};
use serde_json::Value;

use crate::anthropic::{StreamState, base_model_id, parse_response_as, platform_body};
use crate::awsfiles::Profile;
use crate::eventstream;
use crate::http::{post_json_bytes, post_stream, stream_deadline, stream_io_error, stream_too_long};
use crate::sigv4::{self, Credentials, uri_encode};

pub const ID: &str = "bedrock";
const ANTHROPIC_VERSION: &str = "bedrock-2023-05-31";
const SERVICE: &str = "bedrock";
/// An example model string for `oxgraft models` and the docs.
pub const EXAMPLE: &str = "bedrock/us.anthropic.claude-sonnet-4-5-20250929-v1:0";

enum Auth {
    SigV4(Credentials),
    /// A Bedrock API key (`AWS_BEARER_TOKEN_BEDROCK`), sent as `Authorization: Bearer`.
    Bearer(String),
}

pub struct Bedrock {
    auth: Auth,
    region: String,
    endpoint: String,
    effort: Option<String>,
    thinking: bool,
    /// The shared-files profile the keys came from, if not the environment.
    profile: Option<String>,
}

impl std::fmt::Debug for Bedrock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Bedrock")
            .field("region", &self.region)
            .field("endpoint", &self.endpoint)
            .field("profile", &self.profile)
            .finish_non_exhaustive()
    }
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

fn config_error(message: impl Into<String>) -> ProviderError {
    ProviderError::new(ID, ErrorKind::Config, message)
}

const EXPORT_HINT: &str = "SSO, `credential_process`, assumed roles and instance roles are not read; export their \
                           credentials with `eval \"$(aws configure export-credentials --format env)\"`";

/// Profile settings the AWS tools use instead of static keys in the same
/// profile (botocore's order within a profile: assumed role, web identity,
/// SSO, then credentials-file keys): such a profile is refused even when it
/// has keys, so a request is never signed as another identity than the one
/// the profile names (review fix 352, SPEC-0001 AC97). `login_session` is
/// refused here too: where the AWS tools put it among the keys is not
/// documented, so it fails closed.
const ROLE_SETTINGS: &[(&str, &str)] = &[
    ("role_arn", "an assumed role"),
    ("web_identity_token_file", "web identity federation"),
    ("sso_session", "IAM Identity Center (SSO)"),
    ("sso_start_url", "IAM Identity Center (SSO)"),
    ("sso_account_id", "IAM Identity Center (SSO)"),
    ("sso_role_name", "IAM Identity Center (SSO)"),
    ("sso_region", "IAM Identity Center (SSO)"),
    ("login_session", "an `aws login` session"),
];

/// A setting the AWS tools use before keys from the config file but after
/// keys from the credentials file.
const PROCESS_SETTING: (&str, &str) = ("credential_process", "an external credential command, which is never run");

/// Secrets read from the shared AWS files, so tool output can mask them like
/// the same keys in the environment (GRAFT-0145, GRAFT-0186).
static FILE_SECRETS: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// A bound on the set, far above the profiles one process reads (each
/// `/model` switch reads one), so a secret still in use is never dropped
/// (review fix 357; it was 8, which the tests' parallel reads overran).
const MAX_FILE_SECRETS: usize = 64;

/// The secret access keys and session tokens this process read from the
/// shared AWS files (not from the environment).
pub fn file_secrets() -> Vec<String> {
    FILE_SECRETS.lock().map(|s| s.clone()).unwrap_or_default()
}

fn remember_secret(value: &str) {
    if let Ok(mut secrets) = FILE_SECRETS.lock()
        && !secrets.iter().any(|s| s == value)
    {
        secrets.push(value.to_string());
        let excess = secrets.len().saturating_sub(MAX_FILE_SECRETS);
        secrets.drain(..excess);
    }
}

fn no_credentials(profile: &Profile) -> ProviderError {
    config_error(format!(
        "no AWS credentials: set AWS_ACCESS_KEY_ID and AWS_SECRET_ACCESS_KEY (plus AWS_SESSION_TOKEN for temporary \
         credentials) or a Bedrock API key in AWS_BEARER_TOKEN_BEDROCK, or put aws_access_key_id and \
         aws_secret_access_key in the `{}` profile of {} (AWS_PROFILE picks another); {EXPORT_HINT}",
        profile.name,
        profile.places()
    ))
}

/// Static keys from the selected profile of the shared files (GRAFT-0186,
/// SPEC-0001 AC87-AC90). Settings Oxgraft can't honour are refused by name.
fn profile_credentials(profile: &Profile) -> Result<Credentials, ProviderError> {
    if !profile.exists() {
        if profile.named {
            return Err(config_error(format!(
                "{} is `{}`, but no such profile is in {}",
                profile.variable,
                profile.name,
                profile.places()
            )));
        }
        return Err(no_credentials(profile));
    }
    let who = format!("AWS profile `{}`", profile.name);
    let named = if profile.named { format!("--profile {} ", profile.name) } else { String::new() };
    let hint = format!(
        "set AWS_ACCESS_KEY_ID and AWS_SECRET_ACCESS_KEY instead, e.g. with `eval \"$(aws configure \
         export-credentials {named}--format env)\"`"
    );
    let refuse = |(key, what): (&str, &str)| {
        config_error(format!("{who} uses `{key}` ({what}), which Oxgraft does not read; {hint}"))
    };
    if let Some(&setting) = ROLE_SETTINGS.iter().find(|(key, _)| profile.get(key).is_some()) {
        return Err(refuse(setting));
    }
    let keys = profile.keys();
    // Only keys from the credentials file come before `credential_process`.
    if !keys.from_credentials_file && profile.get(PROCESS_SETTING.0).is_some() {
        return Err(refuse(PROCESS_SETTING));
    }
    // botocore signs with `aws_security_token`, other SDKs with
    // `aws_session_token`: differing values are ambiguous (review fix 367,
    // SPEC-0001 AC104). Neither value is named in the error.
    if keys.tokens_differ {
        return Err(config_error(format!(
            "{who} sets both aws_security_token and aws_session_token to different values, and the AWS \
             tools disagree on which wins; keep only aws_session_token"
        )));
    }
    match (keys.id, keys.secret) {
        (Some(id), Some(secret)) => {
            let session_token = keys.token.map(str::to_string);
            remember_secret(secret);
            if let Some(token) = &session_token {
                remember_secret(token);
            }
            Ok(Credentials { access_key_id: id.into(), secret_access_key: secret.into(), session_token })
        }
        (Some(_), None) => Err(config_error(format!("{who} has aws_access_key_id but no aws_secret_access_key"))),
        (None, Some(_)) => Err(config_error(format!("{who} has aws_secret_access_key but no aws_access_key_id"))),
        (None, None) if profile.named => Err(config_error(format!(
            "{who} has no aws_access_key_id and aws_secret_access_key in {}; {hint}",
            profile.places()
        ))),
        (None, None) => Err(no_credentials(profile)),
    }
}

impl Bedrock {
    /// Credentials: `AWS_BEARER_TOKEN_BEDROCK` (a Bedrock API key) if set,
    /// else `AWS_ACCESS_KEY_ID` + `AWS_SECRET_ACCESS_KEY` (+ `AWS_SESSION_TOKEN`),
    /// else the static keys of profile `AWS_PROFILE` (else
    /// `AWS_DEFAULT_PROFILE`, else `default`) in the shared files: `AWS_SHARED_CREDENTIALS_FILE` (`~/.aws/credentials`),
    /// then `AWS_CONFIG_FILE` (`~/.aws/config`). SSO, `credential_process`
    /// and assumed roles are refused, never run. Region: `AWS_REGION`, else
    /// `AWS_DEFAULT_REGION`, else the profile's `region` in the config file.
    /// Endpoint: `ANTHROPIC_BEDROCK_BASE_URL` or
    /// `AWS_ENDPOINT_URL_BEDROCK_RUNTIME`, else
    /// `https://bedrock-runtime.<region>.amazonaws.com`.
    pub fn from_env(effort: Option<String>) -> Result<Self, ProviderError> {
        Self::from_lookup(effort, &env)
    }

    /// [`Bedrock::from_env`] with the environment read through `lookup`.
    fn from_lookup(effort: Option<String>, lookup: &dyn Fn(&str) -> Option<String>) -> Result<Self, ProviderError> {
        let var = |name: &str| lookup(name).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        let mut profile = None;
        let auth = match (var("AWS_BEARER_TOKEN_BEDROCK"), var("AWS_ACCESS_KEY_ID"), var("AWS_SECRET_ACCESS_KEY")) {
            (Some(token), _, _) => Auth::Bearer(token),
            (None, Some(access_key_id), Some(secret_access_key)) => {
                Auth::SigV4(Credentials { access_key_id, secret_access_key, session_token: var("AWS_SESSION_TOKEN") })
            }
            (None, Some(_), None) => {
                return Err(config_error("AWS_ACCESS_KEY_ID is set but AWS_SECRET_ACCESS_KEY is not"));
            }
            (None, None, Some(_)) => {
                return Err(config_error("AWS_SECRET_ACCESS_KEY is set but AWS_ACCESS_KEY_ID is not"));
            }
            (None, None, None) => {
                let found = Profile::load(&var, true).map_err(config_error)?;
                let credentials = profile_credentials(&found)?;
                profile = Some(found);
                Auth::SigV4(credentials)
            }
        };
        let from_profile = profile.as_ref().map(|p| p.name.clone());
        let region = match var("AWS_REGION").or_else(|| var("AWS_DEFAULT_REGION")) {
            Some(region) => region,
            None => {
                let profile = match profile {
                    Some(p) => p,
                    None => Profile::load(&var, false).map_err(config_error)?,
                };
                let config =
                    profile.config_path.as_ref().map_or_else(|| "~/.aws/config".into(), |p| p.display().to_string());
                profile.region().map(str::to_string).ok_or_else(|| {
                    config_error(format!(
                        "no AWS region: set AWS_REGION (or AWS_DEFAULT_REGION), e.g. AWS_REGION=us-east-1, or \
                         `region` in the `{}` profile of {config}",
                        profile.name
                    ))
                })?
            }
        };
        let endpoint = var("ANTHROPIC_BEDROCK_BASE_URL").or_else(|| var("AWS_ENDPOINT_URL_BEDROCK_RUNTIME"));
        let mut bedrock = Self::build(auth, &region, endpoint.as_deref())?;
        bedrock.effort = effort;
        bedrock.profile = from_profile;
        Ok(bedrock)
    }

    fn build(auth: Auth, region: &str, endpoint: Option<&str>) -> Result<Self, ProviderError> {
        // The region becomes part of a host name: refuse anything that isn't one.
        if region.is_empty() || !region.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') {
            return Err(config_error(format!("`{region}` is not an AWS region name (e.g. us-east-1)")));
        }
        let endpoint = endpoint
            .map(|e| e.trim_end_matches('/').to_string())
            .unwrap_or_else(|| format!("https://bedrock-runtime.{region}.amazonaws.com"));
        if !endpoint.starts_with("https://") && !endpoint.starts_with("http://") {
            return Err(config_error(format!("Bedrock endpoint `{endpoint}` must start with https://")));
        }
        Ok(Self { auth, region: region.into(), endpoint, effort: None, thinking: true, profile: None })
    }

    /// Explicit construction with static credentials (tests, embedding).
    pub fn new(credentials: Credentials, region: &str, endpoint: Option<&str>) -> Result<Self, ProviderError> {
        Self::build(Auth::SigV4(credentials), region, endpoint)
    }

    /// Explicit construction with a Bedrock API key.
    pub fn with_api_key(token: &str, region: &str, endpoint: Option<&str>) -> Result<Self, ProviderError> {
        Self::build(Auth::Bearer(token.into()), region, endpoint)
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

    /// The URL to POST to and its path as sent (the model id is encoded once:
    /// `:` and `/` in ids and inference profile ARNs become `%3A`, `%2F`).
    fn target(&self, model: &str, action: &str) -> (String, String) {
        let (host, prefix) = split_endpoint(&self.endpoint);
        let path = format!("{prefix}/model/{}/{action}", uri_encode(model));
        let scheme = if self.endpoint.starts_with("http://") { "http" } else { "https" };
        (format!("{scheme}://{host}{path}"), path)
    }

    fn headers(&self, path: &str, body: &[u8], accept: &str, now: u64) -> Vec<(&'static str, String)> {
        let mut headers = vec![("content-type", "application/json".to_string()), ("accept", accept.to_string())];
        match &self.auth {
            Auth::Bearer(token) => headers.push(("authorization", format!("Bearer {token}"))),
            Auth::SigV4(creds) => {
                let date = sigv4::amz_date(now);
                let (host, _) = split_endpoint(&self.endpoint);
                let mut signed = vec![
                    ("content-type".to_string(), "application/json".to_string()),
                    ("host".to_string(), host),
                    ("x-amz-date".to_string(), date.clone()),
                ];
                if let Some(token) = &creds.session_token {
                    signed.push(("x-amz-security-token".to_string(), token.clone()));
                    headers.push(("x-amz-security-token", token.clone()));
                }
                let request = sigv4::Request { method: "POST", path, query: "", headers: &signed, payload: body };
                let (_, _, authorization) = sigv4::authorization(&request, creds, &self.region, SERVICE, &date);
                headers.push(("x-amz-date", date));
                headers.push(("authorization", authorization));
            }
        }
        headers
    }

    /// Add what to check to an authentication failure.
    fn explain(&self, mut e: ProviderError) -> ProviderError {
        if e.kind == ErrorKind::Auth {
            let hint = match self.auth {
                Auth::Bearer(_) => "check AWS_BEARER_TOKEN_BEDROCK and that the key has Bedrock access".to_string(),
                Auth::SigV4(_) => {
                    let keys = match &self.profile {
                        Some(name) => format!(
                            "aws_access_key_id, aws_secret_access_key and aws_session_token of AWS profile `{name}`"
                        ),
                        None => "AWS_ACCESS_KEY_ID, AWS_SECRET_ACCESS_KEY, AWS_SESSION_TOKEN".into(),
                    };
                    format!(
                        "check {keys} (temporary credentials expire), AWS_REGION and the system clock, and that \
                         model access is enabled in the Bedrock console; {EXPORT_HINT}"
                    )
                }
            };
            e.message = format!("{} ({hint})", e.message);
        }
        e
    }
}

/// `https://host:port/prefix` → (`host:port`, `/prefix`); default ports dropped,
/// as the client sends the Host header without them.
fn split_endpoint(endpoint: &str) -> (String, String) {
    let (scheme, rest) = endpoint.split_once("://").unwrap_or(("https", endpoint));
    let (host, prefix) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    let default_port = if scheme == "http" { ":80" } else { ":443" };
    (host.strip_suffix(default_port).unwrap_or(host).to_string(), prefix.trim_end_matches('/').to_string())
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Error kind for an exception inside the stream (Bedrock's error shapes).
fn exception_kind(name: &str) -> ErrorKind {
    match name.trim_end_matches("Exception").to_ascii_lowercase().as_str() {
        "throttling" | "serviceunavailable" | "internalserver" | "modelstreamerror" | "modeltimeout"
        | "modelnotready" => ErrorKind::Transient,
        "accessdenied" | "unrecognizedclient" | "expiredtoken" => ErrorKind::Auth,
        _ => ErrorKind::BadRequest,
    }
}

/// Apply one event-stream message to the Anthropic stream state.
fn apply_message(
    message: &eventstream::Message,
    state: &mut StreamState,
    on_text: &mut dyn FnMut(&str),
) -> Result<(), ProviderError> {
    let payload_message = || {
        serde_json::from_slice::<Value>(&message.payload)
            .ok()
            .and_then(|v| ["message", "Message"].iter().find_map(|k| v[*k].as_str().map(str::to_string)))
            .unwrap_or_else(|| String::from_utf8_lossy(&message.payload).chars().take(500).collect())
    };
    match message.header(":message-type") {
        Some("event") => {
            if message.header(":event-type") != Some("chunk") {
                return Ok(());
            }
            let chunk: Value = serde_json::from_slice(&message.payload)
                .map_err(|e| ProviderError::new(ID, ErrorKind::Protocol, format!("bad stream chunk: {e}")))?;
            let encoded = chunk["bytes"]
                .as_str()
                .ok_or_else(|| ProviderError::new(ID, ErrorKind::Protocol, "stream chunk has no `bytes`"))?;
            let decoded = oxgraft_seams::model::base64_prefix(encoded, usize::MAX);
            let event = String::from_utf8(decoded)
                .map_err(|_| ProviderError::new(ID, ErrorKind::Protocol, "stream chunk is not UTF-8"))?;
            state.apply(&event, on_text)
        }
        Some("exception") => {
            let name = message.header(":exception-type").unwrap_or("exception");
            Err(ProviderError::new(ID, exception_kind(name), format!("stream {name}: {}", payload_message())))
        }
        Some("error") => {
            let code = message.header(":error-code").unwrap_or("error");
            let text = message.header(":error-message").map(str::to_string).unwrap_or_else(payload_message);
            Err(ProviderError::new(ID, exception_kind(code), format!("stream {code}: {text}")))
        }
        _ => Ok(()),
    }
}

/// Read a whole Bedrock response stream into a completion.
pub(crate) fn read_stream(
    reader: &mut dyn std::io::Read,
    on_text: &mut dyn FnMut(&str),
    deadline: std::time::Instant,
) -> Result<Completion, ProviderError> {
    let mut state = StreamState::for_provider(ID);
    loop {
        match eventstream::read_message(reader) {
            Ok(None) => break,
            Ok(Some(message)) => apply_message(&message, &mut state, on_text)?,
            Err(eventstream::Error::Io(e)) => return Err(stream_io_error(ID, &e)),
            // A cut-off frame is a dropped connection; a corrupt one is a protocol error.
            Err(eventstream::Error::Invalid(m)) if m.starts_with("stream ended") => {
                return Err(ProviderError::new(ID, ErrorKind::Transient, format!("stream interrupted: {m}")));
            }
            Err(eventstream::Error::Invalid(m)) => {
                return Err(ProviderError::new(ID, ErrorKind::Protocol, format!("bad event stream: {m}")));
            }
        }
        if std::time::Instant::now() > deadline {
            return Err(stream_too_long(ID));
        }
    }
    state.finish()
}

impl Provider for Bedrock {
    fn id(&self) -> &str {
        ID
    }

    fn accepts_images(&self, model: &str) -> bool {
        base_model_id(model).starts_with("claude-")
    }

    fn stream(&self, req: &CompletionRequest, on_text: &mut dyn FnMut(&str)) -> Result<Completion, ProviderError> {
        let body = serde_json::to_vec(&self.request_body(req)).unwrap_or_default();
        let (url, path) = self.target(&req.model, "invoke-with-response-stream");
        let headers = self.headers(&path, &body, "application/vnd.amazon.eventstream", now_secs());
        let mut reader = post_stream(ID, &url, &headers, &body).map_err(|e| self.explain(e))?;
        read_stream(&mut reader, on_text, stream_deadline())
    }

    fn complete(&self, req: &CompletionRequest) -> Result<Completion, ProviderError> {
        let body = serde_json::to_vec(&self.request_body(req)).unwrap_or_default();
        let (url, path) = self.target(&req.model, "invoke");
        let headers = self.headers(&path, &body, "application/json", now_secs());
        let v = post_json_bytes(ID, &url, &headers, &body, Duration::from_secs(600)).map_err(|e| self.explain(e))?;
        parse_response_as(&v, ID)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eventstream::encode;
    use oxgraft_seams::{Block, Message, Role, StopReason, ToolSpec};
    use serde_json::json;

    fn creds() -> Credentials {
        Credentials {
            access_key_id: "AKIDEXAMPLE".into(),
            secret_access_key: "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY".into(),
            session_token: Some("SESSION".into()),
        }
    }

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

    // GRAFT-0182, SPEC-0001 AC60, AC78: platform model ids map to the Claude name
    // used for model checks.
    #[test]
    fn model_ids_map_to_claude_names() {
        for (id, base) in [
            ("anthropic.claude-opus-4-6-v1", "claude-opus-4-6"),
            ("us.anthropic.claude-sonnet-4-5-20250929-v1:0", "claude-sonnet-4-5"),
            ("global.anthropic.claude-opus-5-5-v1:0", "claude-opus-5-5"),
            (
                "arn:aws:bedrock:us-east-1:123456789012:inference-profile/eu.anthropic.claude-haiku-4-5-20251001-v1:0",
                "claude-haiku-4-5",
            ),
            ("claude-sonnet-4-5@20250929", "claude-sonnet-4-5"),
            ("claude-opus-5-5", "claude-opus-5-5"),
            ("arn:aws:bedrock:us-east-1:1:application-inference-profile/abc123", "abc123"),
        ] {
            assert_eq!(base_model_id(id), base, "{id}");
        }
        let b = Bedrock::new(creds(), "us-east-1", None).unwrap();
        assert!(b.accepts_images("us.anthropic.claude-sonnet-4-5-20250929-v1:0"));
        assert!(!b.accepts_images("meta.llama3-70b-instruct-v1:0"));
    }

    // GRAFT-0182, SPEC-0001 AC62: the Bedrock body: version field, no model,
    // no stream flag, explicit cache breakpoints, thinking for models that
    // take it, no first-party-only fields; thinking blocks round-trip.
    #[test]
    fn request_body_has_the_bedrock_shape() {
        let thinking = json!({"type": "thinking", "thinking": "", "signature": "sig"});
        let mut r = req("us.anthropic.claude-opus-4-6-v1");
        r.messages.push(Message::assistant(vec![
            Block::Opaque { provider: ID.into(), raw: thinking.clone() },
            Block::Opaque { provider: "anthropic".into(), raw: json!({"type": "thinking"}) },
            Block::ToolUse { id: "t1".into(), name: "read".into(), input: json!({"path": "a"}) },
        ]));
        r.messages.push(Message { role: Role::User, content: vec![Block::tool_result("t1", "x", false)] });
        let b = Bedrock::new(creds(), "us-east-1", None).unwrap().with_effort(Some("high".into()));
        let body = b.request_body(&r);
        assert_eq!(body["anthropic_version"], "bedrock-2023-05-31");
        assert!(body.get("model").is_none() && body.get("stream").is_none());
        assert!(body.get("fallbacks").is_none() && body.get("cache_control").is_none());
        assert_eq!(body["system"][0], json!({"type": "text", "text": "sys", "cache_control": {"type": "ephemeral"}}));
        assert!(body["tools"][0].get("cache_control").is_none(), "the system breakpoint covers the tools");
        assert_eq!(body["thinking"]["type"], "adaptive");
        assert_eq!(body["output_config"]["effort"], "high");
        let assistant = body["messages"][1]["content"].as_array().unwrap();
        assert_eq!(assistant.len(), 2, "another platform's thinking is dropped");
        assert_eq!(assistant[0], thinking);
        assert_eq!(body["messages"][2]["content"][0]["cache_control"]["type"], "ephemeral");
        assert!(b.with_thinking(false).request_body(&r).get("thinking").is_none());
        let older =
            Bedrock::new(creds(), "us-east-1", None).unwrap().request_body(&req("anthropic.claude-sonnet-4-5-v1:0"));
        assert!(older.get("thinking").is_none());
        // No system prompt: the breakpoint moves to the last tool.
        let mut r = req("anthropic.claude-sonnet-4-5-v1:0");
        r.system.clear();
        let body = Bedrock::new(creds(), "us-east-1", None).unwrap().request_body(&r);
        assert!(body.get("system").is_none());
        assert_eq!(body["tools"][0]["cache_control"]["type"], "ephemeral");
    }

    // GRAFT-0182, SPEC-0001 AC61: the URL encodes the model id; SigV4 headers
    // are present and the signature checks out against the bytes sent.
    #[test]
    fn signs_requests_and_encodes_model_ids() {
        let b = Bedrock::new(creds(), "eu-west-1", None).unwrap();
        let (url, path) = b.target("eu.anthropic.claude-sonnet-4-5-20250929-v1:0", "invoke");
        assert_eq!(
            url,
            "https://bedrock-runtime.eu-west-1.amazonaws.com/model/eu.anthropic.claude-sonnet-4-5-20250929-v1%3A0/invoke"
        );
        let headers = b.headers(&path, b"{}", "application/json", 1_440_938_160);
        let get = |n: &str| headers.iter().find(|(k, _)| *k == n).map(|(_, v)| v.as_str());
        assert_eq!(get("x-amz-date"), Some("20150830T123600Z"));
        assert_eq!(get("x-amz-security-token"), Some("SESSION"));
        let auth = get("authorization").unwrap();
        assert!(
            auth.starts_with(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20150830/eu-west-1/bedrock/aws4_request, \
                 SignedHeaders=content-type;host;x-amz-date;x-amz-security-token, Signature="
            ),
            "{auth}"
        );
        // A different body gives a different signature.
        let other = b.headers(&path, b"{ }", "application/json", 1_440_938_160);
        assert_ne!(other.iter().find(|(k, _)| *k == "authorization").unwrap().1, auth);
        let key = Bedrock::with_api_key("bedrock-key", "us-east-1", None).unwrap();
        let headers = key.headers(&path, b"{}", "application/json", 0);
        assert!(headers.contains(&("authorization", "Bearer bedrock-key".into())));
        assert!(!headers.iter().any(|(k, _)| *k == "x-amz-date"));
    }

    #[test]
    fn endpoints_and_regions_are_checked() {
        assert!(Bedrock::new(creds(), "us-east-1.evil.com/x", None).is_err());
        assert!(Bedrock::new(creds(), "", None).is_err());
        assert!(Bedrock::new(creds(), "us-east-1", Some("ftp://x")).is_err());
        assert_eq!(split_endpoint("https://gw.example:443/bedrock/"), ("gw.example".into(), "/bedrock".into()));
        assert_eq!(split_endpoint("http://127.0.0.1:8080"), ("127.0.0.1:8080".into(), String::new()));
        let b = Bedrock::new(creds(), "us-east-1", Some("https://gw.example/bedrock")).unwrap();
        assert_eq!(b.target("m", "invoke").0, "https://gw.example/bedrock/model/m/invoke");
        assert!(!format!("{b:?}").contains("wJalr"), "Debug never shows the secret");
    }

    fn chunk(event: &Value) -> Vec<u8> {
        let payload = json!({"bytes": oxgraft_seams::model::base64(event.to_string().as_bytes())});
        encode(
            &[(":event-type", "chunk"), (":content-type", "application/json"), (":message-type", "event")],
            payload.to_string().as_bytes(),
        )
    }

    fn far() -> std::time::Instant {
        std::time::Instant::now() + Duration::from_secs(60)
    }

    // GRAFT-0182, SPEC-0001 AC63: chunk events decode into the Anthropic stream.
    #[test]
    fn event_stream_chunks_rebuild_the_response() {
        let mut bytes = Vec::new();
        for e in [
            json!({"type":"message_start","message":{"content":[],"usage":{"input_tokens":5,"output_tokens":1}}}),
            json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"","signature":""}}),
            json!({"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"S"}}),
            json!({"type":"content_block_stop","index":0}),
            json!({"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}),
            json!({"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Hé"}}),
            json!({"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"llo"}}),
            json!({"type":"content_block_stop","index":1}),
            json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":7}}),
            json!({"type":"message_stop","amazon-bedrock-invocationMetrics":{"inputTokenCount":5}}),
        ] {
            bytes.extend(chunk(&e));
        }
        let mut text = Vec::new();
        let c = read_stream(&mut &bytes[..], &mut |t| text.push(t.to_string()), far()).unwrap();
        assert_eq!(text, ["Hé", "llo"]);
        assert_eq!(c.stop, StopReason::EndTurn);
        assert_eq!(c.usage.output_tokens, 7);
        assert!(matches!(&c.content[0], Block::Opaque { provider, raw } if provider == ID && raw["signature"] == "S"));
        assert_eq!(c.content[1], Block::text("Héllo"));
    }

    // GRAFT-0182, SPEC-0001 AC64: in-stream exceptions map to retry kinds;
    // cut-off and corrupt streams are errors, never a silent partial answer.
    #[test]
    fn stream_exceptions_and_breaks_are_classified() {
        let start = chunk(&json!({"type":"message_start","message":{"content":[]}}));
        for (name, kind) in [
            ("throttlingException", ErrorKind::Transient),
            ("modelStreamErrorException", ErrorKind::Transient),
            ("serviceUnavailableException", ErrorKind::Transient),
            ("validationException", ErrorKind::BadRequest),
            ("serviceQuotaExceededException", ErrorKind::BadRequest),
            ("accessDeniedException", ErrorKind::Auth),
        ] {
            let mut bytes = start.clone();
            bytes.extend(encode(
                &[(":exception-type", name), (":message-type", "exception")],
                br#"{"message":"Too many requests"}"#,
            ));
            let e = read_stream(&mut &bytes[..], &mut |_| {}, far()).unwrap_err();
            assert_eq!(e.kind, kind, "{name}");
            assert!(e.message.contains(name) && e.message.contains("Too many requests"), "{}", e.message);
        }
        // Ends early: no message_stop.
        let e = read_stream(&mut &start[..], &mut |_| {}, far()).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Transient);
        // Cut inside a frame.
        let e = read_stream(&mut &start[..start.len() - 3], &mut |_| {}, far()).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Transient, "{}", e.message);
        // Corrupt CRC.
        let mut bad = start.clone();
        let at = bad.len() - 1;
        bad[at] ^= 0xff;
        assert_eq!(read_stream(&mut &bad[..], &mut |_| {}, far()).unwrap_err().kind, ErrorKind::Protocol);
        // An in-band Anthropic error event inside a chunk.
        let mut bytes = start.clone();
        bytes.extend(chunk(&json!({"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}})));
        let e = read_stream(&mut &bytes[..], &mut |_| {}, far()).unwrap_err();
        assert_eq!((e.kind, e.provider.as_str()), (ErrorKind::Transient, ID));
        // Past the lifetime.
        let past = std::time::Instant::now() - Duration::from_secs(1);
        assert!(read_stream(&mut &start[..], &mut |_| {}, past).unwrap_err().message.contains("stream stalled"));
    }

    // GRAFT-0182, SPEC-0001 AC66: auth failures say what to check, and never
    // include the secret.
    #[test]
    fn auth_errors_explain_what_to_check() {
        let b = Bedrock::new(creds(), "us-east-1", None).unwrap();
        let e = b.explain(ProviderError::new(
            ID,
            ErrorKind::Auth,
            "HTTP 403: The request signature we calculated does not match",
        ));
        assert!(e.message.contains("system clock") && e.message.contains("export-credentials"), "{}", e.message);
        assert!(!e.message.contains("wJalr"));
        let e = b.explain(ProviderError::new(ID, ErrorKind::Transient, "HTTP 429"));
        assert_eq!(e.message, "HTTP 429");
    }

    /// A scratch directory holding `credentials` and `config` files, and an
    /// environment that points at them (no process environment is touched).
    struct AwsHome {
        dir: std::path::PathBuf,
        vars: std::collections::HashMap<String, String>,
    }

    impl AwsHome {
        fn new(name: &str, credentials: Option<&str>, config: Option<&str>) -> Self {
            let dir = std::env::temp_dir().join(format!("oxgraft-bedrock-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join(".aws")).unwrap();
            if let Some(text) = credentials {
                std::fs::write(dir.join(".aws/credentials"), text).unwrap();
            }
            if let Some(text) = config {
                std::fs::write(dir.join(".aws/config"), text).unwrap();
            }
            let home = dir.display().to_string();
            let vars = [("HOME", home.clone()), ("USERPROFILE", home)].map(|(k, v)| (k.to_string(), v)).into();
            Self { dir, vars }
        }

        fn set(mut self, name: &str, value: &str) -> Self {
            self.vars.insert(name.into(), value.into());
            self
        }

        fn build(&self) -> Result<Bedrock, ProviderError> {
            Bedrock::from_lookup(None, &|name: &str| self.vars.get(name).cloned())
        }

        fn keys(&self) -> (String, String, Option<String>, String) {
            let b = self.build().unwrap();
            match b.auth {
                Auth::SigV4(c) => (c.access_key_id, c.secret_access_key, c.session_token, b.region),
                Auth::Bearer(_) => panic!("expected keys"),
            }
        }
    }

    impl Drop for AwsHome {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    // GRAFT-0186, SPEC-0001 AC87, AC91: with no keys in the environment, the
    // `default` profile's static keys are read, its region from the config file.
    #[test]
    fn the_default_profile_supplies_keys_and_region() {
        let home = AwsHome::new(
            "default",
            Some("# keys\n[default]\naws_access_key_id = AKIDFILE\naws_secret_access_key = fileSecretKey123456\n"),
            Some("[default]\n; Frankfurt\nregion = eu-central-1\n[profile other]\nregion = us-west-2\n"),
        );
        assert_eq!(home.keys(), ("AKIDFILE".into(), "fileSecretKey123456".into(), None, "eu-central-1".into()));
        assert!(format!("{:?}", home.build().unwrap()).contains("Some(\"default\")"));
        // The environment's region wins over the profile's.
        let home = home.set("AWS_REGION", "ap-south-1");
        assert_eq!(home.keys().3, "ap-south-1");
    }

    // Review fix 357, SPEC-0001 AC101: a secret read from the files stays
    // masked while other profiles are read in the same process (the tests
    // here read a dozen in parallel), so the masking assertions can't flake.
    #[test]
    fn file_secrets_outlast_other_profiles() {
        remember_secret("keptFileSecret357");
        for i in 0..20 {
            remember_secret(&format!("otherFileSecret357-{i}"));
        }
        assert!(file_secrets().contains(&"keptFileSecret357".to_string()));
        assert!(file_secrets().len() <= MAX_FILE_SECRETS);
    }

    // GRAFT-0186, SPEC-0001 AC87: AWS_PROFILE picks a profile; the config file
    // names it `[profile NAME]` and a bare `[NAME]` there is not it.
    #[test]
    fn a_named_profile_and_the_config_profile_form() {
        let home = AwsHome::new(
            "named",
            Some("[default]\naws_access_key_id = AKIDDEFAULT\naws_secret_access_key = defaultSecret123\n"),
            Some(
                "[dev]\nregion = us-west-1\n[profile dev]\naws_access_key_id = AKIDDEV\n\
                 aws_secret_access_key = devSecretKey123456\naws_session_token = devSessionToken123\n\
                 region = eu-west-1\n",
            ),
        )
        .set("AWS_PROFILE", "dev");
        assert_eq!(
            home.keys(),
            ("AKIDDEV".into(), "devSecretKey123456".into(), Some("devSessionToken123".into()), "eu-west-1".into())
        );
        // Secrets read from the files join the masked set (AC92).
        let masked = file_secrets();
        assert!(masked.contains(&"devSecretKey123456".into()) && masked.contains(&"devSessionToken123".into()));
        assert!(!masked.contains(&"AKIDDEV".into()), "the access key id is not a secret");
        // The auth hint names the profile and never the secret.
        let e = home.build().unwrap().explain(ProviderError::new(ID, ErrorKind::Auth, "HTTP 403"));
        assert!(e.message.contains("AWS profile `dev`") && !e.message.contains("devSecret"), "{}", e.message);
    }

    // GRAFT-0186, SPEC-0001 AC87: the credentials file wins over the config
    // file for the same profile; environment keys win over both, and files are
    // found through AWS_SHARED_CREDENTIALS_FILE and AWS_CONFIG_FILE.
    #[test]
    fn credentials_file_wins_over_config_and_env_over_both() {
        let home = AwsHome::new(
            "precedence",
            None,
            Some(
                "[profile ci]\naws_access_key_id = AKIDCONFIG\naws_secret_access_key = configSecret123\nregion = us-east-2\n",
            ),
        );
        let custom = home.dir.join("custom-credentials");
        std::fs::write(&custom, "[ci]\naws_access_key_id = AKIDCREDS\naws_secret_access_key = credsSecret123\n")
            .unwrap();
        let moved = home.dir.join("custom-config");
        std::fs::rename(home.dir.join(".aws/config"), &moved).unwrap();
        let home = home
            .set("AWS_PROFILE", "ci")
            .set("AWS_SHARED_CREDENTIALS_FILE", &custom.display().to_string())
            .set("AWS_CONFIG_FILE", &moved.display().to_string());
        assert_eq!(home.keys(), ("AKIDCREDS".into(), "credsSecret123".into(), None, "us-east-2".into()));
        let home = home.set("AWS_ACCESS_KEY_ID", "AKIDENV").set("AWS_SECRET_ACCESS_KEY", "envSecret123");
        let (id, secret, _, region) = home.keys();
        assert_eq!((id.as_str(), secret.as_str()), ("AKIDENV", "envSecret123"));
        assert_eq!(region, "us-east-2", "environment keys still take the profile's region");
    }

    // GRAFT-0186, SPEC-0001 AC90: a named profile that is in neither file is
    // an error naming it; no default profile keeps the old message.
    #[test]
    fn missing_profiles_are_clear_errors() {
        let home = AwsHome::new("missing", Some("[default]\naws_access_key_id = A\n"), None).set("AWS_PROFILE", "prod");
        let e = home.build().unwrap_err();
        assert_eq!(e.kind, ErrorKind::Config);
        assert!(e.message.contains("AWS_PROFILE is `prod`, but no such profile"), "{}", e.message);
        let home = AwsHome::new("nofiles", None, None).set("AWS_REGION", "us-east-1");
        let e = home.build().unwrap_err();
        assert!(e.message.starts_with("no AWS credentials") && e.message.contains("export-credentials"));
        // A default profile with only a region is no credentials either.
        let home = AwsHome::new("regiononly", None, Some("[default]\nregion = us-east-1\n"));
        assert!(home.build().unwrap_err().message.starts_with("no AWS credentials"));
        // Half a key pair names what is missing.
        let home = AwsHome::new("half", Some("[default]\naws_access_key_id = AKID\n"), None);
        assert!(home.build().unwrap_err().message.contains("has aws_access_key_id but no aws_secret_access_key"));
        // No region anywhere.
        let home = AwsHome::new("noregion", Some("[default]\naws_access_key_id=A\naws_secret_access_key=S\n"), None);
        assert!(home.build().unwrap_err().message.starts_with("no AWS region"));
    }

    // GRAFT-0186, SPEC-0001 AC89: SSO, credential_process and assumed-role
    // profiles are refused by name with the export hint, and nothing is run.
    #[test]
    fn unsupported_profiles_fail_closed() {
        let marker = std::env::temp_dir().join(format!("oxgraft-bedrock-{}-ran", std::process::id()));
        let process = format!("credential_process = touch {}\n", marker.display());
        for (config, setting) in [
            ("sso_start_url = https://corp.awsapps.com/start\nsso_role_name = Dev\n".to_string(), "sso_start_url"),
            ("sso_session = corp\nsso_account_id = 1\n".to_string(), "sso_session"),
            (process.clone(), "credential_process"),
            // An assumed role is refused even with keys: the AWS tools would sign as the role.
            (
                "role_arn = arn:aws:iam::1:role/r\nsource_profile = base\naws_access_key_id = A\n\
                 aws_secret_access_key = roleProfileSecret\n"
                    .to_string(),
                "role_arn",
            ),
            ("web_identity_token_file = /t\nrole_arn = arn:aws:iam::1:role/r\n".to_string(), "role_arn"),
        ] {
            let home = AwsHome::new("sso", None, Some(&format!("[profile work]\nregion = us-east-1\n{config}")))
                .set("AWS_PROFILE", "work");
            let e = home.build().unwrap_err();
            assert_eq!(e.kind, ErrorKind::Config);
            assert!(e.message.contains(&format!("AWS profile `work` uses `{setting}`")), "{}", e.message);
            assert!(e.message.contains("export-credentials --profile work --format env"), "{}", e.message);
            assert!(!e.message.contains("roleProfileSecret"));
        }
        assert!(!marker.exists(), "credential_process is never run");
        // Static keys beside credential_process are used, as the AWS tools do.
        let home = AwsHome::new(
            "keysfirst",
            Some("[default]\naws_access_key_id = AKID\naws_secret_access_key = keysFirstSecret\n"),
            Some(&format!("[default]\nregion = us-east-1\n{process}")),
        );
        assert_eq!(home.keys().1, "keysFirstSecret");
        assert!(!marker.exists());
    }

    // Review fix 352, SPEC-0001 AC97 (amends AC89): the identity the AWS
    // tools would use wins. SSO in the config file is refused even when the
    // credentials file has keys for the profile; `credential_process` is
    // refused when the keys come from the config file (the AWS tools run it
    // first), and the access key id, secret and token come from one file.
    #[test]
    fn profiles_resolve_to_the_identity_the_aws_tools_use() {
        let home = AwsHome::new(
            "ssowithkeys",
            Some("[work]\naws_access_key_id = AKIDSTATIC\naws_secret_access_key = staticBesideSso\n"),
            Some("[profile work]\nregion = us-east-1\nsso_session = corp\nsso_account_id = 1\nsso_role_name = Dev\n"),
        )
        .set("AWS_PROFILE", "work");
        let e = home.build().unwrap_err();
        assert!(e.message.contains("AWS profile `work` uses `sso_session`"), "{}", e.message);
        assert!(!e.message.contains("staticBesideSso"));
        let home = AwsHome::new(
            "processwithconfigkeys",
            None,
            Some(
                "[profile p2]\nregion = us-east-1\ncredential_process = /bin/false\naws_access_key_id = AKIDCFG\n\
                 aws_secret_access_key = configBesideProcess\n",
            ),
        )
        .set("AWS_PROFILE", "p2");
        let e = home.build().unwrap_err();
        assert!(e.message.contains("AWS profile `p2` uses `credential_process`"), "{}", e.message);
        // Keys split across the files: the triple is the credentials file's
        // when it has an access key id, the config file's token is not mixed in.
        let home = AwsHome::new(
            "split",
            Some("[default]\naws_access_key_id = AKIDCREDS\naws_secret_access_key = credsSplitSecret\n"),
            Some("[default]\nregion = us-east-1\naws_session_token = configOnlyToken\n"),
        );
        assert_eq!(home.keys(), ("AKIDCREDS".into(), "credsSplitSecret".into(), None, "us-east-1".into()));
        // A secret in one file and the id in the other is not a key pair.
        let home = AwsHome::new(
            "halves",
            Some("[default]\naws_secret_access_key = credsHalfSecret\n"),
            Some("[default]\nregion = us-east-1\naws_access_key_id = AKIDCFG\n"),
        );
        let e = home.build().unwrap_err();
        assert!(e.message.contains("has aws_secret_access_key but no aws_access_key_id"), "{}", e.message);
    }

    // Review fix 353, SPEC-0001 AC98: AWS_DEFAULT_PROFILE names the profile
    // when AWS_PROFILE is unset, as the AWS tools read it; both set to
    // different profiles is ambiguous and refused.
    #[test]
    fn aws_default_profile_is_honoured() {
        let home = AwsHome::new(
            "defaultprofile",
            Some(
                "[default]\naws_access_key_id = AKIDDEFAULT\naws_secret_access_key = defaultAcctSecret\n\
                 [prod]\naws_access_key_id = AKIDPROD\naws_secret_access_key = prodAcctSecret\n",
            ),
            Some("[default]\nregion = us-east-1\n[profile prod]\nregion = eu-west-1\n"),
        )
        .set("AWS_DEFAULT_PROFILE", "prod");
        assert_eq!(home.keys(), ("AKIDPROD".into(), "prodAcctSecret".into(), None, "eu-west-1".into()));
        let home = home.set("AWS_PROFILE", "prod");
        assert_eq!(home.keys().0, "AKIDPROD", "the same profile in both is fine");
        let home = home.set("AWS_PROFILE", "default");
        let e = home.build().unwrap_err();
        assert_eq!(e.kind, ErrorKind::Config);
        assert!(e.message.contains("AWS_PROFILE is `default` but AWS_DEFAULT_PROFILE is `prod`"), "{}", e.message);
        // A missing profile names the variable that chose it.
        let home = AwsHome::new("defaultmissing", Some("[default]\naws_access_key_id = A\n"), None)
            .set("AWS_DEFAULT_PROFILE", "stage");
        let e = home.build().unwrap_err();
        assert!(e.message.contains("AWS_DEFAULT_PROFILE is `stage`, but no such profile"), "{}", e.message);
    }

    // GRAFT-0186, SPEC-0001 AC88, AC100: comments and spacing are read as
    // botocore reads them (whole-line comments only); a malformed file is an
    // error naming the file and line only.
    #[test]
    fn comments_and_malformed_files() {
        let home = AwsHome::new(
            "comments",
            Some(
                "; credentials\n  \n[default]   # main\n# aws_access_key_id = AKIDCOMMENTED\n\
                 AWS_ACCESS_KEY_ID=AKIDREAL\n\t; an indented comment\n\
                 aws_secret_access_key\t=\tcommentSecret+/123 ;part of it\n",
            ),
            Some("[default]\nregion=us-east-1\n"),
        );
        assert_eq!(home.keys().0, "AKIDREAL");
        assert_eq!(home.keys().1, "commentSecret+/123 ;part of it", "no inline comments, as botocore");
        let home = AwsHome::new("malformed", Some("[default]\nbrokenSecretLine\n"), None);
        let e = home.build().unwrap_err();
        assert_eq!(e.kind, ErrorKind::Config);
        assert!(e.message.contains("credentials: line 2: expected `key = value`"), "{}", e.message);
        assert!(!e.message.contains("brokenSecretLine"));
    }

    // Review fix 363, SPEC-0001 AC102: as botocore, the legacy
    // `aws_security_token` is the session token when `aws_session_token` is
    // absent (and is masked). Review fix 367, SPEC-0001 AC104: when both are
    // set they must agree (botocore takes the legacy one, other SDKs the new
    // one): differing values are refused as ambiguous, never echoed.
    #[test]
    fn the_legacy_security_token_is_read() {
        let home = AwsHome::new(
            "legacytoken",
            Some(
                "[default]\naws_access_key_id = AKIDLEGACY\naws_secret_access_key = legacySecret363\n\
                 aws_security_token = legacyToken363\n",
            ),
            Some("[default]\nregion = us-east-1\n"),
        );
        assert_eq!(
            home.keys(),
            ("AKIDLEGACY".into(), "legacySecret363".into(), Some("legacyToken363".into()), "us-east-1".into())
        );
        assert!(file_secrets().contains(&"legacyToken363".to_string()));
        let home = AwsHome::new(
            "bothtokens",
            Some(
                "[default]\naws_access_key_id = AKIDBOTH\naws_secret_access_key = bothSecret363\n\
                 aws_security_token = oldToken363\naws_session_token = newToken363\n",
            ),
            Some("[default]\nregion = us-east-1\n"),
        );
        let e = home.build().unwrap_err();
        assert_eq!(e.kind, ErrorKind::Config);
        assert!(e.message.contains("aws_security_token") && e.message.contains("aws_session_token"), "{}", e.message);
        assert!(!e.message.contains("oldToken363") && !e.message.contains("newToken363"), "{}", e.message);
        // An empty legacy key still differs: botocore would sign with no token.
        let home = AwsHome::new(
            "emptylegacy",
            Some(
                "[default]\naws_access_key_id = AKIDEMPTY\naws_secret_access_key = emptySecret367\n\
                 aws_security_token =\naws_session_token = newToken367\n",
            ),
            Some("[default]\nregion = us-east-1\n"),
        );
        assert_eq!(home.build().unwrap_err().kind, ErrorKind::Config);
        let home = AwsHome::new(
            "sametokens",
            Some(
                "[default]\naws_access_key_id = AKIDSAME\naws_secret_access_key = sameSecret367\n\
                 aws_security_token = sameToken367\naws_session_token = sameToken367\n",
            ),
            Some("[default]\nregion = us-east-1\n"),
        );
        assert_eq!(home.keys().2, Some("sameToken367".into()), "the same token under both names is fine");
    }

    // Review fix 363, SPEC-0001 AC103: `[ default ]` is not the default
    // profile to botocore (section names are not trimmed): refused.
    #[test]
    fn a_section_name_with_spaces_around_it_is_refused() {
        let home = AwsHome::new(
            "spacedsection",
            Some("[ default ]\naws_access_key_id = AKIDSPACED\naws_secret_access_key = spacedSecret363\n"),
            None,
        );
        let e = home.build().unwrap_err();
        assert_eq!(e.kind, ErrorKind::Config);
        assert!(e.message.contains("credentials: line 1: a section name with spaces around it"), "{}", e.message);
    }
}

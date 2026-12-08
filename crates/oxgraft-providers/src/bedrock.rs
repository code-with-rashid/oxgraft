//! Claude through Amazon Bedrock Runtime (GRAFT-0182, SPEC-0001 AC60-AC69).
//!
//! `InvokeModel` (`POST /model/{modelId}/invoke`) and
//! `InvokeModelWithResponseStream` (`.../invoke-with-response-stream`) take the
//! Anthropic Messages body with `anthropic_version: "bedrock-2023-05-31"` and
//! the model in the URL. Requests are signed with SigV4 (in-crate, no AWS SDK)
//! from the standard environment variables, or carry a Bedrock API key as a
//! bearer token. The stream is AWS event-stream framing whose `chunk` events
//! hold base64 Anthropic stream events, so the rest is the Anthropic parser.

use std::time::Duration;

use oxgraft_seams::{Completion, CompletionRequest, ErrorKind, Provider, ProviderError};
use serde_json::Value;

use crate::anthropic::{StreamState, base_model_id, parse_response_as, platform_body};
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
}

impl std::fmt::Debug for Bedrock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Bedrock")
            .field("region", &self.region)
            .field("endpoint", &self.endpoint)
            .finish_non_exhaustive()
    }
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

fn config_error(message: impl Into<String>) -> ProviderError {
    ProviderError::new(ID, ErrorKind::Config, message)
}

const EXPORT_HINT: &str = "profiles, SSO and instance roles are not read; export them with `eval \"$(aws configure export-credentials --format env)\"`";

impl Bedrock {
    /// Credentials: `AWS_BEARER_TOKEN_BEDROCK` (a Bedrock API key) if set,
    /// else `AWS_ACCESS_KEY_ID` + `AWS_SECRET_ACCESS_KEY` (+ `AWS_SESSION_TOKEN`).
    /// Region: `AWS_REGION`, else `AWS_DEFAULT_REGION`. Endpoint:
    /// `ANTHROPIC_BEDROCK_BASE_URL` or `AWS_ENDPOINT_URL_BEDROCK_RUNTIME`, else
    /// `https://bedrock-runtime.<region>.amazonaws.com`.
    pub fn from_env(effort: Option<String>) -> Result<Self, ProviderError> {
        let auth = match (env("AWS_BEARER_TOKEN_BEDROCK"), env("AWS_ACCESS_KEY_ID"), env("AWS_SECRET_ACCESS_KEY")) {
            (Some(token), _, _) => Auth::Bearer(token),
            (None, Some(access_key_id), Some(secret_access_key)) => {
                Auth::SigV4(Credentials { access_key_id, secret_access_key, session_token: env("AWS_SESSION_TOKEN") })
            }
            (None, Some(_), None) => {
                return Err(config_error("AWS_ACCESS_KEY_ID is set but AWS_SECRET_ACCESS_KEY is not"));
            }
            (None, None, Some(_)) => {
                return Err(config_error("AWS_SECRET_ACCESS_KEY is set but AWS_ACCESS_KEY_ID is not"));
            }
            (None, None, None) => {
                return Err(config_error(format!(
                    "no AWS credentials: set AWS_ACCESS_KEY_ID and AWS_SECRET_ACCESS_KEY (plus AWS_SESSION_TOKEN for \
                     temporary credentials) or a Bedrock API key in AWS_BEARER_TOKEN_BEDROCK; {EXPORT_HINT}"
                )));
            }
        };
        let region = env("AWS_REGION").or_else(|| env("AWS_DEFAULT_REGION")).ok_or_else(|| {
            config_error("no AWS region: set AWS_REGION (or AWS_DEFAULT_REGION), e.g. AWS_REGION=us-east-1")
        })?;
        let endpoint = env("ANTHROPIC_BEDROCK_BASE_URL").or_else(|| env("AWS_ENDPOINT_URL_BEDROCK_RUNTIME"));
        let mut bedrock = Self::build(auth, &region, endpoint.as_deref())?;
        bedrock.effort = effort;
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
        Ok(Self { auth, region: region.into(), endpoint, effort: None, thinking: true })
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
                Auth::SigV4(_) => format!(
                    "check AWS_ACCESS_KEY_ID, AWS_SECRET_ACCESS_KEY, AWS_SESSION_TOKEN (temporary credentials \
                     expire), AWS_REGION and the system clock, and that model access is enabled in the Bedrock \
                     console; {EXPORT_HINT}"
                ),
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
}

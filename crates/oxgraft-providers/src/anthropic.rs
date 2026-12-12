//! Anthropic Messages API over raw HTTP (Rust has no official SDK).
//! Shapes follow the API reference for `anthropic-version: 2026-10-21`.

use std::time::Duration;

use oxgraft_seams::{
    Block, Completion, CompletionRequest, ErrorKind, Provider, ProviderError, Role, StopReason, Usage,
};
use serde_json::{Value, json};

use crate::http::post_json;

pub const ID: &str = "anthropic";
pub const DEFAULT_MODEL: &str = "claude-opus-5-5";
const API_VERSION: &str = "2026-10-21";
const FALLBACK_BETA: &str = "server-side-fallback-2026-07-01";

enum Credential {
    ApiKey(String),
    Bearer(String),
    /// None from the environment: `[provider] headers_command` supplies it (GRAFT-0214).
    FromHelper,
}

pub struct Anthropic {
    credential: Credential,
    base_url: String,
    effort: Option<String>,
    fallbacks: bool,
    /// Send `thinking: {type: adaptive}` to models that support it (GRAFT-0071).
    thinking: bool,
    /// Extra headers from `[provider] headers_command` (GRAFT-0214).
    helper: Option<std::sync::Arc<crate::headers::HeadersCommand>>,
}

impl std::fmt::Debug for Anthropic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Anthropic").field("base_url", &self.base_url).finish_non_exhaustive()
    }
}

impl Anthropic {
    /// Reads `ANTHROPIC_API_KEY` (or `ANTHROPIC_AUTH_TOKEN`) and `ANTHROPIC_BASE_URL`.
    pub fn from_env(effort: Option<String>) -> Result<Self, ProviderError> {
        Self::from_env_with(effort, None)
    }

    /// [`Anthropic::from_env`] with headers from a helper command (GRAFT-0214):
    /// then no key in the environment is needed, the helper supplies it.
    pub fn from_env_with(
        effort: Option<String>,
        helper: Option<std::sync::Arc<crate::headers::HeadersCommand>>,
    ) -> Result<Self, ProviderError> {
        let credential = match (env("ANTHROPIC_API_KEY"), env("ANTHROPIC_AUTH_TOKEN")) {
            (Some(key), _) => Credential::ApiKey(key),
            (None, Some(token)) => Credential::Bearer(token),
            (None, None) if helper.is_some() => Credential::FromHelper,
            (None, None) => {
                return Err(ProviderError::new(
                    ID,
                    ErrorKind::Config,
                    "no credentials: set ANTHROPIC_API_KEY (or ANTHROPIC_AUTH_TOKEN), or pick another model with --model",
                ));
            }
        };
        let base_url = env("ANTHROPIC_BASE_URL")
            .unwrap_or_else(|| "https://api.anthropic.com".into())
            .trim_end_matches('/')
            .into();
        // Server-side fallbacks are only accepted by the first-party API.
        let fallbacks =
            base_url == "https://api.anthropic.com" && env("OXGRAFT_ANTHROPIC_FALLBACKS").as_deref() != Some("0");
        Ok(Self { credential, base_url, effort, fallbacks, thinking: true, helper })
    }

    /// Explicit construction (tests, embedding). `fallbacks` enables server-side refusal fallbacks.
    pub fn new(api_key: &str, base_url: &str, effort: Option<String>, fallbacks: bool) -> Self {
        Self {
            credential: Credential::ApiKey(api_key.into()),
            base_url: base_url.trim_end_matches('/').into(),
            effort,
            fallbacks,
            thinking: true,
            helper: None,
        }
    }

    /// Add headers from a helper command to every request (GRAFT-0214).
    pub fn with_headers_command(mut self, helper: std::sync::Arc<crate::headers::HeadersCommand>) -> Self {
        self.helper = Some(helper);
        self
    }

    /// Turn adaptive thinking on or off (on by default for supporting models).
    pub fn with_thinking(mut self, on: bool) -> Self {
        self.thinking = on;
        self
    }

    pub fn request_body(&self, req: &CompletionRequest) -> Value {
        let mut body = json!({
            "model": req.model,
            "max_tokens": req.max_tokens,
            "messages": messages_json(req, ID),
            // Automatic prompt caching: the agent loop resends a growing, append-only
            // prefix every turn, which is exactly what caching rewards.
            "cache_control": {"type": "ephemeral"},
        });
        if !req.system.is_empty() {
            body["system"] = json!(req.system);
        }
        if !req.tools.is_empty() {
            body["tools"] = req
                .tools
                .iter()
                .map(|t| json!({"name": t.name, "description": t.description, "input_schema": t.input_schema}))
                .collect();
        }
        if let Some(effort) = &self.effort {
            body["output_config"] = json!({ "effort": effort });
        }
        if self.thinking && supports_adaptive_thinking(&req.model) {
            // The model decides how much to think per step; thinking blocks come back
            // as opaque blocks and are resent unchanged (append-only history).
            body["thinking"] = json!({"type": "adaptive"});
        }
        if self.fallbacks && supports_fallbacks(&req.model) {
            body["fallbacks"] = json!("default");
        }
        body
    }
}

/// Opus and Sonnet 4.6 and later, and every Fable model, take adaptive thinking.
/// Unknown or older models get no `thinking` field (the API's default applies).
pub fn supports_adaptive_thinking(model: &str) -> bool {
    let Some(rest) = model.strip_prefix("claude-") else { return false };
    if rest.starts_with("fable-") {
        return true;
    }
    let Some((family, version)) = rest.split_once('-') else { return false };
    if !matches!(family, "opus" | "sonnet") {
        return false;
    }
    let mut parts = version.split(['-', '.']).map(|p| p.parse::<u32>().ok());
    match (parts.next().flatten(), parts.next().flatten()) {
        (Some(major), _) if major >= 5 => true,
        (Some(4), Some(minor)) => (6..100).contains(&minor),
        _ => false,
    }
}

fn supports_fallbacks(model: &str) -> bool {
    matches!(model, "claude-opus-5-5" | "claude-opus-5" | "claude-sonnet-5-5" | "claude-fable-5-2" | "claude-fable-5-1")
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

fn image_json(media_type: &str, data: &str) -> Value {
    json!({"type": "image", "source": {"type": "base64", "media_type": media_type, "data": data}})
}

/// Claude on another platform (Bedrock, Vertex AI) takes the same Messages
/// body with these differences (GRAFT-0182, GRAFT-0183): the model goes in the
/// URL, not the body; `anthropic_version` names the platform's API version;
/// and prompt caching uses explicit `cache_control` breakpoints (on the
/// system prompt, or the last tool when there is none, and on the last
/// message's last block) rather than the first-party top-level field. Server-side
/// fallbacks are first-party only and never sent. Opaque blocks (thinking) are
/// those tagged with `provider`, so they go back only to the platform that
/// produced them.
pub(crate) fn platform_body(
    req: &CompletionRequest,
    provider: &str,
    anthropic_version: &str,
    thinking: bool,
    effort: Option<&str>,
) -> Value {
    let ephemeral = json!({"type": "ephemeral"});
    let mut messages = messages_json(req, provider);
    if let Some(block) = messages
        .last_mut()
        .and_then(|m| m["content"].as_array_mut())
        .and_then(|blocks| blocks.last_mut())
        .filter(|b| matches!(b["type"].as_str(), Some("text" | "image" | "tool_use" | "tool_result")))
    {
        block["cache_control"] = ephemeral.clone();
    }
    let mut body = json!({
        "anthropic_version": anthropic_version,
        "max_tokens": req.max_tokens,
        "messages": messages,
    });
    if !req.system.is_empty() {
        body["system"] = json!([{"type": "text", "text": req.system, "cache_control": ephemeral}]);
    }
    if !req.tools.is_empty() {
        let mut tools: Vec<Value> = req
            .tools
            .iter()
            .map(|t| json!({"name": t.name, "description": t.description, "input_schema": t.input_schema}))
            .collect();
        if req.system.is_empty()
            && let Some(last) = tools.last_mut()
        {
            last["cache_control"] = ephemeral;
        }
        body["tools"] = Value::Array(tools);
    }
    if let Some(effort) = effort {
        body["output_config"] = json!({ "effort": effort });
    }
    if thinking && supports_adaptive_thinking(&base_model_id(&req.model)) {
        body["thinking"] = json!({"type": "adaptive"});
    }
    body
}

/// The Claude model name inside a platform model id, so model checks
/// (adaptive thinking, images) work on it: Bedrock's
/// `us.anthropic.claude-sonnet-4-5-20250929-v1:0` (and inference profile ARNs
/// ending in such an id) and Vertex's `claude-sonnet-4-5@20250929` both give
/// `claude-sonnet-4-5`. An id with no Claude name in it (an application
/// inference profile ARN) comes back as it is.
pub fn base_model_id(model: &str) -> String {
    let mut id = model.rsplit('/').next().unwrap_or(model);
    if let Some(at) = id.find("anthropic.") {
        id = &id[at + "anthropic.".len()..];
    }
    id = id.split('@').next().unwrap_or(id);
    if let Some((head, tail)) = id.rsplit_once(':')
        && tail.chars().all(|c| c.is_ascii_digit())
    {
        id = head;
    }
    if let Some((head, tail)) = id.rsplit_once("-v")
        && !tail.is_empty()
        && tail.chars().all(|c| c.is_ascii_digit())
    {
        id = head;
    }
    if let Some((head, tail)) = id.rsplit_once('-')
        && tail.len() == 8
        && tail.chars().all(|c| c.is_ascii_digit())
    {
        id = head;
    }
    id.to_string()
}

fn messages_json(req: &CompletionRequest, provider: &str) -> Vec<Value> {
    req.messages
        .iter()
        .map(|m| {
            let mut content: Vec<Value> = m
                .content
                .iter()
                .filter_map(|b| match b {
                    Block::Text { text } if text.is_empty() => None,
                    Block::Text { text } => Some(json!({"type": "text", "text": text})),
                    Block::ToolUse { id, name, input } => {
                        // The API requires an object. Input that didn't parse (e.g. cut off
                        // by max_tokens) is kept as a string in history; send it wrapped,
                        // or every later request in the session would be rejected.
                        let input = if input.is_object() { input.clone() } else { json!({ "unparsed_input": input }) };
                        Some(json!({"type": "tool_use", "id": id, "name": name, "input": input}))
                    }
                    Block::ToolResult { tool_use_id, content, is_error, images } if images.is_empty() => Some(json!({
                        "type": "tool_result",
                        "tool_use_id": tool_use_id,
                        "content": if content.is_empty() { "(no output)" } else { content.as_str() },
                        "is_error": is_error,
                    })),
                    // Images a tool returned go inside its result, after the text
                    // (ADR 0016, GRAFT-0181): `content` becomes a list of blocks.
                    Block::ToolResult { tool_use_id, content, is_error, images } => {
                        let text = if content.is_empty() { "(no output)" } else { content.as_str() };
                        let mut parts = vec![json!({"type": "text", "text": text})];
                        parts.extend(images.iter().map(|i| image_json(&i.media_type, &i.data)));
                        Some(json!({
                            "type": "tool_result",
                            "tool_use_id": tool_use_id,
                            "content": parts,
                            "is_error": is_error,
                        }))
                    }
                    // Native image block with a base64 source (ADR 0014, GRAFT-0177).
                    Block::Image { media_type, data } => Some(image_json(media_type, data)),
                    Block::Opaque { provider: from, raw } if from == provider => Some(raw.clone()),
                    Block::Opaque { .. } => None,
                })
                .collect();
            if content.is_empty() {
                content.push(json!({"type": "text", "text": "(empty)"}));
            }
            let role = match m.role {
                Role::User => "user",
                Role::Assistant => "assistant",
            };
            json!({"role": role, "content": content})
        })
        .collect()
}

pub fn parse_response(v: &Value) -> Result<Completion, ProviderError> {
    parse_response_as(v, ID)
}

/// [`parse_response`] for a platform serving the same format (Bedrock,
/// Vertex): errors name `provider` and opaque blocks are tagged with it.
pub fn parse_response_as(v: &Value, provider: &str) -> Result<Completion, ProviderError> {
    let blocks = v
        .get("content")
        .and_then(Value::as_array)
        .ok_or_else(|| ProviderError::new(provider, ErrorKind::Protocol, "response has no content array"))?;
    let mut content = Vec::with_capacity(blocks.len());
    for b in blocks {
        match b.get("type").and_then(Value::as_str) {
            Some("text") => content.push(Block::Text { text: b["text"].as_str().unwrap_or_default().to_string() }),
            Some("tool_use") => content.push(Block::ToolUse {
                id: b["id"].as_str().unwrap_or_default().to_string(),
                name: b["name"].as_str().unwrap_or_default().to_string(),
                input: b.get("input").cloned().unwrap_or_else(|| json!({})),
            }),
            // thinking, redacted_thinking, fallback, server tool blocks, future types:
            // keep verbatim so they can be sent back unchanged (append-only history).
            _ => content.push(Block::Opaque { provider: provider.into(), raw: b.clone() }),
        }
    }
    let stop = match v.get("stop_reason").and_then(Value::as_str) {
        Some("end_turn") | Some("stop_sequence") => StopReason::EndTurn,
        Some("tool_use") => StopReason::ToolUse,
        // The context window, not max_tokens, cut the reply off (Claude 4.5
        // and later): the same cut-off reply for core (SPEC-0001 AC131).
        Some("max_tokens" | "model_context_window_exceeded") => StopReason::MaxTokens,
        Some("refusal") => StopReason::Refusal,
        Some(other) => StopReason::Other(other.to_string()),
        None => StopReason::Other("missing".into()),
    };
    let u = &v["usage"];
    let n = |k: &str| u.get(k).and_then(Value::as_u64).unwrap_or(0);
    let usage = Usage {
        input_tokens: n("input_tokens") + n("cache_read_input_tokens") + n("cache_creation_input_tokens"),
        output_tokens: n("output_tokens"),
        // Reported separately as well, so cache hits are visible (GRAFT-0146).
        cached_input_tokens: n("cache_read_input_tokens"),
    };
    Ok(Completion { content, stop, usage })
}

/// Rebuilds a Messages API response from its stream events (ADR 0007), so the
/// streaming path ends in the same `parse_response` as the blocking one.
#[derive(Debug)]
pub struct StreamState {
    provider: &'static str,
    message: Value,
    blocks: Vec<Value>,
    partial_json: Vec<String>,
    done: bool,
}

impl Default for StreamState {
    fn default() -> Self {
        Self::for_provider(ID)
    }
}

impl StreamState {
    /// A stream from `provider` (a platform serving the Messages format):
    /// errors name it and opaque blocks are tagged with it.
    pub fn for_provider(provider: &'static str) -> Self {
        Self { provider, message: Value::Null, blocks: Vec::new(), partial_json: Vec::new(), done: false }
    }

    /// Apply one event's `data` JSON; `on_text` gets text deltas.
    pub fn apply(&mut self, data: &str, on_text: &mut dyn FnMut(&str)) -> Result<(), ProviderError> {
        let v: Value = serde_json::from_str(data)
            .map_err(|e| ProviderError::new(self.provider, ErrorKind::Protocol, format!("bad stream event: {e}")))?;
        let index = v.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
        match v.get("type").and_then(Value::as_str) {
            Some("message_start") => self.message = v["message"].clone(),
            Some("content_block_start") => {
                while self.blocks.len() <= index {
                    self.blocks.push(Value::Null);
                    self.partial_json.push(String::new());
                }
                self.blocks[index] = v["content_block"].clone();
            }
            Some("content_block_delta") => {
                let Some(block) = self.blocks.get_mut(index) else {
                    return Err(ProviderError::new(
                        self.provider,
                        ErrorKind::Protocol,
                        "delta for a block that never started",
                    ));
                };
                let delta = &v["delta"];
                let append = |block: &mut Value, key: &str, piece: &str| {
                    let current = block.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
                    block[key] = json!(current + piece);
                };
                let piece = |key: &str| delta.get(key).and_then(Value::as_str).unwrap_or_default();
                match delta.get("type").and_then(Value::as_str) {
                    Some("text_delta") => {
                        append(block, "text", piece("text"));
                        if !piece("text").is_empty() {
                            on_text(piece("text"));
                        }
                    }
                    Some("input_json_delta") => self.partial_json[index].push_str(piece("partial_json")),
                    Some("thinking_delta") => append(block, "thinking", piece("thinking")),
                    Some("signature_delta") => append(block, "signature", piece("signature")),
                    Some("citations_delta") => {
                        if !block["citations"].is_array() {
                            block["citations"] = json!([]);
                        }
                        if let Some(list) = block["citations"].as_array_mut() {
                            list.push(delta["citation"].clone());
                        }
                    }
                    _ => {}
                }
            }
            Some("content_block_stop") => {
                if let (Some(block), Some(partial)) = (self.blocks.get_mut(index), self.partial_json.get(index))
                    && !partial.is_empty()
                {
                    // Unparseable input stays a string; core re-asks the model (GRAFT-0044).
                    block["input"] = serde_json::from_str(partial).unwrap_or_else(|_| json!(partial));
                }
            }
            Some("message_delta") => {
                if let Some(delta) = v["delta"].as_object() {
                    for (k, val) in delta {
                        self.message[k] = val.clone();
                    }
                }
                if let Some(usage) = v["usage"].as_object() {
                    if !self.message["usage"].is_object() {
                        self.message["usage"] = json!({});
                    }
                    for (k, val) in usage {
                        if !val.is_null() {
                            self.message["usage"][k] = val.clone();
                        }
                    }
                }
            }
            Some("message_stop") => self.done = true,
            Some("error") => {
                let message = crate::http::cut_message(
                    v.pointer("/error/message").and_then(Value::as_str).unwrap_or("stream error"),
                );
                // A refusal names its type, as an HTTP error does (GRAFT-0223).
                let message = match v.pointer("/error/type").and_then(Value::as_str) {
                    Some(kind @ ("authentication_error" | "permission_error")) => {
                        format!("{message} (error type: {kind})")
                    }
                    _ => message,
                };
                let mut err =
                    ProviderError::new(self.provider, ErrorKind::BadRequest, format!("stream error: {message}"));
                // An error event carries the error type Anthropic documents
                // for each HTTP status, not the status itself: take the
                // documented status, so retries and a fallback chain treat it
                // as the same error sent before the stream (SPEC-0001 AC133).
                if let Some(status) = v.pointer("/error/type").and_then(Value::as_str).and_then(error_type_status) {
                    err.kind = crate::http::classify(status);
                    err.status = Some(status);
                }
                return Err(err);
            }
            _ => {} // ping and future event types
        }
        Ok(())
    }

    /// The completed response, or a transient error if the stream ended early.
    pub fn finish(mut self) -> Result<Completion, ProviderError> {
        if !self.done {
            return Err(ProviderError::new(self.provider, ErrorKind::Transient, "stream ended before message_stop"));
        }
        self.message["content"] = Value::Array(self.blocks.into_iter().filter(|b| !b.is_null()).collect());
        parse_response_as(&self.message, self.provider)
    }
}

/// The HTTP status Anthropic documents for an error `type`
/// (docs.anthropic.com, "Errors"), for errors sent inside a stream.
fn error_type_status(kind: &str) -> Option<u16> {
    Some(match kind {
        "invalid_request_error" => 400,
        "authentication_error" => 401,
        "billing_error" => 402,
        "permission_error" => 403,
        "not_found_error" => 404,
        "request_too_large" => 413,
        "rate_limit_error" => 429,
        "api_error" => 500,
        "timeout_error" => 504,
        "overloaded_error" => 529,
        _ => return None,
    })
}

impl Anthropic {
    fn headers(&self, req: &CompletionRequest) -> Vec<(&'static str, String)> {
        let mut headers =
            vec![("anthropic-version", API_VERSION.to_string()), ("content-type", "application/json".into())];
        match &self.credential {
            Credential::ApiKey(k) => headers.push(("x-api-key", k.clone())),
            Credential::Bearer(t) => headers.push(("authorization", format!("Bearer {t}"))),
            Credential::FromHelper => {}
        }
        if self.fallbacks && supports_fallbacks(&req.model) {
            headers.push(("anthropic-beta", FALLBACK_BETA.into()));
        }
        headers
    }
}

impl Provider for Anthropic {
    fn id(&self) -> &str {
        ID
    }

    /// Every Claude model since Claude 3 takes images (ADR 0014).
    fn accepts_images(&self, model: &str) -> bool {
        model.starts_with("claude-")
    }

    fn stream(&self, req: &CompletionRequest, on_text: &mut dyn FnMut(&str)) -> Result<Completion, ProviderError> {
        let mut body = self.request_body(req);
        body["stream"] = json!(true);
        let url = format!("{}/v1/messages", self.base_url);
        // A refused helper header is fetched again only before anything was shown.
        let shown = std::cell::Cell::new(false);
        crate::headers::send(
            self.helper.as_deref(),
            ID,
            &self.headers(req),
            &mut |headers| {
                let mut state = StreamState::default();
                crate::http::post_sse(ID, &url, headers, &body, Duration::from_secs(600), &mut |_, data| {
                    state.apply(data, &mut |t| {
                        shown.set(true);
                        on_text(t)
                    })
                })?;
                state.finish()
            },
            &|| !shown.get(),
        )
    }

    fn complete(&self, req: &CompletionRequest) -> Result<Completion, ProviderError> {
        let url = format!("{}/v1/messages", self.base_url);
        let body = self.request_body(req);
        let v = crate::headers::send(
            self.helper.as_deref(),
            ID,
            &self.headers(req),
            &mut |headers| post_json(ID, &url, headers, &body, Duration::from_secs(600)),
            &|| true,
        )?;
        parse_response(&v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxgraft_seams::{Message, ToolSpec};

    fn provider() -> Anthropic {
        Anthropic {
            thinking: true,
            credential: Credential::ApiKey("k".into()),
            base_url: "https://api.anthropic.com".into(),
            effort: Some("high".into()),
            fallbacks: true,
            helper: None,
        }
    }

    // SPEC-0001 AC2
    #[test]
    fn serialises_requests_in_api_shape() {
        let thinking = json!({"type": "thinking", "thinking": "", "signature": "sig"});
        let req = CompletionRequest {
            model: DEFAULT_MODEL.into(),
            system: "sys".into(),
            messages: vec![
                Message::user("hi"),
                Message::assistant(vec![
                    Block::Opaque { provider: ID.into(), raw: thinking.clone() },
                    Block::Opaque { provider: "openai".into(), raw: json!({}) },
                    Block::ToolUse { id: "t1".into(), name: "read".into(), input: json!({"path": "a"}) },
                ]),
                Message { role: Role::User, content: vec![Block::tool_result("t1", "x", false)] },
            ],
            tools: vec![ToolSpec {
                name: "read".into(),
                description: "d".into(),
                input_schema: json!({"type": "object"}),
            }],
            max_tokens: 16000,
            session_id: None,
        };
        let body = provider().request_body(&req);
        assert_eq!(body["system"], "sys");
        assert_eq!(body["tools"][0]["input_schema"]["type"], "object");
        assert_eq!(body["output_config"]["effort"], "high");
        assert_eq!(body["fallbacks"], "default");
        let assistant = body["messages"][1]["content"].as_array().unwrap();
        assert_eq!(assistant.len(), 2, "foreign opaque block dropped");
        assert_eq!(assistant[0], thinking, "own opaque block sent back verbatim");
        assert_eq!(body["messages"][2]["content"][0]["type"], "tool_result");
        assert!(body.get("temperature").is_none());
    }

    // SPEC-0001 AC41 (GRAFT-0177): images go out as native base64 image blocks,
    // in the order they were attached, next to the text.
    #[test]
    fn images_are_sent_as_base64_image_blocks() {
        let req = CompletionRequest {
            model: DEFAULT_MODEL.into(),
            system: String::new(),
            messages: vec![Message {
                role: Role::User,
                content: vec![
                    Block::Image { media_type: "image/png".into(), data: "AAAA".into() },
                    Block::text("what is this?"),
                ],
            }],
            tools: vec![],
            max_tokens: 10,
            session_id: None,
        };
        let body = provider().request_body(&req);
        let content = &body["messages"][0]["content"];
        assert_eq!(
            content[0],
            json!({"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "AAAA"}})
        );
        assert_eq!(content[1], json!({"type": "text", "text": "what is this?"}));
        assert!(provider().accepts_images(DEFAULT_MODEL));
        assert!(!provider().accepts_images("not-claude"));
    }

    // SPEC-0001 AC51 (GRAFT-0181): an image a tool returned goes inside its
    // `tool_result`, after the text; a result without images keeps a string.
    #[test]
    fn tool_result_images_go_inside_the_tool_result() {
        let image = oxgraft_seams::ToolImage { media_type: "image/jpeg".into(), data: "/9j/".into() };
        let req = CompletionRequest {
            model: DEFAULT_MODEL.into(),
            system: String::new(),
            messages: vec![Message {
                role: Role::User,
                content: vec![
                    Block::ToolResult {
                        tool_use_id: "t1".into(),
                        content: "`a.jpg` is an image".into(),
                        is_error: false,
                        images: vec![image],
                    },
                    Block::tool_result("t2", "plain", false),
                ],
            }],
            tools: vec![],
            max_tokens: 10,
            session_id: None,
        };
        let body = provider().request_body(&req);
        let content = &body["messages"][0]["content"];
        assert_eq!(
            content[0],
            json!({"type": "tool_result", "tool_use_id": "t1", "is_error": false, "content": [
                {"type": "text", "text": "`a.jpg` is an image"},
                {"type": "image", "source": {"type": "base64", "media_type": "image/jpeg", "data": "/9j/"}},
            ]})
        );
        assert_eq!(content[1]["content"], "plain");
        assert_eq!(content.as_array().unwrap().len(), 2, "no image block outside the result");
    }

    // SPEC-0001 AC3
    #[test]
    fn parses_responses() {
        let v = json!({
            "content": [
                {"type": "thinking", "thinking": "", "signature": "s"},
                {"type": "text", "text": "ok"},
                {"type": "tool_use", "id": "t", "name": "bash", "input": {"command": "ls"}}
            ],
            "stop_reason": "tool_use",
            "usage": {"input_tokens": 10, "cache_read_input_tokens": 5, "output_tokens": 3}
        });
        let c = parse_response(&v).unwrap();
        assert_eq!(c.stop, StopReason::ToolUse);
        assert!(matches!(c.content[0], Block::Opaque { .. }));
        assert_eq!(c.usage, Usage { input_tokens: 15, output_tokens: 3, cached_input_tokens: 5 });
        assert_eq!(
            parse_response(&json!({"content": [], "stop_reason": "refusal"})).unwrap().stop,
            StopReason::Refusal
        );
        assert!(parse_response(&json!({})).is_err());
    }

    #[test]
    fn fallbacks_only_for_supported_models() {
        let mut req = CompletionRequest {
            model: "claude-haiku-5-5".into(),
            system: String::new(),
            messages: vec![Message::user("x")],
            tools: vec![],
            max_tokens: 10,
            session_id: None,
        };
        assert!(provider().request_body(&req).get("fallbacks").is_none());
        req.model = DEFAULT_MODEL.into();
        assert!(provider().request_body(&req).get("fallbacks").is_some());
    }

    // SPEC-0001 AC10 (GRAFT-0071): adaptive thinking for models that support it.
    #[test]
    fn adaptive_thinking_for_supported_models() {
        for m in [
            "claude-opus-5-5",
            "claude-sonnet-5-5",
            "claude-fable-5-2",
            "claude-opus-4-6",
            "claude-sonnet-4-6",
            "claude-opus-4-8",
        ] {
            assert!(supports_adaptive_thinking(m), "{m}");
        }
        for m in ["claude-haiku-5-5", "claude-sonnet-4-5", "claude-opus-4-1", "claude-3-7-sonnet", "gpt-x"] {
            assert!(!supports_adaptive_thinking(m), "{m}");
        }
        let mut req = CompletionRequest {
            model: DEFAULT_MODEL.into(),
            system: String::new(),
            messages: vec![Message::user("x")],
            tools: vec![],
            max_tokens: 10,
            session_id: None,
        };
        assert_eq!(provider().request_body(&req)["thinking"]["type"], "adaptive");
        assert!(provider().with_thinking(false).request_body(&req).get("thinking").is_none());
        req.model = "claude-haiku-5-5".into();
        assert!(provider().request_body(&req).get("thinking").is_none());
    }

    // SPEC-0001 AC8: unparseable tool input (kept as a string) is sent as an object.
    #[test]
    fn non_object_tool_input_is_sent_wrapped() {
        let req = CompletionRequest {
            model: DEFAULT_MODEL.into(),
            system: String::new(),
            messages: vec![
                Message::user("x"),
                Message::assistant(vec![Block::ToolUse {
                    id: "t".into(),
                    name: "write".into(),
                    input: json!("{\"path\": \"a"),
                }]),
            ],
            tools: vec![],
            max_tokens: 10,
            session_id: None,
        };
        let body = provider().request_body(&req);
        let input = &body["messages"][1]["content"][0]["input"];
        assert!(input.is_object(), "{body}");
        assert_eq!(input["unparsed_input"], "{\"path\": \"a");
    }

    // SPEC-0001 AC8: the stream rebuilds the same completion as the blocking response.
    #[test]
    fn stream_events_rebuild_the_response() {
        let events = [
            r#"{"type":"message_start","message":{"id":"m","type":"message","role":"assistant","content":[],"usage":{"input_tokens":10,"cache_read_input_tokens":4,"output_tokens":1}}}"#,
            r#"{"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"","signature":""}}"#,
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"plan "}}"#,
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"it"}}"#,
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"SIG"}}"#,
            r#"{"type":"content_block_stop","index":0}"#,
            r#"{"type":"ping"}"#,
            r#"{"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}"#,
            r#"{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Hel"}}"#,
            r#"{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"lo"}}"#,
            r#"{"type":"content_block_stop","index":1}"#,
            r#"{"type":"content_block_start","index":2,"content_block":{"type":"tool_use","id":"t1","name":"read","input":{}}}"#,
            r#"{"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"{\"pa"}}"#,
            r#"{"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"th\":\"a.rs\"}"}}"#,
            r#"{"type":"content_block_stop","index":2}"#,
            r#"{"type":"message_delta","delta":{"stop_reason":"tool_use","stop_sequence":null},"usage":{"output_tokens":42}}"#,
            r#"{"type":"message_stop"}"#,
        ];
        let mut state = StreamState::default();
        let mut text = Vec::new();
        for e in events {
            state.apply(e, &mut |t| text.push(t.to_string())).unwrap();
        }
        assert_eq!(text, vec!["Hel", "lo"]);
        let c = state.finish().unwrap();
        assert_eq!(c.stop, StopReason::ToolUse);
        assert_eq!(c.usage, Usage { input_tokens: 14, output_tokens: 42, cached_input_tokens: 4 });
        match &c.content[0] {
            Block::Opaque { raw, .. } => {
                assert_eq!(raw["thinking"], "plan it");
                assert_eq!(raw["signature"], "SIG");
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(c.content[1], Block::Text { text: "Hello".into() });
        assert_eq!(
            c.content[2],
            Block::ToolUse { id: "t1".into(), name: "read".into(), input: json!({"path": "a.rs"}) }
        );
    }

    #[test]
    fn stream_errors_and_early_ends() {
        let mut state = StreamState::default();
        let err = state
            .apply(r#"{"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#, &mut |_| {})
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Transient);
        let mut state = StreamState::default();
        state.apply(r#"{"type":"message_start","message":{"content":[]}}"#, &mut |_| {}).unwrap();
        assert_eq!(state.finish().unwrap_err().kind, ErrorKind::Transient);
        let mut state = StreamState::default();
        assert!(state.apply(r#"{"type":"content_block_delta","index":3,"delta":{}}"#, &mut |_| {}).is_err());
    }

    // SPEC-0001 AC131 (review fix, iteration 615): a reply the context window cut off is
    // cut off like one that hit max_tokens, so core refuses its tool calls
    // and asks for a continuation instead of treating it as done.
    #[test]
    fn a_context_window_stop_is_a_cut_off_reply() {
        let v = json!({
            "content": [{"type": "tool_use", "id": "t", "name": "write", "input": {"path": "a.txt"}}],
            "stop_reason": "model_context_window_exceeded",
            "usage": {}
        });
        assert_eq!(parse_response(&v).unwrap().stop, StopReason::MaxTokens);
        assert_eq!(parse_response_as(&v, "vertex").unwrap().stop, StopReason::MaxTokens);
    }

    // SPEC-0001 AC133 (review fix, iteration 615): an error event in the
    // stream is classified like the HTTP status Anthropic documents for its
    // type: timeouts are retried and move a fallback chain, a billing error
    // is a quota error.
    #[test]
    fn stream_error_types_carry_their_documented_status() {
        let error = |kind: &str| {
            let mut state = StreamState::default();
            state.apply(r#"{"type":"message_start","message":{"content":[],"usage":{}}}"#, &mut |_| {}).unwrap();
            let event = json!({"type": "error", "error": {"type": kind, "message": "m"}}).to_string();
            state.apply(&event, &mut |_| {}).unwrap_err()
        };
        for (kind, status) in
            [("timeout_error", 504), ("overloaded_error", 529), ("api_error", 500), ("rate_limit_error", 429)]
        {
            let e = error(kind);
            assert!(e.retryable(), "{kind}: {e:?}");
            assert_eq!(e.status, Some(status), "{kind}");
            assert!(crate::fallback::Cause::of(&e).is_some(), "{kind}: the chain moves");
        }
        let billing = error("billing_error");
        assert!(!billing.retryable());
        assert_eq!(crate::fallback::Cause::of(&billing), Some(crate::fallback::Cause::Quota));
        assert_eq!(error("authentication_error").kind, ErrorKind::Auth);
        assert_eq!(error("invalid_request_error").kind, ErrorKind::BadRequest);
        // SPEC-0001 AC138: the message is cut like one from an error body.
        let mut state = StreamState::default();
        let long = json!({"type": "error", "error": {"type": "api_error", "message": "x".repeat(900)}}).to_string();
        assert_eq!(state.apply(&long, &mut |_| {}).unwrap_err().message, format!("stream error: {}", "x".repeat(500)));
        let unknown = error("some_future_error");
        assert_eq!((unknown.kind, unknown.status), (ErrorKind::BadRequest, None));
        // SPEC-0001 AC160 (GRAFT-0223): a refusal names its type, as over HTTP.
        let refused = error("permission_error");
        assert_eq!((refused.kind, refused.status), (ErrorKind::Auth, Some(403)));
        assert_eq!(refused.message, "stream error: m (error type: permission_error)");
        assert_eq!(error("api_error").message, "stream error: m");
    }
}

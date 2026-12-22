//! OpenAI-compatible Chat Completions: OpenAI, OpenRouter, DeepSeek, Groq,
//! Gemini's OpenAI endpoint, xAI, Mistral, Ollama, LM Studio, or any base URL.

use std::time::Duration;

use oxgraft_seams::{
    Block, Completion, CompletionRequest, ErrorKind, Provider, ProviderError, Role, StopReason, Usage,
};
use serde_json::{Value, json};

use crate::http::post_json;

/// A known OpenAI-compatible endpoint.
#[derive(Debug, Clone, Copy)]
pub struct Preset {
    pub id: &'static str,
    pub base_url: &'static str,
    /// Env var holding the API key; `None` for local servers.
    pub key_env: Option<&'static str>,
    /// Env var that overrides the base URL.
    pub base_env: &'static str,
    pub example: &'static str,
    /// Send `stream_options.include_usage` when streaming (servers known to accept it).
    pub stream_usage: bool,
}

pub const PRESETS: &[Preset] = &[
    Preset {
        id: "openai",
        base_url: "https://api.openai.com/v1",
        key_env: Some("OPENAI_API_KEY"),
        base_env: "OPENAI_BASE_URL",
        stream_usage: true,
        example: "openai/<model>",
    },
    Preset {
        id: "openrouter",
        base_url: "https://openrouter.ai/api/v1",
        key_env: Some("OPENROUTER_API_KEY"),
        base_env: "OPENROUTER_BASE_URL",
        stream_usage: true,
        example: "openrouter/<vendor>/<model>",
    },
    Preset {
        id: "deepseek",
        base_url: "https://api.deepseek.com/v1",
        key_env: Some("DEEPSEEK_API_KEY"),
        base_env: "DEEPSEEK_BASE_URL",
        stream_usage: true,
        example: "deepseek/<model>",
    },
    Preset {
        id: "groq",
        base_url: "https://api.groq.com/openai/v1",
        key_env: Some("GROQ_API_KEY"),
        base_env: "GROQ_BASE_URL",
        stream_usage: false,
        example: "groq/<model>",
    },
    Preset {
        id: "gemini",
        base_url: "https://generativelanguage.googleapis.com/v1beta/openai",
        key_env: Some("GEMINI_API_KEY"),
        base_env: "GEMINI_BASE_URL",
        stream_usage: false,
        example: "gemini/<model>",
    },
    Preset {
        id: "xai",
        base_url: "https://api.x.ai/v1",
        key_env: Some("XAI_API_KEY"),
        base_env: "XAI_BASE_URL",
        stream_usage: false,
        example: "xai/<model>",
    },
    Preset {
        id: "mistral",
        base_url: "https://api.mistral.ai/v1",
        key_env: Some("MISTRAL_API_KEY"),
        base_env: "MISTRAL_BASE_URL",
        stream_usage: false,
        example: "mistral/<model>",
    },
    Preset {
        id: "ollama",
        base_url: "http://localhost:11434/v1",
        key_env: None,
        base_env: "OLLAMA_BASE_URL",
        stream_usage: false,
        example: "ollama/<model>",
    },
    Preset {
        id: "lmstudio",
        base_url: "http://localhost:1234/v1",
        key_env: None,
        base_env: "LMSTUDIO_BASE_URL",
        stream_usage: false,
        example: "lmstudio/<model>",
    },
    Preset {
        id: "compatible",
        base_url: "http://localhost:8000/v1",
        key_env: Some("OXGRAFT_COMPATIBLE_API_KEY"),
        base_env: "OXGRAFT_COMPATIBLE_BASE_URL",
        stream_usage: false,
        example: "compatible/<model> (any OpenAI-compatible server)",
    },
];

pub struct OpenAiCompatible {
    preset: Preset,
    base_url: String,
    api_key: Option<String>,
    /// Extra headers from `[provider] headers_command` (GRAFT-0214).
    helper: Option<std::sync::Arc<crate::headers::HeadersCommand>>,
}

impl std::fmt::Debug for OpenAiCompatible {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenAiCompatible").field("id", &self.preset.id).field("base_url", &self.base_url).finish()
    }
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

impl OpenAiCompatible {
    pub fn from_env(preset: Preset) -> Result<Self, ProviderError> {
        Self::from_env_with(preset, None)
    }

    /// [`OpenAiCompatible::from_env`] with headers from a helper command
    /// (GRAFT-0214): then no key in the environment is needed.
    pub fn from_env_with(
        preset: Preset,
        helper: Option<std::sync::Arc<crate::headers::HeadersCommand>>,
    ) -> Result<Self, ProviderError> {
        let base_url = env(preset.base_env).unwrap_or_else(|| preset.base_url.into()).trim_end_matches('/').to_string();
        let api_key = preset.key_env.and_then(env);
        let local = preset.key_env.is_none() || preset.id == "compatible";
        if api_key.is_none() && !local && helper.is_none() {
            return Err(ProviderError::new(
                preset.id,
                ErrorKind::Config,
                format!("no credentials: set {} or pick another model with --model", preset.key_env.unwrap_or("")),
            ));
        }
        Ok(Self { preset, base_url, api_key, helper })
    }

    /// Explicit construction (tests, embedding).
    pub fn new(preset: Preset, base_url: &str, api_key: Option<String>) -> Self {
        Self { preset, base_url: base_url.trim_end_matches('/').into(), api_key, helper: None }
    }

    /// Add headers from a helper command to every request (GRAFT-0214).
    pub fn with_headers_command(mut self, helper: std::sync::Arc<crate::headers::HeadersCommand>) -> Self {
        self.helper = Some(helper);
        self
    }

    pub fn request_body(&self, req: &CompletionRequest) -> Value {
        let mut body = json!({ "model": req.model, "messages": messages_json(req) });
        // OpenAI's own API wants max_completion_tokens; most compatible servers accept max_tokens.
        let key = if self.preset.id == "openai" { "max_completion_tokens" } else { "max_tokens" };
        body[key] = json!(req.max_tokens);
        if !req.tools.is_empty() {
            body["tools"] = req
                .tools
                .iter()
                .map(|t| {
                    json!({"type": "function", "function": {
                        "name": t.name, "description": t.description, "parameters": t.input_schema
                    }})
                })
                .collect();
        }
        // Prompt-cache routing (GRAFT-0146, after OpenHands): OpenAI keys its cache by
        // `prompt_cache_key`; OpenRouter keeps a `session_id` on one upstream. Other
        // servers may reject unknown fields, so only these two presets get them.
        if let Some(id) = req.session_id.as_deref().filter(|id| !id.is_empty()) {
            match self.preset.id {
                "openai" => body["prompt_cache_key"] = json!(id),
                "openrouter" => body["session_id"] = json!(id),
                _ => {}
            }
        }
        body
    }
}

fn image_part(media_type: &str, data: &str) -> Value {
    json!({"type": "image_url", "image_url": {"url": format!("data:{media_type};base64,{data}")}})
}

fn messages_json(req: &CompletionRequest) -> Vec<Value> {
    let mut out = Vec::new();
    if !req.system.is_empty() {
        out.push(json!({"role": "system", "content": req.system}));
    }
    for m in &req.messages {
        match m.role {
            Role::User => {
                // Tool results must directly follow the assistant tool_calls message.
                // A tool message carries text only, so images a tool returned
                // follow the tool messages in one user message, each labelled
                // with its call id (ADR 0016, GRAFT-0181).
                let mut tool_parts = Vec::new();
                for b in &m.content {
                    if let Block::ToolResult { tool_use_id, content, is_error, images } = b {
                        let content = if *is_error { format!("ERROR: {content}") } else { content.clone() };
                        out.push(json!({"role": "tool", "tool_call_id": tool_use_id, "content": content}));
                        if !images.is_empty() {
                            tool_parts.push(json!({"type": "text", "text": format!(
                                "[The image(s) returned by tool call {tool_use_id}, which tool messages can't carry:]"
                            )}));
                            tool_parts.extend(images.iter().map(|i| image_part(&i.media_type, &i.data)));
                        }
                    }
                }
                if m.has_images() || !tool_parts.is_empty() {
                    // Content parts in block order; images as data: URIs (ADR 0014, GRAFT-0177).
                    let mut parts = tool_parts;
                    parts.extend(m.content.iter().filter_map(|b| match b {
                        Block::Text { text } if !text.is_empty() => Some(json!({"type": "text", "text": text})),
                        Block::Image { media_type, data } => Some(image_part(media_type, data)),
                        _ => None,
                    }));
                    out.push(json!({"role": "user", "content": parts}));
                    continue;
                }
                let text = m.text();
                if !text.is_empty() {
                    out.push(json!({"role": "user", "content": text}));
                }
            }
            Role::Assistant => {
                let calls: Vec<Value> = m
                    .tool_uses()
                    .into_iter()
                    .map(|(id, name, input)| {
                        let arguments = match input {
                            Value::String(s) => s.clone(),
                            other => other.to_string(),
                        };
                        json!({"id": id, "type": "function", "function": {"name": name, "arguments": arguments}})
                    })
                    .collect();
                let text = m.text();
                let mut msg =
                    json!({"role": "assistant", "content": if text.is_empty() { Value::Null } else { json!(text) }});
                if !calls.is_empty() {
                    msg["tool_calls"] = json!(calls);
                } else if text.is_empty() {
                    msg["content"] = json!("(empty)");
                }
                out.push(msg);
            }
        }
    }
    out
}

/// Between a reply's text and its structured refusal, streamed or not
/// (SPEC-0001 AC142).
const REFUSAL_SEPARATOR: &str = "\n\n";

pub fn parse_response(provider: &str, v: &Value) -> Result<Completion, ProviderError> {
    let choice = v
        .pointer("/choices/0")
        .ok_or_else(|| ProviderError::new(provider, ErrorKind::Protocol, "response has no choices"))?;
    let message = &choice["message"];
    let mut content = Vec::new();
    let text = message.get("content").and_then(Value::as_str).filter(|t| !t.is_empty());
    // A structured refusal (`message.refusal`, content null, finish_reason
    // `stop`) is a refusal, not an empty end of turn: its text is kept and
    // the stop reason says so (SPEC-0001 AC141, after OpenCode v2.5.1).
    // Text and refusal make one text block with a blank line between them,
    // as they are shown while streaming (SPEC-0001 AC142).
    let refusal = message.get("refusal").and_then(Value::as_str).filter(|r| !r.trim().is_empty());
    match (text, refusal) {
        (Some(t), Some(r)) => content.push(Block::Text { text: format!("{t}{REFUSAL_SEPARATOR}{r}") }),
        (Some(t), None) | (None, Some(t)) => content.push(Block::Text { text: t.to_string() }),
        (None, None) => {}
    }
    let mut has_calls = false;
    if let Some(calls) = message.get("tool_calls").and_then(Value::as_array) {
        for (i, call) in calls.iter().enumerate() {
            has_calls = true;
            let raw_args = call.pointer("/function/arguments");
            let input = match raw_args {
                Some(Value::String(s)) if s.trim().is_empty() => json!({}),
                // Malformed JSON stays a string; the tool's validation reports it (SPEC-0001 AC4).
                Some(Value::String(s)) => serde_json::from_str(s).unwrap_or_else(|_| Value::String(s.clone())),
                Some(other) => other.clone(),
                None => json!({}),
            };
            content.push(Block::ToolUse {
                id: call.get("id").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| format!("call_{i}")),
                name: call.pointer("/function/name").and_then(Value::as_str).unwrap_or_default().to_string(),
                input,
            });
        }
    }
    let finish = choice.get("finish_reason").and_then(Value::as_str);
    // Gateways report an upstream failure as finish_reason "error" (GRAFT-0132,
    // after pi): with nothing produced, it is a transient failure worth a retry.
    if matches!(finish, Some("error" | "network_error")) && content.is_empty() {
        return Err(ProviderError::new(
            provider,
            ErrorKind::Transient,
            "the stream ended with finish_reason \"error\"",
        ));
    }
    // A structured refusal is a refusal whatever the finish reason, `length`
    // included (SPEC-0001 AC141, AC142). A cut-off or filtered reply stays
    // one even with tool calls: core must not run the calls of a reply the
    // output limit cut (SPEC-0001 AC132). Other reasons with calls (some
    // servers say `stop`) are tool use.
    let stop = match finish {
        _ if refusal.is_some() => StopReason::Refusal,
        Some("length") => StopReason::MaxTokens,
        Some("content_filter") => StopReason::Refusal,
        _ if has_calls => StopReason::ToolUse,
        Some("stop") | None => StopReason::EndTurn,
        Some("tool_calls") | Some("function_call") => StopReason::ToolUse,
        Some(other) => StopReason::Other(other.to_string()),
    };
    let n = |p: &str| v.pointer(p).and_then(Value::as_u64).unwrap_or(0);
    let (prompt, completion) = (n("/usage/prompt_tokens"), n("/usage/completion_tokens"));
    // Some gateways count reasoning outside completion_tokens (GRAFT-0132, after
    // goose): when prompt + completion + reasoning == total, add it back.
    let reasoning = n("/usage/completion_tokens_details/reasoning_tokens").max(n("/usage/reasoning_tokens"));
    let total = n("/usage/total_tokens");
    let output = if reasoning > 0 && total > 0 && prompt + completion + reasoning == total {
        completion + reasoning
    } else {
        completion
    };
    // Cached prompt tokens are part of prompt_tokens (GRAFT-0146); some gateways
    // report them at the top level instead.
    let cached = n("/usage/prompt_tokens_details/cached_tokens").max(n("/usage/cached_tokens")).min(prompt);
    let usage = Usage { input_tokens: prompt, output_tokens: output, cached_input_tokens: cached };
    Ok(Completion { content, stop, usage })
}

impl OpenAiCompatible {
    fn headers(&self) -> Vec<(&'static str, String)> {
        let mut headers = vec![("content-type", "application/json".to_string())];
        if let Some(key) = &self.api_key {
            headers.push(("authorization", format!("Bearer {key}")));
        }
        headers
    }
}

/// An `error` chunk inside a stream. Gateways (OpenRouter among them) pass
/// an upstream failure on this way, with its HTTP status as a numeric
/// `code`: classified like that status, so a client error such as an
/// oversized prompt is not retried (SPEC-0001 AC134). Without a status, a
/// code or type that names a client error is one; anything else is
/// transient, as a broken stream is.
fn stream_error(provider: &str, err: &Value, chunk: &str) -> ProviderError {
    let message = err.get("message").and_then(Value::as_str).unwrap_or("stream error");
    let message = crate::http::cut_message(message);
    let mut e = ProviderError::new(provider, ErrorKind::Transient, format!("stream error: {message}"));
    let code = err.get("code");
    let status = code
        .and_then(|c| c.as_u64().or_else(|| c.as_str()?.trim().parse().ok()))
        .filter(|c| (400..600).contains(c))
        .map(|c| c as u16);
    if let Some(status) = status {
        e.kind = crate::http::classify(status);
        e.status = Some(status);
    } else {
        let names = [code, err.get("type")]
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_ascii_lowercase)
            .collect::<Vec<_>>();
        const CLIENT: &[&str] = &["invalid_request", "context_length", "bad_request", "invalid_prompt"];
        if names.iter().any(|n| CLIENT.iter().any(|c| n.contains(c))) {
            e.kind = ErrorKind::BadRequest;
        }
    }
    // Out of quota or credit: waiting won't help (GRAFT-0156).
    if e.kind == ErrorKind::Transient && crate::http::is_billing_error(provider, chunk, false) {
        e.kind = ErrorKind::BadRequest;
    }
    e
}

/// Rebuilds a chat completion from its streamed chunks (ADR 0007), ending in the
/// same `parse_response` as the blocking path.
#[derive(Debug, Default)]
pub struct StreamState {
    text: String,
    /// Streamed `delta.refusal` pieces (SPEC-0001 AC141).
    refusal: String,
    /// Whether the refusal began before any text: the part that begins
    /// first streams live and comes first in the reply; the other is held
    /// and shown when the stream finishes (SPEC-0001 AC143).
    refusal_first: bool,
    calls: Vec<Value>,
    /// The call each server `index` currently continues (a new `id` at a
    /// known index starts a new call, SPEC-0001 AC130).
    slots: std::collections::HashMap<u64, usize>,
    finish_reason: Value,
    usage: Value,
    done: bool,
}

impl StreamState {
    pub fn apply(&mut self, provider: &str, data: &str, on_text: &mut dyn FnMut(&str)) -> Result<(), ProviderError> {
        if data.trim() == "[DONE]" {
            self.done = true;
            return Ok(());
        }
        let v: Value = serde_json::from_str(data)
            .map_err(|e| ProviderError::new(provider, ErrorKind::Protocol, format!("bad stream chunk: {e}")))?;
        if let Some(err) = v.get("error").filter(|e| !e.is_null()) {
            return Err(stream_error(provider, err, data));
        }
        if v.get("usage").is_some_and(Value::is_object) {
            self.usage = v["usage"].clone();
        }
        let Some(choice) = v.pointer("/choices/0") else { return Ok(()) };
        let delta = &choice["delta"];
        if let Some(t) = delta.get("content").and_then(Value::as_str)
            && !t.is_empty()
        {
            // Text and refusal are each kept whole, in the order they began;
            // the later one is held so the screen shows what is saved, even
            // when a server interleaves them (SPEC-0001 AC143).
            self.text.push_str(t);
            if !self.refusal_first {
                on_text(t);
            }
        }
        if let Some(t) = delta.get("refusal").and_then(Value::as_str)
            && !t.is_empty()
        {
            if self.refusal.is_empty() && self.text.is_empty() {
                self.refusal_first = true;
            }
            self.refusal.push_str(t);
            if self.refusal_first {
                on_text(t);
            }
        }
        for call in delta.get("tool_calls").and_then(Value::as_array).into_iter().flatten() {
            // A chunk carrying a new `id` starts a new call, with or without
            // `index`: some servers send every parallel call at index 0, each
            // with its own id (SPEC-0001 AC130). One without an id continues
            // the call at its index or, without `index`, the latest call
            // (servers differ here).
            let id = call.get("id").and_then(Value::as_str).filter(|id| !id.is_empty());
            let index = match call.get("index").and_then(Value::as_u64) {
                Some(i) => {
                    let current = self.slots.get(&i).copied();
                    let other_id = current
                        .and_then(|s| self.calls[s].get("id").and_then(Value::as_str))
                        .is_some_and(|known| id.is_some_and(|id| id != known));
                    match current {
                        Some(s) if !other_id => s,
                        _ => {
                            self.slots.insert(i, self.calls.len());
                            self.calls.len()
                        }
                    }
                }
                None => {
                    let id = call.get("id").and_then(Value::as_str);
                    let last_id = self.calls.last().and_then(|c| c.get("id")).and_then(Value::as_str);
                    match (id, last_id) {
                        (Some(id), Some(last)) if id == last => self.calls.len() - 1,
                        (Some(_), _) => self.calls.len(),
                        (None, _) => self.calls.len().saturating_sub(1),
                    }
                }
            };
            while self.calls.len() <= index {
                self.calls.push(json!({"function": {"name": "", "arguments": ""}}));
            }
            let slot = &mut self.calls[index];
            if let Some(id) = call.get("id").and_then(Value::as_str) {
                slot["id"] = json!(id);
            }
            for key in ["name", "arguments"] {
                let piece = match call.pointer(&format!("/function/{key}")) {
                    Some(Value::String(piece)) => piece.clone(),
                    // Arguments sent as a JSON object, not a string: kept as
                    // its JSON text, as the blocking path keeps it (SPEC-0001 AC137).
                    Some(v @ (Value::Object(_) | Value::Array(_))) if key == "arguments" => v.to_string(),
                    _ => continue,
                };
                let current = slot["function"][key].as_str().unwrap_or_default().to_string();
                slot["function"][key] = json!(current + &piece);
            }
        }
        if let Some(reason) = choice.get("finish_reason").filter(|r| !r.is_null()) {
            self.finish_reason = reason.clone();
        }
        Ok(())
    }

    /// The completion, after showing the held part of the reply's text
    /// (the refusal after text, or text after a refusal) with `on_text`.
    pub fn finish(self, provider: &str, on_text: &mut dyn FnMut(&str)) -> Result<Completion, ProviderError> {
        // Some servers close the stream without `[DONE]`; a finish reason is enough.
        if !self.done && self.finish_reason.is_null() {
            return Err(ProviderError::new(provider, ErrorKind::Transient, "stream ended before the reply finished"));
        }
        // The reply's text is what was shown: the part that began first,
        // then a blank line and the held part (SPEC-0001 AC142, AC143).
        let (first, held) = if self.refusal_first { (&self.refusal, &self.text) } else { (&self.text, &self.refusal) };
        let mut shown = first.clone();
        if !held.is_empty() {
            if !first.is_empty() {
                on_text(REFUSAL_SEPARATOR);
                shown.push_str(REFUSAL_SEPARATOR);
            }
            on_text(held);
            shown.push_str(held);
        }
        let mut message = json!({"role": "assistant", "content": self.text});
        if !self.refusal.is_empty() {
            message["refusal"] = json!(self.refusal);
        }
        if !self.calls.is_empty() {
            message["tool_calls"] = Value::Array(self.calls);
        }
        let mut response = json!({"choices": [{"message": message, "finish_reason": self.finish_reason}]});
        if self.usage.is_object() {
            response["usage"] = self.usage;
        }
        let mut completion = parse_response(provider, &response)?;
        if let Some(Block::Text { text }) = completion.content.first_mut() {
            *text = shown;
        }
        Ok(completion)
    }
}

impl Provider for OpenAiCompatible {
    fn id(&self) -> &str {
        self.preset.id
    }

    /// Image parts are part of the Chat Completions format, and a text-only model
    /// behind these servers rejects them with an error (it does not drop them).
    /// DeepSeek's API takes no image parts at all (ADR 0014).
    fn accepts_images(&self, _model: &str) -> bool {
        self.preset.id != "deepseek"
    }

    fn complete(&self, req: &CompletionRequest) -> Result<Completion, ProviderError> {
        let url = format!("{}/chat/completions", self.base_url);
        let body = self.request_body(req);
        let v = crate::headers::send(
            self.helper.as_deref(),
            self.preset.id,
            &self.headers(),
            &mut |headers| post_json(self.preset.id, &url, headers, &body, Duration::from_secs(600)),
            &|| true,
        )?;
        parse_response(self.preset.id, &v)
    }

    fn stream(&self, req: &CompletionRequest, on_text: &mut dyn FnMut(&str)) -> Result<Completion, ProviderError> {
        let mut body = self.request_body(req);
        body["stream"] = json!(true);
        if self.preset.stream_usage {
            body["stream_options"] = json!({"include_usage": true});
        }
        let url = format!("{}/chat/completions", self.base_url);
        let mut state = StreamState::default();
        let shown = std::cell::Cell::new(false);
        // Whether the stream started: an error chunk in it is the model's
        // answer, not a rejection of streaming.
        let started = std::cell::Cell::new(false);
        // A refused helper header (GRAFT-0214) is fetched again only before
        // the stream started, so the state is still fresh for the retry.
        let result = crate::headers::send(
            self.helper.as_deref(),
            self.preset.id,
            &self.headers(),
            &mut |headers| {
                crate::http::post_sse(self.preset.id, &url, headers, &body, Duration::from_secs(600), &mut |_, data| {
                    started.set(true);
                    state.apply(self.preset.id, data, &mut |t| {
                        shown.set(true);
                        on_text(t)
                    })
                })
            },
            &|| !started.get(),
        );
        match result {
            // A server that rejects streaming (or its options) gets a plain request instead.
            Err(e) if e.kind == ErrorKind::BadRequest && e.status.is_some() && !shown.get() && !started.get() => {
                let completion = self.complete(req)?;
                let text: String = completion
                    .content
                    .iter()
                    .filter_map(|b| match b {
                        Block::Text { text } => Some(text.as_str()),
                        _ => None,
                    })
                    .collect();
                if !text.is_empty() {
                    on_text(&text);
                }
                Ok(completion)
            }
            Err(e) => Err(e),
            Ok(()) => state.finish(self.preset.id, on_text),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxgraft_seams::{Message, ToolSpec};

    fn provider(id: &str) -> OpenAiCompatible {
        let preset = *PRESETS.iter().find(|p| p.id == id).unwrap();
        OpenAiCompatible { preset, base_url: preset.base_url.into(), api_key: Some("k".into()), helper: None }
    }

    // SPEC-0001 AC4
    #[test]
    fn maps_requests() {
        let req = CompletionRequest {
            model: "m".into(),
            system: "sys".into(),
            messages: vec![
                Message::user("hi"),
                Message::assistant(vec![
                    Block::text("calling"),
                    Block::ToolUse { id: "c1".into(), name: "read".into(), input: json!({"path": "a"}) },
                ]),
                Message {
                    role: Role::User,
                    content: vec![Block::tool_result("c1", "boom", true), Block::text("and also")],
                },
            ],
            tools: vec![ToolSpec { name: "read".into(), description: "d".into(), input_schema: json!({}) }],
            max_tokens: 100,
            session_id: None,
        };
        let body = provider("openrouter").request_body(&req);
        let msgs = body["messages"].as_array().unwrap();
        assert_eq!(msgs[0]["role"], "system");
        assert_eq!(msgs[2]["tool_calls"][0]["function"]["arguments"], r#"{"path":"a"}"#);
        assert_eq!(msgs[3]["role"], "tool");
        assert_eq!(msgs[3]["content"], "ERROR: boom");
        assert_eq!(msgs[4]["role"], "user");
        assert_eq!(body["tools"][0]["type"], "function");
        assert_eq!(body["max_tokens"], 100);
        assert_eq!(provider("openai").request_body(&req)["max_completion_tokens"], 100);
    }

    // SPEC-0001 AC41 (GRAFT-0177): a user message with images becomes content
    // parts with data: URIs; one without stays a plain string.
    #[test]
    fn images_are_sent_as_data_uri_parts() {
        let req = CompletionRequest {
            model: "m".into(),
            system: String::new(),
            messages: vec![
                Message {
                    role: Role::User,
                    content: vec![
                        Block::text("look"),
                        Block::Image { media_type: "image/webp".into(), data: "UklG".into() },
                    ],
                },
                Message::assistant(vec![Block::text("ok")]),
                Message::user("plain"),
            ],
            tools: vec![],
            max_tokens: 10,
            session_id: None,
        };
        let body = provider("openai").request_body(&req);
        let msgs = body["messages"].as_array().unwrap();
        assert_eq!(
            msgs[0]["content"],
            json!([
                {"type": "text", "text": "look"},
                {"type": "image_url", "image_url": {"url": "data:image/webp;base64,UklG"}}
            ])
        );
        assert_eq!(msgs[2]["content"], "plain");
        assert!(provider("openai").accepts_images("gpt-x"));
        assert!(provider("ollama").accepts_images("llava"));
        assert!(!provider("deepseek").accepts_images("deepseek-chat"));
    }

    // SPEC-0001 AC51 (GRAFT-0181): tool messages take text only, so an image a
    // tool returned follows the tool messages in one user message, labelled
    // with its call id, before any text of the same turn.
    #[test]
    fn tool_result_images_follow_the_tool_messages() {
        let image = oxgraft_seams::ToolImage { media_type: "image/png".into(), data: "iVBO".into() };
        let req = CompletionRequest {
            model: "m".into(),
            system: String::new(),
            messages: vec![
                Message::assistant(vec![
                    Block::ToolUse { id: "c1".into(), name: "read".into(), input: json!({"path": "a.png"}) },
                    Block::ToolUse { id: "c2".into(), name: "read".into(), input: json!({"path": "b.rs"}) },
                ]),
                Message {
                    role: Role::User,
                    content: vec![
                        Block::ToolResult {
                            tool_use_id: "c1".into(),
                            content: "`a.png` is an image".into(),
                            is_error: false,
                            images: vec![image],
                        },
                        Block::tool_result("c2", "fn main() {}", false),
                        Block::text("[note]"),
                    ],
                },
            ],
            tools: vec![],
            max_tokens: 10,
            session_id: None,
        };
        let body = provider("openai").request_body(&req);
        let msgs = body["messages"].as_array().unwrap();
        assert_eq!(msgs.len(), 4, "{msgs:?}");
        assert_eq!(msgs[1], json!({"role": "tool", "tool_call_id": "c1", "content": "`a.png` is an image"}));
        assert_eq!(msgs[2]["role"], "tool");
        assert_eq!(
            msgs[3],
            json!({"role": "user", "content": [
                {"type": "text", "text": "[The image(s) returned by tool call c1, which tool messages can't carry:]"},
                {"type": "image_url", "image_url": {"url": "data:image/png;base64,iVBO"}},
                {"type": "text", "text": "[note]"},
            ]})
        );
    }

    #[test]
    fn parses_responses_including_malformed_arguments() {
        let v = json!({
            "choices": [{"message": {"content": null, "tool_calls": [
                {"id": "a", "function": {"name": "read", "arguments": "{\"path\":\"x\"}"}},
                {"function": {"name": "bash", "arguments": "{not json"}}
            ]}, "finish_reason": "stop"}],
            "usage": {"prompt_tokens": 7, "completion_tokens": 2}
        });
        let c = parse_response("x", &v).unwrap();
        assert_eq!(c.stop, StopReason::ToolUse);
        assert_eq!(c.content.len(), 2);
        match &c.content[1] {
            Block::ToolUse { id, input, .. } => {
                assert_eq!(id, "call_1");
                assert!(input.is_string());
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(c.usage.input_tokens, 7);
        let end = json!({"choices": [{"message": {"content": "done"}, "finish_reason": "length"}]});
        assert_eq!(parse_response("x", &end).unwrap().stop, StopReason::MaxTokens);
        assert!(parse_response("x", &json!({})).is_err());
    }

    // SPEC-0001 AC8
    #[test]
    fn stream_chunks_rebuild_the_response() {
        let chunks = [
            r#"{"choices":[{"index":0,"delta":{"role":"assistant","content":""}}]}"#,
            r#"{"choices":[{"index":0,"delta":{"content":"Hi "}}]}"#,
            r#"{"choices":[{"index":0,"delta":{"content":"there"}}]}"#,
            r#"{"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"c1","type":"function","function":{"name":"read","arguments":""}}]}}]}"#,
            r#"{"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"function":{"arguments":"{\"path\":"}}]}}]}"#,
            r#"{"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"a\"}"}}]}}]}"#,
            r#"{"choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]}"#,
            r#"{"choices":[],"usage":{"prompt_tokens":7,"completion_tokens":5}}"#,
            "[DONE]",
        ];
        let mut state = StreamState::default();
        let mut text = String::new();
        for c in chunks {
            state.apply("openai", c, &mut |t| text.push_str(t)).unwrap();
        }
        assert_eq!(text, "Hi there");
        let c = state.finish("openai", &mut |_| {}).unwrap();
        assert_eq!(c.stop, StopReason::ToolUse);
        assert_eq!(c.usage, Usage { input_tokens: 7, output_tokens: 5, cached_input_tokens: 0 });
        assert_eq!(c.content[0], Block::Text { text: "Hi there".into() });
        assert_eq!(c.content[1], Block::ToolUse { id: "c1".into(), name: "read".into(), input: json!({"path": "a"}) });

        let mut state = StreamState::default();
        state.apply("x", r#"{"choices":[{"delta":{"content":"cut"}}]}"#, &mut |_| {}).unwrap();
        assert_eq!(state.finish("x", &mut |_| {}).unwrap_err().kind, ErrorKind::Transient);
        let mut state = StreamState::default();
        assert!(state.apply("x", r#"{"error":{"message":"overloaded"}}"#, &mut |_| {}).is_err());

        // `"error": null` is not an error; calls without `index` are told apart by id.
        let mut state = StreamState::default();
        for c in [
            r#"{"error":null,"choices":[{"delta":{"tool_calls":[{"id":"a","function":{"name":"ls","arguments":"{}"}}]}}]}"#,
            r#"{"choices":[{"delta":{"tool_calls":[{"id":"b","function":{"name":"read","arguments":"{\"path\""}}]}}]}"#,
            r#"{"choices":[{"delta":{"tool_calls":[{"function":{"arguments":":\"x\"}"}}]},"finish_reason":"tool_calls"}]}"#,
        ] {
            state.apply("x", c, &mut |_| {}).unwrap();
        }
        let c = state.finish("x", &mut |_| {}).unwrap();
        assert_eq!(c.content.len(), 2, "{:?}", c.content);
        assert_eq!(c.content[1], Block::ToolUse { id: "b".into(), name: "read".into(), input: json!({"path": "x"}) });
    }

    // SPEC-0001 AC130 (review fix, iteration 557): parallel calls a server
    // sends at the same `index`, each with its own id, stay separate calls;
    // continuation chunks (no id, or the same id repeated) join the call at
    // their index.
    #[test]
    fn same_index_new_id_is_a_new_call() {
        let mut state = StreamState::default();
        for d in [
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"a","function":{"name":"read","arguments":"{\"path\""}}]}}]}"#,
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"a","function":{"arguments":":\"x\"}"}}]}}]}"#,
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"b","function":{"name":"read","arguments":"{\"path\""}}]}}]}"#,
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":":\"y\"}"}}]}}]}"#,
            r#"{"choices":[{"delta":{"tool_calls":[{"index":1,"id":"c","function":{"name":"ls","arguments":"{}"}}]}}]}"#,
            r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#,
        ] {
            state.apply("gemini", d, &mut |_| {}).unwrap();
        }
        let c = state.finish("gemini", &mut |_| {}).unwrap();
        assert_eq!(
            c.content,
            vec![
                Block::ToolUse { id: "a".into(), name: "read".into(), input: json!({"path": "x"}) },
                Block::ToolUse { id: "b".into(), name: "read".into(), input: json!({"path": "y"}) },
                Block::ToolUse { id: "c".into(), name: "ls".into(), input: json!({}) },
            ]
        );
    }

    // GRAFT-0132: finish_reason "error" with nothing produced is retried.
    #[test]
    fn finish_reason_error_is_transient() {
        let v = json!({"choices": [{"message": {"content": null}, "finish_reason": "error"}]});
        let e = parse_response("p", &v).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Transient);
        let partial = json!({"choices": [{"message": {"content": "half"}, "finish_reason": "error"}]});
        assert_eq!(parse_response("p", &partial).unwrap().stop, StopReason::Other("error".into()));
    }

    // GRAFT-0132: reasoning tokens counted outside completion_tokens are added;
    // when they are already included, nothing is double counted.
    #[test]
    fn reasoning_tokens_outside_completion_are_counted() {
        let msg = json!({"content": "ok"});
        let excluded = json!({"choices": [{"message": msg, "finish_reason": "stop"}],
            "usage": {"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 35,
                      "completion_tokens_details": {"reasoning_tokens": 20}}});
        assert_eq!(parse_response("p", &excluded).unwrap().usage.output_tokens, 25);
        let included = json!({"choices": [{"message": msg, "finish_reason": "stop"}],
            "usage": {"prompt_tokens": 10, "completion_tokens": 25, "total_tokens": 35,
                      "completion_tokens_details": {"reasoning_tokens": 20}}});
        assert_eq!(parse_response("p", &included).unwrap().usage.output_tokens, 25);
    }

    // SPEC-0001 AC132 (review fix, iteration 615): `length` and
    // `content_filter` win over tool calls, streamed or not; `stop` with
    // calls is still tool use.
    #[test]
    fn a_cut_off_reply_with_calls_is_cut_off() {
        let call = json!({"id": "a", "type": "function", "function": {"name": "read", "arguments": "{\"pa"}});
        let reply = |finish: &str| json!({"choices": [{"message": {"tool_calls": [call]}, "finish_reason": finish}]});
        assert_eq!(parse_response("p", &reply("length")).unwrap().stop, StopReason::MaxTokens);
        assert_eq!(parse_response("p", &reply("content_filter")).unwrap().stop, StopReason::Refusal);
        assert_eq!(parse_response("p", &reply("stop")).unwrap().stop, StopReason::ToolUse);
        assert_eq!(parse_response("p", &reply("tool_calls")).unwrap().stop, StopReason::ToolUse);
        let mut state = StreamState::default();
        for c in [
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"a","function":{"name":"read","arguments":"{\"pa"}}]}}]}"#,
            r#"{"choices":[{"delta":{},"finish_reason":"length"}]}"#,
        ] {
            state.apply("p", c, &mut |_| {}).unwrap();
        }
        assert_eq!(state.finish("p", &mut |_| {}).unwrap().stop, StopReason::MaxTokens);
    }

    // SPEC-0001 AC141 (iteration 776; after OpenCode v2.5.1): a structured
    // refusal ends the step as a refusal with its text, streamed or not;
    // an empty or null `refusal` field changes nothing.
    #[test]
    fn structured_refusals_are_refusals() {
        let v = json!({"choices": [{"message": {"content": null, "refusal": "No, sorry."}, "finish_reason": "stop"}]});
        let c = parse_response("p", &v).unwrap();
        assert_eq!(c.stop, StopReason::Refusal);
        assert!(matches!(&c.content[..], [Block::Text { text }] if text == "No, sorry."));
        let plain = json!({"choices": [{"message": {"content": "hi", "refusal": null}, "finish_reason": "stop"}]});
        assert_eq!(parse_response("p", &plain).unwrap().stop, StopReason::EndTurn);
        let empty = json!({"choices": [{"message": {"content": "hi", "refusal": ""}, "finish_reason": "stop"}]});
        assert_eq!(parse_response("p", &empty).unwrap().stop, StopReason::EndTurn);
        let mut state = StreamState::default();
        let mut shown = String::new();
        for c in [
            r#"{"choices":[{"delta":{"role":"assistant","content":null,"refusal":""}}]}"#,
            r#"{"choices":[{"delta":{"refusal":"No, "}}]}"#,
            r#"{"choices":[{"delta":{"refusal":"sorry."}}]}"#,
            r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#,
        ] {
            state.apply("p", c, &mut |t| shown.push_str(t)).unwrap();
        }
        let c = state.finish("p", &mut |_| {}).unwrap();
        assert_eq!(c.stop, StopReason::Refusal);
        assert_eq!(shown, "No, sorry.");
        assert!(matches!(&c.content[..], [Block::Text { text }] if text == "No, sorry."));
    }

    // SPEC-0001 AC142 (review fix, iteration 822; amends AC141): a refusal
    // wins over `length` too; text and refusal are one text block with a
    // blank line between them, the same on screen while streaming; tool
    // calls stay in the reply (core answers them, SPEC-0003).
    #[test]
    fn a_refusal_wins_over_length_and_is_set_apart_from_text() {
        let call = json!({"id": "a", "type": "function", "function": {"name": "read", "arguments": "{}"}});
        for finish in ["length", "stop", "tool_calls", "content_filter"] {
            let v = json!({"choices": [{"message": {"content": "Let me look.", "refusal": "I can't help.",
                "tool_calls": [call]}, "finish_reason": finish}]});
            let c = parse_response("p", &v).unwrap();
            assert_eq!(c.stop, StopReason::Refusal, "{finish}");
            assert!(
                matches!(&c.content[..], [Block::Text { text }, Block::ToolUse { .. }] if text == "Let me look.\n\nI can't help."),
                "{finish}: {:?}",
                c.content
            );
        }
        let streamed = |chunks: &[&str]| {
            let mut state = StreamState::default();
            let mut shown = String::new();
            for c in chunks {
                state.apply("p", c, &mut |t| shown.push_str(t)).unwrap();
            }
            let c = state.finish("p", &mut |t| shown.push_str(t)).unwrap();
            (c, shown)
        };
        let (c, shown) = streamed(&[
            r#"{"choices":[{"delta":{"content":"Let me look."}}]}"#,
            r#"{"choices":[{"delta":{"refusal":"I can't "}}]}"#,
            r#"{"choices":[{"delta":{"refusal":"help."}}]}"#,
            r#"{"choices":[{"delta":{},"finish_reason":"length"}]}"#,
        ]);
        assert_eq!(c.stop, StopReason::Refusal);
        assert_eq!(shown, "Let me look.\n\nI can't help.");
        assert_eq!(c.content, vec![Block::text("Let me look.\n\nI can't help.")]);
        // Refusal first: still set apart on screen.
        let (_, shown) = streamed(&[
            r#"{"choices":[{"delta":{"refusal":"No."}}]}"#,
            r#"{"choices":[{"delta":{"content":"Sorry."}}]}"#,
            r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#,
        ]);
        assert_eq!(shown, "No.\n\nSorry.");
    }

    // SPEC-0001 AC143 (review fix, iteration 842; amends AC142): what is
    // shown while a reply streams is what is saved. Text and refusal each
    // stay whole, in the order they began: the part that begins first
    // streams live, the other is shown when the stream finishes, after a
    // blank line, even when a server interleaves their chunks.
    #[test]
    fn a_streamed_refusal_is_saved_as_it_was_shown() {
        let streamed = |chunks: &[&str]| {
            let mut state = StreamState::default();
            let mut live = String::new();
            for c in chunks {
                state.apply("p", c, &mut |t| live.push_str(t)).unwrap();
            }
            let mut shown = live.clone();
            let c = state.finish("p", &mut |t| shown.push_str(t)).unwrap();
            assert_eq!(c.stop, StopReason::Refusal);
            let [Block::Text { text }] = &c.content[..] else { panic!("{:?}", c.content) };
            assert_eq!(&shown, text, "shown and saved differ");
            (live, shown)
        };
        let refusal = |t: &str| format!(r#"{{"choices":[{{"delta":{{"refusal":"{t}"}}}}]}}"#);
        let content = |t: &str| format!(r#"{{"choices":[{{"delta":{{"content":"{t}"}}}}]}}"#);
        let end = r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#.to_string();
        let run = |chunks: Vec<String>| streamed(&chunks.iter().map(String::as_str).collect::<Vec<_>>());
        // Refusal first: saved refusal first, as shown.
        let (live, shown) = run(vec![refusal("No."), content("Sorry."), end.clone()]);
        assert_eq!((live.as_str(), shown.as_str()), ("No.", "No.\n\nSorry."));
        // Text first: the refusal is held until the end.
        let (live, shown) = run(vec![content("Sorry."), refusal("No."), end.clone()]);
        assert_eq!((live.as_str(), shown.as_str()), ("Sorry.", "Sorry.\n\nNo."));
        // Interleaved: each part whole, in the order it began.
        let (live, shown) =
            run(vec![refusal("I can"), content("Let "), refusal("'t."), content("me see."), end.clone()]);
        assert_eq!((live.as_str(), shown.as_str()), ("I can't.", "I can't.\n\nLet me see."));
        let (live, shown) =
            run(vec![content("Let "), refusal("I can"), content("me see."), refusal("'t."), end.clone()]);
        assert_eq!((live.as_str(), shown.as_str()), ("Let me see.", "Let me see.\n\nI can't."));
        // A refusal alone streams live, with nothing held.
        let (live, shown) = run(vec![refusal("No."), end]);
        assert_eq!((live.as_str(), shown.as_str()), ("No.", "No."));
    }

    // SPEC-0001 AC134 (review fix, iteration 615): an error chunk is
    // classified by its code: a client error (an oversized prompt) is not
    // retried; a rate limit or server error is, with its status.
    #[test]
    fn stream_error_chunks_are_classified_by_code() {
        let error = |chunk: &str| StreamState::default().apply("openrouter", chunk, &mut |_| {}).unwrap_err();
        let too_long =
            error(r#"{"error":{"code":400,"message":"This endpoint's maximum context length is 8192 tokens"}}"#);
        assert_eq!((too_long.kind, too_long.status), (ErrorKind::BadRequest, Some(400)));
        assert!(!too_long.retryable());
        let named = error(r#"{"error":{"code":"context_length_exceeded","message":"too long"}}"#);
        assert_eq!((named.kind, named.status), (ErrorKind::BadRequest, None));
        let limited = error(r#"{"error":{"code":"429","message":"Rate limit exceeded"}}"#);
        assert_eq!((limited.kind, limited.status), (ErrorKind::Transient, Some(429)));
        let upstream = error(r#"{"error":{"code":502,"message":"Provider returned error"}}"#);
        assert_eq!((upstream.kind, upstream.status), (ErrorKind::Transient, Some(502)));
        let broke = error(r#"{"error":{"message":"overloaded"}}"#);
        assert_eq!((broke.kind, broke.status), (ErrorKind::Transient, None));
        assert_eq!(error(r#"{"error":{"code":401,"message":"no key"}}"#).kind, ErrorKind::Auth);
        let credit = error(r#"{"error":{"code":429,"message":"Insufficient credit on this key"}}"#);
        assert_eq!((credit.kind, credit.status), (ErrorKind::BadRequest, Some(429)));
    }

    // SPEC-0001 AC137 (review fix, iteration 615): streamed arguments given
    // as a JSON object are kept, as in a blocking reply.
    #[test]
    fn streamed_object_arguments_are_kept() {
        let mut state = StreamState::default();
        for c in [
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"a","function":{"name":"read","arguments":{"path":"x"}}}]}}]}"#,
            r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#,
        ] {
            state.apply("ollama", c, &mut |_| {}).unwrap();
        }
        let c = state.finish("ollama", &mut |_| {}).unwrap();
        assert_eq!(
            c.content,
            vec![Block::ToolUse { id: "a".into(), name: "read".into(), input: json!({"path": "x"}) }]
        );
    }
}

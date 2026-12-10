//! Scripted provider for deterministic tests and demos (SPEC-0001 AC7).
//!
//! Script format (JSON):
//! ```json
//! {"turns": [
//!   {"text": "Reading it", "tool_calls": [{"name": "read", "input": {"path": "a.txt"}}]},
//!   {"text": "Done"}
//! ]}
//! ```
//!
//! `"images": false` at the top level makes the mock a text-only model (it
//! refuses image input, ADR 0014). In a turn's text, `{images}` is replaced by
//! the media types and decoded sizes of the images in the request, e.g.
//! `image/png:67`, or `none`, so tests can check what was sent; `{tool_images}`
//! likewise lists the images inside tool results (ADR 0016, GRAFT-0181).
//!
//! `"prompt_cache": true` simulates a provider prompt cache (GRAFT-0188): a
//! request reads from it the leading messages it shares with the previous
//! request, when the system prompt and tools are the same, and reports them
//! as `cached_input_tokens` (counted like `input_tokens`, a token per 4 bytes).

use std::collections::VecDeque;
use std::sync::Mutex;

use oxgraft_seams::{Block, Completion, CompletionRequest, ErrorKind, Provider, ProviderError, StopReason, Usage};
use serde::Deserialize;
use serde_json::Value;

pub const ID: &str = "mock";

#[derive(Debug, Clone, Deserialize)]
pub struct Script {
    pub turns: Vec<Turn>,
    /// Whether this scripted model takes image input (default yes).
    #[serde(default = "yes")]
    pub images: bool,
    /// Simulate a prefix prompt cache (GRAFT-0188); off by default.
    #[serde(default)]
    pub prompt_cache: bool,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize)]
pub struct Turn {
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub tool_calls: Vec<Call>,
    /// Optional explicit stop reason: end_turn, tool_use, max_tokens, refusal.
    #[serde(default)]
    pub stop: Option<String>,
    /// Simulate a provider error for this turn: "transient", "auth", "bad_request",
    /// "context_overflow", "max_tokens_too_large", and, with the HTTP status a
    /// real provider sends (GRAFT-0200), "rate_limit" (429), "overloaded" (529),
    /// "server_error" (500) and "quota" (429, not retryable). When streaming, a
    /// turn with both `text` and `error` delivers the text, then fails: an
    /// answer cut off midway.
    #[serde(default)]
    pub error: Option<String>,
    /// With `error`: the server's `Retry-After`, in milliseconds (GRAFT-0200).
    #[serde(default)]
    pub retry_after_ms: Option<u64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Call {
    pub name: String,
    #[serde(default)]
    pub input: Value,
}

#[derive(Debug)]
pub struct Mock {
    turns: Mutex<VecDeque<Turn>>,
    served: Mutex<usize>,
    images: bool,
    /// With `prompt_cache`: the previous request's system prompt and tools,
    /// and its messages, serialized.
    cache: Option<Mutex<(String, Vec<String>)>>,
}

impl Mock {
    pub fn new(script: Script) -> Self {
        Self {
            turns: Mutex::new(script.turns.into()),
            served: Mutex::new(0),
            images: script.images,
            cache: script.prompt_cache.then(|| Mutex::new(Default::default())),
        }
    }

    pub fn from_file(path: &str) -> Result<Self, ProviderError> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| ProviderError::new(ID, ErrorKind::Config, format!("cannot read mock script {path}: {e}")))?;
        let script: Script = serde_json::from_str(&text)
            .map_err(|e| ProviderError::new(ID, ErrorKind::Config, format!("invalid mock script {path}: {e}")))?;
        Ok(Self::new(script))
    }
}

impl Provider for Mock {
    fn id(&self) -> &str {
        ID
    }

    fn accepts_images(&self, _model: &str) -> bool {
        self.images
    }

    fn stream(&self, req: &CompletionRequest, on_text: &mut dyn FnMut(&str)) -> Result<Completion, ProviderError> {
        // A failing turn with text: the answer starts, then breaks off (GRAFT-0200).
        let cut_off = self
            .turns
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .front()
            .filter(|t| t.error.is_some() && !t.text.is_empty())
            .map(|t| t.text.clone());
        if let Some(text) = cut_off {
            on_text(&text);
        }
        let completion = self.complete(req)?;
        for block in &completion.content {
            if let Block::Text { text } = block
                && !text.is_empty()
            {
                on_text(text);
            }
        }
        Ok(completion)
    }

    fn complete(&self, req: &CompletionRequest) -> Result<Completion, ProviderError> {
        let turn = self
            .turns
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pop_front()
            .ok_or_else(|| ProviderError::new(ID, ErrorKind::Exhausted, "mock script has no more turns"))?;
        let mut served = self.served.lock().unwrap_or_else(|e| e.into_inner());
        *served += 1;
        if let Some(kind) = &turn.error {
            if kind == "context_overflow" {
                return Err(ProviderError::new(
                    ID,
                    ErrorKind::BadRequest,
                    "scripted: prompt is too long for the context window",
                ));
            }
            if kind == "max_tokens_too_large" {
                return Err(ProviderError::new(
                    ID,
                    ErrorKind::BadRequest,
                    format!("scripted: max_tokens {} is larger than the model allows", req.max_tokens),
                ));
            }
            let (kind, status) = match kind.as_str() {
                "transient" => (ErrorKind::Transient, None),
                "auth" => (ErrorKind::Auth, Some(401)),
                "rate_limit" => (ErrorKind::Transient, Some(429)),
                "overloaded" => (ErrorKind::Transient, Some(529)),
                "server_error" => (ErrorKind::Transient, Some(500)),
                "quota" => (ErrorKind::BadRequest, Some(429)),
                _ => (ErrorKind::BadRequest, Some(400)),
            };
            let mut err = ProviderError::new(ID, kind, format!("scripted {kind:?} error"));
            err.status = status;
            err.retry_after_ms = turn.retry_after_ms;
            return Err(err);
        }
        let mut content = Vec::new();
        if !turn.text.is_empty() {
            content.push(Block::text(
                turn.text.replace("{images}", &seen_images(req)).replace("{tool_images}", &seen_tool_images(req)),
            ));
        }
        for (i, call) in turn.tool_calls.iter().enumerate() {
            content.push(Block::ToolUse {
                id: format!("mock_{}_{i}", *served),
                name: call.name.clone(),
                input: call.input.clone(),
            });
        }
        let stop = match turn.stop.as_deref() {
            Some("max_tokens") => StopReason::MaxTokens,
            Some("refusal") => StopReason::Refusal,
            Some("end_turn") => StopReason::EndTurn,
            Some("tool_use") => StopReason::ToolUse,
            _ if !turn.tool_calls.is_empty() => StopReason::ToolUse,
            _ => StopReason::EndTurn,
        };
        let sent: Vec<String> = req.messages.iter().map(|m| serde_json::to_string(m).unwrap_or_default()).collect();
        let input_chars: usize = sent.iter().map(String::len).sum();
        let cached_chars = self.cache.as_ref().map_or(0, |cache| {
            let key = serde_json::to_string(&(&req.system, &req.tools)).unwrap_or_default();
            let mut cache = cache.lock().unwrap_or_else(|e| e.into_inner());
            let hit = if cache.0 == key {
                cache.1.iter().zip(&sent).take_while(|(a, b)| a == b).map(|(a, _)| a.len()).sum()
            } else {
                0
            };
            *cache = (key, sent.clone());
            hit
        });
        let usage = Usage {
            input_tokens: (input_chars / 4) as u64,
            output_tokens: (turn.text.len() / 4 + 1) as u64,
            cached_input_tokens: (cached_chars / 4) as u64,
        };
        Ok(Completion { content, stop, usage })
    }
}

/// `image/png:67, image/jpeg:120` for the images in a request (bytes decoded
/// from the base64 length), or `none`.
fn seen_images(req: &CompletionRequest) -> String {
    let seen: Vec<String> = req
        .messages
        .iter()
        .flat_map(|m| &m.content)
        .filter_map(|b| match b {
            Block::Image { media_type, data } => {
                let pad = data.bytes().rev().take_while(|c| *c == b'=').count();
                Some(format!("{media_type}:{}", (data.len() / 4 * 3).saturating_sub(pad)))
            }
            _ => None,
        })
        .collect();
    if seen.is_empty() { "none".into() } else { seen.join(", ") }
}

/// The same for the images inside tool results (GRAFT-0181).
fn seen_tool_images(req: &CompletionRequest) -> String {
    let seen: Vec<String> = req
        .messages
        .iter()
        .flat_map(|m| &m.content)
        .filter_map(|b| match b {
            Block::ToolResult { images, .. } => Some(images),
            _ => None,
        })
        .flatten()
        .map(|i| format!("{}:{}", i.media_type, i.size()))
        .collect();
    if seen.is_empty() { "none".into() } else { seen.join(", ") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxgraft_seams::Message;

    fn req() -> CompletionRequest {
        CompletionRequest {
            model: "m".into(),
            system: String::new(),
            messages: vec![Message::user("x")],
            tools: vec![],
            max_tokens: 1,
            session_id: None,
        }
    }

    // SPEC-0001 AC7
    #[test]
    fn replays_turns_then_errors() {
        let script: Script = serde_json::from_str(
            r#"{"turns":[{"text":"a","tool_calls":[{"name":"read","input":{"path":"f"}}]},{"text":"b"}]}"#,
        )
        .unwrap();
        let mock = Mock::new(script);
        let first = mock.complete(&req()).unwrap();
        assert_eq!(first.stop, StopReason::ToolUse);
        assert_eq!(first.content.len(), 2);
        assert_eq!(mock.complete(&req()).unwrap().stop, StopReason::EndTurn);
        assert_eq!(mock.complete(&req()).unwrap_err().kind, ErrorKind::Exhausted);
        assert!(mock.accepts_images("m"));
    }

    // GRAFT-0188: the simulated prompt cache serves the shared leading messages.
    #[test]
    fn simulates_a_prefix_prompt_cache() {
        let script: Script = serde_json::from_str(
            r#"{"prompt_cache":true,"turns":[{"text":"a"},{"text":"b"},{"text":"c"},{"text":"d"}]}"#,
        )
        .unwrap();
        let mock = Mock::new(script);
        let first = mock.complete(&req()).unwrap().usage;
        assert_eq!(first.cached_input_tokens, 0, "cold");
        let mut longer = req();
        longer.messages.push(Message::user("more"));
        let second = mock.complete(&longer).unwrap().usage;
        assert_eq!(second.cached_input_tokens, first.input_tokens, "the previous request is served");
        let mut other = longer.clone();
        other.system = "changed".into();
        assert_eq!(mock.complete(&other).unwrap().usage.cached_input_tokens, 0, "another system prompt");
        let off = Mock::new(serde_json::from_str(r#"{"turns":[{"text":"a"},{"text":"b"}]}"#).unwrap());
        off.complete(&req()).unwrap();
        assert_eq!(off.complete(&req()).unwrap().usage.cached_input_tokens, 0, "off by default");
    }

    // SPEC-0001 AC43 (GRAFT-0177): the mock reports the images it was sent, and
    // can play a text-only model.
    #[test]
    fn reports_images_and_can_refuse_them() {
        let script: Script =
            serde_json::from_str(r#"{"images": false, "turns":[{"text":"saw {images}"},{"text":"saw {images}"}]}"#)
                .unwrap();
        let mock = Mock::new(script);
        assert!(!mock.accepts_images("m"));
        let mut with_image = req();
        with_image.messages[0].content.push(Block::Image { media_type: "image/png".into(), data: "AAECAw==".into() });
        let c = mock.complete(&with_image).unwrap();
        assert_eq!(c.content, vec![Block::text("saw image/png:4")]);
        assert_eq!(mock.complete(&req()).unwrap().content, vec![Block::text("saw none")]);
    }

    // SPEC-0001 AC58 (GRAFT-0181): `{tool_images}` lists the images inside tool
    // results, apart from the user's.
    #[test]
    fn reports_tool_result_images() {
        let script: Script = serde_json::from_str(r#"{"turns":[{"text":"{images} / {tool_images}"}]}"#).unwrap();
        let mut with_image = req();
        with_image.messages[0].content.push(Block::ToolResult {
            tool_use_id: "t".into(),
            content: String::new(),
            is_error: false,
            images: vec![oxgraft_seams::ToolImage { media_type: "image/gif".into(), data: "R0lGODlh".into() }],
        });
        let c = Mock::new(script).complete(&with_image).unwrap();
        assert_eq!(c.content, vec![Block::text("none / image/gif:6")]);
    }
}

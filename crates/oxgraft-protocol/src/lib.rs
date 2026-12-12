//! The headless event stream: Oxgraft's contract with agentic-arena, CI, and
//! any future UI (TUI, IDE extension, web console).
//!
//! Rules (see `docs/adr/0004-versioned-event-protocol.md`):
//! - Events are append-only. Never remove or rename a variant or field.
//! - New optional fields are fine; anything breaking bumps [`PROTOCOL_VERSION`].
//! - One event per line (JSONL), tagged by `"type"`.

use serde::{Deserialize, Serialize};

/// Bump only for breaking changes to the event schema.
pub const PROTOCOL_VERSION: u32 = 1;

/// Who produced a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    System,
    User,
    Assistant,
}

/// One line of the headless event stream.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    SessionStarted {
        protocol: u32,
        profile: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
    },
    StrategySelected {
        seam: String,
        strategy: String,
    },
    Message {
        role: Role,
        text: String,
    },
    ToolCall {
        id: String,
        tool: String,
        input: serde_json::Value,
    },
    ToolResult {
        id: String,
        ok: bool,
        output: String,
        /// Why a failed call failed, when known (GRAFT-0153, ADR 0010): `no_match`,
        /// `ambiguous_match`, `malformed_edit`, `stale_file`, `not_read`, `non_utf8`,
        /// `no_change`, `denied`, `unknown_tool`, `loop_guard`, `sandbox_unavailable`
        /// (ADR 0015). Omitted otherwise.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error_kind: Option<String>,
    },
    /// A request to the model is about to be sent (GRAFT-0080); UIs can show that
    /// the model is working until text or a tool call arrives.
    TurnStarted {
        turn: u32,
    },
    /// Assistant text as it streams in (ADR 0007). The full text follows in `message`.
    TextDelta {
        text: String,
    },
    ApprovalRequested {
        id: String,
        tool: String,
        resource: String,
        /// Set when the action is risky and is asked about every time (GRAFT-0042).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        risk: Option<String>,
        /// Set when the question is whether to re-run a command the sandbox
        /// refused with the sandbox expanded (GRAFT-0178): exactly what would
        /// be allowed, e.g. `write /srv/data` or `network pypi.org`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expansion: Option<String>,
        /// `hook` when a pre_tool hook asked for this approval (GRAFT-0184):
        /// only a person can allow it, whatever the mode, rules or `--yes`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        asked_by: Option<String>,
    },
    /// The approval decision for a tool call: `allow`, `deny`, or `ask_declined`.
    ApprovalResolved {
        id: String,
        decision: String,
        /// Who decided (GRAFT-0158): `policy` (a rule or the approval strategy),
        /// `session` (an earlier "always" answer), `user` (the approver was
        /// asked), `hook` (a pre_tool hook) or `guard` (a safety check after the
        /// answer). Calls allowed without asking are reported too, with this set.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        decided_by: Option<String>,
        /// The sandbox expansion this decision is about (GRAFT-0178), as in
        /// `approval_requested`; absent for decisions about the call itself.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expansion: Option<String>,
    },
    /// A retryable provider error; the request will be retried after `wait_ms`.
    Retrying {
        attempt: u32,
        wait_ms: u64,
        message: String,
    },
    /// A non-fatal problem worth surfacing (guard tripped, config note).
    Warning {
        message: String,
    },
    /// Files the run changed, from its first to its last workspace checkpoint
    /// (GRAFT-0063). Emitted just before `session_finished` when checkpoints are on.
    FilesChanged {
        files: Vec<String>,
    },
    /// The history was replaced by a handover summary (GRAFT-0154). `reason` is
    /// `threshold` (the context passed 80% of the window), `overflow` (the
    /// provider rejected the request as too large) or `manual` (`/compact`);
    /// `messages` were summarised; token counts are estimates of the request's
    /// history before and after. A `warning` is emitted as well.
    ContextCompacted {
        reason: String,
        #[serde(default)]
        messages: u64,
        #[serde(default)]
        tokens_before: u64,
        #[serde(default)]
        tokens_after: u64,
    },
    /// Project instruction files changed since the model last saw them, and the
    /// user turn about to be sent carries a `<context_update>` diff of the
    /// change instead of a rebuilt system prompt (GRAFT-0160, `pin_system_prompt`).
    /// `files` had changed lines; `added` and `removed` count them.
    InstructionsUpdated {
        files: Vec<String>,
        #[serde(default)]
        added: u64,
        #[serde(default)]
        removed: u64,
    },
    /// A finish-time grader checked the work against `run --rubric` criteria
    /// (GRAFT-0163). `round` counts from 1; `passed` is true only when every
    /// criterion passed. `error` is set (and `criteria` is empty) when no valid
    /// verdict was obtained, which stops the run.
    RubricGraded {
        round: u32,
        passed: bool,
        #[serde(default)]
        criteria: Vec<RubricCriterion>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// The model tried to finish after changing files and was sent the
    /// pre-finish checklist once before its answer is accepted (GRAFT-0179,
    /// `finish_checklist`). `source` is `built_in` or `file`.
    FinishChecklist {
        #[serde(default)]
        source: String,
    },
    /// The token budget or the turn limit stopped the run and the model is
    /// asked once, with no tool run, for a short wrap-up answer (GRAFT-0191,
    /// `wrap_up_on_limit`). `limit` is `token_budget` or `max_turns`. The
    /// next assistant `message`, if any, is the wrap-up; the run still ends
    /// stopped (`session_finished` with `ok: false`).
    WrapUp {
        #[serde(default)]
        limit: String,
    },
    /// A top-level request read clearly less from the provider's prompt cache
    /// than the previous request made cacheable (GRAFT-0188). `reason` is the
    /// likely cause: `model_switch`, `expired`, `compaction`, `system_changed`,
    /// `tools_changed`, `mcp_tools_changed`, `context_pruned`,
    /// `history_edited` or `unknown`; `harness_caused` is true when Oxgraft
    /// changed the cached prefix without meaning to (`system_changed`,
    /// `tools_changed`, `history_edited`). `expected_tokens` is the previous
    /// request's input, `cached_tokens` what this one read. Reporting only.
    CacheMiss {
        reason: String,
        #[serde(default)]
        harness_caused: bool,
        #[serde(default)]
        expected_tokens: u64,
        #[serde(default)]
        cached_tokens: u64,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        detail: String,
    },
    /// A request failed on `from` with an error another model may not have,
    /// and goes to `to`, the next model of the `[provider] fallback` chain
    /// (GRAFT-0200). `reason` is `rate_limit`, `overloaded`, `server_error`,
    /// `unavailable` (no HTTP status: network or a broken stream), `quota`,
    /// `auth` or `rejected` (a fallback model refused this request, e.g. with a
    /// client error); `from` is not asked again for `rest_secs` (with `auth`, nor is
    /// any model using the same key). `text_delta`s since the last
    /// `turn_started` belonged to the failed attempt and are superseded; every
    /// `text_delta` of the new answer comes after this event, none of it joined
    /// to the failed attempt's text.
    ProviderFallback {
        from: String,
        to: String,
        reason: String,
        #[serde(default)]
        rest_secs: u64,
    },
    /// With `argument_repair` (GRAFT-0204): the arguments of call `id` were
    /// repaired before it ran; `repairs` names each repair, as the note at the
    /// start of its result does. Comes right before that call's `tool_call`,
    /// whose `input` is the repaired one (what approvals, hooks and the tool see).
    ToolInputRepaired {
        id: String,
        tool: String,
        repairs: Vec<String>,
    },
    SessionFinished {
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        #[serde(default)]
        turns: u32,
        #[serde(default)]
        input_tokens: u64,
        #[serde(default)]
        output_tokens: u64,
        /// The part of `input_tokens` served from the provider's prompt cache
        /// (GRAFT-0146). Omitted when zero.
        #[serde(default, skip_serializing_if = "is_zero")]
        cached_input_tokens: u64,
    },
}

/// One criterion's result in a `rubric_graded` event (GRAFT-0163).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RubricCriterion {
    pub criterion: String,
    pub pass: bool,
    #[serde(default)]
    pub reason: String,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

impl Event {
    /// Serialize as a single JSONL line (no trailing newline).
    pub fn to_jsonl(&self) -> String {
        serde_json::to_string(self).expect("protocol events always serialize")
    }

    /// Parse one JSONL line.
    pub fn from_jsonl(line: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(line)
    }

    pub fn finished(ok: bool) -> Self {
        Event::SessionFinished { ok, reason: None, turns: 0, input_tokens: 0, output_tokens: 0, cached_input_tokens: 0 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_round_trip_through_jsonl() {
        let events = [
            Event::SessionStarted {
                protocol: PROTOCOL_VERSION,
                profile: "default".into(),
                session_id: Some("s".into()),
                model: None,
            },
            Event::StrategySelected { seam: "edit_format".into(), strategy: "search_replace".into() },
            Event::Message { role: Role::Assistant, text: "hello".into() },
            Event::ToolCall { id: "1".into(), tool: "read".into(), input: serde_json::json!({"path": "a.rs"}) },
            Event::ToolResult { id: "1".into(), ok: true, output: "fn main() {}".into(), error_kind: None },
            Event::ToolResult { id: "3".into(), ok: false, output: "nope".into(), error_kind: Some("no_match".into()) },
            Event::ApprovalRequested {
                id: "2".into(),
                tool: "bash".into(),
                resource: "rm -rf target".into(),
                risk: Some("r".into()),
                expansion: None,
                asked_by: Some("hook".into()),
            },
            Event::ApprovalResolved { id: "2".into(), decision: "deny".into(), decided_by: None, expansion: None },
            Event::ApprovalRequested {
                id: "3".into(),
                tool: "bash".into(),
                resource: "pip install x".into(),
                risk: None,
                expansion: Some("write /home/me/.cache/pip".into()),
                asked_by: None,
            },
            Event::ApprovalResolved {
                id: "3".into(),
                decision: "allow".into(),
                decided_by: Some("user".into()),
                expansion: Some("write /home/me/.cache/pip".into()),
            },
            Event::Retrying { attempt: 1, wait_ms: 1000, message: "429".into() },
            Event::Warning { message: "w".into() },
            Event::TextDelta { text: "par".into() },
            Event::TurnStarted { turn: 1 },
            Event::FilesChanged { files: vec!["src/a.rs".into()] },
            Event::ContextCompacted {
                reason: "threshold".into(),
                messages: 12,
                tokens_before: 9000,
                tokens_after: 400,
            },
            Event::InstructionsUpdated { files: vec!["AGENTS.md".into()], added: 2, removed: 1 },
            Event::RubricGraded {
                round: 1,
                passed: false,
                criteria: vec![RubricCriterion { criterion: "tests pass".into(), pass: false, reason: "no".into() }],
                error: None,
            },
            Event::RubricGraded { round: 2, passed: false, criteria: Vec::new(), error: Some("malformed".into()) },
            Event::FinishChecklist { source: "built_in".into() },
            Event::WrapUp { limit: "max_turns".into() },
            Event::ToolInputRepaired {
                id: "4".into(),
                tool: "bash".into(),
                repairs: vec!["`cmd` renamed to `command`".into()],
            },
            Event::CacheMiss {
                reason: "system_changed".into(),
                harness_caused: true,
                expected_tokens: 9000,
                cached_tokens: 0,
                detail: String::new(),
            },
            Event::ProviderFallback {
                from: "anthropic/claude-opus-5-5".into(),
                to: "openai/gpt-5".into(),
                reason: "rate_limit".into(),
                rest_secs: 60,
            },
            Event::SessionFinished {
                ok: true,
                reason: None,
                turns: 2,
                input_tokens: 5,
                output_tokens: 6,
                cached_input_tokens: 4,
            },
        ];
        for event in events {
            let line = event.to_jsonl();
            assert!(!line.contains('\n'));
            assert_eq!(Event::from_jsonl(&line).unwrap(), event);
        }
    }

    #[test]
    fn version_1_lines_still_parse() {
        // Lines written before optional fields were added must keep parsing (append-only rule).
        assert_eq!(Event::from_jsonl(r#"{"type":"session_finished","ok":false}"#).unwrap(), Event::finished(false));
        assert!(Event::from_jsonl(r#"{"type":"session_started","protocol":1,"profile":"default"}"#).is_ok());
        // GRAFT-0153: `error_kind` is optional and omitted when absent.
        let old = Event::from_jsonl(r#"{"type":"tool_result","id":"1","ok":true,"output":"x"}"#).unwrap();
        assert_eq!(old, Event::ToolResult { id: "1".into(), ok: true, output: "x".into(), error_kind: None });
        assert!(!old.to_jsonl().contains("error_kind"));
    }

    // GRAFT-0200, SPEC-0001 AC112: the `provider_fallback` line as documented.
    #[test]
    fn provider_fallback_serializes_as_documented() {
        let e = Event::ProviderFallback { from: "a/x".into(), to: "b/y".into(), reason: "quota".into(), rest_secs: 7 };
        assert_eq!(
            e.to_jsonl(),
            r#"{"type":"provider_fallback","from":"a/x","to":"b/y","reason":"quota","rest_secs":7}"#
        );
        let bare =
            Event::from_jsonl(r#"{"type":"provider_fallback","from":"a/x","to":"b/y","reason":"auth"}"#).unwrap();
        assert!(matches!(bare, Event::ProviderFallback { rest_secs: 0, .. }));
    }
}

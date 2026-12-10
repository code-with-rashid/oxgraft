//! Wrap-up answer when a limit stops the run (GRAFT-0191, after DeepCode's
//! budget wrap-up; clean room, from its documented behaviour). When a run is
//! about to stop on `max_session_tokens` or `max_turns`, the loop asks the
//! model once more, with no tool run, for a short account of what it finished,
//! what is left and the state of the work, so a stopped run still ends with a
//! useful answer. The run stays stopped: the wrap-up never makes it "done".
//!
//! Off by default (`AgentConfig::wrap_up_on_limit`, trial). Never after
//! Ctrl-C, never for subagents, and only while the token budget covers one more
//! request of the size of the last one (the estimate the pre-finish checklist
//! uses, SPEC-0003 AC91, plus the tool results added since: review fix 378).
//! SPEC-0003 AC120-AC128.

/// The limit that stopped the run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Limit {
    /// `max_session_tokens` (GRAFT-0021).
    TokenBudget,
    /// `max_turns`.
    MaxTurns,
}

impl Limit {
    /// The name used in the `wrap_up` event.
    pub fn as_str(self) -> &'static str {
        match self {
            Limit::TokenBudget => "token_budget",
            Limit::MaxTurns => "max_turns",
        }
    }
}

/// What the wrap-up request is expected to cost: the last request's context
/// (input + output), the estimate the checklist uses (AC91), plus the
/// instruction it adds (about four characters a token, with room for the
/// reason).
pub fn estimate(last_context: u64) -> u64 {
    last_context.saturating_add((message("").len() as u64).div_ceil(4) + 16)
}

/// Tokens to keep free, beyond what the run used, before a regular turn
/// starts: that turn and the wrap-up after it, each estimated as
/// [`estimate`] (for the turn, the instruction's share is room for the
/// context's growth). `0` when the wrap-up is off, which leaves the plain
/// budget check, and before the run's first request (nothing to wrap up yet,
/// so the first turn always runs). The run stops on the budget when
/// `used + reserve` would pass it (AC121).
pub fn reserve(on: bool, last_context: u64) -> u64 {
    if on && last_context > 0 { estimate(last_context).saturating_mul(2) } else { 0 }
}

/// Whether the token budget covers the wrap-up request (AC122).
pub fn fits(budget: Option<u64>, used: u64, last_context: u64) -> bool {
    budget.is_none_or(|b| used.saturating_add(estimate(last_context)) <= b)
}

/// Whether the run stops on the budget before a turn: past it (the plain
/// check), or, with the wrap-up on, when the turn and the wrap-up after it
/// would not both fit while the wrap-up alone still does. When even the
/// wrap-up alone doesn't fit, stopping early would only lose the turn, so the
/// turn runs as it would with the wrap-up off (review fix 378, AC127).
pub fn stop_before_turn(budget: u64, used: u64, on: bool, next_context: u64) -> bool {
    used > budget || (used.saturating_add(reserve(on, next_context)) > budget && fits(Some(budget), used, next_context))
}

/// The next request's estimated context: the last request's (input + output)
/// plus the messages added after its reply (`since`, tool results), which it
/// will carry too; 0 before the run's first request (review fix 378).
pub fn next_context(
    last_context: u64,
    since: &[oxgraft_seams::Message],
    elided: &std::collections::BTreeSet<String>,
) -> u64 {
    if last_context == 0 {
        return 0;
    }
    last_context.saturating_add(crate::context::view_tokens(since, elided) as u64)
}

/// The next request's estimated context right after a compaction replaced the
/// history: the system prompt, the tool definitions and the new history, as
/// the context estimates count them. The last request's size, from before the
/// compaction, would overstate it and stop the run on the budget for nothing
/// (review fix 384, SPEC-0003 AC135). 0 (no estimate yet) stays 0.
pub fn after_compaction(
    last_context: u64,
    system: &str,
    tools: &[oxgraft_seams::ToolSpec],
    messages: &[oxgraft_seams::Message],
    elided: &std::collections::BTreeSet<String>,
) -> u64 {
    if last_context == 0 {
        return 0;
    }
    let est = crate::context::estimate_tokens;
    let fixed = est(system) + est(&serde_json::to_string(tools).unwrap_or_default());
    (fixed + crate::context::view_tokens(messages, elided)) as u64
}

/// The instruction sent as the last user message of the wrap-up request.
pub fn message(reason: &str) -> String {
    format!(
        "[The run has stopped: {reason}. No more tool calls will run. Write a short final answer for the person who \
         reads this run's result: what you finished, what is left to do, and the state the work is in (for example \
         files left half-edited, or tests not run since the last change). Report only what your tool results \
         showed, and say plainly what you did not verify. Do not call tools.]"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    // SPEC-0003 AC135 (review fix 384): after a compaction the estimate is the
    // compacted request's, however large the last request was; none before
    // the first request.
    #[test]
    fn after_compaction_counts_the_compacted_request() {
        let elided = std::collections::BTreeSet::new();
        let history = [oxgraft_seams::Message::user("x".repeat(400))];
        let system = "s".repeat(40);
        let fresh = after_compaction(1_000_000, &system, &[], &history, &elided);
        assert!((100..200).contains(&fresh), "{fresh}");
        assert_eq!(after_compaction(5, &system, &[], &history, &elided), fresh);
        assert_eq!(after_compaction(0, &system, &[], &history, &elided), 0);
    }

    // SPEC-0003 AC121, AC122 (GRAFT-0191): the wrap-up's estimate is the
    // checklist's (the last request) plus its instruction, and the reserve is
    // a turn and the wrap-up, only when the wrap-up is on.
    #[test]
    fn the_wrap_up_needs_room_for_one_request() {
        let extra = estimate(0);
        assert!(extra > 50 && extra < 200, "the instruction is a few lines: {extra}");
        assert_eq!(estimate(400), 400 + extra);
        assert!(fits(None, 1_000_000, 1_000_000));
        assert!(fits(Some(1_000), 600 - extra, 400));
        assert!(!fits(Some(1_000), 601 - extra, 400));
        assert!(!fits(Some(10), u64::MAX, u64::MAX), "saturates instead of overflowing");
        assert_eq!(reserve(true, u64::MAX), u64::MAX);
        assert_eq!(reserve(false, 400), 0);
        assert_eq!(reserve(true, 0), 0, "the first turn always runs");
        assert_eq!(reserve(true, 400), 2 * (400 + extra));
    }

    // SPEC-0003 AC127 (review fix 378): the reserve stops the run only when
    // the wrap-up then fits; with a request over half the budget the turn runs
    // as with the wrap-up off, so the wrap-up never makes a run worse.
    #[test]
    fn the_reserve_stops_only_when_the_wrap_up_then_fits() {
        let e = estimate(400);
        // Room for a turn and the wrap-up: go on.
        assert!(!stop_before_turn(10_000, 400, true, 400));
        // Room for the wrap-up only: stop (and the wrap-up fits).
        let used = 1_000 - e - 1;
        assert!(stop_before_turn(1_000, used, true, 400));
        assert!(fits(Some(1_000), used, 400));
        // B/2 < e <= B, after turn 1: no room for the wrap-up either, so the
        // turn runs, as it does with the wrap-up off.
        let budget = e + e / 2;
        assert!(!fits(Some(budget), e, 400));
        assert!(!stop_before_turn(budget, e, true, 400));
        assert_eq!(stop_before_turn(budget, e, true, 400), stop_before_turn(budget, e, false, 400));
        // Past the budget: always stop; off, the plain check.
        assert!(stop_before_turn(1_000, 1_001, true, 400));
        assert!(stop_before_turn(1_000, 1_001, false, 0));
        assert!(!stop_before_turn(1_000, 1_000, false, 400));
    }

    // SPEC-0003 AC127 (review fix 378): what was added after the last reply
    // (tool results) counts toward the next request.
    #[test]
    fn the_estimate_counts_tool_results_added_since_the_last_request() {
        use oxgraft_seams::{Block, Message, Role};
        let result = Message {
            role: Role::User,
            content: vec![Block::ToolResult {
                tool_use_id: "t1".into(),
                content: "x".repeat(4_000),
                is_error: false,
                images: Vec::new(),
            }],
        };
        let none = std::collections::BTreeSet::new();
        let grown = next_context(400, std::slice::from_ref(&result), &none);
        assert!(grown >= 400 + 900, "{grown}");
        assert_eq!(next_context(400, &[], &none), 400);
        assert_eq!(next_context(0, std::slice::from_ref(&result), &none), 0, "before the first request");
        let elided = std::collections::BTreeSet::from(["t1".to_string()]);
        assert!(next_context(400, std::slice::from_ref(&result), &elided) < grown, "a stubbed result is small");
    }

    // SPEC-0003 AC120 (GRAFT-0191): the instruction names the limit and asks
    // for what was done, what is left and what was not verified.
    #[test]
    fn the_message_names_the_limit_and_asks_for_the_state() {
        let m = message("reached max turns (3)");
        assert!(m.contains("reached max turns (3)"));
        for want in ["finished", "left to do", "did not verify", "Do not call tools"] {
            assert!(m.contains(want), "{want}: {m}");
        }
        assert_eq!(Limit::TokenBudget.as_str(), "token_budget");
        assert_eq!(Limit::MaxTurns.as_str(), "max_turns");
    }
}

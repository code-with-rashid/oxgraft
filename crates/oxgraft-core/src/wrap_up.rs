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
//! uses, SPEC-0003 AC91). SPEC-0003 AC120-AC126.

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

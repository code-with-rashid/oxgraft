//! Turn meter (GRAFT-0197, after Freehand's status line; clean room, from its
//! README, prompt and observed behaviour). With `turn_meter` on, the loop
//! appends one short text block after the tool results of every top-level
//! turn, so the model sees its own resource use: the turn of `max_turns`, the
//! last request's context of the window, the run's tokens in (with the cached
//! share) and out, the token budget used, the cost when a price is
//! configured, and the time since the run started.
//!
//! The block is appended to the new tool-results message (history stays
//! append-only, earlier messages and the system prompt are untouched, so
//! cached prefixes survive). One fixed sentence in the system prompt says the
//! line exists. Off by default; never shown to subagents. SPEC-0003
//! AC137-AC143.

use oxgraft_seams::Usage;
use serde::Deserialize;

/// How each meter line starts; the system prompt names it.
pub const PREFIX: &str = "[meter]";

/// The sentence added to the system prompt while the meter is on (AC139).
pub const PROMPT: &str = "\n\nTURN METER: after the tool results of each turn the harness adds one line starting \
with `[meter]`: the turn number of the limit, context used of the window, tokens so far (cached share), budget \
and cost when set, and time elapsed. It is a reading to help you pace the work, not an instruction.";

/// A model's price in US dollars per million tokens (AC141). Cached input
/// tokens cost `cached_input` when set, else `input`.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Price {
    pub input: f64,
    pub output: f64,
    #[serde(default)]
    pub cached_input: Option<f64>,
}

impl Price {
    /// The cost of `usage` in US dollars.
    pub fn cost(&self, usage: Usage) -> f64 {
        let cached = usage.cached_input_tokens.min(usage.input_tokens);
        let fresh = usage.input_tokens - cached;
        let per = |tokens: u64, rate: f64| tokens as f64 * rate / 1_000_000.0;
        per(fresh, self.input)
            + per(cached, self.cached_input.unwrap_or(self.input))
            + per(usage.output_tokens, self.output)
    }
}

/// What one meter line reports.
#[derive(Debug, Clone, Copy)]
pub struct Reading {
    pub turn: u32,
    pub max_turns: u32,
    /// The last request's input + output tokens.
    pub context: u64,
    pub window: Option<u64>,
    /// The run's usage so far (compactions included).
    pub usage: Usage,
    pub budget: Option<u64>,
    pub price: Option<Price>,
    pub elapsed: std::time::Duration,
}

/// `48210` → `48,210`.
fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// `part` of `whole` as a whole percentage, rounded down.
fn percent(part: u64, whole: u64) -> u64 {
    (u128::from(part) * 100 / u128::from(whole.max(1))) as u64
}

impl Reading {
    /// The meter line (AC138): parts whose data is unknown are left out.
    pub fn line(&self) -> String {
        let mut parts = vec![format!("{PREFIX} turn {} of {}", self.turn, self.max_turns)];
        parts.push(match self.window {
            Some(w) => {
                format!("context {} / {} tokens ({}%)", grouped(self.context), grouped(w), percent(self.context, w))
            }
            None => format!("context {} tokens", grouped(self.context)),
        });
        let u = self.usage;
        parts.push(format!(
            "total in {} (cached {}) out {}",
            grouped(u.input_tokens),
            grouped(u.cached_input_tokens),
            grouped(u.output_tokens)
        ));
        if let Some(b) = self.budget {
            let used = u.input_tokens + u.output_tokens;
            parts.push(format!("budget {} / {} tokens ({}%)", grouped(used), grouped(b), percent(used, b)));
        }
        if let Some(price) = self.price {
            parts.push(format!("${:.2}", price.cost(u)));
        }
        parts.push(format!("{:.1} min elapsed", self.elapsed.as_secs_f64() / 60.0));
        parts.join(" | ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn reading() -> Reading {
        Reading {
            turn: 12,
            max_turns: 40,
            context: 48_210,
            window: Some(400_000),
            usage: Usage { input_tokens: 512_004, output_tokens: 9_310, cached_input_tokens: 431_877 },
            budget: None,
            price: None,
            elapsed: Duration::from_secs(378),
        }
    }

    // GRAFT-0197, SPEC-0003 AC138.
    #[test]
    fn the_line_names_turn_context_tokens_and_time() {
        assert_eq!(
            reading().line(),
            "[meter] turn 12 of 40 | context 48,210 / 400,000 tokens (12%) | total in 512,004 (cached 431,877) out \
             9,310 | 6.3 min elapsed"
        );
    }

    // GRAFT-0197, SPEC-0003 AC138, AC141: unknown parts are left out; budget and cost when set.
    #[test]
    fn window_budget_and_cost_appear_only_when_known() {
        let mut r = reading();
        r.window = None;
        assert!(r.line().contains("| context 48,210 tokens |"), "{}", r.line());
        r.budget = Some(1_000_000);
        r.price = Some(Price { input: 2.0, output: 10.0, cached_input: Some(0.2) });
        let line = r.line();
        assert!(line.contains("budget 521,314 / 1,000,000 tokens (52%)"), "{line}");
        // 80,127 fresh × $2 + 431,877 cached × $0.2 + 9,310 out × $10, per million.
        assert!(line.contains("| $0.34 |"), "{line}");
        assert!(!reading().line().contains('$'));
        assert!(!reading().line().contains("budget"));
    }

    #[test]
    fn cached_tokens_cost_the_input_price_when_none_is_given() {
        let p = Price { input: 1.0, output: 0.0, cached_input: None };
        let u = Usage { input_tokens: 1_000_000, output_tokens: 5, cached_input_tokens: 400_000 };
        assert!((p.cost(u) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn numbers_are_grouped() {
        assert_eq!(grouped(0), "0");
        assert_eq!(grouped(999), "999");
        assert_eq!(grouped(1_000), "1,000");
        assert_eq!(grouped(1_234_567), "1,234,567");
    }
}

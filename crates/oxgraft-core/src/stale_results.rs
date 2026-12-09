//! Stale-results guard (GRAFT-0192, after DeepCode's evidence ledger;
//! behaviour only): warn the model, then stop the run, when tool results keep
//! bringing nothing new.
//!
//! The loop guards (GRAFT-0007, GRAFT-0151) key on identical calls. A model
//! that varies its arguments without learning anything (re-reading a file with
//! shifted line ranges, near-identical searches, the same tests with another
//! filter) passes them. This guard keys on the result instead: a result is
//! *stale* when the same tool already returned exactly the same text (and
//! images) earlier in this run.
//!
//! Rules (SPEC-0003 AC130):
//! - Opt-in: `stale_results_stop = N` (`None`: off, the default). `N` below 2
//!   counts as 2, so a warning always comes first.
//! - The streak counts stale results in a row. A new result resets it.
//! - A call that may have changed files (the verify gate's `Mutation` or
//!   `External`, when it did not fail) resets the streak and forgets every
//!   result seen, since the same output can mean something else after a
//!   change. A successful compaction forgets them too: the old results are no
//!   longer in view.
//! - Neutral, neither counted nor resetting: failed calls (refusals, denied
//!   approvals, loop-guard blocks, tool errors; the consecutive-mistake breaker,
//!   GRAFT-0041, handles those) and the polling tools `bash_output` and `todo`.
//! - Output is compared exactly as the model saw it (after secret masking).
//!   Timing noise is not stripped: a result that differs only in a duration
//!   counts as new, which can only make the guard fire later, never wrongly.
//! - At the end of a turn whose streak reached the warning point (two thirds of
//!   `N`, rounded up, and below `N`), a note is appended to the tool results
//!   and a `warning` event is emitted, once per streak. The run stops with
//!   "`N` tool results in a row brought nothing new" only at the end of a later
//!   turn, so the model always has a step to read the warning.
//! - Each run (a user turn, or a subagent's run) has its own guard: a new user
//!   message starts over.

use std::collections::HashSet;
use std::hash::{Hash, Hasher};

/// Tools that legitimately return the same thing again: polling a background
/// command, rewriting the todo list.
const EXEMPT: &[&str] = &["bash_output", "todo"];

/// What the guard asks for at the end of a turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// Nothing to do.
    Fine,
    /// Append this note to the tool results (and emit a warning).
    Warn(String),
    /// Stop the run with this reason.
    Stop(String),
}

#[derive(Debug)]
pub(crate) struct StaleResults {
    /// `(warn_at, stop_at)`; `None`: the guard is off.
    limits: Option<(u32, u32)>,
    seen: HashSet<u64>,
    streak: u32,
    warned: bool,
}

impl StaleResults {
    pub(crate) fn new(stop: Option<u32>) -> Self {
        let limits = stop.filter(|&n| n > 0).map(|n| {
            let n = n.max(2);
            ((2 * n).div_ceil(3).min(n - 1), n)
        });
        Self { limits, seen: HashSet::new(), streak: 0, warned: false }
    }

    /// Record one tool result as the model sees it. `changed`: the call may
    /// have changed files (judged by the verify gate's classification).
    pub(crate) fn record(
        &mut self,
        tool: &str,
        content: &str,
        images: &[oxgraft_seams::model::ToolImage],
        is_error: bool,
        changed: bool,
    ) {
        if self.limits.is_none() || is_error {
            return;
        }
        if changed {
            self.forget();
        }
        if EXEMPT.contains(&tool) {
            return;
        }
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        (tool, content).hash(&mut hasher);
        for image in images {
            (&image.media_type, &image.data).hash(&mut hasher);
        }
        if self.seen.insert(hasher.finish()) {
            self.streak = 0;
            self.warned = false;
        } else {
            self.streak += 1;
        }
    }

    /// Forget every result seen (after a change or a compaction).
    pub(crate) fn forget(&mut self) {
        self.seen.clear();
        self.streak = 0;
        self.warned = false;
    }

    /// Called once at the end of each turn with tool calls.
    pub(crate) fn end_turn(&mut self) -> Verdict {
        let Some((warn_at, stop_at)) = self.limits else {
            return Verdict::Fine;
        };
        if self.streak >= stop_at && self.warned {
            return Verdict::Stop(format!("{stop_at} tool results in a row brought nothing new"));
        }
        if self.streak >= warn_at && !self.warned {
            self.warned = true;
            return Verdict::Warn(format!(
                "[The last {} tool results brought nothing new: each repeated a result you had already seen in \
                 this run. Varying the arguments is not helping. Change approach (act on what you already know, \
                 make the change, or ask the user) or finish with what you have. If results keep repeating, the \
                 run will be stopped after {stop_at}.]",
                self.streak
            ));
        }
        Verdict::Fine
    }
}

#[cfg(test)]
mod tests {
    use super::{StaleResults, Verdict};

    fn ok(guard: &mut StaleResults, tool: &str, out: &str) {
        guard.record(tool, out, &[], false, false);
    }

    // GRAFT-0192, SPEC-0003 AC130: off by default and with 0.
    #[test]
    fn off_never_warns() {
        for limit in [None, Some(0)] {
            let mut g = StaleResults::new(limit);
            for _ in 0..50 {
                ok(&mut g, "read", "same");
            }
            assert_eq!(g.end_turn(), Verdict::Fine);
        }
    }

    // GRAFT-0192, SPEC-0003 AC130: warn at two thirds, stop at N, only in a later turn.
    #[test]
    fn warns_then_stops_a_turn_later() {
        let mut g = StaleResults::new(Some(6));
        ok(&mut g, "grep", "hits");
        for _ in 0..3 {
            ok(&mut g, "grep", "hits");
        }
        assert_eq!(g.end_turn(), Verdict::Fine, "3 stale < warn at 4");
        ok(&mut g, "grep", "hits");
        assert!(matches!(g.end_turn(), Verdict::Warn(m) if m.contains("last 4 tool results")));
        ok(&mut g, "grep", "hits");
        assert_eq!(g.end_turn(), Verdict::Fine, "warned once per streak; 5 < 6");
        ok(&mut g, "grep", "hits");
        assert_eq!(g.end_turn(), Verdict::Stop("6 tool results in a row brought nothing new".into()));
    }

    // A streak that jumps past N in one turn gets the warning first.
    #[test]
    fn never_stops_without_a_warning_first() {
        let mut g = StaleResults::new(Some(3));
        for _ in 0..10 {
            ok(&mut g, "read", "x");
        }
        assert!(matches!(g.end_turn(), Verdict::Warn(_)));
        assert!(matches!(g.end_turn(), Verdict::Stop(_)));
        // N = 1 counts as 2: warn at 1, stop at 2.
        let mut g = StaleResults::new(Some(1));
        ok(&mut g, "read", "x");
        ok(&mut g, "read", "x");
        assert!(matches!(g.end_turn(), Verdict::Warn(_)));
        ok(&mut g, "read", "x");
        assert!(matches!(g.end_turn(), Verdict::Stop(m) if m.starts_with("2 ")));
    }

    // New results, changes and compaction reset; errors and polling are neutral.
    #[test]
    fn resets_and_neutral_results() {
        let mut g = StaleResults::new(Some(3));
        ok(&mut g, "read", "a");
        ok(&mut g, "read", "a");
        ok(&mut g, "read", "b");
        assert_eq!(g.streak, 0, "a new result resets");
        ok(&mut g, "read", "a");
        assert_eq!(g.streak, 1);
        g.record("read", "denied", &[], true, false);
        g.record("read", "denied", &[], true, false);
        ok(&mut g, "bash_output", "running");
        ok(&mut g, "bash_output", "running");
        assert_eq!(g.streak, 1, "errors and polling neither count nor reset");
        g.record("bash", "", &[], false, true);
        assert_eq!(g.streak, 0, "a change resets");
        ok(&mut g, "read", "a");
        assert_eq!(g.streak, 0, "and forgets what was seen");
        ok(&mut g, "read", "a");
        g.forget();
        ok(&mut g, "read", "a");
        assert_eq!(g.streak, 0, "compaction forgets too");
        // The same text from another tool is a new result.
        ok(&mut g, "grep", "a");
        assert_eq!(g.streak, 0);
    }
}

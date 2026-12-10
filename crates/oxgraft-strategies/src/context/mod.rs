mod trace;

pub use trace::{SummaryWithTraceFallback, TraceCompaction};

use oxgraft_seams::{ContextItem, ContextStrategy, Origin, Provenance, Seam, Strategy, StrategyInfo};

/// Once the request nears the context window, send older tool results as
/// short stubs, keeping the newest that fit the budget (GRAFT-0111). Core
/// offers items newest first with recent and small ones pinned.
#[derive(Debug, Clone, Copy, Default)]
pub struct PruneOldToolOutput;

static PRUNE: StrategyInfo = StrategyInfo {
    id: "prune_old_tool_output",
    seam: Seam::Context,
    summary: "Stub out the oldest large tool outputs in the request before compaction is needed.",
    provenance: Provenance {
        origin: Origin::CleanRoom,
        harness: Some("opencode"),
        license: Some("MIT"),
        graft: Some("GRAFT-0111"),
        notes: "Idea from OpenCode's tool-output pruning and Claude Code's micro-compaction; own design (sticky, \
                newest-first, history untouched). Core also pins the last two tool batches and results under \
                ~1 KiB (GRAFT-0155, after VT Code).",
    },
};

impl Strategy for PruneOldToolOutput {
    fn info(&self) -> &StrategyInfo {
        &PRUNE
    }
}

impl ContextStrategy for PruneOldToolOutput {
    fn select(&self, items: &[ContextItem], budget: usize) -> Vec<String> {
        PinnedThenInOrder.select(items, budget)
    }

    fn keep_tool_outputs(&self, items: &[ContextItem], budget: usize) -> Option<Vec<String>> {
        // Items arrive newest first: keep pinned ones, then the newest that fit.
        Some(PinnedThenInOrder.select(items, budget))
    }
}

/// Keep every pinned item, then add the rest in order while they fit.
///
/// Deliberately naive baseline. Candidate grafts: Aider-style repo map,
/// OpenCode/Pi-style compaction, retrieval.
#[derive(Debug, Clone, Copy, Default)]
pub struct PinnedThenInOrder;

static INFO: StrategyInfo = StrategyInfo {
    id: "pinned_then_in_order",
    seam: Seam::Context,
    summary: "Pinned items always; the rest in order until the token budget is spent.",
    provenance: Provenance::original("Baseline to measure smarter context strategies against."),
};

impl Strategy for PinnedThenInOrder {
    fn info(&self) -> &StrategyInfo {
        &INFO
    }
}

impl ContextStrategy for PinnedThenInOrder {
    fn select(&self, items: &[ContextItem], budget: usize) -> Vec<String> {
        let mut used: usize = items.iter().filter(|i| i.pinned).map(|i| i.tokens).sum();
        let mut chosen = Vec::new();
        for item in items {
            if item.pinned {
                chosen.push(item.id.clone());
            } else if used + item.tokens <= budget {
                used += item.tokens;
                chosen.push(item.id.clone());
            }
        }
        chosen
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, tokens: usize, pinned: bool) -> ContextItem {
        ContextItem { id: id.into(), tokens, pinned }
    }

    // ADR 0008: the baseline declares no tool-output pruning, so profiles that
    // select it behave as before the context seam was consulted.
    #[test]
    fn baseline_does_not_prune_tool_output() {
        let items = [item("a", 500, false), item("b", 500, false)];
        assert_eq!(PinnedThenInOrder.keep_tool_outputs(&items, 10), None);
    }

    // GRAFT-0111: items arrive newest first; the newest that fit are kept.
    #[test]
    fn prune_keeps_pinned_and_the_newest_that_fit() {
        let items = [item("t9", 50, true), item("t8", 300, false), item("t7", 300, false), item("t6", 300, false)];
        assert_eq!(PruneOldToolOutput.keep_tool_outputs(&items, 700).unwrap(), vec!["t9", "t8", "t7"]);
        assert_eq!(PruneOldToolOutput.keep_tool_outputs(&items, 0).unwrap(), vec!["t9"]);
    }

    #[test]
    fn keeps_pinned_and_fills_budget_in_order() {
        let items = [item("sys", 50, true), item("a", 30, false), item("b", 40, false), item("c", 10, false)];
        assert_eq!(PinnedThenInOrder.select(&items, 100), vec!["sys", "a", "c"]);
    }

    #[test]
    fn pinned_items_survive_an_exhausted_budget() {
        let items = [item("sys", 500, true), item("a", 1, false)];
        assert_eq!(PinnedThenInOrder.select(&items, 100), vec!["sys"]);
    }
}

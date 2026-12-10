---
id: GRAFT-0111
title: Prune old tool output from the request before compacting
kind: adopt
status: trial
seam: context
donor: opencode
donor_version: "v1.19.6"
license: MIT
origin: clean-room
strategy: "prune_old_tool_output"
opened: 2026-12-08
decided: ""
---

## Observation

OpenCode offers tool-output pruning alongside auto-compaction: old tool results
are dropped from what is sent while the conversation continues
([config.mdx at v1.19.6](https://github.com/anomalyco/opencode/blob/v1.19.6/packages/web/src/content/docs/config.mdx)).
Claude Code's changelog describes a similar "micro-compaction" of old tool
results ahead of a full summary (reference only). Oxgraft's `context` seam
existed but was never consulted (STATUS known problem), so compaction was the
only lever.

## Why it matters

Tool output (file reads, test logs) dominates long sessions. Summarising the
whole history loses detail the model is still using; dropping only old, large
outputs keeps the recent working set and the reasoning intact, and postpones
the lossy, costly compaction call.

## Hypothesis

On long tasks (≥ 30 turns) with `lean-context` versus `default`: fewer
compactions per task (target ≥ 50% fewer), equal or better pass rate, and
≤ 5% more tool calls (re-runs of elided reads). Reject if the pass rate drops
or re-runs eat the token savings.

## Implementation

ADR 0008: `ContextStrategy::keep_tool_outputs` (defaults to no pruning), core
module `oxgraft-core/src/context.rs` (request view, sticky
`Session::elided_outputs`, 60% trigger / 40% target, recent and small results
pinned), strategy `prune_old_tool_output` (newest-first within budget), trial
profile `lean-context`. History is never edited; only `tool_result` content in
the request is replaced by a stub.

**Refinement (GRAFT-0155).** After VT Code: all results of the last two
assistant tool-call batches are pinned too, and nothing under 256 estimated
tokens (~1 KiB) is stubbed. See
[GRAFT-0155](GRAFT-0155-prune-protects-latest-tool-batches.md), which also
records Hermes' caution that pruning alone ratchets.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

Not yet run: needs the M4 evaluation runner and a real model.

## Decision

Pending.

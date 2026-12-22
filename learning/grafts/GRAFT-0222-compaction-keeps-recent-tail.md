---
id: GRAFT-0222
title: Keep the newest turns word for word when a model summary compacts the history
kind: adopt
status: proposed
seam: context
donor: crush
donor_version: "v1.0.0"
license: FSL-1.1-MIT
origin: clean-room
strategy: ""
opened: 2026-12-12
decided: ""
---

## Observation

Crush v1.0.0, "compaction that keeps the working set"
([f5715f8](https://github.com/charmbracelet/crush/commit/f5715f81)), from its
documentation only (clean-room donor:
[`docs/configuration/05-options.md`](https://github.com/charmbracelet/crush/blob/v1.0.0/docs/configuration/05-options.md#option-compaction)):

- `tail-tokens`: the most recent conversation is kept **word for word** and only
  what came before is summarized; default 15% of the context window, capped at
  25%;
- `prune-tool-results` (default on): from 60% full, older tool output is shown
  as a one-line note of what ran, without changing stored history;
- `observe-memory` (opt-in): decisions and constraints recorded after each
  turn and kept verbatim beside every checkpoint;
- the server API can preview a checkpoint before it replaces the session.

Other watched harnesses keep a recent tail too (see
`learning/harnesses/hermes-agent.md`, tail clamped to 2.5% of the window;
`jcode.md`, last 10 turns).

## Oxgraft today (checked 2026-12-12)

The model-summary path replaces **everything**: `summary_shaped` calls
`shape(session, summary, session.messages.len(), true)`, so `keep_from` is the
end of the history (`crates/oxgraft-core/src/agent.rs`, `compact`). The user's
latest words, the last tool results and the exact error being fixed survive only
as the model's paraphrase. GRAFT-0169 (`recall`, opt-in) can fetch them back
afterwards; GRAFT-0111 (opt-in) already prunes old output view-only; GRAFT-0209
carries file lists.

## Why it matters

Right after a compaction the model is mid-task: the last few turns are what it
needs most, and paraphrase loses exact paths, error text and the user's last
instruction. It is the step most likely to go wrong in long real-model runs.

## Hypothesis

On long tasks that compact at least once (eval set with `compact_at` low enough
to force it), keeping a tail of ~15% of the window (cut at a turn boundary,
never splitting a tool call from its result, thinking blocks unchanged) gives a
higher pass rate and fewer repeated tool calls in the 5 turns after a
compaction, at no more than 10% more input tokens per post-compaction turn.
Reject if pass rate doesn't improve or the next compaction comes so much sooner
that total compactions per task rise by more than a third.

## Implementation

A `context` strategy option (e.g. `compaction_tail = 0.15`, off by default in
the trial): the summary request covers `messages[..k]`, the history becomes
summary + `messages[k..]` (whole-history replacement, append-only rule kept).
`keep_from` already exists for the model-free trace (GRAFT-0159), so the seam
can express it. The tail must fit under the compaction point with headroom, or
it shrinks to the last whole turn.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

## Decision

Pending.

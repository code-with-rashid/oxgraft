---
id: GRAFT-0168
title: Cap the compaction point on very large context windows
kind: adopt
status: trial
seam: context
donor: claude-code
donor_version: "v2.1.339"
license: proprietary
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

Claude Code 2.1.334 moved the auto-compact point to about 400K tokens on most
1M-context models, rather than near the end of the window: compact for
quality, not only to fit
([CHANGELOG](https://github.com/anthropics/claude-code/blob/v2.1.339/CHANGELOG.md)).
Oxgraft compacts at 80% of `context_window`, so on a 1M window the first
compaction comes at 800K tokens. Every request before that pays for the whole
history, and long-context recall degrades well before the limit.

## Why it matters

Large windows invite very long histories that cost more per turn and that
models attend to less reliably. A cap lets users with 1M-token models choose
an earlier point without pretending the window is smaller (which would also
change pruning and overflow reporting).

## Hypothesis

`compact_at = 400000` on 1M-token models lowers tokens per task on long
sessions without lowering task success. Unproven: it needs a long-session
evaluation, so it ships off by default.

## Implementation

- `AgentConfig::compact_at`: the threshold check compacts when a request used
  more than `min(compact_at, 80% of window)` tokens.
- CLI config key `compact_at` (0 or unset: off), shown in `oxgraft config`,
  documented in `docs/usage.md`. Not trust-gated: it can only make compaction
  earlier.

SPEC-0006 AC20. Test: `compact_at_caps_the_compaction_point`.

## Evaluation

Needed: long real-model sessions on a 1M-token model with and without
`compact_at = 400000`, comparing tokens per task and success. Not run.

## Decision

Pending.

## Review fix (iteration 261)

Review 222 (M6): `compact_at` had no lower bound. A value below the system
prompt and tool schema size made every turn compact, and the thrash breaker
then stopped the run with a context diagnosis that did not name the cause.
Now a value under that fixed size plus 2,000 tokens of headroom
(`COMPACT_AT_HEADROOM`) is ignored for the run with one warning that names the
smallest useful value, and the 80%-of-window rule applies. SPEC-0006 AC60;
test `compact_at_below_the_prompt_size_falls_back_to_the_window_rule`
(`compact_at_caps_the_compaction_point` and `notes_survive_compaction` now use
a realistic cap).

## Review fix (iteration 278)

The floor was computed once per run from the tools known at the start: all
tools, deferred MCP tools included (too high while they are hidden), but not
`recall`, which appears after the first compaction (too low). It is now
recomputed at each turn's threshold check from the tool definitions the turn
actually sent (a JSON size estimate, cheap next to a model call), with the
warning still given once per run. SPEC-0006 AC70; test
`compact_at_floor_follows_the_tools_sent`.

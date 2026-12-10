---
id: GRAFT-0192
title: Warn, then stop, when tool results keep bringing nothing new
kind: adopt
status: trial
seam: core
donor: deepcode
donor_version: "v2.4.0"
license: MIT
origin: clean-room
strategy: ""
opened: 2026-12-09
decided: ""
---

## Observation

DeepCode's evidence ledger
([evidence_ledger.py at v2.4.0](https://github.com/HKUDS/DeepCode/blob/v2.4.0/core/agent_runtime/evidence_ledger.py),
[goals-and-headless.md](https://github.com/HKUDS/DeepCode/blob/v2.4.0/docs/guide/goals-and-headless.md#goals--an-objective-the-session-keeps))
keys on the call **and its result**: for each canonical call (tool + sorted
arguments) it counts fingerprints of the result the model read (truncation
included). A call whose same result comes back 3 times gets a reminder to
change approach. Two streaks end a turn: results in a row the model had
**already seen** for that call (warning at 8, stop at 12), and calls in a row
it had **already made** earlier in the run (warning at 30, stop at 40; higher
because polling legitimately repeats and test timings add noise). Any new
result resets the first streak; any new call resets both. Calls to tools that
wait on other work don't count, and the first repeat of a call made before the
history was compacted doesn't count (its result is no longer in view) but
doesn't reset either. The stop comes only after the model has had one step to
read the warning; a message from the user resets the count. Reminders never
quote tool output. The module's docstring cites a real run that "alternated
two commands 741 times in a single Turn, getting the same two results each
time, until the provider account ran dry".

## Why it matters

Oxgraft blocks a 4th identical consecutive call (GRAFT-0007), cycles of period
2-4 with identical inputs (GRAFT-0151) and repeated tool errors (GRAFT-0041).
All key on identical calls. A model that varies arguments without learning
anything (re-reading a file with shifted line ranges, grepping near-identical
patterns, `git status` / `git diff` / `cat` in changing order, a test command
with a different `-k` that selects nothing) passes every guard and runs until
`max_turns` or the token budget. Result novelty catches that shape directly.

## Hypothesis

On a set of scripted mock-provider loops (varied calls, repeating results) the
guard stops each within its limit plus one step, and on the recorded eval set
it never fires on a run that passed (0 false stops). Measured on real runs:
the share of failed runs that end at `max_turns` falls, and median tokens of
failed runs fall, with unchanged pass rate. Reject on any false stop in the
eval set that can't be fixed by exempting a tool class.

## Implementation

Iteration 381. Opt-in, off by default: `stale_results_stop = N` in the config
(`AgentConfig::stale_results_stop`, `0` off, like `verify_gate`); a core
stability guard next to the consecutive-mistake breaker (GRAFT-0041), not a
strategy, in `crates/oxgraft-core/src/stale_results.rs` with small hooks in
`agent.rs` (record after each result, check at the end of the turn, forget
after a compaction). Simpler than DeepCode: one streak only, keyed on the
result, not the call (the identical-call shapes are already blocked by
GRAFT-0007/0151, and keying on (tool, result) is what catches varied
arguments).

Decisions:
- Stale = the same tool already returned exactly this text (and these
  images) in the run, as the model saw it after secret masking. No timing
  normalisation: a differing duration makes a result new, so noise can only
  delay the guard, never cause a false stop.
- Warn at two thirds of `N` (rounded up, below `N`; DeepCode's 8 of 12),
  once per streak, with a note appended to the turn's tool results
  (append-only, never quoting output) and a `warning` event. Stop at `N`
  only at the end of a later turn, so the model always reads the warning
  first. Reason: "`N` tool results in a row brought nothing new" (exit 3).
- Reset: any new result; a call that may have changed files (the verify
  gate's `Mutation` or `External`, unless it failed) or a compaction also
  forgets every result seen.
- Neutral (neither counted nor resetting): failed calls (denied approvals,
  refusals, loop-guard blocks, tool errors; GRAFT-0041 counts those) and
  the polling tools `bash_output` and `todo` (DeepCode exempts waits too).
- Subagents: same rules, each run with its own count (the setting is
  inherited); a stopped subagent's reason goes to the parent as its result.
  A new user message starts a new run and a new count.

SPEC-0003 AC130; tests `stale_results::tests::*`,
`stale_results_warn_then_stop_varied_calls` (core),
`stale_results_stop_ends_a_varied_loop` (CLI e2e, mock provider).
Suggested trial value: `stale_results_stop = 12`.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

## Decision

Pending.

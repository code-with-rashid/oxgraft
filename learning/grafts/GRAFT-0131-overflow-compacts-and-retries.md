---
id: GRAFT-0131
title: Compact and retry once when the provider reports a context overflow
kind: adopt
status: trial
seam: context
donor: pi
donor_version: "v1.8.0"
license: MIT
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

Three watched harnesses independently added this in the last review window:

- pi classifies about 30 provider overflow wordings, excluding rate-limit
  look-alikes, then compacts and retries once
  ([overflow.ts at v1.8.0](https://github.com/earendil-works/pi/blob/v1.8.0/packages/ai/src/utils/overflow.ts),
  [agent-session.ts](https://github.com/earendil-works/pi/blob/v1.8.0/packages/coding-agent/src/core/agent-session.ts#L3153-L3262)).
- OpenCode v2 does the same and also treats HTTP 413 as overflow
  ([provider-error.ts at v2.4.6](https://github.com/anomalyco/opencode/blob/v2.4.6/packages/ai/src/provider-error.ts)).
- Qwen Code runs reactive compaction on overflow, and shrinks the summary input
  if that also overflows
  ([contextLengthError.ts at v0.29.6](https://github.com/QwenLM/qwen-code/blob/v0.29.6/packages/core/src/utils/contextLengthError.ts),
  [203b099](https://github.com/QwenLM/qwen-code/commit/203b0994c57610f8f1e56f62c58db2e4c86ab9c5),
  [72de092](https://github.com/QwenLM/qwen-code/commit/72de09254745b0f998e7403b34efc6e4bb78b600)).

Oxgraft only compacted at 80% of a *configured* window; an overflow error
ended the run (the CLI printed a hint).

## Why it matters

The window is often unknown or wrong for OpenAI-compatible and local models,
and token estimates drift. Long sessions died at their most valuable point.

## Hypothesis

On a mock run where a request overflows, the run completes after one
compaction (verified); on long real-model tasks with unknown windows, fewer
runs end `Failed`. No extra calls when nothing overflows.

## Implementation

`oxgraft_core::context::is_context_overflow` (own phrase list; status 413;
rate-limit wording excluded). In the loop, the first overflow per run compacts
and re-issues the request; a second fails the run with the provider's message.
The mock provider gained `"error": "context_overflow"`. Tests:
`recognises_context_overflow_errors`, `context_overflow_compacts_and_retries_once`.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

Recovery behaviour verified by test; rate needs real-model runs.

## Decision

Pending.

## Review fix (iteration 594): the retry stays within the turn

The retry after an overflow ran as the next loop iteration, so it used up a
turn of `max_turns`: an overflow on the last turn paid for the summary
request and then ended "reached max turns" without sending the retry. The
same held for the retry with the configured `max_tokens` after a raised
limit was rejected (GRAFT-0138). Both retries now stay within the turn (each
is still made at most once) (SPEC-0006 AC306; tests
`an_overflow_on_the_last_turn_is_retried_within_it`,
`a_rejected_raised_limit_on_the_last_turn_is_retried_within_it`).

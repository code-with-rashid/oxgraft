---
id: GRAFT-0132
title: Retry finish_reason "error" and count reasoning tokens reported outside completion
kind: adopt
status: trial
seam: provider
donor: pi
donor_version: "v1.8.0"
license: MIT
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

- pi retries OpenAI-compatible streams that end with `finish_reason: "error"`
  and nothing produced, a gateway's way of reporting an upstream failure
  ([retry.ts at v1.8.0](https://github.com/earendil-works/pi/blob/v1.8.0/packages/ai/src/utils/retry.ts#L60-L160)).
  Oxgraft mapped it to `StopReason::Other("error")` and ended the turn.
- goose counts reasoning tokens that some gateways report outside
  `completion_tokens`: when `prompt + completion + reasoning == total`, output is
  `completion + reasoning` ([bafcf88 at v1.62.0](https://github.com/aaif-goose/goose/commit/bafcf882334002d39925ffbc7d08f5a6bbaa15ad)).
  Oxgraft used `completion_tokens` only, so budgets (GRAFT-0021), `stats` and
  cost undercounted through those gateways.

## Why it matters

Transient gateway failures ended runs, and the token budget could be overshot.

## Hypothesis

A response ending `finish_reason:"error"` with no output is retried (verified by
test). With both usage conventions, reported output equals billed output (tests
for both).

## Implementation

`oxgraft-providers/src/openai.rs` `parse_response` (used by the streaming path
too). Tests: `finish_reason_error_is_transient`,
`reasoning_tokens_outside_completion_are_counted`.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

Correctness fix; verified by unit tests.

## Decision

Pending.

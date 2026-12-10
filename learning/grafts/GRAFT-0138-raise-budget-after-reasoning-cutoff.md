---
id: GRAFT-0138
title: Raise the output limit once when reasoning used the whole budget
kind: adopt
status: trial
seam: provider
donor: goose
donor_version: "v1.62.0"
license: Apache-2.0
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

goose detects a `length`-stopped reply that has reasoning but no visible output
and reports it instead of an empty answer
([3f455b0 at v1.62.0](https://github.com/aaif-goose/goose/commit/3f455b0fc2efdd4caecd926a85ed367890d6c443)).
Oxgraft treated it like any cut-off reply and asked the model to "continue" at
the same `max_tokens`, which a reasoning model fills again before answering.

## Why it matters

Reasoning models on tight output limits loop through continuations and end
with no answer. Extends GRAFT-0090 (empty replies).

## Hypothesis

A reply cut off with nothing visible is retried once with double the limit (at
most 64k), and the run answers (verified by test with the mock). On real
reasoning models, fewer runs end without an answer.

## Implementation

`oxgraft-core/src/agent.rs`: per-run `max_tokens`; on `MaxTokens` with empty
text and no calls, raise it once and nudge the model to answer. Test:
`reasoning_only_cutoffs_raise_the_output_limit_once`.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

Needs a real reasoning model to measure.

## Decision

Pending.

## Review fix (2026-12-08, iteration 213)

A provider may reject the doubled limit ("max_tokens too large"), which ended the run Failed. A
BadRequest on a request sent with the raised limit now retries once at the configured limit, and the
limit is not raised again in that run. The mock provider scripts this with
`{"error": "max_tokens_too_large"}`. Test: `a_rejected_raised_output_limit_falls_back_to_the_configured_one`.

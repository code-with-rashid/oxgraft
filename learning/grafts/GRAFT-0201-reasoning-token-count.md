---
id: GRAFT-0201
title: Report reasoning tokens in usage and show them on the thinking line
kind: adopt
status: proposed
seam: session
donor: claude-code
donor_version: ""
license: proprietary
origin: clean-room
strategy: ""
opened: 2026-12-09
decided: ""
---

## Observation

Claude Code's working line shows a token count next to the elapsed time
("✻ Thinking… (12s · ↓ 1.2k tokens · esc to interrupt)", as recorded in
GRAFT-0180 from observed behaviour). Its public docs don't say whether that
number counts reasoning, all output, or an estimate. Treat it as **unknown**.
Only the idea of a token count on the line is borrowed. Policy `reference`:
observed behaviour only, clean room.

The providers now report the number directly:

- Anthropic: `usage.output_tokens_details.thinking_tokens`. It is part of
  `output_tokens`, and when streaming it arrives only on the final
  `message_delta`
  ([Steering thinking, Pricing](https://platform.claude.com/docs/en/build-with-claude/thinking-steering-and-cost#pricing)).
- OpenAI Chat Completions: `usage.completion_tokens_details.reasoning_tokens`.
  It is counted in `completion_tokens`
  ([openai-openapi](https://github.com/openai/openai-openapi)).
  Oxgraft already parses it (GRAFT-0132, after goose) but drops it after using
  it for the output total.

ADR 0019 has the full per-provider table, with the unknowns marked.

## Why it matters

With adaptive thinking, most output on hard steps can be reasoning the user
never sees. Today the thinking line counts seconds only, and the run summary
gives one `out` number. Neither shows where the output budget went, or why a
step that printed two lines cost thousands of output tokens. Effort settings
(`effort`) are tuned blind.

## Hypothesis

Users and evaluators can see the reasoning share of output per run without
reading raw provider responses. Success means:

- Exact counts are shown wherever the provider reports them (Anthropic API,
  OpenAI with `include_usage`), and nothing is shown where it doesn't.
- No change to what the model sees, to budgets, compaction or `price`
  cost, and no extra stdout or stderr off a terminal.

Reject if:

- a displayed count disagrees with the provider's billed usage;
- it changes any cost or budget figure;
- it shows a number for a provider that reported none.

## Implementation

Not started. It needs ADR 0019 (a `Usage` field is a seam change).

- `oxgraft-seams`: `Usage.reasoning_tokens: u64` (`serde(default)`, part of
  `output_tokens`, clamped to it, summed by `add`).
- `oxgraft-providers`: Anthropic, Bedrock and Vertex read
  `output_tokens_details.thinking_tokens`. OpenAI-compatible keeps the
  GRAFT-0132 value. The mock can report one.
- `oxgraft-protocol`: optional `reasoning_tokens` on `session_finished` (run
  total) and `turn_started` (total of finished requests). Omitted when zero.
  `PROTOCOL_VERSION` stays 1.
- `oxgraft-cli`: the thinking line adds `· 4.2k reasoning tokens so far` when
  non-zero. The summary adds `(R reasoning)` after `out`. `sessions --json`
  adds the field.
- Not in scope:
  - a live count during a request (no provider streams one; estimating from
    summarized thinking text would be wrong);
  - the turn meter (GRAFT-0197 is mid-trial);
  - a separate reasoning price.

Tests to cite: ADR 0019 "Acceptance evidence" items 1-5. On by default with
the thinking line (it only adds information to an existing UI line), but it
stays `proposed` until a maintainer accepts ADR 0019.

## Evaluation

A UI and reporting change. It is judged by correctness against real provider
responses, not by pass rate.

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

Still to do:

- One Anthropic adaptive-thinking run (streaming and not) and one OpenAI
  reasoning-model run with `include_usage`. Compare the reported
  `reasoning_tokens` with the raw response usage.
- Note whether Bedrock and Vertex return the field.

## Decision

Pending: ADR 0019 must be accepted first.

---
id: GRAFT-0197
title: Show the model a one-line meter after every turn
kind: adopt
status: trial
seam: session
donor: freehand
donor_version: "v0.1.4"
license: MIT
origin: clean-room
strategy: ""
opened: 2026-12-09
decided: ""
---

## Observation

After every turn Freehand appends one line the model reads
([agent.py `status_line` at v0.1.4](https://github.com/microsoft/FreeHand/blob/v0.1.4/src/freehand/runtime/agent.py);
setting `status_line`, on by default; described in the system prompt,
[prompt.md](https://github.com/microsoft/FreeHand/blob/v0.1.4/src/freehand/prompt.md)):

```
[harness] turn 12 | context 48,210 / 400,000 tokens | total in 512,004 (cached 431,877) out 9,310 | $1.42 | 6.3 min elapsed
```

The window part appears only when the window is known, the cost only when the
price is known. The prompt tells the model the line exists; it is not an
instruction, just a reading. Freehand's paper attributes part of its lower
cost to the model managing its own resources with this meter in view
(authors' claim, [arXiv:2612.02442](https://arxiv.org/abs/2612.02442); not verified).

## Why it matters

Oxgraft already has budgets (GRAFT-0021: tokens, turns), compaction near the
window (GRAFT-0023), and a tool-less wrap-up when a limit stops the run
(GRAFT-0191). The user can see context use (GRAFT-0099). The model cannot: it
learns about a budget only when it is hit. A model that sees "turn 38 of 40"
or "context 92% full" can wrap up, offload, or stop exploring before the limit
cuts it off.

## Hypothesis

With budgets set (turns or tokens), runs that end by hitting a budget fall by
at least a third, and pass rate does not drop, on the recorded eval set with a
frontier model. Without budgets, median tokens per passed task do not rise more
than 2% (the meter's own cost) and pass rate is unchanged. Reject if pass rate
drops (the model rushes) or the meter breaks prompt-cache prefixes
(`cache_miss` events, GRAFT-0188, attributable to it).

## Implementation

Iteration 414. Opt-in, off by default: `turn_meter = true` in the config
(`AgentConfig::turn_meter`; GRAFT-0199's `minimal` profile also turns it on
with the profile field `turn_meter = true`). A core session feature, not a
strategy, in `crates/oxgraft-core/src/turn_meter.rs` with two small hooks in
`agent.rs`:

- After the tool results of each top-level turn, and after the loop's own
  notes for that turn (verify output, nudges, notices), the loop appends one
  text block to the new tool-results message:
  `[meter] turn N of MAX | context C / W tokens (P%) | total in I (cached K)
  out O | budget U / B tokens (P%) | $X.XX | M.M min elapsed`. Context is the
  last request's input + output; the window share only with a
  `context_window`, the budget only with `max_session_tokens`, the cost only
  with a `price`. Totals and budget count the run (compactions included);
  elapsed is since the run started.
- Append-only and cache-friendly: nothing earlier changes, the meter never
  enters the system prompt. One fixed sentence (`TURN METER: ...`) is added to
  the system prompt while it is on, the same every turn.
- Cost: Oxgraft has no price table, so the price is configured:
  `price = { input, output, cached_input }` in USD per million tokens
  (`cached_input` defaults to `input`). Without it the cost is left out.
- Subagents never get the line or the sentence (Freehand's note about
  subagents with their own budgets is left for later).
- Differences from Freehand: a `[meter]` prefix instead of `[harness]`, a
  percentage for the window and budget, and the budget part (Freehand has no
  token budget). Our own wording throughout (clean room).

SPEC-0003 AC137-AC143; tests `turn_meter::tests::*`,
`turn_meter_appends_a_line_after_each_turn`,
`turn_meter_is_named_in_the_system_prompt_only_when_on`,
`turn_meter_shows_the_cost_when_a_price_is_set` (core, mock provider with
its prompt-cache simulation), `turn_meter_from_the_config_reaches_the_model`
(CLI e2e). `profiles/default.toml` is unchanged.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

## Decision

Pending.

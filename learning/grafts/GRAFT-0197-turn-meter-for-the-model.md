---
id: GRAFT-0197
title: Show the model a one-line meter after every turn
kind: adopt
status: proposed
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

Opt-in `turn_meter = true` in config (off by default). A core session feature,
not a strategy: after the last tool result of a turn, the loop appends one
short text block (append-only; it goes after the results, so cached prefixes
are untouched) with turn n of `max_turns`, context tokens of the window,
total tokens in/out with the cached share, budget used of each set budget,
cost when the model's price is known, and elapsed minutes. One sentence in the
system prompt says the line exists. Not shown to subagents unless their own
budget is set. Tests with the mock provider: the line's presence and format,
budgets reflected, absence when off, cache prefix unchanged between turns.

Value: medium. Effort: low (data already in `Session`).

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

## Decision

Pending.

---
id: GRAFT-0155
title: Pruning keeps the latest two tool batches and every result under 1 KiB
kind: adopt
status: trial
seam: context
donor: vtcode
donor_version: "0.188.5"
license: Apache-2.0
origin: clean-room
strategy: "prune_old_tool_output"
opened: 2026-12-08
decided: ""
---

## Observation

VT Code's execution and compaction guidance protects the model's current
working set when it trims context: the most recent tool-call turns stay whole,
and small outputs are not worth replacing, because each replacement changes the
request prefix and breaks the provider's prompt cache
([execution_policy.md, cache-friendly execution guidance](https://github.com/vinhnx/vtcode/blob/0.188.5/docs/development/execution_policy.md#cache-friendly-execution-guidance),
[compaction.md](https://github.com/vinhnx/vtcode/blob/0.188.5/docs/development/compaction.md);
docs only). Oxgraft's `prune_old_tool_output` (GRAFT-0111, ADR 0008) pinned
results by position in *user messages* (the last three) and anything under
200 estimated tokens (~800 bytes). User messages are not batches: loop nudges,
verify-command notes and chat turns are user messages too, so after two of
them only the newest batch was protected and the one before it, often still in
use, could be stubbed.

## Why it matters

Stubbing a result the model is still reasoning about makes it re-run the tool
(more calls, more tokens), and stubbing small results saves almost nothing
while still invalidating the cached prefix.

## Hypothesis

With `lean-context`: fewer re-runs of a tool whose result was elided within
the last two turns (target: none), and no more compactions than GRAFT-0111
alone.

## Implementation

`oxgraft-core/src/context.rs`: `KEEP_RECENT_TOOL_BATCHES = 2` pins every result
of the last two assistant messages that called tools, in addition to
`KEEP_RECENT_USER_MESSAGES`; `MIN_ELIDE_TOKENS` raised from 200 to 256, so
nothing under about 1 KiB (4 bytes per token) is stubbed. 256 rather than 200
because the stub itself is ~30 tokens and a result of 800 bytes to 1 KiB saves
too little to justify a cache miss. The strategy is unchanged (core decides
what is pinned). ADR 0008 is amended. Tests:
`the_last_two_tool_batches_survive_pruning`, `small_outputs_are_never_stubbed`
(both fail on the previous constants).

**Caution (Hermes).** Hermes Agent measured a tool-result pruning engine
against summary compaction and rejected it: its verbatim floor ratchets up
until pruning frees nothing
([hermes-agent profile](../harnesses/hermes-agent.md)). More pinning raises
that floor. Oxgraft keeps summary compaction as the backstop: pruning runs
before each request at 60% of the window, but compaction triggers on the
provider-reported size of the request actually sent (the pruned view) above
80% (`agent.rs`, after each turn), so when pinned results keep the view above
that line the session still compacts, and compaction clears the elided set.

Related: refines [GRAFT-0111](GRAFT-0111-prune-old-tool-output.md).

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

Not yet run: needs the M4 evaluation runner and a real model.

## Decision

Pending maintainer review.

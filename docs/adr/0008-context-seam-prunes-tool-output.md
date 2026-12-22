---
status: accepted
date: 2026-12-08
---

# ADR 0008: The context seam prunes tool output from the request

## Context

Every profile selected a `context` strategy, but the agent loop never asked
it anything: compaction (GRAFT-0023) was the only context management. Several
watched harnesses shrink old tool output before they summarise the whole
history (OpenCode's tool-output pruning, Claude Code's micro-compaction), which
keeps the recent working set intact and delays the lossy summary.

Two Oxgraft rules constrain how this can work:

- **History is append-only.** Provider-specific blocks (Anthropic thinking)
  must round-trip unchanged, so messages cannot be edited in place.
- **Defaults change only with evidence.** Wiring the seam in must not change
  what any existing profile does.

## Decision

- Add `ContextStrategy::keep_tool_outputs(items, budget) -> Option<Vec<String>>`
  with a default of `None` ("this strategy does not prune"). Existing
  strategies, and so every existing profile, keep their behaviour.
- Before each request, core (`oxgraft-core/src/context.rs`) checks the
  estimated size of the request. Above 60% of `context_window`, it offers every
  tool result not already pruned to the strategy, **newest first**, with results
  in the last three user messages and results under 200 estimated tokens
  pinned. The budget aims the request at 40% of the window.
- Results the strategy does not keep are sent as a one-line stub ("Older tool
  output elided … run the tool again if you need it"). The stored history keeps
  them in full; the ids go into `Session::elided_outputs`, a sticky set, so the
  request prefix only changes when pruning runs again (hysteresis between 40%
  and 60%) and provider prompt caches stay warm. Compaction clears the set.
- Only `tool_result` content is replaced. Assistant messages, tool calls and
  opaque provider blocks pass through unchanged.
- A new strategy `prune_old_tool_output` (GRAFT-0111) opts in, selected by the
  trial profile `lean-context`.

## Consequences

- The `context` seam is now consulted by the loop. `pinned_then_in_order`
  still declares no pruning, so the `default` profile behaves exactly as before.
- Token estimates are bytes/4: rough, but only used to decide *when* to prune.
  Compaction still triggers on the provider-reported usage.
- A pruned result can be needed again; the stub tells the model to re-run the
  tool. Evaluation must show this costs less than it saves before
  `lean-context` can become the default.

## Amendment (GRAFT-0155)

Pinning also covers every result of the last two assistant messages that
called tools (however many user messages followed them), and the size floor
is 256 estimated tokens (~1 KiB) instead of 200. Compaction remains the
backstop when pinned results keep the request above 80% of the window.

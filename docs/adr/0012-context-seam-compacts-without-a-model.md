---
status: accepted
date: 2026-12-08
---

# ADR 0012: The context seam may compact without a model call

## Context

Compaction (GRAFT-0023) always asks the model for a handover summary and
replaces the whole history with task + summary. Two things follow:

- Every compaction costs a model call and can hallucinate or drop details.
  Forge Code (GRAFT-0159) compacts with **no model call**: the oldest span of
  the history is replaced by a template-rendered trace of what the agent did
  (its text, the files it read and changed, the commands it ran, its todo
  changes), and the recent messages are kept as they are.
- When the summary fails (the call errors, the reply is cut off, empty, or
  calls a tool; iteration 214), nothing is compacted. Two failures in a row
  stop the run (GRAFT-0119), even though a cheap, deterministic summary of the
  same history was always possible.

Rendering a trace is a strategy decision (what to keep, how much to evict), so
it belongs in `oxgraft-strategies`. Core must not depend on strategies, and the
`ContextStrategy` seam can only rank items and prune tool output (ADR 0008).

## Decision

- `oxgraft-seams` gains `ModelFreeCompaction { summary, keep_from }` and two
  `ContextStrategy` methods with defaults that keep today's behaviour:
  - `compact_without_model(&self, messages) -> Option<ModelFreeCompaction>`:
    a summary of `messages[..keep_from]` made without a model call. `None`
    (the default) means the strategy offers none.
  - `prefers_model_free_compaction(&self) -> bool` (default `false`): whether
    core uses it *instead of* the model summary (`true`) or only *when the
    model summary fails* (`false`).
- Core (`Agent::compact`) tries the preferred method first and the other one
  second. A model-free compaction is accepted only if `keep_from` is
  `messages.len()` or points at an **assistant** message, so a tool call is
  never separated from its result; anything else is ignored with a warning.
- The new history is one user message (task + summary) followed by
  `messages[keep_from..]` **unchanged**. No message is edited in place;
  provider blocks (Anthropic thinking) in the kept messages round-trip as they
  were. Opaque blocks in the evicted span go with it, as in a full compaction.
- `context_compacted` is emitted as before (`messages` = messages replaced);
  the warning says the compaction made no model call. The protocol is
  unchanged.

## Consequences

- `pinned_then_in_order` and `prune_old_tool_output` offer no model-free
  compaction, so every existing profile, `default` included, behaves exactly
  as before.
- Two strategies use the seam: `trace_compaction` (prefers it; profile
  `trace-compaction`) and `summary_with_trace_fallback` (model summary first;
  profile `summary-fallback`). Both are trials.
- Facts seen only in tool outputs are not in a trace. The trace says so and
  tells the model to re-read files or re-run commands.
- A model-free compaction that keeps recent messages may leave the context
  above the threshold; the existing thrash breaker (GRAFT-0119) still stops a
  run that compacts on consecutive turns.

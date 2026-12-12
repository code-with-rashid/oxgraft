---
status: proposed
date: 2026-12-09
---

# ADR 0017: The model may prune earlier tool results from its own request

## Context

GRAFT-0198 (after Freehand, MIT, treated as clean-room: this ADR uses only its
README, docs and observed behaviour as recorded in the graft record and
`learning/harnesses/freehand.md`) proposes letting the model decide which
earlier tool output it still needs. In Freehand the model edits its own
transcript file; the edited items replace the in-memory history before the
next call; an edit the API rejects is reverted to the last accepted version;
removed items go to a trace the model cannot read; automatic compaction is off.

Oxgraft's context management is all harness-decided: compaction at a threshold
(GRAFT-0023/0168, ADR 0012), age-and-size pruning of tool output in the
request view (ADR 0008, GRAFT-0111/0155), offload of oversized results
(ADR 0011, GRAFT-0152). None of them knows which outputs the model still
needs. The model does.

Freehand's mechanism, as built, breaks binding rules from `AGENTS.md`:

- **History is append-only.** No message is edited in place; provider blocks
  (Anthropic thinking and signatures) round-trip unchanged. The only accepted
  ways to send something other than the stored history are a whole-history
  replacement (compaction, ADR 0012) and a deterministic request *view* that
  stubs tool-result content while the stored history keeps it (ADR 0008).
- **The model must not remove what it was told or what constrains it:** the
  system prompt, user messages, and safety-relevant results (denials, verify
  failures).
- **The event log keeps everything** and is append-only (ADR 0004).

Pieces already in place: `Session::elided_outputs` and `context::view`
(ADR 0008); `cache_watch` (GRAFT-0188), which already names
`context_pruned` as a miss cause; the turn meter (GRAFT-0197), which shows the
model its context use; `recall` over the compaction archive (GRAFT-0169); the
`minimal` eval profile and the `tools` allowlist (GRAFT-0199). The proposed
seen-lines ledger (ADR 0018) must forget a range when its result leaves the
request.

`oxgraft-seams` changes only with an ADR; this one proposes an additive change.

## Options

1. **Freehand as built: an editable transcript file.** Rejected. It is an
   in-place edit of the history, lets the model delete the system prompt, user
   messages, denials and assistant blocks, and makes provider blocks round-trip
   only if the model leaves them byte-identical.
2. **A `prune_context` tool applied as a whole-history replacement**, like
   compaction: a new stored history in which the named results carry a stub,
   the old history archived whole. Append-only in the compaction sense, but:
   the stored history then holds tool results that no tool returned; every
   prune needs the archive (compaction fails closed without it, so pruning
   would too); reverting after an API rejection means keeping the previous
   history around; and each prune renumbers what `recall` sees. It buys
   nothing the view in option 3 does not, at more risk.
3. **A `prune_context` tool applied in the request view** (extends ADR 0008).
   The stored history and the event log never change; the model's choices
   are a sticky, persisted set of result ids (with optional notes) that
   `context::view` stubs, exactly as it stubs ADR 0008's harness choices.
   Revert is "restore the previous set".
4. **Where the policy lives.**
   - a. A tool in `oxgraft-tools`: impossible without giving `ToolContext`
     write access to the session, a far larger seam change.
   - b. A strategy within the existing `ContextStrategy` methods, no seam
     change: `keep_tool_outputs` is only consulted above the 60% trigger and
     receives no model input; wiring the tool's arguments to it through a
     side channel would be hidden coupling. Rejected.
   - c. **An additive, defaulted `ContextStrategy` method** that turns the
     tool on and sets its limits; core owns the tool (as it owns `recall`,
     `remember` and `task`) because only core holds the session. Chosen.

## Decision (proposed)

Options 3 and 4c. Opt-in, trial only; no existing profile changes.

- **Seam.** `oxgraft-seams` gains, with no new dependency:

  ```rust
  /// Limits for model-directed pruning (ADR 0017).
  pub struct ModelPruning {
      pub max_results_per_call: usize, // e.g. 20
      pub max_note_chars: usize,       // e.g. 400; 0 = stubs only, no notes
      pub min_result_tokens: usize,    // results smaller than this can't be pruned
  }
  // on ContextStrategy:
  /// `Some` offers the model a `prune_context` tool (ADR 0017). Default `None`.
  fn model_pruning(&self) -> Option<ModelPruning> { None }
  ```

  A new strategy `model_directed_pruning` (GRAFT-0198, clean-room) wraps a
  base strategy (`pinned_then_in_order` or `prune_old_tool_output`) and
  returns `Some`. Trial profiles: `model-prune` (default + it) and
  `minimal-prune` (`minimal` + it, with `prune_context` added to `tools`).
- **The tool.** Core offers `prune_context` only at depth 0 (not to
  subagents), only when the strategy returns `Some`, and only if the profile's
  `tools` allowlist (GRAFT-0199) permits it. Arguments: a list of result
  handles, each with an optional note. While the strategy is on, the view
  prefixes every tool result with a stable handle (`[r12]`), assigned once per
  result and persisted in the session; the stored content and `tool_result`
  events are unchanged, and the prefix is deterministic, so it does not move
  the cached prefix.
- **What can be pruned.** Only the *content* of earlier `tool_result` blocks.
  The block itself stays, so every tool call keeps its result (pairing is
  never broken). Never touched, whatever the model asks: the system prompt,
  user messages, assistant text and tool calls, provider blocks (thinking,
  signatures), meter lines, and protected results: approval and sandbox
  denials (ADR 0015), hook refusals, verify-gate failures, results under
  `min_result_tokens`, results already elided, and results of the current
  assistant turn. Images in a pruned result go with it (as in ADR 0008).
- **Validation, all or nothing.** Every handle must exist, name a tool
  result, and be prunable; a note must be plain text within
  `max_note_chars` and shorter than the content it replaces. Any failure
  rejects the whole call with a tool error naming the bad handles; nothing is
  applied (fail closed).
- **Applying it.** Accepted handles join `Session::model_pruned`
  (`tool_use_id -> { turn, note }`, persisted like `elided_outputs`,
  skipped when empty). `context::view` renders such a result as
  `[r12 pruned by you at turn T. Your note: … Run the tool again if you need
  it.]`. The note is labelled as the model's own words so it cannot pass for
  tool or user output. The tool's result reports the tokens freed and how much
  of the cached prefix the next request re-sends uncached, so the model can
  weigh the trade.
- **Reverting.** Core keeps the set as of the last request the provider
  accepted. If the first request after the set changed fails with
  `ErrorKind::BadRequest`, core restores that set, emits the revert, resends
  once, and appends to the next tool-results message:
  `[Your prune at turn T was undone: the API rejected the request (…)]`.
  This check runs before the existing `max_tokens` BadRequest retry.
- **Event log.** The stored history keeps every result in full, and the
  original `tool_result` events are never rewritten. A new event
  `context_pruned { by, results, tokens_before, tokens_after, reverted }`
  (`by` = `"model"`; ADR 0008 may later emit it with `"harness"`) records
  each prune and revert. Adding a variant is allowed by ADR 0004;
  `PROTOCOL_VERSION` stays 1.
- **Compaction.** The summary request is built from the view, so pruned
  results are not summarised (the model's choice is respected and the
  summary is cheaper). Compaction keeps only the `model_pruned` entries whose
  results survive in the kept messages, as it does for `elided_outputs`. The
  compaction archive (GRAFT-0169) stores the full stored history, so a pruned
  result becomes reachable through `recall` only after compaction and only
  when `recall` is on. Unlike Freehand, Oxgraft does not hide pruned content
  from the model: re-running the tool is always possible, so hiding buys no
  safety, and the re-read rate is measured instead.
- **ADR 0008 pruning** still runs when the base strategy does it; results the
  model pruned are not offered to it again. The thrash breaker (GRAFT-0119) is
  unchanged.
- **`cache_watch`.** Its signature counts `model_pruned` too, so a miss after
  a prune is reported as `context_pruned` with detail "by the model"; the
  miss is expected, not a harness fault.
- **Turn meter.** Unchanged. It is how the model sees when pruning is worth
  it; the eval runs with it on.
- **Seen lines (ADR 0018).** Pruning a `read` result drops its ranges from the
  ledger, as ADR 0008 pruning does.

## Consequences

- `default`, `baseline`, `lean-context`, `minimal` and every other existing
  profile behave exactly as before: the method defaults to `None` and no
  handle prefixes are added.
- The stored history stays append-only and identical to what was sent before
  pruning; provider blocks round-trip because only `tool_result` content in
  the request view changes. A prune never costs the session information:
  the history, the event log and (after compaction) the archive keep it.
- Each prune invalidates the provider cache from the first pruned result
  onward, once. Frequent small prunes could cost more than they save; the
  tool reports the cost, and the eval measures it.
- The model can prune results it later needs. The stub tells it to re-run
  the tool; the cost shows up as re-reads.
- One more core-owned tool and one more persisted session field; the protocol
  gains one event.
- Weaker models may prune badly (Freehand's own results point that way), so
  this stays opt-in per profile and never becomes a default for all model
  tiers without per-tier evidence.

## Evaluation

GRAFT-0198's hypothesis, on long tasks (more than 40 turns or more than 50%
of the window), with one frontier and one smaller model:

| Profile | Purpose |
|---|---|
| `default` | current default, the bar to beat |
| `lean-context` | harness-decided pruning (ADR 0008) |
| `model-prune` | `default` + this ADR |
| `minimal` | GRAFT-0199 floor: descriptive prompt, bash only, turn meter |
| `minimal-prune` | `minimal` + `prune_context`: closest to Freehand's design |

Recorded per task: pass rate, input tokens split into cached and uncached
(and cost with a configured price), output tokens, compactions,
`context_pruned` events, results pruned, reverts, `cache_miss` events with
reason `context_pruned`, and the re-read rate (the same tool run again on
the same path or command within ten turns after its result was pruned).

Accept for trial in `model-prune` if it matches `default`'s pass rate (within
2 points) at ≥ 20% fewer input tokens, or lower cost, with fewer compactions.
Reject if the pass rate drops more than 2 points, the re-read rate after a
prune exceeds 25%, or any request is rejected after a prune that validation
did not catch.

## Evidence needed before implementation

1. **GRAFT-0199 results**: `default`, `baseline` and `minimal` on the recorded
   eval set with a frontier and a smaller model. If `minimal` loses clearly
   on the frontier model too, Freehand's "leave it to the model" premise does
   not reproduce on Oxgraft's tasks and this ADR should stay proposed.
2. **A token audit of existing logs**: on long tasks under `default` and
   `lean-context`, the share of request tokens that are tool results older
   than the last two tool batches. Below about 30%, the saving cannot reach the
   20% target and implementation is not worth its cost.
3. **A cache-cost estimate** from the same logs: how often a prune would
   invalidate a large cached prefix, using the `cache_miss` data
   (GRAFT-0188).
4. **Review and acceptance of this ADR** by a maintainer; then a SPEC-0003
   change with numbered acceptance criteria (validation, protection list,
   revert, compaction, cache detail, event) before any code.

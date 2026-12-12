---
id: GRAFT-0198
title: Let the model prune its own context, applied as a whole-history replacement
kind: adopt
status: proposed
seam: context
donor: freehand
donor_version: "v0.1.4"
license: MIT
origin: clean-room
strategy: ""
opened: 2026-12-09
decided: ""
---

## Observation

Freehand gives the model control over what stays in its context
([agent.py at v0.1.4](https://github.com/microsoft/FreeHand/blob/v0.1.4/src/freehand/runtime/agent.py),
[prompt.md](https://github.com/microsoft/FreeHand/blob/v0.1.4/src/freehand/prompt.md)):

- The history is written to `transcript.json` after every turn; the prompt
  tells the model it may edit it "to remove, shorten or reorganize anything".
- Before the next call, an edited file replaces the in-memory history; items
  of the current turn are kept after the edited ones. A file that doesn't
  parse is ignored with a note.
- If the API rejects the request after an edit (400, or content-schema / unpaired
  tool-call errors), the history is **reverted to the last version the API
  accepted** and the error is shown.
- Every removed item goes to a content-addressed call trace kept **outside
  every directory the model reads**, so nothing is lost for audit, but the
  model can't look it back up
  ([calltrace.py](https://github.com/microsoft/FreeHand/blob/v0.1.4/src/freehand/runtime/calltrace.py)).
- Automatic compaction is off by default.

The paper ([arXiv:2612.02442](https://arxiv.org/abs/2612.02442)) credits
model-managed context, together with the other "leave it to the model"
choices, for higher scores at lower cost on frontier models, and reports the
opposite on weaker models (authors' claims, not verified).

## Why it matters

Oxgraft's context management is all harness-decided: compaction at a
threshold (GRAFT-0023/0168), pruning of old tool output by age and size
(GRAFT-0111/0155), offload of oversized results (GRAFT-0152). None knows which
outputs the model still needs: a 30 KB test log read once is kept while a
small but crucial file read is stubbed. The model knows. A tool that lets it
say "drop results 4, 7 and 9; replace 12 with this note" could keep context
small without the information loss of a summary.

As built, Freehand's mechanism breaks two Oxgraft rules: history is
append-only (edits in place are forbidden; provider blocks such as signed
thinking must round-trip unchanged), and the model must not be able to
remove the system prompt, user messages or safety-relevant results. So the
graft is the idea, not the file.

## Hypothesis

On long eval tasks (more than 40 turns or more than 50% of the window), with a
frontier model, profile `lean-context` plus this tool reaches the same pass rate
as `default` at ≥ 20% fewer input tokens and with fewer automatic compactions.
Reject if pass rate drops by more than 2 points, if the model prunes results it
then re-reads (re-read rate after a prune > 25%), or if any request is
rejected after a prune that the validation did not catch.

## Implementation

Needs an ADR first (it extends what the context seam may do, like ADR 0008 and
0012): proposed as [ADR 0017](../../docs/adr/0017-model-directed-context-pruning.md).
The ADR refines the sketch below: the prune is applied in the request view
(ADR 0008's mechanism, a persisted set of model-pruned results with notes)
rather than as a new stored history, so the history and event log never
change and a revert restores the previous set; the policy comes from a new
defaulted `ContextStrategy::model_pruning` method and core owns the tool. It
also lists the evidence needed before implementation (GRAFT-0199 results, a
token audit of old tool output, a cache-cost estimate). Original sketch,
opt-in, never default without evidence:

- A `prune_context` tool: arguments are ids of earlier **tool results** (shown
  as short handles in each result header) to drop or to replace with a
  model-written note of at most N characters. No other item kinds may be
  touched: system prompt, user messages, assistant text and provider blocks
  (thinking, signatures) stay verbatim.
- Applied like compaction: the next request is built from a **new history**
  (old one archived whole, `context_compacted`-style event with what was
  removed), never by editing messages in place. Tool call/result pairing is
  preserved by replacing a result's content with the note, not deleting it.
- Validate before sending; on an API rejection, revert to the last accepted
  history and tell the model (Freehand's rule).
- The removed content goes to the session archive, reachable by `recall`
  (GRAFT-0169) only if that tool is enabled; the event log keeps everything.
- Results protected from pruning: denials, verify failures, the latest tool
  batch (GRAFT-0155 rule).

Value: potentially high (context cost on long tasks), unproven. Effort: high
(ADR, history rebuild, protocol event, tests).

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

## Decision

Pending.

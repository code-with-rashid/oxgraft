---
id: GRAFT-0159
title: Compact without a model call, and fall back to that when the summary fails
kind: adopt
status: trial
seam: context
donor: forgecode
donor_version: "v2.14.0"
license: Apache-2.0
origin: clean-room
strategy: trace_compaction
opened: 2026-12-08
decided: ""
---

## Observation

Forge Code compacts with **no model call**. When its token, message or turn
thresholds trip, the oldest span of the conversation (an eviction window of
20% of the tokens, minus a retention window of the last 6 messages, never
splitting a tool call from its result) is replaced by a template-rendered
trace: the assistant's text, `Read:`/`Update:`/`Delete:` paths, the commands
executed and todo changes, keeping only the last operation per file
([`forge_app/src/compact.rs`](https://github.com/tailcallhq/forgecode/blob/v2.14.0/crates/forge_app/src/compact.rs),
[`forge_domain/src/compact/strategy.rs`](https://github.com/tailcallhq/forgecode/blob/v2.14.0/crates/forge_domain/src/compact/strategy.rs);
behaviour as recorded in `learning/harnesses/forgecode.md`, row "context").
Known limitation: facts seen only in tool outputs are lost.

Oxgraft always asked the model for a handover summary. When that failed (the
call errored, or the reply was cut off, empty or a tool call; iteration 214)
nothing was compacted, and two failures in a row stopped the run.

## Why it matters

A model summary costs a call over the whole history at the most expensive
moment, can hallucinate, and can fail. A trace is free, instant and cannot
invent anything; as a fallback it turns a failed compaction into a lossy but
working one.

## Hypothesis

- `trace-compaction` vs `default` on long tasks (≥ 30 turns): fewer tokens per
  task (no summary calls) at no worse pass rate; watch re-reads of files whose
  content was only in traced tool output.
- `summary-fallback` vs `default`: fewer runs stopped by "compaction failed
  twice in a row", same pass rate otherwise.

## Implementation

ADR 0012 extends the context seam: `ContextStrategy::compact_without_model`
returns a `ModelFreeCompaction { summary, keep_from }` and
`prefers_model_free_compaction` says whether core uses it instead of the model
summary or only when the summary fails. Both default to today's behaviour.

- `crates/oxgraft-strategies/src/context/trace.rs`: `trace_compaction`
  (traces the oldest ~20% of estimated tokens; prefers it) and
  `summary_with_trace_fallback` (model summary first; on failure traces all but
  the last 6 messages). The cut always lands on an assistant message, so tool
  calls and results stay together. The trace lists user and assistant text,
  commands (`bash`), todo changes, other tool calls (input cut to 160 chars),
  failed calls marked, and the last successful `read` (Read) or `write`/`edit`
  (Update) per file. Oxgraft has no delete tool, so there is no `Delete:` line.
  User text is kept so a chat follow-up or an earlier compaction's summary
  survives a second compaction.
- `crates/oxgraft-core/src/agent.rs`: `compact` tries the preferred method,
  then the other; validates `keep_from`; the new history is a user message
  (task + trace) followed by the kept messages unchanged. Elided-output ids
  still in the kept messages stay elided.
- Not grafted: Forge's carry-over of the last reasoning block onto the first
  kept assistant message. That edits a message in place; here each kept
  assistant message keeps its own thinking blocks unchanged.
- Profiles `trace-compaction` and `summary-fallback` (default otherwise).
- Known risks: tracing only ~20% may leave a context-overflow retry
  (GRAFT-0131) still too large, which fails the run on the second overflow;
  and a large retained tail can make `trace_compaction` compact on
  consecutive turns, which the GRAFT-0119 thrash breaker stops.
- SPEC-0006 AC18, AC19. Tests: `traces_the_oldest_fifth_and_keeps_tool_pairs_together`,
  `renders_commands_todos_and_the_last_operation_per_file`,
  `short_histories_have_nothing_to_trace`,
  `the_fallback_traces_all_but_the_last_messages`,
  `trace_compaction_needs_no_model_call_and_keeps_recent_messages_unchanged`,
  `trace_compaction_in_a_run_spends_no_model_turn`,
  `a_failed_summary_falls_back_to_a_trace`,
  `trace_compaction_profile_compacts_without_a_model_call` (e2e).

Clean room: implemented from the documented behaviour; no Forge source was
read or copied, although the donor's Apache-2.0 license would allow adapting it.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| trace-compaction | | | | | |
| summary-fallback | | | | | |

Pending: needs long real-model runs (`.agents/skills/run-evals`) where
compaction triggers.

## Decision

Pending.

Review fix (iteration 573, review-core3 #5): each manual compaction took the
whole previous first message (task plus trace) as the task, and the trace
copied that message again as `User: …`, so the task doubled every round
(2, 4, 8, 16 copies). The task is now cut at the compaction marker, and the
trace renders a previous compaction's message as its carried work only
(SPEC-0006 AC292). Tests: `repeated_trace_compaction_keeps_one_copy_of_the_task`,
`a_previous_compaction_is_carried_once`.

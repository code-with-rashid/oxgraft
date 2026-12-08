---
id: GRAFT-0119
title: Compaction that keeps the cache, rejects cut-off summaries and stops thrashing
kind: avoid
status: trial
seam: context
donor: claude-code
donor_version: "v2.1.339"
license: proprietary
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

Three harnesses fixed failure modes of summary compaction in the last review
window, and Oxgraft (GRAFT-0023) had all three:

- **Thrashing.** Claude Code 2.1.335 reports "Autocompact is thrashing" and names
  oversized instruction files; 2.1.336 says when it gives up
  ([CHANGELOG at v2.1.339](https://github.com/anthropics/claude-code/blob/v2.1.339/CHANGELOG.md),
  reference only). Oxgraft compacted whenever usage passed 80%, every turn,
  even when the previous compaction failed or didn't help.
- **Cut-off summaries.** OpenHands' condenser accepted an empty summary or one
  stopped by `finish_reason="length"` (open defect #6957,
  [S06 feature map at SDK v1.66.0](https://github.com/OpenHands/software-agent-sdk/blob/v1.66.0/.agents/skills/verify-sdk/references/feature-map/S06-context-condensers.md)).
  Oxgraft rejected empty summaries but not truncated ones, losing the "next
  steps" section at the end.
- **Cache-breaking summary requests.** DeepSeek Harness replays the run's own
  system prompt and tools in the summary call so the provider's KV cache is
  reused ([summarizer.ts at dsh-v0.2.3-alpha.4](https://github.com/deepseek-ai/deepseek-harness/blob/dsh-v0.2.3-alpha.4/packages/compaction/compaction-basic/src/summarizer.ts),
  [c845a21](https://github.com/deepseek-ai/deepseek-harness/commit/c845a212502324eacd690f354f3b96d4bab44189)).
  Oxgraft sent no tools, which changes the prefix (no cache hit on the largest
  request of the session) and sends `tool_use` blocks without tool definitions.

## Why it matters

Each failure wastes the most expensive call of a long session, and thrashing
repeats it every turn with no explanation to the user.

## Hypothesis

- With a context that stays full, at most 2 compaction calls, then a stop that
  names the system prompt size (verified by test).
- On Anthropic, compaction requests report `cache_read_input_tokens` ≥ 80% of
  the prefix (needs a real-model run).

## Implementation

`Agent::compact` (oxgraft-core) sends the run's system prompt and tool specs,
treats `max_tokens`-stopped or text-less replies as failures, retries once with
older tool output stubbed when the summary request itself overflows (after Qwen
Code), and returns whether it replaced the history. The loop stops with
`context_diagnosis` after two failed compactions in a row or three
back-to-back ones. Tests: `truncated_summaries_are_rejected_and_thrashing_stops`.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

Behavioural fix; the cache claim needs a real-model run.

## Decision

Pending.

## Review fix (2026-12-08, iteration 214)

A compaction reply that called a tool (stop reason `tool_use` or a tool-use block), with summary-like
text beside the call, was accepted as the handover summary. It is now a failed compaction: the history
is kept and the failure counts toward the thrash breaker. Test:
`compaction_replies_with_tool_calls_are_not_summaries`.

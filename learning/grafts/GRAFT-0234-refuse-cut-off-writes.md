---
id: GRAFT-0234
title: Refuse a cut-off file write whatever the stop reason says
kind: adopt
status: proposed
seam: tools
donor: freebuff
donor_version: "main@bb2f3ad"
license: Apache-2.0
origin: clean-room
strategy: ""
opened: 2026-12-22
decided: ""
---

## Observation

Freebuff guards file edits that were cut off mid-generation in two shapes
([truncated-write-guard.ts](https://github.com/CodebuffAI/freebuff/blob/bb2f3ad24c680cda7ba95251fdc900f64cb3a0db/packages/agent-runtime/src/util/truncated-write-guard.ts),
[docs](https://github.com/CodebuffAI/freebuff/blob/bb2f3ad24c680cda7ba95251fdc900f64cb3a0db/docs/agents-and-tools.md#cut-off-file-edits-are-refused-never-repaired)):

1. **Arguments that never closed.** OpenAI-compatible streams flush an
   unfinished tool call at end of stream, and OpenRouter reports a length cut
   as `finish_reason: "tool_calls"` (the real reason is only in
   `native_finish_reason: "max_output_tokens"`). So the stop reason cannot be
   trusted. A bracket/string scanner (`isTruncatedJsonPrefix`) tells an
   unclosed JSON prefix from malformed JSON; a file-mutating call with one gets
   "nothing was written" plus the path, the partial content is not echoed, and
   no JSON repair is ever applied to mutating tools ("completing a cut-off
   `content` string is exactly how a file gets truncated on disk"). Before this,
   the generic "malformed arguments, re-issue" answer sent the model back into
   the same oversized write.
2. **A cut-off copy of an existing file.** A whole-file write under 60% of an
   existing file of 30+ lines that leaves brackets open where the current file
   balances them is refused.

Oxgraft today (read 2026-12-22): GRAFT-0011 errors the tool calls of a reply
only when `completion.stop == StopReason::MaxTokens`
(`crates/oxgraft-core/src/agent.rs`). The OpenAI-compatible provider maps only
`finish_reason: "length"` to `MaxTokens` and keeps unparseable arguments as a
string (`crates/oxgraft-providers/src/openai.rs`, "Malformed JSON stays a
string"); `malformed_calls` then answers "the input for `write` is not a valid
JSON object" and re-asks, the generic answer freebuff measured as harmful.
`write` has no check against shrinking a file to an unbalanced prefix.

Policy `adapt`; this record is written clean-room (behaviour only, no code copied).

## Why it matters

A gateway that hides the length cut (OpenRouter is one of Oxgraft's presets)
bypasses GRAFT-0011 entirely: the cut call is re-asked as "malformed" and the
model tends to resend the same oversized write. Shape 2 catches a model that
rewrote a file from a partial view (paged `read`, compacted history), which no
stop reason reveals.

## Hypothesis

- Unit: a cut prefix (`{"path":"a.rs","content":"fn main() {`) of a write,
  edit or apply_patch call is answered with "nothing was written to a.rs; the
  call was cut off, write it in smaller steps (edit, or several files)",
  whatever the stop reason; malformed but closed JSON keeps today's message.
- Unit: `write` refuses replacing a balanced 30+ line file with a < 60% copy
  that leaves brackets open; a deliberate shrink with balanced brackets passes.
- Mock e2e: an OpenRouter-shaped stream (`finish_reason: "tool_calls"`, cut
  arguments) writes nothing, and the next reply that splits the write succeeds.
- Real model, small `max_tokens` on a task that writes a large file: zero
  truncated files on disk, fewer repeat oversized writes than today.

Reject if the shrink check refuses any legitimate write in the eval suite.

## Implementation

Not started. Shape 1 belongs where `malformed_calls` builds its message
(core, tool-agnostic: a scanner on the raw argument string for tools that
declare they mutate files), or in a provider-neutral helper the core calls.
Shape 2 is a check inside the `write` tool. Also read `native_finish_reason`
in the OpenAI-compatible provider so `MaxTokens` is reported when a gateway
sends it.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

## Decision

Pending.

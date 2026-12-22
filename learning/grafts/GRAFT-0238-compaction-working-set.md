---
id: GRAFT-0238
title: Give the model its fresh file reads back after a compaction
kind: adopt
status: proposed
seam: context
donor: freebuff
donor_version: "main@bb2f3ad"
license: Apache-2.0
origin: clean-room
strategy: ""
opened: 2026-12-22
decided: ""
---

## Observation

Freebuff's mechanical compaction keeps a one-line record of each tool call but
no tool output, so a read file becomes "inspected files: a.ts" and the model
reads it again. The source records the cost: after a mechanical pass the same
run compacted again within ten minutes twice as often as after a model
handoff, almost all on budgets under 150k tokens (prod, 2026-10-05). The fix
([compaction-working-set.ts](https://github.com/CodebuffAI/freebuff/blob/bb2f3ad24c680cda7ba95251fdc900f64cb3a0db/packages/agent-runtime/src/compaction-working-set.ts),
tests in `packages/agent-runtime/src/__tests__/compaction-working-set.test.ts`):

- the newest read of each file is re-provided as **one tagged `read_files`
  exchange after the live prompt**, the shape the model already trusts;
- never for a file edited after that read, nor for any read before a
  subagent spawn (its edits are not in this history);
- budget: 40% of the room left after the live request and fresh results,
  capped at 40k tokens; newest first;
- every other file read gets a **stub**: size when read plus an outline of up
  to 20 top-level declarations with line numbers (regexes for TS/JS, Python,
  Go, Rust, Markdown), stubs capped at 3k tokens, so the model can read one
  section instead of the whole file;
- the tag lets the next compaction read the exchange back as reads, so a path
  keeps one entry however many times the history is compacted.

Policy `adapt`; written clean-room (behaviour only).

## Why it matters

Oxgraft's compactions (model summary, GRAFT-0023; trace, GRAFT-0159) drop file
contents. GRAFT-0209 (trial) carries the file *names*; GRAFT-0222 (proposed)
keeps the newest turns verbatim. Neither returns the contents of files read
earlier in the task, so the first turns after a compaction are spent
re-reading, which on small windows refills the context and triggers the next
compaction (the thrash GRAFT-0119 breaks after the fact).

## Hypothesis

On `long-context-owners` and `rename-across-files` with a small
`context_window`, forced to compact 2+ times (mock and one real model):

- at least 30% fewer `read` calls in the 3 turns after each compaction
  versus `compaction_file_lists` alone;
- fewer compactions per task at equal pass rate;
- no stale content: a file changed after its read (by `write`/`edit`, a
  subagent, or a `bash` command that the checkpoint shows touched it) is never
  re-provided; test this explicitly.

Reject if pass rate drops or total tokens rise more than 10%.

## Implementation

Not started. An opt-in config key (like `compaction_file_lists`) used by the
compaction step that already builds the replacement history (`compact` in
`crates/oxgraft-core/src/agent.rs`), so history stays append-only: the whole
history is replaced by summary + working set. Unlike the donor, consider
re-reading from disk at compaction time when the file's mtime/hash differs
from the read, rather than skipping it; `bash` can change files without an
edit call. The declaration outline can reuse the `map` tool's symbol
extraction (GRAFT-0053, 0189).

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

## Decision

Pending.

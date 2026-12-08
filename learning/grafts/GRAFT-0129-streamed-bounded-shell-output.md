---
id: GRAFT-0129
title: Stream shell output into a bounded buffer
kind: adopt
status: trial
seam: tools
donor: kilocode
donor_version: v7.8.44
license: MIT
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

Kilo Code streams a shell command's output as it arrives, so the output that
has already arrived is kept when a background child keeps the pipe open
([commit b2947d7](https://github.com/Kilo-Org/kilocode/commit/b2947d7e56c50e599688d48dad27687254280d18),
[`shell.ts` at v7.8.44](https://github.com/Kilo-Org/kilocode/blob/v7.8.44/packages/opencode/src/tool/shell.ts)).

goose (Apache-2.0, v1.62.0) bounds shell output memory while the command runs:
a head of up to half the budget, then a tail that evicts its oldest bytes, with
a count of the bytes dropped in between
([`shell.rs` L164–176](https://github.com/aaif-goose/goose/blob/v1.62.0/crates/goose/src/agents/platform_extensions/developer/shell.rs#L164-L176),
[commit c56d53e](https://github.com/aaif-goose/goose/commit/c56d53e53e3ad917f10c23493b83168c5c13113e)).
Both were learned from behaviour and these descriptions; Oxgraft's code is its own.

## Why it matters

Oxgraft read each pipe with `read_to_end` on a thread and waited 2 s for it
after the shell exited. `echo visible-output; sleep 8 &` keeps stdout open, so
the wait gave up and **all** output was lost: the model saw only
`exit code: 0`. `read_to_end` also buffered without limit for up to the 600 s
timeout, so `yes` could use gigabytes.

## Hypothesis

No lost output when a command backgrounds a child, and at most 8 MiB per
stream in memory however much a command prints, with the full output still
available on disk.

## Implementation

`crates/oxgraft-tools/src/bash.rs`: reader threads push chunks into a shared
`Capture` per stream (head up to 4 MiB, then a 4 MiB tail, and a dropped-byte
count shown as `[… N bytes dropped]`). Once a stream outgrows the budget, all
of it, including what is still in memory, is streamed to
`.oxgraft/outputs/bash-<stamp>-<stream>.log` (GRAFT-0060's directory, with
its symlink checks and 20-file retention) and the result names that file.
After the shell exits, the pipes get a 2 s grace period and then whatever has
arrived is returned. Not a strategy: the bash tool's own behaviour.

## Evaluation

Unit tests in oxgraft-tools: `output_survives_a_child_holding_the_pipe`
(failed before: the output was empty), `capture_keeps_head_and_tail_within_budget`
and `huge_output_is_bounded_in_memory` (`yes | head -c 50000000`: 41,611,392
bytes dropped from memory, the full 50,000,000 bytes on disk). A comparative
evaluation against the `baseline` profile is pending (ROADMAP M4).

Review fix (2026-12-08, iteration 208): the file copy was uncapped (`yes`
wrote 4.88 GB in 3 s). It now stops at 256 MiB per stream; the stream is still
drained and counted, and the tool output says the saved copy is truncated at N
bytes with M later bytes dropped (`spill_file_is_capped`). A command moved to
the background at its timeout (GRAFT-0141) keeps writing that copy, under the
same cap; commands started with `background: true` never write to disk (their
in-memory buffer was already capped at ~1.25 MB).

## Decision

Pending maintainer review.

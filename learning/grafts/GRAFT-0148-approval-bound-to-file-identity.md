---
id: GRAFT-0148
title: Bind write approvals to the file the user was shown
kind: adopt
status: trial
seam: approval
donor: kilocode
donor_version: "v7.8.44"
license: MIT
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

Kilo Code re-checks a file's identity after a write is approved and creates
absent files exclusively
([e05e37f](https://github.com/Kilo-Org/kilocode/commit/e05e37f4081e0c1cd289ff8aa9ffdfb1e0a2dace)).
Oxgraft's stale-file guard (GRAFT-0028) ran before the approval prompt only,
so a file replaced, created or symlinked while the user read the prompt was
still overwritten with what they approved for the old file.

## Why it matters

An approval prompt can stay open for minutes. A build, a formatter, another
editor, or a hostile process can change the target meanwhile; the user then
approves one thing and gets another.

## Hypothesis

Comparing the target's resolved path, symlink-ness, size, mtime and (up to
8 MiB) bytes before and after the prompt refuses every such change without
affecting normal runs (verified by tests both ways).

## Implementation

`oxgraft-core/src/agent.rs`: `FileIdentity` captured just before
`Approver::approve` for `edit`/`write`, compared after a yes/always; on a
mismatch the call fails with "changed on disk while the approval prompt was
open". SPEC-0006 AC12; tests
`files_changed_during_the_approval_prompt_are_not_written`,
`unchanged_files_are_written_after_approval`.

Not covered: a change between the check and the write itself (a much
smaller window), and bash commands.

## Evaluation

A guard, not a behaviour change: the tests are the evidence.

## Decision

Pending.

---
id: GRAFT-0210
title: Recover from a stale lock in the checkpoint repository instead of losing checkpoints
kind: avoid
status: proposed
seam: session
donor: freehand
donor_version: "v0.1.5"
license: MIT
origin: clean-room
strategy: ""
opened: 2026-12-09
decided: ""
---

## Observation

Freehand v0.1.5 changelog, *Fixed*: "A leftover `index.lock` in a session's
snapshot store no longer turns `/undo` off for the rest of the session
(#439). The lock is cleared, and undo comes back when a later checkpoint
succeeds after a one-off failure."
([CHANGELOG.md, 0.1.5](https://github.com/microsoft/FreeHand/blob/v0.1.5/CHANGELOG.md)).
Two separate fixes: a stale lock is cleared, and one failed checkpoint no
longer disables undo for good.

Oxgraft at this commit (verified by reading, not reproduced):

- Checkpoints live in a private git repository per workspace
  (`Checkpoints::location`, `crates/oxgraft-core/src/checkpoint.rs`).
  Nothing in `checkpoint.rs` looks at `index.lock` (or other `*.lock` files
  under the git dir).
- `run_git` bounds every checkpoint git command (`LIST_TIMEOUT` 15 s,
  `TIMEOUT` 600 s); on a timeout `crate::git::output_with_input` calls
  `child.kill()` (`crates/oxgraft-core/src/git.rs`), which on Unix is
  SIGKILL: git gets no chance to remove the `index.lock` it holds during
  `git add`. A killed or crashed `oxgraft` (SIGKILL, OOM, power loss) has
  the same effect.
- `Agent::checkpoint` (`crates/oxgraft-core/src/agent.rs`) sets
  `state.checkpoints = None` on the first failed snapshot: "checkpoints off
  for this run". The next run opens the same repository, the `start`
  snapshot fails on the same lock, and checkpoints are off again, for every
  later run in that workspace, until someone deletes the lock by hand.

## Why it matters

Checkpoints are what makes `oxgraft restore` and the agent-only restore
(GRAFT-0208) safe to recommend. A single timed-out snapshot (the timeouts
exist precisely for slow or hostile workspaces, SPEC-0004 AC57) silently
turns them into a permanent "checkpoints off" warning that users learn to
ignore, and the one session where they need undo has none.

## Hypothesis

With a lock file older than a threshold (or whose owning process is gone)
planted in the checkpoint git dir, and with one snapshot made to fail once:

- the next snapshot succeeds and `oxgraft restore` works, in the same run
  and in the next one;
- a lock held by a live concurrent `oxgraft` in the same workspace is never
  removed (two chat sessions in one folder share the repository);
- a one-off failure is reported once, and checkpoints resume at the next
  turn that snapshots successfully; repeated failures (say 3 in a row) still
  switch them off for the run, as today.

Reject if clearing a lock can ever corrupt the checkpoint repository under
two concurrent sessions in a stress test, or if the recovery adds
measurable time to a normal snapshot.

## Implementation

Not implemented. Sketch: before a snapshot, if `<git dir>/index.lock` (and
the per-nested-repo index locks) exist, remove them only when Oxgraft can
show no live owner: hold an Oxgraft-level advisory lock on the checkpoint
repository for the length of each snapshot/restore (like the session lock,
GRAFT-0126), so a lock file present while that advisory lock is free is
stale by construction. After a timeout kill, remove the lock immediately.
Replace "off on first failure" with "off after N consecutive failures".
Checkpoint module and agent loop only; no seam change, so `strategy` stays
empty. Needs a SPEC-0004 criterion.

Clean-room: from Freehand's changelog only (policy `adapt` would allow its
source, but none was read).

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

A unit test that plants a stale `index.lock` and an e2e test (`mock:`
provider) that forces one snapshot timeout, then checks `oxgraft restore`.

## Decision

Pending maintainer review.

---
id: GRAFT-0210
title: Recover from a stale lock in the checkpoint repository instead of losing checkpoints
kind: avoid
status: trial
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

Trial (iterations 631-632), in `oxgraft-core` only (checkpoint module and
agent loop; no seam change, so `strategy` stays empty and there is no
profile: it is a fix to the core checkpoint code, on for everyone).

**Reproduced first.** With a repository made by `Checkpoints::open_at`, a
planted `index.lock` made `snapshot` fail (`Unable to create
'.../index.lock': File exists`), and a new handle on the same repository
(the next run) failed the same way in `snapshot` and in `restore`. A
`git add` killed at a (test-shortened) timeout while blocked on a FIFO
`.gitignore` left `index.lock` behind. Both confirmed the observation.

What changed:

- `crates/oxgraft-core/src/checkpoint.rs`: `Checkpoints::locked` holds an
  exclusive lock on `oxgraft-repo.flock` (Unix: non-blocking `flock` via
  `rustix`, already a dependency of the crate; Windows: the file opened with
  no sharing; std's `File::try_lock` needs Rust 1.89, above the 1.88 MSRV) in the checkpoint git dir around
  every `snapshot`, `restore`, `restore_agent_changes` and the first-time
  `init`. While it is held, `*.lock` files at the top of the git dir and
  below `refs/` are stale by construction and are removed, before the work
  and again when it fails (right after a timed-out git was killed and
  reaped). Regular files only; symlinks are not followed. A lock held by
  another Oxgraft process is waited for up to 60 s, then the snapshot fails
  with "another oxgraft has been taking or restoring a checkpoint of this
  workspace"; its git's lock files are never touched. Where file locks are
  unavailable (the lock can't be taken), the work runs as before and no
  git lock file is removed (fail closed). On Windows a lock file a live git
  holds open can't be deleted anyway.
- `crates/oxgraft-core/src/agent.rs`: `Agent::checkpoint` reports each
  failure ("checkpoint `turn 1` failed (1 of 3 in a row ...)"), retries at
  the next checkpoint, and switches checkpoints off for the run only after
  3 failures in a row. The first success after a failure is reported
  ("checkpoints working again") and recorded with no `touched` list, so an
  agent-only restore treats its paths as conflicts (the interval may hold
  user edits made while the model was thinking; AC60, fail closed). A
  failed `start` checkpoint no longer leaves `run_start` on the previous
  run's last checkpoint; the run's first successful checkpoint is used.
- SPEC-0004 AC72, AC73 (AC57 amended).

Known limits: an older Oxgraft running concurrently in the same workspace,
or a git run by hand in the checkpoint repository, does not take the lock,
so its live `index.lock` could be removed. Three failures in a row can
now cost up to three timeouts (15 s each for listings, 10 min otherwise)
before checkpoints switch off, where one did before.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

Evidence (tests, no eval run; task metrics are not expected to move):

- `stale_git_locks_are_cleared_and_checkpoints_recover` (unit, AC72):
  `index.lock`, `HEAD.lock` and `refs/**.lock` planted; snapshot, a new
  handle's `restore` and `restore_agent_changes` all succeed.
- `a_git_lock_held_by_another_oxgraft_is_never_cleared` (unit, AC72):
  with the repository lock held elsewhere, the snapshot fails after the
  wait and `index.lock` is kept; once released, the waiting snapshot works.
- `a_git_killed_at_its_timeout_leaves_no_lock` (unit, Unix, AC72).
- `a_stale_checkpoint_lock_does_not_turn_checkpoints_off` (e2e, AC72):
  a lock planted between runs; the next run has no checkpoint warning and
  `oxgraft restore 0` works with another lock planted.
- `checkpoints_survive_a_one_off_failure` (e2e, Unix, AC73): a FIFO
  `.gitattributes` fails `turn 1` and `pre-turn 2`, `turn 2` works again;
  three failures in a row still switch checkpoints off.

Not done: a multi-process stress test of two sessions snapshotting the
same workspace, and a timing comparison of a normal snapshot (the added
work is one `open` + `flock` and two `read_dir` calls).

## Decision

Pending maintainer review.

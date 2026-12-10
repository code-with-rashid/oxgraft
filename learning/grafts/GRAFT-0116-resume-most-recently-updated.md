---
id: GRAFT-0116
title: "`last` means the most recently updated session, not the newest-started"
kind: avoid
status: trial
seam: session
donor: gemini-cli
donor_version: "v0.72.1"
license: Apache-2.0
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

Gemini CLI v0.72.1 changed `--resume latest` to pick the session updated most
recently rather than the one started most recently
([commit eecccfc](https://github.com/google-gemini/gemini-cli/commit/eecccfcd5aff25de5e78135ca20f7abe3f566955)).
Oxgraft sorted sessions by id, which starts with the start time, so after
resuming an older session, `--resume last`, chat `/resume`, `export`, `undo`
and `diff` went back to a session the user had left, and `prune` could delete
the session they had just been working in. Learned from the commit's
description only; no code was copied.

## Why it matters

"Continue where I left off" silently continued somewhere else, and pruning
could drop active work.

## Hypothesis

`last` always names the session the user touched last; no behaviour change
for users who never resume older sessions.

## Implementation

`Session` gets `updated` (Unix milliseconds, `#[serde(default)]`), stamped on
every `save`. `Session::list` and `Session::prune` share `by_recency`: sorted by
`updated`, falling back to the file's mtime for sessions saved before the
field existed, ties by id. SPEC-0004 AC3/AC16 and `docs/concepts/sessions-and-undo.md`
describe the new order. The `sessions` listing uses the same order.

## Evaluation

Unit test `most_recently_saved_session_comes_first` (oxgraft-core session.rs).

## Decision

Pending maintainer review.

Review fix (iteration 569, review-core3 #1): `last` trusted the file's own
`updated` stamp, so a planted session with `updated: u64::MAX` stayed `last`
for good. The stamp is now clamped to the file's mtime (2 s of slack for
coarse clocks) and to now (SPEC-0004 AC49). Tests:
`most_recently_saved_session_comes_first`, `planted_sessions_cannot_widen_a_resume`.

Review fix (iteration 570, review-core3 #2): `oxgraft undo` (default `last`)
wrote backups to, and deleted, whatever paths a planted session named,
outside the workspace. Undo now checks every record first and refuses the
whole undo unless the session belongs to this workspace, every path resolves
inside it (no `..` or symlink escapes) and every backup is a plain `<n>.bak`
in the session's own backup directory (SPEC-0004 AC50). Tests:
`undo_refuses_paths_outside_the_workspace`,
`planted_session_undo_cannot_leave_the_workspace`.

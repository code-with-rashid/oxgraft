---
id: GRAFT-0126
title: Refuse to drive one session from two processes
kind: avoid
status: trial
seam: session
donor: kilocode
donor_version: "v7.8.44"
license: MIT
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

Kilo Code v7.8.44 added a lock so a session can't be resumed by two processes
at once
([commit 626e551](https://github.com/Kilo-Org/kilocode/commit/626e5514e060d54cfc263b9e8b91f518de37a50e)).
Oxgraft had no such guard: two terminals running `oxgraft run --resume last`
(or a chat and a headless run) each loaded the history, appended their own
turns and saved over each other, so one side's turns, file-change records and
checkpoints silently disappeared. `prune` could also delete a session a running
process was still using.

## Why it matters

Lost history means lost undo records: `oxgraft undo` can no longer restore
files the vanished turns changed.

## Hypothesis

No lost turns from concurrent resumes; the second process gets a clear error
naming the holder and the `--fork` alternative.

## Implementation

New `oxgraft_core::lock`: `acquire` creates `<sessions dir>/<id>.lock` with
`create_new` holding `<pid> <host>`; the returned `SessionLock` removes it on
drop (only if it still names this process). An existing lock is reclaimed when
its pid is dead on this host (Linux `/proc/<pid>/stat`, zombies count as dead; `kill -0` on other Unix,
`tasklist` on Windows; unsure means not running, so a stale lock never blocks
for good); a live pid or another host's lock is refused with "session <id> is
in use by pid N; use --fork <id> …". A lock that is still empty (being written)
is reclaimed only after 10 s. `Session::lock` (none for `--ephemeral`) is taken
in `run` and `chat`, swapped on chat `/resume` (refused there with the same
message) and `/clear`. `prune` skips sessions whose lock is held. SPEC-0004 AC3
and `docs/concepts/sessions-and-undo.md` document it. Written from the commit
description; no code adapted.

## Evaluation

Unit test `a_session_is_locked_once_and_stale_locks_are_reclaimed` (oxgraft-core
lock.rs) and e2e `resume_continues_a_session` (second resume refused while a
live pid holds the lock; `--fork` still works).

## Decision

Pending maintainer review.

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

Review fix (2026-12-08, iteration 211): two processes that both saw a stale
lock could each remove it and create their own, the second removing the
first's fresh lock, so both held the session. Now the lock is created whole
and without clobbering (a unique temp file hard-linked into place; `create_new`
plus write where hard links aren't supported) and holds `<pid> <host> <nonce>`;
only the process that creates `<id>.lock.takeover` (`create_new`) may remove a
stale lock, after judging it stale again while holding that marker, and it
never removes one that vanished meanwhile; after creating, the owner re-reads
the file and holds the lock only if it says exactly what it wrote (Drop uses the
same check). A marker older than 10 s (left by a crash) is removed and the
attempt refused with "try again". Test
`racing_takeovers_of_a_stale_lock_have_one_winner` (4 threads x 100 rounds;
the old code had two winners within a few rounds).

## Decision

Pending maintainer review.

## Review fix (iteration 558)

`prune_in` checked each old session's lock and then deleted its files, so a
dead process's `<id>.lock` was left behind for good (confirmed by test), and a
process could open the session between the check and the delete. Prune now
takes the session's lock (reclaiming a stale one) for the delete and releases
it after, skipping a session whose lock it can't take (SPEC-0004 AC45). Test:
session `prune_removes_stale_locks_and_keeps_sessions_in_use`.

## Review fix (iteration 593): reused pids

A lock counted as held whenever its pid was alive, and our own pid always
was: after a crash the pid could go to an unrelated process and block the
session for as long as that ran, and a container restarted with the same
pids and hostname refused `--resume` with "in use by pid <self>" (and `prune`
skipped those sessions for good). A lock naming our own pid is now held only
if its nonce is one this process holds (a process-wide set, filled before
the lock is published so no other thread judges it stale). On Linux the lock
records the owner's start time (`/proc/<pid>/stat` field 22) and the boot
id; a lock from another boot, or whose pid now runs a process with another
start time, is stale. No clocks are compared, so a clock step can't make a
live lock look stale. Elsewhere (macOS, Windows) and for locks written
without these fields a live pid still holds the lock: fail closed, with the
file to delete named in the message (SPEC-0006 AC305; tests
`a_lock_with_our_pid_we_never_took_is_stale`,
`a_reused_pid_does_not_hold_the_lock`,
`the_store_lock_is_taken_over_only_from_a_dead_owner`).

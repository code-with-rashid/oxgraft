---
id: GRAFT-0115
title: Bound the git commands that collect repo state at session start
kind: avoid
status: trial
seam: context
donor: claude-code
donor_version: "v2.1.333"
license: proprietary
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

Claude Code 2.1.333 fixed start-up hanging on `git status` in very large or
slow (network-mounted) repositories
([changelog](https://github.com/anthropics/claude-code/blob/v2.1.339/CHANGELOG.md),
2.1.333 entry). Oxgraft's `prompt::git_summary` (GRAFT-0013) ran
`git rev-parse` and `git status --porcelain` with `Command::output()` and no
timeout, at every session start and in `doctor`.

## Why it matters

A hung git (huge monorepo, stale NFS mount, lock contention, a slow fsmonitor)
hangs the whole harness before the first model call, with no output.

## Hypothesis

Session start never waits more than about 5 s per git command; the model is
told the status was skipped instead of getting nothing.

## Implementation

New `oxgraft_core::git::output_with_timeout` (std only: piped output drained on
threads, a `try_wait` loop, kill and reap on timeout). `git_summary` uses it
with `CONTEXT_TIMEOUT` = 5 s; a timed-out `status` yields
"- Git status: skipped (timed out)" after the branch line (or alone, if
`rev-parse` timed out).

## Evaluation

Unit tests `slow_commands_are_killed_and_fast_ones_return_output` (git.rs) and
`slow_git_status_is_skipped_not_waited_for` (prompt.rs, a fake git that sleeps).

## Decision

Pending maintainer review.

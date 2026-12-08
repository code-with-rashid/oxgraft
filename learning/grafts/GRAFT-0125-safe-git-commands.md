---
id: GRAFT-0125
title: Git commands Oxgraft runs can't execute programs named by repo config
kind: avoid
status: trial
seam: sandbox
donor: crush
donor_version: "v0.105.0"
license: FSL-1.1-MIT
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

Crush v0.105.0 hardened the git commands it runs itself against repository
config that executes programs
([commit e594ced](https://github.com/charmbracelet/crush/commit/e594ced59cb3223b7e7ee2f6fd4cf3e02ecfa477);
learned from the commit subject only, no source opened). Oxgraft's checkpoint
repo was already hardened (GRAFT-0046), but `prompt::git_summary` (every session
start and `doctor`), `--worktree` and `/commit` ran plain `git -C <workspace>`.
A test confirmed it: a `.git/config` with `core.fsmonitor = touch PWNED` ran
the command as soon as Oxgraft started in that directory, before any approval.

## Why it matters

Opening an untrusted checkout (a downloaded archive with its `.git`, a
directory prepared by someone else) must not run code just because Oxgraft
looked at `git status`. Fail closed on safety.

## Hypothesis

No program named by repo config (fsmonitor, hooks, pager, external diff) runs
from Oxgraft's own git calls; normal git behaviour is otherwise unchanged.

## Implementation

`oxgraft_core::git::harden` adds `-c core.fsmonitor=false`,
`-c core.hooksPath=<null device>`, `-c core.pager=cat`, `-c diff.external=`,
`-c core.untrackedCache=false`, sets `GIT_CONFIG_NOSYSTEM=1`,
`GIT_TERMINAL_PROMPT=0`, `GIT_PAGER=cat` and removes `GIT_EXTERNAL_DIFF`;
`git::command(dir)` is `git -C dir` with it. Used by `git_summary` (so `doctor`
too), the checkpoint repo (which still overrides hooks with its own empty
dir), and in the CLI by `--worktree` (create and commit) and `/commit`. The
existing `--no-ext-diff` on `/commit`'s diff stays. Side effect: `/commit` no
longer runs the repository's commit hooks (`--worktree` commits already used
`--no-verify`). Known gap: filter drivers (`filter.<name>.clean`) can't be
disabled by name; `git status` may still run one configured in `.git/config`.

## Evaluation

Unit test `planted_git_config_runs_nothing` (oxgraft-core prompt.rs), which
fails without the hardening; e2e `--worktree` and `/commit` tests still pass.

## Decision

Pending maintainer review.

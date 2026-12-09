---
id: GRAFT-0176
title: Let subagents write, each in its own git worktree
kind: adopt
status: trial
seam: delegation
donor: claude-code
donor_version: "v2.1.339"
license: proprietary
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

Claude Code's subagent files take `isolation: worktree`: the subagent runs in
a temporary git worktree, so a helper that needs to edit doesn't touch the
main checkout; a worktree it leaves unchanged is cleaned up, one with changes
is kept for the user
([sub-agents](https://code.claude.com/docs/en/sub-agents); closed source,
policy `reference`, docs only). Our profile lists it among the strengths worth
grafting (`learning/harnesses/claude-code.md`), and ROADMAP backlog item 12
kept it open.

oh-my-pi's `task` (MIT, `adapt`) also isolates children's workspaces
(copy-on-write clones, overlayfs, recursive copy), captures a patch and merges
it back
([task.md at v19.4.9](https://github.com/can1357/oh-my-pi/blob/v19.4.9/docs/tools/task.md)).
Claude Code's docs describe the shape we want (git worktrees, kept until the
user decides, never merged silently) more closely, so it is the donor; no
oh-my-pi code was read. Its "patch capture" idea is where the diff summary and
the all-or-nothing `apply` come from.

## Why it matters

Oxgraft's `task` subagent is read-only (GRAFT-0026, GRAFT-0144), so a
self-contained change ("port this module", "write the tests for X") has to be
done in the main context, filling it up. Letting a subagent write in the
workspace would mix its changes with the user's and the main agent's, and its
approval prompts would come from a run nobody is watching. A worktree keeps
its changes apart until someone looks at them.

## Hypothesis

On multi-part tasks, a main agent that delegates self-contained changes to
writing subagents uses fewer main-context tokens at an equal pass rate, and
no subagent change reaches the workspace without an explicit `apply`.
Measure: main-session input tokens and pass rate on the multi-file eval
tasks, `writing_subagents` on vs off; count of runs where the workspace
changed without an apply (must be 0).

## Implementation

Opt-in config, no strategy and no seam change (SPEC-0003 AC60-AC63):

- `oxgraft-core/src/worktree.rs` (new): `create_for_subagent` makes
  `.oxgraft/worktrees/<id>` on branch `oxgraft/<id>` from HEAD, applies the
  workspace's tracked changes (`git diff --binary HEAD`) and copies its
  untracked, non-ignored files, then commits them as the worktree's base
  (recorded in `.oxgraft/worktrees/<id>.json`), so `base..branch` is only the
  subagent's work. Fails closed outside git, before the first commit, on an
  untracked symlink, or above 2,000 untracked files / 64 MiB. `finish`
  commits the work (`.oxgraft/` excluded, repo hooks off) and returns
  `--numstat`; an unchanged worktree is removed. `apply` runs
  `git apply --check` then `git apply` of `base..HEAD` in the workspace and
  removes the worktree; `discard` removes it and its branch. Every step first
  checks the worktree is still on its own branch (a rewritten `.git` pointer
  stops it). `run --worktree` (GRAFT-0102) now uses the same `add` and
  `commit_all`.
- `agent.rs`: `AgentConfig::writing_subagents` (default false) adds an
  `isolation: "worktree"` input to `task`. The writer is a child `Agent`
  whose workspace is the worktree (path confinement, protected paths, shell
  working directory and sandbox root all follow), with the parent's toolkit
  (approval policy, risk rails, sandbox strategy), hooks, verify command and
  the parent's tools lent by reference, limited to `WRITER_TOOLS` (read, ls,
  glob, grep, map, skill, edit, write, bash; no `task`, no background
  commands). Its approver is the parent's, wrapped so that `ask` becomes
  `deny` when the parent's approver is not a person (AC20). A warning names
  the worktree before its prompts start. The `task` result appends the
  summary, path, branch, id and the apply/discard commands. `.git` as a file
  joins the protected paths.
- CLI: `writing_subagents` in config (user config or trusted workspace; an
  untrusted workspace's is ignored with a warning), shown by `oxgraft
  config`; `oxgraft worktree list|apply|discard`.
- Tests: `worktree::tests::{subagent_worktrees_carry_uncommitted_changes_and_diff_from_them,
  conflicting_apply_changes_nothing_and_discard_cleans_up,
  refuses_what_it_cannot_copy_faithfully}`; agent_loop
  `writing_subagent_edits_land_in_its_worktree`,
  `writing_subagents_are_off_by_default`,
  `writing_subagent_needs_a_git_repository`,
  `writing_subagent_asks_are_denied_without_a_person`; e2e
  `writing_subagents_work_in_worktrees_until_applied`.

Differences from the donor: opt-in per config and per call rather than per
agent file; one subagent at a time (no background or parallel writers);
nothing applied without `oxgraft worktree apply`; headless runs can't approve
a writer's prompts.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

Not yet evaluated: needs a real model and multi-part eval tasks.

## Decision

Pending.

## Review fix (iteration 306)

With `sandbox = "none"` a writer's foreground command still moved to the
background at its timeout (GRAFT-0141) and could keep writing to the worktree
after `finish` had summarised or removed it. The agent now marks a writer's
`bash` calls foreground only: a timed-out command is killed, never moved, and
the command's process group is stopped when it ends, so nothing it started
outlives the call (SPEC-0003 AC71). Tests: bash
`foreground_only_commands_never_outlive_their_call`; agent_loop
`writing_subagent_commands_are_marked_foreground_only`,
`writing_subagent_commands_never_outlive_it`.

## Review fix (iteration 307)

The docs and AC62 promised a writer can't touch the checkout, but without an
OS sandbox its shell was only `cwd`-confined (`cd ..`, absolute paths,
`git config`). Fail closed: writing subagents now need a `Restricted` sandbox
whose writable root is the worktree, with no extra writable path holding or
inside the workspace; otherwise `isolation` isn't offered, a call is refused
naming the reason, and `run`/`chat` warn at start (SPEC-0003 AC72). This
makes the trial need `--profile sandboxed` (Linux with bubblewrap, or macOS);
Windows has no writers. Tests: worktree
`writers_need_a_sandbox_rooted_in_their_worktree`; agent_loop
`writing_subagents_need_an_os_sandbox`; e2e
`writing_subagents_work_in_worktrees_until_applied`.

## Review fix (iteration 553)

When the workspace was a subdirectory of its repository, the worktree (the
whole repository) was the subagent's workspace, wider than its parent's, and
`apply` ran `git apply` in the subdirectory: git silently skipped every path
outside it, yet `apply` reported those files as applied and deleted the
worktree and branch, losing the work. Now the subagent's workspace is the
same subdirectory of its worktree (`git rev-parse --show-prefix`), changes are
listed relative to the workspace, paths changed outside it are listed apart,
and `apply` refuses such a worktree, naming the paths, applying nothing and
keeping the worktree and branch (fail closed, SPEC-0003 AC172). Tests:
worktree `apply_refuses_changes_outside_a_subdirectory_workspace_and_keeps_them`;
agent_loop `writing_subagent_of_a_subdirectory_workspace_works_in_its_place`.

## Review fix (iteration 554)

From a subdirectory workspace, `git ls-files --others` paths are relative to
it but were copied to the worktree's root, so the subagent never saw the
user's untracked files where they belong and they polluted its base. They are
now copied to `<worktree>/<subdir>/…`, and the subagent's own `.oxgraft/` there
is ignored (SPEC-0003 AC173). Test: worktree
`untracked_files_of_a_subdirectory_workspace_land_in_its_place`.

---
id: GRAFT-0208
title: Restore only the paths the agent's turns changed, leaving the user's own edits alone
kind: adopt
status: proposed
seam: session
donor: opencode
donor_version: "v2.5.0"
license: MIT
origin: adapted
strategy: ""
opened: 2026-12-09
decided: ""
---

## Observation

OpenCode v2.5.0 takes a snapshot right before each model step and another
when the step ends. It records on the assistant message which paths changed
between the two. A rollback "restores only paths attributed to assistant
steps after the selected conversation boundary. Each path returns to its
state before the first reverted step; a file created by those steps is
removed if it did not exist then. Paths not attributed to those steps are
left alone."
([snapshots.mdx L37-L49, L68-L85](https://github.com/anomalyco/opencode/blob/v2.5.0/services/site/src/docs/content/snapshots.mdx#L37-L85)).
Our OpenCode profile lists "step-attributed undo" as a strength not yet taken.

Oxgraft at this commit (verified by reading):

- `oxgraft restore N` and chat `/restore` call
  `Checkpoints::restore` (`crates/oxgraft-core/src/checkpoint.rs`). It takes
  a safety checkpoint and then runs `git reset --hard <checkpoint>` on the
  whole workspace.
- Checkpoints are taken at `start` of every run (each chat message) and after
  every turn that may change files (`crates/oxgraft-core/src/agent.rs`). So
  `start(k) → turn … → turn last(k)` is the agent's work in run k. The gap
  `last(k) → start(k+1)` is what the user (or their editor, formatter or
  `git pull`) changed between runs. Today that gap is reverted too.
- `oxgraft undo` (GRAFT-0005) restores only files the file tools changed, but
  misses changes made through bash. Checkpoints (GRAFT-0046) capture those.

## Why it matters

In chat the user works in the same tree between messages. They fix a typo,
run a formatter, or check out a file. "Restore to before the agent's last
two answers" then silently throws away that work too. It can be recovered
from the `pre-restore` checkpoint, but only if the user notices. This is the
data loss users fear most from agent undo. It also makes restore unsafe to
recommend after every run, which GRAFT-0048's change summary does ("undo all
of it with: oxgraft restore …").

## Hypothesis

In scripted chat sessions where the user edits a file between runs (an e2e
test with the `mock:` model, plus a manual check on a real repo):

- restoring to before run k changes no path that only the user changed, and
  exactly restores (or removes) every path the agent's turns changed after k,
  shell changes included;
- a path changed by both the agent and the user is never overwritten
  silently: restore lists it and needs `--force` or `--all`.

Reject if attributed restore leaves any agent-made change in place that
whole-tree restore would have reverted (other than conflicted paths it
reports), or if it is noticeably slower than `reset --hard` on a large repo
(more than 2x on the `long-context-owners` workspace).

## Implementation

Not started. Seam: none changed (checkpoint module and CLI only).

- `Checkpoints::restore_paths(target, paths)`: for each path, run
  `git checkout <target> -- <path>` if the target has it, or remove the
  file if it did not exist at the target. Same bounded-git and gitattributes
  rules as `restore`. Take the safety checkpoint first.
- Attribution, in `oxgraft-cli` (`restore_checkpoint`): walk the session's
  checkpoint records after N. For each agent interval (`start`→`turn i`,
  `turn i`→`turn i+1`, `rubric`), collect `changed_files(from, to)`. Skip the
  user intervals (last checkpoint of a run → next `start`, and
  `pre-restore`).
- Conflicts: a path also changed in a user interval, or changed on disk
  since the last checkpoint, is listed and left alone unless `--force`.
- Flags: attributed restore becomes the default for `restore` and
  `/restore`. `--all` keeps today's whole-tree `reset --hard`. The message
  lists restored, removed and skipped paths. The GRAFT-0048 summary hint
  stays valid.
- Tests (SPEC-0004 gets new acceptance criteria): user edit between runs
  survives; agent-created file removed; bash-made change reverted; conflict
  reported, then forced; `--all` matches old behaviour; nested-repo refusal
  unchanged.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

## Decision

Pending maintainer review.

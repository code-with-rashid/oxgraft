---
id: GRAFT-0208
title: Restore only the paths the agent's turns changed, leaving the user's own edits alone
kind: adopt
status: trial
seam: session
donor: opencode
donor_version: "v2.5.0"
license: MIT
origin: clean-room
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

Trial, iteration 598. No seam changed; checkpoint module and CLI only, so
`strategy` stays empty. Opt-in: `oxgraft restore N --only-agent [--force]`
and `/restore N --only-agent [--force]` in chat. Plain `restore N` keeps its
whole-tree `reset --hard` (the record proposed making attributed restore the
default and adding `--all`; that is left to the evaluation, since defaults
change only with evidence).

- `Checkpoints::restore_agent_changes(records, n, force)`
  (`crates/oxgraft-core/src/checkpoint.rs`): the target is checked exactly
  as by `restore` (same gitlink refusal, now in `restorable`), a safety
  snapshot is taken, then every interval after N is diffed. Intervals that
  end at an agent checkpoint (`is_agent_label`: `turn N`, `rubric`) give the
  agent's paths; every other interval (`start`, `pre-restore`, any unknown
  label) and last checkpoint to now give the others' paths (fail closed:
  what can't be attributed to the agent counts as the user's).
- Conflicts (agent paths also in the others' set) refuse the restore with
  the list, nothing changed and no record added, unless `force`.
- Otherwise the safety commit is appended as `pre-restore`; paths absent
  from the target are removed first (and the directories they leave empty;
  never through a symlink or outside the workspace), then the rest are put
  back in one `git checkout <target> --pathspec-from-file` with literal
  pathspecs, so bytes stay exact under the workspace's `.gitattributes`
  (raw `info/attributes`) and files inside nested repos (captured by
  content) come back as with `restore`.
- CLI (`crates/oxgraft-cli/src/main.rs`): `RestoreScope`, `parse_restore`
  for chat, a message listing restored, removed and force-overwritten paths
  (escaped, 20 each) and the undo command; `--force` requires
  `--only-agent`.
- Shared with GRAFT-0209: `is_agent_label` also decides which checkpoint
  intervals feed its modified-files list.
- Known limit: after any restore, the restore's own changes sit in a
  non-agent interval, so a later `--only-agent` restore to before it may
  report those paths as conflicts (safe direction).

Adapted from OpenCode v2.5.0 (MIT): the attribution rule (restore only
paths attributed to agent steps after the boundary, each to its state
before the first reverted step, remove files those steps created, leave the
rest alone), taken from its snapshot docs only: no OpenCode source was
copied, so a `NOTICE` entry is a courtesy, not a requirement.

SPEC-0004 AC58. Tests: `checkpoint::tests::agent_only_restore_keeps_the_users_changes`,
`agent_only_restore_refuses_conflicts_unless_forced`,
`agent_only_restore_handles_nested_repos`,
`agent_labels_are_turns_and_the_rubric`,
`restore_scope_tests::chat_restore_takes_the_agent_scope`, e2e
`restore_only_agent_keeps_the_users_edits`.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

## Decision

Pending maintainer review.

## Review fix (iteration 599)

The checkpoint diffs used git's rename detection, so a rename listed only its
destination: `--only-agent` removed an agent-renamed file without bringing the
source back (both were gone), and a user's rename of an agent-edited file was
not a conflict, so the restore resurrected the file the user had moved.
`changed_files` now passes `--no-renames` (and so does the file list `commit`
sends the model), so a rename is a change to both paths (SPEC-0004 AC59).
Tests: `checkpoint::tests::agent_only_restore_undoes_an_agent_rename`,
`a_user_rename_of_an_agent_file_is_a_conflict`.

## Review fix (iteration 600)

The only checkpoint per turn was taken after its tools ran, so the interval
ending at `turn N` also held the model's thinking time and earlier read-only
turns: what the user saved in their editor meanwhile was counted as the
agent's and reverted, while the message said "paths only you changed were left
as they are". Now a `pre-turn N` checkpoint (not an agent label) is taken just
before the tools of a turn that may change files, and the `turn N` record keeps
the paths its `write`/`edit` calls changed plus whether a call that can change
any path ran (shell, MCP or custom tools, tool hooks, the verify command). A
path changed in a turn interval that no file tool named and with no such call,
or in a turn checkpoint without that record (older sessions, `rubric`), is a
conflict (fail closed). The message now says that a change made while an
agent's shell command ran counts as the agent's, and a restore that fails
after it began prints the undo hint. Cost: about 80 ms per extra snapshot on
an unchanged 5,000-file, 69 MB workspace (release build), only for turns that
already get a checkpoint (SPEC-0004 AC60). Tests:
`checkpoint::tests::user_edits_made_while_a_turn_runs_are_not_the_agents`;
e2e `restore_only_agent_keeps_edits_made_while_the_model_thinks`,
`a_partly_done_agent_restore_says_how_to_undo_it`.

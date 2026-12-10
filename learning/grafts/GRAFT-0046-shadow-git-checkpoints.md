---
id: GRAFT-0046
title: Per-turn workspace checkpoints in a private git repo
kind: adopt
status: trial
seam: session
donor: cline
donor_version: ""
license: Apache-2.0
origin: clean-room
strategy: ""
opened: 2026-11-25
decided: ""
---

## Observation

Cline (v4.1.27) and Kilo Code (v7.8.32) snapshot the workspace into a shadow git repository after each step, separate from the user's repo, and let the user restore any checkpoint.

## Why it matters

`oxgraft undo` only knows files changed through edit/write; changes made by shell commands (generators, `sed -i`, `rm`) were not recoverable.

## Hypothesis

Every change a session makes, by any tool, can be rolled back to any turn without touching the user's git state.

## Implementation

`oxgraft_core::checkpoint::Checkpoints`: git with `--git-dir <data dir>/checkpoints/<name>-<hash>.git --work-tree <workspace>`, user env GIT_DIR/GIT_WORK_TREE/GIT_INDEX_FILE removed, workspace .gitignore plus default heavy-dir excludes. Snapshot at start and after turns using non-read-only tools; records in `Session.checkpoints`. `oxgraft checkpoints` / `oxgraft restore N` (takes a pre-restore checkpoint first). Off for home dir and filesystem roots; failures are warnings.

## Evaluation

Unit and end-to-end tests cover the behaviour (oxgraft-core `snapshots_and_restores_without_touching_the_users_repo`; oxgraft-cli e2e `checkpoints_capture_shell_changes_and_restore`). A comparative
evaluation against the `baseline` profile on agentic-arena tasks is pending (ROADMAP M4).

## Decision

Pending maintainer review.

## Revision (2026-11-25, independent review)

The first version kept the repository in `<workspace>/.oxgraft/checkpoints.git`
and reused it if a `HEAD` file existed. A cloned repository could ship that
directory with its own config (`core.fsmonitor`) or hooks and run code at the
start of every session, before any approval. Now the repository lives in the
user data dir (never inside the workspace; `open_at` refuses one that is), git
runs with system and global config disabled, `core.hooksPath` pointing at an
empty directory and fsmonitor off, and diffs never run external tools.
Test: `checkpoint_repo_is_never_inside_the_workspace`.

Review fix (iterations 566-567, review-core2 #5 and #6): the workspace's
`.gitattributes` applied to the checkpoint repo, so `* text=auto` turned CRLF
into LF on restore; `info/attributes` now disables every conversion
(SPEC-0004 AC46). `git add -A` treated nested repositories as gitlinks: a
fresh `git init sub` made every snapshot fail (and turned checkpoints off),
and edits inside a committed one were never captured while restore reported
success. Nested repos are now excluded from `add` and their files added by
content (`hash-object --no-filters` + `update-index --index-info`, ignore
rules applied with `check-ignore --no-index`); an old checkpoint holding a
gitlink refuses to restore (SPEC-0004 AC47). Tests:
`restore_keeps_exact_bytes_under_gitattributes`,
`files_in_nested_repos_are_captured_and_restored`,
`checkpoints_with_gitlinks_refuse_to_restore`.

Review fix (iteration 568, review-core2 #10): an untrusted workspace's
`checkpoints = false` silently removed per-turn recovery. It is now ignored
with a notice, like the other safety keys; the user config or a trusted
workspace can still turn checkpoints off (SPEC-0004 AC48). Test:
`untrusted_workspaces_cannot_turn_checkpoints_off`.

Review fix (iteration 613, review-regress #3): refusing every checkpoint that
holds a gitlink made each checkpoint saved before iteration 567 unrestorable
in any workspace with a submodule or cloned repo, even for the workspace's
own files. `restore` now puts back every other path (`reset --hard` to a
commit built in a separate index: the target's tree with each gitlink path
replaced by what the safety checkpoint holds there) and names those
directories as NOT restored, left as they are; `--only-agent` counts them
as conflicts (refused without `--force`; with it the rest is restored and
they are named, never listed as restored or forced). Fail-closed intent of
567 kept: nothing is reported restored that wasn't (SPEC-0004 AC64). Tests:
`old_checkpoints_with_a_submodule_restore_the_workspace_files`,
`agent_only_restore_counts_old_gitlinks_as_conflicts`,
`checkpoints_with_gitlinks_restore_the_rest` (was
`checkpoints_with_gitlinks_refuse_to_restore`).

Review fix (iteration 614, review-regress #4): capturing nested repositories
by content (iteration 567) re-read and re-hashed every byte of every
submodule or cloned repo on every snapshot (one per turn): 16,000 files of
16 KiB took 1.14 s per unchanged snapshot against 0.08 s for the same plain
files. A per-repository stat cache in the checkpoint git dir (size, mtime,
mode; on Unix also ctime, inode, device; like git's index, with git's
racily-clean rule) now skips unchanged files whose index entry still holds
the cached blob, and `check-ignore` runs only for files not in the cache
while the ignore rule files' contents are unchanged. Git still never runs
inside the nested repo. Now 0.15 s (release; plain 0.08 s); the remaining
cost is the walk and one `ls-files` per nested repo (SPEC-0004 AC65).
Limitation, as in git: on non-Unix platforms a same-size edit that puts the
mtime back is missed. Tests:
`unchanged_nested_repo_snapshots_do_not_reread_every_byte`,
`nested_repo_stat_cache_hashes_only_changed_files`.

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

Review fix (2026-12-08, iteration 209): a repo `diff.<driver>.textconv` ran
from `/commit`'s `git diff --cached`, and repo `commit.gpgSign` with
`gpg.program`/`gpg.ssh.program` ran from `/commit` and `--worktree` commits.
Now every diff Oxgraft reads passes `--no-ext-diff --no-textconv`; `harden`
sets `commit.gpgSign=false`/`tag.gpgSign=false` unless the user's *global*
config enables signing, in which case `gpg.format`, `gpg.program`,
`gpg.openpgp.program`, `gpg.ssh.program`, `gpg.x509.program` and
`gpg.ssh.defaultKeyCommand` are pinned to their global values (or git's
defaults); and `git::command`/`harden_in` list the repo's own
(local/worktree scope, includes followed) `filter.*.{clean,smudge,process}` and
`diff.*.{textconv,command}` with `git config --show-scope` (reading config runs
nothing) and pin each to the global value or empty. This closes the
filter-driver gap above. If that listing fails (git older than 2.26), the
command is made to fail rather than run unprotected. Tests:
`planted_drivers_and_signing_programs_run_nothing` (fails without the fix),
`signing_programs_come_from_global_config_only`,
`repo_drivers_are_pinned_to_global_values`, and a planted filter in
`planted_git_config_runs_nothing`.

Residual gaps, by reachability: `core.sshCommand`, `credential.helper`,
`core.askPass` and `merge.<driver>.driver` only run on fetch/push, credential
prompts or merges, none of which Oxgraft's own git calls (rev-parse, status,
diff, ls-files, add, commit, reset, worktree add) do. A repo `user.signingKey`
still reaches the pinned signing program as an argument. Cost: a filter set
only in the repo's config (e.g. `git lfs install --local`) is skipped by
Oxgraft's `add`, so such files are committed unfiltered; system-scope filters
were already ignored (`GIT_CONFIG_NOSYSTEM`).

## Decision

Pending maintainer review.

## Review fixes (2026-12-08, iteration 234)

The signing check read `git config --global --get`, which ignores
`include`/`includeIf`, so a user who keeps `commit.gpgSign` (or `gpg.format =
ssh`) in an included file had signing switched off (or pinned to openpgp) on
Oxgraft's commits. Signing config is now listed with `--includes
--show-scope` and only `global`/`command` entries count; `git::command` reads
it in the repository directory in the same config call as the driver
overrides, so `includeIf "gitdir:…"` applies too. Tests:
`signing_config_in_an_included_file_is_honoured`,
`signing_programs_come_from_global_config_only`.

## Review fix (iteration 577): submodules

`git status` recursed into every populated submodule, and the child git read
the submodule's own config, which the per-repository driver overrides never
covered: a submodule `filter.<x>.clean` ran at every session start. Every
hardened command now carries `-c submodule.recurse=false -c
diff.ignoreSubmodules=all` (plus `status.submoduleSummary=false`,
`fetch.recurseSubmodules=false`), `status`/`diff` pass
`--ignore-submodules=all` (`git::NO_SUBMODULES`), and `/commit` stages
changed files by name instead of `git add -u` (which honours
`submodule.<name>.ignore = none`). SPEC-0006 AC293; tests
`submodule_config_runs_nothing`,
`submodule_filter_never_runs_at_session_start`,
`commit_never_runs_a_submodule_filter`.

## Review fix (iteration 578): work tree pinned to the workspace's repository

A planted `core.worktree` (absolute, or relative such as `../../..`) moved
Oxgraft's own git onto the user's home: `/commit` staged `~/.ssh/id_rsa`,
sent its diff to the model and committed it. `git::command` / `harden_in`
now return a `Result`: they remove `GIT_DIR`, `GIT_WORK_TREE` and the other
location variables, and when the repository config sets `core.worktree`
(read in the same `git config` call as the driver overrides) they require
`rev-parse --show-toplevel` to be the directory holding `.git`, otherwise
git is refused with an error. `/commit` stages only inside the workspace
(`diff --relative`) and refuses staged files outside it before anything
reaches the model. SPEC-0006 AC294; tests
`work_tree_must_be_the_directory_that_holds_the_repository`,
`core_worktree_elsewhere_is_refused`, `commit_stages_only_the_workspace`.

## Review fix (iteration 585): driver names `-c` can't spell

The per-driver `-c filter.<name>.clean=` override missed two kinds of name:
git splits `-c` at the first `=`, so a driver named `a=b` was never pinned,
and the config listing was decoded lossily, so a non-UTF-8 name was pinned
under another name. Either way a planted clean filter ran at session start
and from `/commit`. The listing is now parsed as bytes (read with
`LC_ALL=C`), and every driver override also goes through
`GIT_CONFIG_COUNT` / `GIT_CONFIG_KEY_n` / `GIT_CONFIG_VALUE_n` with the
key's exact bytes, numbered after any entries Oxgraft was started with;
`-c` stays for keys it can spell (git before 2.31). A name neither can carry
(`=` with an old git, non-UTF-8 on Windows) makes git refuse to run there.
The config probes now run under a 10 s timeout and fail closed (iteration
587). SPEC-0006 AC296; tests `driver_names_are_overridden_byte_for_byte`,
`driver_names_with_equals_or_bad_utf8_run_nothing`,
`driver_names_the_override_cannot_spell_run_at_session_start`,
`commit_runs_a_filter_whose_name_holds_an_equals_sign`.

Review fix (iteration 588): `/commit` and the worktree commands ran git in
the user's repository with no timeout, so a planted `.gitattributes` or
`.gitignore` that is a named pipe (a tarball can carry one) hung them for
good. They now go through `git::run` / `run_with_timeout` (5 minutes, killed
and reported as an error), and `harden_in` refuses git up front when a
top-level `.gitattributes` / `.gitignore` (or one in a directory between the
workspace and the top, or `.git/info/attributes` / `exclude`) is not a
regular file. SPEC-0006 AC298; tests
`commit_with_a_fifo_gitattributes_fails_instead_of_hanging`,
`commit_with_a_pipe_for_gitattributes_fails_within_its_bound`,
`pipes_git_would_wait_on_are_refused_or_timed_out`.

## Review fix (iteration 610): staged submodule bumps

review-regress 5: `--ignore-submodules=all` also hid a staged gitlink change,
so `/commit` with only a submodule bump staged said "nothing to commit" (or,
with other tracked changes, staged and committed those too). The index-vs-HEAD
checks in `/commit` (the staged test, the staged name list and the diff sent
to the model) now use `--ignore-submodules=dirty`, which compares the gitlink
but never enters the submodule's work tree; work-tree commands keep `=all`.
SPEC-0004 AC62; test `commit_a_staged_submodule_bump` (a real submodule bump,
with a dirty submodule carrying a clean filter that must not run).

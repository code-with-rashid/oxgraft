---
id: GRAFT-0215
title: Risk rails ask before force-pushes, remote branch deletes, pushes to protected branches and hook-skipping git
kind: adopt
status: proposed
seam: approval
donor: mistral-vibe
donor_version: "v3.2.2"
license: Apache-2.0
origin: clean-room
strategy: ""
opened: 2026-12-10
decided: ""
---

## Observation

Mistral Vibe's smart-approve mode puts a deterministic floor under its model
classifier for git ([CHANGELOG at v3.2.2](https://github.com/mistralai/mistral-vibe/blob/v3.2.2/CHANGELOG.md),
entries in 3.2.1 and 3.2.2):

- "always asks before a risky git push, even when your allowlist allows git
  push: force-pushes, deleting or pruning remote branches, pushing every
  branch, and pushes to main, master or release/*";
- "A command that is not itself a git push but mentions one, such as bash -c,
  env, xargs or a git alias, is always asked about too";
- "A --force-with-lease push to an unprotected branch can be approved for the
  session";
- "always asks before a git command skips the repo's hooks (`--no-verify` on
  commit, push, merge, pull, am and rebase, or `-n` on `git commit` and
  `git am`), whatever the classifier says; the answer covers only that exact
  call".

Read from the changelog only (policy `adapt` allows code, but none was read
or is needed); origin `clean-room`.

## Why it matters

Oxgraft's risk rails (`crates/oxgraft-strategies/src/approval/rails.rs`,
`targets.rs`; GRAFT-0042, 0190, 0195) cover deletes, disks, fetch-to-exec,
network fetchers, process signalling and git config that runs programs, but
have no rule for remote history or hooks (code read at this commit: no `push`
or `--no-verify` handling in either file; `git clean -x` is the only git verb).
So under an allow rule such as `bash: git push*` or `bash: git commit*`, in
`full-auto`, or with `--yes`:

- `git push --force origin main`, `git push origin :feature`,
  `git push --delete origin x`, `git push --mirror`, `git push --prune` rewrite
  or delete remote history that the per-turn checkpoints (GRAFT-0046) cannot
  restore;
- `git commit --no-verify`, `git commit -n`, `git push --no-verify` skip the
  repository's own checks (secret scanners, linters) that a team relies on, and
  are a common shortcut a model takes when a hook fails.

## Hypothesis

A new rail class "it rewrites or deletes remote history, or skips the
repository's hooks" makes these ask afresh even under an allow rule, an
earlier "always" or `--yes` (as other rails, GRAFT-0149), each approval for that
exact command only:

- `git push` with `-f`/`--force` or a `+refspec` (any branch),
  `--force-with-lease` to `main`, `master` or `release/*`, `--delete`/`-d`, a
  `:branch` refspec, `--mirror`, `--all`, `--prune`; a push whose target branch
  is `main`/`master`/`release/*`;
- `--no-verify` on `commit`, `push`, `merge`, `pull`, `am`, `rebase`; `-n` (alone
  or in a cluster such as `-nm`) on `commit` and `am`;
- also behind `git -C dir`, `git -c k=v`, `sh -c`, `env`, `xargs`, `timeout`,
  `sudo` (reuse `runs_any` and the wrapper handling of GRAFT-0117).

Not rails: `git push`, `git push origin feature`, `git push -u origin feature`,
`git push --force-with-lease origin feature`, `git commit -m "…"`,
`git log -n 5`, `git pull`, mentions in arguments (`grep -rn "no-verify" .`,
`git commit -m "drop --force"`).

Measured by unit tests in `rails.rs` with both lists, and by the eval tasks'
transcripts: reject or narrow it if the rail fires on a command in the "not
rails" list, or on more than 1% of `git` commands in the transcripts.

Open question for the maintainer: whether pushes to the default branch without
force should be a rail (Vibe asks) or left to the user's rules, since many
solo projects push to `main` routinely.

## Implementation

Not implemented. Expected shape: a `git_remote_risk` check in
`approval/targets.rs` (or a sibling module) called from `shell_risk_in`, with
its own reason strings; SPEC-0006 acceptance criteria for both lists.
No seam change.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

## Decision

Pending maintainer review.

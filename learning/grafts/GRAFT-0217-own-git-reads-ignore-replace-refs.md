---
id: GRAFT-0217
title: Git commands Oxgraft runs for itself ignore replacement refs
kind: avoid
status: trial
seam: session
donor: codex
donor_version: "rust-v0.177.0-alpha.4"
license: Apache-2.0
origin: clean-room
strategy: ""
opened: 2026-12-10
decided: ""
---

## Observation

Codex: "Git replacement refs can redirect objects during a baseline tree walk,
preventing Codex from comparing working files with the recorded baseline." It
now sets `core.useReplaceRefs=false` when it opens or initializes its baseline
repositories, with a regression test that replaces the baseline tree with a
blob and checks that an unchanged workspace still gives an empty diff
([#66686](https://github.com/openai/codex/commit/62bd9916cb9a1a576ad7a69e3cd6047a4d6d92d1),
first in `rust-v0.177.0-alpha.4`). Commit message only; nothing adapted.

`git replace <object> <replacement>` writes `refs/replace/<object>`, and every
git command that reads objects then sees the replacement instead, unless
`GIT_NO_REPLACE_OBJECTS` is set, `--no-replace-objects` is given, or
`core.useReplaceRefs=false`
([git-replace](https://git-scm.com/docs/git-replace)).

**Oxgraft shares the class** (checked 2026-12-10 at `cb6463e`): the shared
hardening in `crates/oxgraft-core/src/git.rs` (`base`, used by `harden`,
`harden_in` and `git::command`) pins `core.fsmonitor`, `core.hooksPath`,
pagers, diff drivers and submodule recursion, but not replacement refs. A
throwaway repository shows the effect with the same options (`-c
core.fsmonitor=false -c core.hooksPath=/dev/null diff --no-ext-diff
--no-textconv --no-color HEAD`): after committing a "fake" commit whose tree
already holds a working-tree change, resetting back and running
`git replace <base> <fake>`, that diff prints **nothing** for the uncommitted
change; with `GIT_NO_REPLACE_OBJECTS=1` it prints the change.

Places where Oxgraft reads the user's repository this way and acts on the
answer:

- the rubric's fallback diff (`crates/oxgraft-core/src/rubric.rs`, `git diff
  … HEAD` when there are no checkpoints): what the judge model grades;
- `/commit` (`commit_with_message` in `crates/oxgraft-cli/src/main.rs`): which
  tracked files are staged (`diff --name-only`) and the diff the commit message
  is written from;
- the git status given to the model up front and worktree reviews.

The checkpoint repository is not affected in the same way: its git directory
lives in the data directory, outside the workspace (a git dir inside the
workspace is refused).

## Why it matters

A replacement ref is one ordinary command (`git replace`) that a sandboxed or
approved shell command can run in the workspace's own `.git`. Afterwards
Oxgraft's own view of "what changed since HEAD" can omit a change, so a judge
can pass work it never saw and `/commit` can leave a changed file unstaged or
describe a diff that is not the one committed. It is also an honest-mistake
risk: tools such as `git replace --graft` are used to stitch histories, and
Oxgraft's diffs would silently follow them.

## Hypothesis

With `GIT_NO_REPLACE_OBJECTS=1` set in the shared hardening, every git command
Oxgraft runs for itself reads the real objects:

- the throwaway-repository case above yields the true diff through
  `git::command`, the rubric fallback and `/commit`'s file list;
- the existing git, checkpoint, rubric and `/commit` tests pass unchanged
  (nothing in them uses replacement refs);
- commands the *user or model* runs through the bash tool are unaffected (this
  is about Oxgraft's own reads, not a policy on `git replace`).

Reject if any supported git version (Oxgraft's documented minimum) rejects the
variable, or if a real workflow that relies on replacement refs (for example a
grafted shallow history) makes Oxgraft's own diffs wrong in a way users report.

## Implementation

Trial (iterations 894-895), in `oxgraft-core` only (no seam change, so
`strategy` stays empty and there is no profile: it is a fix to the core's
own git use, on for everyone). Clean-room: from the codex commit message and
git's documentation only.

**Reproduced first.** All four new tests failed with the fix taken out: the
rubric fallback diff said "no changes to tracked files"; the session-start
git status left out a staged change; `git::run` gave an empty `diff HEAD`;
and `/commit` (change unstaged) wrote its message from a *reversed* diff
(`-evil +safe`, the replacement's tree against the index).

What changed:

- `crates/oxgraft-core/src/git.rs` `base()` (shared by `harden`,
  `harden_in`, `command`, `run`, `run_with_timeout`, so by the rubric
  fallback, `git_summary`, `/commit`, worktree reviews and the checkpoint
  repository's own git) sets `GIT_NO_REPLACE_OBJECTS=1` and passes
  `-c core.useReplaceRefs=false`. The `-c` is belt and braces: before git
  2.43 a repository's `core.useReplaceRefs = true` was read after the
  environment variable and could switch replacement refs back on, and
  command-line config beats every config file. (Reasoned from git's
  documented precedence; only git 2.43 was run here.)
- Every production `Command::new("git")` in core, cli and tools was checked
  (grep): all go through `base()` except the config/version probes
  (`signing_overrides`, `repo_overrides`, `config_env_supported`) and the
  sandbox's trusted-git config reads in `oxgraft-tools/src/sandbox.rs`
  (`GIT_DIR=/dev/null`), none of which read objects. The bash tool's git
  (the model's commands) is untouched.
- Tests (real git in temp dirs, fixture with its own `HOME` and
  `GIT_CONFIG_NOSYSTEM`, and a repository config setting
  `core.useReplaceRefs = true`): `git::tests::replaced_head_does_not_hide_a_change`
  (diff, status and `diff --cached`, staged and unstaged; `harden` sets the
  variable), `rubric::tests::fallback_diff_ignores_a_replaced_head`,
  `prompt::tests::git_summary_ignores_a_replaced_head`,
  `commit_bound_tests::commit_ignores_a_replaced_head` (staged file, the
  diff sent for the message, the committed content and parent). SPEC-0003
  AC177.

Not changed, noted: the deprecated `.git/info/grafts` file (and
`GIT_GRAFT_FILE`) is still honoured with `GIT_NO_REPLACE_OBJECTS` set
(checked with git 2.43: `log` follows a planted graft either way). It only
rewrites parents, and no read Oxgraft makes for itself walks history
(`diff HEAD`, `diff --cached`, `status`, `rev-parse`, checkpoint diffs
between named commits), so it can't hide a change from them; git prints a
deprecation hint and plans to drop it. Whether `git_history_rails` should
treat `git replace` (and `update-ref refs/replace/…`) as a history rewrite
is still a question for the rails' owner.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

Reproduction script (run in a temporary directory): `git init`; commit
`app.txt` = `safe`; change it, commit as "fake"; `git reset --hard` to the
first commit; write the change again; `git replace <first> <fake>`; compare
`git diff HEAD` with and without `GIT_NO_REPLACE_OBJECTS=1`.

## Decision

Open.

---
id: GRAFT-0217
title: Git commands Oxgraft runs for itself ignore replacement refs
kind: avoid
status: proposed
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

Not started. One environment variable in `base()` (`crates/oxgraft-core/src/git.rs`)
plus a unit test that builds the replaced-`HEAD` repository and asserts the
diff; no seam change. Consider whether `git_history_rails` should treat
`git replace` (and `update-ref refs/replace/…`) as a history rewrite; that is
a separate question for the rails' owner.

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

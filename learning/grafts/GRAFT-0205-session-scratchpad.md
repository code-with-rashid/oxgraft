---
id: GRAFT-0205
title: Give each session a scratchpad directory outside the workspace
kind: adopt
status: proposed
seam: session
donor: command-code
donor_version: "npm@1.96.1"
license: UNLICENSED
origin: clean-room
strategy: ""
opened: 2026-12-09
decided: ""
---

## Observation

Command Code gives every session a scratchpad,
`/tmp/commandcode-<uid>/<sanitized-cwd>/<session-id>/scratchpad`, for
intermediate files that don't belong in the project
([sessions.md, "Session scratchpad"](https://unpkg.com/command-code@1.96.1/dist/bundled/command-code-knowledge/reference/sessions.md)):

- reads and writes there need no prompt (explicit deny/ask rules still win);
- the path is in the system prompt and exported to shell commands as
  `$COMMANDCODE_SCRATCHPAD`;
- every sub-agent of the session sees the same directory, so agents hand
  results to each other by file name;
- after compaction a bounded, metadata-only manifest of the scratchpad is
  re-injected, so the model knows which working files still exist;
- a launch-time fork copies it; it is swept after 30 days and deleted with
  its session; if it can't be created safely the feature turns itself off.

Added in 1.0.0 ([CHANGELOG](https://unpkg.com/command-code@1.96.1/CHANGELOG.md)).
Vendor docs only; closed source, not read.

## Why it matters

Agents write throwaway scripts, notes and generated data constantly. In
Oxgraft they land in the workspace (polluting `git status` and risking a
commit) or in `/tmp`, which needs an approval and, under `workspace_write`,
isn't writable at all. Subagents (GRAFT-0026, 0176) have no shared place to
pass intermediate results. And after compaction the model forgets which
working files it made.

## Hypothesis

With an opt-in `scratchpad` on the eval tasks:

- files created in the workspace that are not part of the final diff
  (stray scripts, notes) drop by at least half;
- approval prompts per task do not rise;
- no write outside the scratchpad becomes prompt-free (test: a path that
  resolves outside it through `..` or a symlink still asks).

Reject if stray workspace files don't fall, or if models start putting
deliverables in the scratchpad (final diff missing files) on more than one
task in twenty.

## Implementation

Not started. Fail closed where Command Code fails open: the directory lives in
the user data dir, `0700`, created with a fresh name per session; if that
fails, the feature is off and the model is told so. Approval: a rule after
deny/ask that allows `read`/`write`/`edit` whose canonical path is inside the
scratchpad. Sandbox: added as a writable root for `workspace_write` (GRAFT-0025)
and named in the sandbox prompt (0147). Context: path in the system prompt; a
manifest (names and sizes, capped) in the compaction summary. Subagents get
the same path. Shell commands get it as `OXGRAFT_SCRATCHPAD`. No seam change
expected; check whether the compaction manifest needs one.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

## Decision

Pending.

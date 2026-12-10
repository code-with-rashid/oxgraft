---
id: GRAFT-0095
title: Private session files
kind: adopt
status: trial
seam: session
donor: codex
donor_version: ""
license: Apache-2.0
origin: clean-room
strategy: ""
opened: 2026-11-25
decided: ""
---

## Observation

Codex and Claude Code keep transcripts under the user's home with owner-only permissions.

## Why it matters

Session files contain prompts, file contents and command output, sometimes secrets; on shared machines a world-readable file leaks them.

## Hypothesis

Other local users can't read Oxgraft sessions.

## Implementation

`Session::save` sets the file to 0600 and the sessions folder to 0700 on Unix (ignored where the filesystem refuses chmod). Windows relies on the user profile's ACLs.

## Evaluation

Unit and end-to-end tests cover the behaviour (oxgraft-core `session_files_are_private` (Unix)). A comparative
evaluation against the `baseline` profile on agentic-arena tasks is pending (ROADMAP M4).

## Decision

Pending maintainer review.

## Review fix (iteration 582): no writes or chmod through planted links

A repository could ship `.oxgraft/sessions -> ~/somewhere` (or `.oxgraft ->
~`): every run wrote the session JSON, lock and undo backups there and
chmodded the target directory 0700, and a dangling `.oxgraft/.gitignore`
link passed `!exists()` so its target was created. All writes under
`.oxgraft/` now go through `session::prepare_state_dir` /
`prepare_state_file`, which refuse a symlink at `.oxgraft` or any directory
below it and at the file itself, create `.gitignore` with `create_new`, and
replace (never follow) a planted temp or backup file. `run`/`chat` fall back
to an ephemeral session with a warning; prune and the sandbox's placeholder
lock refuse. SPEC-0004 AC53; tests `planted_state_links_are_refused`,
`planted_oxgraft_symlinks_never_redirect_session_files`.

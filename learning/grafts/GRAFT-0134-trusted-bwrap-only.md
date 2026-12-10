---
id: GRAFT-0134
title: Use only a bwrap that the sandboxed command or user can't replace
kind: avoid
status: trial
seam: sandbox
donor: codex
donor_version: rust-v0.174.0
license: Apache-2.0
origin: clean-room
strategy: workspace_write
opened: 2026-12-08
decided: ""
---

## Observation

Codex resolves the system `bwrap` from PATH but skips candidates under the
working directory and any the current user can modify or replace through writes
the sandbox policy allows (checking the file and every ancestor, through
symlinks).
[bwrap.rs#L212-L340](https://github.com/openai/codex/blob/rust-v0.174.0/codex-rs/sandboxing/src/bwrap.rs#L212-L340),
commit 965ee845b1f11e32fd9e7e359bb8cfe13002234b. Before that fix, a `bwrap`
earlier on PATH was trusted as is.

## Why it matters

Oxgraft took the first `bwrap` on PATH (`find_in_path`). The sandbox is only as
strong as the program that builds it: a `bwrap` written into the workspace (by a
sandboxed command, or shipped in a cloned repo with `./bin` or `node_modules/.bin`
on PATH) or into a user-writable `~/.local/bin` runs *unconfined* as the
sandbox, so the next "sandboxed" command can do anything.

## Hypothesis

No sandboxed command can choose the program that confines the next one. Measured
by unit tests with fake `bwrap` executables; no change where bwrap is installed
by the system package manager.

## Implementation

`crates/oxgraft-tools/src/sandbox.rs` (strategy `workspace_write`, own code):
`bwrap_candidates` tries `/usr/bin/bwrap`, `/bin/bwrap`, then PATH;
`trusted_bwrap` rejects a relative entry, a path inside the workspace or any
writable root (canonical path or canonical-parent alias), and a file or any
ancestor directory not owned by root or group/world-writable; `pick_bwrap`
returns the first trusted one, or fails closed like a missing bwrap, naming the
skipped paths and why. The canonical path is executed. `oxgraft doctor` shows
the sandbox program (`OS sandbox works here (/usr/bin/bwrap)`).

"Owned by root and not group/world-writable" is stricter than "not writable by
the current user": a `bwrap` installed under a user-owned prefix (Homebrew on
Linux, `~/.local/bin`) is refused. That is deliberate (the user's own shell
startup files could replace it too) and is said in the error.

Spec: SPEC-0006 AC11. Tests: `bwrap_inside_the_workspace_is_rejected`,
`replaceable_bwrap_is_rejected`, `root_owned_system_binary_is_trusted`.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

Unit tests only; a security fix with no expected task-level effect.

## Decision

Pending maintainer review.

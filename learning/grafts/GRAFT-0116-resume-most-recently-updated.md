---
id: GRAFT-0116
title: "`last` means the most recently updated session, not the newest-started"
kind: avoid
status: trial
seam: session
donor: gemini-cli
donor_version: "v0.72.1"
license: Apache-2.0
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

Gemini CLI v0.72.1 changed `--resume latest` to pick the session updated most
recently rather than the one started most recently
([commit eecccfc](https://github.com/google-gemini/gemini-cli/commit/eecccfcd5aff25de5e78135ca20f7abe3f566955)).
Oxgraft sorted sessions by id, which starts with the start time, so after
resuming an older session, `--resume last`, chat `/resume`, `export`, `undo`
and `diff` went back to a session the user had left, and `prune` could delete
the session they had just been working in. Learned from the commit's
description only; no code was copied.

## Why it matters

"Continue where I left off" silently continued somewhere else, and pruning
could drop active work.

## Hypothesis

`last` always names the session the user touched last; no behaviour change
for users who never resume older sessions.

## Implementation

`Session` gets `updated` (Unix milliseconds, `#[serde(default)]`), stamped on
every `save`. `Session::list` and `Session::prune` share `by_recency`: sorted by
`updated`, falling back to the file's mtime for sessions saved before the
field existed, ties by id. SPEC-0004 AC3/AC16 and `docs/concepts/sessions-and-undo.md`
describe the new order. The `sessions` listing uses the same order.

## Evaluation

Unit test `most_recently_saved_session_comes_first` (oxgraft-core session.rs).

## Decision

Pending maintainer review.

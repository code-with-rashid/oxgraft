---
id: GRAFT-0221
title: Put an instruction file into the prompt once when two names reach the same file
kind: avoid
status: proposed
seam: context
donor: pi
donor_version: "v1.10.0"
license: MIT
origin: clean-room
strategy: ""
opened: 2026-12-12
decided: ""
---

## Observation

Pi 1.10.0, coding-agent CHANGELOG ("Fixed"): the same `AGENTS.md` was added to
the system prompt twice when the agent dir and an ancestor directory reached it
through a symlink or, on Windows, in different casing; it is now added once
([changelog](https://github.com/earendil-works/pi/blob/v1.10.0/packages/coding-agent/CHANGELOG.md),
[#13004](https://github.com/earendil-works/pi/issues/13004)). Only the changelog
was read; no code is taken, hence `clean-room`.

## Oxgraft today (verified 2026-12-12)

`prompt::project_instructions` (`crates/oxgraft-core/src/prompt.rs`) walks
`INSTRUCTION_FILES` and skips a name it has seen, but compares **names**, not
the files they resolve to. Reproduction: a git repository with
`AGENTS.md` ("Always run the MARKER-42 check.") and `CLAUDE.md -> AGENTS.md`;
`oxgraft run -m ollama/test "hi"` against a local fake OpenAI-compatible server
that saves the request body. The system prompt holds the text twice, as
`<file path="AGENTS.md">` and `<file path="CLAUDE.md">`. A symlinked
`CLAUDE.md` is a common way to serve Claude Code and other agents from one
file, so many repositories pay this on every request.

## Why it matters

Duplicated instructions cost tokens on every turn (up to the 40 000-character
cap), push other context out sooner on small local windows, and can read to a
model as two sources that both insist. Nothing is gained.

## Hypothesis

With the graft, a workspace whose instruction names resolve to one file sends
it once (by canonical path, case folded where the file system folds case), and
`@` imports that resolve to an already included file are skipped too. Measure:
system-prompt characters on the reproduction above (expect half the
instructions part), and no change on workspaces without links. Reject if any
workspace where the names are separate files loses one of them.

## Implementation

Seam `context`, prompt assembly in `oxgraft-core` (not a new strategy: a fix to
shared loading). Keep the first name in `INSTRUCTION_FILES` order as the
`<file path>` shown, and say in the block which other names point to it
(`<file path="AGENTS.md" also="CLAUDE.md">`) so the model knows both are
covered. Apply the same identity check to nested instructions
(`nested_instructions`) and to the pinned-prompt diff (GRAFT-0160).

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

Reproduction: see "Oxgraft today"; the fake server is a 15-line Python
`http.server` that answers one chat completion and writes the request to a file.

## Decision

Pending.

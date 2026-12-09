---
id: GRAFT-0206
title: Say so when a failed edit's new text is already in the file
kind: adopt
status: proposed
seam: edit_format
donor: opencode
donor_version: "v2.5.0"
license: MIT
origin: adapted
strategy: ""
opened: 2026-12-09
decided: ""
---

## Observation

OpenCode v2.5.0 adds one hint to a failed exact edit. If `oldString` is not
found but `newString` (at least 20 non-blank characters) is in the file after
Unicode-punctuation normalisation, the failure says "newString is already in
the file, so this edit may already be applied." Otherwise it shows the closest
lines. The hint quotes file contents, so OpenCode shows it only when a `read`
of that file would be allowed.
([edit.ts L209-L219](https://github.com/anomalyco/opencode/blob/v2.5.0/packages/core/src/tool/plugin/edit.ts#L209-L219),
[edit.ts L351-L362](https://github.com/anomalyco/opencode/blob/v2.5.0/packages/core/src/tool/plugin/edit.ts#L351-L362))

Aider (v0.86.2, Apache-2.0) does the same for SEARCH/REPLACE blocks: "Are you
sure you need this SEARCH/REPLACE block? The REPLACE lines are already in
{path}!"
([editblock_coder.py L108-L111](https://github.com/Aider-AI/aider/blob/v0.86.2/aider/coders/editblock_coder.py#L108-L111)).
Both donors' profiles list this as a strength (`learning/harnesses/opencode.md`,
`learning/harnesses/aider.md`).

Oxgraft at this commit (verified by reading): a failed edit returns
`edit failed, `{path}` unchanged: …` plus GRAFT-0035's "Closest match" lines
(`nearest_lines`, `crates/oxgraft-tools/src/files.rs`). Nothing checks whether
the replacement text is already there. Batched `edits` get no hint at all
(the probe is empty). The hashline format removes the hint.

## Why it matters

An edit is often sent twice: the model retries after a timeout, a resumed or
forked session replays its plan, a compaction summary says "next: change X"
after X was done, or parallel subagent work already made the change. The
model then sees "not found" plus lines that look like what it meant to write.
Typical next moves are to re-read the whole file, try a looser `old_string`,
or `write` the whole file again. Each costs a turn and tokens. The last can
overwrite other changes. A one-line "already applied" note lets the model
check and move on.

## Hypothesis

On tasks where an edit is replayed (a new eval task that resumes a session
after its edit turn, plus the `edit-*` tasks rerun with a forced duplicate
edit), with the hint:

- at least 50% fewer extra tool calls between the failed duplicate edit and
  the next different action;
- no more whole-file `write` calls after a failed edit;
- no change in pass rate on the existing `edit-*` tasks.

Reject if a false "already applied" (the new text was in the file, but the
edit had not been applied, e.g. a duplicated block) lowers the pass rate on
`edit-repeated-blocks`, or if the hint leaks a file the rules deny reading.

## Implementation

Not started. Seam: none changed (tool output text only).

- `crates/oxgraft-tools/src/files.rs`: on `NoMatch` for `old_string`/
  `new_string`, and for each failed entry of batched `edits`, check whether
  the new text (trimmed, at least 20 non-blank characters, not a substring of
  the old text) occurs in the file. Use exact matching first, then the
  GRAFT-0015 whitespace tolerance. If it does, append "the new text is
  already in `{path}` (line N); this edit may already have been applied.
  Read those lines before retrying." in place of the closest-match lines.
- For SEARCH/REPLACE and apply_patch, use the REPLACE side or the `+` lines
  of the failed hunk.
- Keep the `error_kind` `no_match` (GRAFT-0153); add the note to the text
  only, so the protocol doesn't change.
- Show the hint only where `read` of the path would be allowed without
  asking, as OpenCode does (no file contents behind a deny rule).
- Tests: a duplicate edit gets the note, with its line number. A replacement
  that is also in the old text gets no note. A short replacement (`}`) gets no
  note. Batched edits get it per failed entry. A read-denied path gets no note.

Adaptation is small, so attribution to OpenCode (MIT) goes in `NOTICE` if any
code is carried over. Otherwise record it as a clean reimplementation.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

## Decision

Pending maintainer review.

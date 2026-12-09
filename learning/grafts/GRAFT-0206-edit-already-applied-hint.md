---
id: GRAFT-0206
title: Say so when a failed edit's new text is already in the file
kind: adopt
status: trial
seam: edit_format
donor: opencode
donor_version: "v2.5.0"
license: MIT
origin: clean-room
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

Done in `crates/oxgraft-tools/src/files.rs` (the `edit` tool; no strategy,
no seam or protocol change, so `strategy` stays empty and every profile gets
it). SPEC-0002 AC97-AC99.

- `already_applied(file, old, new, path)`: when an edit fails with
  `no_match`, the note `The new text is already in `{path}` (line N); this
  edit may already have been applied. Read those lines before retrying.`
  replaces GRAFT-0035's closest-match lines. Said only when the new text
  (trimmed) has at least 20 non-blank characters, is not part of the old
  text, the old text is not in the file, and the new text occurs **exactly**
  in one to three places (lines listed). Unlike the plan above there is no
  whitespace (GRAFT-0015) or punctuation tolerance: the note never claims a
  change is there when it is not exactly there.
- Single `old_string` edits; batched `edits` now report every entry whose
  `old_string` is missing (not just the first), each with its own note;
  SEARCH/REPLACE blocks and apply_patch hunks use their REPLACE side / new
  lines (`edit_pairs`, a small parser in the tool, since tools may not
  depend on strategies). `error_kind` stays `no_match`.
- The hashline wrapper strips the note, as it strips the closest-match hint.
- Read-deny rules: the note gives line numbers only, and the edit tool only
  runs on a file the run has read or written (GRAFT-0028's read-before-edit
  guard in core), so a file the rules deny reading is refused before the
  tool runs. The e2e test `already_applied_note_never_reveals_a_read_denied_file`
  pins this (OpenCode gates the hint on read permission for the same reason).
- Origin: clean-room. No OpenCode or Aider code was carried over; the
  behaviour was rebuilt from the observation above, so nothing goes in
  `NOTICE`.
- Tests: `a_replayed_edit_says_it_looks_applied`,
  `no_applied_note_unless_the_new_text_is_exactly_there`,
  `batched_and_format_edits_get_the_applied_note` (oxgraft-tools) and the
  e2e test above.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

## Decision

Pending maintainer review.

## Review fix (iteration 604)

The note replaced the closest-match lines whenever the new text was anywhere
in the file, so when it was there for an unrelated reason (a sibling function
already had the body being copied) the model was told its edit "may already
have been applied" and lost the one hint that its old text was stale: the
case this record's reject criterion names. Of the two options (show both, or
give the note only where it fits) the second is the clearer one: a replay
puts the new text where the old text was, so the note is now given only when
the file line most like the old text (character-pair similarity of at least
one half) is in or next to a place holding the new text, or no line is that
similar; otherwise the closest-match lines around that line are shown
instead (SPEC-0002 AC106). Test: files
`hints::an_unrelated_copy_is_not_reported_as_applied`.

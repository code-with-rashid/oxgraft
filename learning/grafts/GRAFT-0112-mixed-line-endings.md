---
id: GRAFT-0112
title: Keep each line's own ending when editing mixed CRLF/LF files
kind: avoid
status: trial
seam: tools
donor: claude-code
donor_version: "v2.1.339"
license: proprietary
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

Claude Code 2.1.339 fixed its Edit tool rewriting the line endings of files
that mix CRLF and LF lines
([changelog](https://github.com/anthropics/claude-code/blob/v2.1.339/CHANGELOG.md)).
Oxgraft had the same bug: `edit` treated a file as CRLF if any line was, then
converted every `\n` to `\r\n` after the edit.

## Why it matters

A one-line edit turned into a whole-file diff of line-ending changes, noisy for
review and harmful in repos that keep some files (or generated sections) LF on
purpose.

## Hypothesis

Edits to mixed files touch only the edited lines; no regressions for pure CRLF
or pure LF files.

## Implementation

`files.rs` `restore_line_endings`: after the edit on `\n`-normalised text, lines
are matched to the original (common prefix/suffix, then an LCS over the middle,
bounded at 4M cells). Matched lines keep their own ending; new or changed lines
take their neighbours' ending when both agree, otherwise the file's majority
ending. Pure CRLF files behave as before; LF files are untouched.

## Evaluation

Unit test `edit_keeps_each_lines_ending_in_mixed_files` (oxgraft-tools), next to
`edit_preserves_crlf`. A comparative evaluation is not needed for a correctness fix.

## Decision

Pending maintainer review.

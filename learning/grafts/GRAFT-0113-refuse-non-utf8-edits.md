---
id: GRAFT-0113
title: Refuse to edit files that are not valid UTF-8
kind: avoid
status: trial
seam: tools
donor: claude-code
donor_version: "v2.1.333"
license: proprietary
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

Claude Code 2.1.333 stopped its edit tool from rewriting files it can't
round-trip, refusing them instead
([changelog](https://github.com/anthropics/claude-code/blob/v2.1.339/CHANGELOG.md),
2.1.333 entry). OpenCode v2.4.6 confirms the approach (#64868): its file
mutation layer refuses invalid UTF-8 with an `InvalidUtf8Error` and keeps a
UTF-8 BOM
([file-mutation.ts](https://github.com/anomalyco/opencode/blob/v2.4.6/packages/core/src/file-mutation.ts),
[edit.ts](https://github.com/anomalyco/opencode/blob/v2.4.6/packages/core/src/tool/plugin/edit.ts)).
OpenCode's code was not copied (its policy would allow adapting; this record is
clean-room because the primary donor is closed source).

Oxgraft decoded files with `String::from_utf8_lossy`, so editing one line of a
Latin-1 or Shift-JIS file silently replaced every non-ASCII byte in the whole
file with U+FFFD. The binary check only looks for NUL bytes.

## Why it matters

Silent, whole-file data loss that the diff in the tool result doesn't show.

## Hypothesis

No more lossy rewrites; the model is told to use bash for such files, at the
cost of one extra turn in those rare cases.

## Implementation

`files.rs`: `edit` (every input form: edit-format string, including
`apply_patch`, `old_string`/`new_string`, and batched `edits`) decodes with
`String::from_utf8` and refuses with "`<path>` is not valid UTF-8; not edited
(use bash for non-UTF-8 files)". `write` refuses only when it would be lossy:
the existing file is not valid UTF-8 and the new content contains U+FFFD (what
`read` showed for the invalid bytes); other overwrites still work. `read` still
shows such files (lossily) and adds a note saying so and that `edit` won't
change them. A UTF-8 BOM is valid UTF-8 and round-trips.

## Evaluation

Unit test `non_utf8_files_are_refused_not_mangled` (oxgraft-tools). A comparative
evaluation is not needed for a data-safety fix.

## Decision

Pending maintainer review.

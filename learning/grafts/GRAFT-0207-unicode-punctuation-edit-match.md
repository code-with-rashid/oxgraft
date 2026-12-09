---
id: GRAFT-0207
title: Match typographic quotes, dashes and odd spaces when an edit is otherwise not found
kind: adopt
status: trial
seam: edit_format
donor: codex
donor_version: "rust-v0.175.0"
license: Apache-2.0
origin: adapted
strategy: ""
opened: 2026-12-09
decided: ""
---

## Observation

Codex's `apply_patch` looks for context lines in tiers. The last tier maps
Unicode dashes (U+2010–2015, U+2212), curly single and double quotes
(U+2018–201F) and non-breaking or other odd spaces (U+00A0, U+2002–200A,
U+202F, U+205F, U+3000) to ASCII on both sides before comparing.
([seek_sequence.rs L68-L102](https://github.com/openai/codex/blob/rust-v0.175.0/codex-rs/apply-patch/src/seek_sequence.rs#L68-L102))

OpenCode v2.5.0 cut its edit matcher to three tiers. The second is this
normalisation, done one character for one character so offsets into the
original still hold. Only the matched region is replaced. The tool
description tells the model about it.
([edit.ts L43-L48, L181-L185, L299](https://github.com/anomalyco/opencode/blob/v2.5.0/packages/core/src/tool/plugin/edit.ts#L43-L48))
Pi's edit tool also falls back to "smart quotes" matching (profile:
`learning/harnesses/pi.md`). vtcode's matcher tolerates Unicode punctuation
(`learning/harnesses/vtcode.md`).

Oxgraft at this commit (verified by reading and grepping
`crates/oxgraft-strategies/src/edit/` and `crates/oxgraft-tools/src/files.rs`):
`old_string` matches exactly, then with whitespace tolerance (GRAFT-0015/0086).
apply_patch compares context lines with `trim_end` and `trim`. No tier
normalises punctuation. A file holding `“` or `—` in a docstring, comment,
README or i18n string fails every edit whose `old_string` was typed with
ASCII.

## Why it matters

Models often write ASCII quotes and dashes when they copy typographic text
back. Three donors added this tier independently, which suggests they hit it
in practice. We have not measured it yet. Such text is common in Markdown
docs, user-facing strings and comments pasted from word processors. The edit then
fails with "not found". The closest-match hint shows a line that looks the
same to the model, so it often fails again the same way, and then falls back
to rewriting the whole file. That costs tokens and can overwrite other
changes.

## Hypothesis

On a new eval task `edit-typographic-text` (Markdown and Python files with
curly quotes, en/em dashes and NBSP, plus edits written in ASCII), and on
the existing `edit-*` tasks:

- first-try edit success on the new task rises by at least 30 points, with
  fewer whole-file `write` fallbacks;
- unchanged pass rate and token use on the existing `edit-*` tasks.

Reject if any task ends with typographic characters silently changed outside
the lines the model meant to change, or if the tier produces an ambiguous
match that is applied anyway.

## Implementation

No new strategy and no seam change: a last matching tier in the existing
matchers, so `strategy` stays empty and every profile gets it.
SPEC-0002 AC100-AC101.

- The character table (one char for one: U+2010-2015 and U+2212 to `-`,
  U+2018-201B to `'`, U+201C-201F to `"`, U+00A0, U+2002-200A, U+202F,
  U+205F, U+3000 to a space) is adapted from codex
  `codex-rs/apply-patch/src/seek_sequence.rs` at rust-v0.175.0; attribution
  goes in `NOTICE`. It lives twice, since tools may not depend on strategies:
  `crates/oxgraft-strategies/src/edit/typographic.rs` (`plain`,
  `lines_eq`, `contains`, `replace_unique`) and
  `crates/oxgraft-tools/src/files.rs` (`plain_punctuation`,
  `typographic_span`).
- `edit` tool: an `old_string` (single, after exact and GRAFT-0086
  whitespace matching) or a batched `edits` entry that is not found is
  searched in the normalised file; char offsets map back to the original
  bytes. Exactly one place (overlapping matches count; `replace_all` does
  not widen it) is replaced; otherwise the edit fails as before (not found).
  The result says "matched after treating typographic quotes/dashes/spaces
  as ASCII; your new text was inserted as given". CRLF files go through the
  GRAFT-0112 path unchanged.
- `search_replace` and `search_replace_tolerant` (as tier 4) use
  `replace_unique`; `apply_patch` reruns its context search (and `@@`
  anchor) with normalised line comparison when the exact pass and the
  blank-line retry find nothing; only a unique match applies. Hashline is
  line-addressed and unchanged.
- Deviation from the plan above: the new text is inserted **as given**
  (as codex and OpenCode do), not merged line by line with the file's own
  characters. Nothing outside the matched span changes, but inside it a
  context line the model retyped in ASCII takes the ASCII spelling. Keeping
  the file's characters on unchanged lines is a possible follow-up if the
  eval shows it matters.
- Eval task `evals/tasks/edit-typographic-text` (Markdown guide and Python
  strings with curly quotes, en/em dashes, NBSP and narrow NBSP; ASCII
  edits in the mock; the check compares the changed line with punctuation
  read as ASCII and every other line byte for byte). Smoke eval passes on
  default, baseline, tolerant and hashline.
- Tests: `typographic::tests::*`,
  `search_replace::tests::typographic_punctuation_matches_as_ascii`,
  `tolerant::tests::typographic_punctuation_is_the_last_tier`,
  `apply_patch::tests::typographic_context_matches_as_ascii`
  (oxgraft-strategies); `old_string_matches_typographic_punctuation_as_ascii`,
  `ambiguous_typographic_matches_are_refused` (oxgraft-tools).

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

## Decision

Pending maintainer review.

## Review fix (iteration 601)

Two ways the typographic tier edited text it should not have. (1) The
whitespace tier returned the same `None` for "no match" and "ambiguous", so an
`old_string` matching two indented ASCII places fell through and the
typographic tier edited a third, curly-quoted one; it now returns
found/ambiguous/not found and an ambiguous match fails `ambiguous_match`
(SPEC-0002 AC102). (2) A replayed "use proper quotes and add a line" edit
matched its own typographised result and added the line twice; every
typographic call site (`old_string`, batched `edits`, SEARCH/REPLACE,
`apply_patch`) now refuses a match where the file already reads as the new
text around it, so the edit fails as not found and GRAFT-0206's note fires
(SPEC-0002 AC103). Tests: files
`whitespace_ambiguity_does_not_fall_through_to_typographic`,
`a_replayed_typographic_edit_is_not_applied_twice`; typographic
`a_replayed_edit_does_not_match`; apply_patch
`a_replayed_typographic_hunk_is_not_applied_twice`.

## Review fix (iteration 602)

On a typographic match, `apply_patch` spliced the hunk's new lines as the
model wrote them, context included, so lines the patch marked unchanged lost
their curly quotes, dashes or NBSPs (and, in the exact tier, their trailing
whitespace). Each hunk now remembers which new lines are context and takes
those from the file at the matched place; only `+` lines go in as given
(SPEC-0002 AC104). Test: `apply_patch::tests::context_lines_keep_the_files_text`.

## Review fix (iteration 603)

Every failing edit built an ASCII copy of the file plus a `Vec<usize>` with one
entry per byte (about 9n bytes; 124 of 174 ms on a 10 MB file), even for pure
ASCII text and old text, where the answer is already known. The tier now
returns at once when neither side has a mapped character, reads an ASCII file
in place, builds the ASCII copy once per call (once per batch, not per entry)
and maps spans back by walking the file (SPEC-0002 AC105). Tests: files
`no_match_edit_on_a_large_file_is_fast`; typographic
`spans_map_back_without_an_offset_table`.

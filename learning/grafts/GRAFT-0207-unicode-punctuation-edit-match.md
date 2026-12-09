---
id: GRAFT-0207
title: Match typographic quotes, dashes and odd spaces when an edit is otherwise not found
kind: adopt
status: proposed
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

Not started. Seam: none changed. It goes into the existing tolerant
matchers.

- A shared `normalise_punctuation(char) -> char` in `oxgraft-strategies`
  (one char to one char, the codex/OpenCode table), with tests.
- `edit` with `old_string`: after exact and whitespace-tolerant matching
  fail, search the normalised file for the normalised `old_string`. Map the
  char offsets back to the original bytes. A unique match is replaced, as are
  all matches with `replace_all`. Ambiguity fails as today.
- To keep the file's own characters, lines of `new_string` that equal (after
  normalisation) the matching line of `old_string` keep the original file
  line. Only lines the model changed take the model's text. The result says
  "matched after treating typographic quotes/dashes/spaces as ASCII".
- `search_replace` and `search_replace_tolerant` use the same last tier.
  `apply_patch` adds it as a final pass of its context search, as codex does.
- Hashline (GRAFT-0172) is line-addressed and is not affected.
- Tests: success for each character class. A unique match only, and
  ambiguous normalised matches fail. Unchanged context keeps `“”—`. Byte
  offsets stay correct with multi-byte characters before the match. CRLF
  files go through the GRAFT-0112 path.

Attribution: codex (Apache-2.0) in `NOTICE` for the character table if it is
copied.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

## Decision

Pending maintainer review.

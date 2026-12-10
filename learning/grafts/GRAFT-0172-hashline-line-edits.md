---
id: GRAFT-0172
title: Line-number edits pinned to a snapshot tag, with a seen-line guard
kind: adopt
status: trial
seam: edit_format
donor: oh-my-pi
donor_version: "v19.4.9"
license: MIT
origin: clean-room
strategy: hashline
opened: 2026-12-08
decided: ""
---

## Observation

oh-my-pi's default `edit` mode, **hashline**, at v19.4.9: `read`/`grep` output
carries line numbers and a 4-hex per-file snapshot tag; an edit names
`[PATH#TAG]` and line-addressed operations (replace a range, insert
before/after a line, remove, move, replace a syntax block). New text is given
as `+` rows, so the model never retypes the old text. A stale tag is mapped
across the snapshots the store kept when unchanged runs prove a unique safe
result, and refused otherwise with the moved/changed anchors shown. A
**seen-line guard** (default since
[760d5df](https://github.com/can1357/oh-my-pi/commit/760d5dfdee)) refuses edits
touching lines that were not displayed in full and reveals them in the reply.
Sources: [docs/tools/edit.md](https://github.com/can1357/oh-my-pi/blob/v19.4.9/docs/tools/edit.md),
[hashline prompt](https://github.com/can1357/oh-my-pi/blob/v19.4.9/crates/edit/prompts/hashline.md),
[README §11](https://github.com/can1357/oh-my-pi/blob/v19.4.9/README.md#11--hashline-edit-by-content-hash);
summary in `learning/harnesses/oh-my-pi.md` (row edit_format). The donor claims
−61% output tokens on Grok 4 Fast; we have not reproduced it.

## Why it matters

Search/replace makes the model copy old text exactly: whitespace slips,
look-alike blocks (ambiguous matches) and long anchors cost failed edits and
output tokens. Line numbers are short and unambiguous, but on their own they
are dangerous: after any change the numbers shift, and a model can "edit" a
line it never saw. The tag and the seen-line guard make line numbers safe.

## Hypothesis

`hashline` vs `default` with a real model, on the edit tasks
(`edit-large-file`, `edit-whitespace-traps`, `edit-repeated-blocks`,
`edit-multi-hunk`, `rename-across-files`): fewer output tokens per task and no
more failed edits, at the same pass rate. Watch `stale_file` and `not_read`
counts: if models keep sending old tags or unseen lines the format costs
turns. The donor's own notes say the custom grammar needs recovery for model
slips, so this must be **benchmarked first**; it stays a trial until then.

## Implementation

Strategy `hashline` (`crates/oxgraft-strategies/src/edit/hashline.rs`), profile
`profiles/hashline.toml` (differs from `default` only in `edit_format`).

- Grammar (simpler than the donor's): first line `@1a2b` (or `tag: @1a2b`),
  then `replace N[-M]`, `delete N[-M]`, `insert before N`, `insert after N`;
  new text on `+` lines. All numbers refer to the tagged content; operations
  apply together; overlaps are malformed. No block/move/register operations.
- `EditFormat::apply` checks the tag against the content it is given and
  applies the operations, so the format fails closed on its own.
- The tag in `read` output and the seen-line guard need state across tool
  calls, which the edit_format seam does not carry. Rather than change the
  seam, the module provides `wrap_tools`, thin wrappers around the built-in
  `read`, `write` and `edit` (the `Tool` trait is in `oxgraft-seams`, so the
  strategies crate's layering is unchanged); the CLI installs them when the
  profile's edit format is `hashline`. No change to `oxgraft-core` or
  `oxgraft-seams`. The wrappers: add `tag: @xxxx` to `read` output and record
  which lines were shown exactly as they are in the file (clipped, cut or
  elided lines are not); refuse an earlier tag (`stale_file`, saying whether
  the model's own edit or a change on disk made it old), an unknown tag
  (`malformed_edit`), content that no longer matches the latest tag
  (`stale_file`), an untagged file (`not_read`) and edits touching unseen
  lines (`not_read`, showing up to 200 of them, which then count as seen);
  reply to a successful edit with the new tag and the changed lines' new
  numbers; keep the tag current after `write` and `old_string` edits.
- Not grafted: stale-tag remapping across kept snapshots (we fail closed and
  ask for a re-read), tree-sitter block ops, move/cut registers, the no-op
  repeat counter, constrained decoding. `grep` hits do not count as seen
  (core already requires a `read` before an edit).
- Known limits: the tag is 16 bits, so an old tag that collides with the new
  one (1 in 65,536 per change) is not caught as stale; read-only subagents
  share the wrappers, so lines a subagent read count as seen; lines seen
  before a compaction still count after it; tags don't survive `--resume`
  (the first line edit asks for a read).
- Spec: SPEC-0002 AC51–AC56. Tests: `edit::hashline::tests` (format, stale,
  unseen, refresh) and `hashline_profile_edits_by_line_number_and_tag` (e2e
  with the real tools). Eval tasks `edit-repeated-blocks` and
  `edit-multi-hunk` (their `mock.json` uses hashline edits; `mock_profiles`
  keeps mock runs to this profile); the smoke test now also runs every task
  with `hashline`.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

Not run with a real model yet. To run:

```sh
node scripts/eval.mjs --profiles baseline,default,hashline --graft hashline \
  --tasks edit-large-file,edit-whitespace-traps,edit-repeated-blocks,edit-multi-hunk,rename-across-files \
  --model sonnet --repeat 3
```

## Decision

Pending: benchmark first.

## Review fix (iteration 275)

A refused edit could reveal 200 lines of up to 2,000 characters each, about
400 KB in one tool result, ignoring `max_output_chars` (core doesn't cap tool
results; the tools do). The reveal now also stops at the output budget (less
room for the message); lines not shown stay unseen and the reply counts them
("N more unseen lines not shown (output limit)"). SPEC-0002 AC66; test
`revealed_lines_stay_within_the_output_limit`.

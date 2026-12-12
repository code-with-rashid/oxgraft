---
id: GRAFT-0221
title: Put an instruction file into the prompt once when two names reach the same file
kind: avoid
status: trial
seam: context
donor: pi
donor_version: "v1.10.0"
license: MIT
origin: clean-room
strategy: ""  # none: shared prompt assembly (prompt.rs), always on; no seam, no flag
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

Trial, iteration 942 (SPEC-0003 AC182-AC184). Clean-room: only pi's
changelog entry was read (pi's policy is `adapt`, but no code was looked at,
so origin stays `clean-room`). Prompt assembly in `oxgraft-core/src/prompt.rs`,
as the record proposed; no seam or strategy change.

- **Identity, not name** (`file_identity`): device and inode on Unix (so a
  symlink, a hard link, or another case on a case-insensitive file system
  is the same file), elsewhere the canonical path, lower-cased on Windows.
  Not run on Windows or macOS.
- **Root files** (`project_instructions`): a name in `INSTRUCTION_FILES`
  that reaches a file already put in is skipped, and its name is added to
  the first block's tag: `<file path="AGENTS.md" also="CLAUDE.md">` (also
  `also="CLAUDE.md, GEMINI.md"`). The first name in list order is kept, as
  proposed.
- **Imports**: an `@` import whose target is a file already put in under
  another name adds nothing (`@docs/link.md` with `docs/link.md ->
  rules.md` after `@docs/rules.md`). The common `CLAUDE.md` holding only
  `@AGENTS.md` was already sent once (imports were deduplicated by name)
  and gets no `also`, so its prompt is unchanged.
- **Nested instructions** (`nested_instructions`): shown once per run per
  file, whatever names reach it (the run's set now holds identities), and
  not at all when the file is one of the root instruction files, which the
  system prompt already holds (`pkg/AGENTS.md -> ../AGENTS.md`).
- **Pinned prompt diff** (GRAFT-0160): `instruction_update` reads a tag
  with `also` as its file (`file_tag_name`); the snapshot it diffs comes
  from `project_instructions`, so it is deduplicated too.

**On by default, no profile or setting (why).** Repo practice: a prompt
change that is a behaviour choice goes behind a setting (`pin_system_prompt`,
GRAFT-0160, "not a correctness bug, only a cache cost") or a profile, and
must be evaluated before it becomes a default. This one is a correctness
fix of an existing rule rather than a choice: `project_instructions` already
promised "skipping duplicates" and did so by name, which misses links; the
same bytes sent twice carry no information, and there is nothing to compare
against in an evaluation except a duplicate. Workspaces whose names are
separate files get a byte-identical prompt (tested), so the default
benchmark set is unaffected; only workspaces with linked names change, and
only by losing the duplicate and gaining the `also` attribute. GRAFT-0107
(local instruction files, symlink check) changed prompt assembly the same
way, unconditionally, as a `trial`. If the maintainer prefers the `also`
attribute itself (a new piece of prompt text) behind a setting, it is one
`if` in `project_instructions`.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

Reproduction: see "Oxgraft today"; the fake server is a 15-line Python
`http.server` that answers one chat completion and writes the request to a file.

Tests: `a_file_reached_by_two_names_goes_in_once` (symlink, hard link,
aliased import, separate identical files kept byte for byte),
`nested_instructions_are_shown_once_per_file`,
`instruction_update_reads_tags_with_also` (prompt.rs; the first two Unix
only), and the record's reproduction end to end,
`a_symlinked_claude_md_is_sent_once` (`first_run_repros.rs`: a git repository
with `CLAUDE.md -> AGENTS.md`, `oxgraft run -m ollama/test`, the fake server's
saved request): `MARKER-42` once, under `<file path="AGENTS.md"
also="CLAUDE.md">`. Before, the system prompt held it twice. Existing prompt
tests unchanged and passing. No eval run yet; the hypothesis' measurement
(half the instruction characters on the reproduction) holds by construction.

## Decision

Open. Question for a maintainer: keep the `also="…"` attribute (tells the
model that `CLAUDE.md` is covered too) or send the bare tag?

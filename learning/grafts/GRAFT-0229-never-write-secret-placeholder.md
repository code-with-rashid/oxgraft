---
id: GRAFT-0229
title: Never write a secret placeholder over the secret it hides
kind: avoid
status: trial
seam: tools
donor: crush
donor_version: "v1.1.0"
license: FSL-1.1-MIT
origin: clean-room
strategy: ""  # none: write/edit tools (oxgraft-tools files.rs), always on; no seam, no flag
opened: 2026-12-22
decided: ""
---

## Observation

Two donors guard the same failure, found in the 2026-12-22 watch round.

**Crush** v1.1.0 turns on secret redaction by default. Each hidden value becomes
`[REDACTED:<kind>#<id>]`, where the id stands for the value and is salted
each time Crush starts. When the model copies a placeholder into `write`,
`edit` or `multiedit`, Crush puts the real value back. These tools refuse a
placeholder that stands for no secret in the file being changed, "so a file
can't lose its secrets by accident"
([secret redaction docs at v1.1.0](https://github.com/charmbracelet/crush/blob/v1.1.0/docs/advanced/08-secret-redaction.md),
[f58b9be](https://github.com/charmbracelet/crush/commit/f58b9be115548552078de30ef52c0834a3612200),
[954d1d8](https://github.com/charmbracelet/crush/commit/954d1d800689fca8b01bcba0ae091eee096a697c)).
Crush is FSL-1.1-MIT, so this is clean-room: we read the docs and commit
subjects only and opened no source.

**VT Code** (0.193.0, Apache-2.0, policy `adapt`) redacts secrets in tool
output as `[REDACTED_SECRET]`. In session `20261202T131652Z` the model copied
that marker from redacted output into an edit and it reached `tests.rs` on
disk, breaking compilation. Since
[a2265ba](https://github.com/vinhnx/vtcode/commit/a2265bfac) `apply_patch`
rejects, **before any mutation**, added lines that contain a bare marker
outside quotes or comments; quoted or comment markers, deleting a marker, and
prose paths stay allowed;
[77516dd](https://github.com/vinhnx/vtcode/commit/77516dd16) extends the scan
to dereference lines. Behaviour taken from commit messages; no code ported.

## Oxgraft today (verified 2026-12-22)

Oxgraft masks known secret values (GRAFT-0145, `crates/oxgraft-core/src/secrets.rs`
`PLACEHOLDER`) with a plain `<secret-hidden>`, including in `read` output, but
`write` and `edit` never look for it. **Verified** with a debug build and a
scripted `mock:` run:

1. `settings.toml` holds `api_key = "e2e-secret-value-123"` and
   `E2E_DEMO_API_KEY` is set to the same value.
2. The model reads the file and sees `api_key = "<secret-hidden>"`.
3. It writes the file back with one other line changed.
4. The write succeeds, and the file on disk now holds the literal
   `<secret-hidden>`. The key is gone.

With exact-match edits, old text containing the placeholder fails to match,
which is safe but produces a confusing "not found" instead of saying why.

## Why it matters

When a model edits a config file, it often rewrites the whole file with
`write`. If the file holds a key the session masks, that rewrite silently
destroys the key. The user finds out later, when the key fails, and git
can't restore it because files with secrets are usually not committed.
Masking protects the transcript, but here it costs the user's data.

## Hypothesis

No tool that writes files puts a secret placeholder on disk in place of a
real secret. Tests check each step:

- `write` and `edit` refuse new content that contains `<secret-hidden>`
  when the file being changed holds a known secret (more placeholders in
  the new content than in the old). The error says the text came from masked
  output and tells the model to edit around the hidden value with `edit`
  and leave it untouched; the file is left untouched.
- An `edit` whose `old` text contains the placeholder gets the same
  explanation instead of "not found".
- Content without the placeholder is written byte for byte as before.
- A file that already holds the literal text `<secret-hidden>` (docs,
  Oxgraft's own tests) can still be edited.

Reject this graft if the eval suite shows any change in pass rate. A guard
that only refuses can't make a correct edit fail unless the placeholder is in
it.

Crush's fuller version gives each value its own placeholder and restores the
real value on write. That needs ids that are stable within a session and
can't be reversed. Leave it as a follow-up and evaluate it only if the
refusal makes models give up on real tasks.

## Implementation

Trial, being implemented as iteration 947 (SPEC-0002 AC141), always on: no
strategy, no flag. The plan: the check belongs where `write` and `edit`
(`files.rs`) already have the session's known secret values (`ToolContext`
masking, `oxgraft-seams/src/tool.rs`), using the one `PLACEHOLDER`
definition; if exposing it needs a seam change, write an ADR first. Tests
cite this graft and GRAFT-0145.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

A safety guard: unit and `mock:` e2e tests (masked `.env`, model rewrites
it) are the evidence. Run the default eval suite once to show nothing
regresses.

## Decision

Pending.

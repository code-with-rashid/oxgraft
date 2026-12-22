---
id: GRAFT-0228
title: Read-only auto-allow parses bundled short flags and abbreviated long options
kind: avoid
status: trial
seam: approval
donor: letta-code
donor_version: "v0.34.111"
license: Apache-2.0
origin: clean-room
strategy: "inert_reads"
opened: 2026-12-22
decided: ""
---

## Observation

Letta Code v0.34.111 tightened its read-only shell safe list after finding that
write flags slipped through ([b985d71](https://github.com/letta-ai/letta-code/commit/b985d716),
"require approval for sed, sort, tree, xxd, and yq write flags"). The new
[read-only-command-flags.ts](https://github.com/letta-ai/letta-code/blob/v0.34.111/src/permissions/read-only-command-flags.ts)
checks a denied short flag anywhere inside a bundle (`-uo` contains `o`) and
treats a long option as denied when it is an unambiguous GNU prefix of a denied
one (`--out=f` matches `--output`). It also denies `tree -o/-R`, `yq -i`,
`xxd -r` or a second positional (output file), `less -o/-O/--log-file/+cmd`,
and parses sed scripts against a whitelist. Tests in
[read-only-shell-flags.test.ts](https://github.com/letta-ai/letta-code/blob/v0.34.111/src/permissions/read-only-shell-flags.test.ts).
We used this as a behaviour reference only; the strategy will be written from
the behaviour, not ported.

## Why it matters

Oxgraft's `inert_reads` (GRAFT-0047, profile `fewer-prompts`) auto-allows a
single read-only command unless an argument "looks mutating". Its check in
`crates/oxgraft-strategies/src/approval/inert.rs` only matches `-o` at the
start of an argument and `--output` in full, so by reading the code:

- `sort -uo notes.txt notes.txt` (bundled `o`) is judged inert and runs
  without a prompt, overwriting a file;
- `sort --out=notes.txt x` (GNU accepts the abbreviation) is judged inert;
- `tree -no out.txt` likewise (bundled `o`).

`verify_gate.rs` already treats bundles correctly for `sort` (`short(t, 'o')`)
but not abbreviations, so the two read-only judges disagree. A read-only
auto-allow that can write is a fail-open approval bug.

## Hypothesis

`inert_reads` never auto-allows a command that GNU coreutils/tree would execute
as a write. Measured by unit tests: every case above, plus `--outp=`, `-zo`,
`--compress-prog=`, returns `Ask`; existing allow cases (`sort -u f`,
`sort -n -r f`, `tree -L 2`) still return `Allow`. No change to eval pass rate
or prompts on read-only tasks (fewer-prompts profile).

## Implementation

Trial, iteration 943 (SPEC-0002 AC139, amends AC8): fixed inside the existing
`inert_reads` strategy (trial, profile `fewer-prompts`; GRAFT-0047). Options
are read after quote removal, GNU abbreviations of `--output` and
`--compress-program` count, and `sort`/`tree` short-option clusters are read
letter by letter (`tree -R` too). Test: `recognises_inert_commands`. The plan
below is what the record proposed.

Fix in the existing `inert_reads` strategy (it is in trial, not default):
replace the ad hoc `mutating` closure with a per-command table of denied short
letters and denied long names; a token denies when it is a short bundle
(`-x…`, not `--`) containing a denied letter, or a `--name[=…]` whose `name` is
a prefix (length > 2) of a denied long name. Share the table with
`verify_gate.rs`'s read-only check so the two cannot drift. Tests cite this
graft and GRAFT-0047.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

Unit tests are the primary evidence (safety fix); run `fewer-prompts` on the
eval set to confirm no new prompts on read-only tasks.

## Decision

Pending.

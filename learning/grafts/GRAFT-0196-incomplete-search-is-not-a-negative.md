---
id: GRAFT-0196
title: A search or command cut short is never reported as a clean negative
kind: avoid
status: trial
seam: tools
donor: claude-code
donor_version: "v2.1.340"
license: proprietary
origin: clean-room
strategy: ""
opened: 2026-12-09
decided: ""
---

## Observation

Claude Code 2.1.340: "Fixed a `grep` or `diff` that was killed being reported
as 'No matches found' or 'Files differ'"
([CHANGELOG at v2.1.340](https://github.com/anthropics/claude-code/blob/v2.1.340/CHANGELOG.md)).
Policy `reference`: changelog only. The failure: an exit status was read by
the command's documented meaning (grep 1 = no match, diff 1 = differ) when the
process had in fact been killed, so the model got a confident, wrong negative.
2.1.334 fixed the opposite case (`LC_ALL=C grep` with no match reported as a
failure).

## Why it matters

A false "no matches" is worse than an error: the model concludes a symbol,
caller or config key doesn't exist, and writes a duplicate or skips a fix.

Oxgraft (code read at this commit):

- `grep` (`crates/oxgraft-tools/src/search.rs`, `Grep::run`) skips, without a
  word, files over 5 MB, files it cannot read (`let Ok(bytes) = … else {
  continue }`, e.g. permission denied), and directory entries the walker fails
  on (`filter_map(Result::ok)`), then answers `no matches for <pattern>` when
  nothing matched in what it did read. Binary files are also skipped silently,
  as `grep -I` does, which is expected.
- `bash` (`crates/oxgraft-tools/src/bash.rs`) reports a command ended by a
  signal as `exit code: signal`, without the signal; and a command killed
  inside a shell pipeline or script shows only the shell's `128+N` status
  (`exit code: 137`), with nothing saying that output may be incomplete.

## Hypothesis

With the change, `grep` ends a result (hits or none) with one line such as
`(skipped 2 files over 5 MB, 1 unreadable: search incomplete)` naming up to
three paths, and says `no matches in the files searched` rather than a flat
`no matches` when anything was skipped; `bash` reports `killed by signal 9
(SIGKILL); output may be incomplete` for a signal exit, and adds `(128+9:
probably killed by SIGKILL)` to a shell status of 129–159 when the output
doesn't already explain it. Measured by unit tests: an unreadable file and a
6 MB file holding the only match yield the note and not a plain `no matches`;
a search with nothing skipped prints exactly what it prints today; `kill -9 $$`
in `bash` names SIGKILL. Reject if the note appears on a clean checkout of this
repository for `grep` over the workspace (it should not: nothing there is
over 5 MB or unreadable).

## Implementation

Not a strategy: an output fix to two built-in tools (`seam: tools`, like
GRAFT-0114 and GRAFT-0189). Default on. Counters in `Grep::run` for each skip
reason; `std::os::unix::process::ExitStatusExt::signal` in `bash.rs` for the
signal name. The typed `error_kind` (GRAFT-0153) is unchanged: an incomplete
search is not an error.

Done (iteration 398, SPEC-0002 AC85-AC88). Output changes are additive; a
search that skipped nothing and a normal exit status print exactly what they
did before.

- `grep` (`search.rs`): a `Skipped` counter for files over 5 MB, files
  `std::fs::read` fails on, and walk errors that carry an I/O error (errors in
  ignore files don't); binary files are not counted. With any skip, a final
  line `(search incomplete: skipped 1 file over 5 MB, 1 unreadable file:
  big.log; secret.txt)` (up to three paths, `; …` past that) follows the hits
  or the `… N more matches` line, outside the output cap, and a search with no
  hits says `no matches for <pattern> in the files searched`.
- `bash` (`bash.rs`, `exit_description`): a signal exit reads `exit code:
  signal 9 (SIGKILL): killed, output may be incomplete`; a status of 129-159
  reads `exit code: 137 (128+9: probably killed by SIGKILL; output may be
  incomplete)`. Names only for signals numbered alike on Linux and macOS
  (otherwise `signal N`). The `exit code:` prefix is kept, so the
  verification gate's check is unchanged. The proposal's "unless the output
  already explains it" condition was dropped: the note is one parenthetical
  and says "probably".
- Tests: `grep_says_when_files_were_skipped` (a 6 MB file holding the only
  match; a clean search unchanged; an unreadable file where not root; note
  wording), `a_killed_command_names_the_signal` (`kill -9 $$`, `exit 137`,
  `exit 150`, `exit 128`). A clean checkout of this repository has no file
  over 5 MB, so a workspace grep prints no note.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

## Decision

Pending.

## Review fix (iteration 410)

A 129-159 status was read as "probably killed by" a signal on Windows too,
where there are no signals and such a status is just a number; the reading
is now Unix-only (the earlier test already ran its signal half on Unix
only) (SPEC-0002 AC89). The doc comment of `saved_note` had drifted onto
`exit_description` and is back in place. Test:
`a_killed_command_names_the_signal`.

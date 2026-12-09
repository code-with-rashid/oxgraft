---
id: GRAFT-0195
title: Risk rails ask before commands that signal processes beyond the command's own
kind: avoid
status: proposed
seam: approval
donor: claude-code
donor_version: "v2.1.340"
license: proprietary
origin: clean-room
strategy: ""
opened: 2026-12-09
decided: ""
---

## Observation

Claude Code 2.1.340: "Fixed `pkill` and `kill` commands that Claude runs
sometimes crashing the desktop app or ending their own session"
([CHANGELOG at v2.1.340](https://github.com/anthropics/claude-code/blob/v2.1.340/CHANGELOG.md)).
Policy `reference`: the changelog does not say how it was fixed. The failure
itself is the lesson: an agent cleaning up "stray" processes (`pkill -f node`,
`pkill python`, `killall cargo`, `kill $(pgrep -f server)`) matches the
harness, its language servers or the user's own programs.

## Why it matters

Oxgraft's rails (`crates/oxgraft-strategies/src/approval/rails.rs`, GRAFT-0042,
GRAFT-0190) turn an allow into a fresh ask for deletes, disk writes,
fetch-to-exec, network fetchers, encoded PowerShell, privilege escalation and
fork bombs. They have no rule for process signalling (code read at this
commit: no `kill`, `pkill`, `killall`, `taskkill` or `Stop-Process` in
`rails.rs` or `targets.rs`). So under a rule such as `bash: kill *`, in an
auto mode, or with `--yes`, these run without a question:

- `kill -9 -1` / `kill -- -1`: every process the user may signal, the
  terminal, editor and Oxgraft included;
- `pkill -f <pattern>`, `killall <name>`, `taskkill /im <name> /f`,
  `Stop-Process -Name <name>`: whatever matches, which for `oxgraft`, `node`,
  `python`, `cargo`, `rust-analyzer` often includes the harness or the user's
  work;
- `kill $PPID` and `kill <pid>` for Oxgraft's own pid or an ancestor.

Unconfined `bash` commands already run in their own process group
(`crates/oxgraft-tools/src/bash.rs`, GRAFT-0141), so `kill 0` reaches only the
command's group, and on Linux the bwrap sandbox unshares the PID namespace
(`crates/oxgraft-tools/src/sandbox.rs`). Neither helps the default profile
(sandbox `none`) or macOS.

## Hypothesis

Adding a rail "it signals processes outside this command (by name, all
processes, or the harness itself)" makes `kill -1`, `kill -9 -1`,
`kill -- -1`, `pkill …`, `killall …`, `taskkill /im …`, `Stop-Process -Name …`
and `kill $PPID` (also behind `sudo`, `timeout`, `xargs`, `sh -c`, via
`runs_any`) ask afresh even under an allow rule, while `kill %1`, `kill 0`,
`kill <pid>` of a process the command itself started in the same line
(`sleep 9 & kill $!`), `pgrep …` and mentions in arguments
(`grep -rn pkill src`) do not. Measured by unit tests in `rails.rs` with those
lists. Reject if the eval tasks' transcripts show the rail firing on a command
that only signals the command's own children more than once per 50 tasks.

## Implementation

Proposed as part of the existing rails, default on with them (a rail never
allows anything; a false alarm costs one question). Sketch: `runs_any(command,
&["pkill", "killall", "taskkill", "stop-process", "spps"], 0)`; for `kill`,
inspect its arguments for `-1` as a target, `$PPID`, or a literal pid equal to
Oxgraft's pid or an ancestor (needs the harness pid passed into
`shell_risk_in`, or a process-wide constant). No seam change.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

## Decision

Pending.

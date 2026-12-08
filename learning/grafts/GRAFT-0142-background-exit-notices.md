---
id: GRAFT-0142
title: Tell the model when a background command exits
kind: adopt
status: trial
seam: tools
donor: crush
donor_version: "v0.105.0"
license: FSL-1.1-MIT
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

Crush notifies the agent when a background job finishes (commit subjects only,
source not opened:
[3141f4f](https://github.com/charmbracelet/crush/commit/3141f4fcb66aae1bf184e5b50bf5ed82c4d757f9),
[64388b3](https://github.com/charmbracelet/crush/commit/64388b31aed82132fb928662d8ce8adc4683393d)).
In Oxgraft the model learned that a background command (GRAFT-0104) ended only
by polling `bash_output`; it often polled in a loop or never noticed a
failure. Matters more now that timed-out commands move to the background
(GRAFT-0141).

## Why it matters

Fewer wasted polling calls, and a crashed dev server or failed long build is
noticed at the next step instead of much later.

## Hypothesis

Fewer `bash_output` calls per background command, and failures of background
commands acted on sooner. Cost: one short line per exited command.

## Implementation

- `oxgraft-seams/src/tool.rs`: `Tool::notices()`, a default method returning
  nothing. Additive (existing tools and strategies are unchanged, no new
  dependency), so no ADR: the seam's shape and meaning stay the same.
- `oxgraft-core/src/agent.rs`: at the top level, after a turn's tool calls,
  every tool's notices are appended as text to that tool-results message
  (history stays append-only; subagents never get them).
- `oxgraft-tools/src/background.rs`: `exit_notices` (via `BashOutput`) reports
  each exited command once: "[background K exited with code C; last lines: …]"
  (last 3 non-empty lines, at most 300 characters); a command whose exit
  `bash_output` already showed is skipped.
- SPEC-0002 AC24. Tests: `exits_are_noticed_once` (tools),
  `tool_notices_join_the_next_results` (core loop).

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

Needs tasks with dev servers or long background builds.

## Decision

Pending.

## Review fix (iteration 262)

CI caught the exit notice saying "no output" for a command that printed four
lines: the shell's exit was seen before the reader threads had copied the
pipes. An exit now counts once every output pipe reached end of file, or
after a 500 ms grace period (a child the command left running can hold a pipe
open). Test: `exit_waits_for_the_output_to_drain`.

## Review fix (iteration 273)

Fix 262 covered only commands started with `background: true`. A foreground
command moved to the background at its timeout got a buffer with no open
pipes, so its exit could still be reported before its last lines arrived. The
move now counts the streams whose reader hasn't reached end of file (taken
while holding the streams, so a pipe closing during the move is counted once),
and each reader marks its pipe closed at end of file. Test:
`moved_commands_report_their_exit_after_the_output` (SPEC-0002 AC65).

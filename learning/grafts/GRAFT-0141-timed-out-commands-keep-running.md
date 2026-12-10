---
id: GRAFT-0141
title: A shell command still running at its timeout moves to the background
kind: adopt
status: trial
seam: tools
donor: opencode
donor_version: "v2.4.6"
license: MIT
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

OpenCode's shell tool no longer kills a command at its timeout: the command
keeps running and the model gets an id to check on it
([packages/core/src/tool/plugin/shell.ts at v2.4.6](https://github.com/anomalyco/opencode/blob/v2.4.6/packages/core/src/tool/plugin/shell.ts);
CHANGELOG "Timed-Out Shell Commands Keep Running"). Oxgraft killed the shell at
`timeout_secs` (default 120 s), so a long build or test run was lost and the
model usually started it again with a longer timeout, paying the time twice.
This updates GRAFT-0104 (background commands). (Policy is `adapt`; nothing was
copied, so `clean-room`.)

## Why it matters

Slow builds and test suites are common; killing them at the timeout wastes
the work done so far and often leaves the model looping on retries.

## Hypothesis

Fewer repeated long commands and less wall time on tasks with slow builds; the
model checks the moved command with `bash_output` instead of starting another
copy.

## Implementation

`oxgraft-tools/src/bash.rs`: unconfined foreground commands lead their own
process group (Unix); at the timeout (not on a user interrupt), the child is
handed to `background::adopt`, the stdout/stderr readers forward further
output into its background buffer, and the result reads "still running after
N s; moved to background id K: check it with bash_output … and don't start
another copy", with the output so far. If the registry is at its cap (8
running), or the command is sandboxed, it is killed as before, now with its
whole process group. Running foreground groups are tracked so SIGTERM, SIGHUP
and a second Ctrl-C (`kill_all`) stop them too, since they no longer share
Oxgraft's group. Subagents have no `bash`. SPEC-0002 AC23. Tests:
`timed_out_commands_move_to_the_background`, `times_out_without_hanging` (kill
path).

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

Needs tasks whose build or tests exceed the default timeout.

## Decision

Pending.

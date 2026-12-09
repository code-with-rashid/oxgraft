---
id: GRAFT-0039
title: Automatic verify command after edits
kind: adopt
status: trial
seam: tools
donor: aider
donor_version: ""
license: Apache-2.0
origin: clean-room
strategy: ""
opened: 2026-11-25
decided: ""
---

## Observation

Aider (v0.86.0) lints after every edit and feeds errors back for a capped number of fix rounds (verified `max_reflections = 3`).

## Why it matters

Models often stop after an edit that does not compile; an automatic check catches it while the context is fresh.

## Hypothesis

Fewer sessions that end with a broken build, at the cost of one command per editing turn.

## Implementation

`verify_command` (user config, or trusted workspace) runs after any turn that changed files; on failure its output tail is appended to that turn's tool results; pauses after 3 consecutive failures. Untrusted workspaces cannot set it.

## Evaluation

Unit and end-to-end tests cover the behaviour (oxgraft-core `verify_command_feeds_failures_back_after_edits`). A comparative
evaluation against the `baseline` profile on agentic-arena tasks is pending (ROADMAP M4).

## Decision

Pending maintainer review.

## Review fix (iteration 349)

`run_check` (used by `verify_command` and `oxgraft run --until`) read the
check's stdout and stderr until the pipes closed, so a check that left a
background process holding them open (`sleep 100 &`) stalled the run past the
check's timeout. It now reuses the hooks' pipe readers (iteration 346): the
pipes are waited for only until the timeout runs out (at least 250 ms after
exit), and a check whose output is still held open fails (fail closed) with a
note that its output was cut off (SPEC-0003 AC101). Test: hooks
`a_background_process_holding_output_cannot_stall_a_check`.

## Review fix (iteration 355)

A check that started a background process (`npm run dev &`) left it running:
`child.kill()` at a timeout hit only the shell, and nothing stopped it after
a normal exit, so a verify loop leaked one process per round. On Unix,
`run_check` now runs the check in its own process group and kills the group
(with the `kill` command, as the bash tool does; no `unsafe`) at a timeout,
on interrupt and after exit; on Windows `taskkill /T` ends the tree at a
timeout or interrupt. Since the group no longer gets the terminal's Ctrl-C,
`run_check` takes the run's cancel flag and polls it, and the CLI stops the
running checks before exiting on a second Ctrl-C (SPEC-0003 AC102-AC103).
Hooks keep their own code and are unchanged. Tests: hooks
`a_check_leaves_nothing_running`, `an_interrupt_stops_a_check`.

## Review fix (iteration 359)

After the shell exited, the wait for output a background process still held
open (`npm run dev & npm test`) blocked until the check's timeout and never
looked at the cancel flag, so Ctrl-C did nothing for up to 300 s (600 s for
the finish check). The pipes are now waited for in 100 ms slices that check
the flag; an interrupt stops the wait and the group, and the check fails as
interrupted (SPEC-0003 AC104). Test: hooks
`an_interrupt_stops_the_wait_for_held_output`.

## Review fix (iteration 360)

SIGTERM and SIGHUP stopped the bash tool's commands but not running checks
or hooks, whose own process groups (iterations 355, 358) then outlived
Oxgraft. The signal handler now stops them too, as a second Ctrl-C does
(SPEC-0003 AC105). Test: e2e `sigterm_stops_running_hooks`.

## Review fix (iteration 361)

The shell was reaped before its group was killed at the end of a check, so
when the group had emptied (`setsid tool &` keeping stdout) the id could be
reused and an unrelated group get SIGKILL. The bash tool avoids this by never
signalling a reaped leader's group, but a check must still be stopped after a
normal exit (SPEC-0003 AC102), so the check now starts as `/bin/sh -c
SENTINEL sh <shell> <line>`: a subshell stays in the group blocked reading a
pipe Oxgraft holds (its output to `/dev/null`), and the shell is `exec`ed in
the leader's place with stdin from `/dev/null`. The group's id stays taken
until the group was signalled and the check forgotten; then the pipe is
closed and the sentinel exits (also if Oxgraft dies). No `unsafe`, no new
dependency (SPEC-0003 AC106). Test: hooks
`a_checks_group_stays_reserved_until_it_ends`.

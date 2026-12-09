---
id: GRAFT-0020
title: Ctrl-C interrupts cleanly; resumed sessions are repaired
kind: adopt
status: trial
seam: session
donor: cline
donor_version: ""
license: Apache-2.0
origin: clean-room
strategy: ""
opened: 2026-11-25
decided: ""
---

## Observation

agentic-arena's Cline review highlights durable abort recovery; interactive harnesses (Claude Code, Codex) let users interrupt a running turn.

## Why it matters

Users must be able to stop a runaway command or turn without killing the process or corrupting the session; an interrupted session must still resume, which requires every tool call to have a result.

## Hypothesis

Interrupts stop within ~200 ms of the next check; zero resume failures from dangling tool calls.

## Implementation

Shared cancel flag (first Ctrl-C interrupts, second exits); checked each turn and tool; bash polls it every 200 ms and kills the process; `Session::repair` closes dangling tool calls on resume.

## Evaluation

Unit and end-to-end tests cover the behaviour (oxgraft-core `cancellation_stops_before_the_next_turn`, `resume_repairs_dangling_tool_calls`). A comparative
evaluation against the `baseline` profile on agentic-arena tasks is pending (ROADMAP M4).

## Decision

Pending maintainer review.

## Review fix (iteration 589): Ctrl-C stops provider retries

Core's retry loop never looked at the cancel flag, and its waits (up to 60 s
each, six attempts) could not be interrupted, so Ctrl-C during an overloaded
or failing request was only seen once a late attempt succeeded, and the run
could even end done. `complete_with_retries`/`stream_with_retries` now take
the cancel flag: no attempt after Ctrl-C, waits sleep in 100 ms slices that
check it, and the agent stops the run "interrupted by the user" (SPEC-0006
AC300; tests `ctrl_c_stops_retries_and_cuts_the_wait_short`,
`ctrl_c_during_a_failing_request_stops_the_retries`).

## Review fix (iteration 590): no work after Ctrl-C

Two more paths ran after the first Ctrl-C. After a turn's tool calls, the
automatic verify command still ran (recording a failed check the model never
saw) and the threshold compaction still sent a summary request and replaced
the history; the run now saves the results and stops interrupted, skipping
the verify command, the nudges and the compaction (SPEC-0006 AC301). When
the final answer arrived after Ctrl-C, the todo reminder (on by default), the
continuations and the schema re-ask still appended a message and the run
ended interrupted with the answer lost; now a complete answer stands, a
cut-off or empty reply ends interrupted, and an answer the schema rejects
ends stopped without asking again (AC302; tests
`ctrl_c_mid_tool_does_not_compact`,
`ctrl_c_mid_tool_does_not_run_the_verify_command`,
`ctrl_c_on_the_final_answer_with_an_open_todo_keeps_the_answer`,
`ctrl_c_on_a_final_answer_never_asks_again`).

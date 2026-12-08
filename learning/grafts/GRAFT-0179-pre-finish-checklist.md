---
id: GRAFT-0179
title: Ask the model to check its work once before a changing run finishes
kind: adopt
status: trial
seam: session
donor: swe-agent
donor_version: "v1.1.0"
license: MIT
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

SWE-agent's default configuration reviews on submit: the first time the agent
calls `submit`, it is shown its diff with a short checklist (re-run the
reproduction after the last change, remove scripts it added, revert changes
to test files) and must submit again to confirm; the second submit is
accepted ([config/default.yaml at v1.1.0](https://github.com/SWE-agent/SWE-agent/blob/v1.1.0/config/default.yaml);
`learning/harnesses/swe-agent.md`, "Review on submit"). GRAFT-0048 took the
human-facing half (a change summary after each run) and left this model-side
half open (ROADMAP backlog item 7).

The donor's policy is `adapt` (MIT), but this was built from its documented
behaviour only; no source or prompt text was copied, so `clean-room`.

Oxgraft's other finish-time checks need something set up: `--until` a
command, `--rubric` criteria, `stop` hooks, `verify_command`. With none of
them, a run that changed files ends at the model's first "done", which is
where debug prints, scratch files and an untested last edit slip through.

## Why it matters

Models declare victory right after the edit that makes the change "look"
right. A one-time, cheap reminder at that moment catches the common
leftovers (no test run after the last edit, a debug print, a stray script,
an unrelated change) without a grader model or a configured command.

## Hypothesis

With `finish_checklist = true` on multi-edit eval tasks, fewer runs end with
failing tests or leftover debug/scratch files than with the default profile,
at the cost of at most one extra turn per changing run (a few hundred tokens
of input when nothing needed fixing).

## Implementation

- `oxgraft-core/src/finish_checklist.rs`: `Checklist::{BuiltIn, Custom}`, the
  reminder text, and `from_file` (at most 4096 bytes, UTF-8, not blank).
  `AgentConfig.finish_checklist` (default `None`) and `AgentConfig.plan_mode`
  (set by the CLI with `--plan` and `/plan`).
- Agent loop: a run-level flag is set by any successful call the verify gate
  (GRAFT-0162) classifies as a change (`edit`, `write`, `apply_patch`, a shell
  command or custom tool not known to be read-only; MCP calls don't count).
  When the model replies without tool calls, after the todo reminder and
  before the output schema, `--until`, rubric and `stop` hook checks, the
  checklist is appended as one user message, once per user turn, never in
  plan mode, on the last turn or at subagent depth; a `finish_checklist`
  event (`source`) is emitted (protocol: new event, nothing renamed).
- Composition: with `verify_command` or `--until`, the built-in list names
  that command as running automatically instead of asking for tests, so the
  model isn't asked twice for what Oxgraft already runs. Each finish attempt
  gets at most one finish-time message; the checks after the checklist judge
  the reviewed work. `verify_gate` is unaffected (its nudge is in tool
  results, not at finish).
- Config: `finish_checklist = true | false | "<path>"` (CLI `config.rs`,
  untagged bool-or-string). A path in a workspace config is read only when
  the workspace is trusted; otherwise a warning and the built-in list. An
  oversized, empty, non-UTF-8 or missing file is a startup error (exit 2).
  `oxgraft config` shows `off`, `built-in` or the path. Not in
  `profiles/default.toml`.
- Differs from SWE-agent: no diff is pasted into the reminder (the model can
  run `git diff`; large diffs would flood the context), and the second answer
  is accepted without a separate confirm action.
- No seam change, so no ADR.

SPEC-0003 AC80-AC89. Tests: core `built_in_list_leaves_tests_to_an_automatic_check`,
`checklist_files_are_capped_and_must_have_text`; agent loop
`finish_checklist_is_sent_once_after_changes`, `finish_checklist_needs_a_change`,
`finish_checklist_fires_once_per_user_turn_and_not_in_plan_mode`,
`finish_checklist_composes_with_automatic_checks`,
`finish_checklist_sends_a_custom_list`; CLI config
`untrusted_workspaces_cannot_choose_the_finish_checklist_file`; e2e
`finish_checklist_reviews_once_before_finishing`.

## Evaluation

Not yet run. Needs multi-edit eval tasks with a test suite and a check for
leftover files: compare `finish_checklist = true` against the default
profile (pass rate, leftover files, turns, tokens), with and without
`verify_command`.

## Decision

Pending maintainer review.

## Review fix (iteration 331)

The checklist was sent whenever the finish was not on the last turn, so with
one turn left the model spent that turn on the checks it was asked for and
the run ended "reached max turns" instead of done. It is now sent only when
at least two turns remain after the finish (`MIN_TURNS_LEFT`: one to act on
it, one to answer); otherwise the finish stands (SPEC-0003 AC90). Test:
agent_loop `finish_checklist_needs_two_turns_left`.

## Review fix (iteration 332)

After the checklist, an exhausted `max_session_tokens` budget or a Ctrl-C
pressed while the final answer streamed stopped the run at the top of the
next turn, turning a finished answer into "Stopped" and leaving the
checklist as the last message. The checklist is now not sent after Ctrl-C or
when the budget can't cover one more request (used plus the last request's
context; SPEC-0003 AC91). If the run is still stopped after the checklist
(Ctrl-C, budget or turn limit) before anything that may change files ran,
it ends done with the earlier answer and a warning; the checklist message
stays in the history, which is append-only. With an output schema,
`--until`, a rubric or a `stop` hook configured, the earlier answer was
never judged by them, so the run stays stopped (AC92). Tests: agent_loop
`finish_checklist_is_not_sent_past_the_token_budget`,
`finish_checklist_never_turns_a_finished_answer_into_stopped`,
`finish_checklist_answer_does_not_skip_later_finish_checks`.

## Review fix (iteration 334)

AC83's "never sent to subagents" had no test. Added agent_loop
`finish_checklist_is_never_sent_to_subagents`: a writing subagent changes
files in its worktree and finishes without the checklist, while the parent,
which changed files too, gets it once (counted from the provider's
requests). Checked to fail with the subagent guards removed.

## Review fix (iteration 336)

After the checklist, only a change or an MCP call withdrew the earlier
answer, so a failing `cargo test` run on the checklist's prompting (a
verification call, or a bash non-zero exit reported as a result) followed by
the turn limit, the budget or Ctrl-C ended the run done with "Done." and a
warning that nothing changed. Any tool call after the checklist now
withdraws it: only a run stopped before the model did anything keeps the
earlier answer (SPEC-0003 AC92 amended, AC99). Test:
`a_failing_check_after_the_checklist_is_not_hidden`.

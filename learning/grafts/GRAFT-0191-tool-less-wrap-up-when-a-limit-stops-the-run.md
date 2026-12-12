---
id: GRAFT-0191
title: When the token budget or turn limit stops a run, ask for one wrap-up answer without tools
kind: adopt
status: trial
seam: session
donor: deepcode
donor_version: "v2.4.0"
license: MIT
origin: clean-room
strategy: ""
opened: 2026-12-09
decided: ""
---

## Observation

DeepCode bounds a Goal by a token budget and/or an active-time budget. When it
runs out, "even inside a Turn", "the agent gets one more answer, without
tools, to say what it finished and what is left, and the Turn ends there. It
is asked to report only what its tool results showed and to say what it did
not verify"
([goals-and-headless.md at v2.4.0](https://github.com/HKUDS/DeepCode/blob/v2.4.0/docs/guide/goals-and-headless.md#goals--an-objective-the-session-keeps),
[CHANGELOG 2026-11-02](https://github.com/HKUDS/DeepCode/blob/v2.4.0/CHANGELOG.md)).
In [runner.py](https://github.com/HKUDS/DeepCode/blob/v2.4.0/core/agent_runtime/runner.py)
(`_wrap_up_after_budget`): the wrap-up prompt is added as a user message, the
request is sent with no tools, and a failed, errored or blank answer falls back
to a fixed "budget is used up" note; a budget spent before the run asked
anything gets the fixed note directly. The code comment credits the idea to
Codex ("a spent budget still gets one answer to wrap up, so the user learns
where the work stands").

## Why it matters

Oxgraft's `max_session_tokens` (GRAFT-0021) and `max_turns` end a run at the
start of the next turn with `Stopped("token budget exhausted …")` or
`Stopped("reached max turns …")`; the final text is whatever the model last
said, often nothing because its last reply was a tool call. In headless and CI
use (`--last-message`, GRAFT-0075; JSONL, GRAFT-0010) the person who reads the
result then has no account of what was done or verified, and has to reconstruct
it from the event stream or the diff.

## Hypothesis

On eval runs cut short by a low `max_turns` or token budget, a wrap-up answer
is produced in ≥95% of stopped runs, costs one extra request (no tool calls,
so no side effects), and a grader comparing it with the event log finds no
claimed check that did not run in ≥90% of them. The exit status stays
"stopped" (the wrap-up never turns a stopped run into a success). Reject if
the wrap-up regularly overruns the budget by more than one request's worth or
invents results.

## Implementation

Proposed plan (kept for the record): in core's stop path, on a token-budget
or turn-limit stop (not Ctrl-C, not an error) after at least one model turn,
append the wrap-up instruction, send one request with no tools, emit its text
as the final message and keep `Status::Stopped`; reserve room for it in the
budget; skip it when the pre-finish checklist answer stands (GRAFT-0179,
SPEC-0003 AC92).

Built (iteration 372, trial, opt-in):

- `oxgraft-core/src/wrap_up.rs`: `Limit::{TokenBudget, MaxTurns}`, the
  instruction text (written from DeepCode's documented behaviour, no prompt
  text copied), `estimate` (the last request's input + output, the
  checklist's estimate from iteration 332, plus the instruction's size),
  `reserve` and `fits`. `AgentConfig.wrap_up_on_limit` (default `false`).
- Agent loop (`agent.rs`): `stop()` now also gets which limit stopped the
  run (`None` for Ctrl-C). After the checklist branch (a standing checklist
  answer still ends the run done, no wrap-up), with the wrap-up on, at the
  top level, not cancelled, after at least one request, and while the budget
  covers `estimate`, it emits a `wrap_up` event (`limit`), sends one request
  and, on a usable reply, appends the instruction and the reply to the
  history and emits the reply as the final assistant `message`. The status
  is unchanged (`reached max turns (N)` / `token budget exhausted (N
  tokens)`, exit 3); the wrap-up does not count as a turn.
- Budget reserve: with the wrap-up on, a turn starts only if
  `used + 2 × estimate` fits the budget (the turn and the wrap-up after it;
  the instruction's share of the turn's estimate is slack for the context's
  growth). Before the first request there is no reserve. Off, the budget
  check is unchanged.
- No tools run: unlike DeepCode, the request still offers the last turn's
  tools, because the Anthropic API rejects a history holding `tool_use`
  blocks when no tools are defined, and keeping the tool list keeps the
  prompt-cache prefix (as compaction's summary request does). The
  instruction says not to call tools; a reply with a tool call, a failed
  request or a blank reply is dropped with a `no wrap-up answer: …` warning,
  nothing is added to the history, and the final text stays what it was
  (DeepCode falls back to a fixed note; Oxgraft keeps the stop reason in
  `session_finished` instead).
- Not for subagents: a subagent stopped by a limit already returns its
  partial report and the stop reason to the parent, which still has turns
  to act; an extra request per stopped subagent would add cost without a
  reader. Writing subagents have it switched off explicitly as well.
- Protocol: new `wrap_up` event with `limit` (append-only; no field renamed
  or removed, `PROTOCOL_VERSION` stays 1). Human renderer prints a line.
- Config: `wrap_up_on_limit = true` in the user or workspace config (no
  trust needed: it can only cost one request); shown by `oxgraft config`.
  Not in any profile.

SPEC-0003 AC120-AC126. Tests: core `the_wrap_up_needs_room_for_one_request`,
`the_message_names_the_limit_and_asks_for_the_state`; agent_loop
`wrap_up_answers_when_the_turn_limit_stops_the_run`,
`wrap_up_is_off_by_default`, `wrap_up_never_runs_tools_and_falls_back_to_a_warning`,
`wrap_up_is_never_sent_after_ctrl_c`, `wrap_up_keeps_room_in_the_token_budget`,
`wrap_up_is_never_sent_to_subagents`,
`wrap_up_leaves_a_standing_checklist_answer_alone`; e2e
`wrap_up_on_limit_answers_but_the_run_stays_stopped`.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

## Decision

Pending.

## Review fix (iteration 378)

With a request over half the budget (B/2 < e <= B), the reserve (a turn and
the wrap-up, 2e) stopped the run before turn 2, and the wrap-up check
(used + e) then refused the wrap-up: strictly worse than off, which ran turn
2. The reserve now stops the run only when the wrap-up then fits; otherwise
the turn runs as with the wrap-up off (SPEC-0003 AC127). The estimate also
counts the messages added after the last reply (tool results), which the
next request carries, and the wrap-up request uses the turn's current
output limit (raised after a cut-off reply), not the configured one (AC128).
Tests: wrap_up `the_reserve_stops_only_when_the_wrap_up_then_fits`,
`the_estimate_counts_tool_results_added_since_the_last_request`; agent_loop
`wrap_up_reserve_never_stops_a_run_it_cannot_wrap_up`,
`wrap_up_uses_the_raised_output_limit`.

## Review fix (iteration 384)

The review of 373–380 found the wrap-up estimate stale after a mid-run
compaction: `last_context` kept the size of the last request from before
it, and `sent` pointed past the shorter history, so the reserve could stop
the run on the budget (or refuse the wrap-up) for a context that compaction
had just shrunk. After a successful compaction (threshold or overflow) the
loop now re-estimates the next request from the compacted one
(`wrap_up::after_compaction`: system prompt, tool definitions and new
history) and resets `sent` to the new history's length (SPEC-0003 AC135,
AC136). It does not reset both to 0, as the review suggested: that would
drop the wrap-up whenever a limit is hit right after a compaction.
Test: agent_loop `wrap_up_estimate_follows_a_compaction`; wrap_up
`after_compaction_counts_the_compacted_request`.

---
id: GRAFT-0191
title: When the token budget or turn limit stops a run, ask for one wrap-up answer without tools
kind: adopt
status: proposed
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

Not implemented. In core's stop path: if the run stops on the token budget or
turn limit (not Ctrl-C, not an error) and at least one model turn happened,
append the wrap-up instruction as a user message (history stays append-only),
send one request with an empty tool list, emit its text as the final message
and keep `Status::Stopped`. Reserve room for it: stop when the next request
would exceed the budget (core already estimates the next request's context,
see the Ctrl-C/budget check in `agent.rs`), so the wrap-up fits. Opt-out
config flag; off in `baseline`. Interacts with the pre-finish checklist
(GRAFT-0179, SPEC-0003 AC92): if that answer already stands, no wrap-up.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

## Decision

Pending.

---
id: GRAFT-0241
title: An ask_user tool that never blocks an unattended run
kind: adopt
status: proposed
seam: tools
donor: deepseek-harness
donor_version: "dsh-v0.3.0-rc.4"
license: MIT
origin: clean-room
strategy: ""
opened: 2026-12-22
decided: ""
---

## Observation

DeepSeek Harness 0.3.0 gives its `ask_user_question` tool two waits
([user-questions README](https://github.com/deepseek-ai/deepseek-harness/blob/dsh-v0.3.0-rc.4/packages/interaction/user-questions/README.md),
[c79e59d](https://github.com/deepseek-ai/deepseek-harness/commit/c79e59dc25),
[6ea9455](https://github.com/deepseek-ai/deepseek-harness/commit/6ea9455a3d)):

- `ask({ timeoutMs })`: blocks until an answer or the deadline, then fails
  `ASK_TIMED_OUT` even if the UI ignores cancellation. With no answerer it
  fails at once (`NO_PROVIDER`). Computer-use approvals use it with a 30 s
  default that auto-rejects.
- `askTimed()`: waits in the foreground, then returns a *pending* result so
  the model can continue independent work; the question stays answerable,
  and a later answer is steered into the agent as a new user message
  (`user-question-reply`), never written into the finished tool result. One
  queued reply per call.
- A subagent can't ask; it is told to put the open question in its final
  result.

Read from the README and commit messages only (no code taken).

## Why it matters

Oxgraft has no way for the model to ask a structured question: it either
guesses or ends its turn with a question in prose, which in `run`/headless
ends the run. Other harnesses ship such a tool (Mistral Vibe
`ask_user_question`, Claude Code, Codex), but a blocking question is a hang
risk for unattended runs; DeepSeek's design makes the unattended outcomes
explicit and keeps history append-only (the late answer is a new message).

## Hypothesis

- In `chat`, tasks with an ambiguous spec (add 5 such tasks to the eval set)
  finish with fewer wrong-direction edits when the model can ask: measure
  pass rate and edits reverted, against the same profile without the tool.
- In `run`/headless the tool returns at once with "no user is available:
  decide and state your assumption, or end with the question", so no run
  waits on input: verified by an e2e test with the `mock:` provider.
- A subagent call returns the same refusal (consistent with GRAFT-0144).
- Reject if pass rate on the existing eval tasks drops, or if the model asks
  on more than 10% of unambiguous tasks.

## Implementation

New tool `ask_user` (question, optional choices) in `oxgraft-tools`, enabled
by a profile flag. The CLI injects the answerer: `chat` shows the question
with a timeout (configurable, default e.g. 5 min) after which the tool result
says "no answer yet; continue with independent work" and a later answer is
appended as a user message at the next turn boundary; `run` has no answerer.
Events: `question_asked` / `question_answered` (append-only protocol
additions). Needs a spec; no seam change if the answerer is passed through
`ToolContext` like approvals; otherwise ADR first.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

## Decision

Pending maintainer review.

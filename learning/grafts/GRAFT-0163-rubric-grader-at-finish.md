---
id: GRAFT-0163
title: Grade the finish against a rubric with a separate model call
kind: adopt
status: trial
seam: session
donor: deepagents
donor_version: "deepagents-code==0.2.18"
license: MIT
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

Deep Agents' `RubricMiddleware`
([rubric.py](https://github.com/langchain-ai/deepagents/blob/deepagents-code%3D%3D0.2.18/libs/deepagents/deepagents/middleware/rubric.py))
runs a separate grader when the agent would finish. It grades the transcript
against a caller rubric and returns `satisfied`, `needs_revision` or `failed`;
revision gaps go back to the agent as a tagged human message and the loop
resumes, up to `max_iterations`. The grader prompt treats the transcript as
untrusted and fails every criterion it cannot positively confirm. After bug
reports (a 17-line rubric graded on 9 or 11 criteria; `satisfied` with an empty
list) the criterion list is frozen after the first pass and a `satisfied` that
misses criteria is retried once, then downgraded
([#5234](https://github.com/langchain-ai/deepagents/commit/ddb69b609)).
Limitation: on `max_iterations_reached` or `grader_error` the last answer is
returned unchanged and the caller must inspect state to notice.

Oxgraft had `run --until <command>` (GRAFT-0054) for checks a command can
make; ROADMAP item 8 left "a model-based verifier" open for the rest (docs
updated, no new dependency, the answer explains how it was tested). The
deepagents review's TB-2.1 evidence names wrong self-verification as the top
failure (48%).

## Why it matters

"Done" is the model's own claim. A command catches broken builds, not missed
requirements; a second look by a fresh context with only the evidence catches
the gap between what was asked and what changed.

## Hypothesis

An independent grader with a strict, structured verdict turns some false
"done" finishes into fixed ones, at the cost of one short no-tools request per
finish, without letting a bad or missing verdict end a run as successful.

## Implementation

Clean room (behaviour and docs only, no code adapted).

- `oxgraft-core/src/rubric.rs`: `Rubric::parse` (one criterion per line,
  markers optional, at most 50; parsed once, so the list is fixed for the
  run), `grader_prompt` (numbered criteria, then task, diff and final answer
  in tags that untrusted text can't close), `parse_verdict` (JSON object with
  exactly one `{id, pass, reason}` per criterion; skipped, duplicate or extra
  ids are errors), `grade` (same provider and model, no tools, no session
  cache key; a malformed verdict is asked for once more in the same
  conversation), `run_diff` (checkpoint diff of this run; `git diff HEAD` plus
  untracked names without checkpoints). Secrets are masked before sending.
- `agent.rs`: after the `--until` check, `AgentConfig.rubric` triggers a
  grading round; failures go back as a user message (up to 3 rounds, like
  `--until`), and no valid verdict stops the run: fail closed, unlike the
  donor, which returns the answer unchanged.
- Protocol: new append-only event `rubric_graded {round, passed, criteria
  [{criterion, pass, reason}], error?}`.
- CLI: `run --rubric FILE` (command line only; a bad file is exit 2); the
  human renderer prints each round and the failed criteria.
- Docs: headless.md (event, recipe, behaviour), usage.md.

SPEC-0003 AC26, SPEC-0004 AC35. Tests:
`rubric_grader_sends_failed_criteria_back_until_they_pass`,
`run_rubric_grades_the_finish`, and unit tests in `rubric.rs`.

Not done: a separate grader model (`--rubric-model`), letting the grader run
read-only tools, and drafting a rubric from the task (deepagents' `/goal`).
The eval runner could pass a per-task rubric file once tasks have criteria
that a check command can't express; none do yet.

## Evaluation

Offline tests only. A fair evaluation needs eval tasks whose hidden checks
cover requirements the visible `--until` command doesn't, run with and
without `--rubric` on a real model.

## Decision

Pending.

---
id: GRAFT-0171
title: Ask for empirical verification from a clean state before claiming success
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

deepagents analysed failing Terminal-Bench 2.1 traces. The most common failure
(48% of failing tasks) and the biggest source of flakiness was a confident
"verified" summary that was wrong. Often the self-check had run against a
working copy the agent had changed itself. Their finalize nudge now asks the
agent to restore edited inputs and re-run from a clean state
([6ed27b3](https://github.com/langchain-ai/deepagents/commit/6ed27b3cf)).
Oxgraft has a `verify_command` loop (GRAFT-0039), `--until` (GRAFT-0054) and
now `--rubric` (GRAFT-0163). Without any of them, nothing asks the model to
check its work empirically.

## Why it matters

Most interactive runs have no verify command. A prompt-level nudge costs
about 90 tokens and targets the donor's largest measured failure mode.

## Hypothesis

With `verify_prompt = true` and no `verify_command`, fewer runs end in a
claimed success that the task's own check rejects. A prompt change can also
lengthen runs or regress other behaviour, so it ships off by default until an
A/B over the eval suite with a real model shows a gain.

## Implementation

- `AgentConfig::verify_prompt`. `with_settings` appends a "VERIFYING YOUR
  WORK" block to the top-level system prompt only when no `verify_command` is
  set. Subagents never get it.
- CLI config key `verify_prompt` (default false), shown in `oxgraft config`,
  and documented in `docs/usage.md`.

SPEC-0003 AC27. Test: `verify_prompt_appears_only_without_a_verify_command`.

## Evaluation

Planned: `node scripts/eval.mjs` with a real model, profile `default`, with
and without `verify_prompt = true`. Compare pass rate, tokens and turns, at
5+ runs per task, because flakiness is the target. Not run: needs an API key.

## Decision

Pending.

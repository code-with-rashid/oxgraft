---
id: GRAFT-0226
title: Name the model in the system prompt
kind: adopt
status: proposed
seam: context
donor: pi
donor_version: "v1.10.0"
license: MIT
origin: clean-room
strategy: ""
opened: 2026-12-12
decided: ""
---

## Observation

Pi 1.9.1 coding-agent CHANGELOG ("Changed"): "The system prompt now names the
model it is sent to in a `model` section, which follows model switches. Without
it, Qwen4 35B A3B skipped reasoning on about half of its agent turns." 1.10.0
fixed that section naming the previous model after a switch for extensions
([changelog](https://github.com/earendil-works/pi/blob/v1.10.0/packages/coding-agent/CHANGELOG.md)).
Changelog only; nothing to adapt, hence `clean-room`.

## Oxgraft today (verified 2026-12-12)

A request captured from a fake server shows the system prompt's "Environment"
section with workspace, OS and date, and no model.

## Why it matters

Pi's claim is a behaviour change on a local open-weights model, the kind the
maintainer's first runs include (Ollama). It costs a few tokens per request.

## Hypothesis

On the same task set with a local Qwen-family model, naming the model
(`- Model: ollama/qwen…`) raises the share of turns with reasoning and the pass
rate, with no change for Claude or GPT models. Reject if neither moves on two
local models, or if a model switch then breaks the prompt cache more than it
does today (caches are per model already, GRAFT-0188).

## Implementation

One line in the Environment section; with `pin_system_prompt` (GRAFT-0160) a
`/model` switch sends the change as a `<context_update>`. Profile option, off by
default until measured.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

## Decision

Pending.

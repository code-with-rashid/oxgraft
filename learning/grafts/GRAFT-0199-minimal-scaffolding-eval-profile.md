---
id: GRAFT-0199
title: Add a minimal-scaffolding profile to measure what Oxgraft's defaults add
kind: adopt
status: proposed
seam: session
donor: freehand
donor_version: "v0.1.4"
license: MIT
origin: clean-room
strategy: ""
opened: 2026-12-09
decided: ""
---

## Observation

Freehand runs a frontier model with a purely descriptive ~200-word system prompt
(no rules, no workflow), a single `bash` tool whose timeout the model sets per
call, and no automatic compaction
([README at v0.1.4](https://github.com/microsoft/FreeHand/blob/v0.1.4/README.md#the-idea),
[prompt.md](https://github.com/microsoft/FreeHand/blob/v0.1.4/src/freehand/prompt.md)).
The authors report that on five benchmarks this beats Codex, Claude Code, Gemini
CLI, OpenCode, Pi, DeepSeek Harness and mini-swe-agent in score and cost with
GPT-6-astra, Claude Opus 5.5 and Gemini 4 Carbon, and loses to first-party
harnesses with weaker models (GPT-6 Sol, Sonnet 5.5, DeepSeek V4.1 Flash)
([arXiv:2612.02442](https://arxiv.org/abs/2612.02442); authors' numbers, not
verified).

## Why it matters

Oxgraft adds scaffolding one graft at a time, each measured against `default`
and `baseline`. Both carry the full tool set and Oxgraft's system prompt, so
neither answers Freehand's question: does the scaffolding help the model at
all, and for which model tiers? `baseline` is a floor for edit format and
context strategy, not for prompt and tools. A minimal profile gives every graft
evaluation a second floor, and would show where Oxgraft's defaults should
differ by model tier (as GRAFT-0038 does for edit format).

## Hypothesis

Not a default candidate. Measured: on the recorded eval set, run `default`,
`baseline` and `minimal` with one frontier and one smaller model. Expected,
per Freehand's paper: `minimal` within 3 points of `default` on the frontier
model at lower tokens, and clearly below on the smaller one. If `minimal`
beats `default` on the frontier model by more than the run-to-run noise,
open grafts to trim the default prompt or tool set for that tier; if it
loses everywhere, record that Freehand's result does not reproduce on
Oxgraft's tasks and keep this record as evidence.

## Implementation

A profile `profiles/minimal.toml` plus the profile fields it needs (not core
changes; check which exist first):

- a `tools` allowlist for the profile (only `bash`; the approval and sandbox
  strategies still apply, so this does not weaken safety);
- a profile-supplied system prompt file, descriptive only, written for Oxgraft
  (not Freehand's text), stating the loop, the tool, how the run ends;
- compaction left on at the window limit (Oxgraft's safety net), or off as a
  second variant;
- GRAFT-0197's meter on, since Freehand's design assumes it.

Approval stays `ordered_rules` and sandbox per the run: Freehand's "no sandbox,
no approvals" is a limitation, not part of this graft.

Value: high as evidence for every future default change. Effort: medium
(profile-level tool allowlist and prompt override, then an eval run).

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

## Decision

Pending.

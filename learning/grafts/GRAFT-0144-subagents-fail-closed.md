---
id: GRAFT-0144
title: Subagents never reach a tool that needs approval
kind: avoid
status: trial
seam: approval
donor: openhands
donor_version: "v1.50.0"
license: MIT
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

OpenHands' SDK documents an open defect: a delegated subagent with no
confirmation handler runs actions that the parent would have asked about
([S11 feature map at v1.66.0](https://github.com/OpenHands/software-agent-sdk/blob/v1.66.0/.agents/skills/verify-sdk/references/feature-map/S11-subagents-delegation.md),
issue #6999). Oxgraft's subagents are read-only (GRAFT-0026), but nothing
pinned that this still holds when a named agent file (GRAFT-0106) lists
`bash` or `write`, and no spec criterion said a subagent must not prompt.

## Why it matters

A subagent's turns are not shown to the user, so an approval prompt from one
would be answered blind, and a missing approver must never mean "allow".

## Hypothesis

With an approver that counts calls, a named subagent that lists `bash`,
`write` and `task` is offered only `read`, its attempts to call the others
fail as unknown tools, the approver is never consulted and nothing is
written (verified by test).

## Implementation

No code change: `SUBAGENT_TOOLS` already filters both the offered tools and
dispatch. Added SPEC-0003 AC20 and the test
`subagents_fail_closed_without_an_approver` in
`oxgraft-core/tests/agent_loop.rs`. Writing subagents (if ever added) must
reuse the parent's approver and turn `ask` into `deny` when headless; that
is now a spec requirement, not a convention.

## Evaluation

A guard, not a behaviour change: the test is the evidence.

## Decision

Pending.

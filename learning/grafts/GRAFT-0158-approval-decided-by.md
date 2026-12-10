---
id: GRAFT-0158
title: Approval events say who decided, unasked allows included
kind: adopt
status: trial
seam: approval
donor: codewhale
donor_version: "v0.10.4"
license: MIT
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

Codewhale's receipts list each approval with who decided it (you, a session
rule, "ran without asking" under a posture, blocked by a rule) and count what
ran unasked ([RECEIPTS.md](https://github.com/codewhale-hq/Codewhale/blob/v0.10.4/docs/RECEIPTS.md)).
Oxgraft emitted `approval_resolved` only for denials and for answered prompts;
a call allowed by a rule or by an earlier "always" answer left no approval
event at all, so a log reader could not tell what ran without anyone being
asked.

## Why it matters

Unattended runs (`--yes`, CI) are audited from the JSONL stream. "What did
the agent do that no person approved, and which rule let it?" should be one
filter, not a reconstruction from `tool_call` events and the profile.

## Hypothesis

One `approval_resolved` per gated call, with an optional `decided_by`
(`policy`, `session`, `user`, `hook`, `guard`), answers that question without
breaking readers: the field is new and optional (protocol stays at version 1),
and existing readers that only look at `decision` see an extra `allow`.

## Implementation

- `oxgraft-protocol`: `ApprovalResolved.decided_by: Option<String>`
  (skipped when absent).
- `oxgraft-core/src/agent.rs`: `resolved(id, decision, by)` used for every
  outcome; `Decision::Allow` now emits `allow` with `policy`, or `session`
  when an earlier "always" answer covered the call.
- Docs: `docs/headless.md` (field, diagram, the unasked filter),
  `docs/try-without-a-key.md` sample.

Not done: `oxgraft stats` cannot show it, because saved sessions keep
messages, not events. A `--json` log or a future event store can.

SPEC-0006 AC16. Tests: `approval_events_name_who_decided`,
`failing_pre_tool_hooks_fail_closed` (hook case).

## Evaluation

Observability only; the tests are the evidence.

## Decision

Pending.

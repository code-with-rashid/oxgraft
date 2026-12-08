---
id: GRAFT-0044
title: Re-ask malformed tool calls outside the history
kind: adopt
status: trial
seam: session
donor: swe-agent
donor_version: ""
license: MIT
origin: clean-room
strategy: ""
opened: 2026-11-25
decided: ""
---

## Observation

SWE-agent (v1.1.0) re-samples the model on format errors (requery) with the error message, without keeping the failed attempt in the trajectory history.

## Why it matters

Malformed calls left in the history teach the model its own mistakes, cost tokens on every later turn, and count towards the mistake breaker.

## Hypothesis

Weaker models recover from format slips in the same turn and later turns stay clean.

## Implementation

Core validates each reply's calls (known tool, JSON object input, required fields; edit's old_string fallback accepted) and re-asks up to 2 times with per-call errors in a private trail. The trail is kept only if the corrected reply carries thinking blocks, since those were produced after the bad attempt.

## Update: `null` for arguments the schema rejects (iteration 342)

vtcode 0.189.0's argument preflight drops `null` for optional properties
whose schema forbids null and keeps it for required fields, nullable or
untyped schemas and `$ref`-hidden definitions; its commit cites 25.9% of
strict calls from schema-unenforcing providers violating the schema silently
([65c87e4](https://github.com/vinhnx/vtcode/commit/65c87e499c5837cd002fe1084069556991797602);
reviewed in `learning/harnesses/vtcode.md`). Oxgraft's built-in tools already
read `null` as absent, but MCP and custom tools got the `null` and could
fail on it, and a required field sent as `null` passed the malformed-call
check because only key presence was tested. Behaviour only; no code was
copied (clean-room; vtcode's policy is `adapt`, but nothing was adapted).

Now `oxgraft-core/src/tool_input.rs` decides per top-level property:
`rejects_null` is true only for a plain `type` (string, or a list) without
`"null"`, and false for `nullable: true`, `null` in `enum`/`const`, no
`type`, or any of `$ref`, `anyOf`, `oneOf`, `allOf`, `not`, `if`.
`malformed_calls` counts a required field sent as a rejected `null` as
missing, so the model is re-asked with `path (sent as null)`; before the
calls run, optional rejected nulls are dropped from the input
(`drop_rejected_nulls`). Recording: the history keeps the model's call
unchanged (append-only; provider blocks round-trip), and the `tool_call`
event carries the repaired input, which is what approvals, hooks, loop guards
and the tool see. No protocol change. Nested objects are not touched.

Tests: `tool_input::tests::null_truth_table`,
`values_and_required_fields_are_never_dropped`, and
`null_arguments_the_schema_rejects_are_repaired_or_reasked` in
`oxgraft-core/tests/agent_loop.rs` (fails on the old code). SPEC-0003 AC95,
AC96. On by default: it only changes calls that violate the tool's own
schema, which would otherwise fail or be re-asked.

## Evaluation

Unit and end-to-end tests cover the behaviour (oxgraft-core `malformed_tool_calls_are_requeried_out_of_history`, `unknown_tools_and_bad_input_become_errors`). A comparative
evaluation against the `baseline` profile on agentic-arena tasks is pending (ROADMAP M4).

## Decision

Pending maintainer review.

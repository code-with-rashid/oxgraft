---
id: GRAFT-0101
title: Structured final answers with a JSON schema
kind: adopt
status: trial
seam: session
donor: codex
donor_version: ""
license: Apache-2.0
origin: clean-room
strategy: ""
opened: 2026-11-25
decided: ""
---

## Observation

Codex `exec --output-schema` makes the final message conform to a JSON schema for use in scripts and CI.

## Why it matters

Scripts that consume an agent's answer need machine-readable output; prose answers break pipelines.

## Hypothesis

Headless runs can feed their result straight into other tools.

## Implementation

`--output-schema FILE` adds the schema to the system prompt and checks the final answer with a small validator (type, required, properties, items, enum; code fences tolerated); problems go back to the model, sharing the finish-check budget. The answer is printed (and written by `--output-last-message`) as compact JSON.

## Evaluation

Unit and end-to-end tests cover the behaviour (oxgraft-core `checks_answers_against_a_schema`; oxgraft-cli e2e `output_schema_yields_valid_json`). A comparative
evaluation against the `baseline` profile on agentic-arena tasks is pending (ROADMAP M4).

## Decision

Pending maintainer review.

## Revision (2026-11-25, independent review)

An answer that still did not match after the retries ended the run as success. Now it stops the run (exit 3) with the problems; schema retries have their own budget instead of sharing --until's; subagents no longer get the JSON-only instruction; fences tagged JSON in any case are accepted.

## Review fix (iteration 594): union types and integral numbers

The validator read `type` only as a single name, so the usual optional field
`"type": ["integer", "null"]` was skipped and any value passed (fail open),
and `1.0` was refused as an integer although JSON Schema counts it as one,
which sent the model back for nothing until the run stopped. `type` may now
be a list (any name matches), and a number with no fractional part is an
integer (SPEC-0006 AC308; test `union_types_and_integral_numbers`). Keywords
the checker doesn't support (`$ref`, `anyOf`, `additionalProperties`, …) are
still ignored; refusing such schemas up front is left for a later change.

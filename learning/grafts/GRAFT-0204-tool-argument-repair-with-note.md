---
id: GRAFT-0204
title: Repair common tool-argument slips before validation and tell the model
kind: adopt
status: proposed
seam: tools
donor: command-code
donor_version: "npm@1.96.1"
license: UNLICENSED
origin: clean-room
strategy: ""
opened: 2026-12-09
decided: ""
---

## Observation

Command Code (closed source, aimed at open models) documents a repair layer
that every tool call passes before it runs: JSON-stringified arrays and
objects are parsed, bare scalars are wrapped in arrays, string numbers and
booleans are coerced, markdown-wrapped paths are stripped, null placeholders
are dropped, and "dozens of parameter aliases" are renamed to the canonical
name (`path` → `file_path`, `query` → `pattern`, `oldValue` → `old_string`,
`cmd` → `command`). A required field still missing after repair gets one
consolidated correction. Each repair that fired is **prepended to the result
as a `<repair_note>`** "so the model learns the canonical shape", and logged
as telemetry (rule names only)
([tools.md, "What every tool call gets for free"](https://unpkg.com/command-code@1.96.1/dist/bundled/command-code-knowledge/reference/tools.md)).
The changelog claims "36K+ repair variations fixed across 29 models" (0.28.0)
and added read/edit/glob alias repairs in 0.30.0
([CHANGELOG](https://unpkg.com/command-code@1.96.1/CHANGELOG.md)). These are
vendor claims; the source is closed and was not read.

Oxgraft today: `oxgraft-core/src/tool_input.rs` drops optional `null`s the
schema rejects and re-asks for required ones (GRAFT-0044); every other slip
(a stringified array, `"5"` for an integer, `path` for `file_path`) is a
malformed call that costs a re-ask round trip, up to 2 times.

## Why it matters

Open-weight and smaller models drift from tool schemas far more than frontier
models, and many OpenAI-compatible providers don't enforce schemas. A re-ask
costs a full model call and context; a deterministic repair costs nothing.
The note keeps the repair honest: the model sees what was changed and can
stop making the slip.

## Hypothesis

With a small fixed rule set (stringified JSON for array/object properties,
string → integer/number/boolean when the schema says so and the parse is
exact, single value → one-element array, and a per-tool alias table limited
to unambiguous names absent from the schema), on the eval tasks with an
open-weight model through an OpenAI-compatible preset:

- malformed-call re-asks drop by at least half,
- pass rate does not fall, and tokens per task do not rise,
- no repair ever changes a call that was already valid (unit-tested truth
  table: valid inputs are byte-identical after repair).

Reject if re-asks fall by less than 25%, or if any eval transcript shows a
repair that changed the meaning of a call (e.g. an alias that collided with a
real parameter).

## Implementation

Not started. Extends GRAFT-0044's preflight in `oxgraft-core/src/tool_input.rs`
behind an opt-in (`argument_repair`). Same recording rule as 0044: the history
keeps the model's call unchanged (append-only), the `tool_call` event carries
the repaired input, which is what approvals, hooks, loop guards and the tool
see; the result text starts with a short note naming each repair. Aliases come
from each tool's own definition (tools declare them), not a global table, so
MCP tools get type coercion only. Approval rules must match the repaired
input; a test should show a deny rule on `command` still catches a call sent
as `cmd`. Clean-room: built from the public docs only.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

## Decision

Pending.

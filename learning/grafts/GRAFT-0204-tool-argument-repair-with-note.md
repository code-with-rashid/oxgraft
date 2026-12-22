---
id: GRAFT-0204
title: Repair common tool-argument slips before validation and tell the model
kind: adopt
status: trial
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

Iteration 496. Opt-in, off by default: `argument_repair = true` in the config
(`AgentConfig::argument_repair`); a core extension of GRAFT-0044's preflight,
not a strategy, in `crates/oxgraft-core/src/tool_input.rs` (`repair`,
`preflight`, `repair_note`) with small hooks in `agent.rs`. Clean room: built
from the public docs and changelog only; no Command Code code was read.

What it does:
- Runs before the malformed-call check (GRAFT-0044, SPEC-0003 AC8), so a slip
  it fixes costs no re-ask; a call still malformed after repair is re-asked as
  before.
- Coercion, top-level properties only, and only when the property schema has
  one plain `type` (no `enum`, `const`, `$ref` or composition) and the value
  has another type: a string holding exactly a JSON array/object; an exact
  integer string (`"5"`; not `"05"`, `" 5"`, `"5.0"`); a plain decimal for
  `number` (no exponent); `"true"`/`"false"`; a lone scalar for an array whose
  `items` type matches. String-typed properties are never touched, so a path
  or command is never rewritten; a valid call is used byte for byte as sent
  (unit truth table `valid_calls_are_never_repaired`).
- Aliases: a small table in `tool_input.rs` for the built-in tools only
  (`file_path`/`filePath` → `path` for read/write/edit, `contents` → `content`,
  `cmd` → `command`, `query`/`regex` → `pattern` for grep), applied only when
  the schema has the canonical name and not the alias, the canonical name was
  not sent, and exactly one alias was. **Deviation:** the plan said tools
  declare their own aliases; that would add to the `Tool`/`ToolSpec` seam
  (ADR needed), and a schema extension keyword would be sent to providers, some
  of which reject unknown keywords. The table keyed by built-in tool name keeps
  the seams unchanged; MCP and custom tools get type coercion only. Moving the
  aliases onto tools is left for an ADR if the trial is promising.
- Recording: the history keeps the model's call unchanged (append-only); the
  `tool_call` event carries the repaired input, which is what approvals,
  hooks, loop guards and the tool see. A new protocol event
  `tool_input_repaired { id, tool, repairs }` (added, nothing renamed;
  protocol 1) comes right before that `tool_call`. The tool result starts with
  `[Arguments repaired before the call: … Send them in this form next time.]`
  whatever the outcome (also on a denial), so the model learns the shape.
- Not done: markdown-wrapped path stripping and null-placeholder handling
  beyond GRAFT-0044 (both change string values, which this trial never does),
  telemetry counters, and a consolidated correction for still-missing fields
  (the AC8 re-ask already names them).

SPEC-0003 AC162-AC164, SPEC-0006 AC239; tests `tool_input::tests::repair_truth_table`,
`valid_calls_are_never_repaired`, `aliases_are_renamed_only_when_unambiguous`,
`preflight_drops_nulls_then_repairs_only_when_on` (unit),
`argument_repair_fixes_slips_and_tells_the_model`,
`without_argument_repair_slips_are_reasked`,
`approvals_see_repaired_arguments` (core, mock provider; a deny rule on
`secret.env` still catches `file_path` and `cmd` calls). Evaluation needs an
open-weight model through an OpenAI-compatible preset (re-ask counts per task).

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

## Decision

Pending.

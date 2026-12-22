---
id: GRAFT-0153
title: Typed edit and tool failure kinds in tool_result
kind: adopt
status: trial
seam: tools
donor: oh-my-pi
donor_version: "v19.4.9"
license: MIT
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

Oh My Pi gives its edit failures typed kinds instead of only a message
([3c2b968909](https://github.com/can1357/oh-my-pi/commit/3c2b968909); idea
taken from the commit, re-implemented here). Oxgraft's `tool_result` event had
`ok` and the message text only, so the eval runner and any client counting
"edit not found" against "file not read" against "user declined" had to match
message strings, which change whenever a message is reworded.

## Why it matters

Edit failure modes are the main signal for comparing edit formats
(`search_replace` against `apply_patch`, fuzzy matching on or off). Typed kinds
make that a `jq` one-liner and survive message rewording.

## Hypothesis

With `error_kind`, eval reports can break failed tool calls down by kind with
no string matching; no change for the model (it sees the same messages).

## Implementation

ADR 0010: `ToolOutput` (seams) gains `error_kind: Option<ToolErrorKind>` and
`ToolOutput::failed(kind, ..)`; `EditError` converts into a kind. The `edit`
tool (`crates/oxgraft-tools/src/files.rs`) reports `no_match`,
`ambiguous_match`, `malformed_edit`, `no_change`, `non_utf8` (also `write`)
for single, legacy `old_string` and batch edits. Core
(`crates/oxgraft-core/src/agent.rs`) reports `not_read`, `stale_file`
(including a change during the approval prompt), `denied` (deny rule,
declined ask, pre_tool hook), `unknown_tool` and `loop_guard`. The
`tool_result` event gains optional `error_kind` (omitted when `None`;
protocol version unchanged). No string matching anywhere. `oxgraft stats` is
not extended: it reads saved sessions, which don't keep the kind. SPEC-0002
AC27; tests `error_kinds_have_protocol_names`, `edit_failures_have_kinds`,
`tool_results_carry_error_kinds`, `version_1_lines_still_parse`.

## Evaluation

Instrumentation: the tests are the evidence.

## Decision

Pending.

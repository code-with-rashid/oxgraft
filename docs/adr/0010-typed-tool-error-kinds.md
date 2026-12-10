---
status: accepted
date: 2026-12-08
---

# ADR 0010: Tool results carry a typed error kind

## Context

Clients, evals and `oxgraft stats`-style reports want to know *why* tool calls
fail: an edit whose search text was not found is a different problem from one
that was not read first, or one the user declined. Oh My Pi types its edit
failures for this reason (GRAFT-0153). Oxgraft only had a message string and
`is_error`, so counting failure modes meant matching message text, which breaks
whenever a message is reworded.

Most kinds are decided in core (read-before-edit, stale file, approval denials,
unknown tools, the loop guard), but the edit failures (`no_match`,
`ambiguous_match`, `no_change`, `non_utf8`) are decided inside the `edit` tool
in `oxgraft-tools`, which returns a `ToolOutput`. Core cannot see them without
either parsing the message or a field on `ToolOutput`, which lives in
`oxgraft-seams` and changes only with an ADR.

## Decision

- `ToolOutput` (seams) gains `error_kind: Option<ToolErrorKind>`. `ok()` and
  `error()` set `None`; a new `ToolOutput::failed(kind, content)` sets it.
  `ToolErrorKind` is a `#[non_exhaustive]` enum with a stable `snake_case`
  name (`as_str`): `no_match`, `ambiguous_match`, `malformed_edit`,
  `stale_file`, `not_read`, `non_utf8`, `no_change`, `denied`,
  `unknown_tool`, `loop_guard`. `EditError` converts into it, so edit formats
  need no change.
- The kind is not shown to the model (the message already explains the
  failure) and is not stored in the session history.
- The `tool_result` event gains an optional `error_kind` string, omitted when
  `None`. This is an append-only protocol change; the protocol version stays 1.

## Consequences

- Every literal `ToolOutput { .. }` must name the field; there was one, in
  core, using `..output`.
- New kinds can be added without a protocol bump (clients must accept unknown
  values); renaming one is a breaking change.
- `oxgraft stats` reads saved sessions, which don't keep the kind, so it does
  not count kinds; event-stream consumers (evals, CI) can.

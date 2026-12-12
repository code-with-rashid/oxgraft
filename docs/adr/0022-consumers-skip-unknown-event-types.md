---
status: proposed
date: 2026-12-10
---

# ADR 0022: Consumers of the event stream skip event types they don't know

## Context

ADR 0004 makes the event protocol append-only: events and fields are never
removed or renamed, and new optional fields need no `PROTOCOL_VERSION` bump.
New event *types* are added the same way (ten since protocol version 1,
e.g. `provider_fallback`, `cache_miss`), which is right: a bump for every
new type would make the version meaningless.

`docs/headless.md` tells clients "Ignore what you don't recognise." The
Rust crate does not: `Event` is an internally tagged enum (`#[serde(tag =
"type")]`) with no catch-all, so `Event::from_jsonl` fails on any line whose
`type` an older `oxgraft-protocol` doesn't know (`unknown variant
'some_future_event'`). The repo's own consumers disagree on what to do:
`crates/oxgraft-cli/tests/e2e.rs` panics on such a line,
`crates/oxgraft-cli/tests/sandbox_expansion.rs` drops every line that fails
to parse, malformed or not. A consumer built against an older crate (the
arena, a UI) breaks on the first new event of a newer binary
(review-providers finding 6).

The protocol itself must not change shape: the JSONL lines stay as they are.

## Options

1. **A `#[serde(other)] Unknown` unit variant on `Event`.** Works with
   internally tagged enums; one line. But the variant drops the type name
   and payload, so a consumer can't log or forward what it skipped, and
   `Unknown` would also serialize (`{"type":"unknown"}`), a value no
   producer should ever write. Downstream exhaustive `match`es gain an arm.
2. **Change `from_jsonl` to return `Result<Option<Event>, _>`** (`None` for
   an unknown type). Clean for callers, but a breaking signature change of
   a public function, so a crate major version, for a rule that is about
   leniency.
3. **An additive lenient parser next to `from_jsonl`.** `Event::parse_line`
   returns `Result<Line, serde_json::Error>` with
   `Line::Event(Event)` or `Line::Unknown { kind: String, raw: serde_json::Value }`
   for a well-formed JSON object whose `type` is a string `Event` doesn't
   know. Malformed JSON, a missing `type`, or a known type with bad fields
   stay errors. `from_jsonl` keeps its strict behaviour (the repo's tests
   want strictness for events Oxgraft itself writes). `Event` gets
   `#[non_exhaustive]`, which states what ADR 0004 already implies: new
   variants appear without a version bump.
4. **Document only.** Put the client rule in ADR 0004 and the crate docs;
   leave each consumer to pre-read `type` itself. Cheapest, but every Rust
   consumer re-implements the same check, and the shipped crate keeps the
   failing default.

## Decision (proposed)

Option 3, plus the written rule of option 4:

- ADR 0004 and `crates/oxgraft-protocol/src/lib.rs` state the client rule:
  *a consumer must skip (and may log) a line whose `type` it doesn't know;
  it must not fail on it. A line that is not valid JSON, has no `type`, or
  has a known `type` with invalid fields is an error.* `docs/headless.md`
  already says the first part; it gains the second.
- `oxgraft-protocol` adds `Line` and `Event::parse_line` as above, and marks
  `Event` `#[non_exhaustive]`.
- Consumers in this repo move to `parse_line`: `e2e.rs` skips `Unknown`
  lines and still panics on malformed ones; `sandbox_expansion.rs` stops
  dropping malformed lines silently.
- `PROTOCOL_VERSION` stays 1: nothing on the wire changes.

## Consequences

- Consumers built against this crate keep working when a newer Oxgraft
  adds event types; they can still see what they skipped.
- `#[non_exhaustive]` makes downstream crates add a wildcard arm once.
  Within this workspace it has no effect (the attribute binds only other
  crates).
- New acceptance criteria (SPEC-0004, headless output): `parse_line` of a
  well-formed line with an unknown `type` returns `Unknown` with that type
  and the raw object; malformed JSON, a missing `type` and a known type with
  bad fields are errors; every event Oxgraft writes parses as `Line::Event`.
- If the maintainer prefers option 1 or 4 instead, this record should say
  why, so the question is not reopened.

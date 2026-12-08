---
id: GRAFT-0154
title: A context_compacted event in the protocol
kind: adopt
status: trial
seam: session
donor: openhands
donor_version: "sdk v1.66.0"
license: MIT
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

OpenHands records each condensation as a typed event in its event stream (a
`Condensation` event naming the events forgotten and the summary), so
clients and replays see when context was condensed without parsing logs
([`event/condenser.py` at v1.66.0](https://github.com/OpenHands/software-agent-sdk/blob/v1.66.0/openhands-sdk/openhands/sdk/event/condenser.py);
idea only, re-implemented). Oxgraft announced compaction only in a `warning`
whose text ("context compacted (N messages summarised)") the eval runner
matched with a regex, so rewording the warning would silently zero the
compaction count, and there was no way to tell a threshold compaction from an
overflow retry or `/compact`.

## Why it matters

Compactions are a cost and quality signal in evals (each one is an extra
model call and a lossy summary); the reason tells whether the configured
`context_window` is too large (overflow) or working as intended (threshold).

## Hypothesis

A typed event makes compaction counts in eval reports robust to message
changes and lets them be split by reason; no change to agent behaviour.

## Implementation

`crates/oxgraft-protocol`: new append-only event `context_compacted {reason,
messages, tokens_before, tokens_after}` (protocol version unchanged).
`crates/oxgraft-core/src/agent.rs`: `compact` takes the reason (`threshold`,
`overflow`, `manual`) and emits the event after the existing warning, with
the number of messages summarised and estimated history tokens before and
after. `scripts/eval.mjs` counts `context_compacted` events and falls back to
the warning text for older binaries. SPEC-0006 AC5 (extended);
`docs/headless.md`. Tests `compacts_context_and_continues`,
`sessions_compact_on_request`, `context_overflow_compacts_and_retries_once`,
`events_round_trip_through_jsonl`; `node scripts/eval.mjs --smoke`.

## Evaluation

Instrumentation: the tests and the smoke run are the evidence.

## Decision

Pending.

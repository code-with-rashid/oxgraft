---
id: GRAFT-0151
title: Loop guard catches repeating cycles
kind: adopt
status: trial
seam: session
donor: forgecode
donor_version: "v2.14.0"
license: Apache-2.0
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

Forge's doom-loop hook looks for repeating patterns in the recent tool calls,
not just one call repeated, and tells the model to change course
([doom_loop.rs at v2.14.0](https://github.com/tailcallhq/forgecode/blob/v2.14.0/crates/forge_app/src/hooks/doom_loop.rs);
behaviour only, re-implemented without copying). Oxgraft's guard (GRAFT-0007,
`LOOP_LIMIT` in `crates/oxgraft-core/src/agent.rs`) blocked only a 4th
identical consecutive call, so a model alternating `read a.rs` / `bash cargo
test` (or any two-to-four-step loop with unchanged inputs) ran until
`max_turns`.

## Why it matters

Cycles are the common shape of a stuck model: it reads, runs, reads, runs,
with nothing changed in between. Each lap costs a turn and context.

## Hypothesis

Blocking the call that would complete a third identical lap, with a message
naming the cycle, ends doom loops earlier (fewer wasted turns on stuck runs)
without blocking progress: any change of input (an edit in between, a
different test filter) breaks the cycle. Measured by the share of failed eval
runs that end at `max_turns`.

## Implementation

`crates/oxgraft-core/src/agent.rs`: `repeating_cycle` checks whether the
next (tool, input) completes a cycle of period 2-4 (not all one call)
repeated three times at the tail of `state.recent` (kept at 20 entries,
asserted to be at least 12). The call is not run and not recorded; it gets an
error result naming the tools (`` `ls` -> `read` ``) and a `warning` event
"blocked a repeating cycle of calls ...". The identical-call guard is
unchanged and runs first. A core stability guard, not a strategy (same place
as GRAFT-0007). SPEC-0003 AC2 (extended); tests `finds_repeating_cycles`,
`blocks_repeating_cycles_of_calls`.

## Evaluation

A guard: the tests are the evidence. Eval runs should show no task newly
failing because of a block.

## Decision

Pending.

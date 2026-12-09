---
id: GRAFT-0202
title: Forks keep the pinned prompt and the instruction snapshot at the fork point
kind: adopt
status: trial
seam: session
donor: opencode
donor_version: "v2.5.0"
license: MIT
origin: clean-room
strategy: ""
opened: 2026-12-09
decided: ""
---

## Observation

OpenCode v2.5.0 starts forks and reverts from the instruction state at their
boundary ([#69000](https://github.com/anomalyco/opencode/pull/69000),
[instruction-state.ts at v2.5.0](https://github.com/anomalyco/opencode/blob/v2.5.0/packages/core/src/session/instruction-state.ts)).
`InstructionState.at(seq)` rebuilds what the model was shown through a given
message: the epoch's baseline instructions plus every instruction-update notice
up to that message. A revert keeps the baseline, and with it the prompt cache,
and refolds only the surviving updates. Only when the state cannot be rebuilt
(the boundary is before the epoch start, or a notice has no recorded delta) is
it cleared, so the next step pins a fresh baseline. The changelog says why: "so a
revert keeps its prompt cache". Before this fix a revert cleared the state.

Policy `adapt` allows adapting code; this record uses the behaviour only (the
data model differs: OpenCode stores per-message deltas in SQLite), so origin is
`clean-room`.

Oxgraft today (`crates/oxgraft-core/src/session.rs`, `Session::fork`) builds
the fork with `Session::new` and copies `messages`, `compactions` and
`archived_messages`, but not `pinned_prompt` or `shown_instructions`. With
`pin_system_prompt` on (GRAFT-0160), the fork's first turn pins again
(`Agent::instruction_update`), with **today's date** and the **current**
instructions (`Agent::pinned_base`). So:

- the first request of every fork has a different system prompt from the
  source, and the provider's prompt cache misses on the whole copied history,
  even when nothing changed but the date;
- `<context_update>` messages copied from the source describe changes relative
  to the source's pinned prompt; after re-pinning, the new prompt already has
  them, so the model sees diffs that no longer apply to its system prompt.

## Why it matters

Forking is how a user tries a second approach from a good point (GRAFT-0049).
Those histories are long, so the first request of a fork is the most expensive
one to miss the cache on. GRAFT-0160 exists to keep that prefix stable; forks
are the one path that throws it away.

## Hypothesis

With `pin_system_prompt` on, the first request of a fork sends the same system
prompt bytes as the source's last request at the fork point, and the provider
reports a cache read for the copied prefix. Measured with the mock provider
(system prompt equality) and once with the Anthropic provider (`cache_read`
tokens on the fork's first request, and the `cache_miss` event of GRAFT-0188
not firing).

Reject if keeping the source's pinned prompt ever makes a fork run under
different base instructions than the profile in use (the re-pin rule of
SPEC-0003 AC153 must still win), or if the fork's model sees instructions
that differ from what is on disk without a `<context_update>` saying so.

## Implementation

Done in iteration 490 (SPEC-0003 AC157-AC161). No seam change, no new flag:
`oxgraft-core` only, active wherever `pin_system_prompt` is on.

- `Session::fork(keep)` (`crates/oxgraft-core/src/session.rs`) copies
  `pinned_prompt` and `shown_instructions` unless a user message in
  `messages[keep..]` carries a `<context_update>` (each one moved the
  snapshot past the fork point). Otherwise both stay `None` and the fork pins
  afresh at its first turn, as before (fail safe: a cache miss, never a wrong
  view). The simple rule was enough; per-message snapshots (OpenCode's
  `InstructionState.at(seq)`) were not needed.
- The fork's next turn goes through `Agent::instruction_update` unchanged:
  instructions changed on disk since the fork point arrive as one
  `<context_update>`, and a fork run under other base instructions is pinned
  again with the AC153 warning.
- Tests: `session::fork_tests::forks_keep_the_pin_valid_at_the_fork_point`
  (unit), and in `crates/oxgraft-core/tests/agent_loop.rs`
  `a_fork_keeps_the_pinned_prompt_and_the_cache` (mock prompt cache: before
  the fix the fork's first request was a harness-caused `system_changed`
  `cache_miss`; now it reads the copied prefix),
  `a_fork_before_an_instruction_update_pins_afresh`,
  `a_fork_under_another_base_is_pinned_again`,
  `a_fork_without_pinning_is_unchanged`.

Default: follows `pin_system_prompt` (opt-in until GRAFT-0160 is evaluated).

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

Commands used, so anyone can rerun it.

## Decision

Pending.

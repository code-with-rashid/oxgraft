---
id: GRAFT-0202
title: Forks keep the pinned prompt and the instruction snapshot at the fork point
kind: adopt
status: proposed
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

No seam change; `oxgraft-core` only, behind the existing `pin_system_prompt`.

- `Session::fork(keep)`: copy `pinned_prompt`. Copy `shown_instructions`
  only when it is valid at `keep`: forking the whole session, or no
  `<context_update>` in `messages[keep..]` (each one moved the snapshot after
  the fork point). Otherwise leave `shown_instructions` as `None`, which
  re-pins as today (fail safe: cache miss, never a wrong view).
- Better, optional: record the instruction snapshot on the message that
  carries each `<context_update>` (or a message index alongside
  `shown_instructions`) so a mid-history fork can rebuild it exactly, as
  OpenCode does. Only if the simple rule misses often.
- The next turn of the fork then sends a `<context_update>` for anything that
  changed on disk since the fork point, as it does for a resumed session.
- The pinned-under-other-base check in `instruction_update` is unchanged, so a
  fork run with another profile still re-pins with its warning.
- Tests (SPEC-0003, new AC): whole fork keeps the pinned prompt byte for byte;
  fork before a `<context_update>` re-pins; fork after an instruction change on
  disk gets one `<context_update>`; fork under another base prompt re-pins with
  the warning.

Default: on wherever `pin_system_prompt` is on (no new flag); the setting itself
stays opt-in until GRAFT-0160 is evaluated.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

Commands used, so anyone can rerun it.

## Decision

Pending.

---
id: GRAFT-0137
title: Retry a stalled stream once and cap stream lifetime
kind: adopt
status: trial
seam: provider
donor: qwen-code
donor_version: "v0.29.6"
license: Apache-2.0
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

Qwen Code found that a stream that stalls (some providers hold back large tool
arguments until complete) stalls again on every replay, burning five full
idle timeouts. It now retries such a stall once, explains why, and also guards
a stream's total lifetime
([stream-guards.ts at v0.29.6](https://github.com/QwenLM/qwen-code/blob/v0.29.6/packages/core/src/core/stream-guards.ts),
[f5388d2](https://github.com/QwenLM/qwen-code/commit/f5388d2379f352379953a9e673691de56b2473e7)).

Oxgraft: 180 s idle timeout × `max_attempts` 6 = up to 18 minutes before a
stalled run fails, and no cap for a stream that keeps trickling bytes.

## Why it matters

A run that looks hung for 18 minutes is abandoned by users and burns CI time.

## Hypothesis

A permanently stalling provider fails after 2 attempts (≈ 6 min) instead of 6
(≈ 18 min), with a message naming the stall (verified by test).

## Implementation

`oxgraft-providers/src/http.rs`: idle read timeouts become
`"stream stalled: …"` errors; a stream past `OXGRAFT_STREAM_MAX_SECS` (default
1800 s) is cut off the same way. `oxgraft-core/src/retry.rs` retries such an
error once. Tests: `idle_timeouts_are_stalls`,
`streams_past_their_lifetime_are_cut_off`, `stalled_streams_are_retried_only_once`.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

Reliability fix verified by unit tests.

## Decision

Pending.

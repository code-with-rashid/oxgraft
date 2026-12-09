---
id: GRAFT-0188
title: Detect prompt-cache misses and name their cause
kind: adopt
status: proposed
seam: context
donor: jcode
donor_version: "v1.5.0"
license: MIT
origin: clean-room
strategy: ""
opened: 2026-12-09
decided: ""
---

## Observation

jcode runs a KV-cache monitor inside its daemon
([kv_cache_monitor.rs at v1.5.0](https://github.com/1jehuang/jcode/blob/v1.5.0/crates/jcode-base/src/kv_cache_monitor.rs),
[HARNESS.md § KV cache](https://github.com/1jehuang/jcode/blob/v1.5.0/docs/HARNESS.md#kv-cache)).
Before each provider request it records a signature (hash of the static system
prompt, hash and count of the tool definitions, one hash per message) and the
route (provider, account, model, upstream provider, cache TTL). After the
response it compares the provider-reported cache read with what the previous
request made cacheable; a shortfall above a floor (1,024 tokens; 2,048 for
OpenAI and 3,072 for Gemini, whose implicit caches routinely leave the tail of
the previous request uncached, refined per session from observed gaps) becomes
a `KvCacheMiss` event with one reason, checked in this order:
`provider_switch`, `account_switch`, `model_switch`, `upstream_switch`,
`expired` (idle past a known TTL), `system_changed`, `tools_changed`,
`compaction` (the provider compacted), `prefix_changed` (an earlier message
differs), `daily_rollover`, `zero_read`, `low_read`. The three prefix reasons
are marked **harness-caused**: they "should essentially never happen and
indicate a bug unless documented". Every client gets the same event; the TUI
shows a "cache went cold" notice.

jcode is MIT (policy `adapt`), but this proposal is written from its docs and
the behaviour of the module; an implementation should be written fresh
(origin `clean-room`), or the origin changed to `adapted` with a NOTICE entry if
code is reused.

## Why it matters

Oxgraft already sends a prompt-cache key and reports cached input tokens
(GRAFT-0146, ADR 0009), pins the system prompt (GRAFT-0160), defers MCP schemas
(GRAFT-0167) and prunes with cache cost in mind (GRAFT-0111, GRAFT-0155). Each
of these exists to keep the cached prefix stable, but nothing checks that it
stays stable: a regression that rewrites an earlier message, reorders tools or
changes the system prompt mid-session costs the whole prefix on every turn and
shows only as a lower cached share in aggregate usage, if anyone looks. Naming
the cause per request turns a silent cost regression into a visible, testable
event, and separates what Oxgraft did (system/tools/prefix changes) from what
it can't help (model switch, TTL expiry, provider rollover).

## Hypothesis

With the monitor on, a scripted multi-turn mock session (and a recorded
Anthropic/OpenAI session) produces **no `harness_caused` cache-miss events** on
the default profile, and each deliberate change (switching model, toggling a
tool, editing an earlier message in a test build, `/compact`) produces exactly
one event with the matching reason. Measured on real providers: false alarms
(misses on byte-identical appends) under 1 in 50 requests for OpenAI and
Gemini after the tail-gap tolerance. Reject if the tolerance can't get false
alarms that low, or if the event never fires on a harness-caused change
across the eval set (no value over GRAFT-0146's counters).

## Implementation

Not implemented. Sketch: core already builds every `CompletionRequest` and
receives `Usage::cached_input_tokens`; a monitor in core (no strategy, like the
loop guard) keeps the previous request's signature and route and emits an
append-only `cache_miss { reason, missed_tokens, harness_caused }` protocol
event (no `PROTOCOL_VERSION` bump). Expected-cacheable size can come from the
previous request's `input_tokens`. Providers that report no cache usage (or
no prompt cache) are skipped, never flagged. The human renderer prints
harness-caused misses as warnings; others stay in the JSONL only. Needs an ADR
only if the provider seam must report a TTL or account.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

## Decision

Pending.

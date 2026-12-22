---
id: GRAFT-0146
title: Send a prompt-cache key and report cached input tokens
kind: adopt
status: trial
seam: provider
donor: openhands
donor_version: "v1.66.0"
license: MIT
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

OpenHands' SDK gives every LLM call a context with the conversation id and
sends it as the provider's cache-routing key (`prompt_cache_key` for OpenAI,
a session id for OpenRouter), and it records cached prompt tokens from the
usage block so cache hit rates are visible
([`call_context.py` at v1.66.0](https://github.com/OpenHands/software-agent-sdk/blob/v1.66.0/openhands-sdk/openhands/sdk/llm/call_context.py)).
Behaviour only; no code was copied.

Oxgraft sent no key, so OpenAI could route turns of one session to cold
caches, and it reported no cached tokens: the Anthropic provider folded
`cache_read_input_tokens` into `input_tokens`
(`oxgraft-providers/src/anthropic.rs`) and OpenAI's
`prompt_tokens_details.cached_tokens` was ignored.

## Why it matters

Long agent sessions resend the same growing prefix every turn; cache hits are
most of the cost saving. Without a key the hit rate depends on luck, and
without the number nobody can tell whether a change (pruning, compaction,
prompt edits) broke caching.

## Hypothesis

Every turn request of a session carries its id; the OpenAI preset sends it as
`prompt_cache_key`, OpenRouter as `session_id`, other presets send neither;
`Usage::cached_input_tokens` is filled from OpenAI and Anthropic responses
while `input_tokens` keeps its total meaning (verified by tests). Measured
later: cached share of input tokens on a multi-turn OpenAI eval rises.

## Implementation

Seam change in [ADR 0009](../../docs/adr/0009-prompt-cache-key-and-cached-usage.md):
`CompletionRequest::session_id` and `Usage::cached_input_tokens`
(`#[serde(default)]`, so old sessions load). Core sets `session_id` on turn
and compaction requests (`agent.rs`). `openai.rs` adds the preset-specific
field in `request_body` and reads `prompt_tokens_details.cached_tokens` (or a
top-level `cached_tokens`, capped at `prompt_tokens`); `anthropic.rs` also
reports `cache_read_input_tokens` on its own. The `session_finished` event
gains optional `cached_input_tokens` (omitted when 0, protocol stays 1); the
human renderer shows `N in (M cached)` and `sessions --json` adds the field.

Tests: `prompt_cache_key_and_cached_tokens_over_http` (local fake server),
`requests_carry_the_session_id` (core), `usage_without_cached_tokens_still_loads`
(seams), the updated provider parse tests and the protocol round trip.

## Evaluation

Not yet: needs a multi-turn run against the OpenAI API to compare cached
share with and without the key.

## Decision

Pending.

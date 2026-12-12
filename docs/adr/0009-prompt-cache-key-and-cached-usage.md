---
status: accepted
date: 2026-12-08
---

# ADR 0009: Requests carry the session id; usage reports cached input tokens

## Context

Provider prompt caches cut cost and latency on long sessions, and Oxgraft
already keeps the request prefix stable for them (ADR 0008's sticky pruning,
Anthropic `cache_control`). Two things were missing (GRAFT-0146, after
OpenHands' `call_context.py`):

- OpenAI routes its cache by `prompt_cache_key` and OpenRouter keeps a
  `session_id` on one upstream. Without a stable key, requests from one
  session can land on machines with a cold cache. The provider had no stable
  id to send: `CompletionRequest` carried none.
- `Usage` had no way to say how much of the input came from the cache. The
  Anthropic provider folded `cache_read_input_tokens` into `input_tokens`
  and OpenAI's `prompt_tokens_details.cached_tokens` was dropped, so nobody
  could see whether caching worked.

Both types live in `oxgraft-seams`, which changes only with an ADR.

## Decision

- `CompletionRequest` gains `session_id: Option<String>`. Core sets it to the
  session's id on every turn and compaction request; one-off requests (commit
  messages, `doctor`) send `None`. Providers decide whether to use it: the
  OpenAI preset sends `prompt_cache_key`, the OpenRouter preset sends
  `session_id`; every other preset is unchanged, because strict servers may
  reject unknown fields. Subagents run in their own session, so they get
  their own key.
- `Usage` gains `cached_input_tokens: u64`, `#[serde(default)]` so sessions
  saved before it still load. It is the part of `input_tokens` read from the
  cache; `input_tokens` keeps its meaning (all input, cached or not), so
  budgets, compaction triggers and stats are unchanged.
- The `session_finished` event gains an optional `cached_input_tokens`
  (omitted when zero). This is an append-only protocol change; the protocol
  version stays 1.

## Consequences

- Every literal `CompletionRequest { .. }` and `Usage { .. }` must name the new
  fields; there are few and all are in this repository.
- The session id is sent to OpenAI and OpenRouter. It is a local id (start
  time plus a random suffix) with no user data in it.
- Cache-write tokens (Anthropic `cache_creation_input_tokens`) are still only
  counted inside `input_tokens`; a later field can split them out the same way
  if pricing needs it.

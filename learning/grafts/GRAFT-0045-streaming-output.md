---
id: GRAFT-0045
title: Stream model output through the provider seam
kind: adopt
status: trial
seam: provider
donor: opencode
donor_version: ""
license: MIT
origin: clean-room
strategy: ""
opened: 2026-11-25
decided: ""
---

## Observation

Every reviewed harness (OpenCode, Codex, Claude Code, Gemini CLI, Aider, …) streams model output; Oxgraft printed replies only when complete. No code was adapted: the design follows the public Anthropic and OpenAI streaming formats.

## Why it matters

Without streaming, long replies look like a hang, and users can't interrupt early when the model heads the wrong way.

## Hypothesis

Interactive use feels responsive with no change to agent behaviour, since the completion is identical.

## Implementation

`Provider::stream` (default: complete, then report once; ADR 0007). Anthropic and OpenAI-compatible providers rebuild the blocking response body from SSE events and reuse their response parsers; OpenAI-compatible falls back to a plain request on a 4xx. Core emits `text_delta` events; the terminal renderer prints them live. `stream = false` / `OXGRAFT_STREAM=0` turns it off.

## Evaluation

Unit and end-to-end tests cover the behaviour (oxgraft-providers `stream_events_rebuild_the_response`, `stream_chunks_rebuild_the_response`, `anthropic_streams_over_http`, `openai_compatible_streams_over_http`, `parses_server_sent_events`; oxgraft-core `replies_stream_as_text_deltas_then_full_messages`). A comparative
evaluation against the `baseline` profile on agentic-arena tasks is pending (ROADMAP M4).

## Decision

Pending maintainer review.

## Review fix (iteration 555)

The SSE reader dispatched whatever data it held at EOF, so a connection that
closed in the middle of a `data:` line handed half a JSON object to the
parser: a `Protocol` error, never retried and never moved down the fallback
chain, while a cut between events was `Transient`. A last line with no newline
is now an interrupted stream (`Transient`, SPEC-0001 AC128). Tests: http
`a_stream_cut_mid_line_is_transient`; http_fake `anthropic_streams_over_http`,
`openai_compatible_streams_over_http`.

## Review fix (iteration 556)

An event with an `event:` line but no data (a gateway's `event: ping`
keep-alive) was dispatched with empty data and failed to parse, losing the
reply. Events without data are skipped, as WHATWG SSE says (SPEC-0001 AC129).
Tests: http `events_without_data_are_skipped`; http_fake
`anthropic_streams_over_http`.

## Review fix (iteration 557)

OpenAI-compatible tool-call chunks were slotted by `index` alone, so servers
that send every parallel call at index 0 with a fresh id (older Ollama and
Gemini-compat builds, some gateways) had the calls merged into one
(`readread`, `{"path":"x"}{"path":"y"}`) and the first call lost. A new id
at an index that holds another id now starts a new call (SPEC-0001 AC130).
Test: openai `same_index_new_id_is_a_new_call`.

---
id: GRAFT-0200
title: Fall back to the next model in a configured chain, resting the one that failed
kind: adopt
status: trial
seam: provider
donor: janus
donor_version: "v0.3.2"
license: MIT
origin: clean-room
strategy: ""
opened: 2026-12-09
decided: ""
---

## Observation

Janus routes every request through an ordered list of models
([route.mjs at v0.3.2](https://github.com/janus-sh/Janus/blob/v0.3.2/lib/route.mjs),
[janus.mjs `route`](https://github.com/janus-sh/Janus/blob/v0.3.2/extension/janus.mjs),
[CHANGELOG 0.2.0–0.3.2](https://github.com/janus-sh/Janus/blob/v0.3.2/CHANGELOG.md)):

- Up to 6 candidates per request, awake ones first in list order, resting ones
  after (soonest to wake first). Models whose context window is smaller than
  the conversation, or that can't take images when the conversation has them,
  are skipped.
- A failure **before the first token** moves the same request to the next
  model at once. The failed model **rests** by cause: rate limit 60 s; daily
  cap, quota or billing until the quota resets (00:00 UTC); key refused 6 h
  **for every model behind that key**; context too long: skipped, no rest;
  anything else 5 min. Rests over 10 min survive a restart.
- A model that **breaks off after it started answering** rests, and the turn
  is retried on the next model; the partial answer is discarded.
- `/free` shows each model as awake, resting (why, until when) or without a
  key; `doctor` shows the next three models without calling any.

Freehand, by contrast, never sends a request a **safety classifier refused**
to another model, and keeps nothing from it
([agent.py `handle_refusal` at v0.1.4](https://github.com/microsoft/FreeHand/blob/v0.1.4/src/freehand/runtime/agent.py),
[security.md](https://github.com/microsoft/FreeHand/blob/v0.1.4/docs/security.md)).

## Why it matters

Oxgraft retries one model with backoff (SPEC-0001 AC5) and fails fast on quota
and billing errors (GRAFT-0156). A long headless run on a rate-limited or
capped key therefore stops, even when the user has a second provider or model
configured. A configured chain (e.g. Claude on Anthropic, then the same model
on Bedrock, then a cheaper model) keeps the run going, and per-cause rests stop
it from hammering a model that just said "not until tomorrow".

## Hypothesis

With a mock provider scripted to return 429, quota, 401 and mid-stream errors,
a run with a two-model chain completes where the single-model run stops, each
model is retried no sooner than its rest, a key refusal rests every model on
that provider, and a safety refusal ends the turn without any second request.
On real runs: fewer headless runs end on provider errors, at unchanged pass
rate. Reject if fallback ever sends a request after a safety refusal, or if
mixing models mid-session lowers pass rate versus failing over only at turn
boundaries.

## Implementation

Opt-in `[provider] fallback = ["model-or-alias", ...]` (empty by default, so
GRAFT-0156's fail-fast stays the default behaviour). A provider wrapper in
`oxgraft-providers` (or a core retry policy extension; check which the
streaming seam, ADR 0007, allows without a seam change):

- Classify on HTTP status and typed `ProviderError` kinds first, message text
  only as a fallback (Janus's regex-only classification is a limitation).
- Rest table per model and per provider credential, in memory; persisted in
  the user data dir only for rests over 10 minutes.
- Before the first streamed event: move on silently but emit a
  `provider_fallback` protocol event (append-only addition) and a one-line
  notice. After output started: discard the partial turn (nothing executed,
  nothing appended to history) and retry it on the next model.
- **Never fall back after a safety refusal or a content-policy stop**; never
  after the user interrupted.
- Switching models mid-session must follow `/model` (GRAFT-0083) rules:
  provider-specific blocks (thinking signatures) round-trip only to the
  provider that produced them.
- Context-window and image-capability skips reuse GRAFT-0064 and GRAFT-0177
  data.

Value: medium-high for headless and CI runs. Effort: medium.

### As implemented (iteration 416, trial)

Clean-room from Janus's README, CHANGELOG and documented behaviour; no
Janus source was copied. SPEC-0001 AC109–AC118.

- `[provider] fallback = ["provider/model", …]` in the user config or a
  trusted workspace (ignored with a warning in an untrusted one, like
  `model`); shown by `oxgraft config` as `provider.fallback`. Empty by
  default: the provider is then not wrapped at all, so runs without it are
  unchanged (GRAFT-0156 fail-fast stays the default).
- `oxgraft_providers::fallback::Chain` implements `Provider` around the
  configured model and the listed ones; `with_fallback` builds it (bad entry:
  config error; entry without a key or repeated: warning, left out). No seam
  or core change: the CLI wraps the provider, and the chain's notices are
  queued and sent as `provider_fallback {from, to, reason, rest_secs}` ahead
  of the next event the loop emits (new append-only protocol event,
  `docs/headless.md`).
- Classification uses only `ErrorKind` and HTTP status (never message text):
  retryable 429 `rate_limit`; 503/529 `overloaded`; other 5xx
  `server_error`; retryable without status `unavailable`; non-retryable
  402/429 `quota`; `Auth` `auth`. Rests: Retry-After or 60 s (rate limit,
  overload), 60 s (unavailable), Retry-After or 5 min (5xx), Retry-After or
  00:00 UTC (quota), 6 h for every model on the same key (auth); hints capped
  at a day. Rests live in memory only (persisting rests over 10 minutes
  across restarts is not done).
- Never moves after a refusal (a completed answer), a 400/404/413 or other
  client error, a context overflow, protocol/config errors, 408/409/425
  (retried in place by AC5), or once the run was interrupted.
- All models resting: the latest (or soonest-waking) error with the wait to
  the first wake as its retry hint, so the existing retry policy waits up to
  `max_wait` or stops.
- A cut-off answer is retried whole on the next model (a provider call never
  runs a tool); its streamed deltas are superseded by the event. A request
  continuing a tool loop goes first to the model that answered the previous
  one, so models switch at user-turn boundaries unless that one fails too.
- Thinking blocks go back only to the model that wrote them: a fallback
  model's opaque blocks get `@<model string>` appended to their provider id
  in its completion, and each request copy keeps only the receiving model's
  own (history unchanged). Text-only models are skipped for requests with
  images. Context-window skips (GRAFT-0064) are not done: an overflow is
  never a reason to move.
- Mock: new scripted errors `rate_limit`, `overloaded`, `server_error`,
  `quota` with HTTP statuses and `retry_after_ms`; a streamed turn with text
  and an error delivers the text, then fails.
- Not done: `/model` in chat replaces the chain with the plain model; the
  subagent model has no chain; no `/free`-style status view.

Tests: `fallback::tests::*` (13), `fallback_chains_are_built_only_when_needed`,
`provider_fallback_serializes_as_documented`,
`rests_are_shown_in_readable_units`; e2e
`rate_limited_runs_continue_on_the_fallback_model`,
`without_a_fallback_or_after_a_refusal_nothing_changes`,
`a_refused_key_skips_every_model_behind_it` (local fake HTTP server: two
OpenAI models on one refused key, one request served).

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

## Decision

Pending.

## Review fix (iteration 430)

A broken fallback model turned a retryable error into a fatal one: with the
configured model rate limited (Retry-After 2 s) and the fallback answering
400 (smaller window, stripped thinking) or 401, the run failed, where without
a chain it would have succeeded after one retry. Only the configured model's
own non-fallback errors now end a request as they are (AC113); a fallback
model failing that way rests 5 minutes (`rejected`) and the request moves on.
When no model can take the request, a retryable rest (the one waking first)
supplies the error and its retry hint (SPEC-0001 AC119, AC120). Tests:
`a_fallback_that_rejects_the_request_keeps_the_retryable_error`,
`a_rejected_tool_loop_goes_back_to_the_configured_model`,
`a_rejecting_fallback_still_lets_the_run_retry`.

## Review fix (iteration 431)

The chain's own rests replaced the loop's quick retries: a 500 on every
model rested each 5 minutes, the error carried that as a retry hint, and the
loop stopped with "the server asked to wait 300 s" where without a chain the
500 is retried after about a second (a network blip: 60 s per retry instead
of 1, 2, 4 s). A rest the chain chose itself after a retryable error is now
soft: when no model is awake, soft-resting models are asked anyway, and the
error carries no hint, so the loop's backoff paces them. Only a server's
Retry-After becomes a hint (SPEC-0001 AC121). Tests:
`rests_without_a_server_hint_leave_retries_to_the_caller`,
`server_errors_on_every_model_are_retried_promptly`.

## Review fix (iteration 432)

The cut-off attempt's text was merged into the next model's answer:
with any secret in the environment (an API key), the stream masker holds
back a tail, and that tail of "half an ans" was emitted joined to the next
model's first chunk (`{"type":"text_delta","text":"half an ansanswer from
b"}`), after `provider_fallback`. Core now has a `stream_restart` flag the
CLI sets from the chain's switch notice; the loop drops the masker's held
text at a restart, and at its own retries of a broken stream too (the same
merge happened there without a chain). Streaming stays live with or without
a chain (SPEC-0001 AC122). Tests: `a_restarted_answer_streams_afresh`,
`a_cut_off_answer_is_not_merged_into_the_next_models`.

## Review fix (iteration 433)

Interactive chat passed the loop's events straight to the renderer, so the
chain's switches were never shown there and their queue grew for the whole
chat; `/model` silently replaced the chain with the plain model. Chat now
sends events through the same queue as `oxgraft run`, and `/model` builds the
chain again with the new model at its head (SPEC-0001 AC123). Test:
`chat_shows_fallbacks_and_model_keeps_the_chain`.

## Review fix (iteration 434)

The model that keeps a tool loop was one index for the whole chain, so a
subagent answered by the configured model sent its parent's next tool-loop
request back to the configured model mid-loop (and the other way round).
It is now kept per session id, bounded (SPEC-0001 AC124). Test:
`a_subagent_does_not_move_the_parents_tool_loop`.

## Review fix (iteration 435, documented, not fixed)

Usage and cost after a fallback are attributed to the configured model
(`usage_by_model`, the turn meter's `price`, the compaction window), and
`Chain::id()`/`accepts_images` are the configured model's. The last two are
deliberate (opaque blocks are told apart by their tag; with a text-only head
the loop never sends images, so no fallback gets one) and now documented.
Attributing usage to the serving model needs the provider seam to report
which model served a completion: a seam change for a maintainer's ADR, not
made in a review fix. Documented in SPEC-0001 AC125 and on `Chain`.

## Review fix (iteration 448)

A `rejected` rest (5 minutes, for a fallback model that can't take a
request) was chain-wide, so one subagent's context overflow rested the
model for its parent too; and the per-conversation memory of the serving
model was cleared outright at 256 entries, which could move a live tool
loop back to the configured model mid-loop. Rejections now rest a model
for that conversation only, and both maps forget the entry used longest
ago (SPEC-0001 AC126, AC127). Tests:
`a_rejection_rests_the_model_for_that_conversation_only`,
`a_live_tool_loop_keeps_its_model_past_the_bound`.

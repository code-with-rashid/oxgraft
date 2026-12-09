---
id: GRAFT-0200
title: Fall back to the next model in a configured chain, resting the one that failed
kind: adopt
status: proposed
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

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

## Decision

Pending.

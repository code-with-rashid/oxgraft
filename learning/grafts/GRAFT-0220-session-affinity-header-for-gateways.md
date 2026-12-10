---
id: GRAFT-0220
title: Send a hashed session id in a configurable affinity header so gateways keep a session on one upstream
kind: adopt
status: proposed
seam: provider
donor: crush
donor_version: "370a12fc924cd550e0290e70d0a15a60fa2714d1"
license: FSL-1.1-MIT
origin: clean-room
strategy: ""
opened: 2026-12-10
decided: ""
---

## Observation

Crush, on `main` after v0.105.0, commit
[370a12f](https://github.com/charmbracelet/crush/commit/370a12fc924cd550e0290e70d0a15a60fa2714d1)
"feat: add per-provider session_affinity_header for gateway routing" (#4553).
From its documentation only (clean-room donor; `docs/providers/02-custom.md`,
"Session affinity headers", and `06-reference.md` at that commit):

- every request carries an **opaque hash of the session id**, always in
  `x-session-id` and `x-session-affinity`, "so a gateway in front of several
  upstreams can pin a session to one of them and keep its prompt cache warm";
- a provider's `session_affinity_header` names one more header for gateways
  that route on their own (LiteLLM's `session_affinity` routing reads only
  `x-litellm-session-id`; OpenCode's gateway reads `x-opencode-session`);
  known providers get it from the model catalogue, custom ones set it in
  config or with `--session-affinity-header`;
- an invalid header name fails config loading; the header follows the
  provider of the model making each call (main turn and summaries vs. the
  small model's title generation).

## Oxgraft today (checked 2026-12-10)

GRAFT-0146 (after OpenHands) puts the session id in the **body** for two
presets only: `prompt_cache_key` for `openai`, `session_id` for `openrouter`
(`crates/oxgraft-providers/src/openai.rs`, "Other servers may reject unknown
fields, so only these two presets get them"). A custom OpenAI-compatible base
URL, and Anthropic behind a gateway (`ANTHROPIC_BASE_URL` pointing at LiteLLM
or a corporate proxy), get nothing, so a load-balanced gateway can spread one
session's turns across upstreams and lose the prompt cache on every hop.
Static `headers` (and the headers helper, GRAFT-0214) cannot carry a per-session
value. The raw session id is sent where it is sent; a hash would reveal less.

## Why it matters

Prompt caching is Oxgraft's biggest cost lever on long sessions (GRAFT-0188
names cache misses), and teams often reach models through LiteLLM-style
gateways. Headers, unlike body fields, are ignored by servers that don't know
them, so this is safe to send to any OpenAI-compatible or Anthropic endpoint.

## Hypothesis

With a gateway that routes by header across two upstreams (simulate with a
local fake that round-robins unless the header is present and reports
`cached_tokens` only on the same upstream), the cached-token share of input
tokens over a 10-turn mock session rises from about 50% to above 90%, with no
change for direct providers. Reject if any supported provider rejects the
extra headers (check Anthropic, OpenAI, OpenRouter, Bedrock is excluded: SigV4
signs headers).

## Implementation

Not started. `provider` seam: a per-provider `session_affinity_header` config
key (validated as an HTTP token at load; refused from untrusted workspace
config like other provider routing settings, GRAFT-0034), plus default
`x-session-affinity` carrying a SHA-256 prefix of the session id (salted per
install, so the id itself never leaves). Needs a SPEC-0001 criterion and a
local fake-server test.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

## Decision

Pending.

Maintainer question: send the two default headers to every HTTP provider (as
Crush does), or only when a gateway base URL is configured?

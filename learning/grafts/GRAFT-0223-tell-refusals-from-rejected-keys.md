---
id: GRAFT-0223
title: Tell a refused request apart from a rejected API key in errors and hints
kind: avoid
status: proposed
seam: provider
donor: claude-code
donor_version: "v2.1.346"
license: proprietary
origin: clean-room
strategy: ""
opened: 2026-12-12
decided: ""
---

## Observation

Claude Code 2.1.346 CHANGELOG: "Fixed Claude Code telling you to run `/login`
when the API refuses a request for another reason, such as a blocked IP
address" ([changelog](https://github.com/anthropics/claude-code/blob/v2.1.346/CHANGELOG.md)).
Reference donor: changelog only.

## Oxgraft today (verified 2026-12-12)

`crates/oxgraft-providers/src/http.rs` classifies 401 and 403 alike as
`ErrorKind::Auth`, and `crates/oxgraft-cli/src/render.rs` gives every message
containing "http 401", "http 403" or "unauthorized" the hint "the API key was
rejected; check the key env var for this provider". Reproduction: a fake
OpenAI-compatible server on 127.0.0.1:11434 answering HTTP 403 "Access denied:
requests from your region are not allowed."; `oxgraft run -m ollama/test "hi"`
ends with `hint: the API key was rejected`, for a provider that takes no key.

## Why it matters

The first real-model runs will meet 403s that are not key problems: a region or
IP block, a model the key's organisation may not use (Anthropic
`permission_error`), a gateway or WAF policy, Bedrock/Vertex IAM. Sending the
user to their key wastes the first hour.

## Hypothesis

With the graft, each hint names what the provider said: 401 (or an
`authentication_error` type) → key rejected; 403 / `permission_error` →
"refused: the key was accepted but this request isn't allowed (model access,
region or IP, gateway policy)", quoting the provider's own error type; a 403 to
a provider with no key never mentions a key. Test: one fake-server case per
cause; success = no case gets a wrong hint. Reject if a real 401 loses its key
hint.

## Implementation

Keep `ErrorKind::Auth` for fallback and retry decisions (GRAFT-0200 rests on it),
add the HTTP status and the provider's error type to what `render.rs` matches,
and split the hint. Provider-side only; no seam change.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

## Decision

Pending.

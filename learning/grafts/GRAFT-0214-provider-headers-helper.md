---
id: GRAFT-0214
title: Get short-lived provider credentials from a user-configured helper command
kind: adopt
status: proposed
seam: provider
donor: claude-code
donor_version: "v2.1.341"
license: proprietary
origin: clean-room
strategy: ""
opened: 2026-12-09
decided: ""
---

## Observation

Claude Code 2.1.341 added `customHeadersHelper`, "a setting for a command
that adds HTTP headers to model requests, for gateways that need a
short-lived token"
([CHANGELOG 2.1.341](https://github.com/anthropics/claude-code/blob/v2.1.341/CHANGELOG.md)).
It already had `apiKeyHelper` for the key itself (public settings docs).
Closed source: this is the changelog's claim, nothing was verified against
code (`reference` policy).

Oxgraft at this commit (verified by reading): the Anthropic and
OpenAI-compatible keys come only from environment variables
(`ANTHROPIC_API_KEY`, the presets' `*_API_KEY`;
`crates/oxgraft-providers/src/anthropic.rs`, `openai.rs`), read when the
provider is built; only Bedrock and Vertex can read cloud credential files
(GRAFT-0186, GRAFT-0187). There is no setting that runs a command for a
credential or extra headers, and no refresh: a gateway token that expires
mid-session (often 5 to 60 minutes) fails every later request with 401
until the user restarts with a new variable.

## Why it matters

Company gateways (LiteLLM, Portkey, internal proxies in front of Bedrock or
Vertex) commonly issue short-lived tokens from an SSO CLI. Without a helper,
users export a token by hand and long sessions die when it expires, or they
store a long-lived key in their shell profile, which is the worse outcome.

## Hypothesis

A `[provider] headers_command` (user config only, never workspace config:
the command runs before any trust decision and its output is a secret)
whose stdout is `Name: value` lines, run at start, cached, and run again
once on a 401 (and after a configured TTL), lets a session outlive its
token with no restart. Measured with the local fake server
(`http_fake.rs`): a token that expires after N requests; pass if the run
completes with exactly one helper re-run per expiry, the helper's values
are masked in tool output (GRAFT-0145) and never logged, a helper that
fails, hangs (bounded, e.g. 30 s) or prints malformed lines stops the run
with a clear error instead of sending the request without credentials, and
a workspace `.oxgraft/config.toml` that sets the key is refused. Reject if
it needs a change to the provider seam beyond passing extra headers.

## Implementation

Not started. Likely the CLI config (`ProviderSection`) plus a header hook
on the HTTP providers; no core change. Name the setting after what it does
(`headers_command`), and consider `api_key_command` as a thin special case.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

## Decision

Pending.

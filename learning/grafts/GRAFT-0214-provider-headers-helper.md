---
id: GRAFT-0214
title: Get short-lived provider credentials from a user-configured helper command
kind: adopt
status: trial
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

### As implemented (iterations 870–872, trial)

Clean room from Claude Code's public changelog entry only (`reference`
policy); no donor code was seen. SPEC-0001 AC144–AC151. Not a strategy: an
opt-in provider setting (like GRAFT-0200's fallback), off unless the user
config sets it, so there is no profile and `profiles/default.toml` is
unchanged.

```toml
# ~/.config/oxgraft/config.toml (user config only)
[provider]
headers_command = ["/usr/local/bin/gateway-token", "--audience", "llm"]
headers_providers = ["anthropic"]   # required: no other provider sees the headers
headers_ttl_secs = 300              # default; 0 = run for every request
```

- `crates/oxgraft-providers/src/headers.rs`: `HeadersCommand` runs the
  helper (no shell, stdin null, stderr discarded, home directory as cwd,
  30 s timeout then killed), parses `Name: value` lines strictly, caches
  them for the TTL, and `send` wraps each request: a 401/403 drops the
  cache, re-runs the helper and repeats the request once (streams only
  before any answer arrived). Helper headers replace same-named built-in
  ones, so a listed provider needs no environment key. Fails closed with an
  `Auth` error naming the program, never quoting output; values are kept
  for tool-output masking (`fetched_values`, GRAFT-0145) and never appear in
  `Debug`.
- Program resolution: absolute, `~/…`, or a bare name on an absolute
  `PATH` directory; never inside the workspace or the current directory.
  The user names the program, so unlike Vertex's auto-discovered gcloud
  there is no owner/mode check and the environment is inherited (an SSO
  CLI needs it).
- Wired into the Anthropic and OpenAI-compatible providers only; Bedrock
  (SigV4-signed headers) and Vertex (own token) are refused at config load.
  `oxgraft_providers::Options::headers` carries one shared helper to the
  main, fallback, subagent and `/model` providers; `build` attaches it only
  to providers in `headers_providers`.
- CLI: `[provider] headers_command`, `headers_providers`,
  `headers_ttl_secs` are read from the user config only; a workspace config
  (trusted or not) that sets them gets a warning and is ignored. A string
  `headers_command` is refused (use `["sh", "-c", "…"]` to opt into a
  shell). `oxgraft config` and `oxgraft doctor` name the program and
  providers, never arguments or values; doctor does not run it.
- No core or seam change. `api_key_command` was not added: a helper that
  prints `x-api-key: …` or `Authorization: Bearer …` covers it.

Tests: `headers::tests::*` (format, merge, settings, program location),
`tests/headers_helper.rs` (fake server: token expiring after N requests →
exactly one re-run per expiry; refused twice; streams and OpenAI-compatible;
TTL; failing/hanging/silent/malformed/missing helpers send nothing;
scoping), `config::tests::headers_command_settings_are_checked`,
`workspaces_cannot_set_a_headers_command`, e2e
`a_headers_command_supplies_the_gateway_credential` (credential from the
helper, value masked in a tool result sent to the model, absent from output).

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

## Decision

Pending.

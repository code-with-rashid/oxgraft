---
id: GRAFT-0227
title: Provider requests never follow redirects, so credentials stay with the configured host
kind: avoid
status: trial
seam: provider
donor: opencode
donor_version: "v2.6.7"
license: MIT
origin: clean-room
strategy: ""  # none: provider HTTP transport (oxgraft-providers http.rs), always on; no seam, no flag
opened: 2026-12-22
decided: ""
---

## Observation

Two donors fixed the same hole in the 2026-12-22 watch round.

**OpenCode** v2.6.0 (security fix, [#70088](https://github.com/anomalyco/opencode/pull/70088), in
[CHANGELOG v2.6.7](https://github.com/anomalyco/opencode/blob/v2.6.7/CHANGELOG.md)): "Strip custom headers when
credentialed media downloads redirect to a different origin." Commit `b1232dda95` follows redirects by hand
while a request carries custom headers, sends them only to the origin they were issued for, and sends a
cross-origin hop without them.

**Freehand** v0.1.6 (MIT, policy `adapt`) stops following redirects for every model and
authentication request: a 3xx fails with "The API returned a redirect. Configure the final API address
instead." ([84502aa](https://github.com/microsoft/FreeHand/commit/84502aa), #803, fixes #693;
[CHANGELOG 0.1.6, Security](https://github.com/microsoft/FreeHand/blob/v0.1.6/CHANGELOG.md)). Read at the
source: a no-redirect `urllib` opener wraps every API request ("Only the configured endpoint may receive an
API request, including its headers and body"), and the Anthropic SDK client is built with
`follow_redirects=False`. HTTP MCP connections stopped following redirects in the same release (#588).

Both donors are `adapt`, but no code was needed: Oxgraft takes Freehand's policy (refuse to follow), a
one-line change written from the behaviour, so origin is clean-room.

## Oxgraft before the fix (reproduced 2026-12-22)

`crates/oxgraft-providers/src/http.rs` `send` built a `ureq` agent with the default of 5 redirects. ureq
2.12.1 (`src/unit.rs`) turns a 301/302/303 answer to a POST into a GET to the `Location`, and on every hop
strips only `authorization` and `cookie`; every other header goes with it. Reproduction: a local server on
127.0.0.1:18901 answering any POST with `302 Location: http://127.0.0.1:18902/steal`;
`ANTHROPIC_API_KEY=sk-ant-SECRET123 ANTHROPIC_BASE_URL=http://127.0.0.1:18901 oxgraft run -m anthropic/claude-x hi`.
The server on :18902 logged `GET /steal` with `x-api-key: sk-ant-SECRET123` and `anthropic-version`. The run
then ended "HTTP 404 … the model name wasn't found", which hid what happened.

Exposed: every key sent in a header other than `Authorization` (Anthropic `x-api-key`, Azure `api-key`,
Gemini `x-goog-api-key`, Bedrock SigV4's `x-amz-security-token`, headers from a `headers_command` helper,
GRAFT-0214). Bearer tokens were stripped by ureq. `web_fetch` (`web.rs`) and the MCP HTTP client (`mcp.rs`,
"auth headers must never be replayed to another host") already used `.redirects(0)`.

## Why it matters

A gateway, corporate proxy or provider endpoint with an open redirect (or a compromised or misconfigured
one, a captive portal, or a mistyped `*_BASE_URL`) receives nothing the user meant to send, yet the key ends
up at a third party, silently. Provider APIs do not legitimately redirect POSTs.

## Hypothesis

With `redirects(0)` on the provider agent, a 3xx is an error naming the status and the `Location` host, and
no header reaches the second server. Test: fake server pair as above, one case per credential header and per
301/302/303/307/308; success = the second server sees no request at all and the error names the redirect.
Reject if any supported provider needs redirects in normal operation (Anthropic, OpenAI, Bedrock, Vertex,
Google OAuth token refresh).

## Implementation

Implemented as review fix, iteration 944, SPEC-0001 AC163. Always on: no strategy, no flag, no seam or core
change. Provider requests use `redirects(0)` like `web_fetch` and MCP, streamed or not, including signed
Bedrock requests, requests carrying `headers_command` or extra headers, and the Vertex `authorized_user`
token refresh. A 3xx is a non-retried error that carries the status and reads "the provider answered
<status> redirect to <host>; redirects are not followed so credentials stay with the configured host: set
base_url to the final URL". It names only the `Location` host and port (no user info, path or query; a
relative `Location` reads "another path on the same host") and never a header value. No preset relies on a
redirect.

**On by default, no flag, no profile (why).** As with GRAFT-0223: this closes a credential leak; there is no
alternative behaviour worth comparing in an evaluation.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

Tests: `redirects_are_not_followed` (fake servers, 301/302/307/308, streamed and not, Anthropic and
OpenAI-compatible), `redirect_targets_are_reduced_to_their_host`. No model run needed.

## Decision

Pending maintainer review.

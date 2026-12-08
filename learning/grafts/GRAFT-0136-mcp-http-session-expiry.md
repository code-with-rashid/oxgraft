---
id: GRAFT-0136
title: Renew an expired MCP Streamable HTTP session once, without replaying tool calls
kind: adopt
status: trial
seam: extension
donor: codex
donor_version: "358e3dd"
license: Apache-2.0
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

Codex reinitializes a Streamable HTTP MCP session when the server answers 404
for a known session id
([commit 358e3dd](https://github.com/openai/codex/commit/358e3dd088eaf8353a881a0b0cc7b4ec688fe05a)),
and DeepSeek Harness made the same fix
([commit afad4cd](https://github.com/deepseek-ai/deepseek-harness/commit/afad4cd500ad9e0042dcc35dde8252ff17e4139e)).
The MCP spec says a server that no longer knows a session id answers 404 and
the client must start a new session. Oxgraft (GRAFT-0072) kept sending the dead
id, so after a server restart every MCP call failed for the rest of the
session. This updates GRAFT-0072.

## Why it matters

Long sessions outlive server deployments and idle timeouts; one restart should
not cost every remaining MCP call.

## Hypothesis

MCP tools keep working after a server restart, at the cost of one failed call
the model is told to repeat. No tool call is ever executed twice by Oxgraft.

## Implementation

`mcp.rs` `http_post` returns `PostError::Expired` for HTTP 404 on a request
that carried `Mcp-Session-Id`, after clearing the id. `request` then runs
`initialize` and `notifications/initialized` once; `tools/list` (idempotent) is
retried once, any other method (a `tools/call`) fails with "MCP session
expired; reconnected, call again" without being replayed. A 404 without a
session id is an ordinary error. SPEC-0005 AC9 documents it. Written from the
commits' descriptions and the MCP spec; no code adapted.

## Evaluation

Unit test `expired_http_sessions_reconnect_without_replaying_calls`
(oxgraft-tools mcp.rs) with the local fake HTTP server.

## Decision

Pending maintainer review.

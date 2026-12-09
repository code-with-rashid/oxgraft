---
id: GRAFT-0072
title: MCP over Streamable HTTP
kind: adopt
status: trial
seam: extension
donor: goose
donor_version: ""
license: Apache-2.0
origin: clean-room
strategy: ""
opened: 2026-11-25
decided: ""
---

## Observation

Goose, Claude Code and Gemini CLI connect to remote MCP servers over Streamable HTTP (MCP 2025-06-18), not only stdio.

## Why it matters

Many MCP servers (GitHub's, hosted SaaS servers) are remote; stdio-only means they can't be used at all.

## Hypothesis

Users can plug in hosted MCP servers with a URL and a header.

## Implementation

`ServerConfig` takes `url` and `headers` (with `${VAR}` expansion) instead of `command`; each JSON-RPC message is POSTed with `Accept: application/json, text/event-stream`, replies may be JSON or SSE, `Mcp-Session-Id` is kept and resent. Claude Code `.mcp.json` HTTP entries work as-is. Same trust rules as stdio servers.

## Evaluation

Unit and end-to-end tests cover the behaviour (oxgraft-tools `http_servers_work_with_json_and_sse_replies`). A comparative
evaluation against the `baseline` profile on agentic-arena tasks is pending (ROADMAP M4).

## Decision

Pending maintainer review.

Review fix (iterations 563-564, review-core2 #3 and #9): SSE replies were
split on `\n\n` only, so a CRLF stream with a notification before the result
lost the result; events are now parsed line by line after normalising line
endings (SPEC-0005 AC72). HTTP replies over 10 MB failed with ureq's
`into_string` error; they are now read up to a stated 64 MiB limit
(SPEC-0005 AC73). Tests: `http_sse_with_crlf_and_a_notification`,
`http_large_replies_are_read_up_to_a_stated_limit`.

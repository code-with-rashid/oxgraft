---
id: GRAFT-0120
title: MCP tool names stay unique after sanitising and truncating
kind: avoid
status: trial
seam: extension
donor: openhands
donor_version: "sdk v1.66.0"
license: MIT
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

The OpenHands software-agent SDK v1.66.0 documents that MCP tool names must
stay unique once sanitised for provider limits
([S09-mcp feature map](https://github.com/OpenHands/software-agent-sdk/blob/v1.66.0/.agents/skills/verify-sdk/references/feature-map/S09-mcp.md)),
and Crush made the same fix by adding a hash suffix
([commit 2b99713](https://github.com/charmbracelet/crush/commit/2b99713684cd41b961c9006d413a4e156f44e3f5);
Crush is clean-room, commit subject only). Oxgraft's `mcp::tool_name` replaced
invalid characters with `_` and cut at 64 characters, so `a.b` and `a_b`, or
two long names with the same first 64 characters, became the same tool name,
and both were registered: the model could call one and get the other.

## Why it matters

A silent wrong-tool call (and an approval rule written for one tool applying
to another) is worse than a missing tool. Providers also reject requests that
declare the same tool name twice.

## Hypothesis

No duplicate tool names reach the provider; names of well-formed tools are
unchanged.

## Implementation

`mcp::tool_name`: if sanitising changed the server or tool name, or the result
is over 64 characters, `_` plus 8 hex digits of an FNV-1a hash of the raw
`server\0tool` is appended within the 64-character limit. `mcp::register`
adds a server's tools, refusing any name already taken (built-in or MCP) with a
warning; the CLI uses it. SPEC-0005 AC3 documents the naming. No code was
adapted (written from the documented behaviour).

## Evaluation

Unit tests `names_are_sanitized_and_bounded` and
`names_stay_unique_and_duplicates_are_refused` (oxgraft-tools mcp.rs).

## Decision

Pending maintainer review.

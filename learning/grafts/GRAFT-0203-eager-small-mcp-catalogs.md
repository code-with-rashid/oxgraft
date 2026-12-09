---
id: GRAFT-0203
title: Bind small MCP catalogs eagerly when MCP schemas are deferred
kind: adopt
status: proposed
seam: tools
donor: deepagents
donor_version: "deepagents-code==0.2.19"
license: MIT
origin: clean-room
strategy: ""
opened: 2026-12-09
decided: ""
---

## Observation

Deep Agents' Talon assistant made deferred MCP schemas its default in this
release ([#8242](https://github.com/langchain-ai/deepagents/pull/8242)), then,
from trace analysis, stopped deferring small catalogs: an agent with **up to 10
ordinary MCP tools** binds them on its first model request, and the discovery
tools (`list_mcp_tools`, `search_mcp_tools`, `select_mcp_tools`) are left out
entirely. The limit is `DEEPAGENTS_TALON_MCP_EAGER_TOOL_LIMIT` (default 10, `0`
always defers, invalid values fail at startup), applied to the main agent and
every worker ([#8270](https://github.com/langchain-ai/deepagents/pull/8270),
commit message at
[deepagents-code==0.2.19](https://github.com/langchain-ai/deepagents/tree/deepagents-code%3D%3D0.2.19/libs/talon)).
A companion change expires selections after three idle turns
([#8269](https://github.com/langchain-ai/deepagents/pull/8269)); it is **not**
part of this proposal, because removing schemas changes the request prefix and
misses the prompt cache.

Only the behaviour is used (policy `adapt`, origin `clean-room`).

Oxgraft's `defer_mcp_tools` (GRAFT-0167, trial, opt-in) hides every `mcp__*`
tool behind `tool_search` whenever at least one exists
(`crates/oxgraft-core/src/deferred.rs`, `visible()`). A workspace with one MCP
server exposing two tools pays a `tool_search` step (a full model round trip)
plus the search tool's own schema, to save the two small schemas.

## Why it matters

Deferral only pays when the hidden schemas outweigh the search tool and the
extra step. Hermes's evidence for GRAFT-0167 came from large catalogs; Talon's
traces show the small-catalog case is a net loss. A threshold is what would let
`defer_mcp_tools` become a safe default.

## Hypothesis

With `defer_mcp_tools` on and an eager limit, tasks in workspaces with ≤ N MCP
tools use as many model steps and tokens as with deferral off (no `tool_search`
calls), while workspaces with large catalogs keep GRAFT-0167's savings. Measure
over the GRAFT-0167 eval set plus a 2-tool MCP fixture: steps, request tokens,
`tool_search` call count, pass rate.

Choose N from schema size, not only tool count: defer only when the deferred
schemas' serialized size exceeds a budget (start at ~2 KiB, about the size of
the `tool_search` spec plus one round trip's overhead), with a count cap as a
fallback. Reject if the threshold makes any large-catalog task slower or if pass
rate drops on the small fixture.

## Implementation

`oxgraft-core/src/deferred.rs` only; no seam change.

- `visible(all, found, eager_limit)`: when the total serialized size (or count)
  of deferred specs is at or below the limit, return every tool and no
  `tool_search`.
- Decide once per session from the catalog at the first request, so the tool
  list (and the cache prefix) does not flip as MCP servers reconnect.
- Config: `defer_mcp_tools_min_bytes` (or count), shown in `oxgraft config`;
  `0` always defers.
- Tests (SPEC-0005, new AC next to AC20): below the limit no `tool_search` and
  all schemas sent; above it unchanged; `0` always defers; the decision does not
  change mid-session.

Default: follows `defer_mcp_tools` (opt-in today). Recommended as part of the
change that proposes `defer_mcp_tools` for the default profile.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

Commands used, so anyone can rerun it.

## Decision

Pending.

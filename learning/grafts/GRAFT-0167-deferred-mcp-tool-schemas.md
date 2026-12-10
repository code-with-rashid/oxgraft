---
id: GRAFT-0167
title: Defer MCP tool schemas behind tool_search
kind: adopt
status: trial
seam: tools
donor: hermes-agent
donor_version: "v2026.9.24"
license: MIT
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

Hermes Agent defers MCP, plugin and cold built-in tools behind a Tool Search
bridge. Over 288 live runs, it cut direct tools from 27 to 12, the schema by
56% and tokens by 7% to 23% per model, with flat accuracy. There was one
regression: deferring the interactive `clarify` tool cut its use from 18/18 to
7/18
([SUMMARY](https://github.com/NousResearch/hermes-agent/blob/v2026.9.24/evals/core_tool_deferral/results/SUMMARY.md)).

VT Code defers MCP tools by default behind `search_tools`. It un-deferred its
search and web tools after session evidence of shell-out blowups
([execution_policy.md](https://github.com/vinhnx/vtcode/blob/0.188.5/docs/development/execution_policy.md#defaults-that-keep-the-prefix-small)).
Qwen Code has a similar deferral.

Oxgraft sent every MCP schema on every request, so a large MCP server costs
thousands of tokens per turn whether or not it is used.

## Why it matters

MCP catalogs are the largest and least-used part of the tool list. Both
donors' evidence says to defer them, and never the interactive built-ins.

## Hypothesis

Deferring only `mcp__*` tools cuts request tokens in workspaces with large
MCP servers, with no accuracy loss on tasks that don't use them, at the cost of
one `tool_search` step on tasks that do.

## Implementation

- `oxgraft-core/src/deferred.rs`:
  - `visible()` drops `mcp__*` specs that haven't been found or used, and adds a `tool_search` spec that says how many tools are hidden.
  - `search()` scores deferred tools by the query words matched in their name and description, records the top 5 as found, and returns them with their schemas.
  - `used_in()` keeps every deferred tool already called in the history listed, which covers later user turns and resumes.
- `agent.rs` (gated on `AgentConfig::defer_mcp_tools`, top level only):
  - the request's tools come from `visible()`;
  - `tool_search` is handled next to `task`;
  - malformed-call checks know the `tool_search` schema.
- CLI: `defer_mcp_tools = true` in config (off by default), shown in `oxgraft config`, and documented in `docs/usage.md`.

Cost: when a tool is found, the tool list changes, so the provider prompt
cache misses once after a search.

SPEC-0005 AC20. Tests: `mcp_tools_are_hidden_until_found`,
`tools_used_in_history_stay_visible`,
`deferred_mcp_tools_are_found_with_tool_search`.

## Evaluation

Needs a real-model A/B with a large MCP server: request tokens per task and
task success, with deferral on and off. The offline suite has no MCP tasks.

## Decision

Pending.

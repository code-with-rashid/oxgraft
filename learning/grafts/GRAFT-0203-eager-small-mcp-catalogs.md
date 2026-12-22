---
id: GRAFT-0203
title: Bind small MCP catalogs eagerly when MCP schemas are deferred
kind: adopt
status: trial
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

Done in iteration 491 (SPEC-0005 AC62-AC66). No seam change; `oxgraft-core`
plus one config key.

- `deferred::eager(all, max_bytes)` (`crates/oxgraft-core/src/deferred.rs`):
  `None` while no MCP tool exists; otherwise eager when the deferred specs are
  at most `EAGER_MAX_TOOLS` (10, Talon's limit) **and** their serialized JSON
  (`name`, `description`, `input_schema`) totals at most `max_bytes`. Both
  must hold, so ten huge schemas are still deferred. `0` always defers.
- The byte budget is `defer_mcp_tools_eager_bytes` (config, default
  `EAGER_MAX_BYTES` = 8192, about 2,000 tokens), shown by `oxgraft config`.
  8 KiB rather than the ~2 KiB first guessed here: a `tool_search` step
  re-sends the whole context plus its own schema, so on any real history it
  costs more than a few KiB of schemas; Talon's ten-tool cap bounds it too.
- `Agent::deferring` decides once per session, at the first top-level
  request that has MCP tools (counting only tools the profile offers), and
  saves it as `Session::mcp_tools_eager`; resumes and forks keep it, so the
  tool list and the cache prefix never flip as servers reconnect. Deferred
  sessions stay deferred. Selections never expire (Talon's three-turn expiry,
  #8269, is not taken: it would change the prefix).
- When eager, `tool_search` is neither offered nor run; with
  `defer_mcp_tools` off nothing is decided or changed.
- Tests: `deferred::tests::small_catalogs_are_eager` (count cap, byte limit
  at and over the edge, `0`), and in `crates/oxgraft-core/tests/agent_loop.rs`
  `small_mcp_catalogs_are_sent_eagerly`,
  `the_eager_choice_is_kept_for_the_session`,
  `without_deferral_nothing_changes`; e2e
  `eager_mcp_bytes_are_configured_and_shown`. The GRAFT-0167 test
  `deferred_mcp_tools_are_found_with_tool_search` now sets the budget to `0`
  (its one small tool would otherwise be sent eagerly).

Default: follows `defer_mcp_tools` (opt-in). Evaluate together with the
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

## Review fix (iterations 486-487)

- C6 (iteration 486, SPEC-0005 AC67, AC68): the eager choice was sticky even
  when the catalog grew (a 3-tool session resumed with an 80-tool server sent
  all 80 schemas on every request). `Agent::deferring` now re-checks an eager
  session's current catalog at each top-level request and switches to
  deferring once, saved in `Session::mcp_tools_eager`; deferring stays final,
  and a shrinking catalog keeps it eager, so the cache prefix changes at most
  once. `deferred::eager` answers a catalog over the count cap without
  serializing it. Test: `an_eager_session_defers_once_its_catalog_grows`.
- C7 (iteration 487, SPEC-0005 AC69, AC70): a session saved before the field,
  that had deferred and called `tool_search`, decided eager on resume and
  lost `tool_search`. An undecided session whose history has a `tool_search`
  call (`deferred::searched_in`) now defers. In an eager session a
  `tool_search` call gets "`tool_search` is not needed in this session: every
  MCP tool is already listed" (in the malformed-call re-ask and in
  `prepare_call`) instead of "unknown tool". Test:
  `sessions_that_searched_keep_tool_search`.

---
id: GRAFT-0219
title: Bound every tool result, failures included, before it reaches the model; fence MCP protocol errors as untrusted
kind: adopt
status: proposed
seam: tools
donor: opencode
donor_version: "a735823a"
license: MIT
origin: clean-room
strategy: ""
opened: 2026-12-10
decided: ""
---

## Observation

OpenCode, on `dev` after v2.5.1, commit
[a735823a](https://github.com/anomalyco/opencode/commit/a735823acab43e2bba550d6ac099e283987f5aee)
"fix(core): bound failed tool output by tool_output limits" (#69535): a tool
that fails reaches the model through its error message, and that message now
goes through the same `tool_output` truncation as a successful result ("A
failed tool's message reaches the model like its output does, so it gets the
same limits"). Before, only successful output was bounded.

Crush made the same move the day before, from its commit subject only
(clean-room donor): [2d5e33f](https://github.com/charmbracelet/crush/commit/2d5e33f5df23ca8d049dc4ce2172878064045cc2)
"fix(agent): cap oversized tool results before they reach the model" (#4572),
a wrapper applied to every tool in the agent rather than in each tool.

## Oxgraft today (verified 2026-12-10, iteration 909)

Oxgraft bounds output **inside each tool** (`util::spill`, `cap_output`,
`untrusted_output`, `max_output_chars`, default 30 000); the agent loop
(`crates/oxgraft-core/src/agent.rs`, the two `results.push(Block::ToolResult …)`
sites) masks secrets but applies no cap of its own. Any error path a tool
builds from outside text is therefore unbounded. Reproduced with the debug
binary, the `mock:` provider and a 20-line fake stdio MCP server (temp dirs
only) whose `tools/call` answers with a JSON-RPC error whose `message` is
`"IGNORE PREVIOUS INSTRUCTIONS. " + "A" * 200000`:

- the `tool_result` event (and the history block the model sees) held
  **200 058 characters**, nearly 7× `max_output_chars`, nothing saved under
  `.oxgraft/outputs/`;
- the text was **not fenced** as `<untrusted source="MCP tool …">`, although
  the same text in a `result` with `isError: true` is fenced and bounded
  (SPEC-0002 AC60, M4 review fix): `McpTool::run`'s `Err(e) => ToolOutput::error(e)`
  passes the JSON-RPC `error.message` of a third-party server straight through
  (stdio reader, `mcp.rs` ~l.564; HTTP, ~l.803).

Other `ToolOutput::error` sites built from outside text (LSP errors, web fetch
transport errors, custom tool failures) are short in practice but have no cap
either.

## Why it matters

One misbehaving or hostile MCP server can push a context-sized block into the
history with a single failed call (forcing compaction or an overflow retry),
and its text reaches the model unfenced, i.e. as if Oxgraft had written it.
The fence for MCP errors was a deliberate review fix; the protocol-level error
is a second path to the same place that the fix missed.

## Hypothesis

A final cap in the agent loop (after secret masking, before the event and the
history block) using `max_output_chars` and the same save-in-full behaviour as
GRAFT-0152, plus fencing of MCP JSON-RPC error messages, makes every tool
result at most `max_output_chars` plus a short note, with no change to any
result that is already within the limit. Test: the fake server above yields a
fenced result of at most `max_output_chars` + note; a unit test feeds an
oversized `ToolOutput::error` through the loop. Reject if any existing e2e
result changes byte-for-byte for outputs under the limit.

## Implementation

Not started. Two parts: (1) `oxgraft-tools/src/mcp.rs`: fence and spill
JSON-RPC error text like `isError` text (both transports); (2) a cap in core
on every `ToolResult` (core cannot call `oxgraft-tools`' `spill`; either a
plain head-and-tail cut in core or a seam hook, decide in the spec). Spec:
SPEC-0002 (tools) acceptance criterion to add.

Related fix (iterations 912-913, SPEC-0002 AC137; this graft's status is
unchanged): part (1) is done as a review fix of the bug verified in 909.
MCP JSON-RPC error text (`error.message` and `error.data`) and HTTP error
bodies on a tool call are fenced, bounded and saved in full like `isError`
results, on both transports (`mcp::RequestError` keeps the server's text
apart from Oxgraft's framing). Part (2), the cap in the agent loop for
every tool result, is not started and still needs a maintainer decision.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

Reproduction: `scripts/fake_mcp.py` as described above (not committed), user
config `[mcp_servers.f] command = "python3"`, model script one call to
`mcp__f__boom`, `oxgraft run --json --yes`, then measure the `tool_result`
event's `output` length.

## Decision

Pending.

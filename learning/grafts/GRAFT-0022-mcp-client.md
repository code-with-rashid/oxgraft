---
id: GRAFT-0022
title: MCP tools over stdio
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

goose composes capabilities MCP-first; Claude Code, Codex, Gemini CLI and OpenCode all load MCP servers, and Claude Code reads a project `.mcp.json`.

## Why it matters

MCP is the shared extension ecosystem; supporting it gives Oxgraft thousands of existing tools.

## Hypothesis

Any stdio MCP server's tools work with no adapter code; a broken server never blocks a session.

## Implementation

`oxgraft-tools::mcp`: JSON-RPC 2.0 over stdio with per-request timeouts, pagination, server-request rejection, tools exposed as `mcp__<server>__<tool>`. Config `[mcp_servers.<name>]` in user config; `.mcp.json` and workspace config only when the workspace is trusted. Hidden `oxgraft __mcp-fixture` server for tests.

## Evaluation

Unit and end-to-end tests cover the behaviour (CLI e2e `mcp_tools_work_end_to_end`; oxgraft-tools mcp tests). A comparative
evaluation against the `baseline` profile on agentic-arena tasks is pending (ROADMAP M4).

## Decision

Pending maintainer review.

## Review fix (iteration 259)

Review 222 (M4): MCP results marked `isError` were passed through `spill`
without the untrusted fence (and saved unfenced when oversized), although
error text from a third-party server is as untrusted as its output. They now
go through `untrusted_output` like successful results. SPEC-0002 AC60; test
`mcp_tools_work_end_to_end` (e2e).

Review fix (iteration 562, review-core2 #2): `BufRead::lines()` fails on a
line that isn't UTF-8, and the reader thread stopped there: pending calls got
"MCP server exited" and later calls waited the full 300 s timeout. The reader
now reads raw lines and skips what doesn't parse; when it really stops it sets
a `closed` flag that `request` checks after registering, so calls fail at once
(SPEC-0005 AC71). Tests: `stdio_non_utf8_lines_are_skipped`,
`stdio_calls_fail_fast_after_the_reader_stops`.

## Review fix (iteration 579): user servers start outside an untrusted workspace

The planted-workspace audit showed a user-config stdio server (`python3 -m
mcp_server_time`) importing the untrusted repository's
`mcp_server_time.py`, because it started with cwd = workspace (the same goes
for `npx`, `uv run` and relative `PATH` entries). In an untrusted workspace
`mcp::connect` now takes a start directory outside it (home, else an empty
data-dir directory), resolves `command` with `lsp::resolve_program`, and
strips relative and in-workspace `PATH` entries; trusted workspaces keep cwd =
workspace. SPEC-0005 AC75; test
`user_mcp_server_never_imports_code_from_an_untrusted_repo`.

Review fix (iterations 607-609): review-regress 1+2 found that starting
user-config servers in `$HOME` widened them (`server-filesystem .` saw the
whole home directory) and that a workspace containing `$HOME` failed the run.
In an untrusted workspace they now start in a private, empty `0700`
directory made for the run (system temp dir, else the data dir; removed
afterwards; never home or the workspace), a notice names them, and with no
such directory they are skipped with a warning instead of failing the
session. A server whose arguments hold a relative path (`.`, `./x`,
`--root=.`, an `x/y` rooted in the workspace) is refused with a message.
`cwd = "workspace"` on a server in the user config (ignored with a notice in
workspace config and `.mcp.json`) opts it back into the workspace, PATH still
filtered. SPEC-0005 AC76-AC78; tests
`user_mcp_server_with_a_relative_path_is_refused_in_an_untrusted_workspace`,
`cwd_workspace_in_the_user_config_restores_the_workspace_start`,
`relative_path_args_are_found`.

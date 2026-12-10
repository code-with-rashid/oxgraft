---
id: GRAFT-0218
title: Stop stdio MCP servers gracefully, closing stdin and sending TERM before KILL to the group
kind: adopt
status: proposed
seam: extension
donor: codex
donor_version: "rust-v0.177.0-alpha.5"
license: Apache-2.0
origin: clean-room
strategy: ""
opened: 2026-12-10
decided: ""
---

## Observation

Codex now stops a local stdio MCP server in steps: it "release[s] the transport
so the server can handle stdin EOF, give[s] the group a grace period, and
escalate[s] to `SIGKILL` if needed", and it waits for that cleanup during
shutdown and after a failed or cancelled startup, so a short `codex exec`
cannot exit while a descendant that ignored `SIGTERM` keeps running. On Linux
it signals the group through a pidfd and stops waiting as soon as the group is
gone; elsewhere it keeps the launcher unreaped until the last signal so the
group id can't be reused
([#66779](https://github.com/openai/codex/commit/142cc38efcfeaf5fe46a4856ee42996d47e2c2b7),
`rust-v0.177.0-alpha.5`). Background terminals got the same treatment a few
days earlier: `SIGTERM` to the group, 50 ms, then `SIGKILL`
([#66235](https://github.com/openai/codex/commit/cbf5b222bbbcc01fb3afc0148bd5fe3adf3d0cb7)).
Commit messages only; nothing adapted.

The MCP specification describes the same order for stdio: the client should
close the server's input stream, wait for it to exit, send `SIGTERM` if it
does not exit in reasonable time, then `SIGKILL`
([lifecycle, Shutdown](https://modelcontextprotocol.io/specification/2025-06-18/basic/lifecycle#shutdown)).

**Oxgraft today** (read at `cb6463e`): stdio MCP servers start in their own
process group (SPEC-0005 AC160), and both `Drop for Client` and `kill_all`
stop that group with `SIGKILL` at once (`crates/oxgraft-tools/src/mcp.rs`,
`lsp::kill_tree`, `background::kill_all`). The server never sees stdin EOF or
`SIGTERM`. Oxgraft already uses TERM-then-KILL with a grace period for
background shell processes (`background.rs`), so the pattern exists in the
codebase, just not for MCP or language servers.

## Why it matters

MCP servers often hold state that needs a clean exit: a database or browser
session they opened, a lock file, a cache written on shutdown, a child
container. `SIGKILL` skips all of it, which can leave stale locks that make
the next session's server fail to start, or orphaned containers when the
server's own cleanup would have removed them. The killed group is still
cleaned up, so this is about letting well-behaved servers finish, not about
stray processes.

## Hypothesis

With a staged stop (close stdin; wait up to a short grace, proposal 500 ms in
total; `SIGTERM` the group; wait up to another short grace; `SIGKILL` the
group; reap), measured with fake MCP servers in the e2e tests:

- a server that exits on stdin EOF exits by itself (exit 0, its shutdown
  handler's marker file written) and receives no signal;
- a server that only handles `SIGTERM` writes its marker and exits;
- a server and a grandchild that ignore both are gone after the second grace,
  as today;
- end of an `oxgraft run` is delayed by at most the total grace per server,
  and by nothing when every server exits on EOF; a second Ctrl-C or
  `SIGTERM`/`SIGHUP` to Oxgraft still kills at once (`kill_all` keeps
  `SIGKILL`).

Reject if the added shutdown time is noticeable in interactive use (more than
the grace with several servers configured, i.e. stops are not done in
parallel) or if any test server survives Oxgraft's exit.

## Implementation

Not started. Tools crate only (no seam or core change): a staged stop in
`mcp.rs` used by `Drop` and by startup failures, stopping all servers in
parallel; consider the same for language servers (`lsp`). Keep the launcher
unreaped until the final signal, as now, so the group id can't be reused.
Windows: close stdin, wait, then the current `taskkill /T /F`.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

## Decision

Open.

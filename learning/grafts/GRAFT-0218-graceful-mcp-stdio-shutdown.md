---
id: GRAFT-0218
title: Stop stdio MCP servers gracefully, closing stdin and sending TERM before KILL to the group
kind: adopt
status: trial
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

Iterations 896–897, SPEC-0002 AC132–AC134. Clean-room: built from the MCP
specification's stdio shutdown order and the Codex commit messages above; no
Codex source was read. Tools crate (plus three lines of wiring in the CLI);
no seam or core change.

- `mcp::stop_gracefully` (`crates/oxgraft-tools/src/mcp.rs`): close stdin;
  poll every 25 ms for up to `STOP_GRACE` (1 s) until the server has exited
  (`waitid` with `WNOWAIT`, so it stays unreaped) and its process group is
  empty (`background::group_members`; unknown membership counts as not
  empty, so the group is signalled: fail closed); otherwise `SIGTERM` the
  group (`/bin/kill -s TERM -- -pgid`, no `unsafe`), up to another 1 s, then
  `SIGKILL` the group; only then untrack and reap. A server that exits on
  EOF with nothing left in its group gets no signal. Windows: close stdin,
  up to 1 s, then the existing `lsp::kill_tree` (`taskkill /T /F`).
- `Drop for Client` no longer kills inline: it takes the child and stdin out
  of the client and runs the stop on its own thread (`begin_stop`), so
  several servers stop in parallel and a failed `initialize`/`tools/list`
  (which drops the client) gets the same order. Calls after that fail at
  once (stdin is `Option` now).
- `mcp::stop_servers` stops clients still alive (a registry of `Weak`s) and
  joins every stop begun. Called from `background::StopOnDrop` (end of `run`
  and `chat`, before `kill_all`), at the end of `chat` before its explicit
  `kill_all`, and at the end of `main`, so a dropped client's stop is always
  waited for and no server outlives Oxgraft. `kill_all` (second Ctrl-C,
  `SIGTERM`, `SIGHUP`) is unchanged: the groups stay tracked until reaped, so
  it still sends `SIGKILL` at once.

Review fixes (iterations 903-904, SPEC-0002 AC135-AC136):

- **Windows**: the tree is now always ended with `taskkill /T /F` after the
  wait, also when the server exited on EOF, so its helpers don't outlive it
  (the first version skipped `kill_tree` then, a regression from always
  killing). The `Child` keeps its process handle open until after
  `taskkill`, which keeps the pid from being reused. Not run on Windows.
- **Never blocks**: the stdin `Mutex` is now shared (`Arc`) with the stop's
  thread, which takes and closes stdin only with `try_lock`, polled during
  the first grace; a call stuck writing to a server that stopped reading
  keeps the lock until `SIGTERM`/`SIGKILL` end the group and its write fails
  with `EPIPE`. Calls fail at once from a `stopping` flag set when the stop
  begins. `stop_servers` loops until no stop is left and none is being set
  up (a counter entered before the server is taken out of its client), so
  a client dropped while it runs is waited for too.

Grace: 1 s + 1 s (about 2 s worst case per session, not per server), rather
than the proposal's 500 ms total, to give servers that flush state on EOF a
realistic chance; a server that exits on EOF costs only its own exit time.

**No strategy or profile.** This is the MCP client following the MCP
specification's lifecycle, not a behaviour choice that needs to be
benchmarked against the old one: the old `SIGKILL` skipped the spec's first
two steps. It changes no model-visible behaviour, prompt, tool or event, and
the fail-closed guarantee (the group is always `SIGKILL`ed at the end) is
kept. The only cost is bounded extra exit time for servers that ignore EOF.
So it is applied unconditionally in the tools crate, like GRAFT-0135 and
GRAFT-0136; `profiles/default.toml` is untouched.

Language servers (`lsp::kill_tree`) and background commands are unchanged.
The helper would apply mechanically to language servers, but LSP defines its
own `shutdown` request and `exit` notification, which should come before
stdin EOF; that is a separate graft. Background commands already get TERM
then KILL (500 ms).

## Evaluation

Unit tests in `crates/oxgraft-tools/src/mcp.rs` (Unix, fake Python stdio
servers):

- `a_server_that_exits_on_eof_gets_no_signal` (AC132): marker `eof`, stop
  under 1 s, so no signal stage was reached;
- `a_server_that_ignores_eof_gets_sigterm_and_cleans_up` (AC132): marker
  `term`, stop between 1 s and 2 s, group empty;
- `a_server_that_ignores_eof_and_sigterm_is_killed_with_its_child` (AC133):
  `SIGTERM` ignored, a `sleep 300` child; stop between 2 s and 3 s, group
  (child included) empty;
- `dropped_servers_stop_in_parallel` (AC134): three EOF-ignoring servers
  dropped; `drop` returns at once and all three get `SIGTERM` within one
  grace period; calls after the stop began fail at once.

- `a_call_stuck_writing_never_blocks_the_stop` (AC136, Linux): a server
  that stops reading and ignores `SIGTERM`, a 4 MiB call stuck on the full
  pipe; `begin_stop` returns at once, the stuck call fails and the server is
  gone within 3 s;
- `joining_stops_waits_for_one_being_set_up` (AC136): the join waits for a
  stop registered 200 ms after it began.

Existing AC160/AC174 tests (helpers don't outlive a server; group stopped
before reaping) still pass. No eval run: no model-visible change.

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | not applicable: no model-visible change |
| default (before) | | | | | |
| with this graft | | | | | |

## Decision

Open. Question for a maintainer (AC135): does `taskkill /T` find the
children of a process that has already exited (its handle still open)?
If Windows drops an exited process from the snapshot `taskkill` walks, the
orphaned helpers still escape; a Job Object per server would close that gap
but needs a Windows API crate.

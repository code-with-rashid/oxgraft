---
id: GRAFT-0231
title: Bound each stdio MCP message and stop a server that exceeds it
kind: adopt
status: trial
seam: extension
donor: kimi-code
donor_version: "@moonshot-ai/kimi-code@2.10.2"
license: MIT
origin: clean-room
strategy: ""  # none: MCP stdio client (crates/oxgraft-tools/src/mcp.rs), always on; no seam, no flag
opened: 2026-12-22
decided: ""
---

## Observation

Kimi Code 2.10.1 caps every newline-delimited message a stdio MCP server writes at 32 MiB
(`[mcp] max_stdio_message_bytes`, env `KIMI_MCP_MAX_STDIO_MESSAGE_BYTES`). A larger message *or an
unterminated stream* reports an error, closes the connection and stops the server; during startup
the server is marked failed without retrying. The scan is linear in the bytes read.
([7713b03](https://github.com/MoonshotAI/kimi-code/commit/7713b0319a650553731826f73b997201d68511e9),
[stdio-read-buffer.ts](https://github.com/MoonshotAI/kimi-code/blob/97bc59ba9cf9a793316cfe63083df98bc2758b2f/packages/agent-core-v2/src/mcpCore/stdio-read-buffer.ts),
[mcp.md](https://github.com/MoonshotAI/kimi-code/blob/97bc59ba9cf9a793316cfe63083df98bc2758b2f/docs/en/customization/mcp.md);
commit `97bc59b` is the 2.10.2 tag.)

## Why it matters

Oxgraft already bounds MCP replies over HTTP (`MAX_HTTP_REPLY_BYTES`, 64 MiB, reported plainly), but
the stdio reader in `crates/oxgraft-tools/src/mcp.rs` (`read_until(b'\n', &mut line)` in the reader
thread, ~l.613 at 1de50d0) has no limit: a buggy or hostile server that writes without a newline
grows the harness's memory until the process dies, and the pending tool call never gets an answer.
GRAFT-0219 bounds what reaches the model, not what the reader buffers.

## Hypothesis

A fake stdio server that writes 100 MiB without a newline makes the pending call fail soon after
crossing the limit, with an error naming the server and the limit; the server's process group is
stopped (GRAFT-0218 order); later calls fail at once like any stopped server; peak RSS stays under
limit + 16 MiB. Normal servers and replies up to the limit are unaffected (existing MCP tests).
Reject if a sane default limit breaks a real server we test against.

## Implementation

Trial, being implemented as iteration 946 (SPEC-0002 AC140), always on: no
strategy, no flag. The plan below is what the record proposed.

Own Rust in `crates/oxgraft-tools/src/mcp.rs`: read with `fill_buf`/`consume` (or `Read::take`
around `read_until`) so a line is never buffered past `MAX_STDIO_MESSAGE_BYTES` (64 MiB, matching
the HTTP limit); on overflow, fail every pending request with "MCP server `x`: a message is over the
N MiB limit for MCP messages over stdio", mark the client closed and stop the server. Spec: new AC in
SPEC-0005. No seam change.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

Unit test with a fake stdio server; no eval impact expected.

## Decision

Pending.

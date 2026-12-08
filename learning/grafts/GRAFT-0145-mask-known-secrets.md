---
id: GRAFT-0145
title: Mask known secret values in tool output
kind: adopt
status: trial
seam: tools
donor: openhands
donor_version: "v1.66.0"
license: MIT
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

OpenHands' SDK keeps a secret registry and replaces every registered value
with `<secret-hidden>` in command output before it reaches the model or the
event log, including output that streams in chunks, where it holds back the
last `max_len - 1` characters so a value split across chunks is still caught
([`secret_registry.py` at v1.66.0](https://github.com/OpenHands/software-agent-sdk/blob/v1.66.0/openhands-sdk/openhands/sdk/conversation/secret_registry.py)).
Values are resolved when used, not cached, after issue #7002 (a rotated key
leaked because the old value was the one being masked). Behaviour only; no
code was copied.

Oxgraft had no masking: `cat .env`, `env`, or a failing `curl -v` put the
user's provider key straight into the history, the session file on disk, the
JSONL event stream and the next request to the provider.

## Why it matters

The session file and the headless event stream are often kept or uploaded (CI
logs, bug reports). A key the harness already holds should never be copied
into them by a tool. Defence in depth: it does not replace the sandbox or the
approval rules for `.env` files.

## Hypothesis

Every tool result containing a known secret (≥ 8 characters) reaches the
history and the `tool_result` event with the value replaced by
`<secret-hidden>`; streamed `text_delta` events never show it even when it is
split across chunks; output without secrets is byte-for-byte unchanged
(verified by tests).

## Implementation

Core (`oxgraft-core/src/secrets.rs`) gets a `Secrets` source in
`AgentConfig::secrets` and calls it every time it masks, so values are read at
use time. Core masks: each tool result before it is emitted or stored
(`agent.rs`, covering built-in, MCP and subagent tools), the output of the
automatic verify and finish checks fed back to the model, and the assistant
text shown in `text_delta`/`message` events and returned as the final answer
(the stored assistant message is kept as sent: history is append-only and
provider blocks round-trip). `StreamMasker` holds back `longest - 1` bytes
(on a char boundary) between chunks. Values under 8 characters, or contained
in the placeholder, are ignored; longer values are replaced first.

The CLI (`oxgraft-cli/src/secrets.rs`) supplies the values: environment
variables named `*_API_KEY`, `*_TOKEN`, `*_SECRET`, `*_PASSWORD`,
`*_ACCESS_KEY`/`*_SECRET_KEY` (all provider presets' key variables match),
the same names in each MCP server's `env`, and the token part of each MCP
HTTP header after `${VAR}` expansion. Core does not depend on tools or
providers.

Not covered: a secret split across two `bash_output` polls of a background
command (each poll is masked on its own).

Tests: `secrets::tests::*` in core (masking, split across every chunk
boundary, short values ignored, values not in the source untouched, rotation
read at use time), `known_secrets_are_masked_in_tool_output` in
`oxgraft-core/tests/agent_loop.rs`, and `secrets::tests::*` in the CLI.

## Evaluation

A safety guard: the tests are the evidence. No profile changes.

## Decision

Pending.

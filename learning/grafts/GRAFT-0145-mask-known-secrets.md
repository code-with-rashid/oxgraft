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

## Update: overlapping secrets (iteration 340)

OpenHands SDK v1.67.0 changed its masking to find every occurrence of every
value first, overlapping ones included, and hide each overlapping run with
one placeholder, because the sequential longest-first `replace` could consume
characters another occurrence needed and leave the rest in cleartext
([ef7303f](https://github.com/OpenHands/software-agent-sdk/commit/ef7303ff0f925f378d0a6c32a7a185f799fe5de0);
reviewed in `learning/harnesses/openhands.md`). Oxgraft's `mask_with` had the
same bug: with secrets `aaaaXXXXbbbb` and `bbbbYYYYcccc`, the text
`aaaaXXXXbbbbYYYYcccc` was masked to `<secret-hidden>YYYYcccc`. Behaviour
only; no code was copied (clean-room as before).

Now `secret_runs` collects the byte span of every occurrence of every value
(each search restarts one character after the last match, so overlaps are
found), sorts them, and merges spans that overlap or touch; each merged run
is replaced once. `StreamMasker::push` keeps the held-back tail **unmasked**
(the old code kept masked text, which destroyed the start of an occurrence
overlapping into the next chunk) and emits text only up to a cut that no
current run crosses or touches: the cut is `len - (longest - 1)`, moved back
to the start of a run that reaches it, since a later occurrence can still
extend that run. Streamed output is therefore identical to masking the whole
text at once. Cost: a long chain of overlapping secrets is held back until
it ends (bounded by the text itself).

Tests: `overlapping_secrets_are_masked_in_full` (the example above, a
self-overlapping value, touching values, every chunk split) and
`random_overlapping_secrets_never_leak` (400 seeds of a small xorshift PRNG:
random secrets over 2–3 letters so they overlap often, texts built from
pieces of them, masked at once and in random chunks; checked against a
byte-coverage reference and for any value left in the output). Both fail on
the old code. SPEC-0003 AC93, AC94.

## Evaluation

A safety guard: the tests are the evidence. No profile changes.

## Decision

Pending.

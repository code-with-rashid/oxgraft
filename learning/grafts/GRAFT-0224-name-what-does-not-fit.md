---
id: GRAFT-0224
title: When the system prompt and tool definitions can't fit, say what is large instead of compacting
kind: avoid
status: proposed
seam: context
donor: claude-code
donor_version: "v2.1.346"
license: proprietary
origin: clean-room
strategy: ""
opened: 2026-12-12
decided: ""
---

## Observation

Claude Code 2.1.345 CHANGELOG: "Fixed conversations staying stuck on 'Prompt is
too long' when your MCP tools are too large for one request"; 2.1.335 already
made the "Autocompact is thrashing" error name the instruction files when they
dominate the context
([2.1.345](https://github.com/anthropics/claude-code/blob/v2.1.345/CHANGELOG.md)).
Reference donor: changelog only.

## Oxgraft today (verified 2026-12-12)

GRAFT-0131 compacts and retries once on a context-overflow error. Reproduction:
a fake OpenAI-compatible server that answers every request with HTTP 400 "This
model's maximum context length is 8192 tokens…"; `oxgraft run -m ollama/test
"hi"` on a one-message task sends 3 requests (turn, summary, retry), prints
"context compaction failed", and ends with the hint "the conversation is larger
than the model's window; set `context_window` lower so Oxgraft compacts
earlier". When the fixed part (system prompt with instructions, plus tool
definitions: ~2 000 tokens with the built-in tools alone, measured from a
captured request; far more with MCP servers) is what doesn't fit, no compaction
and no `context_window` value helps. `effective_compact_at` already estimates
that fixed part, but only to sanity-check `compact_at`.

## Why it matters

Small local windows (Ollama, llama.cpp) and large MCP catalogs are the likeliest
first real-model setups; this failure gives the wrong advice and spends paid
summary calls first.

## Hypothesis

With the graft: (1) before the first request, if the fixed part exceeds a share
of the known window (say 50%), warn once, naming the largest parts (each MCP
server's schema size, instruction files, built-in tools) and `defer_mcp_tools`;
(2) on an overflow where the history is already small (e.g. one or two
messages, or under the fixed part), skip compaction and fail with that
breakdown; (3) `oxgraft doctor` prints the breakdown. Test with the fake server:
zero summary requests in case (2), and the hint names the right part. Reject if
any overflow that compaction would have fixed now fails.

## Implementation

`oxgraft-core` overflow branch (GRAFT-0131) and `render.rs` hint; the size
estimate exists (`context::estimate_tokens`). No seam change.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

## Decision

Pending.

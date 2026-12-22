---
id: GRAFT-0224
title: When the system prompt and tool definitions can't fit, say what is large instead of compacting
kind: avoid
status: trial
seam: context
donor: claude-code
donor_version: "v2.1.346"
license: proprietary
origin: clean-room
strategy: ""  # none: core overflow branch (GRAFT-0131) and the CLI hint, always on; no seam, no flag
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

Trial, iteration 941 (SPEC-0006 AC438-AC440). Clean-room: only Claude Code's
changelog lines were read (policy `reference`). Core's overflow branch
(GRAFT-0131, which already lives in `oxgraft-core`), size helpers in
`context.rs` and the CLI hint; no seam or strategy change.

- **Nothing to compact, no compaction** (AC438, `agent.rs` overflow branch,
  `context::nothing_to_compact`): when the history holds no model reply yet
  (only the task, as on a new run's first turn) and no images, compaction
  can only keep the task as written and add a summary of nothing, so the
  run fails at once with the provider's error and "not compacted, as there
  is nothing to compact yet: the request is ~N tokens, which compacting
  can't shrink; largest parts: …". The record's rule ("one or two
  messages, or under the fixed part") was narrowed to "no model reply"
  because a history of a few messages under the fixed part can still be
  cured by compaction when the window sits between the two sizes, which
  the record's reject rule forbids breaking; this rule can't lose a case
  compaction would have fixed (a compacted history always holds the task).
- **The parts** (`context::fixed_parts`, `describe_parts`): each MCP
  server's tools together (`mcp__<server>__…`), the other tools together,
  each instruction file (the `<file path="…">` blocks), the rest of the
  system prompt, and on the first turn the task; estimated tokens at four
  bytes each, as `effective_compact_at` counts, largest first, at most six.
- **After compaction** (AC439): an overflow that ends a run after the one
  compaction (failed, or overflowed again) adds "the system prompt and tool
  definitions alone are ~N tokens, which compacting can't shrink; largest
  parts: …" when that fixed part is at least half of the request.
- **The hint** (`render.rs`): a reason with that marker gets "use a model
  or server setting with a larger window (Ollama: `OLLAMA_CONTEXT_LENGTH`),
  turn off or defer MCP servers (`defer_mcp_tools = true`), or shorten the
  instruction files named above; a lower `context_window` won't help".
  Other overflows keep the `context_window` advice.
- **Up front** (AC440): with `context_window` known, one warning before
  the first request when the fixed part is at least half the window, with
  the same parts.
- **Not done**: part (3), `oxgraft doctor` printing the breakdown. Doctor
  builds no system prompt or tool list today; wiring that is a separate
  change.

**On by default, no flag, no profile (why).** The overflow change only
skips a summary request that can't make the request smaller and gives a
reason and hint that are true; the warning is a warning. Nothing the model
sees changes, no strategy is involved and `profiles/default.toml` is
untouched. One existing test changed: SPEC-0006 AC307's "overflow on the
last turn" now overflows after a tool call (first-turn overflows are AC438's
case); its assertion is the same.

Observed while reproducing, not changed: with streaming on (the default),
the OpenAI-compatible provider re-sends any 400 that arrives before the
stream starts as a plain request (for servers that reject streaming), so a
first-turn overflow still costs two identical requests there (one with
`stream = false`). An overflow is not a rejection of streaming; skipping
that re-send for overflow wording would be a small follow-up.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

Tests: `fixed_parts_are_named_largest_first`,
`the_fixed_part_is_named_only_when_it_dominates` (context.rs unit);
`crates/oxgraft-core/tests/fixed_part.rs`:
`a_first_turn_overflow_is_not_compacted_and_names_the_parts` (one request,
no `context_compacted`), `a_history_with_a_reply_is_still_compacted`,
`an_overflow_after_compaction_names_the_fixed_part`,
`a_fixed_part_over_half_the_window_is_warned_about_once`;
`overflows_of_the_fixed_part_get_their_own_hint` (render.rs); and the record's
reproduction end to end, `a_first_turn_overflow_sends_no_summary_and_names_the_parts`
(`first_run_repros.rs`, fake server answering every request with HTTP 400
"maximum context length is 8192 tokens"): before, the record counted 3
requests (turn, summary, retry) and the `context_window` hint; now 1 request with `stream = false`,
2 identical ones with streaming (no summary), the parts named ("built-in and
custom tools (12 tools) ~1519 tokens, the rest of the system prompt ~256
tokens, the task ~1 tokens") and the new hint. No eval run: no model-visible
change.

## Decision

Open. Questions for a maintainer: is 50% the right share for the up-front
warning? Should `oxgraft doctor` print the breakdown (part 3 of the
hypothesis), which needs it to assemble the tool list and system prompt?
Should the streaming provider stop re-sending an overflow 400 as a plain
request?

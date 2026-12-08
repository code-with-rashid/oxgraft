---
id: GRAFT-0160
title: Pin the system prompt; send instruction changes as a diff in the next user turn
kind: adopt
status: trial
seam: context
donor: codewhale
donor_version: "v0.10.4"
license: MIT
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

Codewhale composes the system prompt and tool catalog once and keeps that
prefix pinned; it changes only on a declared operation (model or mode
change, resume). Workspace drift, edited AGENTS.md lines included, arrives
at the start of the next user turn as one `<context_update>` user message
with a bounded `+`/`-` diff, delivered once
([CACHE.md at v0.10.4](https://github.com/codewhale-hq/Codewhale/blob/v0.10.4/docs/CACHE.md),
[c155584](https://github.com/codewhale-hq/Codewhale/commit/c1555845858128c99a1cb9b4e050cb6e15c531be),
[647f14e](https://github.com/codewhale-hq/Codewhale/commit/647f14e057e62ccc2822c1857ee0382986325ace)).
Only the behaviour was used; no code was read or copied.

Oxgraft rebuilt the system prompt at every user turn (`Agent::run_at` called
`system_prompt_at`, which reads the instruction files, `git status` and the
date). Instruction changes were therefore not missed: the next turn saw the
new AGENTS.md. But any change to AGENTS.md, to the git status (every turn
that edited a file) or to the date rewrote the first bytes of the request,
so the provider's prompt cache missed on the whole history. Nothing told the
model that its instructions had changed, either.

This also covers the queued OpenCode item "live AGENTS.md changes appended
as instruction updates" (see GRAFT-0037).

## Why it matters

Chat sessions resend the same growing prefix every turn; a changed system
prompt throws away the cached prefix (GRAFT-0146 and ADR 0009 made the cache
key and the cached-token count visible; this keeps the prefix stable for
them). The diff also tells the model what changed, rather than leaving it to
notice a silently different prompt.

## Hypothesis

With `pin_system_prompt = true`, every request of a session sends the same
system prompt bytes across user turns and resumes (verified by tests), and an
instruction change reaches the model once as a diff. Measured later: the
cached share of input tokens in multi-turn chats that edit files rises
against the same chats with the option off, at no loss in task success.

## Implementation

Off by default (trial); the current behaviour is not a correctness bug, only
a cache cost. `pin_system_prompt = true` in config (`AgentConfig::pin_system_prompt`):

- `Session` gains `pinned_prompt` and `shown_instructions` (both optional and
  skipped when empty, so old sessions load and unpinned sessions are
  unchanged). The first top-level user turn pins the prompt built from the
  instructions it read; later turns reuse it, with the per-run settings
  (output schema, sandbox note, configured instructions) appended as before.
- Before each later user turn, `prompt::instruction_update` diffs the
  instructions against `shown_instructions` (trimmed prefix/suffix, LCS on the
  rest, plain replace above 4M cells), grouped by file from the `<file path>`
  tags, capped at 200 lines / ~8,000 characters, lines cut at 500 characters.
  The diff is the first text block of that user message, before the task; the
  snapshot moves on, so it is sent once. History is never rewritten.
- New protocol event `instructions_updated { files, added, removed }`
  (append-only, protocol stays 1); the human renderer prints one line.
- Compaction (automatic or `/compact`) uses the pinned prompt for the summary
  request, then clears the pin, so the next user turn pins a fresh prompt with
  the current instructions (the earlier diffs were summarised away).
- Subagents keep building their own prompt; forks start unpinned.
- The pinned prompt keeps the git status and date from when it was pinned.

Spec: SPEC-0003 AC23. Tests: `instruction_update_is_a_line_diff_by_file`,
`instruction_update_is_bounded` (prompt.rs);
`pinned_prompt_stays_stable_and_instruction_changes_arrive_as_a_diff`,
`unpinned_prompt_is_rebuilt_each_turn`, `compaction_repins_the_prompt`
(agent_loop.rs); `pinned_prompt_sends_instruction_changes_as_a_diff` (e2e);
protocol round trip.

## Evaluation

Not yet: needs multi-turn chats against a caching provider, comparing the
cached share of input tokens with the option on and off.

## Decision

Pending maintainer review.

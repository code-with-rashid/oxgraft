---
id: GRAFT-0188
title: Detect prompt-cache misses and name their cause
kind: adopt
status: trial
seam: context
donor: jcode
donor_version: "v1.5.0"
license: MIT
origin: clean-room
strategy: ""
opened: 2026-12-09
decided: ""
---

## Observation

jcode runs a KV-cache monitor inside its daemon
([kv_cache_monitor.rs at v1.5.0](https://github.com/1jehuang/jcode/blob/v1.5.0/crates/jcode-base/src/kv_cache_monitor.rs),
[HARNESS.md § KV cache](https://github.com/1jehuang/jcode/blob/v1.5.0/docs/HARNESS.md#kv-cache)).
Before each provider request it records a signature (hash of the static system
prompt, hash and count of the tool definitions, one hash per message) and the
route (provider, account, model, upstream provider, cache TTL). After the
response it compares the provider-reported cache read with what the previous
request made cacheable; a shortfall above a floor (1,024 tokens; 2,048 for
OpenAI and 3,072 for Gemini, whose implicit caches routinely leave the tail of
the previous request uncached, refined per session from observed gaps) becomes
a `KvCacheMiss` event with one reason, checked in this order:
`provider_switch`, `account_switch`, `model_switch`, `upstream_switch`,
`expired` (idle past a known TTL), `system_changed`, `tools_changed`,
`compaction` (the provider compacted), `prefix_changed` (an earlier message
differs), `daily_rollover`, `zero_read`, `low_read`. The three prefix reasons
are marked **harness-caused**: they "should essentially never happen and
indicate a bug unless documented". Every client gets the same event; the TUI
shows a "cache went cold" notice.

jcode is MIT (policy `adapt`), but this proposal is written from its docs and
the behaviour of the module; an implementation should be written fresh
(origin `clean-room`), or the origin changed to `adapted` with a NOTICE entry if
code is reused.

## Why it matters

Oxgraft already sends a prompt-cache key and reports cached input tokens
(GRAFT-0146, ADR 0009), pins the system prompt (GRAFT-0160), defers MCP schemas
(GRAFT-0167) and prunes with cache cost in mind (GRAFT-0111, GRAFT-0155). Each
of these exists to keep the cached prefix stable, but nothing checks that it
stays stable: a regression that rewrites an earlier message, reorders tools or
changes the system prompt mid-session costs the whole prefix on every turn and
shows only as a lower cached share in aggregate usage, if anyone looks. Naming
the cause per request turns a silent cost regression into a visible, testable
event, and separates what Oxgraft did (system/tools/prefix changes) from what
it can't help (model switch, TTL expiry, provider rollover).

## Hypothesis

With the monitor on, a scripted multi-turn mock session (and a recorded
Anthropic/OpenAI session) produces **no `harness_caused` cache-miss events** on
the default profile, and each deliberate change (switching model, toggling a
tool, editing an earlier message in a test build, `/compact`) produces exactly
one event with the matching reason. Measured on real providers: false alarms
(misses on byte-identical appends) under 1 in 50 requests for OpenAI and
Gemini after the tail-gap tolerance. Reject if the tolerance can't get false
alarms that low, or if the event never fires on a harness-caused change
across the eval set (no value over GRAFT-0146's counters).

## Implementation

Iteration 379, clean-room from jcode's docs and described behaviour (no code
read or copied). In core, like the loop guard (no strategy, no seam change,
no ADR): `crates/oxgraft-core/src/cache_watch.rs`.

- After each top-level completion, `cache_watch::observe` builds a signature
  of the request as sent: `provider/model`, a hash of the system prompt, one
  `(name, hash)` per tool definition, one hash per message (serde JSON
  streamed into `DefaultHasher`, no string built), plus the session's
  compaction count and elided-output count. It keeps only the previous one
  on the session (`Session::cache_watch`, `#[serde(skip)]`).
- Expected cacheable size is the previous request's `input_tokens` (no
  `cache_creation` field needed, so `Usage` and the provider seam are
  unchanged). A miss is a shortfall above jcode's floors: 1,024 tokens
  (Anthropic, Bedrock, Vertex, mock), 3,072 (Gemini), 2,048 (other
  OpenAI-compatible). Previous requests under the floor set no expectation.
  Nothing fires until the provider has reported a cache read in the session,
  so providers without a prompt cache (or that don't report one) are never
  flagged; a resumed session starts unarmed.
- Reasons, first match wins, others listed in `detail`: `model_switch`,
  `expired` (over 5 min between sends), `compaction`, `system_changed`,
  `tools_changed` / `mcp_tools_changed` (only `mcp__*` or `tool_search`
  differ: GRAFT-0167 revealing tools, MCP servers changing), `context_pruned`
  (ADR 0008 elided more outputs), `history_edited` (first differing message
  named), `unknown`. `harness_caused` is true only for `system_changed`,
  `tools_changed` and `history_edited`: the prefix changed without Oxgraft
  meaning to. Compaction, pruning and MCP reveals are deliberate trades,
  model switches and idle time are the user's, `unknown` is the provider's.
  `expired` ranks above the prefix reasons, as in jcode: with an expired cache
  the miss happens anyway; the prefix cause still shows in `detail`.
- Protocol: new append-only `cache_miss { reason, harness_caused,
  expected_tokens, cached_tokens, detail }` event; `PROTOCOL_VERSION`
  unchanged. Session gains saved counters `cache_misses` and
  `harness_cache_misses` (shown in `/cost` and `sessions --json`). The human
  renderer prints nothing per miss; after a run with misses it prints one
  summary line (`prompt cache missed 2 time(s): system_changed, compaction;
  1 caused by Oxgraft changing the cached prefix`).
- **On by default, no knob.** It changes no request and no decision, costs
  one hash pass over the request (the provider serializes the same bytes to
  send them), and is silent unless a miss happened. Off by default would mean
  the regressions it exists to catch go unseen.
- Mock provider: `"prompt_cache": true` simulates a prefix cache (shared
  leading messages served when system and tools match), off by default.
- Tests: `cache_watch` unit tests (every reason, harness flag, floors, the
  unarmed and small-previous cases, `detail` listing); `agent_loop.rs`
  `cache_misses_name_their_cause` (unpinned prompt + AGENTS.md edit =
  harness-caused `system_changed`; `/compact` = `compaction`; appends no
  miss), `a_pinned_prompt_keeps_the_cache_across_instruction_changes`
  (GRAFT-0160 removes the `system_changed` miss), `no_cache_miss_without_cache_reads`;
  render `cache_misses_are_summed_up`; mock `simulates_a_prefix_prompt_cache`.
  Spec: SPEC-0001 AC105-AC107.
- Finding from building it: with `pin_system_prompt` off (the default) the
  system prompt carries git status, so in chat every user turn after a file
  change is a harness-caused `system_changed` miss. The evaluation should
  measure how often that happens on real sessions; it is evidence for
  GRAFT-0160's default.
- Not done: provider/account/upstream route switches beyond the model string,
  per-session refinement of the tail floor, TTLs other than 5 minutes (1-hour
  Anthropic caches are not requested by Oxgraft), misses across processes
  (`run --resume`) since the watch is not saved.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

## Decision

Pending.

## Review fix (iteration 386)

The review of 373–380 noted that `Signature::of` re-serialized and hashed
the whole history (base64 images included) after every top-level request.
The session's `CacheWatch` now keeps per-message hashes by index and hashes
in full only new messages, or ones whose cheap fingerprint (block shape,
string lengths, first and last 64 bytes) changed, as the request view does
when it elides an output or names an image in text; a compaction, an
elision or another route drops the kept hashes (SPEC-0001 AC108). The
trade: an edit that keeps a message's length and both ends is not seen as
`history_edited`; the history is append-only, so that would be a harness
bug of a kind the view doesn't make. Test:
`signatures_hash_only_new_or_changed_messages`.

---
status: proposed
date: 2026-12-09
---

# ADR 0019: Usage reports reasoning tokens; the thinking line shows them

## Context

With adaptive thinking most of a request's output can be reasoning the user
never sees. The live thinking line (GRAFT-0180) counts seconds but no
tokens, and the end-of-run summary prints one `out` number with no
breakdown. GRAFT-0180 left a token count on the line as a follow-up needing an
ADR. STATUS "Next up" item 4 names it as the next idea. GRAFT-0201 proposes it.

What exists today:

- `Usage` (`oxgraft-seams`, `model.rs`) has `input_tokens`, `output_tokens`
  and `cached_input_tokens` (ADR 0009). It has no reasoning field.
- The Anthropic provider (`anthropic.rs`, also used by `bedrock.rs` and
  `vertex.rs` through `parse_response_as`/`StreamState`) reads
  `input_tokens`, `cache_read_input_tokens`, `cache_creation_input_tokens`
  and `output_tokens`. When streaming, `StreamState` copies every top-level key
  of each `message_delta`'s `usage` into the final message, so a nested object
  there arrives whole. Nothing reads a reasoning count.
- The OpenAI-compatible provider (`openai.rs`) already reads
  `usage.completion_tokens_details.reasoning_tokens` and a top-level
  `usage.reasoning_tokens` (GRAFT-0132, after goose). It uses them only to add
  reasoning back into `output_tokens` when a gateway reports it outside
  `completion_tokens` (`prompt + completion + reasoning == total`). It then
  throws the number away.
- The provider `stream` callback carries visible text only (ADR 0007). So a
  token count can't change while one request is still in flight.
- Events with token counts: only `session_finished` (`input_tokens`,
  `output_tokens`, optional `cached_input_tokens`) and `cache_miss`. No event
  reports usage per request.
- The turn meter (GRAFT-0197, opt-in, trial) shows the model
  `total in I (cached K) out O` and a cost from the configured
  `price = { input, output, cached_input }`. `Price::cost` charges
  `output_tokens` at `output`.

### Where providers report reasoning tokens

Only what the public API docs fetched for this ADR or the existing provider
code shows. "Unknown" means it was not checked, not that the field is missing.

| Provider in Oxgraft | Field | Inside the output count? | When streaming | Source |
|---|---|---|---|---|
| `anthropic` | `usage.output_tokens_details.thinking_tokens` | Yes. Docs: "always less than or equal to `output_tokens`"; `output_tokens` "remains the inclusive, authoritative total used for billing". It counts the raw reasoning, not the summarized text returned, and is the same with `display: "omitted"`. | "this breakdown appears only on the final `message_delta` event" | [Steering thinking, Pricing](https://platform.claude.com/docs/en/build-with-claude/thinking-steering-and-cost#pricing); [Extended thinking](https://platform.claude.com/docs/en/build-with-claude/extended-thinking) (fetched 2026-12-09) |
| `bedrock`, `vertex` (Anthropic body) | Same parser, so the same field if the platform returns it | Unknown | Unknown | The docs list thinking as supported on these platforms but don't say whether they return `output_tokens_details`. **Unknown until checked against a real account** (the same open check as STATUS item 4). |
| `openai` preset (Chat Completions) | `usage.completion_tokens_details.reasoning_tokens` | Yes. The spec says reasoning tokens "are still counted in the total completion tokens for purposes of billing, output, and context window". | Only in the extra usage chunk sent before `[DONE]` with `stream_options.include_usage` | [openai-openapi `openapi.yaml`](https://github.com/openai/openai-openapi), `CompletionUsage` and `include_usage` (fetched 2026-12-09); already parsed (GRAFT-0132) |
| `openrouter`, `deepseek` (send `include_usage`) | Read the same two fields as `openai`; neither preset's own docs were checked | Unknown; GRAFT-0132 already covers "outside" | Final usage chunk | Existing code only |
| `gemini` preset (OpenAI-compatible endpoint) | Gemini's native API has `usageMetadata.thoughtsTokenCount` (`thoughts_token_count`, "Number of tokens of thoughts for thinking models"). Oxgraft uses the OpenAI-compatible endpoint, and it is **unknown** whether that endpoint maps this to `reasoning_tokens`. | Unknown | No usage while streaming (`stream_usage: false`) | [googleapis `generative_service.proto`](https://github.com/googleapis/googleapis/blob/master/google/ai/generativelanguage/v1beta/generative_service.proto) (fetched); ai.google.dev was not reachable from this session |
| `groq`, `xai`, `mistral`, `ollama`, `lmstudio`, `compatible` | Whatever they put in the two fields above | Unknown | No usage while streaming (`stream_usage: false`) | Existing code only |
| `mock` | None yet | n/a | n/a | Must gain a way to report it, for tests |

OpenAI's Responses API reports `usage.output_tokens_details.reasoning_tokens`
(same spec). Oxgraft doesn't use that API, so this ADR doesn't cover it.

`oxgraft-seams` changes only with an ADR. Adding a field to `Usage` is such a
change.

## Options

1. **CLI-only estimate from streamed thinking text.** No seam change, but
   wrong. Anthropic streams *summarized* thinking, or nothing with
   `display: "omitted"`, yet bills the full reasoning. The docs warn that "the
   billed output token count does **not** match the visible token count".
   OpenAI streams no reasoning text at all. The line would show a number that
   is not what was spent. Rejected.
2. **A reasoning-progress callback on the provider seam** (a second `stream`
   callback, or a delta enum), so the line could count up during a request.
   No provider documented above gives a running count. Anthropic and OpenAI
   give the count once, at the end. The callback would only carry the
   estimate from option 1. Rejected, at least until a provider streams a real
   running count.
3. **`Usage` gains a reasoning count, filled from the final usage. Two existing
   events carry it as optional fields. The line shows the run's confirmed
   total.** Additive, exact where the provider reports it, and absent where it
   doesn't.
4. **Option 3 plus a new per-request `usage` event** for headless consumers.
   Useful later (agentic-arena could plot reasoning per step), but it adds an
   event that no current consumer needs. Deferred: it can be added later
   without changing anything this ADR decides.
5. **`reasoning_tokens: Option<u64>`** to tell "not reported" apart from "the
   model didn't think". It makes `Usage::add` and the session totals messy:
   one run can mix requests and providers that report and ones that don't. An
   `Option` total would turn `None` as soon as one request leaves the field
   out. The display already omits zero (as with `cached_input_tokens`).
   Rejected in favour of a plain `u64` with the ADR 0009 rules.

## Decision (proposed)

Option 3.

- **Seam.** `Usage` gains `reasoning_tokens: u64`, `#[serde(default)]` so saved
  sessions still load. It is the part of `output_tokens` the provider says was
  reasoning. `output_tokens` keeps its meaning (all output, reasoning
  included), so budgets, compaction triggers, `context_tokens`, stats and
  `Price::cost` don't change. `Usage::add` sums it. No new dependency.
  Every `Usage { .. }` literal (about 16, all in this repository) names the
  field.
- **Invariant.** Providers clamp `reasoning_tokens <= output_tokens`, as
  `cached_input_tokens` is clamped to `input_tokens`. Zero means "none
  reported", which covers "no thinking" and "provider doesn't say".
- **Providers.**
  - Anthropic, Bedrock and Vertex read
    `usage.output_tokens_details.thinking_tokens`. Non-streaming, it is in the
    response. Streaming, the final `message_delta` already merges its `usage`
    keys, so the parser only reads the nested field. If Bedrock or Vertex
    leave it out, the count stays zero. That is not an error.
  - OpenAI-compatible keeps the number GRAFT-0132 already computes
    (`completion_tokens_details.reasoning_tokens`, else top-level
    `reasoning_tokens`) and stores it. The add-back rule is unchanged. After
    it, reasoning is always inside `output_tokens`.
  - No field names are guessed for providers not documented above. They get a
    count only if they use one of the two fields already parsed.
  - The mock provider can be scripted to report a reasoning count.
- **Protocol (append-only, `PROTOCOL_VERSION` stays 1).**
  - `session_finished` gains `reasoning_tokens: u64`,
    `#[serde(default, skip_serializing_if = "is_zero")]`: the run's total,
    omitted when zero.
  - `turn_started` gains the same optional `reasoning_tokens`: the run's total
    from requests that have *finished* before this one, omitted when zero. It
    is a confirmed number, never an estimate of the request about to start.
    Old consumers ignore both fields. Old streams parse, with zero.
- **Thinking line.** When the latest `turn_started` carries a non-zero
  total, the line becomes
  `⠋ thinking… 12s · 4.2k reasoning tokens so far · Ctrl-C to interrupt`. It
  shows nothing extra when the total is zero. The number changes only at a
  new `turn_started`, never during a request. GRAFT-0180's drawing,
  terminal and config gating, and AC42-AC44 behaviour are unchanged.
- **End-of-run summary.** The human summary adds `(R reasoning)` after the
  `out` count when R > 0, the same way `(K cached)` follows `in`.
  `oxgraft sessions --json`, which already prints
  `cached_input_tokens`, adds `reasoning_tokens` next to it.
- **Turn meter (GRAFT-0197): unchanged in this ADR.** The meter is a trial
  whose evaluation is pending. Changing what the model reads mid-trial would
  confound it. A follow-up may add `out O (reasoning R)` once 0197 is
  evaluated. The meter's `out` total already includes reasoning, so its
  budget, context and cost figures are correct either way.
- **Cost (`price`): unchanged.** Both documented providers bill reasoning as
  output and include it in the output count, so `Price::cost` already charges
  it once at `output`. No `reasoning` price field is added, and nothing adds
  `reasoning_tokens` to anything (that would double-count it).
- **Subagents.** Their usage already rolls into the parent's totals the way it
  does today. Only top-level requests emit `turn_started`, so the line shows
  the top-level run.

## Consequences

- The user sees how much of a run's output was reasoning, after each request
  and at the end, and nothing is reported that the provider didn't report. A
  long first thinking phase still shows only seconds. The count appears from
  the second request on.
- One more `Usage` field. Literals across crates must be updated (mechanical).
  Saved sessions load, and old event streams parse.
- Providers that report nothing (OpenAI-compatible presets without
  `include_usage` while streaming, possibly Bedrock and Vertex) show no count.
  That is honest, but it can look like "no reasoning". The docs page for the
  line says "when the provider reports it".
- Headless consumers get per-run totals (`session_finished`) and a running
  total (`turn_started`), but not a per-request split unless they diff
  consecutive `turn_started` values. Option 4 stays open.
- Nothing the model sees changes. No prompt-cache prefix changes (nothing is
  added to requests).

## Acceptance evidence

This ADR moves to `accepted` when:

1. **Provider unit tests** (SPEC-0001, new ACs):
   - Anthropic non-streaming and streaming. A final `message_delta` with
     `"usage": {"output_tokens": 348, "output_tokens_details":
     {"thinking_tokens": 312}}` gives `reasoning_tokens: 312,
     output_tokens: 348`.
   - With the details missing, the count is 0.
   - A value above `output_tokens` is clamped.
   - The Bedrock and Vertex stream paths give the same result from the same
     events.
   - OpenAI-compatible: the GRAFT-0132 cases keep their `output_tokens` and now
     also report `reasoning_tokens: 20`. A response without details reports 0.
2. **Seam test.** `Usage` JSON without the field loads with 0, and `add` sums
   it (alongside `usage_without_cached_tokens_still_loads`).
3. **Protocol round-trip.** `session_finished` and `turn_started` with and
   without `reasoning_tokens`. Zero is omitted when serializing, and an old
   line without it parses.
4. **CLI.**
   - `indicator` and `render` tests: the line includes the count only when
     the total is non-zero, and the count changes only on `turn_started`.
   - The summary prints `(R reasoning)`.
   - e2e with the mock provider scripted to report reasoning: `--json`
     carries the fields, and stdout and stderr off a terminal are unchanged
     apart from the summary.
5. **Cost unchanged.** `turn_meter` cost tests give the same dollars with
   `reasoning_tokens` set as without.
6. **Real-model check** (recorded in GRAFT-0201):
   - One Anthropic run with adaptive thinking, streaming and not, where the
     reported count is non-zero and at most `output_tokens`.
   - One OpenAI reasoning-model run with `include_usage`.
   - Bedrock and Vertex noted as reporting or not reporting the field. Until
     then their row above stays "unknown".

Until this ADR is accepted, GRAFT-0201 is not implemented.

---
id: SPEC-0001
title: Conversation model and providers
status: implemented
grafts: [GRAFT-0045, GRAFT-0146, GRAFT-0156, GRAFT-0177]
---

# SPEC-0001: Conversation model and providers

## Goal

Oxgraft works with any AI model that supports tool calling, through one
provider-neutral conversation model and a small `Provider` trait.

## Design

- `oxgraft-seams::model` holds the neutral types: `Message`, `Block`
  (`Text`, `Image`, `ToolUse`, `ToolResult`, `Opaque`), `ToolSpec`, `Completion`,
  `StopReason`, `Usage`, `ProviderError`.
- `Block::Opaque { provider, raw }` carries provider-specific blocks that must
  be sent back unchanged (e.g. Anthropic `thinking` blocks). A provider
  re-emits only its own opaque blocks and silently drops others.
- History is **append-only**: the loop never edits or removes earlier blocks.
  (Required by Anthropic's preserved-thinking check; also simplest to reason about.)
- `oxgraft-providers` implements:
  - `anthropic`: native Messages API (`anthropic-version: 2026-10-21`), raw
    HTTP; default model `claude-opus-5-5`; `thinking` omitted (adaptive by default).
  - `openai`-compatible Chat Completions, with presets for OpenAI,
    OpenRouter, DeepSeek, Groq, Gemini (OpenAI endpoint), xAI, Ollama,
    LM Studio, and any custom base URL.
  - `mock`: scripted responses from a JSON file, for deterministic tests.
- Model strings are `provider/model` (e.g. `anthropic/claude-opus-5-5`,
  `ollama/qwen3`), or `mock:<path>`.

## Acceptance criteria

- **AC1** Model strings parse into provider + model; unknown providers give an
  error listing the known ones.
- **AC2** Anthropic requests serialise system, tools and messages in API shape;
  tool results from one turn go back in a single user message.
- **AC3** Anthropic responses parse text, tool_use and stop reasons
  (`end_turn`, `tool_use`, `max_tokens`, `refusal`); thinking and unknown
  block types round-trip unchanged as `Opaque`.
- **AC4** OpenAI-compatible requests map tools to `function` tools, tool calls
  to `tool_calls` with string `arguments`, tool results to `role: tool`;
  responses map back, including malformed `arguments` (kept as a string error
  input rather than a crash).
- **AC5** Retries: 408/409/429/5xx and transport errors retry with exponential
  backoff (honouring `retry-after`), up to a limit; 400/401/403/404 do not.
  Errors say which provider, status and message.
- **AC6** Missing API keys produce an actionable error naming the env var.
- **AC7** The mock provider replays turns in order and errors clearly when the
  script runs out.
- **AC8** With streaming on (default), Anthropic and OpenAI-compatible providers
  request server-sent events and report text as it arrives; the completion they
  return equals the non-streaming one (same parser). A stream that ends early or
  sends an error event is a classified error (overloaded = transient). An
  OpenAI-compatible server that rejects the streaming request with a 4xx gets a
  plain request instead.
- **AC9** The model may be given as a short alias (`opus`, `sonnet`, `haiku`,
  `fable`, any case), resolving to the current Anthropic model id.
- **AC10** Requests to Anthropic Opus/Sonnet 4.6+ and Fable models include
  `thinking: {type: "adaptive"}` unless `thinking = false`; other models get no
  `thinking` field.
- **AC11** Requests carry the session id: the OpenAI preset sends it as
  `prompt_cache_key`, OpenRouter as `session_id`, other presets not at all.
  `Usage.cached_input_tokens` reports the cached part of `input_tokens`
  (OpenAI `prompt_tokens_details.cached_tokens`, Anthropic
  `cache_read_input_tokens`); `session_finished` carries it when non-zero.
- **AC12** `Retry-After` is read as seconds or as an HTTP date. A rate-limit
  response that is about quota or billing (OpenAI `insufficient_quota`, or
  billing wording from any provider) is not retried and says so. When the
  server asks to wait longer than the retry policy's longest wait, the error
  is returned at once, naming the requested wait, instead of retrying early.
- **AC40** A retry hint (`Retry-After`, or a `retryDelay` in the body) makes
  only quota wording ("exceeded your current quota", "billing details") a
  rate limit; billing wording ("credit balance is too low", "out of
  credits", "payment required") and OpenAI's `insufficient_quota` are still
  not retried, whatever hint comes with them.
- **AC41** User messages may carry images (`Block::Image`, ADR 0014): media
  type plus base64 data, saved with the session and sent again on resume.
  Anthropic gets native `image` blocks with a base64 source; OpenAI-compatible
  servers get content parts with an `image_url` `data:` URI, in block order (a
  message without images stays a plain string).
- **AC42** `oxgraft run --image PATH` (`-i`, repeatable) attaches images to the
  task's message. A path outside the workspace, one the `read` approval rules
  deny (e.g. `.env`), a missing file or non-regular file, a file over 5 MiB,
  more than 20 images, or bytes that are not PNG, JPEG, GIF or WebP (sniffed,
  whatever the extension) is refused with an error naming the path (exit 2)
  before any request is sent.
- **AC43** A provider takes images only if it says so (`accepts_images`, default
  no): images for a model that can't take them fail the run with an error
  naming the provider and model (exit 1), whether they are new or in a resumed
  history; they are never dropped from a request. Anthropic `claude-*` models
  and every OpenAI-compatible preset but DeepSeek say yes; the mock says yes
  unless its script sets `"images": false`, and `{images}` in a scripted reply
  lists the images it was sent.
- **AC44** In `run` and chat, `@path` mentions of `.png`, `.jpg`, `.jpeg`, `.gif`
  and `.webp` files attach the image under the same rules instead of inlining
  text; a mention of a missing file is ignored, one that is refused gives a
  warning and is not attached.
- **AC45** One request carries at most 20 MiB of images (decoded bytes),
  counting every image in the history as well as the new message's: `run
  --image` paths totalling more are refused before any request is sent (exit
  2), and a run whose history plus new images is over the cap fails before
  sending with an error that names the cap and how to drop images
  (`/compact`, `/clear`), never a 413 from the server.
- **AC46** `--image` and `@` mentions share the caps (20 images per message,
  AC42; 20 MiB per request, AC45): images given with `--image` count first,
  and a mention past either cap gets a warning and is skipped; the run goes on.

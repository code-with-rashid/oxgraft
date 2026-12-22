---
id: GRAFT-0237
title: Learn the model's context window instead of assuming 200k
kind: adopt
status: proposed
seam: context
donor: mini-swe-agent
donor_version: "v3.1.0"
license: MIT
origin: adapted
strategy: ""
opened: 2026-12-22
decided: ""
---

## Observation

mini-SWE-agent v3.1.0 turned compaction on by default and, in the same
release, made every model class report its own `context_window`
([53d654f](https://github.com/SWE-agent/mini-swe-agent/commit/53d654feab4570966f84516ad6ba3ac3def8f27f),
[da8ca98](https://github.com/SWE-agent/mini-swe-agent/commit/da8ca98705d38f731922886b06e23c0d66712277)):

- an explicit `model.context_window` wins;
- otherwise each backend asks its own source: LiteLLM's model registry
  (`max_input_tokens`), OpenRouter's
  `GET /api/v1/models/{model}/endpoints` (`max_prompt_tokens`, else
  `context_length`), Requesty's models API
  ([openrouter_model.py at v3.1.0](https://github.com/SWE-agent/mini-swe-agent/blob/v3.1.0/src/minisweagent/models/openrouter_model.py));
- the commit notes that subtracting max output tokens from the window gave
  far too small values (13k instead of 131k for gpt-oss-120b), so it uses the
  input limit as reported;
- if nothing knows the model it refuses to run with
  `ValueError: Please set model.context_window` and the troubleshooting doc
  names the three fixes (set it, add it to the registry, or turn compaction off)
  ([troubleshooting.md at v3.1.0](https://github.com/SWE-agent/mini-swe-agent/blob/v3.1.0/docs/models/troubleshooting.md#unknown-context-window)).

Verified by reading the source at v3.1.0 (policy `adapt`). One flaw to avoid
when adapting: OpenRouter's lookup takes the **largest** endpoint's limit
(`max(...)` over endpoints), while a request may be routed to a smaller one.

## Why it matters

Oxgraft assumes a 200,000-token window for every provider except `ollama` and
`lmstudio` (32,768, GRAFT-0064) unless the user sets `context_window`
(`crates/oxgraft-cli/src/config.rs`, `main.rs` `LOCAL_PROVIDERS`). With the
OpenAI-compatible presets (OpenRouter, DeepSeek, Groq, Cerebras, …) many
models have 128k or smaller windows, so compaction at 80% of 200k (160k)
never fires before the provider rejects the request; Oxgraft then relies on
the overflow retry (GRAFT-0131), paying for a failed request each time and
compacting late. Conversely, a 1M-window model is compacted at 160k for no
reason unless the user knows to set it (GRAFT-0168 caps large windows but
needs to know the window first).

## Hypothesis

With the window learned per model, runs on non-Anthropic presets hit zero
`context_length_exceeded` errors before the first compaction on a long eval
task (today: at least one per compaction for models under 160k), at no extra
model tokens; the only cost is one cached metadata request per model.

## Implementation

Strategy-free provider change behind config: a `context_window = "auto"`
(default for remote presets) that resolves, in order, the user's value, a
small built-in table for first-party models (Anthropic, OpenAI), and for
OpenRouter the endpoints API, taking the **smallest** endpoint's
`max_prompt_tokens`/`context_length` (not the largest, as upstream does).
Cache per model under `.oxgraft/` with a TTL; offline or unknown falls back to
today's 200k with a one-time warning naming `context_window` (do not refuse to
run: unlike mini-SWE-agent, Oxgraft has the overflow retry as a safety net).
Show the resolved window and its source in `oxgraft doctor`. Tests with a
local fake server for the OpenRouter lookup (never the real network).

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

Commands used, so anyone can rerun it.

## Decision

Pending.

---
id: janus
repo: janus-sh/Janus
license: MIT
policy: adapt
last_reviewed: "v0.3.2"
status: reviewed
---

# Janus

[janus-sh/Janus](https://github.com/janus-sh/Janus) · MIT · policy `adapt`

A terminal coding agent that runs only on **free model tiers** (OpenRouter free models, Gemini free tier, Groq,
optionally Cerebras). It is a thin distribution of [pi](pi.md) (`@earendil-works/pi-coding-agent` 1.6.1, pinned as a
dependency): pi supplies the TUI, tools, sessions and providers; Janus adds about 1,600 lines of JavaScript for a
**free-model router** (registered with pi as the model `janus/free`), key setup, `janus doctor`, and branding. The
README says the project is maintained by an AI agent with a human holding the keys. For tools, edits, approvals and
context, see the pi profile; this review covers what Janus adds.

First review at `v0.3.2` (2026-11-26, [d986b34](https://github.com/janus-sh/Janus/commit/d986b349ea73e48a93cf7b905e48a678e2dc674e))
from README, CHANGELOG and source (**Verified**; policy permits; small codebase, all of `lib/` and `extension/` read).

Base: https://github.com/janus-sh/Janus/blob/v0.3.2

## By seam

| Seam | What it does | Strength or limitation? | Source |
|---|---|---|---|
| edit_format | pi's (not changed by Janus). | Neutral | [pi profile](pi.md) |
| context | pi's, plus: a model whose context window is smaller than the estimated conversation (chars/4, ×1.15 + 4,096) is **skipped for that request**; with none left it suggests `/compact`. | Neutral | [route.mjs `plan`](https://github.com/janus-sh/Janus/blob/v0.3.2/lib/route.mjs) |
| approval | pi's (not changed). | Neutral | |
| sandbox | pi's (none). | Limitation (inherited) | |
| provider | **Ordered fallback chain with rests** (**Verified**). A ranked list (`lib/free-models.json`, refreshed from the repo at start, healed against OpenRouter's catalogue) is ordered awake-first; each request tries up to 6 models. A failure **before the first token** moves the same request to the next model at once; the failed one **rests** by cause: rate limit 60 s, daily cap/quota/billing until 00:00 UTC, key refused 6 h **for every model behind that key**, context too long 0 (skip only), other 5 min. A model that **breaks off mid-answer** rests and the engine retries the turn on the next model. Rests longer than 10 min persist across restarts. `/free` lists every model as awake, resting (with why and until when) or no key. Images route only to models that take them. If the catalogue would drop more than ¾ of the list at once, it is treated as broken and ignored. | Strength | [route.mjs](https://github.com/janus-sh/Janus/blob/v0.3.2/lib/route.mjs), [janus.mjs `route`](https://github.com/janus-sh/Janus/blob/v0.3.2/extension/janus.mjs), [catalogue.mjs](https://github.com/janus-sh/Janus/blob/v0.3.2/lib/catalogue.mjs) |
| provider (keys) | Uses only keys saved by `janus setup` (`auth.json`, mode 0600). **Provider keys in the shell environment are deleted from the process** so a free agent never spends paid credit; `JANUS_ENV_KEYS=1` opts back in (**Verified**). | Strength (small) | [main.mjs](https://github.com/janus-sh/Janus/blob/v0.3.2/lib/main.mjs) |
| tools | pi's. | Neutral | |
| session | pi's. Commits made by the agent get a `Co-Authored-By: Janus` trailer (opt-out). | Neutral | [coauthor.mjs](https://github.com/janus-sh/Janus/blob/v0.3.2/lib/coauthor.mjs) |
| extension | A single pi extension; `janus doctor` prints keys found (names only), reachability, the list in use and the next three models, never calling a model; exit 1 when no model can take a request. | Neutral | [doctor.mjs](https://github.com/janus-sh/Janus/blob/v0.3.2/lib/doctor.mjs) |
| delegation | None. | Neutral | |

## Strengths worth grafting

- **Fallback across models with per-cause cool-downs**, moving on before the first token and retrying the turn when
  a model breaks off mid-answer ([route.mjs](https://github.com/janus-sh/Janus/blob/v0.3.2/lib/route.mjs),
  [janus.mjs](https://github.com/janus-sh/Janus/blob/v0.3.2/extension/janus.mjs)). Oxgraft retries one model and
  fails fast on quota (GRAFT-0156); it has no chain. Proposed as GRAFT-0200 (opt-in), with FreeHand's rule that a
  safety refusal never fails over.
- **A key failure rests every model behind that key**, not just the one that failed; a short "why and until when"
  per model is shown to the user. Part of GRAFT-0200.
- **Ambient provider keys ignored unless opted in** ([main.mjs](https://github.com/janus-sh/Janus/blob/v0.3.2/lib/main.mjs)):
  a cost-safety idea for a free/cheap profile; not proposed (Oxgraft picks the provider explicitly).
- **A remote list sanity check** (ignore a catalogue update that drops >¾ of entries): a good pattern for any
  remotely refreshed list; noted, not proposed.

## Limitations to avoid

- **Error classification by regex over message text** (`restFor`): e.g. any `403` or "insufficient" counts as a
  daily cap, and the mid-stream error text is rewritten so the engine's own retry regex matches. Brittle; Oxgraft
  should classify on status codes and typed provider errors first.
- **The model changes silently between requests** within one conversation (shown only in the footer), so a session
  is not reproducible and the quality of each turn varies; tool-calling reliability differs per model (0.3.2 demoted
  a model that "answered with a made-up result instead of calling the tool").
- **Free tiers may train on what is sent** (README says so); code and command output go to whichever free provider is
  awake.
- Mid-stream retry re-sends the whole turn to a different model; partial output already streamed to the screen is
  discarded by the engine, which is safe only because nothing from it was executed.

## Change log of our reviews

| Date | Upstream range | Reviewer | Summary |
|---|---|---|---|
| 2026-12-09 | first review at v0.3.2 | discovery triage agent | JavaScript, MIT, a free-tier distribution of pi 1.6.1. Free-model router: ranked list, up to 6 tries, per-cause rests (60 s rate limit, daily cap to UTC midnight, key refusal rests the whole provider), mid-answer breaks retried on the next model, ambient paid keys ignored. Regex error classification, silent model switching. Proposed GRAFT-0200 |

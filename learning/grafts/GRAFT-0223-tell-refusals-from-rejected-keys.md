---
id: GRAFT-0223
title: Tell a refused request apart from a rejected API key in errors and hints
kind: avoid
status: trial
seam: provider
donor: claude-code
donor_version: "v2.1.346"
license: proprietary
origin: clean-room
strategy: ""  # none: provider error text and the CLI hint (http.rs, render.rs), always on; no seam, no flag
opened: 2026-12-12
decided: ""
---

## Observation

Claude Code 2.1.346 CHANGELOG: "Fixed Claude Code telling you to run `/login`
when the API refuses a request for another reason, such as a blocked IP
address" ([changelog](https://github.com/anthropics/claude-code/blob/v2.1.346/CHANGELOG.md)).
Reference donor: changelog only.

## Oxgraft today (verified 2026-12-12)

`crates/oxgraft-providers/src/http.rs` classifies 401 and 403 alike as
`ErrorKind::Auth`, and `crates/oxgraft-cli/src/render.rs` gives every message
containing "http 401", "http 403" or "unauthorized" the hint "the API key was
rejected; check the key env var for this provider". Reproduction: a fake
OpenAI-compatible server on 127.0.0.1:11434 answering HTTP 403 "Access denied:
requests from your region are not allowed."; `oxgraft run -m ollama/test "hi"`
ends with `hint: the API key was rejected`, for a provider that takes no key.

## Why it matters

The first real-model runs will meet 403s that are not key problems: a region or
IP block, a model the key's organisation may not use (Anthropic
`permission_error`), a gateway or WAF policy, Bedrock/Vertex IAM. Sending the
user to their key wastes the first hour.

## Hypothesis

With the graft, each hint names what the provider said: 401 (or an
`authentication_error` type) → key rejected; 403 / `permission_error` →
"refused: the key was accepted but this request isn't allowed (model access,
region or IP, gateway policy)", quoting the provider's own error type; a 403 to
a provider with no key never mentions a key. Test: one fake-server case per
cause; success = no case gets a wrong hint. Reject if a real 401 loses its key
hint.

## Implementation

Trial, iteration 940 (SPEC-0001 AC160-AC162). Clean-room: only Claude Code's
changelog line was read (policy `reference`). Provider error text and the
CLI hint; no seam, core or strategy change.

- **The error names its type** (`crates/oxgraft-providers/src/http.rs`,
  `error_type`, `with_error_type`): an HTTP 401 or 403 message ends with
  `(error type: <type>)` when the body gives one and the message doesn't
  already hold it, most specific first: an OpenAI-style string `error.code`
  (`invalid_api_key`, `unsupported_country_region_territory`), Google's
  `error.status` (`PERMISSION_DENIED`), Anthropic's `error.type`
  (`permission_error`). An Anthropic stream `error` event of type
  `authentication_error` or `permission_error` carries it the same way
  (`anthropic.rs`). Other statuses are unchanged.
- **`ErrorKind::Auth` is kept for both statuses**, as the record asked:
  retries, the fallback chain's six-hour rest for a refused key
  (GRAFT-0200) and the headers helper's refetch on 401/403 (GRAFT-0214)
  decide exactly as before. Splitting the kind would change those rests; a
  403 that is a model-access refusal arguably deserves a shorter one, left
  as a question below.
- **The hint is split** (`crates/oxgraft-cli/src/render.rs`, `auth_hint`):
  the status decides first (401: key; 403: refusal), the words only when
  there is no status or a 403's own text names the key (`API key not
  valid` is what Gemini says, though with a 400 today). A refusal hint
  quotes the type and says a rejected key is answered with 401, and lists
  model access, a region or IP block, and a gateway or account policy.
  `failure_hint` now returns a `String` to carry the provider id and type.
- **A provider that sends no key** (presets with no `key_env`: `ollama`,
  `lmstudio`) is never told its key was rejected: a 403 says it sends no
  key and to look at a proxy, firewall, gateway policy or region/IP block;
  a 401 says the server asked for credentials it doesn't send and points
  to `headers_command`.

**On by default, no flag, no profile (why).** As with GRAFT-0216/0217/0218:
this replaces a wrong statement ("the API key was rejected" for a request
whose key was accepted, or for a provider with no key) with a correct one.
No strategy, `profiles/default.toml` and nothing the model sees change;
there is no alternative behaviour worth comparing in an evaluation.

Not covered: Bedrock and Vertex still add their own credential advice to
every `Auth` error in the message (`explain`), which for an IAM
`AccessDeniedException` (model access not enabled) mentions keys too; the
CLI hint after it is now the refusal one. The `oxgraft doctor --live`
probe was not changed.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

Tests: `refusals_carry_the_providers_error_type` (http.rs unit),
`stream_error_types_carry_their_documented_status` (Anthropic stream, extended),
`refusals_name_the_providers_error_type_over_http` (providers `http_fake.rs`,
local fake server: Anthropic 403/401, the plain-text region block from
`ollama`, OpenAI's region code), `refusals_are_told_apart_from_rejected_keys`
(render.rs, one case per cause), and the record's reproduction end to end:
`a_refused_request_to_ollama_is_not_blamed_on_a_key`
(`crates/oxgraft-cli/tests/first_run_repros.rs`): exit 1, one request, the hint
"the server refused this request (HTTP 403); `ollama` sends no API key, so this
is not a key problem: …". No case gets a wrong hint and a real 401 keeps its
key hint. No eval run: no model-visible change.

## Decision

Open. Questions for a maintainer: should a 403 keep resting every model behind
the same key for six hours in a fallback chain (GRAFT-0200), or rest only that
model, since a `permission_error` is usually about one model? Should Bedrock's
and Vertex's credential advice (`explain`) also be skipped for an access-denied
403?

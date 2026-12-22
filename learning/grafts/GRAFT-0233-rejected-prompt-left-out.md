---
id: GRAFT-0233
title: Leave a prompt the provider rejected as input out of later requests
kind: adopt
status: proposed
seam: context
donor: qwen-code
donor_version: "v0.30.9"
license: Apache-2.0
origin: adapted
strategy: ""
opened: 2026-12-22
decided: ""
---

## Observation

Qwen Code v0.30.6 ([4286663](https://github.com/QwenLM/qwen-code/commit/4286663ed9),
PR #20942, issue #19697) handles a provider that rejects a user prompt **as input**
before producing any output (DashScope `data_inspection_failed` /
`content_filter` with `stage: "input"`, or the message "Input data may contain
inappropriate content"; an HTTP 400 only, and never an *output* inspection
failure, which is `response_data_inspection_failed`):

- the failed turn and the provider's error stay visible in the transcript;
- an append-only `input_rejected` record names the rejected prompt's id, and
  every later request, live or after resume, leaves that trailing prompt out;
- earlier turns, tool results, output rejections, ambiguous errors and ordinary
  retries are left alone; no text matching against user messages;
- compaction resets these marks; rewind to the rejected prompt still works.

Design note: [input-inspection-recovery.md at v0.30.9](https://github.com/QwenLM/qwen-code/blob/v0.30.9/docs/design/input-inspection-recovery.md);
classifier: [input-inspection.ts at v0.30.9](https://github.com/QwenLM/qwen-code/blob/v0.30.9/packages/core/src/core/input-inspection.ts);
changelog entry under 0.30.6 in [CHANGELOG.md at v0.30.9](https://github.com/QwenLM/qwen-code/blob/v0.30.9/CHANGELOG.md).

## Why it matters

Without it the unanswered prompt stays at the tail of the history and joins the
next user message, so every later turn, and `--resume`, is rejected again: the
session is lost for good. Oxgraft has this gap (checked by reading, not by a
test): `Agent::run` pushes the user message and saves the session before the
request (`crates/oxgraft-core/src/agent.rs`, around "session.messages.push(user)"),
and a non-overflow provider error ends the run as `Status::Failed` with the
message still in `session.messages`, so the next chat line or `oxgraft run
--resume` sends it again. Oxgraft's OpenAI-compatible presets include DashScope
(`crates/oxgraft-providers/src/http.rs`), and Azure-style gateways return an
HTTP 400 `content_filter` for a filtered prompt.

History stays append-only: the message is not edited or deleted; a marker
recorded after it says "not sent", the same way `elided_outputs` keeps pruned
tool output out of requests.

## Hypothesis

A session whose prompt is rejected as input can continue: on a mock provider
that returns the DashScope input-inspection 400 for a marker word, (1) the run
fails with the provider's message, (2) the next turn and a `--resume` request
contain no message with the marker, (3) a 400 that is not an input rejection
(bad request, output inspection, overflow) leaves the history and next request
unchanged, (4) the saved session still holds the rejected message. Reject if the
classifier cannot be made narrow enough that criteria (3) holds for every
provider error fixture we already have.

## Implementation

Proposed strategy-free core change behind the existing request builder:
`provider::is_input_rejection(&ProviderError)` (HTTP 400 only; DashScope codes
with `stage: input`, OpenAI/Azure `content_filter` on the prompt), a
`Session.rejected_inputs` list of message indexes saved with the session
(append-only marker, like `elided_outputs`), and the request builder skipping
those indexes when they are the trailing unanswered user message. Compaction
clears the list. Spec: a new SPEC-0003 criterion; e2e test with the `mock:`
provider. No seam change.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

Mock-provider e2e test (criteria 1-4 above); no real-model eval needed for a
recovery path.

## Decision

Pending.

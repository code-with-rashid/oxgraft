---
id: GRAFT-0177
title: Attach images to a task with --image and @shot.png
kind: adopt
status: trial
seam: provider
donor: codex
donor_version: "rust-v0.174.0"
license: Apache-2.0
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

Codex CLI takes `-i/--image PATH` (repeatable, or comma-separated) to attach
images to the initial prompt, e.g. `codex -i screenshot.png "Explain this
error"`, and the TUI accepts pasted images
([CLI reference](https://developers.openai.com/codex/cli/reference),
[features: image inputs](https://developers.openai.com/codex/cli/features)).
Gemini CLI's `@path` injection reads image files as images rather than text
([commands: `@`](https://github.com/google-gemini/gemini-cli/blob/v0.72.1/docs/cli/commands.md)),
and Claude Code accepts pasted or dragged images and image paths in a prompt
([common workflows: work with images](https://code.claude.com/docs/en/common-workflows)).

Codex is Apache-2.0 (`adapt`), but only its public docs and observed CLI
behaviour were used, so the origin is clean-room; no donor source was read.
Gemini CLI's `@` behaviour shaped the mention half.

## Why it matters

A screenshot is often the quickest description of a UI bug, an error dialog
or a design to match. Oxgraft had no way to send one: `Block` held only text,
tool calls and tool results, and `@shot.png` was silently skipped as binary.
The obvious shortcut, letting an adapter flatten a message to its text, makes
a text-only model answer as if it had seen the picture; that failure is worse
than an error.

## Hypothesis

Tasks that start from a screenshot (UI regressions, error dialogs) succeed
with an image attached at a pass rate at least equal to a hand-written
description, with no image ever reaching a model that can't take it (count of
silently dropped images: 0) and no denied path (`.env`) ever attachable.
Measure: a small eval set of screenshot tasks, `--image` vs a text
description, on `anthropic/claude-opus-5-5` and one OpenAI-compatible vision
model.

## Implementation

Seam change: [ADR 0014](../../docs/adr/0014-image-content-blocks.md)
(`Block::Image { media_type, data }`, `Provider::accepts_images`, default
no). SPEC-0001 AC41-AC44.

- `oxgraft-core/src/image.rs` (new): `load` resolves a workspace path (outside
  → refused by name and again after following symlinks), asks the `read`
  approval policy about the path as given, its workspace-relative form and
  the symlink target, requires a regular file of at most 5 MiB, sniffs PNG,
  JPEG, GIF or WebP magic bytes, and base64-encodes it (no new dependency).
  `attach_mentions` finds `@x.png|jpg|jpeg|gif|webp` mentions. Typed
  `ImageError`: `OutsideWorkspace`, `Denied`, `Unreadable`, `TooLarge`,
  `NotAnImage`, `TooMany`.
- `agent.rs`: `attach_images` (for `--image`) and `run_with_images`; at depth
  0 the task's image mentions attach too (a refused mention is a warning).
  Images go before the task text. If the backend's `accepts_images` says no,
  the run fails before the message is added; the same check runs before every
  request, so a resumed or `/model`-switched history fails the same way.
  Compaction summaries name images in text for such a model, so `/compact`
  still works. `prompt.rs`: text `@` mentions skip image extensions.
- Providers: Anthropic native `image` blocks (base64 source); OpenAI-compatible
  content parts with `image_url` `data:` URIs (DeepSeek refuses); mock
  `"images": false` and `{images}`.
- CLI: `run --image/-i PATH` (repeatable); refusals exit 2 before any request.
- Sessions keep images in full (resume works); `export` names them;
  token estimates count about 1,600 tokens per image.

Tests: `image::tests` (one per error variant, sniffing, base64 vectors),
provider request shapes (`images_are_sent_as_base64_image_blocks`,
`images_are_sent_as_data_uri_parts`, `images_go_out_in_each_api_shape_over_http`),
mock (`reports_images_and_can_refuse_them`), seam round-trip
(`image_blocks_round_trip_and_are_opt_in`), and the e2e
`images_attach_resume_and_fail_closed`.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

Not yet run: needs a screenshot eval set and a vision model.

## Decision

Pending (trial).

## Review fix (iteration 309)

There was no total cap: 20 images of 5 MiB is about 134 MiB of base64 in one
message, resent with every later request, while Anthropic refuses requests
over 32 MB. A request now carries at most 20 MiB of images (decoded),
counting the whole history: `--image` paths over it are refused before
sending (`ImageError::TotalTooLarge`), and a run whose history is over it
fails before sending with a hint to `/compact` or `/clear` (SPEC-0001 AC45).
Tests: image `refuses_images_over_the_total_cap`; agent_loop
`image_history_over_the_total_cap_fails_before_sending`.

## Review fix (iteration 310)

`@` mentions and `--image` were capped separately, so 20 `--image` files plus
one mention failed the whole run. They now share the caps: `--image` counts
first, and a mention past 20 images or 20 MiB gets a warning and is skipped
(SPEC-0001 AC46). Tests: image `mentions_share_the_caps_with_other_images`;
agent_loop `image_mentions_past_the_cap_are_skipped_with_a_warning`.

## Review fix (iteration 337)

Attached images are now also held to the API's per-image limits measured as
it measures them: 5 MiB of base64 data (3.75 MiB decoded) and 8000 px per
side, read from the image header; one whose size in pixels can't be read is
refused. New images over 2000 px that would take a request past 20 images
fail the run before sending, and history images that would break a request
are named in text in it (SPEC-0001 AC82-AC84; details in GRAFT-0181).
Test: `refuses_images_too_large_in_pixels_or_encoded`.

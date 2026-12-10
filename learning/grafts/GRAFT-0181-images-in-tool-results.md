---
id: GRAFT-0181
title: Let `read` return image files as images the model sees
kind: adopt
status: trial
seam: provider
donor: claude-code
donor_version: "v2.1.339"
license: proprietary
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

Claude Code's Read tool reads image files (PNG, JPEG and the like) and shows
them to the model as images, so asking it to "look at the screenshot in
`docs/`" or to compare a mockup with the page needs no attachment; its docs
show reading an image by path
([common workflows: work with images](https://code.claude.com/docs/en/common-workflows)),
and its changelog (2.1.333) drops an image the API rejects for size on its own
rather than failing the request
([changelog](https://github.com/anthropics/claude-code/blob/v2.1.339/CHANGELOG.md)).
OpenCode's `read` does the same for images and PDFs
([tools.mdx](https://github.com/anomalyco/opencode/blob/v2.4.6/services/site/src/docs/content/tools.mdx)).

Claude Code's policy is `reference`: only its public docs, changelog and
observed behaviour were used, so the origin is clean-room. OpenCode (MIT,
`adapt`) was read at the docs level only; no code was taken.

## Why it matters

Image input (GRAFT-0177) needs the user to attach the picture. When the model
itself finds a screenshot in a bug report folder, a design mockup or a chart a
test wrote, Oxgraft's `read` refused it as binary, so the model guessed from
the file name. The obvious way to add this, sending whatever the tool returns,
would let one `read` of a large image break a request (Anthropic refuses
requests over 32 MB) or make a text-only model fail mid-run.

## Hypothesis

On tasks where the evidence is an image file in the workspace (a screenshot
of a UI bug, a mockup to match, a plotted test result), runs with
`read_images = true` pass at least as often as without, with no run failing
because of an image (count of failed runs and 413s from images: 0) and at most
one extra turn per image. Measure: a small eval set of image-in-workspace
tasks on `anthropic/claude-opus-5-5` and one OpenAI-compatible vision model,
with and without the setting.

## Implementation

Seam change: [ADR 0016](../../docs/adr/0016-images-in-tool-results.md)
(`ToolImage`, `ToolOutput::images`, `Block::ToolResult::images`,
`ToolContext::read_images`). SPEC-0001 AC50-AC59.

- `read` (`oxgraft-tools/src/files.rs`): with `ctx.read_images`, a file whose
  bytes sniff as PNG, JPEG, GIF or WebP comes back as
  `` `shot.png` is an image (image/png, 81234 bytes). `` plus the image; over
  5 MiB is an error naming the limit. Workspace resolution and the approval
  check are the ones every `read` goes through.
- Core (`image::admit_tool_images`, called where tool outputs become results
  in both the sequential and the parallel-read paths): keeps an image only if
  the opt-in is on, the model takes images, the bytes match the media type,
  and the caps hold (5 MiB each, 20 per message, 20 MiB per request counting
  every image in the history and earlier results). Otherwise a line names
  type, size and reason; the run goes on. The system prompt says `read`
  shows images only when it is on and the model takes them.
- Requests to a text-only model (after `/model`, or resume on another model)
  and compaction summaries for one name tool images in text
  (`context::tool_images_as_text`); the history keeps them.
- Providers: Anthropic `tool_result` content becomes text then `image`
  blocks; OpenAI-compatible sends them in a user message after the tool
  messages, labelled with the call id; mock `{tool_images}`.
- Config `read_images` (user or trusted workspace), shown by `oxgraft config`;
  docs/usage.md "Attach images".

**Opt-in, not default.** It changes nothing for files that are not images
(the branch is taken only when the bytes sniff as an image and the setting is
on). But turning it on by default would change what the model receives for
every image file it reads (about 1,600 tokens and up to 5 MiB per image,
resent each turn until pruned) and add a line to the system prompt, and there
is no evaluation yet; AGENTS.md: defaults change only with evidence. Off is
exactly the old behaviour (refused as binary, prompt unchanged).

**Text-only models.** Unlike user-attached images (ADR 0014: fail closed so the
user isn't misled), a tool image the model can't see becomes a note in the
result: the model asked for it, and the note tells it plainly what it is not
seeing, so failing the whole run would only lose work.

Tests: seams `tool_result_images_round_trip_and_old_results_load`; tools
`read_returns_image_files_as_images_when_asked`; image
`tool_images_within_the_caps_are_kept`,
`tool_images_past_a_check_become_text_notes`; context
`tool_result_images_are_estimated_named_and_elided`; providers
`tool_result_images_go_inside_the_tool_result` (Anthropic),
`tool_result_images_follow_the_tool_messages` (OpenAI-compatible),
`reports_tool_result_images` (mock); core `tests/read_images.rs` (round trip
and resend, off, text-only note, total cap, 20 per message, approval rules,
switch to a text-only model); e2e `read_returns_images_when_configured`.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

Not yet run: needs an image-in-workspace eval set and a vision model.

## Decision

Pending (trial).

## Review fix (iteration 337)

Admission checked 5 MiB per image, 20 per message and 20 MiB per request, but
not the API's request-wide limits: 100 images per request, 8000 px per side,
2000 px per side once a request holds more than 20 images, and the per-image
size measured on the base64 data (Anthropic's vision docs: 5 MB encoded on
Bedrock and Vertex, 10 MB on the API). Twenty-one screenshots read one per
turn, or one 1200x9000 capture, made every later request fail with a 400.
Sizes in pixels are now read from the PNG/JPEG/GIF/WebP header (no new
dependency); the per-image cap is 3.75 MiB decoded (5 MiB encoded); a tool
image past a limit becomes a note; and before each request, history images
that would break it are named in text in that request (oldest first), the
history unchanged (SPEC-0001 AC82-AC84). Tests: `reads_dimensions_from_image_headers`,
`tool_images_past_the_request_limits_become_notes`,
`requests_over_the_limits_name_old_images_in_text`,
`large_read_images_past_twenty_in_the_request_become_notes`,
`a_history_over_the_image_limits_is_sent_with_old_images_named`.

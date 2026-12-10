---
status: accepted
date: 2026-12-08
---

# ADR 0014: User messages can carry images; providers opt in to them

## Context

Image input was an open ROADMAP item (GRAFT-0177). Codex takes
`-i/--image PATH` on the command line, and Claude Code and Gemini CLI attach
an image when a prompt names an image file. A screenshot of a failing UI or an
error dialog is often the quickest way to describe a bug.

The conversation model in `oxgraft-seams` had no way to hold an image:
`Block` was text, tool calls, tool results and provider-opaque blocks. Both
APIs we speak take images on user turns (Anthropic `image` blocks with a
base64 source; Chat Completions `image_url` parts, which accept `data:` URIs),
but not every model behind them does, and the `Provider` trait could not say
so. Sending an image to a text-only model either fails at the server or, worse,
an adapter quietly flattens the message to its text and the model answers
without having seen the picture.

`oxgraft-seams` changes only with an ADR.

## Decision

- `Block` gains `Image { media_type, data }`: the media type (`image/png`,
  `image/jpeg`, `image/gif`, `image/webp`) and the file's bytes in standard
  base64. It serialises as `{"type": "image", "media_type": ..., "data": ...}`
  like the other blocks, so sessions save and resume with their images, and
  `Message::text()` ignores it. `Message::has_images()` is a helper.
- `Provider` gains `accepts_images(&self, model) -> bool`, **defaulting to
  `false`**. Core checks it before the task's message is added and before
  every request; when it says no, the run fails with an error naming the
  provider and model. Images are never stripped from a request a model would
  otherwise get. The one exception is the compaction summary request, which
  names each image in text for a model that can't take them, so `/compact`
  is a way out of a history the current model can't read (the history itself
  is unchanged: append-only).
- Providers: Anthropic sends native `image` blocks with a base64 source and
  accepts images for `claude-*` models. The OpenAI-compatible provider turns a
  user message with images into content parts (`text` and `image_url` with a
  `data:` URI) in block order, and keeps a plain string otherwise; every
  preset except DeepSeek (whose API takes no image parts) says yes, and a
  text-only model behind them answers with a server error rather than a
  silent drop. The mock provider says yes unless its script sets
  `"images": false`, and reports what it received through `{images}`.
- Loading images is core's job (`oxgraft-core::image`), not the CLI's, so
  `run --image` and `@shot.png` mentions share one fail-closed path: the
  workspace only, the `read` approval rules (as for `@file` text mentions),
  regular files only, at most 5 MiB (Anthropic's per-image limit) and 20
  images per message, and the format is sniffed from the magic bytes, not the
  extension. No dependency is added: base64 is a dozen lines.
- The event protocol is unchanged.

## Consequences

- Every exhaustive `match` on `Block` names the new variant (five places,
  all in this repository). Token estimates count an image as about 1,600
  tokens, Anthropic's figure for a 1.15 megapixel image.
- Session files grow by the base64 size of their images (up to about 6.7 MiB
  per image). We keep them in full so a resumed session means the same thing;
  a placeholder would make a resumed "what about the second screenshot?"
  unanswerable. `prune` removes old sessions as before; `export` names images
  without their bytes.
- A third-party `Provider` implementation keeps working and refuses images
  until it overrides `accepts_images`.
- Images in tool results (e.g. a `read` of a PNG, or a screenshot tool) are
  not covered; that would be a later change to `ToolResult`.

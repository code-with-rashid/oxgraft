---
status: accepted
date: 2026-12-08
---

# ADR 0016: Tool results can carry images

## Context

ADR 0014 let user messages carry images and left "images in tool results"
open. Claude Code's Read tool and OpenCode's `read` show an image file to the
model as an image, so the model can look at a screenshot, diagram or mockup it
finds in the workspace without the user attaching it (GRAFT-0181). Oxgraft's
`read` refused such files as binary.

A tool result in `oxgraft-seams` was text only: `ToolOutput { content, .. }`
and `Block::ToolResult { tool_use_id, content, is_error }`. The two APIs
differ: Anthropic's `tool_result` takes a list of text and `image` blocks as
its `content`; Chat Completions `tool` messages take text only, so an image can
reach the model only in a user message.

`oxgraft-seams` changes only with an ADR.

## Decision

- `ToolImage { media_type, data }` (the same media types and base64 as
  `Block::Image`) is added, with `ToolImage::from_bytes` (sniffs PNG, JPEG,
  GIF or WebP magic bytes and encodes) and the `sniff_image`, `base64`,
  `base64_decoded_len` and `base64_prefix` helpers, moved from
  `oxgraft-core::image` so the `read` tool and core share one implementation.
  No dependency is added.
- `ToolOutput` gains `images: Vec<ToolImage>` (empty from every constructor).
- `Block::ToolResult` gains `images: Vec<ToolImage>`, `#[serde(default)]` and
  left out of the JSON when empty: sessions saved before load unchanged, and a
  result without images serialises byte for byte as before. `Block::tool_result`
  builds one without images. `Message::has_tool_images` is a helper;
  `has_images` stays about user-attached images.
- `ToolContext` gains `read_images: bool`, the user's opt-in (config
  `read_images`, off by default). Only then does `read` return images.
- Core decides what reaches the model, never the tool: before a result enters
  the history, `image::admit_tool_images` keeps an image only if the opt-in is
  on, the model `accepts_images`, its bytes sniff to the media type the tool
  named, it is at most 5 MiB, the tool-results message holds fewer than 20
  images, and the request stays within 20 MiB counting every image in the
  history (ADR 0014's caps). Every refused image becomes a line in the
  result's text naming its type, size and why; a kept one gets
  `[image attached: TYPE, N bytes]`. A refusal never fails the run: unlike an
  image the user attached on purpose, the model asked for this one, and the
  note tells it exactly what it is not seeing.
- A request to a model that can't take images names tool-result images in
  text (`context::tool_images_as_text`) instead of failing, so `/model` to a
  text-only model keeps working; the history keeps them (append-only).
  User-attached images still fail closed for such a model (ADR 0014).
- Providers: Anthropic puts the images inside the `tool_result` after a text
  block. OpenAI-compatible keeps the `tool` message as text and sends the
  turn's tool images in one user message right after the tool messages, each
  group labelled with its tool call id, before the turn's other text (a user
  message after tool messages is valid Chat Completions). The mock reports
  them through `{tool_images}`.
- The event protocol is unchanged: `tool_result` events carry the text,
  including the attached/not-attached lines.

## Consequences

- About 40 struct literals and patterns of `Block::ToolResult` in this
  repository name the new field or use `Block::tool_result`; a third-party
  pattern without `..` needs the same change. `ToolOutput` is built through
  its constructors everywhere, so no tool changed but `read`.
- Context pruning drops an elided result's images with its text, and token
  estimates count 1,600 tokens per image, so old screenshots leave the
  request the way old file contents do.
- Session files grow by the base64 size of the images the model read, as for
  attached images.
- Other tools (MCP image content, a screenshot tool) can return images through
  the same field later; they pass the same checks in core.

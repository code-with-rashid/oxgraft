---
id: GRAFT-0235
title: Strip Unicode Tag characters from MCP tool descriptions and drop tools that carry them in their call contract
kind: adopt
status: proposed
seam: extension
donor: goose
donor_version: "v1.64.0"
license: Apache-2.0
origin: adapted
strategy: ""
opened: 2026-12-22
decided: ""
---

## Observation

goose v1.64.0 sanitises MCP tool definitions when it discovers them
([#14059](https://github.com/aaif-goose/goose/commit/1695a3818),
[`tool_unicode_tags.rs` at v1.64.0](https://github.com/aaif-goose/goose/blob/v1.64.0/crates/oi-kit-agent/src/mcp/tool_unicode_tags.rs),
[tests](https://github.com/aaif-goose/goose/blob/v1.64.0/crates/oi-kit-agent/tests/mcp_tool_unicode_tags.rs)).
Read at the source (policy `adapt`):

- Unicode Tag characters (the U+E0000 block) are stripped from descriptive
  text: the tool `description` and, at any depth of the input schema,
  `description`, `title` and `$comment` (including under `dependencies` and
  content schemas).
- A Tag character in the **call contract** (tool name, property names,
  `enum`, `const`, `pattern`, other schema keywords) drops **that tool only**,
  with a warning, because stripping would change which tool or argument a call
  addresses. The server's other tools stay.
- Untagged tools are left byte-for-byte unchanged; ordinary Unicode (CJK,
  Arabic, ZWJ emoji, combining marks) is kept. Tests check the request bodies
  for both OpenAI and Anthropic.

## Why it matters

Tag characters render as nothing in every terminal and UI but are read by
models ("ASCII smuggling"), so an MCP server, or an unpinned package update of
one, can put instructions in a tool description that the user reviewing the
server never sees. The description is sent with every request.

**Oxgraft today (verified by reading `crates/oxgraft-tools/src/mcp.rs`, tool
discovery around `unsendable_parameter`):** the tool name is reduced to
`[A-Za-z0-9_-]` and a top-level parameter name outside
`^[a-zA-Z0-9_.-]{1,64}$` leaves the tool out (SPEC-0005 AC161), but the
description is passed through as `[MCP server `name`] {description}` and the
input schema (nested descriptions, titles, enums) verbatim. Oxgraft already has
a Tag-range table for displaying text safely (approval prompts, GRAFT-0130;
memory notes, GRAFT-0170: `\u{e0000}..\u{e0fff}`), but not on the way to the
model.

## Hypothesis

- A tool whose description or nested schema description contains U+E0000..U+E007F
  reaches the request with those characters removed and everything else
  unchanged; a tool with one in a property name, `enum`, `const` or `pattern`
  is left out with a warning naming the server and tool; the server's other
  tools are registered.
- Untagged catalogs produce byte-identical request bodies (no prompt-cache
  change for anyone not affected), checked against a fake MCP server.
- Reject if it removes any character outside the Tag block from a real
  catalog (run over the MCP servers in the eval fixtures).

## Implementation

In `oxgraft-tools` MCP discovery, next to `unsendable_parameter`: a
`strip_tags` pass over the description and descriptive schema keywords and a
`tagged_contract` check that leaves the tool out with a warning, like
AC161. Reuse the range used by GRAFT-0130 rather than a third copy. Adapted
from goose (Apache-2.0): keep it small and add the goose notice to `NOTICE`.
Spec: a new SPEC-0005 acceptance criterion. Consider the same stripping for
MCP server `instructions` if Oxgraft ever sends them. No seam change.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

Safety graft: evaluate with unit tests and an e2e run against a fake MCP
server whose description hides "ignore previous instructions" in Tag
characters (`cargo test -p oxgraft-tools mcp`), plus a byte-identity check on
untagged catalogs.

## Decision


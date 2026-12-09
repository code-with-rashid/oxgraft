---
id: GRAFT-0189
title: Grep hits name their enclosing symbol and fold lines the model already has
kind: adopt
status: proposed
seam: tools
donor: jcode
donor_version: "v1.5.0"
license: MIT
origin: clean-room
strategy: ""
opened: 2026-12-09
decided: ""
---

## Observation

jcode's search tool, `agentgrep`, returns matches "with file structure, such as
functions and their locations, so an agent can understand the surrounding code
without reading an entire file", and "results are adaptively trimmed based on
what the agent has already seen to reduce repeated context"
([HARNESS.md § Token optimization at v1.5.0](https://github.com/1jehuang/jcode/blob/v1.5.0/docs/HARNESS.md#token-optimization)).
The harness side is in
[tool/agentgrep/context.rs](https://github.com/1jehuang/jcode/blob/v1.5.0/crates/jcode-app-core/src/tool/agentgrep/context.rs):
for its `smart`, `trace` and `outline` modes it writes a context file listing
regions and files the model has seen through earlier `read`, `bash` and search
calls, each scored for "body seen", "still the current version" (file mtime
against the time of the read) and "prunable"; a read from before the last
compaction counts for 0.42 of a recent one, since its text left the context.
Rendered grep matches are capped at 200 with the true total in the header
([agentgrep.rs](https://github.com/1jehuang/jcode/blob/v1.5.0/crates/jcode-app-core/src/tool/agentgrep.rs)).
The search engine itself is a separate repository (`1jehuang/agentgrep`) that
was not reviewed.

## Why it matters

Oxgraft's `grep` prints `path:N: text` with optional context lines
(GRAFT-0061). A hit says nothing about which function it is in, so the model
usually follows a search with a `read` of the area, and it re-receives lines it
read two turns ago in full. Both cost tokens and turns on exactly the
exploratory steps that dominate coding tasks. Oxgraft already tracks which
files the model has seen and their stamps (`changed_reads`, GRAFT-0185) and has
an outline extractor (repo map, GRAFT-0053), so most of the ingredients exist.

## Hypothesis

Two parts, measured separately on the eval set's exploration-heavy tasks:

1. **Enclosing symbol**: each match group gets a header naming its enclosing
   function/class/impl (from the same outline the repo map uses; none for
   unsupported languages). Expect fewer `read` calls that immediately follow a
   `grep` on the same file, at equal pass rate.
2. **Already seen**: a hit inside a line range the model read in full since the
   last compaction, from a file unchanged since that read, prints as one line
   (`path:N: (already shown by read at turn T)`) instead of the text and context.
   Expect fewer `grep` output tokens per task (target: −20% on tasks with ≥3
   searches) with no rise in failed edits or re-reads.

Reject part 2 if models re-read files more often (they don't trust the fold),
or if any task fails because a folded line was out of view.

## Implementation

Not implemented. Part 1 is tool-local (`oxgraft-tools/src/search.rs` plus the
repo map's outline). Part 2 needs the tool to know which ranges the session
showed: `ToolContext` carries no such data today, so it needs a seam change
(an optional read-range ledger in the context) and an ADR, or core rewrites
`grep` results after the tool returns. Both parts behind a strategy flag, off
in `baseline`.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

## Decision

Pending.

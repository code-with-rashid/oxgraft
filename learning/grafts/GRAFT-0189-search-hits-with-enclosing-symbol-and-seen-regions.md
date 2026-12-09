---
id: GRAFT-0189
title: Grep hits name their enclosing symbol and fold lines the model already has
kind: adopt
status: trial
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

Iteration 380. **Part 1 (enclosing symbol) is done** as the opt-in config
`grep_symbols` (trial, default false; no built-in profile turns it on, and
`baseline` behaves as before). It is a config key rather than a profile
strategy because it changes only one tool's output, like `read_images` and
`report_changed_files`; it is opt-in because it changes the tool text every
model sees, and defaults change only with evidence.

- `crates/oxgraft-tools/src/symbols.rs`: `enclosing(ext, lines, hit)` scans
  upward at most 1,000 lines for the nearest line indented less than every
  non-blank, non-comment line between it and the hit that matches a
  definition pattern for Rust, Python, JS/TS, Go, C-family (C/C++, Java,
  Kotlin, C#, Swift, Scala, Dart, Objective-C), Ruby or PHP. A line opening
  with a bracket (`) -> u32 {`, `} else {`, a lone `{`) keeps its depth open,
  so rustfmt-style signatures and Allman braces work. Statement keywords
  (`else if (`, `return foo(`) are never definitions. Labels are at most 80
  characters. A regex heuristic, not a parser: no tree-sitter dependency
  exists in the workspace and none was added. The repo map's patterns
  (GRAFT-0053) were not reused: they skip nested Python defs and JS methods,
  and changing them would change `map` output.
- `crates/oxgraft-tools/src/search.rs`: `Grep { symbols }`; with it on, a line
  `@@ in fn parse_header` goes before a run of hits whose enclosing definition
  differs from the previous hit's in the same file (`@@ (top level)` when a
  later hit has none). Existing lines are byte-identical, so the format stays
  parseable (strip `@@ ` lines to get the plain output); headers count toward
  the 500-line cap. The tool description mentions them only when on.
- `oxgraft_tools::use_grep_symbols` swaps the tool in; the CLI calls it when
  `grep_symbols` is set, and `oxgraft config` shows it.
- SPEC-0002 AC83; tests `symbols::tests::*`,
  `grep_names_the_enclosing_definition_when_on`, e2e
  `grep_symbols_config_names_the_enclosing_definition`.

**Part 2 (folding already-seen lines) is not implemented; it awaits
[ADR 0018](../../docs/adr/0018-tools-see-what-the-model-was-shown.md)**
(proposed): a read-only `SeenLines` ledger in `ToolContext`, kept by core
(which alone knows about compaction, pruning and file stamps), behind its own
opt-in `grep_fold_seen`.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

## Decision

Pending.

## Review fix (iteration 385)

The review of 373–380 found that `@@` headers took slots of `MAX_MATCHES`
and the closing `… N more matches` line subtracted 500 from the total, so a
capped search with headers (or context) showed fewer hits and under-reported
the rest. `grep` now counts shown hits apart from output lines: headers,
context lines and `--` still count toward the 500-line cap, a hit is shown
only with the lines that must precede it, and N is the hits not shown
(SPEC-0002 AC84). Test: `grep_more_matches_counts_hits_not_output_lines`.

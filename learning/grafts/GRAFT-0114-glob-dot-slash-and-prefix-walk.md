---
id: GRAFT-0114
title: Globs anchor `./` at the search root and walk only their literal prefix
kind: avoid
status: trial
seam: tools
donor: claude-code
donor_version: "v2.1.336"
license: proprietary
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

Claude Code 2.1.334 and 2.1.336 fixed glob patterns starting with `./` matching
nothing and made globs with a literal directory prefix walk only that directory
([changelog](https://github.com/anthropics/claude-code/blob/v2.1.339/CHANGELOG.md)).
Oxgraft's `glob` tool (and `grep`'s `glob` filter) had both problems:
`./src/*.rs` matched nothing (paths are compared as `src/a.rs`), and
`src/**/*.rs` walked the whole workspace and filtered afterwards.

## Why it matters

Models write `./` paths often; a silent "no files match" sends them on a
wrong track. Walking the whole tree for a pattern rooted in one directory is
slow in large monorepos.

## Hypothesis

No more empty results for `./` patterns; glob time on large repos scales with
the prefix directory, not the repo.

## Implementation

`search.rs` `glob_pattern` / `walk_root`: leading `./` is stripped and anchors
the pattern at the search root (`./*.rs` is top level only; a bare `*.rs` still
matches at any depth). The literal leading directories of the pattern are the
walk root when they form a plain directory inside the workspace (checked with
`resolve`, and only when no symlink is on the way, so confinement and
relative paths are unchanged); otherwise the walk starts at `path` as before.
Patterns with a `..` component are refused ("can't contain `..`; pass `path`
…"), so a glob can never reach outside the workspace. `grep` uses the same
parser for its `glob` filter and only matches file names for bare patterns.

## Evaluation

Unit test `glob_anchors_dot_slash_and_walks_only_the_prefix` (oxgraft-tools).

## Decision

Pending maintainer review.

---
id: GRAFT-0006
title: Discover AGENTS.md, CLAUDE.md and GEMINI.md with @imports
kind: adopt
status: trial
seam: context
donor: codex
donor_version: ""
license: Apache-2.0
origin: clean-room
strategy: ""
opened: 2026-11-25
decided: ""
---

## Observation

Codex reads AGENTS.md; Claude Code reads CLAUDE.md and supports `@path` imports; Gemini CLI reads GEMINI.md with the same import style.

## Why it matters

Repositories already carry instructions for these tools. Reading all of them (once each) makes Oxgraft useful in existing repos with no new config.

## Hypothesis

Agents follow repo conventions (package manager, test command) without being told in the task.

## Implementation

`oxgraft-core::prompt::project_instructions` reads AGENTS.md, CLAUDE.md, GEMINI.md and .github/copilot-instructions.md, expands one level of `@file` imports, de-duplicates, and caps at 40 000 chars.

## Evaluation

Unit and end-to-end tests cover the behaviour (oxgraft-core `discovers_instructions_and_resolves_imports_once`). A comparative
evaluation against the `baseline` profile on agentic-arena tasks is pending (ROADMAP M4).

## Decision

Pending maintainer review.

## Review fix (iteration 584): regular files only, capped

A FIFO `AGENTS.md` (which tar and zip archives can carry) blocked session
start forever in `read_to_string`, and a huge sparse file was read whole.
Instruction files and imports are now read with `prompt::read_regular_prefix`
(type checked before opening, opened non-blocking, checked again; at most
1 MiB with a `… [file cut at 1 MiB]` notice; nested files 64 KiB), and the
CLI warns about skipped special files. `.mcp.json` and `config.toml` go
through `oxgraft_tools::util::read_regular` with a 1 MiB cap. SPEC-0004
AC55; tests `instruction_files_are_regular_and_capped`,
`fifo_instruction_and_config_files_never_block_session_start`.

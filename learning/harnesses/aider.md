---
id: aider
repo: Aider-AI/aider
license: Apache-2.0
policy: adapt
last_reviewed: "v0.86.2"
status: reviewed
---

# Aider

[Aider-AI/aider](https://github.com/Aider-AI/aider) · Apache-2.0 · policy `adapt`

Reviewed at `v0.86.2` (first review `v0.86.0`) from upstream docs, [HISTORY.md](https://github.com/Aider-AI/aider/blob/v0.86.2/HISTORY.md), commits (and source where marked **Verified**, policy permitting).
Claims without "Verified" are what the docs say.

## By seam

| Seam | What it does | Strength or limitation? | Source |
|---|---|---|---|
| edit_format | whole, diff (SEARCH/REPLACE), diff-fenced, udiff, editor-diff/editor-whole; chosen per model. Failed blocks return "Did you mean" lines and note when REPLACE is already present. **Verified:** the edit-distance fuzzy fallback is unreachable (after a bare `return`). | Strength: per-model format, good error feedback. Limitation: dead fallback | [edit-formats.md](https://github.com/Aider-AI/aider/blob/v0.86.0/aider/website/docs/more/edit-formats.md), [editblock_coder.py](https://github.com/Aider-AI/aider/blob/v0.86.0/aider/coders/editblock_coder.py#L80-L188) |
| context | tree-sitter repo map ranked on a dependency graph within `--map-tokens` (default 1k); `/add`, `/read-only`; history summarisation | Strength | [repomap.md](https://github.com/Aider-AI/aider/blob/v0.86.0/aider/website/docs/repomap.md) |
| context (v0.86.2) | Repo map tags added for Fortran, Haskell, Julia, Zig; compatible with newer tree-sitter Python APIs | Strength (coverage) | [HISTORY.md](https://github.com/Aider-AI/aider/blob/v0.86.2/HISTORY.md) |
| approval | Interactive prompts; **Verified:** shell commands need explicit yes and `--yes-always` answers no to them; no rule language | Mixed | [io.py](https://github.com/Aider-AI/aider/blob/v0.86.0/aider/io.py#L865-L866) |
| sandbox | None; `/run` and suggested commands run on the host | Limitation | [commands.md](https://github.com/Aider-AI/aider/blob/v0.86.0/aider/website/docs/usage/commands.md) |
| provider | Many LLMs; main/weak/editor models; per-model settings | Strength | [llms.md](https://github.com/Aider-AI/aider/blob/v0.86.0/aider/website/docs/llms.md) |
| provider (v0.86.2) | Model metadata only: GPT-5.1/5.2/5-pro/codex, Claude 4.5/4.6, Gemini 3 / 2.5 Flash(-Lite), DeepSeek Reasoner; `use_temperature: false` and `reasoning_effort` for GPT-5 family. Error table gains `BadGatewayError` (retry) and `ImageFetchError` (no retry); the startup check that every litellm `*Error` is classified now skips non-exception classes (a 0.86.2-dev regression raised `TypeError` at runtime). 402 "insufficient credits" mapped to a non-retryable error with a hint. **Verified** | Strength: every provider error is classified retry/no-retry with a user hint | [exceptions.py](https://github.com/Aider-AI/aider/blob/v0.86.2/aider/exceptions.py), [08165c5](https://github.com/Aider-AI/aider/commit/08165c57a21636d0f995abf55de33fd9bbbcee94) |
| tools | No model-callable tool loop; user-driven /run, /test, /lint, /web; auto-lint after edits with **Verified** `max_reflections = 3` | Strength: lint→fix loop. Limitation: not agentic | [lint-test.md](https://github.com/Aider-AI/aider/blob/v0.86.0/aider/website/docs/usage/lint-test.md) |
| session | Every edit is a git commit; `/undo`; pre-commit hooks skipped by default; history restore off by default | Strength: git as undo. Limitation: skipped hooks | [git.md](https://github.com/Aider-AI/aider/blob/v0.86.0/aider/website/docs/git.md) |
| extension | No MCP/plugins/hooks; `--read` conventions; `--watch-files` AI comments | Limitation | [options.md](https://github.com/Aider-AI/aider/blob/v0.86.0/aider/website/docs/config/options.md) |
| delegation | Architect (plan) + editor (apply) models | Strength | [modes.md](https://github.com/Aider-AI/aider/blob/v0.86.0/aider/website/docs/usage/modes.md) |

## Strengths worth grafting

- Ranked repo map under a token budget.
- Lint after every edit with capped fix rounds (3).
- Architect/editor model split.
- Failed-edit feedback that names the nearest real lines and detects already-applied edits.
- Auto-approve never auto-runs shell commands.
- Weak model for cheap work (commit messages).
- (v0.86.2) A closed table classifying every provider exception as retryable or not, with a user-facing hint, checked at startup against the client library so a new error class can't go unclassified ([exceptions.py](https://github.com/Aider-AI/aider/blob/v0.86.2/aider/exceptions.py)). **Verified**

## Limitations to avoid

- Unreachable fallback code in the edit pipeline.
- Harness commits that skip pre-commit hooks.
- Shell commands straight to the host with no sandbox or policy layer.
- Unsupported scripting API; resumed sessions that don't restore the conversation by default.
- (v0.86.2) Name-based reflection over a dependency (`dir(litellm)` entries ending in `Error`) broke at runtime when the dependency added a non-exception class with that suffix ([08165c5](https://github.com/Aider-AI/aider/commit/08165c57a21636d0f995abf55de33fd9bbbcee94)). **Verified**
- (v0.86.2) Two patch releases in ~a year with only model metadata, dependency bumps and Docker base-image changes: no harness-level change to edit formats, approvals or tools; low development velocity.
- (main, 0.86.3.dev) `safe_abs_path()` failed on a symlink loop until [b2bec25](https://github.com/Aider-AI/aider/commit/b2bec25c2c785989d6456cb03321a61f539bcc86); path resolution must treat a loop as an error, not crash. Oxgraft resolves with `std::fs::canonicalize`, which returns `ELOOP` as an error (not checked end to end)

## Change log of our reviews

| Date | Upstream range | Reviewer | Summary |
|---|---|---|---|
| 2026-11-25 | first review at v0.86.0 | research agent for the Oxgraft build session | repo map, lint-fix loop, per-model edit formats; dead fuzzy fallback, no sandbox |
| 2026-12-08 | v0.86.0 → v0.86.2 | autopilot review agent | model metadata (GPT-5.x, Claude 4.5/4.6, Gemini 3), error classification fixes, repo-map languages; no harness-level changes, no new grafts |
| 2026-12-10 | v0.86.2 → main@5dc9490 (no new tag; 54 commits Feb–May 2026, version 0.86.3.dev) | watch round agent (iterations 907–911) | Model metadata (GPT-5.3–5.5, Opus 4.7, Sonnet 4.6, temperature off for Claude 4), "overeager" prompt flag, `/ok` alias, bash repo-map tags, `PermissionDeniedError` classified, symlink-loop fix, read-only/out-of-repo files with git off, no staging with `--no-auto-commits`. No harness-level change worth a graft; last commit 2026-05-22, so activity has slowed further. `last_reviewed` stays `v0.86.2` |

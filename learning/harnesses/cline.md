---
id: cline
repo: cline/cline
license: Apache-2.0
policy: adapt
last_reviewed: "v4.1.30"
status: reviewed
---

# Cline

[cline/cline](https://github.com/cline/cline) · Apache-2.0 · policy `adapt`

Reviewed at `v4.1.30` (first review at `v4.1.27`) from upstream docs, changelogs and source where marked **Verified**, policy permitting.
Claims without "Verified" are what the docs say.

Base: https://github.com/cline/cline/blob/v4.1.28 (rows not re-checked in the v4.1.28 pass keep their v4.1.27 links) — now a monorepo: SDK in `sdk/packages/{llms,agents,core}`, apps in `apps/`.

## By seam

| Seam | What it does | Strength or limitation? | Source |
|---|---|---|---|
| edit_format | `editor` exact str_replace (fails on 0 or >1 matches, guards `$`), `insert_line`; model routing enables `apply_patch` for openai-native/codex/GPT. **Verified** | Strength | [editor.ts](https://github.com/cline/cline/blob/v4.1.27/sdk/packages/core/src/extensions/tools/executors/editor.ts), [model-tool-routing.ts](https://github.com/cline/cline/blob/v4.1.27/sdk/packages/core/src/extensions/tools/model-tool-routing.ts) |
| context | Summarises history near the window limit; basic and agentic compaction | Strength | [auto-compact.mdx](https://github.com/cline/cline/blob/v4.1.27/docs/features/auto-compact.mdx) |
| approval | Auto-approve toggles per category; the model sets `requires_approval` on commands itself; plan mode blocks file-editing commands by blacklist (source admits `python -c` gaps). **Verified** | Limitation: model judges its own risk | [auto-approve.mdx](https://github.com/cline/cline/blob/v4.1.27/docs/features/auto-approve.mdx), [command-guard.ts](https://github.com/cline/cline/blob/v4.1.27/sdk/packages/core/src/extensions/tools/command-guard.ts) |
| sandbox | Not documented; editor confines paths to cwd. **Verified** | Limitation | [editor.ts](https://github.com/cline/cline/blob/v4.1.27/sdk/packages/core/src/extensions/tools/executors/editor.ts) |
| provider | `@cline/llms` model catalog and handler factory. v4.1.28 regenerated the bundled catalog: OpenAI ids the upstream catalog marks deprecated (`gpt-4o`, `gpt-4.1`, `gpt-5`, `o3`, ...) are dropped from pickers, default model changed for 28 providers, two providers added. Langfuse tracing removed from the provider path. **Verified** (diff of `catalog.generated.ts`, `ai-sdk.ts`) | Strength (catalog is generated, not hand-kept) | [packages README](https://github.com/cline/cline/blob/v4.1.27/sdk/packages/README.md), [sdk CHANGELOG 0.2.2](https://github.com/cline/cline/blob/v4.1.28/sdk/CHANGELOG.md), [ai-sdk.ts](https://github.com/cline/cline/blob/v4.1.28/sdk/packages/llms/src/providers/ai-sdk.ts) |
| tools | read_files, search_codebase, run_commands, fetch_web_content, apply_patch, editor, skills, ask_question, submit_and_exit | Strength | [model-tool-routing.ts](https://github.com/cline/cline/blob/v4.1.27/sdk/packages/core/src/extensions/tools/model-tool-routing.ts) |
| session | Checkpoint after every tool use as private refs `refs/cline/checkpoints/<session>/` via commit-tree and a private GIT_INDEX_FILE (captures untracked files); consecutive-mistake breaker. **Verified** | Strength | [checkpoint-hooks.ts](https://github.com/cline/cline/blob/v4.1.27/sdk/packages/core/src/hooks/checkpoint-hooks.ts), [mistake-tracker.ts](https://github.com/cline/cline/blob/v4.1.27/sdk/packages/core/src/runtime/safety/mistake-tracker.ts) |
| extension | Subprocess hook files, plugins, MCP, skills, `.clineignore` | Strength | [hook-file-hooks.ts](https://github.com/cline/cline/blob/v4.1.27/sdk/packages/core/src/hooks/hook-file-hooks.ts) |
| headless (note) | CLI 3.0.75 (shipped in v4.1.27, missed by the first review): a one-shot run (prompt argument or piped stdin) starts in **yolo** mode, i.e. every tool auto-approved, unless auto-approve is off, a mode flag is given or plan mode is saved | Limitation: unattended means unconfined by default | [apps/cli/CHANGELOG.md](https://github.com/cline/cline/blob/v4.1.28/apps/cli/CHANGELOG.md) |
| telemetry (note) | v4.1.28: `DO_NOT_TRACK` or `CLINE_TELEMETRY_DISABLED` in the environment now opts out, as well as the saved setting. **Verified** | Strength (not relevant to Oxgraft, which has no telemetry) | [global-settings.ts](https://github.com/cline/cline/blob/v4.1.28/sdk/packages/core/src/services/global-settings.ts) |
| project (note) | **v4.1.29-30: Cline is joining Replit.** Cline accounts, credits and ClinePass wind down (sign-ups closed 2026-12-16, credits work until 2027-01-15); the extensions, CLI and desktop stay open source and work with any provider. The Cline provider is staged out ([docs #16119](https://github.com/cline/cline/commit/1e51b34ce), [#16118](https://github.com/cline/cline/commit/fb4d48908)) | Watch: maintenance cadence after the move is unknown | [CHANGELOG 4.1.29-30](https://github.com/cline/cline/blob/v4.1.30/CHANGELOG.md) |
| delegation | `spawn_agent` parallel subagents; approving the spawn approves everything inside | Limitation | [subagents.mdx](https://github.com/cline/cline/blob/v4.1.27/docs/features/subagents.mdx) |

## Strengths worth grafting

- Edit tool routed by model/provider.
- Per-turn git-ref checkpoints with a private index (untracked files, user index untouched).
- Consecutive-mistake breaker separate from loop detection.
- Tool errors that say what to do instead.
- (v4.1.29) **Workspace trust**: Cline now asks before starting in an untrusted folder (rules, skills, hooks and plugins load automatically), per folder in a multi-root window; trusting a parent no longer trusts its children, only the exact folders allowed ([#15857](https://github.com/cline/cline/commit/c45776bbe)). Oxgraft has workspace trust bound to a content fingerprint (GRAFT-0019/0118).
- (v4.1.29) Compaction summaries serialise structured tool results (unknown blocks as JSON, truncated) instead of dropping them as empty ([#15551](https://github.com/cline/cline/commit/6e5075d51)). Oxgraft tool results are text, so not affected.
- (v4.1.29) Anthropic and Bedrock prompt caching now advances through tool loops: the SDK had kept one breakpoint on the last *user* message ([#15340](https://github.com/cline/cline/commit/c4488b457), [#16006](https://github.com/cline/cline/commit/75adcab4a)). Oxgraft checked: `anthropic.rs` puts the breakpoint on the last message whatever its role, and Bedrock likewise.
- (v4.1.29) Skills: the model sees each skill's description and resolves files relative to the skill folder ([#16014](https://github.com/cline/cline/commit/1abc0b82a)). Oxgraft already lists skill descriptions (GRAFT-0017).
- (v4.1.29) A **Local Models** tab (Ollama / LM Studio: hardware fit, download, load, context slider). UI only.

## Limitations to avoid

- "Safe" command classification taken from the model's own flag.
- Subagent tool calls bypass approval settings.
- Plan-mode guard misses `python -c` / `bash -c` writes.
- Docs (shadow repo) disagree with source (refs in the user's `.git`).
- A headless one-shot run auto-approves every tool by default (CLI 3.0.75, [apps/cli/CHANGELOG.md](https://github.com/cline/cline/blob/v4.1.28/apps/cli/CHANGELOG.md)). Oxgraft's `run` keeps asking (and declines without a TTY) unless `--yes` or a mode is given; keep it that way.
- Until v4.1.29, a structured tool result was summarised as empty, so compaction lost command and file output ([#15551](https://github.com/cline/cline/commit/6e5075d51)): a summariser must render every result type it can receive.
- Until v4.1.29 a run's tool-result turns after the last user message were re-sent uncached on Anthropic ([#15340](https://github.com/cline/cline/commit/c4488b457)): testable as "the cache breakpoint sits on the newest message, also when it is a tool result".

## Change log of our reviews

| Date | Upstream range | Reviewer | Summary |
|---|---|---|---|
| 2026-11-25 | first review at v4.1.27 | research agent for the Oxgraft build session | git-ref checkpoints, model-routed edit tool, mistake breaker; model self-classifies risk |
| 2026-12-08 | v4.1.27 → v4.1.28 (10 commits; sdk 0.2.2, cli 3.0.76) | autopilot review agent | Maintenance release: model catalog regenerated (deprecated OpenAI ids dropped), Langfuse tracing and git telemetry removed, `DO_NOT_TRACK` honoured, third-party notices fixed. No change to edit, context, approval, sandbox, session or delegation code. Noted the v4.1.27 headless yolo-by-default change as a limitation. No new graft proposals. |
| 2026-12-22 | v4.1.28 → v4.1.30 (23 commits, CHANGELOG, four commit bodies) | watch round agent (2026-12-22) | Cline joins Replit: accounts, credits and the Cline provider wind down (credits end 2027-01-15), the code stays open source. Folder trust before start (exact folders only), structured tool results kept in summaries, prompt cache advanced through tool loops (Oxgraft already), skill descriptions shown, Local Models tab. Nothing proposed |

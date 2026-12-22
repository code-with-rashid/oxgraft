---
id: command-code
repo: CommandCodeAI/command-code
license: UNLICENSED
policy: reference
last_reviewed: "npm@1.96.1"
status: partial
---

# Command Code

[CommandCodeAI/command-code](https://github.com/CommandCodeAI/command-code) · closed source (npm `UNLICENSED`) · policy `reference`

A TypeScript terminal coding agent (`npm i -g command-code`, binary `cmd`) that markets itself as "the best coding agent
for open models" and "the coding agent that learns your coding taste". Its own model catalog (DeepSeek, Qwen, Kimi,
MiMo, GLM, plus Anthropic, OpenAI and Google models) runs through a Command Code gateway; BYOK providers and a
local-only mode work without an account since 1.94.0. The GitHub repo holds only a readme and a mods registry; the
product ships on npm (524 versions, 0.0.4-alpha.0 to 1.96.1; no git tags, so `status = "manual"` in `watch.toml`).

First review at npm `1.96.1` (2026-12-09) from the public readme, the product docs and `CHANGELOG.md`. The docs on
commandcode.ai were not reachable from the review sandbox; the same pages ship as markdown inside the npm package
("Generated from the Command Code docs") and were read there. **No source was read** (`dist/*.mjs` untouched).
Everything below is the vendor's **claim**; nothing was run. Partial: taste internals, mods API, cloud sessions,
ACP and `/design` were not reviewed.

Docs base (version-pinned): https://unpkg.com/command-code@1.96.1/dist/bundled/command-code-knowledge/reference/
(below: `ref/<page>.md`). Changelog: https://unpkg.com/command-code@1.96.1/CHANGELOG.md

## By seam

| Seam | What it does | Strength or limitation? | Source |
|---|---|---|---|
| edit_format | `edit_file` (string replace) and `write_file`; `read_file` takes globs and many paths in one call. Every write/edit is backed up first for rewind. | Neutral | [ref/tools.md](https://unpkg.com/command-code@1.96.1/dist/bundled/command-code-knowledge/reference/tools.md) |
| context | `AGENTS.md` memory with `@file` imports; auto-compaction with per-model threshold (`/autocompact 400k`, 1.93.6) and a fast mode; compaction **appends** a summary entry pointing at the first kept entry, the on-disk log is never rewritten; a running `/goal`'s objective survives compaction (1.92.0). Tool results capped at 25,000 tokens and **replaced** by a "retry with a narrower query" notice instead of being cut. | Strength (append-only log); limitation (oversized output discarded, not saved) | [ref/sessions.md](https://unpkg.com/command-code@1.96.1/dist/bundled/command-code-knowledge/reference/sessions.md#compaction-and-the-session-log), [ref/tools.md](https://unpkg.com/command-code@1.96.1/dist/bundled/command-code-knowledge/reference/tools.md#what-every-tool-call-gets-for-free) |
| approval | Five modes (`default`, `accept-edits`, `plan`, `yolo`, `dont-ask`) and one documented **12-rung ladder**: deny rules → ask rules (both survive yolo) → outside-workspace gate → plan gate → malformed write denied → read-only fast path (compound commands only if every part is read-only and nothing redirects; reads of secret files fall out and prompt) → `rm -rf / ~ $HOME` breaker (asks even in yolo) → yolo → sensitive-write ask (secrets, `.bashrc`/`.gitconfig`, `.git/**`, `.ssh/**`, own settings) → allow rules → accept-edits fast path → ask. `permissions.disableBypass` makes yolo unenterable. Policy denials return guidance and the turn continues; only a human "no" ends it. **Deny-and-steer** at the prompt (1.93.5); denying one call no longer discards the approved calls in the same batch. A **fail-closed second check** keeps a tool hidden in one mode from running in it. | Strength (documented order, tests "pin each row") | [ref/permissions.md](https://unpkg.com/command-code@1.96.1/dist/bundled/command-code-knowledge/reference/permissions.md#how-a-decision-is-made), [CHANGELOG 1.93.5](https://unpkg.com/command-code@1.96.1/CHANGELOG.md) |
| sandbox | **None documented** for shell commands ("experimental sandbox support" in 0.17.16 is not in the current docs). Workspace boundary enforced for file tools only; **absolute paths inside a shell command are not gated**. `yolo` silently admits an outside directory as a new workspace root on first write. Codemode scripts do run in an isolated JS sandbox (no fs/network/timers, 128 MB). | Limitation | [ref/permissions.md](https://unpkg.com/command-code@1.96.1/dist/bundled/command-code-knowledge/reference/permissions.md), [ref/tools.md](https://unpkg.com/command-code@1.96.1/dist/bundled/command-code-knowledge/reference/tools.md#limits) |
| provider | Gateway catalog of open and frontier models; BYOK providers (custom OpenAI-compatible, ChatGPT/Codex sign-in, GitHub Copilot) with a provider/model config schema; local-only mode; `/effort` per model; zero-data-retention with custom providers (1.93.3). Headless `typesafe/jev` "decision model" returns probabilities for typed questions. | Neutral | [ref/byok.md](https://unpkg.com/command-code@1.96.1/dist/bundled/command-code-knowledge/reference/byok.md), [ref/models.md](https://unpkg.com/command-code@1.96.1/dist/bundled/command-code-knowledge/reference/models.md) |
| tools | 40+ tools. **Every call is repaired before it runs**: JSON-stringified arrays/objects parsed, scalars wrapped, string numbers/booleans coerced, markdown-wrapped paths stripped, null placeholders dropped, "dozens" of **parameter aliases renamed** (`path`→`file_path`, `query`→`pattern`, `oldValue`→`old_string`, `cmd`→`command`); still-missing required fields get one consolidated correction; repairs that fired are **prepended as `<repair_note>`** so the model learns the canonical shape. Changelog: "36K+ repair variations fixed across 29 models" (0.28.0), alias repairs for read/edit/glob (0.30.0). **Codemode**: a JS script calls MCP and (optionally) read-only tools through a bridge, each nested call through the full permission pipeline; scripts can never write, run commands or ask. | Strength (argument repair, aimed at open models) | [ref/tools.md](https://unpkg.com/command-code@1.96.1/dist/bundled/command-code-knowledge/reference/tools.md#what-every-tool-call-gets-for-free), [CHANGELOG 0.28.0, 0.30.0, 0.24.0](https://unpkg.com/command-code@1.96.1/CHANGELOG.md) |
| session | Per-turn commit to the transcript (a turn commits or is lost; the opening user message survives a failed turn; torn lines skipped on load). `/fork`, `/clone`, `/tree`. **Checkpoint per prompt** with rewind of conversation, code or both: created files deleted, deleted files restored, backups replayed newest-first, **every backup checked restorable before anything is written** (all or nothing), 10 MB/file cap (oversized files left untouched), checkpointing pauses session-wide on low disk with a notice. **Per-session scratchpad** under the OS temp dir: no prompts for reads/writes there, path in the system prompt and `$COMMANDCODE_SCRATCHPAD`, shared with sub-agents, a metadata-only manifest re-injected after compaction, copied on fork, swept after 30 days, fail-open. `/goal` auto-continues until verified, out of budget, stalled 3 rounds or 5 continuations (1.91.1). Headless exit codes distinguish auth, permission, rate limit, network, 5xx, max turns, no response, credits. | Strength (rewind verification, scratchpad, exit codes) | [ref/sessions.md](https://unpkg.com/command-code@1.96.1/dist/bundled/command-code-knowledge/reference/sessions.md), [ref/headless.md](https://unpkg.com/command-code@1.96.1/dist/bundled/command-code-knowledge/reference/headless.md#exit-codes) |
| extension | `AGENTS.md`, skills (`.commandcode/skills`, `.agents/skills`), custom slash commands, custom agents, MCP, four hook events (`PreToolUse`, `PostToolUse`, `Stop`, `SessionStart`), **mods** (an extension API for tools, status line, events), Agent Plugins (1.95.0). A project folder no longer steers the CLI before it is trusted (1.94.0). **Taste**: accept/reject/edit signals learned by a hosted `taste-1` model into `.commandcode/taste/**/taste.md` (project), `~/.commandcode/taste/` (global) or a remote package (`npx taste push/pull`); `/learn-taste` learns from other agents' sessions; writes to the taste dir are redirected to a `taste` tool unless learning is on. | Neutral (taste is a hosted model; mechanics undocumented) | [ref/product-help.md](https://unpkg.com/command-code@1.96.1/dist/bundled/command-code-knowledge/reference/product-help.md#taste-system), [ref/hooks.md](https://unpkg.com/command-code@1.96.1/dist/bundled/command-code-knowledge/reference/hooks.md), [ref/permissions.md](https://unpkg.com/command-code@1.96.1/dist/bundled/command-code-knowledge/reference/permissions.md) |
| delegation | `agent` tool with custom agents; sub-agents can move to the background (ctrl+b) and wake the main agent when done; a sub-agent at its turn limit (default 200) reports status; sessions on one machine can find and message each other (1.94.0). | Neutral | [CHANGELOG 1.92.0–1.94.0](https://unpkg.com/command-code@1.96.1/CHANGELOG.md), [ref/custom-agents.md](https://unpkg.com/command-code@1.96.1/dist/bundled/command-code-knowledge/reference/custom-agents.md) |

## Strengths worth grafting

- **Schema-driven repair of tool arguments, with a note to the model**: stringified JSON, wrong scalar types, wrapped
  paths and common parameter aliases fixed before validation, and a `<repair_note>` naming each repair
  ([ref/tools.md](https://unpkg.com/command-code@1.96.1/dist/bundled/command-code-knowledge/reference/tools.md#what-every-tool-call-gets-for-free)).
  Oxgraft only repairs rejected `null`s and otherwise re-asks (GRAFT-0044). Proposed as GRAFT-0204.
- **A per-session scratchpad** the model can use without prompts, shared with sub-agents and listed again after
  compaction ([ref/sessions.md](https://unpkg.com/command-code@1.96.1/dist/bundled/command-code-knowledge/reference/sessions.md#session-scratchpad)).
  Oxgraft has no blessed place for throwaway files, so they land in the workspace or need an approval. Proposed as
  GRAFT-0205.
- **Rewind verified before it writes** (all or nothing, created files deleted, oversized files left alone, pause on
  low disk). Worth checking Oxgraft's undo/checkpoints (GRAFT-0005, 0046) against these four statements.
- **Typed headless exit codes** (auth, permission denied, rate limited, network, 5xx, max turns, no response); useful
  for Oxgraft's `run` in CI.
- Already in Oxgraft: deny-and-steer (GRAFT-0078), deny-wins ordered rules (0002, 0036), read-only compound commands
  (0047), workspace trust (0019), tool search/deferral (0167), append-only compaction (0023).

## Limitations to avoid

- **Shell commands are not confined**: the workspace boundary covers file tools only; "a command arg isn't a reliable
  file boundary", and there is no documented OS sandbox
  ([ref/permissions.md](https://unpkg.com/command-code@1.96.1/dist/bundled/command-code-knowledge/reference/permissions.md)).
- **`yolo` widens the workspace silently** on the first outside write instead of failing closed.
- **Oversized tool output is dropped**, not saved: the model gets a retry notice and the text is gone (Oxgraft saves
  it in full, GRAFT-0152).
- **Taste learning is a hosted, undocumented model**; push/pull and backend features stop under BYOK; learned rules
  are written into files that steer later sessions, with no documented review step (contrast GRAFT-0170).
- **Release noise**: 524 npm versions, launch-day intros and themes in the same changelog as permission fixes;
  closed source, so nothing above is verifiable from code.

## Change log of our reviews

| Date | Upstream range | Reviewer | Summary |
|---|---|---|---|
| 2026-12-09 | first review at npm 1.96.1 | discovery triage agent | Closed-source TS CLI for open models. Docs read from the npm package's bundled markdown and CHANGELOG (no source). Schema-driven tool-argument repair with alias renaming and `<repair_note>`; documented 12-rung permission ladder; per-session scratchpad; rewind verified before writing; typed headless exit codes; hosted "taste" learning. No shell sandbox. Proposed GRAFT-0204, GRAFT-0205 |

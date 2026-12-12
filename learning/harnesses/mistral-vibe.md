---
id: mistral-vibe
repo: mistralai/mistral-vibe
license: Apache-2.0
policy: adapt
last_reviewed: "v3.2.2"
status: partial
---

# Mistral Vibe

[mistralai/mistral-vibe](https://github.com/mistralai/mistral-vibe) · Apache-2.0 · policy `adapt`

Mistral AI's terminal coding agent (`vibe`, PyPI `mistral-vibe`, Python 3.12+), with an ACP server for editors
(`vibe-acp`), an app server shared by the CLI, Vibe Desktop and IDE clients, and a newer Rust CLI and "Unified
Harness" core in the same repo. Works with Mistral models by default and any configured provider. Very active: 107
tags, v1.0.0 on 2025-12-09 to v3.2.2 on 2026-12-08, several releases a week. Upstream does not accept pull requests.

First review at `v3.2.2` (2026-12-10) from the README, `docs/` (programmatic mode, ADRs 0004 and 0006) and the
CHANGELOG from 3.0.0 on (older entries by search); a few approval modules were listed but not read. Partial: the Rust harness core, plugins,
connectors, teleport and Desktop were not reviewed. Statements are the project's **claims**; nothing was run.

Sources (version-pinned): [CHANGELOG](https://github.com/mistralai/mistral-vibe/blob/v3.2.2/CHANGELOG.md) (below:
CL, with the release), [docs/programmatic-mode.md](https://github.com/mistralai/mistral-vibe/blob/v3.2.2/docs/programmatic-mode.md),
[ADR 0006 local sessions](https://github.com/mistralai/mistral-vibe/blob/v3.2.2/docs/adr/0006-local-sessions.md),
[ADR 0004 typed permissioned tools](https://github.com/mistralai/mistral-vibe/blob/v3.2.2/docs/adr/0004-typed-permissioned-tools.md).

## By seam

| Seam | What it does | Strength or limitation? | Source |
|---|---|---|---|
| edit_format | `edit` tool (search/replace, renamed from `search_replace`), `write_file`; original line endings and newline style preserved. | Neutral | CL 2.10.0, 2.14.1 |
| context | `AGENTS.md` files between a read file and the workspace root added once per session; auto-compaction at a per-model `auto_compact_threshold` (clamped to the window with a warning); `/context` breaks the window down by system prompt, tools, skills, conversation and compaction buffer; the model may compact when the user asks; `/compact` typed mid-turn is queued; "summarize from/up to here" in the rewind panel. Compaction keeps the full public transcript and appends a checkpoint while replacing model context (ADR 0006). | Strength (append-only transcript, `/context` breakdown) | CL 3.1.0, 3.1.1, 3.1.3, 3.2.2; ADR 0006 |
| approval | Four policies: `ask`, `accept-edits` (default for `-p`), `smart-approve`, `auto-approve`. **Smart approve**: a small "utility" model classifies each call **against the user's request in force** (not against tool output, another session's message or a compaction summary; a loop is judged against the request when it was scheduled); a brief from a parent session counts as delegated and never lets a high-risk call run unasked. **Deterministic floors the classifier cannot override**: protected-path writes, shell writes outside the workspace, credential reads (whole `.env`, `~/.git-credentials`, `~/.netrc`, shell startup files, git remote URLs with credentials; filtered reads such as `grep -n PORT .env` run), redirects it cannot place, **risky `git push`** (force, deleting or pruning remote branches, pushing every branch, pushes to `main`, `master`, `release/*`, also when hidden in `bash -c`, `env`, `xargs` or a git alias), and **hook-skipping git** (`--no-verify` on commit/push/merge/pull/am/rebase, `-n` on commit/am), each approval covering only that exact call. "Allow for session" widens to a named class only for reads (a folder, a read-only command prefix, read-only `gh` calls); commands that run code or write are remembered exactly. **Unanswered prompts time out** (default 5 min) and after 3 in a row further prompts are denied at once until the user returns. In `-p` without `--auto-approve`, an ask is a denial the model is told about; chained commands need every part allowlisted. | Strength (rails over a classifier; exact-call scope) | CL 3.2.1, 3.2.2, 3.2.0, 3.0.0; programmatic-mode.md |
| sandbox | **No OS sandbox for local sessions** found in the docs or changelog. `vibe -p --agent-socket` (experimental, not Windows) can run file and shell tools inside a sandbox served by an external agent server; model calls, MCP and hooks stay on the host; rewind restores no files there; three helper crashes in a row end the run. Worktree creation does not run the repository's own git filters/LFS/submodule programs before the folder is trusted. | Limitation (local shell unconfined); strength (trust before repo-config programs) | programmatic-mode.md "Sandboxed sessions"; CL 3.0.3 |
| provider | Mistral sign-in via OIDC (device flow for SSH/containers) instead of a long-lived key; other providers by config; `[utility_models]` names a cheap model for titles and the approve classifier, falling back to the session model (costlier) when none is served. | Neutral | CL 2.26.0, 3.2.2 |
| tools | bash (and PowerShell/managed shell on Windows), read_file, grep, edit, write_file, web_fetch, todo, task, skill, ask_user_question (choices can be flagged `recommended`, per-question context); typed results and failures; shell policy analyses nested execution and MSYS paths; MCP call failures say whether retrying can help. | Neutral | ADR 0004; CL 3.2.2 |
| session | Local session journal; rewind forks or truncates in place, explicitly chosen, file restoration separate; queued prompts not part of restore. **Headless**: `--max-turns`, `--max-price`, `--max-tokens` (root plus subagents, discarded attempts counted), `--time-limit` (resumable), `--output-dir` writes `export.json` (version, redacted config, usage, cost, steps, stop reason, outcome, warnings) plus the journal; exit codes 0 finished, 1 usage/config, 2 infrastructure, 3 stopped (turn/token/price limit, deadline, terminated, length, refusal), 4 aborted. | Strength (scored outcomes for evals) | programmatic-mode.md; ADR 0006 |
| extension | Skills (incl. registry-pinned), plugins (layered on/off), hooks (`/hooks` editor), MCP and connectors, agent profiles (`~/.vibe/agents/*.toml`), trusted folders applied to running sessions live; a trusted project's config can turn a plugin on. | Neutral | CL 3.2.0, 3.2.2 |
| delegation | `task` subagents; other sessions can be started and messaged; managed git worktrees per session (copy-on-write template clones on macOS/Btrfs/XFS, parallel checkout, cleaned up on archive; untrusted submodules kept rather than inspected). | Neutral | CL 3.1.0, 3.1.1, 3.2.0 |

## Strengths worth grafting

- **Git rails that no allow rule or classifier can skip**: force-pushes, remote branch deletion, pushes to protected
  branches and `--no-verify`/`-n` always ask, each answer for that exact call only, also when wrapped in `bash -c`,
  `env` or `xargs` ([CL 3.2.1, 3.2.2](https://github.com/mistralai/mistral-vibe/blob/v3.2.2/CHANGELOG.md)). Oxgraft's
  rails (GRAFT-0042, 0190, 0195) have no git class; a user's `git push*` allow rule lets a force-push to `main` through.
  Proposed as GRAFT-0215.
- **Unattended approval prompts time out**, and after three unanswered in a row the rest are denied immediately, so
  an agent left alone stops spending turns ([CL 3.2.1](https://github.com/mistralai/mistral-vibe/blob/v3.2.2/CHANGELOG.md)).
  Not proposed yet: Oxgraft's `run` never prompts; only matters for `chat` left open.
- **A classifier judged against the user's request, never against tool output or later messages**; close to
  Codewhale's Auto-Review (see `codewhale.md`). Oxgraft has no model-judged approval; idea for later, rails first.
- **Typed outcome export for headless runs** (`export.json` with stop reason, cost, steps; `--max-price`,
  `--time-limit`); Oxgraft has exit codes (GRAFT-0010) and a token budget (0021) but no price or wall-clock cap.
- Already in Oxgraft: append-only compaction (GRAFT-0023), workspace trust (0019), credential-file rails
  (0128, 0212), parallel worktree subagents (0176), git ignores repo config programs (0125).

## Limitations to avoid

- **Local shell commands run unconfined**: no OS sandbox outside the experimental agent-socket mode (not on
  Windows); approval is the only guard.
- **Smart approve is a model call per gated tool call**; without a small served model it runs on the session model
  "which costs more per call", and model quirks once made it ask on every call (temperature 0 rejected, reasoning
  that can't be turned off; CL 3.1.0, 3.1.3). No published accuracy numbers.
- **Rewind restores no files in a sandboxed run** (files live in the sandbox).
- **Closed contribution model**: bug reports only, no pull requests; very long changelog entries mix UI polish and
  safety fixes.

## Change log of our reviews

| Date | Upstream range | Reviewer | Summary |
|---|---|---|---|
| 2026-12-10 | first review at v3.2.2 | discovery triage agent | Apache-2.0 Python/Rust terminal agent from Mistral. Read README, docs (programmatic mode, ADRs 0004/0006) and CHANGELOG 3.0.0–3.2.2. Smart approve (classifier against the user's request) over deterministic rails, incl. git push/`--no-verify` rails; approval timeouts; headless budgets and typed outcome export; managed worktrees. No local OS sandbox. Proposed GRAFT-0215 |

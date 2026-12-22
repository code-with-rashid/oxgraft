---
id: mistral-vibe
repo: mistralai/mistral-vibe
license: Apache-2.0
policy: adapt
last_reviewed: "v3.2.7"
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

Update to `v3.2.7` (2026-12-22): [CHANGELOG](https://github.com/mistralai/mistral-vibe/blob/v3.2.7/CHANGELOG.md) 3.2.3–3.2.7 read in full (below: CL2), plus the smart-approve
protected-path module that 3.2.5 changed ([_protected_paths.py](https://github.com/mistralai/mistral-vibe/blob/v3.2.7/vibe/app_server/smart_approve/_protected_paths.py), **Verified**: source read at the tag).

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

Changes in 3.2.3–3.2.7:

| Seam | What it does | Strength or limitation? | Source |
|---|---|---|---|
| approval | **Protected paths grow two closed lists**, asked every time whatever the classifier says: (1) *toolchain config a tool the agent runs reads without the command naming it* — `.cargo/config.toml` (runner, rustc wrapper), `.npmrc` (`script-shell`, `node-options`), `.yarnrc(.yml)` (`yarnPath`) and `.yarn/` releases/plugins, `.pnpmfile.cjs`, `bunfig.toml`, `.bazelrc`/`.bazeliskrc`/`.bazelversion`/`tools/bazel`, `gradle.properties`, `gradle/wrapper/`, `.mvn/`, mise config, `.pre-commit-config.yaml`, lefthook, plus `.envrc`, `.husky/`, `.git/hooks`, `.git/config`, `core.hooksPath`, shell startup files; project build code (`package.json` scripts, `Makefile`, `build.rs`) deliberately **not** listed; (2) *files that grant access to the machine* — `~/.ssh/authorized_keys(2)`, `~/.ssh/rc`, `~/.ssh/environment`, `sshd_config(.d)`, `sudoers(.d)`, Windows `administrators_authorized_keys`, and any shell line naming them or `ssh-copy-id`/`visudo`, read or write; a write path that starts with `~` or climbs with `..` is held if it names one anywhere. Documented as a heuristic ("only an OS sandbox can make that a guarantee") | Strength (closed, reasoned lists; fail closed on doubtful spellings) | CL2 3.2.5; [_protected_paths.py](https://github.com/mistralai/mistral-vibe/blob/v3.2.7/vibe/app_server/smart_approve/_protected_paths.py) **Verified** |
| approval | "Always allow" on an in-workspace edit is now session-only (it had approved edits in every project); worktrees Vibe made count as inside the workdir; shell approvals show the agent's one-line description above the command | Strength (fixed over-broad remember) | CL2 3.2.5, 3.2.7 |
| tools | On Windows a `bash.exe`, `pwsh.exe` or `git.exe` **in the working folder is no longer used to find the shell**: only absolute `PATH` entries and Git install folders are searched (binary planting) | Strength (security fix) | CL2 3.2.5 |
| tools | `wait` fails at once, telling the model to end its turn, when nothing can end the wait (no subagent, attached session or background process); a second such wait stops the turn | Strength | CL2 3.2.5 |
| context | Image count per request capped per model (`max_images`, default 8 for unknown local/gateway models); oldest images replaced by a short note instead of the provider refusing the request | Strength | CL2 3.2.5 |
| session | Queued prompts sent one per turn instead of merged; `/btw` side questions answered without touching history; `/goal` cost budget in USD (`budget_limited`); `/compact` no longer reads a long session's whole history back into memory | Neutral | CL2 3.2.5, 3.2.6 |
| extension | stdio MCP servers start in the declaring project's folder; two projects running the same MCP command no longer share cached tools; OIDC token falls back to a private 0600 file only in auto mode, `VIBE_TOKEN_STORE=keyring` stays fail-closed; a corporate proxy reusing `MISTRAL_API_KEY` fails closed in sign-in migration | Strength (fail-closed credential storage) | CL2 3.2.5–3.2.7 |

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

- (v3.2.7) **Protect toolchain config that runs code, and machine-access files**: closed lists with a stated rule
  ("something the agent itself invokes must execute the file"), asked every time ([_protected_paths.py](https://github.com/mistralai/mistral-vibe/blob/v3.2.7/vibe/app_server/smart_approve/_protected_paths.py),
  [CL2 3.2.5](https://github.com/mistralai/mistral-vibe/blob/v3.2.7/CHANGELOG.md)). Oxgraft's protected paths (GRAFT-0040) cover agent config, `.git/` and CI workflows but not
  `.cargo/config.toml`, `.npmrc`, `.envrc`, `.husky/`, `.pre-commit-config.yaml` or `~/.ssh/authorized_keys`.
  Proposed as GRAFT-0236 this round.
- (v3.2.5) **Find the shell only through absolute PATH entries outside the workspace** ([CL2 3.2.5](https://github.com/mistralai/mistral-vibe/blob/v3.2.7/CHANGELOG.md)).
  Oxgraft's Windows `shell_kind()` (`crates/oxgraft-tools/src/bash.rs`) joins `sh.exe` to every `PATH` entry,
  relative ones included, while its MCP and headers helpers already filter `is_absolute()` and the workspace; worth a
  small fix.
- (v3.2.5) Per-model image cap that drops the oldest images with a note (Oxgraft: `oxgraft-core/src/image.rs`; check
  it covers unknown local models).

## Limitations to avoid

- **Local shell commands run unconfined**: no OS sandbox outside the experimental agent-socket mode (not on
  Windows); approval is the only guard.
- **Smart approve is a model call per gated tool call**; without a small served model it runs on the session model
  "which costs more per call", and model quirks once made it ask on every call (temperature 0 rejected, reasoning
  that can't be turned off; CL 3.1.0, 3.1.3). No published accuracy numbers.
- **Rewind restores no files in a sandboxed run** (files live in the sandbox).
- **Closed contribution model**: bug reports only, no pull requests; very long changelog entries mix UI polish and
  safety fixes.

- (v3.2.5) **"Always allow" for an edit applied to every project** until 3.2.5 ([CL2 3.2.5](https://github.com/mistralai/mistral-vibe/blob/v3.2.7/CHANGELOG.md)): remembered
  answers must be scoped to the session or workspace that gave them.
- (v3.2.7) **Protected paths are text heuristics**: symlinks, `/proc/self/root`, 8.3 short names and computed `cd`
  targets are left to the model classifier ([_protected_paths.py](https://github.com/mistralai/mistral-vibe/blob/v3.2.7/vibe/app_server/smart_approve/_protected_paths.py)); still no OS sandbox for local sessions.

## Change log of our reviews

| Date | Upstream range | Reviewer | Summary |
|---|---|---|---|
| 2026-12-10 | first review at v3.2.2 | discovery triage agent | Apache-2.0 Python/Rust terminal agent from Mistral. Read README, docs (programmatic mode, ADRs 0004/0006) and CHANGELOG 3.0.0–3.2.2. Smart approve (classifier against the user's request) over deterministic rails, incl. git push/`--no-verify` rails; approval timeouts; headless budgets and typed outcome export; managed worktrees. No local OS sandbox. Proposed GRAFT-0215 |
| 2026-12-22 | v3.2.2 → v3.2.7 | watch round reviewer | CHANGELOG 3.2.3–3.2.7 and the protected-path module. Protected paths extended to toolchain config that runs code (`.cargo/config.toml`, `.npmrc`, `.envrc`, `.husky/`, pre-commit…) and machine-access files (`authorized_keys`, `sudoers`); Windows shell lookup ignores the working folder; session-only "always allow" for edits; `wait` fails fast when nothing can end it. Proposed GRAFT-0236 (protected paths) |

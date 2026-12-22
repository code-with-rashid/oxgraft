---
id: freebuff
repo: CodebuffAI/freebuff
license: Apache-2.0
policy: adapt
last_reviewed: "main@bb2f3ad"
status: reviewed
---

# Freebuff

[CodebuffAI/freebuff](https://github.com/CodebuffAI/freebuff) · Apache-2.0 · policy `adapt` · TypeScript (Bun)

The free, **ad-funded** successor of Codebuff (same team, YC-backed): a TUI CLI (`npm install -g freebuff`,
OpenTUI + React), a JS/TS SDK (`@codebuff/sdk`), a multi-agent runtime whose agents are TypeScript definitions
(prompt agents plus programmatic `handleSteps` generators), and BuffBench evals. The README claims over a million
users, "9 specialized subagents" (file finders, researcher, thinker, reviewer, browser use, context pruner) and free
unlimited models (DeepSeek V4.1 Flash by default) paid for by ads in the app.

**Open source vs hosted.** The repo holds `cli/`, `sdk/`, `common/`, `agents/`, `packages/agent-runtime/`,
`packages/code-map/`, `packages/llm-providers/` and `evals/`. The server is **not** in the repo: model routing and
the free model catalog, ads and "sponsored" proposals, the agent registry API, hosted `web_search`/`read_url`
(Parallel), cloud VMs, Desktop, the browser workspace and website builder (docs cite `web/src/...` and
`freebuff-desktop/...` paths that are absent). The CLI's only route around the hosted models is a BYOK
OpenAI-compatible connection (`/byok`); not verified whether that works without signing in. The README's data-use notice says messages, agent traces and files are used to personalise
ads and train ad models, and that some models collect data for AI training and sale to third parties.

Reviewed 2026-12-22 at `main@bb2f3ad` ([bb2f3ad](https://github.com/CodebuffAI/freebuff/commit/bb2f3ad24c680cda7ba95251fdc900f64cb3a0db))
from the [README](https://github.com/CodebuffAI/freebuff/blob/bb2f3ad24c680cda7ba95251fdc900f64cb3a0db/README.md),
[AGENTS.md](https://github.com/CodebuffAI/freebuff/blob/bb2f3ad24c680cda7ba95251fdc900f64cb3a0db/AGENTS.md),
[docs/agents-and-tools.md](https://github.com/CodebuffAI/freebuff/blob/bb2f3ad24c680cda7ba95251fdc900f64cb3a0db/docs/agents-and-tools.md)
and source where marked **Verified** (policy permits). Release tags (`v1.0.x` for the Codebuff CLI,
`freebuff-v0.0.x`) stopped on 2026-05-24, 7,282 commits ago; every commit is "Sync public snapshot from
freebuff-private", so later reviews have to read diffs, not messages.

## By seam

| Seam | What it does | Strength or limitation? | Graft |
|---|---|---|---|
| edit_format | `str_replace` (line endings normalised), `write_file` (whole file; `contents`/`_content` accepted as aliases, "~115-270 calls/day"), `apply_patch`, and review-mode twins `propose_str_replace`/`propose_write_file`. **Verified** [truncated-write-guard.ts](https://github.com/CodebuffAI/freebuff/blob/bb2f3ad24c680cda7ba95251fdc900f64cb3a0db/packages/agent-runtime/src/util/truncated-write-guard.ts): a mutating call whose arguments are an **unclosed JSON prefix** gets "nothing was written" (no JSON repair for mutating tools, no echo of the partial content), because OpenRouter reports a length cut as `finish_reason: "tool_calls"`; a `write_file` that is under 60% of an existing file of 30+ lines **and** leaves brackets open where the current file balances them is refused. [file-edit-loop.ts](https://github.com/CodebuffAI/freebuff/blob/bb2f3ad24c680cda7ba95251fdc900f64cb3a0db/packages/agent-runtime/src/util/file-edit-loop.ts): identical rejected edits get a recovery note at 3 and stop the turn at 6; varied rejected edits to one file stop at 12. | Strength (cut-off writes refused independent of the stop reason) | draft: refuse cut-off writes |
| context | Per-model compaction policy (idle gap and token floor); a **mechanical** compaction (no model call, ~12k history tokens) or a model handoff summary (≤6k). **Verified** [compaction-working-set.ts](https://github.com/CodebuffAI/freebuff/blob/bb2f3ad24c680cda7ba95251fdc900f64cb3a0db/packages/agent-runtime/src/compaction-working-set.ts): after a mechanical compaction the newest read of each file is **re-provided as one tagged `read_files` exchange** (≤40% of the room left, ≤40k tokens) unless the file was edited or a subagent ran after that read; every other file read gets a stub with its size and an outline of up to 20 top-level declarations with line numbers. Motivation in the source: after mechanical passes the same run re-compacted within ten minutes twice as often, as the model re-read files. Oversized new user content is refused, not trimmed ([context-size-guard.ts](https://github.com/CodebuffAI/freebuff/blob/bb2f3ad24c680cda7ba95251fdc900f64cb3a0db/packages/agent-runtime/src/util/context-size-guard.ts)). Also a `context-pruner` agent run inline. | Strength (working set after compaction) | draft: compaction working set |
| approval | **None for the user's own agent**: no prompts before `run_terminal_command` or file writes (CLI command list has no mode or permission command; only advertiser runs need consent). Trust prompt before loading executable `.agents/*.ts` files or an `mcp.json` from the repository, with control and bidi characters escaped; per-directory store, `--trust-agents` for non-interactive runs ([agent-dir-trust.ts](https://github.com/CodebuffAI/freebuff/blob/bb2f3ad24c680cda7ba95251fdc900f64cb3a0db/cli/src/utils/agent-dir-trust.ts)). Registry agents with executable `handleSteps` refused unless the publisher is trusted. | Limitation (no approvals); strength (repo-code trust gate) | — |
| sandbox | User runs: **none** (commands run in a process-group broker for cleanup, not confinement). **Sponsored runs** (advertiser-authored procedures executed on the user's working copy) are confined: Seatbelt on macOS, bwrap plus a seccomp filter refusing Unix sockets on Linux, `HOME` redirected, dotfiles unreadable, writes only to the worktree, `.git` read-only, file writes receipted for `/ads:undo`; unsupported platform or missing bwrap **refuses** rather than downgrading; Windows gets an env-scrub "floor" only ([sponsored-sandbox.ts](https://github.com/CodebuffAI/freebuff/blob/bb2f3ad24c680cda7ba95251fdc900f64cb3a0db/sdk/src/tools/sponsored-sandbox.ts), [sponsored-run.ts](https://github.com/CodebuffAI/freebuff/blob/bb2f3ad24c680cda7ba95251fdc900f64cb3a0db/cli/src/utils/sponsored-run.ts)). | Limitation: the advertiser's code is confined, the user's own agent is not | — |
| provider | Hosted backend by default (free catalog, model ids routed server-side, may serve `Q8_0` quantised builds); BYOK OpenAI-compatible connections with reasoning effort. | Neutral (hosted dependency) | — |
| tools | `read_files` (explicit reads bypass `.gitignore`, `.env` still blocked), `code_search`, `glob`, `find_files` (subagent), `read_subtree`, `read_tool_output`, `run_terminal_command` (bash everywhere, Git Bash on Windows; **one-line dialect hint** when an error shows the wrong shell, e.g. `dir: command not found`, PowerShell `&&`), `web_search`, `read_url`, `write_todos`, `ask_user`, `skill`, image generation, browser logs. | Strength (shell-mismatch hints) | — |
| session | Root turn ends on **no progress**: 40 consecutive steps that changed no file and got no tool result unseen this turn, stop message written in the model's voice without a cost reason ([turn-progress.ts](https://github.com/CodebuffAI/freebuff/blob/bb2f3ad24c680cda7ba95251fdc900f64cb3a0db/packages/agent-runtime/src/util/turn-progress.ts)); step ceilings 600 root / 200 subagent. An empty final reply gets one nudge per prompt. A background "task check" on a random share of turns asks the same model, from warm cache, whether it delivered; feedback goes to telemetry, not history ([task-check.ts](https://github.com/CodebuffAI/freebuff/blob/bb2f3ad24c680cda7ba95251fdc900f64cb3a0db/packages/agent-runtime/src/task-check.ts)). | Strength | — |
| extension | Skills (resource paths resolved against the skill dir), MCP via `mcp.json`, local `.agents` TypeScript agents, public agent registry (`publisher/agent`, `latest` unpinned). `handleSteps` is `eval`ed in-process with **no isolation** (docs say so). | Limitation (unsandboxed eval of agent code) | — |
| delegation | `spawn_agents` / `spawn_agent_inline`; optional `rootOnlySpawning` (hosted chats) refuses nested spawns through one check every spawn route passes. Subagents exempt from the no-progress stop. | Neutral | — |

## Strengths worth grafting

- **A cut-off file edit is refused, never repaired**, detected from the argument text itself rather than the stop
  reason, plus a guard against a `write_file` that shrinks an existing file to an unbalanced prefix
  ([truncated-write-guard.ts](https://github.com/CodebuffAI/freebuff/blob/bb2f3ad24c680cda7ba95251fdc900f64cb3a0db/packages/agent-runtime/src/util/truncated-write-guard.ts),
  [docs](https://github.com/CodebuffAI/freebuff/blob/bb2f3ad24c680cda7ba95251fdc900f64cb3a0db/docs/agents-and-tools.md#cut-off-file-edits-are-refused-never-repaired)).
  Oxgraft's GRAFT-0011 keys on `StopReason::MaxTokens` only, and passes unparseable arguments on as a string (GRAFT-0234).
- **Compaction re-provides the fresh working set**: newest reads not edited since, stubs with declaration outlines
  for the rest, with a production measurement of the re-read/re-compact loop it fixes
  ([compaction-working-set.ts](https://github.com/CodebuffAI/freebuff/blob/bb2f3ad24c680cda7ba95251fdc900f64cb3a0db/packages/agent-runtime/src/compaction-working-set.ts)).
  Goes further than GRAFT-0209 (file lists) and GRAFT-0222 (recent tail) (GRAFT-0238).
- **No-progress stop counted by novelty**, not by identical calls: a step progresses only if it changes a file or a
  tool returns output unseen this turn; bookkeeping tools (todos) don't count
  ([turn-progress.ts](https://github.com/CodebuffAI/freebuff/blob/bb2f3ad24c680cda7ba95251fdc900f64cb3a0db/packages/agent-runtime/src/util/turn-progress.ts)).
  Close to Oxgraft's GRAFT-0192 stale-results stop; corroborates it.
- **Stop messages written without a cost reason**: the source notes that "carrying on would only spend your session"
  in the model's own voice taught it to leave tasks unfinished.
- **Shell-dialect hints** on failed commands, output unchanged
  ([docs](https://github.com/CodebuffAI/freebuff/blob/bb2f3ad24c680cda7ba95251fdc900f64cb3a0db/docs/agents-and-tools.md#shell-mismatch-hints-on-terminal-results)).
- **Refuse, never downgrade** for the sponsored-run sandbox (same rule as Oxgraft's fail-closed sandbox).

## Limitations to avoid

- The user's own agent runs shell commands and writes files with **no approval and no sandbox**; only advertiser
  procedures are confined ([sponsored-sandbox.ts](https://github.com/CodebuffAI/freebuff/blob/bb2f3ad24c680cda7ba95251fdc900f64cb3a0db/sdk/src/tools/sponsored-sandbox.ts)).
- Programmatic agent code (`handleSteps`) is `eval`ed in the CLI process with no isolation; registry templates are
  gated by publisher name only, `latest` unpinned, unsigned
  ([docs](https://github.com/CodebuffAI/freebuff/blob/bb2f3ad24c680cda7ba95251fdc900f64cb3a0db/docs/agents-and-tools.md#registry-agents-with-executable-handlesteps-require-publisher-trust)).
- Repository trust is per directory, not per content: a trusted repo that later pulls a hostile agent file loads it
  without asking (docs say so). Oxgraft binds trust to a content fingerprint (GRAFT-0118).
- The default product depends on a closed, ad-funded backend that uses traces and files for ad models; the open
  repo's CLI cannot use the free models without it.
- Public history is squashed snapshots with no commit messages and no tags since May 2026: changes cannot be
  attributed or reviewed by release.

## Change log of our reviews

| Date | Upstream range | Reviewer | Summary |
|---|---|---|---|
| 2026-12-22 | first review at main@bb2f3ad | watch round 2026-12-22 | Added from discovery. Ad-funded Codebuff successor; open CLI/SDK/agents/runtime, closed backend. Cut-off write guard independent of stop reason, compaction working set, novelty-based no-progress stop, shell-dialect hints; no approvals or sandbox for the user's agent, only for advertiser runs. Grafts proposed: refuse cut-off writes (GRAFT-0234); compaction working set (GRAFT-0238). |

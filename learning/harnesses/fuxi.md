---
id: fuxi
repo: fuxicodex/Fuxi
license: proprietary
policy: reference
last_reviewed: "v0.1.8"
status: partial
---

# FuXi

[fuxicodex/Fuxi](https://github.com/fuxicodex/Fuxi) · proprietary ("All rights reserved"; GitHub reports `NOASSERTION`) · policy `reference`

A closed-source terminal coding agent in Go, shipped as one static binary (installers from downloads.fuxicode.com)
with a TUI, ~50 built-in tools, MCP, hooks, skills and plugins, cost-aware model routing with failover, and
coordination between several windows on one project. A FuXi account is required, also with your own key. The GitHub
repo holds docs, installers, a GitHub Action, a plugin-marketplace mirror, a benchmark report and the issue tracker,
not the product source.

**Provenance caution.** The documented tool names (`Read`, `Edit`, `Glob`, `Grep`, `NotebookEdit`, `TodoWrite`,
`EnterPlanMode`, `ExitWorktree`, `ToolSearch`, `Brief`, `subscribePR`, `SuggestBackgroundPR`, …), the hook events,
the permission modes and "Remote Control: CCR v2 sessions" (0.1.1) match Claude Code (watched, `reference`) almost
one for one. Treat FuXi as a Claude Code look-alike in Go: an idea seen here that Claude Code also has is credited to
Claude Code, and only what is distinct (routing, multi-window coordination) is credited to FuXi.

First review at `v0.1.8` (2026-09-22, latest release) from the README, `docs/`, `security-privacy/`, the benchmark
report and `CHANGELOG.md` at [2e0dec6](https://github.com/fuxicodex/Fuxi/tree/2e0dec694010ec49db66dd5b2c181f3922966264)
(main, 2026-11-24; docs last updated 2026-09-12). No source exists in the repo and none was sought. Everything below
is the vendor's **claim**; nothing was run.

Base: https://github.com/fuxicodex/Fuxi/blob/2e0dec694010ec49db66dd5b2c181f3922966264

## By seam

| Seam | What it does | Strength or limitation? | Source |
|---|---|---|---|
| edit_format | `Read`/`Write`/`Edit` (string replace) and `NotebookEdit`; 0.1.8 unified their behaviour and error messages. | Neutral (same as Claude Code) | [architecture.md](https://github.com/fuxicodex/Fuxi/blob/2e0dec694010ec49db66dd5b2c181f3922966264/docs/architecture.md#tool-set), [CHANGELOG 0.1.8](https://github.com/fuxicodex/Fuxi/blob/2e0dec694010ec49db66dd5b2c181f3922966264/CHANGELOG.md) |
| context | Auto-compaction with "staged" file restore afterwards and partial compaction (0.1.6); tool-result budgeting; a subset of tools sent, the rest found through `ToolSearch`; gateway length errors recognised as context overflow (0.1.6). Precompacted fast path for resuming sessions over 5 MiB. | Neutral | [architecture.md §2](https://github.com/fuxicodex/Fuxi/blob/2e0dec694010ec49db66dd5b2c181f3922966264/docs/architecture.md#2-persistence-engine-long-work-survives), [CHANGELOG](https://github.com/fuxicodex/Fuxi/blob/2e0dec694010ec49db66dd5b2c181f3922966264/CHANGELOG.md) |
| approval | Modes `default`, `plan`, `bypassPermissions`; `--auto` approves only what a **safety classifier** deems safe, "behind a circuit breaker". Shell commands pass an **AST classifier plus a rule set** before running. Bypass mode still blocks "extreme commands such as `rm -rf /`" and **refuses to start as root or under `sudo`** on Linux/macOS. 0.1.8: "Always Allow" shows the exact rule it will save; mkdir/cp/mv/touch/rmdir relaxed to command-name prefix rules; the Bash read-only gate **could be bypassed with backticks and newlines** before 0.1.8. | Strength (root refusal, exact-rule display); limitation (read-only gate bypass shipped) | [README](https://github.com/fuxicodex/Fuxi/blob/2e0dec694010ec49db66dd5b2c181f3922966264/README.md#permissions), [usage.md](https://github.com/fuxicodex/Fuxi/blob/2e0dec694010ec49db66dd5b2c181f3922966264/docs/usage.md#permissions--safety), [CHANGELOG 0.1.8](https://github.com/fuxicodex/Fuxi/blob/2e0dec694010ec49db66dd5b2c181f3922966264/CHANGELOG.md) |
| sandbox | Filesystem allow/deny lists for read and write (`allowWrite`, `denyWrite`, `denyRead`, `allowRead`); a **macOS-only** bash sandbox with network off unless `FUXI_BASH_ALLOW_NETWORK=1` and a memory ceiling; memory/CPU ceilings for MCP servers. Nothing documented for Linux or Windows. | Partial strength (resource ceilings on MCP servers) | [architecture.md](https://github.com/fuxicodex/Fuxi/blob/2e0dec694010ec49db66dd5b2c181f3922966264/docs/architecture.md#sandbox), [environment.md](https://github.com/fuxicodex/Fuxi/blob/2e0dec694010ec49db66dd5b2c181f3922966264/docs/environment.md#bash-sandbox-macos) |
| provider | **Routing by complexity**: each request is scored and sent to a tier (free/local, cheap, standard, premium); failover with exponential backoff; a **race mode** runs a primary and a backup model in parallel and takes the first answer. Empty or interrupted streams are retried once without streaming (0.1.6, 0.1.8). `fuxi proxy` translates Anthropic ↔ OpenAI. Non-vision models get automatic image captions (0.1.2). | Strength (stream fallback); race mode doubles cost; routing scores undocumented | [architecture.md §3](https://github.com/fuxicodex/Fuxi/blob/2e0dec694010ec49db66dd5b2c181f3922966264/docs/architecture.md#3-routing-cost-aware-with-failover), [CHANGELOG](https://github.com/fuxicodex/Fuxi/blob/2e0dec694010ec49db66dd5b2c181f3922966264/CHANGELOG.md) |
| tools | ~50 tools: files, `Bash` (AST-guarded), `PowerShell`, `WebFetch` (private address ranges blocked), `WebSearch`, `WebBrowser`, `LSP`, tasks, cron, `Monitor`, `Workflow`, worktrees, teams. Built-in `bfs`/`ugrep` so search needs no external binaries (0.1.1). Path traversal blocked before normalisation (0.1.2). | Neutral | [architecture.md](https://github.com/fuxicodex/Fuxi/blob/2e0dec694010ec49db66dd5b2c181f3922966264/docs/architecture.md#tool-set) |
| session | Persistent transcripts, checkpoints, rewind and fork; "dreaming" memory consolidation while idle; local audit log of every executed action. **Multi-window coordination**: windows on one project broadcast file changes over a Unix socket so others re-read them; a **modification-time gate refuses a write whose file changed since it was read**; a project-scoped task list where an atomic file lock lets only one window claim a task; a self-hosted relay for other machines (bearer token). | Strength (stale-write gate across processes) | [architecture.md §4](https://github.com/fuxicodex/Fuxi/blob/2e0dec694010ec49db66dd5b2c181f3922966264/docs/architecture.md#4-multi-window-and-cross-machine-coordination) |
| extension | MCP (stdio, HTTP, WebSocket, OAuth), hooks on Claude Code's events, skills, slash commands, plugins with a marketplace; all hot-reloadable. 0.1.2: plaintext MCP tokens removed, OAuth credentials scoped to their trust domain, plugin secrets kept out of prompts. | Neutral | [architecture.md §5](https://github.com/fuxicodex/Fuxi/blob/2e0dec694010ec49db66dd5b2c181f3922966264/docs/architecture.md#5-extensibility) |
| delegation | Parallel sub-agents, teams (`TeamCreate`, `SendMessage`, `ListPeers`), fork agents capped at 4 concurrent (`FUXI_FORK_MAX_CONCURRENCY`). | Neutral | [environment.md](https://github.com/fuxicodex/Fuxi/blob/2e0dec694010ec49db66dd5b2c181f3922966264/docs/environment.md) |

## Strengths worth grafting

- **A stale-write gate across processes**: refuse a write when the file's mtime moved since this agent read it, and
  tell other windows when a file changes
  ([architecture.md §4](https://github.com/fuxicodex/Fuxi/blob/2e0dec694010ec49db66dd5b2c181f3922966264/docs/architecture.md#4-multi-window-and-cross-machine-coordination)).
  Oxgraft's read-before-edit (GRAFT-0028) already refuses edits to files changed since the last read; the new part is
  telling other running sessions about a change, which matters only once Oxgraft runs several writers on one tree.
- **Retry an empty or cut stream once without streaming** before failing the turn (CHANGELOG 0.1.6, 0.1.8). Small;
  check against Oxgraft's provider retry path (GRAFT-0045, 0156) first.
- **Bypass mode refuses root/`sudo`**, and "Always Allow" shows the exact rule to be saved.
- Not proposed: complexity-scored routing and race mode. Oxgraft has an explicit fallback chain (GRAFT-0200); an
  opaque complexity score is hard to evaluate and race mode doubles spend.

## Limitations to avoid

- **The read-only auto-approval gate was bypassable with backticks and newlines** until 0.1.8
  ([CHANGELOG](https://github.com/fuxicodex/Fuxi/blob/2e0dec694010ec49db66dd5b2c181f3922966264/CHANGELOG.md)).
  Oxgraft's inert-read allowlist (GRAFT-0047) and hidden-character rails (0157) should keep tests for both
  ("a command with a backtick substitution or a newline is never auto-approved as read-only").
- **Sandbox is macOS-only** and network-off only for bash there; Linux and Windows run unconfined.
- **Account required** even with your own provider key; managed models send code to FuXi's service.
- **Benchmark doesn't discriminate**: 19 tasks, two configurations (FuXi + DeepSeek vs Claude Code + Opus), 100% on
  both sides, run by the vendor
  ([REPORT.md](https://github.com/fuxicodex/Fuxi/blob/2e0dec694010ec49db66dd5b2c181f3922966264/benchmark/REPORT.md)).
- **Provenance unclear** (see above): closed source that mirrors Claude Code's tool and event names.

## Change log of our reviews

| Date | Upstream range | Reviewer | Summary |
|---|---|---|---|
| 2026-12-09 | first review at v0.1.8 (docs at main 2e0dec6) | discovery triage agent | Closed-source Go TUI agent; docs only. Tool set, hooks and remote control mirror Claude Code. Distinct: complexity-scored routing with failover and race mode, multi-window file-change broadcast with an mtime stale-write gate and a locked shared task list, macOS bash sandbox, bypass refuses root. Read-only gate was bypassable via backticks/newlines before 0.1.8. No graft proposed |

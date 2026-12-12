---
id: jcode
repo: 1jehuang/jcode
license: MIT
policy: adapt
last_reviewed: "v1.5.0"
status: partial
---

# jcode

[1jehuang/jcode](https://github.com/1jehuang/jcode) · MIT · policy `adapt`

A Rust coding agent (YC S26) built around a long-lived local daemon that hosts many sessions at once: a TUI,
desktop and mobile clients, a JSONL "harness API" with Rust and TypeScript SDKs, serverless/cloud sessions,
and a **swarm** mode where one root session spawns workers that message each other. Its pitch is resource use:
the README claims ~3.3 MB RAM per extra headless session and 19 ms to first input, against hundreds of MB for
Claude Code, Codex and OpenCode ([README](https://github.com/1jehuang/jcode/blob/v1.5.0/README.md#benches),
claims, not verified here). Many providers, including Claude and ChatGPT subscription OAuth, Copilot, Gemini,
Bedrock and OpenRouter. A "self-dev" mode lets the agent edit, rebuild and hot-reload its own binary. Very fast
moving: ~100 crates, 200+ tags since v0.1.0, releases every few days.

First review at `v1.5.0` (2026-12-07, [bcbc2f5](https://github.com/1jehuang/jcode/commit/bcbc2f5fd9c85a60c6bf974fd1ad9d1742d08282))
from README, `docs/`, `changelog/v1.5.0.json`, and source where marked **Verified** (policy permits). Partial:
the browser, ambient/"Jarvis", mobile and cloud subsystems were not reviewed.

Base: https://github.com/1jehuang/jcode/blob/v1.5.0

Note on tags: the repository also carries `selfdev-linux-<sha>`, `mobile-appstore-*`, `readme-assets`,
`tb21-*` and `v1.0.0-preview.N` tags; releases are `vX.Y.Z` (`tag_pattern` in watch.toml).

## By seam

| Seam | What it does | Strength or limitation? | Source |
|---|---|---|---|
| edit_format | `edit`, `write`, `apply_patch` and `patch` tools; `apply_patch` refuses catastrophic targets (home, root, credential stores) through the same path check as the shell gate (**Verified**). | Neutral | [tool/](https://github.com/1jehuang/jcode/tree/v1.5.0/crates/jcode-app-core/src/tool), [apply_patch.rs](https://github.com/1jehuang/jcode/blob/v1.5.0/crates/jcode-app-core/src/tool/apply_patch.rs) |
| context | Compaction at 80% of the budget, keeping the last 10 turns verbatim; a synchronous hard compaction above 95%; emergency trimming of tool results (4,000 chars) and inline images; 413 recovery that strips old base64 images (**Verified**). Per-session compaction ceiling over the harness API (`set_context_cap`), saved with the session. **KV-cache monitor** in the daemon: each request's signature (static-system hash, tools hash and count, per-message hashes) and route (provider, account, model, upstream, TTL) is compared with the previous request, and a shortfall in provider-reported cache reads is classified as `provider_switch`, `account_switch`, `model_switch`, `upstream_switch`, `expired`, `daily_rollover`, `system_changed`, `tools_changed`, `prefix_changed`, `compaction`, `zero_read` or `low_read`; the three prefix causes are flagged as **harness-caused** (a bug unless documented). Implicit-cache providers (OpenAI, Gemini) get a learned tail-gap tolerance so normal 1-2K shortfalls aren't alarms (**Verified**). | Strength (cache-miss attribution) | [HARNESS.md](https://github.com/1jehuang/jcode/blob/v1.5.0/docs/HARNESS.md#kv-cache), [kv_cache_monitor.rs](https://github.com/1jehuang/jcode/blob/v1.5.0/crates/jcode-base/src/kv_cache_monitor.rs), [compaction-core](https://github.com/1jehuang/jcode/blob/v1.5.0/crates/jcode-compaction-core/src/lib.rs) |
| approval | **No approval prompts for tools.** The gate in `ToolRegistry::execute` is an opt-in `pre_tool` hook, off by default; a hook answering `ask` just blocks ("jcode has no interactive approval prompt for hooks yet"). After [issue #604](https://github.com/1jehuang/jcode/issues/604) (a user lost their home directory) a deterministic **destructive-command gate** was added to `bash`: commands are classified by **blast radius, not name** (`rm`, `rmdir`, `shred`, `unlink`, `truncate`, `dd`, `srm`, `find -delete`/`-exec rm`, `>` redirects, `git clean`, `chmod/chown -R`, seen through `sudo`/`env`/`xargs`/`timeout`/… and shell control words). Targets inside the workspace, git-recoverable or in a temp dir run; targets it can't resolve need a **reflection turn** (the model must resend with a `justification` of ≥25 characters naming the user's request; "yes"/"ok" rejected); `/`, `$HOME`, credential stores and device nodes are **denied outright**, with no override (**Verified**). | Limitation (no human approval at all); strength (blast-radius classifier) | [jcode-command-risk](https://github.com/1jehuang/jcode/blob/v1.5.0/crates/jcode-command-risk/src/lib.rs), [gate.rs](https://github.com/1jehuang/jcode/blob/v1.5.0/crates/jcode-command-risk/src/gate.rs), [bash_destructive_gate.rs](https://github.com/1jehuang/jcode/blob/v1.5.0/crates/jcode-app-core/src/tool/bash_destructive_gate.rs), [HOOKS.md](https://github.com/1jehuang/jcode/blob/v1.5.0/docs/HOOKS.md) |
| sandbox | None for tool execution. Per-session environment overrides (`SetSessionEnv`) are documented as "environment isolation, not a security sandbox"; "sandbox" in the docs means a separate `JCODE_HOME` for testing onboarding. A designed (not shipped) "safety system" for unattended ambient mode has only auto-allowed and needs-permission tiers. | Limitation | [HARNESS.md](https://github.com/1jehuang/jcode/blob/v1.5.0/docs/HARNESS.md#session-subprocess-environment), [SAFETY_SYSTEM.md](https://github.com/1jehuang/jcode/blob/v1.5.0/docs/SAFETY_SYSTEM.md), [ONBOARDING_SANDBOX.md](https://github.com/1jehuang/jcode/blob/v1.5.0/docs/ONBOARDING_SANDBOX.md) |
| provider | Anthropic, OpenAI (HTTP and WebSocket), Gemini, Bedrock, Azure, Copilot, OpenRouter, Cursor, Antigravity, Grok and more, each a crate; account pools with same-provider failover; definitive usage exhaustion fails over immediately while an ambiguous 429 retries up to 3 times on the same account when the hint is ≤5 s. Anthropic requests fall back to HTTP/1.1 after an early HTTP/2 failure (1.5.0). | Neutral (subscription OAuth reuse may conflict with provider terms) | [USAGE_LIMIT_ROUTING.md](https://github.com/1jehuang/jcode/blob/v1.5.0/docs/USAGE_LIMIT_ROUTING.md), [changelog v1.5.0](https://github.com/1jehuang/jcode/blob/v1.5.0/changelog/v1.5.0.json) |
| tools | **`agentgrep`** (an external crate pinned by git rev) replaces grep with `grep`/`find`/`outline`/`smart`/`trace` modes; matches carry file structure (enclosing functions and locations). For the `smart`, `trace` and `outline` modes the harness passes a **context file of regions and files the model already saw** (from earlier `read`, `bash` and search calls), each with confidence scores for "body seen", "still the current version" (mtime against the time of the read) and "prunable", discounted by position in the history and to 0.42× for calls older than the last compaction; agentgrep uses it to trim repeated context (**Verified** in `tool/agentgrep/context.rs`; how agentgrep applies the scores lives in the separate agentgrep repo, not reviewed). Rendered grep matches capped at 200 with the true total in the header; searches run in a 5 s foreground budget, then move to the background. Any tool still running after `auto_background_timeout_ms` (default 3 s) becomes a background task the agent `bg wait`s on. Code mode, browser, Gmail/calendar, web search with several engines. Todo tool with phases → lanes → items, lane prerequisites, `waiting_on` and `requires_user_auth` pauses, and goal records with a "feedback loop" assessment. | Strength (agentgrep), neutral otherwise | [HARNESS.md](https://github.com/1jehuang/jcode/blob/v1.5.0/docs/HARNESS.md#token-optimization), [agentgrep.rs](https://github.com/1jehuang/jcode/blob/v1.5.0/crates/jcode-app-core/src/tool/agentgrep.rs), [TOOL_BACKGROUND_TIMEOUT.md](https://github.com/1jehuang/jcode/blob/v1.5.0/docs/TOOL_BACKGROUND_TIMEOUT.md) |
| session | One daemon, many sessions; resume, fork, transfer between local, serverless and remote machines; hibernation; import of Claude Code and Codex sessions; turn-stop diagnostics that classify every turn end (`normal`, `interrupted`, `failure`, `crash`, `limit`, `guardrail`, `unknown`) and treat a `Done` without provider completion evidence as `unknown`. **Soft interrupt**: a message typed mid-turn is queued and appended at the next safe point instead of cancelling the generation. | Strength (stop classification, soft interrupt) | [TURN_STOP_DIAGNOSTICS.md](https://github.com/1jehuang/jcode/blob/v1.5.0/docs/TURN_STOP_DIAGNOSTICS.md), [SOFT_INTERRUPT.md](https://github.com/1jehuang/jcode/blob/v1.5.0/docs/SOFT_INTERRUPT.md), [RESUME_BEHAVIOR.md](https://github.com/1jehuang/jcode/blob/v1.5.0/docs/RESUME_BEHAVIOR.md) |
| extension | Lifecycle hooks (`pre_tool` gate, `pre_tool_transform`, `post_tool_feedback` that feeds output back to the model, turn/session observers; several commands per event), MCP (stdio, remote HTTP/SSE, on-demand tool exposure in 1.5.0), skills, memory graph with embeddings, and **self-dev**: the agent edits, builds and hot-reloads jcode itself. | Neutral; self-dev is a large trust surface | [HOOKS.md](https://github.com/1jehuang/jcode/blob/v1.5.0/docs/HOOKS.md), [MCP_REMOTE.md](https://github.com/1jehuang/jcode/blob/v1.5.0/docs/MCP_REMOTE.md), [MEMORY_ARCHITECTURE.md](https://github.com/1jehuang/jcode/blob/v1.5.0/docs/MEMORY_ARCHITECTURE.md) |
| delegation | **Swarm**: root-only, one-level fan-out (workers can't spawn); workers DM each other, broadcast, or post to channels; the server tells an agent when another agent edits a file it has read ("file touch notifications", optimistic, no locks); optional worktrees with "worktree managers" integrating. Interrupting the coordinator doesn't stop workers. | Neutral (Oxgraft isolates writers in worktrees instead) | [README](https://github.com/1jehuang/jcode/blob/v1.5.0/README.md#swarm), [SWARM_ARCHITECTURE.md](https://github.com/1jehuang/jcode/blob/v1.5.0/docs/SWARM_ARCHITECTURE.md) |

## Strengths worth grafting

- **Classify each prompt-cache miss with a cause** (route switch, expiry, system/tools/prefix change, provider
  compaction, daily rollover, plain low read) and flag harness-caused ones; learned tail-gap tolerance for
  implicit-cache providers ([kv_cache_monitor.rs](https://github.com/1jehuang/jcode/blob/v1.5.0/crates/jcode-base/src/kv_cache_monitor.rs)).
  Proposed as GRAFT-0188.
- **Search results trimmed against what the model already saw**, with reads older than the last compaction or
  than the file's mtime counting for less, and structure (enclosing function) on each hit ([agentgrep context](https://github.com/1jehuang/jcode/blob/v1.5.0/crates/jcode-app-core/src/tool/agentgrep/context.rs),
  [HARNESS.md](https://github.com/1jehuang/jcode/blob/v1.5.0/docs/HARNESS.md#token-optimization)). Proposed as GRAFT-0189.
- **Shell risk judged by blast radius, not by command name**: `find -delete`, `shred`, `truncate`, `dd`, `git clean`,
  `chmod -R`, redirects, through wrappers; targets resolved against the workspace, home, credential stores and temp
  ([jcode-command-risk](https://github.com/1jehuang/jcode/blob/v1.5.0/crates/jcode-command-risk/src/lib.rs)). Proposed as GRAFT-0190.
- **A turn end without provider completion evidence is `unknown`, not `normal`** ([TURN_STOP_DIAGNOSTICS.md](https://github.com/1jehuang/jcode/blob/v1.5.0/docs/TURN_STOP_DIAGNOSTICS.md)).
  Oxgraft already treats an Anthropic stream without `message_stop` as an error; no proposal.
- **Soft interrupt**: messages typed during a turn are appended at the next safe point rather than cancelling it
  ([SOFT_INTERRUPT.md](https://github.com/1jehuang/jcode/blob/v1.5.0/docs/SOFT_INTERRUPT.md)). A chat-UX idea for later;
  not proposed now.

## Limitations to avoid

- **Tools run without any human approval by default**; a `pre_tool` hook is the only gate and `ask` can't be answered
  ([HOOKS.md](https://github.com/1jehuang/jcode/blob/v1.5.0/docs/HOOKS.md), [command-risk lib.rs](https://github.com/1jehuang/jcode/blob/v1.5.0/crates/jcode-command-risk/src/lib.rs)).
  Oxgraft asks by default.
- **No OS sandbox for shell commands**, on any platform. Oxgraft fails closed where it can't sandbox.
- **The reflection gate is satisfiable by the same model that chose the command**: any 25-character justification
  passes ([gate.rs](https://github.com/1jehuang/jcode/blob/v1.5.0/crates/jcode-command-risk/src/gate.rs)); the
  crate's docs call it defence in depth, not a sandbox.
- **Self-dev mode lets the agent rebuild and hot-reload the harness binary** that enforces its own gates.
- **Usage telemetry is opt-out** and includes provider OAuth email; transcript sharing is a separate opt-in
  ([TELEMETRY.md](https://github.com/1jehuang/jcode/blob/v1.5.0/TELEMETRY.md)).
- Huge surface (≈100 crates: browser, Gmail, calendar, voice, mobile, cloud) and fast churn; most docs are
  design notes or acceptance logs, so check which describe shipped behaviour.

## Change log of our reviews

| Date | Upstream range | Reviewer | Summary |
|---|---|---|---|
| 2026-12-09 | first review at v1.5.0 | autopilot review agent | Rust, MIT, daemon hosting many sessions, swarm with peer messaging. Daemon-side KV-cache miss classifier with harness-caused causes; agentgrep trims hits against regions the model already saw (scored by recency, compaction and mtime); blast-radius shell risk classifier with absolute deny for home/root/credentials. Limits: no approval prompts, no sandbox, self-dev, opt-out telemetry. Proposed GRAFT-0188 to GRAFT-0190 |

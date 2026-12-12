---
id: kimi-code
repo: MoonshotAI/kimi-code
license: MIT
policy: adapt
last_reviewed: "@moonshot-ai/kimi-code@2.9.1"
status: reviewed
---

# Kimi Code CLI

[MoonshotAI/kimi-code](https://github.com/MoonshotAI/kimi-code) · MIT · policy `adapt` · TypeScript

Moonshot AI's terminal coding agent (`kimi`), the successor of the archived `kimi-cli`. Single-binary TUI, `kimi -p`
print mode, `kimi web`, a desktop app, VS Code and ACP editor integration. Built around an "agent-core-v2" engine with
an ordered chain of permission policies, built-in `coder`/`explore`/`plan` subagents plus `AgentSwarm`, a plugin
marketplace, organisation-managed policy, and remote environments (SSH, Docker, custom launchers).

Reviewed at `@moonshot-ai/kimi-code@2.9.1` (commit `7216a4c`, 2026-12-07) from the README, `docs/en/`, the user
changelog and source where marked **Verified** (policy permits). Links are pinned to that commit because the tag name
contains `/` and `@`.

## By seam

| Seam | What it does | Strength or limitation? | Graft |
|---|---|---|---|
| edit_format | `Edit` (`old_string`/`new_string`, `replace_all`), `Write` (`overwrite`/`append`). Both need a prior `Read` and are refused if the file changed on disk since. | Neutral (Oxgraft has the same, GRAFT-0028) | — |
| context | AGENTS.md; managed `AGENTS.md` and `rules/*.md` (≤64 KB) are **appended at request time and never baked into the saved session**, so edits apply next turn. Plugin prompt contributions capped at 32 KB each and 64 KB per prompt build, overflow skipped with a warning. `Read` pages by characters and estimated tokens and refuses a range that cannot fit instead of truncating it; lossy UTF-16 decoding is flagged on every page. | Strength: explicit budgets for injected instructions. | — |
| approval | Three modes: **Always Ask** (default; statically proven read-only shell commands auto-run), **Ask When Needed** (`/yolo`: auto-approves regular calls but still asks for sensitive files, dangerous commands and plan exit), **Never Ask** (`/auto`: everything auto, including dangerous commands). **Verified** policy chain, first answer wins: managed rule → user deny → dangerous-command ask (**only when interactive**) → auto mode → session approvals → user ask → user allow → sensitive-file ask → git-control-path ask → yolo approve → default tool approve → git-cwd write approve → read-only bash approve → fallback ask. A hard block keeps `Read`/`Write`/`Edit` off secret files in every mode; Grep/Glob filter sensitive files. Exiting Plan mode needs the user in every mode. | Strength: a middle mode that keeps the dangerous-command and secret-file asks. Limitation: user `allow` rules (including trusted project `.kimi-code/local.toml`) sit before the sensitive-file and git-path asks and can suppress them (docs say so). | proposal (`--yes` keeps risk rails) |
| sandbox | None for local runs. "Remote environments" run tools over SSH/Docker/kubectl/custom launchers via an `exec-server`; web tools always run locally. Workspace trust prompt on first open (default "Trust this folder" since 2.x; launch targets of project MCP servers listed). Changelog: symlink escapes blocked for file tools, `fd`/`stty` resolved to absolute paths before trust so a repo cannot plant bare-name executables, and **repository git config blocked from executing commands during background git operations**. | Limitation: no OS isolation; trust prompt defaults to trusting. | (corroborates GRAFT-0125 safe_git) |
| provider | Kimi OAuth or Moonshot key; other compatible providers; subagent model pool (`[secondary_model]`). | Neutral | — |
| tools | Read, Write, Edit, Grep, Glob, ReadMediaFile (images and video), Bash (foreground timeout **moves the command to the background** instead of killing it; stdin closed; SIGTERM→5 s→SIGKILL), WebSearch, FetchURL, TodoList, Agent, AgentSwarm, AskUserQuestion, NotifyUser, Skill, Task*/WaitFor, Cron*. | Strength: timeout→background (also OpenCode V2). | — |
| session | Sessions resumable; `/goal` keeps working toward a stated finish line; scheduled prompts bound to a session (≤50). | Neutral | — |
| extension | **Plugins** (skills, agents, system-prompt text, session-start skill, MCP servers) from the marketplace, a GitHub URL or zip; installed as a managed copy. **Verified:** the "trust level" shown for a plugin (`official`, `curated`, `third-party`, `managed`) is **derived from the install URL host and path and used only for display**; it does not change what the plugin may do. Org-managed plugins shadow user ones and cannot be disabled. MCP: `/mcp-config` lets the agent add/edit/authenticate servers conversationally; project `.kimi-code/mcp.json` only after workspace trust; headless runs never enable untrusted project servers; **MCP tool calls are auto-approved in Ask When Needed mode**. Hooks gate tool calls. | Strength: provenance shown at install. Limitation: trust label is not enforcement; MCP auto-approved in yolo. | — |
| delegation | `Agent` (foreground or background; partial text returned marked incomplete on stop/timeout/failure; 2 h default timeout) and `AgentSwarm` (template × items, up to 128 subagents, ramp 5 then +1 every 700 ms, uncapped concurrency by default). Custom agents have `tools`/`disallowedTools` re-checked before execution and a `subagents` allowlist; **built-in subagents cannot dispatch further, so chains terminate** unless opted in. "Always allow" approvals of the parent **propagate to subagents**. Project agent files with `override: true` can replace the main system prompt (docs warn). | Strength: bounded delegation by default. Limitation: repo-supplied agent files can replace the system prompt. | — |

## Strengths worth grafting

- **A middle autonomy mode that still asks for the dangerous things**: `/yolo` auto-approves ordinary calls but keeps
  the dangerous-command, sensitive-file and plan-exit asks; only `/auto` drops them.
  [interaction.md](https://github.com/MoonshotAI/kimi-code/blob/7216a4ce554d24dc36c6584ff3a763d11369764c/docs/en/guides/interaction.md#the-three-permission-modes),
  **Verified** chain in [permissionPolicyService.ts](https://github.com/MoonshotAI/kimi-code/blob/7216a4ce554d24dc36c6584ff3a763d11369764c/packages/agent-core-v2/src/agent/permissionPolicy/permissionPolicyService.ts).
- **Delegation terminates by default**: built-in subagents have no delegation allowlist, so they cannot spawn further;
  deeper chains need an explicit `subagents` list.
  [agents.md](https://github.com/MoonshotAI/kimi-code/blob/7216a4ce554d24dc36c6584ff3a763d11369764c/docs/en/customization/agents.md)
- **Injected instruction budgets**: plugin prompt text ≤32 KB each and ≤64 KB per build; managed rules ≤64 KB and
  appended per request rather than saved into the session.
  [plugins.md](https://github.com/MoonshotAI/kimi-code/blob/7216a4ce554d24dc36c6584ff3a763d11369764c/docs/en/customization/plugins.md),
  [config-files.md](https://github.com/MoonshotAI/kimi-code/blob/7216a4ce554d24dc36c6584ff3a763d11369764c/docs/en/configuration/config-files.md#organization-managed-policy)
- **Show where a plugin came from at install time** (official/curated/third-party/managed from the source URL).
  **Verified** in [plugin-source-label.ts](https://github.com/MoonshotAI/kimi-code/blob/7216a4ce554d24dc36c6584ff3a763d11369764c/apps/kimi-code/src/tui/utils/plugin-source-label.ts).
- **Untrusted-workspace hardening learned from bugs**: list project MCP launch targets in the trust prompt; resolve
  helper binaries to absolute paths before trust; stop repository git config from running commands in background git
  operations; block symlink escapes.
  [changelog.md](https://github.com/MoonshotAI/kimi-code/blob/7216a4ce554d24dc36c6584ff3a763d11369764c/docs/en/release-notes/changelog.md)
- **`Read` refuses a range that cannot fit** and suggests one that does, instead of returning a silently cut page.
  [tools.md](https://github.com/MoonshotAI/kimi-code/blob/7216a4ce554d24dc36c6584ff3a763d11369764c/docs/en/reference/tools.md#file-tools)

## Limitations to avoid

- The plugin "trust level" is a display label derived from the URL; a `third-party` plugin gets the same powers
  (skills, system-prompt text, MCP servers that start by default) as an official one. **Verified**: only TUI files use
  `pluginTrustLabel`.
- In non-interactive runs the dangerous-command ask policy is not instantiated (`bootstrap.args.nonInteractive`), so
  `kimi -p --yolo` runs `rm -rf`-class commands that the interactive Ask When Needed mode would ask about (inferred
  from the chain order; not run by us). **Verified** in
  [permissionPolicyService.ts](https://github.com/MoonshotAI/kimi-code/blob/7216a4ce554d24dc36c6584ff3a763d11369764c/packages/agent-core-v2/src/agent/permissionPolicy/permissionPolicyService.ts).
- A trusted project's `allow` rules can suppress the sensitive-file and git-control-path asks (documented in
  [config-files.md](https://github.com/MoonshotAI/kimi-code/blob/7216a4ce554d24dc36c6584ff3a763d11369764c/docs/en/configuration/config-files.md#workspace-trust)).
- MCP tool calls are auto-approved in Ask When Needed mode
  ([mcp.md](https://github.com/MoonshotAI/kimi-code/blob/7216a4ce554d24dc36c6584ff3a763d11369764c/docs/en/customization/mcp.md#security)).
- The workspace trust prompt defaults to "Trust this folder" (changelog 2.x), reversing the earlier default-decline.
- No OS sandbox for local tool execution.
- A project agent file with `override: true` replaces the main agent's whole system prompt; a cloned repo can do this.
- `AgentSwarm` concurrency is uncapped by default (ramps 5 + 1 every 700 ms up to 128).

## Change log of our reviews

| Date | Upstream range | Reviewer | Summary |
|---|---|---|---|
| 2026-12-08 | first review at @moonshot-ai/kimi-code@2.9.1 | autopilot review agent | Verified 15-step permission policy chain (dangerous-command ask skipped when non-interactive), plugin trust label is display-only, three autonomy modes with a middle mode that keeps dangerous/sensitive asks, terminating delegation, injected-instruction budgets, timeout→background shell. No local sandbox; trust prompt defaults to trust |

---
id: crush
repo: charmbracelet/crush
license: FSL-1.1-MIT
policy: clean-room
last_reviewed: "v0.105.0"
status: reviewed
---

# Crush

[charmbracelet/crush](https://github.com/charmbracelet/crush) · NOASSERTION · policy `clean-room`

> GitHub reports no standard SPDX license; treat as source-available until checked.

Reviewed at `v0.105.0` from upstream docs, README and commit subjects only (clean-room: no source opened). Nothing here is **Verified** against source; behaviour claims are what the docs or commit subjects say.

> License is FSL-1.1-MIT (source-available; Competing Use excluded; each version becomes MIT after two years). Oxgraft is a competing agent: clean-room only, README and docs read, no source.

> v0.102.0 → v0.105.0 (316 commits, most of them TUI layout fixes). Commit bodies are empty, so security fixes are known only by their subjects. The README was cut down and the docs moved into a structured `docs/` tree (configuration, integrations, plugins, providers, server).

Sources: [https://github.com/charmbracelet/crush/blob/v0.105.0](https://github.com/charmbracelet/crush/blob/v0.105.0) (README, docs, commit subjects).

## By seam

| Seam | What it does | Strength or limitation? | Source |
|---|---|---|---|
| edit_format | Coder prompt now lists only the edit tools that are enabled | Minor | [82af1d6](https://github.com/charmbracelet/crush/commit/82af1d656f7ad9cbee4f899c1a7bcf79f085f1aa) |
| context | Resuming after compaction keeps the original request; messages that arrive mid-turn are framed so the model acts on them; optional **prompt-cache warming** sends a keep-alive request when a tool has run for `cache-warming-interval` s (default 240, off by default) | Strength: cache warming is a cost idea for long tool runs | [d7cbe0f](https://github.com/charmbracelet/crush/commit/d7cbe0f28696f0f4c08f8f9913e44f35d4a448a1), [0fe8c37](https://github.com/charmbracelet/crush/commit/0fe8c376c9f17fa406aeb8199c0b8450aacf7c37), [1bdb160](https://github.com/charmbracelet/crush/commit/1bdb16082ebb266e8be079ac612b16e2794cd89e), [options](https://github.com/charmbracelet/crush/blob/v0.105.0/docs/configuration/05-options.md) |
| approval | `allowed_tools`; `disabled_tools` hides a tool entirely (deny wins); `safe_commands` match exact lines only; built-in dangerous list (`curl`, `ssh`, `sudo`, package managers) always asks, refused in `-y`, allowed only with `-yy`; `default-mode` normal/yolo/sysadmin/plan. Block list now judges the command **behind `env` and other wrappers**. Warns about the permission mode a project really runs in | Strength: exact-line safe list, wrapper-aware block list | [permissions](https://github.com/charmbracelet/crush/blob/v0.105.0/docs/configuration/03-permissions.md), [230171d](https://github.com/charmbracelet/crush/commit/230171d4f97d9f050ad376ed8034f889fbaf5fc0), [dd81dd1](https://github.com/charmbracelet/crush/commit/dd81dd1ce5ca1c24526127a0aaa01377c3fe60de), [56a64e4](https://github.com/charmbracelet/crush/commit/56a64e41bace4425d8989bf54d1962dd750eeed8) |
| sandbox | No OS sandbox. v0.105.0 security fixes: repo git config can no longer run programs in Crush's own unprompted git commands; symlinks resolved before the in-project check; grep patterns can't be read as ripgrep options; LSP server-pushed edits refused and renames kept inside the project; `crush server` no longer leaks the environment | Limitation (no sandbox) but a useful list of escape routes to test | [e594ced](https://github.com/charmbracelet/crush/commit/e594ced59cb3223b7e7ee2f6fd4cf3e02ecfa477), [3b9296c](https://github.com/charmbracelet/crush/commit/3b9296cf6e17535a9e0d5f00353129de544b0615), [b47b676](https://github.com/charmbracelet/crush/commit/b47b6761e03d29fe3d2e58dfa356eb8ba9128364), [c0a1e36](https://github.com/charmbracelet/crush/commit/c0a1e36a6f6838fbab31c3e040a9021d32877709), [e596bad](https://github.com/charmbracelet/crush/commit/e596bad90522445cbf473fae3d4baa0bfc9a9fb3) |
| provider | Provider plugins (Bash, incl. OAuth); `request-timeout` is an inactivity timeout between tokens, first token gets at least 5 min; OAuth sign-ins survive restarts; each session keeps its own model when another switches; model/reasoning changeable during a run | Strength: per-session model isolation | [providers plugin](https://github.com/charmbracelet/crush/blob/v0.105.0/docs/plugins/02-providers.md), [e6ce4a4](https://github.com/charmbracelet/crush/commit/e6ce4a44f288dcd4203129cdeee2e1ecfa580969), [options](https://github.com/charmbracelet/crush/blob/v0.105.0/docs/configuration/05-options.md) |
| tools | **Custom tools** declared in config/plugins (`tool add NAME --param … --command …`): params reach the command as shell variables (data, not code) and as JSON on stdin; non-zero exit is an error; 60 s timeout; ask like MCP unless `--skip-permission`; not given to read-only helper agents. Background jobs reported back to the agent when they finish, listed per session, output capped, `job_output` waits stop after 2 min; MCP output and `read_mcp_resource` capped; MCP tool names sanitized to `mcp__<server>__<tool>` and, when cleaned or cut to 64 chars, suffixed with a short hash | Strength: declarative shell tools; collision-free MCP names | [tool plugins](https://github.com/charmbracelet/crush/blob/v0.105.0/docs/plugins/03-tools.md), [tool reference](https://github.com/charmbracelet/crush/blob/v0.105.0/docs/plugins/05-tool-reference.md), [3141f4f](https://github.com/charmbracelet/crush/commit/3141f4fcb66aae1bf184e5b50bf5ed82c4d757f9), [2b99713](https://github.com/charmbracelet/crush/commit/2b99713684cd41b961c9006d413a4e156f44e3f5), [hooks execution](https://github.com/charmbracelet/crush/blob/v0.105.0/docs/integrations/hooks/02-execution.md) |
| session | Child sessions deleted with their parent; `--clean` starts with no config (keeps provider logins); client/server mode with shared workspaces keyed by `--cwd`; program resume protocol (OSC 7577) | — | [sessions](https://github.com/charmbracelet/crush/blob/v0.105.0/docs/advanced/01-sessions.md), [842f3a4](https://github.com/charmbracelet/crush/commit/842f3a493f387cb7983136472f7fdbe1cdb9a623), [9bce86a](https://github.com/charmbracelet/crush/commit/9bce86aa992c131253a2c290260637d5ca09e8e1) |
| extension | **Plugins**: every `*.sh` in `~/.config/crush/plugins/` and the project's `.crush/plugins/` runs at startup; `crush plugin install owner/repo[@ref]` records the commit; nothing is signed, sandboxed or prompted. 13 Claude Code-compatible hook events (PreCompact can block); hook timeout or missing interpreter = "no opinion" | Limitation: project plugins and config are executable at load | [plugins](https://github.com/charmbracelet/crush/blob/v0.105.0/docs/plugins/01-index.md), [config security](https://github.com/charmbracelet/crush/blob/v0.105.0/docs/configuration/01-index.md), [hooks execution](https://github.com/charmbracelet/crush/blob/v0.105.0/docs/integrations/hooks/02-execution.md) |
| delegation | `subagents false` removes all agent tools; web-fetch subagent now asks for permission like its parent and no longer sees disabled tools; local `crush run` uses blocking delegation | Strength: fixed a permission bypass via the fetch subagent | [dd6ea82](https://github.com/charmbracelet/crush/commit/dd6ea82f6865c8e77f9dff9b4ebd990955a6d4af), [bbd86b4](https://github.com/charmbracelet/crush/commit/bbd86b427c56a4122ccb5cb1917e4328334de3cf) |

## Strengths worth grafting

- Read-only bash auto-runs only when the whole command parses as inert (no redirection, substitution, pipeline, assignment or mutating argument) (README)
- Claude Code-compatible hooks with first-deny-wins (docs/hooks)
- MCP channels that push CI/webhook events into a session
- Own git calls neutralise the repository's git config so a planted `.git/config` (fsmonitor, pager, external diff) can't run programs without a prompt ([e594ced](https://github.com/charmbracelet/crush/commit/e594ced59cb3223b7e7ee2f6fd4cf3e02ecfa477))
- Dangerous-command list judged on the command behind `env` and other wrappers ([230171d](https://github.com/charmbracelet/crush/commit/230171d4f97d9f050ad376ed8034f889fbaf5fc0))
- MCP tool names that are cleaned or shortened get a hash suffix, so two tools never collapse onto one name ([hooks execution](https://github.com/charmbracelet/crush/blob/v0.105.0/docs/integrations/hooks/02-execution.md), [2b99713](https://github.com/charmbracelet/crush/commit/2b99713684cd41b961c9006d413a4e156f44e3f5))
- Declarative shell-backed custom tools with parameters passed as data, prompting by default ([tool plugins](https://github.com/charmbracelet/crush/blob/v0.105.0/docs/plugins/03-tools.md))
- Agent is told when a background job finishes instead of having to poll ([3141f4f](https://github.com/charmbracelet/crush/commit/3141f4fcb66aae1bf184e5b50bf5ed82c4d757f9))
- Optional prompt-cache warming during long tool calls ([options](https://github.com/charmbracelet/crush/blob/v0.105.0/docs/configuration/05-options.md))
- `safe_commands` match exact command lines only; extra flags ask again ([permissions](https://github.com/charmbracelet/crush/blob/v0.105.0/docs/configuration/03-permissions.md))

## Limitations to avoid

- Hooks do not fire inside subagents (policy bypass via task); still true at v0.105.0 ("tool and turn events only fire for the top-level agent", [hooks execution](https://github.com/charmbracelet/crush/blob/v0.105.0/docs/integrations/hooks/02-execution.md))
- Config is executable at load time ($(...) in crush.json, crushrc), project configs included ([config security](https://github.com/charmbracelet/crush/blob/v0.105.0/docs/configuration/01-index.md))
- `--yolo` on a shared serve workspace is first-client-wins
- Project plugins: every `.crush/plugins/*.sh` in a cloned repository runs with the user's privileges at startup, with no prompt or trust check, and a plugin tool can declare `--skip-permission true` itself ([plugins](https://github.com/charmbracelet/crush/blob/v0.105.0/docs/plugins/01-index.md), [tool reference](https://github.com/charmbracelet/crush/blob/v0.105.0/docs/plugins/05-tool-reference.md)). Testable: opening an untrusted workspace runs no workspace-supplied code and no workspace-declared tool skips approval.
- Hook timeouts and missing interpreters are "no opinion": a PreToolUse guard that hangs lets the call through ([hooks execution](https://github.com/charmbracelet/crush/blob/v0.105.0/docs/integrations/hooks/02-execution.md))
- Before v0.105.0 the web-fetch subagent approved every request and saw disabled tools; block list missed `env`-wrapped commands; repo git config could run programs; grep patterns could become ripgrep options. Each is a regression test worth having ([dd6ea82](https://github.com/charmbracelet/crush/commit/dd6ea82f6865c8e77f9dff9b4ebd990955a6d4af), [230171d](https://github.com/charmbracelet/crush/commit/230171d4f97d9f050ad376ed8034f889fbaf5fc0), [e594ced](https://github.com/charmbracelet/crush/commit/e594ced59cb3223b7e7ee2f6fd4cf3e02ecfa477), [b47b676](https://github.com/charmbracelet/crush/commit/b47b6761e03d29fe3d2e58dfa356eb8ba9128364))
- Security fixes ship with empty commit bodies and no advisories, so their scope can't be checked without reading source

## Change log of our reviews

| Date | Upstream range | Reviewer | Summary |
|---|---|---|---|
| 2026-11-25 | first review at v0.102.0 | research agent for the Oxgraft build session | FSL-1.1-MIT (clean-room only); inert-command auto-allow, first-deny-wins hooks; hooks skip subagents, executable config |
| 2026-12-08 | v0.102.0 → v0.105.0 (docs, README, commit subjects only) | autopilot review agent | security batch (repo git config, wrapper-aware block list, symlinks, rg option injection, LSP edits, fetch-subagent approvals); custom tools and provider plugins; background-job completion reports; cache warming; MCP name hashing; project plugins run unprompted |

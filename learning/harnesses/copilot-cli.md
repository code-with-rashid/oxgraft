---
id: copilot-cli
repo: github/copilot-cli
license: proprietary
policy: reference
last_reviewed: "v1.0.129"
status: partial
---

# GitHub Copilot CLI

[github/copilot-cli](https://github.com/github/copilot-cli) · closed source ("GitHub Copilot CLI License": run and
redistribute unmodified copies) · policy `reference`

GitHub's terminal coding agent (`copilot`; npm `@github/copilot`, Homebrew, WinGet), "powered by the same agentic
harness as GitHub's Copilot coding agent". Needs a Copilot subscription; ships GitHub's MCP server by default, also
runs as an ACP server (`--acp`), in prompt mode (`-p`) and as an SDK host. The repo holds the README, `changelog.md`,
an install script, a container image and the issue tracker; no source. Very active: 610 tags, 0.0.328 (2025-09-26)
to 1.0.124 (2026-12-09), near-daily releases, plus `-N` prerelease tags.

First review at `v1.0.124` (2026-12-10) from the README, LICENSE and `changelog.md` only (searched across all
releases, read in full for 1.0.122–1.0.124). docs.github.com was not read. Everything below is the vendor's
**claim**; nothing was run. Partial: Copilot Fusion/Auto tiers, `/chronicle`, extensions/canvases, remote and
hosted sessions not reviewed.

Changelog (pinned to the commit that adds the 1.0.124 entry; the `v1.0.124` tag points one commit earlier):
https://github.com/github/copilot-cli/blob/10bd9d3b484fb6b27ebe403952f59c9510c288c2/changelog.md (below: CL, with
the release).

Update to `v1.0.129` (2026-12-22): `changelog.md` entries 1.0.125–1.0.129 read in full at
[49a60cb](https://github.com/github/copilot-cli/blob/49a60cb4d6059c23a7b1d78e3a436dda4abc21b3/changelog.md) (below: CL2, with the release). Still changelog only, all claims.

## By seam

| Seam | What it does | Strength or limitation? | Source |
|---|---|---|---|
| edit_format | Built-in file edit/create tools, reviewable in a connected IDE (empty-file/clear-all edits included). Format not documented in the changelog. | ? | CL 1.0.123 |
| context | Background compaction (its credits counted even if the session closes first); a skill prompt budget with a warning naming `SKILL_CHAR_BUDGET` when skill info is cut; **shell output condensed before the model sees it**: progress lines redrawn in place reduced to their final state, cargo/pytest progress dropped while test output, distinct warnings and tracebacks kept, Go panic stacks grouped by creation site with the blocked frames kept. | Strength (output condensing, budget warning) | CL 1.0.106, 1.0.107, 1.0.123, 1.0.124 |
| approval | Manual approval, **Assisted Permissions** (a "permission judge" model decides confirmations; guided by `assistedApprovalInstructions`; managed policy can disable it), Autopilot (autonomous continuation). The timeline records **who decided each permission**: you, Assisted Permissions, policy or "unattended fallback". Repeated automatic denials in Autopilot no longer stall unrelated requests (1.0.124). `preToolUse` hooks can deny and modify arguments. | Strength (decider recorded); LLM gate without published accuracy | CL 0.0.396, 0.0.400, 1.0.94, 1.0.96, 1.0.101, 1.0.124 |
| sandbox | **OS-level shell sandbox** with user filesystem rules per OS (`sandbox.userPolicy.filesystem.platforms`, `/sandbox` editor), network `allowedHosts`/`blockedHosts` through a proxy, `--sandbox`/`--no-sandbox` per session; `web_fetch` follows the sandbox network policy; locally spawned MCP servers can run inside it; built-in file edits follow the policy "best-effort" (labelled "sandbox policy", not "sandboxed") and can bypass it on approval; one-time bypass prompts when the host allows `sandbox.allowBypass`; folder grants mid-turn. | Strength (scope); limitation (edits not OS-confined, bypass by approval) | CL 1.0.60, 1.0.64, 1.0.68–1.0.70, 1.0.124 |
| provider | Copilot-hosted models only (subscription, PAT with "Copilot Requests"); Auto and Fusion tiers; reasoning effort per model with a warning when unsupported. | Neutral | README; CL 1.0.124 |
| tools | shell (background/detached, exit code reported later), view, grep/glob (searched folders shown; sandbox-blocked vs. missing distinguished), web_fetch, SQL over a session database, GitHub MCP, Computer Use (macOS, now Linux), opt-in programmatic tool calling; cancelling a command **kills the whole process tree**; an MCP call that keeps sending progress is cancelled at 10× its timeout. | Strength (process-tree cancel, MCP progress ceiling) | CL 1.0.57, 1.0.115, 1.0.123, 1.0.124 |
| session | `/rewind` of conversation and/or files, including files changed by shell commands (after `cd`/`pushd`) and through symlinks; reports files it cannot restore past a capture limit; `/undo`; resume, session search, `/share` exports; `copilot -p` shows refusals and failed tool calls. | Strength (rewind covers shell changes) | CL 1.0.111–1.0.123 |
| extension | Plugins and marketplaces, skills, custom agents, hooks (`preToolUse`, `agentStop`, `subagentStop`, session lifecycle, startup prompt hooks), extensions with launch approval (built-in and trusted ones auto-launch since 1.0.124), MCP with OAuth; subprocesses get `COPILOT_CLI=1` so git hooks can skip prompts. | Neutral | CL 0.0.401, 0.0.421, 0.0.422, 1.0.124 |
| delegation | Subagents (foreground/background, `/tasks`), `/fleet` parallel work, `/move` into a worktree preserving in-progress merges, remote/cloud sessions. | Neutral | CL 1.0.116, 1.0.122 |

Changes in 1.0.125–1.0.129:

| Seam | What it does | Strength or limitation? | Source |
|---|---|---|---|
| sandbox | Sandboxed processes **can no longer reach the host SSH agent** and get a private temp dir on Linux/macOS; on macOS the most restrictive rule wins when several policy paths name the same file; a blocked host is named instead of a bare proxy 403; `GH_CONFIG_DIR` always isolated, and on Windows hosts that cannot enforce `deniedPaths` launching from `%USERPROFILE%` fails closed; **Computer Use is off when MCP sandboxing is on** unless `sandbox.computerUseBypass` | Strength (fail closed, names the blocked host) | CL2 1.0.126, 1.0.129 |
| approval | PowerShell commands with ambiguous quoting/parsing go to review instead of being auto-approved read-only; Assisted Permissions asks before deleting a remote branch or tag it can't show is recoverable, and no longer treats approval to list files outside allowed dirs as approval to delete them; `--yolo` stays off when a required managed-settings refresh fails; approving a tool for the session dismisses other pending prompts it covers; plan mode blocks `sed -i` more consistently; folder grants can be saved per repository (`/add-dir --save`, `/remove-dir`) | Strength (ambiguous parse → ask); limitation (model judge keeps needing scope fixes) | CL2 1.0.125–1.0.129 |
| extension | **MCP servers from repository plugins and project agents can no longer read the user's stored MCP secrets** (1.0.125); project skills and MCP from `.copilot/` load only in trusted workspaces; stalled MCP calls, sign-ins and token refreshes time out; an MCP config pointing at an idle named pipe or device no longer hangs or exhausts memory; Agent Plugins 1.1 (portable hooks and skills) | Strength (secrets scoped to who configured the server) | CL2 1.0.125, 1.0.126, 1.0.128, 1.0.129 |
| context | Repeated automatic compaction that frees nothing is stopped; malformed `settings.json` is an error that ends non-interactive runs instead of being ignored | Strength | CL2 1.0.128, 1.0.129 |
| provider | BYOK Anthropic-compatible providers (DeepSeek) with thinking no longer fail with 400 on the turn a background command's completion starts (thinking blocks now passed back); retired models switch to an available one | Strength (round-trip thinking blocks) | CL2 1.0.128, 1.0.129 |

## Strengths worth grafting

- **Condense known command output before it reaches the model**: in-place progress lines collapsed to the final
  frame; build/test progress dropped, results, warnings and tracebacks kept; repeated stack traces grouped
  ([CL 1.0.107, 1.0.123, 1.0.124](https://github.com/github/copilot-cli/blob/10bd9d3b484fb6b27ebe403952f59c9510c288c2/changelog.md)).
  Oxgraft bounds and saves long output (GRAFT-0129, 0152) but does not condense it. Not proposed yet: needs a
  measurement of how much of Oxgraft's tool-output tokens are progress noise; "reference" policy, behaviour only.
- **Per-OS filesystem rules in one sandbox config** and `web_fetch` obeying the sandbox network policy; check
  whether Oxgraft's `web_fetch` follows the `sandbox_network` allowlist (GRAFT-0174); not checked here.
- **Cancel kills the process tree**, also for background-promoted shells (Oxgraft: process group, GRAFT-0211).
- Already in Oxgraft: who decided each approval (GRAFT-0158), pre-tool hooks (0018, 0184), rewind (0046).

- (v1.0.129) **Scope stored MCP secrets to servers the user configured**: servers brought in by a repository's plugins
  or project agents don't get them ([CL2 1.0.125](https://github.com/github/copilot-cli/blob/49a60cb4d6059c23a7b1d78e3a436dda4abc21b3/changelog.md)). Oxgraft starts stdio servers with an allowlisted environment
  (GRAFT-0135) and gates repository config on trust (0019, 0118); whether a trusted repo's `.mcp.json` can name a
  user-level secret is worth one test. Not proposed: no evidence of a gap yet.
- (v1.0.129) **Ambiguous shell parsing is never "read-only"**: a PowerShell line Copilot can't parse cleanly goes to
  review ([CL2 1.0.129](https://github.com/github/copilot-cli/blob/49a60cb4d6059c23a7b1d78e3a436dda4abc21b3/changelog.md)). Oxgraft's inert-command auto-allow (GRAFT-0047) should keep failing closed on parse
  doubt; already its rule for POSIX.
- (v1.0.129) **Malformed config fails a headless run** instead of being ignored ([CL2 1.0.129](https://github.com/github/copilot-cli/blob/49a60cb4d6059c23a7b1d78e3a436dda4abc21b3/changelog.md)).
- Already in Oxgraft: sandbox blocks the SSH agent socket (no unix sockets, `sandbox.rs`), MCP call timeouts
  (`mcp.rs`), compaction thrash stop (GRAFT-0119), thinking-block round trip (append-only history).

## Limitations to avoid

- **File edits are not OS-confined**: built-in edits follow the sandbox policy "on a best-effort basis" and can
  bypass it on approval (CL 1.0.69).
- **Model-judged approvals** (Assisted Permissions) with no published accuracy; repeated automatic denials once
  stalled Autopilot (fixed 1.0.124).
- **Copilot models only**, subscription required; closed source, so nothing here is verifiable from code.
- **Release noise**: hundreds of near-daily releases with UI fixes and safety changes mixed in one list.

- (v1.0.129) **Model-judged approvals keep needing scope fixes**: list-approval treated as delete-approval (1.0.125),
  ambiguous PowerShell treated as read-only (1.0.129), second prompts for outside-workspace paths (1.0.128)
  ([CL2](https://github.com/github/copilot-cli/blob/49a60cb4d6059c23a7b1d78e3a436dda4abc21b3/changelog.md)).
- (v1.0.125) **Repository-supplied MCP servers could read the user's stored MCP secrets** until 1.0.125
  ([CL2 1.0.125](https://github.com/github/copilot-cli/blob/49a60cb4d6059c23a7b1d78e3a436dda4abc21b3/changelog.md)): secrets must be bound to the config layer that declared them.

## Change log of our reviews

| Date | Upstream range | Reviewer | Summary |
|---|---|---|---|
| 2026-12-10 | first review at v1.0.124 (changelog only) | discovery triage agent | Closed-source GitHub terminal agent. README, LICENSE and changelog.md (no docs site, no source). Assisted Permissions model judge with the decider recorded; OS shell sandbox with per-OS filesystem rules and host lists; shell output condensing (progress, test noise, Go panics); rewind covering shell changes; process-tree cancel. No graft proposed |
| 2026-12-22 | v1.0.124 → v1.0.129 (changelog only) | watch round reviewer | Security fixes: repo plugin MCP servers lost access to stored MCP secrets; sandbox blocks the SSH agent and gives a private tmp; ambiguous PowerShell goes to review; Computer Use off under MCP sandboxing; `--yolo` stays off when managed policy fails to load; malformed settings fail headless runs. Oxgraft already covers most; no graft proposed |

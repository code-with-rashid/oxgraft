---
id: roo-code
repo: RooCodeInc/Roo-Code
license: Apache-2.0
policy: adapt
last_reviewed: "v3.54.0"
status: reviewed
---

# Roo Code

[RooCodeInc/Roo-Code](https://github.com/RooCodeInc/Roo-Code) · Apache-2.0 · policy `adapt`

> Archived upstream (checked 2026-11-24). Keep for history; do not expect releases.

A VS Code extension (with a small CLI under `apps/cli`) forked from Cline, best known for **modes**: Code, Architect,
Ask, Debug, Orchestrator ("Boomerang") and user-defined custom modes, each with its own role prompt, tool groups and
sticky model. The extension was shut down on 2026-05-15; `v3.54.0` is the final release, which removed cloud,
telemetry, MDM and the marketplace, and the README points users to ZooCode (a community fork) and Cline
([README](https://github.com/RooCodeInc/Roo-Code/blob/v3.54.0/README.md),
[CHANGELOG 3.54.0](https://github.com/RooCodeInc/Roo-Code/blob/v3.54.0/CHANGELOG.md)). Kilo Code started as a fork of
Roo Code, so several ideas below already reached Oxgraft through other donors.

First review at `v3.54.0` (2026-12-10) from the docs under `apps/docs/docs` and the changelog, plus two short source
files where marked **Verified** (policy `adapt`).

Sources: [docs at v3.54.0](https://github.com/RooCodeInc/Roo-Code/tree/v3.54.0/apps/docs/docs).

## By seam

| Seam | What it does | Strength or limitation? | Graft |
|---|---|---|---|
| edit_format | `apply_diff`: one or more `SEARCH`/`REPLACE` blocks, each with a mandatory `:start_line:` hint; the block is found by Levenshtein similarity on normalized text, searched middle-out from the hint within a buffer, accepted above a confidence threshold (typically 0.8–1.0). Also `write_to_file`, `search_replace`, `edit`, `apply_patch` ([apply-diff.md](https://github.com/RooCodeInc/Roo-Code/blob/v3.54.0/apps/docs/docs/advanced-usage/available-tools/apply-diff.md)) | Strength: line hints disambiguate repeated blocks. Limitation: the docs say fuzzy matching "might occasionally select incorrect locations" | Oxgraft's search/replace edits: GRAFT-0001 |
| context | Mode role prompt first, custom instructions last; `.roo/rules/` and `.roo/rules-{slug}/` per mode, `AGENTS.md`. "Intelligent context condensing" summarizes earlier turns, on by default at a threshold slider (default 100 %), with a custom prompt, a manual button, and before/after token counts and cost shown ([intelligent-context-condensing.mdx](https://github.com/RooCodeInc/Roo-Code/blob/v3.54.0/apps/docs/docs/features/intelligent-context-condensing.mdx)). Truncated command output is saved as an artifact readable with `read_command_output` (byte offset, limit, case-insensitive search; [read-command-output.md](https://github.com/RooCodeInc/Roo-Code/blob/v3.54.0/apps/docs/docs/advanced-usage/available-tools/read-command-output.md)) | Strength: condensing is visible and auditable | Offloaded tool output: GRAFT-0152 |
| approval | Per-category auto-approve toggles (read, edit, execute, browser, MCP, mode switch, subtasks, follow-up answers) behind one master switch; outside-workspace reads/writes and protected files need separate flags; MCP tools need the global and per-tool "always allow". Commands: allowed and denied prefix lists, **longest prefix wins** and a deny wins only when it is equally or more specific; even an allowed prefix is not auto-approved when the command holds dangerous substitutions (`${var@P}`, zsh `=(...)`, `e:` glob qualifiers) ([auto-approving-actions.mdx](https://github.com/RooCodeInc/Roo-Code/blob/v3.54.0/apps/docs/docs/features/auto-approving-actions.mdx)). Write protection of agent config: `.rooignore`, `.roomodes`, `.roorules*`, `.clinerules*`, `.roo/**`, `.vscode/**`, `*.code-workspace`, `AGENTS.md`, `AGENT.md` (**Verified**, [RooProtectedController.ts](https://github.com/RooCodeInc/Roo-Code/blob/v3.54.0/src/core/protect/RooProtectedController.ts)) | Strength: substitution guard, agent config protected. Limitation: a specific allow beats a broader deny | Protected paths: GRAFT-0040, 0127 |
| sandbox | None. `.rooignore` (gitignore syntax) blocks `read_file`, `write_to_file`, `apply_diff`, listings and mentions; for `execute_command` only "a predefined list like `cat` or `grep`" is checked against it ([rooignore.md](https://github.com/RooCodeInc/Roo-Code/blob/v3.54.0/apps/docs/docs/features/rooignore.md)). Terminal sessions get `ROO_ACTIVE` so user scripts can tell an agent is driving (3.51.0) | Limitation: ignore rules are advisory for the shell | — |
| provider | Many providers (Anthropic, OpenAI, Bedrock, Vertex, xAI Responses API, Poe, MiniMax, local); "API configuration profiles" and a sticky model per mode | Neutral | — |
| tools | `read_file` (concurrent reads), `search_files`, `list_files`, `codebase_search` (embeddings index), `execute_command`, `read_command_output`, `ask_followup_question`, `attempt_completion`, `update_todo_list`, `new_task`, `switch_mode`, `use_mcp_tool`, `skill`, `run_slash_command`, `generate_image` | Neutral | — |
| session | Checkpoints in a shadow git repository independent of the project's git, taken before file changes, with diff and restore (files only or files and task); init timeout 10–60 s ([checkpoints.mdx](https://github.com/RooCodeInc/Roo-Code/blob/v3.54.0/apps/docs/docs/features/checkpoints.mdx)). Worktrees UI; message queueing while the agent works | Strength | Shadow-git checkpoints: GRAFT-0046 |
| extension | Custom modes in `.roomodes` (project) or global YAML/JSON with `slug`, `roleDefinition`, `whenToUse`, `customInstructions`, and tool `groups`; the `edit` group can carry a `fileRegex` so a mode may edit only matching files; modes export/import with their rules files ([custom-modes.mdx](https://github.com/RooCodeInc/Roo-Code/blob/v3.54.0/apps/docs/docs/features/custom-modes.mdx)). Skills, slash commands (skills exposed as slash commands, 3.51.0), MCP | Strength: role + tool groups + file scope in one shareable unit | — |
| delegation | Orchestrator ("Boomerang") mode: `new_task` starts a subtask in another mode with its own history; the parent pauses and resumes with only the subtask's `attempt_completion` summary ([boomerang-tasks.mdx](https://github.com/RooCodeInc/Roo-Code/blob/v3.54.0/apps/docs/docs/features/boomerang-tasks.mdx)) | Strength: isolated subtask context | Oxgraft `task` subagents |

## Strengths worth grafting

- **Dangerous-substitution guard on allowlisted commands**: an allowed prefix is not auto-approved when the command
  contains `${var@P}`, here-string subshells, zsh `=(...)` or `e:` glob qualifiers.
  [auto-approving-actions.mdx](https://github.com/RooCodeInc/Roo-Code/blob/v3.54.0/apps/docs/docs/features/auto-approving-actions.mdx).
  Oxgraft's wrapper-aware rules (GRAFT-0117) and hidden-character rails (GRAFT-0157) cover the same ground more
  broadly.
- **Agent config is write-protected by default**, including `AGENTS.md` and editor workspace settings
  (**Verified**, [RooProtectedController.ts](https://github.com/RooCodeInc/Roo-Code/blob/v3.54.0/src/core/protect/RooProtectedController.ts)).
  Already in Oxgraft as protected paths (GRAFT-0040) and the sandbox's read-only agent config (GRAFT-0133).
- **Per-mode edit scope** (`fileRegex` on the `edit` group): a "docs writer" mode that can edit only `*.md`.
  Oxgraft can express this with ordered path rules in a profile; no separate graft.
- **Condensing you can audit**: token counts before and after, the cost of the summary call and the summary itself are
  shown in the transcript.
- **Context poisoning documented as a reason to start fresh**, not to send a "wake-up prompt"
  ([context-poisoning.md](https://github.com/RooCodeInc/Roo-Code/blob/v3.54.0/apps/docs/docs/advanced-usage/context-poisoning.md)).

## Limitations to avoid

- Command lists resolve by **longest prefix**: an allow entry more specific than a deny entry wins (deny `git push`,
  allow `git push --force origin` auto-approves the force push).
  [auto-approving-actions.mdx](https://github.com/RooCodeInc/Roo-Code/blob/v3.54.0/apps/docs/docs/features/auto-approving-actions.mdx).
  Oxgraft: deny always wins.
- `.rooignore` is enforced by file tools, but `execute_command` checks only a fixed list of readers (`cat`, `grep`, …),
  so `python -c 'open(".env").read()'` reads an ignored file.
  [rooignore.md](https://github.com/RooCodeInc/Roo-Code/blob/v3.54.0/apps/docs/docs/features/rooignore.md)
- Protected-path checks fail open: an error while matching a path returns "not protected", and the match is on the
  spelled path (`path.resolve`, no symlink resolution), so whether a symlink to `.roo/` inside the workspace is caught
  depends on the calling tool (**Verified** for the controller only,
  [RooProtectedController.ts](https://github.com/RooCodeInc/Roo-Code/blob/v3.54.0/src/core/protect/RooProtectedController.ts)).
- `fileRegex` limits only the edit tools of a mode; a mode that also has the command group can write any file through
  the shell.
- No sandbox: auto-approved commands run with the user's full rights.
- Fuzzy `apply_diff` can pick the wrong location in ambiguous content (the docs say so).
- Unmaintained since 2026-05-15.

## Change log of our reviews

| Date | Upstream range | Reviewer | Summary |
|---|---|---|---|
| 2026-12-10 | first review at v3.54.0 (final release; docs, changelog, two source files, policy adapt) | watch round agent (iterations 880–884) | Archived VS Code agent. Modes with tool groups and per-mode `fileRegex` edit scope; Orchestrator subtasks returning only a summary; shadow-git checkpoints; auditable condensing; command allow/deny prefixes with longest-prefix-wins (a specific allow beats a broader deny) and a dangerous-substitution guard; `.rooignore` advisory for the shell; protected-path check fails open. No new proposal: the strengths are already in Oxgraft (GRAFT-0040, 0046, 0117, 0133, 0157) |

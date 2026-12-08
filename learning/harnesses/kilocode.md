---
id: kilocode
repo: Kilo-Org/kilocode
license: MIT
policy: adapt
last_reviewed: "v7.8.44"
status: reviewed
---

# Kilo Code

[Kilo-Org/kilocode](https://github.com/Kilo-Org/kilocode) · MIT · policy `adapt`

Reviewed at `v7.8.44` (first review at `v7.8.32`) from upstream docs, changesets, commit log and source where marked **Verified**, policy permitting.
Claims without "Verified" are what the docs say.

> CLI is an OpenCode fork; README says main takes no new features (work moved to a v2 branch).

Sources: [v7.8.32](https://github.com/Kilo-Org/kilocode/blob/v7.8.32) (first review), [v7.8.44](https://github.com/Kilo-Org/kilocode/blob/v7.8.44/) (this review; CLI changelog [packages/opencode/CHANGELOG.md](https://github.com/Kilo-Org/kilocode/blob/v7.8.44/packages/opencode/CHANGELOG.md)). Most v7.8.33–v7.8.44 work is Kilo account, organization policy and Cloud plumbing; the rows below are the harness-relevant part.

## By seam

| Seam | What it does | Strength or limitation? | Source |
|---|---|---|---|
| edit_format | `write` binds the approval to the target's filesystem identity: `inspect` records dev/ino (or "absent") before the prompt; after approval the write opens the file, compares dev/ino on the descriptor and refuses with "changed" if they differ; an absent target is created with `O_EXCL` (`wx`) so a file that appeared meanwhile is not clobbered; a zero inode counts as "no usable identity" and refuses. Edits already commit only if bytes are unchanged (`writeIfUnchanged`). Identity check covers the probe, not the final reopen (comment admits it). **Verified** (#16474) | Strength | [file-mutation.ts](https://github.com/Kilo-Org/kilocode/blob/v7.8.44/packages/core/src/file-mutation.ts), [write.ts](https://github.com/Kilo-Org/kilocode/blob/v7.8.44/packages/core/src/tool/write.ts), [e05e37f](https://github.com/Kilo-Org/kilocode/commit/e05e37f4081e0c1cd289ff8aa9ffdfb1e0a2dace) |
| edit_format | `apply_patch` now puts a `*** Move to:` destination into the edit approval patterns and the mutable-path guard (before, only the source path was approved). **Verified** (#16498) | Strength (fix of a real hole) | [apply_patch.ts](https://github.com/Kilo-Org/kilocode/blob/v7.8.44/packages/opencode/src/tool/apply_patch.ts), [b4b3335](https://github.com/Kilo-Org/kilocode/commit/b4b3335dd9f69f8c77a17716fe3f1209b0bd762c) |
| context | No compaction changes in this range | — | — |
| approval | Still last-match-wins (`findLast`), unknown → ask. New: on macOS, rules for path actions (`read`, `edit`, `external_directory`) match case-insensitively, because the volume does (Windows already did); `.env` read rules (`*.env`, `*.env.*` ask; `*.env.example` allow) now also apply to the explore subagent. **Verified** (#16476) | Strength | [permission.ts](https://github.com/Kilo-Org/kilocode/blob/v7.8.44/packages/core/src/permission.ts), [wildcard.ts](https://github.com/Kilo-Org/kilocode/blob/v7.8.44/packages/core/src/util/wildcard.ts), [078811f](https://github.com/Kilo-Org/kilocode/commit/078811f01bbac98990b2baeb516bb7471465e9fa) |
| approval | Shell readers of env files ask like the read tool: rules generated from the allowlist for `cat/head/tail/less/diff/sort/uniq/cut/jq *.env*`, grep-family after the pattern operand, `tr < .env`, `git show/cat-file/diff/log/blame *.env*`, and `printenv`; delegated agents that cannot prompt get `deny`. Pattern-based, so it is a speed bump not a boundary (`python -c`, `awk` not covered). **Verified** (#16491) | Strength (partial) | [shell-env-files.ts](https://github.com/Kilo-Org/kilocode/blob/v7.8.44/packages/core/src/kilocode/shell-env-files.ts), [40dbdbb](https://github.com/Kilo-Org/kilocode/commit/40dbdbbe7cf67fc9a42f27ff81c4e0c5dd5d7a0b) |
| approval | Approval cards show model-supplied text (commands, paths, tool names, diff file names) in an escaped form: C0/C1 controls, bidi marks/overrides, zero-width and other Default_Ignorable/Format characters become `\x..`/`\u....` escapes, so the text shown is the text run. **Verified** (#16484) | Strength | [display.ts](https://github.com/Kilo-Org/kilocode/blob/v7.8.44/packages/opencode/src/kilocode/skills/display.ts), [permission-dock-utils.ts](https://github.com/Kilo-Org/kilocode/blob/v7.8.44/packages/kilo-vscode/webview-ui/src/components/chat/permission-dock-utils.ts), [8345515](https://github.com/Kilo-Org/kilocode/commit/8345515276ff26af38369fc03a7db28ddbe094cf) |
| approval | Permission rules now apply to workflow tool calls and to subagent types the user did not name (#16499); organization policy can force one-time approvals (no "always") (#16394). Claimed (changeset) | Strength | [CHANGELOG 7.8.36/7.8.43](https://github.com/Kilo-Org/kilocode/blob/v7.8.44/packages/opencode/CHANGELOG.md) |
| sandbox | Unchanged in this range (optional, fails closed, no Windows) | — | [sandboxing.md](https://github.com/Kilo-Org/kilocode/blob/v7.8.44/packages/kilo-docs/pages/getting-started/settings/sandboxing.md) |
| provider | Gemini schema lowering for MCP tools: JSON-Schema type arrays become `anyOf` with `nullable`, a typed node beside `anyOf`/`oneOf` is distributed into each branch, every `array` gets an `items` fallback. Endpoint inputs validated (Azure resource name, Vertex region); missing gateway credential names the env var. **Verified** (#16540, #16480) | Strength | [gemini-schema.ts](https://github.com/Kilo-Org/kilocode/blob/v7.8.44/packages/opencode/src/kilocode/provider/gemini-schema.ts), [01d4669](https://github.com/Kilo-Org/kilocode/commit/01d4669118b57456f2afa6adc7c9500f6e4cecf5), [39f83cf](https://github.com/Kilo-Org/kilocode/commit/39f83cf13400f3f4dff847e7b4e98a0b9e9ad060) |
| tools | Shell call finishes when the foreground process exits even if a descendant keeps stdout/stderr open: exit is tracked separately from pipe close, trailing output is drained with a bound, cleanup is scoped to the command's process group, Windows `taskkill` itself has a 3 s timeout. **Verified** (#16449) | Strength | [shell.ts](https://github.com/Kilo-Org/kilocode/blob/v7.8.44/packages/opencode/src/tool/shell.ts), [spawn-exit.ts](https://github.com/Kilo-Org/kilocode/blob/v7.8.44/packages/core/src/kilocode/spawn-exit.ts), [b2947d7](https://github.com/Kilo-Org/kilocode/commit/b2947d7e56c50e599688d48dad27687254280d18) |
| session | Failed-turn recovery checks cross-process turn ownership, so a second Kilo process on the same data dir does not delete a reply another process is still producing (#16505). Redo boundary fix (#16507). **Verified** (commit message and changed files) | Strength | [session/prompt.ts](https://github.com/Kilo-Org/kilocode/blob/v7.8.44/packages/opencode/src/kilocode/session/prompt.ts), [626e551](https://github.com/Kilo-Org/kilocode/commit/626e5514e060d54cfc263b9e8b91f518de37a50e) |
| extension | Config loading keeps valid settings and reports each skipped value with file and field path instead of failing the file (#16417); MCP `cwd` honoured (#16475). **Verified** (files changed) | Mixed: lenient loading can silently drop a rule the user meant | [config/recover.ts](https://github.com/Kilo-Org/kilocode/blob/v7.8.44/packages/core/src/config/recover.ts), [06ad704](https://github.com/Kilo-Org/kilocode/commit/06ad7042b333c50a5da4c1334f5d1d2b222b4d09) |
| delegation | Explore subagent now gets the env-file ask rules (#16476); a delegated agent that cannot prompt gets `deny` for env-file shell readers (#16491) | Strength | see approval rows |
| headless | `kilo run --auto` still approves everything not explicitly denied; without it, a non-interactive run auto-rejects and exits 1 naming the cause. Claimed (docs) | Mixed | [cli.md](https://github.com/Kilo-Org/kilocode/blob/v7.8.44/packages/kilo-docs/pages/code-with-ai/platforms/cli.md) |

## Strengths worth grafting

- Per-step snapshots in a separate git repo outside the project, project .git untouched (docs: checkpoints.md)
- Optional OS sandbox that fails closed when it cannot be enforced (docs: sandboxing.md)
- Compaction updates the previous summary rather than starting over
- Bind a write approval to the file the user saw: record identity (dev/ino or absent) before asking, re-verify after the answer, create absent targets exclusively. **Verified** ([file-mutation.ts](https://github.com/Kilo-Org/kilocode/blob/v7.8.44/packages/core/src/file-mutation.ts))
- Escape control and invisible (bidi, zero-width, Format) characters in every approval prompt surface. **Verified** ([display.ts](https://github.com/Kilo-Org/kilocode/blob/v7.8.44/packages/opencode/src/kilocode/skills/display.ts))
- Path rules match case-insensitively where the filesystem does (macOS, Windows). **Verified** ([permission.ts](https://github.com/Kilo-Org/kilocode/blob/v7.8.44/packages/core/src/permission.ts))
- Treat `.env.*` variants and shell readers of env files like the read tool, with `.env.example` allowed. **Verified** ([shell-env-files.ts](https://github.com/Kilo-Org/kilocode/blob/v7.8.44/packages/core/src/kilocode/shell-env-files.ts))
- Finish a shell call on foreground exit and keep its output even when a descendant holds the pipe. **Verified** ([b2947d7](https://github.com/Kilo-Org/kilocode/commit/b2947d7e56c50e599688d48dad27687254280d18))
- Lower MCP tool JSON Schemas for Gemini (type arrays, combiners, missing `items`). **Verified** ([gemini-schema.ts](https://github.com/Kilo-Org/kilocode/blob/v7.8.44/packages/opencode/src/kilocode/provider/gemini-schema.ts))
- Cross-process turn ownership so a shared session is not "repaired" under a live writer. **Verified** ([626e551](https://github.com/Kilo-Org/kilocode/commit/626e5514e060d54cfc263b9e8b91f518de37a50e))

## Limitations to avoid

- Last-match-wins permission rules: a trailing catch-all silently overrides earlier allows
- `kilo run --auto` approves everything not explicitly denied
- Sandbox has no Windows support
- Until v7.8.36, an `apply_patch` move was approved for its source path only; the destination escaped approval and path guards ([b4b3335](https://github.com/Kilo-Org/kilocode/commit/b4b3335dd9f69f8c77a17716fe3f1209b0bd762c)). Every path a tool call writes must be in the approval.
- Until v7.8.36, path rules were case-sensitive on macOS, so `.ENV` slipped past a `*.env` rule on a case-insensitive volume ([078811f](https://github.com/Kilo-Org/kilocode/commit/078811f01bbac98990b2baeb516bb7471465e9fa)).
- Env-file shell guards are command-prefix patterns: interpreters (`python -c`, `awk`, `sed -n p`) still print `.env` without the ask ([shell-env-files.ts](https://github.com/Kilo-Org/kilocode/blob/v7.8.44/packages/core/src/kilocode/shell-env-files.ts)). Testable: `awk 1 .env` is not gated.
- The write identity check verifies the descriptor used for the BOM probe, then reopens the path to write; a swap between the two is not caught (stated in a code comment in [file-mutation.ts](https://github.com/Kilo-Org/kilocode/blob/v7.8.44/packages/core/src/file-mutation.ts)).
- Lenient config recovery keeps the valid part of a file and drops invalid values with a warning ([config/recover.ts](https://github.com/Kilo-Org/kilocode/blob/v7.8.44/packages/core/src/config/recover.ts)); for permission rules that means a typo in a `deny` silently weakens policy. Oxgraft should stay strict for safety settings.

## Change log of our reviews

| Date | Upstream range | Reviewer | Summary |
|---|---|---|---|
| 2026-11-25 | first review at v7.8.32 | research agent for the Oxgraft build session | OpenCode fork; fail-closed sandbox, snapshots outside project .git; last-match rules, --auto |
| 2026-12-08 | v7.8.32 → v7.8.44 (12 releases, 394 commits) | autopilot review agent | Mostly Kilo account/organization-policy/Cloud work and autocomplete removal. Harness-relevant: write approvals bound to file identity, apply_patch move destination now approved, case-insensitive path rules on macOS, env-file guards for shell readers and the explore agent, escaped approval text (bidi/zero-width), shell finishes on foreground exit despite held pipes, Gemini schema lowering, cross-process turn ownership, lenient config recovery. Added a By seam table. |

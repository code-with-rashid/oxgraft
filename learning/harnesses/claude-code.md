---
id: claude-code
repo: anthropics/claude-code
license: proprietary
policy: reference
last_reviewed: "v2.1.341"
status: reviewed
---

# Claude Code

[anthropics/claude-code](https://github.com/anthropics/claude-code) · proprietary · policy `reference`

> The public repo holds issues, plugins and the changelog, not the source.

Reviewed at `v2.1.341` from upstream docs and the changelog (and source where marked **Verified**, policy permitting).
Claims without "Verified" are what the docs say.

> Closed source: everything below is from public documentation and the changelog (docs read 2026-11-25; the docs are unversioned). Nothing could be verified against code.

## By seam

| Seam | What it does | Strength or limitation? | Source |
|---|---|---|---|
| edit_format | Exact `old_string`→`new_string`, unique unless `replace_all`; no fuzzy matching. 2.1.339: Edit keeps each line's own ending in mixed CRLF/LF files; 2.1.333: Edit/NotebookEdit refuse UTF-16LE files with an odd byte count instead of dropping a byte; 2.1.334: no curly quotes written for `\u2019`-style escapes | Strength: never edits the wrong place; encoding/line-ending fixes show the failure modes. Limitation: whitespace mismatches fail | [tools-reference](https://code.claude.com/docs/en/tools-reference), [changelog](https://github.com/anthropics/claude-code/blob/v2.1.339/CHANGELOG.md) |
| context | CLAUDE.md, git status snapshot, auto-compact and `/compact`; unknown model ids assumed to have 1M context. 2.1.333: startup git status gives up after 30 s instead of 10 min; 2.1.334: auto-compact point near 400K on most 1M models (rolling out), draft notes no longer kept ahead of the summary; 2.1.335: "Autocompact is thrashing" error names instruction files when they dominate context; 2.1.336: a line says when auto-compaction gives up | Mixed: thrash detection is a strength | [changelog](https://github.com/anthropics/claude-code/blob/v2.1.339/CHANGELOG.md) |
| approval | deny → ask → allow regardless of specificity; modes incl. acceptEdits, dontAsk, bypassPermissions, plan, classifier-based auto; bash rules split compound commands. 2.1.337: `claude -p` ends `is_error: true`, exit 1 when auto mode could not check an action (fail closed headless); 2.1.339: auto mode asks instead of refusing when its check can't run; built-in auto-mode check being replaced by a server-side one. 2.1.340: acceptEdits now asks before every `mv` (headless/background runs in that mode need an allow rule such as `Bash(mv *)`); auto mode blocks MCP browser/simulator actions its check flags even when a rule allows them; auto mode no longer refuses actions a hook rewrote; admins can lock the effort level; a mistyped managed setting now warns instead of being ignored | Strength | [permissions](https://code.claude.com/docs/en/permissions), [changelog](https://github.com/anthropics/claude-code/blob/v2.1.340/CHANGELOG.md) |
| sandbox | Seatbelt (macOS), bubblewrap (Linux/WSL2); egress via local proxy with empty-by-default `allowedDomains`; protected paths (`.claude`, hooks, `.mcp.json`, shell rc) unwritable | Strength; no sandbox on native Windows | [sandboxing](https://code.claude.com/docs/en/sandboxing) |
| provider | Anthropic API, Bedrock, Google Cloud, Microsoft Foundry, gateways. 2.1.334: an unknown 400/422 behind a gateway is resent once, then without earlier thinking; a model that refuses thinking-off is resent without that setting; 2.1.337: better detection of streamed replies damaged in transit so fewer tool calls run on incomplete input; 2.1.333: an image the API rejects for size is dropped alone and stays dropped | Claude models only (as documented) | [changelog](https://github.com/anthropics/claude-code/blob/v2.1.339/CHANGELOG.md) |
| tools | Read, Edit, Write, Bash, PowerShell, LSP diagnostics after edits, Monitor, ToolSearch (lazy MCP tools). 2.1.334: Glob/Grep with a `./` prefix found nothing (fixed); folder-prefixed Glob walks only that folder (2.1.336); `LC_ALL=C grep` with no match no longer reported as a failure; 2.1.336: WebFetch gives up after 30 s of silence; 2.1.333: a silent LSP server fails the call after 60 s. 2.1.340: a `grep` or `diff` that was killed is no longer reported as "No matches found" / "Files differ"; `kill`/`pkill` run by Claude could end its own session or crash the desktop app (fixed); hangs when git doesn't respond fixed on quit, resume and worktree creation; Windows Bash treats backslashes like Git Bash | Strength. Limitation shown by the fixes: a killed search read as a clean negative, and agent-run `kill`s that reach the harness | [tools-reference](https://code.claude.com/docs/en/tools-reference), [changelog](https://github.com/anthropics/claude-code/blob/v2.1.340/CHANGELOG.md) |
| session | checkpoint before every prompt (last 100), `/rewind` code and/or conversation, resume, fork. 2.1.340: messages no longer go missing from a resumed conversation after Claude Code was killed mid-response; `claude -p` warns when it can't save its transcript; `claude respawn --all` no longer re-runs shell commands that had already run | Mixed | [checkpointing](https://code.claude.com/docs/en/checkpointing), [changelog](https://github.com/anthropics/claude-code/blob/v2.1.340/CHANGELOG.md) |
| extension | hooks (exit 2 blocks; deny/ask rules still apply), plugins, skills, MCP. 2.1.333: a hook that keeps exit-2 waking Claude is capped at 8 wakes in a row; hook/MCP/LSP output that never pauses no longer grows memory without bound; 2.1.335: new `Interrupt` hook event (who stopped the turn). 2.1.340: skills, commands and agents from a project or plugin whose frontmatter is over 64 KB are not loaded and `/status` names the file; plugin downloads fail when git can't apply an `insteadOf` rewrite; third-party marketplace listing edits reach users only with a new version or reinstall; MCP tools no longer stay unavailable after a slow remote reply or hang after a bad reply | Strength: documented precedence; bounded definition files | [permissions](https://code.claude.com/docs/en/permissions), [changelog](https://github.com/anthropics/claude-code/blob/v2.1.340/CHANGELOG.md) |
| delegation | markdown subagents with tools/disallowedTools/model/`isolation: worktree`; background, up to 20 concurrent, nesting up to 3 | Strength | [sub-agents](https://code.claude.com/docs/en/sub-agents) |

## Strengths worth grafting

- Deny always beats allow, independent of specificity.
- Compound shell commands are split before rule matching; unparseable commands are never auto-allowed.
- Sandbox network egress through a proxy with an empty-by-default allowlist.
- `isolation: worktree` for subagents that need to write.
- LSP diagnostics after each edit.
- Partial "summarize from / up to here" rewinds.
- Edit preserves each line's own ending in files that mix CRLF and LF (2.1.339), and refuses a file whose encoding it can't round-trip rather than silently changing bytes (2.1.333, UTF-16LE odd byte count). [changelog](https://github.com/anthropics/claude-code/blob/v2.1.339/CHANGELOG.md)
- Compaction thrash detection: an "Autocompact is thrashing" error that names the instruction files when they are the biggest part of the context (2.1.335), and a line when auto-compaction gives up (2.1.336). [changelog](https://github.com/anthropics/claude-code/blob/v2.1.339/CHANGELOG.md)
- Bounded startup context: `git status` gives up after 30 s so the first prompt, subagents and `-p` don't hang (2.1.333). [changelog](https://github.com/anthropics/claude-code/blob/v2.1.339/CHANGELOG.md)
- Auto-compaction point capped well below the window on 1M-context models (~400K, 2.1.334), i.e. compact for quality, not only for fit. [changelog](https://github.com/anthropics/claude-code/blob/v2.1.339/CHANGELOG.md)
- Glob normalises a leading `./` and only walks the literal folder prefix of the pattern (2.1.334, 2.1.336). [changelog](https://github.com/anthropics/claude-code/blob/v2.1.339/CHANGELOG.md)
- Headless runs fail closed with a non-zero exit when an action could not be safety-checked (2.1.337). [changelog](https://github.com/anthropics/claude-code/blob/v2.1.339/CHANGELOG.md)
- Definition files are bounded: a project or plugin skill, command or agent whose frontmatter is over 64 KB is not loaded, and the status view names the file (2.1.340). [changelog](https://github.com/anthropics/claude-code/blob/v2.1.340/CHANGELOG.md)
- `mv` is not treated as a plain file edit: the auto-accept-edits mode asks before every `mv`, since it can overwrite or move files out of view (2.1.340). [changelog](https://github.com/anthropics/claude-code/blob/v2.1.340/CHANGELOG.md)
- A search cut short is not a negative: a killed `grep`/`diff` is no longer reported as "No matches found" / "Files differ" (2.1.340). [changelog](https://github.com/anthropics/claude-code/blob/v2.1.340/CHANGELOG.md)
- A `customHeadersHelper` setting runs a command whose output adds HTTP headers to model requests, for gateways that need a short-lived token (2.1.341). Oxgraft reads provider keys from the environment only and has no helper command (verified: no such setting in `crates/oxgraft-cli/src/config.rs`) → GRAFT-0214 (trial since iteration 870: opt-in `[provider] headers_command`). [changelog](https://github.com/anthropics/claude-code/blob/v2.1.341/CHANGELOG.md)
- Managed policy fails closed on a bad remote layer: MDM and `managed-settings.json` rules now apply when the server-delivered settings hold nothing valid, and `sandbox.failIfUnavailable` can stop startup (2.1.341). Oxgraft has no managed layer. [changelog](https://github.com/anthropics/claude-code/blob/v2.1.341/CHANGELOG.md)
- Maintenance commands are bounded: `claude doctor`, `update`, `/status` and plugin installs no longer hang up to 10 minutes when npm or git doesn't answer (2.1.341). Oxgraft's `doctor` runs no git or npm; MCP `initialize` has a 30 s bound. [changelog](https://github.com/anthropics/claude-code/blob/v2.1.341/CHANGELOG.md)

## Limitations to avoid

- Native Windows runs Bash unsandboxed.
- Read/Edit/Write/WebFetch ignore the sandbox's `denyRead` and `allowedDomains`; sandboxed commands can read `~/.ssh` and `~/.aws/credentials` by default.
- `/rewind` doesn't restore files changed only by Bash, by background subagents, or via links.
- Argument-restricting Bash rules can be bypassed with variable indirection (`URL=... && curl $URL`).
- Unknown model ids assumed to have 1M context, so compaction can start too late behind gateways.
- `excludedCommands` run fully unsandboxed, so broad patterns defeat the sandbox.
- Until 2.1.339, Edit rewrote every line ending of a mixed CRLF/LF file (a whole-file diff for a one-line change). [changelog](https://github.com/anthropics/claude-code/blob/v2.1.339/CHANGELOG.md)
- Until 2.1.333, an exit-2 hook could wake the agent in an endless loop; it is now capped at 8 in a row (`CLAUDE_CODE_STOP_HOOK_BLOCK_CAP`). [changelog](https://github.com/anthropics/claude-code/blob/v2.1.339/CHANGELOG.md)
- Until 2.1.336, a repeated permission answer in a transcript over 5 MB could re-run a finished tool call (approvals were not idempotent). [changelog](https://github.com/anthropics/claude-code/blob/v2.1.339/CHANGELOG.md)
- Until 2.1.340, `kill`/`pkill` commands Claude ran could end its own session (or crash the desktop app): process-signalling commands reach the harness unless something stops them. [changelog](https://github.com/anthropics/claude-code/blob/v2.1.340/CHANGELOG.md)
- Until 2.1.340, a killed `grep` was reported as "No matches found", i.e. an incomplete search read as a clean negative. [changelog](https://github.com/anthropics/claude-code/blob/v2.1.340/CHANGELOG.md)
- Until 2.1.341, a top-level `"defaultMode": "default"` in managed or user settings started sessions in auto mode: a setting meant to be the safest choice selected a less safe one. [changelog](https://github.com/anthropics/claude-code/blob/v2.1.341/CHANGELOG.md)
- Until 2.1.341, MDM / `managed-settings.json` rules (except one) were ignored when the server-delivered settings held nothing valid: one broken policy layer silently disabled another. [changelog](https://github.com/anthropics/claude-code/blob/v2.1.341/CHANGELOG.md)
- Until 2.1.341, failed Xcode, Swift and Gradle test runs whose output was piped through another command were not marked failed (a pipeline's status is its last stage's). Oxgraft's `bash` tool has the same property: no `pipefail`, so `cargo test | tail` reports exit 0; the output still shows the failures. Not changed (pipefail turns `yes | head` into a failure); left as a maintainer question. [changelog](https://github.com/anthropics/claude-code/blob/v2.1.341/CHANGELOG.md)
- Until 2.1.341, Claude worked outside its worktree after a rewind or message edit in the desktop app, and `pkill` on macOS could end other sessions. Oxgraft asks before signalling processes beyond the command's own (GRAFT-0195). [changelog](https://github.com/anthropics/claude-code/blob/v2.1.341/CHANGELOG.md)
- Until 2.1.340, a mistyped managed setting (`maxEffortLevel`, `forceLoginMethod`) was ignored without a warning. [changelog](https://github.com/anthropics/claude-code/blob/v2.1.340/CHANGELOG.md)

## Change log of our reviews

| Date | Upstream range | Reviewer | Summary |
|---|---|---|---|
| 2026-11-25 | first review at v2.1.331 | research agent for the Oxgraft build session | deny-first rules, egress allowlist proxy, worktree subagents; no Windows sandbox, file tools bypass sandbox reads |
| 2026-11-25 | v2.1.331 → v2.1.332 (release notes) | Oxgraft build session (Claude Code) | Named-pipe reads no longer hang (→ GRAFT-0092), hook output over ~50k characters shortened (→ GRAFT-0093), shorter-summary retry when compaction is cut off, wildcard-rule matching made linear |
| 2026-12-08 | v2.1.332 → v2.1.339 (CHANGELOG 2.1.333–2.1.339; reference policy, no source) | autopilot review agent | Mixed-line-ending and non-round-trippable-encoding edit fixes, compaction thrash/give-up reporting, 400K compaction point on 1M models, 30 s git-status bound, Glob `./` fix, headless fail-closed on unchecked actions. **Verified in Oxgraft (our code, not theirs):** our edit tool has the same mixed CRLF/LF and lossy-UTF-8 bugs, our Glob misses `./`-prefixed patterns, our startup `git status` has no timeout, our compaction has no thrash breaker |
| 2026-12-09 | v2.1.339 → v2.1.340 (CHANGELOG 2.1.340; reference policy, no source) | autopilot review agent | acceptEdits asks before `mv`, 64 KB frontmatter cap for skills/commands/agents, killed `grep`/`diff` no longer reported as no match, agent-run `kill`/`pkill` no longer ends the session, resume after a mid-response kill keeps messages, `-p` warns when it can't save the transcript, mistyped managed settings warn. **Verified in Oxgraft (our code, not theirs):** a FIFO named `SKILL.md` in `.agents/skills/<x>/` hangs `oxgraft doctor` (killed by `timeout 15`, exit 124) because skill discovery reads it with no type or size check (→ GRAFT-0194); grep skips files over 5 MB, unreadable files and walk errors silently and still answers `no matches` (→ GRAFT-0196); risk rails have no rule for `kill -1`, `pkill`, `killall` (→ GRAFT-0195) |
| 2026-12-09 | v2.1.340 → v2.1.341 (CHANGELOG 2.1.341; reference policy, no source) | autopilot review agent | `customHeadersHelper` for gateway tokens (→ GRAFT-0214, proposed: Oxgraft has no credential helper), managed rules no longer dropped when the server layer is empty, `"defaultMode": "default"` no longer starts auto mode, doctor/update bounded when npm or git hang, compaction with many large images and "Autocompact is thrashing" after large reads fixed, piped test failures marked failed, pkill on macOS no longer ends other sessions, background-session and scheduled-task fixes. Oxgraft: `doctor` runs no git/npm; compaction thrash breaker exists (0119); `bash` has no `pipefail` (maintainer question, not changed) |

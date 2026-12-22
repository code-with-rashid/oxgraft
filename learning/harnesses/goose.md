---
id: goose
repo: aaif-goose/goose
license: Apache-2.0
policy: adapt
last_reviewed: "v1.64.0"
status: reviewed
---

# goose

[aaif-goose/goose](https://github.com/aaif-goose/goose) · Apache-2.0 · policy `adapt`

Reviewed at `v1.64.0` (first review at `v1.60.2`) from upstream docs, commit messages (and source where marked **Verified**, policy permitting).
Claims without "Verified" are what the docs say.

## By seam

| Seam | What it does | Strength or limitation? | Source |
|---|---|---|---|
| edit_format | developer extension `write` and `edit` (before/after, exactly one match); no-match → "Did you mean" + preview; multi-match → line numbers. **Verified** | Strength: clear errors | [edit.rs](https://github.com/aaif-goose/goose/blob/v1.60.2/crates/goose/src/agents/platform_extensions/developer/edit.rs#L145-L190) |
| context | `.goosehints`; auto-compaction at min(0.8 × window, 225k); Code Mode loads tools on demand | Strength | [smart-context-management.md](https://github.com/aaif-goose/goose/blob/v1.60.2/documentation/docs/guides/sessions/smart-context-management.md) |
| approval | Autonomous (default) / Manual / Smart Approve; per-tool always/ask/never; smart read/write split judged by the LLM | Limitation: unsafe default | [goose-permissions.md](https://github.com/aaif-goose/goose/blob/v1.60.2/documentation/docs/guides/managing-tools/goose-permissions.md) |
| sandbox | No OS sandbox in tree (**Verified**); `--container` runs extensions in Docker; adversary reviewer fails open; pattern-based injection detection | Limitation for isolation | [adversary-mode.md](https://github.com/aaif-goose/goose/blob/v1.60.2/documentation/docs/guides/security/adversary-mode.md) |
| provider | 15+ providers; ACP agents (Claude Code, Codex) usable as providers. 1.62: OpenAI-format usage counts `reasoning_tokens` reported outside `completion_tokens` when `total = prompt + completion + reasoning` (**Verified**); a buffered streamed tool call is emitted when `[DONE]` arrives before any `finish_reason`; `finish_reason: length` with only reasoning and no visible output is flagged as "reasoning consumed the output budget"; Gemini output-limit stops handled; tool errors round-trip unchanged across session reloads | Strength: usage accounting and stream-end robustness | [architecture](https://github.com/aaif-goose/goose/blob/v1.60.2/documentation/docs/goose-architecture/goose-architecture.md), [#13974](https://github.com/aaif-goose/goose/commit/bafcf882334002d39925ffbc7d08f5a6bbaa15ad), [#13788](https://github.com/aaif-goose/goose/commit/61d77abc2ff9e19328e7376b29c541328663cdc1), [#11551](https://github.com/aaif-goose/goose/commit/3f455b0fc2efdd4caecd926a85ed367890d6c443), [#13947](https://github.com/aaif-goose/goose/commit/8c075f52d5142f95a274ff8e737705682dd3a7dc), [#13946](https://github.com/aaif-goose/goose/commit/951b97a5dc67ac24f8d03accf25e03042bb19f90) |
| tools | All tools via MCP extensions; tool errors returned to the model. 1.62: developer `shell` caps capture memory while the command runs: a concurrent drain keeps a head + tail ring within a 10 MiB budget, counts dropped bytes, and shows a 2000-line/50 KB preview with the rest saved to a file (**Verified**) | Strength: bounded memory for chatty commands | [error-handling.md](https://github.com/aaif-goose/goose/blob/v1.60.2/documentation/docs/goose-architecture/error-handling.md), [shell.rs](https://github.com/aaif-goose/goose/blob/v1.62.0/crates/goose/src/agents/platform_extensions/developer/shell.rs#L164-L176), [#11795](https://github.com/aaif-goose/goose/commit/c56d53e53e3ad917f10c23493b83168c5c13113e) |
| session | SQLite sessions; resume, fork, `--resume --edit` in $EDITOR; `--max-turns` default 1000. 1.62 security fix: importing a shared session now uses the local approval mode and enabled extensions, drops the container, recipe retry/`on_failure` shell checks and stored tool confirmations/approvals (**Verified**); ACP load/fork no longer re-renders a stored recipe template; resume skips extensions disabled in current config | Strength. Limitation: high turn cap; imported sessions previously carried executable settings | [session-management.md](https://github.com/aaif-goose/goose/blob/v1.60.2/documentation/docs/guides/sessions/session-management.md), [fe5dd15](https://github.com/aaif-goose/goose/commit/fe5dd1583f795bf5a72e03009bdc87be3d12cd94), [4b1fb70](https://github.com/aaif-goose/goose/commit/4b1fb70afb2de2d906c44d5ee572666eaa3a5631), [#13958](https://github.com/aaif-goose/goose/commit/ec787a5b98fb915a0354102fd555e743cf7641a9) |
| extension | MCP, skills, recipes, plugins with hooks (JSON stdin); PreToolUse `on_failure` defaults to allow. 1.62: MCP elicitation prompts show the verified requesting server; ACP `mcp_app_proxy` secret compared in constant time; project-scoped Agent creation/import over ACP disabled (global only). 1.64: Unicode Tag characters (U+E0000 block) stripped from MCP tool descriptions at discovery, and a tool whose name or argument contract carries one dropped (**Verified**); PostToolUse hooks get `tool_output` and `error`; skill discovery skips hidden directories | Limitation: hooks fail open | [hooks.md](https://github.com/aaif-goose/goose/blob/v1.60.2/documentation/docs/guides/context-engineering/hooks.md), [#13926](https://github.com/aaif-goose/goose/commit/e70309c463fad67f584102b490b605df35033bb2), [#13778](https://github.com/aaif-goose/goose/commit/f9c5a498baa398c610926d92864e14f714b041a1), [#12104](https://github.com/aaif-goose/goose/commit/a1c256ce403db65342adfe09161ceff22118a16a) |
| delegation | sequential/parallel subagents, extension-scoped, recipes; 5-minute timeout; failures return no output; ACP server | Limitation: silent failures | [subagents.mdx](https://github.com/aaif-goose/goose/blob/v1.60.2/documentation/docs/guides/context-engineering/subagents.mdx) |

## Strengths worth grafting

- Adversary reviewer model checking each call against the task and a rules file (but fail closed).
- Session fork and history editing before resume.
- Compaction trigger with both a window share and an absolute cap.
- On-demand tool discovery for many MCP tools.
- Edit errors with match counts, line numbers, hints and previews.
- ACP server/client.
- **Verified** (v1.62.0): shell output captured into a bounded head + tail ring while the command runs, with a dropped-byte count, so `yes` or a log-spewing build can't exhaust memory ([shell.rs](https://github.com/aaif-goose/goose/blob/v1.62.0/crates/goose/src/agents/platform_extensions/developer/shell.rs#L436-L472), [#11795](https://github.com/aaif-goose/goose/commit/c56d53e53e3ad917f10c23493b83168c5c13113e)).
- **Verified**: output-token usage includes reasoning tokens that gateways report outside `completion_tokens` ([#13974](https://github.com/aaif-goose/goose/commit/bafcf882334002d39925ffbc7d08f5a6bbaa15ad)).
- "Reasoning consumed the output budget" is detected (`length` stop, thinking present, no visible output) and surfaced instead of an empty reply ([#11551](https://github.com/aaif-goose/goose/commit/3f455b0fc2efdd4caecd926a85ed367890d6c443)).
- **Verified**: imported/shared sessions are sanitised: local approval mode and extensions win, stored approvals, recipe shell checks and containers are dropped ([fe5dd15](https://github.com/aaif-goose/goose/commit/fe5dd1583f795bf5a72e03009bdc87be3d12cd94)).

- **Verified** (v1.63.0): subdirectory `.goosehints` are delivered in the tool result that first touches the folder instead of being rebuilt into the system prompt, so the prompt cache survives moving around the repository ([#14144](https://github.com/aaif-goose/goose/commit/f50f81c3b)); ancestor hints are no longer reloaded ([#13223](https://github.com/aaif-goose/goose/commit/a4a4edd92)). Oxgraft already does this (GRAFT-0037: `prompt::nested_instructions` appends to the tool result, once per run).
- (v1.63.0) An MCP tool with no description is sent to Anthropic without a `description` field rather than `null` ([#14079](https://github.com/aaif-goose/goose/commit/45322b404)). Oxgraft checked: MCP tools always carry a `[MCP server `name`]` prefix, so the description is never empty.
- **Verified** (v1.64.0): **Unicode Tag characters are removed from MCP tool definitions at discovery** ([#14059](https://github.com/aaif-goose/goose/commit/1695a3818), [tool_unicode_tags.rs](https://github.com/aaif-goose/goose/blob/v1.64.0/crates/oi-kit-agent/src/mcp/tool_unicode_tags.rs)). Tags (U+E0000..U+E007F) are invisible in every UI but read by models, so a server can hide instructions in a description ("ASCII smuggling"). Descriptive text (`description`, `title`, `$comment`, at any schema depth) is stripped; a tag in a tool name, property name, `enum`/`const`/`pattern` or other contract keyword drops that tool only, since stripping would change what a call addresses. Ordinary Unicode (CJK, Arabic, ZWJ emoji, combining marks) is untouched. Oxgraft checked: `mcp.rs` sanitises tool names and refuses unsendable parameter names, but passes descriptions and nested schema text verbatim; Oxgraft's tag-range table exists only in approval and memory display (GRAFT-0130/0170). Draft graft proposed.
- (v1.64.0) PostToolUse hooks receive the tool result (`tool_output`) and failure text (`error`) ([#13624](https://github.com/aaif-goose/goose/commit/15cda9321)). Already in Oxgraft (`OXGRAFT_TOOL_OUTPUT`, GRAFT-0018).
- (v1.64.0) Smaller: legacy stdio MCP handshake retried after a disconnect ([#13956](https://github.com/aaif-goose/goose/commit/456f6797f)); shell previews kept when the full-log file can't be written ([#14098](https://github.com/aaif-goose/goose/commit/971b6cbc6)); Gemini thought signature sent on the first of several parallel calls only ([#14013](https://github.com/aaif-goose/goose/commit/9bcbc7ea2)); one provider list backed by the models.dev catalog ([#14122](https://github.com/aaif-goose/goose/commit/90c4ba604)); DeepSeek gets an explicit "thinking disabled" ([#14258](https://github.com/aaif-goose/goose/commit/4c232f09d)).
- (v1.63.0) Responses API reasoning item ids are kept and replayed ([#13683](https://github.com/aaif-goose/goose/commit/f49f860f4)); rustls prefers post-quantum key exchange workspace-wide ([#14115](https://github.com/aaif-goose/goose/commit/6240e3d88)); Anthropic default moves to Claude Sonnet 5.5 ([#14126](https://github.com/aaif-goose/goose/commit/9cb35ed08)).

## Limitations to avoid

- Autonomous approval by default.
- Reviewers and PreToolUse hooks that fail open on error or timeout.
- Read/write classification guessed by an LLM rather than declared.
- Failed subagents returning nothing.
- Absolute paths passed through file tools unconfined (callers not checked).
- No built-in OS sandbox for shell.
- Until v1.62.0 a shared session file could carry extension commands, approval mode, recipe retry shell checks and pre-approved tool confirmations into the importer's machine ([fe5dd15](https://github.com/aaif-goose/goose/commit/fe5dd1583f795bf5a72e03009bdc87be3d12cd94)): any session import must treat the file as untrusted data.
- Until v1.64.0 goose's compaction filter (`filter_tool_responses`) mis-indexed the middle tool response for odd counts, so a retry after a rejected summary request could keep the response it meant to remove ([#13920](https://github.com/aaif-goose/goose/commit/6c4ab23bb)). Testable: "removing the middle k tool responses of an odd-length history removes k distinct responses".
- Until v1.64.0 MCP tool descriptions reached the model with invisible Unicode Tag characters intact ([#14059](https://github.com/aaif-goose/goose/commit/1695a3818)); Oxgraft still does (draft graft).
- Until v1.62.0 shell output was buffered without a live cap ([#11795](https://github.com/aaif-goose/goose/commit/c56d53e53e3ad917f10c23493b83168c5c13113e)).

## Change log of our reviews

| Date | Upstream range | Reviewer | Summary |
|---|---|---|---|
| 2026-11-25 | first review at v1.60.2 | research agent for the Oxgraft build session | adversary reviewer, fork/edit sessions, MCP-first; Autonomous default, fail-open hooks |
| 2026-11-25 | v1.60.2 → v1.61.0 (release notes) | Oxgraft build session (Claude Code) | Thinking-only turns recovered (→ GRAFT-0090), terminal controls stripped from assistant text (→ GRAFT-0091), edit no-op reported (Oxgraft already does), MCP headers treated as secrets |
| 2026-12-08 | v1.61.0 → v1.62.0 (45 commits, selected source) | autopilot review agent | bounded head+tail shell capture, reasoning tokens outside completion_tokens, tool call flushed on early `[DONE]`, reasoning-ate-the-budget warning; security: shared-session import sanitised, ACP recipe re-render removed |
| 2026-12-12 | v1.62.0 → v1.63.0 (12 commits, messages read, two diffs) | watch round agent (iterations 928–935) | Small release: subdirectory hints moved into tool results to keep the prompt cache (Oxgraft already, GRAFT-0037), MCP tools without description, Responses reasoning ids, post-quantum TLS, new Anthropic default. Nothing proposed |
| 2026-12-22 | v1.63.0 → v1.64.0 (31 commits, messages read, three diffs) | watch round agent (2026-12-22) | Unicode Tag characters stripped from MCP tool descriptions, tools with tags in their contract dropped (verified; Oxgraft passes descriptions verbatim → draft graft); PostToolUse gets output and error (Oxgraft already); compaction odd-count fix; MCP stdio handshake retry; models.dev provider list |

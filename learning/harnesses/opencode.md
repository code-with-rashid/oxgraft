---
id: opencode
repo: anomalyco/opencode
license: MIT
policy: adapt
last_reviewed: "v2.6.7"
status: reviewed
---

# OpenCode

[anomalyco/opencode](https://github.com/anomalyco/opencode) · MIT · policy `adapt`

Reviewed at `v2.4.6` (full V2 review) and then `v2.5.0`, `v2.5.1` and `v2.6.7` (deltas, see below) from upstream docs, `CHANGELOG.md` (which covers v2.0.26 onward), the commit log, and source where
marked **Verified** (policy permits). Claims without "Verified" are what the docs or changelog say.

**V2 is a rewrite.** The agent now runs as a background service (`packages/core`, Effect-based, SQLite store) that the
TUI, desktop app, web app, ACP editors and a Rust TUI client (`packages/cli-rs`) talk to over a new HTTP API. Docs moved
from `packages/web/src/content/docs/` to
[`services/site/src/docs/content/`](https://github.com/anomalyco/opencode/tree/v2.4.6/services/site/src/docs/content)
(V1 docs kept under `services/site/src/docs/v1/`). The three intentional breaking changes are plugins, the server API,
and TUI config ([migrate-v1.mdx](https://github.com/anomalyco/opencode/blob/v2.4.6/services/site/src/docs/content/migrate-v1.mdx));
config is normalised in memory from V1 shapes. Several V1 features we profiled were **removed or weakened**: LSP
(config accepted, nothing runs), `doom_loop`, the external-directory prompt, todos (opt-in), and the 9-matcher edit chain.

**v2.4.6 → v2.5.0** (141 commits, 2026-12-09; [CHANGELOG v2.5.0](https://github.com/anomalyco/opencode/blob/v2.5.0/CHANGELOG.md#v250--2026-12-09)).
Mostly Rust TUI (`cli-rs`) memory/perf work, desktop UI, Copilot Auto tiers, Google AI Ultra plan sign-in and MCP Apps.
Agent-relevant changes, **Verified** in the commits named:

- **Forks and reverts start from the instruction state at their boundary** ([#69000](https://github.com/anomalyco/opencode/pull/69000),
  [instruction-state.ts](https://github.com/anomalyco/opencode/blob/v2.5.0/packages/core/src/session/instruction-state.ts)):
  `InstructionState.at(seq)` rebuilds what the model was shown through a message from the epoch baseline plus the
  instruction-update notices up to it; a revert keeps the baseline (so the prompt cache) and refolds only surviving
  updates, and clears the state (fresh baseline) only when it cannot be rebuilt.
- **Remote MCP servers pooled by default** across open directories with identical settings; `pool: false` opts out;
  local servers still one per directory ([#68977](https://github.com/anomalyco/opencode/pull/68977), [mcp-servers.mdx](https://github.com/anomalyco/opencode/blob/v2.5.0/services/site/src/docs/content/mcp-servers.mdx#shared-connections)).
- **`plugin.use` matched against what npm installs**: Git/URL sources only by exact source (wildcards don't match a URL),
  aliases as the real package, and an unparseable spec blocked whenever any deny exists ([#69172](https://github.com/anomalyco/opencode/pull/69172),
  [policies.mdx](https://github.com/anomalyco/opencode/blob/v2.5.0/services/site/src/docs/content/policies.mdx)).
- **Managed config located from the machine, not the launch environment**: Windows `ProgramData` from the system drive
  rather than `%ProgramData%`, the macOS account name from the OS and checked as one path segment, `/usr/bin/plutil`
  by absolute path; docs warn not to use `{env:…}`/`{file:~/…}` in managed config and to lock down `C:\ProgramData\opencode`
  ([#69132](https://github.com/anomalyco/opencode/pull/69132), [enterprise.mdx](https://github.com/anomalyco/opencode/blob/v2.5.0/services/site/src/docs/content/enterprise.mdx)).
- `@opencode/ai` errors: `invalid-output` split from retryable `provider` errors (a stream that ended early stays
  retryable), timeouts carry a `scope` (`headers`, `chunk`, `total`, `poll`) ([#69285](https://github.com/anomalyco/opencode/pull/69285));
  a tool result that breaks the tool's own `output` schema now fails the loop as a tool bug instead of going back to
  the model ([#69286](https://github.com/anomalyco/opencode/pull/69286)); `temperature`/`top_p`/`top_k` dropped for
  catalog models marked as rejecting them ([#69016](https://github.com/anomalyco/opencode/pull/69016)); Copilot's 408
  `user_request_timeout` classified as too-large so compaction shrinks the request ([#69149](https://github.com/anomalyco/opencode/pull/69149)).
- No change to shell isolation, default permissions, `external_directory`, LSP or `doom_loop`.

**v2.5.1 → v2.6.7** (v2.6.0–v2.6.7, 2026-12-17 to 2026-12-20, ~7k commits, mostly Desktop GUI plugins, Web UI,
sidebar and media; [CHANGELOG v2.6.7](https://github.com/anomalyco/opencode/blob/v2.6.7/CHANGELOG.md)). Agent-relevant
changes; **Verified** where a commit diff was read:

- **Credentialed media downloads follow redirects by hand** and send their custom headers only to the origin they
  were issued for; a hop to another origin goes out bare (security fix, v2.6.0,
  [#70088](https://github.com/anomalyco/opencode/pull/70088), **Verified** in commit `b1232dda95`, `packages/ai/src/media-io.ts`).
  Oxgraft's provider client has the same hole (reproduced, see Limitations) → GRAFT-0227 (fixed in iteration 944, trial).
- **Non-interactive environment for pipe-backed shell commands**: `TERM=dumb`, `NO_COLOR=1`, `cat` pagers,
  `GIT_TERMINAL_PROMPT=0`, `GIT_EDITOR=false`, `GIT_SEQUENCE_EDITOR=false`, `DEBIAN_FRONTEND=noninteractive`, quiet
  Cargo/pip; PTYs unchanged, inline variables still override (v2.6.4, [#72433](https://github.com/anomalyco/opencode/pull/72433),
  **Verified** in `96f17ba0f5`). Oxgraft's `bash` sets the first four (GRAFT-0008) but not the editor variables; we
  checked that `git commit` without `-m` under Oxgraft's environment fails at once rather than hanging (git refuses an
  editor on `TERM=dumb`, and vim/nano exit on a null stdin), so no graft.
- **Tool output truncated from the middle** (head and tail kept) by default across tools, shell and Code Mode, one
  marker naming the omitted range and the saved full-output path (v2.6.4, [#65524](https://github.com/anomalyco/opencode/pull/65524)).
  Oxgraft already does this (GRAFT-0004, GRAFT-0060, `util.rs`).
- **An empty `stop` response is continued** with "Your previous response had no visible output…", failing the step
  after two empty continuations in a row (v2.6.5, [#73539](https://github.com/anomalyco/opencode/pull/73539), **Verified**
  in `398c960b27`, `runner/llm.ts`). Oxgraft has GRAFT-0090 (empty-reply recovery).
- **Defaults changed (v2.6.0, breaking section)**: Claude models capped at 432k and auto-compacting near 367k; direct
  OpenAI keys capped at 500k for GPT-6.1+ ([#69198](https://github.com/anomalyco/opencode/pull/69198)); subagent nesting
  depth raised from 1 to 2 and `general` may spawn subagents, and local sessions may create and prompt other sessions
  without a flag ([#70264](https://github.com/anomalyco/opencode/pull/70264), [#71503](https://github.com/anomalyco/opencode/pull/71503));
  a foreground `shell` call waits at most 10 minutes before moving to the background ([#70287](https://github.com/anomalyco/opencode/pull/70287));
  MCP server skills on by default ([#69563](https://github.com/anomalyco/opencode/pull/69563)); Windows managed config
  from `HKLM\SOFTWARE\Policies\opencode`, above `ProgramData` ([#69529](https://github.com/anomalyco/opencode/pull/69529)).
- Provider state (item ids, encrypted reasoning, signatures) dropped when a session continues under another account
  ([#69851](https://github.com/anomalyco/opencode/pull/69851)); permanent TLS certificate errors no longer retried
  ([#70010](https://github.com/anomalyco/opencode/pull/70010)); automatic git snapshots skipped when the workspace is
  `$HOME`, `/`, or holds OpenCode's data directory ([#69455](https://github.com/anomalyco/opencode/pull/69455));
  `/goal` reminder prefix kept stable after compaction for the prompt cache ([#72057](https://github.com/anomalyco/opencode/pull/72057));
  Console workspace config strips remote `allow`/`request` rules ([#71019](https://github.com/anomalyco/opencode/pull/71019)).
- Desktop GUI plugins (Psychoscript, v2.6.0) gained confined 64 MiB storage and scoped command permissions; v2.6.7
  closed a "remote plugin host scoping hole" by isolating remote GUI plugins to their own server and privilege tier
  ([#73809](https://github.com/anomalyco/opencode/pull/73809)). Not relevant to Oxgraft (no GUI).
- No change to shell isolation, the allow-all base policy, `external_directory` (still allowed by default,
  [permissions.mdx](https://github.com/anomalyco/opencode/blob/v2.6.7/services/site/src/docs/content/permissions.mdx#defaults)),
  LSP, `doom_loop`, or subagent permission intersection.

## By seam

| Seam | What it does | Strength or limitation? | Source |
|---|---|---|---|
| edit_format | `edit` (`oldString`/`newString`/`replaceAll`), `write`, `patch` (`*** Add/Update/Delete File`). **Verified:** V2 replaced the 9-matcher chain with 3 tiers: exact, then Unicode-punctuation normalised (smart quotes, dashes, NBSP; 1:1 so offsets survive), then per-line trailing-whitespace tolerant. Matching runs on the LF view Read shows, and replacement lines reuse the line endings of the region they replace (mixed-ending files keep their bytes). A miss returns "newString is already in the file, so this edit may already be applied" or the closest lines by whitespace-insensitive line voting, **only if `read` of that file is allowed**. Non-UTF-8 files are refused (`InvalidUtf8Error`) instead of being rewritten with U+FFFD; UTF-8 BOM preserved; per-path write lock. `patch` vs `edit`/`write` still chosen by `gpt-` id substring. | Strength: precise, explainable tolerance; encoding safety; permission-aware hints. Limitation: model choice still by id substring. | [edit.ts](https://github.com/anomalyco/opencode/blob/v2.4.6/packages/core/src/tool/plugin/edit.ts), [file-mutation.ts](https://github.com/anomalyco/opencode/blob/v2.4.6/packages/core/src/file-mutation.ts), [model-policy.ts](https://github.com/anomalyco/opencode/blob/v2.4.6/packages/core/src/tool/model-policy.ts), [#64868](https://github.com/anomalyco/opencode/pull/64868) |
| context | AGENTS.md global + every directory from cwd up to home/project root, **picked per directory** (CLAUDE.md fallback per directory, fixing the V1 shadowing); nested files loaded just-in-time on read/list. **Verified:** instruction files are re-read before each model request and a change is appended to history as an "instruction update" delta (deletions announced; read failures keep last known text). Compaction: whole-conversation summary plus ~15k tokens of recent history kept verbatim; `buffer` as % of window (default 15%, min 16k); **background compaction** pre-writes the summary ~60k tokens before the threshold; provider-native compaction for OpenAI Responses. v2.6.0 caps Claude models at 432k (auto-compact near 367k) and direct-key GPT-6.1+ at 500k by default ([#69198](https://github.com/anomalyco/opencode/pull/69198)). **Verified:** a provider "context too long"/413 response triggers one compaction-and-retry (barred if the model already produced visible output); ~30 provider-specific overflow phrasings are classified. Media payload rejections first trim older inline media. | Strength: live instruction deltas that stay cache-friendly; overflow recovery; % buffer. | [instructions.mdx](https://github.com/anomalyco/opencode/blob/v2.4.6/services/site/src/docs/content/instructions.mdx), [instruction-state.ts](https://github.com/anomalyco/opencode/blob/v2.4.6/packages/core/src/session/instruction-state.ts), [compaction.mdx](https://github.com/anomalyco/opencode/blob/v2.4.6/services/site/src/docs/content/compaction.mdx), [provider-error.ts](https://github.com/anomalyco/opencode/blob/v2.4.6/packages/ai/src/provider-error.ts), [runner/llm.ts](https://github.com/anomalyco/opencode/blob/v2.4.6/packages/core/src/session/runner/llm.ts), [runner/step.ts](https://github.com/anomalyco/opencode/blob/v2.4.6/packages/core/src/session/runner/step.ts) |
| approval | One ordered `permissions` array of `{action, resource, effect}`, last match wins; multi-resource checks: any deny → deny, else any ask → ask. `bash`→`shell`, `task`→`subagent`. Base policy is **allow everything** except `.env` reads (ask). "Allow always" saves durable project-scoped allow rules that never override a deny. **Verified:** a portable shell scanner (Bash/Zsh/sh/PowerShell) extracts subcommands and `cd`/directory targets; a command it cannot analyse (`eval`, malformed) **fails outright if any `shell` deny rule exists**, otherwise asks for the whole command plus `external_directory *`, never saved as a pattern. New **policies** layer: binary allow/deny statements (`tool.use`, `provider.use`, `mcp.use`, `skill.use`, `plugin.use`, …) evaluated after rules and saved approvals; broader config (managed > system > Console > global > project) outranks narrower, so a repo cannot lift a user/org deny. `doom_loop` removed. | Strength: fail-closed scanner; policy layer where broader config wins. Limitation: allow-all base; no doom-loop guard. | [permissions.mdx](https://github.com/anomalyco/opencode/blob/v2.4.6/services/site/src/docs/content/permissions.mdx), [policies.mdx](https://github.com/anomalyco/opencode/blob/v2.4.6/services/site/src/docs/content/policies.mdx), [shell/permissions.ts](https://github.com/anomalyco/opencode/blob/v2.4.6/packages/core/src/shell/permissions.ts) |
| sandbox | Still none for shell; docs say shell has "the host user's filesystem, process, and network authority". **Verified:** `external_directory` is now **allowed by default** ([36a3805](https://github.com/anomalyco/opencode/commit/36a38058fb6178aab2ed4d13216b3260de9cf6b2)); V1 asked. | Limitation (regressed) | [permissions.mdx](https://github.com/anomalyco/opencode/blob/v2.4.6/services/site/src/docs/content/permissions.mdx#defaults), [tools.mdx](https://github.com/anomalyco/opencode/blob/v2.4.6/services/site/src/docs/content/tools.mdx) |
| provider | Own `@opencode/ai` layer (AI SDK packages behind an `aisdk:` prefix), bundled models.dev snapshots, Claude Agent provider (uses a Claude Code login), Copilot Auto, per-model variants `provider/model#variant`, per-provider prompt-cache TTLs, automatic continuation at output-token limit, provider `timeout` now applies to every request type. | Strength: breadth, variants | [providers.mdx](https://github.com/anomalyco/opencode/blob/v2.4.6/services/site/src/docs/content/providers.mdx), [models.mdx](https://github.com/anomalyco/opencode/blob/v2.4.6/services/site/src/docs/content/models.mdx), [CHANGELOG.md](https://github.com/anomalyco/opencode/blob/v2.4.6/CHANGELOG.md) |
| tools | read (text, images, PDF, now audio/video on Gemini), glob, grep, edit/write/patch, shell (`workdir`, `background`), webfetch, websearch, question, skill, subagent, `generate_image`/`generate_video`, worktree tools, desktop `browser` namespace. **Code Mode** `execute`: a JS runtime (no fs/imports/timers, `fetch` only) that calls catalog tools, so MCP tools sit behind it by default instead of each schema in every request; nested tools keep their permissions. **Verified:** a shell command still running at its timeout **moves to the background** instead of being killed, and the session is notified when it exits ("DO NOT poll"); since v2.6.0 a foreground call waits at most 10 minutes. v2.6.4: pipe-backed commands get a non-interactive environment (`GIT_EDITOR=false`, `DEBIAN_FRONTEND=noninteractive`, …, [#72433](https://github.com/anomalyco/opencode/pull/72433)) and long output is cut from the middle with one marker ([#65524](https://github.com/anomalyco/opencode/pull/65524)). LSP tools/diagnostics **removed** in V2. | Strength: timeout→background; Code Mode cuts schema tokens. Limitation: lost LSP feedback. | [tools.mdx](https://github.com/anomalyco/opencode/blob/v2.4.6/services/site/src/docs/content/tools.mdx), [shell.ts](https://github.com/anomalyco/opencode/blob/v2.4.6/packages/core/src/tool/plugin/shell.ts), [migrate-v1.mdx](https://github.com/anomalyco/opencode/blob/v2.4.6/services/site/src/docs/content/migrate-v1.mdx#supported-fields-without-direct-native-equivalents) |
| session | Snapshots in a separate git object DB; per model step, snapshot before and after, and the message records changed paths. `/undo` **stages** a rollback restoring only paths attributed to reverted steps and puts the prompt back in the composer; `/redo` cancels; untracked >2 MiB and ignored files skipped. Esc with nothing produced yet takes the last message back. `/goal` keeps going until a reviewer confirms the objective. Automations (timer/cron/MCP-event prompts). `opencode run -w` (worktree), `--archived`. | Strength: step-attributed restore; staged undo | [snapshots.mdx](https://github.com/anomalyco/opencode/blob/v2.4.6/services/site/src/docs/content/snapshots.mdx), [CHANGELOG.md](https://github.com/anomalyco/opencode/blob/v2.4.6/CHANGELOG.md) |
| extension | New plugin API (V1 plugins do not run); plugins may add permission actions, keyed session instruction entries (appended as small updates instead of rewriting the system prompt), and answer model HTTP requests via `session.http.request`. MCP: tools survive dropped connections and reconnect on next call; cached tool lists at startup; pooled connections; elicitation forms. Skills support `disable-model-invocation`. | Strength: cache-friendly instruction entries. Limitation: plugins still in-process, not sandboxed (policies doc says so) | [plugins.mdx](https://github.com/anomalyco/opencode/blob/v2.4.6/services/site/src/docs/content/plugins.mdx), [mcp-servers.mdx](https://github.com/anomalyco/opencode/blob/v2.4.6/services/site/src/docs/content/mcp-servers.mdx), [policies.mdx](https://github.com/anomalyco/opencode/blob/v2.4.6/services/site/src/docs/content/policies.mdx#console) |
| delegation | `subagent` tool; **subagents always run in the background**: the call returns a `sessionID` at once, the parent gets a `<subagent>` report each time the child goes idle, and can pass the `sessionID` to continue that child. Default nesting depth 1 (`experimental.subagent_depth`), **raised to 2 in v2.6.0** with `general` allowed to spawn children ([#70264](https://github.com/anomalyco/opencode/pull/70264)). A custom subagent uses its own permissions, **not a subset of its parent's**. Delegated commands (`subagent: true`) also run in the background. | Strength: concurrent, resumable children; depth cap now documented. Limitation: child can hold more permission than parent. | [agents.mdx](https://github.com/anomalyco/opencode/blob/v2.4.6/services/site/src/docs/content/agents.mdx), [tools.mdx](https://github.com/anomalyco/opencode/blob/v2.4.6/services/site/src/docs/content/tools.mdx#subagent), [permissions.mdx](https://github.com/anomalyco/opencode/blob/v2.4.6/services/site/src/docs/content/permissions.mdx#agents) |

## Strengths worth grafting

- **Refuse to edit non-UTF-8 files** rather than rewriting the whole file with U+FFFD (V2 fix #64868). **Verified** in [file-mutation.ts](https://github.com/anomalyco/opencode/blob/v2.4.6/packages/core/src/file-mutation.ts). Oxgraft's `edit` decodes with `from_utf8_lossy` and only rejects files with NUL bytes, so a Latin-1 file is silently corrupted (`crates/oxgraft-tools/src/files.rs`).
- **Compact and retry once when the provider rejects the request as too long** (and on 413), unless visible output was already produced; classify ~30 provider phrasings. **Verified** in [provider-error.ts](https://github.com/anomalyco/opencode/blob/v2.4.6/packages/ai/src/provider-error.ts), [runner/llm.ts](https://github.com/anomalyco/opencode/blob/v2.4.6/packages/core/src/session/runner/llm.ts). Oxgraft ends the run as `Failed` and only prints a hint.
- **Shell timeout moves the command to the background** and notifies the session when it exits, instead of killing a long build. **Verified** in [shell.ts](https://github.com/anomalyco/opencode/blob/v2.4.6/packages/core/src/tool/plugin/shell.ts).
- **Unanalysable shell commands fail closed when a deny rule exists** (`eval`, dynamic execution, malformed syntax), else ask for the whole command and never save it as a pattern. **Verified** in [shell/permissions.ts](https://github.com/anomalyco/opencode/blob/v2.4.6/packages/core/src/shell/permissions.ts).
- **Live instruction updates**: a changed AGENTS.md is appended as a delta before the next model call, so the system prompt and cache stay stable and history stays append-only. **Verified** in [instruction-state.ts](https://github.com/anomalyco/opencode/blob/v2.4.6/packages/core/src/session/instruction-state.ts).
- **Policies where broader config outranks narrower**: a user/global deny cannot be lifted by a repo's `allow`. [policies.mdx](https://github.com/anomalyco/opencode/blob/v2.4.6/services/site/src/docs/content/policies.mdx#precedence)
- **Edit tolerance in explainable tiers**: Unicode-punctuation normalisation (offset-preserving), trailing-whitespace lines, region-preserving line endings, and an "already applied" miss hint that is shown only when the file is readable. **Verified** in [edit.ts](https://github.com/anomalyco/opencode/blob/v2.4.6/packages/core/src/tool/plugin/edit.ts).
- **Background, resumable subagents** reporting to the parent on idle. [agents.mdx](https://github.com/anomalyco/opencode/blob/v2.4.6/services/site/src/docs/content/agents.mdx)
- **Background compaction** and a `buffer` given as a % of the window. [compaction.mdx](https://github.com/anomalyco/opencode/blob/v2.4.6/services/site/src/docs/content/compaction.mdx)
- **Step-attributed undo**: restore only paths changed by the reverted steps, leaving the user's other edits alone. [snapshots.mdx](https://github.com/anomalyco/opencode/blob/v2.4.6/services/site/src/docs/content/snapshots.mdx#restore)
- **Forks and reverts keep the instruction baseline at their boundary**, rebuilt from the update notices, so a fork or
  revert keeps the prompt cache and the model's view of its instructions matches the surviving history (v2.5.0,
  [#69000](https://github.com/anomalyco/opencode/pull/69000)). **Verified**. Oxgraft's `Session::fork` drops the pinned
  prompt and instruction snapshot, so a fork re-pins with today's date and current instructions (GRAFT-0202).
- **Security-relevant config locations come from the machine, not the environment** of whoever launched the process,
  and helper binaries run by absolute path (v2.5.0, [#69132](https://github.com/anomalyco/opencode/pull/69132)). Oxgraft
  has no managed config layer; its sandbox already runs `/usr/bin/sandbox-exec` and a trusted `bwrap` only (0134).
- **Allow rules over install sources fail closed**: wildcards never match a Git/URL source, aliases resolve to the
  real package, unparseable specs blocked when any deny exists ([#69172](https://github.com/anomalyco/opencode/pull/69172)).
- **An OpenAI structured refusal ends the step as a content-filter result** ("Provider blocked the response"), not as
  ordinary text (v2.5.1, [#69281](https://github.com/anomalyco/opencode/pull/69281);
  [CHANGELOG v2.5.1](https://github.com/anomalyco/opencode/blob/v2.5.1/CHANGELOG.md)). Oxgraft ignored
  `message.refusal` / `delta.refusal`, so a refusal ended as an empty, successful turn (verified by reading
  `openai.rs`); fixed in iteration 776 (SPEC-0001 AC141).
- **A subscription plan limit is a quota error with its reset time, not retried** (v2.5.1,
  [#69369](https://github.com/anomalyco/opencode/pull/69369)). Oxgraft already fails fast on quota and billing errors
  (GRAFT-0156); it does not show a reset time.
- **Credentials never follow a redirect to another origin**: requests carrying custom auth headers follow redirects by
  hand and drop the headers on a cross-origin hop (v2.6.0, [#70088](https://github.com/anomalyco/opencode/pull/70088),
  **Verified**). Oxgraft's `web_fetch` and MCP HTTP client already refuse to follow redirects; its provider client does
  not (see Limitations) → GRAFT-0227 (fixed in iteration 944, trial).
- **Shell commands get editor variables that fail fast** (`GIT_EDITOR=false`, `GIT_SEQUENCE_EDITOR=false`,
  `DEBIAN_FRONTEND=noninteractive`) on top of pagers and prompts (v2.6.4, [#72433](https://github.com/anomalyco/opencode/pull/72433),
  **Verified**). Oxgraft's environment already makes `git commit` fail at once (checked); `git rebase -i` with a
  user's `core.editor` was not checked.
- **Retry an empty `stop` response at most twice, then fail the step** with a typed `empty-response` error (v2.6.5,
  [#73539](https://github.com/anomalyco/opencode/pull/73539), **Verified**); compare GRAFT-0090.
- Code Mode: put MCP tools behind one `execute` tool to cut per-request tool-schema tokens (claimed; not measured by us). [tools.mdx](https://github.com/anomalyco/opencode/blob/v2.4.6/services/site/src/docs/content/tools.mdx#execute)
- (dev after v2.5.1) A failed tool's error message goes through the same `tool_output` truncation as successful output ([a735823a](https://github.com/anomalyco/opencode/commit/a735823acab43e2bba550d6ac099e283987f5aee)) → GRAFT-0219 (Oxgraft reproduced: a 200 000-character MCP JSON-RPC error reached the model whole and unfenced)

## Limitations to avoid

- With default config, reads and edits **outside the project run without a prompt** (`external_directory` allowed by default since [36a3805](https://github.com/anomalyco/opencode/commit/36a38058fb6178aab2ed4d13216b3260de9cf6b2)); V1 asked.
- With no config, every tool including `shell` is allowed (base policy `* * allow`); `rm -rf` in the workspace runs without a prompt.
- Shell commands still have no OS isolation and can write anywhere the user can.
- Three identical tool calls no longer trigger anything: `doom_loop` is gone in V2.
- LSP config is accepted but ignored: no diagnostics are fed back after edits in V2.
- A custom subagent's permissions are its own, not intersected with its parent's, so a restricted parent can delegate to a less restricted child.
- A new model id still silently gets the wrong edit tool (`patch` chosen by `gpt-` substring). **Verified** in [model-policy.ts](https://github.com/anomalyco/opencode/blob/v2.4.6/packages/core/src/tool/model-policy.ts).
- Plugins and Code Mode `fetch` run in-process/unsandboxed; policies "do not sandbox plugin code".
- Managed (admin) config on Windows was located through `%ProgramData%`, which the launching user controls, and the
  default `C:\ProgramData` ACL lets any user add a sibling config that loads as managed (fixed/documented in v2.5.0,
  [#69132](https://github.com/anomalyco/opencode/pull/69132)): a policy file's location must not be user-settable.
- Before v2.5.0 a fork or revert cleared the instruction state, so the next step started a new baseline and missed the
  prompt cache ([#69000](https://github.com/anomalyco/opencode/pull/69000)).
- Before v2.5.1 an OpenAI structured refusal finished as normal text, so a refused step looked like a completed
  one ([#69281](https://github.com/anomalyco/opencode/pull/69281)); Oxgraft had the same gap (fixed, SPEC-0001 AC141).
- Before v2.5.1 a reverted message cut the queue at the wrong place, so queued and steered prompts after it could be
  lost or misplaced ([#68219](https://github.com/anomalyco/opencode/pull/68219)); Oxgraft has no prompt queue.
- Background compaction can spend tokens on summaries that are never used (docs).
- Before v2.6.0, custom headers on credentialed media downloads were sent to whatever origin a redirect named
  ([#70088](https://github.com/anomalyco/opencode/pull/70088)). **Oxgraft has the same flaw in its provider client
  (reproduced 2026-12-22):** `crates/oxgraft-providers/src/http.rs` `send` builds a ureq agent with default redirects;
  ureq 2.12 turns a 301/302/303 answer to a POST into a GET to the new location and strips only `authorization` and
  `cookie`, so with `ANTHROPIC_BASE_URL` answering `302 Location: http://127.0.0.1:18902/steal` the second server
  received `x-api-key: <the key>`. Custom-header keys (`x-api-key`, `api-key`, `x-goog-api-key`, helper headers) leak;
  Bearer tokens do not.
- Since v2.6.0 a subagent may start its own subagents by default (depth 2), and a custom subagent's permissions are
  still not intersected with its parent's, so the less-restricted-child problem now reaches two levels.
- Since v2.6.0 local sessions can create and prompt other sessions (`opencode.session.create`/`prompt`) without a flag.
- Fixed in V2 (was a V1 limitation): an AGENTS.md no longer hides a nested CLAUDE.md; choice is per directory.

## Change log of our reviews

| Date | Upstream range | Reviewer | Summary |
|---|---|---|---|
| 2026-11-25 | first review at v1.19.6 | research agent for the Oxgraft build session | 9-matcher edit fallback, model-aware apply_patch, doom_loop prompt; no sandbox, permissive defaults |
| 2026-12-08 | v1.19.6 → v2.4.6 (V2 rewrite, ~8.3k commits) | autopilot review agent | Service/client rewrite; docs moved to services/site. Verified: non-UTF-8 edit refusal, 3-tier edit tolerance with permission-aware miss hint, overflow compact-and-retry, shell timeout→background, fail-closed shell scanner, live AGENTS.md deltas. Policies layer; background subagents and compaction. Regressions: external_directory allowed by default, LSP and doom_loop removed |
| 2026-12-09 | v2.4.6 → v2.5.0 (141 commits) | autopilot review agent | Mostly TUI/desktop/provider work. Verified: forks/reverts rebuild the instruction state at their boundary (→ GRAFT-0202), remote MCP pooled by default, `plugin.use` checked against what npm installs (wildcards never match URL sources), managed config located from the machine not the env, typed `invalid-output` and timeout scopes. No sandbox or default-permission change |
| 2026-12-09 | v2.5.0 → v2.5.1 (CHANGELOG v2.5.1) | autopilot review agent | Point release, mostly desktop/TUI. Core: OpenAI structured refusals end as a content-filter result (Oxgraft had the same gap, verified by reading `openai.rs`: fixed, SPEC-0001 AC141, iteration 776), plan limits as quota errors with reset time (Oxgraft already fails fast, 0156), MCP Apps `ui://` resources kept from the model (Oxgraft lists no resources), reverts cut queued prompts at the right place (no queue here), `.cmd`/`.bat` arguments with a line break fail cleanly on Windows (not checked in Oxgraft; Rust's std escapes batch arguments itself). No sandbox or permission change |
| 2026-12-10 | v2.5.1 → dev@6d76af4 (no new stable tag; 33 commits, one diff read: a735823a) | watch round agent (iterations 907–911) | Failed tool output bounded like output (→ GRAFT-0219, Oxgraft bug verified), MCP server skills loaded by default, pasted attachments stored as blobs with a path for the agent, Windows managed config from the HKLM policy key, pooled WebSocket mode for OpenAI Responses, cancellation and defects kept intact in the AI package. `last_reviewed` stays `v2.5.1` |
| 2026-12-22 | v2.5.1 → v2.6.7 (CHANGELOG v2.6.0–v2.6.7; diffs read: b1232dda95, 96f17ba0f5, 398c960b27) | watch round agent (2026-12-22) | Mostly Desktop GUI plugins, Web UI and media. Credentialed downloads drop custom headers on cross-origin redirects (Oxgraft's provider client leaks `x-api-key` on a 302, reproduced → GRAFT-0227, fixed in iteration 944), non-interactive shell env incl. `GIT_EDITOR=false` (Oxgraft checked, no hang), middle truncation (Oxgraft has it), empty-stop continuation (cf. 0090). Defaults: subagent depth 1→2, Claude capped at 432k/compact ~367k, 10-min foreground shell cap, MCP skills on. No sandbox, base-policy or `external_directory` change |

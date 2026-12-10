---
id: pi
repo: earendil-works/pi
license: MIT
policy: adapt
last_reviewed: "v1.9.0"
status: reviewed
---

# Pi

[earendil-works/pi](https://github.com/earendil-works/pi) · MIT · policy `adapt`

Reviewed at `v1.9.0` (first review `v1.6.0`) from upstream docs, the coding-agent CHANGELOG (and source where marked **Verified**, policy permitting).
Claims without "Verified" are what the docs say.

Base: https://github.com/earendil-works/pi/blob/v1.9.0 — core harness in `packages/coding-agent`, provider layer in `packages/ai`. v1.6.0 → v1.9.0 notes: [CHANGELOG.md](https://github.com/earendil-works/pi/blob/v1.9.0/packages/coding-agent/CHANGELOG.md) (1.6.1, 1.7.0, 1.8.0, 1.9.0).

## By seam

| Seam | What it does | Strength or limitation? | Source |
|---|---|---|---|
| edit_format | `edit` with `edits[]` of `{oldText,newText}`, each matched against the original, unique and non-overlapping; repairs `edits` sent as a JSON string; exact then fuzzy (NFKC, trailing whitespace, smart quotes); keeps CRLF/BOM. **Verified** | Strength | [edit.ts](https://github.com/earendil-works/pi/blob/v1.6.0/packages/coding-agent/src/core/tools/edit.ts), [edit-diff.ts](https://github.com/earendil-works/pi/blob/v1.6.0/packages/coding-agent/src/core/tools/edit-diff.ts) |
| context | AGENTS.md / CLAUDE.md / AGENTS.override.md; lazy skill bodies; compaction at window − 16k reserve, keeps last 20k tokens, cumulative read/modified file lists across compactions | Strength | [compaction.md](https://github.com/earendil-works/pi/blob/v1.6.0/packages/coding-agent/docs/compaction.md) |
| context (v1.8.0) | Context-overflow **recovery**: a provider error that matches ~30 per-provider overflow patterns (minus rate-limit/throttling look-alikes), or a silent overflow (`usage.input` > window), triggers one compact-and-retry; a second overflow stops with a clear message. 1.6.1 fixed `plugin_request_too_large` false positives; 1.8.0 maps OpenCode Go's body-size 400 to compaction instead of retry. `!!` shell output no longer counts toward the context estimate (1.7.0). **Verified** | Strength | [overflow.ts](https://github.com/earendil-works/pi/blob/v1.8.0/packages/ai/src/utils/overflow.ts), [agent-session.ts](https://github.com/earendil-works/pi/blob/v1.8.0/packages/coding-agent/src/core/agent-session.ts#L3153-L3262) |
| approval | None built in; left to extensions | Limitation | [security.md](https://github.com/earendil-works/pi/blob/v1.6.0/packages/coding-agent/docs/security.md) |
| sandbox | None built in; Docker, credential-substituting proxy, micro-VM extension suggested | Limitation | [containerization.md](https://github.com/earendil-works/pi/blob/v1.6.0/packages/coding-agent/docs/containerization.md) |
| provider | 25+ providers, `/login`, custom providers | Strength | [providers.md](https://github.com/earendil-works/pi/blob/v1.6.0/packages/coding-agent/docs/providers.md) |
| provider (v1.8.0) | Retry classifier is a curated pattern list of transient failures, including in-stream ones that carry no HTTP status: Anthropic `api_error` events, OpenAI-compatible `finish_reason: "error"`, Gemini `MALFORMED_RESPONSE`, gateway "upstream SSE stream failed", empty responses, Bedrock "Too many tokens" throttling. Invalid `models.json` reported as a diagnostic in print/JSON/RPC modes (1.7.0). **Verified** | Strength | [retry.ts](https://github.com/earendil-works/pi/blob/v1.8.0/packages/ai/src/utils/retry.ts#L60-L160) |
| tools | read, write, edit, bash, powershell, ls, find, grep; pluggable bash backend; per-file mutation queue by realpath. **Verified** | Strength | [file-mutation-queue.ts](https://github.com/earendil-works/pi/blob/v1.6.0/packages/coding-agent/src/core/tools/file-mutation-queue.ts) |
| tools (v1.8.0) | Windows Git Bash/MSYS2/Cygwin: the command goes in env var `PI_BASH_COMMAND` and a fixed `-c` runner `eval`s it, because the Cygwin command-line parser silently cuts quoted args after ~8 KB and splits unquoted ones at newlines, so `bash -c <cmd>` ran only part of a command with exit 0 (#12340). Git Bash found via `git var GIT_SHELL_PATH` before WSL's `System32\bash.exe` (1.6.1). Full-output temp-file failures now reported instead of crashing (1.6.1). **Verified** (shell.ts) | Strength | [shell.ts](https://github.com/earendil-works/pi/blob/v1.8.0/packages/coding-agent/src/utils/shell.ts#L31-L46) |
| session | JSONL tree (`id`/`parentId`): branch, fork, clone; append-only compaction. **Verified** | Strength | [session-manager.ts](https://github.com/earendil-works/pi/blob/v1.6.0/packages/coding-agent/src/core/session-manager.ts) |
| session (v1.8.0) | Resume command reported to the terminal (OSC 7577) repeats the restriction flags pi was started with (`--tools`, `--exclude-tools`, `--no-tools`, `--no-extensions`, `--system-prompt`, …) so a resumed session cannot get more access than the original (1.7.0). Terminal loss without SIGHUP (EPIPE/EIO) now runs the SIGHUP cleanup (saves aborted turn, kills bash children), exits 129 and records a `terminal_lost` crash record shown at next start (1.8.0). `/tree` branch summaries now include the abandoned branch's prompt. **Verified** (args.ts, crash-log.ts) | Strength | [args.ts](https://github.com/earendil-works/pi/blob/v1.8.0/packages/coding-agent/src/cli/args.ts#L59-L92), [crash-log.ts](https://github.com/earendil-works/pi/blob/v1.8.0/packages/coding-agent/src/core/crash-log.ts) |
| extension | In-process TS extensions (~20 events), npm/git packages, project trust for `.pi/*` | Strength; no capability boundary | [extensions.md](https://github.com/earendil-works/pi/blob/v1.6.0/packages/coding-agent/docs/extensions.md) |
| extension (v1.8.0) | Built-in MCP client (`packages/mcp`, present since before v1.6.0; missed in the first review) now also speaks the stateless MCP revision `2026-07-28` (fallback when a server rejects `initialize`); MCP tool annotations (`readOnlyHint`, `destructiveHint`) exposed to permission extensions; `pi.appendUsage()` lets extensions count subagent usage; `after_provider_response` fires for 4xx/5xx and retries | Strength; approvals still only via extensions | [mcp.md](https://github.com/earendil-works/pi/blob/v1.8.0/packages/coding-agent/docs/mcp.md#protocol-versions) |
| extension (v1.9.0) | Codemode scripts look tools up with `api()` (signatures, an index for large namespaces, search); the callable tools and connected MCP servers move from the `codemode` description to a stable system-prompt section, `codemode.inlineBudget` defaults to 0; MCP tools whose parameter names providers reject are reached only through codemode; stdio MCP helper processes stop with a server that exits | Strength (stable tool description keeps the prompt cache); claimed, not measured | [CHANGELOG 1.9.0](https://github.com/earendil-works/pi/blob/v1.9.0/packages/coding-agent/CHANGELOG.md), [codemode.md](https://github.com/earendil-works/pi/blob/v1.9.0/packages/coding-agent/docs/codemode.md) |
| delegation | Deliberately none | Limitation | [README](https://github.com/earendil-works/pi/blob/v1.6.0/README.md) |

## Strengths worth grafting

- Batched multi-edits matched against the original, with argument repair.
- Compaction that carries cumulative read/modified file lists.
- Session tree with branching from any entry.
- Per-file mutation queue for parallel tool calls.
- Pluggable shell backend (VM / remote execution).
- (v1.8.0) Compact-and-retry once when the provider rejects a request for context overflow, with a per-provider pattern table and exclusions for throttling messages ([overflow.ts](https://github.com/earendil-works/pi/blob/v1.8.0/packages/ai/src/utils/overflow.ts), [agent-session.ts](https://github.com/earendil-works/pi/blob/v1.8.0/packages/coding-agent/src/core/agent-session.ts#L3221-L3262)). **Verified**
- (v1.8.0) Pass the command to Windows Git Bash through an environment variable so long or multi-line commands arrive whole or not at all ([shell.ts](https://github.com/earendil-works/pi/blob/v1.8.0/packages/coding-agent/src/utils/shell.ts#L31-L46)). **Verified**
- (v1.7.0) A resume command that carries the original restriction flags, so resuming cannot widen access ([args.ts](https://github.com/earendil-works/pi/blob/v1.8.0/packages/coding-agent/src/cli/args.ts#L59-L92)). **Verified**
- (v1.6.1–1.8.0) Retry in-stream transient failures that have no HTTP status (`finish_reason: "error"`, `api_error` events, empty responses) ([retry.ts](https://github.com/earendil-works/pi/blob/v1.8.0/packages/ai/src/utils/retry.ts#L60-L160)). **Verified**
- (v1.8.0) On terminal loss, run normal shutdown (save the aborted turn, kill children) and leave a record the next start reports ([CHANGELOG 1.8.0](https://github.com/earendil-works/pi/blob/v1.8.0/packages/coding-agent/CHANGELOG.md), [crash-log.ts](https://github.com/earendil-works/pi/blob/v1.8.0/packages/coding-agent/src/core/crash-log.ts)). Claimed; record type **Verified**

- (v1.9.0) An MCP tool whose parameter name providers reject (`$vectorSearch`) no longer makes every request fail: it is kept out of the direct tool list (reached from codemode) and `/mcp` says why ([CHANGELOG 1.9.0](https://github.com/earendil-works/pi/blob/v1.9.0/packages/coding-agent/CHANGELOG.md)). Oxgraft passed MCP schemas unchanged, so one such tool would break every Anthropic or Bedrock request; it is now left out with a warning (SPEC-0005 AC161, iteration 777).
- (v1.9.0) A stdio MCP server's wrapper or helper processes no longer outlive a server that exited on its own ([CHANGELOG 1.9.0](https://github.com/earendil-works/pi/blob/v1.9.0/packages/coding-agent/CHANGELOG.md)). **Verified in Oxgraft (our code):** our client killed only the server process, never its group, so `npx`-style helpers survived both a stopped and an exited server; fixed (SPEC-0005 AC160, iteration 777).
- (v1.9.0) An invalid `keybindings.json` warns at startup and falls back to defaults instead of being ignored silently ([#12735](https://github.com/earendil-works/pi/issues/12735)). Oxgraft has no keybindings file; its config files are parsed with `deny_unknown_fields` and fail loudly.
- (main after v1.9.0) MCP tool-name collisions are hashed on **both** tools whatever the listing order, so a relisting never hands a name to another tool, and a call refuses a tool the server no longer lists ([6c1ee82](https://github.com/earendil-works/pi/commit/6c1ee82cb29b848632d0beb62869ca72d28b8b1c)); a sign-in source's token goes only to the server at that source's own address ([75ce89f](https://github.com/earendil-works/pi/commit/75ce89fbfd9c594af8a173a803b8e40f2f4fcb9f))

## Limitations to avoid

- Destructive bash runs without any prompt when no extension is installed.
- Context files load even when project trust is declined; project `sessionDir` read before trust.
- In-process extensions can read credentials and session history.
- (v1.8.0) Overflow detection is message-regex based: a provider that rewords its error, or truncates silently (Ollama), is not detected; the source says so ([overflow.ts](https://github.com/earendil-works/pi/blob/v1.8.0/packages/ai/src/utils/overflow.ts)). **Verified**
- (v1.8.0) MCP permission decisions rest on server-declared `readOnlyHint`/`destructiveHint`, which an untrusted server controls ([mcp.md](https://github.com/earendil-works/pi/blob/v1.8.0/packages/coding-agent/docs/mcp.md#permissions)).
- (v1.9.0) Codemode resolves a tool name written in any case or punctuation (`tools.Bash`, `tools.MCP__Docs__search`) to "the one tool it names" instead of failing with "Did you mean" ([CHANGELOG 1.9.0](https://github.com/earendil-works/pi/blob/v1.9.0/packages/coding-agent/CHANGELOG.md)): loose name matching means a permission rule written for one spelling has to be checked against the resolved tool, never the name the script wrote.
- (v1.9.0) Before 1.9.0 the MCP OAuth callback server threw on a request target that was not a URL (now answers 400): a local listener any process can reach must treat its input as hostile.
- (v1.6.0–1.8.0) Release cadence is high and much of each release is provider/model churn and TUI fixes; a large share of fixes (1.6.1–1.8.0) are retry/overflow misclassifications, so pattern lists need continuous upkeep.
- (main after v1.9.0) Exported sessions summed usage from assistant messages only, missing cache warming, compaction and branch summaries (1100 vs 7510 tokens in the fix's example; [ef2c459](https://github.com/earendil-works/pi/commit/ef2c4592f02eb25d7878d11b2583599b4079277d)): every usage total must be computed from one place

## Change log of our reviews

| Date | Upstream range | Reviewer | Summary |
|---|---|---|---|
| 2026-11-25 | first review at v1.6.0 | research agent for the Oxgraft build session | batched edits with repair, file lists across compaction, session tree; no approval or sandbox |
| 2026-12-08 | v1.6.0 → v1.8.0 | autopilot review agent | overflow compact-and-retry with per-provider patterns, in-stream retry classifier, Git Bash command via env var (8 KB truncation), resume keeps restriction flags, terminal-loss shutdown; MCP stateless revision; still no built-in approval or sandbox |
| 2026-12-09 | v1.8.0 → v1.9.0 (coding-agent CHANGELOG 1.9.0) | autopilot review agent | Codemode `api()` lookup and a shorter description (tool list moves to a system-prompt section), Google AI Ultra sign-in, ranked/labelled models, llama.cpp fixes. Taken: MCP tools with parameter names providers reject kept from the request (Oxgraft sent them, breaking every Anthropic/Bedrock request: now left out with a warning, SPEC-0005 AC161) and stdio MCP helpers stopped with their server (verified in Oxgraft: only the server was killed; now its process group, also when it exits by itself, SPEC-0005 AC160). Still no built-in approval or sandbox |
| 2026-12-10 | v1.9.0 → main@b097416 (no new tag; 31 commit messages, mostly the p4 app and its Mac launcher) | watch round agent (iterations 907–911) | Exported-session usage totals now count every usage entry; MCP tool names hashed on both colliding tools independent of order; tokens bound to the sign-in source's own address. Oxgraft checked: run usage adds subagent and compaction calls (`usage.add` at each completion); a colliding unchanged MCP name (`mcp__a__b__c` from server `a__b` tool `c` and server `a` tool `b__c`) is refused for the second registration with a warning (GRAFT-0120): safe but order-dependent, noted, not proposed. `last_reviewed` stays `v1.9.0` |

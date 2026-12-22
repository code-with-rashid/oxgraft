---
id: deepseek-harness
repo: deepseek-ai/deepseek-harness
license: MIT
policy: adapt
last_reviewed: "dsh-v0.3.0-rc.4"
status: reviewed
---

# DeepSeek Harness

[deepseek-ai/deepseek-harness](https://github.com/deepseek-ai/deepseek-harness) · MIT · policy `adapt`

Reviewed at `dsh-v0.3.0-rc.4` (first review `dsh-v0.2.3-alpha.2`) from upstream docs, commit messages (and source where marked **Verified**, policy permitting).
Claims without "Verified" are what the docs say.

Sources: [https://github.com/deepseek-ai/deepseek-harness/blob/dsh-v0.2.3-alpha.2](https://github.com/deepseek-ai/deepseek-harness/blob/dsh-v0.2.3-alpha.2) (README, docs, and source where marked Verified).

Update to `dsh-v0.2.3-alpha.4`: ~1,550 non-merge commits since alpha.2, mostly desktop/IM/computer-use (`cua-*`), web UI and plugin manager; the harness-relevant ones are below. There is no changelog file; claims come from commit messages, sources marked **Verified** were read.

Update to `dsh-v0.3.0-rc.4` (2026-12-22): 705 non-merge commits since alpha.4 over `0.3.0-alpha.1` and `rc.1`–`rc.4`. Most are
window previews for computer use (`app-cast`), DeepSeek chat import, Forge (PR review) panels, side conversations and Web
UI. Still no changelog file; the `docs/upgrade-guide/v0.3.0-*` pages are the closest thing to release notes. Rows marked
(0.3.0) below come from commit messages and those guides; **Verified** means the source at the tag was read.

## By seam

Only rows changed since the first review; the first review recorded no table. Rows marked (0.3.0) are from this round.

| Seam | What it does | Strength or limitation? | Source |
|---|---|---|---|
| tools (0.3.0) | **Questions to the user with a deadline**: `ask()` blocks until answered or until an optional `timeoutMs`, then rejects `ASK_TIMED_OUT` even if the UI ignores cancellation; `askTimed()` waits in the foreground, then **releases the model with a pending result** while the question stays answerable; a later answer is steered into the agent as a `user-question-reply` message (never as a fabricated tool result), one queued reply per call. No answerer → immediate `NO_PROVIDER`; a subagent is told to put the question in its final result instead. Computer-use app approvals use it with a default 30 s auto-reject | Strength: never blocks an unattended run | [user-questions README](https://github.com/deepseek-ai/deepseek-harness/blob/dsh-v0.3.0-rc.4/packages/interaction/user-questions/README.md) **Verified** (docs), [c79e59d](https://github.com/deepseek-ai/deepseek-harness/commit/c79e59dc25), [6ea9455](https://github.com/deepseek-ai/deepseek-harness/commit/6ea9455a3d) |
| tools (0.3.0) | grep/glob keep the matches ripgrep printed when it exits 2 on some unreadable paths, mark the result `incomplete` with stderr, and still fail a run that found nothing, so a partial search never reads as a clean empty one | Strength (Oxgraft has it: GRAFT-0196) | [5f3dc83](https://github.com/deepseek-ai/deepseek-harness/commit/5f3dc8397e) |
| tools (0.3.0) | Programmatic tool calling (`ptc`) gets `disableNodeApi`: only ECMAScript built-ins and timers in a `node:vm` context, module loading and string codegen disabled, globals sealed. `node:vm` is not a security boundary (Node docs); the evaluator runs in a separate worker process | Neutral: hardening, not confinement | [node-api-policy.ts](https://github.com/deepseek-ai/deepseek-harness/blob/dsh-v0.3.0-rc.4/packages/ptc-runtime/ptc-runtime-node/src/node-api-policy.ts) **Verified**, [952a583](https://github.com/deepseek-ai/deepseek-harness/commit/952a583c38), [b213a35](https://github.com/deepseek-ai/deepseek-harness/commit/b213a353b1) |
| tools (0.3.0) | `bash` keeps `description` required in the model schema but executes a call without it (backported to rc.4) | Strength (lenient on cosmetic args) | [8cf7820](https://github.com/deepseek-ai/deepseek-harness/commit/8cf7820f06) |
| context (0.3.0) | With a fixed remote execution host the host is "the model's only machine": working directory and write root are the host's, local user-global AGENTS.md is dropped and only skills available on that host are listed; with host switching, instruction headings and skill dirs say `on host "<host>"`. The **Chat preset** exposes only `web_search`/`web_fetch` and omits the working-directory line; other tool names return `UNKNOWN_TOOL` | Strength (context names where it applies) | [8ec577d](https://github.com/deepseek-ai/deepseek-harness/commit/8ec577d982), [chat-tools guide](https://github.com/deepseek-ai/deepseek-harness/blob/dsh-v0.3.0-rc.4/docs/upgrade-guide/v0.3.0-rc.2/chat-tools/guide.md) |
| approval (0.3.0) | Computer-use app approval gets "remember" and a persistent deny list; consent granted in a session is shared with its delegated subagents. **Computer use is enabled by default from rc.3** on macOS and Windows: a profile that omits `ui-cua.enabled` now exposes the `cua` tools | Limitation (new capability on by default) | [6b3127b](https://github.com/deepseek-ai/deepseek-harness/commit/6b3127bf88), [e473700](https://github.com/deepseek-ai/deepseek-harness/commit/e473700dab), [25b5e37](https://github.com/deepseek-ai/deepseek-harness/commit/25b5e3734a), [cua-default-enabled guide](https://github.com/deepseek-ai/deepseek-harness/blob/dsh-v0.3.0-rc.4/docs/upgrade-guide/v0.3.0-rc.2/cua-default-enabled/guide.md) |
| session (0.3.0) | Rewind "to before a sent message" shipped in alpha.1 as fork-at-prefix plus archive of the source (lineage via `parentSession`), then the bundle was removed; sessions created by it stay readable. Side conversations fork the session and do not inherit the parent's goal | Neutral | [a075374](https://github.com/deepseek-ai/deepseek-harness/commit/a07537437d), [rewind-removed guide](https://github.com/deepseek-ai/deepseek-harness/blob/dsh-v0.3.0-rc.4/docs/upgrade-guide/v0.3.0-alpha.1/client-ui-rewind-removed/guide.md), [accfd08](https://github.com/deepseek-ai/deepseek-harness/commit/accfd080a8) |
| extension (0.3.0) | MCP probe reports `authorizationRequired` when a server answers 401 (or the OAuth flow says so), tested against a loopback server; Connectors tab imports Codex and Claude Code MCP server configs. Declarative `agents` config removed (breaking: rejected at load) | Strength (401 named as "needs sign-in") | [2bfb118](https://github.com/deepseek-ai/deepseek-harness/commit/2bfb1183cd), [7500d79](https://github.com/deepseek-ai/deepseek-harness/commit/7500d79b67), [e98d408](https://github.com/deepseek-ai/deepseek-harness/commit/e98d408df1) |
| telemetry (0.3.0) | Session-log requests now carry cached shell and sandbox environment facts; per-event session-log format removed (OTLP batches only) | Neutral | [794f442](https://github.com/deepseek-ai/deepseek-harness/commit/794f44257d), [fedf2cd](https://github.com/deepseek-ai/deepseek-harness/commit/fedf2cde04) |

Rows from the dsh-v0.2.3-alpha.4 round:

| Seam | What it does | Strength or limitation? | Source |
|---|---|---|---|
| context | Compaction sends the replayed conversation with its **own system prompt and tools** and appends the summary instruction as the final user message, so the summary call is a prefix of the last request and reuses the provider's KV/prompt cache. The instruction was simplified from an 8-section template to a short handoff list that keeps "constraints or user preferences" and merges an earlier `<compacted-summary>` instead of copying it. **Verified** | Strength | [summarizer.ts](https://github.com/deepseek-ai/deepseek-harness/blob/dsh-v0.2.3-alpha.4/packages/compaction/compaction-basic/src/summarizer.ts), [c845a21](https://github.com/deepseek-ai/deepseek-harness/commit/c845a212502324eacd690f354f3b96d4bab44189), [85bd14a](https://github.com/deepseek-ai/deepseek-harness/commit/85bd14a72c7370e2955b470f698137be6e7e95fc) |
| sandbox | A `sandbox_permissions` request equal to or weaker than the call's effective mode runs at the effective mode without approval instead of failing; the sandbox never narrows a call. Bubblewrap argument building moved to `dsh-util-bwrap` | Neutral | [2cc4d25](https://github.com/deepseek-ai/deepseek-harness/commit/2cc4d25bba58ca410150531f49012ab50b74e51a) |
| provider | Invalid completed tool arguments are a retryable `INVALID_TOOL_ARGUMENTS` failure carrying tool name, parse error and received text, not `MALFORMED_RESPONSE`; Gemini `MALFORMED_RESPONSE` stops and "upstream SSE stream failed" retried (via pi-ai 1.8.0) | Strength | [5066955](https://github.com/deepseek-ai/deepseek-harness/commit/50669559f548a1f19976086120fe90035f6362db), [8204d48](https://github.com/deepseek-ai/deepseek-harness/commit/8204d48a7fdee205bbb7ca23bbf634959c44762b) |
| tools | Every tool declares `environmentMode` (`bound` / `explicit` / `independent`); tool calls can target a remote execution environment (experimental plugin with `change_host`, approval of remote write/edit), and a call aimed at an environment its tool does not support fails `ENVIRONMENT_UNSUPPORTED` instead of running locally. Persistent Bash/PowerShell tools tell the model when shell state starts fresh (claimed) | Strength: fails closed | [f4a6cb3](https://github.com/deepseek-ai/deepseek-harness/commit/f4a6cb3993e60f62aa96ad50ca8eeb277aacd161), [a6ed4ea](https://github.com/deepseek-ai/deepseek-harness/commit/a6ed4eae37c501395fd5a0228fa2e68ef67a8ecc), [af27e67](https://github.com/deepseek-ai/deepseek-harness/commit/af27e6755bb100859f745c719a12b3d7ae2bd717) |
| session | SQLite store now stores events as rows; recovers a damaged database, reports a locked one instead of replacing it; idle sessions archived after 30 days; fork at an inclusive event seq; experimental auto-resume of turns interrupted by a host restart (sends a logged continuation message) | Strength | [cbc6457](https://github.com/deepseek-ai/deepseek-harness/commit/cbc645722621b8f26b912b3cb986f30369d881aa), [898bf5a](https://github.com/deepseek-ai/deepseek-harness/commit/898bf5a364db88ab7d3c268436ca1074684bdbb3), [f09e292](https://github.com/deepseek-ai/deepseek-harness/commit/f09e292d93b7993b419605de9de9aed211ee7654) |
| extension | MCP client reconnects when a Streamable HTTP server forgets the session (HTTP 404, or 400 naming the session): in-flight calls fail with "session expired" and are not resent, then the client re-initializes within its reconnect budget. Before, it stayed "connected" while every call failed | Strength | [afad4cd](https://github.com/deepseek-ai/deepseek-harness/commit/afad4cd500ad9e0042dcc35dde8252ff17e4139e) |
| delegation | A local subagent that ended with an error or was stopped by the user now returns a diagnostic (error code and HTTP status, no message text) to the parent instead of a bare "failed"; default subagent model selectable | Strength | [3dfc4d5](https://github.com/deepseek-ai/deepseek-harness/commit/3dfc4d53e5c5e9fc79c01dde4ff992ef669bf29d), [activation.ts](https://github.com/deepseek-ai/deepseek-harness/blob/dsh-v0.2.3-alpha.4/packages/subagent/subagent/src/activation.ts) |
| telemetry | Model log uploads restricted to DeepSeek and explicitly listed hosts | Strength (fixes a leak risk) | [be00e43](https://github.com/deepseek-ai/deepseek-harness/commit/be00e43bb6cbba82a0e320705f9e5d3f097a8489) |

## Strengths worth grafting

- One append-only SessionEvent log from which context, fork, resume and telemetry derive (docs/architecture.md)
- Fork at a turn boundary by event count
- Sandbox seam wraps every spawn path (bash, PTY, LSP) together
- (dsh-v0.2.3-alpha.4) Cache-reusing compaction: same system prompt, tools and message prefix as the last request, instruction appended last ([summarizer.ts](https://github.com/deepseek-ai/deepseek-harness/blob/dsh-v0.2.3-alpha.4/packages/compaction/compaction-basic/src/summarizer.ts)). **Verified**
- (dsh-v0.2.3-alpha.4) Re-initialize an MCP HTTP session the server forgot (404) instead of failing every later call ([afad4cd](https://github.com/deepseek-ai/deepseek-harness/commit/afad4cd500ad9e0042dcc35dde8252ff17e4139e))
- (dsh-v0.2.3-alpha.4) Tools declare where they act; a call for an unsupported execution environment fails instead of running locally ([f4a6cb3](https://github.com/deepseek-ai/deepseek-harness/commit/f4a6cb3993e60f62aa96ad50ca8eeb277aacd161))
- (dsh-v0.2.3-alpha.4) Invalid tool-argument JSON reported with tool name, parse error and received text, and retried ([5066955](https://github.com/deepseek-ai/deepseek-harness/commit/50669559f548a1f19976086120fe90035f6362db))

- (dsh-v0.3.0-rc.4) A question tool that cannot hang an unattended run: blocking asks take a deadline and fail closed; timed asks release the model with a pending result and steer a late answer in as a new user message; no answerer fails at once ([user-questions README](https://github.com/deepseek-ai/deepseek-harness/blob/dsh-v0.3.0-rc.4/packages/interaction/user-questions/README.md)). Oxgraft has no ask-the-user tool; proposed as GRAFT-0241 this round
- (dsh-v0.3.0-rc.4) An MCP server that answers 401 is reported as needing sign-in, not as a generic HTTP failure ([2bfb118](https://github.com/deepseek-ai/deepseek-harness/commit/2bfb1183cd)); small, check Oxgraft's MCP HTTP error text
- (dsh-v0.3.0-rc.4) Context names the machine instructions and skills apply to when tools act on another host ([8ec577d](https://github.com/deepseek-ai/deepseek-harness/commit/8ec577d982)); only relevant if Oxgraft gets remote execution

## Limitations to avoid

- SAFETY.md: no security audit; sandbox and approval guarantee nothing
- Very large seam surface (capability-seams doc ~79 KB)
- (dsh-v0.2.3-alpha.4) Compaction prompt went from a fixed 8-section template to a 4-bullet free-form handoff with no test of summary quality cited in the commit; structured fields (files, errors, next step) are no longer required ([c845a21](https://github.com/deepseek-ai/deepseek-harness/commit/c845a212502324eacd690f354f3b96d4bab44189))
- (dsh-v0.2.3-alpha.4) Churn: ~1,550 commits in two alpha tags, most outside the agent core (desktop, IM adapters, computer use); the harness core is hard to track
- (dsh-v0.2.3-alpha.4) Model log upload sent session logs to non-DeepSeek hosts until restricted ([be00e43](https://github.com/deepseek-ai/deepseek-harness/commit/be00e43bb6cbba82a0e320705f9e5d3f097a8489)): telemetry that can carry session content must be opt-in and host-pinned

- (dsh-v0.3.0-rc.4) **Computer use on by default** from rc.3: an upgrade turns on a desktop-control tool for every profile that did not set `ui-cua.enabled` ([25b5e37](https://github.com/deepseek-ai/deepseek-harness/commit/25b5e3734a)). A new high-risk capability must be opt-in
- (dsh-v0.3.0-rc.4) Computer-use approvals granted in a session carry over to delegated subagents ([e473700](https://github.com/deepseek-ai/deepseek-harness/commit/e473700dab)); a child inherits the parent's consent without being asked
- (dsh-v0.3.0-rc.4) PTC "disable Node API" relies on `node:vm` globals, which Node documents as not a security mechanism ([node-api-policy.ts](https://github.com/deepseek-ai/deepseek-harness/blob/dsh-v0.3.0-rc.4/packages/ptc-runtime/ptc-runtime-node/src/node-api-policy.ts))
- (dsh-v0.3.0-rc.4) Features ship and are removed within one minor (the rewind bundle: alpha.1 → removed) and breaking config removals land in release candidates (`agents` config, [e98d408](https://github.com/deepseek-ai/deepseek-harness/commit/e98d408df1)); ~700 commits per minor, mostly outside the agent core

## Change log of our reviews

| Date | Upstream range | Reviewer | Summary |
|---|---|---|---|
| 2026-11-25 | first review at dsh-v0.2.3-alpha.2 | research agent for the Oxgraft build session | single append-only event log, fork by event count, sandbox seam over all spawns; unaudited, very large surface |
| 2026-12-08 | dsh-v0.2.3-alpha.2 → dsh-v0.2.3-alpha.4 | autopilot review agent | cache-reusing compaction (same system+tools, instruction last), MCP HTTP session re-init on 404, tools declare execution environment and fail closed, retryable invalid tool args, subagent failure diagnostics; most churn is desktop/IM/computer-use |
| 2026-12-22 | dsh-v0.2.3-alpha.4 → dsh-v0.3.0-rc.4 | watch round reviewer | 705 commits, mostly computer-use previews, chat import, Forge, Web. Harness-relevant: deadline/timed user questions that never block unattended runs (late answers steered in), partial-ripgrep results marked incomplete, PTC Node API off switch, MCP 401 reported as auth-required, host-scoped context. Computer use now on by default; rewind bundle added and removed. Proposed GRAFT-0241 (timed ask-user) |

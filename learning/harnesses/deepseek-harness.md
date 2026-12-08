---
id: deepseek-harness
repo: deepseek-ai/deepseek-harness
license: MIT
policy: adapt
last_reviewed: "dsh-v0.2.3-alpha.4"
status: reviewed
---

# DeepSeek Harness

[deepseek-ai/deepseek-harness](https://github.com/deepseek-ai/deepseek-harness) · MIT · policy `adapt`

Reviewed at `dsh-v0.2.3-alpha.4` (first review `dsh-v0.2.3-alpha.2`) from upstream docs, commit messages (and source where marked **Verified**, policy permitting).
Claims without "Verified" are what the docs say.

Sources: [https://github.com/deepseek-ai/deepseek-harness/blob/dsh-v0.2.3-alpha.2](https://github.com/deepseek-ai/deepseek-harness/blob/dsh-v0.2.3-alpha.2) (README, docs, and source where marked Verified).

Update to `dsh-v0.2.3-alpha.4`: ~1,550 non-merge commits since alpha.2, mostly desktop/IM/computer-use (`cua-*`), web UI and plugin manager; the harness-relevant ones are below. There is no changelog file; claims come from commit messages, sources marked **Verified** were read.

## By seam

Only rows changed since the first review; the first review recorded no table.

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

## Limitations to avoid

- SAFETY.md: no security audit; sandbox and approval guarantee nothing
- Very large seam surface (capability-seams doc ~79 KB)
- (dsh-v0.2.3-alpha.4) Compaction prompt went from a fixed 8-section template to a 4-bullet free-form handoff with no test of summary quality cited in the commit; structured fields (files, errors, next step) are no longer required ([c845a21](https://github.com/deepseek-ai/deepseek-harness/commit/c845a212502324eacd690f354f3b96d4bab44189))
- (dsh-v0.2.3-alpha.4) Churn: ~1,550 commits in two alpha tags, most outside the agent core (desktop, IM adapters, computer use); the harness core is hard to track
- (dsh-v0.2.3-alpha.4) Model log upload sent session logs to non-DeepSeek hosts until restricted ([be00e43](https://github.com/deepseek-ai/deepseek-harness/commit/be00e43bb6cbba82a0e320705f9e5d3f097a8489)): telemetry that can carry session content must be opt-in and host-pinned

## Change log of our reviews

| Date | Upstream range | Reviewer | Summary |
|---|---|---|---|
| 2026-11-25 | first review at dsh-v0.2.3-alpha.2 | research agent for the Oxgraft build session | single append-only event log, fork by event count, sandbox seam over all spawns; unaudited, very large surface |
| 2026-12-08 | dsh-v0.2.3-alpha.2 → dsh-v0.2.3-alpha.4 | autopilot review agent | cache-reusing compaction (same system+tools, instruction last), MCP HTTP session re-init on 404, tools declare execution environment and fail closed, retryable invalid tool args, subagent failure diagnostics; most churn is desktop/IM/computer-use |

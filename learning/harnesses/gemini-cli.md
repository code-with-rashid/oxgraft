---
id: gemini-cli
repo: google-gemini/gemini-cli
license: Apache-2.0
policy: adapt
last_reviewed: "v0.72.1"
status: reviewed
---

# Gemini CLI

[google-gemini/gemini-cli](https://github.com/google-gemini/gemini-cli) · Apache-2.0 · policy `adapt`

Reviewed at `v0.72.1` from upstream docs (and source where marked **Verified**, policy permitting).
Claims without "Verified" are what the docs say.

> Note at v0.71.1: the README says the project is for enterprise Gemini Code Assist only (no free tier) and is "not tuned for the Gemini 4 series"; it should not be used for model benchmarks. [README](https://github.com/google-gemini/gemini-cli/blob/v0.71.1/README.md)

## By seam

| Seam | What it does | Strength or limitation? | Source |
|---|---|---|---|
| edit_format | `replace` with `old_string`/`new_string`, a required `instruction` describing the change, `allow_multiple`; `write_file`. **Verified:** exact/flexible/regex/fuzzy strategies and an LLM repair step (`FixLLMEditWithInstruction`) for failed edits. | Strength: the instruction enables repair. Limitation: repair costs a model call | [file-system.md](https://github.com/google-gemini/gemini-cli/blob/v0.71.1/docs/tools/file-system.md), [edit.ts](https://github.com/google-gemini/gemini-cli/blob/v0.71.1/packages/core/src/tools/edit.ts) |
| context | GEMINI.md concatenated global → workspace/parents → just-in-time from directories tools touch (up to a trusted root); /compress; PreCompress hook. | Strength: just-in-time subdirectory instructions | [gemini-md.md](https://github.com/google-gemini/gemini-cli/blob/v0.71.1/docs/cli/gemini-md.md) |
| approval | TOML policy engine: tool name, `commandPrefix`, RE2 `argsPattern`; allow/deny/ask_user; Default < Workspace < User < Admin tiers; rules scoped to approval modes. Workspace tier documented as non-functional (issue #18186). **Verified (v0.72.0-preview.1):** shell payloads behind wrappers are extracted and checked recursively against the rules: prefix utilities (`env`, `nice`, `timeout`, `nohup`, `setsid`, `sudo`, `doas`, `stdbuf`, `xargs`, `time`, `command`, `exec`, …, with per-utility value flags), shells with `-c` (sh/bash/zsh/fish/…), `eval`, `cmd /c`, `powershell -Command`/`-EncodedCommand`; an uninspectable payload turns an allow into ask; nesting deeper than 5 fails closed (deny headless, ask interactive); a DENY rule now wins before parsing. Extracted payloads can only restrict, never upgrade to allow. | Strength: admin tier, linear-time regex, wrapper-aware rules. Limitation: project policies broken | [policy-engine.md](https://github.com/google-gemini/gemini-cli/blob/v0.71.1/docs/reference/policy-engine.md), [policy-engine.ts](https://github.com/google-gemini/gemini-cli/blob/v0.72.1/packages/core/src/policy/policy-engine.ts#L535-L552), [shell-utils.ts](https://github.com/google-gemini/gemini-cli/blob/v0.72.1/packages/core/src/utils/shell-utils.ts#L1881-L2047) |
| sandbox | Off unless `-s`; Seatbelt (6 profiles), Docker/Podman, Windows native (integrity levels), gVisor, LXC; "sandbox expansion" offers a one-run widening when a command is denied. | Strength: backends + expansion. Limitation: off by default; Windows labels persist | [sandbox.md](https://github.com/google-gemini/gemini-cli/blob/v0.71.1/docs/cli/sandbox.md) |
| provider | Google only (login/Code Assist, API key, Vertex); automatic model fallback; experimental local Gemma router. | Limitation: single vendor | [model-routing.md](https://github.com/google-gemini/gemini-cli/blob/v0.71.1/docs/cli/model-routing.md) |
| tools | file-system, shell, web-fetch, web-search, memory, todos, tracker, ask-user, MCP resources, activate-skill. **Verified (v0.72.1):** web search has one 60 s deadline covering every retry, and an `abortable()` helper returns control even if a lower layer ignores the abort signal; the retry loop now receives the abort signal. v0.72.0: nested `.gitignore` negations under `dir/**` handled in file discovery. | Strength: broad set | [tools.md](https://github.com/google-gemini/gemini-cli/blob/v0.71.1/docs/reference/tools.md), [web-search.ts](https://github.com/google-gemini/gemini-cli/blob/v0.72.1/packages/core/src/tools/web-search.ts), [abortable.ts](https://github.com/google-gemini/gemini-cli/blob/v0.72.1/packages/core/src/utils/abortable.ts) |
| session | Auto-saved sessions, `--resume`, /rewind, /restore; opt-in checkpoints (shadow git + conversation + pending tool call). **Verified (v0.72.0):** `--resume latest` now picks the most recently *active* session (`lastUpdated`, tie-break `startTime`), not the most recently started. | Strength: files and conversation restored together. Limitation: opt-in | [checkpointing.md](https://github.com/google-gemini/gemini-cli/blob/v0.71.1/docs/cli/checkpointing.md), [sessionUtils.ts](https://github.com/google-gemini/gemini-cli/blob/v0.72.1/packages/cli/src/utils/sessionUtils.ts) |
| extension | Extensions, skills, custom commands, MCP; 11 hook events incl. BeforeModel and BeforeToolSelection, strict JSON over stdout; untrusted folders run in safe mode. v0.72.0-preview.1: an extension update that changes hooks, context files (and their imports), skills, sub-agents, commands, policies, MCP entries, settings or *any other file* (scripts a hook loads) asks for consent again, naming what changed; a version-only bump does not. **Verified:** implemented as a SHA-256 content signature over the extension folder (links inside followed, links outside / dangling / FIFOs recorded as markers, never read). `--consent` skips the prompt and the details. The A2A server now requires a bearer token, loopback `Host`/`Origin`, and rate-limits unauthenticated requests (v0.72.0). | Strength: consent bound to content, not to a name | [extensions reference](https://github.com/google-gemini/gemini-cli/blob/v0.72.1/docs/extensions/reference.md), [contentSignature.ts](https://github.com/google-gemini/gemini-cli/blob/v0.72.1/packages/cli/src/config/extensions/contentSignature.ts), [a2a README](https://github.com/google-gemini/gemini-cli/blob/v0.72.1/packages/a2a-server/README.md) |
| delegation | Built-in investigator/help/generalist/browser agents; markdown custom agents with own tools, MCP, policies; subagents cannot call subagents; A2A remote agents; read-only Plan Mode default. | Strength: recursion blocked, per-agent tools | [subagents.md](https://github.com/google-gemini/gemini-cli/blob/v0.71.1/docs/core/subagents.md) |

## Strengths worth grafting

- Sandbox expansion: a denied sandboxed command can be retried once with specific extra paths or network, after approval.
- Just-in-time loading of instruction files from directories that tools touch, bounded by the trusted root.
- Checkpoints that capture files, conversation and the pending tool call together.
- Policy tiers with an always-winning admin tier; RE2 argument matching.
- Subagents may not spawn subagents.
- Rules see through shell wrappers: `bash -c '…'`, `env X=1 cmd`, `timeout 5 cmd`, `sudo cmd`, `xargs cmd`, `cmd /c`, `pwsh -Command` are unwrapped and the inner command checked; unwrapping can only restrict; depth > 5 fails closed; `-EncodedCommand` that can't be decoded makes an allow an ask. [policy-engine.ts](https://github.com/google-gemini/gemini-cli/blob/v0.72.1/packages/core/src/policy/policy-engine.ts), [shell-utils.ts](https://github.com/google-gemini/gemini-cli/blob/v0.72.1/packages/core/src/utils/shell-utils.ts), [commit](https://github.com/google-gemini/gemini-cli/commit/0469ffba560b1e429cdb2f5686d7b911672064ca)
- Consent re-asked when the *content* of an approved extension changes (content hash of every file, incl. scripts hooks load), with a summary of what changed; version-only bumps don't re-ask. [reference.md](https://github.com/google-gemini/gemini-cli/blob/v0.72.1/docs/extensions/reference.md), [contentSignature.ts](https://github.com/google-gemini/gemini-cli/blob/v0.72.1/packages/cli/src/config/extensions/contentSignature.ts)
- "Resume latest" means last active, not last started. [commit](https://github.com/google-gemini/gemini-cli/commit/eecccfcd5aff25de5e78135ca20f7abe3f566955)
- One deadline per network tool call that covers all retries, and an await that returns at the deadline even if the inner call ignores cancellation. [web-search.ts](https://github.com/google-gemini/gemini-cli/blob/v0.72.1/packages/core/src/tools/web-search.ts), [abortable.ts](https://github.com/google-gemini/gemini-cli/blob/v0.72.1/packages/core/src/utils/abortable.ts)

## Limitations to avoid

- Workspace `.gemini/policies` rules have no effect (documented as broken).
- By default, shell commands run unsandboxed.
- `/restore` has nothing to restore by default (checkpointing off).
- Windows sandbox leaves files with a Low integrity level after exit.
- Cannot use non-Google model providers.
- Utility calls silently fall back across model tiers.
- Until v0.72.0-preview.1, policy rules were bypassed by prefix wrappers (`timeout 5 rm …`, `env … git push`) and a DENY rule was only applied after parsing succeeded on some paths. [commit](https://github.com/google-gemini/gemini-cli/commit/0469ffba560b1e429cdb2f5686d7b911672064ca)
- Until v0.72.1, a stalled web search (or one retried forever) blocked the agent until the user cancelled. [commit](https://github.com/google-gemini/gemini-cli/commit/7f9f7ea3c2487367497398883d9dc220f39961c5)
- Until v0.72.0, the local A2A HTTP server accepted unauthenticated requests. [commit](https://github.com/google-gemini/gemini-cli/commit/aafdfdfb50b57fda86165323014477796870d3ea)
- `extensions install --consent` skips both the prompt and the summary of what the extension adds. [reference.md](https://github.com/google-gemini/gemini-cli/blob/v0.72.1/docs/extensions/reference.md)

## Change log of our reviews

| Date | Upstream range | Reviewer | Summary |
|---|---|---|---|
| 2026-11-25 | first review at v0.71.1 | research agent for the Oxgraft build session | sandbox expansion, JIT GEMINI.md, checkpoints with pending call; sandbox off by default, Google-only |
| 2026-12-08 | v0.71.1 → v0.72.1 (11 commits incl. 2 large cherry-picks; source read, policy adapt) | autopilot review agent | Wrapper-aware shell policy (prefix utilities, `-c` shells, cmd/pwsh, depth-5 fail-closed), content-hash re-consent on extension updates, resume = last active, 60 s web-search deadline over retries, A2A server bearer auth. **Verified in Oxgraft:** our deny rules are bypassed by `timeout`/`env`/`bash -c` wrappers; trust is by path only; `--resume last` picks the last started session |

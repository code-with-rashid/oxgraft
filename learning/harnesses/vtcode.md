---
id: vtcode
repo: vinhnx/vtcode
license: MIT OR Apache-2.0
policy: adapt
last_reviewed: "0.188.5"
status: reviewed
---

# VT Code

[vinhnx/vtcode](https://github.com/vinhnx/vtcode) · MIT OR Apache-2.0 · policy `adapt`

A Rust terminal coding agent (TUI, headless `vtcode exec`, ACP, and a native macOS app sharing one run loop), the
closest donor to Oxgraft in language and shape. Known for a deliberately small model-facing tool surface modelled on
Codex, deferred tool loading, an explicit command policy with a Landlock + seccomp / Seatbelt sandbox, and long
"contract" docs that record why each default was chosen, often citing a session id.

First review at `0.188.5` (2026-12-07, [7bb7063](https://github.com/vinhnx/vtcode/commit/7bb70633817185945b89fe5cf7b3bf57150118c6))
from README, `docs/`, commit messages, and source/schema snapshots where marked **Verified** (policy permits).

Base: https://github.com/vinhnx/vtcode/blob/0.188.5

## By seam

| Seam | What it does | Strength or limitation? | Source |
|---|---|---|---|
| edit_format | `apply_patch` only (Codex `*** Begin Patch` format; "never a shell executable"); workspace-relative paths only, symlinks out of the workspace rejected before any mutation; matcher tolerates boundary whitespace and Unicode punctuation, not internal spacing. A **context mismatch grants exactly one fresh bounded read (1–200 lines) per affected path per turn**; malformed patches, denials and path violations grant none, and repeated failures do not replenish it. Successful responses return a bounded per-file diff array. | Strength | [ai-tool-surface-migration.md](https://github.com/vinhnx/vtcode/blob/0.188.5/docs/development/ai-tool-surface-migration.md), [tool_specs.md](https://github.com/vinhnx/vtcode/blob/0.188.5/docs/tools/tool_specs.md#apply_patch) |
| context | **Tool-result clearing on by default**: past 40k tokens (capped at 60% of the history budget) old tool results become stubs, protecting the newest 2 results **and the newest 2 whole tool-call batches**; small inputs (≤1 KiB) kept so the call stays a valid example; durable history keeps full payloads. Rationale recorded: research turns reached ~1M input tokens/turn at the old 100k trigger; session `20261015T232419Z` showed searches displacing six README pages and placeholder arguments triggering validation recovery. Minimal system prompt (~500 tokens) by default; builtin tool schemas fit a 2,000-token envelope (measured ~1,793). Optional **context reset** (`on_stall` / `on_compaction`) restarts from durable artifacts only. | Strength | [execution_policy.md](https://github.com/vinhnx/vtcode/blob/0.188.5/docs/development/execution_policy.md#cache-friendly-execution-guidance), [compaction.md](https://github.com/vinhnx/vtcode/blob/0.188.5/docs/development/compaction.md) |
| approval | Agent specs must set `permissions.default`; buckets evaluated `deny`, `ask`, `auto` (classifier review), `allow`, then default. Command policy: deny list/glob/regex first, then allow list/glob/regex, **otherwise deny (fail closed)**; a large built-in safe list (read-only fs, VCS, build tools) and always-denied list (`rm -rf /`, `sudo`, `mount`, shutdown, `chmod 777`, …). **`curl`/`wget` in the shell are hard-blocked** so URL reads go through `web_fetch`, which has SSRF checks, HTTPS enforcement, domain controls and approval. Executable-backed skills need a skill-scoped approval (`load_skill:<name>`); repo-controlled native plugin dirs are metadata-only. | Strength | [command_security_model.md](https://github.com/vinhnx/vtcode/blob/0.188.5/docs/development/command_security_model.md), [permissions.md](https://github.com/vinhnx/vtcode/blob/0.188.5/docs/guides/permissions.md), [tool_specs.md](https://github.com/vinhnx/vtcode/blob/0.188.5/docs/tools/tool_specs.md) |
| sandbox | Linux `vtcode sandbox-exec`: **Landlock filesystem rules + seccomp syscall filter + `PR_SET_NO_NEW_PRIVS`**, no bubblewrap or user namespaces (deliberately); `/proc` and `/sys` ungranted and `/dev` restricted (blocks the `/proc/self/fd` reopen escape); x32 ABI aliases blocked and foreign architectures killed; hostname allowlists and macOS Seatbelt domain filtering **fail closed**. Default sandbox mode not verified in this review. | Strength | [sandboxing-basics-reference.md](https://github.com/vinhnx/vtcode/blob/0.188.5/docs/development/sandboxing-basics-reference.md) |
| provider | Many hosted and local providers (Anthropic default since [d7cdfd4](https://github.com/vinhnx/vtcode/commit/d7cdfd4d4), OpenAI, OpenRouter, Ollama, LM Studio, llama.cpp, gateways). **Failover** at this tag is narrow: Anthropic server-side refusal `fallbacks` plus **one** client retry on `stop_details.recommended_model` only when the refusal came before any output, echoing the credit token and keeping every prompt-shaping field unchanged (**Verified**); a streaming-timeout fallback list. No general cross-provider failover chain found. | Neutral | [fallback_retry.rs](https://github.com/vinhnx/vtcode/blob/0.188.5/crates/codegen/vtcode-llm/src/providers/anthropic/fallback_retry.rs) |
| tools | **Six default tools**: `exec_command`, `write_stdin` (PTY/live sessions; pipe commands get EOF on stdin unless `stdin: true`), `apply_patch`, `search_tools`, `record_decision`, `message_user`; advanced profile adds `code_search` (bounded literal search classifying definition/usage/text/path), `web_fetch`, `web_search`. **No `read_file`/`write_file`** ("Codex core does not expose them"). `search_tools` searches the catalog by name/description; matches become callable next request. **MCP tools defer by default**; but deferring structured search pushed models to shell out with huge outputs, and deferring web tools produced empty-argument calls, so those were made eager again (session data recorded). `record_decision` (**Verified** schema): summary ≤240, rationale ≤1000, ≤3 alternatives, ≤8 evidence ids that must belong to the current task. Output caps 32 KiB / 2,000 lines. | Strength (lean surface with recorded exceptions) | [tool_specs.md](https://github.com/vinhnx/vtcode/blob/0.188.5/docs/tools/tool_specs.md), [execution_policy.md](https://github.com/vinhnx/vtcode/blob/0.188.5/docs/development/execution_policy.md), [record_decision.json](https://github.com/vinhnx/vtcode/blob/0.188.5/tests/snapshots/tool_schemas/record_decision.json) |
| session | **Fresh verification before successful completion**: code mutations create "verification debt"; a check counts only if launched **after** the latest mutation (each verifier has a launch identity and mutation generation; restored history cannot credit old passing output). Shell commands are exempt only with a syntax-aware proof that they are non-mutating; otherwise the workspace is fingerprinted (path, size, mtime) before and after. **Anti-blind-editing**: after several effective mutations, further mutations are blocked until a verification command succeeds. Snapshots/checkpoints, resumable headless exec. | Strength | [completion-verification.md](https://github.com/vinhnx/vtcode/blob/0.188.5/docs/development/completion-verification.md), [tool_specs.md](https://github.com/vinhnx/vtcode/blob/0.188.5/docs/tools/tool_specs.md) |
| extension | MCP (deferred), skills, plugins; an experimental default-off **prompt-injection probe** classifies tool output (OpenAI Decisions API or a generation call, max 3/turn) and only queues a warning; docs state no accuracy/cost comparison exists yet. | Neutral (honest about lacking evidence) | [decisions-probe guide](https://github.com/vinhnx/vtcode/blob/0.188.5/docs/guides/decisions-probe.md) |
| delegation | Subagents default to a minimal system prompt and minimal tool docs and do **not inherit the parent's MCP servers** unless asked; `message_user` unavailable to them. | Strength | [execution_policy.md](https://github.com/vinhnx/vtcode/blob/0.188.5/docs/development/execution_policy.md#defaults-that-keep-the-prefix-small) |

## Strengths worth grafting

- **Defer MCP tools, keep core tools eager, and write down which deferrals failed**: structured search and web tools were un-deferred after session evidence of shell-out blowups and empty-argument calls ([execution_policy.md](https://github.com/vinhnx/vtcode/blob/0.188.5/docs/development/execution_policy.md#defaults-that-keep-the-prefix-small)). Corroborates hermes-agent's measured `clarify` regression.
- **Verification freshness by mutation generation**: a passing check launched before the last edit does not count; unknown shell commands are judged by a before/after workspace fingerprint ([completion-verification.md](https://github.com/vinhnx/vtcode/blob/0.188.5/docs/development/completion-verification.md)).
- **Anti-blind-editing**: block further edits after several unverified mutations until a check passes ([tool_specs.md](https://github.com/vinhnx/vtcode/blob/0.188.5/docs/tools/tool_specs.md)).
- **Tool-result clearing that protects whole recent batches** and keeps small call inputs, with the failure session recorded ([compaction.md](https://github.com/vinhnx/vtcode/blob/0.188.5/docs/development/compaction.md)); directly relevant to GRAFT-0111.
- **Budgeted recovery read after an edit mismatch**: one fresh 1–200-line read per affected path per turn, never replenished by repeated failures ([ai-tool-surface-migration.md](https://github.com/vinhnx/vtcode/blob/0.188.5/docs/development/ai-tool-surface-migration.md)).
- **Block shell `curl`/`wget` so network reads go through the guarded fetch tool** ([tool_specs.md](https://github.com/vinhnx/vtcode/blob/0.188.5/docs/tools/tool_specs.md#web-research)).
- **Landlock + seccomp without bubblewrap**, `/proc`/`/sys` ungranted, x32 aliases blocked, fail closed on unknowns ([sandboxing-basics-reference.md](https://github.com/vinhnx/vtcode/blob/0.188.5/docs/development/sandboxing-basics-reference.md)).
- **Pipe commands get EOF on stdin by default** so a tool waiting on input cannot hang the turn; interactive input is opt-in ([ai-tool-surface-migration.md](https://github.com/vinhnx/vtcode/blob/0.188.5/docs/development/ai-tool-surface-migration.md)).
- **Lean subagents** that do not inherit MCP servers or the full prompt ([execution_policy.md](https://github.com/vinhnx/vtcode/blob/0.188.5/docs/development/execution_policy.md)).

## Limitations to avoid

- **The tool-surface migration shipped without a measured baseline**: the eval report says the archived baseline is "unavailable", no live provider run was made, and the checks only validate that the cases load ([ai-tool-surface-eval-report.md](https://github.com/vinhnx/vtcode/blob/0.188.5/docs/development/ai-tool-surface-eval-report.md)). Removing `read_file` in favour of `sed -n` through the shell is an untested bet for weaker models.
- File reads go through the shell by default, so read-only inspection is subject to command policy and output caps rather than a dedicated paged reader.
- `permissions.auto` and the prompt-injection probe rely on model classifiers; the probe is advisory only and unevaluated (docs say so).
- `record_decision` rationale is "agent-reported"; nothing checks it against what happened.
- No cross-provider failover: a provider outage ends the run unless the user switches.
- Very large, fast-moving docs (hundreds of contract pages); behaviour is spread across many policy layers, which makes defaults hard to audit.

## Change log of our reviews

| Date | Upstream range | Reviewer | Summary |
|---|---|---|---|
| 2026-12-08 | first review at 0.188.5 | autopilot review agent | Rust, Codex-like 6-tool surface (no read/write file tools), deferred MCP via search_tools with recorded un-deferrals, tool-result clearing protecting recent batches, verification freshness by mutation generation and anti-blind-editing, fail-closed command policy, Landlock+seccomp sandbox. Provider failover limited to Anthropic refusal retry. Limit: surface change shipped without a baseline eval |

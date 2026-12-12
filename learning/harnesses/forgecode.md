---
id: forgecode
repo: tailcallhq/forgecode
license: Apache-2.0
policy: adapt
last_reviewed: "v2.14.0"
status: reviewed
---

# ForgeCode

[tailcallhq/forgecode](https://github.com/tailcallhq/forgecode) · Apache-2.0 · policy `adapt` · Rust

A Rust terminal coding agent (binary `forge`) with an interactive TUI, a one-shot `-p` mode and a ZSH plugin that
routes lines starting with `:` to the agent from the normal shell prompt. Three built-in agents: `forge` (implements),
`sage` (read-only research) and `muse` (writes plans to `plans/`). Optional semantic code search over a workspace index
hosted by the vendor. The vendor claims a top Terminal-Bench result on its website; **the repository at v2.14.0 contains
no Terminal-Bench harness, run logs or numbers** (its `benchmarks/` folder holds behaviour evals such as
`patch_exact_match`, `read_over_cat`, `redundant_cd_with_cwd`, `search_over_find`), so we record it as an unverified
vendor claim only.

Reviewed at `v2.14.0` (2026-10-01; the newest `v*` tag, main has moved on since) from the
[README](https://github.com/tailcallhq/forgecode/blob/v2.14.0/README.md), the agent definitions, tool descriptions,
templates, default config, commit messages and source where marked **Verified** (policy permits).

## By seam

| Seam | What it does | Strength or limitation? | Graft |
|---|---|---|---|
| edit_format | `patch` (`old_string`/`new_string`, `replace_all`) and `multi_patch` (ordered edits to one file, **atomic**: all or none). **Verified:** exact match only after normalising the search text's line endings to the file's (CRLF/LF); multiple matches without `replace_all` fail. An optional fuzzy fallback (`use_text_patch_fallback`, default `false`) sends the patch to a **remote** text-patch service over gRPC. Tool description requires a prior `read`. Per-file `undo` tool backed by snapshots. | Strength: atomic multi-edit, CRLF-safe. Limitation: fuzzy fallback leaves the machine. | — |
| context | **Verified:** compaction is **deterministic, with no model call**. When `token_threshold` (100k), `message_threshold` (200) or turn limits trip, the oldest span (eviction window 20% of tokens, minus a 6-message retention window, never splitting a tool call from its result) is replaced by a template-rendered trace: assistant text, `Read:`/`Update:`/`Delete:` paths, executed commands and todo changes, keeping only the last operation per file. The last reasoning block is carried onto the first kept assistant message so extended-thinking chains stay valid. `:compact` triggers it by hand. AGENTS.md (project and `~/forge`), `custom_rules`, `@[file]` attachments. | Strength: free, instant, cannot hallucinate. Limitation: tool results are dropped from the summary, so learned facts in outputs are lost. | GRAFT-0159 (trial: `trace_compaction`, `summary_with_trace_fallback`) |
| approval | **Verified:** default policy file allows `read **`, `write **`, `command *` and `url *`; permission checks run **only in `restricted` mode** (default `restricted = false`, commit 4dd37a8b). Prompt choices: Accept / Reject / Accept and Remember. | Limitation: everything runs unprompted by default. | — |
| sandbox | `--sandbox <name>` creates a git worktree and branch (isolation of changes, not of the process). Restricted mode runs the shell as `rbash` (commit b885d5f8). README calls this "Secure by design"; there is no OS sandbox. | Limitation | — |
| provider | Many presets (OpenRouter, Requesty, xAI, z.ai, Cerebras, Vertex, Bedrock gateway, OpenAI-compatible); `forge provider login` stores credentials; retries with backoff on a configurable status list (default 8 attempts). | Neutral | — |
| tools | read, write, patch, multi_patch, undo, remove, fs_search (ripgrep), sem_search, shell (`cwd` parameter; description forbids `cd`), fetch, skill, todo_write/todo_read, task, plan, MCP. Shell output kept to 100 prefix + 100 suffix lines, full output written to a temp file. `forge_json_repair` crate repairs malformed tool-call JSON. **Verified:** doom-loop detector catches both identical consecutive calls and **repeating cycles** (`[A,B,C][A,B,C][A,B,C]`, threshold 3) and injects a reminder. `max_tool_failure_per_turn = 3` forces completion; `verify_todos = true` reminds about pending todos before finishing. | Strength: cycle-aware loop detection; tool-habit evals. | proposal (loop guard sees cycles) |
| session | Every conversation saved; `:clone` branches, `:retry`, `:dump` (JSON/HTML), `conversation stats`. | Neutral | — |
| extension | Skills (`.forge/skills`, `~/forge/skills`, built-in), custom agents (`.forge/agents/*.md` with model, tools, prompt), custom commands, MCP (`forge mcp import`), ZSH plugin that can pass the recent shell command trace with exit codes to the agent (`terminal_context`, default off). | Strength: shell-native UX | — |
| delegation | Agents are exposed as tools: `muse` can call `sage`; `task` tool for subagents (`subagents = true`). Read-only agents are defined by tool lists. Semantic search: `:sync` uploads file content to `api.forgecode.dev` (override with `FORGE_WORKSPACE_SERVER_URL`); results are reranked server-side. | Limitation: index requires sending code to a vendor server. | — |

## Strengths worth grafting

- **Compaction without a model call.** The evicted span becomes a structured trace (paths read/updated/deleted,
  commands run, todo changes, assistant text) rendered from a template; only the oldest ~20% is evicted and the newest
  6 messages are kept. **Verified** in [compact.rs](https://github.com/tailcallhq/forgecode/blob/v2.14.0/crates/forge_app/src/compact.rs),
  [strategy.rs](https://github.com/tailcallhq/forgecode/blob/v2.14.0/crates/forge_domain/src/compact/strategy.rs),
  [forge-partial-summary-frame.md](https://github.com/tailcallhq/forgecode/blob/v2.14.0/templates/forge-partial-summary-frame.md),
  defaults in [.forge.toml](https://github.com/tailcallhq/forgecode/blob/v2.14.0/crates/forge_config/.forge.toml).
- **Carry the last reasoning block across compaction** so providers that require a thinking block on the first
  assistant turn keep accepting the history. **Verified** in [compact.rs](https://github.com/tailcallhq/forgecode/blob/v2.14.0/crates/forge_app/src/compact.rs).
- **Loop detection that sees cycles**, not only identical repeats: `[A,B][A,B][A,B]` triggers a reminder. **Verified** in
  [doom_loop.rs](https://github.com/tailcallhq/forgecode/blob/v2.14.0/crates/forge_app/src/hooks/doom_loop.rs) and
  [forge-doom-loop-reminder.md](https://github.com/tailcallhq/forgecode/blob/v2.14.0/templates/forge-doom-loop-reminder.md).
- **Atomic multi-edit**: `multi_patch` applies a sequence of edits to one file all-or-nothing.
  [fs_multi_patch.md](https://github.com/tailcallhq/forgecode/blob/v2.14.0/crates/forge_domain/src/tools/descriptions/fs_multi_patch.md)
  (Oxgraft already has batched `edits`, GRAFT-0050.)
- **Behaviour evals for tool habits** (does the model use `patch` for refactors, `read` over `cat`, `cwd` over `cd`,
  search over `find`, parallel tool calls) run as CSV-driven tasks with regex checks.
  [benchmarks/README.md](https://github.com/tailcallhq/forgecode/blob/v2.14.0/benchmarks/README.md),
  [evals/](https://github.com/tailcallhq/forgecode/tree/v2.14.0/benchmarks/evals). Useful shape for Oxgraft's M4 evaluations.
- **Shell `cwd` parameter** instead of `cd` in the command, checked by an eval.
  [shell.md](https://github.com/tailcallhq/forgecode/blob/v2.14.0/crates/forge_domain/src/tools/descriptions/shell.md)
- **Three role agents** (implement / research read-only / plan-to-file), selectable per prompt from the shell.
  [forge.md](https://github.com/tailcallhq/forgecode/blob/v2.14.0/crates/forge_repo/src/agents/forge.md),
  [sage.md](https://github.com/tailcallhq/forgecode/blob/v2.14.0/crates/forge_repo/src/agents/sage.md),
  [muse.md](https://github.com/tailcallhq/forgecode/blob/v2.14.0/crates/forge_repo/src/agents/muse.md).

## Limitations to avoid

- With default config every read, write, shell command and URL fetch runs without a prompt: the default policy allows
  `**`/`*` and permission checks run only in `restricted` mode. **Verified** in
  [permissions.default.yaml](https://github.com/tailcallhq/forgecode/blob/v2.14.0/crates/forge_services/src/permissions.default.yaml),
  [.forge.toml](https://github.com/tailcallhq/forgecode/blob/v2.14.0/crates/forge_config/.forge.toml) (`restricted = false`).
- "Restricted shell mode" is `rbash`, not an OS sandbox; README's "Secure by design" is a claim we could not support.
- Semantic search uploads file content to the vendor's server by default
  ([README](https://github.com/tailcallhq/forgecode/blob/v2.14.0/README.md#semantic-search-workspace)).
- The optional fuzzy edit fallback sends file content to a remote gRPC service (`use_text_patch_fallback`).
- Deterministic compaction drops tool results, so a fact seen only in a command's output does not survive.
- The Terminal-Bench ranking is a vendor claim; nothing in the repository at v2.14.0 reproduces it.

## Change log of our reviews

| Date | Upstream range | Reviewer | Summary |
|---|---|---|---|
| 2026-12-08 | first review at v2.14.0 | autopilot review agent | Verified: LLM-free template compaction of the oldest 20% with reasoning carry-over, cycle-aware doom-loop detector, atomic multi_patch, CRLF-safe exact patch. Allow-all default policy (checks only in restricted/rbash mode), no OS sandbox, code uploaded for semantic index. Terminal-Bench claim not reproducible from the repo |

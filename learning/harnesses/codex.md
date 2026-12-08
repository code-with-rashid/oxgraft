---
id: codex
repo: openai/codex
license: Apache-2.0
policy: adapt
last_reviewed: "rust-v0.174.0"
status: reviewed
---

# OpenAI Codex CLI

[openai/codex](https://github.com/openai/codex) · Apache-2.0 · policy `adapt`

Reviewed at `rust-v0.174.0` (first review at `rust-v0.172.0`) from upstream docs, release notes, commit messages (and source where marked **Verified**, policy permitting).
Claims without "Verified" are what the docs say.

> Docs note: at this tag `docs/*.md` are stubs linking to a docs site that now redirects to learn.chatgpt.com, so doc claims below are not pinned to the tag.

## By seam

| Seam | What it does | Strength or limitation? | Source |
|---|---|---|---|
| edit_format | `apply_patch` envelope (Add/Delete/Update File, optional Move to, `@@` context) with a streaming parser; context search goes exact → ignore trailing whitespace → ignore all surrounding whitespace. **Verified** | Strength: multi-file, tolerant. Limitation: last fallback ignores leading indentation (risky for Python/YAML) | [parser.rs](https://github.com/openai/codex/blob/rust-v0.172.0/codex-rs/apply-patch/src/parser.rs), [seek_sequence.rs](https://github.com/openai/codex/blob/rust-v0.172.0/codex-rs/apply-patch/src/seek_sequence.rs) |
| context | AGENTS.md on the first turn, `project_doc_max_bytes`, fallback filenames; compaction including remote compaction (files exist, **Verified**). 0.173–0.174: explicitly pinned history kept whole and outside the compaction carryover budget; opt-in `compact_filesystem_context` tells the model its writable roots once plus the shared read-only rule for `.git`/`.agents`/`.codex`/`.aws`; hook "additional context" cap raised to 10,000 tokens per value | Strength: the model is told what the sandbox allows | [config-advanced](https://learn.chatgpt.com/docs/config-file/config-advanced), [#62677](https://github.com/openai/codex/commit/ea8ccc1d20ff65398e02490ac34f8c1012848625), [#64164](https://github.com/openai/codex/commit/42c320991eb0b8c8042341eb7dcea4711d31bfa0), [#63843](https://github.com/openai/codex/commit/ba4e278273d3249c7846dec3b0d4dc5da56f9458) |
| approval | `approval_policy` on-request / never (`untrusted` retired); optional `auto_review` reviewer agent ("Guardian"; V3 now shadows V2, resampling capped at one retry); execpolicy Starlark `prefix_rule` with allow/prompt/forbidden, `justification`, and `match`/`not_match` examples validated at load (**Verified**, README). 0.174: a `PreToolUse` hook that rewrites tool input invalidates any earlier review of that call and forces a fresh synchronous review; `codex exec` now honours configured/saved approval policy, warns on stderr when a human reviewer would be needed and declines those requests (no longer forced to `never`); command timeouts pause only while an approval decision is pending | Strength: self-testing rules; reviews bound to the final input | [execpolicy README](https://github.com/openai/codex/blob/rust-v0.174.0/codex-rs/execpolicy/README.md), [#64810](https://github.com/openai/codex/commit/1108cbcbef9e7fb6397005b9624786e0c0714bd4), [#63515](https://github.com/openai/codex/commit/6b776372fde0f7d7af5a2dfa0d475c28e999113f), [#64781](https://github.com/openai/codex/commit/e3694f5cba2491ff8e18c6915e69abc9eb2ac4de), [#62852](https://github.com/openai/codex/commit/63598243af3fa93ac670fb39da48b4b0967fb365) |
| sandbox | read-only / workspace-write / danger-full-access; Seatbelt (macOS), bubblewrap + seccomp (Linux), native Windows sandbox; optional transparent TCP egress via proxy. Inside writable roots `.git` (incl. worktree gitdir pointers), `.agents`, `.codex`, `.aws` stay read-only unless a rule says otherwise (**Verified**). 0.174 hardening: writable binds grouped by resolved destination so symlink aliases can't re-expose denied/read-only paths; synthetic mounts remounted read-only; relative `TMPDIR` resolved against the executor; a `bwrap` found on PATH is skipped if it sits under the cwd or a path the sandboxed user could write/replace (**Verified**) | Strength: all three OSes, egress control, protected metadata dirs | [permissions.rs](https://github.com/openai/codex/blob/rust-v0.174.0/codex-rs/protocol/src/permissions.rs#L51-L62), [bwrap.rs](https://github.com/openai/codex/blob/rust-v0.174.0/codex-rs/sandboxing/src/bwrap.rs#L212-L340), [#64415](https://github.com/openai/codex/commit/df8dd9a56bf389b6067e5f9cb05d3595981647c3), [#64398](https://github.com/openai/codex/commit/d96685f508b5fa1c2ce53373790b268d4d3846dd), [#64976](https://github.com/openai/codex/commit/9a8b299471fb645d2c2b6d6191d465bdfe4642e3), [#64422](https://github.com/openai/codex/commit/965ee845b1f11e32fd9e7e359bb8cfe13002234b) |
| provider | `[model_providers.<id>]` with base_url, env_key, wire_api, bearer-token helper; `--oss` for Ollama/LM Studio; Bedrock. 0.174: guided setup for Vertex AI and custom gateways; HTTPS gateways can populate the model picker from `/models` | Strength | [config-advanced](https://learn.chatgpt.com/docs/config-file/config-advanced), [#63807](https://github.com/openai/codex/commit/07963a34f282dfa1aec2380e675b9e5204bea7e1) |
| tools | shell, unified exec, apply_patch, web search (indexed mode opt-in), MCP, a "Code Mode" script host (module names, **Verified**); `tool_search` index now built lazily on first search | Full list not documented in repo | [core/src](https://github.com/openai/codex/tree/rust-v0.174.0/codex-rs/core/src), [#63440](https://github.com/openai/codex/commit/8a64bc9c7e0e524e75950b644f0cc7f4b660c175) |
| session | `history.jsonl` under CODEX_HOME, size cap, `codex exec resume` restores sandbox permissions and cwd. 0.174: read-only permissions survive repeated cold resumes (previously could fall back to a writable default); interrupted turn setup keeps the accepted prompt; `/compact` rejection no longer ends the turn; `codex --cloud` | Strength; the resume fix shows a fail-open bug class | [release notes](https://github.com/openai/codex/releases/tag/rust-v0.174.0), [#64829](https://github.com/openai/codex/commit/6dab58d9f793687f9ec1425f0cc4362b9741ba6c), [#63523](https://github.com/openai/codex/commit/98835f5ebafcb4c29dd13610a17627777c02b8ee), [#63428](https://github.com/openai/codex/commit/bfb5f7d83b4ee9ab2bfaf639c77d609d87ee468b) |
| extension | hooks (project hooks only in trusted projects; admin-managed hooks), skills, MCP, plugins (**Verified**, docs/config.md). 0.173: per-handler hook `onFailure = "block"` (default stays `continue`, i.e. fail open; async/executor-scoped hooks ignore `block`, **Verified**). MCP: connection sharing on by default; Streamable HTTP 404 on an expired session closes the transport, fails in-flight calls without replay and reconnects once on the next operation; legacy servers get an `initialize` fallback; stdio servers get an allowlisted env (`HOME`, `PATH`, `LANG`, …) plus declared `env_vars` (**Verified**); remote plugin archives are signature-verified before extraction | Strength: MCP session recovery, env allowlist. Limitation: hooks fail open by default | [engine/mod.rs](https://github.com/openai/codex/blob/rust-v0.174.0/codex-rs/hooks/src/engine/mod.rs#L395-L416), [#62831](https://github.com/openai/codex/commit/a1afa122738382adabe2dd1ccfc510a70ed381f0), [#63782](https://github.com/openai/codex/commit/358e3dd088eaf8353a881a0b0cc7b4ec688fe05a), [#62893](https://github.com/openai/codex/commit/bfe3c825702e9235a631a1db58f291bed7a44cfe), [utils.rs](https://github.com/openai/codex/blob/rust-v0.174.0/codex-rs/rmcp-client/src/utils.rs#L16-L40), [#64672](https://github.com/openai/codex/commit/f0f10409318a54d0195eabe31eb33473e9b7619b), [#63489](https://github.com/openai/codex/commit/e173e7b9b29a63f4a5b5171c1b9a610179bc38a2) |
| delegation | spawn/send_input/wait/close/resume multi-agent tools; `max_depth` ignored by V2 backend (**Verified** at 0.172). 0.174: multi-agent V3 adds `stop_agent`, idle workers resumed with `send_message`, per-subagent service tier in `spawn_agent`; `SessionEnd` hooks no longer fire when child threads shut down | Mixed | [config_toml.rs](https://github.com/openai/codex/blob/rust-v0.172.0/codex-rs/config/src/config_toml.rs), [#65061](https://github.com/openai/codex/commit/9f02599a9a6cd6c8f5b5fc87aa1a224225521607), [#64750](https://github.com/openai/codex/commit/31d8ed6d0fa087fad0bb3adf0b7882449ec8bd4a), [#64000](https://github.com/openai/codex/commit/f3c6076ac262569dfe8e69f0df601759b6d42211) |

## Strengths worth grafting

- Policy rules with `match`/`not_match` examples validated at load, and `forbidden` with a `justification` telling the model what to do instead.
- `host_executable` so `/tmp/evil/git` doesn't match a rule for `git`.
- Project-scoped config cannot set `model_provider`, `openai_base_url` or `notify`: a cloned repo can't redirect API traffic.
- Strict-first, then progressively looser patch context matching.
- Optional reviewer agent answering approval prompts at the sandbox boundary.
- **Verified** (rust-v0.174.0): `.git`, `.agents`, `.codex`, `.aws` stay read-only inside writable roots, including the gitdir a worktree's `.git` file points to, so a sandboxed command can't plant git hooks or rewrite agent config ([permissions.rs](https://github.com/openai/codex/blob/rust-v0.174.0/codex-rs/protocol/src/permissions.rs#L51-L62)).
- **Verified**: the `bwrap` binary is not trusted if it lives under the cwd or anywhere the sandboxed user could write or rename it, so a planted `./bin/bwrap` can't turn "sandboxed" into "unconfined" ([bwrap.rs](https://github.com/openai/codex/blob/rust-v0.174.0/codex-rs/sandboxing/src/bwrap.rs#L212-L340), [#64422](https://github.com/openai/codex/commit/965ee845b1f11e32fd9e7e359bb8cfe13002234b)).
- **Verified**: MCP stdio servers start from an allowlisted environment (`HOME`, `PATH`, `LANG`, `TMPDIR`, …) plus explicitly granted names, so provider API keys don't leak to third-party servers ([utils.rs](https://github.com/openai/codex/blob/rust-v0.174.0/codex-rs/rmcp-client/src/utils.rs#L16-L40)).
- Streamable HTTP MCP: on HTTP 404 for an expired session, fail in-flight calls without replay, reconnect once on the next operation, and delete half-created sessions ([#63782](https://github.com/openai/codex/commit/358e3dd088eaf8353a881a0b0cc7b4ec688fe05a)).
- A tool-input rewrite by a `PreToolUse` hook invalidates any earlier approval/review of that call ([#64810](https://github.com/openai/codex/commit/1108cbcbef9e7fb6397005b9624786e0c0714bd4)).
- Opt-in compact "filesystem context" telling the model its writable roots and the read-only metadata rule ([#64164](https://github.com/openai/codex/commit/42c320991eb0b8c8042341eb7dcea4711d31bfa0)).
- Headless `exec` keeps the configured approval policy, warns up front when a human would be needed, and declines those requests instead of silently forcing `never` ([#63515](https://github.com/openai/codex/commit/6b776372fde0f7d7af5a2dfa0d475c28e999113f)).

## Limitations to avoid

- Patch context differing only in leading indentation still applies (last `trim()` fallback).
- `max_depth` is silently ignored under the V2 multi-agent backend.
- Without bwrap/user namespaces the Linux sandbox only warns at startup; docs don't say whether commands then run unsandboxed.
- No "ask for everything except a known-safe list" mode since `untrusted` was retired.
- Docs cannot be pinned to a release.
- Hook `onFailure` defaults to `continue` (fail open); `block` is opt-in and ignored for async/executor-scoped hooks (**Verified**, [engine/mod.rs](https://github.com/openai/codex/blob/rust-v0.174.0/codex-rs/hooks/src/engine/mod.rs#L395-L416)).
- Until 0.174, a read-only thread could come back writable after two cold resumes ([#64829](https://github.com/openai/codex/commit/6dab58d9f793687f9ec1425f0cc4362b9741ba6c)): saved permissions must be re-derived, never widened, on resume.
- Until 0.174, bind ordering by spelled path let a symlinked writable root re-expose denied paths ([#64415](https://github.com/openai/codex/commit/df8dd9a56bf389b6067e5f9cb05d3595981647c3)): any read-only carve-out must be applied after, and against the resolved path of, every writable bind.
- Until 0.174, `codex exec` forced approval to `never` regardless of config ([#63515](https://github.com/openai/codex/commit/6b776372fde0f7d7af5a2dfa0d475c28e999113f)).

## Change log of our reviews

| Date | Upstream range | Reviewer | Summary |
|---|---|---|---|
| 2026-11-25 | first review at rust-v0.172.0 | research agent for the Oxgraft build session | self-testing exec rules, trust-gated hooks, project config can't redirect providers; indentation-blind last fallback |
| 2026-12-08 | rust-v0.172.0 → rust-v0.174.0 (release notes, ~570 commit messages incl. alphas, selected source) | autopilot review agent | protected `.git`/`.agents` inside writable roots, untrusted-`bwrap` skip, symlink-alias bind ordering, MCP HTTP session-expiry recovery, MCP stdio env allowlist, review invalidated by hook input rewrites, exec honours approvals; hooks still fail open by default |

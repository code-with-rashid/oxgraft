---
id: letta-code
repo: letta-ai/letta-code
license: Apache-2.0
policy: adapt
last_reviewed: "v0.34.98"
status: reviewed
---

# Letta Code

[letta-ai/letta-code](https://github.com/letta-ai/letta-code) · Apache-2.0 · policy `adapt` · TypeScript

A "stateful agent harness" from the MemGPT authors. One long-lived agent identity owns its memory: **memory blocks**
are editable segments of its own system prompt, projected with skills and notes into a git-backed **MemFS** directory
(`$MEMORY_DIR`) that the agent edits with ordinary file tools and commits. Background **reflection** ("sleeptime" /
"dreaming") subagents read recent transcripts and commit memory and skill updates. State lives in Letta Cloud by default
or a local backend; the same agent can be driven from the CLI, a browser, Slack/Telegram/Discord or remote machines.

Reviewed at `v0.34.97` from the [README](https://github.com/letta-ai/letta-code/blob/v0.34.97/README.md), in-repo
prompts and AGENTS.md files, commit messages, and source where marked **Verified** (policy permits). Most user docs
live at docs.letta.com, outside the repo; we did not rely on them. Delta `v0.34.97..v0.34.98` (17 commits) reviewed 2026-12-08 from commit messages and source.

## By seam

| Seam | What it does | Strength or limitation? | Graft |
|---|---|---|---|
| edit_format | Claude-style `Edit` and Codex-style `ApplyPatch` tools (descriptions per tool family). | Neutral | — |
| context | System prompt is **compiled from committed memory files** at conversation start; **Verified** prompt text: "Editing memory does NOT change your behavior in the current turn", so the prompt (and cache) stays stable until a recompile. Memory blocks may link to other files with `[[path]]`; a git **pre-commit hook** runs a validator that rejects memory files above per-file size limits ("Do not raise or disable these limits unless the user explicitly approves it"). Full message history is kept as "recall memory", searchable by a forked, read-only `recall` subagent. **Verified** local compaction: default `sliding_window` evicts the oldest 30% and summarises it (≤300 words, with "lookup hints" for finding detail in recall); `all` mode ≤500 words; `self_compact_*` modes ask the same model in the same conversation; compaction that would not reduce message count or tokens throws ("irreducible context"). | Strength: memory that persists across sessions without breaking cache; partial compaction; progress check. | proposal (agent-maintained memory) |
| approval | Modes `unrestricted`, `standard`, `acceptEdits`, `strict`. **Verified:** `DEFAULT_PERMISSION_MODE = "unrestricted"` (commit b5b757c8 "make unrestricted the default"). Read-only shell analysis exists for the `read-only` profile. | Limitation: no prompts by default. | — |
| sandbox | **Verified** (src/sandbox/AGENTS.md): bwrap (Linux) / Seatbelt (macOS) profiles compiled from one spec. `memory-write` (only the memory dir and a scratch dir writable) is **on by default for the reflection, init and memory subagents**; `read-only` for `recall`; `cross-agent` and per-command `workspace` profiles are opt-in. Default-on subagent sandboxing is `best-effort` (warns and runs unconfined when no backend) unless `LETTA_FS_SANDBOX=strict`; Windows has no backend. "Interactive TUI shells are not OS-sandboxed." | Strength: background self-editing agents are confined to the files they own. Limitation: best-effort by default; main agent unconfined. v0.34.98: new `process-only` profile, **on by default for headless** `Bash`/`exec_command`/`Monitor`: bwrap with a PID namespace only (`--dev-bind / /`, no filesystem rules, no `--new-session`, no `--die-with-parent`) so a command cannot see or signal the parent CLI while foreground SIGTERM cleanup and `run_in_background` survival keep working; best-effort (runs unwrapped with no backend), opt-out `LETTA_SHELL_PID_ISOLATION=0`. Landed, reverted and re-landed within the release (**Verified**, [c479969](https://github.com/letta-ai/letta-code/commit/c4799691c825ca1220d1044a757a87f676d4a4dd), [3edab32](https://github.com/letta-ai/letta-code/commit/3edab32bc61c77557df4797300038d0f85a81a6a), [e9a62da](https://github.com/letta-ai/letta-code/commit/e9a62da3a700653e977b708db7d0ca0958cf28f0), [src/sandbox/AGENTS.md](https://github.com/letta-ai/letta-code/blob/v0.34.98/src/sandbox/AGENTS.md)). | — |
| provider | Letta Cloud by default (agent state server-side), or local backend with own keys via `/connect`. | Neutral | — |
| tools | Read, Edit, ApplyPatch, Bash/ExecCommand (background + notifications), Grep, Glob, LS, ReadLSP, Monitor, CodeMode, Memory, Task* tools, worktree tools, AskUserQuestion, Skill, agent messaging. **Verified secrets:** the model writes `$NAME`; only secrets whose names appear in the command are injected into that subprocess's environment, and output is scrubbed to `NAME=<REDACTED>` including JSON-escaped forms, with a **streaming scrubber that holds back a chunk tail that could be the start of a secret**; ambient credentials (the Letta API key, also its base64 Basic-auth form) are scrubbed from outgoing messages. | Strength: agent can use a secret without ever seeing it. | proposal (secret references) |
| session | Conversations belong to an agent; `/search` across all messages and agents; memory history is git history. | Strength | — |
| extension | Skills (global, project `.agents/skills`, agent-scoped in MemFS), hooks, "mods" that change the harness, crons/heartbeats, channels. `letta skills install <github-url>`. | Neutral | — |
| delegation | Built-in subagents (general-purpose, fork, recall, memory, init, reflection) run in the background; agents can message other agents. Reflection triggers: `step-count` (every N steps) or `compaction-event`; auto-reflection off on native Windows. v0.34.98: files and images can be attached when launching or messaging agents ([de149b7](https://github.com/letta-ai/letta-code/commit/de149b736e2f13c4c677e199ec7bcaa5fee10a73)); a subagent waiting on background work persists its report ([e555876](https://github.com/letta-ai/letta-code/commit/e555876483e0ccbfea27827dda0026982c03d3ac)). The reflection subagent commits with a structured message (reviewed transcripts, updates, `Generated-By: Reflection`) and must not commit when nothing is worth keeping. | Strength: learning is reviewable in git. | proposal (agent-maintained memory) |

## Strengths worth grafting

- **Secrets by reference**: the model writes `$NAME`; the value is injected only into the subprocess that names it and
  scrubbed from its output, including JSON-escaped forms and across stream-chunk boundaries. **Verified** in
  [secret-substitution.ts](https://github.com/letta-ai/letta-code/blob/v0.34.97/src/tools/secret-substitution.ts)
  (tests: `shell-secrets.test.ts`, `send-message-stream-secret-scrub.test.ts`).
- **Memory edits apply next session, not mid-turn**: the system prompt is compiled from committed memory at the start
  of a conversation, keeping the prompt cache stable and history append-only.
  [letta_local_memfs.md](https://github.com/letta-ai/letta-code/blob/v0.34.97/src/agent/prompts/letta_local_memfs.md)
- **Memory size limits enforced by a git pre-commit validator**, so self-editing cannot bloat the prompt without a
  visible failure. **Verified** in [memory-git-hooks.ts](https://github.com/letta-ai/letta-code/blob/v0.34.97/src/agent/memory-git-hooks.ts),
  [memory-constraints.ts](https://github.com/letta-ai/letta-code/blob/v0.34.97/src/agent/memory-constraints.ts).
- **Reflection subagent confined by an OS sandbox to the memory directory** and required to commit with provenance
  (reviewed transcripts, reason per change) or not at all.
  [reflection-v2.md](https://github.com/letta-ai/letta-code/blob/v0.34.97/src/agent/subagents/builtin/reflection-v2.md),
  [src/sandbox/AGENTS.md](https://github.com/letta-ai/letta-code/blob/v0.34.97/src/sandbox/AGENTS.md).
- **Sliding-window compaction with lookup hints and a progress check** (fails as "irreducible" rather than looping).
  **Verified** in [compaction.ts](https://github.com/letta-ai/letta-code/blob/v0.34.97/src/backend/local/compaction.ts).
  Oxgraft's GRAFT-0119 thrash breaker covers the progress check.
- **Shell commands cannot signal the agent**: a per-command PID namespace (no filesystem change) in headless runs, tuned so background commands and SIGTERM cleanup still work (**Verified**, [shell-sandbox.ts](https://github.com/letta-ai/letta-code/blob/v0.34.98/src/tools/impl/shell-sandbox.ts), [bwrap.ts](https://github.com/letta-ai/letta-code/blob/v0.34.98/src/sandbox/bwrap.ts)).
- **Recall subagent as a read-only fork** of the parent conversation for searching past experience.
  [recall.md](https://github.com/letta-ai/letta-code/blob/v0.34.97/src/agent/subagents/builtin/recall.md)

## Limitations to avoid

- Default permission mode is `unrestricted`: no tool asks before running. **Verified** in
  [mode.ts](https://github.com/letta-ai/letta-code/blob/v0.34.97/src/permissions/mode.ts).
- Default-on sandboxing of background subagents is best-effort: with no bwrap/Seatbelt (or on Windows) they run
  unconfined with a warning unless `LETTA_FS_SANDBOX=strict`.
  [src/sandbox/AGENTS.md](https://github.com/letta-ai/letta-code/blob/v0.34.97/src/sandbox/AGENTS.md)
- The interactive agent's own shell is not OS-sandboxed; only subagents and opt-in profiles are.
- Agent state, memory and secrets default to Letta Cloud; local-only use must be chosen at setup
  ([README](https://github.com/letta-ai/letta-code/blob/v0.34.97/README.md#letta-cloud)).
- PID isolation shipped, was reverted the same day and re-landed with `dieWithParent: false`/`newSession: false` ([3edab32](https://github.com/letta-ai/letta-code/commit/3edab32bc61c77557df4797300038d0f85a81a6a)): process isolation interacts with background-command lifetime and signal cleanup; test those before enabling it. It is also best-effort (silently unwrapped without bwrap).
- A self-editing memory can drift: reflection edits persona and behaviour rules from transcripts, and the only guard
  on content (as opposed to size) is the prompt telling the subagent to be careful.

## Change log of our reviews

| Date | Upstream range | Reviewer | Summary |
|---|---|---|---|
| 2026-12-08 | first review at v0.34.97 | autopilot review agent | Memory blocks compiled into the system prompt from a git-backed MemFS (edits apply next session; size limits via pre-commit hook); reflection subagents sandboxed to memory-write; verified secret-by-reference injection with streaming scrub; sliding-window compaction with progress check. Default permission mode unrestricted; subagent sandbox best-effort by default |
| 2026-12-08 | v0.34.97 → v0.34.98 | autopilot review agent | point release: default-on per-command PID-namespace isolation for headless shells (best-effort; landed, reverted, re-landed), files/images attachable to subagent launches and messages, subagent report persistence, handoff/trace fixes |

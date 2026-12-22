---
id: letta-code
repo: letta-ai/letta-code
license: Apache-2.0
policy: adapt
last_reviewed: "v0.34.111"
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
live at docs.letta.com, outside the repo; we did not rely on them. Delta `v0.34.97..v0.34.98` (17 commits) reviewed 2026-12-08 from commit messages and source. Delta `v0.34.98..v0.34.111` (125 commits, 2026-12-08 to 2026-12-22) reviewed 2026-12-22 from commit messages and source of the permission, sandbox and workflow changes.

## By seam

| Seam | What it does | Strength or limitation? | Graft |
|---|---|---|---|
| edit_format | Claude-style `Edit` and Codex-style `ApplyPatch` tools (descriptions per tool family). | Neutral | — |
| context | System prompt is **compiled from committed memory files** at conversation start; **Verified** prompt text: "Editing memory does NOT change your behavior in the current turn", so the prompt (and cache) stays stable until a recompile. Memory blocks may link to other files with `[[path]]`; a git **pre-commit hook** runs a validator that rejects memory files above per-file size limits ("Do not raise or disable these limits unless the user explicitly approves it"). Full message history is kept as "recall memory", searchable by a forked, read-only `recall` subagent. **Verified** local compaction: default `sliding_window` evicts the oldest 30% and summarises it (≤300 words, with "lookup hints" for finding detail in recall); `all` mode ≤500 words; `self_compact_*` modes ask the same model in the same conversation; compaction that would not reduce message count or tokens throws ("irreducible context"). | Strength: memory that persists across sessions without breaking cache; partial compaction; progress check. | proposal (agent-maintained memory) |
| approval | Modes `unrestricted`, `standard`, `acceptEdits`, `strict`. **Verified:** `DEFAULT_PERMISSION_MODE = "unrestricted"` (commit b5b757c8 "make unrestricted the default"). Read-only shell analysis exists for the `read-only` profile. v0.34.111 (**Verified**): a **destructive-command guard runs before unrestricted auto-approval** and denies recursive removal of `/`, top-level system dirs, home, the cwd or any ancestor of it (after `~`/`$HOME`/`$PWD` expansion, through `sh -c`/wrapper unwrapping), `mkfs*`, `wipefs`, `diskutil erase*`, `format X:` and `dd of=/dev/…`; opt-out env var ([11e438d](https://github.com/letta-ai/letta-code/commit/11e438d3)). The read-only safe list now **parses bundled short flags and unambiguous long-option prefixes** (`sort -uo`, `--out=`), sed scripts (`w`/`e` commands), `tree -o/-R`, `yq -i`, `xxd -r` or a second positional, `less -o/+cmd` ([b985d71](https://github.com/letta-ai/letta-code/commit/b985d716), [read-only-command-flags.ts](https://github.com/letta-ai/letta-code/blob/v0.34.111/src/permissions/read-only-command-flags.ts)). `write_stdin` input lines and a non-POSIX `exec_command` `shell` are checked against shell rules; `tty: true` skips shell auto-allow ([19e6616](https://github.com/letta-ai/letta-code/commit/19e66160)). Organization command policy enforced across shell tools and external agents (Codex/Claude/OpenCode), its artifacts write-protected ([c6a522a](https://github.com/letta-ai/letta-code/commit/c6a522a6), [488f10a](https://github.com/letta-ai/letta-code/commit/488f10a3), [dc7e09d](https://github.com/letta-ai/letta-code/commit/dc7e09d1)). | Limitation: no prompts by default. Strength: a narrow hard floor under the no-prompt mode. | — |
| sandbox | **Verified** (src/sandbox/AGENTS.md): bwrap (Linux) / Seatbelt (macOS) profiles compiled from one spec. `memory-write` (only the memory dir and a scratch dir writable) is **on by default for the reflection, init and memory subagents**; `read-only` for `recall`; `cross-agent` and per-command `workspace` profiles are opt-in. Default-on subagent sandboxing is `best-effort` (warns and runs unconfined when no backend) unless `LETTA_FS_SANDBOX=strict`; Windows has no backend. "Interactive TUI shells are not OS-sandboxed." | Strength: background self-editing agents are confined to the files they own. Limitation: best-effort by default; main agent unconfined. v0.34.111: new [SECURITY.md](https://github.com/letta-ai/letta-code/blob/v0.34.111/SECURITY.md) declares all guardrails (modes, approvals, destructive-command guard, OS sandboxes) **best-effort, not security boundaries**, and puts sandbox escapes and approval bypasses out of scope for vulnerability reports ([855c28e](https://github.com/letta-ai/letta-code/commit/855c28e1)); local agents start with read-only memory (`LETTA_SANDBOX_READONLY_MEMORY`, [5b64d84](https://github.com/letta-ai/letta-code/commit/5b64d844)). v0.34.98: new `process-only` profile, **on by default for headless** `Bash`/`exec_command`/`Monitor`: bwrap with a PID namespace only (`--dev-bind / /`, no filesystem rules, no `--new-session`, no `--die-with-parent`) so a command cannot see or signal the parent CLI while foreground SIGTERM cleanup and `run_in_background` survival keep working; best-effort (runs unwrapped with no backend), opt-out `LETTA_SHELL_PID_ISOLATION=0`. Landed, reverted and re-landed within the release (**Verified**, [c479969](https://github.com/letta-ai/letta-code/commit/c4799691c825ca1220d1044a757a87f676d4a4dd), [3edab32](https://github.com/letta-ai/letta-code/commit/3edab32bc61c77557df4797300038d0f85a81a6a), [e9a62da](https://github.com/letta-ai/letta-code/commit/e9a62da3a700653e977b708db7d0ca0958cf28f0), [src/sandbox/AGENTS.md](https://github.com/letta-ai/letta-code/blob/v0.34.98/src/sandbox/AGENTS.md)). | — |
| provider | Letta Cloud by default (agent state server-side), or local backend with own keys via `/connect`. | Neutral | — |
| tools | Read, Edit, ApplyPatch, Bash/ExecCommand (background + notifications), Grep, Glob, LS, ReadLSP, Monitor, CodeMode, Memory, Task* tools, worktree tools, AskUserQuestion, Skill, agent messaging. **Verified secrets:** the model writes `$NAME`; only secrets whose names appear in the command are injected into that subprocess's environment, and output is scrubbed to `NAME=<REDACTED>` including JSON-escaped forms, with a **streaming scrubber that holds back a chunk tail that could be the start of a secret**; ambient credentials (the Letta API key, also its base64 Basic-auth form) are scrubbed from outgoing messages. v0.34.111: Memory reads show UTC edit date and relative age and warn that indexed memory-directory reads can be stale ([49909a9](https://github.com/letta-ai/letta-code/commit/49909a98), [fff622d](https://github.com/letta-ai/letta-code/commit/fff622d0)); task notifications carry result lengths ([435f715](https://github.com/letta-ai/letta-code/commit/435f715b)); native audio in `Read`. Vault reads are bounded and refreshed in the background. | Strength: agent can use a secret without ever seeing it. | proposal (secret references) |
| session | Conversations belong to an agent; `/search` across all messages and agents; memory history is git history. | Strength | — |
| extension | Skills (global, project `.agents/skills`, agent-scoped in MemFS), hooks, "mods" that change the harness, crons/heartbeats, channels. `letta skills install <github-url>`. | Neutral | — |
| delegation | Built-in subagents (general-purpose, fork, recall, memory, init, reflection) run in the background; agents can message other agents. Reflection triggers: `step-count` (every N steps) or `compaction-event`; auto-reflection off on native Windows. v0.34.98: files and images can be attached when launching or messaging agents ([de149b7](https://github.com/letta-ai/letta-code/commit/de149b736e2f13c4c677e199ec7bcaa5fee10a73)); a subagent waiting on background work persists its report ([e555876](https://github.com/letta-ai/letta-code/commit/e555876483e0ccbfea27827dda0026982c03d3ac)). The reflection subagent commits with a structured message (reviewed transcripts, updates, `Generated-By: Reflection`) and must not commit when nothing is worth keeping. v0.34.99–v0.34.111: **forking is the default** for `Agent`/`Handoff` with a 1,000-char target / 2,500-char brief cap (forked cap later 5,000) ([6dbab3c](https://github.com/letta-ai/letta-code/commit/6dbab3c8), [46b94de](https://github.com/letta-ai/letta-code/commit/46b94de7)); concurrent launches capped, partial results returned at max turns ([dbc00c8](https://github.com/letta-ai/letta-code/commit/dbc00c8d)); background jobs and wakes stopped on subagent timeout ([1c67902](https://github.com/letta-ai/letta-code/commit/1c679022)); a `Workflow` tool with reusable workers ([1b0ae32](https://github.com/letta-ai/letta-code/commit/1b0ae324)) whose long runs **ping a server warm-cache endpoint every ~4 min** to keep the parent's prompt cache alive, stopping on 4xx ([6737777](https://github.com/letta-ai/letta-code/commit/67377774), [cache-warmer.ts](https://github.com/letta-ai/letta-code/blob/v0.34.111/src/tools/workflow/cache-warmer.ts)). | Strength: learning is reviewable in git. | proposal (agent-maintained memory) |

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
- **Read-only auto-allow parses option syntax like the tool does**: bundled short flags (`sort -uo f`), GNU long-option prefixes (`--out=f`), sed script commands (`w file`, `e cmd`), with tests per command (**Verified**, [read-only-command-flags.ts](https://github.com/letta-ai/letta-code/blob/v0.34.111/src/permissions/read-only-command-flags.ts), [read-only-shell-flags.test.ts](https://github.com/letta-ai/letta-code/blob/v0.34.111/src/permissions/read-only-shell-flags.test.ts)). Oxgraft's `inert_reads` missed the first two (GRAFT-0228, fixed in iteration 943, trial).
- **A hard floor even in the no-prompt mode**: catastrophic deletes and disk wipes are denied before auto-approval ([destructive-command.ts](https://github.com/letta-ai/letta-code/blob/v0.34.111/src/permissions/destructive-command.ts)); corroborates GRAFT-0042/0190.
- **Input written to a live shell is a command**: `write_stdin` text is split into lines and checked against shell rules ([exec-shell-permissions.ts](https://github.com/letta-ai/letta-code/blob/v0.34.111/src/permissions/exec-shell-permissions.ts)). Oxgraft has no stdin tool today; apply this if one is added.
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
- **Guardrails are disclaimed, not guaranteed**: SECURITY.md (v0.34.111) says permission modes, the destructive-command guard and OS sandboxes "are not security boundaries" and excludes bypasses from vulnerability reports ([SECURITY.md](https://github.com/letta-ai/letta-code/blob/v0.34.111/SECURITY.md)). Oxgraft's fail-closed rule is the opposite stance; keep it testable.
- The destructive-command guard is skipped by one env var (`LETTA_CODE_DISABLE_DESTRUCTIVE_COMMAND_GUARD=1`) and covers only `Bash`-family arguments it can parse; variables other than `$HOME`/`$PWD` are dropped and the remainder judged (a bare recursive `rm -rf $X` is denied, but `rm -rf $X/build` reduces to `/build`, not a listed system dir, and is allowed), so it is a heuristic floor, not a target check ([11e438d](https://github.com/letta-ai/letta-code/commit/11e438d3)).
- Shell permission gaps fixed in this range existed until v0.34.110: `exec_command` with a non-POSIX `shell` and `write_stdin` input bypassed shell rules; `sed`/`sort`/`tree`/`xxd`/`yq` write flags passed the read-only list ([19e6616](https://github.com/letta-ai/letta-code/commit/19e66160), [b985d71](https://github.com/letta-ai/letta-code/commit/b985d716)).
- A self-editing memory can drift: reflection edits persona and behaviour rules from transcripts, and the only guard
  on content (as opposed to size) is the prompt telling the subagent to be careful.

## Change log of our reviews

| Date | Upstream range | Reviewer | Summary |
|---|---|---|---|
| 2026-12-08 | first review at v0.34.97 | autopilot review agent | Memory blocks compiled into the system prompt from a git-backed MemFS (edits apply next session; size limits via pre-commit hook); reflection subagents sandboxed to memory-write; verified secret-by-reference injection with streaming scrub; sliding-window compaction with progress check. Default permission mode unrestricted; subagent sandbox best-effort by default |
| 2026-12-08 | v0.34.97 → v0.34.98 | autopilot review agent | point release: default-on per-command PID-namespace isolation for headless shells (best-effort; landed, reverted, re-landed), files/images attachable to subagent launches and messages, subagent report persistence, handoff/trace fixes |
| 2026-12-22 | v0.34.98 → v0.34.111 | watch round 2026-12-22 | permission hardening: destructive-command floor under unrestricted mode, read-only list parses bundled/abbreviated flags and sed scripts, write_stdin and non-POSIX shells checked against rules, org command policy across external agents; SECURITY.md declares all guardrails best-effort; fork-by-default subagents with brief caps, concurrency cap, Workflow tool with prompt-cache warmer; Node CVE engine bump. GRAFT-0228: inert_reads option parsing |

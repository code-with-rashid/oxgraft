---
id: warp
repo: warpdotdev/warp
license: AGPL-3.0-only
policy: clean-room
last_reviewed: "master@81190eb"
status: partial
---

# Warp

[warpdotdev/warp](https://github.com/warpdotdev/warp) · AGPL-3.0-only (UI crates `warpui_core`/`warpui` MIT) · policy
**`clean-room`**

An "agentic development environment born out of the terminal": a Rust terminal app (GUI and a TUI) with a built-in
agent, and a host for other CLI agents (Claude Code, Codex, Gemini CLI, Pi, Muse Code). Per the FAQ, **the built-in
agent harness runs server-side and is not in this repository**, nor is Oz (the cloud orchestration layer); the repo is
the client: terminal, UI, approval surfaces, execution profiles, and the "agent driver" that runs third-party CLI agents
in cloud sandboxes.

Reviewed at the HEAD of the default branch, **`master`** (`fe7a4cc`, 2026-12-07; release tags are stale), **from the
[README](https://github.com/warpdotdev/warp/blob/fe7a4ccb453e5aa0d0d9d71921c34ed27a70f7db/README.md),
[FAQ](https://github.com/warpdotdev/warp/blob/fe7a4ccb453e5aa0d0d9d71921c34ed27a70f7db/FAQ.md), product specs
(`specs/*/PRODUCT.md`) and commit messages only**. No source file was opened (clean-room). Status `partial`: the
agent's prompts, tools and context handling are server-side and not observable from the repo.

Re-read on 2026-12-10 at `master@81190eb` (18 commits since `fe7a4cc`), again from commit messages only; nothing was
tagged in between.

## By seam

| Seam | What it does | Strength or limitation? | Graft |
|---|---|---|---|
| edit_format | Server-side; not observable. File-edit approvals show the complete proposed diff (multi-file requests as one collapsible group) and are approved or rejected as one action; "if a proposed diff cannot be computed … it must never imply that unavailable changes were reviewed" (CODE-1809 AC27–37). | Strength (approval UI) | — |
| context | Server-side. Terminal output given to the agent has **secrets redacted** by regex (a `secret_redaction` crate; user and enterprise patterns; recent commits widen API-key formats and fix a multibyte-prefix bug). | Strength | — |
| approval | **Execution profiles** with per-action autonomy (read files, execute commands, ask question, …) including `AgentDecides`; the TUI default for commands is `AgentDecides`, with a **command denylist that still overrides it** (commit d217027, with a test). Org and user denylists are merged; org rows cannot be removed by the user (REMOTE-1318). A default-on setting **`auto_approve_bypasses_command_denylist`** lets auto-approve/"fast forward" run denylisted commands without confirmation (commit 8084778). TUI approval card: `(1) yes / (2) no / (3) Other`; **shell commands can be edited in place before approval** and the edited text runs as the pending action; empty edits cannot be approved; losing focus, scrolling or resizing never approves; stale requests become inert (CODE-1809). "Autonomy speedbumps": the first time a tool needing a permission appears, an inline footer lets the user change that permission there (QUALITY-512). | Strength: edit-before-approve, focus-safe prompts, org-floor denylist. Limitation: auto-approve bypasses the denylist by default. | proposal (edit command at approval) |
| sandbox | Local agent: no sandbox mentioned in docs or specs. Cloud agents run in (pre-warmed) cloud sandboxes with a team-scoped "sandboxed-agent denylist" (commit 4010297); third-party harness sandboxes are switched off inside them ("Disable nested sandboxing for Codex ACP cloud runs … The runner provides isolation", commit 993226c). | Limitation (local); cloud isolation claimed, not verifiable here. | — |
| provider | Server-side; hosted models. BYO subscriptions for the built-in agent not supported (FAQ). | — | — |
| tools | Agent can request **long-running commands and take control of the PTY** (write to a running command, hand control back); prompts typed while the agent drives such a command are **queued until it finishes** by default (QUALITY-839). Computer use exposed to third-party harnesses through a built-in MCP server (commit 1f357e8). | Strength: interactive-command control | — |
| session | Conversations restorable; session sharing / remote control; cloud runs uploaded as transcripts. | Neutral | — |
| extension | Bundled skills (`resources/bundled/skills`), MCP (with secret redaction on saved config), CLI-agent "rich input" (`@` context, `/skills`, `/prompts`, image paste, `!` shell mode) layered over third-party agents (APP-3636..3638). | Neutral | — |
| delegation | **Hosting other CLI agents**: a PTY harness (the CLI runs as a terminal block) and an **ACP harness** that drives `claude-agent-acp`/Codex ACP adapters over the Agent Client Protocol inside the terminal session via a socket bridge, so the agent inherits env setup and stays under the terminal's interrupt/kill paths (commits 81e5532, 02668f9); falls back to PTY when no adapter is present (9dbbea4). Warp applies **its own permission policy to the hosted agent's permission requests**, so Claude ACP sessions are forced to start in Manual mode when no mode is set (7599c84). Unattended runs map Claude Code's `agent_needs_input` to **Blocked** and, when shutting down a blocked run, skip typing `/exit` + Enter because **Enter could accept a consent dialog on the user's behalf** (9ccb4e3). Harness auth preflight (`claude auth status --json`, `codex login status`) and an output scanner for runtime API failures that waits for output to stop changing before failing a run, so harness auto-retries are not killed (REMOTE-1385). | Strength: careful unattended-run semantics. | — |

## Strengths worth grafting

- **Edit the proposed shell command at the approval prompt** and run the edited text as the pending action; an empty
  edit cannot be approved; leaving the prompt never approves.
  [CODE-1809 PRODUCT.md](https://github.com/warpdotdev/warp/blob/fe7a4ccb453e5aa0d0d9d71921c34ed27a70f7db/specs/CODE-1809/PRODUCT.md)
  (behaviour only; clean-room).
- **Never answer a hosted agent's dialog by accident in unattended runs**: detect "needs input", mark the run blocked,
  and shut down without sending Enter.
  [commit 9ccb4e3](https://github.com/warpdotdev/warp/commit/9ccb4e3e39fd467e45ca4327e3c676af00389144)
- **The host's permission policy governs a hosted agent**: start Claude over ACP in Manual mode so every tool request
  reaches the host's policy. [commit 7599c84](https://github.com/warpdotdev/warp/commit/7599c843384a6fbc68cb1cd73ff496e007b9b866)
- **Org floor + user additions in one denylist**: org entries cannot be removed, users can still add.
  [commit 1314819](https://github.com/warpdotdev/warp/commit/1314819230094983469389b991af5a859d843229),
  [REMOTE-1318 PRODUCT.md](https://github.com/warpdotdev/warp/blob/fe7a4ccb453e5aa0d0d9d71921c34ed27a70f7db/specs/REMOTE-1318/PRODUCT.md)
- **Denylist outranks the agent's own judgement** (`AgentDecides`), pinned by a test.
  [commit d217027](https://github.com/warpdotdev/warp/commit/d2170271160974cb0127376b686ebec340b7cf56)
- **Failure scanner with stall confirmation**: only fail a run on an error pattern once output has stopped changing,
  so a harness that is retrying is not killed. [REMOTE-1385 PRODUCT.md](https://github.com/warpdotdev/warp/blob/fe7a4ccb453e5aa0d0d9d71921c34ed27a70f7db/specs/REMOTE-1385/PRODUCT.md)
- **Queue user prompts while the agent drives a long-running command** instead of injecting them mid-command.
  [QUALITY-839 PRODUCT.md](https://github.com/warpdotdev/warp/blob/fe7a4ccb453e5aa0d0d9d71921c34ed27a70f7db/specs/QUALITY-839/PRODUCT.md)
- **In-context permission nudges** the first time a permission matters (one-shot "speedbump").
  [QUALITY-512 PRODUCT.md](https://github.com/warpdotdev/warp/blob/fe7a4ccb453e5aa0d0d9d71921c34ed27a70f7db/specs/QUALITY-512-ask-user-question-speedbump/PRODUCT.md)

- **A resumed hosted session gets the prompt of the launch at hand.** Claude Code over ACP stores a session's system
  prompt when the session is created and reuses it on every later launch, so a prompt sent on `session/resume` or
  `session/load` was accepted and silently ignored; a resumed run therefore missed new instructions (a session-handoff
  checklist). Warp now sends the prompt on every request that opens a session with `snapshot: false`, so it is
  rendered per launch. [commit 3c6010c](https://github.com/warpdotdev/warp/commit/3c6010cd9d0d3808c412832a2039920b9ee49f37). Oxgraft's
  `pin_system_prompt` already re-pins on a changed base with a warning (GRAFT-0160, SPEC-0003 AC153/AC155).
- **Adapter notices are not model output.** pi-acp streams its extension notifications (`MCP: 1 servers connected`)
  as `agent_message_chunk`s tagged `_meta.piAcp.notify`; Warp drops them instead of appending them to the agent's reply.
  [commit 1121034](https://github.com/warpdotdev/warp/commit/11210342894a06d1d656d9b71e5f7c8ae81f7ab8)
- **Agent messages and lifecycle events from one ordered inbox**, delivered to a hosted harness in server order as one
  `[Agent inputs]` block and acknowledged in one batch only after the turn driver accepted them.
  [commit 81190eb](https://github.com/warpdotdev/warp/commit/81190ebc0986f292994b4324d7935e17501af381)

## Limitations to avoid

- With auto-approve / fast forward on, denylisted commands run without confirmation by default
  (`auto_approve_bypasses_command_denylist` defaults on).
  [commit 8084778](https://github.com/warpdotdev/warp/commit/8084778290650c50231b8f6a0ac7b77570f42bbd)
- No sandbox is documented for the local agent; isolation exists only for cloud runs, and hosted agents' own sandboxes
  are disabled there ([commit 993226c](https://github.com/warpdotdev/warp/commit/993226c2ee872a8dec201511ca8b2739c34bc44f)).
- The agent harness is closed and server-side: prompts, tools and context strategy cannot be reviewed or reproduced
  ([FAQ](https://github.com/warpdotdev/warp/blob/fe7a4ccb453e5aa0d0d9d71921c34ed27a70f7db/FAQ.md#can-i-use-codex-or-claude-models-with-my-existing-subscriptions-in-warp-or-submit-a-pr-to-add-that)).
- Secret redaction is regex-based; new key formats needed pattern updates
  ([commit 9f7afa8](https://github.com/warpdotdev/warp/commit/9f7afa853e3a01349810e42c4c1e537bfc41b6df)), so unknown
  formats pass through.
- The ACP socket bridge assumes driver, shell and agent share one OS instance; sandboxed, WSL or SSH sessions are out of
  scope ([commit 81e5532](https://github.com/warpdotdev/warp/commit/81e5532274e523554070ec46f568059bde337544)).
- Restored history inserted after bootstrap was not marked restored, so every follow-up on a prewarmed sandbox
  re-uploaded the whole conversation as shared scrollback (151 MB, past a 5 s timeout) until
  [commit 4028eee](https://github.com/warpdotdev/warp/commit/4028eee1adcacd2051e58edaf43edb1d91aca48c): replayed history must stay distinguishable from new
  output on every resume path.
- Third-party harnesses in cloud runs get the team's model gateway credentials at startup (BYOE,
  [commit 73222f5](https://github.com/warpdotdev/warp/commit/73222f58f6ee735c94937ff4202156a3e508209d)) and assignment commands can export new variables
  into the harness environment ([commit 7c3f1f9](https://github.com/warpdotdev/warp/commit/7c3f1f9e7850e430c13d478f3bd73f0826c24829)); the messages describe
  reserved-name and credential protections, but whether a hosted agent can read the gateway key is not observable here.

## Change log of our reviews

| Date | Upstream range | Reviewer | Summary |
|---|---|---|---|
| 2026-12-08 | first review at master@fe7a4cc (clean-room: README, FAQ, product specs, commit messages) | autopilot review agent | Client only; agent harness is server-side. Hosts Claude Code/Codex/Gemini/Pi via PTY and ACP harnesses with Warp's permission policy in front; edit-before-approve shell prompts; org+user denylist that beats AgentDecides; unattended needs-input → Blocked without sending Enter. Auto-approve bypasses the denylist by default; no local sandbox |
| 2026-12-10 | master@fe7a4cc → master@81190eb (18 commits; clean-room: commit messages only) | watch round agent (iterations 880–884) | Cloud-runner plumbing: shared ACP inbox for agent messages and lifecycle events, assignment commands after sandbox assignment, BYOE gateways for hosted harnesses, GitHub-verified commit publication prototype. Hosted Claude Code now gets the launch's system prompt on resume (`snapshot: false`); Pi adapter notices dropped instead of shown as model output; restored history no longer re-shared on every follow-up. No new proposal: Oxgraft already re-pins a changed base prompt on resume (GRAFT-0160) |

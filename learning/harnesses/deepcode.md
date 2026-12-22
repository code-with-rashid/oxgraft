---
id: deepcode
repo: HKUDS/DeepCode
license: MIT
policy: adapt
last_reviewed: "v2.5.0"
status: partial
---

# DeepCode

[HKUDS/DeepCode](https://github.com/HKUDS/DeepCode) · MIT · policy `adapt`

A Python coding agent from HKU's Data Intelligence Lab. It began as a research multi-agent "Paper2Code" system
and was rebuilt in mid-2026 (v2.0, 2026-08-03) as a general coding harness: one local background service on
`127.0.0.1` shared by a TUI, a Tauri desktop app, a web client and `deepcode exec`/`deepcode loop`. Its focus is
**Goals**, objectives that continue across turns and whose "complete" claim is checked: by commands the user
confirmed, which DeepCode runs itself, and optionally by an independent read-only reviewer agent. Access presets
Ask / Read only / Full access, an OS sandbox under Ask, project trust, hook approval, 14 provider templates, MCP,
skills, plugins, sub-agents (optionally in worktrees, or delegated to the Codex/Claude Code CLIs) and scheduled
automations. Several mechanisms credit other harnesses in comments (Codex for the budget wrap-up, deepseek-harness
for external CLI sub-agents).

First review at `v2.4.0` (2026-11-16, [508ce71](https://github.com/HKUDS/DeepCode/commit/508ce71cf4287265e3be41fbe31735ca998eba2b))
from README, CHANGELOG, `docs/guide/`, `docs/`, and source where marked **Verified** (policy permits). `master` was
at [9e32705](https://github.com/HKUDS/DeepCode/commit/9e327050cd7baab228b69ef82a0bb15fc3b8bf4d) (2026-12-06), not
reviewed. Partial: desktop, web, Paper2Code and plugins were not reviewed.
v2.5.0 (2026-12-15) reviewed from its [CHANGELOG](https://github.com/HKUDS/DeepCode/blob/v2.5.0/CHANGELOG.md) (eleven dated entries since v2.4.0) and the MCP
baseline module and docs (**Verified** where marked).

Base: https://github.com/HKUDS/DeepCode/blob/v2.4.0

## By seam

| Seam | What it does | Strength or limitation? | Source |
|---|---|---|---|
| edit_format | `read`, `write`, `edit` (string replace with indentation-tolerant matching) and `apply_patch`; every change shown as a diff. | Neutral | [core/harness/tools](https://github.com/HKUDS/DeepCode/tree/v2.4.0/core/harness/tools) |
| context | Automatic summary compaction near the context limit plus "microcompaction" of old tool results; `/compact`; per-session context-window cap; a drop-based history snip as the fallback; PreCompact hooks can attach context that is re-injected after compaction. Reads `AGENTS.md`/`CLAUDE.md`; project memory in `.deepcode/memory/`. | Neutral | [sessions.md](https://github.com/HKUDS/DeepCode/blob/v2.4.0/docs/guide/sessions.md), [runner.py](https://github.com/HKUDS/DeepCode/blob/v2.4.0/core/agent_runtime/runner.py) |
| approval | Presets **Ask** (default from `deepcode init`; asks before edits, commands and side effects), **Read only**, **Full access** (no approvals, no sandbox). User `deny` rules hold under every preset. File tools refuse credential locations (`~/.ssh`, `~/.aws`, `.env`, `*.pem`, …) under Ask and Read only; since 2.4.0 also through `file:` URLs, percent-encoded or not. An always-on destructive-command screen; opt-in strict screens; an opt-in, rules-only **risk evaluator** that can only turn an allow into an ask. Hook files are protected from file tools. A project's config can't select Full access, disable the sandbox or redirect model requests. | Strength | [security.md](https://github.com/HKUDS/DeepCode/blob/v2.4.0/docs/guide/security.md#access-presets), [risk_evaluator.py](https://github.com/HKUDS/DeepCode/blob/v2.4.0/core/harness/risk_evaluator.py), [CHANGELOG 2.4.0](https://github.com/HKUDS/DeepCode/blob/v2.4.0/CHANGELOG.md) |
| sandbox | Under Ask: macOS `sandbox-exec` deny-by-default by absolute path; Linux bubblewrap (writes fenced to the project and temp, network unshared by default in the backend, though the guide says network stays available for builds); **Windows Job Object only: no write restriction, writes rely on approvals**. With no backend, `wrap_shell_command` returns the command unchanged and "callers must decide whether to degrade to approval-first" (**Verified** docstring; the caller's choice not traced). Model keys hidden from shell commands by default. | Limitation on Windows / without bwrap | [security.md § sandbox](https://github.com/HKUDS/DeepCode/blob/v2.4.0/docs/guide/security.md#the-command-sandbox), [sandbox.py](https://github.com/HKUDS/DeepCode/blob/v2.4.0/core/harness/sandbox.py) |
| provider | 14 templates (OpenRouter, Requesty, Opper, Forge, Bedrock, Anthropic, OpenAI, DeepSeek, Gemini, Zhipu, DashScope, MiniMax, Ollama, vLLM) plus custom Chat Completions / Responses / Messages endpoints; `deepcode provider test --agent` checks tool calling; `providers.egress` host allowlist for model requests. 2.4.0 stops sending `temperature` to gpt-5 and o-series models. | Neutral | [models.md](https://github.com/HKUDS/DeepCode/blob/v2.4.0/docs/guide/models.md), [PROVIDER_CONNECTIONS.md](https://github.com/HKUDS/DeepCode/blob/v2.4.0/docs/PROVIDER_CONNECTIONS.md) |
| tools | `grep`, `glob`, shell, web, plan, diagnostics (`py_compile`, `ruff`), user input, goal tools, code mode, `spawn_agent`/`wait_agent`. **Evidence ledger** (**Verified**): each (call, result-fingerprint) pair is counted; a reminder after 3 identical results for a call; a **warning after 8 and a stop after 12 results in a row the model had already seen**, and after 30/40 calls in a row it had already made. Calls that wait on other work don't count; a first repeat of a call made before the last compaction doesn't count (its result left the context) but doesn't reset either. Motivated by a run that alternated two commands 741 times in one turn. Advisory text never quotes tool output. | Strength | [evidence_ledger.py](https://github.com/HKUDS/DeepCode/blob/v2.4.0/core/agent_runtime/evidence_ledger.py), [goals-and-headless.md](https://github.com/HKUDS/DeepCode/blob/v2.4.0/docs/guide/goals-and-headless.md#goals--an-objective-the-session-keeps) |
| session | Sessions in `~/.deepcode/sessions/<id>/session.jsonl`; state in SQLite; turns run in the service, so a closed client doesn't stop work and approvals can be answered from another client; stopping a turn kills its process tree; after a crash, interrupted turns are settled without re-running side effects. **Goals**: one per session, token budget and/or active-time budget; **once spent, one more answer without tools** reporting what finished, what was verified and how, and what is left, "only what the tool results … show" (**Verified**, credited to Codex); without a budget, at most 20 automatic continuations; stops as blocked after 3 continuations with no successful step; the agent may report "blocked" only from the third turn; a restart pauses an active Goal. **Completion checks**: the agent proposes a checklist (requirement + command), nothing runs until the user confirms; on each "complete" claim DeepCode runs the commands itself as argv (no shell), or, for user-typed shell syntax, under **`bash -o pipefail -c`** so `pytest | tail` can't hide a failure (**Verified**); 10 min per command, 30 min total, leftovers killed. Optional reviewer agent with no edit tools, read-only workspace and no network, judging each requirement; stops as blocked after 3 rejected claims with no file change between, or 10 in all. | Strength | [goals-and-headless.md](https://github.com/HKUDS/DeepCode/blob/v2.4.0/docs/guide/goals-and-headless.md), [goal_checks.py](https://github.com/HKUDS/DeepCode/blob/v2.4.0/core/agent_runtime/goal_checks.py), [runner.py](https://github.com/HKUDS/DeepCode/blob/v2.4.0/core/agent_runtime/runner.py) |
| extension | Skills from `.agents/skills` and `~/.agents/skills` with eight bundled; plugins packaging skills and MCP servers (warning on secret-like literals); MCP over stdio, SSE and Streamable HTTP with a bundled catalog (entries added disabled) and OAuth; `deepcode mcp list` flags unpinned `npx`/`uvx` packages; `deepcode mcp serve`. **v2.5.0: what each MCP server tells the model (tool descriptions, input schemas, hints, server instructions) is recorded on first connection and compared on every later one**; `mcp list` marks a changed server, `mcp review` shows before/now with hidden characters written out, a change stays reported until accepted with a token bound to the exact text shown; advisory, tools keep working (**Verified**, [tool_baseline.py](https://github.com/HKUDS/DeepCode/blob/v2.5.0/core/mcp/tool_baseline.py), [MCP.md](https://github.com/HKUDS/DeepCode/blob/v2.5.0/docs/integrations/MCP.md#when-a-server-changes-what-it-says)). Tool schemas fingerprinted, look-alike tools across servers reported; hook text added to the context capped, overflow saved to a file. Repository hooks (`.deepcode/hooks.json`, `.claude/settings.json`) run only after approval and stop when they change until re-approved. Scheduled automations. | Strength (hook re-approval, unpinned-package flag, MCP change review) | [skills-and-memory.md](https://github.com/HKUDS/DeepCode/blob/v2.4.0/docs/guide/skills-and-memory.md), [MCP.md](https://github.com/HKUDS/DeepCode/blob/v2.4.0/docs/integrations/MCP.md), [security.md § Hooks](https://github.com/HKUDS/DeepCode/blob/v2.4.0/docs/guide/security.md#hooks) |
| delegation | `spawn_agent` runs sub-agents concurrently (`wait_agent` collects), optionally in an isolated worktree, with a tool subset and an output schema; agent presets narrow tools. External backends run the Codex or Claude Code CLI as one-shot sub-agents with a credential-scrubbed environment and a 30-minute wall clock. A Goal "complete" claim made while sub-agents run is not recorded (judged anyway after 3 such claims). | Neutral | [spawn_agent.py](https://github.com/HKUDS/DeepCode/blob/v2.4.0/core/harness/tools/spawn_agent.py), [external_backend.py](https://github.com/HKUDS/DeepCode/blob/v2.4.0/core/harness/agents/external_backend.py) |

## Strengths worth grafting

- **A spent budget still gets one answer, without tools**, saying what finished, what was verified and how, and
  what is left, reporting only observed results ([runner.py](https://github.com/HKUDS/DeepCode/blob/v2.4.0/core/agent_runtime/runner.py),
  [goals-and-headless.md](https://github.com/HKUDS/DeepCode/blob/v2.4.0/docs/guide/goals-and-headless.md#goals--an-objective-the-session-keeps)).
  Proposed as GRAFT-0191.
- **Stop when tool results keep bringing nothing new**, counted on (call, result) pairs, so loops of varied calls
  with the same evidence are caught where call-identity guards miss them ([evidence_ledger.py](https://github.com/HKUDS/DeepCode/blob/v2.4.0/core/agent_runtime/evidence_ledger.py)).
  Proposed as GRAFT-0192.
- **Checks the harness runs itself can't be fooled by a pipeline**: argv without a shell, or `bash -o pipefail -c`
  ([goal_checks.py](https://github.com/HKUDS/DeepCode/blob/v2.4.0/core/agent_runtime/goal_checks.py)). Proposed as
  GRAFT-0193 (avoid).
- **User-confirmed completion checklist** proposed by the agent, then run by the harness on every "done" claim.
  Oxgraft has the run-by-harness half (`verify_command`, `--until`, finish check: GRAFT-0039, GRAFT-0054) and a
  rubric grader (GRAFT-0163); a model-proposed, user-confirmed list is a UX extension, not proposed now.
- **Repository hooks stop running when they change** until re-approved ([security.md](https://github.com/HKUDS/DeepCode/blob/v2.4.0/docs/guide/security.md#hooks)).
  Oxgraft already trusts executable config by fingerprint (GRAFT-0118).
- **`mcp list` flags unpinned `npx`/`uvx` servers** ([security.md](https://github.com/HKUDS/DeepCode/blob/v2.4.0/docs/guide/security.md#mcp-servers-and-plugins)).
  Small; could join `oxgraft doctor`.
- (v2.5.0) **Notice when an MCP server changes what it tells the model**, after the user first saw it (an unpinned package update, a "rug pull"): records keyed by server name, config origin and command/URL, kept per repository, accepted explicitly ([tool_baseline.py](https://github.com/HKUDS/DeepCode/blob/v2.5.0/core/mcp/tool_baseline.py), [MCP.md](https://github.com/HKUDS/DeepCode/blob/v2.5.0/docs/integrations/MCP.md#when-a-server-changes-what-it-says)). Oxgraft trusts workspace config by fingerprint (GRAFT-0118) but nothing covers what a trusted server *says* later; no graft found. Worth proposing after the Unicode-tag graft (goose, this round); not drafted now (two-draft limit).
- (v2.5.0) Permission hardening, all reported in one issue ([#326](https://github.com/HKUDS/DeepCode/issues/326), [CHANGELOG](https://github.com/HKUDS/DeepCode/blob/v2.5.0/CHANGELOG.md)): a project's config can only tighten the user's rules (a looser preset is left out and named); file tools refuse the user's settings file however the path is spelled; a `code` program reaches only the tools the session offers, and `code`/`bash_output`/`bash_kill` exist only where `bash` does; sub-agents without a tool list inherit the parent's, not the full set; the memory folder isn't followed through a repository-shipped link. Oxgraft: untrusted workspaces can't pick model or profile (GRAFT-0034/0051) and subagents fail closed (GRAFT-0144); not re-checked here.
- (v2.5.0) An argument a tool doesn't declare is reported to the model instead of dropped silently (#330). Not checked in Oxgraft.
- (v2.5.0) Command policy files whose rules carry must-match / must-not-match examples, rejected at load when a rule fails its own examples (#319, #349); a file that can't be loaded asks about every command instead of being ignored.
- (v2.5.0) Compaction carries the user's own earlier requests word for word, surviving a second compaction (#303). Close to GRAFT-0222 (recent tail kept verbatim).

## Limitations to avoid

- **No write confinement on Windows**: the Job Object only cleans up process trees, so shell writes under Ask rely
  on approvals alone; with no backend the command is returned unwrapped
  ([sandbox.py](https://github.com/HKUDS/DeepCode/blob/v2.4.0/core/harness/sandbox.py)). Oxgraft refuses rather than
  running unconfined.
- **`logs/llm.jsonl` keeps the first 2,000 characters of every request and response** on disk
  ([security.md](https://github.com/HKUDS/DeepCode/blob/v2.4.0/docs/guide/security.md#where-your-data-lives)), which can
  include file contents and command output with secrets.
- **The `rule` verifier reads only the last command's exit code**, so `pytest | tail` reads as passed; the docs ask the
  agent to avoid pipes rather than fixing it ([goals-and-headless.md](https://github.com/HKUDS/DeepCode/blob/v2.4.0/docs/guide/goals-and-headless.md#a-verifier)).
- A local service with a web sign-in link and long-lived background work widens the attack surface compared with a
  single process (mitigated by `127.0.0.1`, Host checks, one-time links, a strict CSP).
- Docs and guide differ on sandbox network: the backend unshares the network by default, the guide says network
  stays available; unverified which applies to Ask.
- Until v2.5.0 a repository's `deepcode_config.json` could turn the user's `deny` or `ask` into `allow` and pick a looser preset, and a `code` program could call tools a preset had removed ([CHANGELOG](https://github.com/HKUDS/DeepCode/blob/v2.5.0/CHANGELOG.md)). Testable: "a tool removed from the session is unreachable from every indirect caller (scripts, sub-agents, skills)".
- MCP change review is advisory: a changed description is used before the user reads it ([MCP.md](https://github.com/HKUDS/DeepCode/blob/v2.5.0/docs/integrations/MCP.md#when-a-server-changes-what-it-says)).

## Change log of our reviews

| Date | Upstream range | Reviewer | Summary |
|---|---|---|---|
| 2026-12-09 | first review at v2.4.0 | autopilot review agent | Python, MIT, local service with TUI/desktop/web/exec clients. Goals with user-confirmed checks DeepCode runs itself (argv or `bash -o pipefail`), optional read-only reviewer, budgets with a tool-less wrap-up answer, an evidence ledger that stops after 12 already-seen results. Limits: no write confinement on Windows, LLM request/response prefixes logged to disk. Proposed GRAFT-0191 to GRAFT-0193 |
| 2026-12-22 | v2.4.0 → v2.5.0 (CHANGELOG, 11 dated entries; MCP baseline source) | watch round agent (2026-12-22) | MCP tool-definition change review (verified; new to Oxgraft, not drafted this round), project config can only tighten, file tools can't edit user settings, `code` reaches only offered tools, sub-agents inherit parent tools, unknown arguments reported, policy files with self-tests, compaction keeps user words, background bash, `web_search`, notebook edits. Nothing drafted |

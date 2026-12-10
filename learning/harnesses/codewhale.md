---
id: codewhale
repo: codewhale-hq/Codewhale
license: MIT
policy: adapt
last_reviewed: "v0.10.5"
status: reviewed
---

# Codewhale

[codewhale-hq/Codewhale](https://github.com/codewhale-hq/Codewhale) · MIT · policy `adapt`

A Rust terminal coding agent (formerly **DeepSeek TUI**, renamed at v0.8.41) with a TUI, headless `codewhale exec`,
a local web client, a Runtime HTTP API, ACP and a GitHub review bot sharing one engine. DeepSeek's `deepseek-flash` is
the default model, but 40+ providers are built in. Best known for one "permission dial" (Ask → Accept Edits → Plan →
Auto-Review → Full Access) with a long written authorization order, a model-reviewer posture (Auto-Review), session
**receipts**, a pinned prompt-cache prefix, code mode (`execute_tools`, a JS program that calls several tools through
the normal gate), sub-agent fleets and a large plugin system that imports DeepSeek Harness packages. Very fast moving:
~15.5k commits since January 2026 and 1,430 more on `main` since this tag. It ships code adapted from pi (MIT), Codex
(Apache-2.0) and DeepSeek Harness (MIT), listed in
[THIRD_PARTY_NOTICES.md](https://github.com/codewhale-hq/Codewhale/blob/v0.10.4/THIRD_PARTY_NOTICES.md); check it
before adapting a file.

First review at `v0.10.4` (2026-11-23, [48669ad](https://github.com/codewhale-hq/Codewhale/commit/48669ad108fafba60fc6c2666c4c5f6593e53acf))
from README, `docs/`, CHANGELOG, commit messages, and source where marked **Verified** (policy permits).

Base: https://github.com/codewhale-hq/Codewhale/blob/v0.10.4

v0.10.5 (2026-12-05 in its CHANGELOG, tagged 2026-12-07; ~1,430 commits) reviewed from
[CHANGELOG.md](https://github.com/codewhale-hq/Codewhale/blob/v0.10.5/CHANGELOG.md), the merge log and source where marked **Verified**; see "Release v0.10.5" below.

Note on tags: the repository also carries stray `codex-rs-…`, `rust-v…` tags from Codex; releases are `vX.Y.Z`.

## By seam

| Seam | What it does | Strength or limitation? | Source |
|---|---|---|---|
| edit_format | `edit` takes `path` + `edits[]` and applies all replacements, which must be unambiguous, against **one original snapshot**; `write` replaces whole files. One canonical name per operation; old aliases (`TodoWrite`, `checklist_*`, …) stay registered but hidden so saved transcripts replay. | Neutral (Oxgraft has batched edits) | [TOOL_SURFACE.md](https://github.com/codewhale-hq/Codewhale/blob/v0.10.4/docs/TOOL_SURFACE.md), [TOOL_LIFECYCLE.md](https://github.com/codewhale-hq/Codewhale/blob/v0.10.4/docs/TOOL_LIFECYCLE.md) |
| context | **Pinned prefix**: system prompt + tool catalog are composed once and change only on a declared op (`change:model`, `change:mode`, `change:goal`, `change:tool_surface`, `resume`). No mid-loop system-prompt refresh. Workspace drift (new files, edited AGENTS.md lines, skills, memory) arrives at the **start of the next user turn** as one `<context_update>` user message with a bounded `+`/`-` diff, delivered once. AGENTS.md/CLAUDE.md are no longer in the system prompt at all: they are a `<system-reminder>` user message (≤64 KiB), re-sent when they change. Undeclared header changes are logged as `drift:<component>`, the old pin is kept so the miss stays visible, and `/cache stats` warns. Compaction first saves the original messages to a session artifact (**a failed write aborts compaction**) and the model can read them back with `context_archive_search` / `context_archive_get`. | Strength | [CACHE.md](https://github.com/codewhale-hq/Codewhale/blob/v0.10.4/docs/CACHE.md), [c155584](https://github.com/codewhale-hq/Codewhale/commit/c1555845858128c99a1cb9b4e050cb6e15c531be), [647f14e](https://github.com/codewhale-hq/Codewhale/commit/647f14e057e62ccc2822c1857ee0382986325ace), [CONFIGURATION.md](https://github.com/codewhale-hq/Codewhale/blob/v0.10.4/docs/CONFIGURATION.md) |
| approval | A written **9-layer authorization order** (posture → tool admission → hooks `deny > ask > allow` → registered baseline → typed `permissions.toml` → Auto-Review + built-in floor → repository law → human → sandbox), monotonic after the typed layer. Typed rules pick by source layer (`User > Agent > Builtin`), then `deny > ask > allow`, then specificity. **While any deny rule exists, a command whose command word can't be read statically (variable, substitution, glob, `alias`/`hash`) is refused.** A project overlay may only tighten approval/sandbox/shell. Built-in floor (outside Full Access): **hidden-Unicode in a shell command or its stdin is refused outright**, naming the code point and position; `curl`/`wget` uploading a credential file or secret-named variable is a forced card no "always" can answer; publish commands and unattended destructive actions are held. Default posture is **Accept Edits** (file edits in a git repo without asking). | Strength (ordering contract with named tests), limitation (default posture) | [AUTHORIZATION_ORDER.md](https://github.com/codewhale-hq/Codewhale/blob/v0.10.4/docs/AUTHORIZATION_ORDER.md), [53ae156](https://github.com/codewhale-hq/Codewhale/commit/53ae15645ca8c88d3af0f4f23c8d49dc0c4cf651), [README](https://github.com/codewhale-hq/Codewhale/blob/v0.10.4/README.md#how-it-stays-safe) |
| approval (Auto-Review) | Deterministic floor first (routine test/build commands allowed; protected paths, instruction files, pushes, named soft rules `force-push`, `git-discard`, `print-credentials`, `secret-commit`, … held), then a one-shot **reviewer model** with no tools. The reviewer sees the exact call, earlier non-read actions, **what the person typed** and project instructions **captured and hashed at session start**, all marked untrusted; it **never sees tool output, `@file` bodies, skills or assistant prose**, so injected text can't argue for itself. Broad allow rules are suspended while Auto-Review is on. Review failure opens the normal card when a person is present, otherwise fails closed. **3 blocks in a row / 20 per conversation / 3 unavailable reviews → drops back to Ask**; unattended runs end as interrupted. One-use retry grants bound to `(tool, call_digest)`. | Strength in design; still an LLM gate (no published accuracy numbers) | [AUTO_REVIEW.md](https://github.com/codewhale-hq/Codewhale/blob/v0.10.4/docs/AUTO_REVIEW.md), [0a97982](https://github.com/codewhale-hq/Codewhale/commit/0a97982e10af8cfe54ca8caf968cc7c952a3a0bf), [93d20a5](https://github.com/codewhale-hq/Codewhale/commit/93d20a55bccfbbc354faa680cf7d578ffb6a0a84) |
| sandbox | macOS Seatbelt; Linux bubblewrap by default; **no OS sandbox on Windows**. Posture picks the sandbox (Ask/Auto-Review `workspace-write`, Plan `read-only`, Full Access none); config can only narrow it. **Where no wrapper is available (Linux without bwrap, Windows) `workspace-write` runs unenforced**; only `read-only` is refused. `exec --auto` means Full Access unless a sandbox is added. | Limitation: fails open for workspace-write | [SANDBOX.md](https://github.com/codewhale-hq/Codewhale/blob/v0.10.4/docs/SANDBOX.md#policies-and-fallbacks), [TOOL_SURFACE.md](https://github.com/codewhale-hq/Codewhale/blob/v0.10.4/docs/TOOL_SURFACE.md#local-code-execution) |
| provider | 40+ providers, OpenAI-compatible endpoints, Ollama/vLLM/SGLang; `/model auto` per-turn router. **429 recovery has its own budget** (20 attempts / 600 s, 5→60 s with jitter) separate from transport retries; numeric and **HTTP-date** `Retry-After` plus JSON reset fields; a server minimum beyond the remaining budget is **returned at once instead of being shortened** to the local cap; pauses capped at 3600 s. **Quota/billing errors are not retried**, and `insufficient_quota` is read per provider (billing on OpenAI, a rate limit on DashScope/Qwen) with independent billing phrases winning (**Verified**). A request with no response headers within 180 s is retried once. | Strength | [rate-limit-retries.md](https://github.com/codewhale-hq/Codewhale/blob/v0.10.4/docs/rate-limit-retries.md), [rate_limit.rs](https://github.com/codewhale-hq/Codewhale/blob/v0.10.4/crates/engine/src/llm_client/rate_limit.rs), [CHANGELOG 0.10.4](https://github.com/codewhale-hq/Codewhale/blob/v0.10.4/CHANGELOG.md) |
| tools | 12 eager native tools (`read`, `write`, `edit`, `list_dir`, `file_search`, `grep_files`, `bash`, `agent`, `todo_write`, `create_goal`, `present`, `load_skill`) plus synthetic `tool_search`; web, GitHub, `rlm` (persistent Python), MCP and plugin tools deferred. The eager set is identical across modes (Plan refuses calls instead of removing tools) so the cache prefix survives mode switches; written rationale is the "weaker-model problem" with near-duplicate names. **Code mode** (`execute_tools`, on by default): a JS program calls tools via `tools.call`, every nested call goes through the full gate, approvals suspend the program, and the result carries a per-call receipt. `bash` has `background` + `task_shell_wait` (multi-task `any`/`all`). | Strength (catalog discipline); code mode adds a JS runtime to the trusted base | [TOOL_SURFACE.md](https://github.com/codewhale-hq/Codewhale/blob/v0.10.4/docs/TOOL_SURFACE.md), [TOOL_LIFECYCLE.md](https://github.com/codewhale-hq/Codewhale/blob/v0.10.4/docs/TOOL_LIFECYCLE.md#5-active-catalog-budget-per-mode-per-provider) |
| session | **Receipts** (`/receipts`, `codewhale receipts --last`, Runtime API): files changed, commands, web/MCP calls, agents, **each approval and who decided it** (you / session rule / ran without asking under posture X / blocked by rule), failures, tokens and cost, plus an explicit "Not recorded" list. Read-only over existing records. `/undo` per request, `/restore` snapshots (needs trust or Full Access), `sessions migrate` when a workspace moves. | Strength | [RECEIPTS.md](https://github.com/codewhale-hq/Codewhale/blob/v0.10.4/docs/RECEIPTS.md), [receipts.rs](https://github.com/codewhale-hq/Codewhale/blob/v0.10.4/crates/engine/src/receipts.rs) |
| extension | MCP (deferred; bounded discovery for unstarted servers), skills, hooks on 15 events (strict matching hook with no verdict fails closed), Claude Code and DeepSeek Harness plugin compatibility with review-by-hash install that lands **disabled and untrusted**; opt-in memory. | Neutral (very large surface) | [HOOKS.md](https://github.com/codewhale-hq/Codewhale/blob/v0.10.4/docs/HOOKS.md), [PLUGINS.md](https://github.com/codewhale-hq/Codewhale/blob/v0.10.4/docs/PLUGINS.md), [MEMORY.md](https://github.com/codewhale-hq/Codewhale/blob/v0.10.4/docs/MEMORY.md) |
| delegation | `agent` tool with roles, context forking, worktree isolation, per-role models, concurrency cap and a rate-limit governor per provider route; `explore` children default to 24 steps; returning sub-agents get one calls-only Auto-Review pass. Fleets of named agents and checked-in workflows. | Neutral | [SUBAGENTS.md](https://github.com/codewhale-hq/Codewhale/blob/v0.10.4/docs/SUBAGENTS.md), [FLEET.md](https://github.com/codewhale-hq/Codewhale/blob/v0.10.4/docs/FLEET.md) |

## Strengths worth grafting

- **Quota and billing errors fail fast; long server waits are honoured, not shortened**: a separate 429 budget, HTTP-date `Retry-After`, hint beyond budget returned at once, per-provider reading of `insufficient_quota` ([rate-limit-retries.md](https://github.com/codewhale-hq/Codewhale/blob/v0.10.4/docs/rate-limit-retries.md), [rate_limit.rs](https://github.com/codewhale-hq/Codewhale/blob/v0.10.4/crates/engine/src/llm_client/rate_limit.rs)).
- **Pinned header, drift delivered as `<context_update>` at the next user turn, instructions as a user-role message**, and every prefix change attributed to a named reason ([CACHE.md](https://github.com/codewhale-hq/Codewhale/blob/v0.10.4/docs/CACHE.md), [c155584](https://github.com/codewhale-hq/Codewhale/commit/c1555845858128c99a1cb9b4e050cb6e15c531be), [647f14e](https://github.com/codewhale-hq/Codewhale/commit/647f14e057e62ccc2822c1857ee0382986325ace)). Evidence for the queued "live AGENTS.md changes" item.
- **Refuse hidden Unicode in shell commands** before any approval, with the code point and position in the reason; emoji ZWJ sequences allowed ([53ae156](https://github.com/codewhale-hq/Codewhale/commit/53ae15645ca8c88d3af0f4f23c8d49dc0c4cf651), [sanitize.rs](https://github.com/codewhale-hq/Codewhale/blob/v0.10.4/crates/sanitize/src/sanitize.rs)).
- **Credential uploads via `curl`/`wget`** (`-d @.env`, `--upload-file ~/.ssh/id_rsa`, secret-named variables) are a forced prompt no "always" answers ([53ae156](https://github.com/codewhale-hq/Codewhale/commit/53ae15645ca8c88d3af0f4f23c8d49dc0c4cf651)). Evidence for GRAFT-0150.
- **Receipts that say who decided each approval**, and count what ran without asking under which posture ([RECEIPTS.md](https://github.com/codewhale-hq/Codewhale/blob/v0.10.4/docs/RECEIPTS.md)).
- **Deny rules refuse command words they can't read statically** while any deny rule is configured ([AUTHORIZATION_ORDER.md](https://github.com/codewhale-hq/Codewhale/blob/v0.10.4/docs/AUTHORIZATION_ORDER.md#typed-permission-rule-selection)). Oxgraft's ordered rules already deny uninspectable commands.
- **Reviewer-model design if Oxgraft ever adds one**: evidence limited to the call, the person's own messages and hashed start-of-session instructions, never tool output; breaker back to Ask after 3 consecutive blocks ([AUTO_REVIEW.md](https://github.com/codewhale-hq/Codewhale/blob/v0.10.4/docs/AUTO_REVIEW.md)).
- **Compaction archives the original messages first and aborts if the write fails**; the model can search and page the archive ([CONFIGURATION.md](https://github.com/codewhale-hq/Codewhale/blob/v0.10.4/docs/CONFIGURATION.md)). Corroborates the queued `recall` item (hermes A).
- **Sandbox hides credential stores by default** (`~/.ssh`, `~/.aws`, `.env`, `.env.*`; placeholders such as
  `.env.example` exempt) (v0.10.5, [policy.rs](https://github.com/codewhale-hq/Codewhale/blob/v0.10.5/crates/sandbox/src/policy.rs#L106)). GRAFT-0212.
- **Keystrokes already in flight when an approval appears don't decide it** (750 ms Enter guard, v0.10.5
  [CHANGELOG](https://github.com/codewhale-hq/Codewhale/blob/v0.10.5/CHANGELOG.md), #5293). GRAFT-0213 takes the rule for Oxgraft's line-based prompt.
- **A written, tested authorization order** with named regression tests per layer ([AUTHORIZATION_ORDER.md](https://github.com/codewhale-hq/Codewhale/blob/v0.10.4/docs/AUTHORIZATION_ORDER.md#regression-coverage)).

## Limitations to avoid

- **`workspace-write` runs unconfined when no sandbox wrapper exists** (Linux without bubblewrap, Windows); only `read-only` is refused ([SANDBOX.md](https://github.com/codewhale-hq/Codewhale/blob/v0.10.4/docs/SANDBOX.md#policies-and-fallbacks)). Oxgraft fails closed here.
- **Default posture applies file edits without asking**, and `exec --auto` means Full Access with no sandbox ([README](https://github.com/codewhale-hq/Codewhale/blob/v0.10.4/README.md#quickstart)).
- **Typed rule source beats action**: a user-layer `allow` overrides an agent-layer `deny` ([AUTHORIZATION_ORDER.md](https://github.com/codewhale-hq/Codewhale/blob/v0.10.4/docs/AUTHORIZATION_ORDER.md#typed-permission-rule-selection)). Deny-wins across all sources is easier to reason about.
- Auto-Review is an LLM gate with no published accuracy or false-allow numbers; the floor and breaker carry the safety.
- **Huge surface and policy text**: the authorization order is a single table row of several hundred words; voice, pets, IM bridges, a plugin marketplace and a JS runtime for code mode all sit in the same binary. The 0.10.3 notes overstated DeepSeek Harness plugin compatibility (2 of 32 packages activated), corrected in 0.10.4 ([CHANGELOG](https://github.com/codewhale-hq/Codewhale/blob/v0.10.4/CHANGELOG.md)).
- **Enter allows by default on the v0.10.5 approval bar**; the 750 ms guard is a mitigation, and deny-by-default is
  opt-in (`[approval] default_selection = "deny"`) ([CHANGELOG](https://github.com/codewhale-hq/Codewhale/blob/v0.10.5/CHANGELOG.md)).
- **Path rules cover only the tool they name, the workspace boundary does not confine shell reads, and local MCP
  servers run without a sandbox wrapper**, per the corrected v0.10.5 docs (#7575, #7576).
- Fast-moving docs: `TOOL_LIFECYCLE.md` is kept as a historical record with expired file:line citations, so you have to check which docs are current.

## Release v0.10.5

What matters to a coding harness, compared with Oxgraft:

- **Sandbox denies reads of credential stores by default**: named profiles (`workspace`, `read-only`, `strict`,
  `off`), a repo `.codewhale/sandbox.toml` that can only tighten, and default-blocked `~/.ssh`, `~/.aws`, `.env`,
  `.env.*` in Seatbelt and bubblewrap (**Verified**: `DEFAULT_DENY_GLOBS` in
  [policy.rs](https://github.com/codewhale-hq/Codewhale/blob/v0.10.5/crates/sandbox/src/policy.rs#L106); a file-tool [read_guard.rs](https://github.com/codewhale-hq/Codewhale/blob/v0.10.5/crates/sandbox/src/read_guard.rs)
  that follows symlinks and hard links, compares path components and folds case). Placeholders such as
  `.env.example` were exempted in the last commit because the deny broke `git status`
  ([1a240bc](https://github.com/codewhale-hq/Codewhale/commit/1a240bccffe6721d22e74a93f4e5c1927379b8b1)).
  **Gap in Oxgraft** (by reading): `workspace_write` binds `/` read-only, so a sandboxed command can read
  `~/.ssh/id_*` and `~/.aws/credentials`. Proposed as **GRAFT-0212**.
- **Approval bar: Enter allows, but an Enter that arrives within 750 ms of the bar appearing, or right after other
  typing, is ignored** so a held, in-flight or pasted Enter can't approve; `default_selection = "deny"` makes Enter
  refuse (#5293). Oxgraft's Enter already denies, but **typed-ahead text answers its prompts** (by reading:
  `TerminalApprover::ask` reads the next stdin line, nothing discards earlier input, and "ok …"/"sure …"/"go …"
  count as yes). Proposed as **GRAFT-0213**; trial since iteration 716 (terminal prompts set aside lines read
  within 750 ms and, on Unix, discard unread input).
- **Language servers start only in a folder the user approved for that exact command line** (`/lsp approve`), because
  a server runs project build scripts outside the sandbox. Oxgraft (GRAFT-0165) already takes the program only from
  user config, never project-local, runs it under the shell's sandbox or refuses, and asks approval; converging.
- **`PreCompact` hook** (16 hook events). Oxgraft's hooks have no compaction event; low value without a use case.
- **Model-assisted `prune_context` tool** (offload/remove older context at ≥50 % with tool-pair protection) and
  auto-compaction raised to 85 %; a per-turn `[harness]` meter (step, context use, tokens, cost) injected
  request-scoped without changing history. Oxgraft already has a turn meter (`crates/oxgraft-core/src/turn_meter.rs`)
  and compaction; a model-driven prune conflicts with append-only history. Not proposed.
- **Sub-agents**: worktree isolation inherited down the delegation chain, overlapping sibling write claims serialized,
  unbounded commands refused while peers hold claims in the same worktree, interrupted children release claims
  (#7718, #7733); Fleet boards, `@mention` wake, model hot-switching. Oxgraft's writing subagents each get their own
  worktree (GRAFT-0176), so there are no shared claims to manage.
- **Hardening**: refuse ambiguous `fim_edit` anchors (Oxgraft's edits already fail on ambiguous matches), refuse binary
  payloads in `read` (Oxgraft does), **decode shell output with UTF-8 state kept across polls** (#7731). Oxgraft's
  `bash_output` decodes each poll's new bytes with `from_utf8_lossy` and marks them all shown
  (`crates/oxgraft-tools/src/background.rs`), so a multibyte character split between two polls becomes two U+FFFD:
  a bug to fix, testable as "a 3-byte character written one byte per poll reads back intact".
- **Docs honesty**: the permission and sandbox pages were corrected to say which control covers which surface (path
  rules only cover the tool they name, the workspace boundary doesn't confine shell reads, operator hooks don't gate
  sub-agents, local MCP servers run unsandboxed) (#7575, #7576). A useful checklist for Oxgraft's own docs.
- **Providers**: Gemini native `generateContent` streaming with thought signatures, Cloudflare 525 retried as
  pre-dispatch, "rate increased too quickly" read as a rate limit on 400/429/499–599, `x-should-retry: false` honoured
  only on HTTP errors, opt-in unknown-outcome stream retries (default 0). Also: workflows and code mode moved from JS to
  an embedded Rust Python sandbox (Monty) with no filesystem, shell or network; `verify` tool removed in favour of a
  read-only verifier sub-agent; runtime token moved from `--auth-token` (visible in process listings) to an env file.

## Change log of our reviews

| Date | Upstream range | Reviewer | Summary |
|---|---|---|---|
| 2026-12-08 | first review at v0.10.4 | autopilot review agent | Rust, ex-DeepSeek TUI, MIT. Permission dial with a documented 9-layer authorization order; Auto-Review reviewer that never sees tool output and falls back to Ask after 3 blocks; hidden-Unicode and credential-upload floor; pinned cache prefix with `<context_update>` drift messages; quota-aware 429 recovery; receipts with approval provenance; code mode. Limits: workspace-write unenforced without a wrapper, edits auto-applied by default |
| 2026-12-09 | v0.10.4..v0.10.5 | release triage agent | CHANGELOG, merge log, two source files. Default sandbox read deny for `~/.ssh`/`~/.aws`/`.env*`; Enter-allows approval bar with a 750 ms type-ahead guard; LSP only after per-folder approval; PreCompact hook; `prune_context` tool and `[harness]` meter; sub-agent write claims; shell UTF-8 decode state; docs corrected on what each control covers. Proposed GRAFT-0212 (sandbox hides credential stores) and GRAFT-0213 (type-ahead never answers an approval); noted a `bash_output` UTF-8 split bug |

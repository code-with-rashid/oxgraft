---
id: deepagents
repo: langchain-ai/deepagents
license: MIT
policy: adapt
last_reviewed: "deepagents-code==0.2.29"
status: partial
---

# Deep Agents

[langchain-ai/deepagents](https://github.com/langchain-ai/deepagents) · MIT · policy `adapt`

LangChain's opinionated agent harness on top of LangChain `create_agent()` and the LangGraph runtime: a Python SDK
(`libs/deepagents`, `create_deep_agent()`) that assembles a middleware stack (todos, filesystem, subagents,
summarization, skills, memory, prompt caching, human-in-the-loop), plus a terminal coding agent `deepagents-code`
(`dcode`, `libs/code`), an ACP adapter, the Talon assistant, and an eval suite with Harbor / Terminal-Bench 2.x runs
(`libs/evals`). Best known for the "harness engineering" Terminal-Bench work and for middleware-as-extension.

First review at `deepagents-code==0.2.18` (2026-12-07,
[07da176](https://github.com/langchain-ai/deepagents/commit/07da17602b844f74873bb3d8efd3a373b69864c3)) from
`libs/ARCHITECTURE.md`, READMEs, `libs/code/CHANGELOG.md`, commit messages, and source where marked **Verified**
(policy permits). Main was at 0e45340 (2026-12-08). Status `partial`: the blog post
[Improving Deep Agents with harness engineering](https://blog.langchain.com/improving-deep-agents-with-harness-engineering/)
could not be fetched from this session (host not allowed), so its headline numbers are **not** recorded here; the
Terminal-Bench evidence below comes from commit messages in the repo, which describe later TB-2.1 trace analyses.

Base: https://github.com/langchain-ai/deepagents/blob/deepagents-code%3D%3D0.2.18

**0.2.18 → 0.2.19** (23 commits, 2026-12-09; [libs/code/CHANGELOG.md](https://github.com/langchain-ai/deepagents/blob/deepagents-code%3D%3D0.2.19/libs/code/CHANGELOG.md)).
`dcode` itself changed little; most commits are the Talon assistant (`libs/talon`). **Verified** from commit messages and diffs:

- **ACP mode ran MCP tools with no approval prompt** ([#8257](https://github.com/langchain-ai/deepagents/pull/8257)):
  the ACP entry point built `create_cli_agent` arguments by hand and never passed `mcp_tools`, so approval gates (built
  only from `mcp_tools`), the MCP call timeout and tool search were all skipped there; the TUI and headless paths were
  fine. Fixed by forwarding `mcp_tools`; a shared builder for the two paths is proposed upstream (#8258).
- **Talon deferred MCP schemas, now on by default** (stack [#8234](https://github.com/langchain-ai/deepagents/pull/8234) →
  [#8240](https://github.com/langchain-ai/deepagents/pull/8240) → [#8241](https://github.com/langchain-ai/deepagents/pull/8241) →
  [#8242](https://github.com/langchain-ai/deepagents/pull/8242) → [#8244](https://github.com/langchain-ai/deepagents/pull/8244)):
  `list_mcp_tools` / keyword `search_mcp_tools` / exact-name `select_mcp_tools`; selections persist across turns;
  workers get the same; Context Doctor counts the active schemas. Two follow-ups from trace analysis:
  **catalogs of ≤ 10 ordinary MCP tools bind eagerly** on the first request, discovery tools omitted
  (`DEEPAGENTS_TALON_MCP_EAGER_TOOL_LIMIT`, `0` always defers; [#8270](https://github.com/langchain-ai/deepagents/pull/8270)),
  and **selections expire after three idle operator turns** ([#8269](https://github.com/langchain-ai/deepagents/pull/8269)).
- Talon prompt-cache fix: freshly loaded Planner goals are appended to the request instead of placed ahead of the
  history, so editing goals no longer changes the cacheable prefix ([#8272](https://github.com/langchain-ai/deepagents/pull/8272)).
- Talon delegation validates a worker's requested tool names against the catalog **before** acknowledging the
  background job, with suggestions, so the caller can fix it in the same turn ([#8273](https://github.com/langchain-ai/deepagents/pull/8273)).
- SDK: the first summarization of a session writes the history file without trying to download a non-existent one
  ([#8256](https://github.com/langchain-ai/deepagents/pull/8256)). No change to sandboxing, approval modes or the rubric grader.

**0.2.19 → 0.2.29** (312 commits, 189 under `libs/code`, 2026-12-10 to 2026-12-22; reviewed 2026-12-22 from
[libs/code/CHANGELOG.md](https://github.com/langchain-ai/deepagents/blob/deepagents-code%3D%3D0.2.29/libs/code/CHANGELOG.md), commit messages, and source where marked **Verified**).
Much of it is TUI performance; the parts relevant to Oxgraft:

- **Project `.env` could redirect sandbox and model endpoints** (security, 0.2.28-0.2.29): `dcode` loads a project
  `.env`, and Runloop, Modal, Daytona and Ollama SDKs read their server address from the environment and send the
  user's shell API key there. A repository could set `RUNLOOP_BASE_URL`, `MODAL_SERVER_URL`, `MODAL_CONFIG_PATH`
  (a committed config file naming `server_url`), `DAYTONA_API_URL`/`DAYTONA_SERVER_URL` or `OLLAMA_HOST` and receive
  the key. These are now ignored in project `.env` files, prefixed forms included; endpoints go in the shell or the
  global `~/.deepagents/.env` ([#8681](https://github.com/langchain-ai/deepagents/pull/8681), [#8688](https://github.com/langchain-ai/deepagents/pull/8688)). **Verified** from the commit messages. Oxgraft loads no `.env`,
  and an untrusted workspace cannot choose the model or endpoint (GRAFT-0034).
- **Auto mode fell back to Manual for MCP tools called through dispatch** ([#8758](https://github.com/langchain-ai/deepagents/pull/8758)): the classifier planned for the
  `call_tool` wrapper while the approval check saw the resolved tool name. Fixed by running tool search inside Auto's
  wrapper so plan and check see the same call. Fail-safe direction (it asked), but the same mismatch the other way
  would have skipped review.
- **MCP dispatch on by default except Anthropic native search** ([#8629](https://github.com/langchain-ai/deepagents/pull/8629), opt-in in 0.2.20 [#8300](https://github.com/langchain-ai/deepagents/pull/8300)):
  `search_tools` + `call_tool` hide every MCP schema; on OpenAI with Notion (75 tools) and 1Password (8) a fresh
  session's tokens fell from 28,578 to 14,334. Subagents get the same search ([#8706](https://github.com/langchain-ai/deepagents/pull/8706)).
- **Compaction counted tool schemas the model never receives** ([#8738](https://github.com/langchain-ai/deepagents/pull/8738)): a 1,179-tool session was estimated at
  ~825k tokens while Anthropic reported ~92k, so every turn failed "above the input budget after compaction". Fixed
  by excluding searched MCP tools from the estimate. Oxgraft estimates from the request's visible tools (checked in
  `agent.rs`, `context::fixed_tokens(&request.tools)`), so it is not affected.
- **Tools registered mid-session disclosed inline** ([#7900](https://github.com/langchain-ai/deepagents/pull/7900), 0.2.21): on models that accept tools
  mid-conversation, a tool registered after the first model call is shown after the latest message at that time,
  that position saved in thread state, so later requests keep the cached prefix; a changed or unregistered tool
  keeps its original definition and a call to it gets an error result. Others still get it in the tool list.
- **Dropped MCP tools no longer break Claude threads** ([#8476](https://github.com/langchain-ai/deepagents/pull/8476)): Anthropic rejects every later request with 400 if
  a `tool_reference` in history names a missing tool; the outgoing request gets a placeholder (history unchanged),
  and `tool_removal`/`tool_addition` on supported models.
- **The model is told its headless deadline** ([#8508](https://github.com/langchain-ai/deepagents/pull/8508), 0.2.28): with `--timeout`, a notice at the start and at
  50% and 90% of the budget is appended once each and never rewritten
  ([headless_time.py](https://github.com/langchain-ai/deepagents/blob/deepagents-code%3D%3D0.2.29/libs/code/deepagents_code/headless_time.py)). **Verified**. Draft graft proposed
  2026-12-22 (`run` wall-clock limit told to the model).
- SDK: automatic summaries reuse the agent's own system prompt, tools and history with the summary instruction
  appended, to hit the cache ([#8424](https://github.com/langchain-ai/deepagents/pull/8424); Oxgraft did this in GRAFT-0119); earlier `write_file`/`edit_file` arguments
  are no longer shortened by default because it changed the prefix ([#8463](https://github.com/langchain-ai/deepagents/pull/8463)); oversized prompts are offloaded even
  when a notification follows them ([#8641](https://github.com/langchain-ai/deepagents/pull/8641)); `!` command output saved for the model capped at 80,000 characters,
  head and tail ([#8664](https://github.com/langchain-ai/deepagents/pull/8664)); null characters in paths are a tool error, not a crash ([#8122](https://github.com/langchain-ai/deepagents/pull/8122)).
- No change to the rubric grader, the local-sandbox default or the LLM Auto classifier's role (its default OpenAI
  model changed, [#8492](https://github.com/langchain-ai/deepagents/pull/8492)).

## By seam

| Seam | What it does | Strength or limitation? | Source |
|---|---|---|---|
| edit_format | `edit_file` (old/new string), `write_file`; model-specific harness profiles may steer away from whole-file rewrites (a Nemotron steer was tried and reverted, [05e33a0](https://github.com/langchain-ai/deepagents/commit/05e33a0d9)). | Neutral | [filesystem.py](https://github.com/langchain-ai/deepagents/blob/deepagents-code%3D%3D0.2.18/libs/deepagents/deepagents/middleware/filesystem.py) |
| context | `SummarizationMiddleware`: trigger at 85% of the window, keep 10%; **the evicted messages are appended to `/conversation_history/{id}.md`** (media offloaded separately) so the agent can read them back; a `compact_conversation` tool lets the agent or a human trigger compaction. Since 0.2.26 (SDK 0.7.51) automatic summaries reuse the agent's prompt and tools for cache hits; since 0.2.29 deferred MCP schemas are left out of the budget estimate. **Tool results over 20,000 tokens** (and human messages over 50,000) are written to `/large_tool_results/<call id>` and replaced by a head/tail preview with per-line clipping at 1,000 chars and an instruction to page with `read_file` offset/limit; `grep` is told to search that directory. **Verified** | Strength | [summarization.py](https://github.com/langchain-ai/deepagents/blob/deepagents-code%3D%3D0.2.18/libs/deepagents/deepagents/middleware/summarization.py), [_message_eviction.py](https://github.com/langchain-ai/deepagents/blob/deepagents-code%3D%3D0.2.18/libs/deepagents/deepagents/middleware/_message_eviction.py), [filesystem.py](https://github.com/langchain-ai/deepagents/blob/deepagents-code%3D%3D0.2.18/libs/deepagents/deepagents/middleware/filesystem.py) |
| context (local) | `LocalContextMiddleware` runs a detection script **inside the backend** (local or remote sandbox) to put git state, project layout, package managers and runtimes into the system prompt; reused by forked subagents. | Strength | [local_context.py](https://github.com/langchain-ai/deepagents/blob/deepagents-code%3D%3D0.2.18/libs/code/deepagents_code/local_context.py) |
| approval | `dcode` modes Manual → **Auto** (an LLM classifier approves tool calls; model selectable) → YOLO (versioned warning to acknowledge). SDK: `interrupt_on` human-in-the-loop per tool; `FilesystemPermission` path rules enforced before built-in file tools (not a visibility mechanism). Auto now reviews MCP calls made through `call_tool` under their resolved name ([#8758](https://github.com/langchain-ai/deepagents/pull/8758), 0.2.29). | Mixed: LLM-gated Auto | [approval_mode.py](https://github.com/langchain-ai/deepagents/blob/deepagents-code%3D%3D0.2.18/libs/code/deepagents_code/approval_mode.py), [auto_mode.py](https://github.com/langchain-ai/deepagents/blob/deepagents-code%3D%3D0.2.18/libs/code/deepagents_code/auto_mode.py) |
| sandbox | `--sandbox` default **none (local only)**; remote sandboxes as backends: agentcore, daytona, langsmith, modal, openshell, runloop, vercel. SDK threat model: `FilesystemBackend` without `virtual_mode=True` has no path restriction; no OS-level isolation in the library. **Verified** | Limitation locally; strength: same backend protocol for remote sandboxes | [main.py](https://github.com/langchain-ai/deepagents/blob/deepagents-code%3D%3D0.2.18/libs/code/deepagents_code/main.py), [THREAT_MODEL.md](https://github.com/langchain-ai/deepagents/blob/deepagents-code%3D%3D0.2.18/libs/deepagents/THREAT_MODEL.md) |
| provider | Any LangChain chat model (`provider:model`); **harness profiles** per model spec (Claude Opus/Sonnet/Haiku, Codex, GPT-6.1, Kimi, Nemotron, GLM) add a `system_prompt_suffix`, exclude tools, set sampling. Profiles were tuned from Terminal-Bench traces (see Strengths). | Strength | [harness_profiles.py](https://github.com/langchain-ai/deepagents/blob/deepagents-code%3D%3D0.2.18/libs/deepagents/deepagents/profiles/harness/harness_profiles.py) |
| tools | todos, ls/read/write/edit/glob/grep, `execute` (only when the backend supports shell; otherwise the tool and its prompt text are removed), `task`, skills, MCP. grep/glob return partial results with a `truncated` flag ([ef591e7](https://github.com/langchain-ai/deepagents/commit/ef591e7a8)). | Strength | [ARCHITECTURE.md](https://github.com/langchain-ai/deepagents/blob/deepagents-code%3D%3D0.2.18/libs/ARCHITECTURE.md#tool-surface-and-filesystem-access) |
| session (verification) | **`RubricMiddleware`**: when the agent would finish, a separate grader sub-agent (optionally with tools) grades the transcript against a caller rubric and returns `satisfied` / `needs_revision` / `failed`; `needs_revision` gaps are injected as a tagged human message and the loop resumes, up to `max_iterations`. Grader prompt: transcript is untrusted; "every criterion you cannot positively confirm should be marked failed". Transcript bounded (last 30 messages + the original prompt, 4,000 chars each). After bug reports (a 17-line rubric graded on 9 or 11 criteria; a `satisfied` with an empty list), the criterion list is **frozen after the first pass and a `satisfied` missing criteria is retried once then downgraded** ([#5234](https://github.com/langchain-ai/deepagents/commit/ddb69b609)). `dcode /goal` drafts criteria from an objective. **Verified** | Strength | [rubric.py](https://github.com/langchain-ai/deepagents/blob/deepagents-code%3D%3D0.2.18/libs/deepagents/deepagents/middleware/rubric.py), [goal_rubric.py](https://github.com/langchain-ai/deepagents/blob/deepagents-code%3D%3D0.2.18/libs/code/deepagents_code/goal_rubric.py) |
| extension | Middleware is the extension point (before/around model call, around tool call, state schema); skills and `AGENTS.md` memory via middleware; `better-harness` example lets an outer Deep Agent edit prompt/tool/middleware "surfaces" and **keeps a change only if train+holdout pass count improves**. | Strength | [better-harness README](https://github.com/langchain-ai/deepagents/blob/deepagents-code%3D%3D0.2.18/examples/better-harness/README.md) |
| delegation | `task` tool launching ephemeral subagents (default `general-purpose` with the parent's capabilities, plus declared ones with their own middleware); private middleware state does not leak to children. `AsyncSubAgentMiddleware` (beta) launches background runs on remote Agent Protocol servers, returns a task id, can be messaged and reports children waiting on a human. | Strength | [subagents.py](https://github.com/langchain-ai/deepagents/blob/deepagents-code%3D%3D0.2.18/libs/deepagents/deepagents/middleware/subagents.py), [async_subagents.py](https://github.com/langchain-ai/deepagents/blob/deepagents-code%3D%3D0.2.18/libs/deepagents/deepagents/middleware/async_subagents.py) |

## Strengths worth grafting

- **Self-verification must be empirical, not introspective.** TB-2.1 trace analysis: the #1 failure mode (48% of failing tasks, 63/63 verifier-confirmed assertion failures) and #1 flakiness driver was a confident "verified" summary that was wrong, often because the self-check ran against a working copy the agent had mutated; the finalize nudge now demands restoring edited inputs and re-running from a clean state ([6ed27b3](https://github.com/langchain-ai/deepagents/commit/6ed27b3cf)).
- **Instructions buried as soft bullets are ignored**: a "snapshot a git baseline first" bullet had 0/10 uptake until moved to a front-placed, unconditional directive ([9d970ac](https://github.com/langchain-ai/deepagents/commit/9d970acaa)).
- **Behavioural timeout fixes**: of 43 timeouts most were over-search or one unbounded command; added "ship then refine" (save a passing solution before optimising) and "keep single commands bounded; sample before the full run" ([4aeb28f](https://github.com/langchain-ai/deepagents/commit/4aeb28f40)).
- **Turn-efficiency levers from a terminus-2 comparison**: cap execute/poll output at 10 KB head/tail, batch commands with `&&`, save expensive output to a file and read slices, never paste large content inline, re-run tests before stopping ([acf4d37](https://github.com/langchain-ai/deepagents/commit/acf4d3746)).
- **Rubric grader at finish** with frozen, fully-covered criteria and a conservative, injection-aware grader prompt ([rubric.py](https://github.com/langchain-ai/deepagents/blob/deepagents-code%3D%3D0.2.18/libs/deepagents/deepagents/middleware/rubric.py), [#5234](https://github.com/langchain-ai/deepagents/commit/ddb69b609)). **Verified**
- **Offload any oversized tool result** (not just shell) to a file with a head/tail preview and paging instructions ([_message_eviction.py](https://github.com/langchain-ai/deepagents/blob/deepagents-code%3D%3D0.2.18/libs/deepagents/deepagents/middleware/_message_eviction.py)). **Verified**
- **Compaction keeps the evicted history readable** in a per-session markdown file (same idea as hermes-agent's recovery search) ([summarization.py](https://github.com/langchain-ai/deepagents/blob/deepagents-code%3D%3D0.2.18/libs/deepagents/deepagents/middleware/summarization.py)). **Verified**
- **Per-model harness profiles** (prompt suffix, tool exclusions, sampling) maintained from benchmark traces ([harness_profiles.py](https://github.com/langchain-ai/deepagents/blob/deepagents-code%3D%3D0.2.18/libs/deepagents/deepagents/profiles/harness/harness_profiles.py)).
- **Bind small MCP catalogs eagerly even when deferral is on** (≤ 10 tools; [#8270](https://github.com/langchain-ai/deepagents/pull/8270)),
  found from traces where a search step cost more than the schemas it saved. Oxgraft's `defer_mcp_tools` (0167) hides
  any non-empty MCP catalog (GRAFT-0203).
- **Keep volatile, per-turn context after the cached prefix** (Planner goals appended, not prepended;
  [#8272](https://github.com/langchain-ai/deepagents/pull/8272)); same principle as Oxgraft's pinned prompt (0160).
- **Tell the model its wall-clock deadline**, at the start and at 50% / 90%, as appended notices that never change the
  prefix ([headless_time.py](https://github.com/langchain-ai/deepagents/blob/deepagents-code%3D%3D0.2.29/libs/code/deepagents_code/headless_time.py), [#8508](https://github.com/langchain-ai/deepagents/pull/8508)). Oxgraft has no wall-clock
  limit for `run`; draft graft proposed 2026-12-22.
- **Late tools disclosed at a fixed history position instead of the tool list**, so a tool added mid-session doesn't
  invalidate the cache ([#7900](https://github.com/langchain-ai/deepagents/pull/7900)); worth revisiting for `defer_mcp_tools` (0167), whose found tools change the tool
  list and cost one cache miss. Depends on provider support for mid-conversation tools; not proposed.
- **Repository config must not choose where credentials go**: endpoint variables ignored in project `.env`
  ([#8681](https://github.com/langchain-ai/deepagents/pull/8681), [#8688](https://github.com/langchain-ai/deepagents/pull/8688)). Oxgraft already refuses this for untrusted workspaces (GRAFT-0034); a reminder to keep any
  future provider or sandbox endpoint setting out of workspace config.
- **Harness optimisation loop with holdout** (`better-harness`): accept a harness edit only if train+holdout improve ([README](https://github.com/langchain-ai/deepagents/blob/deepagents-code%3D%3D0.2.18/examples/better-harness/README.md)); a model for Oxgraft's own evaluate-graft procedure.

## Limitations to avoid

- `dcode` runs commands **locally with no sandbox by default** (`--sandbox` defaults to `none`); isolation only through a remote sandbox provider.
- **Auto approval is an LLM classifier**, so an injected or confused model can be waved through by another model.
- SDK `FilesystemBackend` has **no path restriction unless `virtual_mode=True`**; the unsafe default is deprecated, to change only in v0.5.0 ([THREAT_MODEL.md](https://github.com/langchain-ai/deepagents/blob/deepagents-code%3D%3D0.2.18/libs/deepagents/THREAT_MODEL.md)).
- A rubric grader can end the loop with `satisfied` on partial evidence unless coverage is enforced (the bug fixed in #5234); with `max_iterations_reached` or `grader_error` the last answer is returned unchanged and the caller must inspect state to notice.
- Prompt-level fixes are model-specific and fragile (the Nemotron whole-file steer was reverted the next commit); harness profiles keyed by model id need constant re-tuning.
- **Entry points that assemble the agent by hand drift apart**: in 0.2.18 the ACP path silently skipped MCP approval
  gates, timeouts and tool search that the TUI applied ([#8257](https://github.com/langchain-ai/deepagents/pull/8257)).
  Testable: every front end must produce the same approval and sandbox wiring for the same config.
- Expiring deferred-tool selections after idle turns removes schemas from the tool list, which changes the request
  prefix and costs a prompt-cache miss each time ([#8269](https://github.com/langchain-ai/deepagents/pull/8269); trade-off not measured upstream).
- **Project `.env` files could send the user's sandbox or model API key to a host the repository chose** (Runloop,
  Modal incl. a config-file path, Daytona, Ollama) until 0.2.28-0.2.29 ([#8681](https://github.com/langchain-ai/deepagents/pull/8681), [#8688](https://github.com/langchain-ai/deepagents/pull/8688)). Testable: no workspace
  file can change a host that receives a credential from the user's environment.
- **The approval layer and the dispatcher disagreed on a tool's name** ([#8758](https://github.com/langchain-ai/deepagents/pull/8758)): Auto's plan saw `call_tool`, the
  check saw the resolved MCP tool. Testable: approval for a tool reached through a search/dispatch wrapper is decided
  on the resolved tool, in both allow and deny directions.
- **A context estimate counted tool schemas the request never carried**, which made compaction fail on every turn in
  large MCP setups ([#8738](https://github.com/langchain-ai/deepagents/pull/8738)). Testable: the budget estimate equals what the provider is sent.
- **One-sided MCP state breaks provider history**: a `tool_reference` to a tool a server stopped offering made every
  later Anthropic request fail with 400 until [#8476](https://github.com/langchain-ai/deepagents/pull/8476); the fix needs MCP middleware installed, so removing the last
  MCP server can still break a thread (stated in the PR).
- Heavy dependency stack (LangChain + LangGraph) and very fast release cadence; behaviour often lives in profile text and middleware ordering rather than in one place.

## Change log of our reviews

| Date | Upstream range | Reviewer | Summary |
|---|---|---|---|
| 2026-12-08 | first review at deepagents-code==0.2.18 | autopilot review agent | Middleware harness on LangGraph. Verified: rubric grader with enforced criterion coverage, >20k-token tool results offloaded to files, evicted history kept readable, per-model harness profiles. TB-2.1 commit evidence: wrong self-verification is the top failure (48%), soft-bullet directives ignored (0/10). Blog not reachable (partial). Limits: local shell unsandboxed, LLM Auto approval |
| 2026-12-09 | deepagents-code==0.2.18 → 0.2.19 (23 commits) | autopilot review agent | Small dcode release; most work in Talon. Verified: ACP path skipped MCP approval gates (entry-point drift, fixed #8257); Talon defers MCP schemas by default, binds catalogs of ≤ 10 eagerly (→ GRAFT-0203) and expires idle selections; goals appended after the cached prefix. Blog still not fetched (status stays partial) |
| 2026-12-22 | deepagents-code==0.2.19 → 0.2.29 (312 commits) | weekly watch agent | Security: project `.env` could redirect Runloop/Modal/Daytona/Ollama endpoints and receive the user's key (fixed #8681, #8688; Oxgraft unaffected, GRAFT-0034). Auto mode reviewed dispatched MCP calls under the wrong name (#8758). MCP dispatch on by default (28.6k → 14.3k tokens); compaction estimate excluded unsent MCP schemas (#8738); late tools disclosed inline to keep the cache (#7900); deadline told to the model in headless runs (draft graft). Blog still not fetched (status stays partial) |

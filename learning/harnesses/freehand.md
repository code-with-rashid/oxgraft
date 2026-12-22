---
id: freehand
repo: microsoft/FreeHand
license: MIT
policy: adapt
last_reviewed: "v0.1.6"
status: partial
---

# Freehand

[microsoft/FreeHand](https://github.com/microsoft/FreeHand) · MIT · policy `adapt`

A Python coding agent from Microsoft Research (AgentOpt series, paper
[arXiv:2612.02442](https://arxiv.org/abs/2612.02442), "The Bitter Lesson Comes to Agent Harnesses"). Its thesis is
the opposite of most harnesses, Oxgraft included: **leave the decisions to the model**. The model gets a purely
descriptive ~200-word runtime prompt, **one `bash` tool** with a model-set timeout, a **one-line meter** after every
turn, and **its own transcript as an editable file**: it manages its context by rewriting `transcript.json`, and
automatic compaction is off by default. The paper reports the highest score and lowest cost against Codex, Claude
Code, Gemini CLI, OpenCode, Pi, DeepSeek Harness and mini-swe-agent on five benchmarks with frontier models, and the
**reverse with weaker models** (first-party harnesses win with GPT-6 Sol, Sonnet 5.5, DeepSeek V4.1 Flash). No
sandbox and no approval prompt by design. Terminal, browser (`freehand web`), desktop (beta) and ACP v1 front ends.

First review at `v0.1.4` (2026-12-08, [114545c](https://github.com/microsoft/FreeHand/commit/114545c3dfeaaa4c89a002c44178c88658ffd7d1))
from README, `docs/`, CHANGELOG, and source where marked **Verified** (policy permits). Partial: the desktop app,
web UI, ACP, providers and the paper itself were not reviewed; benchmark claims are the authors', not verified.
v0.1.5 reviewed from its [CHANGELOG](https://github.com/microsoft/FreeHand/blob/v0.1.5/CHANGELOG.md) only.
v0.1.6 reviewed from its [CHANGELOG](https://github.com/microsoft/FreeHand/blob/v0.1.6/CHANGELOG.md) and three commits (**Verified** where marked).

Base: https://github.com/microsoft/FreeHand/blob/v0.1.4

## By seam

| Seam | What it does | Strength or limitation? | Source |
|---|---|---|---|
| edit_format | None: the model edits with shell commands (sed, heredocs, scripts) through `bash`. | Neutral (deliberate; paper credits it for frontier models only) | [prompt.md](https://github.com/microsoft/FreeHand/blob/v0.1.4/src/freehand/prompt.md) |
| context | **Model-managed.** The transcript is written to `transcript.json` after every turn; if the model (or a person) edits it, the edited items replace the in-memory history before the next call, with this turn's items kept after them (**Verified**). An edit the API rejects (400, or 422/stream errors naming message content or unpaired tool calls) is **reverted to `transcript.last_good.json`** with the error shown; a file that doesn't parse is ignored with a note (**Verified**). Every removed item is kept in a content-addressed **call trace outside every directory the model reads**, "so the model must not be able to look it up there" (**Verified**). Images are viewed by adding an image part to the transcript. Automatic compaction (adapted from pi) exists but is **off by default**. Tool results over 40,000 chars are cut in the middle with the full text's path (**Verified**). | Strength (bold; conflicts with Oxgraft's append-only rule as built) | [agent.py](https://github.com/microsoft/FreeHand/blob/v0.1.4/src/freehand/runtime/agent.py), [calltrace.py](https://github.com/microsoft/FreeHand/blob/v0.1.4/src/freehand/runtime/calltrace.py), [compaction.py](https://github.com/microsoft/FreeHand/blob/v0.1.4/src/freehand/runtime/compaction.py) |
| approval | **None.** Every command runs without asking, in every front end. Only a user-level `pre_bash` hook (non-zero exit blocks) can refuse. | Limitation (by design) | [security.md](https://github.com/microsoft/FreeHand/blob/v0.1.4/docs/security.md) |
| sandbox | **None**; the docs send users to a container or VM ([container.md](https://github.com/microsoft/FreeHand/blob/v0.1.4/docs/container.md)). Env vars, API keys included, are passed to commands unless `shell_environment_policy` drops them. | Limitation | [security.md](https://github.com/microsoft/FreeHand/blob/v0.1.4/docs/security.md) |
| provider | OpenAI Responses (default, ChatGPT sign-in or key), Anthropic, OpenAI-compatible chat, Bedrock, Azure, Vertex, Copilot (experimental), gateways; `/model` switches mid-session and converts the transcript to the new API's format. A **safety-classifier refusal ends the turn: nothing from that response is kept or run, and it is not retried or sent to another model** (**Verified**). Prompt-cache key per session. | Strength (refusal handling) | [agent.py `handle_refusal`](https://github.com/microsoft/FreeHand/blob/v0.1.4/src/freehand/runtime/agent.py), [security.md](https://github.com/microsoft/FreeHand/blob/v0.1.4/docs/security.md) |
| tools | One `bash` tool: the model passes `timeout_s` per call (default 120 s), the process group is killed at timeout, long jobs are started detached (`nohup … &`) and their log read later (**Verified**). MCP servers from the user's config only, reached through a command the prompt names. | Neutral | [agent.py `_tool_specs`](https://github.com/microsoft/FreeHand/blob/v0.1.4/src/freehand/runtime/agent.py) |
| session | After every turn a **status line**: `turn N | context X / window tokens | total in Y (cached Z) out W | $cost | M min elapsed` (**Verified**, `status_line` on by default). Ends when the model replies without a tool call. `max_turns` 1000, optional `max_cost_usd`. Per-turn `/undo` from file snapshots; one process per session (flock); tool calls left without a result after a crash get an error result. | Strength (model-visible meter) | [agent.py `status_line`](https://github.com/microsoft/FreeHand/blob/v0.1.4/src/freehand/runtime/agent.py) |
| extension | Skills (`~/.freehand/skills`, and `.agents/skills` only in trusted folders), custom commands, user-only hooks (`on_session_start`, `pre_bash`, `post_bash`, `post_turn`), MCP. **Folder trust**: `AGENTS.md`/`CLAUDE.md` and project skills load only after the user trusts the folder; opening a folder runs nothing from it. | Neutral | [usage.md](https://github.com/microsoft/FreeHand/blob/v0.1.4/docs/usage.md), [config.md](https://github.com/microsoft/FreeHand/blob/v0.1.4/docs/config.md) |
| delegation | None built in; the model can start other processes (including itself) through bash. | Neutral | |

## Strengths worth grafting

- **A one-line meter after every turn** (turn, context size against the window, tokens with cached share, cost,
  elapsed time), so the model can budget itself
  ([agent.py](https://github.com/microsoft/FreeHand/blob/v0.1.4/src/freehand/runtime/agent.py)). Oxgraft shows
  context use to the user (GRAFT-0099) but not to the model. Proposed as GRAFT-0197.
- **The model decides what stays in its context**, with guard rails: edited history validated, reverted to the last
  accepted version when the API rejects it, removed items kept in a trace the model can't read
  ([agent.py](https://github.com/microsoft/FreeHand/blob/v0.1.4/src/freehand/runtime/agent.py),
  [calltrace.py](https://github.com/microsoft/FreeHand/blob/v0.1.4/src/freehand/runtime/calltrace.py)). Conflicts
  with Oxgraft's append-only history as built; proposed as GRAFT-0198 in a form that fits (whole-history
  replacement, like compaction), which needs an ADR.
- **A minimal-scaffolding comparator**: ~200-word descriptive prompt, bash only, no automatic compaction. The paper's
  claim (beats heavy harnesses on frontier models, loses on weaker ones) is exactly the question Oxgraft's evals
  should answer for its own defaults. Proposed as GRAFT-0199 (an eval profile, not a default).
- **Safety refusals are terminal**: the refused response is discarded, not retried, not routed to another model.
  Recorded as an acceptance criterion of GRAFT-0200 (model fallback), where it matters.
- **v0.1.5: a stale `index.lock` in the snapshot store is cleared, and one failed checkpoint no longer turns
  `/undo` off for the rest of the session** (#439,
  [CHANGELOG](https://github.com/microsoft/FreeHand/blob/v0.1.5/CHANGELOG.md)). Oxgraft switches checkpoints off
  for the run on the first failed snapshot and never clears a lock, and its own timeout kills `git add` with
  SIGKILL, so one timeout can leave checkpoints off in that workspace for good (by reading). Proposed as GRAFT-0210.
- v0.1.5 also, already covered in Oxgraft: terminal control sequences stripped from replies, reasoning and command
  output (#420; GRAFT-0091), the state directory made `0700` and tightened if an older version left it open (#412;
  GRAFT-0095, sessions `0700`/`0600`), a last-resort summary when compaction is off and the context would overflow
  (Oxgraft compacts by default and retries on overflow, GRAFT-0023/0131), a crashed persistent MCP server restarted
  on the next call (#153).
- Already in Oxgraft: model-set per-call timeout (`timeout_secs`), process-group kill, full output saved for
  oversized results (GRAFT-0060/0152), workspace trust for instructions (GRAFT-0019/0118), tool-pair repair (0020),
  session lock (0126).
- **v0.1.6: model and sign-in requests no longer follow HTTP redirects**; a 3xx is an error saying "configure the final API address" (**Verified**: a no-redirect `urllib` opener for every API request and `follow_redirects=False` on the Anthropic SDK client, [84502aa](https://github.com/microsoft/FreeHand/commit/84502aa), #803; HTTP MCP likewise, #588). **Oxgraft checked:** MCP (`mcp.rs`) and `web_fetch` (`web.rs`) build their agents with `redirects(0)`, but the provider transport (`oxgraft-providers/src/http.rs` `send`) uses ureq's default of following redirects, so a 3xx from a gateway or a mistyped `*_BASE_URL` sends the request, and headers such as `x-api-key` that ureq doesn't treat as auth, to whatever host the `Location` names (by reading; ureq 2.12 behaviour per method not tested). → GRAFT-0227 (avoid, merged with OpenCode's redirect fix; fixed in iteration 944, trial).
- v0.1.6: a custom `api_base` no longer inherits `OPENAI_API_KEY`/`ANTHROPIC_API_KEY`; the key must be named (**breaking**, [c6cf586](https://github.com/microsoft/FreeHand/commit/c6cf586), #498). Oxgraft follows the vendor convention (`ANTHROPIC_BASE_URL` with `ANTHROPIC_API_KEY`, preset `*_BASE_URL` with the preset's key) and blocks untrusted workspaces from choosing the URL (GRAFT-0034); noted, not proposed.
- v0.1.6: during long commands the Anthropic prompt cache is refreshed every 240 s with zero-output requests (paid; `cache_keepalive_s = 0` disables), stopping when refreshing would no longer save money ([31462c9](https://github.com/microsoft/FreeHand/commit/31462c9), #715). A cost trade-off worth measuring only once Oxgraft has long-running background commands in evals.
- v0.1.6: `max_cost_usd` stops before the next request when past spending is unknown, and a zero budget before the first (#675); after a rejected compacted history the original conversation is restored and the run stops rather than paying for the same summary again (#774; Oxgraft's thrash breaker, GRAFT-0119); a stream carrying only keep-alives is cut after four idle timeouts (#483); a running session can't be deleted (#797) ([CHANGELOG](https://github.com/microsoft/FreeHand/blob/v0.1.6/CHANGELOG.md)).

## Limitations to avoid

- **No sandbox and no approval at all**; repository content is untrusted but a prompt-injected model can run any
  command as the user ([security.md](https://github.com/microsoft/FreeHand/blob/v0.1.4/docs/security.md)). Oxgraft
  fails closed instead.
- **Environment passed to commands by default**, API keys included, unless the user configures
  `shell_environment_policy` (Oxgraft scrubs by default, GRAFT-0094).
- **The model can delete evidence from its own context** (including errors and instructions); only the out-of-view
  trace keeps it. Any Oxgraft version must keep the event log complete and never let the model edit the pinned
  system prompt or user messages.
- **Weaker models do worse** under this design by the authors' own numbers (Terminal-Bench 4: Codex 34.9% vs 29.2%
  with GPT-6 Sol; Claude Code 41.6% vs 34.9% with Sonnet 5.5), so minimal scaffolding is not a safe default for a
  harness that serves any model.
- macOS and Linux only; native Windows "coming soon".
- Fixed in v0.1.5, worth a test in Oxgraft: undoing a case-only rename (`Foo.txt` to `foo.txt`) on a case-insensitive
  drive with case-sensitive snapshots (WSL on `/mnt/c`) removed both names (#425,
  [CHANGELOG](https://github.com/microsoft/FreeHand/blob/v0.1.5/CHANGELOG.md)). Testable statement: "restoring
  across a case-only rename on a case-insensitive filesystem keeps the file's content". Not checked for Oxgraft's
  `restore` / `--only-agent`.
- Until v0.1.6 the OpenAI/Anthropic key was sent to any custom `api_base`, and API requests followed redirects ([CHANGELOG](https://github.com/microsoft/FreeHand/blob/v0.1.6/CHANGELOG.md), Security). Testable for Oxgraft: "a 3xx from the model endpoint fails the request and nothing is sent to the `Location` host".
- Until v0.1.6 undo rewrote unrelated files when a filename held glob characters (#559): testable as "restoring `a[1].txt` touches no `a1.txt`".

## Change log of our reviews

| Date | Upstream range | Reviewer | Summary |
|---|---|---|---|
| 2026-12-09 | first review at v0.1.4 | discovery triage agent | Python, MIT, Microsoft Research. One bash tool, ~200-word descriptive prompt, a meter after each turn, the model edits its own transcript file (reverted if the API rejects it; removed items traced out of view), compaction off by default; no sandbox, no approvals. Paper claims wins on frontier models, losses on weaker ones. Proposed GRAFT-0197 to GRAFT-0199 |
| 2026-12-09 | v0.1.4..v0.1.5 | release triage agent | CHANGELOG only. Last-resort summary when compaction is off and the window would overflow; terminal control sequences stripped in the TUI; `~/.freehand` made 0700; MCP daemon crash restart and error fixes; case-only rename undo on case-insensitive drives; stale snapshot `index.lock` no longer disables `/undo`. Proposed GRAFT-0210 (recover checkpoints from a stale lock / one-off failure) |
| 2026-12-22 | v0.1.5 → v0.1.6 (CHANGELOG, 35 commits, three diffs) | watch round agent (2026-12-22) | Security: model, auth and MCP requests no longer follow redirects (verified; Oxgraft's provider transport still followed them → GRAFT-0227, fixed in iteration 944), custom `api_base` no longer gets the vendor key (breaking), git panel avoids repo hooks/filters. Anthropic cache keep-alive during long commands, budget stops on unknown spend, compaction restore on rejection, keep-alive-only stream timeout, glob-name undo fix |

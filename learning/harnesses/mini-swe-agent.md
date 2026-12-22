---
id: mini-swe-agent
repo: SWE-agent/mini-swe-agent
license: MIT
policy: adapt
last_reviewed: "v3.1.0"
status: reviewed
---

# mini-SWE-agent

[SWE-agent/mini-swe-agent](https://github.com/SWE-agent/mini-swe-agent) · MIT · policy `adapt`

Reviewed at `v3.1.0` (delta from `v2.4.6` on 2026-12-22; v2.4.7, v3.0.0 and v3.1.0 were all tagged on 2026-12-18) from upstream commits, docs and source where marked **Verified** (policy `adapt`).
Claims without "Verified" are what the docs or commit messages say.

Sources: [https://github.com/SWE-agent/mini-swe-agent/blob/v3.1.0](https://github.com/SWE-agent/mini-swe-agent/blob/v3.1.0) (README, docs, and source where marked Verified).

**Breaking changes in v3.x** (no migration guide; the v2 one was removed in [93ab96c](https://github.com/SWE-agent/mini-swe-agent/commit/93ab96c5f74af33da6b23cdd94e127ddc87dea13)):

- The `Model` protocol gains a required `context_window` property, and compaction needs `query_text(messages)` (renamed from `summarize` during the PR); custom model classes must implement both ([53d654f](https://github.com/SWE-agent/mini-swe-agent/commit/53d654feab4570966f84516ad6ba3ac3def8f27f), [8139c1d](https://github.com/SWE-agent/mini-swe-agent/commit/8139c1d6e0ead73a075062f2a0c79115ede3bb08)).
- v3.1.0 compacts **by default** (`agent.context.context_class: compact`, threshold 0.9). A model whose window no source knows now fails with `ValueError: Please set model.context_window` (local models included) unless the user sets it or opts out with `context_class=full` ([da8ca98](https://github.com/SWE-agent/mini-swe-agent/commit/da8ca98705d38f731922886b06e23c0d66712277), [troubleshooting.md](https://github.com/SWE-agent/mini-swe-agent/blob/v3.1.0/docs/models/troubleshooting.md#unknown-context-window)). Benchmark runs are not comparable with v2 trajectories on long tasks.
- Cost now comes from `litellm.completion_cost`; OpenRouter's reported cost 0 is replaced by upstream inference cost ([42ca5f0](https://github.com/SWE-agent/mini-swe-agent/commit/42ca5f0), [242f234](https://github.com/SWE-agent/mini-swe-agent/commit/242f234)).

## By seam

| Seam | What it does | Strength or limitation? | Source |
|---|---|---|---|
| edit_format | None: bash only (sed, heredocs). Unchanged in v3. | Limitation | [mini.yaml](https://github.com/SWE-agent/mini-swe-agent/blob/v3.1.0/src/minisweagent/config/mini.yaml) |
| context | New in v3.0.0: pluggable context managers `full`, `truncate`, `compact`; default `compact` from v3.1.0. Trigger: last reply's reported `total_tokens` plus chars/4 for later messages ≥ 0.9 × window. The system prompt and task (first two messages) are always kept. History stays append-only: compaction appends a summary message and moves a `start` index, so the trajectory keeps everything and the model sees `[system, task, summary, …]` (**Verified**). `truncate` drops whole oldest turns, always cutting at an assistant message so tool results stay with their calls, keeping turns that fit in 0.5 × window (**Verified**). An empty summary skips compaction (**Verified**). Head+tail output truncation unchanged. | Strength: view over append-only history, pair-safe truncation. Limitations below | [context/ at v3.1.0](https://github.com/SWE-agent/mini-swe-agent/tree/v3.1.0/src/minisweagent/context), [8139c1d](https://github.com/SWE-agent/mini-swe-agent/commit/8139c1d6e0ead73a075062f2a0c79115ede3bb08) |
| approval | `human` / `confirm` / `yolo` modes switchable mid-run, confirm on exit. Unchanged. | Strength | [interactive.py](https://github.com/SWE-agent/mini-swe-agent/blob/v3.1.0/src/minisweagent/agents/interactive.py) |
| sandbox | Swappable environments (local, docker, swerex, bubblewrap, apptainer, Contree). v2.4.7: Contree quotes interpreter arguments with `shlex.join` (paths with spaces), not a security fix ([46ac74c](https://github.com/SWE-agent/mini-swe-agent/commit/46ac74c)). | Neutral | [environments/](https://github.com/SWE-agent/mini-swe-agent/tree/v3.1.0/src/minisweagent/environments) |
| provider | litellm, OpenRouter, Requesty, Portkey (chat and Responses). v3.1.0: each model class reports `context_window`: config value, else LiteLLM registry `max_input_tokens`, OpenRouter `/models/{id}/endpoints` (`max_prompt_tokens`, else `context_length`), Requesty models API; unknown → error (**Verified**). v2.4.7: malformed OpenRouter replies (no `choices[0].message`) are retried ([639a498](https://github.com/SWE-agent/mini-swe-agent/commit/639a498)). | Strength: window learned per model | [openrouter_model.py](https://github.com/SWE-agent/mini-swe-agent/blob/v3.1.0/src/minisweagent/models/openrouter_model.py), [53d654f](https://github.com/SWE-agent/mini-swe-agent/commit/53d654feab4570966f84516ad6ba3ac3def8f27f) |
| tools | One `bash` tool (tool-calling or text-based). Finish is still a first output line `COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT` with exit 0 (**Verified**, `environments/local.py` `_check_finished`). | Limitation: spoofable finish | [local.py](https://github.com/SWE-agent/mini-swe-agent/blob/v3.1.0/src/minisweagent/environments/local.py) |
| session | Trajectory saved in `finally`; v3 adds `info.context` (start index, compaction/truncation count) and the compaction request and reply on the summary message. | Strength | [compact.py](https://github.com/SWE-agent/mini-swe-agent/blob/v3.1.0/src/minisweagent/context/compact.py) |
| extension, delegation | None (by design). | — | README |

## Strengths worth grafting

- Head 5k + tail 5k truncation with elided-char count (Verified, config/mini.yaml)
- Approval modes human/confirm/yolo switchable mid-run, confirm-on-exit (Verified, interactive.py)
- Specific recovery prompt on length stop without tool call
- Process-group kill on timeout; swappable environments incl. bubblewrap (Verified)
- Crash-safe trajectory save in finally
- **Context window learned per model** (v3.1.0): explicit config, else the provider's own metadata (OpenRouter endpoints API `max_prompt_tokens`), else an actionable error; the commit notes that subtracting max output tokens gave 13k instead of 131k for gpt-oss-120b ([53d654f](https://github.com/SWE-agent/mini-swe-agent/commit/53d654feab4570966f84516ad6ba3ac3def8f27f)). Oxgraft assumes 200k for every remote provider; proposed as GRAFT-0237 (2026-12-22).
- **Compaction as a view over append-only history** (v3.0.0): the summary is appended and a start index moves, so the saved trajectory keeps every message and records which range each summary replaced (**Verified**, [compact.py](https://github.com/SWE-agent/mini-swe-agent/blob/v3.1.0/src/minisweagent/context/compact.py)). Oxgraft already archives compacted history (GRAFT-0169).
- **Pair-safe truncation** alternative: drop the oldest whole turns, always cutting at an assistant message (**Verified**, [truncate.py](https://github.com/SWE-agent/mini-swe-agent/blob/v3.1.0/src/minisweagent/context/truncate.py) `find_truncation_start`).
- Eight-section summary prompt (task, approach, decisions, files, code, outputs, errors, next steps) and a "the environment is unchanged, continue" preamble on the summary ([compact.py](https://github.com/SWE-agent/mini-swe-agent/blob/v3.1.0/src/minisweagent/context/compact.py)).

## Limitations to avoid

- No edit tool (sed/heredocs only)
- ~~No compaction: long tasks exceed the window~~ (fixed: compaction added in v3.0.0, default in v3.1.0)
- Compaction never fires when the provider reports no usage: the trigger needs the last reply's `total_tokens` and returns "unknown" (no compaction) otherwise (**Verified**, [_utils.py `estimate_context_tokens`](https://github.com/SWE-agent/mini-swe-agent/blob/v3.1.0/src/minisweagent/context/_utils.py)). Testable: "with a provider that omits usage, a run that outgrows the window still compacts".
- A summary cut off at max tokens is accepted (only an empty one is refused), and nothing stops repeated compaction when system prompt + task + summary are already over the threshold (**Verified**, [compact.py](https://github.com/SWE-agent/mini-swe-agent/blob/v3.1.0/src/minisweagent/context/compact.py)). Oxgraft covers both (GRAFT-0119).
- OpenRouter window lookup takes the **largest** endpoint's limit (`max(...)` over endpoints) while a request may be routed to a smaller one (**Verified**, [openrouter_model.py](https://github.com/SWE-agent/mini-swe-agent/blob/v3.1.0/src/minisweagent/models/openrouter_model.py)). Testable: "the window used for a routed model is the smallest of its endpoints".
- Unknown window is fatal in v3.1.0 for every run, even short ones, unless compaction is turned off ([troubleshooting.md](https://github.com/SWE-agent/mini-swe-agent/blob/v3.1.0/docs/models/troubleshooting.md#unknown-context-window)).
- Finish signalled by a magic first-line string that command output could spoof (unchanged at v3.1.0)
- cd/exports don't persist between actions

## Change log of our reviews

| Date | Upstream range | Reviewer | Summary |
|---|---|---|---|
| 2026-11-25 | first review at v2.4.6 | research agent for the Oxgraft build session | bash-only minimal loop, head+tail truncation, mid-session approval modes; no compaction, spoofable finish string |
| 2026-12-22 | v2.4.6..v3.1.0 | weekly watch agent | major: pluggable context managers (full/truncate/compact) in v3.0.0, compaction by default and per-model `context_window` lookup (fatal if unknown) in v3.1.0; `Model` protocol gains `context_window`/`query_text`. Compaction is a view over append-only history; trigger needs reported usage, accepts cut-off summaries, no thrash guard. Proposed: learn the context window per model |

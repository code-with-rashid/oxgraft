---
id: openhands
repo: OpenHands/OpenHands
license: MIT
policy: adapt
last_reviewed: "v1.51.0"
status: reviewed
---

# OpenHands

[OpenHands/OpenHands](https://github.com/OpenHands/OpenHands) · MIT · policy `adapt`

> Agent core lives in OpenHands/software-agent-sdk (MIT, Python).

Reviewed at `v1.51.0` (delta from `v1.50.0` on 2026-12-08) from upstream commits, docs and the SDK's own verification
map (and source where marked **Verified**, policy permitting). Claims without
"Verified" are what the docs or commit messages say.

> Agent core reviewed in OpenHands/software-agent-sdk at v1.66.0 (app v1.50.0
> pins agent-server 1.66.0, [4d68332](https://github.com/OpenHands/OpenHands/commit/4d683329cd52e2e1c260292815e6b7689ebc1e3e)).
> First review was SDK v1.64.0 (consumed by app v1.45.0).
> App v1.51.0 pins agent-server 1.67.0 ([93226e7](https://github.com/OpenHands/OpenHands/commit/93226e733797e08879bce19d548e26ad0b9bb884)); the SDK v1.66.0..v1.67.0 delta was reviewed
> on 2026-12-08. The app's own v1.50.0..v1.51.0 changes are frontend/projects UI and dependency bumps.

Sources: [https://github.com/OpenHands/software-agent-sdk/blob/v1.66.0](https://github.com/OpenHands/software-agent-sdk/blob/v1.66.0) (README, docs, `.agents/skills/verify-sdk` feature map, and source where marked Verified).

## By seam

| Seam | What it does | Strength or limitation? | Source |
|---|---|---|---|
| edit_format | `file_editor` (str_replace / create / insert / undo, 10 undo versions per file). No change v1.64.0→v1.66.0. | Strength: undo | first review |
| context | LLM-summarising condenser triggered by event count (240). v1.66.0: a manual condense no longer runs actions still awaiting confirmation; it cuts history before the first pending action at a safe boundary (**Verified**, 77df194). Tool-call batches stay atomic even when a call in the batch failed validation (**Verified**, 3f1ddad). Still open: an empty or `" "` summary is accepted and events are forgotten (upstream's own map, #6957). | Mixed: careful boundaries; accepts empty summaries | [77df194](https://github.com/OpenHands/software-agent-sdk/commit/77df19434ad41b62f55fe78e65e5bc7371015ca5), [3f1ddad](https://github.com/OpenHands/software-agent-sdk/commit/3f1ddad8f311b36b4bc413e7e69bad8b9a8af090), [S06 map](https://github.com/OpenHands/software-agent-sdk/blob/v1.66.0/.agents/skills/verify-sdk/references/feature-map/S06-context-condensers.md) |
| approval | ConfirmRisky threshold + deterministic policy rails; model self-labels risk. v1.66.0: agent-server fails closed (HTTP 409) when `settings.json` exists but can't be parsed, validated or decrypted, because defaults would drop the operator's confirmation policy (**Verified**, 4845439). A pause or interrupt that lands while `run()` is still starting (plugins, MCP servers) is kept, so pending actions aren't confirmed by the resume (**Verified**, 9f5fada). | Strength | [4845439](https://github.com/OpenHands/software-agent-sdk/commit/48454394015dc5599ce179831a0a3bb1bb881013), [9f5fada](https://github.com/OpenHands/software-agent-sdk/commit/9f5fada638ef71457ece98859571e835d1b15561) |
| sandbox | Docker or remote runtimes; app v1.46–1.50: local loopback listeners check `Host` and `Origin` against loopback names (DNS-rebinding and cross-site WebSocket hijack guard), with an `OH_ALLOWED_HOSTS` opt-in for tunnels. | Strength | [be48abe](https://github.com/OpenHands/OpenHands/commit/be48abe2585a01b4ee666e71ba5c43c47fb63772) |
| provider | litellm-based. **Verified:** `call_context.py` sends `prompt_cache_key` (OpenAI) and `session_id` (OpenRouter, in `extra_body`) per conversation so later turns go back to the warm prompt cache; also sends `x-litellm-session-id`. New in v1.66.0: root conversation id and allowlisted tags sent as headers to configured LLM gateways only, so subagent spend rolls up to the root conversation (43397c9). v1.67.0: a resumed `task` keeps the parent's prompt cache key ([fdaa9f1](https://github.com/OpenHands/software-agent-sdk/commit/fdaa9f107db960290c87c176d34af4b6da745207)); a Responses stream that ends without its `completed` event counts as no response ([f0d5a3e](https://github.com/OpenHands/software-agent-sdk/commit/f0d5a3e3ca1d6e5e0c9a9ca7f241fe8cc379fe35)); configured reasoning effort forwarded for ChatGPT subscriptions; dotted Claude versions matched in OpenRouter ids. | Strength: cache affinity | [call_context.py](https://github.com/OpenHands/software-agent-sdk/blob/v1.66.0/openhands-sdk/openhands/sdk/llm/call_context.py), [43397c9](https://github.com/OpenHands/software-agent-sdk/commit/43397c94230a128934d117f2c03d03b20a469837) |
| tools | terminal (tmux), file_editor, browser, task. **Verified:** secret values are masked as `<secret-hidden>` in observations, including streamed output split across chunk boundaries (`StreamOutputMask` holds back max-secret-length − 1 chars). v1.67.0: masking now finds **every occurrence of every value first, overlapping ones included**, and hides each overlapping run as one placeholder; the old longest-first sequential `replace` could consume characters another occurrence needed (`ab`+`bc` in `abc`, `00` in `000`) and leave the rest in cleartext (**Verified**, [ef7303f](https://github.com/OpenHands/software-agent-sdk/commit/ef7303ff0f925f378d0a6c32a7a185f799fe5de0)); the TS client got the same fix plus rotation ([1201f32](https://github.com/OpenHands/software-agent-sdk/commit/1201f32b5cc94766385ab4f9218458c948b18b49)). On interrupt, completed tool outcomes in a parallel batch are kept ([8f482bb](https://github.com/OpenHands/software-agent-sdk/commit/8f482bb10b9455936688a2605fcc6ca5e2ba128f)). Still open in the map: #7002 (Python rotation), timeout flag false on timed-out commands (#6991). | Strength: chunk-safe masking. Limitation: rotation leaks | [secret_registry.py](https://github.com/OpenHands/software-agent-sdk/blob/v1.66.0/openhands-sdk/openhands/sdk/conversation/secret_registry.py), [S13 map](https://github.com/OpenHands/software-agent-sdk/blob/v1.66.0/.agents/skills/verify-sdk/references/feature-map/S13-security-confirmation.md), [S14 map](https://github.com/OpenHands/software-agent-sdk/blob/v1.66.0/.agents/skills/verify-sdk/references/feature-map/S14-core-tools.md) |
| session | Event-sourced conversations; pause/resume; fork. App v1.46: one corrupted conversation is shown as a broken row instead of breaking the history list. SDK v1.67.0: `run()` stops when a step ends in ERROR status without raising ([99e2bee](https://github.com/OpenHands/software-agent-sdk/commit/99e2beecf75a598c40c3cb3630800146fe7bbb29)); resume skips tools whose module can no longer be imported ([199f738](https://github.com/OpenHands/software-agent-sdk/commit/199f73833e30e0815ac5db814290eb5e79df2a0f)). | Strength | [ccdc5f5](https://github.com/OpenHands/OpenHands/commit/ccdc5f51c3595fafdbf2ce57706cef65c3c52d6b) |
| extension | Skills, plugins, MCP, hooks (allow/deny only). Still open: an MCP tool whose name collides with a built-in (single server, unprefixed) makes conversation start fail with `Duplicate tool names` (#6992); hooks never see conversation secrets (#6966). | Limitation: name collisions abort startup | [S09 map](https://github.com/OpenHands/software-agent-sdk/blob/v1.66.0/.agents/skills/verify-sdk/references/feature-map/S09-mcp.md), [S10 map](https://github.com/OpenHands/software-agent-sdk/blob/v1.66.0/.agents/skills/verify-sdk/references/feature-map/S10-hooks.md) |
| delegation | `task` tool with named subagent definitions, per-subagent caps, `sub_agent_scope`. v1.65.0 removed the older `DelegateExecutor` (parallel spawn/delegate), leaving one delegation tool (135b351). Still open: with no confirmation handler a subagent's actions that wait for confirmation are **approved**, and the parent's security analyzer is not passed to the subagent (#6999); task index lives only in memory, so resume after reopen fails (#6990). | Limitation: subagents fail open | [135b351](https://github.com/OpenHands/software-agent-sdk/commit/135b3511bd64f0c9396a4f4a750c40b2763cbd15), [S11 map](https://github.com/OpenHands/software-agent-sdk/blob/v1.66.0/.agents/skills/verify-sdk/references/feature-map/S11-subagents-delegation.md) |

## Strengths worth grafting

- Risk-threshold approval (ConfirmRisky) plus deterministic policy rails that force HIGH for fetch-to-exec, raw-disk and catastrophic deletes; unparseable shell is UNKNOWN (Verified, security/defense_in_depth/policy_rails.py)
- StuckDetector with five patterns (repeat action+observation, action+error, monologue, alternating, context-window error loop) (Verified, conversation/stuck_detector.py)
- Subagent definitions with per-subagent iteration and budget caps and resumable task ids (Verified, subagent/schema.py)
- file_editor keeps 10 undo versions per file (Verified)
- **Overlap-safe secret masking**: collect all occurrence spans of all secret values, merge overlapping spans, replace each merged run once (**Verified** at SDK v1.67.0, [ef7303f](https://github.com/OpenHands/software-agent-sdk/commit/ef7303ff0f925f378d0a6c32a7a185f799fe5de0) `_mask_occurrences`). Oxgraft's `secrets.rs` `mask_with` still does longest-first sequential `replace` (**Verified** by reading), the bug this fixes.
- Security advisory fix: Docker/Apptainer agent-server launch binds to loopback by default, always requires a session key, passes it by environment name (never on the command line) and redacts it from model output ([c3ee97f](https://github.com/OpenHands/software-agent-sdk/commit/c3ee97ff651e1ed9876ba535777f817d7e2e410e)). Not applicable to Oxgraft today (no server mode).
- Secret masking across observations, chunk-safe for streamed output (**Verified** at v1.66.0, [secret_registry.py `StreamOutputMask`](https://github.com/OpenHands/software-agent-sdk/blob/v1.66.0/openhands-sdk/openhands/sdk/conversation/secret_registry.py))
- Prompt-cache affinity: per-conversation `prompt_cache_key` for OpenAI, `session_id` for OpenRouter, because OpenRouter otherwise hashes the opening messages, which compaction rewrites (**Verified**, [call_context.py](https://github.com/OpenHands/software-agent-sdk/blob/v1.66.0/openhands-sdk/openhands/sdk/llm/call_context.py))
- Fail closed when the settings file that carries the confirmation policy exists but is unreadable; "absent" and "unreadable" are distinct states (**Verified**, [4845439](https://github.com/OpenHands/software-agent-sdk/commit/48454394015dc5599ce179831a0a3bb1bb881013)). Oxgraft already does this for `config.toml` (`load` returns an error on bad TOML).
- Manual condense never executes pending, unconfirmed actions (**Verified**, [77df194](https://github.com/OpenHands/software-agent-sdk/commit/77df19434ad41b62f55fe78e65e5bc7371015ca5)). Not applicable to Oxgraft: approvals are synchronous and compaction replaces the whole history.
- A stop request that arrives during startup is not lost (**Verified**, [9f5fada](https://github.com/OpenHands/software-agent-sdk/commit/9f5fada638ef71457ece98859571e835d1b15561)).
- Process: a maintained "feature map" of behaviours with stable ids (`S11.task-confirmation`), each with shell recipes run against a scripted model or a live one (exit 3 = `blocked` when no key), a daily maintenance pass, and "Known failure" notes linked to issues ([verify-sdk SKILL.md](https://github.com/OpenHands/software-agent-sdk/blob/v1.66.0/.agents/skills/verify-sdk/SKILL.md)). Upstream uses it to publish its own open defects.

## Limitations to avoid

- Risk label comes from the model itself (LLMSecurityAnalyzer returns action.security_risk)
- Condensation triggers on event count (240), not tokens
- Hooks cannot return ask (only allow/deny)
- Narrow litellm pin
- A subagent with no confirmation handler auto-approves actions awaiting confirmation, and the parent's security analyzer is not inherited (claimed by upstream's own map at v1.66.0, issue #6999; [S11 map](https://github.com/OpenHands/software-agent-sdk/blob/v1.66.0/.agents/skills/verify-sdk/references/feature-map/S11-subagents-delegation.md)). Testable: "a writing subagent whose action needs approval, with no interactive approver, does not run it".
- The summarising condenser accepts an empty or whitespace summary, and doesn't read `finish_reason="length"`, so events are forgotten (#6957, [S06 map](https://github.com/OpenHands/software-agent-sdk/blob/v1.66.0/.agents/skills/verify-sdk/references/feature-map/S06-context-condensers.md)). Oxgraft rejects empty summaries (Verified, `agent.rs` `compact`) but, like OpenHands, does not check whether the summary was cut off at max_tokens.
- Tool-name collisions are a hard failure: an MCP tool that shares a built-in's name stops the conversation from starting (#6992, [S09 map](https://github.com/OpenHands/software-agent-sdk/blob/v1.66.0/.agents/skills/verify-sdk/references/feature-map/S09-mcp.md)). Oxgraft prefixes MCP tools, but its sanitize-then-truncate-to-64 naming can still produce duplicates (`a.b` and `a_b`, or long names sharing a 64-char prefix) and nothing de-duplicates them (Verified by reading `oxgraft-tools/src/mcp.rs` `tool_name`).
- Sequential longest-first `replace` masking leaves part of an overlapping secret in cleartext (fixed upstream in SDK v1.67.0; Oxgraft has the same pattern). Testable: secrets `aaaaXXXXbbbb` and `bbbbYYYYcccc` overlapping in `aaaaXXXXbbbbYYYYcccc` leave no fragment of either.
- Secret rotation leaks both old and new values into output and persisted state (#7002); secrets are not passed to hooks (#6966).

## Change log of our reviews

| Date | Upstream range | Reviewer | Summary |
|---|---|---|---|
| 2026-11-25 | first review at v1.45.0 | research agent for the Oxgraft build session | risk-scored approval with shell rails, 5-pattern stuck detector, budgeted subagents; model self-labels risk, event-count condenser |
| 2026-12-08 | v1.45.0..v1.50.0 (SDK v1.64.0..v1.66.0) | autopilot review agent | quiet period, mostly UI and fixes: condense skips pending confirmations, batch atomicity across validation errors, settings fail closed, pause during startup kept, DelegateExecutor removed, loopback DNS-rebinding guard; upstream's verify map documents subagents failing open (#6999), empty condenser summaries (#6957), MCP name collisions (#6992) |
| 2026-12-08 | v1.50.0..v1.51.0 (SDK v1.66.0..v1.67.0) | autopilot review agent | app: projects/UI only; SDK: overlap-safe secret masking, completed outcomes kept on interrupt, run() stops on ERROR status, resumed task keeps cache key, Responses stream without `completed` = no response, agent-server launch advisory (loopback + session key). Open map issues (#6999, #6957, #6992, #7002) unchanged |

# Capability matrix

Seams × harnesses. **Bold** = Oxgraft's current default. "?" means not yet
reviewed at a pinned upstream version. Update this file in the same change that
updates a harness profile or adds or promotes a strategy.

## Oxgraft today

| Seam / area | Default | Also available | Ideas still to evaluate (donor) |
|---|---|---|---|
| edit_format | **search_replace** (GRAFT-0001) | whole_file, search_replace_tolerant (GRAFT-0015), apply_patch (GRAFT-0024), hashline (0172, profile `hashline`; snapshot tag + line ops + seen-line guard; trial, benchmark first) | fuzzy diff (cline); "already applied" hint when a failed edit's new text is in the file (opencode, GRAFT-0206, trial); typographic quote/dash/space tier for edit matching (codex, GRAFT-0207, trial) |
| context | **pinned_then_in_order** + compaction (GRAFT-0023; overflow retry 0131, thrash breaker 0119; `context_compacted` event 0154; prompt-cache misses named with their cause, `cache_miss` event 0188 trial; git context bounded to 5 s 0115) | `map` tool (0053), pinned system prompt with instruction changes sent as a diff (0160, opt-in `pin_system_prompt`), trace_compaction (0159, profile `trace-compaction`; no model call, ADR 0012), summary_with_trace_fallback (0159, profile `summary-fallback`), `compact_at` cap for large windows (0168), `recall` tool over an archive of compacted history with a mechanical anchor index (0169, opt-in `recall`), prune_old_tool_output (0111, profile `lean-context`; last two tool batches and results under ~1 KiB never stubbed 0155) | ranked repo map with tree-sitter (aider), retrieval; model-directed pruning of earlier tool results, applied as a whole-history replacement (freehand, GRAFT-0198, needs ADR); cumulative read/modified file lists carried across compactions (pi, GRAFT-0209, trial) |
| approval | **ordered_rules** (GRAFT-0002) + risk rails (0042; rails judge destructive commands by target: home, root, `..`, absolute or unresolved paths, whole workspace, broad globs, 0190 trial; signalling processes beyond the command's own (pkill, killall, taskkill /im, kill -1, kill $(pgrep …)) asks, 0195 trial); hidden characters escaped in prompts (0130); approvals bound to the file seen at the prompt (0148); `--yes` never approves rail commands (0149); network fetchers in bash are rails, pointing to web_fetch (0150); hidden characters in commands are rails (0157); every approval event names who decided, unasked allows included (0158); shell commands can be edited at the prompt and are re-checked (0161); `approvals suggest` proposes rules from commands approved by hand, rails and destructive classes excluded (0164); model told when the approval mode changes (0140); rules see through shell wrappers (0117; background `&`, stdin shells and option clusters covered, unknown wrapper options fail closed); case-insensitive paths on macOS/Windows (0127); `.env.*` denied, templates allowed via `unless` (0128) | inert_reads (0047), allow_all; modes read-only/auto-edit/full-auto (0052); pre_tool hooks can ask, approved only by a person (0184, trial) | per-tool modes in chat; process-kill rails: `kill -1`, `pkill`, `killall`, the harness's own pid (claude-code, GRAFT-0195); input typed before an approval prompt never answers it (codewhale, GRAFT-0213) |
| sandbox | **none** | workspace_write (GRAFT-0025; `.git` and agent config read-only 0133, trusted bwrap only 0134; limits described in the prompt 0147); own git calls ignore repo config programs (0125); egress allowlist proxy, empty by default (`sandbox_network`, 0174, trial; Linux and macOS); one-command expansion on denial approved only by a person (`sandbox_expansion`, 0178, trial) | Landlock without bwrap (codex), containers (openhands); deny reads of `~/.ssh`, `~/.aws`, `.env*` in the sandbox by default (codewhale, GRAFT-0212) |
| provider | Anthropic native, 10 OpenAI-compatible presets (GRAFT-0009), Claude on Amazon Bedrock (SigV4, environment credentials or AWS profile static keys; 0182, 0186, trial) and Google Vertex AI (OAuth token from env, `authorized_user` Application Default Credentials or trusted gcloud; 0183, 0187, trial), streaming (GRAFT-0045); prompt-cache key and cached-token reporting (0146); quota errors fail fast, HTTP-date Retry-After (0156); image input on user messages, refused for models that can't take it (0177, ADR 0014); images in tool results: `read` returns image files as images (trial `read_images`, 0181, ADR 0016), a text note when the model can't take them or a cap is hit | mock; opt-in `[provider] fallback` chain with per-cause rests, `provider_fallback` event (0200, trial) | Bedrock/Vertex| reasoning-token count in usage, `session_finished` and on the thinking line (claude-code, GRAFT-0201, proposed; ADR 0019) |
| tools | read, write, edit, ls, glob, grep (opt-in enclosing-definition headers `grep_symbols`, 0189 trial), map, bash (+ background, bash_output; bounded streamed output 0129), todo, web_fetch; known secrets masked in tool output and streamed text, overlapping values in full (0145, 340); optional `null` arguments the schema rejects dropped, required ones re-asked (0044, 342); read files changed by a command or post_tool hook named (`report_changed_files`, 0185, trial); timed-out commands move to the background (0141), background exits noticed (0142), long Windows commands via env (0143); oversized results of any tool saved in full with a preview (0152); typed `error_kind` on failed results (0153); loop guard also catches 2–4 call cycles (0151); mixed-EOL-safe edit (0112), non-UTF-8 refusal (0113), `./`-anchored glob (0114); incomplete grep and killed commands flagged (0196, trial) | skill, MCP, task; `diagnostics` from user-configured language servers, sandbox-confined, workspace can't choose the binary (0165); language-server errors appended after edits (0175, opt-in `diagnostics_after_edit`, errors only, bounded wait); opt-in tool-argument repair before validation (JSON-string arrays/objects, exact numeric/boolean strings, lone value→array, built-in aliases), with a note in the result and a `tool_input_repaired` event (`argument_repair`, 0204 trial) | semantic code navigation via LSP (crush/opencode); stop processes the agent left running when an interactive session ends (oh-my-pi, GRAFT-0211) |
| session | save/resume/repair, undo (GRAFT-0005, 0020), per-turn checkpoints (0046; stale git locks in the checkpoint repo cleared under an Oxgraft repo lock, off only after 3 failed checkpoints in a row, 0210 trial), fork (0049); pre-finish checklist once per user turn (`finish_checklist`, 0179, trial); stale-results guard warns then stops when tool results keep repeating (`stale_results_stop`, 0192, trial); live thinking line in the terminal (0180, no token count yet); resume by last save (0116), one process per session (0126); resume/fork keeps restrictions (0139) | budgets (0021); verify-from-clean-state prompt (0171, opt-in `verify_prompt`); model-graded rubric at finish (`run --rubric`, 0163); verify gate after K unverified changes (0162, opt-in `verify_gate`); opt-in parallel read-only calls in one turn, checks and prompts sequential, results in call order (0173, `parallel_reads`); opt-in `turn_meter`: one-line turn/context/tokens/cost meter the model reads (0197, trial); eval profile `minimal` with profile `tools` allowlist and `system_prompt` override (0199, trial); forks keep the pinned prompt and instruction snapshot when no `<context_update>` follows the fork point (0202, trial, with `pin_system_prompt`); per-session scratchpad outside the workspace in the data dir, used from bash (file tools stay in the workspace), writable in the sandbox, shared with writing subagents, listed after compaction (`scratchpad`, 0205 trial) | session tree UI (pi); restore only agent-attributed paths, leaving the user's edits between runs (opencode, GRAFT-0208, trial) |
| extension | skills (0017), hooks (0018), MCP (0022), workspace trust (0019) bound to a content fingerprint, `oxgraft trust` (0118); MCP: unique names (0120), allowlisted stdio env (0135), HTTP session renewal (0136); skills/commands/agents read only small regular files, skips named in doctor (0194, trial) | declarative custom shell tools `[[tools]]`, approved as the expanded `bash` command, trust-gated (0166); MCP schemas deferred behind `tool_search` (0167, opt-in `defer_mcp_tools`; catalogs of at most 10 tools within `defer_mcp_tools_eager_bytes` sent whole, decided per session and switched to deferring once if the catalog outgrows it, 0203 trial); bounded memory the user approves note by note, applied next session, stored in the user data dir (`remember`, `oxgraft memory`; 0170, opt-in `memory`) | plugins (deepseek-harness), recipes (goose) |
| delegation | read-only `task` subagent (0026), named subagents from agent files (0106); subagents fail closed, never prompt (0144); opt-in writing subagents in git worktrees, never merged without `oxgraft worktree apply` (0176, `writing_subagents`) | — | writing subagents in worktrees (claude-code) |

## By harness

All 17 originally watched harnesses were re-reviewed at their latest tags on 2026-12-08 (Roo Code is archived), and nine harnesses found by `pnpm watch --discover` got first reviews the same day. Per-seam detail, strengths and limitations with sources are in `learning/harnesses/<id>.md`; ideas not yet taken are in ROADMAP.md ("Backlog from reviews") and `learning/autopilot.md`. Grafts per donor (generated from the graft records' `donor` field):

| Harness | Reviewed at | Grafts taken into Oxgraft |
|---|---|---|
| codex | rust-v0.175.0 | 0006, 0008, 0010, 0024, 0025, 0030, 0032, 0034, 0043, 0051, 0052, 0073, 0075, 0089, 0094, 0095, 0101, 0108, 0133, 0134, 0135, 0136, 0147, 0177, 0180 |
| goose | v1.62.0 | 0019, 0022, 0033, 0055, 0072, 0090, 0091, 0138 |
| opencode | v2.5.0 | 0002, 0003, 0009, 0014, 0026, 0038, 0045, 0059, 0060, 0061, 0066, 0074, 0086, 0087, 0105, 0106, 0110, 0111, 0175 |
| claude-code | v2.1.340 (docs) | 0012, 0013, 0016, 0017, 0018, 0028, 0031, 0036, 0056, 0057, 0062, 0067, 0069, 0070, 0071, 0076, 0077, 0078, 0080, 0081, 0085, 0092, 0093, 0096, 0097, 0098, 0099, 0100, 0102, 0104, 0107, 0109, 0112, 0113, 0114, 0115, 0119, 0173, 0174, 0176, 0182, 0183 |
| gemini-cli | v0.73.0 | 0027, 0037, 0058, 0116, 0117, 0118 |
| pi | v1.8.0 | 0023, 0049, 0050, 0131, 0132 |
| deepseek-harness | dsh-v0.2.3-alpha.4 | — |
| aider | v0.86.2 | 0001, 0011, 0015, 0035, 0039, 0053, 0064, 0065, 0079, 0082, 0083, 0088, 0103 |
| cline | v4.1.28 | 0005, 0020, 0029, 0041, 0046, 0084 |
| kilocode | v7.8.44 | 0126, 0127, 0128, 0129, 0130, 0148 |
| roo-code | not reviewed (archived) | — |
| continue | v2.0.0-vscode (archived) | — |
| qwen-code | v0.29.7 | 0040, 0054, 0137, 0184 |
| openhands | v1.51.0 | 0021, 0042, 0120, 0144 |
| swe-agent | v1.1.0 | 0004, 0044, 0048, 0063, 0179 |
| mini-swe-agent | v2.4.6 | 0007 |
| crush | v0.105.0 (clean-room) | 0047, 0125 |
| hermes-agent | v2026.9.24 | 0169, 0170 |
| deepagents | deepagents-code==0.2.19 | 0171 |
| oh-my-pi | v19.4.10 | 0172 |
| vtcode | 0.189.0 | 0185 |
| forgecode | v2.14.0 | — |
| letta-code | v0.34.98 | — |
| kimi-code | @moonshot-ai/kimi-code@2.9.1 | — |
| warp | master@fe7a4cc (manual review, clean-room) | — |
| codewhale | v0.10.5 | — |
| jcode | v1.5.0 | — (proposed 0188–0190) |
| deepcode | v2.4.0 | — (proposed 0191–0193) |
| freehand | v0.1.5 | — (proposed 0197–0199, 0210) |
| janus | v0.3.2 | — (proposed 0200) |
| command-code | npm@1.96.1 (manual review, docs only) | 0204, 0205 (trial) |
| fuxi | v0.1.8 (docs only) | — |

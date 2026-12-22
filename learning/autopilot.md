# Autopilot

The work queue for unattended agent sessions (scheduled wake-ups, loops).
A session that wakes up with "autopilot" in its prompt reads this file, takes
the first unchecked item it can finish, does it end to end, ticks it here,
logs one line under **Log**, and pushes. Humans may reorder or add items.

## Rules (on top of AGENTS.md)

- Branch: push to the session's development branch; one open PR collects the
  work. Never merge, never push to `main`, never force-push.
- Never mark a graft `adopted` and never edit `profiles/default.toml`: those
  need a maintainer and evidence. New behaviour ships as a strategy/profile,
  status `trial`.
- License policy in `learning/watch.toml` is binding. Upstream access from a
  sandboxed session: `git clone --filter=blob:none` and raw files work; the
  GitHub API for other repos does not. Use `node scripts/watch-harnesses.mjs --git` (add `--discover` with `NODE_USE_ENV_PROXY=1`).
- `pnpm check` (at least `pnpm check:rust && pnpm check:repo`) must pass before
  every push. If CI fails on the PR, fixing it is the first item.
- Small commits, Conventional Commits, one iteration per feature in
  `learning/iterations.md`. Update `STATUS.md` at the end of each session.
- If an item turns out to need a human (API key, design decision, ADR
  approval), write the question under **Needs a maintainer** and move on.

## Queue

### Watch and learn
- [x] Watcher: tag patterns, archived harnesses never stale, `--git` mode
- [x] Catch-up review of the 13 harnesses behind in issue #3 (watch-harnesses skill)
- [x] Graft proposals from that review: implemented directly where the gap was verified (GRAFT-0111..0136); the rest are listed under **Proposed, not started**
- [x] Discovery: `--discover` in the watcher (new/fast-growing open source
      coding harnesses not in watch.toml), shown in the weekly issue
- [x] Discovery pass: first reviews of hermes-agent, deepagents, oh-my-pi, vtcode,
      forgecode, letta-code, kimi-code, warp (added to watch.toml; warp `status = "manual"`)
- [x] First review of codewhale-hq/Codewhale (v0.10.4)

### Improve the harness
- [ ] Implement the highest-value proposed grafts as trial strategies (implement-graft skill) (GRAFT-0214 done as trial setting 870–872)
- [x] (2026-12-22 watch) `find -prune -delete` also deletes the pruned folder (claude-code 2.1.35x refuses it): does the rails/rules path ask? Fine, no change (948 unused): probed, `inert_reads` never allows `-delete`, so `find x -prune -delete` asks like `find x -delete`; `find . -prune -delete`, `find -prune -delete`, `find * …`, `find src/.. …` and `-prune -o … -delete` from the root are rails
- [x] (2026-12-22 watch) NUL bytes in command output: do they break later provider requests? Fixed (949, SPEC-0003 AC185): reproduced `a\u0000b` in the history; core now writes NUL in tool and check output as `\0`
- [x] (2026-12-22 watch) Windows `shell_kind()` searches relative PATH entries for `sh.exe` (bash.rs); MCP and headers code skip them (mistral-vibe 3.2.5 fixed the same). Fixed (950, SPEC-0002 AC142): only absolute entries outside the current directory
- [x] (2026-12-22 watch) Can a trusted repo's `.mcp.json` name a user-level MCP secret? (copilot-cli 1.0.125 fixed repo plugins reading user MCP secrets) Fine, no change (951 unused): probed, a same-named repo server replaces the user's entry whole and gets none of its `env`/`headers`; `${VAR}`/`env_vars` reach only Oxgraft's environment, which a trusted repo's hooks already inherit, and editing `.mcp.json` voids trust (fingerprint)
- [x] (2026-12-22 watch) 429 retried at two layers inside the fallback chain (GRAFT-0200)? qwen-code 0.30.9 fixed the same multiplication. Fine, no change (952 unused): providers never retry; the chain asks each model at most once per call; probed under core retries, two always-429 models get 6 requests each (the policy's attempts), a Retry-After paces them, one over 60 s stops at 1 each
- [x] Known problem: the `context` seam is selected but never consulted by the loop (ADR 0008, GRAFT-0111)
- [x] Backlog: parallel read-only tool calls (trial: GRAFT-0173, `parallel_reads`)
- [x] Backlog: sandbox network egress via an allowlisting proxy (trial: GRAFT-0174, ADR 0013)
- [x] Independent review of iterations 146–156: 2 serious, 2 correctness, 3 minor findings; fixes in flight (iterations 157–161)
- [x] Independent review of iterations 157–199: 4 serious, 3 correctness, 2 minor findings, all fixed (iterations 206–214):
  - [x] (206) shell piped/here-string into `sh`, lone `&`, busybox/script/flock/watch/coproc bypass bash deny rules
  - [x] (207) clustered short options (`env -iu`, `xargs -0n`, `sudo -nu`) misparsed by the wrapper unwrapper
  - [x] (208) bash spill file beyond 8 MiB is unbounded (filled a disk)
  - [x] (209) git hardening misses textconv and repo-configured signing programs
  - [x] (210) Linux sandbox doesn't stop *creating* missing protected paths (`--ro-bind-try`); the prompt note overstates it until fixed
  - [x] (211) stale session-lock takeover race
  - [x] (212) trust fingerprint: profile-by-path not covered, corrupt store re-trusts, worktree checked against parent
  - [x] (213) raised max_tokens can 400 and fail the run
  - [x] (214) compaction accepts a reply with a tool call as the summary
- [x] Independent review of iterations 200–221: 4 serious, 4 correctness, 7 minor findings (fixes in flight as iterations 228–241):
  - [x] (228) renaming `.github` escapes the read-only `.github/workflows` (bwrap and Seatbelt)
  - [x] (229) another Oxgraft process can remove a placeholder a running sandbox relies on
  - [x] (230) bash spill files: no total cap; pruning can unlink files still being written
  - [x] (231) network rail misses fetchers after a leading redirect or inside a function body
  - [x] (232) deny rules bypassed by process substitution, leading redirects, functions and `case` arms
  - [x] (233) PowerShell network rail misses backslash paths
  - [x] (234) commit signing set in an included git config file is turned off
  - [x] (235) Gemini's ordinary 429 ("quota … billing") fails fast instead of retrying
  - [x] (236) trust-store stale-lock takeover race
  - [x] (237) huge `Retry-After` year overflows
  - [x] (238) offloaded web/MCP output loses its untrusted fence
  - [x] (239) graft-results frontmatter cuts quoted `#`
  - [x] (240) cycle loop guard blocks `sleep` + `bash_output` polling
  - [x] (241) edited-command note claims it ran when it was refused; edits feed the loop guard twice
- [x] (263) `git -c x=y push`, `git -C . push` slip past a `git push*` deny rule; program-running `-c` keys ask (env-var git config such as `GIT_SSH_COMMAND` still out of scope)
- [x] (264) `approval_resolved` says `decided_by: "user"` when `--yes` answered: no change; docs/headless.md defines `user` as "the approver was asked (with `--yes`, the automatic yes)" and documented filters rely on it. A person-vs-automatic distinction would be a new optional field (protocol is append-only); left for the maintainer
- [x] Independent review of iterations 322–334: 1 serious, 2 correctness, 2 minor findings (fixed as iterations 335–339):
  - [x] (335) Vertex runs `gcloud` by bare name from PATH, unsandboxed, in the workspace: a sandboxed command can plant one (`.`, empty or workspace PATH entries)
  - [x] (336) after the finish checklist, a failing test run is hidden: the run ends Done with the earlier answer
  - [x] (337) images: no request-wide count (100) or pixel-size limits (8000 px; 2000 px past 20 images); 5 MB measured on decoded bytes
  - [x] (338) sandbox expansion: a repository whose `HEAD` is a symlink isn't recognised
  - [x] (339) sandbox expansion: an outside-home `XDG_CONFIG_HOME`/`XDG_DATA_HOME` is protected only at its `oxgraft` subfolder
- [x] Independent review of iterations 335–343: nothing serious, 2 correctness, 5 minor findings (fixed as iterations 344–348):
  - [x] (344) pre_tool hook: non-UTF-8 stdout and a legacy `decision` beside `hookSpecificOutput.permissionDecision: "deny"` let the call run; malformed JSON is ignored
  - [x] (345) Vertex: a snap-installed `gcloud` runs as `/usr/bin/snap` (canonical path, wrong argv[0])
  - [x] (346) hooks: a backgrounded child holding stdout/stderr blocks past the timeout
  - [x] (347) `report_changed_files` and the stale-file guard compare mtime only (coarse timestamps)
  - [x] (348) sandbox expansion: outside-home `XDG_CACHE_HOME` unprotected; Windows `gcloud` trust is location-only (document)
- [x] (349) `verify_command` / `--until` checks (`run_check`): bound the pipe reads by the timeout like hooks (346), so a backgrounded process holding output can't stall a run
- [x] (350) Bedrock: read AWS shared config/credentials profiles (`AWS_PROFILE`, static keys, region) when no environment credentials are set (GRAFT-0186)
- [x] (351) Vertex: Google application-default credentials (`authorized_user` refresh token) without `gcloud` (GRAFT-0187)
- [x] Independent review of iterations 349–351: nothing serious; 4 correctness, 4 minor (fixed as 352–357):
  - [x] (352) Bedrock: SSO or `credential_process` beside static keys: AWS tools use SSO/the process, Oxgraft the keys (different identity)
  - [x] (353) Bedrock: `AWS_DEFAULT_PROFILE` ignored (signs as `default`)
  - [x] (354) Vertex: a huge `expires_in` panics the token cache
  - [x] (355) `run_check`: background processes a check starts outlive it (one orphan per verify iteration)
  - [x] (356) AWS file parser: duplicates merged, inline comments stripped, `[default]`+`[profile default]` merged, keys mixed across files
  - [x] (357) global masking-list test fragility; document that a well-known ADC file now wins over gcloud
- [x] (358) hooks: kill a timed-out hook's whole process tree like `run_check` (355), not only the shell
- [x] Independent review of iterations 352–358: 1 serious (Ctrl-C ignored while a background child holds a check's output), 3 correctness, minor (fixed as 359–363):
  - [x] (359) a cancel is ignored while a check's or hook's background child holds its output
  - [x] (360) SIGTERM/SIGHUP leave checks and hooks running
  - [x] (361) a reaped check leader's process group can be signalled after pid reuse
  - [x] (362) checks and hooks that use the terminal stop (SIGTTIN/SIGTTOU) and hang
  - [x] (363) fixed-path `kill`/`taskkill`; AWS section names not trimmed; legacy `aws_security_token`
- [x] Independent review of iterations 359–363: nothing serious; 1 correctness, minor (fixed as 364–367):
  - [x] (364) the sentinel is a child of an exec'd command: programs that reap until ECHILD hang until timeout
  - [x] (365) no `/bin/sh`: every check fails and every pre_tool hook blocks
  - [x] (366) untrack a check before reaping it on timeout/interrupt
  - [x] (367) AWS: both `aws_security_token` and `aws_session_token` set
- [x] (368–369) First reviews of newly discovered harnesses jcode (Rust, MIT) and HKUDS/DeepCode (MIT); decline the other discovery candidates
- [x] (370) GRAFT-0190 risk rails judge destructive commands by target (`find -delete`, `shred`, `truncate`, `git clean`, `chmod -R`, `rm -r ~`)
- [x] (371) GRAFT-0193 checks Oxgraft runs fail when any pipeline stage fails (`cargo test | tail`)
- [x] (372) GRAFT-0191 one tool-free wrap-up answer when the token budget or turn limit stops a run
- [x] Independent review of iterations 370–372: 1 serious (command substitution slips the new target rails), 5 correctness/minor (fixed as 373–378):
  - [x] (373) `rm -r $(echo ~)`, backticks, `find $(pwd) -delete`: substituted targets read as inside
  - [x] (374) `find ~ | xargs rm -r`: stdin-fed xargs targets not judged
  - [x] (375) `find . ! -name x -delete` and other operator orders escape the name-test exemption
  - [x] (376) `cd /abs/workspace && rm notes.txt` asks (rails don't know the workspace root)
  - [x] (377) broad globs with letters (`[a-z]*`), `builtin cd`, dynamic command words
  - [x] (378) wrap-up budget reserve can leave a run worse off; SIGPIPE warning for `| head` checks
- [x] (379) GRAFT-0188 name the cause of prompt-cache misses (jcode)
- [x] (380) GRAFT-0189 grep hits name their enclosing symbol (jcode); seen-line folding needs an ADR
- [x] Independent review of iterations 373–380: 1 serious (a `cd` behind `if`/`{`/`eval`/`time` slips the target rails), 4 others (fixed as 382–386):
  - [x] (382) `if cd ~; then rm -r x; fi`, `{ cd ~; rm -r x; }`, `eval cd /; rm -r etc`, `CDPATH=/ cd etc`
  - [x] (383) `rm ${HOME%/}/.bashrc` and other `${HOME…}` operators; broad `find -name` patterns; root equal to home
  - [x] (384) wrap-up estimate stale after a mid-run compaction
  - [x] (385) grep_symbols headers use up the match budget
  - [x] (386) cache watch rehashes the whole history every request
- [x] Adversarial review of the target rails after 382–386 (is the parse-based approach converging?)
- [x] Fix the rails review findings (pipe-to-shell, variable-held commands, unknown wrappers, braces, env -C, find -exec chmod, verbs, extglob, cd-depth false positives) (387+)
- [x] Triage upstream releases: codex rust-v0.175.0, claude-code v2.1.340, gemini-cli v0.73.0 (watcher 2026-12-09); grafts started:
  - [x] (397) GRAFT-0194 skill discovery reads only small regular files (a FIFO SKILL.md hangs `oxgraft doctor`)
  - [x] (398) GRAFT-0196 a search or command cut short is never reported as a clean negative
  - [x] (399) GRAFT-0195 risk rails ask before signalling processes beyond the command's own
- [x] Review of iterations 387–399 (rails indirection fixes, kill rails, bounded skill discovery, incomplete grep)
- [x] Fix review 387–399 findings: exponential blowups and a panic in the rails, cd/variable tracking that ignores control flow, kill-rail false positives (400+)
- [x] Review of iterations 400–416 (rails budget and control-flow fixes, turn meter, minimal profile, fallback chain)
- [x] Fix review 400–416 rails findings: nested pid finders, conditional values in non-recursive rails, signallers behind runner wrappers (418+)
- [x] Fix review 400–416 fallback/profile findings: broken fallback member turns retryable into fatal, rests vs retries, merged cut-off text, chat fallback silent, allowlist and subagents, safety line in prompt overrides (430+)
- [x] Review of iterations 417–439 (value sets in the rails, runner fail-closed, fallback chain fixes, profile allowlist/prompt fixes)
- [x] Fix review 417–439 findings with coarse fail-closed rules (shift past the end, special-builtin prefix assignments, mix enumeration slow and noisy, quoted pid finders, runner option values) (440+)
- [x] Review of iterations 440–461 (coarse rails rules, per-conversation fallback rests, sentinel signal ignore, saved-output lock)
- [x] Fix review 440–461 findings with coarse rules: uncertain IFS, aliases, functions forwarding to kill, NOT_RUNNERS that run commands, same-line symlinks, `mv`/`rsync --delete` (462+)
- [x] Review 460–491 (report review-473: 3 serious incl. one ask→allow regression from fix 462, 7 correctness, 4 minor); 473 fixed the CI timing failure
- [x] Fix review-473 findings: rails (474–485), GRAFT-0203 eager decision (486–487)
- [x] Triage discovery candidates: added command-code and fuxi (32 harnesses), 17 ignored with reasons (492–495)
  - [x] (496) GRAFT-0204 repair common tool-argument slips before validation and tell the model (opt-in trial)
  - [x] (497) GRAFT-0205 per-session scratchpad outside the workspace (opt-in trial, fail closed)
- [x] Review 474–497 (report review-498: 0 serious, 3 correctness incl. a scratchpad symlink race under a non-default `sandbox_writable`, 6 minor); 498 fixed the Windows scratchpad path
- [x] Fix review-498 findings (499–507)
- [x] Review 498–507 (report review-508: 1 serious — fix 507 let loops inside `$(…)` through —, 4 correctness, 3 minor)
- [x] Fix review-508 findings (508–512; M2 left: `xargs -I{} {}` / `$_` after a glob, pre-existing)
- [x] Review 508–512 (report review-513: 0 serious, 2 correctness, 4 minor; plus an older fail-open: the kill rail past 5 levels of `$(…)`)
- [x] Fix review-513 findings (513–518; M4 left, parity with old behaviour; Seatbelt fix 518 untested on macOS)
- [x] (519–521) Close the pre-existing rails gaps the reviews noted: `xargs -I{} {}` running a found program, `$_`/`!$` after a glob that may name a signaller, `gh alias set x "!cmd"` shell aliases (coarse rules)
- [x] Review 513–521 (report review-522: 4 serious — alias arguments, `gh alias set` flag order, git config via environment, more input-named-program forms —, 4 correctness, 5 minor)
- [x] Fix review-522 findings (522–533; M4 left; known gap `find … | xargs -n1 bash` script files)
- [x] Review 522–533 (report review-534: 3 serious — redirections hide `sh -c` scripts and alias/config words; runtime command words —, 5 correctness, 5 minor; no regressions)
- [x] Fix review-534 findings structurally (535–544): one redirection-free view of each simple command, one rule for runtime command words, one normalized git-write check
- [x] Review 535–544 (report review-544: 11 serious — 2 regressions from relaxations (viewer basenames, symlinked hooks), 2 new classes (dash `&>`, `.git/commondir`), 7 variant classes of listed forms —, 5 correctness, 5 minor, 3 performance; token-layer axes held)
- [x] Fix review-544 regressions and cheap classes (545–552): S1, S2, S3, S4, over-asking, quadratics; record the rest as advisory gaps for ADR 0020
- [x] Independent correctness review outside the rails (report review-core: 2 serious — subagent worktree apply/copy from a repo subdirectory —, 3 correctness — secrets cut by truncation, mid-line stream cut not retried, data-less SSE event —, 1 minor)
- [x] Fix review-core findings (553–558; finding 3 needs a seam: proposed ADR 0021)
- [x] Second correctness review outside the rails (report review-core2: 1 serious — `write` through a dangling symlink leaves the workspace —, 6 correctness — MCP invalid UTF-8 and CRLF SSE, hook env size, checkpoint line endings and nested repos, overlapping edit match —, 3 minor)
- [x] Fix review-core2 findings (559–568)
- [x] Third correctness review (report review-core3: 2 serious — a planted session file widens `--resume last` past the trust gate; `undo` from a planted session writes outside the workspace —, 3 correctness — piped chat input answers approvals, untrusted limits, trace compaction doubles the task —, 2 minor edit-format matches)
- [x] Fix review-core3 findings (569–576)
- [x] Planted-workspace audit (report review-planted: 3 high — submodule filter runs at session start, user MCP servers run repo code via cwd, planted `core.worktree` leaks `~/.ssh` through `/commit` —, 2 medium — protected paths by spelling and nested `.git`, `.oxgraft` symlinks —, 2 low; trust gate itself sound)
- [x] Fix review-planted findings (577–584)
- [x] Re-audit the planted-workspace fixes (report review-planted2: 1 high — filter driver names with `=` or non-UTF-8 escape the override —, 2 low — repo text printed raw in warnings and /help, FIFO session files and .gitignore hang; no regressions; patch tools only touch `path`)
- [x] Fix review-planted2 findings (585–587)
- [x] `/commit` git calls bounded like checkpoints (FIFO .gitattributes) (588)
- [x] Fourth correctness review (report review-core4: 7 correctness — Ctrl-C ignored by retries and compaction, harness refusals feed the error breaker, parallel reads reset no checklist answer, subagent tokens escape the session budget, Ctrl-C with open todos, stale locks after PID reuse —, 2 minor)
- [x] Fix review-core4 findings (589–594)
- [x] Regression review of today's non-rails fixes (report review-regress: 2 high — no session in or above $HOME with user hooks/MCP; user MCP servers and hooks silently re-rooted at $HOME —, 3 medium — old submodule checkpoints unrestorable, nested-repo rehash every turn, `/commit` of a submodule bump —, 1 low)
- [x] Fix review-regress 1, 2, 5, 6 (607–612)
- [x] Fix review-regress 3, 4 (checkpoints; after the review-grafts206 fixes land)
- [x] Regression review of 599–614 (report review-regress2: 1 high since 567 — `hash-object --stdin-paths` unquotes a nested path starting with `"`, so a snapshot reads any file outside the workspace —, 1 medium — symlinked `.gitignore` read whole every snapshot —, 1 low-medium — names ending in CR —, 1 low, 3 unconfirmed)
- [x] Fix review-regress2 findings (624–628)
- [x] `changed_files` and other `git()` callers trim `-z` output (leading space on the first path lost); reproduce and fix (629)
- [x] Triage upstream releases: freehand v0.1.5 (630, GRAFT-0210 proposed); qwen-code v0.29.8 blocked (repo not readable from this session)
- [x] GRAFT-0210: reproduce the stale checkpoint `index.lock` after a snapshot timeout; if confirmed, fix it (reproduced; 631–632, trial)
- [x] Correctness review of oxgraft-tools built-in tools and skills (report review-tools: 1 serious — check-then-open race lets a sandboxed background command redirect `write`/`edit` outside the workspace or into `.git/hooks` —, 3 correctness — secret filter drops `GIT_CONFIG_KEY_n` but keeps `GIT_CONFIG_COUNT` (every git call fails), custom tools leave children running, `apply_patch` `@@` anchors match substrings —, 4 minor)
- [x] Fix review-tools 1, 5, 8 (file opening; 640–642)
- [x] Hashline edit wrapper `current_text` reads by path (can block on a FIFO); open it through the workspace handle (650)
- [x] Correctness review of oxgraft-cli (report review-cli: 2 serious — planted checkpoint `commit` strings reach git as options (`--output=` truncates or writes any file), a session `id` with `../` saves outside the workspace —, 2 correctness — `a` at a risky-command prompt records "always", untrusted workspace config loosens `verify_gate`/`stale_results_stop` and raises effort —, 4 minor)
- [x] Fix review-cli 1, 2, 7 (session/checkpoint inputs; 655–657)
- [x] Fix review-cli 3, 4, 5, 6, 8 (660–664)
- [x] CI: planted-session e2e failed on Linux: a skipped file's coarse mtime fell before the valid session's `updated`, so `last` resumed it; skipped files within the 2 s slack now count as newer (665)
- [x] Review of context strategies (report review-context: 4 correctness — `trace_compaction` duplicates a large task so compaction grows the history and the run fails; an overflow from the newest tool results can't be recovered; Ctrl-C during overflow compaction ends Failed; `/compact` in chat restates the first run's task —, 4 minor)
- [x] Fix review-context findings (670–677)
- [x] Review of sandbox, network controls and web tools (report review-sandbox: 3 serious — bwrap as root keeps all capabilities (remount `/` rw, write anywhere), no `--new-session` (TIOCSTI types into the user's terminal), `core.hooksPath` dirs and nested `.git/config` writable —, 2 correctness — `web_fetch` follows cross-host redirects unapproved, workspace = `$HOME` leaves `~/.ssh` writable —, 2 minor; macOS Seatbelt Mach services unconfirmed)
- [x] Fix review-sandbox 1, 2, 3, 5, 6 (sandbox; 680–686)
- [x] Regression review of 615–691 (report review-regress3: 1 high — `--cap-drop ALL` stops root writing a checkout it doesn't own (docker `-v $PWD`) —, 2 medium — nested-repo walk refuses big workspaces (gitignored node_modules, >64 repos); nested-repo protection bypassable by rename —, 1 low-medium — hooksPath lookup inherits `GIT_DIR` —, low items; providers, checkpoints, tools, sessions, compaction, web_fetch sound)
- [x] Fix review-regress3 findings (692–699)
- [x] (710–711) Sandbox gap (confirmed by the 692–699 agent): a workspace repo config `[include] path = ../shared.gitconfig` lets a sandboxed command set `core.fsmonitor`, which the user's next `git status` runs unconfined; keep config files included from inside the workspace read-only (and `includeIf` targets)
- [x] Independent regression review of 700–711 (hook pinning, writer hooks, internal-tool guard, config-include lookup): report review-regress4: 2 serious (hook-script pin misses `$OXGRAFT_WORKSPACE`, `sh -e`, `timeout` and other forms; check-then-exec race), 3 correctness (non-UTF-8 include paths, `..` over a missing component, `diff.context=0` breaks worktree patches), 5 minor
- [x] (726–731) Fix review-regress4 hook/worktree/memory findings (1, 2, 5, 6, 9, 10)
- [x] (734–738) Fix review-regress4 sandbox config-include findings (3, 4, 7, 8), after 720–725 lands (same file)
- [x] Independent regression review of 714–738 (report review-regress5: 3 serious — hook script behind a workspace symlink never pinned, compact/commented `tools:` lists give an agent every tool, Seatbelt `.env` readable after `mv`/`ln` (unconfirmed); 2 correctness fail-opens in hook_scan; 6 minor)
- [x] (742–745) Fix review-regress5 hook/agent/approval findings (1, 2, 3, 4, 9, 11-pins)
- [x] (750–757) Fix review-regress5 sandbox/hidden-char/bash/overflow findings (5, 6, 7, 8, 10, 11-sandbox)
- [x] (758) MCP `path_outside` (crates/oxgraft-tools/src/mcp.rs) still uses the canonical-only rule, so a symlinked workspace `PATH` entry stays on an MCP server's `PATH`; share the 742 rule (path as written, resolved, or a link inside a root)
- [x] Independent regression review of 740–757 (report review-regress6: 4 serious hook_scan bypasses — unsplit unquoted variables, substitutions inside `${…}`/`$((…))`/here-doc bodies, `${x:=…}` assignments, aliases; 4 correctness; 6 minor)
- [x] (760–763) hook_scan strict mode as an allowlist: anything not fully modelled is unreadable (review-regress6 1–7, 11, 13)
- [x] (768–772) review-regress6 sandbox and agents findings (8, 9, 10, 12)
- [x] (774) Strict mode: refuse hooks when the hook shell isn't sh (PowerShell on Windows without Git Bash), since hook_scan models only sh (fail open today)
- [x] (775) Flaky `sandbox::tests::config_files_whose_names_are_not_utf8_are_read_exactly`: "Text file busy" (ETXTBSY) when a fake `git` script is written then run while another test forks
- [x] Triage upstream releases: opencode v2.5.1, claude-code v2.1.341, pi v1.9.0, qwen-code v0.29.8 (watcher --git 2026-12-09 23:24)
- [x] Independent regression review of 758–772 (allowlist scanner, Seatbelt temp-dir pins, store coverage, agent `tools:` parsing): report review-regress7: 8 serious, 5 correctness, 3 minor
  - [x] (790–794) scanner readings: `${x:-'}` in double quotes, `$'…'`/`$"…"` under dash, here-doc `\`-newline delimiter, shell-set variables (`OLDPWD`, `_`, `LINENO`, `BASH_REMATCH`, …), `{fd}<` redirections, `jobs -x`, empty script word, nesting depth cap, `complete`/quoted builtins
  - [x] (803) Flaky `git::tests::submodule_config_runs_nothing` again under parallel `-p oxgraft-core` (despite the size-change fix)
- [x] Discovery: triage esengine/DeepSeek-Reasonix, mistralai/mistral-vibe, superagent-ai/grok-cli, jackwener/OpenCLI, github/copilot-cli, iOfficeAI/AionUi (gh search 2026-12-10 00:25; watcher `--discover` got HTTP 401)
- [x] (804–806) Implement GRAFT-0215 (git history and hook-skipping rails: force-push, remote deletes, `--no-verify`) as a trial approval strategy (iterations 804+)
- [x] Independent regression review of 774–802: report review-regress8: 6 serious, 7 correctness, 4 minor
  - [x] (810–814) git: `xargs git` input as options, abbreviated long options and short clusters (`--upload=`, `--templ=`, `-qnu./p`), `git config K V --get`, PATH programs git runs (gpg, ssh via `remote`, editors, credential helpers), false refusals (`git config user.email`, `fetch -u`, harmless `-c` keys), AC155 wording on hooksPath/filters
  - [x] (815–821) scanner: branch-local assignments and PATH (`if`/`&&`/`case`/pipelines/`&`), hook-set `HOME`/`XDG_*`, collector exception for runner options (`npx -p`, `uv run --directory`), panics (`mytool -é`, `xargs -I`), `.`/`..`/`X/...` as directories, "not a file" pins vs hook outputs, monorepo selector false refusals, quadratic `{`/`cd ||` blowups
  - [x] (822–824) OpenAI refusal with `length`/tool_calls, MCP watcher signals after reaping, front matter false refusals on unindented description lines
- [x] Independent regression review of 803–824: report review-regress9: 2 serious (PRE), 7 correctness, several minor
  - [x] (830–837) scanner: `time` as a keyword (assignments after it), PATH unknown after `.`/`source`, `coproc` as a subshell, `PYTHONUSERBASE` and load vars with `.`, hook-made outputs adopted only when unchanged during the run, O(n²) dedupe and join cost, `./...` Go package patterns for golangci-lint/staticcheck/govulncheck, `git merge --strat=` abbreviation, `safe.directory=*`
  - [x] (838–841) git_history_rails: push config via `-c`/`git config` (`remote.*.push`, `remote.*.mirror`, `push.default`, receivepack), `remote add --mirror`, saved/user aliases with force flags, alias depth cap fails open, `send-pack`, `am --no-v`
  - [x] (842–844) OpenAI streamed refusal order matches history; front matter alias names ending at `:`, prose lines mentioning "tool" false refusals
- [x] Independent regression review of 830–844: report review-regress10: 5 serious (2 NEW), 4 correctness, 2 minor
  - [x] (850–855) scanner: `time()`/`coproc()` function definitions under dash, state changes after `time` (dash/posix run a program), what a sourced file or `BASH_ENV`/`ENV` changes (cwd, functions, traps, load vars), bash-only builtins looked up on PATH under dash, declared outputs keyed per program (`-O` only for known programs), missing reason at the variable cap
  - [x] (856–859) git rails: `--prune`/`--all` on unknown aliases, `clone --mirror`, xargs-fed `git config`, quadratic alias saving, `-c` scoped to another command, `GIT_CONFIG_KEY_00`
  - [x] (860) git rails: `push --receive-pack=<prog>`/`--exec=<prog>` (and `-c remote.X.receivepack`) run a program for local remotes; not covered (found in 856–859)
- [x] Independent regression review of 850–859: report review-regress11: 5 serious (2 NEW), 3 correctness, 1 minor
  - [x] (861–865) scanner: `time !` before a state builtin, `BASH_ENV`/`ENV` values that bash expands (`$(…)`, backticks), `select` missing from the bash-only list, `ENV`/`BASH_ENV` false positives (only `-i` shells read `ENV`, only bash reads `BASH_ENV`), globs that match a declared output
  - [x] (866–869) git rails: program-valued config keys (`core.editor`, `core.pager`, `sequence.editor`, `diff.external`, `core.fsmonitor`, `grep -O`) carry `-c` into a nested `git push`, clone templates (`--template`, `init.templateDir`, `GIT_TEMPLATE_DIR`), `--no-verify` read from xargs input
  - [x] (873) git rails: `-c include.path=FILE` / `includeIf` can pull in push configuration (found in 866–869)
- [x] Independent regression review of 860–873: report review-regress12: 2 serious (PRE), 1 correctness (NEW), 3 minor; strict hooks held
  - [x] (874–876) git rails: commands git runs from the line (`rebase -x`, `bisect run`, `submodule foreach`) judged as command lines; `HOME`/`XDG_CONFIG_HOME` on a git line like `GIT_CONFIG_GLOBAL`; far-side programs via `ext::` URLs, `protocol.ext.allow`, `GIT_ALLOW_PROTOCOL`, `GIT_SSH`, `GIT_PROXY_COMMAND`, `core.gitProxy`, `core.sshCommand`
  - [x] (877–879) headers helper: accept complete output when stdout ends though a background child lives; own process group, killed whole on timeout; mask fetched values in provider error bodies
- [x] Independent regression review of 874–879: report review-regress13: 4 serious (NEW), 3 correctness, 2 minor
  - [x] (885–889) git rails: newline/`#` inside an everyday-ssh value, exec values and refspecs known only at runtime (`$(…)`, backticks), exec lines a line-given sequence editor writes into `rebase -i`, `HOME` set by `for`/`read`/`printf -v`/`+=`/`declare -n`, `HOME=` prefix on a non-git command wrongly sticky
  - [x] (890–891) headers helper: mask JSON-/URL-escaped, case-changed and partial echoes of fetched values; reader thread and leftovers after a non-zero exit
- [x] (880–884) Upstream watch round: codex/gemini-cli pre-releases, warp, roo-code first review, continue; GRAFT-0216–0218 proposed
  - [x] (892–893) GRAFT-0216: headless `--json` output survives a nonblocking or closed stdout (verified panic, exit 101, session loses the answer)
  - [x] (894–895) GRAFT-0217: Oxgraft's own git commands ignore `refs/replace/` (`GIT_NO_REPLACE_OBJECTS=1`)
  - [x] (896–897) GRAFT-0218: stdio MCP servers stopped in steps (close stdin, SIGTERM group, SIGKILL)
- [x] Independent regression review of 885–897: report review-regress14: 1 serious (PRE), 2 correctness, 5 minor
  - [x] (898–900) git rails: second repository's config (`--git-dir`, `GIT_DIR`, `-C`, `cd` plus writes to `<dir>/config`), `wait -p HOME`, prefixed runtime refspecs (`"feature/$NAME"`) not asked, a reason that says the value is unknown
  - [x] (901–902) headers helper: mask only credential-like headers (not `X-Org`, versions), linear masking
  - [x] (903–905) MCP stop and stdout: Windows tree kill after EOF, stop never blocks on a stuck stdin write, late Drop joined; `chat` reports a stdout failure, `run` error path prints the note
- [x] (906) Flaky `sandboxed_curl_reaches_only_listed_hosts` (sandbox_network.rs:124, socket-dir leftover check fails under parallel load)
- [x] (907–911) Second upstream watch round: opencode, crush, pi, qwen-code, aider (main branches); GRAFT-0219 (bound failed tool output), GRAFT-0220 (session-affinity header) proposed
  - [x] (912–913) Verified bug: an MCP server's JSON-RPC `error.message` reaches the model unbounded and unfenced (200 000 chars passed through); fence and bound it like an `isError` result
- [x] Independent regression review of 898–913: report review-regress15: 1 serious (NEW), 3 correctness (NEW), 1 minor
  - [x] (914–915) git rails: quoted `"$@"`, `"${A[@]}"`, `"${!A}"` split into several refspecs (AC431 premise false; force push confirmed); `protected_push` ignores unknown targets
  - [x] (916) MCP: server text from a failed re-`initialize` after session expiry leaks unfenced
  - [x] (917) headers helper: fail closed: mask every value of 8+ chars except an allowlist of known non-secret headers
  - [x] (795–799) programs: `xargs -I` replace-strings, git options/env that run programs (`grep -O`, `--upload-pack`, `--exec`, `GIT_DIR`, `GIT_EXEC_PATH`, `-C`), directories given to unknown runners, glued short options / `@file` / bare words created later, `unset PATH`
  - [x] (800–802) agent front matter with a UTF-8 BOM or unreadable after `---` fails closed; relative `XDG_CONFIG_HOME` resolved per command, not ignored
- [x] (740–741) Windows hook pins: map Git Bash paths (`/c/x` → `C:\x`; other driveless roots through `cygpath -w` or reported unreadable) so a hook path like `sh /c/ws/hook.sh` is pinned as the real file (SPEC-0005 AC120)
- [x] (712–713) Triage upstream releases: oh-my-pi v19.4.10, codewhale v0.10.5 (watcher --git 2026-12-09 20:20)
- [x] (714–716) Small fixes and GRAFT-0213 from that triage: `bash_output` splits a multibyte character between polls; gateway `400 … read body failed` not seen as a context overflow (GRAFT-0131); type-ahead text answers an approval prompt (GRAFT-0213, trial)
- [x] (720–721) GRAFT-0212 (trial): sandbox denies reads of credential stores (`~/.ssh`, `~/.aws`, `~/.gnupg`, workspace `.env*`); GRAFT-0211 (trial): stop processes the agent's commands left running when an interactive session ends
- [x] Review of extension points (report review-extensions: 2 serious — a writing subagent's `verify_command` runs unsandboxed; hooks run workspace scripts the sandboxed model can rewrite, unconfined with every secret —, 3 correctness — `task` skips pre-call checks (`--deny-tool task` not enforced), `worktree apply` follows `diff.noprefix`/`diff.relative` into the wrong file, `session_end` fires per subagent —, 3 minor)
- [x] Fix review-extensions findings (700–707)
- [x] Fix review-sandbox 4, 7 (web_fetch; 690–691)
- [x] Flaky once under load: `sandbox_expansion::unsafe_expansions_are_refused_without_asking` (the `touch /etc/x` case, line 364) failed in one full run while a sandbox reviewer ran bwrap experiments; passed 4 runs after. Reproduce under load and find the cause — cause: the sandbox reviewer's root-escape probe wrote `/etc/x` on the host during that run (review-sandbox 1); not a test bug
- [x] Fix review-tools 2, 3, 4, 6, 7 (645–649)
- [x] Correctness review of oxgraft-providers and oxgraft-protocol (report review-providers: 3 correctness — Anthropic `model_context_window_exceeded` and OpenAI `length`/`content_filter` with tool calls lose the cut-off stop reason (cut-off calls execute), Anthropic in-stream `timeout_error`/`billing_error` not retried or classified —, 6 minor)
- [x] Fix review-providers findings (615–623; finding 6 is proposed ADR 0022)
- [x] Adversarial review of the GRAFT-0206–0209 trials (report review-grafts206: 1 high — `restore --only-agent` loses a renamed file —, 4 medium — rename conflicts missed, whitespace-ambiguous edit falls through to the typographic tier, user edits during a turn attributed to the agent, apply_patch rewrites context lines —, 5 low)
- [x] Fix review-grafts206 findings (599–606)
- [x] Capability-gap research: proposed GRAFT-0206 (edit already-applied hint, opencode), 0207 (typographic punctuation edit match, codex), 0208 (restore only agent-changed paths, opencode), 0209 (compaction file lists, pi)
- [x] Implement GRAFT-0206, 0207, 0209 as trial strategies; 0208 behind an opt-in flag (595–598)
- [x] Docs accuracy pass: docs/ and README claims checked against current behaviour after iterations 535–587; fix the docs
- [x] Triage upstream releases: opencode v2.5.0, deepagents-code 0.2.19; grafts started:
  - [x] (490) GRAFT-0202 forks keep the pinned prompt and instruction snapshot (confirmed cache miss in `Session::fork`)
  - [x] (491) GRAFT-0203 bind small MCP catalogs eagerly when schemas are deferred
- [x] ADR 0019 (proposed): reasoning-token count on the thinking line (STATUS Next up 4); GRAFT-0201 proposed
- [x] Discovery: first reviews of freehand (microsoft/FreeHand) and janus; 13 non-harnesses ignored; grafts started:
  - [x] (414) GRAFT-0197 opt-in one-line turn meter shown to the model
  - [x] (415) GRAFT-0199 minimal-scaffolding eval profile (tool allowlist + system-prompt override)
  - [x] (416) GRAFT-0200 opt-in model fallback chain with rests
  - [x] GRAFT-0198 ADR 0017 (proposed): request-view stubs via a `prune_context` tool, stored history untouched
  - [ ] GRAFT-0198 implementation: blocked on GRAFT-0199 eval results and maintainer acceptance of ADR 0017
- [x] (381) GRAFT-0192 stop when tool results keep bringing nothing new (deepcode)
- [x] Triage upstream releases: qwen-code v0.29.7, openhands v1.51.0, vtcode 0.189.0, letta-code v0.34.98 (all reviewed); grafts started:
  - [x] (340) mask overlapping secrets in full (update GRAFT-0145; after OpenHands): `aaaaXXXXbbbb` + `bbbbYYYYcccc` leaves `YYYYcccc` in cleartext
  - [x] (341) a pre_tool hook can ask for approval (GRAFT-0184; after qwen-code)
  - [x] (342) drop null for optional tool arguments, treat a required null as missing (update GRAFT-0044; after vtcode)
  - [x] (343) tell the model which read files a command or post_tool hook changed (GRAFT-0185; after vtcode)
- [x] Independent review of iterations 312–321: 1 serious, 5 correctness, 4 minor findings (all fixed: 325–334):
  - [x] (325) sandbox expansion: bare repositories (`proj.git`) aren't spotted by the protected-name walk
  - [x] (326) sandbox expansion: an "always" grant is kept when the re-run's sandbox can't be set up, breaking every later bash call
  - [x] (327) sandbox expansion: editing the command at the re-run prompt can open a second expansion and keep a grant while saying nothing was kept
  - [x] (328) sandbox expansion: persistence locations outside $HOME (WSL Windows profile and Startup, /run/user/<uid>/systemd, /var/home homes)
  - [x] (329) sandbox expansion: a checklist file outside the config directory isn't protected
  - [x] (330) sandbox expansion: a session-granted directory isn't re-checked when a repository appears in it later
  - [x] (331) finish checklist sent with one turn left turns a successful run into "reached max turns"
  - [x] (332) finish checklist: an exhausted budget or Ctrl-C after it turns Done into Stopped and leaves a dangling message
  - [x] (333) thinking line erased for the whole request by the "elided older tool outputs" warning
  - [x] (334) untested ACs: checklist never sent to subagents (SPEC-0003 AC83); approval prompts hide the thinking line (SPEC-0004 AC43)
- [x] Independent review of GRAFT-0178 (iteration 311): 2 serious, 3 correctness, 3 minor findings (all fixed: 313–320):
  - [x] (313) a granted directory can hold protected names further down (`~/code/other/.git/hooks`, `<repo>/.github/workflows`)
  - [x] (314) Oxgraft's data directory (memory notes, checkpoints) can be offered
  - [x] (315) persistence and code-run locations offered (`~/.config/systemd/user`, `~/.config/autostart`, `~/Library/LaunchAgents`, `~/.zlogin`, `~/.npmrc`, PATH dirs, other users' homes as root)
  - [x] (316) macOS `/System/Volumes/Data` prefix not normalised for the home, workspace and protected-path checks
  - [x] (317) the re-run is blocked by the loop guard after no, no, yes, yet reported as allowed
  - [x] (318) "always for this session" kept when the re-run is declined or blocked
  - [x] (319) policy refusals put a bare path in `expansion`; one id gets both allow and deny events
  - [x] (320) missing tests: four-entry cap, subagents never offered, host grant reaching the proxy
- [x] Independent review of iterations 282–296: 3 serious, 6 correctness, 5 minor findings (all fixed: 297–310):
  - [x] (297) deny rules: a redirection attached to the command word (`git>out push`, `git<<<x push`) or `>|`
  - [x] (298) deny rules: `parallel` `{1}`/`{.}` replacement strings; `find push -exec git {} \;` puts the start path in `{}`
  - [x] (299) deny rules: git variables set by `printf -v`, `read` or `declare -n` and exported bare
  - [x] (300) `.env` paths hidden behind global free-text options (`dotenv -e .env.local`, `curl -F f=@.env`, `curl -d@.env`)
  - [x] (301) false denials: `jq '.env' config.json`, `yq .env`, `git-push-helper status`
  - [x] (302) proxy: bare-LF header injection and pipelined requests through `CONNECT host:80` beat AC101
  - [x] (303) seccomp blocks every AF_UNIX socket, including the sandbox's own (Python forkserver, sockets in private /tmp); docs say host only
  - [x] (304) forwarder copy needs bubblewrap ≥ 0.5 (`--perms`)
  - [x] (305) unsandboxed spawns on other threads can inherit the seccomp memfd or forwarder fd
  - [x] (306) a writing subagent's foreground command can move to the background at its timeout and outlive it
  - [x] (307) with `sandbox = "none"` a writing subagent's bash can reach the parent checkout; docs and AC62 overclaim
  - [x] (308) language servers keyed by index only: a writer's worktree can root the shared server
  - [x] (309) no total size cap on images in a request (20 × 5 MiB)
  - [x] (310) `@` mentions and `--image` capped separately: 20 + 20 fails the run instead of warning
- [x] Independent review of iterations 265–281: 2 serious, 7 correctness, 8 minor findings (all fixed: 283–295):
  - [x] (283) deny-rule bypasses: redirection before the subcommand (`git 2>&1 push`), `/usr/lib/git-core/git-push`, `find -exec`, exported git config earlier on the line, `unshare -r`, `parallel`
  - [x] (284) regression from 268: `cat '.env'`, `cat .e''nv` beat the default `*.env` deny
  - [x] (285) verify gate: `test -d sub && exit 0; cargo test` counts as verification
  - [x] (294) diagnostics after edits ignores `ask` rules and `/mode` switches
  - [x] (295) language servers survive a second Ctrl-C or SIGTERM; a server that never initializes is respawned on every edit
  - [x] (286) the Linux sandbox can connect to host unix sockets (D-Bus, docker.sock, agents); macOS `(local unix)`
  - [x] (287) proxy: only the first plain-HTTP request on a connection is checked
  - [x] (288) host proxy settings (`npm_config_https_proxy`, `JAVA_TOOL_OPTIONS` …) leak into the sandbox and override Oxgraft's
  - [x] (289) proxy: unbounded threads, slowloris, a failed spawn kills the proxy
  - [x] (290) proxy refusal notes land on the wrong (next foreground) command
  - [x] (291) proxy socket directories are never removed
  - [x] (292) proxied commands fail after the binary is upgraded mid-session
  - [x] (293) NAT64 forms of metadata addresses; unclear error for non-ASCII host entries; path normalized and URL credentials dropped
- [x] Independent review of iterations 246–263: 3 serious, 6 correctness, 6 minor findings (all fixed, iterations 265–279):
  - [x] (265) unmodelled shell forms beat deny rules: `$'…'`, `$"…"`, `${X}`, `${IFS}`, brace lists, globs in the command word
  - [x] (266) a path-qualified command word (`/usr/bin/git push`) skips deny rules
  - [x] (267) a git alias whose value starts with global options escapes AC53; env-var git config (`GIT_CONFIG_*`)
  - [x] (268) regression from 251: the dequoted view feeds the `*.env` deny, so `git commit -m "… .env"` is denied
  - [x] (269) regression from 251: a leading quoted assignment (`RUSTFLAGS="-D warnings" cargo build`) asks
  - [x] (270) git `-c` key list misses `init.templateDir` and over-matches harmless keys (`core.quotepath`, `diff.renames` …)
  - [x] (271) "always" on `/usr/bin/git status` stores `bash:/usr/bin/git`, covering push
  - [x] (272) parallel reads record the mtime after the batch, so a file rewritten meanwhile counts as read
  - [x] (273) fix 262 misses commands moved to the background at their timeout
  - [x] (274) verify gate: `cd sub || exit 1; cargo test` counts as a change
  - [x] (275) a refused hashline edit can show ~400 KB, ignoring `max_output_chars`
  - [x] (276) with a gate limit, read-only MCP calls are refused with a misleading "file changes" message
  - [x] (277) a tampered `.oxgraft/placeholders` can delete a user's own empty protected-name file
  - [x] (278) the `compact_at` floor is computed once per run (tools added mid-run not counted)
  - [x] (279) calls interrupted before they start in a batch still push loop-guard keys
- [x] Independent review of iterations 222–245: 2 serious, 6 correctness, 6 minor findings (all fixed, iterations 248–261):
  - [x] (248) symlinked protected names (`CLAUDE.md -> AGENTS.md`) can be replaced from inside the sandbox
  - [x] (249) placeholders leak when two Oxgraft processes overlap
  - [x] (250) a root-run sandboxed command can flock `placeholders.lock`
  - [x] (251) deny rules beaten by shell quoting (`"git" push`, `gi't' push`, `\git push`, `trap '…' EXIT`)
  - [x] (252) custom-tool templates: PowerShell expandable strings, unquoted heredoc placeholders
  - [x] (253) verify gate's read-only list misses `env rm`, `$(rm …)`; `false && cargo test` counts as verified
  - [x] (254) manual `/compact` duplicates `<user_notes>`; notes saved mid-session leak into the same session
  - [x] (255) verify gate classifies by tool name (custom and MCP tools never count)
  - [x] (256) `reserved_names` misses `recall`, `remember`, `diagnostics`
  - [x] (257) "always" on a custom tool keyed on the name, not the expanded command
  - [x] (258) `approvals suggest` counts unasked runs as "approved by hand" and reads untrusted session files
  - [x] (259) MCP error results are not fenced as untrusted
  - [x] (260) any retry hint disables billing detection for every provider
  - [x] (261) `compact_at` below the prompt size stops the run via the thrash breaker

### Evidence (M4)
- [x] Offline evaluation runner: task suite + `oxgraft run --json` driver that
      records pass/fail, turns, tokens per profile; runs with any provider,
      smoke-tested with `mock:`
- [x] Results page on the docs site generated from graft records (iteration 219; `/learning/results/`, built from the records at site build)

### Proposed, not started (from the 2026-12-08 reviews; details in the harness profiles)
- [x] (GRAFT-0139) Resumed sessions keep their restrictions (`--mode`, `--deny-tool`, `--plan`) (pi P3) — security
- [x] (GRAFT-0143) Windows Git Bash: pass long commands via an env var (pi P2)
- [x] (GRAFT-0141) Shell timeout moves the command to the background instead of killing it (opencode; update GRAFT-0104)
- [x] (GRAFT-0142) Tell the agent when a background command finishes (crush; update GRAFT-0104)
- [x] (GRAFT-0148) Bind write approvals to the file identity seen at approval time (kilocode)
- [x] (GRAFT-0147) Tell the model what the sandbox allows (codex C5)
- [x] (GRAFT-0140) Tell the model when the approval mode changes (qwen-code; update GRAFT-0077)
- [x] (GRAFT-0160) Live AGENTS.md changes appended as instruction updates (opencode; GRAFT-0037 updated)
- [x] (GRAFT-0145) Mask known secret values in tool output, streaming-safe (openhands)
- [x] (GRAFT-0146) Prompt-cache key for OpenAI/OpenRouter and cached-token accounting (openhands)
- [x] (GRAFT-0137) Stalled stream inside tool arguments retried only once, plus a lifetime cap (qwen-code)
- [x] (GRAFT-0138) Reasoning used the whole output budget: warn and retry with more (goose; update GRAFT-0090)
- [x] (GRAFT-0144, SPEC-0003 AC20) Subagents fail closed without an approver: spec + test before writing subagents (openhands)
- [x] (GRAFT-0167) Deferred tool schemas behind `tool_search` (qwen-code, vtcode, hermes; MCP only, opt-in `defer_mcp_tools`)
- [x] (GRAFT-0166) Declarative shell-backed custom tools, trust-gated (crush)
- [x] (GRAFT-0168) Compaction threshold cap on 1M-token windows (claude-code; opt-in `compact_at`, needs evaluation)
- [x] (GRAFT-0149) `--yes` must not auto-approve risk-rail commands; `--yes-risky` opt-out (kimi-code P5, warp) — security
- [x] (GRAFT-0150) curl/wget/nc always ask, never covered by "always"; hint web_fetch (vtcode A) — security
- [x] (GRAFT-0151) Loop guard catches repeating cycles of length 2–4 (forgecode P2)
- [x] (GRAFT-0152) Offload any oversized tool result to `.oxgraft/outputs/` with paging hint (deepagents C; extends GRAFT-0060)
- [x] (GRAFT-0153) `error_kind` on tool_result events, counted in `stats` (oh-my-pi D) — helps M4
- [x] (GRAFT-0154) `context_compacted` protocol event instead of matching warning text (eval runner finding)
- [x] (GRAFT-0155) lean-context refinement: protect the last 2 whole tool batches, keep inputs ≤1 KiB (vtcode B; GRAFT-0111)
- [x] `recall` tool over pre-compaction history + anchor index in summaries (hermes A; done as opt-in trial, GRAFT-0169, iteration 243; needs evaluation)
- [x] (GRAFT-0159) Deterministic trace compaction as a profile and as fallback when the summary fails (forgecode P1; ADR 0012; needs long real-model evals)
- [x] (GRAFT-0163) `run --rubric FILE` finish-time grader (deepagents A; the open "model-based verifier")
- [x] (GRAFT-0164) `oxgraft approvals suggest` from approval history, rails excluded (hermes C)
- [x] (GRAFT-0171) Verify-from-clean-state prompt block when no verify_command (deepagents B; opt-in `verify_prompt`, A/B still needed)
- [x] (GRAFT-0162) verify_gate after K unverified mutations (vtcode C; opt-in `verify_gate = K`)
- [x] (GRAFT-0161) Edit a shell command at the approval prompt, re-checked by the full chain (warp P6; core Answer variant)
- [x] Line-anchored (hashline) edit strategy + seen-line guard (oh-my-pi; done as trial profile `hashline`, GRAFT-0172, iteration 246; real-model A/B still needed, command in the graft record)
- [x] (GRAFT-0176, iteration 282) Worktree-isolated writing subagents, opt-in `writing_subagents` (ROADMAP 12)
- [x] (GRAFT-0174, iteration 280) Sandbox network egress via a host proxy with an allowlist, empty by default (ROADMAP 2; ADR 0013; macOS path untested)
- [x] (GRAFT-0175, iteration 281) LSP diagnostics appended after edits, opt-in `diagnostics_after_edit` (ROADMAP 11; reports all errors in the file, not only new ones)
- [x] Parallel read-only tool calls within a turn (ROADMAP backlog; done as opt-in trial `parallel_reads`, GRAFT-0173, iteration 247)
- [x] Bounded memory applied next session, user data dir only (hermes D, letta P4; done as opt-in trial, GRAFT-0170, iteration 244)
- [x] (GRAFT-0165) LSP diagnostics tool, user-config servers only (oh-my-pi C)
- [x] (GRAFT-0156) Quota/billing errors fail fast; HTTP-date Retry-After; a server wait longer than max_wait is reported, not retried early (codewhale 1)
- [x] (GRAFT-0157) Hidden Unicode in a shell command is a risk rail (codewhale 3; extends GRAFT-0130)
- [x] (GRAFT-0158) `decided_by` on approval_resolved, emitted for allows too (codewhale 4; `stats` cannot show it yet: sessions store messages, not events)
- [x] (GRAFT-0160) Fixed system prompt in chat; AGENTS.md changes appended as a diff message (codewhale 2; opt-in `pin_system_prompt`, needs a cache-hit evaluation)

## Needs a maintainer

- Real-model smoke tests (needs API keys).
- Promoting any graft to `adopted` / changing `profiles/default.toml`.
- Sandbox (GRAFT-0133): `git commit` from sandboxed bash is now refused (`.git`
  read-only). An opt-out needs a writable-paths setting plumbed into the
  sandbox seam (`Confinement::Restricted { writable }` is always empty today).
- Sandbox (GRAFT-0133): on Linux, missing protected paths (e.g. `.claude/`)
  are covered by empty read-only placeholders while a sandboxed command runs
  (iterations 210, 229); with overlapping sessions an empty placeholder can
  stay behind. On macOS a sandboxed command can't create a missing `.github`.
- Sandbox (GRAFT-0134): bwrap must be root-owned; a user-installed bwrap
  (`~/.local/bin`, Linuxbrew) is refused. Confirm this is acceptable.

## Log

Times are UTC. Entries from 2026-12-09 onwards were re-dated from the git
commit time of the line on 2026-12-09 19:50 UTC (earlier entries carried
estimated times that ran ahead of the clock); a line edited later shows its
last commit time, so neighbours can be a few minutes out of order.

- 2026-12-08: watcher fixed (qwen-code matched an SDK tag; archived harnesses
  counted as stale; no way to run without the GitHub API).
- 2026-12-08: reviewed 13 harnesses (0 behind); discovery triaged; implemented
  GRAFT-0111 (context seam prunes old tool output, ADR 0008), 0119 (reliable
  compaction), 0131 (overflow → compact and retry), 0132 (OpenAI usage/error);
  worktree agents implementing review fixes and GRAFT-0112..0136; eval runner in flight.
- 2026-12-08 (afternoon, UTC): merged GRAFT-0112..0149 (iterations 162–199), the eval
  runner (185) and first reviews of 8 discovered harnesses (25 watched). An
  independent review of 157–199 found 9 problems (4 serious); fixes in flight
  as 206–214. In flight: GRAFT-0150..0155, first review of Codewhale. CI on
  Windows: fixed an unused import and a path-quoting test. Next: merge fixes,
  then an independent review of 200+.
- 2026-12-08 13:00 tick: Windows CI fixed (unix-only test helper); Windows
  clippy now runs locally (`cargo clippy --target x86_64-pc-windows-gnu`,
  MinGW). Landed GRAFT-0156 (quota fail-fast), 0158 (`decided_by`), 0161
  (edit a command at the prompt), the graft results page (219) and review
  fixes 208–211: all nine findings of the 157–199 review are fixed. In flight:
  trace compaction (0159), pinned prompt + AGENTS.md diff (0160), verify_gate
  (0162), `run --rubric` (0163), and an independent review of 200–221.
- 2026-12-08: review fixes 228, 231–241 logged (sandbox ancestors, git
  signing includes, Gemini quota 429s, trust-store lock takeover, fenced saved
  output, frontmatter `#`); opt-in `recall` over compacted history (0169,
  iteration 243). Then review fixes 229 (cross-process placeholder lock) and
  230 (saved-output byte cap) and opt-in bounded memory (0170, iteration 244):
  every finding of the 200–221 review is fixed.
- 2026-12-08: hashline trial profile (0172, 246) and opt-in parallel reads
  (0173, 247); review fixes 248–250 (symlinked protected names, overlapping
  placeholders, lock hidden from the sandbox); CI flake fixed (262: exits wait
  for output to drain). CI now uses Rust 1.100 (deprecated `fetch_update`).
- 2026-12-08: review fixes 251–261 merged; every finding of the 222–245
  review is fixed. Open: 263 (git global options vs deny rules), 264.
- 2026-12-08: review fixes 272–279 merged (parallel-read mtime, moved
  commands drain, verify-gate conditional exit and MCP wording, hashline
  reveal cap, placeholder dev/inode record, compact_at floor per turn).
  In flight: shell-rule fixes 265–271, egress proxy (0174), diagnostics
  after edits (0175).
- 2026-12-08: shell-rule fixes 265–271 merged; every finding of the 246–263
  review is fixed. The review probes are kept as
  `crates/oxgraft-strategies/tests/deny_rule_bypasses.rs`.
- 2026-12-08: diagnostics after edits (0175, 281) and the sandbox network
  allowlist (0174, 280, ADR 0013) merged. In flight: writing subagents (0176).
- 2026-12-08: writing subagents in worktrees (0176, 282) merged. In flight:
  fixes 283–295 for the 265–281 review (R13 shell rules, R14 sandbox/proxy,
  R15 diagnostics).
- 2026-12-08: review fixes 283–285 merged (shell deny rules see past mid-command redirections, git-core programs, more launchers and exported GIT_* variables; `cat '.env'` denied again; verify gate ignores only `||`-guarded exits). In flight: R14 sandbox/proxy (286–293).
- 2026-12-08: started image input (GRAFT-0177, iteration 296, ADR 0014 if a seam change is needed). PR #4 body updated through 295.
- 2026-12-08: image input (GRAFT-0177, iteration 296, ADR 0014) and sandbox/proxy review fixes 286–293 merged; all 17 findings of the 265–281 review are fixed.
- 2026-12-08: started an independent review of iterations 282–296 (writing subagents, diagnostics fixes, shell-rule fixes, image input, sandbox/proxy fixes).
- 2026-12-08: review of 282–296 done (3 serious, 6 correctness, 5 minor); fixes 297–310 started in three batches (R16 shell rules, R17 sandbox/proxy, R18 subagents/LSP/images). CI green on 76dabb3 after fixing absolute image paths on macOS and Windows.
- 2026-12-08: review fixes 306–310 merged (writing subagents need an OS sandbox and stay in the foreground; language servers stay in their workspace; a 20 MiB image cap per request shared with @ mentions).
- 2026-12-08: review fixes 297–305 merged (shell deny rules: attached redirections, parallel/find/xargs replacement, git variables set without assignment, per-program free-text options, jq/yq filters; proxy refuses ambiguous heads and CONNECT to unlisted ports; unix-socket refusal explained; bwrap version check; sandbox descriptors never inheritable). All 14 findings of the 282–296 review are fixed.
- 2026-12-08: started sandbox expansion on denial (GRAFT-0178, iteration 311; opt-in trial, interactive yes only). PR #4 body updated through 310.
- 2026-12-08: sandbox expansion on denial merged (GRAFT-0178, iteration 311, ADR 0015, trial `sandbox_expansion`). ROADMAP backlog item 12 done as a trial.
- 2026-12-08: started an independent review of GRAFT-0178 (sandbox expansion, safety-sensitive) and the pre-finish checklist (GRAFT-0179, iteration 312, ROADMAP item 7).
- 2026-12-08: review of GRAFT-0178 done (2 serious, 3 correctness, 3 minor; none lets --yes or headless approve); fixes 313–320 started (R19). CI fixes for the feature on macOS (/private/etc) and Windows (unix-path test).
- 2026-12-08: pre-finish checklist merged (GRAFT-0179, iteration 312, trial `finish_checklist`); ROADMAP backlog item 7 done.
- 2026-12-08: live thinking status line merged (GRAFT-0180, iteration 321; on by default on a terminal only, replacing the static line of GRAFT-0080; output off a terminal and --json unchanged). CI green on 0ff30a8.
- 2026-12-08: review fixes 313–320 for sandbox expansion merged; all 8 findings fixed.
- 2026-12-08: images in tool results merged (GRAFT-0181, iteration 322, ADR 0016, trial `read_images`). CI green on f35016c.
- 2026-12-08: started Bedrock and Vertex providers (GRAFT-0182/0183, iterations 323–324); independent review of 312–321 running.
- 2026-12-08: review of 312–321 done (1 serious, 5 correctness, 4 minor); fixes 325–334 started (R20 sandbox expansion, R21 checklist and thinking line).
- 2026-12-08: review fixes 331–334 merged (checklist needs two turns left and never turns a finished answer into stopped; thinking line survives notices; missing AC tests added). In flight: 325–330.
- 2026-12-08: review fixes 325–330 merged (git directories by content, grants only when the re-run ran, no nested expansion after an edit, persistence locations outside home refused by class, checklist file protected, grants re-checked before use). All 10 findings of the 312–321 review are fixed.
- 2026-12-08: Bedrock and Vertex providers merged (GRAFT-0182/0183, iterations 323–324; no new dependencies, SHA-256/HMAC/CRC-32 written in-crate). All ROADMAP backlog and "still open" items are now done as trials.
- 2026-12-08: review of 322–334 done (1 serious, 2 correctness, 2 minor; the hand-written crypto matched 274 vectors); fixes 335–339 started (R22). Watcher: 4 harnesses have new releases; triage started.
- 2026-12-08: fixes 335–339 merged (one spec criterion renumbered to SPEC-0003 AC99); PR #4 body updated; independent review of 335–343 started.
- 2026-12-08: review of 335–343 done (nothing serious; 2 correctness: hook deny fail-open on odd stdout, snap gcloud; 5 minor); fixes 344–348 started (R23).
- 2026-12-08: fixes 344–348 merged.
- 2026-12-08: fix 349 merged (checks no longer hang on a backgrounded process).
- 2026-12-08 21:25: macOS CI job never got a runner (GitHub capacity), re-run; watcher: no new releases; started provider credentials 350–351 (R25, R26).
- 2026-12-08: 350 (AWS profiles) and 351 (Google ADC) merged; SPEC-0001 AC87–AC96.
- 2026-12-08 23:25: worker restarted mid-tick; checks had passed, pushed 350–351 and updated PR #4; review of 349–351 started.
- 2026-12-08 23:35: review of 349–351 done (nothing serious; two AWS identity mismatches); fixes 352–357 started (R27).
- 2026-12-09: fixes 352–357 merged; hooks still kill only the shell at a timeout (queued as 358).
- 2026-12-09: 358 merged (hooks kill their process tree at a timeout, interrupt, or held output).
- 2026-12-09: review of 352–358 done (1 serious regression from process groups: Ctrl-C ignored while a background child holds output; terminal-using checks hang); fixes 359–363 started (R29).
- 2026-12-09: fixes 359–363 merged.
- 2026-12-09 00:25: tick: CI green on Linux/Windows for 359–363 (macOS queued); review of 359–363 started.
- 2026-12-09 00:40: CI green on all three OSes for 359–363; review of 359–363 done (nothing serious); fixes 364–367 started (R30).
- 2026-12-09: fixes 364–367 merged.
- 2026-12-09 01:00: reviews of the check/hook launcher converged (last two found nothing serious); discovery found jcode and DeepCode; first reviews started (R31).
- 2026-12-09 01:15: jcode (v1.5.0) and DeepCode (v2.4.0) reviewed and watched (28 harnesses); 13 candidates declined; proposed GRAFT-0188–0193. Implementing the three highest-value (0190 target-aware delete rails, 0193 pipefail for checks, 0191 wrap-up answer) next.
- 2026-12-09 01:35: 0190 (target-aware delete rails, default-on tightening), 0193 (pipefail for checks) and 0191 (opt-in wrap-up answer) merged.
- 2026-12-09 01:13: review of 370–372 done (1 serious: command substitution bypasses the new rails; not a regression, the old rails missed these too); fixes 373–378 started (R35).
- 2026-12-09 01:25: tick: 373–378 in flight; started 0188 and 0189 in parallel (R36, R37).
- 2026-12-09: 0189 (grep_symbols, ADR 0018 proposed) and 0188 (cache-miss causes, reporting only) merged. 0188 found evidence for `pin_system_prompt` (0160): unpinned prompts make every changed-workspace chat turn a harness-caused cache miss.
- 2026-12-09: fixes 373–378 merged (rails close the command-substitution gap and now know the workspace root).
- 2026-12-09 01:55: merging 373–378 after 0188 broke the build (two `sent` variables); fixed in 8cbbefc. Review of 373–380 and GRAFT-0192 started (R39, R38).
- 2026-12-09 02:10: review of 373–380 done (1 serious: `cd` behind shell keywords slips the rails); fixes 382–386 started (R40).
- 2026-12-09: GRAFT-0192 merged (opt-in `stale_results_stop`); all six jcode/DeepCode proposals are now trials.
- 2026-12-09: fixes 382–386 merged.
- 2026-12-09 02:25: rails review done (~630 probes): direct rm/find/cd grammar converged; three indirection gaps remain (pipe-to-shell, commands held in variables, unknown runners like `uv run`). Fixes 387+ started (R41). Design question for the maintainer in STATUS.
- 2026-12-09 02:50: fixes 387–396 merged (all 10 findings); what still escapes and the sandbox-vs-parser question recorded in STATUS Known problems.
- 2026-12-09 03:10: reviewed codex rust-v0.175.0, claude-code v2.1.340, gemini-cli v0.73.0; proposals GRAFT-0194–0196, all started (397–399).
- 2026-12-09 03:30: GRAFT-0194, 0195, 0196 merged as trials (default-on: skill discovery reads only small regular files; kill rails; incomplete grep / killed command flagged).
- 2026-12-09 03:45: review of 387–399: 4 serious (exponential time on short brace/extglob/variable lines; a panic on `FOO=1 > out.txt` under an allow rule; `cd`/variable tracking ignores subshells, `||`, failed `cd`, `unset`), 4 correctness (`cargo test skill` asks; `-$PPID` missed; mktemp with suffix). CI flakes fixed (macOS hook-interrupt timing, Windows signal test). Fixes 400+ started (R44).
- 2026-12-09 03:55: discovery: added freehand and janus (30 harnesses), proposals GRAFT-0197–0200; 0197, 0199, 0200 started.
- 2026-12-09 04:00: GRAFT-0197, 0199, 0200 merged as opt-in trials (414–416); review fixes 400–411 merged (no panics or >200 ms lines in 183k fuzzed inputs).
- 2026-12-09 04:20: ADR 0017 (model-directed context pruning, proposed) written for GRAFT-0198; implementation waits for 0199 evidence and the maintainer.
- 2026-12-09 04:30: hook interrupt during start-up was ignored (seen as a flaky macOS test); fixed (417). Review of 400–416: 3 serious rails regressions (nested `pgrep | xargs kill`, conditional values in `rm`/`shred`/`kill`, `uv run timeout 5 pkill`), 4 fallback-chain bugs; two fix agents started (R47 rails, R48 fallback/profile).
- 2026-12-09 04:50: fixes 418–423 (rails) and 430–439 (fallback chain, profile allowlist and prompt) merged; 424–429 unused.
- 2026-12-09 05:05: review of 417–439: 1 serious (`shift N` past the end under bash-as-sh), 4 correctness (value-set mixes up to 14 s per approval and rails on ordinary branch-configured scripts; quoted `"$(pgrep …)"` in nested scripts; runner option values); fallback/allowlist/prompt changes held up. Reviewer: findings narrower but not fewer; added precision creates new problems — fixes 440+ use coarse fail-closed rules instead (R49).
- 2026-12-09 05:45: fixes 440–449 merged (100k fuzzed lines vs the previous tip: 0 ask→allow, 0 panics; 19 allow→ask, all intended).
- 2026-12-09 05:55: flaky-test hunt: two hid product bugs, both fixed (460: a check's sentinel could be killed by `kill 0` before it ignored signals; 461: an in-use check on saved outputs kept its lock in a spawning child); one was a test-only lock issue. 450–459 unused.
- 2026-12-09 06:20: ADR 0019 (reasoning-token count, proposed) and GRAFT-0201 written; needs maintainer acceptance (seam change: optional `Usage.reasoning_tokens`).
- 2026-12-09 06:45: review of 440–461: no regressions from 440–449 (fallback LRU, sentinel and saved-output fixes held up), but 3 older structural gaps (uncertain IFS, aliases under dash `sh -c`, functions forwarding args to `kill`) that 443 exposed more widely; fixes 462+ with coarse fail-closed rules (R51).
- 2026-12-09 06:55: reviewed opencode v2.5.0 and deepagents-code 0.2.19; proposals GRAFT-0202, 0203 started (490–491).
- 2026-12-09 06:45: GRAFT-0202 and 0203 implemented as trials (490–491).
- 2026-12-09 07:00: review-440 findings fixed with coarse fail-closed rules (462–472; M3 skipped); 120k fuzzed lines: 0 ask→allow, 0 panics.
- 2026-12-09 07:10: macOS CI timing failure fixed (473, quadratic subscript scan); review of 460–491 found an IFS ask→allow regression (S1) and over-asking on `src/*`; fixes started.
- 2026-12-09 07:35: review-473 fixed (474–483 rails, 486–487 GRAFT-0203); 53k-line re-fuzz: 0 panics, 1 intended ask→allow (bare `[$(` relaxation), 690 allow→ask mostly junk `IFS=,` lines.
- 2026-12-09 07:45: discovery triage added Command Code and FuXi; GRAFT-0204/0205 proposed and queued (496–497).
- 2026-12-09 08:00: GRAFT-0204 (`argument_repair`) and 0205 (`scratchpad`) implemented as opt-in trials (496–497).
- 2026-12-09 08:15: Windows CI found the scratchpad path unusable from bash (498, fixed); review of 474–497: no sandbox escape by default, rails relaxations all intended; fixes 499+ started.
- 2026-12-09 08:30: review-498 fixed (499–507). Loop briefly paused (the stop request was meant for another thread); both scheduled tasks re-enabled at 08:32 and autonomous work resumed.
- 2026-12-09 08:55: review of 498–507 found an ask→allow regression from fix 507 (loop inside a command substitution) and frozen protected names in the scratchpad; fixes started.
- 2026-12-09 09:20: review-508 fixed (508–512): loops in substitutions are rails again; scratchpad has no protected names, expansions keep theirs; marked prune; growth checks catch quadratics.
- 2026-12-09 09:25: review of 508–512: no serious findings; an older kill-rail fail-open at depth > 5 found; fixes started.
- 2026-12-09 09:55: review-513 fixed (513–518): nesting past the depth limit is a rail; growth checks robust under load; scratchpad marker and gitdir hardening.
- 2026-12-09 10:20: leftover rails gaps closed (519–521: xargs-named programs, `$_`/history as command, gh/git shell aliases); 0 ask→allow on 54k corpus.
- 2026-12-09 10:40: review of 513–521 found 4 more structural escapes (alias arguments, env-set git config, find -exec {}, parallel/sh/awk/while-read forms); fixes started. The pattern supports the STATUS design question (OS sandbox as the boundary).
- 2026-12-09 11:00: review-522 fixed (522–533) with coarse rules; 0 ask→allow beyond the intended M2 relaxation; one more quadratic found and fixed.
- 2026-12-09 11:20: proposed ADR 0020 (OS sandbox as the safety boundary, rails advisory) with evidence from 10 review rounds; maintainer decision.
- 2026-12-09 11:30: review of 522–533: no regressions, findings narrower; reviewer recommends three structural normalizations instead of per-wrapper fixes; started.
- 2026-12-09 12:10: review-534 fixes landed structurally (535–544): one redirection-free command view, one runtime-command-word rule, one normalized git-write predicate; wrapper chains 20x faster; re-fuzz 55k lines: 0 risky ask→allow, 0 realistic dev lines newly ask, 0 panics.
- 2026-12-08: reviewed qwen-code v0.29.7, openhands v1.51.0, vtcode 0.189.0, letta-code v0.34.98; 6 proposals, 4 started (340–343). Not started: process-namespace isolation for the default profile (letta-code; low value, medium effort) and stating delegation limits in the prompt (vtcode; low value).
- 2026-12-08: grafts 340–343 merged (overlapping secrets masked in full; pre_tool hooks can ask; schema-rejected nulls dropped or re-asked; opt-in notice of read files a command changed).
- 2026-12-09 12:40: review of 535–544: token-layer normalizations held (~215 variants ask) but listed-form axes did not; 11 serious, more than any earlier round; reviewer backs ADR 0020. Fixing regressions and cheap classes only.
- 2026-12-09 12:31: review-544 fixes (545–552): both regressions and both new classes fixed coarse, 3 quadratics linear, located programs and `xargs -a` allowed; S5–S11 and C1–C3 recorded as advisory gaps in ADR 0020. Re-fuzz: 1 intended ask→allow, 0 dev lines newly ask, 0 panics. No further rails rounds queued: ADR 0020 decision pending.
- 2026-12-09 12:40: review outside the rails: 6 confirmed bugs with failing tests (worktree subdirectory apply, secrets across truncation, SSE edge cases); fixing.
- 2026-12-09 12:51: review-core fixes (553–558): subdirectory subagents confined and apply fails closed, mid-line stream cuts retried, keepalive events skipped, same-index tool calls split, prune holds locks. Secrets across truncation need a `SecretMask` seam: ADR 0021 proposed for the maintainer.
- 2026-12-09 13:01: second review outside the rails: 10 findings (9 with failing tests), serious one is a write through a dangling symlink escaping the workspace; fixing.
- 2026-12-09 13:18: review-core2 fixes (559–568): dangling symlinks out of the workspace refused, MCP stdio/HTTP robustness, hook variables by bytes with `_FILE` spill, checkpoints exact under .gitattributes and inside nested repos, untrusted workspaces can't turn checkpoints off. Open: nested-repo symlinks/special files not captured; untrusted `context_window`/`max_session_tokens` still settable.
- 2026-12-09 13:30: third review: 7 confirmed bugs; two serious ones trust session files in the workspace (resume restores mode/allow rules, undo writes outside). Fixing fail-closed.
- 2026-12-09 13:47: review-core3 fixes (569–576): planted session files can't widen a resume in an untrusted workspace or make undo leave the workspace; piped chat declines approvals; untrusted config only tightens budgets; trace compaction keeps one task copy; edit-format ambiguity and indentation fixes. Trade-off: undo of a session that changed files outside the workspace, or whose workspace moved, is now refused.
- 2026-12-09 13:59: planted-workspace audit: 7 confirmed issues, 3 high (code execution via submodule git config and MCP server cwd; key leak via planted core.worktree). Fixing fail-closed.
- 2026-12-09 14:28: planted-workspace fixes (577–584): git never recurses into submodules and refuses a foreign core.worktree; user MCP servers and hooks start outside untrusted workspaces; protected paths judged on resolved paths and nested .git; no writes through planted .oxgraft links; stored text escaped; instruction/config files read as capped regular files. All 8 reproducers failed before and pass now.
- 2026-12-09 14:41: planted-workspace re-audit: fixes held, no regressions; 1 high (pre-existing filter-override bypass via `=` in driver names), 2 low. Fixing.
- 2026-12-09 15:00: review-planted2 fixes (585–587): git driver overrides by raw bytes via GIT_CONFIG_COUNT (refuse when impossible), repository text escaped in all warnings/help/doctor, planted pipes no longer hang sessions, checkpoints or walks. Open: `/commit`'s `git add` on a FIFO .gitattributes.
- 2026-12-09 15:09: docs accuracy pass: ~25 stale or missing claims fixed in safety, configuration, sessions, subagents, headless, how-it-works and usage; site builds (274 pages).
- 2026-12-09 15:13: every git command in the user's repository bounded (5 min) and refused up front for a pipe `.gitattributes`/`.gitignore` up to the repo top (588).
- 2026-12-09 15:23: capability-gap research: 4 new grafts proposed (0206–0209), all adapt-licensed donors, none needs a seam change.
- 2026-12-09 15:24: fourth review (agent loop): 9 confirmed bugs, none serious; cancellation and budget accounting gaps. Fixing.
- 2026-12-09 15:43: GRAFT-0206–0209 implemented as trials (595–598): already-applied edit hint, typographic punctuation matching tier (new eval task), compaction file lists (opt-in), `restore --only-agent`. NOTICE updated for codex and pi.
- 2026-12-09 15:48: review-core4 fixes (589–594): Ctrl-C stops retries and leaves no work behind, harness refusals no longer trip the mistake breaker, subagent tokens count toward the run budget, Linux locks detect PID reuse (start time + boot id), last-turn overflow retried within the turn, schema unions. Review ACs renumbered to SPEC-0006 AC300–AC308 after a collision with GRAFT-0209's AC299.
- 2026-12-09 16:00: review of the four new trials: 10 confirmed problems, the worst a renamed file lost by `restore --only-agent`; byte mapping and leak checks held. Fixing.
- 2026-12-09 16:02: regression review: 6 regressions from today's fixes; the worst re-roots user MCP servers at $HOME (a filesystem server given `.` now sees the home directory). Fixing: private empty start dir, notice, opt-in `cwd = "workspace"`.
- 2026-12-09 16:24: review-regress fixes (607–612): user hooks/MCP servers in untrusted workspaces start in a private empty dir (never $HOME), relative-path MCP args refused, `cwd = "workspace"` opt-in; `/commit` sees submodule bumps; session save/load share a 256 MiB limit. Watch: approval timing test `many_assignments_are_judged_in_linear_time` flaked twice under load.
- 2026-12-09 16:27: review-grafts206 fixes (599–606): renames tracked in checkpoint diffs, `pre-turn N` snapshots so only tool-time changes count as the agent's (older sessions' turns are conflicts until --force), whitespace ambiguity stops the typographic tier, apply_patch keeps context lines, already-applied note only near the closest match, file-list escaping and caps.
- 2026-12-09 16:55: review-regress 3–4 fixes (613–614): old gitlink checkpoints restore every other path and name the submodule dirs as NOT restored (`--only-agent` counts them as conflicts); nested-repo stat cache cuts an unchanged 16k-file snapshot from 1.14 s to 0.15 s. Regression queue empty.
- 2026-12-09 17:15: review-providers fixes (615–623): cut-off replies (context window, `length`) no longer run their tool calls; in-stream provider errors classified by documented status; SSE line deadline and 16 MiB cap; BOM; object arguments; ADR 0022 proposed for unknown event types. review-regress2 fixes in flight (from 630).
- 2026-12-09 17:20: review-regress2 fixes (624–628): nested-repo paths reach git literally (a `"`-prefixed path could read any file outside the workspace), rule fingerprint no-follow and capped, CR names skipped, cheaper `--only-agent` gitlink scan, failed check-ignore not cached.
- 2026-12-09 17:29: freehand v0.1.5 triaged (630): GRAFT-0210 proposed (a SIGKILLed snapshot may leave `index.lock` and turn checkpoints off for good); qwen-code v0.29.8 can't be read here. Tools review running.
- 2026-12-09 17:41: GRAFT-0210 (631–632): reproduced (a timeout-killed `git add` leaves `index.lock`; every later snapshot and restore failed); repo lock + stale-lock clearing, retry with off-after-3. review-tools fixes running.
- 2026-12-09 17:50: review-tools 2–4, 6, 7 fixed (645–649): git works under env-provided config, custom tools' children killed with them, apply_patch anchors narrow and prefer whole lines, two output fixes. Finding 1 (write/edit race) in flight (640–644).
- 2026-12-09 17:58: review-tools 1, 5, 8 fixed (640–642): write/edit open beneath a workspace handle with no symlink following (openat2, O_NOFOLLOW walk), links into protected paths refused, no FIFO hangs, clearer edit errors.
- 2026-12-09 18:19: review-cli 1, 2, 7 fixed (655–657): planted checkpoint commits and session ids are refused at load and in every checkpoint API; `restore --session` no longer saves to the planted file's workspace.
- 2026-12-09 18:22: review-cli 3–6, 8 fixed (660–664): "always" refused at risky prompts, untrusted config only tightens (every key classified), more terminal escaping, bad env numbers are errors, invalid UTF-8 on chat stdin no longer ends the chat.
- 2026-12-09 18:39: review-sandbox 4, 7 fixed (690–691): web_fetch follows only same-origin redirects (a cross-origin target is named, needing its own approved call; http→https counts as cross-origin) and judges IPv4 embedded in IPv6 as IPv4.
- 2026-12-09 18:48: review-context fixes (670–677): compaction never grows the history with a duplicated task, overflow from the newest tool results recovers, Ctrl-C during compaction is an interruption, `/compact` uses the latest task, carried traces bounded. Sandbox escape fixes still running.
- 2026-12-09 18:56: review-sandbox 1–3, 5, 6 fixed (680–686): bwrap `--cap-drop ALL` and `--new-session`, hooksPath dirs and nested `.git` read-only, socket-family allowlist, `$HOME` workspace refused; macOS Seatbelt gaps recorded in ADR 0020.
- 2026-12-09 19:35: review-regress3 fixes (692–699): root keeps only CHOWN/DAC_OVERRIDE/FOWNER (docker `-v $PWD` writable again, remount still refused), nested-repo walk cached with a time budget instead of entry caps, nested work trees pinned, hidden dirs kept read-only, hooksPath lookup scrubs GIT_DIR, timed-out checkpoints switch off at once, `write` refuses when undo can't save the old file. Found: config `[include]` gap (queued).
- 2026-12-09 19:43: test-only fixes: nested-repo sandbox tests gated to Linux (their helpers are Linux-only; macOS build); `submodule_config_runs_nothing` made deterministic (it relied on a racy-timestamp re-hash). Config `[include]` gap work started (710–717).
- 2026-12-09 19:50: review-extensions fixes (700–707): writer verify_command off, hook scripts pinned by SHA-256, writer hooks in the parent without secrets, task/tool_search/recall hooked and deniable, worktree patches immune to diff config, session_end once, memory notes refuse variation selectors, agent tool names mapped and fail closed, null hook decision is no decision. Maintainer questions in STATUS.md.
- 2026-12-09 19:58: config `[include]` sandbox gap closed (710–711): included and `includeIf` config files inside writable roots are read-only (missing ones as empty placeholders), lookup fails closed; reproduced with bwrap before and after. Maintainer questions in STATUS.md.
- 2026-12-09 20:17: CI green on Linux, macOS and Windows at abcc2cd (Windows failure in the new `session_end` hook test was a backslash path in a TOML basic string; test now uses a forward-slash literal path).
- 2026-12-09 20:24: release triage (712–713): oh-my-pi v19.4.10 and codewhale v0.10.5 reviewed; proposed GRAFT-0211 (stop leftover processes at session end), GRAFT-0212 (sandbox hides credential stores), GRAFT-0213 (approval ignores type-ahead); found a `bash_output` UTF-8 split bug. Implementation queued (714–725).
- 2026-12-09 20:28: review-regress4 of 700–711: hook-script pins are bypassed by common command forms and by a check-then-exec race (both reproduced); include lookup mishandles non-UTF-8 paths and `..` over missing components; `diff.context=0` breaks worktree patches; uncached include lookups add ~10 ms per sandboxed command. Fixes queued (726–739).
- 2026-12-09 20:38: triage follow-ups (714–716): `bash_output` never splits a multibyte character (also stdout/stderr interleave and the foreground→background hand-off); gateway `400 … read body failed` compacts and retries; GRAFT-0213 trial: type-ahead never answers an approval prompt (tcflush + 750 ms window).
- 2026-12-09 20:44: GRAFT-0212 and GRAFT-0211 as off-by-default trials (720–721): `sandbox_hide_credentials` (verified with bwrap) and `stop_leftovers` for chat. Sandbox include fixes (734–739) can start now.
- 2026-12-09 21:00: review-regress4 hook fixes (726–731): new `hook_scan` reads hook commands as sh does (all 15 reviewed forms pinned), PATH programs pinned, unreadable hooks refused where untrusted/sandboxed, writer hooks see the parent workspace, mid-hook swaps reported; `-U3` worktree patches; one hidden-character rule; agent `tools:` null/map forms.
- 2026-12-09 21:09: Windows CI failed in `hook_scan::tests::unreadable_forms`: a driveless `/opt/x.sh` is not absolute on Windows, so after an unknown `cd` it is reported unreadable (fail closed) instead of pinned; test now expects that there. Found: on Windows a Git Bash style hook path (`/c/...`, `/opt/...`) with a known start dir is joined to the drive and pinned as a different, absent file, so a change to the real script is missed (queued).
- 2026-12-09 21:14: review-regress4 sandbox fixes (734–738): kernel-style `..` resolution with placeholder dirs (reviewer attack reproduced then blocked under bwrap), per-file cached lookups (21 repos 68–89 ms → ~3 ms warm), directory includes skipped, non-UTF-8 protected paths refuse the sandbox, `core.hooksPath` from every included file.
- 2026-12-09 21:24: Windows hook pins (740–741): Git Bash `/c/...`, `C:/...`, UNC and verbatim paths map to the real file; other driveless roots are reported unreadable (no `cygpath`, which would run a PATH program before pins are taken); PATH/CDPATH read as Git Bash shows them.
- 2026-12-09 21:27: review-regress5 of 714–738: hook scripts behind a workspace symlink and piped absent scripts escape pinning (reproduced); hook_scan misses `trap`, `find -exec`, `echo ./x | sh`, env injections and unknown wrappers; YAML compact and commented `tools:` lists widen named agents to every tool (regression from 728); Seatbelt `.env` hiding likely bypassed by `mv`/`ln`. Fixes started (742–757).
- 2026-12-09 21:49: review-regress5 fixes 750–757: Seatbelt write denies for `.env` and stores, one secret-name rule for both sandboxes, env-var-moved stores hidden (bwrap verified), `.env` loops skipped, hidden-character rule from Default_Ignorable + Cf, ended-stream bytes kept on background move, read-body overflow only near the window.
- 2026-12-09 21:58: review-regress5 fixes 742–745: hook pins follow workspace links, absent piped scripts pinned, more hook forms read (trap, find -exec, coproc, function, env injections, wrappers), strict-mode refusal for unknown programs with workspace paths, expansions over unpinned hook files refused, named-agent `tools:` regression fixed, `[e]dit` prompt guarded. Queued: MCP `path_outside`.
- 2026-12-09 22:02: Windows CI failed in `seatbelt_denies_moving_hidden_paths` (expected profile text built with `Path::join`, which uses `\` on Windows); test gated to Unix.
- 2026-12-09 22:09: MCP and LSP `PATH` filtering and program lookup use the 742 link-aware rule (758). Windows CI fix: the expansion test now writes its hook path as a Windows user would for `sh` (no `\\?\` prefix, forward slashes). Renamed two scratch scripts that shadowed Python stdlib modules (`glob.py`, `cmd.py`).
- 2026-12-09 22:14: review-regress6 of 740–757: four more hook_scan bypasses (unsplit `$CMD`, substitutions inside `${…}`/`$((…))`/here-docs, `${x:=…}`, aliases) plus bash-only arithmetic/prompt evaluation, a `..` after a writable dir, and DATA programs that run passed code (`rg --pre`, `sort --compress-program`). Third review in a row to find parser gaps, so strict mode moves to an allowlist (unmodelled → unreadable). Seatbelt temp-dir store rename, extra store env vars, `.env` dirs under Seatbelt, quoted `"tools":` key queued.
- 2026-12-09 22:29: review-regress6 fixes 768–772: Seatbelt store parents in temp dirs pinned, more credential stores hidden (git credentials, Azure, NETRC), `.env` dirs allowed again under Seatbelt, agent `tools:` quoted keys and flow maps read with fail-closed parsing, keycaps allowed.
- 2026-12-09 23:04: hook_scan strict mode is an allowlist (760–763): one `unmodelled()` choke point, the reviewed bypasses pinned or refused, common hooks still run (regression test), 3M fuzz iterations without a panic. Queued: PowerShell hooks scanned as sh, ETXTBSY flaky test, review-regress7.
- 2026-12-09 23:14: Windows CI fix: hook_scan tests now ignore the `.exe/.com/.bat/.cmd` variants pinned for a program named by path (AC142 keeps its own test of them).
- 2026-12-09 23:20: 774–775: strict mode refuses hooks that would run through PowerShell (scan and runner share one shell lookup); executed test scripts are written by a child `sh` so no forked sibling holds a write handle (ETXTBSY); renaming into place would not have helped.
- 2026-12-09 23:21: Windows CI fix 2: `any_files` shares the helper that drops the exe variants.
- 2026-12-09 23:21: macOS CI fix: the tools `write_script` test helper is Linux-only like its callers.
- 2026-12-09 23:23: tick: watcher found opencode v2.5.1, claude-code v2.1.341, pi v1.9.0, qwen-code v0.29.8; triage agent started (R120). review-regress7 still running.
- 2026-12-09 23:27: review-regress7 of 758–772: strict hook scanning's allowlist covers syntax but not shell-set variables, dash/bash reading differences, or programs with run-command options (git, xargs -I, jobs -x); 3 fix agents started (790–802, R121–R123). Three maintainer questions in STATUS.md.
- 2026-12-09 23:34: Windows CI fix 3: the AC142 test counts the raw scan files (`any_files` now drops the variants it checks).
- 2026-12-09 23:49: 776–778 upstream triage (OpenAI refusals, MCP process groups, unsendable MCP tools, GRAFT-0214 proposed) and 800–802 (front matter BOM/fail-closed, relative XDG_CONFIG_HOME refuses) integrated.
- 2026-12-09 23:52: 790–794 integrated: strict mode refuses constructs dash and bash read differently, shell-set variables, `{fd}<`, `jobs -x`, empty scripts, quoted builtins, deep nesting. Program-level fixes (795–799) still running.
- 2026-12-09 23:59: 795–799 integrated (xargs -I, git allowlist, directories to unknown runners, glued/@file/later-created paths, unset PATH); all review-regress7 findings fixed. Linear-time approval test now takes best of three (flaked under parallel load).
- 2026-12-10 00:20: flaky submodule test fixed at the root (803): same-size rewrites with a forced mtime make git hash through the filter; the earlier size-change fix stopped git hashing at all. Compaction merge timing test now best of three.
- 2026-12-10 00:23: tick: no new upstream releases since 23:24; discovery found 6 unwatched candidates (watcher search 401, used gh search); discovery agent started (R126). review-regress8 still running.
- 2026-12-10 00:36: discovery: Mistral Vibe and Copilot CLI watched, 4 ignored, GRAFT-0215 proposed; its trial implementation started (R127).
- 2026-12-10 00:49: review-regress8 of 774–802: 6 serious (2 new from 795–799), 2 startup panics, monorepo false refusals; 3 fix agents started (810–824, R128–R130). Four maintainer questions in STATUS.md.
- 2026-12-10 00:57: GRAFT-0215 in trial (804–806): `git_history_rails` behind profile `git-rails`; force pushes, remote deletes, hook skips ask even under allow rules and `--yes`.
- 2026-12-10 01:02: macOS CI timing flake in checkpoint stat-cache test (0.44 s vs 0.43 s bound): best of three snapshots, ratio bound 2x+0.15 s (re-reading every byte is ~5x).
- 2026-12-10 01:08: 810–814 (git holes) and 822–824 (OpenAI refusals, MCP reap order, front matter prose) integrated; linear-assignments timing test now compares 1/4 vs full size (flaked again under load). 815–821 still running.
- 2026-12-10 01:13: Windows CI fix: AC165 test's PATH-directory assertions are Unix-shaped (`:` separators, `/` roots); gated to Unix.
- 2026-12-10 01:21: 815–821 integrated (branch-local state, HOME/XDG, runner options, panics, `.` dirs, hook outputs, caps); all review-regress8 findings fixed. Merge fix: git's PATH check now handles the new branch-dependent PATH.
- 2026-12-10 01:22: tick: no new upstream releases; GRAFT-0215 evaluation blocked (no API key), noted in its record; review-regress9 running; CI runs on e6474f8 were cancelled by newer pushes (Linux/macOS passed).
- 2026-12-10 01:55: review-regress9 of 803–824: 2 serious PRE scanner holes (`time` keyword, PATH after `source`), git rails config/alias gaps, front matter alias hole; 3 fix agents started (830–844, R132–R134).
- 2026-12-10 02:07: 842–844 integrated (refusal order, front matter aliases and prose).
- 2026-12-10 02:12: 838–841 integrated (git rails: push config, mirror, unknown aliases, depth cap, send-pack, --no-verify prefixes). Scratchpad was partly cleared; helper scripts and the PR body were restored (PR body from GitHub).
- 2026-12-10 02:18: 830–837 integrated; all review-regress9 findings fixed.
- 2026-12-10 02:22: tick: no new upstream releases; review-regress10 running; started consolidating maintainer questions into one STATUS.md section.
- 2026-12-10 02:26: STATUS.md now opens with "Decisions waiting for a maintainer": 56 open decisions in 10 groups, security first; 8 earlier questions marked answered with evidence.
- 2026-12-10 02:42: review-regress10 of 830–844: 5 serious (`time()`/`coproc()` as functions under dash and state after `time` are NEW), rails alias/mirror gaps; 2 fix agents started (850–859, R136–R137). Raised in Decisions: is strict mode defence in depth only?
- 2026-12-10 03:00: merged 850–855 (scanner: time()/coproc() defs, state after time, sourced-file and BASH_ENV/ENV effects, bash-only builtins on PATH, per-program outputs with an allowlist, cap reason; plus a child-shell assignment leak found while fixing) and 856–859 (rails: --prune/--all on unknown aliases, clone --mirror, xargs-fed git words, linear alias saving, fewer -c/GIT_CONFIG_KEY false positives); full check (check-132) passes. Queued receive-pack/exec gap.
- 2026-12-10 03:14: merged 860 (git rails ask before far-side programs: receive-pack/upload-pack/exec, remote.X.uploadpack); full check (check-133) passes. review-regress11 of 850–859: 5 serious (`time !` state builtins and `-c` carried through `core.editor` into a mirror push are NEW), queued 861–869; 2 fix agents started (R140–R141).
- 2026-12-10 03:32: merged 866–869 (git rails: push config with line-given programs, program values judged as command lines, clone/init templates, xargs-fed commit/merge); full check (check-134) passes. Started 870–872 (GRAFT-0214 helper trial) and 873 (include.path).
- 2026-12-10 03:45: merged 870–872 (GRAFT-0214 trial: opt-in `[provider] headers_command`) and 861–865 (scanner: `time !`, expanded BASH_ENV/ENV, `select`, narrower inherited BASH_ENV/ENV, globs vs outputs, linear pin taking); full check (check-136) passes.
- 2026-12-10 03:48: merged 873 (git rails: `-c include.path`/`includeIf` from the line asks); full check (check-137) passes. Next: independent regression review of 860–873.
- 2026-12-10 03:56: fixed macOS CI: `headers_command` workspace check missed a missing file under a symlinked prefix (`/var` -> `/private/var`); now resolves the nearest existing ancestor and keeps roots in both forms; full check (check-138) passes.
- 2026-12-10 03:58: review-regress12 of 860–873: strict hooks held (~110 cases); 2 serious PRE rails bypasses (`rebase -x 'git push -f …'`, `HOME=` pointing at an agent-written .gitconfig), `ext::` far-side programs, helper background-child wait; queued 874–879, 2 fix agents started (R145–R146).
- 2026-12-10 04:11: merged 877–879 (headers helper: no wait on background children, process-group kill on timeout, fetched values masked in provider errors); full check (check-139) passes.
- 2026-12-10 04:18: merged 874–876 (git rails: line-given commands judged as command lines, HOME/XDG_CONFIG_HOME on git lines, ext::/GIT_SSH/proxy/exec-path far-side programs); full check (check-140) passes. Next: review-regress13 of 874–879.
- 2026-12-10 04:25: review-regress13 of 874–879: 4 serious NEW rails gaps (newline in everyday-ssh value, `$(…)` exec values, sequence-editor todo lines, HOME via for/read/printf -v), masking misses escaped echoes; queued 885–891, 2 fix agents started (R148–R149).
- 2026-12-10 04:33: watch round 880–884 merged (5 harnesses; GRAFT-0216 headless stdout panic, 0217 replace refs, 0218 graceful MCP shutdown proposed; 0216 and 0217 bugs reproduced). Started 3 implementation agents (892–897, R150–R152).
- 2026-12-10 04:43: merged 890–891 (headers helper: encoded/partial echoes masked, failed helper groups killed, no reader thread on Unix); full check (check-141) passed except two timing tests under parallel agent load, both pass alone.
- 2026-12-10 04:54: merged 885–889 (git rails: plain-word ssh values, runtime values ask, todo editors, variables set without assignment words, prefix assignments scoped to their command), 892–893 (GRAFT-0216 stdout writer), 894–897 (GRAFT-0217 replace refs, GRAFT-0218 staged MCP shutdown); full check (check-144) passes.
- 2026-12-10 05:04: review-regress14 of 885–897: 1 serious PRE rails bypass (second repository's config via `--git-dir`), header masking hides ordinary words, MCP stop can block on a stuck write; queued 898–905, 3 fix agents started (R154–R156).
- 2026-12-10 05:18: merged 903–905 (MCP stop never blocks on a stuck write, late stops joined, Windows tree always ended; `chat` and failed `run` report lost stdout); full check (check-145) passes.
- 2026-12-10 05:22: merged 901–902 (headers helper masks only credential-like and random-looking values, linear masking); full check (check-146) passed except `sandboxed_curl_reaches_only_listed_hosts` (leftover socket-dir assertion under parallel load), which passes 3/3 alone; queued a look at that flake.
- 2026-12-10 05:26: merged 898–900 (git rails: another repository's config and `--git-dir`/`GIT_DIR` pushes, `wait -p`/`coproc`/`{NAME}>` assignments, fixed-prefix quoted refspecs no longer ask, RUNTIME_VALUE reason); full check (check-147) passes.
- 2026-12-10 05:29: merged 906 (sandbox_network flake: pid reuse matched socket dirs left in /tmp by builds before review fix 291; the test now compares against a snapshot); test-only change, fmt/clippy/test of the crate and check:repo pass.
- 2026-12-10 05:30: watch round 907–911 merged (GRAFT-0219, 0220 proposed; MCP JSON-RPC error text unbounded and unfenced reproduced); fix agent started (912–913, R158).
- 2026-12-10 05:43: merged 912–913 (MCP JSON-RPC errors and HTTP error bodies fenced as untrusted and bounded like isError results); full check (check-148) passes.
- 2026-12-10 05:48: review-regress15 of 898–913: `"feature/${A[@]}"` splits into a force push (AC431 NEW), reconnect path leaks MCP text unfenced, header narrowing unmasks `X-Pwd`-style credentials; 3 fix agents started (914–917, R160–R162, deadline 06:40).
- 2026-12-10 06:02: merged 914–917 (quoted list expansions in refspecs ask, protected_push asks on runtime destinations, MCP reconnect text fenced, fail-closed header masking); full check (check-150) passes. Handoff written in STATUS.md; autopilot stops at the first tick after 07:00.
- 2026-12-10 06:17: quick review of 914–917: one serious gap (a `declare -n` nameref splits a quoted refspec into a force push) fixed in 918 with Basic first-colon split and MCP defuse dedupe; remaining minor items recorded in STATUS.md; full check (check-152) passes.
- 2026-12-10 07:22: autopilot stopped (07:00 deadline reached); hourly scheduled task disabled. Last push 521264f, CI green on Linux, macOS and Windows. Next steps for a maintainer: STATUS.md "Decisions waiting for a maintainer" and the known open issues in its handoff paragraph.
- 2026-12-22 04:46: weekly harness watch (12-15 and 12-22 runs together): 23 harnesses reviewed, freebuff added, oh-my-hermes ignored, GRAFT-0227–0241 recorded; fixes 943–947 (inert_reads option parsing, no redirects on model requests, zsh precommand words, bounded stdio MCP messages, no secret placeholder written back). Five follow-ups queued above.
- 2026-12-22 05:20: the five 2026-12-22 watch questions checked: NUL bytes in tool output fixed (949, SPEC-0003 AC185), Windows `sh.exe` from relative or workspace PATH entries fixed (950, SPEC-0002 AC142); `find -prune -delete`, repo `.mcp.json` vs user MCP secrets and 429s in the fallback chain probed and fine (948, 951, 952 unused).

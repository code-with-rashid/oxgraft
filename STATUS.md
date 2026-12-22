# Status

The handoff file. Every agent session reads this first and updates it last.
Keep it short: current truth, not history (history is in git and `learning/`).

_Last updated: 2026-12-22: weekly harness watch (both the 12-15 and 12-22 scheduled runs, done together on 12-22), iterations 943–950 (948 unused), by a Claude Code agent session. Before that, 2026-12-12: maintainer decisions on the top five open questions, built on branch `ccr-5b53497d-kxyrin` (draft PR #4) as iterations 919–942 (923, 927, 938–939 unused), by a Claude Code agent session. Earlier: autonomous catch-up, iterations 157–918 (see the iteration log for gaps)._

**Branches:** `main` has iterations 1–156. Draft PR #4 (`ccr-5b53497d-kxyrin`)
adds the 2026-12-08 catch-up, done autonomously while the maintainer is away:
all 17 watched harnesses re-reviewed at their latest tags, eleven newly
discovered harnesses reviewed and watched (28 in total, jcode and DeepCode
added 2026-12-09), a quieter watcher
with harness discovery, an offline eval runner, and ~170 grafts and fixes
(iterations 157–279, four independent reviews with their fixes). Work
queue and log: `learning/autopilot.md`. A scheduled task runs a weekly triage
of the harness-watch issue (Tuesdays). Nothing in PR #4 changes
`profiles/default.toml`. None of it has been tried against a real model yet;
the maintainer's real-model test is still the next step.

**2026-12-22 (weekly harness watch, iterations 943–950).** The weekly
scheduled run for 12-15 fired late, together with 12-22, so one round
covered both. All 23 harnesses with new releases were reviewed at their
latest tags (`pnpm watch --git` shows 0 behind), CodebuffAI/freebuff was
discovered and given a first review (35 watched; `main@bb2f3ad`, it has not
tagged since May), and rlaope/oh-my-hermes was triaged to `discover.ignore`.
GRAFT-0227 to 0241 recorded. Reviewers found four real problems in Oxgraft,
each fixed with a spec criterion and tests:
- 943 (GRAFT-0228): `inert_reads` let `sort -uo f`, `sort --out=f`,
  `sort '-o' f`, `sort --co=prog` and `tree -no f` write unasked (SPEC-0002 AC139).
- 944 (GRAFT-0227, security): model requests followed HTTP redirects and
  sent `x-api-key` and similar key headers to the redirect's host
  (reproduced); a 3xx is now an error naming status and host (SPEC-0001 AC163).
- 945 (GRAFT-0230): with `bash *` allowed and `git push*` denied,
  `zsh -c 'noglob git push'`, `=git push` and `emulate sh -c '…'` got
  through; zsh words are now unwrapped or fail closed (SPEC-0006 AC441).
- 946 (GRAFT-0231): a stdio MCP server that never sent a newline grew
  memory without limit; messages are capped at 64 MiB like HTTP and the
  server is stopped (SPEC-0002 AC140).
- 947 (GRAFT-0229): a model that wrote back a file it had read with a
  masked secret replaced the key with the literal `<secret-hidden>`; `write`
  and `edit` now refuse a change that adds the marker (SPEC-0002 AC141).
Five follow-ups from the reviews were then checked: two more fixes, 949
(a NUL byte in tool output went into history as `\u0000` and was resent in
every later request; it is now written as `\0`, SPEC-0003 AC185) and 950
(on Windows, `sh.exe` was looked up in relative `PATH` entries too, so a
workspace could plant one; SPEC-0002 AC142). `find -prune -delete`, repo
`.mcp.json` versus user MCP secrets, and 429 retries in the fallback chain
were checked and are fine (details in `learning/autopilot.md`). New
questions are in group 12 below.

**2026-12-12 (maintainer decisions, iterations 919–942).** The maintainer
decided the top five open questions: ADR 0020 accepted (option B, C as the
fallback), ADR 0021 accepted, repo-controlled checks off in untrusted
workspaces, the PR #4 behaviour changes kept (merge PR #4 after the
real-model smoke test passes), and the maintainer runs the smoke test
himself. Built: ADR 0021's `SecretMask` in `ToolContext` (920–922);
`verify_command`, `run --until` and language servers off in untrusted
workspaces (924–926); ADR 0020 migration steps 1–2 (docs and SPEC-0006 say
the rails are questions; unattended runs without a sandbox warn, opt-in
`unattended_requires_sandbox = true` refuses, `outer_sandbox = true` in the
`ci` profile; 936–937); a watch round of six harnesses with GRAFT-0221 to
0226 proposed (928–935); and three first-run fixes as `trial`: GRAFT-0223
(403 is not "key rejected"), 0224 (name what doesn't fit instead of
compacting nothing), 0221 (an instruction file reached by two names goes
into the prompt once) (940–942). New questions from this work are in group
11 below. Three tests fail on the agent's machine for local reasons, the
same on the base commit: `hooks_whose_scripts_changed_during_the_session_do_not_run`
(no bwrap), `hook_env_sets_the_start_and_hides_secrets` (long `env`),
`a_writer_marks_the_scratchpad_as_the_users_workspace`; CI is the judge.
The real-model run checklist is `docs/first-real-run.md`.

**Autopilot ended 2026-12-10 07:22 UTC (hourly scheduled task disabled).** The last night's work (iterations
774–918): fifteen independent regression reviews with their fixes (strict
hook scanning, the GRAFT-0215 git-rails trial), GRAFT-0214 gateway-token
helper (trial setting), GRAFT-0216 (`run` survives a closed or nonblocking
stdout), GRAFT-0217 (own git ignores replace refs), GRAFT-0218 (staged MCP
shutdown), MCP server error text fenced and bounded, two upstream watch
rounds (GRAFT-0219, 0220 proposed). Every merge passed the full check and CI
on Linux, macOS and Windows. Start with "Decisions waiting for a
maintainer" below: ~70 open questions, grouped. Nothing was decided on the
maintainer's behalf; no default changed; no graft adopted. Last review
(review-regress15, of 898–913) was fixed in 914–917; a quick review of
those found one serious gap (a nameref, `declare -n R='A[@]'`, split a
quoted `"feature/$R"` into a force push), fixed in 918 with two small items.
Known open issues from that review, not yet fixed: (1) a nameref declared
inside a function body that the line calls is not detected there
(git-rails trial, AC434); (2) a non-ASCII `Basic` password is not masked
in decoded form; (3) look-alike fence tags (`</ untrusted>`, `&lt;/untrusted&gt;`,
full-width `＜/untrusted＞`) are not defused; (4) question: fail-closed header
masking (AC159) also hides common gateway routing values such as `X-Env:
production` or `X-Region: us-east-1` in tool output. Should common routing
headers join the non-secret allowlist, or stay masked?

## Decisions waiting for a maintainer

Every open question from this file and from `learning/autopilot.md` (Needs a
maintainer, Log), gathered 2026-12-10, with duplicates merged. Groups and
items are ordered by impact, fail-open and security first. Each item gives
the question, what the code does today, the options, and where it came from
(numbers are iterations in `learning/iterations.md`). When you decide one,
delete it here and record the decision in the iteration log.

### 1. Safety boundary and shell rails

Decided 2026-12-12 (see "Answered since asked"): ADR 0020 and ADR 0021
accepted, repo-controlled checks off in untrusted workspaces. Still open
from ADR 0020: migration steps 3–5 (indirection rules behind `sandbox =
"none"`, the bar for new rail rules, the macOS Seatbelt signal rule) and
when refusal becomes the default. Most questions in groups 2 and 4 should
now be re-read in that light: under B, an escape through indirection is
closed by the sandbox, not by more parsing.

### 2. Strict hook scanning scope (hooks in untrusted or sandboxed workspaces)

0. **Is strict mode defence in depth only? (review-regress10, 2026-12-10)**
   Ten review rounds keep finding narrower holes, and by design (AC113) test
   runners and other programs still run agent-written code (`pytest` loads
   `conftest.py`, `.venv/bin/python` loads site-packages). The `. .venv/bin/
   activate` refusal (AC176) blocks a common hook while protecting little.
   Options: say plainly that strict mode only protects the hook's own text and
   stop review rounds on it; or run hooks inside the sandbox (fail closed).
   Also: model macOS `sh` (bash 3.2 posix mode) explicitly? (850–855)
0. **Inherited `BASH_ENV`/`ENV` refuses `sh -c` hooks (AC185).** A non-empty
   `BASH_ENV`/`ENV` in the user's own environment now makes every child-shell
   hook refused in strict mode. Fail closed, or trust the user's environment?
   Also: is the AC187 output allowlist (go/cc/rustc/curl -o/wget -O/esbuild/
   pandoc) the right size: add `tsc --outFile`, `javac -d`, `zig`? (852, 854)
0. **Sourced files outside the workspace (review-regress11).** AC185 refuses
   `source .venv/bin/activate && pytest`, `. "$HOME/.cargo/env"; cargo test`
   and `. ~/.nvm/nvm.sh && npm test`. Exempt sourced files outside every
   writable root, or accept the cost? Also cover `pytest --junitxml`,
   `terraform -out` as declared outputs? (861–865)
0. **Inherited `BASH_ENV` (861–865).** Now only `bash -c` (non-posix bash)
   and interactive shells for `ENV` are refused when Oxgraft's own
   environment sets them; `sh -c` passes. Allow `bash -c` too when the file
   is outside every writable root (needs a new `HookFiles` field)? Pin an
   inherited `BASH_ENV` that points into the workspace at scan start?
1. **Run hooks from the hashed bytes, and/or sandbox the hooks themselves?**
   Today hook scripts are pinned by SHA-256 at start and stamped before and
   after each run, so a swap during the run is detected and fails the hook, but
   not prevented. Options: run a private copy of the hashed bytes (closes the
   race, changes `$0`), run hooks in the sandbox, or keep static scanning only
   (which can't be complete). (726–731, 760–763; SPEC-0005 AC123)
2. **What does strict mode promise about files a known program loads by
   itself?** Today `make`, `npm run`, `cargo`, `pytest`, git hooks via
   `core.hooksPath` (husky, lefthook), git filters and `.golangci.yml` linter
   plugins still run agent-writable files (AC155 says protected config may name
   workspace files). Options: say plainly in the docs that strict mode protects
   only the hook's own text; pin or warn on such hooks under sandboxed
   profiles; refuse hook-running git subcommands whose hooks point inside a
   writable root. (700–707, review-regress7 Q1, review-regress8 Q1, 830–837)
3. **Unknown programs.** Today, in strict mode an unknown program runs unless
   given a workspace file or directory path (then the hook is refused); outside
   strict mode nothing is checked. Options: keep; refuse unless listed; also
   warn outside strict mode. (742–745, 795–799, review-regress7 Q2)
4. **Unreadable hooks in trusted, unsandboxed workspaces.** Today they are
   named at start and refused only where the workspace is untrusted or
   sandboxed; elsewhere they run. Options: refuse everywhere, or keep. (726–731)
5. **Workspace `PATH` entries and shims.** Today bare programs are pinned at
   every `PATH` place up to the one that holds them; git in a strict hook is
   refused when `PATH` holds an agent-writable dir (e.g. direnv `PATH_add
   bin`); after `.`/`source` a bare program is refused (so `. .venv/bin/activate
   && pytest` is refused); `node_modules/.bin`/`.venv/bin` shims run by `npx` or
   `uv run` are not covered. Options: pin (current) or strip workspace `PATH`
   entries; for git, refuse (current) or pin a fixed list (gpg, ssh, credential
   helpers); cover the shims; warn after `.` in trusted workspaces too.
   (726–731, 810–814, 830–837, review-regress9 Q1)
6. **Which `/bin/sh` is the threat model: dash, bash, bash --posix?** Today
   the scanner takes the stricter reading where they differ (macOS and Fedora
   `sh` is bash in POSIX mode, where aliases and arithmetic are live).
   Options: keep all three, or narrow to one. (760–763, review-regress7 Q3)
7. **Inherited environment.** Today inherited `GIT_*` variables are trusted,
   inherited `GIT_EDITOR`/`EDITOR`/`GIT_SSH_COMMAND` with relative paths are not
   checked, and a fixed list of load variables set by the hook (`NODE_OPTIONS`,
   `PYTHONPATH`, `GEM_HOME`, `CLASSPATH`, `LUA_*`, …) is refused. Options:
   check inherited values too; trim the load list if it refuses real hooks.
   (795–799, 810–814, 830–837)
8. **File-writing program options.** Today `git diff --output=`, and `xargs git
   diff` getting `--output=/abs` from its input, can write outside the sandbox
   and are not refused. In scope or not? (810–814, review-regress9 Q5)
9. **Hook outputs across restarts and subagents.** Today files a hook declares
   as output (`-o`, `--output`, make targets) are pinned by content after the
   run, but after a restart they are refused at startup; cloned `Pins` in
   subagents may or may not share hook-made stamps. Options: pin earlier outputs
   by content at start; share stamps or not. (815–821, review-regress9 Q3)
10. **Built-in lists to confirm.** The formatter/linter allowlist (`cargo fmt`,
    `prettier --write .`, `ruff check src/`, `npm test`): keep, extend or make
    configurable? Test-collector directory exemptions (`pytest`, `go test`,
    golangci-lint, staticcheck, govulncheck): acceptable? `pnpm --filter ./sub`
    is now allowed as data: intended? Allow `git lfs` by pinning `git-lfs` on
    `PATH` (refused today)? (742–745, 795–799, review-regress8 Q4,
    review-regress9 Q2)
11. **Strictness that refuses ordinary hooks.** Today refused: inherited
    shell-set variables the hook doesn't assign (`SHELL`, `COLUMNS`,
    `PS1`–`PS4`), any quoted builtin name (`"echo"` too, not only
    `eval`/`export`-like ones), and `wait "$pid"`. Options: allow some, or keep.
    (790–794)
12. **Hook files and sandbox expansion; temp-dir scripts.** Today a sandbox
    expansion that would make an unpinned hook file writable is refused, and
    hook scripts in the temp dir are pinned like workspace ones. Options:
    refuse (current) or re-pin; keep or drop temp-dir pinning. (742–745,
    700–707)

### 3. Sandbox and credentials

1. **Credential hiding defaults (GRAFT-0212, `sandbox_hide_credentials`, off
   by default).** Should the `sandboxed` profile turn it on (needs evidence and
   an ADR)? Add a user-configurable path list? Should `read`/`grep` refuse
   linked `.env` files when hiding is on? Today none of these. (720–721)
2. **Seatbelt details for hidden files (untested on a Mac).** Today, with
   hiding on, Seatbelt denies writes and creation of `.env` names (only
   unlink/rename would be the narrower option), hard links made in the
   session are not denied (probe `file-link` on a Mac?), a hidden file fails
   with "Permission denied" rather than reading empty, and `.env` directories
   are allowed through a `vnode-type DIRECTORY` allowance (keep it, or only
   document it until tested?). (750–757, 768–772)
3. **Relative `XDG_CONFIG_HOME`.** Today, with credentials hidden, it refuses
   sandboxed commands. Option: resolve it against the workspace and set it
   absolute instead. (800–802)
4. **Should top-level hooks be able to drop secrets (opt-in `hide_secrets`)?**
   Today only writing subagents' hooks start without secrets. (700–707)
5. **Git config `[include]` handling in the sandbox.** Today: a symlinked
   include target in the workspace refuses the sandbox; a missing include is
   covered by an empty read-only placeholder file (alternatives: read-only
   parent dir, or refuse); `core.hooksPath` is taken from conditional includes
   whatever the condition (may make an unused dir read-only); an unparsable file
   behind a non-matching condition still refuses; `..`-traversed dirs are pinned
   (no `mv`/`rmdir` of them inside the sandbox); the lookup refuses past 1024
   files seen. Accept each? (710–711, 734–738; SPEC-0006 AC355–AC359)
6. **macOS without the Command Line Tools.** Today the `/usr/bin/git` stub
   refuses the sandbox (unconfirmed on a Mac). Should `trusted_git` skip the
   stub? (710–711)
7. **Leftover processes (GRAFT-0211, `stop_leftovers`, off by default).** Also
   stop leftovers for `run` on a terminal and on `/clear`? Write a
   subreaper/cgroup ADR for `setsid` escapes? (720–721)
8. **Sandboxed `git commit` is refused** because `.git` is read-only. The
   writable-roots plumbing now exists (writing subagents, sandbox expansion),
   but `.git` is never granted. Add an opt-out? (GRAFT-0133; autopilot Needs a
   maintainer)
9. **Placeholders and bwrap ownership.** On Linux, empty read-only
   placeholders for missing protected paths (e.g. `.claude/`) can stay behind
   with overlapping sessions or a crash; a user-installed bwrap (`~/.local/bin`,
   Linuxbrew) is refused because it must be root-owned. Acceptable? (GRAFT-0133,
   GRAFT-0134; 210, 229; autopilot Needs a maintainer)

### 4. Git rails trial (GRAFT-0215, profile `git-rails`)

0. **Read aliases already saved in `.git/config` and global config at
   approval time?** Today a pre-saved `pf=push` alias with `--all --prune`
   deleted remote branches unasked (fix in flight asks on those flags for
   unknown aliases, more false positives such as `git lg -n 5`). Reading
   config would close the gap without guessing. (856–859)
0. **Remaining rails false positives**: unknown aliases with `--all`,
   `--prune`, `-d`/`-D` still ask (`git lg --all`, `git f --prune`, `git br -d`)
   because they can't be told from a push alias. Acceptable for the trial?
   Scope `GIT_CONFIG_KEY_n` prefixes to pushing subcommands like `-c`? (859)
0. **Programs git runs on the far side (860).** `push --receive-pack`/`--exec`,
   `fetch --upload-pack`, `clone -u`, `archive --exec`, `fetch-pack` and the
   `remote.X.uploadpack` key now ask afresh under git-rails. Keep `archive`
   and `fetch-pack` in this rail? Make `core.sshCommand`, `GIT_SSH_COMMAND`
   and `ext::` URLs fresh-yes rails too (today ordinary asks)?
0. **Program values and templates under git-rails (866–869).** Push config
   plus any line-given program (`core.editor`, `GIT_EDITOR`, `grep -O`…) now
   asks, and program values are judged like command lines; templates and
   xargs-fed `commit`/`merge` ask. New false positives: `git diff --name-only |
   xargs git commit -m fix`, `GIT_TEMPLATE_DIR` on any git line. Match
   programs to the commands that run them (fewer asks, harder to keep closed)?
0. **`-c include.path` on every subcommand (873).** An absolute `-c
   include.path`/`includeIf…path` now asks under git-rails even on `status`
   or `log`, because an included `core.fsmonitor` was measured pushing from
   `git status`. Keep it that broad? Narrow GRAFT-0042's `GIT_CONFIG=FILE`
   rail to `git config` only?
0. **Is the far-side program rail (AC416) meaningful?** The agent can also
   write a local bare remote's hooks directly. Cover `ext::`, `GIT_SSH`,
   `core.sshCommand` (in flight, 874–876) or document the rail as best-effort?
   874–876 covered them, plus `rebase -x`/`bisect run`/`submodule foreach`
   commands judged as command lines and `HOME`/`XDG_CONFIG_HOME` on git lines.
   Make `HOME`/`XDG_CONFIG_HOME` a rail on every profile like
   `GIT_CONFIG_GLOBAL`? Keep the everyday-ssh allowlist for `GIT_SSH_COMMAND`
   or ask on every one? Narrow `--exec-path` to fetching/pushing subcommands?
   Review-regress13 asks: should a push refspec known only at runtime
   (`git push o $(…)`) ask even without force (in flight, 885–889)? Is
   `PATH=./bin:$PATH git push` (agent-written `ssh`/`git-remote-*`) and
   `git -C ../remote.git branch -D` on a local bare remote in scope?
   885–889 decided `git push origin "$BRANCH"` asks under git-rails (the
   value could be `:x` or `+x`), and a scripted squash
   (`GIT_SEQUENCE_EDITOR="sed …" git rebase -i`) asks. Keep both, or trust
   `$(git branch --show-current)` and `sed` todo editors?
   Review-regress14: should the `git push -u origin "$(git branch
   --show-current)"` false positive count against promoting git-rails? It is
   probably the most common agent push form. The rails stay line-only: a
   second repository's config was a full bypass (fix in flight, 898–900).
   898–900 closed it for `--git-dir`/`GIT_DIR` pushes and same-line config
   writes; a bare repo's config written in an earlier call and then pushed
   with `git -C m push` or `cd m && git push` remains a known gap. Ask on every
   `git -C X push` (most multi-repo pushes would ask)?
   914–915: quoted `"$@"`/`"${A[@]}"` refspecs (they split; a force push was
   confirmed) ask again, and with `protected_push` on a runtime destination
   (`"HEAD:$B"`) asks, so every `git push origin "feature/$NAME"` asks on
   protected-push profiles. Acceptable?
1. **Should a plain push to `main` ask?** Today only with
   `git_rails_protected_push = true`. (804–806)
2. **Unnamed `--force-with-lease`.** Today it fails closed (asks). Keep? (804–806)
3. **Hook-skip variables.** Keep the `SKIP`/`HUSKY`/`LEFTHOOK` list? (804–806)
4. **Should `approvals suggest` honour these rails?** Today it doesn't know
   them. (804–806)
5. **Unknown aliases.** Today an unknown subcommand or alias carrying `-n`/`-d`,
   force/delete/no-verify flags, `+`/`:` refspecs, or named like
   push/force/verify asks. Drop `-n`/`-d` (log/branch aliases ask now)? Keep the
   name check? (838–841)
6. **More push config as rails.** Make `remote set-url --push`, `pushurl` and
   `pushDefault` rails? Ask on any `push.default` change (today only
   `matching`)? (838–841)
7. **Evaluation** is blocked on an API key; bar: fires on no listed routine
   command. (GRAFT-0215 record)

### 5. Approvals, trust and tools

1. **Workspace skills shadow the user's own skills by name** with no trust
   check (subagents have one). Should untrusted workspaces be allowed to
   override user skills? (review-tools)
2. **Should allow/ask rules apply to `task`, `tool_search` and `recall`?**
   Today only deny-by-name is enforced for them. (700–707)
3. **Type-ahead guard (GRAFT-0213, on by default, CLI only).** Add an opt-out?
   Is dropping the early line (with a notice) acceptable, rather than keeping
   it as the next chat message? Add a pty dev-dependency for an end-to-end
   test? (714–716)
4. **Should the bash tool set `pipefail`** (or report each stage's status), so
   `cargo test | tail` fails? Today only checks Oxgraft runs (`verify_command`,
   `--until`) use it. (776–778)
5. **Hidden characters.** Today U+FE00–FE0D and supplementary variation
   selectors (CJK variation sequences) are always hidden, and U+0600–0605 are
   refused. Keep both? (726–731, 750–757)
6. **`decided_by` for `--yes`.** Today `approval_resolved` says `user` when
   `--yes` answered (as documented). Add an optional field telling a person
   from the automatic yes? (264)

### 6. Agents and front matter

1. **`tools: {}`**: every tool (current) or none? (768–772)
2. **Key capitalisation.** Keys are case-sensitive, so `Tools:` or a prose
   line `* Tools: Bash` is ignored and the agent gets every tool. Fail closed
   instead? (768–772, 842–844)
3. **Renumber SPEC-0006 AC393–AC394** (front matter, filed there because
   SPEC-0005 numbers were reserved)? (800–802)

### 7. Providers, MCP and compaction

0. **GRAFT-0214 trial: `[provider] headers_command` (870–872).** Opt-in,
   user config only, list form (no shell), required `headers_providers`, TTL
   cache, one re-run on 401/403, fails closed. Questions: is requiring
   `headers_providers` right? Does it replace `api_key_command` (§7.4)? Show
   a stderr excerpt when the helper fails? Should a failing helper count as
   an `Auth` error (a fallback chain then rests the model for 6 hours)?
   Review-regress12 adds: a broken or hung helper falls back to the next
   `[provider] fallback` model (possibly an unlisted provider; nothing leaks).
   Exclude helper failures from fallback?
   890–891 adds: on Unix the helper's stdout is now a socket pair (no reader
   thread); is that acceptable? Should core's tool-output masking adopt the
   fuzzy AC155 matcher (today exact forms only)? Masking any 8 characters of
   a value can hide ordinary words that occur inside it.
   901–902 narrowed it: only credential-like headers (Authorization,
   Cookie, names with key/token/secret/auth/session/…) and values that look
   random are masked. The "looks random" rule is a guess: mask everything
   except a short list of known non-secret headers instead?
   917 did that after review-regress15 found `X-Pwd`-style credentials
   unmasked: every helper value of 8+ chars is masked unless its header is
   on a short allowlist (versions, betas, org/project, request ids, user
   agent). The allowlist may need to grow as ordinary headers turn up.
   Allow a helper in `~/bin` when the workspace is the home folder?
1. **MCP parameter-name filter.** Today MCP tools whose parameter names model
   APIs refuse are left out with a warning for every provider. Apply it only
   to Anthropic/Bedrock? (776–778, review-regress8 Q3)
2. **Refusals.** Should refused tool calls emit `tool_call`/`tool_result`
   events (today they only get error results in history)? Is a refusal that is
   shown only at stream end acceptable? (822–824, 842–844)
3. **Overflow heuristics.** A gateway `400 … read body failed` counts as a
   context overflow only when the request is ≥ 50% of the window, and a 402/429
   never does. Accept the threshold and the veto? (714–716, 750–757)
4. **GRAFT-0214 (provider headers helper).** User config only? Also an
   `api_key_command`? (776–778)
5. **Compaction.** Apply the "not smaller = failed" rule to model summaries too
   (today only to the model-free trace)? (670–677)
6. **Process reaping.** `waitid` with `WNOWAIT` is untested on macOS and
   unavailable on OpenBSD. Acceptable? (review-regress9 Q4)

### 8. ADR-blocked grafts

1. **ADR 0017 / GRAFT-0198** (model-directed context pruning; request-view
   stubs, stored history untouched): accept? Implementation also waits for
   GRAFT-0199 eval results.
2. **ADR 0019 / GRAFT-0201** (reasoning-token count on the thinking line; seam
   change: optional `Usage.reasoning_tokens`): accept?
3. **ADR 0018 / GRAFT-0189** (seen-line folding for `grep`; the first part
   shipped as `grep_symbols`): accept?
4. **ADR 0022** (event consumers skip unknown event types; 623): accept?

### 9. Grafts, evals and upstream

0. **Watch mode and pre-releases (880–884).** `--git` reported nothing
   stale though codex shipped 355 commits of 0.177 alphas, because
   `tag_pattern` matches stable tags only. Report pre-release drift too
   (codex, gemini-cli, qwen-code)? Should `git replace`/`update-ref
   refs/replace/` be git-rails history rewrites?
   Watch round 907–911 proposed GRAFT-0219 (cap every tool result in the
   loop; core can't call the tools crate's save-to-file helper: plain cut in
   core, or a seam hook?) and GRAFT-0220 (hashed session-affinity header:
   every HTTP provider, or only gateways? Bedrock signs headers).
   GRAFT-0217 (894–895) is a core correctness fix with no profile, recorded
   as `trial`: Oxgraft's own git reads ignore replacement refs. Right status,
   or keep core fixes `proposed` until decided? Also neutralise the
   deprecated grafts file (`GIT_GRAFT_FILE`)?
   GRAFT-0218 (896–897), also applied with no profile as MCP spec
   conformance: stdio servers get stdin EOF, then TERM, then KILL to the
   group, about 2 s worst case per session. Right grace? Follow-up graft for
   the LSP `shutdown`/`exit` handshake?
   903–905: on Windows the stop now always ends the server's tree after the
   grace (untested on Windows; does `taskkill /T` find children of an exited
   server whose handle is open, or is a Job Object needed?). Is exit 141 right
   on Windows, where there is no SIGPIPE?
   GRAFT-0216 (892–893): `run` output no longer panics on a nonblocking or
   closed stdout; a finished run whose reader went away exits 141 and is
   saved. Is 141 right (alternative 0)? Move `sessions`, `export`, `diff`,
   `doctor` to the same writer?
1. **Real-model smoke tests** (Anthropic, OpenAI-compatible, Ollama;
   streaming on and off) need your keys. Decided 2026-12-12: the maintainer
   runs them himself; checklist in `docs/first-real-run.md`. Every graft is still `trial`, and no
   graft is proposed for `adopted` or for `profiles/default.toml`. (Next up;
   autopilot Needs a maintainer)
2. **Upstream follow-ups.** Measure how much tool output is progress noise
   before a shell-output condensing graft (Copilot CLI)? Propose Vibe's
   approval-prompt timeout? Watch a Reasonix fork if one takes over? (Discovery
   2026-12-10)
3. **qwen-code v0.29.8** can't be read from this session (release page 403,
   repo access refused); review it by hand or grant access. (630)

### 10. Process

1. **Merge PR #4** once the real-model smoke test passes (decided
   2026-12-12: the PR #4 behaviour changes are kept).

### 11. From the 2026-12-12 work

1. **`oxgraft trust` on a new workspace.** It still refuses a workspace that
   isn't in `trusted_workspaces` (it never edits the user config), so a new
   repo needs two steps before its checks and language servers run. Should
   `oxgraft trust` add the workspace itself? (924–926)
2. **`run --until` in an untrusted workspace is refused (exit 2), not
   skipped**, so CI jobs that use `--until` in an untrusted checkout must
   trust it first (recipe in `docs/headless.md`). Keep? (925)
3. **ADR 0021 additions beyond the ADR text:** background commands mask each
   pipe (a key split across two `bash_output` calls showed in pieces), and
   core's stream masker now holds back only an ending that could start a
   secret (plain text from an abandoned streamed attempt now shows). Confirm
   or revert. Known gaps: binary bash output is saved with U+FFFD when a mask
   is set; a secret starting exactly as a result is taken while a child
   holds the pipe can show its visible part. (920–922)
4. **ADR 0020 step 2 shape:** headless `run` alone is not unattended (it
   declines asks); any `bash` allow rule, however narrow, counts; refusal
   (opt-in) is per shell command, not the whole run; the outer sandbox is a
   profile key `outer_sandbox = true`, not a sandbox id. Eval runs under
   `default` with `--yes` now emit one more `warning` event. (936–937)
5. **GRAFT-0221/0223/0224 are on with no profile**, recorded like
   0216–0218. GRAFT-0221 adds `also="CLAUDE.md"` to the instruction file tag
   (the one new piece of prompt text): keep, or put it behind a setting?
   GRAFT-0224 part 3 (a breakdown in `oxgraft doctor`) is not done. Found,
   not fixed: with streaming on, the OpenAI-compatible provider re-sends a
   400 that arrives before the stream starts as a plain request, so a
   first-turn overflow still costs two requests. (940–942)
6. **Watch-round proposals not built yet:** GRAFT-0222 (keep the newest
   turns verbatim after a model summary), 0225 (ask before a file tool edits
   a script a hook runs), 0226 (name the model in the system prompt).
   (The harnesses that moved but weren't reviewed then were all reviewed
   on 2026-12-22.) (928–935)

### 12. From the 2026-12-22 watch round

1. **A `base_url` that redirects now fails** (944): e.g. `http://` to
   `https://`; the error says to set the final URL. No preset redirects.
   Keep it strict, or allow a same-host redirect (credentials would still
   be sent to the same origin only)?
2. **`SECRET_PLACEHOLDER` moved into `oxgraft-seams`** (947): tools can't
   depend on core, so the marker constant now lives in the seam crate and
   ADR 0021 got a short amendment instead of a new ADR. Confirm, or ask for
   a separate ADR.
3. **GRAFT-0172 (hashline edits, trial):** its donor oh-my-pi dropped
   hashline as its default edit format in v19.5.0 (content-anchored
   `@@:find`/`@@:rep` instead), with no published rationale. Keep the trial,
   or mark it for re-evaluation?
4. **Cline is joining Replit:** Cline accounts and credits wind down
   (credits end 2027-01-15); the code stays open source. Keep watching it?
5. **freebuff is watched as `manual`** (no tags since May; every commit is
   a snapshot sync from a private repo). Its own agent runs shell and
   writes with no approval and no sandbox. Keep watching, or ignore?
6. **A repo `.mcp.json` server with the same name as a user server
   replaces it silently** (checked 2026-12-22: it gets none of the user
   entry's `env` or `headers`, so no secret leaks). Warn when it happens?
7. **A Git for Windows installed inside the start directory is no longer
   used for `sh.exe`** (950): the price of skipping workspace `PATH`
   entries. Acceptable?
8. **zsh coverage** (945): `disable -r`, `zmodload` and global aliases are
   still not modelled; the rails read `=rm` as `rm` in bash too (asks).

**Answered since asked** (dropped from the list):
- 2026-12-12, maintainer: accept ADR 0020 option B, C as the fallback
  (was 1.1; steps 1–2 built in 936–937).
- 2026-12-12, maintainer: accept ADR 0021 (was 1.2; built in 920–922).
- 2026-12-12, maintainer: repo-controlled checks stop running in untrusted
  workspaces, fail closed (was 1.3; built in 924–926).
- 2026-12-12, maintainer: keep the PR #4 behaviour changes, merge after the
  smoke test (was 10.1).
- Non-UTF-8 workspace paths in the sandbox: refused up front (734–738).
- Mixed list/map `tools:` blocks: fail closed, the agent gets no tools
  (800–802; test `mixed` in `crates/oxgraft-cli/src/agents.rs`).
- Monorepo selector options as data: yes, package selectors are data (815–821).
- Add golangci-lint/staticcheck to the collector list: done, with
  govulncheck (830–837).
- A file the agent writes while a hook runs taken as hook output: tightened,
  only declared outputs are adopted (830–837).
- A prose line mentioning "tool" gave no tools: such lines now keep the
  agent's tools unless their key is exactly `tools` (842–844).
- Rails follow-up "make `mv` and `rsync --delete` with outside paths verbs":
  done (462–472).
- Autopilot log "Open" notes: untrusted `context_window`/`max_session_tokens`
  can only tighten budgets (569–576); `/commit` on a FIFO `.gitattributes` is
  refused up front (588).

## Detailed history (PR #4)

**Needs the maintainer** (also in `learning/autopilot.md`): behaviour changes
to review in PR #4: a pre_tool hook's stdout is now read: JSON with
`decision: "deny"`/`"block"` or an unknown decision blocks the call, `"ask"`
prompts a person (0184); the live thinking line (0180) is on by default on a
terminal (`thinking_indicator = false` turns it off; nothing changes off a
terminal or with `--json`); `/commit` no longer runs the repo's commit hooks (0125);
MCP tools whose names needed sanitising get a hash suffix, so old rules for
them stop matching (0120); stdio MCP servers no longer inherit the whole
environment, so list extra variables in `env_vars` (0135); a trusted workspace
whose hooks/MCP/rules change becomes untrusted until `oxgraft trust` (0118);
globs containing `..` are refused (0114); `--yes` declines risk-rail shell
commands (`--yes-risky` opts in, 0149); `approval_resolved` is now emitted for
calls allowed without asking, with `decided_by` (0158); on Linux the
sandbox refuses commands when a protected name is a symlink (e.g.
`CLAUDE.md -> AGENTS.md`; make it a file containing `@AGENTS.md`, 248); a
file named `.git` (as in a git worktree) is now a protected path, so writing it
asks first (0176); checks Oxgraft runs (`verify_command`, `--until`, finish
check) use `set -o pipefail` where `sh` supports it, so a SIGPIPE-killed stage
(`cmd | grep -q x`) now fails the check; dash as `sh` only warns (0193); risk rails now also catch destructive
commands by target (`find -delete`, `shred`, `truncate`, `git clean -x`,
`chmod -R`, `rm -r` without `-f` on home, root, `..`, absolute paths, the
whole workspace or broad globs), so the default asks more often and `--yes`
refuses them; an absolute path under the workspace root counts as inside (376). After a
review (373–378) the rails also catch command substitutions (`rm -r
$(echo ~)`), `xargs`/`parallel`-fed deletes (`find . -name '*.o' | xargs rm`
now asks once), broad globs like `a*`, and a variable command word reaching
home, root or `..` (`"$EDITOR" ~/x` and `$CARGO … ../x` now ask, and
`--yes` refuses them) (0190). A further review (382–386) closed `cd` behind
shell keywords, braces, `eval` or `time`, and `${HOME…}` operators.
Fixes 387–396 add pipe-to-shell, same-line variables, unknown runners
(`ssh host 'rm -r ~/x'` and `docker run img rm -r /data` now ask) and
follow `cd` inside the workspace (fewer asks). New default-on trials:
`pkill`/`killall`/`kill -1`/`kill $(pgrep …)` ask and `--yes` refuses them
(0195); skills, commands and agents are read only from small regular files
and skips are named in doctor and at startup (0194); grep says when it
skipped files and bash names the signal that killed a command (0196).

**Opt-in trials waiting for real-model evaluation** (all off by default):
`pin_system_prompt` (0160), `defer_mcp_tools` (0167), `compact_at` (0168), `recall` (0169), `memory` (0170), `parallel_reads` (0173), `diagnostics_after_edit` (0175), `sandbox_network` (0174, ADR 0013), `writing_subagents` (0176, `oxgraft worktree list|apply|discard`), `sandbox_expansion` (0178, ADR 0015), `finish_checklist` (0179), `read_images` (0181, ADR 0016), `report_changed_files` (0185), Bedrock AWS profiles (0186), Vertex ADC (0187), `wrap_up_on_limit` (0191), `stale_results_stop` (0192), `grep_symbols` (0189; seen-line folding proposed in ADR 0018), `turn_meter` (0197, with `price`), `[provider] fallback` (0200), fork keeps the pinned prompt (0202, with `pin_system_prompt`), small MCP catalogs eager under `defer_mcp_tools` (0203, `defer_mcp_tools_eager_bytes`), `argument_repair` (0204), `scratchpad` (0205; bash only, file tools stay in the workspace),
`verify_gate` (0162), `run --rubric` (0163), profiles `trace-compaction` /
`summary-fallback` (0159), `hashline` (0172), `lean-context` (0111/0155), `minimal` (0199: profile `tools` allowlist and `system_prompt` override; tests Freehand's minimal-scaffolding claim). Interactive additions:
`[e]dit` a command at the approval prompt (0161), `oxgraft approvals suggest`
(0164).
New trials (595–598, opt-in except as noted): GRAFT-0206 already-applied
hint on failed edits and GRAFT-0207 typographic punctuation as the last edit
matching tier (both always on in the edit tool and edit formats: they only
change failure messages or apply a unique match that failed before);
GRAFT-0209 `compaction_file_lists`; GRAFT-0208 `restore --only-agent`.
Need an eval before any default change.
Checkpoints (613–614): a checkpoint saved before 567 that holds a submodule
as a gitlink now restores every other path and names the submodule dirs as
NOT restored (it used to fail); nested repos are stat-cached between snapshots.
Providers (615–622): a reply cut off by the context window or `length` no
longer runs its tool calls (OpenAI `content_filter` + calls now stops as a
refusal); in-stream provider errors carry their HTTP status, so they retry and
move fallback chains (an in-stream 413 is a context overflow); one SSE line is
capped at 16 MiB; stream error messages are cut to 500 characters.
Checkpoint security (624–628): a nested-repo path starting with `"` could make a
snapshot read any file outside the workspace (since 567; fixed); nested names
with CR/LF are no longer checkpointed; rule files are read no-follow, capped at 1 MiB.
NUL-separated checkpoint git output is no longer trimmed (629).
Upstream: freehand v0.1.5 reviewed (630, GRAFT-0210 proposed). qwen-code
v0.29.8 is NOT reviewed: this session can't read QwenLM/qwen-code (release
page 403, repo access refused); `last_reviewed` stays v0.29.7.
GRAFT-0210 trial (631–632): checkpoint snapshots/restores hold a lock on the
checkpoint repo and clear stale git `*.lock` files (a timeout kill used to
leave `index.lock` and break checkpoints for every later run); a failed
checkpoint is retried, and checkpoints switch off only after 3 in a row. An
oxgraft older than this, or a hand-run git in that repo, doesn't take the lock.
Tools (640–642): `write`/`edit` open files beneath a workspace handle without
following links (a sandboxed background command swapping a parent dir for a
link could redirect a write outside the workspace or into `.git/hooks`); a
write through a link into a protected path is refused even if approved; file
tools never block on a FIFO. Windows has a residual swap-and-swap-back window
(SPEC-0002 AC107). The hashline edit wrapper no longer blocks on one either (650).
Tools (645–649): git config from the environment no longer breaks git in
`bash` (the set is kept whole, or hidden whole if an entry may hold a
credential); every bash command runs in its own process group and is killed
whole; `apply_patch` refuses an insertion whose anchor names several lines.
CLI sessions (655–657): a session file with a checkpoint `commit` that isn't a
40/64-hex id, an `id` that isn't its plain file name, or a non-plain
`forked_from` is refused (a planted `--output=` commit used to make `oxgraft
diff` write any file); checkpoint diffs pass `--end-of-options`, so `diff` and
`checkpoints` now need git 2.24+.
CLI behaviour changes (660–664), for the maintainer to confirm: a repo's
`.oxgraft/config.toml` in an untrusted workspace can no longer turn off
`verify_gate`/`stale_results_stop` or turn on `wrap_up_on_limit`, `read_images`,
`thinking`, or raise `effort` (each ignored key is named in a notice; AC78
classifies every key); "always" at a risky/memory/hook prompt is re-asked;
bad numeric `OXGRAFT_*` env values are usage errors (exit 2).
Sandbox (680–686), behaviour changes for the maintainer: bwrap runs with
`--cap-drop ALL` and `--new-session` (bubblewrap < 0.3 refused); a workspace
that is or holds `$HOME` refuses sandboxed commands; husky/`core.hooksPath`
dirs and nested repos' `.git` are read-only inside the sandbox (`npx husky init`
in the sandbox fails); only AF_INET/AF_INET6/AF_NETLINK sockets; each sandboxed
command walks the workspace first (refused above 200,000 entries or 64 nested
repos). macOS Seatbelt `/dev/tty` and Mach-service exposure is unconfirmed and
unfixed (ADR 0020 known gaps). Follow-ups (692–699): as root the sandbox keeps
CAP_CHOWN/DAC_OVERRIDE/FOWNER so docker-mounted checkouts stay writable; the
nested-repo walk is cached with a 20 s budget (no entry caps); nested work trees
can't be renamed inside the sandbox. 710–711 close the `[include]` gap: config
files the workspace's repos read or include (any `includeIf` condition) are
read-only in the sandbox, a missing one as an empty placeholder file; a
symlink on the way, a broken config or >10 levels / >64 files refuses the
sandbox (SPEC-0006 AC355–AC359). Maintainer questions on the Mac git stub,
symlinked include targets and placeholders (see Decisions).
Hook pinning after review-regress4 (726–731): hook commands are read as `sh`
reads them (quotes, `$OXGRAFT_WORKSPACE`, leading `cd`, wrappers, interpreter
options, `sh -c`, here-docs), bare programs are pinned at every `PATH` place
up to the one that holds them (so `npm install` into a workspace `PATH` dir
refuses that hook until restart), unreadable hook commands are named at start
and not run where the workspace is untrusted or sandboxed, a writing subagent's
hooks see the parent workspace, and a pinned file written while a hook runs
fails it loudly (detected, not prevented). Worktree patches use `-U3`; notes and
rails share one hidden-character rule (family emoji allowed in notes; selector
runs hidden in commands); named agents: empty/null `tools:` means all, OpenCode
maps honoured. Questions (see Decisions).
Config-include lookup after review-regress4 (734–738): include paths resolve as
the kernel does (a missing directory a `..` steps out of gets a read-only
placeholder; an existing one is pinned), lookups are cached per file (warm
1.8 ms for 1 repo, ~3 ms for 21; was 11–89 ms), no git runs inside a repo,
`core.hooksPath` is taken from every included file whatever its condition,
directory includes are skipped, refusal messages name the file and key, and
non-UTF-8 protected paths refuse the sandbox. Questions (see Decisions).
Windows hook paths (740–741): Git Bash drive paths (`/c/x`) and verbatim
`\\?\C:\...` workspace paths map to the real file; other driveless roots
(`/usr`, `/opt`, `/bin/sh`) are reported unreadable, so on Windows a hook
written as `/usr/bin/env ...` or `/bin/sh ./x.sh` is refused where the workspace
is untrusted or sandboxed (write `env`/`sh` by name). Untested on Windows.
Review-regress5 fixes 742–745 (hooks, agents, prompt): hook scripts behind a
workspace symlink are pinned (path as written, resolved, or any link on the
way inside a root); absent piped scripts are pinned as absent; `trap`, `find
-exec`, `coproc` and `function` bodies are read; non-file stdin to a shell,
`<(…)` scripts and injection variables (`NODE_OPTIONS`, `PYTHONPATH`, …) are
unreadable; under strict mode (untrusted or sandboxed) an unknown program given
a workspace file path refuses the hook (formatters/linters on a built-in list
still run: `cargo fmt`, `prettier --write .`, `ruff check src/`, `npm test`);
a sandbox expansion that would make an unpinned hook file writable is refused;
named-agent `tools:` compact and commented lists read correctly (fail closed
otherwise); the approval `[e]dit` prompt has the type-ahead guard. Questions
(see Decisions). MCP and language-server
`PATH` filtering and program lookup use the same link-aware rule (758).
Hook pinning, design note (review-regress6, fixes 760–773 in flight): three
reviews in a row found shell forms the hook scanner reported clean although
they run a workspace file (unsplit `$CMD`, substitutions inside `${…}`, `${x:=…}`,
aliases, bash arithmetic). Strict mode is now an allowlist (760–763): a hook
runs only if every construct in it is modelled (SPEC-0005 AC136 lists them);
anything else is refused (aliases, functions, `trap`, arrays, `eval`/`read`-set
variables, text arithmetic, most `git -c` keys, awk `system`, `rg --pre` and
more; see docs/usage.md). Put hook logic in a script and call `sh ./x.sh`.
On Windows without Git Bash, hooks run through PowerShell and strict mode now
refuses them (774, AC148); `OXGRAFT_SHELL` is still trusted as POSIX. Static
shell analysis can't be complete, so the stronger fix is still the maintainer
question above: run hooks from the hashed bytes (private copy) and/or put hooks
themselves in the sandbox. Open: which `/bin/sh` is the threat model (see Decisions).
Review-regress7 (of 758–772) found the allowlist covers shell syntax only: 8
serious holes (dash vs bash readings of `${x:-'}` / `$'…'` / here-doc `\`-newline,
shell-set variables such as `$OLDPWD`/`$_` read from Oxgraft's env, `{fd}<`,
`xargs -I`, git options that run programs (`grep -O`, `--upload-pack`, `GIT_DIR`,
`-C`), `jobs -x`), fixes in flight (790–802). Questions (see Decisions).
Review-regress7 fixes 790–794: strict mode now refuses `'` inside a
double-quoted `${…}`, `$'…'`/`$"…"`, shell-set variables (`$OLDPWD`, `$_`,
`$BASH_REMATCH`, `$LINENO`, …), `{fd}<` redirections, here-doc lines ending in
`\`, `jobs -x`, `complete`, empty script words, quoted or expanded builtin
names, and expansions nested 32+ deep. Questions (see Decisions).
Review-regress7 fixes 795–799: strict mode refuses `xargs -I` replace words
as programs/scripts, git is an allowlist of ~85 subcommands with options that
run programs (`grep -O`, `--upload-pack`, `--exec`, `rebase -x`, remote
helpers), `--git-dir`/`--work-tree`/`GIT_*` assignments, and git run below a
writable root's top (`cd sub && git …`) refused; a workspace directory given
to an unknown program refuses (test collectors such as `pytest`, `go test`
excepted); glued `-s./x`, `@file` and bare words that later become files are
pinned; `unset PATH` searches the cwd. Questions (see Decisions).
Discovery (2026-12-10): Mistral Vibe (Apache-2.0, adapt) and GitHub Copilot
CLI (closed, reference) are now watched (34 harnesses); DeepSeek-Reasonix
(unmaintained), grok-cli (inactive), OpenCLI and AionUi (not harnesses) ignored.
GRAFT-0215 proposed: always ask before force-pushes, remote branch deletes and
`--no-verify` (today a `git push*` allow rule lets `git push --force origin
main` through); now a trial strategy `git_history_rails`, profile `git-rails`
(804–806; `--yes` refuses these, `--yes-risky` approves). A plain push to
main asks only with `git_rails_protected_push = true`. Next:
evaluate on eval transcripts (bar: fires on no listed routine command).
Questions (see Decisions). (The watcher's `--discover`
search returns HTTP 401 here; `gh api search/repositories` works.)
Review-regress8 (of 774–802): 6 serious (`xargs git` reading options from
input, abbreviated git options such as `--upload=`, branch-local assignments
taken as always run, hook-set `HOME` pointing git/python at workspace config,
`git config K V --get`, collector exception covering `npx -p ./evil`), two
startup panics (`mytool -é`, `xargs -I`); fixes in flight (810–824). Questions
(see Decisions).
Review-regress8 fixes 810–814 (git): `xargs git` with no literal subcommand,
abbreviated long options (`--upload=`, `--templ=`) and short clusters
(`-qnu./p`) refused; `git config K V --get` is a write; legacy reads (`git
config user.email`), `fetch -u` and output-only `-c` keys allowed; strict mode
refuses git when PATH holds an agent-writable directory (gpg, ssh, credential
helpers). AC155 now states that protected config can name workspace files
(husky `.husky/_` stubs, filters). Questions (see Decisions).
Review-regress8 fixes 815–821 (scanner): no panics on non-ASCII options or a
bare `xargs -I`; branches, loops, pipelines and `&` keep their own variables
and `PATH` (joined where they meet; a variable that differs becomes unknown,
`PATH` keeps every possibility, also for git's PATH check); hook-set `HOME`/
`XDG_*` refused; the test-collector exception covers only words after the
collector, and package selectors (`pnpm --filter`, `npm -w`, `cargo -p`,
`cypress --spec`) are data; `.`/`./...` count as directories for unknown
programs; files the hook itself made (`go build -o app`, `make tags`) are
pinned by content after the run; caps on cwd/PATH alternatives (16) and value
length (64 KiB). Questions (see Decisions).
Review-regress8 fixes 822–824: an OpenAI refusal wins over `length`, and tool
calls in a refused reply get error results so history stays valid; the MCP
watcher stops an exited server's group before reaping it (no pid reuse race);
agent front matter reads prose continuation lines (bullets, quotes, `...`) but
still refuses anything that could change `tools`. Questions (see Decisions).
Review-regress9 (of 803–824): 2 serious, both older than this branch (`time`
treated as a wrapper so `time HOME=. git status` slips through; PATH not reset
after `. .venv/bin/activate`), new gaps in the git rails trial (push config via
`-c remote.origin.push=+HEAD:main`, `remote.*.mirror`, saved aliases with
`-f`), front matter alias names (`*k: [Read]`); fixes in flight (830–844).
Questions (see Decisions).
Review-regress9 fixes 830–837 (scanner): `time` is a reserved prefix (an
assignment after it is refused); wrapper programs (`nohup`, `env`, `timeout`)
are looked up on PATH; after `.`/`source` a bare program lookup is refused in
strict mode, so `. .venv/bin/activate && pytest` is now refused; `coproc` is a
subshell; more load variables (`PYTHONUSERBASE`, `PERL5DB`, `LUA_*`,
`CLASSPATH`, `GEM_*`, `GIT_EXEC_PATH`, …) refused; golangci-lint/staticcheck/
govulncheck take `./...`; only declared outputs (`-o`, `--output`, make
targets) are adopted as hook output; scans stay fast (HashSet dedupe, 1024
variable cap). Questions (see Decisions).
Review-regress9 fixes 838–841 (git rails trial): push config via `-c`,
`--config-env`, `GIT_CONFIG_*` and `git config` writes (`remote.*.push`,
`remote.*.mirror`, `receivepack`, `push.default=matching`), `remote add
--mirror`, unknown subcommands/aliases carrying force/delete/no-verify flags or
`+`/`:` refspecs (or named like push/force/verify), alias depth limit,
`send-pack`/`http-push`, and per-subcommand `--no-verify` abbreviations now ask.
Questions (see Decisions).
Review-regress9 fixes 842–844: a streamed OpenAI refusal is saved exactly as
shown (the part that starts first streams; the other is shown at the end);
front-matter alias names are compared as every YAML reader would read them
(`*k: [Read]` refused), and prose lines that mention "tool" keep the agent's
tools unless their key is exactly `tools`. Questions (see Decisions).
Upstream triage (776–778, watcher 23:24): OpenAI structured refusals end the
turn as a refusal (opencode v2.5.1); stdio MCP servers run in their own process
group and are stopped with their helpers; MCP tools whose parameter names model
APIs refuse are left out with a warning (pi v1.9.0); GRAFT-0214 (provider
headers helper, after claude-code v2.1.341) proposed. Questions (see Decisions).
Review-regress7 fixes 800–802: agent/command front matter after a BOM is read,
and front matter that can't be read exactly gives the agent no tools (filed as
SPEC-0006 AC393–394 because SPEC-0005 numbers were reserved); a
relative `XDG_CONFIG_HOME` now refuses sandboxed commands when credentials are
hidden. Questions (see Decisions).
Review-regress6 fixes 768–772: under Seatbelt, directories above a hidden
store in a temp dir or writable root can't be renamed; `~/.config/git/
credentials`, `$XDG_CONFIG_HOME/git/credentials`, `AZURE_CONFIG_DIR` and `NETRC`
stores are hidden; a relative `XDG_CONFIG_HOME` is ignored; `.env` directories
are allowed again under Seatbelt via a `vnode-type DIRECTORY` allowance
(untested on a Mac); named-agent `tools:` reads quoted keys and flow maps and
fails closed on anything unparsable; keycap emoji are no longer "hidden".
Questions (see Decisions).
Review-regress5 fixes 750–757 (sandbox and text): with credential hiding on,
Seatbelt also denies writes to `.env` names and hidden stores (so `mv .env x`
and creating a `.env` fail; hard links made in the session are still not
denied), bwrap and Seatbelt share one secret-name rule (case-insensitive),
stores moved by `XDG_CONFIG_HOME`/`KUBECONFIG`/`GNUPGHOME`/`DOCKER_CONFIG`/
`AWS_*_FILE`/`GH_CONFIG_DIR`/`CLOUDSDK_CONFIG` are hidden, a looping `.env`
link is skipped, and a hidden file fails to open ("Permission denied") rather
than reading empty. Hidden characters are judged by Default_Ignorable + Cf
(ZWJ only between pictographs; U+0600–0605 now refused). A `400 … read body
failed` is an overflow only when the request is ≥ 50% of the context window.
Questions (see Decisions).
Triage follow-ups (714–716), behaviour changes: `bash_output` holds back a
split UTF-8 character until the next poll; a gateway `400 … read body failed`
compacts and retries once, and a 402/429 never counts as a context overflow;
at a terminal, input typed before an approval prompt is flushed and any line
within 750 ms of the prompt is ignored and asked again (GRAFT-0213 trial, on
by default, CLI only; Windows has the time window only). Questions
(see Decisions).
Trials 720–721, both off by default: `sandbox_hide_credentials = true` hides
`~/.ssh`, `~/.aws`, `~/.gnupg`, cloud/kube/gh CLI config, `~/.netrc`,
`~/.git-credentials`, `~/.docker/config.json` and workspace `.env*` (not
templates) from sandboxed commands (GRAFT-0212; bwrap verified, Seatbelt
untested); `stop_leftovers = true` stops what a chat's foreground commands left
running in their process group when the chat ends (GRAFT-0211; Unix; `setsid`
escapes; Windows not covered). Questions (see Decisions).
Extensions (700–707), behaviour changes for the maintainer: writing subagents
run no `verify_command`, and their hooks start in the parent workspace without
secrets; hook scripts in the workspace, temp dir or sandbox-writable roots are
pinned by SHA-256 at start-up, so a changed script stops its hook for the rest
of the session (a matching pre_tool hook then blocks every matching call);
hooks with no `tools` filter now fire for `task`, `tool_search` and `recall`,
and `--deny-tool` hides those tools; `session_end` fires once; agent files
listing Edit/Write/Bash give exactly those tools, and a list of only unknown
names gives none; memory notes with variation selectors are refused;
`{"decision": null}` means no decision. Questions (see Decisions).
Compaction (670–677): with `trace_compaction` the task appears once; a model-free
trace that wouldn't shrink the history is not used; an overflow from the newest
tool results is recovered by cutting results in the summary request only;
`/compact` restates the latest task (`Session.latest_task`, new optional field).
The "not smaller = failed" rule is not applied to model summaries (see Decisions).
Maintainer question (review-tools): workspace skills can shadow the user's own
skills by name with no trust check (subagents have one). Not changed; decide
whether untrusted workspaces may override user skills.
Proposed and waiting for the maintainer: ADR 0017 (model-directed context
pruning, GRAFT-0198; request-view stubs, stored history untouched), ADR 0018,
ADR 0019 (reasoning-token count, GRAFT-0201; optional `Usage.reasoning_tokens`),
ADR 0022 (event consumers skip unknown event types; 623), ADR 0020 (the OS sandbox as the safety boundary with advisory shell rails;
answers the "target rails vs indirection" design question under Known problems),
ADR 0021 (tools mask known secrets before they cut or save output: a
`SecretMask` seam on `ToolContext`; until then a secret that straddles a
tool's truncation point can reach the model partly unmasked, and saved full
outputs under `.oxgraft/outputs/` are unmasked).
Also for the maintainer (planted-workspace fixes 577–584): in an untrusted
workspace the user's own hooks and MCP servers start in a private empty
per-run directory with a filtered PATH (hooks get `OXGRAFT_WORKSPACE`; a
formatter hook needs `cd "$OXGRAFT_WORKSPACE"`); MCP servers given relative
paths are refused; `cwd = "workspace"` in the user config opts an entry back
in (607–609). `verify_command` still runs in the
workspace by design; turning it off in untrusted workspaces is the
fail-closed option if wanted. The same holds for `finish_check`, and a
user-configured language server runs the repository's build scripts once a
`diagnostics` call is approved (review-planted2, not changed).

**Docs:** `docs/README.md` is the entry point: getting started, a no-key
tutorial with the `mock:` model, six concept pages with Mermaid diagrams
(how it works, safety, sessions/undo, configuration, subagents, seams), and
a headless reference. Diagrams were checked against the code; the docs site
renders them (`pnpm site:dev`) and so does GitHub.

## Current milestone

**M3 (grafts) done; M4 (evidence) in progress**: the offline eval runner landed in PR #4 (`pnpm eval:smoke`); real-model runs need the maintainer's key. See `ROADMAP.md`.

## Works now (verified by tests; CI on Linux, macOS, Windows)

- **Any model**: Anthropic native Messages API (raw HTTP, prompt caching, refusal
  fallbacks, thinking blocks preserved), 10 OpenAI-compatible presets, `mock:`.
  **Streaming** (SSE) for both, with `text_delta` events; retries with backoff
  and `retry-after`. `auto` profile picks the edit format by model family.
  Adaptive thinking on supporting Claude models; aliases `opus`/`sonnet`/
  `haiku`/`fable`; 32k compaction window by default for Ollama and LM Studio.
- **Tools**: read, write, edit (4 formats, old/new_string, batched `edits`), ls,
  glob, grep, `map` (ranked repo outline), bash (POSIX sh, Git Bash or PowerShell
  on Windows), todo, web_fetch, skill, MCP (stdio), read-only `task` subagent.
  MCP over Streamable HTTP; `@file` mentions; grep `context`; long shell
  output saved in full to `.oxgraft/outputs/`.
- **Safety**: workspace path confinement (symlinks included); deny-wins rules with
  per-part shell checks, justifications and self-testing `match`/`not_match`
  examples; **risk rails** (pipe-to-shell, `rm -rf`, raw disk, mkfs, sudo always
  ask, even after "always"); protected paths; approval modes
  (`--mode read-only|suggest|auto-edit|full-auto`); `inert_reads` strategy
  (`fewer-prompts` profile); OS sandbox profile (fails closed); fail-closed
  pre_tool hooks; trusted-workspace gate for hooks, MCP, rules, model, profile,
  approval mode, verify_command and the repo's own `profiles/`; `@imports`
  confined to the workspace; web/MCP output fenced as `<untrusted>`.
  "always" scoped to the command prefix (bash) or host (web_fetch); web_fetch
  refuses cloud-metadata and link-local destinations on every redirect hop.
- **Recovery**: per-turn **checkpoints** in a private repo under the user data dir (captures
  shell changes; never touches the user's `.git`), `oxgraft checkpoints`,
  `oxgraft restore N` (undoable), change summary after each run, `oxgraft undo`.
- **Stability**: loop guard, mistake breaker, malformed tool calls re-asked out of
  history, max turns, token budget, per-turn call cap, size caps, max_tokens
  handling, compaction, Ctrl-C, crash-safe sessions with repair, fuzz-tested
  strategies, verify_command loop, `run --until <check>`.
- **CLI**: chat, run (`--json`, `--resume`, `--fork ID@N`, `--until`), init,
  doctor (`--live` sends a real reply and a tool call), sessions, checkpoints,
  restore, undo, models, strategies, profile. Custom commands
  (`.agents/commands/*.md`), chat `!command`, `--plan`, `--append-system-prompt`
  and `instructions`, `export` (Markdown), `prune`, `user_prompt`/`stop` hooks,
  `files_changed` event, todo reminder, failure hints, `run --quiet` and
  `--output-last-message`, `sessions --json`, `stats`, bell after long tasks;
  in chat `/compact`, `/mode`, `/model`, `/init`, multi-line `"""` input,
  decline-with-guidance at approval prompts, diff-style edit previews;
  `subagent_model`, `verify_command = "auto"`, whitespace-tolerant `old_string`.
  `run --worktree`, `--output-schema`, `--allow-tool`/`--deny-tool`,
  `--ephemeral`; chat `/diff`, `/commit`, `/resume`, `/export`, `/cost`, `/agents`;
  background shell commands with `bash_output` (filter, stop; never outlive
  Oxgraft); named subagents from `.agents/agents` / `.claude/agents`;
  `AGENTS.local.md` / `CLAUDE.local.md`; JSON/TOML syntax notes after edits;
  `read` on a directory lists it; `doctor` reports named agents.
- **Learning**: all 26 watched harnesses reviewed at their latest tags on
  2026-12-08 (Roo Code and Continue are archived; Warp is `manual`); `pnpm watch` supports `tag_pattern`, `--git` and `--discover`;
  135+ graft records; specs SPEC-0001..0006; ADRs 0001–0016 and 0018 (proposed).
- **Since 156 (PR #4)**: context seam consulted (`lean-context` trial profile
  prunes old tool output, ADR 0008); overflow → compact and retry once;
  compaction thrash breaker; stalled streams retried once with a lifetime cap;
  output budget raised once after reasoning-only cut-offs; bounded streamed
  bash output; approval prompts escape hidden characters; rules see through
  shell wrappers; `.env.*` denied (templates allowed); case-insensitive path
  rules on macOS/Windows; workspace trust fingerprint + `oxgraft trust`;
  sandbox keeps `.git`/agent config read-only and uses only a trusted `bwrap`,
  and the model is told the sandbox's limits; hardened git calls; session
  lock; MCP env allowlist, unique names, HTTP session renewal; edit keeps
  mixed line endings and refuses non-UTF-8; subagents pinned fail-closed.

## Not verified

- **Two independent reviews of iterations 126–145 found 14 problems; all are
  fixed** (136–139, 146–151). The serious ones: secret scrubbing could be read
  around through `/proc` during verify; background commands could outlive
  Oxgraft (double Ctrl-C, `server &`, Windows process trees); `--ephemeral`
  still wrote undo backups; a symlinked nested `AGENTS.md` could pull an outside
  file into the prompt; `/commit` staged stray untracked files such as `.env`.
- **A third independent review (iterations 103–116) found 8 problems; all are
  fixed** (117–118): subagent compaction used the main model, `/model` kept
  stale state, `stats` booked tokens to the wrong model, approval answers like
  "okay" were read as a decline.
- goose v1.61.0 and Claude Code v2.1.332 were reviewed from their release notes
  (iterations 122–125): empty/thinking-only replies, terminal control codes,
  named pipes and huge hook output are now handled.
- **A second independent review (iterations 77–97) found 12 problems;
  all are fixed** (iterations 98–101). The serious ones: URL hosts were parsed
  differently from the HTTP client (`https://evil.com\@docs.rs/`), which could
  bypass the metadata guard and per-host "always"; "always" for a harmless bash
  command also covered redirections and `<(…)`; custom commands and saved output
  followed planted symlinks; `@.env` ignored the deny rule.
- **An independent review of iterations 53–72 found 9 problems; all are fixed**
  (iterations 73–76), including two security holes: a checkpoint repo planted
  by a cloned repository could run code, and the risk rails missed commands
  that weren't first in their part (`xargs rm -rf`, `if …; then rm -rf ~`).
- CI is green on Linux, macOS and Windows for iterations 53–76 (run 45551308549).
  Its first run caught a path-spelling bug in the checkpoint "never inside the
  workspace" check (macOS `/private/var`, Windows short names), now fixed.
- **No real model has been called.** Providers are tested against a local fake
  HTTP server (including SSE streams) and the mock. First human task:
  `oxgraft doctor`, then `oxgraft run "summarise this repo"` with a real key and
  with Ollama. Streaming against real servers is the riskiest untested path;
  `OXGRAFT_STREAM=0` turns it off.
- OpenAI-compatible streaming sends `stream_options.include_usage` only for
  openai, openrouter and deepseek; others may report zero tokens when streaming.
- Release workflow never run (no tag pushed). Packages not published.
- No comparative evaluation: every graft is `trial`. The `auto` profile is a trial default.
- macOS Seatbelt profile is exercised only by CI's test, not by a human.
- `sandbox_network` (0174): the macOS path has never run (no Mac in the dev
  container; CI covers only its unit tests). SOCKS, git over ssh and programs
  that ignore proxy variables still get no network; language servers get no
  network. A listed host on a shared CDN lets HTTPS reach other sites there
  (SNI; ADR 0013). Sandboxed commands can't use host unix sockets (docker,
  ssh/gpg agents; fix 286), and the Linux sandbox is refused on CPUs other
  than x86_64, aarch64 and riscv64.

## Next up

1. Real-model smoke tests (Anthropic, OpenAI-compatible, Ollama), streaming on and off.
2. agentic-arena adapter for `oxgraft run --json`, then evaluate edit formats
   (GRAFT-0001/0015/0024/0038) and `fewer-prompts` vs default.
3. Prompt-cache misses are now reported with their cause (GRAFT-0188, `cache_miss`
   event; reporting only). Its tests show the unpinned system prompt (git
   status, AGENTS.md) makes every changed-workspace chat turn a harness-caused
   miss and `pin_system_prompt` (0160) avoids it: measure with a real model
   before changing the default.
4. ROADMAP backlog is done as trials. Image input (GRAFT-0177, ADR 0014)
   needs a real vision-model check; sandbox expansion on denial (GRAFT-0178,
   ADR 0015) needs a hands-on check of the prompt. Bedrock and Vertex
   (GRAFT-0182/0183) need a check against real accounts. Bedrock now also reads AWS
   profile static keys (0186) and Vertex `authorized_user` Application
   Default Credentials (0187); SSO, roles, `credential_process` and service
   accounts are refused with an export hint. A reasoning-token count on the
   thinking line is proposed in ADR 0019 (GRAFT-0201).

## Known problems

- **Design question: target rails (GRAFT-0190) vs indirection.** An
  adversarial probe of ~630 command lines found the parse-based rails
  converged on direct `rm`/`find`/`cd` forms but not on indirection
  (pipe-to-shell, commands in variables, unknown runners like `uv run`).
  Fixes 387–396 close those, but forms still escape by construction:
  encoded code (`base64 -d | sh`), code written to a file then run,
  interpreters (`perl -e 'system(...)'`, `python3 -c`), `for`/`read`/
  function arguments, `${x:-…}`, redirections (`: > ~/.bashrc`), `mv`,
  `rsync --delete`. Proposed as ADR 0020 (`docs/adr/0020-os-sandbox-is-the-safety-boundary.md`). Recommendation for the maintainer: treat the rails as
  an advisory question layer and rely on the OS sandbox (write-protected
  home and root outside the workspace) as the safety boundary, rather
  than growing the parser further. (Review of 417–439 agreed: each round finds narrower
  problems, but added modelling precision creates new ones; later fixes
  prefer coarse fail-closed rules.) (Fixes 462–472 for the review of 440–461 added more coarse rules: unknown IFS, aliases, forwarding functions, globs as runner programs, option-named commands, and `mv`/`rsync --delete`/`tar --remove-files` outside the workspace are now rails; interpreters and overwrites without a later delete remain out of scope. Fixes 474–483 for the review of 460–491 closed an IFS ask→allow regression and relaxed over-asking on `src/*` globs and `[$(date)]` logging.) Cheap follow-ups if wanted: judge
  output redirection outside the workspace as an overwrite; make `mv` and
  `rsync --delete` with outside paths verbs. Side effects of 387–396:
  unknown tools with a quoted destructive command (`ssh host 'rm -r ~/x'`,
  `docker run img rm -r /data`) now ask; `cd` into a symlinked subdir is
  judged by name. Review of 387–399 fixed a panic (`FOO=1 > out.txt` under
an allow rule), exponential expansion (27 s on a 138-char line), and `cd`/
variable tracking that ignored subshells, `||`, failed `cd`s and `unset`
(400–411); `cargo test skill` no longer asks; container `exec` paths are
not host targets; the bash tool drops an inherited `CDPATH`.

- **Review of iterations 352–358** found one serious regression from the
  new process groups (Ctrl-C waited out a check's timeout while a
  background child held its output) and three correctness problems; all
  fixed (359–363). Checks and hooks now start through a `/bin/sh` launcher
  that keeps the group id reserved, get no terminal (stdin `/dev/null`,
  `GIT_TERMINAL_PROMPT=0`, a new session via `setsid` where installed), and
  are stopped on SIGTERM/SIGHUP; `kill`/`taskkill` come from fixed system
  paths. The chat `!command` runs in the foreground again and can prompt.
  Open: on macOS (no `setsid`) a check or hook that opens the terminal stays
  stopped until its timeout or Ctrl-C; where pid 1 doesn't reap orphans
  each check or hook leaves one zombie sentinel. A review of 359–363 found
  nothing serious (364–367 fixed: the sentinel is double-forked so
  reaping programs don't wait on it; without `/bin/sh` checks and hooks run
  without a sentinel; AWS profiles with differing `aws_security_token` and
  `aws_session_token` are refused).

- **Review of iterations 349–351** found nothing serious; all fixed
  (352–357). Behaviour changes: Bedrock refuses profiles whose identity the
  AWS tools would take from SSO, `login_session`, roles or
  `credential_process` even beside static keys, honours
  `AWS_DEFAULT_PROFILE` (refuses if it disagrees with `AWS_PROFILE`), and
  refuses AWS files with duplicates, inline comments after values,
  multi-line values or `[DEFAULT]`. `verify_command`/`--until`/`!command`
  checks run in their own process group (Unix), which is killed when the
  check ends; Ctrl-C reaches them through the run's cancel flag. On Windows a
  process left behind after a normal exit isn't stopped. Hooks got the same
  process-group handling (358), except that a hook's redirected background
  command survives an on-time exit.

- **Review of iterations 335–343** found nothing serious; all 5 fixes are
  in (344–348), and `verify_command`/`--until` checks got the same bounded
  output reads (349: a check whose output is still held open fails). Behaviour changes: a pre_tool hook's stdout that looks like
  a decision but isn't exactly one JSON object now blocks the call, and the
  stricter of `decision` and `permissionDecision` wins; hook output is
  waited for only until the timeout (a pre_tool hook whose output is still
  held open blocks). The stale-file guard also compares size and inode.
  Open: on Windows the Vertex `gcloud` trust check is location-only;
  back-to-back secret runs are held back until they end.

- **Review of iterations 322–334** found 5 problems; all are fixed
  (335–339). Behaviour changes: Vertex runs only a `gcloud` found in an
  absolute PATH entry outside the workspace and not writable by others,
  started in the home directory without provider secrets (none found:
  refused). Images are capped at 3.75 MiB decoded each, 8000 px per side,
  100 per request and 2000 px per side past 20 images. With
  `finish_checklist`, any tool call after the checklist withdraws the
  earlier answer. Sandbox expansion recognises symlinked git `HEAD`s and
  protects outside-home XDG base directories whole.

- **Review of GRAFT-0178 (sandbox expansion)** found 8 problems; all are
  fixed (313–320). Expansion now refuses any directory holding a protected
  name below it, Oxgraft's data and config directories, hidden paths under
  home, `~/Library`, PATH directories, system directories and other users'
  homes; macOS firmlink forms are folded before every check. Behaviour
  change: `~/.cache/<tool>` is no longer offered. The macOS path is untested.
  A second review (325–334) added: bare repositories are refused by content,
  a grant is kept only when the re-run ran, persistence locations outside
  home are refused by class (WSL and Silverblue untested), grants are
  re-checked before each use, and a new `error_kind` `sandbox_unavailable`.

- **Review of iterations 282–296** found 14 problems; all are fixed
  (297–310). Behaviour changes: writing subagents (trial
  `writing_subagents`) now need an OS sandbox whose writable root is the
  worktree, i.e. `--profile sandboxed` on Linux with bubblewrap or macOS (the
  default profile and Windows can't use them); on macOS a process that starts
  its own session (`setsid`) can outlive a writer's command. Images are capped
  at 20 MiB per request. The sandbox refuses every unix socket, a command's
  own included (Python multiprocessing needs the `spawn` start method; ADR
  0013 explains why). With `sandbox_network`, `CONNECT` goes to port 443
  unless an entry names the port (`host:8443`). Shell rules: any mention of a
  git variable outside `NAME=VALUE` makes later git parts ask (`unset
  GIT_PAGER; git log`); `… | xargs rm` meets an `rm -rf*` deny. The bubblewrap
  < 0.5 path (forwarder copy after an upgrade) is unit-tested only.

- **Review of iterations 265–281** found 17 problems; all are fixed
  (283–295). The sandbox now blocks host unix sockets (seccomp on Linux;
  other Linux CPUs than x86_64/aarch64/riscv64 refuse the sandbox), and the
  proxy is hardened (286–293). Deny
  rules now also see past redirections anywhere in a part (`git 2>&1 push`),
  git-core programs (`git-push`), `find -exec`, `unshare`, `nsenter`,
  `chroot`, `strace`, `runuser`, `firejail`, `parallel`, and `GIT_*`
  variables exported earlier on the line. Behaviour changes: `export
  GIT_PAGER=cat; git status` is asked; `cat .env README.md` is denied (was
  asked); `chroot`/`unshare`/`nsenter` with no command is treated as an
  opaque shell. Still not caught: `systemd-run`, `ltrace`, `valgrind`, and
  the script-and-run class. `make -j$(nproc)` is still asked under allow-all.

- **Review of iterations 246–263** found 15 problems; all are fixed
  (265–279), including 3 deny-rule bypasses (`git $'push'`, `git p${X}ush`,
  `/usr/bin/git push`, git aliases with global options) and two regressions
  from fix 251 (`.env` mentions denied; `VAR="x" cmd` asked). Trade-off: an
  expansion in the command word is treated as "could be anything", so a deny
  rule starting with `*` (e.g. `*curl*`) also denies `echo "$X"`. Still not
  caught (script-and-run class): `git config alias.p push && git p`,
  `alias g=git; g push`, `./x.sh`, `make push`. Deny rules are a seatbelt,
  not a sandbox.

- **Review of iterations 222–245** found 14 problems; all are fixed
  (248–261), including 2 serious ones (symlinked protected names in the
  sandbox; deny rules beaten by shell quoting). `approvals suggest` now counts
  only answers given at an interactive prompt, recorded from this version on
  (older sessions contribute nothing). Git global options (`git -c x=y push`,
  `git -C . push`) no longer slip past a `git push*` deny rule (263); git
  config from environment variables (`GIT_SSH_COMMAND`) is not inspected.

- **Leftovers from the 157–199 review fixes** (all nine findings are fixed,
  iterations 206–214): on Linux, bubblewrap placeholders for missing protected
  paths (an empty `AGENTS.md`, `.claude/`) are visible while a sandboxed command
  runs and are left behind by a crash; sandboxed `git init` fails in a
  workspace with no `.git`; filters configured only in the repo (e.g.
  `git lfs install --local`) are skipped by Oxgraft's own `git add`. The
  bwrap path is covered by unit tests only (no bwrap in the dev container).

- Checkpoints restore removes files that became tracked after `.gitignore`
  changed; the pre-restore checkpoint keeps them recoverable.

## Dev notes

- On the maintainer's Windows machine Rust lives in WSL Ubuntu:
  `wsl -d Ubuntu -- bash -lc "cd /mnt/c/Users/rashi/dev/opensource/oxgraft && CARGO_TARGET_DIR=~/oxgraft-target cargo test --workspace"`.
- Prefer the Edit tool over shell heredocs for Rust code containing backslashes.
- Python on this machine defaults to cp1252: run scripts with `PYTHONUTF8=1` and
  open files with `encoding="utf-8"`, or non-ASCII characters get corrupted.

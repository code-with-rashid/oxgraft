---
id: GRAFT-0117
title: Approval rules see through shell wrappers
kind: adopt
status: trial
seam: approval
donor: gemini-cli
donor_version: "v0.72.1"
license: Apache-2.0
origin: clean-room
strategy: "ordered_rules"
opened: 2026-12-08
decided: ""
---

## Observation

gemini-cli (v0.72.1) unwraps the commands that shell wrappers run before matching its policy rules, so a
rule about `git push` also applies to `bash -c "git push"` and to prefix utilities such as `env` or
`timeout` ([shell-utils.ts](https://github.com/google-gemini/gemini-cli/blob/v0.72.1/packages/core/src/utils/shell-utils.ts),
[policy-engine.ts](https://github.com/google-gemini/gemini-cli/blob/v0.72.1/packages/core/src/policy/policy-engine.ts),
commit [0469ffb](https://github.com/google-gemini/gemini-cli/commit/0469ffba560b1e429cdb2f5686d7b911672064ca)).

Two other harnesses confirm the idea:

- Crush: commit [230171d](https://github.com/charmbracelet/crush/commit/230171d4f97d9f050ad376ed8034f889fbaf5fc0)
  "judge the command behind env and other wrappers in the block list" (subject only; Crush is clean-room).
- OpenCode (v2.4.6): its command scanner refuses a command it cannot analyse (eval, dynamic execution,
  malformed syntax) whenever any shell deny rule exists, and otherwise asks without offering "always"
  ([permissions.ts](https://github.com/anomalyco/opencode/blob/v2.4.6/packages/core/src/shell/permissions.ts),
  [docs](https://github.com/anomalyco/opencode/blob/v2.4.6/services/site/src/docs/content/permissions.mdx#scanner)).

## Why it matters

GRAFT-0036 split compound commands and matched each part whole, so a deny on `git push*` was bypassed by
`timeout 60 git push`, `env X=1 git push`, `nice -n 5 git push`, `bash -c "git push"`, `xargs git push`,
`eval "git push"`, `cmd /c git push` or `pwsh -Command "git push"`. A deny rule that a model can step
around by prefixing a word is not a safety control. Likewise an allow on a wrapper (`timeout *`) approved
whatever the wrapper ran.

## Hypothesis

No command denied by a rule runs because it was put behind a wrapper; no command is auto-allowed because
only its wrapper matched an allow rule. Cost: at most one extra question for wrapped commands that were
previously allowed through a wrapper rule.

## Implementation

Extends GRAFT-0036 inside `ordered_rules` (so `inert_reads` inherits it). Our own Rust, written from the
behaviour described above (no upstream code copied): `crates/oxgraft-strategies/src/approval/wrappers.rs`
tokenises each quote-aware part and `unwrap` returns its payload for prefix utilities with their value
flags (`env` incl. `-u`/`-S`/`VAR=val`, `nice`, `timeout`, `nohup`, `setsid`, `stdbuf`, `xargs`, `time`,
`command`, `exec`, `builtin`, `taskset`, `chrt`, `ionice`, `sudo`, `doas`, leading `VAR=val`, shell
keywords like `then`/`{`/`(`), and scripts for `sh/bash/zsh/dash/ksh/fish -c`, `eval`, `cmd /c|/k|/r` and
`powershell/pwsh -Command` (script blocks `{…}` opened up). Each payload is split and decided recursively;
the most restrictive decision wins and an inner check never upgrades to allow. Uninspectable payloads
(`-EncodedCommand`, `$var`/`$(…)`/backticks inside a script, a payload that starts with an expansion, an
open quote) are denied when any shell deny rule exists (OpenCode's scanner rule) and otherwise turn allow
into ask. Nesting 5 or more wrappers deep is denied. The risk rails also flag encoded PowerShell, and tests
show they and `inert_reads` already looked through wrappers.

Review fix (iteration 206): a lone `&` (background) now separates commands in both splitters (not the
`&` of `2>&1`, `<&3`, `&> f`; quotes respected), so `true & git push` is checked part by part. A shell
(`sh`, `bash`, `zsh`, `dash`, `ksh`, `fish`, `csh`, `nu`, … `pwsh`, `powershell`, `cmd`) run without
`-c`/`-Command`/`/c` reads its script from stdin (`echo … | sh`, `sh <<< …`, a here-doc) or from a script
file: both are code we can't see, so the part is opaque (denied when a shell deny rule exists, else ask).
Decision for script files: `bash x.sh`, `pwsh x.ps1`, `pwsh -File x.ps1` are opaque too (the model may have
just written the file); `--version`/`--help` stay plain. `sudo -s`/`-i` and `doas -s` without a command,
`su` without `-c`, and `script` without a command start a stdin shell and are opaque too. Also unwrapped:
`busybox`/`toybox <applet>`, `script -c CMD` (and BSD `script FILE CMD…`), `flock FILE CMD…` /
`flock FILE -c CMD`, `watch CMD…` (as a script), `coproc [NAME] CMD`, `su -c CMD`, every `fish -c`/`-C`.

Review fix (iteration 207): each prefix wrapper (`env`, `sudo`, `doas`, `xargs`, `nice`, `timeout`,
`stdbuf`, `ionice`, `chrt`, `taskset`, `setsid`, `time`, `exec`, `watch`, `flock`, `script`) declares its
short and long options; short clusters are read letter by letter (a value letter last in the cluster takes
the next word, mid-cluster it takes the rest), so `env -iu HOME git push`, `xargs -0n 1 git push` and
`sudo -nu root git push` reach the rules. An option the table doesn't know makes the part opaque rather
than a guess at where the command starts.

Not covered: running a script file directly (`./x.sh`, `python x.py`) is not inspected; `find -exec`, `python -c`, `node -e` and similar interpreters (their payload is not shell);
`xargs` payloads are checked without the arguments it appends.

## Evaluation

Unit tests: oxgraft-strategies `rules_see_through_wrappers` (45 wrapped forms against allow-all + deny
and default + deny), `inner_checks_never_upgrade_and_uninspectable_payloads_fail_closed`,
`unwraps_payloads`, `wrapped_commands_are_never_inert`, `rails_flag_dangerous_commands`. A comparative
evaluation against the `baseline` profile on agentic-arena tasks is pending (ROADMAP M4).

## Decision

Pending maintainer review.

## Review fix (iteration 232)

Review 200 (S4): with `bash * = allow` and `bash git push* = deny`,
`cat <(git push)`, `2>/dev/null git push`, `>/tmp/x git push`,
`function f { git push; }; f`, `f() { git push; }; f` and
`case x in x) git push;; esac` were allowed (and only asked, so run under
`--yes`, with the default rules). Now: the unwrapper skips leading redirections
and reads function bodies and `case` arms as payloads (shared with the network
rail, iteration 231); deny rules are also checked against a view of the line in
which every `(`, `)`, backtick, `{` and `}` separates commands (deny-only, since
that view over-splits); `<(`/`>(` are at least `ask`, like `$(`; and parts
starting with a shell keyword (`then`, `do`, `function`, `case` …) give no
"always" key. SPEC-0006 AC35, tests
`deny_rules_see_substitutions_redirections_functions_and_case_arms`,
`unwraps_payloads`, `always_for_bash_is_scoped_to_the_command`.

## Review fix (iteration 251)

Rules matched the raw part text, so shell quote removal beat a deny rule:
`"git" push`, `gi't' push`, `\git push`, `git "push"`, `git pu\sh`, `g""it push`
were allowed under allow-all + deny `git push*` (and asked, so ran under
`--yes`, under default + deny). Each part is now also matched as the shell reads
it (quotes and escapes removed, backslash-newline joined), at every level
(wrapper payloads, substitutions, groups); a part whose command word was quoted
or escaped is at least `ask`. `trap ARG SIG…` evaluates `ARG` like `eval`, so
it is a code-evaluating wrapper (its operand is a script: expansions make it
uninspectable; an unknown option is opaque) and gives no "always" key; the
network rail reads it too. SPEC-0006 AC50, test
`deny_rules_see_through_quote_removal_escapes_and_trap`.

## Review fix (iteration 263)

git's global options sit between `git` and its subcommand, so a deny on
`git push*` missed `git -c x=y push`, `git -C . push`, `git --git-dir=.git push`,
`git --no-pager push`, `git -P push`, `git --work-tree . push`. Each `git` part
is now also matched with its global options removed (separate and `--opt=value`
forms). After an unknown leading option every later word is tried as the
subcommand (deny if any view matches; at least `ask` when a `git` deny rule
exists). Program-running config (`-c alias.*`, `core.pager`, `core.sshCommand`,
`diff.*.textconv`, `filter.*`, `credential.helper`, `gpg.program` … and
`--config-env`, `--exec-path=`) is at least `ask`; its value is checked as a
script and an unreadable one is denied when shell deny rules exist. Git calls
with global options give no "always" key. SPEC-0006 AC51-AC53, tests
`deny_rules_see_past_git_global_options`, `git_calls_are_read_past_global_options`,
`always_for_web_fetch_is_per_host`.

## Review fix (iteration 269)

Fix 251 took "the command word is quoted" from the first token, which can be an
assignment: `RUSTFLAGS="-D warnings" cargo build` and `CC='gcc -m32' make`
lost auto-allow under `bash *` allow. The command word is now the first word
after leading assignments and redirections. SPEC-0006 AC58, test
`quoted_assignments_do_not_make_the_command_word_quoted`.

## Review fix (iteration 268)

The dequoted view of fix 251 was matched against every rule, including the
default `*`-tool `*.env` path deny, so `git commit -m "document how to fill .env"`,
`echo 'cp .env.example .env'` and `git log --grep='.env'` became Deny under
allow-all (they were Allow before 251). Derived views (dequoted, git options
removed, and the later base-name and wildcard views) now consult only rules
whose tool names `bash`; the raw part keeps its old behaviour. SPEC-0006 AC57,
test `derived_shell_views_ignore_path_rules`.

## Review fix (iteration 270)

Fix 263 matched program-running `-c` keys by broad prefixes and endings: it
missed `init.templateDir` (whose `hooks/post-checkout` runs during clone, so
`git -c init.templateDir=t clone u d` was Allow under allow-all + deny
`git push*`) and asked for harmless keys (`core.quotepath`, `diff.renames`,
`diff.noprefix`, `protocol.version`, `remote.origin.url`,
`merge.conflictstyle`, `submodule.recurse`, `http.proxy`). The keys are now an
explicit list of patterns (with `protocol.*.allow=always` and
`submodule.*.update=!cmd` decided by value); a hooks/template directory or
included file is unreadable code, denied when shell deny rules exist.
SPEC-0006 AC59, tests `git_program_keys_are_an_explicit_list`,
`git_calls_are_read_past_global_options`.

## Review fix (iterations 266 and 271)

Rules matched the raw and dequoted part, neither of which normalises the
command word, so `/usr/bin/git push`, `./git push`, `C:\x\git.exe push` and
`/bin/rm -rf x` got past deny rules on `git push*` / `rm -rf*` (Allow under
allow-all + deny, Ask under default + deny). Each part is now also matched with
its command word replaced by its program name (base name, lowercased, `.exe`
removed, POSIX and literal Windows readings), at every level the other views
are checked. Related (271): "always" on `/usr/bin/git status` stored
`bash:/usr/bin/git`, approving every subcommand; a path-qualified, `.exe`,
recased or glob command word of a subcommand tool now gives no key (the safe
option; `./build.sh` keeps its exact-path key). SPEC-0006 AC55, tests
`deny_rules_see_path_qualified_command_words`, `always_for_web_fetch_is_per_host`.

## Review fix (iteration 265)

The word reader handled only `'…'`, `"…"` and `\`, so shell forms it didn't
model beat a `git push*` deny (Allow under allow-all + deny, Ask under
default + deny): ANSI-C and locale quoting (`git $'push'`, `git p$'\x75'sh`,
`git $"push"`), expansions (`git p${X}ush`, `g${X}it push`, `git${IFS}push`,
`"$X" push`), brace lists (`{git,push}`) and globs (`/usr/bin/gi[t] push`).
`$'…'` is now decoded with bash's escapes and `$"…"` read as `"…"` (also by the
part splitter, where `\'` doesn't end a `$'…'`). Each word also carries a
pattern in which every expansion, substitution, unquoted glob and brace list
stands for any text; a deny rule that could match that pattern (also with the
program name and past git's global options) denies. A command word, or a
subcommand tool's subcommand, that isn't literal is at least `ask`; expansions
in ordinary arguments don't ask. SPEC-0006 AC54, tests
`deny_rules_see_through_ansi_c_quoting_expansions_globs_and_braces`,
`overlapping_patterns`, `words_decode_ansi_c_quoting_and_mark_what_is_not_literal`.

## Review fix (iteration 267)

Alias views were matched literally, so an alias whose value starts with global
options escaped AC53: `git -c alias.p='-C . push' p`,
`git -c alias.p='--no-pager push' p` and `git -c alias.p='-c x=y push' p` were
Ask under both allow-all + deny and default + deny (so ran under `--yes`).
Each non-`!` alias expansion is now checked as a full git call
(`git VALUE ARGS…`), following alias chains up to 8 deep. git's config and
program variables on a git part (leading assignments or `env`):
`GIT_CONFIG_COUNT`/`GIT_CONFIG_KEY_n`/`GIT_CONFIG_VALUE_n` are read like `-c`,
`GIT_PAGER`, `GIT_SSH_COMMAND`, `GIT_SSH`, `GIT_EDITOR`, `GIT_SEQUENCE_EDITOR`,
`GIT_ASKPASS`, `GIT_EXTERNAL_DIFF`, `GIT_PROXY_COMMAND` are checked as scripts,
and `GIT_EXEC_PATH`, `GIT_TEMPLATE_DIR`, `GIT_CONFIG_PARAMETERS` are unreadable
(denied under shell deny rules); all are at least `ask` and give no "always"
key, and an alias defined through the environment is denied when a git deny
rule exists. Not covered: persistent config written first
(`git config alias.p push && git p`), the same class as "write a script, then
run it". SPEC-0006 AC56, tests
`git_aliases_and_config_from_the_environment_are_read_as_git_calls`,
`always_for_web_fetch_is_per_host`.

## Review fix (iteration 283)

Review 265 (S1) found single-line spellings of `git push` that a `git push*`
deny missed (Allow under allow-all, Ask under the defaults): a redirection
between the command word and its subcommand (`git 2>&1 push`,
`git -C . 2>/dev/null push`; also `rm 2>/dev/null -rf x` against `rm -rf*`),
git's exec-path programs (`/usr/lib/git-core/git-push`, `git-push`),
`find -exec/-execdir/-ok/-okdir`, `unshare` and `parallel`, and git variables
exported by an earlier part of the line
(`export GIT_CONFIG_COUNT=1 … ; git p`, `export GIT_SSH_COMMAND=…; git fetch`).
Each part is now also checked with every redirection removed and with a
`git-SUB` command word read as `git SUB`; `find`, `unshare`, `nsenter`,
`chroot`, `strace`, `runuser`, `firejail` and `parallel` are wrappers (the
existing `nice`, `ionice`, `chrt`, `taskset`, `setsid`, `stdbuf`, `flock`,
`watch`, `script`, `su`, `sudo`, `doas` were checked and already covered); and
git variables from `export`/`declare -x`/assignment-only parts are carried to
later git parts and into wrapper payloads, as are assignments on a wrapper.
SPEC-0006 AC90-AC93; tests `deny_rules_resist_known_shell_bypasses`,
`more_wrappers_are_unwrapped`. Still not covered: launchers not in the table
(`systemd-run`, `ltrace`, `valgrind` …) and the "write a script, then run it"
class.

## Review fix (iteration 284)

Regression from 268 (review 265, C5): with derived views kept off the
catch-all `*` path rules, `cat '.env'`, `cat ".env"` and `cat .e''nv` got past
the default `*.env` deny. The path rules now also meet each dequoted word of a
part that may name a file; free text is excluded (words with whitespace or
glob characters, `echo`/`printf` arguments, values of `-m`/`--message`/
`--grep`/`-e`-style options, the pattern operand of `grep`/`rg`/`sed`), so
`git commit -m "… .env"`, `echo 'cp .env.example .env'` and
`git log --grep='.env'` stay allowed. This also catches `cat '.env' > x`,
`cat < '.env'` and `cat .env.local`, which matched no rule before.
SPEC-0006 AC94; tests `deny_rules_resist_known_shell_bypasses`,
`inert_commands_are_allowed_but_rules_still_win`.

## Review fix (iteration 297)

Review 282 (S1) found that AC90 missed a redirection written with no space
after the command word (`git>out push`, `git<x push`, `git<<<x push`,
`git&>out push`) and the noclobber operator (`git >|out push`, read as a
pipe): all were Allow under `bash * allow` plus a `git push*` deny. An
unquoted redirection operator now ends a word (process substitution `a<(…)`
and words inside `$(…)` excepted), and `>|` is a redirection, not a pipe, in
both command splitters. The splitters now also ignore a backslash-escaped `>`
or `<`, so `echo \>&git push` (an older miss: the `&` was read as part of a
`>&` redirection) and `echo \>|git push` are split into `echo \>` and
`git push`. An attached redirection target (`cat<'.env.local'`) is a file
argument for the path rules. SPEC-0006 AC110; test
`deny_rules_resist_known_shell_bypasses`.

## Review fix (iteration 298)

Review 282 (S2) found that AC92's launchers still ran `git push` past a
`git push*` deny: GNU parallel replacement strings other than `{}`
(`parallel git {1} ::: push`, `parallel 'git p{.}' ::: ush.x`,
`parallel git {1}{2} ::: pu ::: sh`) and a `find` starting point substituted
for `{}` (`find push -maxdepth 0 -exec git {} \;`). Words a launcher adds
when it runs are now any text, like an expansion (AC54): find's `{}`; every
parallel replacement string (`{1}`, `{.}`, `{/}`, `{//}`, `{/.}`, `{#}`,
`{%}`, `{-1}`, `{=perl=}` …, with no argument appended when one is present);
arguments parallel reads from stdin or `::::` files, which were checked as
the command alone (`echo push | parallel git`); and, the same class, the
stdin arguments of `xargs` (`echo push | xargs git`, `xargs -I{} git {}`).
`parallel -I STR` is opaque. Ordinary uses (`parallel gzip {.} ::: a.gz`,
`ls | xargs wc -l`, `find . -exec gzip {} \;`) stay allowed under allow
rules; a deny such as `rm -rf*` now also covers `… | xargs rm`, whose
arguments may be `-rf x`. SPEC-0006 AC111; tests
`deny_rules_resist_known_shell_bypasses`, `more_wrappers_are_unwrapped`.

## Review fix (iteration 299)

Review 282 (S3) found that AC93 only read git variables from `NAME=VALUE`
words, so a value set another way and exported bare reached git unseen:
`printf -v GIT_CONFIG_PARAMETERS "'alias.f=push'"; export
GIT_CONFIG_PARAMETERS; git f` (the alias runs), `read -r
GIT_CONFIG_PARAMETERS < cfg; …`, `declare -n r=GIT_SSH_COMMAND; r='git
push'; …` and a plain `export GIT_CONFIG_PARAMETERS; git f` were all Allow
under a `git push*` deny. A part that may set or export a git variable with
a value that can't be read now adds an unknown `GIT_CONFIG_PARAMETERS` for
the rest of the line, so later git parts are `ask`, or denied when any shell
deny rule exists (as AC56 already did for `GIT_CONFIG_PARAMETERS="$X"`). The
test is deliberately broad: any mention of a git variable outside a
`NAME=VALUE` word (which also covers `mapfile`, `eval "export …"` and
namerefs), a dynamic variable name in `export`/`declare`-like commands and
dynamic `read`/`mapfile`/`printf -v` operands. A bare `export VAR` after
`VAR=…` on the same line keeps its known value. Accepted cost: a line that
merely mentions a git variable before a git part (`unset GIT_PAGER; git
log`) asks. SPEC-0006 AC112; tests `deny_rules_resist_known_shell_bypasses`,
`more_wrappers_are_unwrapped`.

## Review fix (iteration 300)

Review 282 (C6) found that AC94's free-text options were global: `-e`, `-F`
and `-c` skipped their value for every program, so
`dotenv -e .env.local -- printenv` (which dumps the secrets) was Allow, and
`curl -F f=@.env`, `curl -d@.env` were only Ask under the default `*.env`
deny. Short text options are now per program (`-m` for git/hg/docker…, `-e`
for grep/sed/perl/node…, `-c` for shells, python and git, `-F` for awk,
`-S`/`-G` for git); long ones (`--message`, `--grep` …) stay global. This
also fixes `grep -F KEY .env -c` (`-F` is a grep flag, so its "value" was the
pattern and `.env` was skipped as the pattern) and `git commit -e .env -q`.
A value attached to a short option (`-d@.env`, `-T.env`) and the file of a
curl/httpie form argument (`@.env`, `f=@.env`, `f=<.env`, `f@.env`) are file
arguments. SPEC-0006 AC113; test `deny_rules_resist_known_shell_bypasses`.

## Review fix (iteration 301)

Review 282 (M1) found false denials from 283 and 284: `jq '.env' config.json`,
`jq -r .env.API_URL settings.json` and `yq .env compose.yaml` were denied by
the default `*.env` rule (a jq/yq filter read as a path), and
`git-push-helper status` was denied by `git push*` (respelled as
`git push-helper`). `jq`, `yq`, `gojq` and `jaq` now take a filter as their
first operand (after yq 4's `e`/`eval`), like `grep` takes a pattern; a file
operand (`jq . .env.local`) is still a path. Decision for `git-SUB`: it is
read as `git SUB` only when SUB is one word (`git-push`, `git-lfs`, any
external `git-foo`) or one of git's own dashed commands (an explicit list:
`cherry-pick`, `upload-pack`, `receive-pack` …); a longer dashed name is a
program of its own. A git subcommand missing from that list would lose the
`git-SUB` respelling only for its dashed exec-path spelling. `git-pushy` is
still denied by `git push*`, as `git pushy` is: that is the rule's own glob.
SPEC-0006 AC114; tests `deny_rules_resist_known_shell_bypasses`,
`more_wrappers_are_unwrapped`.

Review fix (iteration 535, review 534 S1 and S2): 528 removed
redirections among a wrapper's options only, so the same trick reopened
wherever another helper read operands: `sh -c 2>/dev/null 'git clean
-fdx'`, `bash -c >/dev/null 'kill -9 -1'`, `xargs sh -c '$0 -9 -1' <
progs`, `gh alias set k 2>/dev/null '!kill -9 -1'` and `git config
2>/dev/null core.pager id` were allowed. A simple command's words are now
made once without their redirections (`command_tokens`), and every
operand reader uses that view: `unwrap` and all wrapper readers, the
`sh -c` script arguments, and the alias, git configuration, `IFS` and
inert-command readers (`raw_words`). SPEC-0006 AC277. Test:
`redirections_anywhere_hide_no_script_alias_or_key`.

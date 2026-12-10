---
id: GRAFT-0195
title: Risk rails ask before commands that signal processes beyond the command's own
kind: avoid
status: trial
seam: approval
donor: claude-code
donor_version: "v2.1.340"
license: proprietary
origin: clean-room
strategy: ""
opened: 2026-12-09
decided: ""
---

## Observation

Claude Code 2.1.340: "Fixed `pkill` and `kill` commands that Claude runs
sometimes crashing the desktop app or ending their own session"
([CHANGELOG at v2.1.340](https://github.com/anthropics/claude-code/blob/v2.1.340/CHANGELOG.md)).
Policy `reference`: the changelog does not say how it was fixed. The failure
itself is the lesson: an agent cleaning up "stray" processes (`pkill -f node`,
`pkill python`, `killall cargo`, `kill $(pgrep -f server)`) matches the
harness, its language servers or the user's own programs.

## Why it matters

Oxgraft's rails (`crates/oxgraft-strategies/src/approval/rails.rs`, GRAFT-0042,
GRAFT-0190) turn an allow into a fresh ask for deletes, disk writes,
fetch-to-exec, network fetchers, encoded PowerShell, privilege escalation and
fork bombs. They have no rule for process signalling (code read at this
commit: no `kill`, `pkill`, `killall`, `taskkill` or `Stop-Process` in
`rails.rs` or `targets.rs`). So under a rule such as `bash: kill *`, in an
auto mode, or with `--yes`, these run without a question:

- `kill -9 -1` / `kill -- -1`: every process the user may signal, the
  terminal, editor and Oxgraft included;
- `pkill -f <pattern>`, `killall <name>`, `taskkill /im <name> /f`,
  `Stop-Process -Name <name>`: whatever matches, which for `oxgraft`, `node`,
  `python`, `cargo`, `rust-analyzer` often includes the harness or the user's
  work;
- `kill $PPID` and `kill <pid>` for Oxgraft's own pid or an ancestor.

Unconfined `bash` commands already run in their own process group
(`crates/oxgraft-tools/src/bash.rs`, GRAFT-0141), so `kill 0` reaches only the
command's group, and on Linux the bwrap sandbox unshares the PID namespace
(`crates/oxgraft-tools/src/sandbox.rs`). Neither helps the default profile
(sandbox `none`) or macOS.

## Hypothesis

Adding a rail "it signals processes outside this command (by name, all
processes, or the harness itself)" makes `kill -1`, `kill -9 -1`,
`kill -- -1`, `pkill …`, `killall …`, `taskkill /im …`, `Stop-Process -Name …`
and `kill $PPID` (also behind `sudo`, `timeout`, `xargs`, `sh -c`, via
`runs_any`) ask afresh even under an allow rule, while `kill %1`, `kill 0`,
`kill <pid>` of a process the command itself started in the same line
(`sleep 9 & kill $!`), `pgrep …` and mentions in arguments
(`grep -rn pkill src`) do not. Measured by unit tests in `rails.rs` with those
lists. Reject if the eval tasks' transcripts show the rail firing on a command
that only signals the command's own children more than once per 50 tasks.

## Implementation

Iteration 399. A change to the risk rails only (no seam change, no new
strategy): `crates/oxgraft-strategies/src/approval/signals.rs`, called per
simple command from the GRAFT-0190 walk in `targets.rs`, so it sees through
wrappers (`sudo`, `timeout`, `nohup`, `env`, `xargs`), `sh -c` and `pwsh
-Command` payloads, `cmd /c`, unknown runners (`uv run pkill x`, the review
fix 389 recall), subshells, pipelines and variables set on the line
(`x='pkill node'; $x`, `p=-1; kill $p`). Like every rail it only turns an
allow (rule, "always", auto mode) into a fresh ask, and `--yes` declines it
(GRAFT-0149) while `--yes-risky` approves it. Clean-room: written from the
changelog line alone.

A rail:

- `pkill`, `killall`, `killall5`, `skill` (by name or pattern, always), and
  `fuser -k` (by file or port);
- `taskkill` with `/im` or `/fi` (also `-im`), `Stop-Process`/`spps` with
  `-Name`, `-InputObject`, or no `-Id` and no pid (processes piped in:
  `Get-Process node | Stop-Process`), and PowerShell's `kill -Name`;
- `kill` (also `/bin/kill`) of `0`, `1`, a negative pid (`-1`: every process;
  `-N`: a process group; the first `-N` is the signal, so `kill -9 -1` and
  `kill -- -1` are read right, and a lone `kill -1` counts as a target), of
  `$$`, `$PPID` or `$BASHPID`, and of pids found by name: a substitution
  (`kill $(pgrep -f x)`, `` kill `pidof node` ``, `kill $(lsof -t -i:3000)`)
  or `xargs kill` on a line that runs `pgrep`, `pidof`, `lsof`, `ps`,
  `fuser` or `Get-Process`;
- a part that can't be parsed and mentions `pkill`, `killall`, `killall5`,
  `skill`, `taskkill`, `Stop-Process` or `spps` (fail closed).

Not a rail: `sleep 5 & kill $!`, `kill %1`, `kill 4321`, `kill -s TERM
4321`, `kill "$pid"`, `kill -l`, `taskkill /pid 4321 /t /f`, `Stop-Process
-Id 4321`, `pgrep`/`pidof` alone, `fuser 3000/tcp`, and mentions in
arguments (`grep -rn pkill src`, `echo kill -9 -1`, `git commit -m '…killall'`).
The literal-pid check against Oxgraft's own pid sketched above was left out:
a literal pid is almost always one the command printed or started, and
`$PPID`/`$$` cover the shell and the harness that spawned it.

Tests: `approval::signals::tests` (six lists, SPEC-0006 AC186–AC191),
`approval::tests::signal_rails_beat_allow_rules` and the CLI's
`unattended_approvals_refuse_signalling_beyond_the_command` (AC192). Every
earlier rail test is unchanged.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

## Decision

Pending.

## Review fix (iteration 404)

The recall of unknown runners judged every later word as a possible
signaller, and `skill` is an ordinary word: `cargo test skill`,
`pytest -k skill`, `cd skill`, `vim skill`, `oxgraft skill list`,
`bash scripts/skill`, `npm test -- pkill`, `cargo test --test e2e killall`,
`command -v pkill` and `brew install pkill` all asked. A signaller now
counts behind an unknown runner only right after the runner's own options,
or after a run verb (`run`, `exec`, `x`, `dlx`) and at most one container,
image or script word; `skill` only as a command word; `command -v` is a
lookup; `cd`, `mkdir`, `cp`, `mv`, `touch`, `tee` … join the programs that
never run their words, and editors, test runners and package managers take
signaller names as arguments (SPEC-0006 AC197). Test:
`signaller_names_as_arguments_are_not_rails`.

## Review fix (iteration 405)

The recall walked a runner's argument as a script only when it mentioned a
destructive verb, so `nix-shell --run 'pkill node'` and
`tmux new -d 'killall node'` were allowed. It now walks one that names any
signaller, `kill` included (SPEC-0006 AC198). Test:
`signallers_in_runner_scripts_ask`.

## Review fix (iteration 406)

`kill -TERM -- -$PPID` and `kill -9 -$PPID` (the parent's whole process
group) were allowed: the shell pids were matched only exactly. A leading
`-` is now stripped first, and `00`/`01` read as `0`/`1` (SPEC-0006 AC199).
Test: `kill_of_the_parents_process_group_asks`.

## Review fix (iteration 409)

A finder anywhere on the line made `kill` of any substitution a rail, so
`lsof -i :3000; kill $(cat server.pid)` asked. Pids count as found by name
now only when the finder's output goes somewhere: a substitution, a pipe or
a file (`p=$(pgrep x); kill $p`, `pgrep x > pids; kill $(cat pids)` still
ask) (SPEC-0006 AC203). Test: `finders_that_only_print_feed_no_kill`.

## Review fix (iteration 418)

Whether a finder's output feeds a `kill` was read once, from the outer
line, where the `|` of a quoted script is not a pipe: `sh -c 'pgrep node |
xargs kill -9'`, `eval 'pgrep node | xargs kill'` and
`sh -c 'kill $(pgrep node)'` were allowed. Each script a shell, `eval` or a
wrapper runs is now read as a line of its own (SPEC-0006 AC204). Test:
`finders_that_feed_kill_in_nested_scripts_ask`.

## Review fix (iteration 419)

Behind an unknown runner a signaller counted only after the runner's
options or a run verb and at most one word, so a wrapper or an option value
in between hid it: `uv run timeout 5 pkill node`,
`docker exec -u 0 app pkill node`, `nix develop -c pkill node` were
allowed. It now counts wherever it follows, failing closed, unless the
runner's first word is a subcommand that takes names (`test`, `install` …)
or the program a run verb starts takes names (SPEC-0006 AC205). Test:
`signallers_behind_runner_wrappers_and_options_ask`.

## Review fix (iteration 422)

`true && P=-1; kill $P`, `{ P=-1; kill $P; }` and
`true && P=$(pgrep node); kill $P` were allowed: a value set where it may
not hold was only known when it ran. Each value it may hold is now judged
(see GRAFT-0190, SPEC-0006 AC208). Test: `values_that_may_hold_are_each_judged`.

## Review fix (iteration 444)

418 read a finder's substitution in a quoted script only as `kill $`, the
shape it leaves unquoted, so `sh -c 'kill -9 "$(pgrep -f server)"'` and
`eval 'kill "$(pgrep node)"'` (`"$;pgrep …;"` once flattened) were
allowed, as were `for p in $(pgrep node); do kill $p; done` and
`pgrep node | while read p; do kill $p; done`. Now the quoted shape counts
as a captured finder, and on a line that keeps a finder's output a `kill`
of a loop or `read` variable is a kill of pids found by name (coarse: any
such variable on the line), SPEC-0006 AC214. Test:
`quoted_finders_and_loop_variables_fed_by_them_ask`.

## Review fix (iteration 445)

419 took the first word after an unknown runner that isn't an option as
its subcommand, so an option's value read as one that takes names:
`systemd-run --user --unit check pkill node`, `npx -p test pkill node`,
`schroot -c test -- pkill node` and `foo --name update killall node` were
allowed. A naming subcommand now counts only right after the runner's
name; with options before it the runner runs a command (fail closed),
SPEC-0006 AC215. Test: `options_before_a_naming_subcommand_run_a_command`.

## Review fix (iteration 464)

A function that forwards its arguments to `kill` hid the signal from its
call: `f() { kill "$@"; }; f -1`, `f() { kill $1; }; f -1` and
`f() { kill -9 "$@"; }; f 0` were allowed, and 443's judge-once path let
`cat() { kill "$@"; }; cat -1 $A$B…` through because `cat` "never runs
its words". Coarse rules, no modelling of calls (SPEC-0006 AC219): in a
line that defines a function, a command that reads the positional
parameters and names a signaller or a destructive verb is a rail; no
command there is judged once unexpanded; and a command named like a
function the line defines is recalled like an unknown runner. Test:
`functions_that_forward_their_arguments_to_a_signaller_are_rails`.

## Review fix (iteration 466)

Found pids lost their taint through copies, function arguments, `shift`,
arrays and generated scripts (`for p in $(pgrep node); do q=$p; kill $q;
done`, `set -- $(pgrep node); shift; kill $1`, `pgrep node | sed
's/^/kill /' | sh`). Rather than follow each, a line that keeps a finder's
output (409's test: a substitution, a pipe or a file) and names any
program that sends signals is now a rail (SPEC-0006 AC221). The 409
relaxation holds: a finder that only prints (`lsof -i :3000; kill $(cat
server.pid)`) feeds nothing, so that line is still allowed. Test:
`a_kept_finder_output_and_any_signal_on_one_line_are_a_rail`.

## Review fix (iteration 477)

464 railed a function body only where the signal read the positional
parameters itself, so a body that copied them first (`f() { local a=$1;
kill -9 $a; }; f -1`, `for p; do kill $p; done`) or a definition hidden by
quotes in `eval` (`eval 'f(''){ kill "$@"; }'; f -1`) was allowed. As
with 466, coarsely: a line that defines a function (found in its text as
written and with quotes removed) or runs `eval`, and names a sender, is a
rail (SPEC-0006 AC232). Function lines without a sender (`build() { cargo
build "$@"; }`) stay allowed. Test:
`functions_and_eval_beside_any_signal_are_rails`.

## Review fix (iteration 507)

M6 of review 498: `for f in /tmp/*; do cat $f; done`, `for f in $(mktemp
-d)/*; do :; done` and `du -sh ~/.cache/*` asked with "it signals processes
beyond its own": the loop header and `du` were read as unknown runners, and
an outside glob among their words as each signaller it might name. `du`,
`df`, `tree` and checksum tools join the programs that never run their
words, and a `for`/`select` header is skipped when every other command on
the line only prints, lists, assigns or does nothing
(`only_inert_commands`); otherwise (`$f -9 -1`, `eval`, `sh $f`) it is
judged as before. On the review's corpora (53 321 commands) 27 verdicts went
from rail to allowed, all such headers or `du`, none the other way (SPEC-0006
AC249). Left as is: an unknown program with an outside glob argument
(`mytool /tmp/*`) still gives the signal reason, since the glob may name a
signaller it runs. Test:
`loop_headers_and_size_tools_with_outside_globs_are_no_signallers`.

Review fix (iteration 508, review 508 S1): the "inert line" flag of 507 was
computed from the outer line with substitutions lifted, then also used for
loop headers *inside* those substitutions, so `echo $(for f in /bin/k*; do
$f -9 -1; done)` (and the backtick, `x=$(…)`, `<(…)`, quoted and
`${f:?$(…)}` forms) was allowed. `only_inert_commands` now also requires
every lifted substitution body, recursively (six levels, like the walk;
deeper is not inert), to pass, besides a bare `mktemp`. On 53 462 corpus
commands no verdict went from rail to allowed against 507, 8 went the other
way (the six reproducers and two fuzz lines with a `>(`), no panics, none
slow; against eafa1d0 the only rail-to-allowed changes are 507's intended
ones and its `ls` parity (SPEC-0006 AC250). Test:
`loop_headers_and_size_tools_with_outside_globs_are_no_signallers`.

Review fix (iteration 513, review 513 older gap): past the walk's nesting
limit (six levels of substitutions or `sh -c`/`eval` scripts) the fallback
checked destructive verbs only, so `echo $(echo $(echo $(echo $(echo
$(echo $(kill -9 -1))))))` and `/bin/kill`, `pkill` or a loop there were
allowed. Any text past the limit is now a rail ("nests commands deeper than
can be inspected"). On 54 140 corpus and fuzz commands (r59, r60, r61) no
verdict went from rail to allowed; 108 went the other way, all deep-nesting
reproducers or pathological fuzz (`$($($(…`, `{{{{…`, repeated `@(a|b)`),
no panics, none slow (SPEC-0006 AC256). Test:
`nesting_past_the_limit_is_a_rail`.

Review fix (iteration 519, gap noted by reviews 508 and 513): behind
`xargs` the program can come from the input (`ls /bin/k* | cut -c1- |
xargs -I{} {} -9 -1`, `xargs -I% sh -c '% -9 -1'`), so no signaller was
ever named and the line was allowed. A command word from xargs/parallel
input (or any expansion there) is now a rail when the line names a path
that may lie outside the workspace, a destructive verb or a signaller
anywhere; literal programs and workspace lists stay allowed (SPEC-0006
AC260). Corpus (54 140 commands): 0 rail-to-allowed, 27 allowed-to-rail
(4 reproducers, the rest random fuzz with `xargs` before an expansion).
Test: `programs_named_by_xargs_input_are_rails_where_the_line_reaches_out`.

Review fix (iteration 520, gap noted by reviews 508 and 513): `$_` was read
as an environment value and a history expansion lost its `!` with the
pipeline negation, so `ls /bin/k*; $_ -9 -1` and `ls /bin/k*; !$ -9 -1`
ran whatever the glob matched. Both are now words of an earlier command: as
a command word (or a runner's program) on a line that names an outside
path, a destructive verb or a signaller they are a rail (SPEC-0006 AC261).
Corpus (54 140 commands, with 519): 0 rail-to-allowed, 172
allowed-to-rail, all reproducers or random fuzz with a leading `!word`.
Test: `earlier_words_as_a_command_word_are_rails_where_the_line_reaches_out`.

Review fixes (iteration 525, review 522 S4 and C1): 519's rule only held
on a line that "reaches out", which a name built from pieces or found
through `PATH` avoids (`compgen -c | grep ^kil | xargs -I{} {} -9 -1`,
`printf '%s%s\n' ki ll | xargs -I{} {} -9 -1`), and `find /bin -name
'k*' -exec {} -9 -1 \;` and `ls /bin/k* | parallel` were never judged.
Coarse rule: behind `xargs`, `parallel` or `find -exec` an input-named
command word is a rail on any line, as are `find -exec {}` and opaque
`parallel` (no command, `-I`, `-a`); only input that is paths printed by
a `find` of the workspace stays allowed (SPEC-0006 AC267). Corpus (54 224
commands): 0 rail-to-allowed; the allowed-to-rail ones are fuzz lines
with `xargs` before an expansion. Test:
`programs_named_by_input_are_rails_on_any_line`.

Review fix (iteration 526, review 522 S4): generated text piped into a
shell was only a rail where the line named a destructive verb, so `ls
/bin/k* | sed 's/$/ -9 -1/' | sh` ran a signaller nothing named, and
`ls /bin/k* | awk '{system($0 " -9 -1")}'` (or `perl -ne`, `python -c`
with `os.system`) wasn't read at all. Coarse rules: a shell fed by a pipe
whose text isn't a literal `echo`/`printf` (or `cat` of workspace files)
is a rail on any line, and so is interpreter code on the command line that
starts commands (SPEC-0006 AC268). Corpus (54 224 commands): 0
rail-to-allowed, 116 more `| sh` rails, all fuzz lines; the everyday
corpora unchanged. Test: `generated_scripts_and_interpreter_commands_are_rails`.

Review fixes (iteration 527, review 522 S4 and C1): a loop or `read`
variable as the command word was followed only through what the walk could
expand, so `ls /bin/k* | while read p; do "$p" -9 -1; done` and `for p in
$(ls /bin/k*); do $p -9 -1; done` ran whatever the input named, and `$_`
needed a line that "reaches out" (`compgen -c | grep ^kil; $_ -9 -1`
didn't). Now such a variable (not one a `for` sets from plain words or
workspace path globs) and `$_` are rails as a command word on any line;
history expansions keep 520's condition, with `PATH` lookups, `$HOME` and
a bare `cd` counting as reaching out (SPEC-0006 AC269). Corpus: the
everyday corpora unchanged (`for t in tests/*.sh; do $t; done` stays
allowed). Test: `loop_variables_and_last_words_as_command_words_are_rails`.

Review fix (iteration 528, review 522 C2, and a gap found while fixing
it): `xargs --replace=X X -9 -1` wasn't read as a replacement string, and
a redirection among a wrapper's options (`xargs 2>/dev/null -I{} {} -9
-1`, `timeout 2>/dev/null 5 kill -9 -1`) ended the option scan, so the
command was misread (the two `xargs` lines were allowed at the tip). `--replace[=R]` now works
like `-I R`/`-i`, an unknown `xargs` option is a rail, and wrapper options
are read without their redirections (SPEC-0006 AC270). Test:
`xargs_long_replace_forms_and_redirections_among_options_are_read`.

Review fix (iteration 531, review 522 M1): the 520 note and AC261 said
`$_` is "never an environment value". That holds for bash only: under
dash (the default `sh`) `$_` is whatever `_` held in the inherited
environment (`dash -c 'echo x /bin/true; echo $_'` prints the shell's own
path), and `bash -c` doesn't expand history even with `set -H`. The rules
stay (they only add prompts; the history ones are cheap insurance), the
wording is corrected in AC261 and the code, and AC273 states it. Test:
`earlier_word_rails_hold_in_any_shell`. (The iterations log row of 520
still carries the old wording.)

Review fix (iteration 532, review 522 M2): 513's depth limit counted each
wrapper as a level, so `timeout 60 nice -n 10 env FOO=1 nohup stdbuf -oL
bash -c 'echo hi'` and brace or extglob junk (`echo {{{{{{{{{{`) asked
"it nests commands …". Wrappers (a payload that is the rest of the text)
now count apart, up to 32, and only scripts and substitutions count toward
the five levels; the reason names both limits (SPEC-0006 AC274). Corpus:
the 13 distinct lines that turned allowed were all allowed before 513
(checked against 1ac480b) and are junk of this kind. Test:
`wrappers_count_apart_from_nesting_levels` (five script levels behind 30
wrappers are read to the bottom in a debug test thread).

Review fix (iteration 527, follow-up; review 522 C1 and the linear-scan
rule): a growth test over the new scans (SPEC-0006 AC276) found that a word
with many `=` was judged in quadratic time. `line_reaches` (519, extended in
527) and `leaves_workspace` (475) re-split the text after each `=` for `..`
components, so `awk '{ x = "|" y; … }'` with 4 000 statements took about
1.3 s in release (also at the tip). Each suffix is now judged in constant
time from facts gathered once per word, with the same verdicts (the r59–r61
corpora are unchanged). Everyday build, test, xargs, find and loop commands
are pinned as allowed. Tests: `review_522_checks_grow_linearly`,
`everyday_commands_stay_allowed_beside_review_522_rails`.

Review fix (iteration 536, review 534 S3 and C3): command words whose
value the line knows or builds escaped the signaller rail: AC269's
plain-word loop exemption let `for c in kill; do $c -9 -1; done` through
without judging its values, and a substitution as the program (`p=$(printf
'ki%s' ll); $p -9 -1`, `$(compgen -c | grep ^kil) -9 -1`) was only a rail
where the line quoted a destructive verb. One rule now covers them
(`runtime_command`): a `for` name over plain words holds each word as a
value the expansion reads, a substitution's output as the program is a
rail (a lone substitution runs like `eval` of it), and `${NAME:-DEFAULT}`
is judged as DEFAULT. A git configuration key with an expansion is a rail,
like AC266's environment keys. SPEC-0006 AC278. Test:
`command_words_and_git_keys_only_known_when_they_run`.

Review fix (iteration 537, review 534 C1): `kill` judged literal targets
only, and `xargs kill` only when a finder fed it, so `kill -9 $(echo -1)`,
`kill -9 $((-1))`, `kill -9 -${N:-1}` and `echo -1 | xargs kill -9` were
allowed. A target only known when it runs is now a rail when it may be
`-1`, `0` or a group: a substitution or arithmetic on a line whose
substitutions do more than read a file or the jobs, a `-` before an
expansion, a beyond default, and `xargs` input other than a file; literal
`echo`/`printf`/here-string input is read as its words. Pid files, `$!`,
`%1`, `$(jobs -p)` and `$pid` stay allowed. SPEC-0006 AC279. Test:
`kill_targets_only_known_when_they_run`.

Review fix (iteration 542, review 534 M4): AC274's separate wrapper
budget walked up to 32 wrapper levels, each one re-reading the rest of the
line, so `sudo`×16000 took 1.4 s (173 ms before 532) and 5–20 KB corpus
lines crossed 200 ms. A chain of transparent wrappers (`nice`, `timeout`,
`nohup`, `setsid`, `stdbuf`, `taskset`, `chrt`, `ionice`, `sudo`/`doas`
with a command, bare `env`) is now read in one pass by
`unwrap_counted`. Each wrapper still counts against the limit of 32.
`sudo`×16000 now takes about 50 ms, `timeout 5`×16000 about 115 ms and
`env`×16000 about 45 ms (release). The rules still see one wrapper at a
time. `env X=1 cmd` now passes its assignments on with the command, so
`env GIT_WORK_TREE=$HOME git clean -fd` is judged like AC281's prefix
form. SPEC-0006 AC283. Test:
`wrapper_chains_are_read_in_one_pass_and_still_counted`.

Review fix (iteration 544, review 534 S3, C1 and C2 follow-up): the
re-fuzz of iterations 535–543 against 0569703 found three everyday lines
newly asking: `x=$(( $(wc -l < f) + 1 ))` (the inside of `$((…))` was
read as a command whose name is only known at run time),
`jobs -p | xargs kill` (only a `cat`/`head`/`tail` of files counted as a
file feed) and `cp /dev/null ~/*` (the glob `*` matched `.gitconfig`,
which the shell never does). Arithmetic is now never a command word (its
substitutions are still walked), `jobs` feeds `xargs kill` like a pid
file, and a glob matches a dot name only when it starts with `.`. On
the 240 realistic lines in review 534's list no line moves from allow to
ask. SPEC-0006 AC285. Tests: `command_words_and_git_keys_only_known_when_they_run`,
`kill_targets_only_known_when_they_run`,
`git_config_and_hook_writes_are_judged_by_where_they_write`.

Review fix (iteration 548, review-544 S1): `true &>/dev/null kill -9 -1`
runs `kill` under dash, which reads `&>` as `&` then `>`; a line with
`&>` is now also judged as dash reads it. SPEC-0006 AC289. Test:
`a_line_with_and_redirect_is_also_judged_as_dash_reads_it`.

Review fix (iteration 549, review-544 S6, S7, S11): not patched; listed
as known advisory gaps in ADR 0020 (pid files the line wrote, parameter
operators other than a default, interpreter kill APIs).

Review fix (iteration 550, review-544 P1/C5): a lone `$(…)` walked every
substitution on the line (`$(echo a); `×1000: 1.2 s, then a false
"too large"); each part now reads its own substitutions, and a variable
holding one reads each distinct printed text once per line. SPEC-0006
AC291. Test: `substitutions_git_paths_and_env_chains_grow_linearly`.

Review fix (iteration 551, review-544 C4): `$(which python3) -m venv
.venv` and `"$(command -v node)" server.js` asked; a substitution that
only locates a program by a bare name is now judged as that program
(`$(which kill) -9 -1` still asks). `xargs -a pids kill` reads the file
like `xargs kill < pids`. SPEC-0006 AC290. Test:
`located_programs_and_xargs_arg_files_are_judged_as_written`.

Review fix (iteration 552, review-544 P3): `env NAME=…` broke AC283's
one-pass wrapper chain (`nice env X=1 `×16000: 3.97 s); the chain now
reads through it and keeps the assignments with the command. SPEC-0006
AC291. Test: `substitutions_git_paths_and_env_chains_grow_linearly`.

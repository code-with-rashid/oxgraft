---
id: GRAFT-0190
title: Risk rails judge destructive commands by target, not only rm -rf
kind: adopt
status: trial
seam: approval
donor: jcode
donor_version: "v1.5.0"
license: MIT
origin: clean-room
strategy: ""
opened: 2026-12-09
decided: ""
---

## Observation

After a user lost their home directory
([issue #604](https://github.com/1jehuang/jcode/issues/604)), jcode added a
deterministic shell-risk classifier
([jcode-command-risk at v1.5.0](https://github.com/1jehuang/jcode/blob/v1.5.0/crates/jcode-command-risk/src/lib.rs),
[paths.rs](https://github.com/1jehuang/jcode/blob/v1.5.0/crates/jcode-command-risk/src/paths.rs)).
Its stated rule is "classify by blast radius, not by command name": a denylist
of `rm -rf` "misses `find -delete`, `shred`, `truncate`, `dd`, and `>file`".
Destructive verbs (`rm`, `rmdir`, `shred`, `unlink`, `truncate`, `dd`, `srm`,
disk tools), conditionally destructive ones (`git clean`, `chmod -R`,
`chown -R`), `find … -delete` / `-exec rm`, and output redirections are
unwrapped from `sudo`, `env`, `xargs`, `timeout`, `nohup`, shell control words
and so on; their targets are expanded (`~`, `$HOME`, relative paths) and
classed as inside the working directory, under a temp dir, unresolvable, or
catastrophic (`/`, `$HOME` itself, credential stores such as `~/.ssh`,
system paths, device nodes). It biases to recall: "a false positive costs one
reflection turn; a false negative costs a home directory".

## Why it matters

Oxgraft's rails (GRAFT-0042, `crates/oxgraft-strategies/src/approval/rails.rs`)
turn an allow into a fresh ask for recursive forced `rm`, recursive
`Remove-Item`/`rd /s`, disk tools, `dd of=/dev/…`, fetch-to-exec, network
fetchers, encoded PowerShell and privilege escalation. They don't fire for
`find ~ -delete`, `find . -exec rm {} +`, `shred`, `truncate -s 0`,
`git clean -fdx`, `chmod -R 000 ~` or `rm -r ~` without `-f`; those are not
inert reads (GRAFT-0047 already refuses `find -delete` as inert), but an
earlier "always" for `find`, `git` or `chmod`, or an auto-edit/full-auto mode,
lets them run without a question. Rails exist precisely for that case.

## Hypothesis

Extending the rails with target-aware checks (destructive verb or flag, target
outside the workspace and temp dirs, or any target under home/credential/system
paths) asks before every command in a new red-team list (the examples above,
behind wrappers and in `sh -c`) while adding **no** new asks on the eval set's
recorded shell commands inside the workspace (`rm -r build`, `git clean -fd`
in the repo, `truncate` of a workspace log). Reject if more than 1 in 100
recorded workspace-local commands becomes a new ask.

Out of scope here: jcode's model "reflection" step (Oxgraft asks the user
instead) and its absolute deny of catastrophic targets even after a yes (a
possible follow-up; today a protected-path ask, GRAFT-0040, plus the user's
answer decides).

## Implementation

Iteration 370. A change to the risk rails only (no seam change, no new
strategy): `crates/oxgraft-strategies/src/approval/targets.rs`, called from
`shell_risk` (`rails.rs`), so it applies wherever the rails do:
`ordered_rules` (an allow rule or an earlier "always" becomes a fresh ask),
the interactive prompt (no "always" offered), `--yes` (declined, GRAFT-0149),
`inert_reads` and `approvals suggest`. Clean-room: written from jcode's
documented rule and the issue, no source consulted.

The rule, per simple command, found with the GRAFT-0117 unwrapping (behind
`timeout`/`env`/`xargs`/`nice`, in `sh -c` payloads, in `find -exec`, after
leading redirections):

- `rm`/`unlink`, `shred`, `truncate` and `dd of=` are a rail when a target is
  **outside** the workspace: `~…`, `$HOME`/`${HOME}`, an absolute path other
  than a named one under `/tmp` or `/var/tmp`, a drive path, a `..` that
  climbs out (lexically: `a/../b` stays inside), or any relative path after a
  `cd`/`pushd` that leaves the workspace (`cd`, `cd -`, `cd ..`, `cd /`,
  `cd "$DIR"`).
- Recursive ones (`rm -r` with or without `-f`, `find … -delete` and
  `find … -exec rm|shred|unlink|truncate|rmdir`, `shred`/`truncate`, and
  `chmod -R`/`chown -R`/`chgrp -R`) are also a rail on the **whole
  workspace** (`.`, `src/..`, `find` with no start or `.` and no name test), a
  **broad glob** (a glob whose first component names nothing: `*`, `.*`,
  `./*`, `{…}` lists with names are fine) or a path **only known when it
  runs** (`"$DIR"`). A single non-recursive file in a variable
  (`rm -f "$TMP"`) is not.
- `git clean` is a rail with `-x`/`-X` or with a path, `-C` or `--work-tree`
  outside, unless `-n`/`--dry-run`. `git clean -fd` is not.
- A part that can't be parsed (open quote) and mentions `rm`, `unlink`,
  `shred` or `truncate` is a rail.

Limitations: the rails don't know the workspace root, so an absolute path into
the workspace counts as outside (one extra question); targets fed by `xargs`
from a pipeline (`find ~ | xargs rm`) are not judged; output redirections
(`> ~/.bashrc`) are not covered. Reasons are fixed strings per kind of damage
(deletes / overwrites / permissions / ignored files), not the target itself,
because `shell_risk` returns `&'static str` to its four callers. `dd of=/dev/…`
was already a rail; `dd of=` outside the workspace is new.

Default behaviour: the rails are on by default (`ordered_rules` in
`profiles/default.toml`), so this changes what the default asks. It is a strict
tightening: it only turns an allow into an ask (and a `--yes` approval into a
refusal), never the other way. The eval smoke run (34/34 pass) has no
destructive commands among its 8 recorded shell commands, so no new asks there.

Tests (SPEC-0006 AC159, AC160): `targets::tests::
destructive_commands_outside_the_workspace_are_rails` (fails before the
change), `workspace_local_destructive_commands_are_not_rails`,
`target_rails_beat_allow_rules`, `reasons_name_the_kind_of_damage`,
`reach_classes`. Existing rail tests unchanged and passing.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

## Decision

Pending. Whether the rails keep growing or become an advisory question
layer behind the OS sandbox is proposed in
[ADR 0020](../../docs/adr/0020-os-sandbox-is-the-safety-boundary.md).

## Review fix (iteration 373)

Command substitutions were flattened into separate commands before the
targets were read, so `rm -r $(echo ~)` left the target `$`, a "named path
inside". Each `$(…)`, backtick pair, `<(…)` and `>(…)` (outside single
quotes) is now replaced by a placeholder that reads as a path only known when
it runs, or as outside when the substitution's own arguments name a path
outside (`$(echo ~)`, `$(ls -d ~/*)`), and its text is walked on its own; a
lone or trailing `$` is unknown too (SPEC-0006 AC161). Test:
`substitutions_are_targets_only_known_when_they_run` (the review's ten
command lines).

## Review fix (iteration 374)

`xargs`/`parallel` append the words they read from stdin as `{}`-like
"any text", which the rails read as a file `find` found (inside), so
`find ~ | xargs rm -r` and `xargs rm -r <<< ~` were no rail. Behind them a
stdin word (and any path only known when it runs) is now its own reach,
`Fed`, a rail for every destructive verb, non-recursive `rm` included; the
cost is one question on `find . -name '*.o' | xargs rm` (SPEC-0006 AC162).
Test: `destructive_verbs_fed_by_xargs_are_rails`.

## Review fix (iteration 375)

The name-test exemption for `find` from the workspace root looked for a test
anywhere in the expression, so `find . -delete -name x` (the delete runs
first), `find . ! -name x -delete` and `find . -path ./keep -prune -o
-delete` (both delete the workspace, `.git` included) were no rail. A name
test now counts only before the first action, and only when the expression
has no `!`, `-not`, `-o`, `-or` or `,` (SPEC-0006 AC163). Test:
`find_name_tests_count_only_before_the_delete_and_unnegated`.

## Review fix (iteration 377)

Globs with letters (`rm -r [a-z]*`, `*[a-z]*`, `{a..z}*`) were "named"
because their first component had an alphanumeric character. A glob is now
broad when it has no literal run of two or more characters outside `[…]` and
`{x..y}` (SPEC-0006 AC164; `a*` asks too). Also (AC165): `builtin cd` and
`command cd` count as `cd`; a command word only known when it runs is a rail
on home, root, `..` or, recursive, anything but a named inside path; and
`find -exec sh -c 'rm "$1"' _ {} \;` counts as `find`'s delete. Tests:
`broad_globs_with_letters_are_whole_workspace`,
`hidden_cds_dynamic_command_words_and_find_exec_scripts_are_judged`.

Still out of scope (not judged by target, so no rail beyond the existing
word rails): `rsync --delete` (and `--delete-after` …) to a path outside,
`mv ~ x` or `mv x ~/.bashrc`, a redirection that overwrites (`> ~/.bashrc`),
`cp /dev/null ~/.bash_history`, `ln -sf x ~/.profile`. Each destroys or
replaces data outside the workspace; they need their own verbs in the
target table (and, for redirections, the redirection targets the parser now
drops) before they can be rails without false alarms.

Since review fix 470 some are rails by coarse rules: `rsync` with
`--delete…`/`--remove-source-files`, `tar --remove-files` and `zip -m`
reaching anything but a named path inside, and `mv` or `ln` of such a path
followed by a delete (`mv ~ trash; rm -r trash`). Still out of
scope: `mv`/`ln -sf` onto a path outside (`mv x ~/.bashrc`), overwriting
redirections, `cp /dev/null ~/.bash_history`, and interpreters
(`awk 'BEGIN{system(…)}'`, `perl -e`, `vim -c '!…'`).

## Review fix (iteration 376)

Models habitually write `cd /abs/workspace && rm notes.txt`; the rails didn't
know the workspace root, so every such command asked "outside the workspace"
every time. `OrderedRules::in_workspace(root)` (also used by `InertReads`)
and `shell_risk_in(command, roots)` now take the root the CLI already has
(the canonical workspace, the worktree with `--worktree`); `--yes`, the
approval prompt and `approvals suggest` pass it too. An absolute path under
the root (component boundary, `..` resolved lexically, no glob in the root
part) is judged like the relative path it names, and `cd` there stays inside;
everything else is unchanged, and without a root nothing changes (SPEC-0006
AC166). The approval seam was not touched: the root reaches the rail check
when the strategy is built, so no ADR was needed. Tests:
`absolute_paths_under_the_workspace_root_are_inside`,
`policies_built_for_a_workspace_judge_paths_under_it_as_inside`,
`unattended_approvals_know_the_workspace_root`.

## Review fix (iteration 382)

The review of 373–380 found that a `cd` the shell runs itself, but behind a
reserved word, a brace group, `eval` or `time`, was missed, so the relative
deletes after it read as inside: `if cd ~; then rm -r x; fi`,
`{ cd /; } ; rm -r etc`, `eval cd /; rm -r etc`, `time cd /; rm -r etc` and
five more passed. `leaves_workspace` now skips reserved words (and `time`)
before the `cd`; `walk` returns what it learnt and the outer walk keeps a
nested `away` when the wrapper runs in the same shell (reserved words,
`eval`, `command`/`builtin` other than `-v`, `case` arms), not for `sh -c`,
`xargs` or other new processes; brace group words are split like
parentheses. Also: once `CDPATH` appears on the line, every `cd` leaves
(`CDPATH=/ cd etc && rm -r x`). A strict tightening (SPEC-0006 AC167).
Test: `cds_behind_keywords_groups_eval_and_time_leave_the_workspace`.

## Review fix (iteration 383)

`${HOME` with an operator (`${HOME:-x}`, `${HOME%/}`, `${HOME?}`) read as a
path only known when it runs, so a single-file `rm`, `shred` or `truncate`
of a dotfile passed. Now `$HOME`/`${HOME` followed by any non-name
character is home. Also from the review: a `find` name test with a broad
pattern (`-iname '*e*'`, `-name '[a-z]*'`) no longer counts as naming
anything, and a workspace root that is (or holds) the home directory is not
used, so absolute paths into home stay outside like `~` paths. A strict
tightening (SPEC-0006 AC168). Test:
`home_expansions_broad_find_names_and_home_roots_are_outside`.

## Review fix (iteration 387)

The review of 382–386 found that a command held in a variable got no rail at
all (`x='rm -rf ~'; $x`, `set -- rm -r ~; "$@"`, `IFS=,; x=rm,-r,/etc; $x`),
and single-file deletes through one passed (`f=~/.bashrc; rm "$f"`,
`p=../x; rm $p`, `rm $OLDPWD/.bashrc`). The walk now records assignments
(plain, `export`/`local`/`declare`/`typeset`/`readonly`) and `set --` and
writes their values in place of later expansions (quoted or split on `IFS`),
kept across same-shell wrappers like `cd` is; `$OLDPWD` is outside. Where
that can't follow the value (arrays, `read`), a command word or `eval` word
only known when it runs is a rail when a quoted word, here-string or
assignment on the line mentions a destructive verb. A lone `$(mktemp …)` is a
temp path, so the common `d=$(mktemp -d); rm -r "$d"` no longer asks
(SPEC-0006 AC169). Tests: `variables_set_on_the_line_are_expanded`,
`review_must_stay_safe_commands_are_not_rails`.

## Review fix (iteration 388)

Pipes and process substitutions into a shell were not walked: `echo 'rm -r
~' | sh`, `sh <(echo rm -r ~)`, `source /dev/stdin <<< 'rm -r ~'`,
`eval "$(echo rm -r ~)"`, `echo 'rm -r ~' | at now` and seven more had no
rail. A code sink (a shell reading stdin or a substitution, `source`/`.` of
one, `at`/`batch`, `eval`/`sh -c` of a substitution) now walks the text that
feeds it when that is an `echo`/`printf` (before the `|`, or in the
substitution) or a here-string; anything else fails closed: a rail when a
destructive verb is anywhere on the line (SPEC-0006 AC170). Test:
`shells_fed_by_pipes_and_substitutions_run_what_feeds_them`.

## Review fix (iteration 389)

Wrappers the reader doesn't know returned `Plain` and were skipped:
`uv run rm -r ~`, `npm exec -- rm -r ~`, `fakeroot`, `systemd-run`,
`noglob`, `caffeinate -i`, `valgrind`, `nix-shell --run '…'`,
`tmux new -d '…'`, `xterm -e`, `wsl`, `expect -c` and more had no rail. A
recall fallback now judges, for an unknown command, the words from each
later destructive verb as that command, and walks each argument that holds
a command line mentioning one as a script. Printers, pattern tools and
version control are left out so commit messages and searches stay quiet
(SPEC-0006 AC171). Test: `unknown_wrappers_are_judged_from_their_destructive_words`.

## Review fix (iteration 390)

A brace list read as one named word, so an alternative starting with `~` or
`/` hid behind a harmless first one: `rm -r {~,x}`, `rm {x,~/.bashrc}`,
`rm -r {/etc,x}` passed. `reach` now expands comma brace lists lexically
(nested, at most 64 words) and takes the worst alternative (SPEC-0006
AC172). Test: `brace_alternatives_are_targets_of_their_own`.

## Review fix (iteration 391)

`env -C ..`/`env --chdir=..` and `git -C ..` change directory without a
`cd`, so `env -C .. rm -r ws` and `git -C .. rm -r ws` read as deleting a
named path inside. `env`'s chdir now counts like a `cd` for the command it
runs, and `git rm` (not `--cached`) is judged like `rm` with `-C` or
`--work-tree` outside making its paths outside (SPEC-0006 AC173). Test:
`env_and_git_directory_flags_move_like_cd`.

## Review fix (iteration 392)

`find -exec` only counted deletes, so `find ~ -exec chmod 000 {} +`,
`find ~ -exec chown nobody {} +` and `find ~ -type f -exec cp /dev/null {}
\;` passed. Permission and owner changes and copies from `/dev/null` are now
judged like `-delete` (starting points, name tests), with their own reason
(SPEC-0006 AC174). Test: `find_exec_permission_changes_and_emptying_are_judged`.

## Review fix (iteration 393)

Delete commands under other names had no rail: `rimraf ~`, `npx rimraf ..`,
`pnpm dlx rimraf ~`, `npx del-cli ~`, `srm -r ~`, `wipe -r ~`, and `grm`/
`gnurm -rf ~` (GNU `rm` on macOS) escaped the GRAFT-0042 `rm -rf` word rail
too. They are now verbs (`rimraf`/`del-cli` always recursive), in the
target rails, the recall fallback, `find -exec` and the word rail
(SPEC-0006 AC175). Test: `other_delete_commands_are_verbs`.

## Review fix (iteration 394)

Extglobs were split like subshells (`rm -r !(src)` became the target `!`)
and their `|` like a pipe, so `rm -r !(src)` and `rm -r @(x|..)` passed. An
extglob now stays in its word (its pattern is any text), `!(…)` reads as
`*` and the other forms as their alternatives, judged like brace lists;
more than 64 expanded words fail closed (SPEC-0006 AC176). Tests:
`extglobs_are_broad_or_alternatives`, `expansions_past_the_limit_are_outside`.

## Review fix (iteration 395)

Any `..` read as outside even after a `cd` into a subdirectory, so
`cd sub && rm -r ../build` and `cd crates/x && rm -r ../../target` asked
every time. The walk now keeps how many named levels below the root the
last `cd` (or `env -C`) went, and resolves relative targets lexically from
there; a `cd` out, to an unknown place or with `CDPATH` still makes every
relative path outside. No existing rail test changed. Caveat: like `cd`
itself this is lexical, so a symlinked subdirectory (`cd link && rm -r
../x`) is judged by its name, not where it points (SPEC-0006 AC177). Test:
`cds_inside_the_workspace_are_followed_lexically`. Follow-up: a `popd` after
a tracked `cd` went back to an untracked place, so `pushd sub && popd && rm
-r ../x` read as inside; `popd` now resets to the root.

## Review fix (iteration 396)

`sh -c 'shred -u "$0"' ~/.bashrc` passed: `$0` was a word only known when
it runs, which is no rail for a single file. The words after a `sh -c`
script now stand for its `$0`, `$1`… (and `"$@"`) when the script is walked
(SPEC-0006 AC178). Test: `shell_script_arguments_are_its_positional_parameters`.

## Review fix (iteration 400)

A part of only assignments and redirections (`FOO=1 > out.txt`,
`x=1 2>&1`, `FOO=bar <<< hi`) has no command word, and the walk indexed
`args[0]` to see whether it was `xargs`: a panic on every such command,
which ended the session when an allow rule matched. It now looks at the
first word only when there is one (SPEC-0006 AC193). Test:
`assignments_with_only_redirections_are_judged_without_panicking`.

## Review fix (iteration 401)

The rails run on every bash call, and some inputs took exponential time or
memory: a brace list past 64 words handed its parent a one-word stand-in, so
the parent never hit the limit (`rm ` + `{a,b}`×26: 27 s), extglobs doubled
alike, `x=$x$x` doubled a variable per step, and a `printf` format reused
for 10k arguments fed to `sh` built 200 MB. Expansion is now a worklist that
counts every word and byte it makes against the word's limits and a 256 KiB
budget for the whole line (past either: outside, or a rail); variable and
positional values over 4 KiB are only known when they run; printed output
past 64 KiB is a rail. Matching brackets in `broad`, in a word's pattern and
`!(` in group flattening scanned ahead per bracket (quadratic); each is now
one pass (SPEC-0006 AC194). Test:
`pathological_expansions_finish_quickly_and_fail_closed`.

## Review fix (iteration 402)

Following `cd` lexically (395) assumed every `cd` ran and stayed: `(cd sub);
rm -r ../x`, `cd nosuchdir; rm -r ../x`, `cd buidl || true; rm -r ../x`,
`cd sub & rm -r ../x`, `f() { cd sub; }; shred -u ../notes` and
`pushd sub; pushd +1; shred -u ../../.bashrc` were allowed, though each was
a rail before. A `cd` now deepens only what it chains to with `&&` in the
same shell; any other separator, or the end of a subshell, puts `..` back
at the root (shallower is the safe side). `pushd`/`popd` of a stack entry
leave. The bash tool drops an inherited `CDPATH`, which could send `cd sub`
outside (SPEC-0006 AC195). Test: `cds_hold_only_for_what_they_chain_to`.
One earlier test case moved: `{ cd sub; }; rm -r ../build` is now a rail
(the `cd` may have failed); `{ cd sub; } && rm -r ../build` stays allowed.

## Review fix (iteration 403)

Variable tracking (387) let the last assignment in the text win whatever
the control flow: `x=~; true || x=sub; rm -r "$x"`, `x=~; (x=sub); rm -r
"$x"`, `x=~; if false; then x=sub; fi; …`, `x=sub & …`, `echo | x=sub`,
`unset x`, `shift`, `x+=/../..`, `declare -n x=HOME` all read as the
harmless value, though each was a rail before 387. Now only an assignment
that runs whenever the line gets there, in this shell, sets a known value;
other settings and `unset`, `shift`, `read`, `mapfile`, `printf -v`, `for
NAME in`, `let`, `${x:=…}`, namerefs, `source` and `eval` of unknown text
make the name unknown, and a name a loop, function body, group or branch
sets anywhere on the line is unknown throughout (the text's order says
nothing about which value holds where there). Appends to a known value are
followed (SPEC-0006 AC196). Test:
`variables_set_where_they_may_not_hold_are_unknown`.

## Review fix (iteration 407)

`mktemp` output stood for a temp path wherever it appeared, so
`d=$(mktemp -d); rm -r "$d"/*` and `rm -r "$(mktemp -d)"/*` were inside;
if `mktemp` fails they are `rm -r /*`. Only the bare output is inside now;
a suffix makes the word only known when it runs (a climb out stays
outside) (SPEC-0006 AC200). Test: `mktemp_output_with_a_suffix_is_unknown`.

## Review fix (iteration 408)

The recall of unknown runners judged the paths after `docker exec`,
`docker compose exec` and `kubectl exec` as host paths, so
`docker exec app rm -r /app/node_modules` asked. Paths a command in a
container deletes are now not host targets (signals still count; a
container may share the host's pids; `docker run -v ~:/x` stays out of
scope) (SPEC-0006 AC201). Test: `container_exec_paths_are_not_host_targets`.

## Review fix (iteration 409)

Any quoted text naming a destructive verb made every command word only
known when it runs a rail, so `git commit -m "rm dead code" && $EDITOR
notes.md` asked. A command word that only expands a variable the line never
sets (by assignment, `read`, `for`, `printf -v`, `mapfile` …) comes from the
environment and can't be that text, so it no longer counts (SPEC-0006
AC202). Test: `environment_commands_are_not_text_on_the_line`.

## Review fix (iteration 420)

A command counted as run in a container when `exec` was any of its words,
so `docker run --rm --name exec -v "$HOME:$HOME" alpine rm "$HOME/.bashrc"`
was allowed. `exec` must now be the subcommand, after only global options
this knows (SPEC-0006 AC206). Test: `container_exec_must_be_the_subcommand`.

## Review fix (iteration 421)

Only a `CDPATH` named on the line made a `cd` go anywhere, so code the line
can't read that may set it (`source ./env.sh; cd etc && rm hosts`,
`eval "$SETUP" && cd etc && rm hosts`), `shopt -s cdable_vars` and a
`BASH_ENV` startup file were missed. Each now counts like `CDPATH`, and the
`bash` tool also drops an inherited `BASH_ENV` and `ENV` (SPEC-0006 AC207).
Tests: `cds_after_unknown_setup_code_may_go_anywhere`,
`shell_startup_variables_are_not_inherited`.

## Review fix (iteration 422)

A name set where it may not hold (`true && F=~/.bashrc`, `{ F=…; }`, a
branch or function body) became "only known when it runs", which the
single-file rails (`rm`, `rm -f`, `shred`, `truncate`) and `kill` treat as
fine, so `true && F=~/.bashrc; rm $F` and `{ P=-1; kill $P; }` were
allowed; so was a value past the 4 KiB cap (`F=~////…/.bashrc; rm $F`).
Each name now keeps the set of values it may hold, and a command is judged
with each (worst wins, at most 64 mixes, more is a rail); a value too long
to follow that isn't a plain relative name is a rail (SPEC-0006 AC208).
Test: `values_that_may_hold_are_each_judged`.

## Review fix (iteration 423)

Every lookup of a variable scanned all names set so far, and every copy of
them (for a substitution, a script or another reading of a command) copied
them all, so ~300 KB of assignments in `{ }` took more than a second, and
much longer once every value a name may hold was followed (422). Names now
live in a hash map shared between copies, with only the names set since a
copy kept apart; line-wide sets are shared too, and the values kept per
name are capped (SPEC-0006 AC209). Test:
`many_assignments_are_judged_in_linear_time`.

## Review fix (iteration 440)

`shift 3` past the end of the positional parameters emptied them, but a
POSIX shell (and bash) leaves them unchanged, so
`set -- /../../etc; shift 3; rm -r "sub$1"` and
`set -- -1 x; shift 3; kill "$1"` were allowed. Coarse rule: any `shift`
with a count may leave the parameters as they were, move them down or
make them anything (SPEC-0006 AC210). Test:
`counted_shifts_may_leave_the_parameters_as_they_were`.

## Review fix (iteration 441)

Prefix assignments were read as reaching only their command, but before a
POSIX special builtin they persist (`x=sub; x=~ :; rm -r $x`,
`x=-1 :; kill $x` were allowed). Before `:`, `eval`, `export`, `set`,
`shift`, `readonly`, `.`, `exec`, `source`, `trap`, `unset`, `return`,
`break`, `continue`, `times` and `exit` they now count as uncertain sets
(SPEC-0006 AC211). Test: `assignments_before_special_builtins_persist`.

## Review fix (iterations 442 and 443)

The value sets of 422 made lines slow and noisy. A name of 63 values read
by many assignments (`aa=$a; ab=$a; …`) walked 63 readings per part, each
copying and merging the names: 5.6 KB took 9 s (442). And a command whose
variables had more than 64 mixes was a rail even for `echo` (four names
set in branches, 81 mixes), 443. The reviewer judged that more modelling
precision keeps creating problems, so both are fixed by coarser rules:
assignment-only parts give each name the values its own word reads with
(shared, not copied, for `b=$a`), values are looked up once per command,
and every extra reading costs a fixed share of the budget; a command that
never runs its words (`echo`, `cp`, `grep` …) is judged once, unexpanded;
past the cap any other command is read once if it is a plain program and
no mix of one word's values names a destructive verb or a signaller, else
it is a rail (SPEC-0006 AC212, AC213). Tests:
`many_reads_of_a_name_of_many_values_are_judged_quickly`,
`many_mixes_rail_only_commands_that_may_destroy`; the 422 test that an
`echo` of 128 mixes is a rail now checks `rm -r` (and that `echo` is not).

## Review fix (iteration 446)

421 made a `cd` go anywhere after any `source`/`.`, so the everyday
`source .venv/bin/activate && cd sub && rm -r build` asked. A single
virtualenv activate script named by a relative path in the workspace
(`…/bin/activate`, `…/Scripts/activate`, no `..`, no expansion) is now
exempt: it sets `PATH`, `VIRTUAL_ENV` and the prompt, not `CDPATH`. Every
other sourced file still counts as unknown code (SPEC-0006 AC216). Test:
`virtualenv_activation_keeps_cds_followed`.

## Review fix (iteration 462)

`Table.ifs` split unquoted expansions on `IFS` only when the line set it
to one known value; anywhere else (`true && IFS=,`, `{ IFS=,; }`,
`IFS=$1`, `read IFS`, `printf -v IFS ,`, `IFS=, :`) it split on spaces, so
`X=rm,-r,/home/me; $X` ran `rm -r /home/me` in dash while the walk saw one
word. 443's judge-once path widened it (`uv run $X $A $B …` past 64
mixes). The reviewer asked for a coarse rule, not more modelling: when the
line may change `IFS` for later commands and it may hold anything but one
known literal value, a command that expands anything unquoted is a rail
(SPEC-0006 AC217). Splitting on every punctuation character instead was
rejected: `IFS` may be `.`, `-` or a letter. Test:
`unquoted_expansions_split_on_an_unknown_ifs_are_rails`.

## Review fix (iteration 463)

Aliases were not modelled (`alias` was only a builtin that changes the
shell in the 443 list), but dash expands an alias defined in an `sh -c`
script in its later lines: `alias x='rm -r'`⏎`x /home/me`,
`alias echo='rm -r'`⏎`echo /home/me` and `alias x=kill`⏎`x -1` were
allowed. Any alias definition is now a rail (SPEC-0006 AC218), the
simplest rule the review offered; tracking what later words an alias
replaces would be more modelling. Test: `alias_definitions_are_rails`.

## Review fix (iteration 465)

441 kept assignments before a special builtin, but only when the command
word was written as one; a command word only known when it runs may be
`:` too, and dash keeps the assignments then: `x=sub; x=~ $(echo :); rm
-r $x` and `x=sub; x=~ $E; rm -r $x` were allowed. Assignments before a
command word with an expansion, substitution or glob now persist as
uncertain values (SPEC-0006 AC220). Test:
`assignments_before_a_dynamic_command_word_may_persist`.

## Review fix (iteration 467)

A glob in a runner's program position named nothing the recall knew:
`uv run /bin/r[m] -r /home/me`, `uv run /usr/bin/pkil? node` and
`X='/bin/r[m]'; uv run $X …` were allowed. A glob that may match a judged
program (a destructive verb, `find`, `chmod` …, or a signaller) is now
judged as each such program too, as a command word and behind a runner;
an expansion or other glob where a runner expects its program (the first
non-option word after its last run verb) is a command word only known
when it runs, judged like `${RM:-rm}` (SPEC-0006 AC222). Taking the first
word after any runner's name instead made `scp "$FILE" ~/backup/` a rail,
so only run verbs count there. Test:
`globs_and_expansions_where_a_runner_expects_its_program_are_judged`.

## Review fix (iteration 468)

Bash's arithmetic runs a command substitution in an array subscript even
from quoted text or a variable's value: `test -v 'a[$(touch p)]'`,
`[[ 'a[$(touch p)]' -eq 1 ]]` and `X='a[$(touch p)]'; echo $((X))` ran
`touch p` (or `rm -r ~`) unseen. Any text on the line with `$(` or a
backquote inside a subscript (`name[…]`), or `[$(`, is now a rail; and,
for the minor case `echo $((X=-1)); kill $X`, a line that assigns in
arithmetic and names a signal sender is one too (SPEC-0006 AC223). Test:
`substitutions_in_array_subscripts_are_rails`.

## Review fix (iteration 469)

The list of programs that "never run their words" held some that do:
`rg --pre rm x ~` runs `rm` on each file, `man -P CMD`, `MANPAGER=CMD
man`, `jj util exec -- rm -r ~`, `hg --config 'hooks.pre-status=…'`, `svn
--config-option …editor-cmd=…` and `gh alias set --shell` all ran their
command unjudged, and `tar --checkpoint-action=exec=CMD` hid it behind a
second `=`. Removing those programs from the list outright made commit
messages rails (`gh pr create --title 'rm -r ~ is gone'` must stay
allowed), so each keeps its place except where a word that runs a command
is present: `--pre`/`--pager` are a rail on any program; the subcommands
and settings named above make the program judged like an unknown runner;
every `=` of an argument starts a value judged as a script; and an
assignment to a variable a program reads a command from (`*PAGER`,
`*EDITOR`, `VISUAL`, `*COMMAND`, `LESSOPEN` …) has its value judged
(SPEC-0006 AC224). Interpreters (`awk 'BEGIN{system(…)}'`, `perl -e`,
`vim -c '!…'`) stay out of scope. Test:
`commands_named_in_options_and_configuration_are_judged`.

## Review fix (iteration 470)

A link or a move made a delete's target look inside: `ln -s ~ x; rm -r
x/*`, `ln -s /home/me lnk && rm -r lnk/*`, `mv ~/.ssh build; rm -r build`
and `mv ~ trash; rm -r trash` were allowed, as were `rsync -a --delete
empty/ ~/`, `tar --remove-files … ~/docs` and `zip -rm x.zip ~/docs`
(listed as out of scope). Coarse rules without following names
(SPEC-0006 AC225): where a delete is named later on the line (in a
substitution, or anywhere on a line with a loop or a function), `ln`/`mv`
of anything but a named inside path is a rail, so `rm -r build && ln -s
../shared/build build` stays allowed; `rsync --del…`/`--remove-source-files`,
`tar --remove-files` and `zip -m` are delete verbs for every non-option
word. The out-of-scope list under iteration 377 is updated. Test:
`links_moves_and_archivers_that_delete_outside_are_rails`.

## Review fix (iteration 471)

443's per-word check of the mixes of a command past 64 mixes charged the
budget only for the text of known values, so words whose values were
empty or unknown (`true && A= B= …; cargo build $A$B…$J`, 1,024 mixes a
word) were free: 1.5 KB took 140 ms and 12 KB about a second in a release
build. Each mix now costs the word's length and at most 4,096 are checked
per command; past either the command is a rail (SPEC-0006 AC226). Test:
`many_word_mixes_of_empty_values_are_judged_quickly`.

## Review fix (iteration 472)

446's exemption took any relative `…/bin/activate` as a virtualenv's, so
`source node_modules/x/bin/activate`, a script a package ships, didn't
make a later `cd` go anywhere. Only `.venv`, `venv`, `env` or `.env` at
the top of the workspace, followed by `bin/activate` or
`Scripts/activate`, is exempt now (SPEC-0006 AC227). Test:
`only_top_level_virtualenvs_are_activation_scripts`.

## Review fix (iteration 474)

462 read `IFS` from the walk only where the text named `IFS`, so a name
split by quotes or built when the line runs (`eval I''FS=,`, `export
I""FS=,`, `x=I; eval ${x}FS=,`) set `IFS` for the walk but the split used
the default, and `X=rm,-r,/home/me; $X` was allowed (a rail before 462;
`dash` splits on `,` there). The value the walk learned now counts first;
the text scan (also on the text with quotes and backslashes removed) only
makes it stricter, and a line that may build an assigned name leaves
`IFS` unknown (SPEC-0006 AC229). Tests:
`ifs_set_through_quotes_or_built_names_is_followed`,
`unquoted_expansions_split_on_an_unknown_ifs_are_rails`.

## Review fix (iteration 475)

467 read a glob holding `/` as each judged program it may match wherever
it stood on an unknown program's line, so `src/*` (whose base `*` matches
every name) made `black src/* tests/*`, `du -sh node_modules/* | sort -h`,
`scp dist/* host:/var/www/` and `for d in packages/*; do …; done` ask
("signals processes") and `mytool src/* --out ~/out` read as `rm --out
~/out`. Outside the runner's program slot a path glob now counts only
where its text may leave the workspace (absolute, `~`, `..`, an
expansion or a `mktemp` output, whole or after an `=`), as a relative
path names workspace files, not a system
program (SPEC-0006 AC230). Tests:
`globs_and_expansions_where_a_runner_expects_its_program_are_judged`,
`everyday_commands_stay_allowed_after_the_coarse_rules`.

## Review fix (iteration 476)

468 took `[$(` anywhere as a substitution in an array subscript, so
everyday log lines (`echo "[$(date +%T)] building" && cargo build`, `log()
{ echo "[$(date)] $*"; }`) asked, and `${arr[$((i+1))]}` did too, as `$((`
read as a substitution. A `[` now needs a name character before it, or
arithmetic (`((`) on the line, and `$((` whose first `)` starts `))` is
arithmetic; `$((rm -r ~) )`, a substitution to bash, still counts. The scan
stays one pass from the right (SPEC-0006 AC231). Test:
`substitutions_in_array_subscripts_are_rails`.

## Review fix (iteration 478)

467's glob matcher read `[[:lower:]]` as the set of the characters `[`,
`:`, `l`, `o` …, so `/bin/[[:lower:]]ill -9 -1` and `uv run
/bin/k[[:lower:]]ll -9 -1` (signal every process of the user) were
allowed. A class holding `[:…:]`, `[=…=]` or `[.….]` now matches any
character, negated or not, which fails closed without modelling the
classes (SPEC-0006 AC233). Test:
`globs_and_expansions_where_a_runner_expects_its_program_are_judged`.

## Review fix (iteration 479)

468's `arithmetic_assigns` searched from each `((` to the end of the line
for its `))`, so `echo ` and 60,000 `((` took 3.1 s in a release build
(the same kind of scan as 473). A `((` inside a checked text ends at the
same `))`, so the scan goes on from that `))` and checks each byte once:
28 ms now (SPEC-0006 AC234). The text with quotes removed (474, 477) is
built once and scanned only where it differs. Tests:
`pathological_expansions_finish_quickly_and_fail_closed`,
`substitutions_in_array_subscripts_are_rails`.

## Review fix (iteration 480)

470 counted only deletes written after the link on the line, so a delete
that runs later anyway (`trap 'rm -r x/*' EXIT; ln -s /home/me x`, `(sleep
1; rm -r x/*) & ln -s /home/me x`) and overwrites through the link (`ln -s
/home/me/.bashrc x; echo > x`, `mv /home/me/.bashrc x; : > x`) were
allowed. Coarsely: a `trap` or a background `&` makes a delete anywhere on
the line count for every part, and an output redirect (not to `/dev/null`
or a descriptor), `tee`, `cp`, `dd`, `install` or `sed -i` counts as a
delete for the `ln`/`mv` rule (SPEC-0006 AC235). Test:
`links_moves_and_archivers_that_delete_outside_are_rails`.

## Review fix (iteration 481)

470 counted the word `clean` as a delete, so `ln -sf
"$(pwd)/target/release/app" ~/.local/bin/app && cargo clean` asked.
`cargo clean`/`make clean` delete build output, not what a link names;
the word no longer counts (SPEC-0006 AC236). Test:
`links_moves_and_archivers_that_delete_outside_are_rails`.

## Review fix (iteration 482)

469 and 470 matched the options they judge exactly, but GNU getopt takes
unambiguous prefixes: `tar --remove -czf x.tgz /home/me/docs`, `man
--pag='rm -r /home/me' ls` and rsync's old `--remove-sent-files` were
allowed, as were `GIT_EXTERNAL_DIFF=…`/`GIT_ASKPASS=…` and `git -c
core.pager='rm -r /home/me' log` (the deny-rule reading of git config,
AC53, isn't a rail). The judged options now count in their unambiguous
abbreviations (only for `man`/`ack` for `--pager`: `--page 2` is common
elsewhere), the variable list has `DIFF`, `ASKPASS` and `GIT_SSH`, and the
value of a program-running `git -c` key is judged as a script (SPEC-0006
AC237). Test: `commands_named_in_options_and_configuration_are_judged`.

## Review fix (iteration 483)

463 railed every alias definition, so `alias ll='ls -la'` asked. An alias
that only lists, prints or searches (plain words led by `ls`, `grep`,
`cat` …, no judged program, no trailing blank, which would expand the next
word as an alias) under a new name stays allowed; a name the rails read in
their own way (`alias cd=ls` would make a later `cd sub && rm -r ../x`
leave the workspace) or any other value is still a rail (SPEC-0006
AC238). Test: `alias_definitions_are_rails`.

Review fix (iteration 521, gap noted by reviews 508 and 513): `gh alias
set k '!kill -9 -1'`, `git config alias.k '!rm -rf ~'` and `git -c
alias.k='!rm -rf ~' k` were allowed: the alias body's leading `!` hid the
verb from the mention checks (`gh alias set --shell` was already judged).
The shell body of a `gh` or `git` alias is now walked as a script; a `gh`
alias read from stdin is a rail where the line reaches out; aliases of
other `gh`/`git` words stay allowed (SPEC-0006 AC262). With 519 and 520,
24 everyday xargs/gh/git-alias commands are pinned as allowed and the new
checks are growth-tested (AC263). Corpus (54 140 commands, 519–521): 0
rail-to-allowed, 174 allowed-to-rail (reproducers or random fuzz), no
panics, none over 200 ms. Tests: `shell_aliases_of_gh_and_git_are_judged_as_scripts`,
`everyday_xargs_and_alias_commands_stay_allowed`,
`earlier_word_xargs_and_alias_checks_grow_linearly`.

Review fix (iteration 522, review 522 S1): an alias body was walked with
the outer line's (empty) positional parameters, so `git -c
alias.k='!rm -rf' k ~` (git appends the alias's arguments) and `gh alias
set k '!kill "$@"'` were allowed. The body is now walked with unknown
positional parameters, git's with `"$@"` appended as git runs it, and a
body that names a destructive verb or a signaller is a rail whatever it
reads (coarse; SPEC-0006 AC264). Test: `alias_bodies_run_with_unknown_arguments`.

Review fix (iteration 523, review 522 S2): `gh alias set` read the first
word after NAME as the body even when it was a flag or `--`, so `gh alias
set k --clobber '!kill -9 -1'` and `gh alias set k -- '!…'` were allowed,
and `gh alias import` (YAML of `!` aliases) wasn't read at all. Flags are
now skipped in any position, `--` ends them, and `gh alias import` and an
alias from stdin are a rail on any line (SPEC-0006 AC265). Test:
`gh_alias_flags_anywhere_and_imports_are_read`.

Review fix (iteration 524, review 522 S3): git config from the environment
wasn't read by the rails, so `GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=alias.k
GIT_CONFIG_VALUE_0='!rm -rf ~' git k`, `GIT_CONFIG_PARAMETERS`,
`--config-env=alias.k=K` and an env-set `core.pager` (482 covered only
`-c` and `GIT_PAGER`) ran on one line. Coarse rule: a `GIT_CONFIG_KEY_n`
naming an alias, a program-running key or an expansion, any
`GIT_CONFIG_PARAMETERS`, a config-file variable other than `/dev/null`,
and `--config-env` of such a key are a rail (SPEC-0006 AC266). Test:
`git_config_from_the_environment_is_judged`.

Review fix (iteration 529, review 522 C3): only `-c` settings were judged,
so `git config core.fsmonitor 'kill -9 -1'` (run by every later `git
status`), `core.pager`, `core.sshCommand`, `include.path ../x` and
`printf '[alias]\n\tk = !kill -9 -1\n' >> .git/config` were allowed.
Coarse rule: `git config KEY VALUE` of a program-running key and a write
to git's config files or hooks are a rail; reads, other keys and a plain
pager or editor stay allowed (SPEC-0006 AC271). It matters outside the OS
sandbox, which keeps `.git` and home read-only. Test:
`persistent_git_program_settings_are_rails`.

Review fix (iteration 530, review 522 C4): an alias body built by a
substitution was walked as its unexpanded text, so `git config alias.k
"!$(cat f)"` and `gh alias set k "!$(printf 'kil')l -9 -1"` were allowed.
An alias value with an expansion or substitution outside single quotes is
now a rail on any line (SPEC-0006 AC272). Test:
`alias_bodies_from_expansions_are_rails`.

Review fix (iteration 538, review 534 C2 and C4): 529's write check
tested substrings of the whole command, so it missed `cp x .git//hooks/p`,
`.git/HOOKS`, `.gi?/hooks`, `d=.git/hooks; cp x $d/p`, `cd .git/hooks &&
cp ../../x pre-commit`, submodule and worktree gitdirs, `tar -C .git` and
`unzip -d .git/hooks`, while it asked for reads such as `cp .git/config
/tmp/x` and `sed -n 1,5p .git/config` (the marker was in the source). It
is now one predicate on each place a command writes (redirect targets,
`cp`/`mv`/`ln`/`install`/`rsync` destinations, `tee`, `dd of=`, `sed -i`,
`tar -C`, `unzip -d`), judged after variables are expanded, on a
normalized path (`//`, `/./`, `..`, case), with a tracked `cd` into
`.git`, glob matching, and expansions marked on lines that name the git
directory. SPEC-0006 AC280. Test:
`git_config_and_hook_writes_are_judged_by_where_they_write`.

Review fix (iteration 539, review 534 C5): `git --work-tree=~ clean -fd`
was a rail but `GIT_WORK_TREE=$HOME git clean -fd`, `git -c
core.worktree=$HOME reset --hard`, `git --work-tree=~ stash -u` and `git
config core.worktree ~` were allowed. `GIT_WORK_TREE` (before the command
or persisting on the line) and `-c core.worktree=` now read like
`--work-tree`; `stash -u`/`-a` and `reset --hard` from an outside work
tree are rails like `clean`; `core.worktree` is a redirecting key for
AC271. SPEC-0006 AC281. Test: `git_work_tree_moves_are_judged_alike`.

Review fix (iteration 540, review 534 M1): AC271 asked for everyday git
settings: a pager or editor with flags (`core.pager 'less -R'`,
`core.editor 'code --wait'`), built-in credential helpers (`store`,
`osxkeychain`, `cache --timeout=…`), `core.fsmonitor true`, `pager.branch
false`, `core.pager ''`, `gpg.program gpg2` and plain `insteadOf`
rewrites. These are now allowed when the program is a known viewer or
helper by name with plain options; a metacharacter, expansion, `!` helper
or an unknown program still asks. SPEC-0006 AC282. Test:
`everyday_git_settings_stay_allowed`.

Review note (iteration 541, review 534 M2 and M3): AC271 now says that
it is surface-level. Hook managers that install hooks inside the tool
(`npx husky init`, `pre-commit install`, `lefthook install`, `git lfs
install`) are not caught. The same change written on the line asks once
(`git config core.hooksPath .husky`, `cp scripts/pre-commit
.git/hooks/`). AC268 now lists the interpreter one-liners that only read
command output (`python3 -c "…check_output(…)"`, `perl -e 'print
`date`'`, `awk '{ print | "sort -u" }'`). They still ask, which is coarse
by design. No code change.

Review fix (iteration 544, review 534 C2 follow-up): AC280's glob match
let `*` match dot names, so `cp /dev/null ~/*` read as a write to
`~/.gitconfig`. A glob now matches a dot name only when it starts with
`.`, as the shell globs (`cp x .gi?/hooks/p` still asks). SPEC-0006
AC285. Test: `git_config_and_hook_writes_are_judged_by_where_they_write`.

Review fix (iteration 545, review-544 S2, a regression from 540): AC282
accepted any program whose basename was a known viewer and any plain
option, so `git config --global core.pager /tmp/less` (an agent-written
program) and `core.pager 'delta --pager=id'` were allowed. The value now
has to be a bare name found in `PATH` with only options listed for that
program (`less -R`, `code --wait`, `cache --timeout 7200`). SPEC-0006
AC286. Test: `everyday_git_programs_are_bare_names_with_listed_options`.

Review fix (iteration 546, review-544 S4, a regression from 538): `ln -s
.git/hooks h && cp x h/pre-commit` wrote a hook through a link name.
Coarse: after an `ln` on the line to a git path, a write below (or
through) the link's name is a write into the gitdir. SPEC-0006 AC287.
Test: `writes_through_a_link_to_the_gitdir_are_rails`.

Review fix (iteration 547, review-544 S3): `.git/commondir` (and a
worktree's `gitdir`) point git at another gitdir, whose config and hooks
then run; writes to them are now marked, reads stay allowed. SPEC-0006
AC288. Test: `gitdir_pointer_files_are_marked`.

Review fix (iteration 548, review-544 S1): dash splits `a &>f b` into `a
&` and `>f b`; a line with `&>` is also judged that way (`true &>/dev/null
git -C ~ clean -fdx`). SPEC-0006 AC289. Test:
`a_line_with_and_redirect_is_also_judged_as_dash_reads_it`.

Review fix (iteration 549, review-544 S5, S8–S10, C1–C3): not patched;
listed as known advisory gaps in ADR 0020, which the OS sandbox contains.

Review fix (iteration 550, review-544 P2): `marked_git_path` read the
names below every `.git` component (`.git/./`×16000: 399 ms); now one
pass from the end. SPEC-0006 AC291. Test:
`substitutions_git_paths_and_env_chains_grow_linearly`.

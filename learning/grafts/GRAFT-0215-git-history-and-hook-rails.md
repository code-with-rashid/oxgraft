---
id: GRAFT-0215
title: Risk rails ask before force-pushes, remote branch deletes, pushes to protected branches and hook-skipping git
kind: adopt
status: trial
seam: approval
donor: mistral-vibe
donor_version: "v3.2.2"
license: Apache-2.0
origin: clean-room
strategy: "git_history_rails"
opened: 2026-12-10
decided: ""
---

## Observation

Mistral Vibe's smart-approve mode puts a deterministic floor under its model
classifier for git ([CHANGELOG at v3.2.2](https://github.com/mistralai/mistral-vibe/blob/v3.2.2/CHANGELOG.md),
entries in 3.2.1 and 3.2.2):

- "always asks before a risky git push, even when your allowlist allows git
  push: force-pushes, deleting or pruning remote branches, pushing every
  branch, and pushes to main, master or release/*";
- "A command that is not itself a git push but mentions one, such as bash -c,
  env, xargs or a git alias, is always asked about too";
- "A --force-with-lease push to an unprotected branch can be approved for the
  session";
- "always asks before a git command skips the repo's hooks (`--no-verify` on
  commit, push, merge, pull, am and rebase, or `-n` on `git commit` and
  `git am`), whatever the classifier says; the answer covers only that exact
  call".

Read from the changelog only (policy `adapt` allows code, but none was read
or is needed); origin `clean-room`.

## Why it matters

Oxgraft's risk rails (`crates/oxgraft-strategies/src/approval/rails.rs`,
`targets.rs`; GRAFT-0042, 0190, 0195) cover deletes, disks, fetch-to-exec,
network fetchers, process signalling and git config that runs programs, but
have no rule for remote history or hooks (code read at this commit: no `push`
or `--no-verify` handling in either file; `git clean -x` is the only git verb).
So under an allow rule such as `bash: git push*` or `bash: git commit*`, in
`full-auto`, or with `--yes`:

- `git push --force origin main`, `git push origin :feature`,
  `git push --delete origin x`, `git push --mirror`, `git push --prune` rewrite
  or delete remote history that the per-turn checkpoints (GRAFT-0046) cannot
  restore;
- `git commit --no-verify`, `git commit -n`, `git push --no-verify` skip the
  repository's own checks (secret scanners, linters) that a team relies on, and
  are a common shortcut a model takes when a hook fails.

## Hypothesis

A new rail class "it rewrites or deletes remote history, or skips the
repository's hooks" makes these ask afresh even under an allow rule, an
earlier "always" or `--yes` (as other rails, GRAFT-0149), each approval for that
exact command only:

- `git push` with `-f`/`--force` or a `+refspec` (any branch),
  `--force-with-lease` to `main`, `master` or `release/*`, `--delete`/`-d`, a
  `:branch` refspec, `--mirror`, `--all`, `--prune`; a push whose target branch
  is `main`/`master`/`release/*`;
- `--no-verify` on `commit`, `push`, `merge`, `pull`, `am`, `rebase`; `-n` (alone
  or in a cluster such as `-nm`) on `commit` and `am`;
- also behind `git -C dir`, `git -c k=v`, `sh -c`, `env`, `xargs`, `timeout`,
  `sudo` (reuse `runs_any` and the wrapper handling of GRAFT-0117).

Not rails: `git push`, `git push origin feature`, `git push -u origin feature`,
`git push --force-with-lease origin feature`, `git commit -m "…"`,
`git log -n 5`, `git pull`, mentions in arguments (`grep -rn "no-verify" .`,
`git commit -m "drop --force"`).

Measured by unit tests in `rails.rs` with both lists, and by the eval tasks'
transcripts: reject or narrow it if the rail fires on a command in the "not
rails" list, or on more than 1% of `git` commands in the transcripts.

Open question for the maintainer: whether pushes to the default branch without
force should be a rail (Vibe asks) or left to the user's rules, since many
solo projects push to `main` routinely.

## Implementation

Iterations 804–806, 838–841, 856–860, 866–869, 873–876 and 885–889. A new approval strategy, `git_history_rails`
(`crates/oxgraft-strategies/src/approval/history.rs`), behind the trial
profile `git-rails` (`default.toml` is unchanged). It wraps `ordered_rules`
like `inert_reads` does; its rail class is judged per simple command by the
GRAFT-0190 target walk (`targets.rs`, turned on by a `Cx` field only this
strategy sets), so wrappers (`env`, `sudo`, `timeout`, `nohup`, `nice`,
`command`, `time`, `xargs`), `sh -c`/`bash -lc`/`eval` payloads, groups and
subshells, unknown runners (`uv run git …`), `!` aliases and variables set on
the line (`r=+main; git push origin $r`) are seen through. No seam or core
change. Clean-room: written from the changelog entries alone.

A rail (each approval covers that exact call only; `--yes` declines,
`--yes-risky` approves; an allow rule, "always" or `full-auto` never skips it):

- `git push` with `-f`/`--force` (also in clusters, `-uf`), a `+refspec`,
  `-d`/`--delete` or a `:ref` refspec (branches and tags), `--mirror`,
  `--all`/`--branches`, `--prune` (git's unambiguous long-option
  abbreviations too, `--del`, `--mir`);
- `--force-with-lease`/`--force-if-includes` when a target is `main`,
  `master`, `release/*` (also `HEAD:main`, `refs/heads/main`, a glob, or
  `--force-with-lease=main`), or not named (no refspec, `HEAD`, a value only
  known when it runs);
- `--no-verify` (and `--no-veri`…) on `commit`, `push`, `merge`, `pull`, `am`,
  `rebase`; `-n` in a cluster before any value option on `commit` and `am`
  (`-nm x`, `-anm x`, `-3n`; not `-m -n`, where `-n` is the message);
  a later `--verify` in the same command turns it back off;
- `git -c core.hooksPath=<anything>` (the environment, `--config-env` and
  `git config core.hooksPath …` forms were already GIT_CONFIG rails), and a
  hook manager's skip variable on a line that runs git (`HUSKY=0`,
  `HUSKY_SKIP_HOOKS`, pre-commit's `SKIP`, `LEFTHOOK=0`, `LEFTHOOK_EXCLUDE`,
  `OVERCOMMIT_DISABLE`), as a prefix, `env` word or `export`;
- an alias whose expansion is one of these, defined on the line
  (`git -c alias.p='push --force' p`) or saved (`git config alias.pf 'push
  --force'`);
- behind `xargs`/`parallel`, a refspec read from the input (it may be
  `+main` or `:main`);
- a part that can't be inspected (an open quote, an opaque payload, a
  command word only known when it runs, a shell fed unreadable text) on a
  line that mentions `push`, `no-verify`, `hooksPath` or a hook manager.

Not rails (tested): `git push`, `git push origin feature`, `git push -u
origin feature`, `git push --force-with-lease origin feature`, `git push
origin HEAD`, `git push origin main` (by default), `git push --tags`, dry runs
(`git push -n -f origin main`), `git commit -m "drop --force"`, `git commit
-m -n`, `git log -n 5`, `git merge -n` / `git rebase -n` (`--no-stat`), `git
fetch --prune`, `git remote prune origin`, `git pull`, `grep -rn "no-verify"
.`, `echo git push --force` (`git push origin "$BRANCH"` asks since
iteration 886).

Maintainer question kept open: a plain push naming `main`, `master` or
`release/*` is a rail only with `git_rails_protected_push = true` (config;
default false; any config may turn it on, only the user config or a trusted
workspace off). The rails judge the command text, so even when on, `git push`
with no refspec while the current branch is `main` is not caught.

Review fixes, iterations 838–841 (SPEC-0006 AC406–AC409):

- push configuration that forces, deletes or mirrors is a rail in every
  form (`-c`, `--config-env`, `GIT_CONFIG_KEY_n`, `git config` writes):
  `remote.*.push` (any value), `remote.*.mirror` (unless false),
  `remote.*.receivepack`, `push.default=matching`; also `git remote add
  --mirror[=push]`. Not: `--mirror=fetch`, `git remote set-url --push`,
  `push.followTags` and other `push.*` keys, `git remote add origin URL`;
- a subcommand that isn't one of git's own (an alias saved before the
  session, an add-on) asks with `-f`, `--force*`, `-d`, `--delete`,
  `--mirror`, `--no-verify`, `-n`, a `+ref`/`:ref` operand, or a name
  containing `push`/`force`/`verify` (`git pushf`); an alias saved earlier
  on the line (`git config alias.pf push && git pf --all`) is resolved like
  `-c alias.pf=push`. False positives accepted for the trial: aliases of
  `branch -d`, `log -n 5`, `clean -f` or `show :path` ask too;
- an alias chain past the eight followed (or a loop) asks;
- `git send-pack` (`--force`, `+`/`:` refs, `--mirror`, `--all`,
  `--stdin`) and `git http-push` read like a push; `--no-verify` counts
  from git 2.43's shortest abbreviation per subcommand (`am --no-v`;
  `--no-veri` elsewhere, measured in a local repository).

Review fixes, iterations 856–859 (SPEC-0006 AC412–AC415), each checked
with git 2.43 against local bare repositories:

- an unknown subcommand also asks with `--all`, `--branches`, `--prune`,
  `--stdin` (from `--al`, `--b`, `--pru`, `--std`, push's and
  send-pack's shortest unambiguous forms) and `-D`, so `git config
  alias.pf push` in one call and `git pf --all --prune origin` in a later
  one asks at the second. Decision: saving `alias.X push` (or
  `send-pack`, `http-push`, `!git push …`) does not ask by itself; every
  risky use of such an alias carries an option or refspec this rule
  reads, while asking at the save would question the common `p = push`.
  A saved alias whose own value is risky (`push --all`) is asked when
  saved, as before. Saved aliases are kept by name and looked up in place
  (6400 saves on one line took 4.3 s; now linear, tested by growth);
- `git clone --mirror` (`--m` …, through aliases too) and `git clone -c`
  of push configuration (or `core.hooksPath`) ask;
- behind `xargs`/`parallel`, the subcommand, a `-c` setting, or a `git
  config` key, value or option read from the input asks;
- fewer false positives: `-c`/`--config-env` push configuration asks only
  where the subcommand may push (`push`, `send-pack`, `http-push`,
  `subtree`, `lfs`, `rebase`, `bisect`, `submodule`, `filter-branch`,
  `for-each-repo`, `difftool`, `mergetool`, `hook`, aliases, unknown
  commands, after an unknown global option), not on `git -c
  remote.origin.mirror=true fetch`; `GIT_CONFIG_KEY_n` counts only for
  an index git reads (`%d`, no leading zero: `_00` never is;
  `GIT_CONFIG_COUNT` is not used to narrow further, since a later export
  or child may change it); `git lg -n5` (a digit other than 3 after `-n`,
  which commit, am and push refuse) no longer asks.

False positives kept for the trial (an unknown subcommand can't be told
from an alias of push, commit or am without the saved alias, so narrowing
these would open bypasses such as `git p -d x` with `p = push origin`):
`git lg -n 5`, `git lg --all`, `git lg --branches`, `git f --prune`
(fetch alias), `git br -d x`, `git br -D x`, `git cl -f`, `git s :path`,
`git cl --mirror`. Also kept: `GIT_CONFIG_KEY_0=remote.origin.mirror git
fetch` asks (the environment form is not scoped to the subcommand: an
exported value reaches every later git), and a hook the repository runs
under `git -c remote.origin.mirror=true commit` that pushes is not seen.

Review fix, iteration 860 (SPEC-0006 AC416), checked with git 2.43
against a local bare repository and a program that writes a marker file:
a command that names the program git runs as the far side of a push or
fetch asks, since that program runs outside the hooks: `push
--receive-pack` (from `--rece`) and `--exec` (from `--e`), `send-pack
--receive-pack`/`--exec`, `fetch`/`pull --upload-pack` (from `--upl`),
`ls-remote --upload-pack` (from `--u`) and `--exec` (from `--exe`),
`clone --upload-pack` and `-u` (also `-qu./x`), `fetch-pack
--upload-pack=`/`--exec=`, `archive --exec`, and on an unknown
subcommand `--receive-pack`, `--upload-pack` or `--exec`. `git -c
remote.<name>.uploadpack=…` asks where the subcommand may fetch with it
(`fetch`, `pull`, `ls-remote`, `remote`, `maintenance`, the commands that
run line-given commands, aliases, unknown commands); before, it was only
an ordinary ask that an "always" or `full-auto` could skip. `git clone -c
remote.origin.uploadpack=…` asks (the clone keeps the key; its later
fetches run it). Already rails and kept: `-c remote.<name>.receivepack` on
a push, `git config` writes, `GIT_CONFIG_KEY_n` and `--config-env` of both
keys. Not rails (measured: git doesn't run the program, or the option
means something else): plain `git push`/`git fetch`, `git fetch -u`
(`--update-head-ok`), `git ls-remote -u` (refused), `git rebase --exec`,
`git -c remote.<name>.uploadpack=…` on `push`, `clone`, `archive` or
`status`, `git -c remote.<name>.receivepack=… fetch`. False positive
kept: an alias of `rebase` used with `--exec` (`git rb --exec make`)
asks, as an alias of `push --exec` can't be told from it.

Review fixes, iterations 866–869 (SPEC-0006 AC417–AC420), checked with
git 2.43 against local bare repositories (fake `HOME`):

- AC417: `git -c remote.origin.mirror=true -c core.editor='git push origin
  #' commit --allow-empty` mirror-pushed (the editor's git inherits `-c`
  through `GIT_CONFIG_PARAMETERS`) while `commit` was not a command that
  may push. `-c` push configuration (and AC416's uploadpack) now also asks
  where the command runs a program the line names: a program-valued `-c`
  key other than an everyday one (`core.pager`, `sequence.editor`,
  `diff.external`, `core.fsmonitor`, `credential.helper`,
  `core.sshCommand`, `gpg.program` …; `vim`, `less -R`, `store` don't
  count), a program variable on the line (`GIT_EDITOR`, `GIT_PAGER`,
  `GIT_SEQUENCE_EDITOR`, `EDITOR`, `VISUAL`, `GIT_SSH_COMMAND` …, as a
  prefix, `export` or `env` word; sticky for the rest of the line), or
  `git grep -O` (`--open-files-in-pager`, from `--op`).
- AC418: `git -c core.editor='git push -f origin HEAD:keep1 #' commit`
  force-pushed unasked. Under the rails every program value of a git
  command (`-c` key, program variable, `grep -O`) is now walked like a
  command line, and one whose quotes don't close asks.
- AC419: `git clone --template=DIR` (from `--te`), `git init --template`
  (from `--t`), `-c init.templateDir` and `GIT_TEMPLATE_DIR` copied a
  template `config` with `remote.origin.mirror=true` (a later plain push
  mirrored) and its `hooks/`. They ask now; `--template=` (empty) and
  `git clone -c init.templateDir` (measured: not used) don't.
- AC420: `printf -- '--no-verify\n' | xargs git commit -q -m x` skipped a
  failing pre-commit hook. `commit`, `am`, `merge`, `pull` and `rebase`
  given an operand or option from `xargs`/`parallel` input ask; input read
  as an option's value (`xargs -I{} git commit -m {}`) doesn't.

False positives added (rails profile only): `git diff --name-only | xargs
git commit -m fix` asks (an operand from the input may be `--no-verify`);
`GIT_EDITOR=./x git -c remote.origin.mirror=true fetch` asks (fail closed:
the program isn't matched to the commands that run it); `git -c
init.templateDir=DIR submodule update` asks.

Review fix, iteration 873 (SPEC-0006 AC421), checked with git 2.43
against local bare repositories (fake `HOME`): `git -c
include.path=/abs/mirror.cfg push` (also `includeIf.onbranch:main.path`,
`includeIf.gitdir:…`, `~/…`) mirror-pushed unasked; `git -c
include.path=/abs/f.cfg status` mirror-pushed by itself through an
included `core.fsmonitor` script; an included `core.hooksPath` skipped a
failing pre-commit hook, an included `receivepack` ran on a push, an
included `uploadpack` on a fetch, an included `init.templateDir` on a
clone; `git clone -c include.path=m.cfg` kept the include (relative to
`.git/`) and a later plain push mirrored. Because every git command reads
the file (and may run a program it names, whose git inherits the `-c`),
`-c`/`--config-env` of an include asks on any subcommand, with its own
reason; so do `clone -c` and a `git config` write of one (also through an
alias). Not rails: a relative or empty include given on the command line
(git refuses to start: "relative config includes must come from files"),
`/dev/null`. Already rails on every profile, unchanged:
`--config-env=include.path=V`, `GIT_CONFIG_KEY_n=include.path`,
`GIT_CONFIG_GLOBAL`/`GIT_CONFIG_SYSTEM`/`GIT_CONFIG=FILE` (measured:
`GIT_CONFIG` is read only by `git config`, a kept false positive) and
`git config include.path …` writes (GRAFT-0042's git-config rail).

Review fixes, iterations 874–876 (SPEC-0006 AC422–AC424), checked with
git 2.43 against local bare repositories (fake `HOME`, a program that
writes a marker):

- AC422: `git rebase -x 'git push -f origin HEAD:main' HEAD~1`
  force-pushed, `git rebase --exec 'git push origin :other'` and `git
  bisect run git push origin :other` deleted `other`, and `git submodule
  foreach` (also `--recursive`) ran its command, all unasked. A command
  git runs from the line (`rebase -x`/`--exec`, from `--ex`, attached or
  in a cluster; `bisect run`; `submodule foreach`; the `filter-branch`
  filters; `difftool -x`/`--extcmd`; `for-each-repo`) is now judged like
  a command line with these rails, as AC418's program values are (several
  words both as argv and as shell text, since git runs one word through
  the shell); one that can't be read or comes from `xargs` input asks.
  On a command this policy can't read, an argument with a space is judged
  the same way (an alias of `rebase -x`). `git rebase -x 'cargo test'`,
  `git bisect run make test`, `git submodule foreach git pull` don't ask.
- AC423: `HOME=/x git push` with `remote.origin.mirror=true` in
  `/x/.gitconfig` mirror-pushed (deleting a remote branch), with
  `core.hooksPath=/dev/null` a commit skipped a failing pre-commit hook,
  and `HOME=/x git status` ran a global `core.fsmonitor`;
  `XDG_CONFIG_HOME` alike. Setting `HOME`, `XDG_CONFIG_HOME` (or Git for
  Windows' `USERPROFILE`, `HOMEDRIVE`, `HOMEPATH`) as a prefix, an
  `export`/`declare` word or an `env` word now asks at any git command
  after it on the line, with its own reason. Decision: an empty value and
  a clearly unchanged one (`HOME=$HOME`, `"$HOME"`, `${HOME}`, `HOME=~`,
  `XDG_CONFIG_HOME=$HOME/.config`, `~/.config`, itself) stay unasked;
  everything else asks, also when the assignment only prefixes another
  program before git (`HOME=/x npm test && git commit`), since that
  program may run git too (changed in iteration 889: a prefix goes with
  its own command, below).
- AC424: each of these ran an agent program, and now asks with the
  far-side-program reason (widened to name them): an `ext::` URL (push,
  clone, ls-remote, `remote add`, `remote set-url`, `config
  remote.x.url`, `submodule add`, `--repo=`, an `url.<ext::…>.insteadOf`)
  once `protocol.ext.allow`/`protocol.allow` is `user` or `always`
  (measured: both enable it) or `GIT_ALLOW_PROTOCOL` names `ext`; `-c`
  (also `clone -c`, `git config`) of `protocol.allow`/`protocol.ext.allow`
  other than `never`, `core.gitProxy`, `core.sshCommand` other than an
  everyday `ssh`; `GIT_SSH` other than `ssh`; `GIT_SSH_COMMAND` other than
  an everyday `ssh`; `GIT_PROXY_COMMAND`; `--exec-path=DIR` and
  `GIT_EXEC_PATH` (measured: fetch and push ran `git-upload-pack` and
  `git-receive-pack` from it, `ls-remote https://…` its
  `git-remote-https`, `git pushf` its `git-pushf`; `status` ran nothing,
  but any subcommand asks). An everyday `ssh` is `ssh`/`/usr/bin/ssh` with
  `-i`, `-p`, `-l`, flags, `-F /dev/null` and `-o` settings that run or
  load no program (no `ProxyCommand`, `LocalCommand`, `Include`,
  `PKCS11Provider`), no quotes or expansions. AC417's earlier answers
  were: `core.sshCommand`/`GIT_SSH_COMMAND` only counted alongside `-c`
  push configuration, and their text was judged as a command line (AC418);
  both still hold. Already rails on every profile, kept: `git config`
  writes of `core.sshCommand`, `core.gitProxy`, `url.*.insteadOf` and
  `protocol.*.allow always` (GRAFT-0042's git-config rail), and their
  `GIT_CONFIG_KEY_n`/`--config-env` forms.

False positives added (rails profile only): `git commit -m 'HOME=/x'`
(an assignment-looking quoted word counts, so `export "HOME=/x"` does
too), `HOME=/x npm test && git commit`, `git log --grep=ext::`, `git
--exec-path=/usr/lib/git-core status`, `GIT_SSH_COMMAND='ssh -o
"IdentitiesOnly yes"'` (quotes inside), `git -c protocol.allow=user
status`, and an alias saved before the session given an argument with a
space that reads as a rail (`git lg --grep 'git push -f x'`).

Review fixes, iterations 885–889 (SPEC-0006 AC425–AC428), each
reproduced end to end first (`oxgraft run --json --yes --allow-tool bash
--profile git-rails -m mock:…`) and checked with git 2.43 against local
bare repositories (fake `HOME`, a program that writes a marker):

- AC425: `GIT_SSH_COMMAND='ssh -p<newline>./evil' git push ssh://…` and
  `git -c 'core.sshCommand=ssh -p<newline>./evil' push` ran `./evil`: the
  everyday-`ssh` check split on any whitespace, but git hands the value to
  the shell. An everyday `ssh` is now plain words only (letters, digits,
  `-_./=:@,+~%`, split on spaces and tabs; `-p` digits, `-l` a user name,
  `-i` a path); anything else asks.
- AC426: `git rebase -x "$(echo git push o :other)" HEAD~1` and `git push
  o $(echo :other)` deleted `other`, `git push o $(echo +main)`
  force-pushed. A line command (`rebase -x`, `bisect run`, `submodule
  foreach`, `filter-branch` filters, `difftool -x`, `for-each-repo`)
  holding a command substitution or a variable the line doesn't set asks
  (it may be any command); so does a `push`, `send-pack` or `http-push`
  refspec or option word holding one, unless it is a dry run. Decision: a
  refspec that is exactly one variable (`git push origin "$BRANCH"`) asks,
  as its value may be `:x` or `+x`; a variable set to a literal earlier on
  the line is read as its value (`B=feature; git push origin "$B"` doesn't
  ask), and an option's value (`-o "$X"`) doesn't count.
- AC427: `GIT_SEQUENCE_EDITOR="sed -i '1i exec git push o :keep2'" git
  rebase -i HEAD~1` deleted `keep2`, as did `GIT_EDITOR`, `EDITOR` and `-c
  core.editor` with `sequence.editor` unset, `pull --rebase=interactive`,
  `pull -ri`, a plain `pull` with `pull.rebase = interactive` and `rebase
  --edit-todo` (the editor adds `exec` lines). `rebase -i`/`--interactive`/
  `--edit-todo`, a `pull` the line gives no other mode, an alias of them
  and a command this policy can't read now ask with their own reason when
  the line gives an editor (`GIT_SEQUENCE_EDITOR`, `GIT_EDITOR`, `VISUAL`,
  `EDITOR`, `-c sequence.editor`, `-c core.editor`) other than `true`, `:`
  or an everyday editor a person drives (`vim`, `nano`, `code --wait`).
- AC428: `read HOME` and `printf -v HOME` before a plain `git push`
  mirror-pushed, as did `echo $((HOME=1))` (git reads `./1/.gitconfig`) and
  `HOME=/x; y=$(git push)` (substitutions were judged before the parts
  around them). `assignment_texts` (wrappers.rs) now also returns the
  variables a part sets without an assignment word (`read`, `printf -v`,
  `mapfile`/`readarray`, `getopts`, `for`/`select`, `NAME+=`, `NAME[i]=`,
  arithmetic, `${NAME:=v}`, namerefs, `eval`, names only known when they
  run), with a value only known when it runs, for `HOME`,
  `XDG_CONFIG_HOME`, AC424's program variables, `GIT_CONFIG_*` and the
  todo editors. A substitution is judged with what the whole line sets;
  on a line with a loop, function, `trap` or background job that runs git,
  such a variable set anywhere asks (`f() { git push; }; HOME=/x f`).
- AC428 (false positive): `HOME=/tmp/test cargo test && git status` asked.
  A prefix (or `env` word) now goes with its own command, as the shell
  does (measured: `HOME=/x true && git push` read the user's config),
  unless that command is a special builtin or declaration (`sh` keeps the
  prefix: `sh -c 'HOME=/x :; git push'` mirror-pushed), `command`,
  `builtin`, `eval`, a command word only known when it runs or a function
  the line defines. `HOME=/x; git status`, `HOME=/x sh -c 'git push'`,
  `HOME=/x xargs git push` and `export HOME=/x` still ask. The same holds
  for AC424's program variables (`GIT_SSH_COMMAND=./x make && git fetch`
  doesn't ask).

False positives added (rails profile only): `git push origin "$BRANCH"`,
`git push origin "$(git branch --show-current)"`, `git push origin
HEAD:refs/heads/$B`, `git rebase -x "cargo test $ARGS"`, `git bisect run
./t.sh "$X"`, `GIT_SEQUENCE_EDITOR="sed -i 's/pick/fixup/'" git rebase -i`
(the usual scripted squash), `GIT_SEQUENCE_EDITOR=./ed git pull` (a pull
whose mode the line doesn't give), `GIT_SSH_COMMAND='ssh -p 22 #c'`, `for
HOME in ~; do git status; done` and `: ${HOME:=$HOME}` (the value is not
read), `git status; echo $((HOME=1))` and `$(git status); HOME=/x` (order
is not followed for substitutions), `while …; do git pull; done; export
HOME=/x` (loops), and a `HOME=` prefix of `command`, `builtin` or `eval`.

Review fixes, iterations 898–900 (SPEC-0006 AC429–AC431), reproduced end
to end first (`oxgraft run --json --yes --allow-tool bash --profile
git-rails -m mock:…`) and checked with git 2.43 and bash 5.2 against
local bare repositories (fake `HOME`):

- AC429: `git clone -q --bare $R m && git --git-dir=m branch -D keep &&
  printf '[remote "origin"]\n\tmirror = true\n' >> m/config && git
  --git-dir=m push -q origin` deleted the remote's `keep`, as did the `-C
  m`, `GIT_DIR=m` and `cd m` forms (a bare repository's config is
  `<dir>/config`, not `.git/config`). Now, on a line that runs git and
  points it at another repository (`--git-dir`, `--work-tree`, `-C` other
  than `.`, `GIT_DIR`, `GIT_WORK_TREE`, `cd`/`pushd`/`chdir`), a write of a
  file named `config` or `config.worktree` asks; and a push from a git
  directory other than a `.git` (`--git-dir=m`, `GIT_DIR=m`) asks whatever
  wrote its config, which also closes the two-call form (`printf … >>
  m/config` in one call, `git --git-dir=m push` in the next; measured).
  Decision on `-C`/`cd`: a push there is not asked on its own. A work
  tree's config is `<dir>/.git/config`, whose writes are already rails on
  every profile in any call, so only a bare repository reached with `-C`
  or `cd` after an earlier call wrote its `config` is missed; asking on
  every `git -C X push` or `cd X && git push` would ask on most
  multi-repository pushes (the usual `cd /abs/repo && git push`
  included), while `--git-dir` pointing at a non-`.git` directory is rare
  in agent work and almost always a bare repository.
- AC430: `wait -p NAME` (bash 5.1), `coproc NAME { …; }` and a
  `{NAME}>file` redirection set a variable by name: `exec {HOME}>/dev/null;
  git push` mirror-pushed with `remote.origin.mirror=true` in
  `./10/.gitconfig` (bash 5.2, `HOME=10`). `assignment_texts` reads them.
  Audited and already covered: `read [-a]`, `printf -v`,
  `mapfile`/`readarray`, `getopts`, `select`, `declare -g`/`local`/
  `typeset` words, namerefs; `unset -n` and `export -n` set nothing. (The
  bash tool runs `sh`, dash on Debian, which has none of these; they
  matter in `bash -c` payloads and on systems whose `sh` is bash.)
- AC431 (false positives): `git push origin "feature/$NAME"` asked. A
  refspec whose literal start is not `+` or `:` and whose expansions are
  quoted can't force, delete or be an option; an expansion may add `:dst`,
  a plain push to a branch only known when it runs (an unnamed target for
  leases), which is not a rail. An unquoted one may split (`git push
  origin feature/$(echo x +keep)` pushes `+keep`), so it still asks. The
  pushes still asked only for a runtime value (`git push --set-upstream
  origin $(git rev-parse --abbrev-ref HEAD)`, `"$BRANCH"`) now give their
  own reason (`RUNTIME_VALUE`: "the value can only be known when the line
  runs") instead of "rewrites or deletes history". `GIT_SSH_COMMAND="ssh
  -i $HOME/.ssh/deploy -o IdentitiesOnly=yes"` no longer asks: `$HOME/`
  and `${HOME}/` read as `~/` in an everyday `ssh` (git's shell gets the
  harness's `HOME`, a fresh `sh -c` per call, unless the line sets it,
  which is AC423's rail).

Review fixes, iterations 914–915 (SPEC-0006 AC432–AC433), checked with
git 2.43 and bash 5.2 against a local bare repository (temp dir, fake
`HOME`):

- AC432: AC431's premise ("quoted, so one word") is false for `"$@"`,
  `"${A[@]}"` and an indirect `"${!N}"` (`N='A[@]'`): `A=(y +keep); git
  push origin "feature/${A[@]}"` became `feature/y +keep` and
  force-pushed `keep`, as did the `read -ra A <<< "y +keep"`, `set -- y
  +keep; …"feature/$@"` and `${!N}` forms. The tokenizer now marks a word
  holding such an expansion inside double quotes (also `$*`, `${A[*]}`,
  `${@:2}`, `${X:-$@}`) as one the shell may split, so the refspec is a
  runtime value again; `"feature/$*"` stayed one word with git but is
  asked all the same (cheap, rare). A length (`${#A[@]}`) is not. The
  split flag is read only by push refspecs; the everyday `ssh` reader
  (AC425) already refuses any `$` but a leading `$HOME/`.
- AC433: with `protected_push`, `git push origin "HEAD:$B"` (`B=main`),
  `"HEAD:refs/heads/$B"` and `"feature/$X"` (`X=x:main`) updated the
  remote's `main` without a question. A refspec whose destination holds
  an expansion (only reachable now through AC431's fixed prefix) counts
  as possibly protected and asks. False positive added (protected-push
  profiles only): every `git push origin "feature/$NAME"`.

False positives added (rails profile only): a write of any file named
`config` on a line that also `cd`s and runs git (`cd build && ./configure
> config && git status`), an expanded write target on such a line that
pushes (`cd w && git push > "$LOG"`), `GIT_DIR=x git log; git push`
(a `GIT_DIR` set anywhere on the line counts for every later push),
`git --git-dir=/srv/x.git push` (a bare repository named `*.git`: only a
directory named exactly `.git` is exempt), and `coproc cat` read as a
coprocess named `cat` (harmless unless the name is one AC428 judges).

Maintainer questions: should `git push origin "$(git branch
--show-current)"` and `git push -u origin "$BRANCH"` stop asking (the
current branch is a plain push unless its name starts with `+` or `:`,
which git refuses as a branch name; a variable from the environment may be
anything)? Should `git -C X push` ask when `X` is not a work tree (a bare
repository) — the policy reads text only and can't tell?

Known gaps: a saved alias whose name and arguments look harmless (`git
pa` where `pa` is `push --all`) is only caught when saved on the line; a
saved alias given a value only known when it runs (`git p origin
"$BRANCH"` where `p = push`, `git rb "$(cat f)"` where `rb = rebase -x`)
is not asked; `remote.*.url` / `pushurl` changes (where a push goes) are
not rails; `HOME` or `GIT_SSH_COMMAND` set by a file the line sources, by
`source`/`.` or by an exported value from an earlier call; hook-manager
skip variables and `GIT_TEMPLATE_DIR` set without an assignment word
(`read HUSKY`); a todo editor saved in config before the session (`git
config sequence.editor` is asked when written, but a later `git rebase
-i` is not); a program other than git that runs git under a changed
`HOME` or `GIT_SSH_COMMAND` (`HOME=/x make deploy`); a remote helper other
than `ext` found on a `PATH` the line changes (`PATH=.:$PATH git push
x::y` runs `./git-remote-x`); a bare repository's `config` written in an
earlier call, then `git -C m push` or `cd m && git push` (AC429), and its
config written by an interpreter (`python3 -c 'open("m/config","a")…'`) or
a program on the same line; another repository's `hooks/` (a hook the
agent writes runs only what the agent could run itself).

The `--yes` and terminal approvers (CLI) judge these rails too when the
profile's approval strategy is `git_history_rails`, so `--yes` declines them
and the prompt does not offer "always".

Tests: `approval::history::tests` (SPEC-0006 AC396–AC402, AC406–AC409 and AC412–AC433:
one list per rail kind, the "not rails" list, the protected-push knob in
both states, policy decisions against allow and deny rules), the CLI's
`unattended_approvals_refuse_git_history_rails`, `git_rails_follow_the_profile`,
`untrusted_workspaces_may_only_turn_on_protected_push_rails`, and the e2e
`git_rails_profile_refuses_force_pushes_and_hook_skips_under_yes` (AC403).
Every earlier rail test is unchanged; under other profiles nothing changes.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

Blocked (2026-12-10): no model API key in the autopilot environment, so no
real-model runs; mock runs are not evidence. Needs `run-evals` with a key.

## Decision

Pending maintainer review.

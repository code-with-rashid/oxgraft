---
status: accepted
date: 2026-12-09
---

# ADR 0020: The OS sandbox is the safety boundary; shell risk rails are an advisory question layer

## Context

The risk rails (`oxgraft_strategies::approval`, GRAFT-0042, GRAFT-0190,
GRAFT-0195) turn an allowed shell command into a fresh question when it may
do irreversible damage. Under `--yes` they are declined. They started as a
short list of direct forms (`rm -rf`, `dd of=/dev/…`, `curl … | sh`, `sudo`).
GRAFT-0190 extended them to judge targets (where a delete lands). GRAFT-0195
added process signalling. STATUS "Known problems" has an open design
question: should the rails keep growing towards a shell interpreter, or
should the OS sandbox be the boundary? This ADR turns that question into a
decision the maintainer can accept or reject.

### Evidence from the review rounds

Ten independent review rounds looked mainly at the rails: 382, 387, 400, 417,
440, 473, 498, 508, 513 and 522. They followed fixes 382–533. The reports
stayed outside the repository, and their findings are logged row by row in
`learning/iterations.md` and in the GRAFT-0190/0195/0042 records. From
iteration 382 to 533, **77 review-fix iterations** touched the rails. At
bce1692 the approval module is 12 616 lines (`targets.rs` alone is 6 930).
About 98 of SPEC-0006's 214 acceptance criteria mention rails.

"Serious" means a command that should ask ran without a question (ask →
allow), confirmed by a probe.

| Round | Serious ask→allow | Of which: new class / regression from a fix / narrower variant | Other notable findings |
|---|---|---|---|
| 382 | 3 | 3 new: pipe-to-shell, commands held in variables, unknown runners (`uv run rm -r ~`) | 7 correctness issues (braces, `env -C`, extglob …) |
| 387 | 2 | 2 regressions: `cd` tracking (395), variable tracking (387) | exponential time (27 s on 138 chars); a panic that ended the session; 14 over-asks (`cargo test skill`) |
| 400 | 3 | 3 regressions (409, 403/401, 404) | headed "rails that asked before 400 and now allow" |
| 417 | 2 | 1 regression (`shift`), 1 narrower (special-builtin prefixes) | quadratic time up to 14 s (422/423); the 64-mix cap made `echo` ask |
| 440 | 3 | 3 new: unknown `IFS`, aliases, functions forwarding `"$@"` | 6 correctness issues (globs as programs, `man -P`, `ln -s` then delete …) |
| 473 | 1 | 1 regression: fix 462's IFS rule | 2 serious over-asks (17 everyday lines: `black src/*`, `echo "[$(date)]"`); quadratic scan 3.1 s (479); fix 473 itself repaired a quadratic scan from 468 |
| 498 | 0 | — | timing tests likely to flake on slow CI |
| 508 | 1 | 1 regression: fix 507 (a loop inside `$( )`) | the growth test could not catch a quadratic |
| 513 | 0 | — | growth test flaky under load; a pre-existing fail-open: `kill -9 -1` six substitutions deep |
| 522 | 4 | 4 narrower: git/gh alias bodies, `gh alias set` flags, `GIT_CONFIG_*` from the environment, programs named by input | 4 correctness issues; quadratic `x = y;` scan 1.3 s (527); 283 corpus lines newly ask, 108 of them for depth |
| 544 (after this ADR was proposed) | 11 | 2 regressions (S2 from 540: any program named like a viewer; S4 from 538: `ln -s .git/hooks h`), 2 new (S1: dash splits `&>`; S3: `.git/commondir`), 7 narrower variants (S5–S11) | 5 correctness, 5 minor; 3 performance (quadratic lone substitutions, `.git/./` paths, `env X=1` chains); no panics; 1 656 corpus lines newly ask (intended) |

Totals: **19 serious escapes in 10 rounds.** 6 were structurally new classes
(all found in 382 and 440). 8 were regressions introduced by earlier fixes.
5 were narrower variants of a class already handled. Five performance
regressions came from fixes: exponential expansion (reported in round 387),
quadratic scans (417, then fixes 473, 479 and 527). One fix caused a panic
(reported in round 387, fixed in 400). The timing tests that guard against quadratic scans were
reworked three times (506, 511, 514). Two fixes that relaxed over-asking
(395, 409) reopened escapes; later relaxations (475–483) did not. Fixes that
closed escapes added over-asking (467, 468, 513).

Two observations matter most:

- **Probes and fuzzing do not find the escapes; adversarial review does.**
  Review 473 fuzzed 28 874 lines and review 522 ran a 54 224-line corpus.
  Both found 0 ask → allow, yet each round's reviewer found new escapes by
  hand. The corpus says the rails are stable on known inputs, not that they
  are complete.
- **The reviewers' own judgement** moved from "converging on direct
  rm/find/cd grammar; NOT converging on indirection" (382) to "narrowing in
  severity but not in count … stop adding modelling precision" (417) and
  "coarse fail-closed rules, not more modelling" (440). The STATUS entry
  lists forms that escape by construction. These include encoded code
  (`base64 -d | sh`), code written to a file and then run, interpreters
  (`perl -e`, `python3 -c`) and overwrites without a later delete.

### Known advisory gaps (review-544)

Review 544 (of iterations 535–544) found 11 serious escapes, more than any
round above. Iterations 545–552 fixed only the two regressions (S2, S4), the
two cheap new classes (S1, S3), the over-asks (C4) and the performance
findings (P1–P3), as this ADR recommends. The rest are documented here as
advisory gaps, not patched one form at a time. Each is allowed today, and
each is contained by a working OS sandbox (a read-only gitdir and home
config, `--unshare-pid` for signals on Linux):

- **S5.** A `cd` into the gitdir by expansion or glob (`cd "$(git rev-parse
  --absolute-git-dir)/hooks" && cp ../../x pre-commit`, `cd $(git rev-parse
  --git-path hooks)`, `cd .gi? && cp x hooks/pre-commit`), and an
  expansion or glob below `.git` (`d=hooks; cp x .g*/$d/pre-commit`,
  `d=.gi; cp x ${d}t/hooks/pre-commit`).
- **S6.** `kill` targets the line wrote or fed itself, read as pid files:
  `echo -1 > x.pid; kill -9 $(cat x.pid)`, `echo -1 | kill -9 $(cat)`,
  `kill -9 $(cat <<EOF …)`, `read p <<EOF … kill -9 $p`, `echo -1 > pids;
  xargs kill -9 < pids` (and, since AC290, `xargs -a pids kill -9`).
- **S7.** A command word or kill target built with a parameter operator
  other than a default: `${c:=kill} -9 -1`, `${c:+kill} -9 -1`, `x=xkill;
  ${x#x} -9 -1`, `x=a-1; kill -9 ${x#a}`, `for p in "-1"; do kill -9 $p;
  done`, `for p in $(seq -1 -1); …`.
- **S8.** A quoted `env` assignment lost when env's payload is read again:
  `env "GIT_WORK_TREE=$HOME" git clean -fd`.
- **S9.** Arguments a function forwards to git or a file write: `f() { git
  "$@"; }; f config core.pager id`, `f() { cp "$@"; }; f x
  .git/hooks/pre-commit`.
- **S10.** Commands git itself runs: `git rebase -x 'kill -9 -1' HEAD~1`,
  `git submodule foreach 'kill -9 -1'`, `git bisect run kill -9 -1`, `git
  difftool -x …`.
- **S11.** Interpreter kill APIs: `perl -e 'kill 9, -1'`, `python3 -c
  'import os; os.kill(-1, 9)'`, `node -e 'process.kill(-1, 9)'`.
- **C1.** A work tree moved by `cd`, `pushd`, `env -C` or `sudo -D` isn't
  judged like `git -C`: `cd .. && git clean -fd`, `env -C ~ git clean -fd`.
- **C2.** Other operations that overwrite a moved work tree: `git
  --work-tree=~ checkout -f`, `restore .`, `read-tree -u --reset HEAD`,
  `checkout-index -a -f`.
- **C3.** AC280's writers are a fixed list: `ed`/`ex` scripts, `patch`,
  `cpio -pd`, `sponge`, `tar xf x.tar .git/hooks/pre-commit`, interpreter
  `open(…, 'w')` into `.git`.

The review's verdict: the axes rebuilt at the token layer held (redirections,
wrapper chains, work-tree forms), while value semantics of parameter
expansion, file-content provenance, shell dialect and the files git reads
stay open-ended, which supports this ADR.

### What the OS sandbox covers today

`sandbox = "workspace_write"` (profile `sandboxed`, GRAFT-0025, SPEC-0006
AC1, AC10) uses bubblewrap on Linux and Seatbelt on macOS. Commands can write
only in the workspace (and a private `/tmp`). They get no network beyond the
`sandbox_network` allowlist (ADR 0013). `.git`, agent config and similar
names stay read-only. Where no sandbox works, commands are refused. On Linux
it also uses `--unshare-pid`, so `kill -9 -1` reaches only the sandbox's own
processes. On macOS the profile denies writes and network but not signals.

### Known sandbox gaps (review-sandbox, iterations 680–686)

The review of the sandbox itself found four serious escapes, fixed in
680–684 (SPEC-0006 AC330–AC337): bubblewrap run as root kept every
capability (a command could remount `/` read-write), commands shared the
user's controlling terminal (TIOCSTI), hooks directories and nested
repositories in the workspace stayed writable, and a workspace that holds
the home directory made dotfiles writable; vsock is refused now too. Still
open, for the maintainer:

- **macOS Seatbelt, unconfirmed (no Mac to probe).** The profile is
  `(allow default)`: Mach lookups are unrestricted, so a command may ask
  launchd or another unsandboxed service to run code (`launchctl submit`,
  `open -a Terminal x.command`, `osascript` Apple Events), the counterpart
  of the D-Bus escape closed on Linux. Codex's policy is `(deny default)`
  with an allowlist of Mach services. The profile also allows writes to
  `/dev/tty` and Seatbelt has no `--new-session`, so the terminal exposure
  fixed on Linux (AC332) remains there. Needs a macOS probe, then a
  `(deny mach-lookup)` allowlist and a `setsid` start.
- **What a workspace can still set up** (AC338): a repository the command
  creates, hook managers configured by ordinary files, and nested
  repositories below extra writable paths.

Review-regress3 (iterations 692–699, SPEC-0006 AC345–AC354) found that
dropping every capability made the sandbox unusable for root on a checkout
owned by another user (root now keeps `CAP_CHOWN`, `CAP_DAC_OVERRIDE` and
`CAP_FOWNER`, never `CAP_SYS_ADMIN`), that the nested-repository walk
refused large workspaces (now a cached walk with a time budget), and that a
command could move a nested repository aside or hide it with `chmod 000`
(work trees are now pinned, hidden directories kept read-only). Still open
after AC354: on macOS `trusted_git` may pick the `/usr/bin/git` stub of a
Mac without the Command Line Tools, whose failure reads as "no hooks
directory" and, since iteration 710, refuses the sandbox because the config
lookup below can't list the config (unconfirmed, no Mac); and the walk's
cache trusts directory change times, which some network or FUSE file
systems don't keep.

Closed in iterations 710–711 (SPEC-0006 AC355–AC359): config files a
repository's config includes from a writable root (`[include] path =
../shared.gitconfig`, `includeIf`) used to stay writable, so a command could
set `core.hooksPath` or `core.fsmonitor` for the user's next git (confirmed
with bubblewrap). Now git lists the files it reads for the workspace's
repository and each nested one, each file is also read for its includes
whatever their condition (an `onbranch:` include can match later), and every
one inside a writable root is read-only, a missing one as an empty
placeholder file; a symlink on the way, a config git can't read, or a limit
passed (10 levels, 64 files, the 20 s budget) refuses the sandbox. The same
paths go into the Seatbelt profile's denials on macOS (unconfirmed, no Mac).
Not covered (AC359): includes added later from outside the workspace,
includes of a repository the command creates, a `~/` include read under
another `HOME`, and nested repositories below extra writable paths.

An independent review of that lookup (iterations 734–738, SPEC-0006
AC370–AC377) found a sandbox escape and three smaller faults, each
reproduced first. The escape (confirmed with bubblewrap): paths were folded
lexically, so with `include.path = ../later/../local.inc` and `later`
missing only `local.inc` was protected, and a command could make `later` a
link and write the file git really read. Paths are now resolved as the
kernel does; a missing directory a `..` steps out of gets a read-only
placeholder, and an existing one is pinned (AC372, AC373). A config file
whose name isn't UTF-8 was handed to git re-encoded and read as "no
includes"; it is now passed as bytes, git failing on a file that exists
refuses, and any protected path that can't be named exactly to bubblewrap
or Seatbelt refuses the sandbox (AC370, AC371). The lookups no longer run
git in each repository: the system and global files are listed once per
command, each file is read alone once and remembered by its identity,
times and size, and `core.hooksPath` is taken from every file followed
(AC374; 21 repositories went from about 70–90 ms to about 3 ms per command,
AC376). Config git only warns about (a directory include, an include it
can't expand, many includes outside the workspace) no longer refuses the
sandbox (AC375). Still open (AC377): settings the user's later git takes
from another `HOME`, `GIT_CONFIG_GLOBAL` or `-c`; an empty global or system
config inside a writable root; file systems that don't keep change times;
and macOS, unconfirmed.

A review of credential hiding (GRAFT-0212, trial; iterations 750–757,
SPEC-0006 AC378–AC386) found that Seatbelt denied only reads of `.env`
names, so `mv .env x; cat x` would likely read the secret on macOS (under
bubblewrap a hidden file is a mount point and can't be moved). Seatbelt now
denies writes by the same regex too, under every writable root and its own
temporary directories, and the stores' paths and the directories leading to
one inside a workspace; both sandboxes take the secret names from one
definition, checked against each other (AC378, AC379). Stores that
`XDG_CONFIG_HOME`, `KUBECONFIG`, the AWS variables, `GH_CONFIG_DIR`,
`CLOUDSDK_CONFIG`, `DOCKER_CONFIG` and `GNUPGHOME` move away from `HOME` are
hidden by the same fail-closed rules (AC380, AC381); a `.env` link loop no
longer refuses every command (AC382); `.env` files inside a bare-looking
directory are found (AC383); hooks pin files under Seatbelt's `/tmp` too
(AC384). Still open (AC386): under Seatbelt a hard link made during the
session (`ln .env x`) isn't denied, since its rules match paths and
`file-link` is not a documented operation to name; and every Seatbelt rule
is generated and checked as text only: **untested on macOS**.

Neither layer protects the workspace's own files (`rm -r src`). Checkpoints
cover that. The default profile today has `sandbox = "none"`. Windows has no
OS sandbox.

## Options

**A. Keep growing the parser.** Every escape found becomes a rule, as now.
- For: no change to defaults. Works on Windows and with `sandbox = "none"`.
- Against: the table above. Each round finds about 2 serious escapes. Half of
  them are regressions caused by the previous round's fixes, and some forms
  can't be closed by a parser at all. Cost grows: a review round, roughly
  8 fixes and new ACs per round, plus a growing performance risk on every
  bash call.

**B. Rails advisory; OS sandbox mandatory for unattended runs.** The rails
stay as a question layer, tuned for questions people find useful (few false
positives). They are not claimed to be complete. Any run where shell commands
execute without a person seeing each one needs a working OS sandbox, and
fails closed if there is none. That covers `full-auto`, allow rules covering
`bash`, `--yes`/`--yes-risky`, headless, and `allow_all`.
- For: the guarantee rests on a kernel-enforced boundary that doesn't depend
  on parsing shell. Rails work stops chasing indirection. Over-asks can be
  removed without opening a hole.
- Against: changes what users experience (see Consequences). There is no
  unattended mode on Windows without an outer container. Sandbox costs apply:
  no unix sockets, no network unless allowlisted, `git commit` fails inside.
  The macOS signal gap needs its own fix.

**C. Hybrid: freeze the rails' scope; indirect forms ask only when
unsandboxed.** A documented list of direct forms stays a guaranteed rail in
every mode: the AC13–AC15 classes and the direct target and signal forms of
GRAFT-0190/0195. Indirect forms (variables, aliases, `IFS`, generated text
into a shell, programs named by input, nesting past the limit) ask only when
the sandbox is `none`. Under a working sandbox they run without a question.
New indirect classes are not added; an escape found outside the list is
documented, not fixed.
- For: keeps today's behaviour for unsandboxed users and makes the claim
  honest ("these forms, and no others"). Over-asks under the sandbox fall.
- Against: unsandboxed runs keep a parser that is known to be incomplete. Two
  regimes to document and test. The frozen list still needs maintaining when
  shells or tools change.

## Decision

Accepted by the maintainer on 2026-12-12 (option B; C is the fallback).

Adopt **B**: the OS sandbox is the safety boundary for unattended runs, and
the rails are an advisory question layer. **C** is the fallback if B's
usability cost turns out too high in evaluation. The maintainer may also
reject both and keep **A**. This ADR leaves that choice open.

If B is accepted:

1. Docs and spec say plainly that the rails are best-effort questions, not a
   containment guarantee. The guarantee is AC1/AC10 plus checkpoints.
2. A run where shell commands run without a per-command person needs a
   working OS sandbox or an explicit outer-sandbox declaration (for example
   the `ci` profile). Otherwise shell commands are refused, naming the cause.
3. Rail rules whose only job is indirection (variable, alias, `IFS`, loop,
   nesting and alias-body tracking) move behind `sandbox = "none"`. Where
   they over-ask with no matching escape found, they are dropped.
4. New rail rules need a graft record showing a direct, commonly generated
   form. Variants of indirection are closed by the sandbox, not by parsing.
5. macOS gains a Seatbelt signal restriction, or GRAFT-0195's direct forms
   stay rails there.

## Consequences

- **Profiles** (no edit in this ADR). `profiles/default.toml` keeps
  `sandbox = "none"` until evidence supports a change (AGENTS.md: defaults
  change only with evidence). The interactive `suggest` mode keeps working
  unsandboxed. `full-auto`, `--yes` and allow-all rules would refuse shell
  commands under the default profile unless the user picks `sandboxed`. A
  later evidence-backed change could make `workspace_write` the default on
  Linux and macOS. `ci` stays `allow_all` with `sandbox = "none"` but must say
  it relies on an outer container (a flag or a sandbox id such as `external`;
  its shape is a follow-up). `sandboxed` becomes the recommended profile for
  autonomous work.
- **Windows.** There is no OS sandbox, so unattended shell use needs WSL or a
  container (`ci`), and interactive `suggest` works as now with rails as
  questions. Under C, Windows keeps the full rails. This is the strongest
  argument for C over B.
- **SPEC-0006.**
  - AC1, AC10 and AC13 stay. AC13 gains a clause: unattended without a
    sandbox refuses.
  - AC14 (network fetchers) and AC15 (hidden characters) stay unchanged: they
    are cheap and useful as questions.
  - The indirection criteria (about AC159–AC274 where they cover variables,
    `IFS`, aliases, loops, nesting, git/gh alias bodies and programs named by
    input) are rewritten as "asks when unsandboxed", or retired with a note.
    Retired criteria keep their numbers, as with rejected grafts.
  - A new criterion covers the fail-closed rule for unattended runs.
- **GRAFT-0190/0195/0042** stay `trial`. Their hypotheses are restated as
  questions people find useful (precision), not completeness.
- **Code.** No seam change is expected. The sandbox seam already reports its
  confinement (ADR 0013, 0015). The check for "unattended without sandbox"
  lives in the CLI, which knows the mode and flags. If it needs core
  involvement, a follow-up ADR covers that.
- **Risk.** A user who runs `full-auto` unsandboxed today, and is protected
  only by the rails, would be refused instead. This is visible breakage, not
  silent unsafety, in line with "fail closed on safety".

## Migration and evaluation plan

Evidence that would decide between A, B and C:

1. **Real-model over-ask rate.** Record the eval set's shell commands
   (the offline eval runner, ROADMAP M4) under `default` and `sandboxed`. Count commands that hit
   a rail and how many of those a person would have answered "yes". The
   GRAFT-0190 bar applies: at most 1 in 100 workspace-local commands becomes
   a new ask. If indirection rules account for most of the over-asks, that
   favours B or C.
2. **Sandbox usability.** Run the same tasks under `sandboxed` and record
   failures the sandbox caused (sockets, network, `git commit`). If more than
   a few percent of tasks fail only because of the sandbox, that favours C,
   or B with a wider `sandbox_network` default.
3. **Escape containment.** Re-run the escape lines from reviews 382–522
   under bubblewrap and Seatbelt with home and `/` as canaries. B needs every
   one to be contained, or to fail, on Linux. On macOS, the signal lines show
   whether item 5 is required.
4. **Cost trend.** If A is kept, track serious escapes and regressions per
   review round. Two consecutive rounds with 0 serious findings and no
   regressions would argue that A has converged.
5. **Migration order** (only after acceptance):
   - docs and spec wording;
   - the unattended fail-closed check (warn for one release, then refuse);
   - indirection rules moved behind `sandbox = "none"` with corpus diffs
     (0 change in sandbox = none, fewer asks under the sandbox);
   - the macOS signal rule.

   Each step is a graft-style iteration with its own tests.

Until this ADR is accepted, rails work continues as A, with coarse
fail-closed fixes only.

---
id: GRAFT-0211
title: Stop what the agent's shell commands left running when an interactive session ends
kind: adopt
status: trial
seam: tools
donor: oh-my-pi
donor_version: "v19.4.10"
license: MIT
origin: clean-room
strategy: ""
opened: 2026-12-09
decided: ""
---

## Observation

oh-my-pi v19.4.10 changelog (coding-agent, *Breaking Changes*): "The
`bash.reapBackground` setting has been removed. Interactive sessions stop
unregistered shell children at session end, even with `nohup`.
Non-interactive sessions do not clean up external children"
([CHANGELOG.md at v19.4.10](https://github.com/can1357/oh-my-pi/blob/v19.4.10/packages/coding-agent/CHANGELOG.md)).
The same release gives every child left by `&`, `nohup` or `disown` a job
id, lists it in the bash result, and lets the model `wait` on it or kill it
([c1bd705](https://github.com/can1357/oh-my-pi/commit/c1bd7059c0c1240d6e32a94810a3bb504208614e),
[docs/tools/bash.md](https://github.com/can1357/oh-my-pi/blob/v19.4.10/docs/tools/bash.md):
"Interactive unregistered jobs survive turns, not session end. The
interactive host reminds the owner about unreported leftovers and terminates
owned, unregistered processes at session end, `nohup` included.").
omp can do this because it runs commands in its own embedded shell; the
mechanism is not portable to Oxgraft, only the behaviour is. Built from the
changelog and docs (behaviour only), so `clean-room`.

Oxgraft at this commit (verified by reading, not reproduced):

- SPEC-0002 AC114: every `bash` command runs in its own process group on
  Unix, and the group is killed on timeout or Ctrl-C, but "a command that
  exits normally still leaves what it started in the background running
  (unless it is a writing subagent's, SPEC-0003 AC71)".
- At exit the CLI calls `oxgraft_tools::background::kill_all()` /
  `StopOnDrop` (`crates/oxgraft-cli/src/main.rs`), which stops only
  registered `background: true` jobs (`crates/oxgraft-tools/src/background.rs`).
  A `npm run dev &`, `nohup ./server &` or `python -m http.server &`
  inside a foreground command is in no registry and keeps running after
  `oxgraft chat` exits.
- `FOREGROUND_ONLY` (`crates/oxgraft-tools/src/bash.rs`) already stops a
  writing subagent's leftovers when its command ends, so the group-kill
  code exists; only the main agent's leftovers are left alone.

## Why it matters

The model routinely starts servers and watchers with `&` to test against
them. After the user quits, those processes keep ports bound, keep writing
into the workspace and, in the default (unsandboxed) profile, keep running
with the user's rights with nobody watching. Users find them later with
`lsof` or a "port already in use" error.

## Hypothesis

With the change, in `chat` (and `run` on a terminal):

- a process started with `&`, `nohup … &` or `disown` by a foreground
  `bash` call is gone within the grace period after the session ends
  (normal exit, `/exit`, Ctrl-D, SIGTERM/SIGHUP to oxgraft);
- the same process keeps running between turns of a live session, as today;
- the bash result says when a command left processes running in its group
  (count and pids), so the model knows to stop them or to tell the user;
- `run --json` / non-interactive use keeps today's behaviour unless a flag
  asks for cleanup (a CI script may want a server it started to outlive the
  run).

Reject if any process outside the command's own group is ever signalled
(pgid reuse after the group emptied), or if the exit path gets slower than
the existing TERM-then-KILL grace when nothing is left.

## Implementation

Iteration 721 (SPEC-0002 AC125-AC130, amending AC114). Trial behind the
config flag `stop_leftovers = true` (off by default; user config or a
trusted workspace), `chat` only; no seam or core change, not a strategy
(the tools crate has a process-wide switch, `background::set_stop_leftovers`,
which `chat` sets). Unix only.

- Each command already leads its own process group (AC114). With the flag
  on, an unconfined foreground command's shell is waited for with
  `waitid(WNOWAIT)` (rustix, no `unsafe`), so it is not reaped. When it has
  exited, the group's live members are listed once (`/proc` on Linux, `ps`
  elsewhere). None: the shell is reaped as before. Some: the shell stays a
  zombie, so its pid, the group id, can't be reused, and the group is kept.
- The result gets one line naming the count and the pids (at most 10).
- Session end is `kill_all`/`StopOnDrop` (`/exit`, end of input, a second
  Ctrl-C, SIGTERM/SIGHUP, early return): TERM to each kept group, KILL once
  all are empty or after 500 ms, then the shells are reaped. Nothing kept:
  no delay. Groups that emptied on their own are reaped when the next one
  is kept.
- Caught: `cmd &`, `nohup cmd &`, `disown`, `( … ) &`, forks that stay in the
  group. Not caught: `setsid`, daemons that double-fork and call `setsid`,
  `set -m`, `systemd-run`, `docker run -d`, anything that calls `setpgid`.
  A child subreaper (`PR_SET_CHILD_SUBREAPER`) would catch the orphans of
  double forks too, but Oxgraft would then have to reap every orphan
  without stealing `std::process::Child` statuses; a cgroup needs a
  delegated cgroup v2 subtree. Both left for later.
- Unchanged: `run` (a CI script's server may outlive it), sandboxed
  commands (bubblewrap's PID namespace ends them; Seatbelt keeps AC114),
  writing subagents' commands (killed at once, SPEC-0003 AC71),
  `background: true` jobs.
- Windows: not covered. A Job Object per command would do it, but the
  Win32 calls need `unsafe` (or a new dependency wrapping them), so
  leftovers there keep running as before.

Verified on Linux: `leftovers_are_kept_named_and_stopped_at_session_end`
(`&` and `nohup … &` named, alive after the call, the shell a zombie until
the stop, gone after it; `setsid` escapes; off by default) and through the
CLI `chat_stops_what_foreground_commands_left_running` (gone after `chat`
exits, still running after `run`).

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

A test in `crates/oxgraft-tools` (`sleep 30 &` then session teardown: the
pid is gone) and a pgid-reuse test; no model eval needed.

## Decision

Pending.

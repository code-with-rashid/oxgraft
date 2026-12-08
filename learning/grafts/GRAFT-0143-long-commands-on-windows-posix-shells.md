---
id: GRAFT-0143
title: Pass long commands to Windows POSIX shells through the environment
kind: adopt
status: trial
seam: tools
donor: pi
donor_version: "v1.8.0"
license: MIT
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

Pi runs shell commands on Windows by putting the command in an environment
variable and passing a short fixed script to the shell
([packages/coding-agent/src/utils/shell.ts#L31-L46 at v1.8.0](https://github.com/earendil-works/pi/blob/v1.8.0/packages/coding-agent/src/utils/shell.ts#L31-L46)),
because Git Bash, MSYS2 and Cygwin cut `-c` arguments longer than about 8 KB.
Oxgraft prefers Git Bash's `sh` on Windows (GRAFT-0030) and passed the whole
command line as the `-c` argument, so long heredocs (a file written with
`cat <<EOF`, a long script) were cut and failed confusingly. (Policy is
`adapt`; written from the description, nothing copied, so `clean-room`.)

## Why it matters

Windows users with Git Bash: models write files and scripts through heredocs,
and those easily pass 8 KB.

## Hypothesis

Commands of any length up to the Windows environment limit (32 K characters)
run whole in Git Bash, MSYS2 and Cygwin; nothing changes on Unix or for
PowerShell.

## Implementation

`oxgraft-tools/src/bash.rs`: `invocation(kind, command, via_env)` builds the
program, arguments and environment; on Windows (`cfg!(windows)`, so the code
compiles and is tested everywhere) a POSIX shell gets
`-c '__oxgraft_command=$OXGRAFT_SHELL_COMMAND; unset OXGRAFT_SHELL_COMMAND;
eval " $__oxgraft_command"'` with the command in `OXGRAFT_SHELL_COMMAND`
(unset first, so the commands it starts don't inherit it; the leading space
keeps a command starting with `-` from being read as an `eval` option; plain
`eval --` fails in dash). Unix keeps `sh -c cmd`; PowerShell is unchanged.
Hooks and `verify_command` still pass `-c` (short, user-written). SPEC-0002
AC25. Tests: `long_commands_go_through_the_environment_on_windows` (argument
construction everywhere, and the script run through `sh` with a 20 KB heredoc
on Unix), `long_commands_run_in_a_posix_shell_on_windows` (cfg(windows): a
20 KB heredoc through the `bash` tool).

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

Windows-only behaviour, verified by the Windows CI job.

## Decision

Pending.

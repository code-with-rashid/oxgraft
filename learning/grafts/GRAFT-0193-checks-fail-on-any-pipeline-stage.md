---
id: GRAFT-0193
title: Checks Oxgraft runs itself fail when any stage of a pipeline fails
kind: avoid
status: trial
seam: session
donor: deepcode
donor_version: "v2.4.0"
license: MIT
origin: clean-room
strategy: ""
opened: 2026-12-09
decided: ""
---

## Observation

DeepCode runs a Goal's confirmed checks itself on every "complete" claim. A
command the agent proposed runs as an argument list with no shell, "so a
pipeline cannot hide a failure and the exit code is the command's own"; a
command the user typed with shell syntax (a pipe, `&&`, a glob, a variable)
runs in `bash -o pipefail -c`, "so a failing stage fails the check: `pytest |
tail` cannot hide failing tests"
([goal_checks.py at v2.4.0](https://github.com/HKUDS/DeepCode/blob/v2.4.0/core/agent_runtime/goal_checks.py),
[goals-and-headless.md § A checklist you confirm](https://github.com/HKUDS/DeepCode/blob/v2.4.0/docs/guide/goals-and-headless.md#a-checklist-you-confirm)).
Its older `rule` verifier still reads only the last command's exit code, and
the docs ask the agent to avoid pipes instead: the limitation the checklist
fixes.

## Why it matters

Oxgraft runs `verify_command`, `--until` and the finish check (GRAFT-0039,
GRAFT-0054) through the configured shell: `sh -c LINE` on Unix
(`crates/oxgraft-core/src/hooks.rs`, `Shell::default`), the `bash` tool's shell
elsewhere. Under `sh -c`, a pipeline's status is its last command's, so
`verify_command = "cargo test 2>&1 | tail -20"` (a common way to keep output
short) passes while tests fail, and the run finishes "verified". The same holds
for `--until "pytest | tee log"`. The failure is silent: the check's output
shows the failing tests, but nothing acts on it.

## Hypothesis

With the fix, the checks `false | cat`, `cargo test | tail` (with a failing
test) and `exit 1 | true` fail, and `true | cat`, `cargo test | tail` (passing)
pass, on Linux, macOS and Windows Git Bash; no existing e2e check changes
result. Reject only if a supported platform's shell can't express it and no
safe fallback (warning that the result can't be trusted) is acceptable.

## Implementation

Iteration 371, default on for checks (not behind a profile): it is a
correctness fix to an existing fail-closed feature, not a new strategy, and a
check that passes while its tests fail is the bug GRAFT-0039 exists to catch.
`run_check` (`crates/oxgraft-core/src/hooks.rs`) runs a `CheckKind::Check`
(`verify_command`, `--until`, the finish check) as `set -o pipefail` on a
line of its own, then the command, when `pipefail_supported(shell)`. Support
is probed, once per process and shell, by running
`set -o pipefail; (exit 7) | true` with the check shell and requiring exit 7
(dash's `set` error exits 2; a shell that ignored the option would exit 0);
`cmd`, `powershell` and `pwsh` are never probed. A probe that can't start or
takes over 5 s counts as unsupported. Without support the check runs as before
and the agent loop emits one warning per process for the first check with a
`|` outside `||` (`pipeline_warning`). `!command` (`CheckKind::UserCommand`)
and hooks are unchanged; the sentinel launcher (SPEC-0003 AC106-AC111) is
untouched, as only the line it passes on changes. Spec: SPEC-0003 AC112-AC113.

Behaviour change: under pipefail a stage killed by SIGPIPE when a later one
exits early (`yes | head -1`, `cmd | grep -q x`) now fails the check; the
usage docs give the workaround (`set +o pipefail;` or a temporary file).

Platforms: bash (Linux, macOS `/bin/sh`, Git Bash's `sh.exe`) gets it. dash
0.5.12, `/bin/sh` on Debian and Ubuntu 24.04, rejects the option, so there
`sh -c` checks run as before and warn; that is the most common Linux setup,
and choosing bash for checks there would change their shell, so it is left
for a follow-up. PowerShell and `cmd` on Windows: unchanged, warned. zsh, ksh
and BusyBox ash were not available to test; the probe decides at run time.

Tests: hooks `a_failing_pipeline_stage_fails_a_check` (bash; fails before the
fix: `false | cat` passed), `checks_without_pipefail_run_as_before_and_warn_once`;
e2e `a_failing_pipeline_stage_never_passes_a_check_silently` (`--until
"false | cat"` stops with exit 3 where `sh` has pipefail, else passes with one
warning).

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

## Decision

Pending.

## Review fix (iteration 378)

Pipefail has a known cost: a reader that stops early closes the pipe, the
writer dies of SIGPIPE, and pipefail reports that, so `cargo test 2>&1 |
head -50` exits 141 when the tests pass. Checks keep pipefail (a check that
can't wrongly pass matters more), but when one pipes into `head`, or `grep`
(`egrep`, `fgrep`, `rg`) with `-q`, `--quiet`, `--silent`, `-m N` or
`--max-count`, a warning, once per process, says so and suggests `tail` or a
file (SPEC-0003 AC129). Tests: hooks
`early_readers_under_pipefail_are_warned_about_once`,
`early_readers_are_head_and_quiet_or_bounded_greps`.

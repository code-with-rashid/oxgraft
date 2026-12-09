---
id: GRAFT-0193
title: Checks Oxgraft runs itself fail when any stage of a pipeline fails
kind: avoid
status: proposed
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

Not implemented. For checks only (not the model's `bash` tool, whose semantics
stay POSIX): run the check line with pipefail where the shell supports it
(bash, zsh, ksh; `set -o pipefail` in POSIX.1-2024 `sh`, present in recent
dash and BusyBox ash), probing once per process; where it isn't supported
(PowerShell, `cmd`, an old `sh`), warn once that a pipeline's earlier stages
can't fail the check. Spec in SPEC-0003 next to the verify-command criteria;
e2e tests through the mock provider.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

## Decision

Pending.

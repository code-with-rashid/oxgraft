---
id: GRAFT-0162
title: Refuse further edits after K unverified changes until a check runs
kind: adopt
status: trial
seam: session
donor: vtcode
donor_version: "0.188.5"
license: Apache-2.0
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

VT Code's anti-blind-editing: "After several effective mutations,
anti-blind-editing temporarily allows reads, inspection, task tracking, and
verification while blocking further workspace mutations until a verification
command completes." Failed mutations don't count; inspection commands are not
verification ([tool_specs.md](https://github.com/vinhnx/vtcode/blob/0.188.5/docs/tools/tool_specs.md),
[completion-verification.md](https://github.com/vinhnx/vtcode/blob/0.188.5/docs/development/completion-verification.md)).
Learned from the docs only; no VT Code source was read or adapted.

Oxgraft's `verify_command` (GRAFT-0039) runs a check after every turn that
edited or wrote a file, but it is opt-in, gives up after its failure rounds,
and doesn't run after turns whose only changes are shell commands
(`sed -i`, `mv`, a generator script). Without it nothing stops a model
from making change after change without ever running the tests.

## Why it matters

Long blind edit chains compound mistakes: the first test run then reports
many failures at once, mixed together, and the model has to unpick them.
Requiring evidence every K changes keeps each fix small.

## Hypothesis

With `verify_gate = 3` and no `verify_command`, tasks that need several edits
finish with fewer failing-test rounds at the end and no more turns overall,
because errors are caught one or two edits after they are made.

## Implementation

- `oxgraft-core/src/verify_gate.rs`: classifies each call as a change
  (`edit`, `write`, `apply_patch`, or a `bash` command not known to be
  read-only, judged per `&&`/`;`/`|` segment, with output redirection,
  `sed -i`, `find -delete` and the like counted as changes), a verification
  (a `bash` test/build/type/lint command such as `cargo test`, `pnpm run
  typecheck`, `pytest`, `go test`, `make`, or the configured verify command
  or finish check), or neither. Counts successful changes; a verification
  that reports an exit code (pass or fail) clears the count, so a failing
  test never stops the model fixing it. Background commands, refused calls
  and commands moved to the background at their timeout don't verify.
- At K the model gets one note in the tool results; later changes are
  refused with "Not executed: K file changes since the last test or build
  run…". Reads, searches and checks always run.
- No duplication with `verify_command`: its automatic run counts as a
  verification, and a change it will check at the end of the turn is not
  refused. The gate only acts where that check doesn't reach (no
  `verify_command`, the check gave up, or shell-only changes).
- `AgentConfig.verify_gate: Option<u32>`; config key `verify_gate` (0 or
  unset: off). Not in `profiles/default.toml`. Needs no trust: it only
  restricts the model.
- Differs from VT Code: no workspace fingerprinting of unknown shell
  commands (a syntactic list instead, unknown counts as a change), and MCP
  tools are not counted.

SPEC-0003 AC24. Tests: `classifies_changes_and_checks`,
`gate_nudges_refuses_and_clears`, `verify_gate_refuses_changes_until_a_check_runs`.

## Evaluation

Not yet run. Needs a multi-edit eval task with a test suite, run with
`verify_gate = 3` against the default profile without `verify_command`:
compare turns, tokens and final test pass rate.

## Decision

Pending.

## Review fix (iteration 253)

The classifier let changes through: `env rm -rf src` (`env` was read-only),
`echo $(rm x)`, `sort -o f`, `find -fprint0/-fprintf/-fls` were neutral, and
`false && cargo test` or `cargo build && rm -rf src` counted as a verification
because any check segment was enough. `env` is now skipped like an assignment
(its command is judged), substitutions are never read-only, output-file options
are changes, and a check counts only when it is reached (not after `false &&`,
`||` or `exit`) and nothing after it may change files. SPEC-0003 AC35, test
`hidden_changes_and_checks_that_do_not_run`.
## Review fix (iteration 255)

Review 222 (C3): the gate classified calls by tool name, so a custom
`[[tools]]` shell tool (`make migrate`, `cargo test -p {crate}`) was neutral:
it neither counted as a change nor cleared the gate, and MCP tools never
counted at all. The agent loop now classifies a custom tool by its expanded
command (its `action` is `bash` on that command), and an MCP call
(`mcp__…`) counts as a change (its effects are unknown, so fail closed) and
never as a verification. SPEC-0003 AC45; test
`verify_gate_judges_custom_and_mcp_tools_by_what_they_do`.

## Review fix (iteration 274)

An `exit` in a branch that may not run (`cd sub || exit 1; cargo test`, the
usual guard idiom) still marked the rest of the command as unreachable, so the
check counted as a change and pushed the gate toward refusing edits. Only an
`exit` that starts a `;`-chain (and is not piped) now ends the command; a
`{ exit 1; }` group still does. SPEC-0003 AC52; test
`hidden_changes_and_checks_that_do_not_run`.

## Review fix (iteration 276)

With a gate limit set, a read-only MCP workflow (docs or issue lookups) was
refused with "N file changes since the last test or build run", which is
wrong for MCP calls. They still count as changes (fail closed), but the gate
now tracks how many of the counted calls were MCP calls and words the refusal
and nudge accordingly ("possible changes (N of them MCP tool calls)", why they
count, and the configured verify command or finish check to run). SPEC-0003
AC53; tests `mcp_calls_are_named_in_the_refusal` and
`verify_gate_judges_custom_and_mcp_tools_by_what_they_do`.

## Review fix (iteration 285)

Fix 274 over-corrected: an `exit` after `&&` (`test -d sub && exit 0; cargo
test`, the "skip the rest" idiom) was treated as never ending the command, so
the check counted as a verification although it may never run while bash
still reports exit code 0. Now only an `||`-guarded or piped `exit` is
ignored; any other one, including an `exit` in the body of an `if` or a loop
(`then exit 0`, missed before), makes the later check not a verification.
`exit`, `return`, `test` and `[` are read-only, so a guarded exit isn't a
change by itself. SPEC-0003 AC70 (AC52 narrowed); test
`hidden_changes_and_checks_that_do_not_run`.

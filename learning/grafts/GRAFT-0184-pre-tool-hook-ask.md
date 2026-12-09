---
id: GRAFT-0184
title: Let a pre_tool hook ask the user to approve a call
kind: adopt
status: trial
seam: approval
donor: qwen-code
donor_version: "v0.29.7"
license: Apache-2.0
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

Qwen Code v0.29.7 ([dfbb40e](https://github.com/QwenLM/qwen-code/commit/dfbb40edfe507ab47824d284b3e05adf90492fb4),
`packages/cli/src/acp-integration/session/pre-tool-use-ask.ts`) routes a
PreToolUse hook's `ask` decision to the user's permission prompt instead of
treating it as a deny, with guards: an `ask` is never auto-approved, never
classified by AUTO mode, not bypassed by AUTO_EDIT, and "always allow" is
hidden for it (`learning/harnesses/qwen-code.md`, approval row). Claude
Code's hooks use the same JSON shape (`hookSpecificOutput.permissionDecision`
of `allow`, `deny` or `ask`, with `permissionDecisionReason`).

Oxgraft's pre_tool hooks could only allow (exit 0), block (exit 2) or fail
closed. A hook that wanted "a human should look at this one" had to block it
outright.

Qwen Code's policy is `adapt`, but no code was copied: this graft was built
from the commit message, the review notes and Claude Code's public hook
docs, so the origin is clean-room and NOTICE is unchanged.

## Why it matters

Teams write guards that know more than path or command rules: "migrations on
the production database", "a push to a release branch", "an MCP call that
spends money". Blocking those outright makes the agent useless for them;
allowing them in `full-auto` makes the guard useless. Asking a person is the
middle ground, and it must survive modes, allow rules and "always" answers,
or the guard is silently skipped.

## Hypothesis

With a hook asking about a class of calls, interactive sessions in
`full-auto` still stop at every such call (0 runs of a flagged call without a
"yes" from a person), and headless runs never run one (0, also with `--yes`
and `--yes-risky`), while calls the hook doesn't flag keep running without
prompts (no extra prompts). Measure on the eval set with a hook flagging one
command family: count flagged calls run without a person's yes (target 0)
and prompts for unflagged calls (target 0).

## Implementation

No strategy and no seam change: it is a hook result in core, like exit 2
(SPEC-0005 AC47-AC50).

- `crates/oxgraft-core/src/hooks.rs`: a pre_tool hook's stdout is read when
  it exits 0. A JSON object with `decision` (`ask`, `deny`/`block`,
  `allow`/`approve`) and `reason`, or Claude Code's `hookSpecificOutput`
  shape, gives `HookResult::Ask`, `Feedback` or `Ok`; an unknown decision is
  `Failed` (blocks). Stdout without a decision is ignored, as before, so
  existing hooks behave the same. Exit codes were not reused: exit 3 already
  blocks today, and turning it into a prompt would weaken existing hooks.
- `crates/oxgraft-core/src/agent.rs` (`guard_call`): every hook still runs,
  and a later block wins. An `ask` turns the decision into `Ask` unless a deny
  rule matched, skipping allow rules, inert auto-allow, "always" and the
  edited-command shortcut. `approval_requested` gets `asked_by: "hook"`. With
  no person (`Approver::is_person` false: headless, `--yes`, `--yes-risky`)
  or in a read-only subagent, it is denied by `policy` with the hook's reason.
  Otherwise the new `Approver::approve_hook` asks (additive default: `No`);
  an `Always` answer is taken as yes and not remembered. `WriterApprover`
  passes it to the parent's person.
- `crates/oxgraft-protocol`: `approval_requested.asked_by` (optional,
  append-only).
- `crates/oxgraft-cli`: `TerminalApprover` shows the reason (escaped, one
  line at a time) and offers no `[a]lways`.
- Docs: docs/usage.md "Hooks", docs/concepts/safety.md flowchart,
  docs/headless.md event table.

Tests: `hooks::tests::pre_tool_hooks_can_ask_on_stdout`,
`crates/oxgraft-core/tests/hook_ask.rs`,
`hook_ask_tests::writing_subagents_pass_a_hooks_question_to_the_person`,
`approval_indicator_tests::hook_questions_show_the_reason_and_offer_no_always`
and the e2e `a_pre_tool_hook_can_ask_for_approval` (headless denial with
`--yes --yes-risky`, and a scripted interactive yes in `full-auto`).

Not done: Qwen Code's `updatedInput` (a hook rewriting the call before the
prompt); a hook's `ask` in a parallel read batch prompts while the batch is
being checked, so its events are emitted after the answer.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

Not yet run: needs a hook flagging a command family and a model run on the
eval set. Behaviour is covered by the tests above.

## Decision

Pending.

## Review fix (iteration 344)

A deny could be lost, so the call ran: stdout that was not UTF-8 was dropped
whole (`read_to_string` failed), the legacy `decision` was read before
`permissionDecision` (so `approve` plus a Claude Code `deny` allowed it), and a
decision followed by a log line was ignored as unparsable. Stdout is now read
as bytes and decoded lossily (SPEC-0005 AC51), the stricter of the two fields
decides (unknown > deny > ask > allow, AC52), and output that looks like a
decision but is not exactly one JSON object blocks the call (fail closed,
AC51). Test: hooks `a_hooks_deny_is_never_ignored`.

## Review fix (iteration 346)

With stdout piped for decisions, a hook that left a background process holding
its stdout (or stderr) open stalled the call until that process exited, past
the hook's timeout. The pipes are now read on threads that keep what they
read, and are waited for only until the timeout runs out; a pre_tool hook
whose output is still held open blocks the call, other events go on with what
was read (SPEC-0005 AC53). Test: hooks
`a_background_process_holding_output_cannot_stall_a_hook`.

## Review fix (iteration 358)

A hook that timed out had only its shell killed, so what it started (and
what held its pipes, iteration 346) kept running. Hooks now share
`run_check`'s process-tree handling (iteration 355, `spawn_tracked`,
`wait_tracked`, `end_tracked`): on Unix a hook runs in its own process group,
killed at a timeout, on an interrupt that comes while it runs, and after it
exits if something it left still held its output open past the timeout. A
redirected background command (`daemon >/dev/null 2>&1 &`) survives an
on-time exit: unlike a check, a hook may start a service on purpose, and the
346 message tells users to do exactly that. A hook started after an interrupt
(`session_end`) is not cut short; a second Ctrl-C stops running hooks with the
checks. Windows ends the tree with `taskkill /T` at a timeout or interrupt
(SPEC-0005 AC54). Tests: hooks `a_hook_that_overstays_leaves_nothing_running`,
`an_interrupt_stops_a_running_hook`.

## Review fix (iteration 359)

As for checks (GRAFT-0039), the wait for a hook's output after its shell
exited ignored the cancel flag, so an interrupt waited out the hook's timeout
while a background process held a pipe. The wait now polls the flag; an
interrupt stops it and the hook's group, and the hook fails as interrupted
(SPEC-0005 AC55). Test: hooks `an_interrupt_stops_the_wait_for_held_output`.

## Review fix (iteration 360)

A hook running when Oxgraft got SIGTERM or SIGHUP kept running in its own
process group; the signal handler now stops running hooks and checks before
exiting (SPEC-0003 AC105). Test: e2e `sigterm_stops_running_hooks`.

## Review fix (iteration 361)

Hooks share the checks' sentinel (GRAFT-0039): a group member that keeps the
group's id taken until the hook ends, so the group signalled after a reaped
hook shell is never one that reused the id (SPEC-0003 AC106). A redirected
background command a hook keeps is unaffected: the sentinel just exits.

## Review fix (iteration 362)

A hook in its own process group that touched the terminal (a `stop` hook's
`git push` asking for a passphrase) was stopped by SIGTTIN/SIGTTOU and hung
silently. Hooks now run like checks (GRAFT-0039): stdin from `/dev/null`,
`GIT_TERMINAL_PROMPT=0`, and through `setsid` where installed, so they have
no controlling terminal and `/dev/tty` fails at once (SPEC-0005 AC56). Test:
hooks `checks_and_hooks_never_wait_on_the_terminal`.

## Review fix (iteration 363)

A hook's group is stopped with `kill` at a fixed system path, not the first
on `PATH` (SPEC-0003 AC108). Test: e2e
`a_kill_on_path_is_not_used_to_stop_hooks`.

## Review fix (iteration 364)

A hook that `exec`s a program reaping until no child is left (tini, a perl or
python `wait` loop) waited on the group's sentinel until its timeout, which
blocks a `pre_tool` call. The sentinel is now double-forked, so it is not the
hook's child (SPEC-0005 AC57, SPEC-0003 AC109). Test: hooks
`a_command_that_reaps_every_child_is_not_held_by_the_sentinel`.

## Review fix (iterations 365-366)

Without `/bin/sh` (Termux) every hook failed to start, so every `pre_tool`
hook blocked its call; hooks now run without a sentinel there, as checks do
(SPEC-0003 AC110, SPEC-0005 AC57). A hook's group is stopped and taken off
the running list in one step under its lock, before its shell is reaped
(SPEC-0003 AC111). Tests: hooks `without_bin_sh_a_check_runs_without_a_sentinel`,
`a_listed_checks_group_stays_taken_while_the_list_is_held`.

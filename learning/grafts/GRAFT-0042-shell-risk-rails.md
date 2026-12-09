---
id: GRAFT-0042
title: Deterministic risk rails for shell commands
kind: adopt
status: trial
seam: approval
donor: openhands
donor_version: ""
license: MIT
origin: clean-room
strategy: ""
opened: 2026-11-25
decided: ""
---

## Observation

OpenHands (software-agent-sdk v1.64.0, security/defense_in_depth/policy_rails.py) forces HIGH risk for fetch-to-exec, raw-disk writes and catastrophic deletes regardless of what the model labels the action.

## Why it matters

Allow rules such as `bash *` or an 'always' answer are broad; the commands that do irreversible damage are a small, recognisable set and should never ride on a blanket approval.

## Hypothesis

No pipe-to-shell, forced recursive delete, raw disk write, mkfs or sudo runs without a yes given for that exact command.

## Implementation

`oxgraft_strategies::approval::shell_risk` checks each simple command (and the whole line for pipes); `ordered_rules` turns a matching allow into ask and reports the reason through the new `needs_fresh_yes` seam method (ADR 0006), so core ignores 'always' for it. Deny rules still win; allow_all is untouched.

## Evaluation

Unit and end-to-end tests cover the behaviour (oxgraft-strategies `rails_flag_dangerous_commands`, `risk_rails_beat_allow_rules`; oxgraft-core `risky_commands_ignore_always_answers`). A comparative
evaluation against the `baseline` profile on agentic-arena tasks is pending (ROADMAP M4).

## Decision

Pending maintainer review.

## Review fix (review 498, iteration 506)

- M5 (iteration 506, tests only): `pathological_expansions_finish_quickly_and_fail_closed`
  and four similar tests held each judgement to 1-1.5 s, which a debug
  build on a CI machine 2-3 times slower than a laptop could exceed
  (`echo !(a) `×20 000 took 0.5 s here). The linear shapes are now judged by
  growth (`assert_linear`: doubling the line at most about doubles the time,
  as in fa35668) and every clock is a generous 5 s (`SLOW_CI_BOUND`), which
  only a regression to the old seconds or minutes breaks.

Review fix (iteration 511, review 508 C4): the growth check of 506 passed
when judging 2n took under 3 times n plus 300 ms, one run each, so at the
test's sizes only one shape of seven would have caught a pure quadratic
regression, barely. It now compares n with 4n (5 000 and 20 000), the
fastest of three runs each, with a ratio of at most 6 and 20 ms of slack:
linear measured 4.0 to 4.4 in a debug build. With the quadratic
`subscript_runs_code` of before 473 put back, the `[a` shape measured 10.9
and the test failed; restored after (SPEC-0006 AC254). Test:
`pathological_expansions_finish_quickly_and_fail_closed`.

Review fix (iteration 514, review 513 C1): the n-vs-4n growth check still
flaked with four busy loops on four cores (1 run in 4), since linear shapes
measured up to 6× and the best-of-three small and large runs were taken in
sequence. It now compares n (1 250) with 16n, the fastest of three runs
each interleaved small/large, bounds the ratio at 48 plus 20 ms, and takes
a failed comparison once more before failing. Under load linear shapes
measured up to 26× (debug) and 51× (release, where the 20 ms covers it);
the quadratic `subscript_runs_code` of before 473 measured 80 to 127× and
failed the test in debug and release builds (restored after). With four
busy loops: 12 of 12 debug and 12 of 12 release runs of the strategies lib
passed (SPEC-0006 AC257). Test:
`pathological_expansions_finish_quickly_and_fail_closed`.

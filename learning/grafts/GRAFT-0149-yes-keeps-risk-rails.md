---
id: GRAFT-0149
title: --yes does not approve risk-rail commands
kind: avoid
status: trial
seam: approval
donor: kimi-code
donor_version: "@moonshot-ai/kimi-code@2.9.1"
license: MIT
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

Kimi Code's middle mode (`/yolo`) auto-approves ordinary calls but still asks
about dangerous commands and sensitive files; only `/auto` drops those checks
([interaction guide](https://github.com/MoonshotAI/kimi-code/blob/7216a4ce554d24dc36c6584ff3a763d11369764c/docs/en/guides/interaction.md#the-three-permission-modes)).
Warp shows the opposite failure: its auto-approve skipped the command
denylist by default
([8084778](https://github.com/warpdotdev/warp/commit/8084778290650c50231b8f6a0ac7b77570f42bbd),
commit subject only; clean-room donor). In Oxgraft, `-y` used
`Fixed(Answer::Yes)`, so `oxgraft run -y` ran `curl … | sh` or `rm -rf`
without anyone seeing it; the risk rails (GRAFT-0042) only took effect in the
interactive prompt.

## Why it matters

`--yes` is what headless and CI runs use, which is where nobody is watching,
and the rails exist for exactly those commands.

## Hypothesis

Under `--yes`, rail commands are declined with guidance and the model finds
another way or reports what to run; ordinary asks are unaffected (verified by
an end-to-end test both ways). Cost: one explicit flag, `--yes-risky`, for
disposable sandboxes.

## Implementation

`oxgraft-cli/src/main.rs`: `Unattended` approver for `--yes` (run and chat)
answers yes unless the call is `bash` and `shell_risk` matches, then
`NoWith(...)`. `--yes-risky` (requires `--yes`) restores the old behaviour.
Profiles whose approval strategy allows without asking (`allow_all`, the
`ci` profile) are unchanged. SPEC-0006 AC13; test
`yes_does_not_approve_risky_commands`.

## Evaluation

A guard, not a behaviour change for ordinary tasks: the test is the evidence.

## Decision

Pending.

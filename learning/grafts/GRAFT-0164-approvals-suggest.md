---
id: GRAFT-0164
title: Propose allow rules from commands approved by hand
kind: adopt
status: trial
seam: approval
donor: hermes-agent
donor_version: "v2026.9.24"
license: MIT
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

`hermes approvals suggest` mines past approvals into allowlist proposals,
never proposes destructive classes, masks credentials, and changes nothing
without `--apply`
([security.md](https://github.com/NousResearch/hermes-agent/blob/v2026.9.24/website/docs/user-guide/security.md#mining-approval-history-hermes-approvals-suggest)).
In Oxgraft, a user who approves `cargo test …` twenty times a week has to
notice the pattern and write the rule themselves; "always" only lasts one
session.

## Why it matters

Prompt fatigue makes people answer `y` without reading, or switch to
`--yes`/`full-auto`, which is worse. Narrow, evidence-backed rules cut the
prompts while the rest stays asked.

## Hypothesis

Proposing a rule only for a command prefix that the user approved at least N
times, that the current rules still ask about, and that is neither a risk
rail nor a destructive class, removes the most frequent prompts without
widening what runs unasked beyond what the user already approved.

## Implementation

- `oxgraft-cli/src/suggest.rs`: `ran_commands` pairs `bash` tool calls with
  their results in saved sessions and keeps those that ran as written
  (declined, denied, blocked and edited calls are dropped; failed commands
  still count: they were approved). `suggest` groups them by the prefix an
  "always" answer would cover (`always_keys`, so wrappers and commands with
  substitution or redirection give no prefix), skips risk rails
  (`shell_risk`), a destructive list (`rm`, `mv`, `chmod`, `sudo`,
  `git push/reset/clean/checkout/…`, `* publish`, `terraform apply`, …) and
  anything the current rules no longer ask about, and masks secret values.
- `oxgraft approvals suggest [--min N]` prints TOML (`<prefix> *` and the
  bare prefix) and writes nothing. There is no `--apply`: pasting is the
  review step.

Limitations: compacted sessions have lost their early messages; the history
can't tell an answer from `--yes` from a typed `y` (both count). With
GRAFT-0158 events stored, a later version could count only typed answers.

SPEC-0004 AC33. Tests: `declined_denied_and_edited_commands_do_not_count`,
`proposes_frequent_safe_prefixes_only`, `destructive_matches_first_word_or_two`,
`approvals_suggest_proposes_rules_from_approved_commands` (e2e).

## Evaluation

Offline tests only. Worth measuring: prompts per session before and after
pasting the proposals, on a real workspace's history.

## Decision

Pending.

## Review fix (iteration 258)

Review 222 (C6): every `bash` call that ran was counted as "approved by
hand", including calls run under `--yes`, an earlier "always" answer or an
allow rule, and session files were read from the workspace with no trust
check, so a cloned repository could commit made-up sessions that the output
presented as the user's own approvals. Sessions now record the ids of calls a
person approved at an interactive prompt (`approved_by_hand`, optional and
append-only; `Approver::is_person` is true only for the terminal prompt),
only those are counted, and an untrusted workspace's sessions are not read.
SPEC-0004 AC40, AC41; tests `only_calls_approved_at_a_prompt_count`,
`approvals_suggest_proposes_rules_from_approved_commands` (e2e).

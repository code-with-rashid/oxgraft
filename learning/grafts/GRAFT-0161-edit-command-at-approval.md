---
id: GRAFT-0161
title: Edit a shell command at the approval prompt, re-checked by every rule
kind: adopt
status: trial
seam: approval
donor: warp
donor_version: "master@fe7a4cc"
license: AGPL-3.0
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

Warp's approval card lets the user edit a proposed shell command in place;
the edited text runs as the pending action, and an empty edit cannot be
approved (product spec CODE-1809, learned from the README and specs only:
Warp is `clean-room`). Oxgraft's prompt offered yes, no, always, or written
guidance. A command that is almost right (wrong flag, missing `-n`, the wrong
directory) had to be declined with instructions and then re-proposed by the
model, which costs a turn and a second prompt.

## Why it matters

The fix is usually smaller than the explanation. But an edited command must
not become a way around policy: Warp's own auto-approve bypasses its denylist
by default, which is the limitation to avoid.

## Hypothesis

`[e]dit` saves a turn per near-miss command without weakening safety if the
edited command is checked again from the start (hooks, deny rules, risk
rails) and only a plain `ask` is treated as answered.

## Implementation

- `oxgraft-core`: `Answer::Edit(String)`. For a call whose input has a
  `command` string, core emits `approval_resolved` `edited`, then runs
  `execute` again with the rewritten input; `RunState.user_edited` marks it
  so a plain `ask` for exactly that input is answered (`allow`, `user`).
  Risk rails ask again, deny rules and hooks still deny. The model's tool
  call stays in history unchanged (append-only); the result starts with
  "[The user edited your command before it ran. What ran instead:]".
  An edit answer for a tool with no command is a decline.
- `oxgraft` CLI: the terminal prompt offers `[e]dit` when the call has a
  command; it shows the current command and reads the replacement (empty
  goes back to the prompt). `--yes` never edits.
- Docs: getting-started, safety diagram, headless event table.

SPEC-0006 AC17. Test: `edited_commands_run_instead_and_are_rechecked`.

## Evaluation

Interactive-only; the tests show the edited command runs, is re-asked when
risky, and is refused for tools without a command. Turn savings would need
a user study, not the offline suite.

## Decision

Pending.

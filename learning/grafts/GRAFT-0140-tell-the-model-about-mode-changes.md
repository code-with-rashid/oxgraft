---
id: GRAFT-0140
title: Tell the model when the approval mode changes in chat
kind: adopt
status: trial
seam: approval
donor: qwen-code
donor_version: "v0.29.6"
license: Apache-2.0
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

Qwen Code tells the model when the permission mode changes
([packages/core/src/core/permission-context.ts at v0.29.6](https://github.com/QwenLM/qwen-code/blob/v0.29.6/packages/core/src/core/permission-context.ts),
[commit bce779b](https://github.com/QwenLM/qwen-code/commit/bce779b3da1ccf9acfedea2c84809bc8f1c09d66)).
Oxgraft's chat `/mode` (GRAFT-0077) switched the policy silently: after
`/mode read-only` the model kept proposing edits that were then refused, and
after `/mode full-auto` it kept asking for permission. This updates GRAFT-0077.
(Policy is `adapt`; nothing was copied, so `clean-room`.)

## Why it matters

Wasted turns and refusals after a mode switch; the model learns the new rules
only by failing.

## Hypothesis

After a switch, the next message carries one line naming the mode and what it
refuses or allows, so the first action after the switch fits it. Cost: one
line, once per switch.

## Implementation

`oxgraft-cli/src/main.rs`: chat remembers the mode the model was last told
about; when `/mode` changed it, `mode_note` is appended to the next user
message, e.g. "[Approval mode is now read-only: edits, shell commands and MCP
tools will be refused; describe changes instead.]". It is part of the new
message, so history is only appended to (prompt cache intact). Switching back
before sending adds nothing. `/model` doesn't change the profile in chat (the
edit format chosen at startup stays), so it needs no note. SPEC-0004 AC32.
Test: `chat_mode_change_is_noted_in_the_next_message`.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

Interactive behaviour; measure refused calls right after `/mode` switches.

## Decision

Pending.

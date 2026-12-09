---
id: GRAFT-0130
title: Escape hidden characters in approval prompts
kind: adopt
status: trial
seam: approval
donor: kilocode
donor_version: v7.8.44
license: MIT
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

Kilo Code escapes control, bidirectional and invisible characters before it
shows a command or path for approval
([`display.ts` at v7.8.44](https://github.com/Kilo-Org/kilocode/blob/v7.8.44/packages/opencode/src/kilocode/skills/display.ts),
[commit 8345515](https://github.com/Kilo-Org/kilocode/commit/8345515276ff26af38369fc03a7db28ddbe094cf)).
Learned from behaviour and these descriptions; Oxgraft's code is its own.

## Why it matters

The approval prompt is the user's last check before a command runs.
`TerminalApprover` printed `action.resource` raw, so a command containing
`\r\x1b[2K` erased itself from the screen and the user approved text they
never saw. `printable()` and `render::plain()` handled C0 controls but let bidi
overrides such as U+202E (which display text in reverse) and zero-width
characters through.

## Hypothesis

The user always sees what will actually run: no model-supplied text in an
approval prompt can repaint the line, hide part of itself, or display in
another order than it executes.

## Implementation

`render::escape_for_display` shows C0 and C1 controls and DEL as `\xNN`, and
bidi controls (U+202A–202E, U+2066–2069, U+200E/F, U+061C), zero-width and
invisible formatting characters (U+200B–200D, U+2060–2064, U+FEFF, U+00AD) and
line/paragraph separators (U+2028/2029) as `\u{NNNN}`. It is applied to the
approval detail and "always" scope, the edit/write previews (line by line, so
real newlines stay; tabs become spaces), `/diff` output in chat, and the
`→ tool` activity line. `render::plain` (assistant prose) also escapes bidi
controls but keeps zero-width joiners, which emoji sequences need.

## Evaluation

`hidden_characters_are_escaped_for_display` (table test, oxgraft-cli render),
`approval_answers_are_read_generously` (printable and approval detail), and the
end-to-end `approval_prompt_escapes_hidden_characters` (failed before: the raw
`\r\x1b[2K` reached the terminal). No comparative evaluation is needed for a
display safety fix; pending maintainer review.

## Decision

Pending maintainer review.

## Review fix (iteration 583): stored session text

Model output was already stripped, but session files are workspace content:
a planted `title` printed by `oxgraft sessions` carried raw OSC 0 / OSC 52
sequences (terminal title, clipboard write). Ids, titles, models, checkpoint
and worktree labels and `undo` lines now go through `escape_for_display`
wherever they are printed, and `oxgraft export` to a terminal through
`plain`. SPEC-0004 AC54; test `planted_session_title_is_escaped_in_listings`.

## Review fix (iteration 586): warnings and repository descriptions

Repository text still reached the terminal raw outside session listings:
values from an untrusted `.oxgraft/config.toml` echoed by the "ignoring …"
warnings, custom command descriptions in `/help`, subagent descriptions in
`/agents`, skipped skill and instruction file paths, `oxgraft config`,
`oxgraft doctor` and `worktree list` errors. Every `oxgraft: warning:` line
now goes through one `render::warn` helper, and those sinks (and the final
error line) through `render::escape_lines`, which escapes like
`escape_for_display` but keeps line breaks. SPEC-0004 AC56; tests
`untrusted_config_values_reach_the_terminal_raw_in_warnings`,
`repo_command_description_reaches_the_terminal_raw_in_help`,
`messages_are_escaped_line_by_line`.

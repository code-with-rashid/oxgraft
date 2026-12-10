---
id: GRAFT-0040
title: Protected paths always need an explicit yes
kind: adopt
status: trial
seam: approval
donor: qwen-code
donor_version: ""
license: Apache-2.0
origin: clean-room
strategy: ""
opened: 2026-11-25
decided: ""
---

## Observation

Qwen Code (v0.28.4 docs) routes writes to self-modification and persistence paths (its settings, QWEN.md, AGENTS.md, hooks, skills, .git/, CI workflows) away from any auto-approval fast path.

## Why it matters

An agent that can silently rewrite its own instructions, hooks, CI or git internals can persist a prompt injection or escalate its own permissions.

## Hypothesis

No write to a protected path happens without an explicit user yes, under any profile or rule.

## Implementation

edit/write on .oxgraft/, .git/, .github/workflows/, .agents/, .claude/, .gemini/, .mcp.json and AGENTS.md/CLAUDE.md/GEMINI.md (any directory) are forced to `ask`, ignoring allow rules, allow_all and earlier `always` answers.

## Evaluation

Unit and end-to-end tests cover the behaviour (oxgraft-core `protected_paths_always_ask_and_mistakes_trip_the_breaker`). A comparative
evaluation against the `baseline` profile on agentic-arena tasks is pending (ROADMAP M4).

## Decision

Pending maintainer review.

## Review fix (iteration 581): resolved paths and nested repositories

The check ran on `workspace.join(path).canonicalize()` and fell back to the
raw joined string for a file that didn't exist yet, so `./.git/hooks/x`,
`src/../.oxgraft/sessions/x.json` and a planted `hl -> .git/hooks` link
passed in `auto-edit`; and only the root `.git/` was protected, so a nested
clone's `vendor/lib/.git/config` (fsmonitor) was writable without a prompt.
`is_protected` now normalises and resolves the path as far as it exists
(`session::inside`), treats an unresolvable path as protected, and matches
`.git` as a path component at any depth. SPEC-0006 AC295; tests
`nested_git_directories_are_protected`,
`auto_edit_asks_for_protected_paths_however_they_are_spelled`,
`auto_edit_asks_before_rewriting_a_nested_repositorys_git_config`.

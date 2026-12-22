---
id: GRAFT-0225
title: Ask before a file tool writes a script that a configured hook runs
kind: adopt
status: proposed
seam: approval
donor: claude-code
donor_version: "v2.1.346"
license: proprietary
origin: clean-room
strategy: ""
opened: 2026-12-12
decided: ""
---

## Observation

Claude Code 2.1.346 CHANGELOG: "Changed auto mode to check Claude's edits to
scripts that your `PreToolUse` and `PermissionRequest` hooks run"
([changelog](https://github.com/anthropics/claude-code/blob/v2.1.346/CHANGELOG.md)).
Reference donor: changelog only; how the check decides is not documented.

## Oxgraft today (checked 2026-12-12, by reading code)

Hooks run outside any sandbox. `hook_scan` reads a hook's command at start and
`hooks::Pins` records the files it runs by SHA-256; a hook whose file changed is
**refused when it next runs** (SPEC-0005 AC113 onward). Writes are not stopped:
`Agent::protected_path` (`crates/oxgraft-core/src/agent.rs`) asks only for fixed
names (`.oxgraft/`, `.agents/`, `.claude/`, `.github/workflows/`, `.git`,
`AGENTS.md`, …), so `edit scripts/check.sh`, where `scripts/check.sh` is a
pre_tool hook's script, runs unasked in `auto-edit` mode, and the user learns
only when the hook is refused later, possibly mid-task.

## Why it matters

A policy hook the agent can silently disable is a weak policy; refusing the hook
afterwards is safe but surprising. Asking at the edit puts the decision with the
person when it is made, and touches one of the open maintainer questions
(STATUS "Strict hook scanning scope").

## Hypothesis

With the graft, `write`/`edit` (and `apply_patch` targets) on any file in the
pinned set ask, whatever the mode, with the reason "a configured hook runs this
file"; headless runs deny. Bash writes are still caught by the existing pin.
Test: a pre_tool hook running `scripts/guard.sh`; the mock model edits it in
`auto-edit` and `full-auto`: the call asks (or is denied headless), and an edit
to an unrelated script does not. Reject if it asks for files no hook runs.

## Implementation

Pass the pinned files (already resolved by `Pins`) to the approval policy as
extra protected paths, at the same point `is_protected` is consulted. Approval
seam input only; no new seam.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

## Decision

Pending.

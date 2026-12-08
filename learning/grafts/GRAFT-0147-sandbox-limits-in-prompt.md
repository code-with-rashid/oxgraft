---
id: GRAFT-0147
title: Tell the model what the sandbox allows
kind: adopt
status: trial
seam: sandbox
donor: codex
donor_version: "rust-v0.174.0"
license: Apache-2.0
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

Codex describes the active sandbox (writable roots, network) to the model in
its prompt
([42c3209](https://github.com/openai/codex/commit/42c320991eb0b8c8042341eb7dcea4711d31bfa0)).
Oxgraft's `workspace_write` sandbox (GRAFT-0025, 0133) blocks writes outside
the workspace, to `.git` and agent config, and all network access, but the
model learned that only from failing commands.

## Why it matters

A model that doesn't know the limits retries `npm install`, `git commit` or
`curl` in a loop, or hunts for workarounds, which wastes turns and looks like
sandbox evasion.

## Hypothesis

With a short note in the system prompt, sandboxed runs spend fewer turns on
commands that cannot succeed and end by saying what must be run outside. The
prompt of profiles without a sandbox is byte-for-byte unchanged (verified by
test).

## Implementation

`oxgraft-core/src/agent.rs` `sandbox_note`: asks the profile's sandbox
strategy for the confinement of a shell command (no seam change) and, when it
is `Restricted`, appends where commands can write, that `.git` and agent
config are read-only, and whether network is allowed. SPEC-0003 AC21; test
`the_prompt_describes_the_sandbox_only_when_there_is_one`.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| sandboxed (before) | | | | | |
| sandboxed (with note) | | | | | |

Needs the evaluation runner with tasks that hit the sandbox (install, commit,
download).

## Decision

Pending.

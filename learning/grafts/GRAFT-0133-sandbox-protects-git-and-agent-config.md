---
id: GRAFT-0133
title: Keep .git and agent config read-only inside the sandboxed workspace
kind: adopt
status: trial
seam: sandbox
donor: codex
donor_version: rust-v0.174.0
license: Apache-2.0
origin: clean-room
strategy: workspace_write
opened: 2026-12-08
decided: ""
---

## Observation

Codex's workspace-write sandbox keeps top-level metadata paths (`.git`, `.agents`,
`.codex`, `.aws`) read-only under every writable root, and for a git worktree
follows the `.git` pointer file to the real gitdir. Linux mounts them back with
read-only bind mounts after the writable ones; macOS adds Seatbelt `deny
file-write*` subpath rules after the allows.
[permissions.rs#L51-L62](https://github.com/openai/codex/blob/rust-v0.174.0/codex-rs/protocol/src/permissions.rs#L51-L62),
[#L891-L894](https://github.com/openai/codex/blob/rust-v0.174.0/codex-rs/protocol/src/permissions.rs#L891-L894),
commit df8dd9a56bf389b6067e5f9cb05d3595981647c3.

## Why it matters

Our `workspace_write` bound the whole workspace writable. A sandboxed command
could write `.git/hooks/pre-commit`, `.oxgraft/config.toml` hooks, `.claude`
commands or `.mcp.json` servers: code that the user's next `git commit` or the
next Oxgraft run executes *outside* the sandbox. That turns "confined" into
"confined until later". It also let bash bypass the GRAFT-0040 approval gate,
which only covers the edit and write tools.

## Hypothesis

No sandboxed command can persist code that runs unconfined later, while
ordinary edits, builds, `git status` and `git diff` keep working. Measured by
unit tests on the generated mounts/profile and a real bwrap/Seatbelt test; no
task-pass regression expected on agentic-arena tasks (they don't commit).

## Implementation

`crates/oxgraft-tools/src/sandbox.rs` (strategy `workspace_write`, own code):

- `read_only_paths` lists, under each writable root, the GRAFT-0040 protected
  set plus `.codex` and `.aws`: `.git`, `.oxgraft`, `.agents`, `.claude`,
  `.codex`, `.gemini`, `.github/workflows`, `.aws`, `.mcp.json`, `AGENTS.md`,
  `CLAUDE.md`, `GEMINI.md`; canonicalized, so a symlink is protected at its
  target. A `.git` file is followed to its `gitdir:` and that gitdir's
  `commondir`. Only paths inside a writable root are kept.
- Linux: `--ro-bind-try` for each, after the writable binds.
- macOS: one `(deny file-write* (subpath …))` rule after the allows (this also
  stops the paths being created when they don't exist yet).
- `git commit` from sandboxed bash is refused by default (it writes `.git`).
  A path listed explicitly in the sandbox's `writable` list is not re-protected,
  so a future writable-paths setting can opt out; there is no config key for it
  today (see below).

Spec: SPEC-0006 AC10. Tests: `bwrap_keeps_git_and_agent_config_read_only`,
`protected_symlinks_are_canonicalized`, `worktree_gitdir_is_followed`,
`explicitly_writable_path_is_not_reprotected`,
`seatbelt_denies_protected_paths_after_allowing_the_workspace`,
`git_metadata_is_read_only_in_the_sandbox_when_available` (skipped when no OS
sandbox works).

Limits: on Linux a protected path that doesn't exist yet isn't mounted, so a
command could still create e.g. `.claude/` in a repo that has none (bwrap would
have to create a host mountpoint to cover it). The sandbox seam has no
per-profile writable list, so there is no `git commit` opt-out key yet.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

Unit tests only so far; the real-sandbox test needs bwrap with user namespaces
(or macOS).

## Decision

Pending maintainer review.

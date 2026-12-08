---
id: GRAFT-0118
title: Trust a workspace's executable config by fingerprint, not by path alone
kind: adopt
status: trial
seam: extension
donor: gemini-cli
donor_version: "v0.72.1"
license: Apache-2.0
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

gemini-cli (v0.72.1) records a content signature for installed extensions and treats a changed
extension as needing consent again
([extensions reference](https://github.com/google-gemini/gemini-cli/blob/v0.72.1/docs/extensions/reference.md),
[contentSignature.ts](https://github.com/google-gemini/gemini-cli/blob/v0.72.1/packages/cli/src/config/extensions/contentSignature.ts)).

## Why it matters

Oxgraft trusted a workspace by path only (`trusted_workspaces` in the user config). After trusting a
repository, a `git pull` that adds a hook, an MCP server, a `verify_command`, approval rules, a profile
or a named agent ran it on the next start with no prompt: the user agreed to the repository as it was,
not to whatever its authors push next.

## Hypothesis

No hook, MCP server, rule, profile, agent or verify command that changed after the user trusted the
workspace runs before the user has seen the list of changed files; unchanged workspaces never prompt.

## Implementation

Our own Rust (no upstream code): `crates/oxgraft-cli/src/trust.rs`. The trust store `trust.json` (next to
the user config) maps each trusted workspace to a SHA-256 fingerprint plus per-file digests of
`.oxgraft/config.toml`, `.mcp.json`, `profiles/*.toml`, `.agents/agents/*.md`, `.claude/agents/*.md` and
the files inside the workspace that hook, MCP-server and verify commands name. Symlinks leaving the
workspace and special files (FIFOs, devices) are recorded as markers without being read; paths with `..`
or outside the workspace are skipped. `config::resolve` checks it for workspaces trusted by path (a
`run --worktree` worktree is checked against its repository): a mismatch makes the workspace untrusted
(fail closed) with a warning listing changed/added/removed files and pointing to `oxgraft trust`, the new
subcommand that re-records the fingerprint for a workspace listed in `trusted_workspaces` (it does not edit
the user's config). A missing or unreadable store also fails closed. Migration: a trusted path with no
fingerprint (newly added, or trusted before this change) is accepted once and its fingerprint recorded.
Adds the `sha2` crate (MIT/Apache-2.0) to `oxgraft-cli`.

Not covered: custom commands and skills (prompts, never gated by trust), and code run indirectly by
`verify_command = "auto"` (build scripts, package.json scripts).

## Evaluation

Unit tests (oxgraft-cli `unchanged_workspace_stays_trusted_and_a_new_hook_untrusts_it`,
`symlinks_out_of_the_workspace_and_special_files_are_markers`) and CLI e2e
`trusted_workspace_fingerprint_must_match` (unchanged → trusted; new hook + script → untrusted with the
file list; `oxgraft trust` → trusted). A comparative evaluation is not applicable (safety behaviour).

## Decision

Pending maintainer review.

## Review fixes (2026-12-08, iteration 212)

An independent review found three gaps, now fixed: a profile the workspace config names by path
(`profile = "conf/x.toml"`) is in the manifest and is loaded from the workspace, not the process
cwd; `oxgraft trust` refuses to overwrite a trust store it can't parse (it used to replace it with
only the current entry), and writes go through a lock file, a re-read just before writing and an
atomic temp-file rename; a `run --worktree` worktree is trusted through its repository only when
the files it loads itself equal the repository's fingerprinted ones. Tests:
`a_profile_named_by_path_is_fingerprinted`, `record_fails_closed_on_a_corrupt_store_and_keeps_other_entries`,
`a_worktree_must_load_the_config_its_repository_was_trusted_with`.

## Review fixes (2026-12-08, iteration 236)

Two processes that both found a `trust.json.lock` older than 30 s could both
remove it, the second removing the fresh lock the first had just taken. The
store lock is now the session lock from `oxgraft_core::lock` (GRAFT-0126): it
names its owner, a dead owner's lock is reclaimed at once by one process at a
time under the takeover marker, and a live owner's lock is never taken over.
Test: `the_store_lock_is_taken_over_only_from_a_dead_owner`.

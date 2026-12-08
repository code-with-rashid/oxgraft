---
id: GRAFT-0127
title: Path rules and protected paths ignore case on macOS and Windows
kind: adopt
status: trial
seam: approval
donor: kilocode
donor_version: "v7.8.44"
license: MIT
origin: clean-room
strategy: "ordered_rules"
opened: 2026-12-08
decided: ""
---

## Observation

Kilo Code (v7.8.44) matches permission patterns for paths case-insensitively on case-insensitive
platforms ([permission.ts](https://github.com/Kilo-Org/kilocode/blob/v7.8.44/packages/core/src/permission.ts),
commit [078811f](https://github.com/Kilo-Org/kilocode/commit/078811f01bbac98990b2baeb516bb7471465e9fa)).

## Why it matters

macOS (APFS/HFS+) and Windows (NTFS) file systems ignore case by default, so `.ENV` is the same file as
`.env` and `.GIT/config` is `.git/config`. Oxgraft's wildcard matched case-sensitively, so `read .ENV`
slipped past the built-in `*.env` deny, and a write to `.GITHUB/workflows/ci.yml` (a path that does not
exist yet, so it is not canonicalized) was not treated as protected.

## Hypothesis

On macOS and Windows, no path a rule denies (or the protected list covers) can be reached by changing
its case; Linux behaviour is unchanged.

## Implementation

Our own code (no upstream code copied). `Rule::matches` in `crates/oxgraft-strategies/src/approval/mod.rs`
folds case (Unicode lowercase) for resources of every tool except `bash` when
`CASE_INSENSITIVE_PATHS` (`cfg!(any(target_os = "macos", windows))`) holds; shell commands stay
case-sensitive. `Agent::is_protected` in `crates/oxgraft-core/src/agent.rs` delegates to a
`protected_path(root, path, fold)` helper that compares lowercased, `/`-normalised strings on those
platforms. Case-sensitive volumes on macOS are treated as case-insensitive (fails closed: more denies,
never fewer).

## Evaluation

Tests: oxgraft-strategies `case_folding_matcher` and `path_rules_follow_the_platforms_case_sensitivity`
(all platforms), `env_files_are_denied_whatever_their_case` (macOS/Windows only),
`linux_path_rules_stay_case_sensitive` (others); oxgraft-core
`protected_paths_fold_case_when_the_file_system_does`. Safety behaviour: no comparative evaluation.

## Decision

Pending maintainer review.

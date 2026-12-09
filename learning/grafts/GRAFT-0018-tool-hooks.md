---
id: GRAFT-0018
title: pre_tool / post_tool / session_end hooks
kind: adopt
status: trial
seam: extension
donor: claude-code
donor_version: ""
license: proprietary
origin: clean-room
strategy: ""
opened: 2026-11-25
decided: ""
---

## Observation

Claude Code runs user-configured hooks before and after tool calls; exit code 2 blocks a call or feeds stderr back to the model.

## Why it matters

Teams enforce policy (no `rm -rf`, run the formatter after edits) deterministically instead of hoping the model complies.

## Hypothesis

Formatter/linter hooks reduce follow-up fix turns; blocking hooks give zero policy violations.

## Implementation

`oxgraft-core::hooks`: TOML `[[hooks]]` with event, tool filter, command, timeout; env vars carry tool name, input and output; exit 2 = block (pre) or feedback (post).

## Evaluation

Unit and end-to-end tests cover the behaviour (oxgraft-core `matching_and_exit_codes`, `hooks_block_and_give_feedback`). A comparative
evaluation against the `baseline` profile on agentic-arena tasks is pending (ROADMAP M4).

## Decision

Pending maintainer review.

Review fix (iteration 565, review-core2 #4): hook variables were cut at
100,000 characters, so 150 KB of CJK text passed the cut and failed `execve`
with E2BIG; a pre_tool hook then blocked every such write. Values are now cut
by bytes (64 KiB, 16 KiB on Windows) on a char boundary, and a cut value's
whole text is in a temporary file named by `<VAR>_FILE`, so content-checking
hooks can see past the cut (SPEC-0005 AC74). Tests:
`large_multibyte_input_reaches_the_hook`,
`hooks_get_the_full_input_in_a_file_when_the_variable_is_cut`.

## Review fix (iteration 580): user hooks start outside an untrusted workspace

Same cause as the MCP finding of the planted-workspace audit (confirmed with
a `python3 -m` hook that imported a planted module): in an untrusted
workspace a user-config hook now starts in the home directory (else an
empty data-dir directory), with relative and in-workspace `PATH` entries
removed, and every hook gets `OXGRAFT_WORKSPACE`. Trusted workspaces are
unchanged. `verify_command` is left in the workspace on purpose (it exists to
run the project's checks). SPEC-0005 AC75; test
`user_hook_never_imports_code_from_an_untrusted_repo`.

Review fix (iterations 607, 609): review-regress 1+2: user-config hooks in
an untrusted workspace no longer start in `$HOME` (where `cargo fmt` or
`ruff check .` acted on the wrong tree, silently) but in a private, empty
`0700` per-run directory, removed afterwards, named in one notice; running
from `$HOME` (or `/`) no longer fails the session (hooks are skipped with a
warning when no private directory fits outside the workspace). `cwd =
"workspace"` on a hook in the user config restores the workspace start for
it. SPEC-0005 AC76, AC78; tests `user_hook_never_imports_code_from_an_untrusted_repo`,
`session_starts_in_the_home_directory_with_user_hooks`,
`hooks_are_skipped_when_no_private_directory_fits`.

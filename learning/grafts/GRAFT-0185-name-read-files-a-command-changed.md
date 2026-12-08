---
id: GRAFT-0185
title: Name the read files a command or hook changed on disk
kind: avoid
status: trial
seam: tools
donor: vtcode
donor_version: "0.189.0"
license: Apache-2.0
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

vtcode 0.189.0 adopts files rewritten by the agent's own mutating command (a
formatter, codegen, `sed -i`) as agent writes, from a metadata baseline taken
before the command, so the next edit no longer reports a self-inflicted
"changed on disk" conflict; only files that were fresh before the command are
adopted
([736eed9](https://github.com/vinhnx/vtcode/commit/736eed9d35b346d55400fc5fb1b0d5e01a0f22f8);
reviewed in `learning/harnesses/vtcode.md`, "Limitations to avoid"). The
model's view of the file is still the pre-command content, so an exact-match
edit can then fail, or succeed on stale assumptions. Behaviour only; no code
was copied.

Oxgraft (verified by reading `agent.rs` `guard_call`) keeps the stale-file
guard (GRAFT-0028): an `edit`/`write` to a file whose mtime differs from the
one the model read is refused with "changed on disk since you last read it".
That costs a turn after every formatter run, and the model only learns of the
change when an edit fails, after it may already have planned around the old
content.

## Why it matters

Commands that rewrite files the model just read are common (formatters,
`cargo fix`, codegen, `git checkout`, `sed -i`), and so are `post_tool`
formatter hooks. Telling the model at once which files changed keeps its
picture of the workspace right without silently trusting a view it never saw.

## Hypothesis

With `report_changed_files = true`, fewer `stale_file` edit failures per
session on tasks that run formatters or codegen (the model re-reads first),
at a cost of one short line in the affected tool results only. Measured with
the stale-file error count in the event stream on such tasks.

## Implementation

Opt-in, off by default: `report_changed_files = true` in `config.toml`
(`AgentConfig::report_changed_files`), shown by `oxgraft config`. AGENTS.md:
defaults change only with evidence, and this adds text to tool results, so it
starts as a trial.

`oxgraft-core/src/changed_reads.rs`: just before a call runs that executes a
shell command (`bash`, or a custom tool whose action is a bash command) or
that a `post_tool` hook matches, `fresh` records which tracked files (the
read-before-edit map, path → mtime the model saw) are still unchanged on
disk. After the tool and its hooks, `note` lists those whose mtime now
differs (deleted counts), plus the call's own file when a hook rewrote it
after the tool wrote it (a formatter after `edit`/`write`), relative to the
workspace, sorted, at most 10 names then "and N more", and appends
`[Files you read that were changed by this command: a.rs (read it again
before editing).]` (or "by a post_tool hook", "by this command or a
post_tool hook") to the tool result before secrets are masked. Files already
stale before the command are not named, so each change is reported once. The
stale-file guard is unchanged: the file stays stale until read again. We do
not adopt vtcode's silent adoption.

Not covered: background commands that change files after the call returns,
MCP tools (their effects are unknown), and a same-mtime rewrite (the same
limit as the stale-file guard).

Tests: `changed_reads::tests::*` (fresh-before only, deleted files, own file
after a hook, the cap), `files_changed_by_a_command_or_hook_are_named` in
`oxgraft-core/tests/agent_loop.rs` (bash change named once, edit still
refused as stale, hook rewrite named, nothing when off), and
`report_changed_files_config_names_changed_reads` in the CLI e2e tests.
SPEC-0003 AC97, AC98.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| default (off) | | | | | |
| `report_changed_files = true` | | | | | |

Pending: needs tasks that run a formatter or codegen, comparing `stale_file`
errors and turns.

## Decision

Pending.

## Review fix (iteration 347)

Changes were detected by mtime alone, so on a coarse-timestamp filesystem a
command that rewrote a read file within the same tick went unreported, and
the stale-file guard let an edit through on the old content. Both now compare
a stamp of mtime, size and, on Unix, device and inode (an atomic
write-and-rename gives a new inode), SPEC-0003 AC100. Tests:
changed_reads `a_rewrite_keeping_the_mtime_still_counts`, agent_loop
`a_rewrite_that_keeps_the_mtime_is_still_a_change`.

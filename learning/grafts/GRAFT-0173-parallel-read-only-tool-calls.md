---
id: GRAFT-0173
title: Run consecutive read-only tool calls of one reply concurrently
kind: adopt
status: trial
seam: session
donor: claude-code
donor_version: "docs read 2026-12-08 (unversioned)"
license: proprietary
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

Claude Code's Agent SDK docs, under "Parallel tool execution", say: "When
Claude requests multiple tool calls in a single turn, both SDKs can run them
concurrently or sequentially depending on the tool. Read-only tools (like
Read, Glob, Grep, and MCP tools marked as read-only) can run concurrently.
Tools that modify state (like Edit, Write, and Bash) run sequentially to
avoid conflicts."
([agent-loop](https://code.claude.com/docs/en/agent-sdk/agent-loop#parallel-tool-execution)).
Claude Code is closed source (policy `reference`), so this graft comes from
the docs alone. Qwen Code runs PreToolUse hooks concurrently for parallel
calls (see `learning/harnesses/qwen-code.md`), and pi keeps a per-file
mutation queue for them. Oxgraft runs every call of a reply one after
another, so a reply that reads five files waits for five reads in a row.
This was in ROADMAP's backlog ("parallel read-only tool calls within a
turn").

## Why it matters

Models often open a task with several reads, greps and globs in one reply.
These are independent, and slow ones (a large `grep` or `map`, a big file
on a network drive) add up. Running them together cuts that wall time.
Nothing about safety may change: a hook, deny rule, loop guard or approval
prompt must behave exactly as before.

## Hypothesis

With `parallel_reads = true`, wall time per turn drops on turns with two or
more reads, and results and protocol events stay identical to a sequential
run. Pass rate and tokens should not change. Measure wall time per task with
`node scripts/eval.mjs` and a real model, with and without the key.

## Implementation

Not a strategy: this is how the loop runs tool calls, so it is a core config
key (`AgentConfig::parallel_reads`, CLI key `parallel_reads`, default false,
shown in `oxgraft config`, in `docs/usage.md`).

- `execute_call` is split into `prepare_call` (special tools, loop guard,
  `pre_tool` hooks, read-before-edit guards, approval decision with any
  prompt), `run_tool` (the tool itself, panics caught) and `complete_call`
  (`post_tool` hooks, read tracking, nested instructions, undo snapshots).
  The sequential path runs the three phases in a row, the same as before.
- A batch is a run of two or more consecutive calls to `read`, `ls`, `glob`,
  `grep` or `map` (`PARALLEL_TOOLS`) whose approval decision needs no prompt.
  `task`, `web_fetch`, `bash_output`, `todo`, `skill`, `recall`, `remember`,
  MCP and custom tools are left out because they have side effects, state or
  prompts. A call that would prompt ends the batch. Replies cut off at
  `max_tokens` never batch.
- For a batch, `prepare_call` runs for each call on the loop's thread, in
  call order. Then the prepared tools run on scoped std threads, at most 8
  at once (`MAX_PARALLEL`), with the loop's thread as one of the workers. A
  worker checks the interrupt flag before it starts each call. Finally
  `complete_call` runs for each call in call order. Events from each call are
  buffered and emitted after the batch, in the order a sequential run would
  emit them: `tool_call`, `approval_resolved`, any warnings, then
  `tool_result`. No protocol change. The only visible difference is that a
  batch's events arrive together once the batch has finished.
- Known difference: two oversized results saved in the same clock tick on a
  coarse-clock system could collide on the `.oxgraft/outputs/` file name.
  The second then falls back to a plain truncated result, the same as when
  saving fails.

SPEC-0003 AC28-AC31. Tests in `crates/oxgraft-core/tests/agent_loop.rs`
(module `parallel_reads`): `parallel_reads_overlap_and_keep_call_order`,
`writes_and_prompts_stay_sequential`, `parallel_reads_are_off_by_default`,
`a_panicking_parallel_read_fails_alone`,
`an_interrupt_stops_batch_calls_not_yet_started`,
`hooks_still_guard_each_parallel_read`. In `crates/oxgraft-cli/tests/e2e.rs`:
`parallel_reads_config_runs_reads_in_call_order`.

## Evaluation

Planned: run `node scripts/eval.mjs` with a real model, profile `default`,
with and without `parallel_reads = true`, and compare wall time, pass rate
and tokens per task. Not run yet because it needs an API key. The mock smoke
run (`node scripts/eval.mjs --smoke`) passes.

## Decision

Pending.

## Review fix (iteration 272)

The mtime recorded for a `read` was taken when the call completed, which in a
batch is after every tool of the batch and the earlier `post_tool` hooks. A
file rewritten in that window (a background generator, say) counted as read,
so an edit based on the old content passed the stale-file guard. `run_tool`
now takes the modification time itself (before reading for `read`, after the
write for `edit`/`write`) and completion records that. SPEC-0003 AC50; test
`batch_reads_record_the_file_as_it_was_read` (a fake `read` that rewrites the
file after reading it, in a batch).

## Review fix (iteration 279)

Calls of a batch that were checked but never started because the user
interrupted had already pushed their loop-guard keys, unlike an interrupted
sequential call. The batch now notes each call's push number and takes back the
keys of the calls that never ran (keys already evicted from the window are left
alone). SPEC-0003 AC51; test `forgets_the_keys_of_calls_that_never_ran`.

## Review fix (iteration 591): a batch after the checklist withdraws the answer

Only the sequential path withdrew the answer the pre-finish checklist
(GRAFT-0179) was sent after when the model then made a call (SPEC-0003
AC99), so two or more reads run as a parallel batch left it standing and a
run stopped by the turn limit ended done with it. The answer is now
withdrawn once per turn with calls, before either path runs (SPEC-0006
AC304; test `parallel_reads_after_the_checklist_withdraw_the_earlier_answer`).

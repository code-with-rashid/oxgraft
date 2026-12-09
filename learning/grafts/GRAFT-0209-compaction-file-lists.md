---
id: GRAFT-0209
title: Carry cumulative read and modified file lists across compactions
kind: adopt
status: proposed
seam: context
donor: pi
donor_version: "v1.8.0"
license: MIT
origin: adapted
strategy: ""
opened: 2026-12-09
decided: ""
---

## Observation

Pi's default compaction pulls file operations from the tool calls it
summarises. It merges them with the lists stored in the previous compaction's
`details`. Read-only files and modified (edited or written) files are kept
apart and sorted. The lists are appended to the summary as `<read-files>`
and `<modified-files>` blocks, and stored again for the next compaction. So
the lists build up across any number of compactions, and the model does not
have to remember them.

- Docs: "Default compaction and branch summarization track files
  cumulatively … Compaction also carries file lists from the previous
  Pi-generated compaction"
  ([compaction.md L200-L204, L266-L271](https://github.com/earendil-works/pi/blob/v1.8.0/packages/coding-agent/docs/compaction.md#L200-L204)).
- Code: `computeFileLists`, `formatFileOperations`
  ([utils.ts L68-L88](https://github.com/earendil-works/pi/blob/v1.8.0/packages/coding-agent/src/core/compaction/utils.ts#L68-L88)).
  Carry-over from the previous compaction:
  ([compaction.ts L58-L87](https://github.com/earendil-works/pi/blob/v1.8.0/packages/coding-agent/src/core/compaction/compaction.ts#L58-L87)).

Our pi profile lists this as a strength not yet taken.

Oxgraft at this commit (verified by reading `compact` in
`crates/oxgraft-core/src/agent.rs`):

- The model summary is asked to include "files changed and why". Whether it
  does depends on the model, and the list is lost or shortened by the next
  summary.
- The model-free trace (GRAFT-0159, opt-in profiles) lists the last
  read/update per file, for the traced part only.
- With opt-in `recall` (GRAFT-0169), `archive::anchors` lists files touched
  in that compaction only, mixed read and modified, as archive indexes.
- The default path has no list the program builds itself, and nothing
  carries over to the next compaction.

## Why it matters

After a compaction the model has to know two things. Which files has it
already changed, for verification, the final answer and not undoing its own
work? Which files has it read, and so knows the layout of, without re-reading
them? Summaries drop file names, most of all on the second and third
compaction of a long task. The model then spends turns on `glob`, `grep` and
`read` to find its own changes again, or finishes without checking a file it
edited early on. A list the program builds itself costs a few hundred tokens
and is exact.

## Hypothesis

On long tasks forced to compact two or more times (`long-context-owners`
and `rename-across-files` with a small `context_window`, mock and real
model):

- at least 30% fewer `ls`/`glob`/`grep`/`read` calls in the 3 turns after
  each compaction;
- the final answer names every modified file more often (checked against
  the run's checkpoint diff);
- each compaction adds no more than 1.5k tokens (lists capped).

Reject if pass rate drops, or if the lists name a path that was never read
or changed.

## Implementation

Not started. Seam: none changed (core compaction plus a `Session` field with
`serde(default)`). An opt-in config `compaction_file_lists` first, as a trial.

- In `compact`, before the history is replaced, collect paths from
  `ToolUse` blocks in the replaced messages. `read` (and `grep` given a single
  file) counts as read. `write` and `edit` (any edit format, batched `edits`
  included) count as modified. Only results without `is_error` count.
- Unlike pi, add paths changed by shell commands. Take them from the
  checkpoint diff between the run's first checkpoint and now
  (`Checkpoints::changed_files`) when checkpoints are on.
- Merge with `session.compaction_files {read, modified}` from earlier
  compactions. A modified path leaves the read list. Store the result back.
- Append the lists to the new first message after the summary/trace, as
  `[Files you modified so far: …]` and `[Files you read (not modified): …]`,
  workspace-relative, sorted. Cap at about 100 paths per list, with "+N more"
  (the recall anchors already show the format).
- Subagents (depth > 0) compact too: their lists stay in their own session.
- Interaction with read-before-edit (GRAFT-0028): the "read" list is advice
  only and does not count as reading the file.
- Tests: lists build up over two compactions. Failed calls are left out.
  Bash-made changes appear when checkpoints are on. The cap is applied.
  Fork/resume keep the field.

Attribution to pi (MIT) in `NOTICE` if any code shape is carried over.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

## Decision

Pending maintainer review.

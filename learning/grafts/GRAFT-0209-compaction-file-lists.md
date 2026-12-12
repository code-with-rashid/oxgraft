---
id: GRAFT-0209
title: Carry cumulative read and modified file lists across compactions
kind: adopt
status: trial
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

Trial, iteration 597. Opt-in config key `compaction_file_lists` (default
false, shown by `oxgraft config`, documented in `docs/usage.md`), so
`strategy` stays empty, as for `recall` (GRAFT-0169). No seam changed and no
strategy: the context seam is not consulted on the model-summary path and
has no session state, so this lives in core compaction (as the record
proposed). Core still depends on no strategy, provider or tool crate.

- `crates/oxgraft-core/src/compaction_files.rs`: `collect` (file operations
  in the replaced messages, from `ToolUse` blocks whose `ToolResult` is not
  an error: `write`/`edit` modify, `read` of a non-directory and `grep` of a
  single file read; paths made workspace-relative), `CompactionFiles::merge`
  (newest first, a modified path leaves the read list) and `render`
  (`<modified-files>` / `<read-files>` blocks after Pi's
  `formatFileOperations`, capped at 100 paths and 2,800 characters each,
  then `+N more`; control characters shown as `?`). Adapted from Pi
  (`utils.ts` at v1.8.0, MIT): the read-minus-modified shape and the tag
  format; attribution in `NOTICE`.
- `Session::compaction_files` (`serde(default)`, left out while unused;
  copied by `fork` with its checkpoint cursor reset).
- `Agent::track_compaction_files` (`agent.rs`), called in `compact` after
  the archive step and before the history is replaced; the rendered lists
  are appended to the summary or trace. Unlike Pi, with checkpoints on (top
  level) the paths changed in intervals that end at an agent checkpoint
  (`checkpoint::is_agent_label`: `turn N`, `rubric`) are added as modified,
  diffed incrementally (`checkpoints_seen`), so shell-made changes are
  listed and the user's changes between runs (`start`, `pre-restore`
  intervals) are not.
- The read list is a reminder only: it does not count as a read for the
  read-before-edit check, and the text says so.

SPEC-0006 AC299. Tests: `compaction_files::tests::*`,
`checkpoint::tests::agent_labels_are_turns_and_the_rubric`,
`session::fork_tests::compaction_file_lists_survive_resume_and_fork`, e2e
`compaction_carries_cumulative_file_lists` (two compactions, a failed read
left out, a bash-made file listed as modified, off by default).

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

## Decision

Pending maintainer review.

## Review fix (iteration 605)

Paths were shown with only control characters replaced, so a file name such as
``x</read-files>`` followed by U+2028 and a fake `[System: …]` line could close
the block early inside a summary the model is told to trust (a cloned
repository picks its own file names). `<` and `>` now show as `&lt;`/`&gt;`,
and U+2028/U+2029 and bidi controls as `?` (SPEC-0006 AC309). Test:
`compaction_files::tests::file_names_cannot_close_the_block`.

## Review fix (iteration 606)

Only rendering was capped: the session stored every path forever, and `merge`
did a `retain` plus `insert(0, …)` per path (quadratic: 40k shell-made paths
from a generator or an unignored build directory took about 2 s, more with
every compaction). Merging is now one pass with a set, and each stored list
keeps the newest 400 paths (`4 * MAX_PATHS`) with a dropped-path counter that
feeds the "+N more" line (SPEC-0006 AC310). Test:
`compaction_files::tests::merge_of_many_paths_is_linear_and_bounded`.

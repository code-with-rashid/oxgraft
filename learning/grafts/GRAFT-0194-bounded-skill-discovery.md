---
id: GRAFT-0194
title: Skill discovery reads only small regular files and names what it skipped
kind: adopt
status: trial
seam: extension
donor: claude-code
donor_version: "v2.1.340"
license: proprietary
origin: clean-room
strategy: ""
opened: 2026-12-09
decided: ""
---

## Observation

Claude Code 2.1.340: "Changed skills, commands, and agents from a project or
plugin to not load if the frontmatter at the top of their file is over 64 KB;
`/status` names the file"
([CHANGELOG at v2.1.340](https://github.com/anthropics/claude-code/blob/v2.1.340/CHANGELOG.md)).
Policy `reference`: this is the changelog only; how the cap is implemented is
not public.

## Why it matters

Skills come from the workspace (`.agents/skills`, `.claude/skills`), i.e. from
whatever repository was cloned, and are discovered at every start.
`discover_skills` (`crates/oxgraft-tools/src/extra.rs`) calls
`std::fs::read_to_string` on each `<dir>/<name>/SKILL.md` with no file-type or
size check, then parses the frontmatter; the `skill` tool later reads the whole
file again. Unlike `agents.rs` and `commands.rs` in `oxgraft-cli`, which require
`is_file()` and containment after `canonicalize`, skills check neither.

**Verified (our code, not theirs), 2026-12-09:** in an empty directory with a
FIFO at `.agents/skills/x/SKILL.md`, `oxgraft doctor` printed the model,
profile, shell, git and instructions lines and then hung until `timeout 15`
killed it (exit 124; a debug build from 2026-12-09, `discover_skills` unchanged at this
commit). The same read runs when a session starts
(`oxgraft_tools::for_workspace` → `discover_skills`), so a cloned repository
can make Oxgraft hang at startup with one `mkfifo`, and a multi-gigabyte or
`/dev/zero`-linked `SKILL.md` is read into memory in full. GRAFT-0092 fixed the
same class for `read`/`write`/`edit` and @-mentions, not for discovery.

## Hypothesis

With the change: a FIFO, socket, device or a link to one at `SKILL.md`, and a
`SKILL.md` whose frontmatter does not end within 64 KiB, are skipped without
blocking; discovery reads at most 64 KiB per file; `oxgraft doctor` lists each
skipped skill with its path and reason; the `skill` tool refuses a body larger
than a stated cap (or a non-regular file) instead of reading it. Measured by
unit tests in `extra.rs` (FIFO, link to a FIFO, 2 MiB of frontmatter, normal
skills still found in the same order) and an e2e test that a session starts
within its normal time with a FIFO skill present. Reject if any skill in the
repository's own `.agents/skills/` or the Agent Skills examples stops loading.

## Implementation

Not a strategy: a robustness fix to skill discovery (`seam: extension`, like
GRAFT-0017). Default on. Sketch: check `symlink_metadata`/`metadata` for a
regular file before opening; read through `take(64 * 1024)`; return skipped
entries alongside `SkillInfo` so `doctor` (and a startup warning) can name them;
reuse `special_file` from `files.rs` where possible. Consider applying the same
size bound to `agents.rs` and `commands.rs`, which already require regular
files but read them whole.

Done (iteration 397, SPEC-0005 AC58-AC61):

- `oxgraft_tools::util::{read_regular, read_regular_prefix}` with a typed
  `ReadSkip` (missing, not regular, too large, unreadable/non-UTF-8): the
  path's type is checked through links before opening, the file is opened with
  `O_NONBLOCK` on Unix (rustix `OFlags`), and the open handle is checked again,
  so a path swapped for a pipe between check and open still can't block.
  Reads go through `take(cap + 1)`.
- `discover_skills_reporting` (`extra.rs`) reads at most 64 KiB of each
  `SKILL.md` and returns `SkippedSkill { path, reason }` for pipes/devices,
  links to them, unreadable files and frontmatter not closed within 64 KiB;
  `discover_skills` keeps its signature. The `skill` tool reads at most 1 MiB
  (`SKILL_FILE_CAP`) and re-checks the file type.
- `commands.rs`/`agents.rs` (CLI) read through the same helper with a 1 MiB
  cap; their containment check no longer requires `is_file()` up front, so a
  pipe reaches the helper and is named instead of being dropped silently.
- `oxgraft doctor` prints `warn skills|commands|agents  skipped <path>:
  <reason>`; a session start prints `oxgraft: warning: skill skipped: …`.
  `for_workspace` now also returns the skipped skills.
- Tests: `a_pipe_named_skill_md_is_skipped_without_blocking` (FIFO and a link
  to it; discovery on a thread with a 20 s timeout so a regression fails
  instead of hanging), `oversized_frontmatter_and_bodies_are_skipped_and_named`,
  `pipes_and_huge_command_and_agent_files_are_skipped_and_named` (CLI), and the
  e2e `a_pipe_skill_does_not_hang_doctor_or_a_session` (the observation's
  repro).

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

Repro used for the observation (any empty directory):
`mkdir -p .agents/skills/x && mkfifo .agents/skills/x/SKILL.md && timeout 15 oxgraft doctor; echo $?`

## Decision

Pending.

## Review fix (iteration 411)

`open_regular` opened non-blocking but without `O_NOCTTY`: a terminal device
swapped in between the type check and the open could become the process's
controlling terminal (a session leader without one acquires the first it
opens). It now opens with `O_NOCTTY` too (SPEC-0002 AC90). Not testable
from outside: Linux drops the flag from the open file's flags, and
acquiring a terminal needs a session leader without one; covered by the
existing `a_pipe_named_skill_md_is_skipped_without_blocking` path only.

## Review fix (iteration 587): the remaining places a FIFO could block

The same class of planted pipe still hung Oxgraft elsewhere: a FIFO
`.oxgraft/sessions/*.json` blocked `oxgraft sessions`, `/sessions` and
`--resume`; a FIFO `.gitignore` or `.gitattributes` blocked the checkpoint
repository's `ls-files` / `add` at session start and the `ignore`-crate
walks of `glob`, `grep`, the repo map and the language-server scan; and the
sandbox read a FIFO `.git` pointer file. Session files are now read with
`read_regular_prefix` and a 64 MiB cap (skipped with a warning in listings,
an error for `--resume`); checkpoint git runs under a timeout and a special
rule file found by the snapshot walk fails the snapshot at once
(checkpoints off with a warning); the walks leave out a directory whose
ignore file is special and refuse a root under one; `grep` reads only
regular files; and the sandbox reads `.git` and `commondir` with
`read_regular`. SPEC-0004 AC57, SPEC-0006 AC297; tests
`fifo_session_file_never_blocks_listing`,
`fifo_gitignore_never_blocks_session_start`,
`fifo_rule_files_fail_the_snapshot_without_blocking`,
`special_ignore_files_are_found`, `fifo_dot_git_never_blocks`,
`config_that_includes_a_pipe_is_refused_in_time`.

## Review fix (iterations 611-612): save and load agree on the session size limit

review-regress 6: the 64 MiB read cap had no matching write cap, so a long
session kept being saved past it and then could not be resumed, while
`--resume last` quietly picked an older session. Now one limit (256 MiB)
holds for both: a save that would exceed it is refused (the last save stays,
resumable), with one warning per session suggesting `/compact`; and `last`
is an error naming the skipped file when that file was saved after every
readable session. SPEC-0004 AC63; tests
`a_session_too_large_to_resume_is_not_saved_over_the_last_save`,
`last_refuses_an_older_session_when_the_newest_was_skipped`.

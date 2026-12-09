---
id: GRAFT-0194
title: Skill discovery reads only small regular files and names what it skipped
kind: adopt
status: proposed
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

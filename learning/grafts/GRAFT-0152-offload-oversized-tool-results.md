---
id: GRAFT-0152
title: Offload any oversized tool result to a file
kind: adopt
status: trial
seam: tools
donor: deepagents
donor_version: "deepagents-code==0.2.18"
license: MIT
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

Deep Agents evicts any tool result above a size threshold to its virtual
filesystem and replaces it in the conversation with a short head/tail preview
(long lines clipped) and the path to read it back with paging, except for
tools that already page their own output
([_message_eviction.py](https://github.com/langchain-ai/deepagents/blob/deepagents-code%3D%3D0.2.18/libs/deepagents/deepagents/middleware/_message_eviction.py),
[filesystem.py](https://github.com/langchain-ai/deepagents/blob/deepagents-code%3D%3D0.2.18/libs/deepagents/deepagents/middleware/filesystem.py);
behaviour only). Oxgraft did this for `bash` alone (GRAFT-0060); `grep`,
`glob`, `web_fetch`, `bash_output` and MCP results were cut to
`max_output_chars`, losing the middle.

## Why it matters

The part of a long search result, fetched page or MCP response the model needs
is often in the middle. Truncation forces a narrower re-run (if the model
notices at all); a saved copy can be paged or grepped at no extra network or
tool cost.

## Hypothesis

Fewer repeated `grep`/`web_fetch`/MCP calls with narrowed arguments after a
truncated result, and no loss of pass rate, at equal context size (the preview
is no longer than today's truncation).

## Implementation

ADR 0011: `ToolContext::save_outputs` (false for `--ephemeral`, set by core
from the session, so subagents inherit it). `oxgraft-tools::util::spill` /
`cap_output` save the full text to `.oxgraft/outputs/<stamp>-<tool>.txt`
through the same guarded file creation as `bash` (no planted symlink followed,
workspace-confined, 20 newest kept) and return a head-and-tail preview with
lines over 1000 characters clipped plus "full output saved to …; read it with
`read` (offset/limit) or search it with `grep`". Used by `grep`, `glob`,
`web_fetch`, `bash_output` and MCP tools (the note stays outside the
`untrusted` fence). `read` and `use_skill` are left alone (their source is a
file already); `bash` is unchanged. The cap stays per tool, so core still
does not depend on tools. SPEC-0002 AC26. Tests:
`oversized_grep_results_are_saved_and_previewed`,
`oversized_results_keep_a_clipped_preview_and_a_full_copy`,
`ephemeral_runs_write_nothing`, `planted_output_symlinks_are_not_followed`
(oxgraft-tools) and `oversized_tool_results_are_saved_unless_ephemeral` (e2e,
main session and subagent).

Review fix (iteration 230, review C4): saved outputs of every kind
(`<stamp>-<tool>.txt` and `bash-*.log`) now share one 512 MiB total cap. Above
it the oldest files are deleted, but never a file that is still open for
writing (in this process or another one). The limit of 20 per kind is
unchanged. `bash` also honours `save_outputs`, so `--ephemeral` runs write no
files at all. See GRAFT-0129 and SPEC-0002 AC50.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

Not yet run: needs the M4 evaluation runner and a real model.

## Decision

Pending maintainer review.

## Review fixes (2026-12-08, iteration 238)

Only the preview of an oversized `web_fetch` or MCP result was fenced as
untrusted; the full file, read back with `read`, came back as ordinary file
content. The saved file now holds the same `<untrusted>` fence (forged closing
tags defused, injection warning included), and the note says the file is
untrusted content to treat as data. Test:
`saved_untrusted_output_stays_fenced_in_the_file`.

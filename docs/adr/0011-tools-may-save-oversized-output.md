---
status: accepted
date: 2026-12-08
---

# ADR 0011: `ToolContext` says whether tools may save oversized output

## Context

Only `bash` kept over-long output in full under `.oxgraft/outputs/`
(GRAFT-0060). Every other tool (`grep`, `glob`, `web_fetch`, `bash_output`,
MCP tools) cut its result to `ToolContext::max_output_chars` with a head and
tail, so the middle was lost and the model had to re-run the call with a
narrower query (GRAFT-0152, after deepagents' large-result eviction).

There is no single place where the cap is applied: each tool truncates its own
output, because some wrap the result afterwards (`untrusted` fencing for web
and MCP content) and the note naming the saved file must stay outside that
wrapper. Moving the cap into core would mean either core writing files with
its own copy of the safe-write code, or tools returning untruncated text that
core then has to understand. Both are larger than the problem.

What tools could not know is whether they may write at all: `run --ephemeral`
(GRAFT-0108) promises to leave nothing behind, and the flag lives on the
session, which tools never see.

## Decision

- `ToolContext` gains `save_outputs: bool`. Core sets it to
  `!session.ephemeral` for every call, including calls made inside subagents
  (whose sessions inherit `ephemeral`).
- `oxgraft-tools` gains `util::spill` / `util::cap_output`: when a result is
  longer than `max_output_chars` and `save_outputs` is true, the full text goes
  to `.oxgraft/outputs/<stamp>-<tool>.txt` through the same guarded file
  creation `bash` uses (no planted `.oxgraft`/`outputs` symlink is followed,
  the directory must resolve inside the workspace, the 20 newest files of the
  kind are kept), and the model gets a head-and-tail preview with lines over
  1000 characters clipped plus a note naming the file. Otherwise the result is
  truncated exactly as before.
- Core keeps no output cap of its own and still does not depend on
  `oxgraft-tools`.

## Consequences

- Every literal `ToolContext { .. }` must name the field; there are two, both
  in this repository.
- `read` and `use_skill` are not routed through `spill`: their source is
  already a file the model can page with `read` offset/limit. Subagent reports
  are not capped today, so nothing is lost there.
- `bash` keeps its own spill (GRAFT-0060, GRAFT-0129) unchanged, including
  writing in `--ephemeral` runs; making it honour `save_outputs` is a separate
  change because its streaming capture writes while the command runs.
  (Done later, as the fix for review C4: `bash` now honours `save_outputs` and
  writes nothing in `--ephemeral` runs. Saved outputs are also capped at 512 MiB
  in total, and files still being written are never pruned. See SPEC-0002 AC50.)
- Saved files hold the raw output. Known secret values are masked by core in
  what the model sees (GRAFT-0145), and again when a saved file is read back,
  but not on disk — the same as `bash` logs today.

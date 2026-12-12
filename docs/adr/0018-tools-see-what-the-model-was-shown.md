---
status: proposed
date: 2026-12-09
---

# ADR 0018: Tools can ask which lines the model was already shown

## Context

GRAFT-0189 (after jcode's `agentgrep`, MIT, clean-room) has two parts. The
first, naming the definition that encloses each `grep` hit, is tool-local and
shipped as the opt-in `grep_symbols` (iteration 380). The second folds a hit
the model already has in view: a hit inside a line range that `read` showed in
full since the last compaction, from a file unchanged since that read, prints
as one line (`path:N: (already shown by read at turn T)`) instead of its text
and context. jcode does this by writing a context file of seen regions for its
search engine, scoring each for "body seen", "still the current version" (mtime
against the time of the read) and how long ago (a read from before the last
compaction counts less, since its text left the context).

A tool can't do this today. `ToolContext` (in `oxgraft-seams`) carries the
workspace, edit format, sandbox, snapshots, output limits and a cancel flag,
but nothing about the conversation. What the model has seen is known only to
core: the agent loop already keeps, per file, the stamp the model saw
(`changed_reads::Stamp`, GRAFT-0185) for the stale-file guard and
`report_changed_files`, and it knows when compaction or context pruning
removed earlier results. The hashline edit format (GRAFT-0172) needed a
similar "lines shown" set and keeps a private one inside its tool wrappers in
`oxgraft-strategies`, because the seam carried nothing; that copy does not
know about compaction or pruning, so it can't serve folding, which must never
fold a line whose text left the context.

`oxgraft-seams` changes only with an ADR.

## Options

1. **Core rewrites `grep` results after the tool returns.** No seam change, but
   core would parse a tool's text output and special-case one tool by name,
   against "a new idea is a new strategy, not an edit to core", and it breaks
   as soon as `grep` output changes or an MCP search tool wants the same.
2. **A read-only ledger in `ToolContext`** that core maintains and tools
   query. Additive, tool-agnostic, and the policy (what counts as still in
   view) stays in core, next to compaction and pruning, which are the only
   places that know when a result left the request.
3. **Tools keep their own ledger** (the hashline approach). Rejected: a tool
   never learns about compaction, pruning or `/undo`, so it would fold lines
   the model no longer has, the one failure the graft's rejection criteria
   name.

## Decision (proposed)

Option 2.

- `oxgraft-seams` gains a trait, no new dependency:

  ```rust
  /// Lines of a file the model has in view right now (ADR 0018).
  pub trait SeenLines: Send + Sync {
      /// For `path` (canonical, inside the workspace): the 1-based inclusive
      /// line ranges whose full text is still in the request, and the turn
      /// that showed them, or `None` when nothing is in view or the file
      /// changed on disk since (stamp mismatch).
      fn in_view(&self, path: &Path) -> Option<SeenFile>;
  }
  pub struct SeenFile { pub ranges: Vec<(usize, usize, u32 /* turn */)> }
  ```

- `ToolContext` gains `seen: Option<&'a dyn SeenLines>`; `None` everywhere
  unless the opt-in (config `grep_fold_seen`, trial, default false) is on.
  Every existing `ToolContext { .. }` literal (about ten) adds `seen: None`.
- Core owns the ledger: a successful `read` adds the range it returned in full
  (not a truncated or previewed one) with the file's stamp and turn; a later
  stamp mismatch drops the file; compaction clears the ledger; pruning
  (ADR 0008) drops the ranges of the result it elides; `/undo` and a resumed
  session start empty. It answers only when the file's current stamp equals
  the recorded one, so a folded line is always the text the model holds.
- `grep` (with `seen` present) folds a hit inside an in-view range to
  `path:N: (already shown by read at turn T)` and drops its context lines
  that are also in view. Folded lines keep the `path:N:` prefix, so the
  format stays parseable and AC83's `@@` headers still apply.
- Fail safe, not closed: any doubt (no ledger, stamp unknown, range partly
  out of view) prints the line in full. Folding only ever removes text the
  model provably has.
- The event protocol is unchanged: `tool_result` events carry the folded text.

## Consequences

- One more borrowed field in `ToolContext`; tools that don't care ignore it.
  Subagents get their own ledger (or `None`): a parent's reads are not in the
  child's context.
- The hashline wrappers could later read the same ledger instead of their
  own, which would also make their seen-line guard compaction-aware; that is a
  separate change.
- MCP and custom tools receive nothing new; only built-in tools see the
  ledger.
- Evaluation (GRAFT-0189 hypothesis 2): fewer `grep` output tokens per task
  on tasks with three or more searches, rejected if models re-read files more
  often or a task fails because a folded line was out of view.
- Until this ADR is accepted, part 2 of GRAFT-0189 is not implemented.

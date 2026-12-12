---
id: GRAFT-0169
title: Archive compacted history and let the model recall it
kind: adopt
status: trial
seam: context
donor: hermes-agent
donor_version: "v2026.9.24"
license: MIT
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

Hermes Agent's lean compaction keeps pre-compaction turns searchable and
ends the summary with a `session_search` recovery pointer and a mechanically
extracted anchor index (PR numbers, SHAs, paths, error strings by regex,
never paraphrased). On four real 500K-token sessions it measured recall of
40.0% closed-book against 68.3% with one recovery search at the same 49K
retained tokens, and 45.8% for the old compaction at 162K; the anchor index
alone moved one transcript from 23.3% to 60.0% closed-book
([context-compression-and-caching.md](https://github.com/NousResearch/hermes-agent/blob/v2026.9.24/website/docs/developer-guide/context-compression-and-caching.md),
[SCORECARD-2026-08-15](https://github.com/NousResearch/hermes-agent/blob/v2026.9.24/evals/compaction/results/SCORECARD-2026-08-15.md),
[SCORECARD-2026-09-19-jev](https://github.com/NousResearch/hermes-agent/blob/v2026.9.24/evals/compaction/results/SCORECARD-2026-09-19-jev.md)).

Codewhale saves the original messages to a session artifact before compacting
(a failed write aborts the compaction) and gives the model
`context_archive_search` / `context_archive_get`
([CACHE.md](https://github.com/codewhale-hq/Codewhale/blob/v0.10.4/docs/CACHE.md)).
Qwen Code tells the model after a summary where the JSONL transcript is, so it
can grep exact details back
([compaction-transcript-hint.md](https://github.com/QwenLM/qwen-code/blob/v0.29.6/docs/design/compaction-transcript-hint.md)).

Oxgraft's compaction (model summary, or the trace of GRAFT-0159) dropped the
replaced messages for good: only a count (`archived_messages`) was kept. An
exact error, command output or decision the summary left out was lost.

## Why it matters

Summaries are lossy. Long sessions that compact several times lose the exact
strings the model needs later (an error message, a flag, a file's earlier
content), and the model either redoes the work or guesses.

## Hypothesis

With `recall = true`, long sessions that compact answer questions about
earlier work more often (Hermes: +28 points recall with one search) at a
small token cost (one tool schema after the first compaction, plus recall
results when used), without lowering task success. Unproven here: it needs a
long-session evaluation, so it ships off by default.

## Implementation

Core (`crates/oxgraft-core/src/archive.rs`, `agent.rs`), handled like
`tool_search`; no new dependencies. Clean room from the docs above.

- `AgentConfig::recall` / config key `recall` (default false, shown by
  `oxgraft config`, documented in `docs/usage.md`).
- Before compaction replaces the history, the replaced messages are appended
  unchanged to `.oxgraft/sessions/<id>.archive.jsonl` (`{index, message}` per
  line, 0600 on Unix). Fail closed: the archive is checked before the summary
  call and written before the history is replaced; if either fails, a warning
  is emitted and the history is kept. A partial write is cut back.
- `recall` is listed (top level only) once the archive is non-empty: `query`
  ranks archived messages by distinct words matched, then matches, then
  recency, and returns up to 8 numbered excerpts; `from`/`to` reads up to 10
  messages in full (bounded). Cut text that held an `<untrusted>` fence is
  re-fenced with inner tags defused.
- The handover message names the archived range, says `recall` can recover
  what the summary dropped, and carries a mechanical anchor index (user
  messages, files named by tool calls, failed calls, by archive number) in
  place of asking the model to write one (the model can't see the numbers).
- Ephemeral sessions and subagents write nothing; forks copy the source's
  archive; `prune` deletes it with the session.

SPEC-0006 AC40-AC43. Tests: `archive::tests::*`,
`recall_recovers_compacted_history`,
`compaction_fails_closed_when_the_archive_cannot_be_written`,
`ephemeral_and_default_sessions_write_no_archive`,
`prune_keeps_the_newest_sessions`, and e2e
`recall_searches_history_compacted_in_an_earlier_run`.

## Evaluation

Needed: long real-model sessions that compact at least twice, with questions
whose answers were only in compacted turns, `recall = true` against the
default, comparing answer accuracy, task success and tokens. Not run.

## Decision

Pending.

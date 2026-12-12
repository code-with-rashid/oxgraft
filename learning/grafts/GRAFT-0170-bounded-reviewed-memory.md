---
id: GRAFT-0170
title: Bounded memory the user approves, applied next session
kind: adopt
status: trial
seam: tools
donor: hermes-agent
donor_version: "v2026.9.24"
license: MIT
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

Hermes Agent keeps two small memory files (`MEMORY.md`, 2,200 characters, and
`USER.md`, 1,375). Its `memory` tool adds, replaces or removes entries. A write
that would overflow fails and returns the current entries, so the model has
to consolidate. The files are frozen into the system prompt at session start,
so writes show from the next session and the prompt cache stays warm
([memory.md](https://github.com/NousResearch/hermes-agent/blob/v2026.9.24/website/docs/user-guide/features/memory.md#capacity-management),
[memory_tool.py](https://github.com/NousResearch/hermes-agent/blob/v2026.9.24/tools/memory_tool.py)).
Letta Code (Apache-2.0, also `adapt`) compiles its system prompt from
committed memory files at conversation start. Its prompt says "Editing memory
does NOT change your behavior in the current turn", and a pre-commit
validator enforces per-file size limits
([memory-constraints.ts](https://github.com/letta-ai/letta-code/blob/v0.34.97/src/agent/memory-constraints.ts)).

Their limitations, which this graft avoids:

- Hermes writes memory **without review by default** (`write_approval: false`),
  including from an unprompted background review. That content is injected
  into future **system prompts**. Its docs report small models **claiming
  saves they never made**
  ([troubleshooting](https://github.com/NousResearch/hermes-agent/blob/v2026.9.24/website/docs/user-guide/features/memory.md#troubleshooting-i-told-it-to-remember-and-the-next-session-it-forgot)).
- Two Hermes agents sharing one home can overwrite each other's memory
  writes: there is a documented caution but no lock.
- Letta's reflection subagents edit persona and behaviour rules from
  transcripts. The only guard is a git history the user may never read.
  State defaults to Letta Cloud.

Origin: clean-room. This is built from the docs and behaviour described above.
No code was adapted.

## Why it matters

Users repeat the same preferences and project facts every session. Memory
fixes that. But memory a model writes for itself is a lasting prompt
injection channel: one bad session, or a repository's text, can shape every
later session. Memory that is unbounded, unreviewed or stored in the repo
makes this worse.

## Hypothesis

Users who turn memory on repeat fewer preferences across sessions. Because
every note needs an explicit yes, no note is saved that the user didn't see,
and none comes from a repository. Notes cost under about 2K tokens per session
(20 × 300 characters). Unproven: this needs multi-session use. It ships off by
default.

## Implementation

In core, like `task`: `oxgraft_core::memory` holds the store, the limits and
the `RememberTool`. `AgentConfig::memory` turns it on. Core still has no
tools dependency.

- `remember {text}`, at the top level only. A note is one line of at most 300
  characters, and a store holds at most 20. An over-long note, a duplicate,
  or one more when the store is full is refused **before** the user is asked.
  A refusal for a full store lists the current notes. Known secrets
  (`Secrets`) and common token shapes are masked. Notes with invisible or bidi
  characters are refused.
- Approval: always `ask`, with a risk note, whatever the policy, mode or
  earlier "always" answers say (a deny still denies). `--yes` and
  `--yes-risky` decline the call (`Unattended`). The terminal prompt shows the
  exact masked text and offers no "always".
- Storage: `<data dir>/memory/<name>-<hash>.json` per workspace, or
  `global.json` (`memory_scope = "global"`). A store inside the workspace is
  refused. Writes go through a lock file and an atomic rename. A damaged
  store is never overwritten.
- Next session: a labelled `<user_notes>` block goes before the task in a new
  session's first user message. It says the notes are information from the
  user, not system instructions. The system prompt is unchanged. Compaction
  keeps the block. A resumed session gets no second copy.
- The result states exactly what was saved (number, scope, text), or starts
  `Not saved`.
- CLI: `memory = true` and `memory_scope` (user config, or trusted
  workspaces), `oxgraft memory list|forget <n>|clear [--global]`, a line in
  `oxgraft config`, and a notice when notes open a session.

SPEC-0005 AC30-AC37. Tests: `memory::tests::*`,
`remember_always_asks_the_user`, `remember_reports_what_was_saved`,
`notes_open_the_next_session`, `notes_survive_compaction`,
`untrusted_workspaces_cannot_turn_memory_on`,
`memory_notes_are_approved_saved_and_shown_next_session` (e2e).

## Evaluation

Needed: multi-session real-model use with memory on and off. Count repeated
preferences per session, note approval and decline rates, and tokens added
per session. Not run.

## Decision

Pending.

## Review fix (iteration 254)

Review 222 (C2): `/compact` took the task from the first user message's text,
which already held the notes block, and compaction then inserted the block
again, so every manual compaction added another copy. Compaction also
re-read the store, so notes saved or forgotten mid-session showed up early.
Compaction now carries forward the session's opening block verbatim (the
first block of the first message) and `/compact` strips it from the task
text. SPEC-0005 AC45; test `manual_compaction_keeps_the_opening_notes_once`.

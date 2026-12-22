---
id: GRAFT-0232
title: After a crash, say an unanswered tool call may have run
kind: avoid
status: proposed
seam: session
donor: claude-code
donor_version: "v2.1.354"
license: proprietary
origin: clean-room
strategy: ""
opened: 2026-12-22
decided: ""
---

## Observation

Claude Code 2.1.349 CHANGELOG: "Fixed a resumed session sometimes running a command or edit again after
Claude Code was killed or crashed in the middle of a reply: Claude is now told that it may have run already"
([changelog at v2.1.354](https://github.com/anthropics/claude-code/blob/v2.1.354/CHANGELOG.md)). Reference
donor: changelog only. Related: 2.1.354 tells a subagent resumed after a usage limit that files may have
changed.

## Oxgraft today (verified by reading our code, 2026-12-22)

This amends GRAFT-0020 (interrupt and repair). `crates/oxgraft-core/src/agent.rs` saves the session right
after the assistant reply is pushed (`sent = session.messages.len(); self.save(…)`), runs the tool batch, and
saves the results only after the whole batch. On resume, `Session::repair` (`session.rs`) answers every
unanswered call with the error "Not executed: the previous run was interrupted.". If the process was killed
(SIGKILL, OOM, closed terminal, power loss) while or after a call ran, that is false: a `bash` `git commit`,
a database migration, an `edit`, or the first three of four calls may already have taken effect, and the
model is told to believe they did not. Ctrl-C is not affected (it writes real results).

## Why it matters

Non-idempotent commands repeated after a resume: duplicate commits, a migration applied twice, a line
appended twice, a second `npm publish`. The model trusts tool results; a confident "not executed" invites the
repeat.

## Hypothesis

Repair text that says the truth ("Unknown: the previous run ended while this call was pending; it may have
run, fully or partly. Check its effects before running it again.") makes a resumed model check state before
re-running. Cheaper still: persist each result as it completes (or a "started" marker per call) so repair
says "not started" only for calls that never started. Test: a scripted mock-provider e2e that kills the
process during a `bash` call that appends a line to a file, resumes, and asserts the repair text says
"may have run" and that a call never started is still reported as not run. Reject if the per-call marker
costs a measurable slowdown on parallel read-only batches.

## Implementation

`Session::repair` text, and optionally a per-call "started" record in the session file (append-only, no
protocol rename). No seam change.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

## Decision

Pending maintainer review.

---
id: GRAFT-0240
title: Give `run` a wall-clock limit and tell the model its deadline, with notices at half and nine-tenths
kind: adopt
status: proposed
seam: session
donor: deepagents
donor_version: "deepagents-code==0.2.28"
license: MIT
origin: clean-room
strategy: ""
opened: 2026-12-22
decided: ""
---

## Observation

Deep Agents Code 0.2.28 "Expose[s] the headless deadline to the agent"
([CHANGELOG 0.2.28](https://github.com/langchain-ai/deepagents/blob/deepagents-code%3D%3D0.2.28/libs/code/CHANGELOG.md),
[#8508](https://github.com/langchain-ai/deepagents/pull/8508), label follow-up
[#8637](https://github.com/langchain-ai/deepagents/pull/8637)). Before, a
non-interactive `dcode --timeout` run was cut off without the agent knowing
the limit, "so it could get cut off before wrapping up". Now
([headless_time.py at 0.2.28](https://github.com/langchain-ai/deepagents/blob/deepagents-code%3D%3D0.2.28/libs/code/deepagents_code/headless_time.py)):

- Before each model call, a middleware computes elapsed time on a monotonic
  clock started by the CLI, and picks a milestone: 0 (start), 50 (half the
  budget left) or 90 (a tenth left).
- Each milestone is **appended once** as a tagged notice ("the 600s time
  budget had about 290s remaining. Deadline (UTC): …"), with an id that
  prevents repeats; earlier notices are never rewritten, "so later calls can
  reuse the prefix" (prompt cache).
- The hard timeout is unchanged; the notices only inform.

The commit cites Anthropic's "Unhobbling agent harnesses" post as the
inspiration. No eval numbers are given upstream. Read at source level (policy
`adapt`); no code copied, so origin is clean-room.

## Why it matters

Oxgraft bounds a run by turns (`--max-turns`) and tokens (GRAFT-0021), and
gives one tool-less wrap-up answer when those stop it (GRAFT-0191), but has
**no wall-clock limit**: an eval harness or CI job that kills `oxgraft run`
after N minutes loses the session with no report, and the model never knew
time was short. `turn_meter` (0197) shows elapsed minutes but no deadline,
so the model can't plan to "ship then refine" (the Deep Agents TB-2.1
timeout finding already recorded in `learning/harnesses/deepagents.md`).

## Hypothesis

On a timed task set (Terminal-Bench-style tasks with a 10-minute limit),
`run --time-limit 10m` with deadline notices raises the share of runs that
end with a saved, working solution and a final report (rather than being
killed mid-command) by at least 20%, with no pass-rate drop on tasks that
finish well within the limit. Reject if pass rate falls (the model quits
early) or the notices cost a measurable cache miss.

## Implementation

- Session seam, no seam change: `AgentConfig::time_limit` (CLI `run
  --time-limit DURATION`, config `time_limit`), off by default.
- At the first request a notice with the limit and deadline; at 50% and 90%
  one appended notice each (a user-side `[harness]` line like `turn_meter`),
  never edited later; resumes don't repeat a milestone already in history.
- At the limit: stop before the next tool batch, give the GRAFT-0191 wrap-up
  answer (no tools, bounded to a short timeout), save, exit with a distinct
  status; a running command is stopped the way timed-out commands are now.
- Event: `session_finished` with `ok: false` and a `reason` naming the time
  limit (existing optional field; no protocol change).
- Tests: milestones appear once and in order, history prefix unchanged,
  wrap-up on expiry, resume keeps milestones, off by default.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

Needs timed tasks and a real model.

## Decision

Pending.

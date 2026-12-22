---
id: GRAFT-0139
title: A resumed or forked session keeps the restrictions it was started with
kind: adopt
status: trial
seam: session
donor: pi
donor_version: "v1.8.0"
license: MIT
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

Pi treats the arguments a session was started with as part of the session
([packages/coding-agent/src/cli/args.ts#L59-L92 at v1.8.0](https://github.com/earendil-works/pi/blob/v1.8.0/packages/coding-agent/src/cli/args.ts#L59-L92)).
In Oxgraft, `run --resume` and `--fork` rebuilt the approval policy from the
new command line only: a session started with `--mode read-only`,
`--deny-tool bash` or `--plan` lost those restrictions when resumed without the
flags, and the printed resume hint (`oxgraft run --resume ID "..."`) dropped
them too. Chat `/resume` behaved the same way. (Policy is `adapt`, but nothing
was copied: this is written from the behaviour, so `clean-room`.)

## Why it matters

Security. Restrictions are often chosen for the task (a read-only review, a
session that must not run commands). Following the hint, or a script that
resumes with `--resume last`, silently widened what the model could do.

## Hypothesis

No resume or fork runs with fewer restrictions than the session was started
with unless the user says so on that command, and then the widening is
printed. Verified by tests; no cost to tokens or pass rate.

## Implementation

- `oxgraft-core/src/restrictions.rs`: `Restrictions` (mode, plan, allow and
  deny rules, explicit profile); `Session.restrictions` (`#[serde(default)]`,
  omitted when empty, so old sessions load unchanged).
- `oxgraft-cli/src/restrict.rs`: `merge` (stored + new flags: deny rules
  unioned, the stricter mode wins; an explicit `--mode`, `--profile` or
  `--allow-tool` matching a stored deny widens and is reported), `stricter`
  (chat `/resume`, which has no flags), `flags` (the resume hint).
- `oxgraft-cli/src/main.rs`: `resumed_common` applies the stored restrictions
  before setup for `run --resume/--fork` and `chat --resume/--fork`; every
  session records what it ran under; chat `/resume` keeps the stricter of the
  chat's and the session's restrictions (rebuilding the mode toolkits with the
  extra deny rules), refuses a session started with another explicit profile
  (it may carry a sandbox), and `/mode` records the explicit choice. The plan
  workflow becomes `oxgraft run --resume last --mode suggest "go ahead"`.
- SPEC-0004 AC31. Tests: `resumed_sessions_keep_their_restrictions` (e2e:
  read-only resume/fork still refuses `write`, `--deny-tool bash` still denies
  bash, chat `/resume` too, explicit `--mode suggest` widens with a warning,
  the hint names `--mode read-only`), and the unit tests in `restrict.rs`.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

Safety behaviour, verified by the tests above; no benchmark effect expected.

## Decision

Pending.

Review fix (iteration 569, review-core3 #1): a session file planted in a
cloned repository was resumed as if the user had typed its restrictions, so
`"mode": "full-auto"`, `"profile": "ci"` or allow rules widened `--resume`
past the trust gate. In an untrusted workspace the saved approval mode is now
kept only if it is no wider than the invocation's, the profile only if it is
the configured one, and allow rules never (with a notice); deny rules and
plan mode still apply. Trusted workspaces are unchanged. A resumed session is
kept in the workspace it was loaded from (SPEC-0004 AC49). Tests:
`planted_sessions_cannot_widen_a_resume`, `untrusted_sessions_keep_only_what_narrows`.

---
id: GRAFT-0128
title: Deny .env.* variants (not templates) and never auto-allow env readers
kind: adopt
status: trial
seam: approval
donor: kilocode
donor_version: "v7.8.44"
license: MIT
origin: clean-room
strategy: "ordered_rules"
opened: 2026-12-08
decided: ""
---

## Observation

Kilo Code (v7.8.44) treats `.env` variants such as `.env.local` or `.env.production` as secret files while
leaving committed templates (`.env.example`) readable, and recognises shell commands that read them
([shell-env-files.ts](https://github.com/Kilo-Org/kilocode/blob/v7.8.44/packages/core/src/kilocode/shell-env-files.ts),
commit [40dbdbb](https://github.com/Kilo-Org/kilocode/commit/40dbdbbe7cf67fc9a42f27ff81c4e0c5dd5d7a0b)).

## Why it matters

Oxgraft's built-in deny was `*.env` only: `read .env.local` was allowed, and under `inert_reads`
`cat .env.production` ran without asking, sending secrets to the model. Frameworks (Next.js, Vite, Rails)
put the real secrets in exactly those variants.

## Hypothesis

No `.env.*` secret file is read or written without the user's say-so, while templates stay readable
without prompts; no shell command that prints secrets is auto-allowed.

## Implementation

Our own code (no upstream code copied). `Rule` gains `unless` patterns (`Rule::unless(&[...])`): resources
matching one are outside the rule. Deny always wins in Oxgraft, so a later allow could not carve out the
templates; the exception has to live inside the deny. The default rules add `.env.*`, `*/.env.*` and
`*\.env.*` (any tool) denies, each `unless` `*.env.example`, `*.env.sample`, `*.env.template`, with the
same justification as `*.env`. `inert_reads` also checks option values (`--file=.env.local`,
`-f.env.local`) against the read rules. Env readers (`git show HEAD:.env`, `git diff -- .env`, `printenv`,
bare `env`, `set`, `export -p`, `/proc/self/environ`) were already outside its read-only list; table tests
now pin that.

## Evaluation

Tests: oxgraft-strategies `env_variants_are_denied_but_templates_are_not` and
`env_readers_are_never_auto_allowed`. Safety behaviour: no comparative evaluation.

## Decision

Pending maintainer review.

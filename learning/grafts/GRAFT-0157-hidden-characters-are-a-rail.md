---
id: GRAFT-0157
title: Hidden characters in a shell command are a risk rail
kind: adopt
status: trial
seam: approval
donor: codewhale
donor_version: "v0.10.4"
license: MIT
origin: clean-room
strategy: ordered_rules
opened: 2026-12-08
decided: ""
---

## Observation

Outside Full Access, Codewhale refuses a shell command containing hidden
characters (controls, bidi controls, default-ignorable characters) before
approval or execution, allowing emoji joiner sequences
([53ae156](https://github.com/codewhale-hq/Codewhale/commit/53ae15645ca8c88d3af0f4f23c8d49dc0c4cf651),
[sanitize.rs at v0.10.4](https://github.com/codewhale-hq/Codewhale/blob/v0.10.4/crates/sanitize/src/sanitize.rs)).
Oxgraft's GRAFT-0130 escapes such characters in the approval prompt, but a
command allowed by a rule, by "always", by `inert_reads` or by an approval
mode is never shown, and rules match the text as it looks.

## Why it matters

A bidi override or zero-width character makes a command run differently from
how it reads, which is how a prompt-injected command can pass a reader or a
rule.

## Hypothesis

No command whose displayed text differs from what runs can execute without a
fresh, escaped yes, and ordinary commands (including emoji in strings) are
unaffected (verified by table tests).

## Implementation

`oxgraft-strategies/src/approval/rails.rs`: `has_hidden_chars` checked first in
`shell_risk`. As a rail, it overrides "always", `inert_reads` and `--yes`
(GRAFT-0149). SPEC-0006 AC15; test `hidden_characters_are_rails`.

## Evaluation

A guard: the tests are the evidence.

## Decision

Pending.

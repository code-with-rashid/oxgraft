---
id: GRAFT-0230
title: Approval rules see through zsh precommand modifiers and `=cmd`
kind: adopt
status: trial
seam: approval
donor: kilocode
donor_version: "v7.10.0"
license: MIT
origin: clean-room
strategy: ""  # none: the shell-wrapper reader behind ordered_rules (GRAFT-0117), always on; no seam, no flag
opened: 2026-12-22
decided: ""
---

## Observation

Kilo Code v7.9.3–v7.10.0 added a dedicated zsh grammar for its shell policy
([2a80590](https://github.com/Kilo-Org/kilocode/commit/2a80590440aeeb64a6e0ea66a10623fb331c736e),
[managed-shell.ts](https://github.com/Kilo-Org/kilocode/blob/v7.10.0/packages/opencode/src/kilocode/tool/managed-shell.ts)).
Behaviour (read, not copied):

- zsh precommand modifiers `-`, `builtin`, `command`, `env`, `exec`, `nocorrect`, `noglob`, `time` are
  unwrapped to the command they run, and the decision is also marked *uncertain* (ask), but a deny
  that matches the inner command still wins;
- a command word written `=name` (zsh expands it to the path of `name`) is judged as `name`, uncertain;
- `emulate`, `setopt`, `unsetopt`, `autoload`, `functions`, `zmodload`, `let`, `set` make the line
  uncertain, since they change how later words parse;
- an argument whose quoting can't be rendered as a bare word makes the line uncertain, so an
  allow fallback can't override a match the quoting hid
  ([0b5fb3f](https://github.com/Kilo-Org/kilocode/commit/0b5fb3f9eb),
  [55faeb2](https://github.com/Kilo-Org/kilocode/commit/55faeb249a395630e9730bbdf99f78361f40eaf8) for `env $'-i'`).

## Why it matters

Oxgraft's own bash tool runs `sh -c`, where these words don't exist, but GRAFT-0117 unwraps `zsh -c`
payloads and then judges them with POSIX rules. Reproduced on `ccr-5b53497d-kxyrin` (1de50d0) with
`OrderedRules::with_extra([bash * allow, bash "git push*" deny])` in a throwaway unit test:

| Command | Decision |
|---|---|
| `git push` | Deny |
| `zsh -c 'noglob git push'` | **Allow** |
| `zsh -c 'nocorrect git push origin main'` | **Allow** |
| `zsh -c '=git push'` | **Allow** |
| `zsh -c "emulate sh -c 'git push'"` | **Allow** |
| `zsh -c '- git push'`, `echo 'noglob git push' \| zsh` | Deny (already fine) |

With only the deny rule the same lines ask, so the hole is "a deny rule a model steps around by
adding a zsh word" whenever a broader allow exists, which is what GRAFT-0117 set out to close.

## Hypothesis

Every **Allow** line in the table is denied under the same rules; no command that is decided today
outside a `zsh` payload changes decision. Measured by unit tests in `approval/wrappers.rs` and
`approval/mod.rs` (`rules_see_through_wrappers`), with the existing suite green. Reject if it changes
decisions for `sh`/`bash` payloads.

## Implementation

Trial, being implemented as iteration 945 (an always-on fix to the wrapper
reader GRAFT-0117 added to `ordered_rules`; no new strategy, no flag). The
plan below is what the record proposed.

Inside `ordered_rules` (`crates/oxgraft-strategies/src/approval/wrappers.rs`), our own Rust: when
the payload came from `zsh -c`, also unwrap `noglob`, `nocorrect` and `-` as prefix wrappers without
options; judge a leading `=name` command word as `name`; treat `emulate … -c SCRIPT` as a script
wrapper and `emulate`/`setopt`/`unsetopt` elsewhere on the line as opaque (deny when a shell deny
rule exists, else ask), as GRAFT-0117 does for other uninspectable payloads. The risk rails already
list `noglob`/`nocorrect` (targets.rs tests), so only the rule matcher changes. No seam change.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

Unit tests are the evidence; an eval run is not expected to move.

## Decision

Pending.

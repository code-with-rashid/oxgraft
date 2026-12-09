---
id: GRAFT-0190
title: Risk rails judge destructive commands by target, not only rm -rf
kind: adopt
status: proposed
seam: approval
donor: jcode
donor_version: "v1.5.0"
license: MIT
origin: clean-room
strategy: ""
opened: 2026-12-09
decided: ""
---

## Observation

After a user lost their home directory
([issue #604](https://github.com/1jehuang/jcode/issues/604)), jcode added a
deterministic shell-risk classifier
([jcode-command-risk at v1.5.0](https://github.com/1jehuang/jcode/blob/v1.5.0/crates/jcode-command-risk/src/lib.rs),
[paths.rs](https://github.com/1jehuang/jcode/blob/v1.5.0/crates/jcode-command-risk/src/paths.rs)).
Its stated rule is "classify by blast radius, not by command name": a denylist
of `rm -rf` "misses `find -delete`, `shred`, `truncate`, `dd`, and `>file`".
Destructive verbs (`rm`, `rmdir`, `shred`, `unlink`, `truncate`, `dd`, `srm`,
disk tools), conditionally destructive ones (`git clean`, `chmod -R`,
`chown -R`), `find … -delete` / `-exec rm`, and output redirections are
unwrapped from `sudo`, `env`, `xargs`, `timeout`, `nohup`, shell control words
and so on; their targets are expanded (`~`, `$HOME`, relative paths) and
classed as inside the working directory, under a temp dir, unresolvable, or
catastrophic (`/`, `$HOME` itself, credential stores such as `~/.ssh`,
system paths, device nodes). It biases to recall: "a false positive costs one
reflection turn; a false negative costs a home directory".

## Why it matters

Oxgraft's rails (GRAFT-0042, `crates/oxgraft-strategies/src/approval/rails.rs`)
turn an allow into a fresh ask for recursive forced `rm`, recursive
`Remove-Item`/`rd /s`, disk tools, `dd of=/dev/…`, fetch-to-exec, network
fetchers, encoded PowerShell and privilege escalation. They don't fire for
`find ~ -delete`, `find . -exec rm {} +`, `shred`, `truncate -s 0`,
`git clean -fdx`, `chmod -R 000 ~` or `rm -r ~` without `-f`; those are not
inert reads (GRAFT-0047 already refuses `find -delete` as inert), but an
earlier "always" for `find`, `git` or `chmod`, or an auto-edit/full-auto mode,
lets them run without a question. Rails exist precisely for that case.

## Hypothesis

Extending the rails with target-aware checks (destructive verb or flag, target
outside the workspace and temp dirs, or any target under home/credential/system
paths) asks before every command in a new red-team list (the examples above,
behind wrappers and in `sh -c`) while adding **no** new asks on the eval set's
recorded shell commands inside the workspace (`rm -r build`, `git clean -fd`
in the repo, `truncate` of a workspace log). Reject if more than 1 in 100
recorded workspace-local commands becomes a new ask.

Out of scope here: jcode's model "reflection" step (Oxgraft asks the user
instead) and its absolute deny of catastrophic targets even after a yes (a
possible follow-up; today a protected-path ask, GRAFT-0040, plus the user's
answer decides).

## Implementation

Not implemented. A change to the `rails` strategy only (no seam change): reuse
`wrappers.rs` unwrapping (GRAFT-0117) to reach the real command, resolve target
words against the workspace root and `HOME`, and return a reason naming the
target ("it deletes files outside the workspace: ~/"). Tests cite SPEC-0006.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

## Decision

Pending.

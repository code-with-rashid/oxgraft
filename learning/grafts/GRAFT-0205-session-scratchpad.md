---
id: GRAFT-0205
title: Give each session a scratchpad directory outside the workspace
kind: adopt
status: trial
seam: session
donor: command-code
donor_version: "npm@1.96.1"
license: UNLICENSED
origin: clean-room
strategy: ""
opened: 2026-12-09
decided: ""
---

## Observation

Command Code gives every session a scratchpad,
`/tmp/commandcode-<uid>/<sanitized-cwd>/<session-id>/scratchpad`, for
intermediate files that don't belong in the project
([sessions.md, "Session scratchpad"](https://unpkg.com/command-code@1.96.1/dist/bundled/command-code-knowledge/reference/sessions.md)):

- reads and writes there need no prompt (explicit deny/ask rules still win);
- the path is in the system prompt and exported to shell commands as
  `$COMMANDCODE_SCRATCHPAD`;
- every sub-agent of the session sees the same directory, so agents hand
  results to each other by file name;
- after compaction a bounded, metadata-only manifest of the scratchpad is
  re-injected, so the model knows which working files still exist;
- a launch-time fork copies it; it is swept after 30 days and deleted with
  its session; if it can't be created safely the feature turns itself off.

Added in 1.0.0 ([CHANGELOG](https://unpkg.com/command-code@1.96.1/CHANGELOG.md)).
Vendor docs only; closed source, not read.

## Why it matters

Agents write throwaway scripts, notes and generated data constantly. In
Oxgraft they land in the workspace (polluting `git status` and risking a
commit) or in `/tmp`, which needs an approval and, under `workspace_write`,
isn't writable at all. Subagents (GRAFT-0026, 0176) have no shared place to
pass intermediate results. And after compaction the model forgets which
working files it made.

## Hypothesis

With an opt-in `scratchpad` on the eval tasks:

- files created in the workspace that are not part of the final diff
  (stray scripts, notes) drop by at least half;
- approval prompts per task do not rise;
- no write outside the scratchpad becomes prompt-free (test: a path that
  resolves outside it through `..` or a symlink still asks).

Reject if stray workspace files don't fall, or if models start putting
deliverables in the scratchpad (final diff missing files) on more than one
task in twenty.

## Implementation

Iteration 497. Opt-in, off by default: `scratchpad = true` in the user config
or a trusted workspace (an untrusted workspace's setting is ignored with a
warning, since it widens the sandbox). `AgentConfig::scratchpad`
(`Settings { root }`, `<data dir>/scratchpad`); core module
`crates/oxgraft-core/src/scratchpad.rs` with small hooks in `agent.rs`,
`session.rs` (`Session::scratchpad`, never saved; prune removes it) and the
CLI. No seam change. Clean room: built from the public docs only.

What it does:
- Path: `<data dir>/scratchpad/<session id>-<8 hex of the workspace path>`
  (the hash keeps sessions of different workspaces apart). Planned at the
  start of each top-level run, created `0700` lazily by the first tool call
  that names it. Not offered in `--ephemeral` runs.
- Fail closed (where Command Code fails open), with a warning `no scratchpad
  in this session: <why>` and nothing changed: root not absolute; root and
  workspace overlap; a protected name (`.git`, `.oxgraft`, …) on the path; an
  id that can't name a directory. An existing scratchpad that is a link, a
  file or open to other users is never made writable, and a call naming it
  is not run.
- Sandbox: joins the writable paths of each call through the same
  `Expanded` wrapper as a sandbox expansion (GRAFT-0178), also on a
  re-run after an expansion; under `none` nothing changes. Plan checks the
  wrapped confinement really holds it.
- Context: one note at the end of the system prompt, the same every turn
  (pinned prompts included), so the prompt cache holds. After a compaction
  the new first message lists the files it holds (names and sizes, at most
  20, never contents).
- Subagents: writing subagents (GRAFT-0176) get the parent's path and note;
  read-only subagents don't (no shell to use it with).
- Cleanup: removed with its session by `oxgraft sessions prune`; others
  untouched for 30 days are swept when a session plans its scratchpad (only
  real directories named like a scratchpad).

Deviations from the plan:
- **File tools do not reach it, and no approval rule changes.** `read`,
  `write` and `edit` resolve paths inside the workspace only
  (`oxgraft-tools` `resolve`, through `ToolContext::workspace`); letting them
  reach a second root needs a `ToolContext` change, i.e. an ADR. The model is
  told to use the scratchpad from bash with its absolute path. So read-only
  subagents can't use it yet; that is the main thing an ADR would add.
- **No `OXGRAFT_SCRATCHPAD` variable**: the bash tool's environment is not
  reachable from core without a seam change (and `set_var` is `unsafe`); the
  absolute path in the prompt does the job.
- **Not named in the sandbox note** (0147): the scratchpad note itself says
  bash may write there even in the sandbox, so the sandbox note stays as it
  was.
- **Forks get a fresh scratchpad**, not a copy (a fork is a new session).

SPEC-0003 AC165-AC167, SPEC-0006 AC240-AC243. Tests: `scratchpad::tests::*`
(unit: planning, refusals, sweep, removal, manifest),
`the_scratchpad_is_named_once_and_created_by_its_first_use`,
`the_scratchpad_is_lazy_and_off_by_default`,
`sandboxed_commands_may_write_the_scratchpad`, `an_unsafe_scratchpad_is_refused`,
`compaction_lists_the_scratchpad`, `writing_subagents_share_the_scratchpad`
(core, mock provider), `untrusted_workspaces_cannot_turn_on_the_scratchpad`
(CLI config). Evaluating the hypothesis needs a real model: count stray
workspace files not in the final diff with and without the setting.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

## Decision

Pending.

## Review fixes (review 498, iterations 499-508)

- C1 (iteration 499, SPEC-0006 AC244): a scratchpad root under one of the
  sandbox's own writable paths let a sandboxed command swap the scratchpad
  for a link between the check before a call and bubblewrap's bind, which
  follows links. `scratchpad::plan` now refuses such a root (no scratchpad,
  with a warning), and the sandbox refuses to run a command whose extra
  writable path is a link at that moment. Tests:
  `scratchpad::tests::refuses_unsafe_places`,
  `sandbox::tests::a_writable_path_that_is_a_link_is_refused`.
- C2 (iteration 500, SPEC-0006 AC241): `plan` asked the expansion wrapper
  whether the scratchpad had been added to the writable paths, but the
  wrapper always appends grants to a confined sandbox, so the "could not add
  it" branch was dead and the fail-closed claim empty. The branch is removed;
  AC241 and the module doc now list only the real checks (C1's included).
  No regression test: dead code has no failing behaviour to pin.
- C3 (iteration 501, SPEC-0006 AC245): the sandbox treated the scratchpad
  like a project root and filled it with 13 read-only placeholders
  (`.git`, `AGENTS.md`, …) for every command, so `ls` showed them, `rm -rf
  $PAD/*` failed with EBUSY and `git init $PAD` with EROFS. Missing protected
  names are now kept from being created only in the workspace; under extra
  writable paths only existing protected paths stay read-only. Residual: a
  `.git` or `AGENTS.md` a command creates in the scratchpad is read-only for
  later commands (as in any extra writable path). Test:
  `sandbox::tests::extra_writable_paths_get_no_placeholders_when_available`.
- M1 (iteration 502, SPEC-0006 AC246): neither the root nor the scratchpad
  was checked for its owner, so with a shared data dir another user could
  create `<id>-<hash>` first as their own `0700` directory. Both must now be
  owned by this process's user (found from a file it creates, no `unsafe`),
  the root not group- or world-writable. Test:
  `scratchpad::tests::refuses_unsafe_places` (owner change checked when the
  tests run as root).
- M2 (iteration 503, SPEC-0006 AC247): every delete in the scratchpad hit
  the "deletes files outside the workspace" rail, so tidying throwaway files
  asked each time and headless runs refused it. Core now tells the binary
  the planned scratchpad (`AgentConfig::scratchpad_notify`), which puts it in
  a shared `approval::ExtraRoots` that the policy and both approvers add to
  the workspace roots of `shell_risk_in`. Tests:
  `deletes_in_the_scratchpad_are_no_rail` (core),
  `extra_roots_learned_later_are_inside` (strategies).
- M3 (iteration 504, SPEC-0003 AC168): prune rebuilt the scratchpad name
  from the workspace's current canonical path, so after the workspace moved
  the directory stayed until the 30-day sweep, and one removal error aborted
  the rest of prune. Removal now matches `<session id>-<8 hex>` under the
  root (any hash) and is best effort, reported as a warning
  (`Session::prune_in`). Trade-off: another workspace's session with the
  very same id (a timestamp plus 4 random hex digits) would lose its
  scratchpad too. Tests: `scratchpad::tests::sweeps_old_scratchpads_only`,
  `session::tests::prune_removes_scratchpads_best_effort` (the error path
  only where the tests don't run as root).
- M4 (iteration 505, SPEC-0006 AC248): the sweep aged a scratchpad by its
  top-level directory's mtime, which a change in a subdirectory doesn't
  touch, so a resumed long-lived session elsewhere could lose a scratchpad
  still in use. It now uses the newest mtime in the tree (bounded walk of
  10 000 entries, links not followed; past the bound it stays). Test:
  `scratchpad::tests::sweeps_old_scratchpads_only`.

Review fix (iteration 509, review 508 C1 and C2): after 501, a protected
name made in the scratchpad (`git init $PAD`, `mkdir $PAD/.oxgraft`, `touch
$PAD/AGENTS.md`) was read-only from the next call on, so `git commit` there
failed with EROFS and the model could not clean up its own pad; and a link
named like agent config in the pad (`ln -s … $PAD/AGENTS.md`) made every
later sandboxed command fail, since the pad joins every call's grants. The
binary now tells the OS sandbox the planned scratchpad
(`oxgraft_tools::set_sandbox_scratchpad`, from the same
`scratchpad_notify` callback as the rails' extra roots; no seam change),
and the sandbox protects no name inside it: no placeholders, no read-only
binds, no link refusal for entries in it. The leaf-link refusal of 499 for
the scratchpad path itself stays (SPEC-0006 AC251, AC252). Tests:
`sandbox::tests::the_scratchpad_has_no_protected_names_across_calls` (two
calls, bubblewrap live), `sandbox::tests::a_link_inside_the_scratchpad_is_no_refusal`.

Review fix (iteration 510, review 508 C3): prune by id (504) removed every
`<id>-<any hash>`, and the lock check only looked at this workspace's
session lock, so `sessions prune` in a copied workspace (same session ids)
deleted the original's live scratchpad, and a repository shipping
`.oxgraft/sessions/<id>.json` could name another workspace's. `ensure` now
writes a `.oxgraft-scratchpad` marker with the canonical workspace path when
it creates a scratchpad (left out of the post-compaction listing), and
`remove` deletes only one whose marker names this workspace; an unmarked or
foreign one is kept with a warning and left to the 30-day sweep. Cost: a
scratchpad made before its workspace moved, or by a writing subagent in a
worktree first, is now kept until the sweep (SPEC-0003 AC169). Tests:
`session::prune_tests::prune_removes_scratchpads_best_effort` (a copied
workspace), `scratchpad::tests::sweeps_old_scratchpads_only`.

Review fix (iteration 512, review 508 M3): the rails judge the scratchpad
lexically, like the workspace, so a link planted there in an earlier call
(`ln -s ~ $PAD/h`) made `rm -r $PAD/h/Documents`, `find $PAD/h -delete` and
the like silent. Under bubblewrap or Seatbelt that is harmless (the target
stays read-only), but with `sandbox = "none"` the pad was still offered and
the deletes really happened. Coarse fix: the binary adds the scratchpad to
the rails' extra roots only when the profile's sandbox confines writes
(`confines_writes`); unconfined, deletes there ask like any outside path
(SPEC-0006 AC255). Tests (CLI): `scratch_notify_tests::*`.

Review fix (iteration 515, review 513 C2): `call_grants` and the expansion
re-run created the pad with `self.config.workspace`, which in a writing
subagent is its worktree, so a pad first used by a writer was marked for
`.oxgraft/worktrees/<id>` and `sessions prune` kept it with a warning.
`AgentConfig::scratchpad_workspace` now carries the top-level workspace into
the writer and both calls use it (SPEC-0003 AC170). Test:
`a_writer_marks_the_scratchpad_as_the_users_workspace`.

Review fix (iteration 516, review 513 M1): `remove` read the marker with
`read_to_string`, following links and without a cap, so a command in the
pad could replace it with a link to `/dev/zero` (prune runs out of memory)
or a FIFO (prune hangs). It is now read only if `symlink_metadata` says
plain file, opened `O_NOFOLLOW | O_NONBLOCK | O_NOCTTY` on Unix (rustix,
already in the tree), the handle checked to be the same regular file, and
at most 4 KiB read; anything else is kept as unmarked (SPEC-0003 AC171).
With the old read, the new test hung. Test:
`prune_reads_only_a_plain_small_marker`.

Review fix (iteration 517, review 513 M2): 509 dropped every read-only path
under the pad, so a workspace `.git` file with `gitdir: $PAD/gd` left that
gitdir writable (live: `GDWROTE`); before 509 it was read-only. Now only the
pad's own protected names are skipped (`read_only_paths_but`): what the
workspace's or an expansion's names resolve to inside the pad stays
read-only, and the directories leading to it can't be renamed (checked live
under bubblewrap; the rest of the pad stays writable) (SPEC-0006 AC258).
Test: `a_gitdir_in_the_scratchpad_named_by_the_workspace_stays_read_only`.

Review fix (iteration 518, review 513 M3, macOS only): under Seatbelt a
workspace protected name that is a link into an extra writable root
(`ws/.claude -> $PAD`) was denied only as a link entry; its target, being
an explicit writable root, stayed writable, so `ws/.claude/*` was writable
through it (as before 509). The Seatbelt profile now also denies writes to
an extra writable root that such a link leads to (fail closed: that pad or
grant takes no writes while the link exists); Linux already refuses the
link. Not run on macOS here; the generated profile is unit-tested
(SPEC-0006 AC259). Test: `seatbelt_denies_a_writable_root_a_protected_link_leads_to`.

Review fix (iteration 533, review 522 M5): 517 kept a workspace gitdir in
the scratchpad read-only, but one that named the scratchpad exactly (or
whose `commondir` did) was dropped by the "listed as writable" opt-out, so
the workspace's git directory would have been writable through the pad.
The opt-out no longer applies to a gitdir that is the scratchpad (SPEC-0006
AC275); theoretical, as the pad's name is per session. Test (bubblewrap
run included): `a_gitdir_that_is_the_scratchpad_itself_stays_read_only`.

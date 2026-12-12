---
id: GRAFT-0178
title: Offer a one-command sandbox expansion when the sandbox refuses a write or host
kind: adopt
status: trial
seam: sandbox
donor: gemini-cli
donor_version: "v0.71.1"
license: Apache-2.0
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

Gemini CLI's sandbox offers "sandbox expansion": when a sandboxed command is
denied, the user can approve re-running it once with specific extra paths or
network access ([sandbox docs at v0.71.1](https://github.com/google-gemini/gemini-cli/blob/v0.71.1/docs/cli/sandbox.md);
see `learning/harnesses/gemini-cli.md`). Oxgraft's sandbox (GRAFT-0025,
GRAFT-0174) only hinted at a denial (iteration 72) or noted the hosts the
proxy refused, so the model told the user and the user had to leave the
sandbox (`sandbox = "none"`) or edit `sandbox_network` and start over.

The donor's policy is `adapt` (Apache-2.0), but this was built from its
documented behaviour only; no source was read or copied, so `clean-room`.

## Why it matters

A denial is often legitimate work (`pip` writing its cache under `~/.cache`,
a build fetching from one more registry). All-or-nothing choices push users to
drop the sandbox altogether. A precise, per-command widening keeps every other
limit in place.

## Hypothesis

In sandboxed interactive sessions, fewer runs end with "run this outside the
sandbox" or a switch to `sandbox = "none"`, with no expansion ever granted
without a person's yes, and none to protected paths (checked by tests).
Measured by counting `approval_resolved` events with `expansion` and their
decisions across real sessions, against sessions with the trial off.

## Implementation

Config key `sandbox_expansion = true` (user config or a trusted workspace;
off by default; never in `profiles/default.toml`). ADR 0015: `ToolOutput`
gains `sandbox_denial` (paths and hosts the sandbox refused, not shown to the
model); approval events gain an optional `expansion` field.

- `oxgraft-tools/src/bash.rs`: `sandbox_denial` reads a failed sandboxed
  command's stderr (absolute paths on "Read-only file system" / "Operation
  not permitted" lines; curl's and Node's unresolved hosts without a proxy)
  and the proxy's refused hosts, normalized as `sandbox_network` entries.
- `oxgraft-core/src/sandbox_expansion.rs`: checks (`check_path`,
  `check_host`, `pick`), the `Expanded` sandbox wrapper, session `Grants`
  (`Session::sandbox_grants`, never saved).
- `oxgraft-core/src/agent.rs`: `offer_expansion` after a main-agent `bash`
  call with a denial: refusals and headless declines are reported with
  `decided_by: "policy"`; a person (`Approver::is_person`, then
  `approve_expansion`, which declines by default) answers once / session /
  no; the re-run goes through `prepare_call` again and runs with the grant.
- `oxgraft-cli`: the terminal prompt (escaped like other prompts), the config
  key with trust gating, `oxgraft config` shows it.
- Docs: `docs/concepts/safety.md` ("Expanding the sandbox for one command"),
  `docs/headless.md`.

SPEC-0006 AC130-AC139. Tests: `sandbox_denials_name_the_refused_paths_and_hosts`,
`a_sandboxed_write_outside_is_reported_as_a_denial` (real bubblewrap),
`a_refused_path_offers_exactly_that_path_or_its_directory`,
`unsafe_paths_are_refused_with_a_reason`, `hosts_are_checked_before_they_are_offered`,
`pick_offers_the_first_acceptable_entry`, `expanded_sandbox_adds_grants_to_a_restricted_confinement`,
`crates/oxgraft-core/tests/sandbox_expansion.rs` (once, session grant ending
with the session, `--yes` never approves, refusals without asking, the re-run
approved again, off by default), `untrusted_workspaces_cannot_turn_on_sandbox_expansion`,
`the_expansion_prompt_shows_exactly_what_is_allowed_escaped`, and the e2e
tests in `crates/oxgraft-cli/tests/sandbox_expansion.rs` (headless decline
with `--yes` / `--yes-risky`; chat "always" then `/clear`; real sandbox,
skipped without one).

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

Not yet evaluated: needs interactive sessions with a real model in the
`sandboxed` profile.

## Decision

Pending (trial).

## Review fix (iteration 313)

The sandbox protects `.git` and the other protected names only at the top of
each writable root, so a grant of `~/code` (holding `~/code/other/.git/hooks`)
or of `<repo>/.github` made hooks and workflows writable. A directory is now
offered only when a bounded walk below it (symlinks not followed, at most
10,000 entries, unreadable directories refuse) finds no protected name, and
`.github` is a protected name itself (SPEC-0006 AC140). Tests:
`a_directory_holding_a_protected_name_is_never_offered`,
`a_directory_holding_another_repository_is_never_offered` (real bubblewrap).

## Review fix (iteration 314)

Only the user config directory was protected, so `~/.local/share/oxgraft/memory`
(notes injected into every later session's prompt) and the checkpoint
repositories `/undo` restores could be granted. `Settings::for_current_user`
now protects Oxgraft's data and config directories in every platform location
and under every overriding variable (SPEC-0006 AC141). Test:
`oxgraft_data_and_config_directories_are_refused`.

## Review fix (iteration 315)

The never-writable home list missed common persistence locations
(`~/.config/systemd/user`, `~/.config/autostart`, `~/Library/LaunchAgents`,
`~/.zlogin`, `~/.npmrc`, PATH directories, `/etc` when run as root, other
users' homes). Instead of a longer denylist, under the home directory only
plain paths may be granted now (no hidden component, no `~/Library` or
`~/AppData`); every `PATH` directory and anything holding one, system
directories (`/etc`, `/usr`, `/lib*`, `/opt/homebrew`, cron spools, ...) and
other users' homes are refused (SPEC-0006 AC142). This drops the most common
use, `~/.cache/<tool>`: a cache later installs trust is a code-run location
too, so it stays refused (fail closed). Test:
`persistence_and_code_run_locations_are_refused`.

## Review fix (iteration 316)

Only the top-level check folded macOS's `/System/Volumes/Data` and `/private`
firmlink prefixes, so `/System/Volumes/Data/Users/me` passed the home,
workspace and protected checks (inferred, not run on macOS). Every comparison
now folds both prefixes on all of its operands (SPEC-0006 AC143). Test:
`macos_firmlink_forms_are_checked_like_the_plain_ones` (synthetic paths).

## Review fix (iteration 317)

The re-run went through the loop guard as a fourth identical call, so after
"no", "no", a "yes" to the third attempt was blocked while the result said
the user had allowed it. The re-run now skips the loop guard (it is the call
just counted) and every other check still runs (SPEC-0006 AC144). Test:
`the_loop_guard_never_blocks_the_rerun`.

## Review fix (iteration 318)

An "always for this session" answer was stored before the re-run's own
checks, so declining the command at its approval prompt (or a hook or rule
blocking it) still left the grant for every later `bash` call. The grant is
now kept only when the re-run runs, and a refused re-run's result says
nothing was kept (SPEC-0006 AC145). Test:
`a_session_grant_is_kept_only_when_the_rerun_runs`.

## Review fix (iteration 319)

Policy refusals put the bare reported path in `expansion`, and the call's id
got its own `allow` and then an expansion `deny` (and the re-run's checks a
third resolution), so consumers pairing events by id saw contradictory
decisions. Refusals now use the `write <path>` / `network <host>` form;
expansion decisions use `<call id>:expansion-<n>` and the re-run's checks
`<call id>:rerun`, so one id gets one `approval_resolved` (SPEC-0006 AC146;
protocol unchanged, documented in docs/headless.md). Test:
`one_approval_id_gets_one_resolution`.

## Review fix (iteration 320)

Three claims had no test: at most four refused entries are looked at, a
subagent's call is never offered an expansion, and a host grant reaches the
egress proxy on the re-run. Tests now cover each (SPEC-0006 AC131, AC134,
AC147): `pick_offers_the_first_acceptable_entry` (the cap),
`subagents_are_never_offered_an_expansion` (a writing subagent's refusal
reaches it unannotated; fails without the `depth`/`writer` gate), and
`a_host_grant_reaches_the_proxy_on_the_rerun` (the re-run's confinement
proxies exactly that host; the next command's doesn't). The host test checks
the confinement handed to `bash`, not a real proxy connection (no network
here).

## Review fix (iteration 325)

The walk of AC140 found another repository only by an entry named `.git`, so
a directory holding a bare repository (`proj.git` with `HEAD`, `objects`,
`refs`, `hooks`, `config`) was offered, and so were its `hooks` and `config`
directly; a hook or `core.fsmonitor` planted there runs unconfined the next
time git is used in it. A git directory is now recognised by its content (a
`HEAD` file beside `objects/`, `refs/`, `commondir`, `gitdir` or `config`;
wider than git's own test, failing closed), and it, anything holding it and
anything inside it are refused (SPEC-0006 AC150). Test:
`a_git_directory_is_refused_whatever_its_name`.

## Review fix (iteration 326)

A re-run whose sandbox couldn't be set up (bwrap can't make its read-only
placeholders in a directory the user can't write to) counted as having run,
so "always" kept the grant, the result said "Result of the re-run", and every
later `bash` call of the session failed. `bash` now reports a setup failure
with its own error kind, `sandbox_unavailable` (ADR 0015 amendment); the
re-run then keeps nothing and says the command did not run. Paths the user
can't write to outside the sandbox are refused before asking (a file created
and removed in a directory, a file opened for appending) (SPEC-0006 AC151).
Tests: `a_rerun_whose_sandbox_cant_be_set_up_keeps_nothing`,
`a_path_the_user_cant_write_is_never_offered` (the permission case runs only
as an ordinary user: root writes anyway).

## Review fix (iteration 327)

Editing the command at the re-run's approval prompt ran the edited command
through the whole call path again, so when the sandbox refused it a second,
nested expansion was offered under the same call (`<id>:rerun:expansion-1`);
an "always" there was kept while the outer note said "nothing was kept". The
re-run now marks the call: a command edited there runs as a new call without
the expansion and is never offered one, and the note says it was edited at
the re-run's prompt and that nothing was kept (SPEC-0006 AC152). Test:
`an_edit_at_the_reruns_prompt_opens_no_second_expansion`.

## Review fix (iteration 328)

AC142's refusals missed persistence locations outside `$HOME`: WSL's Windows
profile (`/mnt/c/Users/<me>`: the Startup folder, Git for Windows'
`.gitconfig`, PowerShell profiles; and other users' profiles),
`/run/user/<uid>` (runtime systemd user units), and, where `/home` is a link
to `/var/home` (Fedora Silverblue), other users' homes. These are now
refused as classes rather than as files: everything under
`/mnt/<letter>/Users`, Windows' system directories and drive roots, `/run`,
`/var/run` and `$XDG_RUNTIME_DIR`, `/var/home/*`, the directories holding homes
(each also as it resolves), and every other account's home from
`/etc/passwd` as it resolves (SPEC-0006 AC153). Test:
`persistence_locations_outside_home_are_refused`; synthetic paths, not run
on a real WSL machine.

## Review fix (iteration 329)

A `finish_checklist` file chosen in the user config outside the config
directory (say `~/notes/review.md`) wasn't protected, so a grant on its
directory let a sandboxed command rewrite the checklist that every later
session sends as a user message. The CLI now protects the file and its
directory like the config directory (SPEC-0006 AC154). Test:
`the_finish_checklist_file_and_its_directory_are_protected`.

## Review fix (iteration 330)

A session grant was walked for protected names only when offered, and the
sandbox keeps protected names read-only only at the top of each writable
root, so a repository cloned or moved into the granted directory later (or
while the prompt was open) had writable hooks for the rest of the session.
The grant is now checked again from the start when the prompt closes
(refused by `guard` if it no longer passes) and before every later `bash`
call (dropped with a warning and a note) (SPEC-0006 AC155). We kept the
check in core rather than re-protecting nested names in the sandbox, as in
ADR 0015's amendment; a change made while a command runs is still that
command's to race. Tests: `a_grant_is_checked_again_when_the_prompt_closes`,
`a_session_grant_is_dropped_when_a_repository_appears_in_it`.

## Review fix (iteration 338)

The git-directory test required `HEAD` to be a regular file, so a bare
repository whose `HEAD` is a symlink (`HEAD -> refs/heads/main`, still
accepted by git) was not recognised and a grant on its `hooks/` or `config`
could be offered. A symlinked `HEAD` now counts, without following it
(SPEC-0006 AC156). Test: `a_git_directory_with_a_symlinked_head_is_refused`.

## Review fix (iteration 339)

Only the `oxgraft` subdirectory of `$XDG_CONFIG_HOME` / `$XDG_DATA_HOME` was
protected, so with them set outside home (or to non-hidden directories) a
grant could make `git/config` (`core.fsmonitor`, `core.pager`),
`systemd/user` units or `autostart` entries writable, which run unconfined.
The XDG config, data and state directories are now protected whole, with
anything holding them (SPEC-0006 AC157). Test:
`xdg_base_directories_are_protected_whole`.

## Review fix (iteration 348)

`$XDG_CACHE_HOME` set outside home was not protected, though other programs
run code kept there unconfined (pre-commit's hook environments under
`$XDG_CACHE_HOME/pre-commit`). It is now protected whole like the config,
data and state directories, with anything holding it (SPEC-0006 AC158).
Test: `an_outside_home_cache_directory_is_protected_whole`.

Review fix (iteration 509, review 508 M1): 501 dropped placeholders for
missing protected names under every extra writable path, so a command could
create `<grant>/.git/hooks/*`, `<grant>/AGENTS.md` or
`<grant>/.oxgraft/config.toml` at the top of an expansion grant, contrary to
this module's docs. Only the session's scratchpad (which the binary now
names to the sandbox) is exempt; expansion grants are protected as before
501, missing names included, so the result no longer depends on whether a
name exists yet (SPEC-0006 AC253). Test:
`sandbox::tests::an_expansion_keeps_its_protected_names_missing_or_not`.

Review fix (iteration 543, review 534 M5): c8d19b4 had moved the CLI
expansion test's payload from a hook to `.git/description` (a variable
still named `hook`). The approval layer refused hook writes by then, so
the sandbox's own refusal of another repository's hooks went untested.
The test writes `$d/pre-commit` again, with `d` set to the other
repository's `.git/hooks`, and the run approves rails with `--yes-risky`.
The sandbox has to stop the write, and the directory is never offered for
expansion. SPEC-0006 AC284. Test:
`a_directory_holding_another_repository_is_never_offered`.

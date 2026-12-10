---
id: GRAFT-0133
title: Keep .git and agent config read-only inside the sandboxed workspace
kind: adopt
status: trial
seam: sandbox
donor: codex
donor_version: rust-v0.174.0
license: Apache-2.0
origin: clean-room
strategy: workspace_write
opened: 2026-12-08
decided: ""
---

## Observation

Codex's workspace-write sandbox keeps top-level metadata paths (`.git`, `.agents`,
`.codex`, `.aws`) read-only under every writable root, and for a git worktree
follows the `.git` pointer file to the real gitdir. Linux mounts them back with
read-only bind mounts after the writable ones; macOS adds Seatbelt `deny
file-write*` subpath rules after the allows.
[permissions.rs#L51-L62](https://github.com/openai/codex/blob/rust-v0.174.0/codex-rs/protocol/src/permissions.rs#L51-L62),
[#L891-L894](https://github.com/openai/codex/blob/rust-v0.174.0/codex-rs/protocol/src/permissions.rs#L891-L894),
commit df8dd9a56bf389b6067e5f9cb05d3595981647c3.

## Why it matters

Our `workspace_write` bound the whole workspace writable. A sandboxed command
could write `.git/hooks/pre-commit`, `.oxgraft/config.toml` hooks, `.claude`
commands or `.mcp.json` servers: code that the user's next `git commit` or the
next Oxgraft run executes *outside* the sandbox. That turns "confined" into
"confined until later". It also let bash bypass the GRAFT-0040 approval gate,
which only covers the edit and write tools.

## Hypothesis

No sandboxed command can persist code that runs unconfined later, while
ordinary edits, builds, `git status` and `git diff` keep working. Measured by
unit tests on the generated mounts/profile and a real bwrap/Seatbelt test; no
task-pass regression expected on agentic-arena tasks (they don't commit).

## Implementation

`crates/oxgraft-tools/src/sandbox.rs` (strategy `workspace_write`, own code):

- `read_only_paths` lists, under each writable root, the GRAFT-0040 protected
  set plus `.codex` and `.aws`: `.git`, `.oxgraft`, `.agents`, `.claude`,
  `.codex`, `.gemini`, `.github/workflows`, `.aws`, `.mcp.json`, `AGENTS.md`,
  `CLAUDE.md`, `GEMINI.md`; canonicalized, so a symlink is protected at its
  target. A `.git` file is followed to its `gitdir:` and that gitdir's
  `commondir`. Only paths inside a writable root are kept.
- Linux: `--ro-bind-try` for each, after the writable binds.
- macOS: one `(deny file-write* (subpath …))` rule after the allows (this also
  stops the paths being created when they don't exist yet).
- `git commit` from sandboxed bash is refused by default (it writes `.git`).
  A path listed explicitly in the sandbox's `writable` list is not re-protected,
  so a future writable-paths setting can opt out; there is no config key for it
  today (see below).

Spec: SPEC-0006 AC10. Tests: `bwrap_keeps_git_and_agent_config_read_only`,
`protected_symlinks_are_canonicalized`, `worktree_gitdir_is_followed`,
`explicitly_writable_path_is_not_reprotected`,
`seatbelt_denies_protected_paths_after_allowing_the_workspace`,
`git_metadata_is_read_only_in_the_sandbox_when_available` (skipped when no OS
sandbox works).

Limits: on Linux a protected path that doesn't exist yet isn't mounted, so a
command could still create e.g. `.claude/` in a repo that has none (bwrap would
have to create a host mountpoint to cover it). The sandbox seam has no
per-profile writable list, so there is no `git commit` opt-out key yet.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

Unit tests only so far; the real-sandbox test needs bwrap with user namespaces
(or macOS).

Review fix (2026-12-08, iteration 210): bwrap's `--ro-bind-try` skipped
protected paths that didn't exist, so a sandboxed command could create
`.claude/`, `.oxgraft/config.toml`, `.mcp.json`, `AGENTS.md`,
`.github/workflows` or `.git`. bwrap can only mount over an existing path, and
any mount point it made inside the writable workspace bind would be created on
the host anyway, so Oxgraft now creates empty placeholders itself (a directory,
or an empty file for `.mcp.json`/`AGENTS.md`/`CLAUDE.md`/`GEMINI.md`; `.github`
too when missing), mounts every protected path with `--ro-bind` (no `-try`),
and removes the placeholders when the command ends (foreground) or is stopped
and forgotten (background, including a command moved to the background at its
timeout), only if still empty and no other sandboxed command
in the process holds them (a refcounted registry). A dangling symlink or a
non-directory parent (`.github` as a file) fails closed. Seatbelt already
denied creating missing paths (path rules, no mount points), so macOS needs no
placeholders. Tests: `missing_protected_paths_get_placeholders_that_are_removed_after`,
`unprotectable_paths_fail_closed`, and the real-sandbox test now also tries to
create `.claude`, `AGENTS.md` and `.github/workflows` and checks nothing is
left. Not run under bwrap (not installed where this was written): the bwrap
arguments are unit-tested only. Residual: while a sandboxed command runs, the
placeholders are visible in the workspace (e.g. `git status` shows an empty
`AGENTS.md`); a crash leaves them behind; a second Oxgraft process in the same
workspace doesn't share the registry, so one finishing can remove a placeholder
the other still has mounted. `git init` inside the sandbox in a workspace
without `.git` now fails (the empty `.git` is read-only), as the prompt note
already says. A protected path that is a symlink is protected at its target,
but the link itself can still be replaced (pre-existing).

Review fix (iteration 228, review S1): `rename()` refuses only a mount point,
so `mv .github x && mkdir -p .github/workflows && echo … >
.github/workflows/evil.yml` escaped the read-only `.github/workflows` (verified
with `unshare -m`). Now every directory between a writable root and a protected
path below it (`protected_ancestors`: `.github`, and the directories above the
target of a symlinked protected path) is protected too. bwrap binds each onto
itself, still writable, after the writable binds and before the read-only
mounts: a mount point can't be renamed, removed or renamed over (EBUSY), and
the files in it stay writable. Checked with `unshare -m` on Linux 6.18 using
the same mounts: `mv .github x`, `rmdir .github` and `mv -T d .github` fail,
while `.github/other.yml` and `.github/ISSUE/` can be created. Seatbelt adds a
`(literal ".../.github")` deny: that entry can't be renamed, removed or
created, while paths inside an existing `.github` stay writable. A missing
`.github` therefore can't be created on macOS (on Linux the placeholder exists
already), which also fixes the macOS failure of
`git_metadata_is_read_only_in_the_sandbox_when_available` (`mkdir -p
.github/workflows/x` created the missing `.github`). Seatbelt was not run here:
the profile is unit-tested and reasoned from its path rules. Residual: an
ancestor above a *nested* writable root inside the workspace (a `writable`
entry under the workspace) is not protected; a symlinked protected path's link
can still be replaced (as before).

Review fix (iteration 229, review S2): the placeholder reference count lived in
one process, so a second Oxgraft process in the same workspace could remove a
placeholder that the first one's running sandbox had mounted. On Linux 3.18 and
later, removing it detaches the mount in the other namespace, and the path
becomes creatable there (the reviewer checked this with `unshare -m`). Now
every guard takes a shared `flock` on `.oxgraft/placeholders.lock` before it
looks at any path and keeps it for its whole life. A placeholder is removed only
when the guard can take an exclusive lock without waiting, which means no guard
is alive in any process. Otherwise the placeholder is left empty. `ensure`
waits up to 10 s for a process that is removing placeholders, then refuses the
command (fail closed). The lock file is mode 0200 and sits in the read-only
`.oxgraft`, so a sandboxed command that isn't root can't open it and can't hold
the lock to stall Oxgraft. `.oxgraft/.gitignore` (`*`) is written as sessions
do. Why not simply never remove placeholders: that would permanently leave
empty `AGENTS.md`, `CLAUDE.md`, `GEMINI.md` and `.mcp.json` files, which
`git add -A` commits (and empty JSON is invalid), plus empty `.git`, `.claude`
and similar directories. Cost: `.oxgraft/placeholders.lock` stays in the
workspace, also under `--ephemeral`. When sessions overlap, the process that
created a placeholder can't remove it, and the others never took a reference
to it, so it stays until someone removes it by hand. flock is advisory and
local, so a workspace on NFS shared between machines is not covered. A
sandboxed command running as root may still open the lock file and stall later
commands for 10 s each (they are refused, never unconfined). Test:
`placeholders_stay_while_another_process_uses_them`.

Review fix (iteration 248, review S1 of iterations 222-245): protected names are
canonicalized, so for `CLAUDE.md -> AGENTS.md` (a common layout) or `.claude ->
cfg/claude` only the target was read-only; the link was an ordinary entry in the
writable workspace, and `rm CLAUDE.md && echo evil > CLAUDE.md` worked inside
bwrap (the reviewer reproduced it). `replaceable_links` now lists every symlink
on the way to a protected name whose directory is writable (not one inside a
protected path or outside the writable roots, nor an opted-out name). On macOS
each gets a Seatbelt `literal` deny, so the link can't be removed, renamed or
recreated. bubblewrap can't mount onto a symlink (it follows it), and the
workspace root holding the link must stay writable, so on Linux sandboxed
commands are refused (fail closed) with a message naming the link and the
remedy (a regular file; a `CLAUDE.md` can say `@AGENTS.md`). Cost: Linux users
with a symlinked `CLAUDE.md`, `.claude` or `.git` (the `repo` tool) lose
`workspace_write` until they change the layout or pick `sandbox = "none"`.
SPEC-0006 AC44. Tests: `symlinked_protected_names_are_refused_by_bwrap_when_available`,
`symlinked_protected_names_are_found_and_denied_by_seatbelt`,
`symlinked_claude_md_cannot_be_replaced_under_seatbelt` (macOS only).

Review fix (iteration 249, review C1 of iterations 222-245): only the process
that created a placeholder tracked it, so when two Oxgraft processes overlapped
(`chat` plus `run`, or the LSP server's long-lived guard) the creator left its
placeholders for "later" and nobody ever removed them: empty `AGENTS.md`,
`CLAUDE.md`, `.mcp.json` and directories stayed for good. Now each placeholder
is appended to `.oxgraft/placeholders` (one `O_APPEND` write, read-only inside
the sandbox) right after it is created, and any guard that drops while alone
(exclusive lock, so no guard in any process is alive) removes every recorded
placeholder that is still empty, children first, then rewrites the record. A
recorded path is removed only if it lies between one of that guard's writable
roots and a protected path, so a damaged record can't name anything else; a
user's own empty file is never recorded. The in-process reference count is
gone: the lock alone decides. A placeholder another process created at the
same moment (`AlreadyExists`) is now taken as existing instead of refusing the
command. Leftovers from a crash are cleaned up the same way. SPEC-0006 AC45.
Test: `placeholders_left_by_an_overlap_are_removed_later`.

Review fix (iteration 250, review M1 of iterations 222-245): the 0200 mode of
`.oxgraft/placeholders.lock` only stops a command that isn't root; run as root
(containers, CI) a sandboxed command could open and `flock` it, stalling later
sandboxed commands for 10 s each (refused, so a denial of service only) or
keeping placeholders from being removed. bubblewrap now mounts `/dev/null` over
the lock file, last, so inside the sandbox the path is not the real inode and
no lock taken there reaches Oxgraft's. Cheaper than moving the lock to the user
data dir, which would split the lock between processes with a different
`OXGRAFT_DATA_DIR` and break the S2 guarantee. Left: the same file reached
through another host mount of the workspace is not hidden. SPEC-0006 AC46.
Test: `sandboxed_commands_cannot_reach_the_placeholder_lock_when_available`
(checked failing first as root: the sandbox saw the real inode).

## Decision

Pending maintainer review.

## Review fix (iteration 277)

A tampered or committed `.oxgraft/placeholders` could delete a user's own
empty `GEMINI.md` or `.claude`: any recorded path that was a removal candidate
and empty was removed, contradicting AC45's "a file Oxgraft did not create is
never removed". Entries are now `DEV INO PATH`, taken right after the
placeholder is created, and a path is removed only while it still has that
device and inode; entries that don't match, or are in the older format, are
dropped without removing anything. SPEC-0006 AC71; test
`recorded_paths_are_removed_only_if_oxgraft_made_them`.

## Review fix (iteration 286)

The Linux sandbox could `connect()` to any unix socket on the host
(`--unshare-net` doesn't cover socket files and a read-only bind doesn't stop
`connect`): the D-Bus session bus (`systemd-run --user` runs anything outside
the sandbox), docker.sock, ssh and gpg agents. bubblewrap now loads a seccomp
filter (`--seccomp`, a hand-built classic BPF program in a memfd handed only
to that bubblewrap, no `unsafe`) that refuses `socket(AF_UNIX)` and datagram
`socketpair(AF_UNIX)` with `EACCES` and `io_uring_setup` and other ABIs' calls
with `ENOSYS`; stream and seqpacket pairs still work. Unknown architectures
(not x86_64, aarch64, riscv64) refuse the sandbox. The network forwarder
(GRAFT-0174) no longer opens a unix socket, so the filter covers it too.
macOS: a profile without network no longer has `(allow network* (local
unix))`, which also allowed DNS through mDNSResponder. The GRAFT-0147 prompt
note says local services are unreachable. Sandboxed commands start through
`Placeholders::spawn`. SPEC-0006 AC100; tests
`host_unix_sockets_are_unreachable_when_available` (failed first: it printed
`HOST-SERVICE`), `seccomp_program_is_well_formed`,
`seatbelt_without_network_allows_no_unix_sockets`,
`proxied_commands_cannot_reach_host_unix_sockets`.

## Review fix (iteration 303)

Review C4 of iterations 282-296: the seccomp filter refuses every
`socket(AF_UNIX)`, so a command's own sockets (one bound in the private
`/tmp`, Python multiprocessing's `forkserver`, the Linux default from 3.14)
failed with "Permission denied", which the bash hint and the model read as a
write problem, while the prompt only mentioned the host's sockets. The block
stays (a filter can't see paths, and host sockets live in `$HOME`, the
workspace and elsewhere under the read-only `/`, so hiding directories can't
be complete; see ADR 0013), but the refusal is now `EAFNOSUPPORT`, a failed
command's result gets a note naming the unix-socket refusal and pipes or the
`spawn` start method, and the prompt note says no unix socket can be used
(on Linux also with network). SPEC-0006 AC100, AC122; tests
`own_unix_sockets_are_refused_with_a_clear_error_when_available` (failed
first: errno 13), `sandbox_failures_get_a_hint`, the prompt assertion in
`agent_loop.rs`.

## Review fix (iteration 305)

Review M4 of iterations 282-296: `PASS_LOCK` only serialized sandboxed
spawns; while the seccomp memfd (and the forwarder's copy) had close-on-exec
cleared, a language server, MCP server or hook started on another thread
inherited them (a test that spawns `ls /proc/self/fd` in a loop beside 40
sandboxed commands saw the memfd every run). Without `unsafe` (`pre_exec`)
std can only hand a child its stdio, so the flag is never cleared any more:
bubblewrap is started by a trusted `/bin/sh` that opens each descriptor
read-only from `/proc/<pid>/fd` at a fixed number (3, 4) and `exec`s it;
`PASS_LOCK` is gone, and each open has its own file offset, so nothing else
can shift what bubblewrap reads. SPEC-0006 AC124; test
`concurrent_spawns_inherit_no_sandbox_descriptors` (failed first).

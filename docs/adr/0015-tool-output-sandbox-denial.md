---
status: accepted
date: 2026-12-08
---

# ADR 0015: Tool output can say what the sandbox refused

## Context

GRAFT-0178 (after Gemini CLI's sandbox expansion) offers the user to re-run a
sandboxed command with the sandbox widened by exactly the path or host it was
refused. Only the `bash` tool (in `oxgraft-tools`) sees what was refused: the
proxy's refused hosts and the command's stderr. Only core (`oxgraft-core`)
can ask the user, re-check the call and run it again with a wider sandbox,
and core must not depend on the tools crate. A note in the tool's text output
won't do: the text is the model's, and a command can print anything into it,
so core would be parsing model-controlled text to decide what to offer.

## Decision

- `ToolOutput` gains `sandbox_denial: Option<SandboxDenial>`, with
  `SandboxDenial { paths: Vec<String>, hosts: Vec<String> }`: what the tool
  observed the sandbox refuse. It is not shown to the model. `ok`, `error`
  and `failed` set it to `None`; tools that don't run commands never set it.
- It is a report, not a request: entries are unchecked (stderr is the
  command's own). Core validates each one (`oxgraft_core::sandbox_expansion`)
  and nothing is widened without a person's yes.
- The re-run's wider sandbox is a core-side wrapper of the profile's sandbox
  (`sandbox_expansion::Expanded`) that extends a `Restricted` confinement's
  `writable` and `allowed_hosts` (ADR 0013); no change to the sandbox seam.
- The event protocol gains an optional `expansion` field on
  `approval_requested` and `approval_resolved` (append-only; protocol 1).
- The `Approver` trait (core, not a seam) gains `approve_expansion` with a
  default that declines, so fixed answers (`--yes`) never approve.

## Consequences

- Struct literals of `ToolOutput` must name the new field or use `..`; all are
  in this repository and use the constructors or `..`.
- Custom shell-backed tools and MCP tools report no denial, so no expansion is
  offered for them; only the main agent's `bash` calls are.
- A command can make its stderr name any path or host and so choose what is
  offered. The checks refuse protected and over-broad paths and invalid
  hosts, and the prompt shows exactly what would be allowed; the person
  decides.

## Amendment (review fixes 313-319)

- Path checks are allowlist-shaped where that is clean, since a denylist of
  persistence locations kept missing some. Under the home directory only
  plain paths may be granted: every hidden component, `~/Library` and
  `~/AppData` are refused. Every `PATH` directory, system directories
  (`/etc`, `/usr`, `/lib*`, `/opt/homebrew`, cron spools, package
  databases), other users' homes, and Oxgraft's data and config directories
  in every platform location are refused, with anything holding them.
  Caches such as `~/.cache/pip` can no longer be granted: later installs
  trust them, so they are code-run locations too.
- The sandbox protects `.git` and the other protected names only at the top
  of each writable root, so a directory grant must not hold one anywhere
  below it: core walks it (no symlinks followed, at most 10,000 entries,
  unreadable directories refuse) and refuses on any match. We chose this
  over re-protecting nested names in the sandbox: it needs no change to the
  sandbox seam or to each backend, and it fails closed.
- Every comparison folds macOS's `/System/Volumes/Data` and `/private`
  firmlink prefixes.
- Expansion decisions use approval ids of their own
  (`<call id>:expansion-<n>`, the re-run's checks `<call id>:rerun`), so one
  id gets one `approval_resolved`; no event or field is renamed.

## Amendment (review fixes 325-330)

- `ToolErrorKind` gains `SandboxUnavailable` (`sandbox_unavailable`, a new
  value of the existing `error_kind` field; ADR 0010 allows new kinds):
  `bash` fails with it when the OS sandbox can't be set up, so core knows the
  command never ran and keeps no expansion for it. A path the user can't
  write to outside the sandbox is not offered at all.
- A grant is walked again when the expansion prompt closes and, for a
  session grant, before every later `bash` call; one that no longer passes
  is refused (`deny` by `guard`) or dropped with a warning. Git directories
  are recognised by content, not only by the `.git` name.

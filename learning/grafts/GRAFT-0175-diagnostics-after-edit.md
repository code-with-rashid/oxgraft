---
id: GRAFT-0175
title: Append a file's language-server errors to edit and write results
kind: adopt
status: trial
seam: tools
donor: opencode
donor_version: "v1.19.6 (feature removed in v2.4.6)"
license: MIT
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

opencode V1 fed language-server diagnostics back to the model after its edit
and write tools: the errors in the changed file were appended to the tool
result, so the model saw a broken type or a missing import on the turn it
made the change (see `learning/harnesses/opencode.md`, reviewed at v1.19.6).
opencode V2 dropped this: LSP config is accepted but ignored and no
diagnostics follow edits
([migrate-v1.mdx at v2.4.6](https://github.com/anomalyco/opencode/blob/v2.4.6/services/site/src/docs/content/migrate-v1.mdx#supported-fields-without-direct-native-equivalents)),
which our profile records as a limitation ("lost LSP feedback"). Claude Code
lists "LSP diagnostics after edits" among its tools
([tools-reference](https://code.claude.com/docs/en/tools-reference); closed
source, policy `reference`, docs only). ROADMAP backlog item 11 kept this
open after GRAFT-0165 added the on-demand `diagnostics` tool.

opencode is MIT (`adapt`), but no opencode code was read for this graft: it
is built from the behaviour described in docs and our review, on top of our
own GRAFT-0165 LSP client, so `origin: clean-room`.

## Why it matters

GRAFT-0165's `diagnostics` tool only helps when the model remembers to call
it (and, in `suggest` mode, when the user approves each call). Appending the
errors to the edit result puts them in front of the model at the moment it
can fix them, without an extra turn, an approval prompt, or a full build.
The cost must stay bounded: an edit must never fail or hang because a
language server is slow, broken or still indexing.

## Hypothesis

With rust-analyzer configured and `diagnostics_after_edit = true`, Rust eval
tasks are solved with fewer build/test `bash` calls and fewer turns spent on
compile errors, at equal pass rate, and the extra wall time per edit stays
under the bound (2 s by default). Measure: build/test calls and turns per
solved task, and median edit-call duration, with the option on vs off.

## Implementation

Opt-in config, no strategy: the CLI wraps the `edit` and `write` tools when
`diagnostics_after_edit = true` (user config or trusted workspace), so core
is untouched (SPEC-0002 AC70-AC74).

- `oxgraft-tools/src/lsp/mod.rs`: the servers moved into a shared `Lsp`
  (`Arc`), used by the `diagnostics` tool and by the new `diagnose_edits`
  wrapper, so there is one server per configured entry for both.
  `register_shared` returns it even when the tool isn't offered (an edit may
  create the workspace's first `.rs` file). `initialize` is split into
  send/await, so a server still starting when an edit's wait ends is kept
  and answers later edits; past its own `timeout_secs` it is stopped. Before
  each document update, messages already received are drained so a late
  result for an earlier version isn't taken for the new one.
- `Lsp::after_edit`: resolve the path, pick the server by extension, read
  the file, take the server lock with `try_lock` until the deadline (never
  queue behind a long `diagnostics` call), make sure the server is ready,
  send the text and collect diagnostics until the deadline. Any failure:
  `None`. Same confinement as the tool (the sandbox's shell confinement; fail
  closed: no sandbox, no server).
- `after_edit_note`: errors only (severity 1 or none), `[diagnostics after
  edit: N errors]` then AC40-format lines, at most 10 lines / ~2,000 chars.
- CLI (`main.rs`): wraps after the hashline wrappers (the note comes after
  the snapshot tag); off with a warning when a rule denies `diagnostics` by
  name or no servers are configured. `config.rs`: `diagnostics_after_edit`,
  `diagnostics_after_edit_ms` (default 2000, clamped 100-10000), ignored
  with a warning from an untrusted workspace. `oxgraft config` shows it.
- Tests: `lsp::tests::{errors_are_appended_after_edits,
  a_silent_server_does_not_delay_the_edit_past_the_bound,
  a_server_still_starting_is_kept_until_its_timeout,
  after_edit_note_lists_errors_only_and_is_capped}` and e2e
  `lsp_diagnostics_after_edits_when_enabled` (fixture server: error appended
  on write, nothing on a clean edit, nothing when off, composes with the
  hashline profile, a silent server returns at the bound, untrusted
  workspace can't enable it).

Differences from the donors: errors only (no warnings) and a hard wait bound
rather than waiting for the server; reports all errors in the file after the
edit, not only ones the edit introduced (no baseline diff).

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

Not yet evaluated: needs a real model and a language server installed in the
eval environment (e.g. rust-analyzer for the Rust tasks).

## Decision

Pending.

## Review fix (iteration 294)

The setup check only looked for a `Deny` on `diagnostics`, and only in the
first toolkit, so `diagnostics = ask` (or a deny a `/resume` adds) still
started language servers on every edit. Each wrapped edit now asks a gate
before checking (SPEC-0002 AC80): the CLI keeps a toolkit built like the
agent's current one (chat moves it with `/mode` and `/resume`) plus a
lowest-precedence `diagnostics` allow, since turning the setting on is consent
where no rule says otherwise. Only `Allow` runs; `Ask` or `Deny` skips
silently (an edit never prompts), and a warning says it is paused when the
starting policy doesn't allow it.

## Review fix (iteration 295)

Language servers are registered with the kill-all path shell commands use, so
a second Ctrl-C, SIGTERM or SIGHUP stops their process groups too (`exit` runs
no destructors; Unix, AC81). A server that fails to start or to answer
`initialize` is no longer respawned by every later edit; a successful
`diagnostics` call clears the mark (AC82).

## Review fix (iteration 308)

Language servers were keyed by config index only, so a writing subagent's
first edit could root the shared server in its worktree (removed afterwards),
or send worktree files to the workspace's server. The servers now belong to
the workspace they were registered for: calls from any other workspace (a
writer's worktree) get no diagnostics after edits and start no server
(SPEC-0003 AC73). Test: lsp `edits_in_another_workspace_get_no_diagnostics`.

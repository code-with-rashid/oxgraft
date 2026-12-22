---
id: GRAFT-0165
title: LSP diagnostics tool from user-configured language servers only
kind: adopt
status: trial
seam: tools
donor: oh-my-pi
donor_version: "v19.4.9"
license: MIT
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

oh-my-pi ships an `lsp` tool (diagnostics, definition, references, hover,
rename, code actions…) and keeps a clean diagnostics result as verification
evidence ([lsp.md](https://github.com/can1357/oh-my-pi/blob/v19.4.9/docs/tools/lsp.md)).
Servers are auto-enabled when the working directory has a root marker and the
binary exists, preferring project-local binaries (`node_modules/.bin`, venvs);
untrusted repositories can be told to ignore project LSP config, but only from
user config ([lsp-config.md](https://github.com/can1357/oh-my-pi/blob/v19.4.9/docs/lsp-config.md#ignoring-project-sources)).
Our profile lists the limitation: starting language servers runs project code,
and project-local binaries mean the repository chooses the program.

Oxgraft so far only syntax-checks `.json`/`.toml` after writes (GRAFT-0105);
type errors surface only through `verify_command` or a model-run build.

## Why it matters

A diagnostics call on one file is far cheaper than a full build and gives
exact positions, so the model can check an edit without guessing the project's
build command. The risk is the one we noted for the donor: a cloned repository
must not be able to make Oxgraft start a program of its choosing.

## Hypothesis

A `diagnostics` tool backed by user-configured servers lets the model verify
edits with fewer build/test commands per task, while keeping the safety
invariant that nothing in a workspace decides which program runs. Measure:
build/test `bash` calls per solved task on the Rust eval tasks with
rust-analyzer configured vs not, at equal pass rate.

## Implementation

Clean room (from the donor's docs and our review, no code read for this graft),
in `oxgraft-tools/src/lsp/`:

- `framing.rs`: dependency-free `Content-Length` framing; bounded body (16 MB),
  header line (1 KB) and header count; malformed frames are errors.
- `mod.rs`: `Diagnostics` tool. `initialize` → `initialized` → `didOpen`
  (`didChange` with the full text on later calls) → collect
  `publishDiagnostics` for the file until they settle (300 ms after the last)
  or the deadline (`timeout_secs`, default 30, max 120). Server requests are
  answered (`workspace/configuration` with nulls, registrations with null,
  others "method not found"). Output: summary line + `path:line:col severity
  message [code]`, sorted, ≤ 100 lines, messages one line of ≤ 200 chars, then
  the usual output cap.
- **Avoid the donor's limitation**: servers only from `[lsp_servers.<name>]`
  in the user config (`oxgraft-cli/src/config.rs` warns about and ignores a
  workspace's, trusted or not). `resolve_program` refuses relative paths,
  relative `PATH` entries, `PATH` entries inside the workspace and any program
  (or symlink target) inside the workspace, so no project-local binaries.
  Environment: the MCP allowlist (`mcp::server_env`) plus `env_vars`/`env`.
- **Sandbox**: the server gets the shell's confinement (`Sandbox::confinement`);
  under `workspace_write` it runs inside bubblewrap/Seatbelt via
  `sandbox::confined`, and if that fails the server is not started (fail
  closed). Rationale: the user chose the program, but it executes project code
  (build scripts, proc macros, tsconfig plugins), exactly what the sandbox
  profile exists to contain. Without a sandbox it runs like `bash` does.
- Lifecycle: one server per config entry, started on first use, kept for the
  session, restarted if it died or the confinement changed. Own process group
  on Unix (group SIGKILL), `taskkill /T` on Windows, then `wait()`: no
  zombies, no orphans. Writes go through a thread so a server that stops
  reading can't block a call past its deadline.
- Registered only when a configured extension occurs in the workspace (bounded
  scan of 20k entries honouring ignore files). `oxgraft doctor` shows the
  resolved program; `oxgraft config` lists `lsp_servers`.
- Approval: not added to the read-only allow list (it starts a program), so
  `suggest` asks unless the user adds a rule. Defaults unchanged.

SPEC-0002 AC40–AC44. Tests: `messages_round_trip`,
`headers_are_case_insensitive_and_others_ignored`,
`malformed_input_is_an_error`, `collects_diagnostics_over_json_rpc`,
`silent_servers_time_out_and_cancel_stops_waiting`,
`format_is_compact_sorted_and_capped`, `programs_inside_the_workspace_are_refused`,
`tool_appears_only_for_configured_file_types`, `unusable_calls_fail_with_a_reason`,
`stuck_servers_are_killed_with_their_children` (Unix), and the e2e
`lsp_diagnostics_from_user_configured_servers_only` (fake server
`oxgraft __lsp-fixture`; checks the server and its child are gone after the
run, the sandboxed profile runs it confined or refuses, and a trusted
workspace's own `lsp_servers` is ignored).

Not done: definition/references/hover/rename, write-through of edits to open
documents, diagnostics as automatic post-edit feedback, root-marker
auto-detection (deliberately: auto-detection is how a repo picks the binary).

## Evaluation

Offline tests only. Worth measuring: build/test commands per solved task on
Rust eval tasks with rust-analyzer configured vs not.

## Decision

Pending.

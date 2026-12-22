---
id: GRAFT-0166
title: Declarative shell-backed custom tools, trust-gated
kind: adopt
status: trial
seam: tools
donor: crush
donor_version: "v0.105.0"
license: FSL-1.1-MIT
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

Crush lets users and plugins declare custom tools in config (`tool add NAME
--param … --command …`): parameters reach the command as shell variables
(data, not code) and as JSON on stdin, a non-zero exit is an error, there is a
60 s timeout, and calls ask like MCP tools unless `--skip-permission` is set
([tool plugins](https://github.com/charmbracelet/crush/blob/v0.105.0/docs/plugins/03-tools.md),
[tool reference](https://github.com/charmbracelet/crush/blob/v0.105.0/docs/plugins/05-tool-reference.md)).
Its limitation: project plugins run unprompted at startup, and a plugin tool
can declare `--skip-permission` itself
([plugins](https://github.com/charmbracelet/crush/blob/v0.105.0/docs/plugins/01-index.md)).
Clean-room: docs only, no source opened.

In Oxgraft a recurring command (`make migrate DB=test`) could only be a
`bash` call the model has to spell right each time, or an MCP server someone
has to write.

## Why it matters

A named, typed tool with an `enum` is easier for the model to call correctly
than a free-form command line, and narrower: the model can only choose among
the values the user allowed. It must not become a way around the approval
chain, which is what Crush's `--skip-permission` and unprompted project
plugins are.

## Hypothesis

Declaring tools in config, validating calls against the declared schema and
running them as `bash` on the expanded command (so every rule, risk rail and
sandbox applies unchanged) gives typed shortcuts without any new path past
approval; gating workspace-declared tools on trust closes the "cloned repo
adds a tool" hole Crush has.

## Implementation

- `oxgraft-tools/src/custom.rs`: `ToolDef`/`ParamDef` (serde), `CustomTool`
  (validated template + schema), `compile` (built-in and repeated names
  refused with warnings), `quote` (POSIX and PowerShell).
- Parameters are **shell-quoted into the template**, not passed as
  environment variables, so the approval resource is byte for byte the
  command that runs and rules/risk rails see the values (with `"$db"` they
  could not). Quoting is only sound for unquoted placeholders, so templates
  with a placeholder inside quotes/backticks or touching a quote or another
  placeholder are refused at load. Free-text strings may not start with `-`
  (quoting keeps one word but can't stop it being an option) or contain
  control characters.
- `action()` is `bash` on the expanded command; invalid input gets an action
  named by the tool and `run` refuses it without running anything. `run`
  calls the `bash` tool's runner with the declared timeout and no background
  promotion. No `skip_permission` field exists (`deny_unknown_fields`).
- `oxgraft-cli`: `[[tools]]` in config; workspace entries only when trusted;
  scripts named by tool commands join the trust fingerprint; tools denied by
  name (`--deny-tool NAME`) are not offered; the `--yes` and terminal
  approvers read the risk from `action.tool` so rails apply to custom tools;
  `oxgraft config` lists loaded tools.
- Core unchanged.

SPEC-0005 AC14-AC19. Tests: `custom::tests::*` (schema, validation, quoting
and injection, hostile value runs as data, risk rails on the expanded
command, refused declarations, clashes, timeout/environment),
`trust::tests::a_custom_tool_script_is_fingerprinted`,
`custom_tools_run_as_quoted_shell_commands_and_need_trust` (e2e).

## Evaluation

Offline tests only. Worth measuring: wrong-command retries on tasks that
need a project-specific command, with and without a declared tool.

## Decision

Pending.

## Review fix (iteration 252)

The template parser knew only POSIX rules. In PowerShell `\` is literal, so
`echo \" {x} \"` put `{x}` inside an expandable string where a value `$(calc)`
(quoted as `'$(calc)'`, the quotes literal there) runs; and a placeholder in an
unquoted here-document body (`cat <<EOF\n{x}\nEOF`) expands `$(…)` in POSIX
shells. Templates are now parsed under both POSIX and PowerShell rules (backtick
escape, typographic quotes, `@"…"@`/`@'…'@` here-strings) and refused if
either finds a placeholder in quotes; a placeholder after `<<` (not `<<<`) is
refused too. SPEC-0005 AC40, test
`templates_unsafe_in_powershell_or_in_here_documents_are_refused`.
## Review fix (iteration 256)

Review 222 (C4): custom tools could take names core gives special meaning.
`recall` was then sent twice once an archive existed (providers reject
duplicate tool names) and intercepted by core; `remember` was silently
dropped with memory on; with those features off, the shell tool counted as
read-only (no checkpoint); `diagnostics` pushed out the LSP tool. Those names
are now reserved, as is the `mcp__` prefix (core treats such calls as MCP
calls), and a declaration using one is ignored with a warning. SPEC-0005
AC46; tests `core_handled_names_are_refused`,
`core_tool_names_are_reserved_for_custom_tools`.

## Review fix (iteration 257)

Review 222 (C5): the call is gated as `bash` on the expanded command, but an
"always" answer was keyed on the bare tool name, so approving `clean` with
`path=build` also approved `clean` with `path=src` for the rest of the
session. "Always" is now keyed on the expanded command with bash's
command-prefix rules (a quoted value gives no key, so "always" is a plain
yes), and the terminal prompt names that scope. SPEC-0003 AC46; test
`always_for_a_custom_tool_is_scoped_to_the_expanded_command`.

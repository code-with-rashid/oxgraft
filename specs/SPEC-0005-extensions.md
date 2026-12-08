---
id: SPEC-0005
title: Extensions - skills, hooks, MCP
status: implemented
grafts: [GRAFT-0017, GRAFT-0018, GRAFT-0019, GRAFT-0022, GRAFT-0043, GRAFT-0051, GRAFT-0062, GRAFT-0072, GRAFT-0079, GRAFT-0081, GRAFT-0093, GRAFT-0098]
---

# SPEC-0005: Extensions

## Goal

Reuse the ecosystems users already have (Agent Skills, MCP servers, hook
scripts) without letting a cloned repository run code unasked.

## Acceptance criteria

- **AC1** Skills in `.agents/skills` and `.claude/skills` (workspace, then home)
  are listed by name and description in the system prompt; the `skill` tool
  returns a skill's body; the first definition of a name wins.
- **AC2** Hooks run for `pre_tool`, `post_tool` and `session_end`, filtered by
  tool name, with a timeout. Exit 2 blocks (pre) or returns feedback (post);
  other failures are warnings only.
- **AC3** MCP servers from the user config start over stdio, with a clean
  environment (a fixed allowlist such as `PATH` and `HOME`, the variables named
  in `env_vars`, then `env`); their tools appear
  as `mcp__<server>__<tool>` (characters outside `[A-Za-z0-9_-]` become `_`;
  a name that was changed or cut to 64 characters gets a short hash of the
  original names appended, and a name already taken is refused with a
  warning); tool errors (`isError`) become tool errors; every
  request times out; a server that fails to start is a warning, not a fatal error.
- **AC4** Hooks and MCP servers defined by the workspace (`.oxgraft/config.toml`,
  `.mcp.json`) load only when the workspace is listed in the user config's
  `trusted_workspaces`; otherwise a warning explains how to enable them.
- **AC5** A `[[rules]]` entry may list `match` and `not_match` example
  resources. At load, every `match` example must match the rule's patterns and
  no `not_match` example may; otherwise the config is rejected with an error
  naming the rule and the example.
- **AC6** Hooks and `verify_command` run in the same shell as the `bash` tool
  (POSIX `sh`; on Windows Git Bash `sh` if found, else PowerShell), so a command
  that works for the model works in a hook.
- **AC7** An untrusted workspace cannot choose the profile: `profile` in its
  `.oxgraft/config.toml` is ignored with a warning, and its `profiles/*.toml`
  files are not used for name lookup (built-in profiles are), since a profile
  selects the approval policy. `--profile` and `OXGRAFT_PROFILE` still apply.
- **AC8** `user_prompt` hooks run before a task reaches the model (task in
  `OXGRAFT_PROMPT`): stdout is appended to the task as context, exit 2 stops the
  run with the hook's message. `stop` hooks run when the model wants to finish
  (reply in `OXGRAFT_FINAL_MESSAGE`): exit 2 sends stderr back to the model and
  the run continues, at most 3 times per run.
- **AC9** An MCP server may be given by `url` (Streamable HTTP) instead of
  `command`: messages are POSTed as JSON, replies may be JSON or SSE, the
  `Mcp-Session-Id` from the server is sent back on later requests, `headers`
  are added (with `${VAR}` from the environment). An HTTP 404 to a request that
  carried a session id drops the id and reinitializes once: `tools/list` is
  then retried, a tool call fails with "MCP session expired; reconnected, call
  again" and is not replayed. Setting both or neither of
  `command` and `url` is an error for that server.
- **AC10** `verify_command = "auto"` resolves, in trusted workspaces only, to
  the project's own quick check by marker file (Cargo.toml, go.mod, a
  package.json typecheck/check/lint script, Python project files); otherwise no
  verify command runs and a warning says why.
- **AC11** With `subagent_model` set, the `task` subagent runs on that model
  (and its provider); the main run is unaffected. Untrusted workspaces can't
  set it.
- **AC12** Hook feedback passed to the model is at most its last 20,000
  characters, with a note saying how much was left out.
- **AC13** `session_start` hooks run once, before the first task of a new
  session; their stdout is added to that task as context and exit 2 stops the
  run.
- **AC14** `[[tools]]` entries (name, description, `command` template with
  `{param}` placeholders, `[tools.params]` with `type` string, integer,
  number or boolean, optional `enum`, `description` and `default`, optional
  `timeout_secs`) become tools whose JSON schema lists the parameters,
  requires those without a default and forbids additional properties.
- **AC15** A call is validated against the declaration before anything runs:
  wrong types, values outside `enum`, missing required and unknown parameters
  are refused, as are free-text strings with control characters, over 4,096
  characters or starting with `-`. Each value is shell-quoted into the
  template so it is one literal word; templates with a placeholder inside
  quotes or backticks, touching a quote or another placeholder, naming an
  undeclared parameter, or not using a declared one are refused at load with
  a warning.
- **AC16** The approval action is `bash` on the expanded command, so `bash`
  rules, deny rules, risk rails and the `--yes` limits judge what will run;
  the approval request names the custom tool and shows the expanded command.
  A tool whose name the rules deny (`--deny-tool NAME`) is not offered.
- **AC17** A custom tool whose name is a built-in tool's (or `skill`, `task`, `tool_search`),
  or that repeats an earlier custom tool's name (case-insensitively), is
  ignored with a config warning naming the file.
- **AC18** Custom tools from a workspace's `.oxgraft/config.toml` load only
  when the workspace is trusted (otherwise a warning); files their commands
  name are part of the trust fingerprint.
- **AC19** A call runs with `bash` semantics: the same shell, sandbox,
  timeout (killed at it, not moved to the background), output cap and
  secret-free environment, and core masks secrets in its output. Custom
  tools are not offered to the read-only `task` subagent.
- **AC20** With `defer_mcp_tools = true` (off by default), MCP tool schemas are
  left out of model requests and a `tool_search` tool is offered instead; it
  matches query words against deferred tools' names and descriptions, and the
  best matches (up to 5) are listed with their schemas and sent with every
  later request of that run. A deferred tool already called in the session's
  history stays listed. Built-in tools are never deferred, and subagents are
  unaffected.

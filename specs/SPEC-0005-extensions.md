---
id: SPEC-0005
title: Extensions - skills, hooks, MCP
status: implemented
grafts: [GRAFT-0017, GRAFT-0018, GRAFT-0019, GRAFT-0022, GRAFT-0043, GRAFT-0051, GRAFT-0062, GRAFT-0072, GRAFT-0079, GRAFT-0081, GRAFT-0093, GRAFT-0098, GRAFT-0170, GRAFT-0194]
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
  other failures of a `pre_tool` hook block the call (fail closed, AC111);
  those of other hooks are warnings only.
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
- **AC10** (amended by AC195) `verify_command = "auto"` resolves, in trusted workspaces only, to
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
- **AC30** Memory (`memory = true`, off by default) offers a `remember` tool
  at the top level only. A note is at most 300 characters and a store holds
  at most 20; an over-long note is refused (not cut), a duplicate is refused,
  and a full store is refused with the current notes listed. Such a note is
  refused before the user is asked.
- **AC31** A note is saved as one line (whitespace collapsed); known secret
  values and common token shapes are masked before it is shown for approval
  or saved; a note with invisible or bidirectional-control characters is
  refused.
- **AC32** Notes are stored in the user data directory (`memory/` under
  `OXGRAFT_DATA_DIR` or the platform data dir), one file per workspace or one
  global file (`memory_scope = "global"`); a store that would be inside the
  workspace is refused and memory stays off.
- **AC33** `oxgraft memory list|forget <n>|clear` (with `--global` for the
  global store) lists, removes one, or removes every note; a store that cannot
  be parsed is never overwritten.
- **AC34** Every `remember` call needs the user's explicit yes: it is asked
  about with a risk note whatever the approval policy, mode or earlier
  "always" answers say (a deny still denies), and `--yes` (even with
  `--yes-risky`) declines it.
- **AC35** The tool result states exactly what was saved (number, scope and
  text), or starts with `Not saved` when nothing was written for any reason.
- **AC36** At the start of a new top-level session, saved notes are put in a
  labelled `<user_notes>` block before the task in the first user message
  (information from the user, not system instructions; the system prompt is
  unchanged). Notes saved during a session are shown from the next one; a
  resumed session gets no second copy; compaction keeps the block.
- **AC37** `memory` and `memory_scope` are ignored, with a warning, in an
  untrusted workspace's config; an unknown `memory_scope` is a config error.
- **AC40** A custom tool's template must be sound under both POSIX and
  PowerShell quoting rules, since which shell runs it is known only at run
  time: a placeholder inside a PowerShell string (`\"` opens one, typographic
  quotes are quotes, `@"…"@` and `@'…'@` are here-strings) is refused at load,
  as is a placeholder after a here-document operator (`<<`, `<<-`; not the
  `<<<` here-string), whose body would expand `$(…)` in the value.
- **AC45** Compaction, automatic or `/compact`, carries forward the
  `<user_notes>` block the session opened with, verbatim and exactly once,
  however often it runs; it does not re-read the store, so notes saved or
  removed during the session appear only from the next one.
- **AC46** Custom tools may also not take the names core handles itself or
  adds (`recall`, `remember`, `diagnostics`, besides those in AC17), nor a
  name starting with `mcp__`; such a declaration is ignored with a warning
  at config load.
- **AC47** A `pre_tool` hook that exits 0 may print a decision on stdout as a
  JSON object: `{"decision": "ask" | "deny" | "block" | "allow" | "approve",
  "reason": "…"}`, or the Claude Code shape `{"hookSpecificOutput":
  {"permissionDecision": …, "permissionDecisionReason": …}}`. `deny`/`block`
  blocks like exit 2 (the reason is the feedback); `allow`/`approve` changes
  nothing (the approval policy still decides); an unknown decision blocks
  (fail closed). Stdout that is not a JSON object naming a decision is
  ignored, as before; other hook events never read a decision (GRAFT-0184).
- **AC48** `ask` sends the call to the interactive approval prompt in every
  approval mode (`auto-edit` and `full-auto` included): allow rules, inert
  auto-allow, an earlier "always" answer and the edited-command shortcut are
  skipped. The prompt shows the hook's reason, escaped like every prompt, and
  offers no "always"; an "always" answer counts as yes and is not remembered.
  `approval_requested` carries `asked_by: "hook"`; the resolution is decided by
  `user`. Several hooks asking are shown together.
- **AC49** Only a person answers a hook's `ask`: headless runs, `--yes` and
  `--yes-risky` deny it (`approval_resolved` `deny` by `policy`) with the
  hook's reason in the tool result, and nothing runs. A writing subagent's
  question goes to the person answering the parent's prompts (denied without
  one); a read-only subagent, which never prompts, denies it. Custom and MCP
  tools are treated the same way.
- **AC50** A deny rule, and a later hook that blocks (exit 2, `deny`) or
  fails, still win over an `ask`, without a prompt.
- **AC51** (review fix 344, amends AC47) A pre_tool hook's stdout is read as
  bytes; bytes that are not UTF-8 are replaced, so a decision whose reason is
  in another encoding still counts. Stdout that is not exactly one JSON object
  but starts with `{` or mentions `"decision"` or `"permissionDecision"` (a
  log line before or after the object, a cut-off object) blocks the call
  (fail closed) with a message saying to print only the object on stdout.
  Plain text naming no decision is still ignored.
- **AC52** (review fix 344, amends AC47) When an object carries both the
  legacy `decision` and `hookSpecificOutput.permissionDecision`, the stricter
  one decides: unknown (blocks as a failure) > `deny`/`block` > `ask` >
  `allow`/`approve`, with that field's reason.
- **AC53** (review fix 346) A hook's stdout and stderr are waited for only
  until the hook's timeout runs out (at least a quarter second after it
  exits): a process it left in the background holding them open can't stall
  the run. A pre_tool hook whose output was still held open blocks the call
  (fail closed), saying to redirect the background command's output; other
  events go on with what was read.
- **AC54** (review fix 358, after SPEC-0003 AC102-AC103) On Unix a hook runs
  in its own process group. The whole group is killed when the hook times
  out, when it is interrupted, and after it exits if a process it left
  behind still held its stdout or stderr open when AC53's wait ran out (that
  process has overstayed the hook's timeout). A background command whose
  output the hook redirected (`daemon >/dev/null 2>&1 &`, as AC53's message
  advises) is the hook's to keep and is not stopped after an on-time exit:
  unlike a check, which only verifies, a hook (e.g. `session_start`) may
  start a service on purpose. As the group no longer gets the terminal's
  Ctrl-C, the run's interrupt flag is polled: an interrupt that comes while a
  hook runs stops it and its group, and the hook fails as interrupted (a
  `pre_tool` hook thereby blocks its call); a hook started after the
  interrupt (a `session_end` hook as the interrupted run ends) runs normally.
  A second Ctrl-C, which exits Oxgraft, stops running hooks' groups as it
  does checks'. On Windows the tree is ended with `taskkill /T` at a timeout
  or interrupt, while the shell still runs.
- **AC55** (review fix 359, amends AC53 and AC54) An interrupt that comes
  while a running hook's output is waited for after its shell exited (AC53)
  stops the wait and the hook's group promptly, and the hook fails as
  interrupted, instead of waiting out the hook's timeout.
- **AC56** (review fix 362, after SPEC-0003 AC107) A hook never waits on the
  terminal: its stdin is `/dev/null`, it gets `GIT_TERMINAL_PROMPT=0`, and on
  Unix where `setsid` is installed it runs in a session of its own with no
  controlling terminal, so a `stop` hook's `git push` that wants a passphrase
  fails at once instead of hanging stopped as a background job. Without
  `setsid` (macOS) such a hook is stopped until its timeout or an interrupt
  ends it.
- **AC57** (review fix 364, after SPEC-0003 AC109) A hook's sentinel is
  not a child of the hook's shell or command, so a hook that `exec`s a
  program reaping until no child is left (tini, a perl or python `wait`
  loop) ends when that program does, not at its timeout. Where `/bin/sh`
  doesn't exist (Termux), hooks still run, without a sentinel (SPEC-0003
  AC110), so a `pre_tool` hook doesn't block every call there.
- **AC58** (GRAFT-0194) Skill discovery opens a `SKILL.md` only if it is a
  regular file (through links), opens it non-blocking on Unix and checks the
  open handle again, so a named pipe, socket or device at `SKILL.md`, or a
  link to one, is skipped without blocking `doctor` or a session's start; the
  other skills still load, in the same order.
- **AC59** (GRAFT-0194) Discovery reads at most the first 64 KiB of a
  `SKILL.md`; a file whose frontmatter does not end within them is skipped.
  The `skill` tool loads a `SKILL.md` of at most 1 MiB that is still a
  regular file, and otherwise fails naming why.
- **AC60** (GRAFT-0194) Custom command and named-agent files are read only
  if they are regular files of at most 1 MiB, the same way; others are
  skipped.
- **AC61** (GRAFT-0194) Each file skipped under AC58-AC60 is named with
  its reason (folders without a `SKILL.md` and files without frontmatter are
  not skills and are not named): `oxgraft doctor` prints a `warn` line
  `skipped <path>: <reason>` under `skills`, `commands` or `agents`, and a
  session prints `oxgraft: warning: skill skipped: <path>: <reason>` at start.
- **AC62** (GRAFT-0203, iteration 491, amends AC20) With
  `defer_mcp_tools = true`, a catalog of at most 10 MCP tools whose schemas
  (serialized `name`, `description`, `input_schema`) total at most
  `defer_mcp_tools_eager_bytes` (default 8192) is sent whole from the first
  request, with no `tool_search`.
- **AC63** A larger catalog (more tools, or more bytes) is deferred behind
  `tool_search` as in AC20.
- **AC64** The choice is made once per session, at its first top-level
  request that has MCP tools, and saved with the session: later requests,
  resumes and forks send the same kind of tool list even if MCP servers
  connect, drop or change their tools. Selections never expire.
- **AC65** `defer_mcp_tools_eager_bytes = 0` always defers; the value is
  shown by `oxgraft config`.
- **AC66** With `defer_mcp_tools` off (the default) nothing is decided and
  every tool is sent, as before.
- **AC67** (GRAFT-0203 review fix C6, iteration 486, amends AC64) An eager
  session is re-checked against its current catalog at every top-level
  request; when the catalog no longer fits (more than 10 MCP tools, or more
  than `defer_mcp_tools_eager_bytes`), for example after a resume or fork
  with a larger server, it switches to deferring and records that in the
  session.
- **AC68** The switch happens at most once: a deferring session never turns
  eager again, and an eager session stays eager while its catalog fits or
  shrinks (servers dropping), so the tool list changes at most once.
- **AC69** (review fix C7, iteration 487) A session with no recorded choice
  (saved before AC64) whose history already has a `tool_search` call
  decides to defer, so `tool_search` stays listed and runs.
- **AC70** In an eager session a `tool_search` call fails with a message
  saying every MCP tool is already listed, not as an unknown tool.
- **AC71** (review fix, iteration 562, amends AC3) A stdio MCP server's
  output is read as raw lines: a line that is not UTF-8 (a stray Latin-1 log
  line) is skipped like any other line that isn't JSON, and the client keeps
  reading. Only end of output or a read error stops the reader; once it has
  stopped, calls still waiting and every later call fail at once ("MCP server
  stopped answering"), never after the call timeout.
- **AC72** (review fix, iteration 563, amends AC9) A server-sent-event reply
  from a Streamable HTTP server is split into events after normalising CRLF
  and CR line endings to LF: an empty line ends an event, several `data:`
  lines of one event are joined with `\n`, events without data are skipped,
  so a progress notification before the response no longer hides it.
- **AC73** (review fix, iteration 564, amends AC9) A Streamable HTTP reply is
  read up to an explicit 64 MiB limit (not ureq's silent 10 MB cap for
  `into_string`), so large results reach the model as over stdio (spilled to
  `.oxgraft/outputs/` when oversized); a reply over the limit fails with an
  error that names the limit.
- **AC74** (review fix, iteration 565, amends AC2) A hook's input, tool
  output, prompt or final message is passed in its environment variable cut
  by bytes on a char boundary (64 KiB; 16 KiB on Windows), under the OS
  limit for one environment string, so a large multi-byte tool input never
  keeps a hook from starting (which blocked every such pre_tool call). When a
  value is cut, `<VAR>_FILE` (`OXGRAFT_TOOL_INPUT_FILE`,
  `OXGRAFT_TOOL_OUTPUT_FILE`, `OXGRAFT_PROMPT_FILE`,
  `OXGRAFT_FINAL_MESSAGE_FILE`) names a private temporary file with the whole
  text, removed when the hook ends; if that file cannot be written the hook
  fails (a pre_tool call is blocked, fail closed).
- **AC75** (review fix, iteration 579; amended by AC195-AC196) In an untrusted workspace (where every
  hook and MCP server comes from the user config), a stdio MCP server and a
  hook start outside the workspace: in the user's home directory, or an
  empty directory in Oxgraft's data directory when the workspace contains the
  home directory (neither available: the session refuses to start, naming
  the reason). Their `PATH` loses relative entries and entries inside the
  workspace, an MCP server's `command` is resolved as a language server's
  (SPEC-0002 AC42: absolute, or a name on that `PATH`, never inside the
  workspace), and a hook gets the workspace in `OXGRAFT_WORKSPACE` (also set
  in a trusted workspace). A planted `<module>.py` that `python3 -m
  <module>` would import from the working directory never runs. In a trusted
  workspace both start in the workspace, as before. `verify_command` always
  runs in the workspace: it runs the project's own checks by design.
- **AC76** (review fix, iteration 607, amends AC75) In an untrusted
  workspace a hook or stdio MCP server from the user config starts in a
  private, empty directory made for the run (`0700`, under the system
  temporary directory or else Oxgraft's data directory, whichever is outside
  the workspace; removed when the run ends), never in the home directory
  and never in the workspace. One notice at start names those hooks and
  servers, mentions `OXGRAFT_WORKSPACE` and says how to opt in (AC78) or
  trust the workspace. When no such directory can be made outside the
  workspace (the workspace is `/`, or holds both candidates), those entries
  are skipped with a warning and the session starts anyway; it never fails
  because the workspace contains the home directory.
- **AC77** (review fix, iteration 608) In an untrusted workspace a stdio MCP
  server from the user config whose arguments hold a relative path (`.`,
  `..`, `./x`, `../x`, the same after a flag's `=`, or `x/y` whose first
  component exists in the workspace; never a flag, an absolute path, `~`, an
  `@scope/package` or a URL) is not started, with a message naming the
  argument and the ways out (an absolute path, AC78, or trusting the
  workspace), rather than being re-rooted elsewhere.
- **AC78** (review fix, iteration 609) `cwd = "workspace"` on a hook or an
  MCP server in the user config (the only accepted value) starts that entry
  in the workspace even when it is untrusted; the user accepts that the
  repository can then supply what it runs. Only the start directory changes:
  `PATH` is still filtered and the program still resolved as in AC75. The
  key is ignored, with a notice, in a workspace's `.oxgraft/config.toml` or
  `.mcp.json`. Trusted workspaces are unchanged.
- **AC111** (review fix, iteration 707, amends AC2) A `pre_tool` hook that
  fails in any way (exit code other than 0 and 2, timeout, interrupt, can't
  start, output held open, a decision that is not one JSON object or that
  names an unknown value) blocks the call; for every other event a failure
  is a warning. A JSON `null` for `decision` or `permissionDecision` (as
  Python's `json.dumps({"decision": None})` prints) names no decision, like
  a missing key: the other field, if any, decides, else the call goes on to
  the approval rules.
- **AC112** (review fix, iteration 701) A writing subagent's hooks (SPEC-0003
  AC62) start in the parent's workspace, never in the worktree (a hook with
  its own start directory, AC75-AC78, keeps it), with `PATH` entries inside
  the worktree removed and secret-looking environment variables hidden as for
  checks (SPEC-0003 AC107), so a hook script the subagent rewrote in its
  worktree is not what runs. The parent's own hooks keep the full
  environment. `OXGRAFT_WORKSPACE` is the parent's workspace for them too
  (AC122).
- **AC113** (review fix, iteration 701) When the configuration loads, the
  content (SHA-256) of each file a hook command runs is recorded if it lies
  in the workspace, the temporary directory or a writable path of the
  sandbox: the program when its word holds a path separator, and the script
  an interpreter (`sh`, `bash`, `python3`, `node`, `.`, `source`, …) runs as
  its first argument that is not an option, in each part of the command
  split at `;`, `&`, `|` and newlines, after `VAR=value` words and `env`,
  `exec`, `command`, `nohup`, `nice`, `time`; an interpreter given `-c`,
  `-e` or `-m` runs no file. A file absent then is recorded as absent (a
  script piped in too, AC127).
  Before each run, a hook whose recorded file changed, appeared or went away
  is not run: a `pre_tool` hook counts as failed (the call is blocked) and
  any other hook is skipped, each with a warning naming the file. What a
  program reads by itself (a `Makefile`, a script another sources) is not
  covered. How the command is read is amended by AC120-AC122 (on Windows,
  AC124-AC125) and AC127-AC132; which files lie inside, by AC126; a file
  changed while the hook runs, by AC123; a sandbox expansion, by AC133.
- **AC114** (review fix, iteration 702) `task`, `tool_search` and `recall`,
  which the agent runs itself, meet `pre_tool` hooks (block, fail closed,
  `ask` to a person as for other tools) and `post_tool` hooks like any tool.
  A deny rule naming one of them (`--deny-tool task`, a `[[rules]]` deny),
  judged by name, removes it from the tools offered and refuses a call to
  it as to an unknown tool (amended in iteration 729: there is no separate
  "denied" answer for them); `ask` and `allow` rules change nothing for them.
- **AC115** (review fix, iteration 704) `session_end` hooks run once, when
  the top-level run ends, never when a subagent's run does.
- **AC116** (review fix, iteration 705, amends AC31) A memory note holding a
  character the approval rails treat as hidden is refused: bidi controls,
  zero-width and other invisible format characters, Hangul fillers, U+180E,
  Unicode tags, U+2028/U+2029 and every variation selector (U+FE00..U+FE0F,
  U+E0100..U+E01EF), except one U+FE0E or U+FE0F right after a visible
  non-ASCII character (an emoji's presentation). Amended by AC118.
- **AC117** (review fix, iteration 706) A named agent's `tools` list (comma,
  flow `[…]` or block `- …` form) maps names without case, Claude Code's
  included (`Read`, `Grep`, `Glob`, `LS`, `Edit`, `MultiEdit`, `Write`,
  `Bash`, `Skill`), to Oxgraft's tools, writer tools included; a read-only
  subagent still gets only its read-only tools. An unknown name is left out
  with a warning at start. A list that maps to no tool gives the agent no
  tools, never all of them; only an agent with no `tools` key, or an empty
  or null one (AC119), gets every subagent tool.
- **AC118** (review fix, iteration 727, amends AC116 and GRAFT-0157's rail)
  Memory notes and the approval rails judge hidden characters by one rule,
  checked in both crates against the same test vector: controls other than
  tab, newline and CR, bidi controls, zero-width and other invisible format
  characters, Hangul fillers, U+180E, Unicode tags and every variation
  selector are hidden, except one U+FE0E or U+FE0F right after a visible
  non-ASCII character (not a selector or joiner) and a zero-width joiner
  between two visible non-ASCII characters (one presentation selector may
  come before it). A family emoji is a note; a run of selectors after an
  emoji (`😀` U+FE01 U+FE02 …) is hidden in a command too. Amended
  (review fix, iteration 752): the hidden set is every
  Default_Ignorable_Code_Point and every format (Cf) character of Unicode
  16.0, a hand-written range table that includes the unassigned code
  points of those ranges (U+034F, U+17B4, U+180B, U+1D173, U+FFF9, U+2065,
  U+E0200 and the like are hidden now), plus controls, U+2028 and U+2029;
  and a zero-width joiner is allowed only between two Extended_Pictographic
  characters (an approximate table of the emoji blocks), one presentation
  selector or skin tone may come before it. A joiner between letters
  (Cyrillic, Latin) or after a lone skin tone is hidden. No new
  dependency. Amended (review fix, iteration 772): a keycap (`1` U+FE0F U+20E3: an
  ASCII digit, `#` or `*`, then U+FE0F, then U+20E3) is not hidden; U+FE0F
  is allowed there only when U+20E3 follows. A second selector, U+FE0E in
  its place, or a keycap after any other character is still hidden. The
  shared test vector has these cases, and the two copies stay identical.
- **AC119** (review fix, iteration 728, amends AC117) Only a top-level
  `tools` key of the front matter counts (one under another key, indented,
  is not the agent's list). An empty or null value (`tools:` with nothing
  under it, `tools: null`, `tools: ~`) means every subagent tool, as Claude
  Code treats it; an explicit empty list (`tools: []`) still gives none.
  OpenCode's map form (`tools:` followed by indented `name: true|false`
  lines; a `*` in a name matches any text; later lines win) starts from
  every subagent tool and turns off those set to `false`; a value other
  than `true` or `false` turns that tool off with a warning (fail closed),
  and a name that is no subagent tool is ignored with a warning. How the
  block is read (comments, an unindented list, a block with no valid
  entry) is amended by AC134; quoted keys and flow maps by AC146; values
  that can't be read by AC147; a byte order mark and front matter that
  can't be read exactly by SPEC-0006 AC393 and AC394.
- **AC120** (review fix, iteration 730, amends AC113) A hook command is read
  as `sh` reads it: words split with quotes and escapes (`sh "./my hook.sh"`
  is one file); `$OXGRAFT_WORKSPACE` and `${OXGRAFT_WORKSPACE}` (quoted or
  not) expand to the workspace the hook gets, `~` and other variables to
  the values the hook inherits (an unset one to nothing), and `NAME=value`
  statements and `export` are followed; a leading `cd <dir>` (and `env -C`,
  `ruby -C`, `pwsh -WorkingDirectory`) moves where later relative paths are
  resolved (after `cd dir;`, `||` or a failed `&&` chain, both directories
  count; `( … )` keeps it inside); `if`/`then`/`do`/`else`/`{`/`!` and
  `case` patterns start commands; wrappers and their option values are
  skipped (`env`, `exec`, `command`, `builtin`, `nohup`, `setsid`, `nice -n
  N`, `time -p`, `timeout [-k D -s S] DURATION`, `xargs`, `sudo`, `doas`,
  `stdbuf`, `ionice`); an interpreter's options are read per interpreter
  (`sh -e`, `bash -o pipefail`, `bash --rcfile F` are not scripts and `F`
  is a file it runs; `python3 -W ignore`, `-X dev`; `ruby -I lib`; `node
  --require F`; `deno run`; `pwsh -File F`; an option it doesn't know is
  taken to maybe have a value, and that word is recorded too); `sh -c CMD`,
  `eval`, here-documents, `<<<` strings and command substitutions are read
  as commands; `sh < F` and a script piped in (`cat F | sh`) record `F`
  (amended by AC127 and AC129);
  `python3 -m a.b` records `a/__init__.py`, `a/b.py`, `a/b/__init__.py` and
  `a/b/__main__.py` where it starts. `-c`, `-e` and similar inline code
  record no file. Strict mode (AC136): a hook is run only if every
  construct in it is modelled. The list of modelled constructs is the one
  in this criterion and in AC127-AC131, narrowed by AC136-AC145.
- **AC121** (review fix, iteration 730) When a word that names a file a hook
  could run can't be read for sure (a command substitution, `$1`, a
  variable set by `read` or after `.`/`eval`, a glob, `~user`, a `cd` to an
  unknown place, a script from `xargs` input, `env -S`), the hook is named
  with the reason at start. Where the workspace is untrusted or shell
  commands run in an OS sandbox, the hook is also not run: a `pre_tool`
  hook blocks its call, others are skipped with a warning (fail closed).
  In a trusted workspace without a sandbox the warning is enough: there the
  user already lets the repository's own code run outside any sandbox (its
  hooks, `verify_command`), so the pin is defence in depth, not the
  boundary. Variables Oxgraft sets per call (`OXGRAFT_TOOL`,
  `OXGRAFT_TOOL_INPUT`, the `_FILE` ones, …) never name a workspace file
  and don't count. AC144 limits that.
  Strict mode (AC136): a hook is run only if every construct in it is
  modelled, so the reasons above are examples, not the whole list.
  Every construct the scan does not model is reported through one choke
  point. The list of modelled constructs is in AC136.
- **AC122** (review fix, iteration 730, amends AC75/AC112/AC113) A program
  given by bare name is looked up on the `PATH` the hook gets (relative
  entries from where it runs); every place it could be found up to the
  first that holds it is recorded when it lies in the workspace, the
  temporary directory or a writable path, present or absent, so a program
  added to a workspace `PATH` entry, or one changed there, is caught.
  `sh x.sh` and `. x.sh` also record `x.sh` on `PATH`. A writing subagent's
  hooks get the parent's workspace in `OXGRAFT_WORKSPACE` (where they start
  and where their files were recorded), not the worktree, so the parent's
  file runs, never the copy the subagent can rewrite.
- **AC123** (review fix, iteration 731, amends AC113) Just before a hook
  runs, each recorded file is checked and its state taken (device, inode,
  change and modify times and size of the file and of the name, device and
  inode of each directory above it); when the hook ends the state is taken
  again. A file written, replaced or renamed in between, even back to its
  recorded content, makes the hook count as failed with a message saying
  it may have run a changed file outside the sandbox (a `pre_tool` hook
  blocks its call; others warn). This reports a swap after the fact; it
  doesn't prevent one: the shell opens the file by path after the check, so
  a sandboxed command racing the hook can still get a different file run
  once. Not caught: a directory above the file swapped and put back (its
  inode returns), and, on kernels without fine-grained change times (Linux
  before 6.13 on most filesystems), a write within the same clock tick as
  the check. Running the checked bytes themselves (a private copy, or
  `/dev/fd/N`) would close the window but changes `$0`, which scripts use to
  find files next to them; that is left to a maintainer decision.
- **AC124** (iteration 740, amends AC120-AC121) On Windows, where hooks run
  in Git Bash, a word naming a file a hook could run (a program, a script, a
  file read on stdin) or a `cd` (`env -C`, …) target is read as Git Bash
  reads it, never joined onto the start directory when it starts with `/`
  or `\`: `/c` or `/c/rest` (one letter) is `C:\rest`; `C:\x`, `C:/x` and
  verbatim `\\?\C:\x` (a canonical workspace, so `$OXGRAFT_WORKSPACE/x.sh`)
  are `C:\x`; `//server/share/x`, `\\server\share\x` and
  `\\?\UNC\server\share\x` are `\\server\share\x`. Any other driveless root (`/usr`, `/opt`,
  `/tmp`, `/home`, `/x.sh`), which Git Bash puts under its own install
  directory, another `//` form (device paths such as `\\.\pipe`), and `C:x`
  (relative to that drive's current directory) can't be read: the hook is
  reported as AC121 says, and a later relative path after a `cd` to one of
  them too. Oxgraft does not ask Git Bash (`cygpath`) where its root is: it
  would run a program found on a `PATH` that may hold workspace entries
  before any pin is taken, and the answer depends on a mount table Oxgraft
  does not check; reporting fails closed. Elsewhere only a leading `/`
  makes a path absolute, as before.
- **AC125** (iteration 741, amends AC122) On Windows the `PATH` a hook gets
  (`;`-separated, with `"` quoting) is read as Git Bash shows it to the
  hook: `:`-separated, each `C:\x` entry as `/c/x` and a UNC one as
  `//server/share`, so `$PATH` and `PATH=/c/bin:$PATH` in the command
  split as `sh` splits them. Each `PATH` and `CDPATH` entry is then read as
  a word is by AC124. An entry holding a `:` that is not a drive's makes
  that `PATH` unknown; looking a program up past an entry that can't be read
  reports the hook (AC121), and a relative `cd` with such a `CDPATH` entry
  goes to an unknown directory.
- **AC126** (review-regress5, iteration 742; amends AC113 and AC122) A file
  a hook runs counts as inside the workspace, the temporary directory or a
  writable path (and is pinned) when a command that can write there could
  change what its path names: the path as written, from where the hook
  starts, with `.` and `..` taken as text, lies inside; or it does with its
  links resolved; or a link met on the way (the file itself, a directory
  above it, or a link a link points to) sits in a directory inside. So
  `sh ./tools/lint.sh` with `tools -> ../shared` is pinned, and a sandboxed
  command that replaces `tools` with a directory holding its own `lint.sh`
  gets the hook refused. The same rule decides which `PATH` entries a hook
  started outside the workspace keeps (a symlinked `node_modules/.bin` is
  removed) and which places a bare program is pinned in. It is the rule
  the sandbox applies to git config files (SPEC-0006). A `..` that steps
  up out of a directory inside a root also counts (AC141).
  Known gaps:
  - a hard link to a file inside, made before the session, is not seen as
    inside;
  - a bind mount, or another mount over a path, is not seen.

  Strict mode (AC136): a hook is run only if every construct in it is
  modelled. The list of modelled constructs is in AC136.
- **AC127** (iteration 742; amends AC120) A script piped into an
  interpreter from `cat` (`cat ./x.sh | sh`) is recorded whether or not it
  exists, so one absent at start is pinned as absent and refused once it
  appears.
- **AC128** (iteration 742; amends AC120) These are read as commands too:
  the code `trap` is given (`trap ./x EXIT`, `trap 'sh ./x' EXIT`; from
  where it was set and from where the shell may be when it ends), the
  command after `find`'s `-exec`, `-execdir`, `-ok` and `-okdir` (up to
  `;` or `{} +`; `-execdir`'s from an unknown directory), `coproc CMD` and
  `coproc NAME { … }`, and a `function NAME { … }` body. `find`'s `{}` is
  a file that can't be named: given to an interpreter as its script, run as
  the program, or given to a program that is neither an interpreter nor a
  data program (AC132), it makes the hook unreadable (AC121).
- **AC129** (iteration 742; amends AC120) A script an interpreter reads on
  stdin that is not a file can't be pinned and makes the hook unreadable:
  the output of any program but `cat FILE…` piped in (`echo ./x | sh`,
  `printf …`, `git show …`, a here-document or `-` through `cat`), another
  descriptor (`sh <&3`; a redirection of a descriptor other than 0, such
  as `3< F`, is not stdin), a descriptor path other than stdin's
  (`/dev/fd/3`, `/proc/…`), and a process substitution used as a script
  (`bash <(cat ./x)`, `source <(…)`), whose command is still read.
  `/dev/stdin` and `/dev/fd/0` as an interpreter's script mean its stdin
  (`sh /dev/stdin < ./x` records `./x`).
- **AC130** (iteration 742; amends AC120) An assignment (before a command,
  through `env`, `export` and the like, or alone) to a variable that makes
  a program load a file is read: `BASH_ENV`, `ENV` and `PYTHONSTARTUP`
  name one file, `LD_PRELOAD` (`:`- or space-separated), `LD_AUDIT` and
  `DYLD_INSERT_LIBRARIES` a list; each is recorded as a file the hook runs.
  `NODE_OPTIONS`, `NODE_PATH`, `PERL5OPT`, `PERL5LIB`, `PERLLIB`,
  `RUBYOPT`, `RUBYLIB`, `PYTHONPATH`, `PYTHONHOME`, `JAVA_TOOL_OPTIONS`,
  `_JAVA_OPTIONS`, `JDK_JAVA_OPTIONS`, `LD_LIBRARY_PATH`,
  `DYLD_LIBRARY_PATH`, `DYLD_FRAMEWORK_PATH`, `PROMPT_COMMAND`, `ZDOTDIR`
  and `GCONV_PATH` make it load code from options or directories that
  can't be pinned: any non-empty value makes the hook unreadable, as does a
  value of either kind that can't be read.
- **AC131** (iteration 742; amends AC120) More wrappers are skipped with
  their options: `flock [opts] FILE CMD` (and `flock FILE -c CMD`, whose
  text is a command), `strace`/`ltrace`, `chrt [opts] PRIO CMD` and
  `taskset [opts] MASK CMD` (with `-p`, no command), `fakeroot` (its `-l`
  and `--faked` files are recorded), `caffeinate`, macOS `arch -x86_64`
  (and `-arm64`, `-e VAR=value`), `script -c CMD` (Linux; the text is a
  command) and `script [opts] FILE CMD` (BSD), `busybox APPLET`, `watch`
  (its words joined are a command; with `-x`, a command as given) and
  `systemd-run` (from an unknown directory unless `-d` or
  `--working-directory`). `awk -f F` (and `gawk --file`, `-i`, `-E`), `sed
  -f F` and `jq -f F` record `F`; `gawk -l` and `jq -L` load code from a
  directory and are unreadable; their other words are data. An option a
  wrapper is not known to take stays unreadable (AC121).
- **AC132** (iteration 742; amends AC121) Where hooks are strict (an
  untrusted workspace, or commands that run in an OS sandbox), a hook is
  also not run when a program the scan doesn't know is given a path the
  agent can write (inside by AC126) that is not a directory: `uv run
  ./x.py`, `npx ./x.js`, `mytool --config=./x.toml`. Such a program may run
  what it is given outside the sandbox, as a wrapper does, and no list of
  wrappers is complete; refusing the unknown is the fail-closed choice.
  What counts as a path: a word (or the value after `=` of an option) with
  a `/` (also `\` on Windows) or a leading `./`, `../` or `.name`; a bare
  word with a script's or library's extension (`.sh`, `.py`, `.js`, `.ts`,
  `.rb`, `.pl`, `.php`, `.lua`, `.ps1`, `.so`, `.dll`, `.jar`, …); or a
  bare word naming a file where the command runs. Not a path: `.`, `..`, a
  Go-style `./...` pattern, a glob (the files a formatter formats), a URL,
  a scoped package name (`@org/pkg`), a variable Oxgraft sets per call,
  and a word whose value can't be read (`"$1"`). A directory is data: no
  program runs a directory as a script by itself. Known programs whose
  words are data end the check: files and text tools (`cat`, `grep`,
  `rg`, `ls`, `cp`, `mv`, `rm`, `git`, …) and formatters and linters
  (`rustfmt`, `gofmt`, `prettier`, `black`, `ruff`, `eslint`, `shfmt`,
  `shellcheck`, `mypy`, `tsc`, …), also after a runner (`npx prettier
  --write src/a.ts`, `uv run ruff check src/x.py`). A known interpreter
  among the words runs as one (`uv run python -m tools.check`, `npx tsx
  x.ts`): its script is recorded in every mode. A program named by path
  whose own file is pinned (`./hook.sh ./other.sh`) decides what it does
  with its words, as an interpreter's script does. So `cargo fmt --all`,
  `prettier --write .`, `ruff check .`, `npm test` and `make lint` still
  run. In a trusted workspace without a sandbox this check is off (AC121:
  the repository's own code runs unconfined there anyway). Not covered, as
  AC113 says: what a known program loads by itself (`prettier.config.js`,
  a `Makefile`, `build.rs`), and inline code (`python3 -c 'import x'`).
  Strict mode (AC136): a hook is run only if every construct in it is
  modelled. The list of modelled constructs is in AC136. After a runner,
  only the first plain word after it and its options may be the data
  program. A data program's options that run code it is given are read
  (AC139).
- **AC133** (iteration 745; amends GRAFT-0178's offer, SPEC-0006 AC130) The
  files hooks run that are not pinned (no writable place reached them when
  the configuration loaded), and paths given to programs the scan doesn't
  know, are kept. A sandbox expansion, once or for the session, whose
  writable path would reach one of them (by AC126) is not offered: it is
  refused by policy with a note naming the hook and the file, since with it
  the agent could rewrite what that hook runs outside the sandbox. Hooks
  not run at all (AC121) don't count. Pins are not taken again during a
  session.
- **AC134** (review-regress5, iteration 743; amends AC117 and AC119) In a
  named agent's front matter, the lines after a top-level `tools:` with no
  value are its block when they are indented, or start with `-` (a YAML
  list at the key's own indent: `tools:` then `- Read` lines), or are
  comments or blank. Comment and blank lines (and trailing ` # …`
  comments) are dropped before the form is chosen: all `- name` lines is a
  list; no `-` line is the map form (AC119). A block that mixes `- name`
  and map lines, a list naming no tool, a map with no `name: value` line,
  or lines after `tools: null` give the agent no tools, with a warning
  saying why (fail closed), never every tool. A block holding only
  comments is empty: every subagent tool, as AC119 says for `tools:`.
  Amended by AC146 and AC147.
- **AC135** (iteration 758; amends AC75 and SPEC-0002 AC42) In an
  untrusted workspace a stdio MCP server's `PATH` loses an entry inside the
  workspace by the rule of AC126, as a hook's does: the entry as written
  (`.` and `..` taken as text), the entry with its links resolved, or a
  link met on the way (`bin -> ../outside/bin` in the workspace, or a link
  outside that runs through one) lies in the workspace. So a symlinked
  `node_modules/.bin` is dropped, and a sandboxed command that replaces the
  link with a directory of its own can't choose the server's program. The
  same rule decides which `PATH` entries a language server's or MCP
  server's bare program name is looked up in, and whether the program found
  (or given as an absolute path) is inside the workspace and refused.
- **AC136** (review, iteration 760; amends AC120, AC121, AC126 and AC132)
  Strict mode is an allowlist: a hook is run only if every construct in it
  is modelled.
  Every construct the scan does not model goes through one choke point.
  Where hooks are strict, that choke point reports the hook as unreadable.
  In a trusted workspace without a sandbox it adds nothing. AC121's
  warnings still apply there.
  The list of modelled constructs:
  - simple commands, pipelines, lists (`;`, `&&`, `||`, `&`), `!`,
    subshells and `{ … }` groups;
  - `if`, `while`, `until`, `for` and `case`;
  - single and double quotes, and backslash escapes (`$'…'` and `$"…"`
    are not modelled, AC149);
  - redirections, here-documents and `<<<` strings;
  - expansion of variables the scan follows, including the default,
    alternative, length, substring, pattern and case forms of `${…}`;
  - unquoted expansions split on the default `IFS` and globbed (not after
    `set -f`);
  - `$(…)`, backticks, `<(…)` and `>(…)`, whose commands are read;
  - `~` and `~/…`;
  - assignments, `export`, `readonly`, `local` and `unset`;
  - `cd`, `pushd` and `popd` with a path;
  - the wrappers of AC120 and AC131, and interpreters with the options
    AC120 lists;
  - `set` with the options that change no expansion (`-e`, `-u`, `-x`,
    `-f`, `-o pipefail`, …);
  - `shopt` with the options that change no expansion (`nullglob`,
    `globstar`, `inherit_errexit`, …);
  - arithmetic as AC140 allows;
  - the programs AC132 calls known.

  These are not modelled:
  - `alias`, `shopt -s expand_aliases` and other `shopt`/`set -o` options;
  - function definitions and `trap`, whose code is still read (AC128);
  - brace expansion;
  - arrays (`a=(…)`, `a[i]=…`);
  - assigning `PS0`-`PS4`, `SHELLOPTS` or `BASHOPTS`;
  - `NAME+=v`;
  - `fc`, `compgen`, `complete`, `hash -p`, `enable -f` and `mapfile -C`;
  - `(` directly after words;
  - a word that expands to nothing where the program goes;
  - the forms of AC149-AC153: shell quoting that differs, variables the
    shell sets itself, `wait -p`, `{NAME}` redirections, here-document
    lines ending in `\`, `jobs -x`, quoted or expanded builtin names and
    expansions nested too deep.

  A variable expanded after `IFS` is set becomes unknown.

  These still run in strict mode (regression test in `hooks.rs`):
  - husky and lint-staged, `pre-commit run`, `just`, `make` and `go vet
    ./...`;
  - `cargo clippy`, `cargo fmt`, `npx eslint src/`, `npx @biomejs/biome
    check .` and `prettier --write .`;
  - `python -m pytest tests/`, `uv run`, `bun test`, `deno fmt` and `deno
    task`;
  - npm, pnpm and yarn scripts;
  - `jq … | xargs npx prettier` and `tsc -p tsconfig.json`;
  - `sh ./hook.sh`, `sh "$OXGRAFT_WORKSPACE/hook.sh"` and `cd
    "$OXGRAFT_WORKSPACE" && ./x.sh`.

  A hook that needs more stays runnable when its logic moves to a script
  file called as `sh ./script.sh`.
- **AC137** (review, iteration 760; amends AC120) Command substitutions
  are read as commands in these places:
  - inside `${…}`, in a default, alternative, pattern, offset or length;
  - inside `$((…))` and `$[…]`;
  - in an unquoted here-document's body.

  A `${` closes at its matching `}`, not the first one.
  A `$(` is not modelled when its body holds any of these:
  - a comment;
  - a here-document;
  - `case`;
  - a substitution nested inside quotes.
- **AC138** (review, iteration 760; amends AC120)
  - Assignments made by expansions (`${x=v}`, `${x:=v}`) are followed.
  - `read`, `mapfile`/`readarray`, `getopts`, `printf -v`, `eval`,
    `.`/`source` and `unset` make the variables they may set unknown.
  - `declare`/`typeset` with options does the same.
  - Names given to these builtins must be plain names, not subscripts.
  - Assignments before a special builtin (`:`, `.`, `eval`, `exec`,
    `export`, `readonly`, `set`, `shift`, `trap`, `unset`, …) make the
    variable unknown afterwards, since dash keeps them and bash doesn't.
  - Assignments before other commands, and through `env NAME=v`, reach the
    command's child code (`sh -c`) and are undone after it.
  - An `env` name that is not a valid variable name (`BASH_FUNC_x%%`) is
    unreadable.
  - An empty program or script word is unreadable. This covers `"$EMPTY"`
    and a variable that splits to nothing. It never passes silently.
- **AC139** (review, iteration 761; amends AC132) Options that make a
  known data program run code it is given are read. A path value is
  pinned as a file the hook runs. Any other value, or a directory, is not
  modelled.
  The options are:
  - `rg --pre` and `--hostname-bin`;
  - `ag --pager`;
  - `sort --compress-program`;
  - `zip -TT` and `--unzip-command`;
  - `prettier --plugin` and `--config`;
  - `eslint -c`, `--rulesdir`, `--plugin` and `-f`, except eslint's
    built-in formatters;
  - `rubocop -r`;
  - `pylint --load-plugins`, `--rcfile` and `--init-hook`;
  - `flake8 --config`;
  - `mypy --config-file`;
  - the config and plugin options of `markdownlint`, `cspell`, `dprint`,
    `ktlint`, `vale`, `actionlint` and `buf`.

  For `git`:
  - a `-c` or `--config-env` key outside a list that runs nothing
    (`color.*`, `user.name`, `log.*`, …) is not modelled;
  - so are `--exec-path`, `--git-dir`, `config` other than a read,
    `difftool`, `mergetool`, `bisect`, `submodule`, `filter-branch` and
    `rebase -x`/`--exec`.

  For awk and sed:
  - an awk program holding `system`, `getline`, `@` or a `|` other than
    `||` is not modelled;
  - a sed script with an `e` command or `s///e` flag, or one the scan
    can't parse, is not modelled unless `--sandbox` is given.

  The runners are `npx`, `pnpx`, `bunx`, `npm exec`, `pnpm`, `yarn`, `uv
  run`, `uvx`, `poetry`/`pdm`/`hatch`/`pipenv`/`rye`/`pixi`/`conda run`,
  `pipx run`, `bundle exec` and `mise exec`. After a runner:
  - only the first plain word after it and its known options may be the
    data program;
  - an option the runner is not known to take makes the program unknown;
  - a scoped package (`@biomejs/biome`) and a version (`prettier@3`) are
    reduced to the package's name.

  An exported path-like value is given to every program the hook runs, so
  it counts as a path given to a program the scan doesn't know (AC132).
  AC130's variables are excepted, as are `PATH`, `CDPATH`, `PWD`, `OLDPWD`,
  `HOME`, `IFS` and names ending in `DIR`.
- **AC140** (review, iteration 761; amends AC120) Arithmetic is modelled
  only on numbers, operators and variables that hold integers the scan
  knows.
  It applies to:
  - `$((…))` and `((…))`;
  - `let`;
  - the offset and length of `${x:o:l}`;
  - the operands of `[[ … -eq … ]]` and the like.

  bash evaluates a name's text as an expression, and a subscript in that
  text runs a command substitution. So arithmetic on anything else is not
  modelled. Variables set by arithmetic (`i=0; ((i++))`) stay known
  integers.

  These are not modelled either, for the same reason:
  - `[[ -v name ]]` and `test -v`;
  - `${x@P}` and the other `@` operators;
  - `declare -i` and `-n`;
  - `printf -v`;
  - `PS4`.
- **AC141** (review, iteration 762; amends AC126) A path counts as inside
  when, read as written, a `..` steps up from a directory that is inside a
  root but is not the root itself. A command that can write there can
  replace that directory with a link, and the `..` then lands anywhere.
  So `sh sub/../../outside/tools/h.sh` run from the workspace is pinned,
  and refused once `sub` is replaced.
  `ws/../x` does not count: the root itself can't be replaced from inside.
  `oxgraft-tools`' copy (`util::reaches`) follows the same rule, checked by
  a shared test vector.
- **AC142** (review, iteration 762; amends AC124) On Windows, a program
  named by path (`./tools/lint`) or found on `PATH` also pins the same
  name with `.exe`, `.com`, `.bat` and `.cmd` added. Git Bash runs one of
  those for the bare name when it is absent. The rule is a pure function,
  tested with the Windows flag on every platform.
- **AC143** (review, iteration 762; amends AC120 and AC132) A directory
  given to an interpreter as its script is not modelled:
  - `python3 pkg/` runs `pkg/__main__.py`;
  - `node dir` runs its `index.js`.

  Formatters and linters run from scoped packages (`npx @biomejs/biome`)
  are known by their package name.
- **AC144** (review, iteration 763; amends AC121) Some variables Oxgraft
  sets per call hold text the agent controls: `OXGRAFT_TOOL`,
  `OXGRAFT_TOOL_INPUT`, `OXGRAFT_TOOL_OUTPUT`, `OXGRAFT_PROMPT` and
  `OXGRAFT_FINAL_MESSAGE`. Not included are the `_FILE` paths and
  `OXGRAFT_HOOK_EVENT`.
  - Used as a file, a program or code, such a variable is unreadable.
  - Given to a program the scan doesn't know, it is not modelled, since
    the text could be an option or a path.
  - Known data programs, and the arguments of an interpreter's script, may
    take it.
- **AC145** (review, iteration 763; amends AC120) Where shells disagree,
  the stricter reading is used:
  - `\r` is a character of the word, not a blank (as dash reads it);
  - a `$'…'` holding an escaped quote is a lexer error;
  - `NAME+=v` is not modelled: an append in bash, a command named
    `NAME+=v` in dash;
  - assignments before special builtins are handled as AC138 says;
  - `~` after `NAME=` and after a `:` in an assignment expands, as bash
    does.
- **AC146** (review fix 12, iteration 771; amends AC119 and AC134) A
  quoted top-level key (`"tools":` or `'tools':`) is the agent's `tools`
  key as the bare one is; before, it was not seen and the agent got every
  subagent tool. OpenCode's flow map (`tools: {write: false, bash: false}`)
  is read as the block map of AC119 (every tool, those set to `false` off;
  `{}` turns nothing off). A flow list or map that starts on the lines
  below `tools:` is read as if it stood on the key's line.
- **AC147** (review fix 12, iteration 771; amends AC117 and AC134) A
  `tools` value that can't be read as a comma list, flow list, flow map or
  block gives the agent no tools, with a warning saying why (fail closed),
  never every tool: an unclosed `[` or `{`, a nested collection, a
  `name: value` pair outside a map, a block scalar (`|`, `>`), an anchor,
  alias or tag, an inline value with lines below it, a block list item
  that is not a name, and a `tools` key given more than once. Only no
  `tools` key, an empty or null value, or a value of only comments still
  means every subagent tool (AC119, AC134).
- **AC148** (review, iteration 774; amends AC120, AC121 and AC136) Hooks
  are read as `sh` only when an `sh` runs them. On Windows with no `sh`
  found (no `OXGRAFT_SHELL`, no `sh.exe` on `PATH`, no Git Bash in Program
  Files) hooks run through PowerShell, and then no hook is modelled: where
  hooks are strict every hook is refused, saying that hooks run through
  PowerShell here, that strict mode can only check sh hooks, and to install
  Git Bash or trust the workspace; elsewhere each hook gets a warning. The
  CLI finds the shell once and derives both the shell hooks run in and the
  language they are scanned as from it, so the two can't disagree.
- **AC149** (review-regress8, iteration 790; amends AC136 and AC145)
  Quoting that dash, bash and `bash --posix` read differently is not
  modelled (AC145's stricter reading is to refuse it):
  - a `'` inside a double-quoted `${…}` (`"${x:-'}"`): bash reads a quoted
    string, dash and `bash --posix` read text, so the `${` may close at
    different `}`s;
  - `$'…'` and `$"…"`: bash reads a quoted string, dash reads `$` and then
    one (`sh $'./x.sh'` runs `./x.sh` in bash and `$./x.sh` in dash).

  A `'` inside an unquoted `${…}` quotes in every shell and is still read.
- **AC150** (review-regress8, iteration 791; amends AC120 and AC138)
  Variables the shell sets itself are not taken from the environment
  Oxgraft gives the hook, and an expansion of one is not modelled: `_`,
  `OLDPWD`, `LINENO`, `PPID`, `SECONDS`, `RANDOM`, `SRANDOM`, `UID`,
  `EUID`, `GROUPS`, `HOSTNAME`, `HOSTTYPE`, `OSTYPE`, `MACHTYPE`, `SHLVL`,
  `SHELL`, `REPLY`, `OPTARG`, `OPTIND`, `OPTERR`, `MAPFILE`, `COPROC`,
  `COPROC_PID`, `DIRSTACK`, `FUNCNAME`, `PIPESTATUS`, `COLUMNS`, `LINES`,
  `SHELLOPTS`, `POSIXLY_CORRECT`, `PS1`-`PS4` and names starting with
  `BASH`, `EPOCH`, `COMP_`, `READLINE_` or `HIST`. Their value is unknown,
  and may be text the hook handled (`: ./x.sh; sh "$_"`, `cd sub; sh
  "$OLDPWD/x.sh"`, `[[ ./x.sh =~ .* ]]; sh $BASH_REMATCH`).
  `wait -p NAME` (or `wait` given an argument that can't be read, other
  than `$!`, `$$`, `$?` and `$#`) is not
  modelled and makes every variable unknown; `coproc NAME { …; }` makes
  `NAME` and `NAME_PID` unknown.
- **AC151** (review-regress8, iteration 792; amends AC136) Two forms bash
  lexes its own way are not modelled:
  - `{NAME}` written directly before a redirection operator (`exec
    {x}<./list`): bash opens a descriptor and stores its number in `NAME`
    (which becomes unknown), dash runs `{NAME}` as a word of the command;
  - a line of an unquoted here-document's body that ends in `\`: bash
    joins it with the next line before it compares it with the delimiter,
    so the body may end elsewhere. A quoted delimiter's body is read as
    before.
- **AC152** (review-regress8, iteration 793; amends AC136 and AC138)
  - `jobs -x` runs its command, and `complete` (`-C`) can run one; neither
    is modelled, nor is `jobs` given an argument that can't be read.
  - A builtin or reserved word named by a quoted or expanded word (`"eval"`,
    `\export`, `'cd'`, `"coproc"`, `x=eval; $x`) is not modelled: shells
    differ in whether it is still the builtin or the reserved word.
  - The empty script word of AC138 now covers interpreters too: `sh ""`,
    `sh "$NOPE"` and `. ""` are unreadable (bash looks the empty name up
    on `PATH`).
- **AC153** (review-regress8, iteration 794; amends AC137) `${…}`,
  `$((…))` and `$[…]` nested more than 32 deep are not read: the rest is
  not modelled ("nested too deep"), as commands nested too deep already
  are unreadable. Before, about 500 nested `${x:-` or 2000 nested `$((`
  overflowed the stack.
- **AC154** (review, iteration 795; amends AC120 and AC136) After `xargs
  -I R`, `-IR`, `-i[R]` or `--replace[=R]` (`R` is `{}` when not given), a
  word holding `R` is the text `xargs` reads from its input, never the file
  it spells: as the program, a script or code it is unreadable (`xargs -I{}
  sh {} < ./list`, `xargs -I{} sh -c '{}'`), and given to a program the
  scan doesn't know it is not modelled; a data program may take it
  (`xargs -I{} npx prettier --write {}`). A replace string that can't be
  read is unreadable.
- **AC155** (review, iteration 796; amends AC139; amended by AC162-AC166)
  `git` is modelled only as listed here; anything else is not modelled:
  - its own options `-c`/`--config-env` with AC139's keys, `-C <dir>`,
    `--namespace`, `--attr-source` and flags that run nothing (`-p`,
    `--no-pager`, `--literal-pathspecs`, …); `--exec-path`, `--git-dir`,
    `--work-tree`, `--bare` and any other option are not modelled;
  - a list of common built-in subcommands (`add`, `diff`, `status`,
    `commit`, `stash`, `rev-parse`, `log`, `grep`, `fetch`, `push`, …)
    that run nothing but what the hook gives them, what the repository's
    protected configuration and hooks name, and programs looked up on
    `PATH` (AC165). That configuration may itself name files the agent
    can write (husky v9's `core.hooksPath=.husky/_` stubs run the
    workspace's `.husky/pre-commit`; `filter.x.clean=./tools/clean.sh`
    runs on `git add`): those files are not pinned and such hooks are not
    refused, so this is a known gap, not a guarantee (AC166);
    any other (`git lfs` and other `git-<name>` programs from `PATH`,
    `difftool`, `submodule`, `bisect`, `receive-pack`) is not modelled;
  - in them, options that run a program are not modelled: `grep -O` (also
    in a cluster, `-nO./x`) and `--open-files-in-pager`; `--upload-pack`
    and `-u` for `ls-remote`, `fetch`, `pull` and `clone`;
    `--receive-pack` and `--exec` for `push`; `--exec` and `--remote` for
    `archive`; `--template` for `clone` and `init`; `clone -c`/`--config`
    outside AC139's keys; `rebase -x`/`--exec`; a merge strategy other than
    git's own (`-s`/`--strategy` for `merge`, `pull` and `rebase`,
    `--strategy` for `cherry-pick` and `revert`); a URL naming a remote
    helper (`x::y`, or a scheme other than `http`, `https`, `ftp`, `ftps`,
    `ssh` (and `git+ssh`), `git` and `file`). After these subcommands a
    word that can't be read, or words from `xargs` input, are not
    modelled either. `ssh` is
    looked up on `PATH` for the subcommands that reach a remote;
  - a `GIT_*` variable the hook sets (by assignment, `export` or `env`)
    other than author, committer, date and pathspec ones, and `EDITOR`,
    `VISUAL`, `PAGER` or `SSH_ASKPASS` set by the hook, are not modelled;
    so is `git` after a command that may set any variable (`read`, `.`);
  - the directories `git` runs in (where the command runs, or after `-C`)
    are kept. Where hooks are strict, one below the top of a root the
    agent can write (`git -C sub`, `cd sub && git status`) makes the hook
    unreadable: a `.git` the agent makes there (a `core.fsmonitor`, hooks)
    would be used, and only the one at a root's top is protected. One that
    can't be read is not modelled.
- **AC156** (review, iteration 797; amends AC132) A directory given to a
  program the scan doesn't know is no longer taken for data: where hooks
  are strict, one the agent can write makes the hook unreadable
  (`run-parts ./hooks`, `npx ./pkg`, `uv run ./pkg`, `go run ./cmd`,
  `make -C sub`), since the program may run what it holds. Programs that
  only collect tests or sources from a directory they would read anyway
  may take one: `pytest`, `py.test`, `jest`, `vitest`, `mocha`, and `go
  test`, `vet`, `build`, `list` and `fmt`, called directly or through a
  runner (`uv run pytest tests/`). An exported value naming a directory
  (AC139) is given to programs the scan doesn't know, so it counts too.
- **AC157** (review, iteration 798; amends AC132) The words given to a
  program the scan doesn't know are read as paths in more forms:
  - a short option's value glued on (`-s./x.sh`) when it is written as a
    path (a separator, a leading `.`, a script's extension);
  - a response file (`@./list`, `@list`), except a scoped package
    (`@org/pkg`) whose scope names nothing where the command runs;
  - a bare word (no separator) that names a file where the command runs,
    as before; a bare word naming a directory counts when it is an
    option's value (`make -C sub`) or given to `run-parts`.

  Any other bare word (`make lint`, `npm test` beside a `test/`
  directory, `mytool hook` before `hook` exists) is data, since a
  subcommand or target looks like that, but where hooks are strict each
  that the agent can write is pinned as not a file: if a file is there
  when the hook is about to run, it is refused. A directory made there
  later (a build's output) is still data, and is not checked again when
  the hook ends.
- **AC158** (review, iteration 799; amends AC122) After `unset PATH` (or
  `unset -v PATH`; not `unset -f`), dash and bash look a bare program up in
  the directory the command runs in, as with an empty `PATH`; the scan
  does the same, so the workspace's file is pinned (`unset PATH;
  faketool`). A hook that starts with no `PATH` still gets the shell's
  default, outside any workspace.
- **AC160** (iteration 777; after Pi v1.9.0) A stdio MCP server starts
  in its own process group (Unix), and stopping it (the session ends or
  the client is dropped) stops the whole group, or on Windows the whole
  process tree, so a wrapper's helpers (`npx` → `node`) don't outlive it;
  the group is also stopped by the second Ctrl-C, SIGTERM and SIGHUP, as
  a language server's is. On Unix a server that exits by itself is
  noticed within about half a second while the session runs, even when a
  helper still holds its output open, and the helpers left in its group
  are stopped.
- **AC161** (iteration 778; after Pi v1.9.0) An MCP tool with a
  top-level parameter whose name model APIs refuse (Anthropic and Bedrock
  accept `^[a-zA-Z0-9_.-]{1,64}$`; e.g. `$vectorSearch`, an empty name, a
  space, a non-ASCII letter, 65 characters) is not added, since sending
  its schema would make every request fail, not only its calls. Each
  such tool gets a warning naming it and the parameter (at most 80
  characters, escaped); `oxgraft doctor` reports it as a failure. The
  server's other tools are added as before.
- **AC162** (review, iteration 810; amends AC154 and AC155) Words
  `xargs` reads from its input come after `git`'s own words. Unless a
  modelled subcommand is written before them, they may be git's options
  or its subcommand (`xargs git < ./args` with `-c core.fsmonitor=./x
  status` in `./args`, `cat args | xargs git`, `xargs -a args git`, `xargs
  git -p`), so that is not modelled. Nor are input words after `config`,
  `remote` or a subcommand AC155 lists options that run a program for.
  Input words after another subcommand are allowed (`git ls-files -z |
  xargs -0 git add --`).
- **AC163** (review, iteration 811; amends AC155) git takes any unique
  prefix of a long option and short options in a cluster:
  - after a subcommand, a long option that is a prefix of one AC155 lists
    counts as that option (`grep --open=./x`, `ls-remote --upload=./x`,
    `fetch --upload-pa=./x`, `push --receive=./x`, `clone --templ=./t`,
    `rebase --ex=./x`). An ambiguous prefix, which git refuses, is not
    modelled either. `clone --conf`/`--co` is read as `--config`, with
    AC139's keys;
  - short options are read as a cluster up to the first letter that
    takes a value: `clone -u` (`-qnu./x`) runs a program and `clone -c`
    (`-nc KEY`) sets a key; `rebase -x` runs a program; `-s` names a merge
    strategy for `merge`, `pull` and `rebase`; `grep -O` opens a pager;
  - `fetch -u` is `--update-head-ok`, a flag, and `ls-remote` and `pull`
    have no `-u`: these are no longer refused.
- **AC164** (review, iteration 812; amends AC155) `git config` is read as
  git parses it: its options come before the first word that is not an
  option, and an option after that word is a value or a value pattern
  (`git config core.fsmonitor ./x --get` sets the key). It is modelled
  only when it reads: an option that reads (`--get…`, `--list`, `-l`)
  before that word, the subcommands `get` and `list`, or a single key
  with a section and no value (`git config user.email`, `git config
  --global core.hooksPath`). An option that writes (`--add`, `--unset`,
  `--edit`, …), `edit`, `set`, a word that can't be read, or words from
  `xargs` input are not modelled.
- **AC165** (review, iteration 813; amends AC155) git runs programs it
  looks up on `PATH` that the hook doesn't name: `gpg` or `ssh-keygen` to
  sign, `ssh`, credential helpers, editors and the programs its protected
  configuration names (`git-lfs` for a filter). Where hooks are strict, a
  `git` whose `PATH` holds a directory the agent can write (`PATH=./bin:$PATH
  git commit`, an empty or relative entry inside a root) makes the hook
  unreadable; a relative entry is read from where the command runs and
  where git runs (`-C`). A `PATH` that can't be read is not modelled.
  `remote` reaches a remote (`update`, `show`, `add -f`): `ssh` is looked
  up on `PATH` for it and a remote helper URL is not modelled, as for
  `fetch`.
- **AC166** (review, iteration 814; amends AC139 and AC155) The `-c` keys
  `core.quotepath`, `core.autocrlf` and `diff.mnemonicprefix` change only
  output or line endings and are modelled; so is `core.pager=cat`, which
  git takes as no pager (any other pager, or one from `--config-env`, is
  still not modelled). AC155's protected configuration may name files the
  agent can write: husky v9 sets `core.hooksPath=.husky/_`, whose stubs
  run the workspace's `.husky/pre-commit`, and a `filter.<name>.clean`
  such as `./tools/clean.sh` runs on `git add`. Strict mode does not pin
  those files or refuse such hooks; a `git` hook in a repository
  configured like this runs workspace code the agent may have changed.
- **AC167** (review, iteration 815; amends AC136) Reading a hook never
  panics: a multi-byte letter after an option's dash (`mytool -é`) and
  `xargs -I` with no replace string (`xargs -I`, `xargs -I <<EOF…`) are read
  like any other text, and every prefix of the odd commands the tests hold,
  with a multi-byte letter put in at any place, reads without a panic.
- **AC168** (review, iteration 816; amends AC122, AC136 and AC158) A
  command that may or may not run is read as such. In the branches of `if`
  and `case`, the body of `while`, `until` and `for`, after `&&` and `||`,
  in a pipeline (each member may run in a subshell, or the last in the
  shell with bash's `lastpipe`) and in a list run in the background, what a
  command sets holds inside that branch; afterwards a variable whose value
  differs between the ways through can't be read (`x=./a.sh; if false;
  then x=./b.sh; fi; sh $x`, `false && x=…`, `{ x=…; } | true`), and a
  `PATH` set or unset on one way only (`true || unset PATH`, `unset PATH |
  true`, `unset PATH & wait`) is looked up both ways, so each program it
  may find is pinned. A loop's body is read again from the state it may
  leave (a variable or the directory it changes is seen the next time
  round), up to 256 times in a command; beyond that the hook is not
  modelled. A variable set to `$!` (or `$$`, `$?`, `$#`) holds a number, so
  `wait $pid` after `pid=$!` is not `wait -p`; `wait` given other text that
  can't be read is refused saying it may be `-p`.
- **AC169** (review, iteration 817; amends AC136 and AC155) `HOME`,
  `XDG_CONFIG_HOME`, `XDG_DATA_HOME` and any other `XDG_*` variable that the
  hook sets (by assignment, `export`, `env`, `${…:=…}`) to anything other
  than the value it inherits are not modelled: git reads `.gitconfig` (a
  `core.fsmonitor` runs a program) and Python `usercustomize.py` below
  them (`HOME=. git status`, `HOME=. python3 ./x.py`).
- **AC170** (review, iteration 818; amends AC156 and AC157) The words a
  test collector may take as directories are only those after its own name:
  a runner's options before it are the runner's (`npx -p ./pkg jest`, `npx
  --package ./pkg jest`, `uv run --directory ./x pytest` are not data). The
  program a runner runs is no option's value (`pnpm -r test` beside a
  `test/` directory). The values of options known to name packages or test
  specs are data: `--filter`/`-F` for `pnpm` and `turbo`, `-w`/`--workspace`
  for `npm`, `-p`/`--package` for `cargo`, `--spec` for `cypress` (also
  glued, `--filter=web`). Options that change where scripts come from
  (`npm --prefix`, `yarn --cwd`, `pnpm --dir`, `-C`) still count as giving
  the directory.
- **AC171** (review, iteration 819; amends AC156) `.`, `./`, `..`, `../`
  and Go's `...` patterns (`./...`, `dir/...`) name a directory (the one the
  pattern starts in): given to a program the scan doesn't know that is not a
  test collector (AC156) they count as giving it that directory (`run-parts
  .`, `npx .`, `go run .`, `go generate ./...`); data programs and
  collectors (`prettier --write .`, `go test ./...`) take them as before.
- **AC172** (review, iteration 820; amends AC157) A name pinned as not a
  file that becomes a file while the hook runs is taken as the hook's own
  output (`go build -o app ./cmd/app`, `make tags`): its next run is not
  refused, and what the file holds when each run ends is what the next run
  checks, so a file changed between runs is refused. The check after a run
  looks at these names too. A file there before the hook made one is
  refused as before.
- **AC173** (review, iteration 821) Reading a hook takes bounded time and
  memory: a command with many open braces is read in linear time, a `cd`
  that may lead to more than 16 directories (or a list of directories or
  `PATH` values that grows past 16) leaves them unknown, and a value longer
  than 64 KiB can't be read.
- **AC174** (review fix, iteration 823; amends AC160) On Unix the exit
  watcher sees a stdio MCP server's exit without reaping it (`waitid`
  with `WNOWAIT`), stops what is left in its process group, and only
  then reaps it. While the exited server is unreaped its pid, and so its
  group id, stays taken, so the signal reaches only processes the server
  started, never an unrelated process given a reused id.
- **AC175** (review, iteration 830; amends AC131 and AC136) An unquoted
  `time` where a command starts, optionally followed by `-p` and `--`, is
  read as bash's reserved word, like `!`: what follows is a whole command
  (`time { …; }`, `time ( … )`, `time if …`), and its assignments are made
  in the shell (`x=./a.sh; time x=./b.sh; sh $x` runs `b.sh`). dash has no
  such word and runs a `time` program from `PATH` that takes the words
  after it as a command, so an assignment (`time HOME=. git status`, `time
  PATH=./bin:$PATH git status`, `time BASH_ENV=./a.sh bash -c true`) or an
  option other than `-p` (`time -f %e make`) after it is not modelled. A
  quoted or escaped `time` (`"time"`, `\time`), or one after a wrapper or
  an assignment (`command time`, `x=1 time`), is the `time` program, read
  as a wrapper. Every wrapper that is not a builtin (`env`, `nohup`,
  `time`, `timeout`, …) is looked up on `PATH` as any program is, so one
  the agent put on a `PATH` it can write is pinned.
- **AC176** (review, iteration 831; amends AC158 and AC168) A file run
  with `.` or `source` may set any `PATH` (a virtualenv's `activate` puts
  its `bin`, which the agent can write, first): a program looked up on
  `PATH` after it is not modelled (`. .venv/bin/activate && pytest`,
  `source .venv/bin/activate && pytest -q`, `. ./env.sh; faketool`), nor is
  `git`'s `PATH` (AC165). A program named by path, a builtin, a `PATH` set
  again after it, and a `.` in a subshell are read as before. `for PATH in
  …` leaves `PATH` unknown.
- **AC177** (review, iteration 832; amends AC128) A coprocess runs in a
  subshell: in `coproc CMD`, `coproc [NAME] { …; }` and `coproc [NAME] ( …
  )` what it assigns, exports and the directory it changes to are put back
  when it ends (`x=./a.sh; coproc { x=./b.sh; }; sh $x` runs `a.sh`).
  `NAME` (or `COPROC`) and `NAME_PID` can't be read. `coproc` with another
  compound command (`coproc while …`) is not modelled.
- **AC178** (review, iteration 833; amends AC130) More variables make a
  program load code from places the scan can't name, and are unreadable
  unless empty, a `.` or a bare directory name included:
  `PYTHONUSERBASE` (`PYTHONUSERBASE=. python3 ./x.py` imports
  `./lib/python3.N/site-packages/usercustomize.py`), `PYTHONPLATLIBDIR`,
  `PYTHONBREAKPOINT`, `PERL5DB`, `LUA_PATH`, `LUA_CPATH`, `LUA_INIT` and
  their versioned names (`LUA_PATH_5_4`), `TCLLIBPATH`, `CLASSPATH`,
  `R_PROFILE`, `R_PROFILE_USER`, `R_LIBS`, `R_LIBS_USER`, `R_ENVIRON`,
  `R_ENVIRON_USER`, `PHPRC`, `PHP_INI_SCAN_DIR`, `JULIA_LOAD_PATH`,
  `JULIA_DEPOT_PATH`, `ERL_LIBS`, `GEM_HOME`, `GEM_PATH` and
  `GIT_EXEC_PATH`. `PYTHONPATH`, `PYTHONHOME`, `NODE_OPTIONS`, `NODE_PATH`,
  `PERL5OPT`, `PERL5LIB`, `PERLLIB`, `RUBYOPT` and `RUBYLIB` already were,
  with no exception for `.`; `PYTHONSTARTUP` names a file, which is pinned.
- **AC179** (review, iteration 834; amends AC171) `golangci-lint run`,
  `staticcheck` and `govulncheck` collect Go packages: a directory or a
  `./...` pattern given to them is data, as for `go vet ./...`. `go run
  ./...` and `go generate ./...` are still refused, and so is `make -C sub
  lint`, since `-C` changes where the `Makefile` comes from. The
  configuration `golangci-lint` reads from the workspace may name a custom
  linter plugin, which is not pinned.
- **AC180** (review, iteration 835; amends AC173) Reading a hook takes time
  proportional to it: the files, names and reasons found are deduplicated
  with a set (4000 programs in nested loops), and past 1024 variables none
  is followed, so a join after a branch compares at most that many (16000
  `v{k}=1; if c; then v{k}=2; fi;`); such a hook is not modelled.
- **AC181** (review, iteration 836; amends AC163 and AC166) A unique
  prefix of `--strategy` for `merge`, `pull`, `rebase`, `cherry-pick` and
  `revert` (`--strat=x`) names the merge strategy, as `--strategy` does; a
  prefix git finds ambiguous it refuses itself. `-c safe.directory=*` with
  the glob unquoted is modelled: whatever the glob finds is a
  `safe.directory` key, which runs nothing.
- **AC182** (review, iteration 837; amends AC172) Only a name the command
  declares as what its program writes is taken as the hook's output when
  it becomes a file while the hook runs: the value of an output option
  (`-o`, `-O`, `--output`, `--out`, `--outfile`, `--out-file`,
  `--output-file`; `go build -o myapp ./cmd/app`, `--output=app`) or a
  `make` target (`make tags`). Any other name pinned as not a file that
  becomes a file while the hook runs (the agent may have written it for
  the program to run) is reported when the hook ends, as a file changed
  during the run is (AC123), and the hook is refused while the file is
  there. Programs that other programs start through a `PATH` entry the
  agent can write (`PATH="$OXGRAFT_WORKSPACE/node_modules/.bin:$PATH" make
  lint`, where make runs `eslint`) are a known gap: strict mode pins what
  the hook's shell runs, and checks only `git` for this (AC165).
- **AC183** (review, iteration 850; amends AC175) `time` or `coproc`
  followed by `(` and `)` (`time()`, `time ( )`, `coproc()`) defines a
  function in dash, which a later `time` or `coproc` runs (`x=./a.sh;
  time() { sh $x; }; x=./b.sh; time` runs `b.sh`); bash refuses it. It is
  not modelled, as any function is (AC136). `time ( … )` with a command
  inside is a subshell, as before.
- **AC184** (review, iteration 851; amends AC175) After an unquoted `time`
  bash runs a builtin in the shell, while dash (and `bash --posix` given
  `time -p`) runs a `time` program, so nothing changes in the shell
  (`PATH="$OXGRAFT_WORKSPACE/bin:$PATH"; time export PATH=/usr/bin:/bin;
  mytool` runs the workspace's `mytool` under dash). A builtin that changes
  the shell's state after `time` (`export`, `readonly`, `unset`, `set`,
  `cd`, `eval`, `.`, `source`, `shift`, `hash`, `umask`, `read`,
  `getopts`, `exec`, `alias`, `unalias`, `trap`, `local`, `declare`,
  `typeset`, `pushd`, `popd`, `shopt`, `let`, `mapfile`, `readarray`,
  `enable`, `wait`, `ulimit`, `command`, `builtin`, `printf -v`) is not
  modelled; `time` before a program or pipeline (`time make lint`, `time -p
  npm test`) is read as before.
- **AC185** (review, iteration 852; amends AC176) A file run with `.` or
  `source` in the hook's shell may define a function by any name (`sh`,
  `echo`), change directory, set traps or export variables that make
  programs load code (`BASH_ENV`, `PYTHONPATH`), none of which the scan
  sees: no command after it in that shell is modelled, whether it names a
  program by path or is a builtin (`. ./a.sh; /bin/sh ./h.sh` with `a.sh`
  doing `cd sub`; `. ./a.sh; PATH=/usr/bin:/bin; bash -c true` with
  `a.sh` exporting `BASH_ENV`). A `.` in a subshell (`( . ./a.sh )`, `$(…)`)
  and assignments after it are read as before. A shell the command starts
  (`sh -c CODE`, a here-document or `<<<` text fed to `sh`, `flock -c`,
  `watch`) runs apart: what its code sets is not kept (`x=./a.sh; sh -c
  'x=./b.sh'; sh $x` runs `a.sh`); and when `BASH_ENV` or `ENV` may be set
  and not empty for it (`BASH_ENV=./a.sh bash -c pytest`, `ENV=./a.sh sh -i
  -c pytest`), the file it names is pinned (AC130) and its code is read as
  after `.`.
- **AC186** (review, iteration 853; amends AC152 and AC175) Builtins and
  reserved words bash has and dash does not (`pushd`, `popd`, `dirs`,
  `declare`, `typeset`, `let`, `shopt`, `enable`, `help`, `history`,
  `logout`, `mapfile`, `readarray`, `caller`, `compgen`, `complete`, `fc`,
  `source`, `builtin`, `[[`, `coproc`; `dash -c 'type NAME'`: not found)
  are looked up on `PATH` as programs too, since dash runs what it finds
  there (`PATH="$OXGRAFT_WORKSPACE/bin:$PATH"; pushd .` runs the
  workspace's `pushd`): one the agent puts there later is refused. What
  bash alone does with them may not happen: after `pushd DIR` the next
  command may run in either directory, a variable `declare` or `typeset`
  assigns can't be read, and `builtin` before a builtin that changes the
  shell's state (`builtin cd sub`) is not modelled. dash's own builtins
  (`cd`, `local`, `echo`, `export`, `[`, …) are not looked up.
- **AC187** (review, iteration 854; amends AC182) A name is taken as the
  hook's output only when every program the hook gives it to declares it
  as what it writes: `make out; mytool out`, `slow -o out; mytool out`
  (the agent may write `out` between the two) and `cc -o out x.c; ./out`
  adopt nothing. `-o`, `-O` and `--output` declare an output only for
  programs known to write their value (`go`, `cc`, `c++`, `gcc`, `g++`,
  `clang`, `clang++`, `rustc`, `swiftc` and `ld` with `-o`; `curl` with
  `-o`/`--output`; `wget` with `-O`/`--output-document`; `esbuild` with
  `--outfile`; `pandoc` with `-o`/`--output`); for any other program the
  value may be a file it reads or runs. `make` targets are outputs as
  before.
- **AC188** (review, iteration 855; amends AC180) Past 1024 variables the
  hook is not modelled, and says so, also when a command (`read`, `eval`)
  already left every variable unknown.
- **AC189** (review, iteration 861; amends AC184) The check after `time`
  looks past any number of `!`, `-p` and `--`: `time ! export PATH=…`,
  `time -p ! export …`, `time ! ! export …` and `time ! hash -r` are not
  modelled, as `time export …` is (bash negates the builtin and runs it in
  the shell; dash's `time` program changes nothing there). dash's `time`
  program runs a `!` it finds on `PATH` with the rest as its words, so a
  `!` after `time` is looked up there too (`time ! make lint` pins a `!`
  the agent could put on a `PATH` it can write).
- **AC190** (review, iteration 862; amends AC130 and AC185) A shell
  expands `BASH_ENV` and `ENV` (parameters, command substitution,
  arithmetic) before it runs the file they name: a value the hook sets
  that holds `$` or a backtick (`BASH_ENV='$(sh ./x.sh)' bash ./h.sh`,
  ``export BASH_ENV='`sh ./x.sh`'; ./bb.sh``), or that can't be read
  (`read BASH_ENV`, `printf -v BASH_ENV`), is not modelled. A plain path
  is pinned as before, for a script (`BASH_ENV=./a.sh bash ./h.sh`) as
  for `bash -c`.
- **AC191** (review, iteration 863; amends AC186) The bash-only list was
  checked again with `dash -c 'type NAME'`, reserved words included:
  `select` and `function` are not found by dash either, which runs a
  program by that name from `PATH` (`PATH=$OXGRAFT_WORKSPACE/bin:$PATH;
  select foo`), so they are looked up there too. `compopt`, `disown`,
  `suspend` and `bind`, which the scan already looked up as programs, are
  on the list.
- **AC192** (review, iteration 864; amends AC185) `BASH_ENV` and `ENV`
  count for a shell the command starts only when it reads them, as dash,
  bash and `bash --posix` do: `BASH_ENV` only for `bash` that is not
  interactive and not in POSIX mode (`--posix`; `sh` is dash, or bash
  started as `sh`, which reads neither when not interactive), `ENV` only
  for an interactive shell (`-i`), and for bash only in POSIX mode.
  `flock -c` and `script -c` run `$SHELL` (`/bin/sh` when it is unset),
  read the same way, either variable when it can't be read; `watch` runs
  `sh`. Any other shell (`zsh`, `ksh`) counts both, as before. So an
  inherited `BASH_ENV` or `ENV` no longer refuses `sh -c 'npm test'`,
  `flock F -c …` (with a `SHELL` that is not bash) or `watch`; it still
  refuses `bash -c …`, whose start-up file may change what the code runs.
  `POSIXLY_CORRECT` and `SHELLOPTS`, which also stop bash reading
  `BASH_ENV`, are not taken into account.
- **AC193** (review, iteration 865; amends AC187) A declared output is
  also not taken as the hook's output when a program the scan doesn't
  know is given a glob that could match it (`curl -o out URL; mytool o*`,
  `mytool ./o?t`, `mytool [o]ut`; read generously: a bracket matches any
  letter, and a pattern with `..`, `**` or an extended glob matches
  anything), a word that can't be read (a variable the hook may not get,
  a value Oxgraft sets per call) or words from `xargs` input. A glob that
  can't match it (`mytool src/*.js`) changes nothing.
- **AC194** (review, iteration 865; amends AC180) Pinning a hook takes time
  proportional to it: the entries of a hook share its command instead of
  each holding a copy, and repeats, declared outputs and the files a hook
  made are found with sets (2000 `mytool fN;` took 3 s and 2000 `curl -o
  oN u; mytool oN;` 22 s; each now takes well under a second).
- **AC195** (maintainer decision 2026-12-12, iteration 924; amends AC10,
  AC75, SPEC-0003 AC11, SPEC-0002 AC41, AC43 and AC70) In a workspace
  that is not trusted (not in the user config's `trusted_workspaces`, or
  listed but with executable config that changed since its fingerprint
  was recorded, GRAFT-0118), Oxgraft starts by itself no program whose job
  is to work on the workspace's code: the checks (`verify_command`, `run
  --until`) and language servers. Such a program runs with no approval,
  and Oxgraft can't tell whether it runs the repository's own code (build
  scripts, test files, compiler plugins, settings that name a program), so
  it is off wherever it is configured, the user config included (fail
  closed). The rule for the user's own settings: one that starts a program
  outside the workspace (hooks and MCP servers, AC75-AC78) keeps working;
  one that points a program at the workspace's code is off until the
  workspace is trusted. Commands the model runs through tools are judged
  by approval as before. Every message about it names the cause and how to
  trust the workspace: listed but changed, `oxgraft trust`; not listed,
  add it to `trusted_workspaces` in the user config (named by path), then
  `oxgraft trust` (which never edits the user config itself).
- **AC196** (iteration 924) In an untrusted workspace `verify_command` from
  the user config is not run (one from the workspace was already ignored,
  and `"auto"` already off): one warning at start names the command and
  says why and how to trust, the same line appears under `oxgraft config`,
  which shows `verify_command (none)`, and the run goes on without the
  automatic check (`verify_prompt` may then ask the model to check its
  work through its tools).
- **AC197** (iteration 924) `oxgraft run --until "<command>"` in an
  untrusted workspace is refused before any model request or event: exit
  2, an error naming the command, the cause and how to trust (naming
  `oxgraft trust`). It is refused rather than dropped, because a run that
  reports done must have passed the check it was given.
- **AC198** (iteration 924) In an untrusted workspace no language server
  from the user config is started: the `diagnostics` tool is not offered
  and `diagnostics_after_edit` is off. One warning at start names the
  servers, why, and how to trust; `oxgraft config` shows `lsp_servers
  (none)` and the warning. In a trusted workspace nothing changes (and a
  workspace still can't name a server, SPEC-0002 AC41).

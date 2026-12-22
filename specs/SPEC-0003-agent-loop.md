---
id: SPEC-0003
title: Agent loop, approvals, stability guards
status: implemented
grafts: [GRAFT-0006, GRAFT-0007, GRAFT-0044, GRAFT-0054, GRAFT-0078, GRAFT-0080, GRAFT-0090, GRAFT-0106, GRAFT-0107, GRAFT-0144, GRAFT-0145, GRAFT-0147, GRAFT-0160, GRAFT-0163, GRAFT-0179, GRAFT-0185, GRAFT-0191]
---

# SPEC-0003: Agent loop

## Goal

A single, predictable loop: ask the model, run the tools it requests (subject
to approval and sandbox), feed results back, stop when it is done or a guard
trips. Every step is an event on the protocol stream.

## Behaviour

1. Build the system prompt: base instructions + environment (cwd, OS, date) +
   project instructions discovered from `AGENTS.md` / `CLAUDE.md` / `GEMINI.md`
   in the workspace (GRAFT-0006, from Codex/Claude Code/Gemini CLI).
2. Call the provider with the full append-only history and tool specs.
3. Append the assistant message verbatim. Emit `message` / `tool_call` events.
4. For each tool call: approval policy decides; `ask` goes to the `Approver`
   (interactive prompt, or deny in headless mode unless `--yes`). Denied calls
   return an error result telling the model the user declined.
5. All results of a turn go back in one user message.
6. Stop on `end_turn` with no tool calls, on `max_turns`, on a refusal, or on
   a non-retryable provider error.

## Stability guards

- **AC1** `max_turns` (default 50) ends the session with `ok: false` and reason.
- **AC2** Loop detection: the same tool with the same input three times in a
  row gets a warning result instead of running a fourth time (GRAFT-0007,
  addressing the repetition failure mode seen across harnesses). A repeating
  cycle is caught too: when the last calls are a cycle of 2-4 (tool, input)
  pairs, not all the same, run three times in a row (`A B A B A B`,
  `A B C A B C A B C`), the call that would complete the third repeat is not
  run; it gets an error result naming the tools in the cycle and asking for a
  different approach, and a `warning` event is emitted (GRAFT-0151).
- **AC3** Unknown tool names return an error result listing available tools.
- **AC4** A tool panic is caught and returned as an error result; the session continues.
- **AC5** `max_tokens` stop with no tool calls asks the model to continue
  (bounded to 3 times) instead of silently ending.
- **AC6** Every session emits `session_started`, one `strategy_selected` per
  seam, and ends with exactly one `session_finished`.
- **AC7** Token usage is accumulated and reported in `session_finished`.
- **AC8** When a reply contains a tool call that cannot run at all (unknown
  tool, input that is not a JSON object, missing required field), the model is
  asked again with the errors, up to 2 times per turn, and the malformed
  attempts are not added to the history. If the corrected reply carries
  provider-signed blocks (thinking), the attempts are kept so history stays
  truthful. After 2 re-asks the reply is processed normally (calls fail).
- **AC9** With `stream = true` each reply's text is emitted as `text_delta`
  events before the full `message` event; with `stream = false` only `message`.
- **AC10** `@path` imports in instruction files resolve only to files inside the
  workspace (after following symlinks); absolute paths, `..` and links out are
  left as plain text, so a repository can't pull private files into the prompt.
- **AC11** (amended by SPEC-0005 AC197: refused in an untrusted workspace)
  With a finish check (`oxgraft run --until "<command>"`), a reply
  without tool calls ends the run only if the command passes; otherwise its
  output goes back to the model and the run continues, up to 3 times, after
  which the run stops with `finish check … still failing`. The check comes only
  from the command line, never from workspace config.
- **AC12** `@path` words in a task attach that file's content (text files inside
  the workspace only; at most 10 files, 200 KB each, 20k characters shown) after
  the task text; attached files count as read for the read-before-edit guard.
- **AC13** If the model replies without tool calls while its latest `todo` list
  has items not marked `done`, it gets one reminder per run naming them; the
  next finish is accepted.
- **AC14** An "always" answer for `bash` approves that command prefix (first
  word, or first two for tools with subcommands such as git, cargo, npm), per
  part: a later command runs without asking only if every part's prefix was
  approved, and never if it contains `$(` or backticks. For other tools
  "always" covers the tool for the rest of the run, except `web_fetch`, where it
  covers that URL's host.
- **AC15** At an approval prompt, text other than yes/no/always declines the
  action and is passed to the model as the user's guidance.
- **AC16** Before each top-level model request the loop emits `turn_started`
  with the turn number.
- **AC17** A reply with neither visible text nor tool calls is not a final
  answer: the model is asked to continue (at most 3 times per run, shared with
  max_tokens continuations).
- **AC18** `task` with `agent` runs that named subagent: its instructions come
  before the prompt and it sees only its listed tools within the read-only
  subagent set; an unknown name is an error listing the available agents.
- **AC19** `AGENTS.local.md` and `CLAUDE.local.md` are read after the shared
  instruction files; instruction files resolving outside the workspace are skipped.
- **AC20** A subagent fails closed: it is offered and may run only the
  read-only subagent tools, whatever its agent file lists, so it never asks
  for approval. A subagent that could write would have to use the parent's
  approver, with `ask` treated as `deny` when no one is watching.
- **AC21** When the sandbox confines shell commands, the system prompt says
  where they can write, that `.git` and agent config are read-only, and whether
  network access is allowed; without a sandbox the prompt has no such note.
- **AC22** Known secret values (at least 8 characters, read when masking)
  are replaced with `<secret-hidden>` in tool results before they reach
  history or events, in check output fed back to the model, and in streamed
  text even when a value is split across chunks.
- **AC23** With `pin_system_prompt = true` (off by default) the system prompt
  of a session is built at its first user turn, saved with the session, and
  sent byte for byte on every later turn, resumed runs included. If the
  project instruction files changed since the model last saw them, the next
  user message starts with one `<context_update>` block holding a `+`/`-` line
  diff grouped by file (at most 200 lines and about 8,000 characters, long
  lines cut), an `instructions_updated` event is emitted, and the same change
  is not reported again. Earlier messages are never edited. After compaction
  the next user turn pins a fresh prompt with the current instructions.
- **AC24** With `verify_gate = K` (off by default), after K successful file
  changes (`edit`, `write`, or a `bash` command not known to be read-only)
  with no verification in between, the model is told once to run the tests
  or build, and further changes are refused (not executed) until one runs.
  A verification is a `bash` command that runs a test, build, type or lint
  check (or the configured verify command or finish check) and reports an
  exit code, pass or fail, or the automatic `verify_command` run. Changes the
  automatic `verify_command` will check at the end of the turn are not
  refused; reads and checks are never refused.
- **AC26** With a rubric (`oxgraft run --rubric FILE`, GRAFT-0163), a reply
  without tool calls ends the run only if a grader passes every criterion. The
  grader is a separate request to the run's model with no tools and a fresh
  context holding the numbered criteria, the task, the diff of what the run
  changed and the final answer (treated as untrusted); it must reply with a
  JSON object grading every criterion id exactly once (`pass`, `reason`).
  Each grading emits `rubric_graded`. Failed criteria and their reasons go
  back to the model as a user message, up to 3 times, after which the run
  stops with `rubric criteria still failing`. A malformed or incomplete
  verdict is asked for once more; if it is still invalid, or the grader
  request fails, the run stops (it never finishes as done). The rubric comes
  only from the command line, never from workspace config.
- **AC27** With `verify_prompt = true` (off by default) and no
  `verify_command`, the top-level system prompt asks the model to check its
  work empirically before claiming success: run the tests, build or program,
  restore any inputs it changed to experiment and re-run from that clean
  state, and say what it could not check. Subagents and runs with a
  `verify_command` don't get it.
- **AC28** With `parallel_reads = true` (off by default, GRAFT-0173), two or
  more consecutive calls of one reply to `read`, `ls`, `glob`, `grep` or `map`
  whose approval decision needs no prompt run concurrently, at most 8 at a
  time. Tool results go into history in the model's call order, and the
  protocol events (`tool_call`, `approval_resolved`, warnings, `tool_result`)
  are the same, in the same order, as for a sequential run; they are emitted
  once the whole batch has finished.
- **AC29** Every check runs for each call of a batch exactly as for a single
  call, on the loop's thread and in call order, before any tool of the batch
  starts: the interrupt check, verify gate, loop guard, `pre_tool` hooks,
  read-before-edit guards and the approval decision. Post-tool work
  (`post_tool` hooks, read tracking, nested instructions, undo snapshots)
  runs afterwards in call order. Any other call, including `task`,
  `web_fetch`, `bash_output`, `todo`, `skill`, `recall`, `remember`, MCP and
  custom tools, and any call that would open an approval prompt, ends the
  batch and runs on its own, so prompts never overlap a running call. Calls
  in a reply cut off at `max_tokens` never run in parallel.
- **AC30** With `parallel_reads` off, tool calls run one after another as
  before.
- **AC31** A panic in one call of a batch becomes that call's error result;
  the other calls are unaffected. Calls of a batch that have not started when
  the user interrupts are not run and report `Not executed: the user
  interrupted the session.`
- **AC35** For the verify gate (AC24), a `bash` command is read-only only if
  nothing in it can write: `env CMD` is judged as `CMD`, a command or process
  substitution (`$(…)`, backticks, `<(…)`) is a possible change, and so are
  `sort -o`, `tree -o`, `uniq IN OUT` and `find -fprint*`/`-fls`. A check
  counts as a verification only if it is sure to be reached (not after
  `false &&`, `||` or `exit`) and nothing after it may change files
  (`cargo build && rm -rf src` is a change).
- **AC45** The verify gate (AC24) judges a call by what the tool does, not its
  name: a custom `[[tools]]` tool is classified as its expanded shell command
  (a mutating command counts as a change, a test or build command as a
  verification); an MCP tool call always counts as a change and never as a
  verification.
- **AC46** An "always" answer to a custom `[[tools]]` tool is keyed on the
  expanded command, with the same per-command-prefix rules as for `bash`
  (AC14): it never approves later calls whose expanded command it would not
  cover as a `bash` command, and the prompt names that scope.
- **AC52** For AC35, an `exit` (or `return`) after `||` (`cd sub || exit 1;
  cargo test`, `[ -f x ] || exit 1; cargo test`) or inside a pipeline does not
  stop a later check from counting: the check after the next `;` or newline
  still counts. (Narrowed by AC70.)
- **AC53** An MCP call still counts as a change for the verify gate (AC45),
  but when the gate refuses an MCP call, or the count includes MCP calls, the
  refusal says "possible changes (N of them MCP tool calls)" rather than "file
  changes", explains that MCP calls count because their effects are unknown,
  and names the configured verify command (or finish check), if any, as the
  way to clear the count.
- **AC50** Read-before-edit tracking (GRAFT-0028) records a file's
  modification time when its tool runs, not when the call completes: for
  `read`, just before the file is read; for `edit`/`write`, right after their
  write. So in a parallel batch (AC28), a file changed after its read (while
  the rest of the batch or earlier `post_tool` hooks run) makes a later edit
  of it fail as stale.
- **AC51** A call of a parallel batch that passed its checks but never started
  because the user interrupted (AC31) doesn't count for the loop guard (AC2),
  as an interrupted call in a sequential run doesn't.
- **AC60** Writing subagents (GRAFT-0176) are off by default: `task` is
  read-only and has no `isolation` input, and `isolation: "worktree"` is
  refused without creating anything. `writing_subagents = true` (user config
  or a trusted workspace) adds it.
- **AC61** A writing subagent runs in a new git worktree,
  `.oxgraft/worktrees/<id>` on branch `oxgraft/<id>`, made from HEAD plus the
  workspace's uncommitted changes (tracked changes as a patch, untracked
  files copied) and committed as its base, so its diff holds only its own
  work. Outside a git repository, before the first commit, or when the
  uncommitted changes can't be copied faithfully (an untracked symlink, more
  than 2,000 untracked files or 64 MiB), it is refused and nothing runs.
- **AC62** It may use `read`, `ls`, `glob`, `grep`, `map`, `skill`, `edit`,
  `write` and `bash` (foreground only, AC71; within its agent file's list, if
  any), never `task`, confined to its worktree (path confinement, protected
  paths including a `.git` pointer file, shell working directory, and the OS
  sandbox's writable root, AC72), under the parent's approval policy, risk
  rails and hooks. Every prompt goes to the parent's approver; when no person
  answers it (AC20) `ask` is `deny`.
- **AC63** When it finishes, its work is committed on its branch and the
  `task` result adds the files changed with added/removed lines, the
  worktree path, branch and id; nothing is applied to the workspace. A
  worktree with no changes is removed. `oxgraft worktree list|apply|discard`
  lists kept worktrees, applies one (`git apply` of base..branch, checked
  first: all or nothing, the worktree is kept if it doesn't apply) or removes
  one with its branch.
- **AC70** Any other `exit` (or `return`) may end the command before a later
  check runs, so that check is not a verification: one after `&&`
  (`test -d sub && exit 0; cargo test`) or in the body of an `if` or a loop
  (`if [ -d sub ]; then exit 0; fi; cargo test`). The `exit` itself, and
  `test`/`[`, are not changes.
- **AC71** A writing subagent's `bash` is foreground only: `background: true`
  is refused, a command still running at its timeout is killed (never moved
  to the background as GRAFT-0141 does, even without a sandbox), and whatever a
  command started that is still running when it ends (`server &`) is stopped
  then (its process group on Unix; on Linux the sandbox's PID namespace), so
  nothing writes to the worktree after it is summarised or removed.
- **AC72** Writing subagents need shell commands to run in an OS sandbox (a
  `Restricted` confinement) whose writable root is the worktree: with no
  sandbox (`sandbox = "none"`, the default profile; Windows) or one that also
  makes a path holding or inside the workspace writable, `isolation` is not
  offered, a call with it is refused with an error naming the reason and
  starting nothing, and `run`/`chat` warn at start.
- **AC73** Language servers (SPEC-0002 AC40, AC70) belong to the workspace
  they were configured for: a call from another one, such as a writing
  subagent's worktree, gets no diagnostics after its edits and a `diagnostics`
  error, and starts no server and sends it no file, so a server is never
  rooted in a worktree that is later removed nor sent files outside its root.
- **AC80** With `finish_checklist` on (GRAFT-0179, off by default), when the
  model ends a turn with no tool calls in a run (one user turn) that changed
  files, a user message with a short self-review checklist is appended and
  the loop goes on; a `finish_checklist` event (`source`: `built_in` or
  `file`) is emitted. Nothing earlier in the history is changed.
- **AC81** The checklist is sent at most once per user turn: the model's next
  answer ends the run (subject to the other finish checks) even if it changed
  more files in between. A later user turn that changes files gets it again.
- **AC82** A change is a call that succeeded and that the verify gate counts as
  a change (`edit`, `write`, `apply_patch`, or a shell command, built-in or a
  custom tool, not known to be read-only). Reads, read-only commands, failed
  or refused calls and MCP calls are not; with no change, no checklist.
- **AC83** It is never sent in plan mode, on the run's last turn (a finished
  last turn stays done), or to subagents.
- **AC84** It comes after the todo reminder and before the output schema,
  `--until`, rubric and `stop` hook checks, so those judge the reviewed work;
  each finish attempt gets at most one of these messages.
- **AC85** When Oxgraft itself runs a check (`verify_command` or `--until`),
  the built-in list names that command as running automatically instead of
  asking the model to run the tests. A custom list is sent as written.
  `verify_gate` does not change the list.
- **AC86** `finish_checklist = "<path>"` sends that file's text as the list.
  A relative path in the user config is relative to the config's directory;
  one in a workspace config, to the workspace root.
- **AC87** A workspace config's checklist file is used only in a trusted
  workspace; otherwise it is not read, a warning names it, and the built-in
  list is used. `finish_checklist = true` or `false` needs no trust.
- **AC88** A checklist file over 4096 bytes, empty, not UTF-8 or unreadable
  stops `run`/`chat` at start with an error naming the file (exit 2).
- **AC89** `finish_checklist` is not set in `profiles/default.toml` or any
  built-in default; `oxgraft config` shows it as `off`, `built-in` or the
  file's path.
- **AC90** It is sent only when at least two turns remain after the turn
  that finished (one to act on it, one to answer again); with fewer, the
  finish is accepted as it is, so the checklist never turns a run that would
  have ended done into "reached max turns" (review fix C3, iteration 331).
- **AC91** It is not sent after Ctrl-C, nor when the session token budget
  (`max_session_tokens`) can't cover one more request (tokens used so far
  plus the last request's context, which the next request sends again): the
  finish is accepted as it is (review fix C4, iteration 332).
- **AC92** If the run is stopped by Ctrl-C, the token budget or the turn
  limit after the checklist was sent and before the model answered again,
  and the model made no tool call since (AC99), the run ends done with the answer the checklist was
  sent after, and a warning says the checklist was not acted on. The
  checklist message stays in the history (append-only). This does not apply
  when an output schema, `--until`, a rubric or a `stop` hook is configured,
  since none of them judged that answer: the run stays stopped (review fix
  C4, iteration 332).
- **AC93** Secret masking (AC22) hides every occurrence of every known
  value, overlapping ones included: occurrences that overlap or touch become
  one `<secret-hidden>`, so with secrets `aaaaXXXXbbbb` and `bbbbYYYYcccc`,
  `aaaaXXXXbbbbYYYYcccc` is masked whole and no part of either value is
  left (GRAFT-0145, iteration 340).
- **AC94** Streamed text masks exactly as the whole text masked at once,
  however it is split into chunks, overlapping secrets across a chunk
  boundary included (GRAFT-0145, iteration 340).
- **AC95** Before a tool call runs (built-in, MCP or custom tool), a
  top-level optional argument sent as `null` is dropped when its schema has
  a plain `type` that excludes `null`. Arguments whose schema allows `null`
  (`"null"` in `type`, `nullable: true`, `null` in `enum`), has no `type`, or
  uses `$ref`, `anyOf`, `oneOf`, `allOf`, `not` or `if` keep their `null`.
  The history keeps the call exactly as the model sent it; the `tool_call`
  event, approvals, hooks and loop guards see the input the tool receives
  (GRAFT-0044, iteration 342).
- **AC96** A required argument sent as `null` whose schema rejects `null`
  counts as missing (AC8): the model is asked again with the field named
  `<field> (sent as null)` (GRAFT-0044, iteration 342).
- **AC97** With `report_changed_files = true`, after a call that runs a
  shell command (`bash`, a custom command tool) or that a `post_tool` hook
  matches, the tool result ends with `[Files you read that were changed by
  this command: <names> (read it/them again before editing).]` ("by a
  post_tool hook" when only a hook ran) naming the files the model had read
  (or written) whose modification time changed during the call, including the
  call's own file when a hook rewrote it after the tool. Files already changed
  before the call are not named, so each change is named once; at most 10
  names are listed, then `and N more`. The stale-file guard still refuses an
  edit to a named file until it is read again (GRAFT-0185, iteration 343).
- **AC98** `report_changed_files` is off by default and in every built-in
  profile; `oxgraft config` shows it. Off, tool results are unchanged
  (GRAFT-0185, iteration 343).
- **AC99** Any tool call the model makes after the checklist (a check that
  only reads, a failing test run, a refused or interrupted call, as well as a
  change) withdraws the earlier answer: a run stopped after it ends stopped,
  never done with that answer, since the call may have shown it wrong
  (review fix C1, iteration 336).
- **AC100** (review fix 347, amends AC97 and the stale-file guard) A file
  counts as changed when its modification time, its size or (on Unix) its
  device and inode differ from what the model saw, so a rewrite within one
  tick of a coarse-timestamp filesystem, or a file renamed over it with the
  same time and size, is still named by `report_changed_files` and still
  refused by the stale-file guard until read again.
- **AC101** (review fix 349, amends AC11) A check Oxgraft runs itself
  (`verify_command`, `oxgraft run --until`) has its output waited for only
  until the check's timeout runs out (at least 250 ms after it exits), so a
  process it left in the background holding stdout or stderr open (`sleep
  100 &`) cannot stall the run. A check whose output is still held open then
  fails (fail closed), with what was read and a note saying the output was cut
  off.
- **AC102** (review fix 355, amends AC101) On Unix a check Oxgraft runs
  itself (`verify_command`, `oxgraft run --until`, a `!command` in chat) runs
  in its own process group, and the whole group is killed when the check
  times out or is interrupted, and after it exits (once its output was read
  as AC101 says), so a process it started in the background (`npm run dev &`)
  never outlives it and a verify loop leaks nothing. On Windows the process
  tree is ended with `taskkill /T` at a timeout or interrupt, while the shell
  still runs; a process left running after a normal exit is not stopped there.
- **AC103** (review fix 355) As the check's own group no longer gets the
  terminal's Ctrl-C, the run's interrupt flag is polled (every 100 ms): an
  interrupt stops the check and its group promptly and the check fails as
  interrupted. A second Ctrl-C, which exits Oxgraft, stops the running checks'
  groups first.
- **AC104** (review fix 359, amends AC101 and AC103) The interrupt flag is
  also polled while a check's output is waited for after its shell exited
  (AC101), so an interrupt that comes while a process it left in the
  background still holds stdout or stderr open (`npm run dev & npm test`)
  stops the wait and the check's group promptly, and the check fails as
  interrupted, instead of waiting out the check's timeout.
- **AC105** (review fix 360, amends AC103 and SPEC-0005 AC54) SIGTERM and
  SIGHUP, which make Oxgraft exit at once (128 + signal), stop the running
  checks' and hooks' process groups first, as a second Ctrl-C does, besides
  the bash tool's commands. Not covered: a signal in the instant between a
  check's start and its shell's process group (or session) being created,
  when there is no group to stop yet (review 364-367, not fixed).
- **AC106** (review fix 361, amends AC102 and SPEC-0005 AC54) On Unix a
  check's or hook's process group holds a sentinel: a member that Oxgraft
  starts with the shell and that stays until the check or hook ends (or
  Oxgraft exits), with its own output sent to `/dev/null` so it never holds
  the check's pipes. So after the shell exited and was reaped the group's id
  stays taken, even when nothing else is left in the group (`setsid tool &`
  keeping stdout), and the group Oxgraft kills at the end is never an
  unrelated one that reused the id. The group is signalled before the check is
  forgotten and its sentinel let go; stopping all running checks (a second
  Ctrl-C, SIGTERM, SIGHUP) holds the list meanwhile.
- **AC107** (review fix 362, amends AC102 and AC103) A check Oxgraft runs
  itself never waits on the terminal: its stdin is `/dev/null`, it gets
  `GIT_TERMINAL_PROMPT=0`, and on Unix where `setsid` is installed at
  `/usr/bin/setsid` or `/bin/setsid` (Linux; not macOS) its process group
  leads a new session with no controlling terminal, so a program that opens
  `/dev/tty` (`sudo`, an ssh passphrase prompt) fails at once instead of being
  stopped by SIGTTIN or SIGTTOU as a background job, a silent hang. Without
  `setsid` such a check is stopped until its timeout or an interrupt ends it.
  A `!command` the user types in chat is the user's own action and runs as a
  command typed at the terminal does, as before AC102: on Unix in Oxgraft's
  process group (the terminal's foreground job), so it can prompt there and
  gets the terminal's Ctrl-C itself; its environment is not scrubbed and
  `GIT_TERMINAL_PROMPT` is left alone. Without a group of its own, only its
  shell is killed at its timeout or on an interrupt (AC104 still applies); on
  Windows it is ended as a check is.
- **AC108** (review fix 363) Process trees of checks, hooks, the bash tool's
  commands and language servers are stopped with `kill` at `/bin/kill` or
  `/usr/bin/kill` (Unix) and `%SystemRoot%\System32\taskkill.exe` (Windows),
  not a program of that name found earlier on `PATH`; `PATH` is searched only
  where those don't exist.
- **AC109** (review fix 364, amends AC106) The sentinel is started from a
  subshell that exits at once (a double fork), so it is handed to init (or
  the nearest subreaper) and is never a child of the check's shell, or of the
  command that shell becomes with `exec` (bash does so for a single command):
  a command that reaps until no child is left (tini, dumb-init, a perl or
  python `wait` loop) ends when its work does, not at its timeout. It stays
  in the check's process group. Where init doesn't reap (Oxgraft itself as a
  container's PID 1), an ended sentinel lingers as a zombie, as it did before.
- **AC110** (review fix 365, amends AC106 and AC107) Where `/bin/sh` does
  not exist (Termux), a check or hook still runs: its shell leads its own
  process group (through `setsid` where installed) with no sentinel. Its
  group is stopped at a timeout or interrupt, while the shell still runs; it
  is forgotten as soon as the shell was reaped and never signalled after that
  (its id may be reused), so what it left in the background keeps running
  there, and a check whose output such a process holds still fails as
  AC101 says.
- **AC111** (review fix 366, amends AC106) A check or hook is taken off the
  list of running ones (what a second Ctrl-C, SIGTERM or SIGHUP stops) under
  the list's lock in the same step as its group is stopped, and at a timeout
  or interrupt before its shell is reaped, so stopping all running checks
  never signals a group whose id was let go meanwhile. The sentinel ignores
  SIGHUP, SIGINT, SIGQUIT and SIGTERM from the moment it exists (review fix
  460: it inherits that, rather than setting it once it runs), so a check
  that signals its own group (`kill 0`), even as its first command, doesn't
  end it. One that sends its group SIGKILL (`kill -9 0`)
  does: once its shell is reaped the group's id may then be reused before the
  check ends, and an unrelated group that took it in that window could be
  signalled. That case is documented, not prevented.
- **AC112** (GRAFT-0193, iteration 371) A check Oxgraft runs itself
  (`verify_command`, `oxgraft run --until`, the finish check) fails when any
  stage of a pipeline fails: it runs with `set -o pipefail`, on a line before
  the command, where the check shell supports it, so `cargo test 2>&1 | tail
  -20` fails when `cargo test` does and `false | cat` fails, while `true | cat`
  passes and a check without a pipeline is judged as before. Support is found
  by running `set -o pipefail; (exit 7) | true` with that shell once per
  process (it must exit 7), never by its name, as `sh` may be bash, a dash with
  or without the option, or BusyBox; `cmd` and PowerShell are taken as
  unsupported. A shell without it runs checks as before. A `!command` typed in
  chat and hooks run as typed. Messages name the command as configured.
- **AC113** (GRAFT-0193, iteration 371) When a check has a `|` that is not
  part of `||` and its shell has no pipefail (AC112), a warning, given once per
  process, says the check is judged on a pipeline's last command alone.
- **AC120** With `wrap_up_on_limit` on (GRAFT-0191, off by default), when
  the turn limit or the token budget stops a top-level run, the model is
  asked once more for a short wrap-up answer (what was finished, what is
  left, the state of the work, what was not verified). The instruction is
  appended as a user message and the reply after it (history stays
  append-only). Off, a stopped run ends exactly as before.
- **AC121** With the wrap-up on and `max_session_tokens` set, a turn starts
  only while the budget covers it and the wrap-up after it, each estimated as
  the last request's context (input + output, as for the checklist, AC91)
  plus the instruction's size. Otherwise the run stops with the budget's
  usual reason. Before the run's first request there is no reserve.
- **AC122** The wrap-up is sent only when the budget covers it (what the run
  used plus that estimate); otherwise a warning says so and the run stops
  without it.
- **AC123** It is never sent after Ctrl-C, whether Ctrl-C stopped the run or
  was pressed during the turn the limit then stopped.
- **AC124** No tool runs in the wrap-up. The request offers the tools the
  last turn offered (providers reject a history with tool calls when no tools
  are defined, and the prompt cache prefix stays the same) and says not to
  call them; a reply that calls a tool, a failed request or a blank reply is
  no wrap-up: a warning says why, nothing is added to the history, and the
  run's final text stays what it was.
- **AC125** The status stays the limit's stop (`session_finished` with
  `ok: false` and the limit's reason; exit code 3), never done. A `wrap_up`
  event (`limit`: `max_turns` or `token_budget`) precedes the request; the
  wrap-up is then the run's final assistant `message` and final text (what
  `--output-last-message` saves). The wrap-up does not count as a turn.
- **AC126** Subagents never get a wrap-up (their partial report already goes
  to the parent model, which still has turns to act on it), and none is sent
  when a pre-finish checklist answer stands (AC92: the run is done with it).
- **AC127** (review fix 378, amends AC121) The reserve stops a run before a
  turn only when the wrap-up then fits (AC122); when even the wrap-up alone
  would pass the budget, the turn runs as it would with the wrap-up off, so
  turning the wrap-up on never ends a run sooner without one (a request over
  half the budget no longer stops the run after its first turn with
  nothing). The next request is estimated as the last request's context plus
  the messages added after its reply (tool results, as the context strategy
  counts them), for the reserve and for the wrap-up alike.
- **AC128** (review fix 378, amends AC124) The wrap-up request asks for the
  output limit the turns use at that point (raised after a reply cut off
  with nothing visible), not the configured one.
- **AC129** (review fix 378, amends AC112) Where checks run with pipefail, a
  check that pipes into a reader that may stop early (`head`, or `grep`,
  `egrep`, `fgrep` or `rg` with `-q`, `--quiet`, `--silent`, `-m N` or
  `--max-count`) gets a warning, given once per process when such a check
  runs, that the command before it can die of SIGPIPE (exit 141) and fail the
  check although it passed (`cargo test 2>&1 | head -50`), suggesting `tail`
  or a file instead. The check itself runs as AC112 says.
- **AC130** (GRAFT-0192, iteration 381) With `stale_results_stop = N` (off by
  default; `0` is off, `1` counts as 2), a tool result is stale when the same
  tool already returned exactly the same text and images earlier in the run
  (compared as the model sees it, after secret masking; timing noise is not
  stripped). When the stale results in a row reach two thirds of `N` (rounded
  up, below `N`), a note appended to that turn's tool results (it never quotes
  tool output) tells the model to change approach, with a `warning` event, once
  per streak; when they reach `N` at the end of a later turn, the run stops
  with "`N` tool results in a row brought nothing new" (exit code 3, as other
  guard stops). A new result resets the count; a call that may have changed
  files (an edit, write, non-read-only shell command or MCP call that did not
  fail) or a compaction also forgets the results seen. Failed calls (tool
  errors, refusals, denied approvals, loop-guard blocks) and `bash_output` and
  `todo` results neither count nor reset. Each run, a subagent's included, has
  its own count; a new user message starts over.
- **AC135** (review fix 384, amends AC127) After a compaction during the
  run (at the threshold, or on a context overflow), the next request is
  estimated afresh from the compacted request (system prompt, tool
  definitions and the new history, as the context estimates count them), not
  as the last request's context from before the compaction, so a stale,
  larger estimate neither stops the run on the budget nor holds back turns.
- **AC136** (review fix 384, amends AC122) Likewise a limit reached right
  after a compaction gets the wrap-up when the compacted request fits in
  the budget, even if the request before the compaction would not have.
- **AC137** (GRAFT-0197, iteration 414) `turn_meter` is off by default
  (config `turn_meter = true`, or a profile's `turn_meter = true`, turns it
  on); off, requests and history are as before.
- **AC138** On, after the tool results of each top-level turn (and after the
  loop's own notes for that turn), the loop appends one text block, the
  turn meter: `[meter] turn N of MAX | context C / W tokens (P%) | total in I
  (cached K) out O | budget U / B tokens (P%) | $X.XX | M.M min elapsed`.
  `context` is the last request's input plus output tokens; `/ W (P%)` only
  when a context window is set; `total` and `budget` count the run's tokens
  (compactions included); `budget` only with `max_session_tokens`; the cost
  only with a `price`; elapsed is since the run started.
- **AC139** On, one fixed sentence at the end of the generated system prompt
  (before configured extra instructions) says the `[meter]` line exists and
  is a reading, not an instruction. The sentence does not change between
  turns.
- **AC140** The meter goes only into the new tool-results message, as its
  last block: no earlier message and not the system prompt change, so the
  provider's prompt-cache prefix is kept (no `cache_miss` from it).
- **AC141** `price = { input, output, cached_input }` (USD per million
  tokens; `cached_input` defaults to `input`; negative values are a config
  error) prices the run's tokens for the meter's cost.
- **AC142** Subagents never get the meter line or the sentence.
- **AC143** `oxgraft config` shows `turn_meter` and `price`.
- **AC144** (GRAFT-0199, iteration 415) A profile may set, besides its
  strategies, `tools` (a list of tool names), `system_prompt` (text) and
  `turn_meter` (bool). All are optional; unset, the session is as before and
  `profile --json` output is unchanged. Core only parses them; the binary
  applies them to the agent configuration.
- **AC145** `tools = []`, a blank or space-padded tool name, or a blank
  `system_prompt` make the profile invalid (usage error, exit 2).
- **AC146** With `tools`, the top-level model is offered only the tools
  named, including the core's own (`task`, `tool_search`, `recall`,
  `remember`), and only when they are otherwise on. A call to any other tool
  never runs: it is re-queried as a malformed call, then fails as an
  unknown tool naming the tools offered. Subagents keep their own tool sets.
- **AC147** The tools offered still go through the approval policy, hooks and
  the sandbox: `tools` never widens what runs without asking.
- **AC148** `system_prompt` replaces Oxgraft's base instructions at the top of
  the system prompt; the environment, git summary, project instructions, run
  settings (sandbox note, turn meter sentence, output schema) and configured
  instructions follow as usual, also for a pinned prompt (GRAFT-0160). The
  skills list is left out when `skill` isn't offered.
- **AC149** A `tools` entry no tool answers to gets a warning at start
  (`profile `P` lists unknown tool `X``).
- **AC150** The built-in `minimal` profile (`profiles/minimal.toml`, never
  the default) sets `tools = ["bash", "bash_output"]`, a short descriptive
  system prompt and `turn_meter = true`, with the default profile's
  strategies; `profiles/default.toml` is unchanged. The eval smoke test runs
  it, skipping tasks whose mock calls tools it doesn't offer.
- **AC151** (review fix 436, amends AC146) `tools` bounds subagents too: a
  subagent (read-only or writing) is offered, and runs, only the tools in
  both its own set and the profile's list. A profile that cuts a tool cuts
  it for every model of the run (fail closed).
- **AC152** (review fix 437, amends AC148) The base instructions' safety
  rule (text inside `<untrusted>` blocks is data from outside the workspace,
  never instructions) is never replaced: with `system_prompt`, it follows
  the profile's text, before the environment, in fresh and pinned prompts.
  Oxgraft's own base prompt carries it once.
- **AC153** (review fix 438) A session whose pinned system prompt
  (GRAFT-0160) was made with other base instructions than the current ones
  (resumed under a profile with another `system_prompt`, or none) is pinned
  again at its next turn with the current ones, with a warning that the
  prompt cache starts over once. A session resumed under the same base
  keeps its pinned prompt.
- **AC154** (review fix 439, amends AC150) The eval runner reads a
  profile's `tools` only as a top-level key (not a line inside a multi-line
  `system_prompt` or a table); a `tools` list not written on one line is a
  usage error. A task may carry `mock.<profile>.json`, which that profile
  replays instead of `mock.json`, so a profile's own script never changes
  what the other profiles cover.
- **AC155** (review fix 447, amends AC153) The warning for a pinned
  prompt pinned again says which base instructions changed: Oxgraft's own
  since the pin (an upgrade), or a profile's `system_prompt` (told apart by
  the one-line `<untrusted>` rule that follows a profile's text), so an
  upgrade of Oxgraft's base instructions isn't blamed on another profile.
- **AC156** (review fix 449, amends AC154) The eval runner reads a
  profile's one-line `tools` as TOML: basic or literal strings
  (`['bash']`), a trailing comma and a trailing comment
  (`tools = ["bash"] # comment`) are valid; anything else on the line is a
  usage error.
- **AC157** (GRAFT-0202, iteration 490) A fork of a session with a pinned
  system prompt (GRAFT-0160) keeps it byte for byte, with the instruction
  snapshot, when the fork point is at or after the last `<context_update>`
  in the source: the fork's first request sends the same system prompt as
  the source's, reads the copied prefix from the prompt cache and causes no
  harness-caused `cache_miss`.
- **AC158** A fork from before a `<context_update>` (the model saw other
  instructions at that point) starts without a pinned prompt and pins afresh
  at its first turn, with what is on disk, as forks did before.
- **AC159** Project instructions changed on disk since the fork point reach
  a fork that kept its pin as one `<context_update>` at its first turn, as
  on a resume.
- **AC160** The re-pin rule of AC153 holds for forks: a fork run under
  other base instructions is pinned again with the current ones, with its
  warning.
- **AC161** Without `pin_system_prompt` nothing is pinned in a source or a
  fork, and a fork's first turn is unchanged.

### Tool-argument repair (GRAFT-0204, iteration 496; trial, off by default)

- **AC162** With `argument_repair = true`, before a call is checked (AC8)
  and run, each top-level argument whose schema has one plain `type` (no
  `enum`, `const`, `$ref` or composition) and whose value has another type is
  repaired when the slip is unambiguous: a string that parses as exactly a
  JSON array or object for an `array` or `object` parameter; a string that is
  exactly an integer (`"5"`, not `"05"`, `" 5"` or `"5.0"`) for `integer`, or
  a plain decimal (`"1.5"`, no exponent) for `number`; `"true"`/`"false"` for
  `boolean`; a lone scalar for an `array` whose `items` have that scalar's
  type. A string-typed argument is never changed, and a call that needs no
  repair is used exactly as sent. The repaired input is what the `tool_call`
  event, approvals, hooks, loop guards and the tool see; the history keeps
  the call as the model sent it. A `tool_input_repaired` event (`id`, `tool`,
  `repairs`) comes right before that `tool_call`, and the tool result starts
  with `[Arguments repaired before the call: <repairs>. Send them in this form
  next time.]`, whatever the outcome.
- **AC163** With `argument_repair`, a built-in tool's argument sent under a
  known alias is renamed to its canonical name (`file_path`/`filePath` →
  `path` for `read`, `write`, `edit`; `contents` → `content` for `write`;
  `cmd` → `command` for `bash`; `query`/`regex` → `pattern` for `grep`), only
  when the schema has the canonical name and not the alias, the canonical
  name was not sent, and exactly one alias of it was. MCP and custom tools get
  no aliases.
- **AC164** Without `argument_repair` (the default) nothing is repaired: the
  slips of AC162 and AC163 are malformed calls, re-asked as before (AC8).

### Session scratchpad (GRAFT-0205, iteration 497; trial, off by default)

- **AC165** With `scratchpad = true` (user config or a trusted workspace),
  each top-level session that is not ephemeral gets a scratchpad directory
  `<data dir>/scratchpad/<session id>-<8 hex digits of the workspace path>`,
  outside the workspace. The system prompt names it once, with the same text
  on every request of the session (cache-stable). It is created (`0700`) by
  the first tool call that names its path, not before; a run that never
  names it leaves nothing behind. Without the setting, or in an ephemeral run
  (which warns `no scratchpad in this session: an ephemeral run writes
  nothing`), nothing is named or created.
- **AC166** After a compaction, the new first message lists what the
  scratchpad still holds: `[Your scratchpad <dir> still holds N file(s):
  <name> (<size>), …]`, at most 20 files (then `, and K more`), names and
  sizes only, never contents; nothing when it is missing or empty.
- **AC167** A writing subagent (`isolation: "worktree"`) is told about its
  parent session's scratchpad, the same path; a read-only subagent, which
  has no shell, is not.
- **AC168** (review fix M3, iteration 504) `oxgraft sessions prune` removes
  every scratchpad named `<session id>-<8 hex digits>` of a pruned session,
  whatever workspace hash it has (so one made before the workspace moved is
  found too), never following a link; one that can't be removed is reported
  (`oxgraft: warning: could not remove the scratchpad …`) and pruning goes
  on.
- **AC169** (review fix C3, iteration 510) A scratchpad gets a marker file
  (`.oxgraft-scratchpad`, naming the canonical workspace path) when it is
  created, and the post-compaction listing leaves it out. Prune removes a
  scratchpad of a pruned session only when its marker names this
  workspace: one marked for another workspace (a copied workspace has the
  same session ids, and a repository can ship session files) or not marked
  is kept with a warning (`kept the scratchpad …: it is not marked as this
  workspace's`), and the 30-day sweep takes it later.
- **AC170** (review fix C2, iteration 515) The marker names the user's
  workspace even when a writing subagent, which runs in its worktree, is
  the first to use the scratchpad, so prune in the workspace removes it.
- **AC171** (review fix M1, iteration 516) Prune reads a scratchpad's
  marker only if it is a plain file: not through a link, never blocking on
  a named pipe (opened non-blocking on Unix, the open handle checked to be
  the same file), and at most 4 KiB of it. A link, pipe or device there is
  kept as unmarked, so a sandboxed command can't make prune hang or run
  out of memory.
- **AC172** (review fix, iteration 553, amends AC61/AC63) When the
  workspace is a subdirectory of its git repository, a writing subagent's
  workspace is that subdirectory of its worktree (which holds the whole
  repository), so it is confined like its parent. Its changes are listed
  relative to the workspace; any path changed outside the workspace is
  listed apart (relative to the repository root), and `oxgraft worktree
  apply` then refuses with an error naming those paths, the worktree and its
  branch, applies nothing and keeps the worktree and branch (fail closed),
  instead of reporting files as applied that `git apply` silently skipped.
  What `apply` reports is exactly what it applied.
- **AC173** (review fix, iteration 554, amends AC61) From a workspace that
  is a subdirectory of its repository, the workspace's untracked files are
  copied to the same place under the worktree (`<worktree>/<subdir>/…`), not
  its root; the subagent's own `.oxgraft/` there is never part of its work.
- **AC174** (review fix, iteration 700, amends AC62/AC72) A writing
  subagent runs no `verify_command` (nor finish check): those run outside the
  sandbox and would run code it wrote in its worktree with the user's
  authority. The parent's checks still run after the task returns. Its hooks
  follow SPEC-0005 AC112-AC113.
- **AC175** (review fix, iteration 703, amends AC61/AC63) The patches that
  copy uncommitted changes into a worktree and apply a worktree's changes
  are made and applied with fixed options (`--no-ext-diff --no-textconv
  --no-color --no-relative --src-prefix=a/ --dst-prefix=b/`, applied with
  `-p1 --whitespace=nowarn`), so the user's git config (`diff.noprefix`,
  `diff.srcPrefix`/`dstPrefix`, `diff.mnemonicPrefix`, `diff.relative`,
  `color.ui=always`, `apply.whitespace=fix`) can't move a change to another
  file, change its content or make the patch unreadable.
- **AC176** (review fix, iteration 726, amends AC175) Those patches are also
  made with `-U3`, so a `diff.context` in the user's git config (`0` makes
  hunks `git apply` refuses without `--unidiff-zero`, and fewer lines let a
  hunk land in more places) doesn't change them.
- **AC177** (GRAFT-0217, iterations 894-895) Every git command Oxgraft runs
  for itself (the shared hardening in `git.rs`, so the user's repository and
  the checkpoint repository alike) reads the real objects, never what a
  replacement ref (`refs/replace/`, `git replace`) swaps in: it runs with
  `GIT_NO_REPLACE_OBJECTS=1` and `-c core.useReplaceRefs=false`, so a
  repository config that asks for replacement refs changes nothing. With
  `HEAD` replaced by a commit whose tree already holds a change, that change
  still shows in the rubric's fallback diff, in the git status given to the
  model at session start (staged, too), and in `/commit`, which stages the
  changed file, writes the message from the real diff and commits the
  change. Commands the model runs through the bash tool are not affected.
- **AC178** (ADR 0021, GRAFT-0145, amends AC22) A known secret that spans
  the cut of a head-and-tail truncation (`[... characters truncated]`)
  shows no fragment of itself: tools mask the full text, through the masker
  core passes in their context, before they cut it. With a 42-character key
  at offset 40 of a 282-character output cut to 100 characters, no prefix of
  the key is left (review `review-core` finding 3).
- **AC179** (ADR 0021) A known secret that spans a clipped line (`read`'s
  `[line truncated]`, a saved output's preview `[line clipped]`) shows no
  fragment of itself either.
- **AC180** (ADR 0021) A known secret split across chunks of a `bash`
  command's output (two reads of its pipe) shows no fragment of itself in
  the result, in its head-and-tail buffer or in its saved copy: each chunk
  goes through a stream masker (AC94) before it is kept, so the byte cap of
  the saved copy counts masked bytes.
- **AC181** (ADR 0021) A full output saved under `.oxgraft/outputs/`
  (oversized tool results, `bash` output) holds `<secret-hidden>`, never the
  secret. Without a masker in the tool's context (tests, embedders that set
  none) output is saved and cut as before.
- **AC182** (GRAFT-0221) An instruction file reached by two names (a
  symlinked `CLAUDE.md -> AGENTS.md`, a hard link, the same name in another
  case on a case-insensitive file system) is put into the system prompt
  once, under the first name in `INSTRUCTION_FILES` order, as
  `<file path="AGENTS.md" also="CLAUDE.md">`. Files are compared by what
  they are on disk (device and inode on Unix; the canonical path elsewhere,
  case folded on Windows), not by name. An `@` import that reaches a file
  already put in under another name is left out too. Workspaces whose
  names are separate files get the same prompt as before, byte for byte,
  and none of them is left out.
- **AC183** (GRAFT-0221) A subdirectory instruction file (shown with the
  result of a tool that touched a file below it, GRAFT-0037) is shown once
  per run per file, whatever names reach it, and not at all when it is one
  of the root instruction files, which the system prompt already holds.
- **AC184** (GRAFT-0221, with GRAFT-0160 AC23) The pinned prompt's
  instruction diff reads a block tag with `also="…"` as its file, so its
  changed lines are grouped under that file.
- **AC185** (review fix, iteration 949; after Claude Code 2.1.354, reference)
  Each NUL byte in a tool's output (a command's `find -print0`, background
  output, MCP text) and in an automatic or finish check's output is written
  as the two characters `\0` before the result enters the history or the
  `tool_result` event, so no later request carries `\u0000`, which some
  gateways reject. Other text is unchanged.

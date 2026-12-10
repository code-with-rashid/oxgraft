---
id: SPEC-0004
title: CLI, headless mode, config, sessions
status: implemented
grafts: [GRAFT-0005, GRAFT-0046, GRAFT-0048, GRAFT-0049, GRAFT-0052, GRAFT-0063, GRAFT-0075, GRAFT-0077, GRAFT-0082, GRAFT-0083, GRAFT-0088, GRAFT-0089, GRAFT-0097, GRAFT-0100, GRAFT-0101, GRAFT-0102, GRAFT-0103, GRAFT-0108, GRAFT-0103, GRAFT-0163]
---

# SPEC-0004: CLI, headless mode, config, sessions

## Commands

| Command | Purpose |
|---|---|
| `oxgraft` / `oxgraft chat` | Interactive session (prompts for approvals) |
| `oxgraft run "<task>"` | One task, then exit; `--json` streams protocol events |
| `oxgraft run --resume <id> "<task>"` | Continue a saved session |
| `oxgraft sessions` | List saved sessions |
| `oxgraft undo [<id>]` | Restore files changed by a session |
| `oxgraft models` | Providers, env vars and example model strings |
| `oxgraft strategies`, `oxgraft profile <path>` | Introspection (from M1) |

Common flags: `--model provider/model`, `--profile <name|path>`, `--max-turns`,
`--yes` (approve all), `--cwd <dir>`.

## Config resolution (first wins)

flags → env (`OXGRAFT_MODEL`, `OXGRAFT_PROFILE`) → `.oxgraft/config.toml` in
the workspace → user config (`$XDG_CONFIG_HOME/oxgraft/config.toml` or
`~/.config/oxgraft/config.toml`, `%APPDATA%\oxgraft\config.toml`) → defaults.
Default model: `anthropic/claude-opus-5-5` if `ANTHROPIC_API_KEY` is set,
otherwise an error explaining how to choose one.

## Acceptance criteria

- **AC1** `run --json` prints only protocol events on stdout (one per line);
  human messages go to stderr.
- **AC2** Exit codes: 0 done, 1 error, 2 usage/config error, 3 stopped by a
  guard (max turns, refusal).
- **AC3** Sessions are saved under `.oxgraft/sessions/<id>.json` after every
  turn with an atomic write; `--resume` continues with the same history. `last` (for `--resume`,
  `/resume` and the commands that default to it) is the most recently saved
  session, and `sessions` lists them in that order (GRAFT-0116). Only one process
  may drive a session: a second `run`/`chat` resuming it while the first is
  alive fails with "session <id> is in use by pid N; use --fork …"; a lock
  left by a dead process on the same host is reclaimed (GRAFT-0126).
- **AC4** `undo` restores every file the session wrote to its pre-session
  content (deleting files the session created) and reports what it did.
- **AC5** Profiles resolve by name from `profiles/` in the workspace, then the
  built-in defaults, or by path.
- **AC6** End-to-end test: with the mock provider, `oxgraft run` reads a
  file, edits it, runs a command, and exits 0 with the file changed.
- **AC7** With `checkpoints = true` (default) and git installed, the workspace is
  snapshotted into a private repo in the user data dir (never inside the
  workspace; git runs with only Oxgraft's own config, no hooks or fsmonitor) at session start and after every
  turn that used a tool other than read-only ones, including changes made by
  shell commands. `oxgraft checkpoints` lists them; `oxgraft restore N` returns
  the workspace to checkpoint N after recording a pre-restore checkpoint. The
  user's own `.git`, index and history are never read or written; `.gitignore`d
  files and heavy directories (node_modules, target, …) are left alone. A
  failing checkpoint repo is a warning, never a session error; checkpoints are
  off when the workspace is the home directory or a filesystem root.
- **AC8** In human mode, a `run` (or chat turn) that changed the workspace ends
  with a `git diff --stat` of the run's changes from its checkpoints and the
  `oxgraft restore` command that undoes all of them; a run that changed nothing
  prints no summary.
- **AC9** `run` and `chat` accept `--fork ID` or `--fork ID@N`: a new session
  starts from a copy of the first N messages of session ID (all if N is
  omitted). N must follow a finished reply (an assistant message without tool
  calls); otherwise the error lists valid fork points. The original session is
  never modified; the fork records `forked_from`.
- **AC10** `--mode` / `approval_mode` / `OXGRAFT_APPROVAL_MODE` selects
  `read-only` (edit, write, bash and MCP tools denied with a reason), `suggest`
  (default rules), `auto-edit` (edit and write allowed) or `full-auto` (edit,
  write and bash allowed). Mode rules sit between the defaults and user rules.
  Protected paths and risk rails still ask in every mode; an unknown mode is a
  usage error; an untrusted workspace can't set the mode.
- **AC11** A Markdown file `<name>.md` in `.agents/commands/` or
  `.claude/commands/` (workspace, then home; names of letters, digits, `-`,
  `_`) is a custom command: `/name args` in chat or `oxgraft run /name args`
  runs its body with `$ARGUMENTS` replaced (or the arguments appended). An
  unknown `/name` in `run` is a usage error listing the available commands.
- **AC12** A run that changed the workspace emits `files_changed` with the
  changed paths (workspace-relative, from the run's checkpoints) just before
  `session_finished`; a run that changed nothing emits none.
- **AC13** `oxgraft export [ID] [-o FILE]` writes the session as Markdown:
  title, model and token counts, each user and assistant message, tool calls,
  and tool results shortened to 1,500 characters; thinking blocks are omitted.
- **AC14** `instructions` from the user config, the workspace config and
  `--append-system-prompt` are all appended to the system prompt, in that order.
- **AC15** `--plan` runs in read-only mode with an instruction to return a
  numbered plan instead of changing anything; it cannot be combined with
  `--mode`.
- **AC16** `oxgraft prune [--keep N] [--dry-run]` deletes all but the N most recently saved
  sessions (default 50) and their undo backups; other files are untouched.
- **AC17** `run --quiet` prints only the final answer on stdout (warnings and the
  stop reason on stderr); `--output-last-message FILE` also writes it to FILE;
  `--quiet` cannot be combined with `--json`.
- **AC18** In chat, `/mode X` switches the approval mode for the following
  messages; `/mode` shows the current mode; an unknown mode is reported and
  changes nothing.
- **AC19** In chat, a line that is just `"""` starts a multi-line message that
  ends at the next `"""`, and a line ending in a backslash continues on the next
  line.
- **AC20** In chat, `/model M` switches the model for the following messages,
  keeping the conversation; an invalid model is reported and changes nothing.
- **AC21** `oxgraft diff [ID]` (and `/diff` in chat) prints the patch from the
  session's first checkpoint to the current workspace.
- **AC22** `oxgraft config` prints the resolved settings, their sources, the
  trust state and all config warnings, using the same layering as a run.
- **AC23** `--allow-tool TOOL[:PATTERN]` and `--deny-tool TOOL[:PATTERN]`
  (repeatable) add allow/deny rules for the run, after mode and config rules;
  a deny always wins.
- **AC24** In chat, `/resume [ID]` (default `last`) continues a saved session;
  an unknown id is reported and changes nothing.
- **AC25** With `--output-schema FILE`, a final answer that is not a JSON object
  matching the schema (type, required, properties, items, enum) is sent back
  with the problems, up to 3 times; a valid answer is printed as compact JSON.
- **AC26** `run --worktree` runs the task in a new git worktree on branch
  `oxgraft/<id>` from HEAD; the original checkout is not modified and the
  worktree is ignored by the user's git status.
- **AC27** In chat, `/commit` commits staged changes (or all changes if none are
  staged) with a model-written message from which attribution trailers are
  removed; outside a git repository or with nothing to commit it says so.
- **AC28** `run --ephemeral` writes no session file and takes no checkpoints.
- **AC29** `/commit` never stages untracked files the session didn't create,
  and leaves the index as it was when it fails.
- **AC30** Shared options (`--model`, `--mode`, `--profile`, …) work before or
  after the subcommand: `oxgraft --mode read-only run x` equals
  `oxgraft run --mode read-only x`.
- **AC31** A session saves the restrictions it was started with (`--mode`,
  `--plan`, `--allow-tool`, `--deny-tool`, an explicit `--profile`). `run
  --resume`, `run --fork` and chat `/resume` apply them: deny rules are unioned
  and the stricter mode wins. Only an explicit flag on the resume command
  widens them, with a warning naming what was widened. The resume hint after a
  run repeats the restriction flags.
- **AC32** In chat, after `/mode X` changes the approval mode, the next user
  message carries one note saying the new mode and what it refuses or allows.
- **AC33** `oxgraft approvals suggest [--min N]` reads this workspace's saved
  sessions and prints, as TOML `[[rules]]` to paste into the config, an
  allow rule for each shell-command prefix the user approved by hand at least
  N times (default 3) that the current rules still ask about. Calls that were
  declined, denied or edited don't count. Risk-rail commands and destructive
  command classes (deleting, moving, pushing, resetting, publishing, changing
  permissions, sudo) are never proposed, known secret values are masked in the
  examples, and nothing is written.
- **AC35** `oxgraft run --rubric FILE` reads finish criteria, one per line
  (list markers optional, indented lines continue a criterion, blank lines and
  `#` headings ignored, at most 50); a missing file or one with no criteria is
  a usage error (exit 2) before the run starts. Each verdict is a
  `rubric_graded` event in `--json`; a run stopped by the grader exits 3.
- **AC40** A session records the ids of the tool calls a person approved at
  an interactive prompt (an optional, append-only `approved_by_hand` field).
  `oxgraft approvals suggest` (AC33) counts only those calls: commands run by
  a rule, a mode, `--yes` or an earlier "always" answer are not "approved by
  hand", and sessions saved before the field existed contribute nothing.
- **AC41** In an untrusted workspace `oxgraft approvals suggest` reads no
  saved sessions (they may have come with the repository) and says so.
- **AC42** In chat and in `run` without `--json` or `--quiet`, while a model
  request has produced no event yet (waiting for the first token, or reasoning),
  one line on stderr shows the elapsed time and "Ctrl-C to interrupt",
  redrawn in place at most four times a second and erased before any other
  output. It is shown only when stdout and stderr are both terminals that take
  escape codes and `TERM` is not `dumb`; `NO_COLOR` drops the colour and the
  spinner; `thinking_indicator = false` turns it off. With either stream not a
  terminal, or with `--json`, output is the same as with it off.
- **AC43** The line is never drawn while an approval prompt is open: it is
  erased before the prompt is printed and stays off until it is answered.
- **AC44** Notices printed while a request still has produced no text or tool
  call (a retry, or a warning between `turn_started` and the request such as
  "elided N older tool outputs") erase the line, are printed, and the line is
  drawn again, still counting from the request's start. Once the model has
  produced text or a tool call, nothing redraws it until the next turn
  (review fix M3, iteration 333).
- **AC45** (review fix, iteration 558, amends AC16) `sessions prune` takes
  each old session's lock while it deletes the session's files, and skips
  a session whose lock it can't take: one in use is kept with its lock,
  no process can open a session between prune's check and its delete, and
  a lock left by a dead process on this host is reclaimed and removed with
  its session (no `<id>.lock` is left behind). A dry run takes no lock.
- **AC46** (review fix, iteration 566, amends AC7) Checkpoints store and
  restore exact bytes: the checkpoint repository's `info/attributes`
  (written on every open, so older repositories get it too) turns off
  `text`, `eol`, `ident`, `filter` and `working-tree-encoding`, so the
  workspace's `.gitattributes` (`* text=auto`, `eol=crlf`, …) never changes
  line endings, keywords or encodings on snapshot or restore.
- **AC47** (review fix, iteration 567, amends AC7) A directory below the
  workspace root with its own `.git` (a nested repository, with or without
  commits) never makes a snapshot fail: it is left out of `git add` and its
  files are added by content as ordinary files (`.git` entries, links,
  special files and files its or the workspace's ignore rules exclude left
  out), so edits inside it are captured and `restore` puts them back. A
  checkpoint that holds a nested repository only as a commit id (taken
  before this) restores everything else and leaves those directories as
  they are, naming them (AC64; until then it was refused).
- **AC48** (review fix, iteration 568, amends AC7) An untrusted workspace's
  `.oxgraft/config.toml` cannot turn checkpoints off: its `checkpoints =
  false` is ignored with a one-line notice (`checkpoints = true` is
  accepted); the user config, or a trusted workspace, still can.
- **AC49** (review fix, iteration 569, amends AC3) A session file is
  workspace content (a cloned repository can ship `.oxgraft/sessions/`), so
  it never widens what a fresh run in the same workspace may do. `last`
  orders sessions by their `updated` stamp clamped to the file's mtime (2 s
  of slack) and to now, so a stamp in the future can't keep a planted file
  `last`. In an untrusted workspace, `--resume` / `--fork` keep only the
  saved restrictions that narrow: deny rules, plan mode, an approval mode no
  wider than the one the invocation would use, and a profile equal to the
  configured one; a wider mode, another profile and allow rules are ignored
  with a notice (flags on the command still apply). A trusted workspace keeps
  them as before. A resumed or forked session is kept in the workspace it was
  loaded from, whatever `workspace` its file names (saves, locks and undo
  backups go there). The scratchpad and sandbox grants are never read from a
  session file.
- **AC50** (review fix, iteration 570, amends AC4) `oxgraft undo` and chat
  `/undo` check every record before changing anything and refuse the whole
  undo, exit non-zero and naming the record, unless: the session's
  `workspace` is the current workspace; its id is a plain name; every path
  (absolute or relative, lexically normalised, then resolved through any
  symlinks as far as it exists) lies inside the workspace and is not the
  workspace itself; and every backup is a plain `<n>.bak` file in the
  session's own backup directory under `.oxgraft/sessions/<id>/`, reached
  through no symlink.
- **AC51** (review fix, iteration 571) `chat` with stdin that is not a
  terminal and no `--yes` declines every action that needs approval, as
  `run` does, and says so once at start; the next piped line is always the
  next message, never an answer to a prompt. (A hidden
  `--approvals-from-stdin` flag lets scripted tests answer prompts from the
  pipe.)
- **AC52** (review fix, iteration 572) An untrusted workspace's config only
  tightens budgets: its `max_turns`, `max_tokens` and `max_session_tokens`
  apply when they lower the value set by the defaults and the user config,
  and are ignored with a notice when they would raise it (environment and
  flags still override). Its `context_window`, `compact_at` and `price` are
  ignored with a notice; the user config, or a trusted workspace, sets them.
- **AC53** (review fix, iteration 582) Oxgraft never writes, creates or
  chmods its own files (sessions, temp files, locks, undo backups, `recall`
  archives, worktrees, sandbox placeholder records, `.oxgraft/.gitignore`)
  through a symlink: `.oxgraft` and every directory under it on the way must
  be real directories, a planted link at a temp file or backup is replaced,
  not followed, and `.oxgraft/.gitignore` is created only where nothing (not
  even a dangling link) has that name. When `.oxgraft` or
  `.oxgraft/sessions` is a link, `run` and `chat` go on with an ephemeral
  session and a warning naming the link; `sessions prune` refuses; the OS
  sandbox refuses (fail closed).
- **AC54** (review fix, iteration 583) Text read back from a saved session
  or worktree record (ids, titles, models, checkpoint labels, `undo` lines)
  is printed with control, bidi and invisible characters escaped (`\x1b`,
  as approval prompts show them), in `oxgraft sessions`, chat `/sessions`
  and `/resume`, `checkpoints`, `undo` and the worktree list; `oxgraft
  export` to a terminal drops escape sequences (piped, it is written as
  saved). A planted title such as `ESC ] 52 ; c ; … BEL` (a clipboard
  write) never reaches the terminal raw; `sessions --json` escapes it as
  JSON.
- **AC55** (review fix, iteration 584) Instruction files (`AGENTS.md` and
  the others, their `@imports`, nested ones), `.mcp.json` and the user and
  workspace `config.toml` are read only when they are regular files, opened
  so that a pipe or device never blocks: a FIFO `AGENTS.md` is skipped with
  a warning, a FIFO `.mcp.json` is ignored with a warning, a FIFO
  `config.toml` is an error naming it, and session start never hangs. At
  most 1 MiB of each instruction file is read (the rest is cut with a
  notice), 64 KiB of a nested one, and a config file over 1 MiB is an error.
- **AC56** (review fix, iteration 586) Repository-sourced text shown on the
  terminal is escaped (control, bidi and invisible characters as `\x1b`,
  `\u{202e}`): every `oxgraft: warning:` line (config values echoed by
  "ignoring …", skipped skill and instruction files), the error Oxgraft exits
  with, `/help` rows for custom commands, `/agents` rows, `oxgraft config`,
  `oxgraft doctor` and `oxgraft worktree list` errors. Line breaks in a
  message are kept.
- **AC57** (review fix, iteration 587) Session files are read only when
  they are regular files of at most 256 MiB (64 MiB before AC63), opened so that a pipe never
  blocks: `oxgraft sessions`, `/sessions` and `--resume last` skip such
  a file with a warning naming it, and `--resume <id>` of one is
  an error. Checkpoint git commands are bounded (15 s for listings, 10 min
  otherwise), and a `.gitignore` or `.gitattributes` that is a pipe or
  device in a directory the snapshot walks fails the snapshot at once; either
  way the snapshot fails with a warning and the session goes on (AC73:
  checkpoints are switched off for the run after 3 failures in a row).
- **AC58** (GRAFT-0208, iteration 598) `oxgraft restore N --only-agent`
  and `/restore N --only-agent` (trial; plain `restore N` is unchanged)
  put back only the paths changed in the checkpoint intervals after N that
  end at an agent checkpoint (`turn N`, `rubric`): each returns to its exact
  bytes at N, a path that did not exist at N is removed (with directories
  it leaves empty; never through a symlink), and one deleted since comes
  back. Shell-made changes count, and files inside nested repositories are
  handled as by `restore` (AC47; a checkpoint holding one only as a commit
  id makes it a conflict, AC64). Every other interval (ending at `start`, `pre-turn N` or
  `pre-restore`) and the changes since the last checkpoint are the user's
  and are left alone (within an agent interval, see AC60 for what counts
  as the agent's). A path changed in both is a conflict: without
  `--force` the restore is refused with an error listing the paths, nothing
  changes and no checkpoint is recorded; with `--force` (which needs
  `--only-agent`) they are restored too and named. The safety checkpoint is
  recorded as `pre-restore` once the restore goes ahead, and the message
  lists restored, removed and overwritten paths (escaped, at most 20 each)
  and how to undo it.
- **AC62** (review fix, iteration 610, amends SPEC-0006 AC293) `/commit`
  compares the index with `HEAD` with `--ignore-submodules=dirty`, so a
  staged submodule bump (the gitlink alone) counts as staged: it is what is
  committed (nothing else is added), it is listed, and the model sees it as
  `Subproject commit a..b`. Work-tree checks keep `--ignore-submodules=all`,
  and git still never looks inside the submodule (its filters and config
  never run).
- **AC63** (review fix, iterations 611-612, amends AC57) Save and load agree on
  one limit (256 MiB): a save that would write a larger session file is
  refused and the previous save is kept, so the session stays resumable
  from there; the loop warns once (not every turn) that later turns are not
  saved and suggests `/compact` or a new session. `--resume` with no id, `-c`
  and `/resume` with no id never resume an older session in place of a
  session file that was skipped (AC57) and saved after it: that is an error
  naming the skipped file and saying to pass an id. Skipped files older than
  the chosen session are still only warnings.
- **AC59** (review fix, iteration 599; amends AC58) A rename counts as a
  change to both its source and its destination (no rename detection in
  the checkpoint diffs, nor in the file list `commit` sends the model). An
  agent's rename, plain or with an edit, is undone by `--only-agent`: the
  source comes back and the destination is removed. A rename by the user of
  a path the agent changed (or created by its own rename) is a conflict.
- **AC60** (review fix, iteration 600; amends AC58) A turn that gets a
  `turn N` checkpoint first gets one labelled `pre-turn N` just before its
  tools run (recorded only if the workspace changed; not an agent
  checkpoint), so the interval ending at `turn N` covers only the time its
  tools, hooks and the verify command ran. The `turn N` record keeps the
  workspace-relative paths its `write` and `edit` calls changed (results not
  errors) and whether a call that can change any path ran (`bash` or any
  tool other than the file and read-only tools, a `pre_tool` or `post_tool`
  hook, or the verify command). In that interval a path is only the agent's
  when one of its file tools changed it or such a call ran; any other path
  (changed by someone else while the tools ran), and every path of a turn
  checkpoint without that record (one saved before this, or `rubric`),
  counts as changed by both: a conflict. So `--only-agent` keeps a change
  the user made while the model was thinking, refuses one made while only
  file tools ran, and counts one made while a shell command ran as the
  agent's; the success message says that last case in place of "paths only
  you changed were left as they are". When the restore fails after it began
  (the `pre-restore` checkpoint is recorded, say a removal refused below a
  symlink), the error ends with how to undo it.
- **AC64** (review fix, iteration 613; amends AC47 and AC58) A checkpoint
  that holds a nested repository only as a commit id (a submodule or cloned
  repo, saved before iteration 567) still restores: every other path goes
  back to the checkpoint (files added since removed, deleted ones back), and
  each such directory is left exactly as it is now. The message says
  "workspace files restored … except" and names those directories as NOT
  restored; they are never reported restored. `--only-agent` counts each
  one held by the target or a later checkpoint as a conflict: without
  `--force` it is refused, naming them, and nothing changes; with it the
  other paths are restored and those directories are left as they are and
  named (not listed as restored or overwritten).
- **AC65** (review fix, iteration 614; amends AC47) Files in nested
  repositories are not re-read on every snapshot: a file whose size, mtime
  and mode (on Unix also ctime, inode and device) match what a per-repository
  stat cache in the checkpoint repo recorded when it was last hashed, and
  whose index entry still holds that blob, keeps that blob; and while the
  ignore rule files that apply (their paths and contents) are unchanged,
  only files not in the cache are checked against them. A file whose mtime
  is less than 2 s before the snapshot is never trusted from the cache
  (racily clean, as in git). An unchanged snapshot of n or 16n nested files
  then costs about what the same plain files cost, not time proportional to
  their bytes. Git still never runs inside the nested repository. As with
  git's index, an edit that keeps the size and puts the mtime back is
  caught on Unix by the ctime; on other platforms it is missed until the
  file's size or mtime changes. Known limit: the 2 s racily-clean window is
  measured against the local clock, not the file system's (git uses its
  index file's mtime), so on a network file system whose clock lags by more
  than 2 s a same-size write in the same timestamp tick can be missed.
- **AC66** (review fix, iteration 624; amends AC47) Paths of files in
  nested repositories reach git literally: a name git would C-unquote on a
  `--stdin-paths` line (one starting with `"`, such as
  `"\057tmp\057x/s.txt"`) is hashed as the workspace file it names, never as
  a file outside the workspace, and a name that looks like pathspec magic
  (`:lib`, `:(top)lib`, `:!lib`) is checked against the ignore rules as
  itself, so an ignored file below it stays out.
- **AC67** (review fix, iteration 625; amends AC65) The ignore-rule
  fingerprint never follows a symlinked `.gitignore` in the workspace (git
  does not read one either; it counts as a link) and reads at most 1 MiB of
  any rule file: a larger one (or an endless one such as
  `/proc/self/pagemap`) makes the fingerprint unknown, so every file is
  checked against the rules, as with no cache.
- **AC68** (review fix, iteration 626; amends AC47) A file in a nested
  repository whose name contains a carriage return (or a newline) is left
  out of every checkpoint, consistently: a snapshot never fails on it,
  never stores another file's content under it, and the stat cache never
  lets an ignored file in through it.
- **AC69** (review fix, iteration 627; amends AC64) `--only-agent` finds
  nested repositories that later checkpoints hold only as commit ids from
  the diffs between consecutive checkpoints it reads anyway, not by listing
  every later checkpoint's whole tree; one that appears only in a later
  checkpoint is still a conflict.
- **AC70** (review fix, iteration 628; amends AC65) When the ignore check
  for a nested repository fails, its files are captured for that snapshot
  but the stat cache records no rule fingerprint, so the next snapshot
  checks every file again and an ignored one drops out. On platforms
  without a ctime (Windows) the stat data also includes the creation time,
  which a new file put in place of an old one usually changes (not within
  NTFS's few-second name tunnelling, and not an in-place copy).
- **AC71** (review fix, iteration 629) The checkpoint diffs and listings
  that git prints NUL-separated (`-z`) are read exactly: a changed path that
  starts or ends with a space (` a`) is restored and reported as itself,
  not as `a`.
- **AC72** (GRAFT-0210, iteration 631) Every checkpoint snapshot and
  restore holds Oxgraft's exclusive advisory lock on the checkpoint
  repository (`oxgraft-repo.flock` in its git dir). While holding it, git
  lock files there (`*.lock` at the top of the git dir, such as
  `index.lock` and `HEAD.lock`, and any below `refs/`) were left by a git
  that was killed (a timeout, AC57) or crashed, and are removed before
  the work starts and again when it fails, so a stale lock no longer fails
  every later snapshot, `oxgraft restore` and `--only-agent`, in this run
  or the next. Fail closed: a lock held by another Oxgraft process on the
  same workspace is waited for (up to 60 s, then the snapshot or restore
  fails) and its git's lock files are never removed; where file locks are
  unavailable, no git lock file is ever removed. Known limit: an Oxgraft
  older than this, or a git run by hand in the checkpoint repository, does
  not take the lock.
- **AC73** (GRAFT-0210, iteration 632; amends AC57) A failed checkpoint is
  reported with a warning naming it and how many have failed in a row, and
  the next checkpoint is tried again; checkpoints are switched off for the
  run only after 3 failures in a row. The first one that works after a
  failure is reported ("checkpoints working again") and recorded without
  the turn's tool list, so `--only-agent` treats the paths it changed as
  conflicts (AC60). When the `start` checkpoint failed, the run's first
  checkpoint that works marks where the run started (for `files_changed`
  and the rubric), not the previous run's last one.
- **AC74** (review fix, iteration 655) A session file is workspace content
  (AC49), so every checkpoint `commit` it holds must be a commit id as git
  prints it: exactly 40 or 64 lowercase hex digits. Loading a session with
  any other value (`--output=<path>`, a branch name, a multibyte string) is
  refused with an error naming the checkpoint, and nothing of it reaches
  git: `diff`, `checkpoints`, `restore` (with or without `--only-agent`),
  `export` and `run --resume` exit 2 (usage) for it, chat `/resume`
  reports the error and keeps the current session, so neither `/diff`,
  `/checkpoints` nor the end-of-run summary ever sees it. `last` and the session
  listings skip such a file with a warning, and `last` refuses to resume an
  older session in its place (AC63). Sessions Oxgraft saved always hold
  commit ids, so they load as before.
- **AC75** (review fix, iteration 656) A session id names the session's
  files (`<id>.json`, `<id>.lock`, the undo backups, the archive and the
  scratchpad), so it must be a plain name: 1 to 64 ASCII letters, digits,
  `-` or `_`, as Oxgraft makes them. Loading refuses an id typed or passed
  that is not one (`../../x`), a file whose own `id` is not its file name
  (`"id": "../../../ESCAPED"` in `<stem>.json`), and a `forked_from` that is
  not a plain name (it names the archive a fork copies). Save and lock
  refuse a session whose id is not plain, whatever made it. `oxgraft
  restore` keeps the session in the workspace it was loaded from, not the
  `workspace` its file names (as AC49 does for resume and fork).
- **AC76** (review fix, iteration 657) `oxgraft checkpoints` and chat
  `/checkpoints` shorten a commit id by characters, never by bytes, so no
  session-file string can make them panic.
- **AC77** (review fix, iteration 655) Defence in depth for AC74: every
  checkpoint API that takes a commit (`restore`, `restore_agent_changes`
  for every record, `diff_patch`, `diff_stat`, `changed_files` and the raw
  diff behind `--only-agent`) refuses one that is not a commit id before
  running any git command, and the `git diff` calls put
  `--end-of-options` (git 2.24 or later; `--only-agent` already needs
  2.26) before their revisions.
- **AC78** (review fix, iteration 661; amends AC52) An untrusted
  workspace's config may only tighten what the defaults and the user config
  set. Every config key has one of these treatments, and a new key must be
  given one here when it is added:
  - *Trust only* (ignored with a notice unless the workspace is trusted):
    `model`, `profile`, `approval_mode`, `instructions`, `verify_command`,
    `subagent_model`, `[provider] fallback`, `hooks`, `mcp_servers`,
    `rules`, `tools`, `memory`, `memory_scope`, `diagnostics_after_edit`,
    `diagnostics_after_edit_ms`, `sandbox_network`, `writing_subagents`,
    `sandbox_expansion`, `scratchpad`, `context_window`, `compact_at`,
    `price`; a `finish_checklist` file (`true`/`false` need no trust).
  - *User config only* (never read from a workspace): `trusted_workspaces`,
    `lsp_servers`.
  - *Budgets and limits, lower only*: `max_turns`, `max_tokens`,
    `max_session_tokens`, `defer_mcp_tools_eager_bytes`.
  - *Safety checks, stricter only*: `verify_gate` and `stale_results_stop`
    may be turned on when the user left them off, or given a lower nonzero
    value, but never `0` (off) or a higher value; `checkpoints` may not be
    turned off (AC48).
  - *Cost-raising, lower or off only*: `effort` may be set only to a known
    level (`low` < `medium` < `high` < `xhigh` < `max`; `none` counts as
    `high`, the provider default) no higher than the current one, so an
    unknown level is ignored; `thinking`, `wrap_up_on_limit` and
    `read_images` may be turned off but not on.
  - *Neither safety- nor cost-relevant, taken as written*: `stream`, `bell`,
    `thinking_indicator`, `pin_system_prompt`, `defer_mcp_tools`,
    `verify_prompt`, `parallel_reads`, `report_changed_files`,
    `argument_repair`, `grep_symbols`, `recall`, `compaction_file_lists`,
    `turn_meter`, `finish_checklist = true | false`.
  Each ignored loosening is reported with a notice naming the key
  ("ignoring `verify_gate` in …: workspace not trusted, …"), escaped
  like every warning (AC56). Environment variables and flags still override
  the result.
- **AC79** (review fix, iteration 662; amends AC54) Every place that prints
  model-, repository- or session-derived text to a terminal escapes
  control, bidi and invisible characters (GRAFT-0091, GRAFT-0130): run
  warnings (`Event::Warning`, such as a malformed call naming an unknown
  tool), the run's stop reason, `oxgraft restore` and chat `/restore`
  messages (checkpoint labels), `oxgraft stats` model names, chat `/undo`
  lines and errors, `/commit` summaries, `/checkpoints`, `/diff` and
  `/resume` errors, session ids in status lines, `sessions prune` ids, the
  post-run change summary, and the restriction flags a resume keeps.
  `run -q` prints its answer, and `oxgraft diff` its patch, without escape
  sequences (escaped per line for `diff`) when stdout is a terminal, and as
  given when piped. `--json` output is unchanged.
- **AC80** (review fix, iteration 663) A numeric `OXGRAFT_*` environment
  variable (`OXGRAFT_MAX_TURNS`, `OXGRAFT_MAX_TOKENS`,
  `OXGRAFT_MAX_SESSION_TOKENS`, `OXGRAFT_CONTEXT_WINDOW`,
  `OXGRAFT_STREAM_MAX_SECS`) whose value is not a whole number in range
  (`200k`, `-5`, `1e6`), or an `OXGRAFT_STREAM` that is not a yes/no word,
  is a usage error naming the variable and its value ("oxgraft:
  OXGRAFT_MAX_SESSION_TOKENS=`200k` is not a whole number …", exit 2),
  as a bad `OXGRAFT_APPROVAL_MODE` is; it is never silently ignored. An
  empty value counts as unset.
- **AC81** (review fix, iteration 664) `chat` reads its messages as bytes:
  a line of input that is not valid UTF-8 is decoded lossily (invalid bytes
  become U+FFFD) with a warning, and the chat goes on with the following
  lines instead of ending with exit 2.
- **AC82** (iteration 716; GRAFT-0213, after Codewhale v0.10.5) When stdin
  is a terminal, a line read less than 750 ms after an approval prompt (a
  tool call or a sandbox expansion) was shown never answers it, whatever it
  says (`ok`, `sure`, `always`, free text): a notice names the line as
  typed before the prompt appeared and the prompt is shown again, with its
  own new 750 ms. So text typed or pasted while the agent worked (still in
  the terminal's queue or already buffered by the chat's reader) cannot
  approve or answer it. End of input still declines.
- **AC83** (iteration 716; GRAFT-0213) On Unix, input the terminal holds
  unread is discarded (`tcflush`, input queue) each time an approval prompt
  is shown. Windows has no safe call for it, so there, and wherever the
  discard fails, AC82's window alone sets such input aside.
- **AC84** (iteration 716; GRAFT-0213, keeps AC51) Answers that are not
  read from a terminal (`chat --approvals-from-stdin` with piped stdin) are
  taken as they come, with no window and nothing discarded.
- **AC85** (review-regress5, iteration 744; amends AC82-AC83) The `[e]dit`
  answer's "run instead:" line is read the way an approval prompt is: on a
  terminal, unread input is discarded when it is shown, and a line read
  less than 750 ms after it was never becomes the command; a notice names
  it and the line is asked again. End of input declines the call.
- **AC86** (iterations 892-893; GRAFT-0216, avoids a limitation codex
  fixed in rust-v0.176.0-alpha.36) `run`'s stdout may be a pipe its parent
  made nonblocking (the flag is inherited and left as it is). A full pipe
  never fails a write: Oxgraft waits briefly (1-20 ms) and resumes at the
  first unwritten byte, so every `--json` line arrives whole, exactly once
  and in order, and the run exits as it would on a blocking pipe. A write
  that waits can still be ended by SIGTERM/SIGHUP or a second Ctrl-C.
- **AC87** (iterations 892-893; GRAFT-0216) Any other error writing `run`'s
  stdout (the reader closed it, as in `oxgraft run --json … | head -1`; a
  full disk) never panics. Output stops there (nothing more is written to
  stdout), the run goes on to its end and is saved with the model's answer
  (`--resume` continues it; `--last-message` is still written), and one line
  on stderr says so: "oxgraft: stdout closed; output stopped and the run
  went on to its end (session <id>)", or "cannot write to stdout (<error>)"
  for another error.
- **AC88** (iterations 892-893; GRAFT-0216; extends AC2) A run that ended
  done but whose stdout reader went away exits **141** (128 + SIGPIPE, what
  a shell reports for a writer stopped by a closed pipe); another stdout
  write error exits 1. A run that stopped (3) or failed (1) keeps its code.
  Exit 101 (a panic) is never the result of a stdout write.
- **AC89** (iteration 893; GRAFT-0216) AC86-AC88 hold for all of `run`'s
  stdout: `--json` events, the `-q` answer and the streamed text of the
  human view (also used by `chat`, which carries on without stdout). One
  write holds one lock, so a line is never split between writers.
- **AC90** (review fix, iteration 905; GRAFT-0216; extends AC87-AC89) The
  stdout failure is reported exactly once, on stderr, whichever way the
  command ends. `chat` whose output stopped carries on without stdout and,
  when it ends, says "oxgraft: stdout closed; output stopped and the chat
  went on (session <id>)" (or "cannot write to stdout (<error>)") and exits
  as `run` does: 141 for a closed reader, 1 for another error, when it would
  have exited 0; otherwise its own code. A `run` or `chat` that fails after
  its output stopped prints its error and then "oxgraft: stdout closed;
  output stopped", keeping the failure's code. Windows has no SIGPIPE; the
  code is 141 there too, so scripts see the same value on every platform.

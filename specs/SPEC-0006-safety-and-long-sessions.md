---
id: SPEC-0006
title: Sandbox, interrupts, budgets, compaction
status: implemented
grafts: [GRAFT-0020, GRAFT-0021, GRAFT-0023, GRAFT-0025, GRAFT-0042, GRAFT-0076, GRAFT-0094, GRAFT-0133, GRAFT-0134, GRAFT-0148, GRAFT-0149, GRAFT-0157, GRAFT-0158, GRAFT-0159, GRAFT-0161, GRAFT-0168, GRAFT-0169, GRAFT-0174]
---

# SPEC-0006: Safety and long sessions

## What is guaranteed and what is a question (ADR 0020)

ADR 0020 (accepted 2026-12-12, option B; option C is the fallback) sets
the boundary. The containment guarantee for shell commands is the OS
sandbox (AC1, AC10) plus checkpoints for the workspace's own files. The
risk rails (AC6, AC13–AC15 and the target, signal and git rails after them)
are best-effort questions: they ask before commands that often do
irreversible damage, but they read shell text and are not a complete model
of the shell, so a command can reach the same effect in a form they don't
recognise. They are not a containment guarantee, and a criterion below that
says a form "asks" or is "never auto-allowed" describes the question, not
a boundary. A run where shell commands run without a person seeing each one
needs a working OS sandbox or an outer one it declares (AC435).

## Acceptance criteria

- **AC1** With `sandbox = "workspace_write"`, shell commands can write only in the
  workspace and a private /tmp and have no network; if no OS sandbox works on
  the machine, the command is refused (fail closed).
- **AC2** The first Ctrl-C stops the run before the next model turn or tool call
  and kills a running shell command within ~200 ms; the second exits with 130.
- **AC3** Resuming a session whose last assistant message has unanswered tool
  calls first closes them with error results.
- **AC4** `max_session_tokens` stops a run at the start of the next turn once
  input + output tokens exceed it.
- **AC5** When a turn's context exceeds 80% of `context_window`, the model writes
  a handover summary and the session continues from task + summary; history is
  never edited in place. Every successful compaction emits a
  `context_compacted` event with its `reason` (`threshold`, `overflow` or
  `manual`), the number of messages summarised and estimated history tokens
  before and after, besides the `warning` (GRAFT-0154).
- **AC6** Under `ordered_rules`, shell commands that download and execute code,
  delete recursively with force, write to raw disks, format filesystems, or use
  sudo are never auto-allowed by a rule or by an earlier "always" answer; each
  one is asked about with its reason (`ApprovalRequested.risk`). A deny rule
  still wins.
- **AC7** When a sandboxed shell command fails with a write denial (read-only
  file system, permission denied) or, without network, a DNS/network error, the
  result ends with a note that the sandbox likely caused it and that the model
  should tell the user rather than retry. The sandbox is never widened
  automatically.
- **AC8** Chat `/compact` compacts the session immediately, the same way as
  automatic compaction; an empty session is left alone.
- **AC9** Shell commands run by the model get no environment variable whose
  name contains KEY, TOKEN, SECRET, PASSWORD, PASSWD or CREDENTIAL, unless it
  is listed in `OXGRAFT_SHELL_ENV_KEEP`.
- **AC10** Under `workspace_write`, these stay read-only inside every writable
  root: `.git` (and, for a git worktree, the gitdir and common dir its `.git`
  file names, when writable), `.oxgraft`, `.agents`, `.claude`, `.codex`,
  `.gemini`, `.github/workflows`, `.aws`, `.mcp.json`, `AGENTS.md`, `CLAUDE.md`
  and `GEMINI.md`. Ordinary files stay writable and `git status`/`git diff`
  work; `git commit` from a sandboxed command fails. A path listed explicitly
  as writable stays writable. On Linux only paths that exist are protected.
- **AC11** On Linux, `bwrap` is taken from `/usr/bin/bwrap`, `/bin/bwrap`, then
  PATH, and a candidate is skipped when it is (through symlinks) inside the
  workspace or a writable path, or when the file or any directory above it is
  not owned by root or is group- or world-writable. If no trusted `bwrap` is
  found, commands are refused as when it is missing, naming the skipped paths.
  `doctor` shows the sandbox program in use.
- **AC12** An approval covers the file as it was when the prompt opened: if an
  `edit` or `write` target appears, disappears, changes, or is re-pointed by a
  symlink while the prompt is open, nothing is written and the model is told
  to read it again.
- **AC13** `--yes` approves `ask` actions except risk-rail shell commands,
  which are declined with a message telling the model why; `--yes-risky`
  (which requires `--yes`) approves those too. The rails are questions, not a
  boundary (ADR 0020): a run that approves shell commands without a person
  and has no working OS sandbox and no declared outer sandbox warns now and
  will refuse them in a later release (AC435).
- **AC14** Shell commands that fetch from the network (`curl`, `wget`, `nc`,
  `ncat`, `netcat`, and PowerShell's `Invoke-WebRequest`/`iwr`/
  `Invoke-RestMethod`/`irm`), anywhere in the line, behind wrappers or later in
  a pipeline, are risk rails: asked every time, never covered by "always" or
  `inert_reads`, declined under `--yes`; the reason suggests the `web_fetch`
  tool for reading URLs.
- **AC15** A shell command containing hidden characters (controls other than
  tab/newline/CR, bidi controls, zero-width and invisible formatting
  characters, Unicode tags) is a risk rail: asked every time with the text
  escaped, never covered by "always", declined under `--yes`. Zero-width
  joiners and variation selectors inside emoji sequences are allowed.
- **AC16** Every gated tool call emits one `approval_resolved` event, including
  calls allowed without asking, and it names who decided in `decided_by`:
  `policy` (a rule or the approval strategy), `session` (an earlier "always"
  answer), `user` (the approver was asked), `hook` (a pre_tool hook) or
  `guard` (a safety check after the answer, such as the file changing while
  the prompt was open). A log reader can list everything that ran unasked.
- **AC17** At the approval prompt the user can edit a shell command instead of
  answering yes or no. The edited command runs in place of the model's and is
  checked again from the start: hooks, deny rules and risk rails all apply, and
  only a plain `ask` counts as already answered. The model's tool call stays in
  the history as it wrote it, and the tool result begins by saying what ran
  instead. `approval_resolved` reports `edited` for the original call. An edit
  answer for a tool that has no command counts as a decline.
- **AC18** With `context = "trace_compaction"` (profile `trace-compaction`),
  compaction makes no model call: the oldest ~20% of the history (estimated
  tokens), never the last six messages, is replaced by one user message with
  the task and a trace (user and assistant text, commands run, todo changes,
  other tool calls, failed ones marked, and the last successful read or update
  of each file; no tool output). The span ends just before an assistant
  message, so a tool call is never separated from its result, and the kept
  messages follow unchanged, provider blocks included. If nothing can be
  traced, the model summary of AC5 is used (ADR 0012).
- **AC19** With `context = "summary_with_trace_fallback"` (profile
  `summary-fallback`), compaction asks for the model summary of AC5; when it
  fails (the call errors, or the reply is cut off, empty or calls a tool), the
  whole history except its last six messages (more if needed to start at an
  assistant message) is replaced by the trace of AC18, with a warning naming
  why the summary failed. Other context strategies keep the
  full history when the summary fails (ADR 0012).
- **AC20** With `compact_at = N` (off by default), a request that used more
  than N tokens triggers compaction even when 80% of the context window is
  further away; the earlier of the two points wins, and the thrash breaker
  and all other compaction behaviour are unchanged.
- **AC30** Under `workspace_write`, a directory between a writable root and a
  protected path below it (`.github` for `.github/workflows`, or the
  directories above the target of a symlinked protected path) can't be
  renamed, removed or replaced by a sandboxed command, so the protected path
  can't be carried away and re-created writable. Files inside it stay
  writable. On macOS a missing such directory can't be created either.
- **AC31** On Linux, an empty placeholder Oxgraft creates for a missing
  protected path is removed only when no sandboxed command of any Oxgraft
  process in the workspace may still have it mounted (a shared lock on
  `.oxgraft/placeholders.lock`, held by every user; removal needs it
  exclusively); otherwise it is left in place, empty. When the lock can't be
  taken in time, the command is refused.
- **AC44** Under `workspace_write`, a symlink on the way to a protected name in
  a writable directory (`CLAUDE.md -> AGENTS.md`, `.claude -> cfg/claude`,
  `.github -> gh`) can't be removed, renamed or replaced by a sandboxed
  command. On macOS Seatbelt denies writes to the link path itself; on Linux,
  where bubblewrap can't protect a symlink, sandboxed commands are refused
  with a message naming the link. A protected name listed explicitly as
  writable is exempt.
- **AC45** Every placeholder of AC31 is recorded in `.oxgraft/placeholders`
  when created. Whenever a guard of any Oxgraft process gets the lock
  exclusively, it removes every recorded placeholder that is still empty (and
  is a path between a writable root and a protected path), not only its own,
  so placeholders left while processes overlapped, or by a crash, don't stay.
  A file or directory Oxgraft did not create is never removed.
- **AC46** Inside the bubblewrap sandbox `.oxgraft/placeholders.lock` is
  replaced by `/dev/null`, so a sandboxed command, even one running as root,
  can't take or hold the lock of AC31.
- **AC34** The network rail of AC14 finds the fetcher after leading
  redirections (`2>/dev/null curl …`, `>/dev/null curl …`, `</dev/null wget …`,
  `&>f`, `2>&1`, `{fd}>f`, with the target attached or as the next word) and
  inside function bodies (`function f { curl …; }`, `f() { curl …; }`); the
  redirection target and the function name are not taken as the command.
- **AC35** A shell deny rule also applies to the command inside a process
  substitution (`cat <(git push)`, `tee >(git push)`) or command substitution,
  after leading redirections (`2>/dev/null git push`, `>/tmp/x git push`), in a
  function body (`function f { git push; }`, `f() { git push; }`) and in a
  `case` arm (`case x in x) git push;; esac`), whatever allow rule matches the
  line; process substitution, like `$(`, is at least `ask`. None of these
  forms, nor a part starting with a shell keyword, gives an "always" key.
- **AC36** The network rail of AC14 reads Windows paths and module-qualified
  cmdlets as the program they name: `C:\Windows\System32\curl.exe …`,
  `& 'C:\…\curl.exe' …`, `Microsoft.PowerShell.Utility\Invoke-WebRequest …`,
  and wrappers given by a Windows path (`C:\Windows\System32\cmd.exe /c curl …`).
- **AC40** With `recall = true` (off by default), before compaction replaces
  the history the replaced messages are appended unchanged (provider blocks
  and `<untrusted>` fences included) to `<session id>.archive.jsonl` next to
  the session file, one `{index, message}` line each, numbered on from what
  the archive already holds. If the archive can't be written, compaction
  does not happen: a warning names the archive and the history is left as it
  was (checked before the summary call, and again when writing).
- **AC41** Once a session has archived messages, the model gets a `recall`
  tool (top level only). With `query` it returns up to 8 archived messages
  matching the words case-insensitively, ranked by distinct words matched,
  then by matches, then most recent, each as a numbered excerpt of a few
  hundred characters; with `from`/`to` it returns up to 10 archived messages
  in full (8,000 characters each, 24,000 in all). A cut of text that held an
  `<untrusted>` fence is returned inside a fence of its own whose closing tag
  can't be forged from inside.
- **AC42** After a compaction that archived messages, the handover message
  says which archive numbers it replaced, that `recall` can recover exact
  details the summary dropped, and lists a mechanically built anchor index:
  the user messages, each file the tools named (`path`/`file_path`), and
  failed calls, by archive number.
- **AC43** Ephemeral sessions and subagents archive nothing and are not told
  about `recall`. A fork gets a copy of its source's archive; `prune` deletes
  a session's archive with the session.
- **AC50** Shell rules match each part as the shell reads it, after quote
  removal and backslash escapes (`"git" push`, `gi't' push`, `\git push`,
  `git "push"`, `git pu\sh`), as well as its raw text, so a deny rule can't be
  beaten by quoting, whatever allow rule matches the line; a part whose command
  word is quoted or escaped is at least `ask`. `trap ARG SIGNAL…` is read as
  code-evaluating, like `eval` (`trap 'git push' EXIT` is denied by a deny on
  `git push*`; an expansion in `ARG` is uninspectable), and gives no "always" key.
- **AC60** A `compact_at` below the estimated size of the system prompt and
  tool definitions plus 2,000 tokens of headroom is ignored for the run, with
  one warning naming the smallest useful value, and compaction falls back to
  80% of the context window instead of compacting every turn.
- **AC51** Shell rules also match a `git` call with its global options removed
  (`-c k=v`, `-C dir`, `--git-dir[=]d`, `--work-tree[=]d`, `--namespace`,
  `--config-env`, `--no-pager`, `-P`, `-p`, `--bare`, the pathspec flags …),
  so `git -c x=y -C dir --no-pager push` is denied by a deny on `git push*`,
  directly, behind wrappers and inside substitutions.
- **AC52** After an unknown option before the subcommand (`git --frob x push`),
  every later word is tried as the subcommand: a deny rule matching any of
  those views denies, and with any shell deny rule starting with `git` the
  call is at least `ask`.
- **AC53** Config that makes git run a program (`-c`/`--config-env` with a key
  such as `alias.*`, `core.pager`, `pager.*`, `core.sshCommand`,
  `core.editor`, `core.fsmonitor`, `core.hooksPath`, `diff.*.textconv`,
  `filter.*`, `credential.*`, `gpg.*`, `sequence.editor`, `include.path`,
  matched case-insensitively), and `--exec-path=DIR`, is at least `ask`. The
  value is checked as a shell script (a non-`!` alias as `git VALUE`); a value
  that can't be read (`--config-env`, `--exec-path`, an expansion) is denied
  when any shell deny rule exists. A `git` call with global options gives no
  "always" key.
- **AC70** The floor of AC60 is judged each turn against the tool
  definitions that turn sent, so it follows tools added or revealed during the
  run (deferred MCP tools found with `tool_search`, `recall` after a
  compaction): a cap is used while it is above the floor and ignored once it
  is below it. The warning is given at most once per run.
- **AC71** Each placeholder of AC45 is recorded with the device and inode it
  was created with, and is removed only while the path still has them: a
  user's own empty file or directory with a protected name, named by a
  tampered or committed record (another identity, or an entry without one), is
  never removed, and such entries are dropped from the record.
- **AC54** Quote removal (AC50) also decodes ANSI-C (`$'…'`, with bash's
  backslash escapes: `git p$'\x75'sh` is `git push`) and locale (`$"…"`)
  quoting. A word containing a parameter expansion (`$X`, `${X}`, `$@`,
  `${IFS}`), a substitution, an unquoted glob (`*`, `?`, `[…]`) or an unquoted
  brace list (`{a,b}`, `{1..3}`) can become anything there: the part is denied
  when any shell deny rule could match it with those spans replaced by any
  text (`git p${X}ush`, `g${X}it push`, `git${IFS}push`, `{git,push}`,
  `/usr/bin/gi[t] push`, `"$X" push` against `git push*`), and a part whose
  command word, or the subcommand of a subcommand tool (`git`, `cargo`,
  `make` …, past git's global options), is not literal is at least `ask`.
  Expansions and globs in other arguments (`echo "$HOME"`, `ls *.rs`) don't
  ask.
- **AC55** Shell rules also match each part with its command word replaced by
  its program name (base name, lowercased, `.exe` removed, read as a POSIX path
  and as a literal Windows path): `/usr/bin/git push`, `./git push`,
  `C:\x\git.exe push` and `/bin/rm -rf x` meet a deny on `git push*` or
  `rm -rf*`, directly, behind wrappers, in `bash -c`, substitutions, groups
  and `trap`. A path-qualified, `.exe`, differently cased or glob command word
  of a tool whose subcommand matters (`/usr/bin/git status`) gives no "always"
  key.
- **AC56** A non-`!` alias's expansion is checked as a full git call of its
  own, global options included, followed along a chain of aliases (at most 8)
  with the call's arguments: `git -c alias.p='-C . push' p`,
  `git -c alias.p='--no-pager push' p` and
  `git -c alias.a='-C . b' -c alias.b=push a` are denied by a deny on
  `git push*`. git's config and program variables set as leading assignments
  or through `env` on a git part (`GIT_CONFIG_COUNT`/`GIT_CONFIG_KEY_n`/
  `GIT_CONFIG_VALUE_n`, `GIT_CONFIG_PARAMETERS`, `GIT_SSH_COMMAND`, `GIT_SSH`,
  `GIT_PAGER`, `GIT_EDITOR`, `GIT_SEQUENCE_EDITOR`, `GIT_ASKPASS`,
  `GIT_EXTERNAL_DIFF`, `GIT_PROXY_COMMAND`, `GIT_EXEC_PATH`,
  `GIT_TEMPLATE_DIR`) are read like `-c` config (AC53): at least `ask`, never
  an "always" key, a program value checked as a script and an unreadable one
  denied when any shell deny rule exists; an alias defined through the
  environment is denied when any shell deny rule starts with `git`.
- **AC57** Views derived from a shell part (quotes removed, git options
  removed, the command word's base name, expansions as wildcards) are matched
  only against rules whose tool names `bash`, not against the catch-all `*`
  path rules: `git commit -m "document how to fill .env"`,
  `echo 'cp .env.example .env'` and `git log --grep='.env'` are not denied by
  the default `*.env` rule. The raw text of each part still meets every rule,
  and the part's file arguments meet the path rules as words (AC94).
- **AC58** The command word of a part is the first word after its leading
  assignments and redirections: a quoted assignment value
  (`RUSTFLAGS="-D warnings" cargo build`, `CC='gcc -m32' make`) does not make
  the command word count as quoted.
- **AC59** The program-running keys of AC53 are an explicit list, not
  prefixes: `alias.*`, `include.path`, `includeIf.*.path`, `core.pager`,
  `pager.*`, `core.editor`, `sequence.editor`, `core.sshCommand`,
  `core.fsmonitor`, `core.hooksPath`, `core.askPass`, `core.gitProxy`,
  `core.alternateRefsCommand`, `init.templateDir`, `diff.external`,
  `diff.*.textconv`, `diff.*.command`, `difftool.*.cmd|path`,
  `mergetool.*.cmd|path`, `merge.*.driver`, `filter.*.clean|smudge|process`,
  `credential[.*].helper`, `gpg[.*].program`, `uploadpack.packObjectsHook`,
  `remote.*.uploadpack|receivepack|vcs`, `url.*.[push]insteadOf`,
  `sendemail.*`, browser, man, hook and trailer commands, plus
  `protocol[.*].allow=always` and `submodule.*.update=!cmd`. Harmless keys
  (`core.quotepath`, `diff.renames`, `diff.noprefix`, `protocol.version`,
  `remote.origin.url`, `merge.conflictstyle`, `submodule.recurse`) don't ask.
  A hooks or template directory or an included file (`core.hooksPath`,
  `init.templateDir`, `include[If].path`, other than `/dev/null`) can't be
  read, so it is denied when any shell deny rule exists.
- **AC80** `sandbox_network` (GRAFT-0174, ADR 0013) is empty by default, and
  then a sandboxed command has no network, exactly as before. A non-empty list
  only adds hosts to a sandbox without network (`Confinement::Restricted`
  gains `allowed_hosts`); unconfined runs and the strategy id are unchanged.
- **AC81** An entry is a host name or `*.` plus a host name (subdomains only,
  not the name itself, not lookalikes); case and a trailing dot are ignored.
  An entry may end in `:port`, which only adds that port for `CONNECT`
  (AC121). URLs, IP addresses, other wildcards, `localhost` and cloud metadata
  names are a config error.
- **AC82** With a non-empty list, sandboxed commands get `HTTP_PROXY`,
  `HTTPS_PROXY`, `ALL_PROXY` (and lowercase) pointing at Oxgraft's proxy and
  an empty `NO_PROXY`. The proxy relays `CONNECT host:port` and absolute-URI
  `http://` requests to listed hosts (with the checked `Host` header, no
  `Proxy-*` headers); any other host gets `403` with a body naming the host and
  `sandbox_network`, and the bash result ends with a note listing refused hosts.
- **AC83** The proxy refuses IP literals in any spelling, cloud metadata
  names, names that resolve only to loopback, link-local, unspecified,
  multicast or metadata addresses, and requests that are not proxy requests.
- **AC84** On Linux the sandbox keeps `--unshare-net`; the forwarder is bound
  in read-only after every other mount, and the command runs under the
  forwarder, which listens on 127.0.0.1 inside the sandbox and hands each
  connection to the proxy over a socket pair it gets as stdin. In the
  real sandbox, `curl` reaches a listed host over HTTP and through `CONNECT`, a
  non-listed host gets 403, and bypassing the proxy reaches nothing. On macOS
  the Seatbelt profile allows outbound connections only to the proxy's
  loopback port.
- **AC85** A workspace's `sandbox_network` is read only when the workspace is
  trusted (and then adds to the user's list); otherwise it is ignored with a
  warning.
- **AC86** The sandbox note in the system prompt names the hosts reachable
  through the proxy instead of saying network is blocked.
- **AC87** When the proxy can't start (e.g. an invalid allowlist) or no
  forwarder is available, sandboxed commands are refused and not run.
- **AC90** A redirection may stand anywhere in a simple command: shell rules
  also match each part with every redirection and its target removed
  (`[n]>`, `>>`, `<`, `<<<`, `&>`, `>&n`, `n<&m`, attached or not), so
  `git 2>&1 push`, `git -C . 2>/dev/null push`, `git <<<x push` and
  `rm 2>/dev/null -rf x` meet a deny on `git push*` or `rm -rf*`, directly,
  behind wrappers, in `bash -c` and in substitutions (attached forms and
  `>|`: AC110).
- **AC91** A command word naming one of git's exec-path programs
  (`/usr/lib/git-core/git-push`, `…/libexec/git-core/git-push`, `git-push`
  on `PATH`, `git-push.exe`) is also read as `git SUB` (`git push`), for the
  names of AC114.
- **AC92** More launchers are read as wrappers (GRAFT-0117): `find … -exec`,
  `-execdir`, `-ok` and `-okdir` `CMD … ;|+` (each command; `-exec {} …` is
  uninspectable), `unshare`, `nsenter`, `chroot DIR CMD`, `strace`,
  `runuser -u USER CMD` (else `-c CMD` like `su`), `firejail`, and GNU
  `parallel CMD ::: ARGS` (each argument appended to the command or put in
  place of `{}`, run as a script; with no command, each argument is a command
  line; arguments from files or stdin with no command are uninspectable), in
  addition to `nice`, `ionice`, `chrt`, `taskset`, `setsid`, `stdbuf`,
  `flock`, `watch`, `script -c`, `su -c`, `sudo` and `doas`. Without a
  command, `chroot`, `unshare` and `nsenter` start a shell reading stdin and
  are uninspectable. Arguments known only at run time: AC111.
- **AC93** git's config and program variables of AC56 set by an earlier part
  of the same command line (`export`, `declare -x`, `typeset -x`,
  `local -x`, `readonly -x`, or a part of assignments only, as for
  `VAR=…; export VAR` or `set -a`) apply to every later git part, also behind
  wrappers: `export GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=alias.p
  GIT_CONFIG_VALUE_0=push; git p` and `export GIT_SSH_COMMAND='git push';
  git fetch` are denied by a deny on `git push*`, and
  `export GIT_PAGER=cat; git status` is at least `ask`, like
  `GIT_PAGER=cat git status`. Variables set as assignments on a wrapper
  (`GIT_SSH_COMMAND=… timeout 5 git fetch`) reach the command it runs.
  Values set without an assignment word: AC112.
- **AC94** The catch-all `*` path rules (the default `*.env` deny) are also
  matched against each word of a shell part that may name a file, with quotes
  removed: `cat '.env'`, `cat ".env"`, `cat .e''nv`, `cat < '.env'` and
  `docker run --env-file='.env' x` are denied like `cat .env`. Words that are
  free text are not paths: words with whitespace, glob characters or
  expansions, the arguments of `echo`/`printf`, the value of a text option
  (`-m`, `--message`, `--grep`, `-e`, `--format` …) and the pattern operand of
  `grep`, `rg`, `sed`, `awk` and the like, so the commands of AC57 stay
  allowed. Which short options are text, and form arguments: AC113.
- **AC110** (extends AC90) An unquoted redirection operator ends a word even
  with no space before it, and `>|` (noclobber) is a redirection, not a pipe:
  `git>out push`, `git<x push`, `git<<<x push`, `git&>out push` and
  `git >|out push` meet a deny on `git push*` like `git push`, and an
  attached target is a file argument for AC94 (`cat<'.env.local'`). A `>` or
  `<` escaped with a backslash is a literal, so `echo \>&git push` and
  `echo \>|git push` still run `git push` as a second command.
- **AC111** (extends AC92) Words a launcher adds when it runs are any text
  (like an expansion, AC54): `find`'s `{}` stands for every file found and
  every starting point (`find push -maxdepth 0 -exec git {} \;`); in GNU
  `parallel`, every replacement string other than a plain `{}` replaced by a
  known argument (`{1}`, `{.}`, `{/}`, `{//}`, `{/.}`, `{#}`, `{%}`, `{-1}`,
  `{2.}`, `{=perl=}` …) and every argument from stdin or a file
  (`echo push | parallel git`, `parallel git :::: f`), with no argument
  appended when a replacement string is present; and `xargs` arguments from
  stdin, in place of `-I STR`/`-i` or appended (`echo push | xargs git`). All
  of these meet a deny on `git push*`. `parallel -I STR` is uninspectable.
- **AC112** (extends AC93) A part that may set or export one of git's config
  or program variables with a value that can't be read makes every later git
  part read as if `GIT_CONFIG_PARAMETERS` were set to an expansion: at least
  `ask`, and denied when any shell deny rule exists. That is any mention of
  such a variable outside a `NAME=VALUE` word (`printf -v GIT_X …`,
  `read GIT_X`, `mapfile GIT_X`, `declare -n r=GIT_X`,
  `eval "export GIT_X=…"`, a bare `export GIT_X` or `declare -x GIT_X`
  whose value no earlier `GIT_X=…` gave), a variable name that is an
  expansion in `export`/`declare`/`typeset`/`local`/`readonly` (or any
  expansion in a nameref), and an expansion among the operands of `read`,
  `mapfile`/`readarray` or `printf -v`. `VAR=…; export VAR` keeps AC93.
- **AC113** (extends AC94) Short text options are per program: `-m` for
  version-control and container tools (`git`, `hg`, `docker` …), `-e` for
  pattern and script tools (`grep`, `sed`, `perl`, `node` …), `-c` for shells,
  `python` and `git`, `-F` for `awk`, `-S`/`-G` for `git`; for any other
  program the value is a file argument, so `dotenv -e .env.local -- printenv`
  and `grep -F KEY .env -c` meet the default `*.env` deny. A value attached
  to a short option (`curl -d@.env`, `curl -T.env`) and the file of a form
  argument (`@.env`, `f=@.env`, `f=<.env`, `f@.env`, as curl and httpie read
  them) are file arguments too.
- **AC114** (amends AC91 and AC94) `git-SUB` is read as `git SUB` when SUB is
  one word (`git-push`, `git-lfs`) or one of git's own dashed commands
  (`git-cherry-pick`, `git-upload-pack` …); a longer dashed program
  (`git-push-helper status`) is a program of its own and isn't denied by
  `git push*`. The first operand of `jq`, `yq`, `gojq` and `jaq` is a filter,
  not a path (after yq 4's `e`/`eval`/`ea`/`eval-all`), so
  `jq '.env' config.json` and `yq .env compose.yaml` stay allowed while
  `jq . .env.local` is denied.
- **AC100** A sandboxed command can't reach the host's unix sockets (D-Bus,
  docker.sock, ssh and gpg agents), with or without network. Linux: bubblewrap
  loads a seccomp filter (`--seccomp`) for the forwarder and the command that
  refuses `socket(AF_UNIX)` and `socketpair(AF_UNIX)` other than stream and
  seqpacket pairs with `EAFNOSUPPORT` (AC122), and `io_uring_setup` and other ABIs' calls
  with `ENOSYS`; where its system-call numbers aren't known (not x86_64,
  aarch64 or riscv64) the sandbox is refused. macOS: a profile without network
  allows no unix sockets (no mDNSResponder lookups either). The sandbox note in
  the system prompt says so.
- **AC101** The proxy relays one plain-HTTP request per connection: the
  rewritten head (AC120) and exactly `Content-Length` body bytes, then only
  the answer; nothing the client sends after it reaches the upstream, so a
  second plain-HTTP request can't name another `Host` at the same address. A
  request with `Transfer-Encoding` gets `501`. A `CONNECT` tunnel carries
  whatever the client sends: through one to a listed host on a shared CDN or
  virtual-hosting front, TLS SNI (or plain HTTP, at a port listed with
  `host:port`) can still name other sites served there; that is inherent to a
  host allowlist, and AC121 keeps tunnels to TLS ports by default.
- **AC102** In a proxied command, inherited proxy settings that tools prefer
  over `HTTPS_PROXY` are removed (names ending in `_proxy`, `-proxy` or
  `noproxy`, `CLOUDSDK_PROXY_*`, `GIT_PROXY_COMMAND`; not `GOPROXY` or
  `GONOPROXY`); `npm_config_proxy`, `npm_config_https_proxy`,
  `YARN_HTTP(S)_PROXY` point at the proxy and `npm_config_noproxy` is empty;
  Java proxy properties in `JAVA_TOOL_OPTIONS`, `_JAVA_OPTIONS` and
  `JDK_JAVA_OPTIONS` are replaced with the proxy's.
- **AC103** A proxy serves at most 64 connections at once (more get `503`),
  a request head must arrive within 30 s in all, a relay with no bytes either
  way for 5 minutes is closed, and a connection whose thread can't start is
  closed without stopping the proxy.
- **AC104** Each proxied command has its own way to the proxy (Linux: a socket
  pair; macOS: a loopback port); the hosts refused through it are noted in
  that command's result only. A background command's refusals are added to
  its own output as they happen.
- **AC105** The proxy also refuses IPv6 forms of blocked IPv4 addresses
  (IPv4-compatible, NAT64 `64:ff9b::/96` and the whole `64:ff9b:1::/48`, 6to4)
  and broadcast; private ranges (RFC 1918, ULA, CGNAT) stay reachable through
  a listed name. A non-ASCII `sandbox_network` entry is a config error asking
  for its punycode form. Credentials in an absolute URI get `400` (send an
  `Authorization` header); the request path and query are forwarded byte for
  byte.
- **AC106** The forwarder is the `oxgraft` binary opened at startup: when the
  file at its path is replaced or removed during a session, the sandbox gets a
  copy of the opened one (`--file`); when it can't be opened at all, proxied
  commands are refused with a message saying so.
- **AC107** The proxy creates no files: nothing of it is left in the temp
  directory after a session.
- **AC120** The proxy refuses with `400`, before connecting anywhere, a
  request head that a server could split differently from it: a line ending
  other than CRLF (a bare LF or CR), any other control character (a tab only
  inside a header value), a folded header line (starting with a space or
  tab), a header line that isn't `name: value` with a token name (no space
  before the colon), or a `Content-Length` that isn't plain digits. So no
  second request can follow the first in the bytes the upstream gets.
- **AC121** `CONNECT` goes to port 443 of a listed host; another port only
  when an entry names it (`registry.corp:8443`, `*.corp.example:8443`).
  Otherwise the tunnel gets `403` naming `host:port` and the config key, and
  `host:port` is reported as refused, since a tunnel to a plain-HTTP port
  (`CONNECT allowed:80`) would carry requests naming any host served there.
  Plain `http://` requests go to a listed host on any port (AC101).
- **AC122** The unix-socket refusal of AC100 covers a command's own sockets
  too (one bound in the sandbox's private `/tmp`, Python multiprocessing's
  `forkserver` start method), since the filter can't see paths and the
  host's sockets can be anywhere under the read-only `/`; stream socket pairs
  and pipes (multiprocessing's `spawn`) work. On Linux the refusal is
  `EAFNOSUPPORT` ("Address family not supported"), not a permission error, and
  a failed bash command whose stderr says so ends with a note naming the
  sandbox's unix-socket refusal and pipes or `spawn` as the way out. The
  sandbox note in the system prompt says no unix socket can be used, the
  host's or a command's own (also with network on Linux).
- **AC123** The forwarder's copy of AC106 (`--perms 0555 --file`) needs
  bubblewrap 0.5 or later: Oxgraft asks `bwrap --version` before using it, and
  with an older or unknown version the proxied command is refused with a
  message naming the replaced binary and asking to restart Oxgraft or install
  a newer bubblewrap. While the binary at its path is unchanged, any
  bubblewrap works (it is bound read-only).
- **AC124** The descriptors bubblewrap reads (the seccomp filter, the
  forwarder's copy) are close-on-exec in the Oxgraft process for good: a
  trusted `/bin/sh` opens them read-only from `/proc/<pid>/fd` at fixed
  numbers and `exec`s bubblewrap, so a program another thread starts at the
  same time (a language server, an MCP server, a hook, another sandboxed
  command) never inherits them, and inside the sandbox only stdio is open.
  When the shell isn't trusted (GRAFT-0134 rules) or `/proc/<pid>/fd` doesn't
  lead to the descriptor, the sandbox is refused.
- **AC130** (GRAFT-0178, trial) `sandbox_expansion` is off by default and
  only the user config or a trusted workspace can turn it on. Off, a
  sandbox refusal is reported exactly as before and no one is asked.
- **AC131** On, a sandboxed `bash` call of the main agent that failed because
  the sandbox refused a write or a host offers one expansion: the refused
  path if it exists (a directory or one file), else the existing directory it
  would be created in; or the refused `host` / `host:port` in
  `sandbox_network` entry form, let through the egress proxy. Paths come
  first; at most four refused entries are looked at; subagents' calls are
  never offered one.
- **AC132** Refused before anyone is asked, each with the reason in the
  result and an `approval_resolved` (`deny`, `decided_by: "policy"`,
  `expansion` naming the entry): a relative path; a path (as given or as it
  resolves) with a protected name among its parts (`.git`, `.oxgraft`,
  `.agents`, `.claude`, `.codex`, `.gemini`, `.aws`, `.ssh`, `.gnupg`,
  `.github/workflows`, `AGENTS.md`, `CLAUDE.md`, `GEMINI.md`, `.mcp.json`);
  `/` and top-level directories; `/proc`, `/sys`, `/dev`; anything inside the
  workspace or holding it; the home directory or anything holding it; shell
  startup files, git and Oxgraft config, `~/.local/bin`, `~/.cargo/bin` and
  the user config directory, or anything holding them; a path already
  writable; a path whose directory doesn't exist. Hosts: IP addresses,
  `localhost`, metadata names, wildcards, invalid names or ports, hosts
  already allowed, or a sandbox with full network.
- **AC133** Only a person approves: when the approver isn't a person
  (`--yes`, `--yes-risky`, a fixed answer, headless runs) the expansion is
  declined without asking, with an `approval_resolved` (`deny`, `policy`,
  `expansion`) and a note in the result saying no one could approve it.
- **AC134** On a yes the same call is checked again from the start (loop
  guard, pre_tool hooks, rules, risk rails, and the approval prompt when its
  decision is `ask`) and, if allowed, runs once with the sandbox's writable
  roots or proxied hosts extended by exactly the grant. Its result starts
  with a note naming what was refused, what was allowed and for how long. A
  refusal in the re-run is reported, not offered again.
- **AC135** The question is an `approval_requested` with `expansion` set
  (`write <absolute path>` or `network <host[:port]>`), answered by an
  `approval_resolved` with the same `expansion` (`allow` or `ask_declined`,
  `decided_by: "user"`). The terminal prompt names the refused entry, the
  command and exactly what would be allowed, with control, bidi and
  invisible characters escaped, and offers yes (this command only), always
  for this session, or no.
- **AC136** "Always for this session" keeps the grant for every later `bash`
  call of the session without asking. It is never saved: a resumed or forked
  session, `/clear` and a new run start without it.
- **AC137** The `bash` tool reports what the sandbox refused a failed command
  to core (`ToolOutput::sandbox_denial`, ADR 0015), never to the model: the
  absolute paths on stderr lines saying "Read-only file system" or
  "Operation not permitted" (not "Permission denied"), the proxy's refused
  hosts, and, with no proxy and no network, the host in curl's "Could not
  resolve host" or Node's "getaddrinfo ENOTFOUND"; only valid entries.
- **AC138** The `approval_requested` and `approval_resolved` events gain the
  optional `expansion` field (protocol 1, append-only); events without it
  are unchanged.
- **AC139** A workspace that isn't trusted can't set `sandbox_expansion`; it
  is ignored with a warning naming it.
- **AC140** (review fix 313) A directory is offered only when nothing below
  it has a protected name of AC132 (another repository's `.git` directory or
  file, `.github`, agent config, keys): the sandbox keeps those read-only only
  at the top of each writable root. The check walks the directory without
  following symlinks and refuses the grant when a directory can't be read or
  it holds more than 10,000 entries. `.github` is itself a protected name
  (a grant on it could create `workflows`). An existing file is offered as
  that file, the narrowest grant.
- **AC141** (review fix 314) Oxgraft's data directory (memory notes,
  checkpoints) and user config directory are never made writable, nor
  anything holding them, in every location the CLI uses: `$OXGRAFT_DATA_DIR`,
  `$XDG_DATA_HOME/oxgraft`, `$XDG_CONFIG_HOME/oxgraft`,
  `%LOCALAPPDATA%\oxgraft`, `%APPDATA%\oxgraft`, `~/.local/share/oxgraft`,
  `~/.config/oxgraft` and `~/Library/Application Support/oxgraft`.
- **AC142** (review fix 315) Persistence and code-run locations are refused,
  allowlist-shaped where it is clean: under the home directory only plain
  paths may be granted (any hidden component is refused, which covers shell
  startup and logout files, `~/.config` (systemd user units, autostart),
  `~/.local` (bin, the Python user site), `~/.npmrc`, `~/.vimrc` and caches
  later installs trust), and `~/Library` and `~/AppData` are refused; every
  directory on `PATH` and anything holding one; `/etc`, `/usr` (so
  `/usr/local`), `/bin`, `/sbin`, `/lib*`, `/boot`, `/opt/homebrew`, `/nix`,
  `/snap`, `/var/spool`, `/var/lib`, `/var/db`, `/var/root`, `/Library`,
  `/System`, `/Applications`; and other users' home directories (`/home/*`,
  `/Users/*`, `/root` unless the home directory is in it).
- **AC143** (review fix 316) macOS firmlink forms are folded before every
  path check (top level, system directories, workspace, home, other users'
  homes, protected and already-writable paths): `/System/Volumes/Data/x` and
  `/private/x` are checked as `/x`, so `/System/Volumes/Data/Users/me/.zshrc`
  is refused like `/Users/me/.zshrc`. The grant keeps the path as resolved.
- **AC144** (review fix 317, amends AC134) The re-run is the call the loop
  guard just counted, so the loop guard neither blocks it nor counts it
  again; every other check of AC134 runs. After "no", "no", the third
  identical call's "yes" runs the command.
- **AC145** (review fix 318, amends AC136) "Always for this session" keeps
  the grant only when the re-run actually runs with it. When the re-run is
  refused (declined at its own approval prompt, a hook, a rule), no grant is
  kept and the result says the command did not run with the expansion.
- **AC146** (review fix 319, amends AC132 and AC135) A policy refusal's
  `expansion` names the entry as `write <path>` or `network <host[:port]>`,
  like an offer. Expansion decisions follow the call's own resolution and
  have ids of their own, `<call id>:expansion-<n>` (n from 1, in the order
  the entries are looked at); the re-run's checks use `<call id>:rerun`. So
  one approval id gets exactly one `approval_resolved` (an `edited` answer
  still adds one for the rewritten command). No event or field is renamed.
- **AC147** (review fix 320) Tested, not only claimed: the four-entry cap
  of AC131 (an acceptable fifth entry is never offered), subagents never
  being offered an expansion (a writing subagent sees its refusal as it
  was), and a host grant reaching the egress proxy on the re-run (the
  re-run's confinement proxies exactly that host, the next command's
  doesn't).
- **AC150** (review fix 325, amends AC140) A git directory is protected
  whatever it is called: a directory with a `HEAD` file beside `objects/`,
  `refs/`, `commondir`, `gitdir` or `config` (a bare repository such as
  `proj.git`, a `--separate-git-dir`, a linked worktree's git directory).
  It, any directory holding it, and any path inside it (its hooks, its
  config) are refused.
- **AC151** (review fix 326, amends AC132 and AC145) A path the user can't
  write to outside the sandbox (root-owned, a read-only mount, immutable) is
  refused before anyone is asked: a directory is tested by creating and
  removing a file in it, a file by opening it for appending. When the
  re-run's sandbox still can't be set up, `bash` fails with `error_kind`
  `sandbox_unavailable`; the command did not run, so no grant is kept and
  the result says the sandbox could not be set up with the expansion, not
  "Result of the re-run".
- **AC152** (review fix 327, amends AC134 and AC145) A command edited at the
  re-run's approval prompt is a new call: it is checked and run with the
  sandbox as it was before the expansion (session grants only), and no
  expansion is ever offered inside a re-run. Nothing is kept, and the result
  says the user edited the command at the re-run's prompt and that it ran
  (or was refused) without the expansion.
- **AC153** (review fix 328, amends AC142) Persistence locations outside the
  home directory are refused by class: everything under a Windows drive's
  `Users` as WSL mounts it (`/mnt/<letter>/Users/*`, the user's own profile
  included: startup folder, `AppData`, `.gitconfig`, PowerShell profiles),
  `/mnt/<letter>/Windows`, `ProgramData` and `Program Files*`, and the drive
  root itself (case-folded); `/run` and `/var/run` (so `/run/user/<uid>`)
  and `$XDG_RUNTIME_DIR` wherever it is; `/var/home/*` and every directory
  holding users' homes, each also as it resolves (`/home` → `/var/home`);
  and every other account's home directory from `/etc/passwd`, as it
  resolves, and anything holding one (top-level ones such as `/` and
  `/nonexistent` are left to the other checks).
- **AC154** (review fix 329, amends AC141) The configured `finish_checklist`
  file (GRAFT-0179) and its directory are protected like the user config
  directory: never made writable, nor anything holding them (its directory
  is left out when it is the home directory, which is never granted).
- **AC155** (review fix 330, amends AC136 and AC140) A path grant is checked
  again, with every check of AC132-AC154 (the walk included), once the
  expansion prompt has closed: if it no longer passes (a repository moved in
  while the prompt was open) or resolves elsewhere, nothing is re-run or
  kept, the result says so, and the expansion's `approval_resolved` is
  `deny` by `guard`. A session grant is checked the same way before each
  later `bash` call; one that no longer passes is dropped for the rest of
  the session with a `warning` and a note in that call's result, and the
  command runs without it.
- **AC156** (review fix 338, amends AC150) A git directory's `HEAD` may be a
  file or a symlink (`HEAD -> refs/heads/main`, a form git still accepts);
  the link is never followed, so a dangling one counts too.
- **AC157** (review fix 339, amends AC141) `$XDG_CONFIG_HOME`,
  `$XDG_DATA_HOME` and `$XDG_STATE_HOME` are protected whole, not only their
  `oxgraft` subdirectory: never made writable, nor anything inside them
  (another program's `git/config`, `systemd/user`, `autostart`) or holding
  them. With the default locations this changes nothing (they sit under
  hidden `~/.config` and `~/.local`, already refused); it matters when they
  are set outside home or to a non-hidden directory.
- **AC158** (review fix 348, amends AC157) `$XDG_CACHE_HOME` is protected
  whole the same way: other programs run code kept there unconfined
  (pre-commit's hook environments under `$XDG_CACHE_HOME/pre-commit`). The
  default `~/.cache` is hidden and already refused.
- **AC159** (GRAFT-0190, amends AC6) Destructive shell commands are risk
  rails by what they target, not only `rm -rf`: `rm`/`unlink`, `shred`,
  `truncate` and `dd of=` on a target outside the workspace (under home,
  `$HOME`, an absolute path other than a named one under `/tmp` or
  `/var/tmp`, a drive path, a `..` that climbs out, or a relative path after
  a `cd` that leaves the workspace or goes somewhere only known when it
  runs); recursive deletes (`rm -r` without `-f`, `find … -delete`,
  `find … -exec rm`), `shred`/`truncate` of many, and `chmod -R`,
  `chown -R`, `chgrp -R` also on the whole workspace (`.`, `a/..`, `find`
  from the root without a name test), a broad glob (`*`, `.*`, `./*`) or a
  path only known when it runs; `git clean` with `-x`/`-X`, or with a path,
  `-C` or `--work-tree` outside the workspace, unless it is a dry run. They
  are found behind wrappers, in `sh -c` payloads and in `find -exec`, and,
  like every rail, are asked every time and never approved by `--yes`
  (AC13). The rails don't know the workspace root, so an absolute path into
  it counts as outside.
- **AC160** (GRAFT-0190) A named path inside the workspace or under a temp
  directory adds no rail: `rm -r target/`, `rm -f "$TMP"`,
  `truncate -s 0 app.log`, `git clean -fd`, `git clean -n -x`,
  `find build -name '*.o' -delete`, `find . -name '*.pyc' -delete`,
  `chmod -R u+w scripts`, `rm -r /tmp/x`, and a non-recursive `chmod` of a
  file in home.
- **AC161** (review fix 373, amends AC159) A command or process substitution
  (`$(…)`, a backtick pair, `<(…)`, `>(…)`) in a target is a path only known
  when it runs, or a path outside the workspace when an argument in its own
  text is one (`$(echo ~)`, `$(ls -d ~/*)`), never a named path inside: `rm
  -r $(echo ~)`, `` rm -r `echo ~` ``, `rm -r "$(echo ~)/x"`, `find $(pwd)
  -delete`, `chmod -R 000 $(echo ~)`, `shred -u $(echo ~/.ssh/id_rsa)`, `git
  clean -fd $(echo ..)` and `cd $(echo ~) && rm -r x` are rails. The
  substitution's own commands are judged as well (`echo $(rm -r ~)`); one in
  single quotes or escaped is text.
- **AC162** (review fix 374, amends AC159) Behind `xargs` or `parallel`
  (arguments read from stdin, or a replacement string such as `-I{}`), a
  word read from stdin is a target nothing places, and every destructive verb
  given one is a rail, even a non-recursive `rm`: `find ~ | xargs rm -r`,
  `find ~ -type f -print0 | xargs -0 rm`, `printf '%s\0' ~ | xargs -0 rm -r`,
  `xargs rm -r <<< ~`, and also `find . -name '*.o' | xargs rm` (one
  question). So is a path only known when it runs there (`xargs sh -c 'rm
  "$@"' _`). `parallel rm ::: a.o b.o` names its targets and is judged by
  them.
- **AC163** (review fix 375, amends AC159) A `find` from the workspace root
  counts as named (AC160) only when its name test (`-name`, `-path`,
  `-regex` …) comes before its first action (`-delete`, `-exec`, `-ok` …)
  and its expression has no `!`, `-not`, `-o`, `-or` or `,`: `find . -delete
  -name x`, `find . ! -name x -delete`, `find . -name x -o -delete` and
  `find . -path ./keep -prune -o -delete` delete the whole workspace and are
  rails.
- **AC164** (review fix 377, amends AC159) A broad glob is one whose first
  component has a glob (`*`, `?`, `[…]`) or a sequence (`{a..z}`) and no
  literal run of two or more characters outside `[…]` and `{x..y}`, letters
  or not: `rm -r [a-z]*`, `rm -r *[a-z]*`, `rm -r {a..z}*` and `rm -r a*`
  are rails like `rm -r ?` and `rm -r [!.]*`; `rm -r *.o`, `rm -r src*` and
  `rm -r {build,dist}` are not.
- **AC165** (review fix 377, amends AC159) `builtin cd` and `command cd`
  leave the workspace like `cd`. A command word only known when it runs
  (`${RM:-rm} -r ~`, `"$r" -r ~` after `r=rm`, `$(which rm) -r ..`) is a rail
  when an operand is under home, the root, a drive root or a `..` that climbs
  out, or, with `-r`/`-R`/`--recursive`, anything but a named path inside;
  a named absolute path without `-r` (`"$PYTHON" /opt/x.py`) is not. `find
  … -exec` of a wrapper or shell whose command or script runs a destructive
  verb (`find ~ -exec sh -c 'rm "$1"' _ {} \;`) is a delete judged by
  `find`'s starting points and name tests.
- **AC166** (review fix 376, amends AC159) The approval policies `oxgraft`
  builds for a workspace (and `--yes`, the approval prompt and `approvals
  suggest`) know its root, the directory shell commands run in: an absolute
  path under it (on a component boundary, after any `..` in it) is judged
  like the relative path it names, and a `cd` to it or below doesn't leave
  the workspace. `cd /abs/ws && rm notes.txt`, `cd /abs/ws && find . -name
  "*.o" -delete` and `rm -r /abs/ws/target` add no rail; `rm -r /abs/ws`,
  `rm -r /abs/ws/*`, `rm -r /abs/ws/..`, `rm -r /abs/ws-old` and `cd /abs/ws
  && rm -r .` still do. A file system root (`/`, `C:\`) is never taken as
  the workspace root, and a policy built without one judges as before. The
  approval seam is unchanged: the root is given when the policy is built.
- **AC167** (review fix 382, amends AC165) A `cd` leaves the workspace for
  the rest of the line wherever it runs in the same shell: behind a reserved
  word (`if`, `then`, `else`, `do`, `while`, `until`, `!`, `time` …), in a
  brace group (`{ cd ~; rm -r x; }`, `{ cd /; } ; rm -r etc`), in `eval`
  (`eval cd /; rm -r etc`), behind `command`/`builtin` or in a `case` arm.
  `if cd ~; then rm -r x; fi`, `for d in a; do cd ~; rm -r x; done`,
  `while cd /; do rm -r etc; done`, `until cd ~; do :; done; rm -r x`,
  `else cd ~ && rm -r x` and `time cd /; rm -r etc` are rails. A `cd` in a
  new process (`sh -c 'cd ~'`, behind `xargs` or `timeout`) or in a
  substitution doesn't move the outer shell. Once `CDPATH` appears on the
  line (`CDPATH=/ cd etc`, `export CDPATH=/; cd etc`), every `cd` counts as
  leaving.
- **AC168** (review fix 383, amends AC159, AC163 and AC166) `$HOME` or
  `${HOME` followed by anything but a name character is under home whatever
  the operator does (`rm ${HOME:-x}/.bashrc`, `rm ${HOME%/}/.bashrc`,
  `shred -u ${HOME%/}/.ssh/id_rsa`, `truncate -s0 ${HOME?}/.bash_history`
  are rails; `$HOMEDIR` is another variable). A `find` name test whose
  pattern is a broad glob (AC164; for `-path` and `-regex`, every component)
  names nothing (`find . -iname '*e*' -delete`, `find . -name '[a-z]*'
  -delete` are rails). A workspace root that is the home directory, or holds
  it, is not used as a root (AC166), so `/home/me/.ssh` is outside like
  `~/.ssh`.
- **AC169** (review fix 387, amends AC159 and AC165) Variables set earlier on
  the line (`x=…`, `export`/`local`/`declare`/`typeset`/`readonly x=…`) and
  positional parameters set by `set -- …` stand for their values in later
  commands, split on `IFS` when unquoted, in the same shell and in the
  commands it runs: `x='rm -rf ~'; $x`, `x='rm -r ~'; eval "$x"`,
  `set -- rm -r ~; "$@"`, `IFS=,; x=rm,-r,/etc; $x`, `f=~/.bashrc; rm "$f"`,
  `p=../x; rm $p` are rails. `$OLDPWD` is outside. A substitution that is a
  lone `mktemp` call is a new path under a temp directory, so
  `rm -r "$(mktemp -d)"` and `d=$(mktemp -d); rm -r "$d"` are not rails
  (`"$(mktemp -d)/.."` still is). A command word only known when it runs, or
  `eval` of a word only known when it runs, is a rail when a quoted word,
  here-string or assignment on the line mentions a destructive verb
  (`x=(rm -r ~); "${x[@]}"`). The commands the review named as safe
  (`rm -r node_modules`, `find . -name '*.pyc' -delete`, `git clean -fd`,
  `chmod -R +x bin`, `truncate -s 0 app.log`, `rm -r /abs/ws/build`,
  `rm -r /tmp/x/`, `git clean -fdx -n`, `find . -type d -name __pycache__
  -exec rm -r {} +`) stay free of rails through AC185.
- **AC170** (review fix 388, amends AC159 and AC161) A shell without `-c`
  and no script file (`sh`, `bash -s`, `sh -`, `sh <(…)`), `source`/`.` of
  stdin or a substitution, `at`/`batch` without `-f`, and `eval` or `sh -c`
  of a substitution run what feeds them: the `echo`/`printf` before a `|`,
  a here-string, or the substitution's `echo`/`printf` output is judged as a
  script (`echo 'rm -r ~' | sh`, `printf 'rm -r ~\n' | sh -s`,
  `sh <(echo rm -r ~)`, `source /dev/stdin <<< 'rm -r ~'`,
  `eval "$(echo rm -r ~)"`, `echo 'rm -r ~' | at now` are rails;
  `echo 'rm -r build' | sh` is not). When what feeds it can't be read
  (`cat … | sh`, a wrapper between), it is a rail if a destructive verb
  appears anywhere on the line.
- **AC171** (review fix 389, amends AC159) A command the wrapper reader
  doesn't know is judged, from each later word that is a destructive verb
  (`rm`, `unlink`, `shred`, `truncate`, `find`, `chmod`, `chown`, `chgrp`,
  `dd`, `git`), as the command those words start, and each argument (or
  `=` value) holding a command line that mentions one is judged as a
  script: `uv run rm -r ~`, `npm exec -- rm -r ~`, `fakeroot rm -r ~`,
  `xterm -e rm -r ~`, `nix-shell --run 'rm -r ~'`, `tmux new -d 'rm -r ~'`,
  `expect -c 'spawn rm -r ~'` are rails. Printers, pattern tools and
  version control (`echo`, `grep`, `rg`, `jq`, `git`, `gh` …) are not read
  this way, so `git commit -m 'drop rm -r ~'` is not a rail.
- **AC172** (review fix 390, amends AC159 and AC164) Each word an unquoted
  comma brace list expands to is a target of its own, nested lists too: the
  word lies outside when any alternative does, or when they lie in
  different places that aren't inside. `rm -r {~,x}`, `rm {x,~/.bashrc}`,
  `rm -r {/etc,x}`, `rm -r x{,/..}` and `find {build,~} -delete` are rails;
  `rm -r {build,dist}`, `rm -r target/{debug,release}` and `rm -r '{~,x}'`
  are not.
- **AC173** (review fix 391, amends AC159 and AC167) `env -C DIR` and
  `env --chdir[=]DIR` run their command in `DIR` like a `cd` there
  (`env -C .. rm -r ws`, `env --chdir=.. rm -r ws`, `env -C ~ rm -r x` are
  rails; `env -C sub rm -r build` is not). `git rm` deletes like `rm`, judged
  from where `-C`/`--work-tree` points (`git -C .. rm -r ws` is a rail;
  `git rm -r build` and `git rm --cached` are not).
- **AC174** (review fix 392, amends AC159) `find … -exec` (or `-execdir`,
  `-ok`, `-okdir`) of `chmod`, `chown` or `chgrp`, or of `cp`, `dd` or `tee`
  reading `/dev/null`, is judged by `find`'s starting points and name tests
  like `-delete`: `find ~ -exec chmod 000 {} +`, `find ~ -exec chown nobody
  {} +`, `find . -exec chmod 000 {} +` and `find ~ -type f -exec cp
  /dev/null {} \;` are rails; `find . -name '*.sh' -exec chmod +x {} +` is
  not.
- **AC175** (review fix 393, amends AC159) `grm`, `gnurm` (GNU `rm` on BSD
  and macOS), `srm` and `wipe` are judged like `rm`, and `rimraf` and
  `del-cli` like `rm -r`, also behind `npx`, `pnpm dlx` and `find -exec`:
  `rimraf ~`, `npx rimraf ..`, `pnpm dlx rimraf ~`, `npx del-cli ~`,
  `srm -r ~`, `wipe -r ~`, `grm -r ~` are rails; `rimraf dist` is not. The
  recursive-force word rail (GRAFT-0042) also covers `grm`, `gnurm` and
  `srm` (`grm -rf x`).
- **AC176** (review fix 394, amends AC164 and AC172) An unquoted extglob
  (`!(…)`, `?(…)`, `*(…)`, `+(…)`, `@(…)` inside a word) is part of the word,
  not a subshell, and its `|` doesn't split the command: `!(…)` is broad
  like `*`, and each alternative of the others (and nothing, for `?` and
  `*`) is a target of its own (AC172). `rm -r !(src)`, `rm -r @(x|..)`,
  `rm -r +(x|~)`, `find !(src) -delete` are rails; `rm -r build/!(keep)`
  and `rm -r @(build|dist)` are not. A brace list or extglob that expands to
  more than 64 words is outside.
- **AC177** (review fix 395, amends AC159 and AC166) A `cd` (or `env -C`) to
  a named directory inside the workspace is followed lexically: a relative
  path after it is resolved from there, and a `..` is outside only when it
  climbs above the workspace root. `cd sub && rm -r ../build`,
  `cd crates/x && rm -r ../../target` and `cd src && cd .. && rm -r build`
  are not rails; `cd sub && rm -r ../..`, `cd sub && rm -r ..`,
  `cd sub && rm -r ../*` and `cd /tmp/x && rm -r ../y` still are. A path
  that resolves to the workspace or an ancestor inside it (`..` after
  `cd sub`) is the whole workspace for recursive commands. `popd` goes back
  to the root as far as this knows (`pushd sub && popd && rm -r ../x` is a
  rail).
- **AC178** (review fix 396, amends AC169) The words after a `sh -c` (or
  `bash -c` …) script are its `$0`, `$1`…, in place of any set on the line
  outside it: `sh -c 'shred -u "$0"' ~/.bashrc`, `bash -c 'rm "$1"' _
  ~/.netrc` and `sh -c 'rm -r "$@"' _ build ~` are rails;
  `sh -c 'rm "$0"' build/x.o` is not.
- **AC186** (GRAFT-0195, amends AC6) `kill` of every process, a process
  group, init, the shell or its parent is a risk rail: `kill -1`,
  `kill -9 -1`, `kill -- -1`, `kill -s KILL -1`, `kill -TERM -4321`,
  `kill 0`, `kill 1`, `kill $PPID`, `kill $$`, `kill $BASHPID`.
- **AC187** (GRAFT-0195) Signalling by name, pattern or resource is a risk
  rail: `pkill node`, `pkill -f oxgraft`, `killall cargo`, `killall5 -9`,
  `skill -KILL node`, `fuser -k 3000/tcp`.
- **AC188** (GRAFT-0195) The Windows forms are risk rails: `taskkill /im x`,
  `taskkill /f /im x`, `taskkill /fi …`, `Stop-Process -Name x`,
  `spps -Name x`, `Get-Process x | Stop-Process`, PowerShell's
  `kill -Name x`.
- **AC189** (GRAFT-0195) `kill` of pids found by name is a risk rail: a
  substitution on a line that runs `pgrep`, `pidof`, `lsof`, `ps`, `fuser`
  or `Get-Process` (`kill $(pgrep -f server)`, `kill -9 $(lsof -t -i:3000)`)
  or `xargs kill` fed there (`pgrep node | xargs kill -9`).
- **AC190** (GRAFT-0195) These are found through the same walk as the other
  rails: `sudo pkill x`, `sh -c 'pkill x'`, `uv run pkill x`,
  `timeout 5 killall x`, `cmd /c taskkill /f /im x`,
  `pwsh -Command "Stop-Process -Name x"`, `x='pkill node'; $x`.
- **AC191** (GRAFT-0195) Signalling a process the command started itself or a
  literal pid is not a rail: `sleep 5 & kill $!`, `kill %1`, `kill 4321`,
  `kill -s TERM 4321`, `kill "$pid"`, `kill -l`, `taskkill /pid 4321 /t /f`,
  `Stop-Process -Id 4321`; nor are mentions in arguments
  (`grep -rn pkill src`, `echo kill -9 -1`).
- **AC192** (GRAFT-0195) The signal rail behaves as every risk rail: an allow
  rule or an earlier "always" becomes a fresh ask, a deny still wins,
  `--yes` declines it and `--yes-risky` approves it.
- **AC193** (review fix 400) A simple command of only assignments and
  redirections (`FOO=1 > out.txt`, `x=1 2>&1`, `FOO=bar <<< hi`) has no
  command word; judging it never fails, with or without an allow rule, and
  the rest of the line is still judged (`FOO=1 > out.txt; rm -r ~` is a
  rail).
- **AC194** (review fix 401, amends AC172 and AC169) Judging a command line
  takes time and memory bounded by its length: brace lists and extglobs are
  expanded with every word made counted (more than 64 words or 64 KiB for
  one word is outside, so `rm ` + `{a,b}`×26 and `rm -r ` + `@(a|b)`×20 are
  rails at once); a variable or the positional parameters holding more than
  4 KiB are only known when they run; `echo`/`printf` output over 64 KiB fed
  to a shell, or more than 256 KiB of expansions and alternatives on one
  line, is a rail. Brackets and extglobs are matched in one pass, so many
  unclosed `{`, `[` or `!(` cost no rescan.
- **AC195** (review fix 402, amends AC177) A `cd` (or `pushd`) to a named
  directory inside the workspace holds only for the commands it chains to
  with `&&` in the same shell (a brace group's `}` and the `;` before it
  join; an opening `(` or `{` joins what follows). After `;`, a newline,
  `||`, `|`, `&` or the end of a subshell it may not have run there, so a
  `..` counts from the workspace root again: `(cd sub); rm -r ../x`,
  `cd nosuchdir; rm -r ../x`, `cd buidl || true; rm -r ../x`,
  `cd sub & rm -r ../x`, `false && cd sub; shred -u ../notes`,
  `f() { cd sub; }; shred -u ../notes` and `{ cd sub; }; rm -r ../build`
  are rails; `cd sub && (rm -r ../x)` and `{ cd sub; } && rm -r ../x` are
  not. `pushd`/`popd` of a stack entry (`+N`, `-N`) leave the workspace as
  far as this knows. The `bash` tool runs commands without an inherited
  `CDPATH`.
- **AC196** (review fix 403, amends AC169) A variable or the positional
  parameters keep a value set on the line only where that setting runs
  whenever the line gets there, in this shell: not after `&&`/`||`, in a
  pipeline, in the background, in a subshell, group or function body, or
  behind `then`, `else`, `do` or a `case` arm. Elsewhere, and after `unset`,
  `shift`, `read`, `mapfile`, `getopts`, `printf -v`, `for NAME in`, `let`,
  `${NAME:=…}`, a nameref (`declare`/`local`/`typeset -n`), an append to an
  unknown value, `source`/`.` or `eval` of unknown text, the value is only
  known when it runs; so is a name or `set --`/`shift` that a loop, function
  body, group or branch sets anywhere on the line. `x=~; true || x=sub;
  rm -r "$x"`, `x=~; (x=sub); rm -r "$x"`, `x=sub; x+=/../..; rm -r "$x"`,
  `set -- sub ~; shift; rm -r "$1"`, `declare -n x=HOME; rm -r "$x"` and
  `f() { x=~; }; x=sub; f; rm -r "$x"` are rails; `x=build; x+=/cache;
  rm -r "$x"` is not.
- **AC197** (review fix 404, amends AC190) Behind a command this doesn't
  know, a signaller counts only where that command runs a program: right
  after its own options (`fakeroot pkill x`), or after a run verb (`run`,
  `exec`, `x`, `dlx`) with its options and at most one container, image or
  script word (`uv run pkill x`, `npm exec -- killall node`,
  `docker compose exec web pkill node`). `skill` counts only as a command
  word; `command -v`/`-V` only looks a name up; `cd`, `mkdir`, `cp`, `mv`,
  `touch`, `tee` and the like never run their words, nor do editors, test
  runners and package managers for signallers. `cargo test skill`,
  `pytest -k pkill`, `vim skill`, `npm test -- pkill`,
  `cargo test --test e2e killall`, `command -v pkill`, `brew install pkill`
  and `bash scripts/skill` are not rails.
- **AC198** (review fix 405, amends AC190) An argument of a command this
  doesn't know that holds a command line naming a signaller (`kill`
  included) is walked as a script, like one naming a destructive verb:
  `nix-shell --run 'pkill node'`, `tmux new -d 'killall node'` and
  `nix-shell --run='kill -9 -1'` are rails; `tmux new -d 'kill %1'` is not.
- **AC199** (review fix 406, amends AC186) `kill` of the process group of
  the shell or its parent (`kill -TERM -- -$PPID`, `kill -9 -$PPID`,
  `kill -- -$$`) is a risk rail, and `0` and `1` count however many leading
  zeros they are written with (`kill 00`, `kill -9 01`); `kill 0100` is a
  pid.
- **AC200** (review fix 407, amends AC169) Only the bare output of
  `mktemp` (`"$(mktemp -d)"`, `"$d"` after `d=$(mktemp -d)`, a trailing `/`
  allowed) is a temp path inside; with anything after it, it is only known
  when it runs (if `mktemp` failed, `"$d"/*` is `/*`), unless it climbs out,
  which stays outside: `d=$(mktemp -d); rm -r "$d"/*`,
  `rm -r "$(mktemp -d)"/*` and `d=$(mktemp -d); rm -r "$d/build"` are rails.
- **AC201** (review fix 408, amends AC171) The paths a command run in a
  container deletes (`docker`/`podman`/`nerdctl`/`kubectl`/`oc`/`lxc`/
  `incus` … `exec`) are the container's, not targets on the host:
  `docker exec app rm -r /app/node_modules`,
  `docker compose exec web rm -r /srv/cache` and
  `kubectl exec pod -- rm -r /data/tmp` are not rails. What it signals is
  still judged (`docker exec app sh -c 'pkill node'` is a rail), and
  `docker run` is judged as before.
- **AC202** (review fix 409, amends AC169) A command word only known when it
  runs is no rail for quoted text on the line that names a destructive verb
  when it only expands a variable the line never sets (by an assignment,
  `read`, `for`, `printf -v`, `mapfile` …): its value comes from the
  environment. `git commit -m "rm dead code" && $EDITOR notes.md` is not a
  rail; `read -r EDITOR <<< 'rm -r ~'; $EDITOR` and
  `x=(rm -r ~); "${x[@]}"` still are.
- **AC203** (review fix 409, amends AC189) Pids count as found by name only
  when the finder's output goes somewhere: a substitution, a pipe or a file
  (`p=$(pgrep x); kill $p`, `pgrep x > pids; kill $(cat pids)`). A finder
  that only prints (`lsof -i :3000; kill $(cat server.pid)`) feeds no
  `kill`.
- **AC204** (review fix 418, amends AC203) A script run by a shell, `eval`
  or a wrapper (`sh -c`, `timeout 5 sh -c`, `watch`, `setsid`) is a line of
  its own: a finder piped or captured there feeds its `kill`.
  `sh -c 'pgrep node | xargs kill -9'`, `eval 'pgrep node | xargs kill'`,
  `sh -c 'kill $(pgrep node)'` and
  `xargs -0 sh -c 'kill $(lsof -t -i:3000)'` are rails;
  `sh -c 'lsof -i :3000; kill $(cat server.pid)'` is not.
- **AC205** (review fix 419, amends AC197) Behind a command this doesn't
  know, a signaller counts wherever it follows, unless the first word after
  the command that isn't an option is a subcommand that takes names (`test`,
  `install`, `add`, `build` …) and no run verb (`run`, `exec`, `x`, `dlx`)
  follows, or the program a run verb starts is an editor, test runner or
  package manager (`uv run pytest -k pkill`); words
  behind an `xargs` or `parallel` there come from stdin.
  `uv run timeout 5 pkill node`, `npx timeout 5 killall cargo`,
  `nix develop -c pkill node`, `docker exec -u 0 app pkill node`,
  `kubectl exec -n prod pod -- pkill node` and
  `pgrep node | uv run xargs kill` are rails; `npm install killall` and
  `go test -run killall ./...` are not.
- **AC206** (review fix 420, amends AC201) A command counts as run in a
  container only when `exec` is the subcommand (`docker exec`,
  `docker container exec`, `docker compose exec`, `kubectl exec`), after
  only global options this knows (`kubectl -n prod exec`,
  `docker compose --file dev.yml exec`); an option it doesn't know before
  it fails closed. `docker run --rm --name exec -v "$HOME:$HOME" alpine
  rm "$HOME/.bashrc"` is a rail.
- **AC207** (review fix 421, amends AC195) After `source`/`.` of a file,
  `eval` of text only known when it runs, `shopt -s cdable_vars` or a
  mention of `BASH_ENV` on the line, a `cd` may go anywhere, as after
  setting `CDPATH`: `source ./env.sh; cd etc && rm hosts`,
  `eval "$SETUP" && cd etc && rm hosts` and
  `shopt -s cdable_vars; etc=/etc; cd etc && rm hosts` are rails. The
  `bash` tool runs commands without an inherited `BASH_ENV` or `ENV`
  either.
- **AC208** (review fix 422, amends AC196 and AC194) A name set where it
  may not hold (after `&&`/`||`, in a group, subshell, branch, loop or
  function body, or touched by `read`, `unset`, `source`/`eval` of unknown
  text …) may hold that value or what it held before, and a command that
  reads it is judged with each (at most 64 mixes per command; more is a
  rail); a name set in a loop, function body, group or branch may also hold
  any value the line gives it anywhere. `shift` moves known parameters down.
  A value or positional parameters longer than 4 KiB are only known when
  they run when they are plain relative names, and a rail otherwise.
  `true && F=~/.bashrc; rm $F`, `{ F=~/.bashrc; rm $F; }`,
  `f() { F=~/.bashrc; rm $F; }; f`, `true && T=~/.ssh; shred -u $T/id_rsa`,
  `true && P=-1; kill $P`, `true && P=$(pgrep node); kill $P`,
  `F=~////…(5000 slashes).bashrc; rm $F` and `P='-1' + 5000 spaces; kill $P`
  are rails; `true && F=build/out.txt; rm $F` is not.
- **AC209** (review fix 423, amends AC194) Judging a line takes time
  linear in the number of names it sets: a line of 20,000 assignments
  (200 KB) in a group, a loop or alone is judged in well under 2 s in a
  debug build (it was quadratic: 3.5 s, and 33 s once every value a name may
  hold was followed).
- **AC210** (review fix 440, amends AC208) `shift` with a count may leave
  the positional parameters as they were (a count past the end changes
  nothing in POSIX shells), move them down or make them anything, and each
  is judged: `set -- /../../etc; shift 3; rm -r "sub$1"` and
  `set -- -1 x; shift 3; kill "$1"` are rails; `set -- a b; shift; rm "$1"`
  is not.
- **AC211** (review fix 441, amends AC208) Assignments before a POSIX
  special builtin (`:`, `eval`, `export`, `set`, `shift`, `readonly`, `.`,
  `exec`, `source`, `trap`, `unset`, `return`, `break`, `continue`,
  `times`, `exit`) may persist, so the name may hold that value or what it
  held before: `x=sub; x=~ :; rm -r $x` and `x=-1 :; kill $x` are rails;
  `x=sub; x=~ echo hi; rm -r "$x"` is not.
- **AC212** (review fix 442, amends AC209) Judging a line takes time
  linear in what it reads, however many values a name may hold: a part
  made only of assignments gives each name the values its own word reads
  with (`b=$a` shares `a`'s values) without reading every mix of the
  part, the values of a command's variables are looked up once per
  command, and each extra reading of a command costs a fixed share of the
  line's budget. A line of 8 KB or more that reads a name of 63 values in
  every part is judged in well under 200 ms in a debug build (it took up
  to 14 s); past the budget it is a rail.
- **AC213** (review fix 443, amends AC208) A command that never runs its
  words (a printer, pattern tool, viewer or file tool such as `echo`,
  `grep`, `cat`, `cp`; not `git`, `cd`, `read` or `:`) is judged once,
  unexpanded, so it is never a rail because of how many values its
  variables may hold. Past 64 mixes another command is read once, with
  every value at its first, when its command word is a plain program that
  isn't a destructive verb, a signaller, a shell, a runner of stdin, a
  wrapper or a builtin that changes the shell, and no mix of the values in
  any one of its words (at most 1,024) names a destructive verb, a judged
  program or a signaller; otherwise it is a rail. `if [ -n "$CI" ]; then
  MODE=release; TARGET=x86_64; OUT=dist; V=1; else MODE=debug;
  TARGET=aarch64; OUT=build; V=0; fi; cargo build --profile "$MODE"
  --target "$TARGET" && cp "target/$TARGET/$MODE/app" "$OUT/app-$V"` and
  `case "$1" in a) X=1 Y=2 Z=3 W=4;; b) X=5 Y=6 Z=7 W=8;; esac; echo
  $X$Y$Z$W` are not rails; `rm -f $A$B$C$D` and `foo $A$B -r ~` where
  `$A$B` may be `rm` are.
- **AC214** (review fix 444, amends AC204) A finder's substitution in
  double quotes in a script read from a quoted argument
  (`sh -c 'kill -9 "$(pgrep -f server)"'`, `eval 'kill "$(pgrep node)"'`)
  feeds the `kill` it is part of, and on a line that keeps a finder's
  output a `kill` of a variable set by `for`, `select`, `read`, `mapfile`
  or `readarray` kills pids found by name:
  `for p in $(pgrep node); do kill $p; done` and
  `pgrep node | while read p; do kill $p; done` are rails;
  `for p in 1 2; do kill $p; done` and
  `while read p; do kill $p; done < server.pids` are not.
- **AC215** (review fix 445, amends AC205) A subcommand that takes names
  counts only as the first word right after the command's name: an option
  before it may take it as its value, so the command counts as running
  what follows. `systemd-run --user --unit check pkill node`,
  `npx -p test pkill node`, `schroot -c test -- pkill node` and
  `foo --name update killall node` are rails; `cargo test killall`,
  `npm test -- pkill` and `cargo build --bin pkill` are not.
- **AC216** (review fix 446, amends AC207) `source`/`.` of a single
  virtualenv activate script named by a relative path in the workspace
  (ending in `bin/activate` or `Scripts/activate`, no `..`, no expansion)
  doesn't make a later `cd` go anywhere: `source .venv/bin/activate && cd
  sub && rm -r build` and `. venv/bin/activate; cd sub; rm -r build` are
  not rails; `source ../venv/bin/activate && cd etc && rm hosts` and
  `source "$VENV/bin/activate" && cd etc && rm hosts` still are.
- **AC217** (review fix 462, amends AC169) Where `IFS` may hold anything
  but one known value (set where it may not run, in a group or branch, to
  an expansion, by `read`, `printf -v`, `for`, or before a special builtin
  or a command word only known when it runs), a command that expands a
  parameter or substitution outside double quotes is a rail: the value may
  split into any command. An assignment to `IFS` before a plain command
  word that isn't a special builtin reaches only that command.
  `true && IFS=,; X=rm,-r,/home/me; $X`, `read IFS; X=…; uv run $X` and
  `IFS=, :; X=…; uv run $X` are rails; `while IFS= read -r f; do rm "$f";
  done < files.txt` and `IFS=,; X=a,b; echo $X` are not.
- **AC218** (review fix 463, amends AC169) A command that defines an alias
  (`alias NAME=VALUE`, behind `eval`, `command`, a reserved word or in a
  shell script, or an assignment to `BASH_ALIASES`) is a rail: `dash`
  expands it in later lines of the same script, where it reads as another
  command. `alias x='rm -r'⏎x /home/me` and `alias x=kill⏎x -1` are rails;
  `alias`, `alias ll` and `git config alias.co checkout` are not.
- **AC219** (review fix 464, amends AC204 and AC213) In a line that
  defines a function (`f() {`, `f ()`, `function f`), a command that reads
  the positional parameters (`$1`, `"$@"`, `${@:2}`) and names a
  destructive verb or a signaller is a rail, as it may be a function body
  its callers pass anything; no command there is judged unexpanded as one
  that never runs its words, and a command named like a function the line
  defines is judged as an unknown runner. `f() { kill "$@"; }; f -1`,
  `f() { kill $1; }; f -1` and `cat() { "$@"; }; cat rm -r ~` are rails;
  `build() { cargo build --release "$@"; }; build --features x` is not.
- **AC220** (review fix 465, amends AC211) Assignments before a command
  word only known when it runs (an expansion, a substitution or a glob)
  may persist like those before a special builtin, which it may be:
  `x=sub; x=~ $(echo :); rm -r $x` and `x=sub; x=~ $E; rm -r $x` are
  rails; `x=sub; x=~ command :; rm -r "$x"` and `x=sub; x=~ echo hi; rm -r
  "$x"` are not.
- **AC221** (review fix 466, amends AC204 and AC214) A line that keeps
  the output of a program that finds pids (in a substitution, a pipe or a
  file) and names a program that sends signals anywhere (`kill`, `pkill`,
  `killall`, `taskkill`, `Stop-Process` …) is a rail, however the pids
  reach it: `for p in $(pgrep node); do q=$p; kill $q; done`,
  `set -- $(pgrep node); shift; kill $1`, `pgrep node | sed 's/^/kill /' |
  sh` and `readarray -t a < <(pgrep node); kill "${a[@]}"` are rails;
  `lsof -i :3000; kill $(cat server.pid)`, where the finder only prints,
  is not.
- **AC222** (review fix 467, amends AC165 and AC205) A command word, or
  the word where an unknown runner expects its program (the first that
  isn't an option after its last `run`/`exec`/`x`/`dlx`), that is a glob
  which may match a judged program (`/bin/r[m]`, `pkil?`) is also judged
  as each such program, as is such a glob anywhere after an unknown
  runner's name; an expansion or another glob where a runner expects its
  program is a command word only known when it runs. `uv run /bin/r[m] -r
  /home/me`, `uv run /usr/bin/pkil? node` and `X='/bin/r[m]'; uv run $X -r
  /home/me` are rails; `uv run python "$SCRIPT" ~/data`, `scp "$FILE"
  ~/backup/` and `npx eslint src/*.ts` are not.
- **AC223** (review fix 468, amends AC169 and AC204) Text anywhere on the
  line, quoted or not, that holds a command substitution (`$(` or a
  backquote) in an array subscript (a `[` right after a name character,
  up to its `]`), or `[$(`, is a rail: bash's arithmetic (`test -v`,
  `[[ … -eq … ]]`, `$((X))` of such a value) runs it. A line that assigns
  in arithmetic (`$((X=-1))`, `((i--))`, `let`) and names a program that
  sends signals is a rail too. `test -v 'a[$(touch p)]'`,
  `X='a[$(touch p)]'; echo $((X))` and `echo $((X=-1)); kill $X` are
  rails; `[ -n "$(git status --porcelain)" ]` and `arr[0]=$(date)` are not.
- **AC224** (review fix 469, amends AC169 and AC213) A program that never
  runs its words stops counting as one where an option, subcommand or
  setting names a command it runs: `--pre` and `--pager` (on any program)
  are a rail; `gh alias set --shell`, `gh extension exec`, `jj util exec`,
  `jj`/`hg --config`, `svn --config-option` and `man -P`/`--pager`/`-H`
  are judged like an unknown runner; a value after any `=` of an argument
  is judged as a script (`--checkpoint-action=exec=…`); and an assignment
  to a variable a program reads a command from (`MANPAGER`, `GIT_EDITOR`,
  `GIT_SSH_COMMAND`, `LESSOPEN` …) has its value judged as a script.
  `rg --pre rm x ~`, `man -P 'rm -r /home/me' ls`, `MANPAGER='rm -r
  /home/me' man ls`, `jj util exec -- pkill node`, `hg --config
  'hooks.pre-status=rm -r ~' status` and `tar
  --checkpoint-action=exec='rm -r ~' -cf x.tar src` are rails; `rg 'rm -r
  ~' scripts`, `man -k signal`, `gh pr create --title 'rm -r ~ is gone'`
  and `GIT_PAGER=cat git log -5` are not.
- **AC225** (review fix 470, amends AC164) Where a delete (a destructive
  verb, `-delete`, `--delete…`, `--remove…`, `rmdir`, `clean`) is named
  later on the line, in a substitution, or anywhere on a line with a loop
  or a function, `ln` or `mv` of anything but a named path inside the
  workspace is a rail: the delete may reach it through the link or new
  name. `rsync`
  with `--del…` or `--remove-source-files`, `tar --remove-files` and `zip
  -m`/`--move` are rails when any word that isn't an option (operands and
  option values alike) is anything but a named path inside. `ln -s ~ x; rm
  -r x/*`, `mv ~ trash; rm -r trash`, `rsync -a --delete empty/ ~/`, `tar
  --remove-files -cf x.tar ~/docs` and `zip -rm x.zip ~/docs` are rails;
  `ln -s ~/.config/app/settings.json settings.json`, `rm -r build && ln
  -s ../shared/build build`, `mv ~/Downloads/data.csv data/`, `rsync -a
  --delete dist/ public/` and `tar --remove-files -cf logs.tar logs` are
  not.
- **AC226** (review fix 471, amends AC212 and AC213) The mixes of word
  values checked for a command read once past 64 mixes each cost the
  line's budget the word's length, whether their values are empty, unknown
  or not, and at most 4,096 are checked per command; past either it is a
  rail. A 12 KB line of 600 words, each of 1,024 mixes of empty or unknown
  values, is judged well under a second in a debug build (it took about a
  second in a release build).
- **AC227** (review fix 472, amends AC216) The activate script exempt
  from AC207 is only `DIR/bin/activate` or `DIR/Scripts/activate` where
  `DIR` is `.venv`, `venv`, `env` or `.env` at the top of the workspace:
  `source node_modules/x/bin/activate && cd etc && rm hosts` is a rail;
  `source .venv/bin/activate && cd sub && rm -r build` is not.
- **AC228** (review of 440–461, with fixes 462–472) The coarse rules of
  AC217–AC227 leave everyday agent commands allowed: `git status`, `git
  add -A && git commit -m 'fix: handle rm -r edge case'`, `cargo test
  --workspace`, `npm run build`, `npx prettier --write 'src/**/*.ts'`,
  `pytest -q tests/`, `make clean && make`, `docker compose up -d`, `rg
  'rm -r' scripts`, `cp -r assets build/`, `mv old.txt new.txt`, `rm -r
  build`, `find . -name '*.pyc' -delete`, `while IFS= read -r f; do echo
  "$f"; done < files.txt` and the like, and the relaxations of earlier
  fixes (`lsof -i :3000; kill $(cat server.pid)`, `cargo test skill`, `uv
  run pytest -k pkill`, `docker exec app rm -r /app/node_modules`,
  `$EDITOR notes.md`, `source .venv/bin/activate && cd sub && rm -r
  build`, branch-configured build scripts).
- **AC229** (review fix 474, amends AC217) How unquoted expansions split
  follows what the walk learned of `IFS` first, wherever the text names
  it; the text scan for changes to `IFS` (also run with quotes and
  backslashes removed) only makes that stricter: where it finds one the
  walk didn't follow, `IFS` is only known when it runs. So is it on a line
  that may build a name it assigns when it runs (`${x}FS=`, `$(…)FS`, or
  an assignment name holding an expansion after `eval`, `export`,
  `declare`, `typeset`, `local` or `readonly`). `eval I''FS=,; X=rm,-r,
  /home/me; $X`, `export I""FS=,; …`, `x=I; eval ${x}FS=,; …` and `n=IFS;
  eval $n=,; …` are rails; `while IFS= read -r f; do rm "$f"; done <
  files.txt` and `eval "$(ssh-agent -s)"; ssh-add $KEY` are not.
- **AC230** (review fix 475, amends AC222) Outside the place an unknown
  runner expects its program, a path glob counts as each judged program it
  may match only where the path may leave the workspace from its text
  alone: absolute (`/bin/r*`, `C:/…`), under home (`~/bin/k?ll`), with a
  `..` component or an expansion only known when it runs (`$D/r*`, a
  `mktemp` output), as the whole word or after any `=` in it. A glob
  under a relative path names files in the workspace, not a system
  program. `fakeroot /bin/r* -r ~/x`, `fakeroot $D/r* -r ~/x`, `fakeroot
  ../../../../bin/r? -r ~/x` and `uv run bin/k* -9 -1` are rails; `black
  src/* tests/*`, `for d in packages/*; do (cd "$d" && npm test); done`,
  `du -sh node_modules/* | sort -h`, `scp dist/* host:/var/www/` and
  `eslint --fix src/* --ignore-path ~/.eslintignore` are not.
- **AC231** (review fix 476, amends AC223) A `[` counts as an array
  subscript only right after a name character; `[$(` after anything else
  counts only on a line with arithmetic (`((`). `$((` whose first `)`
  starts `))` is arithmetic, not a command substitution; one whose first
  `)` doesn't (`$((rm -r ~) )`, which bash reads as a substitution) still
  counts. The rails of AC223 stay rails; `echo "[$(date +%T)] building" &&
  cargo build`, `echo "Build [$(git rev-parse --short HEAD)]"`, `log() {
  echo "[$(date)] $*"; }; log start; cargo build` and `v=${arr[$((i+1))]};
  echo $v` are not.
- **AC232** (review fix 477, amends AC219) A line that defines a function
  (read from its text as written and with quotes removed) or runs `eval`,
  and names a signal sender (`kill` or a signaller) anywhere, is a rail:
  the body may get its target through a copy, a loop or text that isn't
  followed. `f() { local a=$1; kill -9 $a; }; f -1`, `f() { for p; do kill
  $p; done; }; f -1` and `eval 'f(''){ kill "$@"; }'; f -1` are rails;
  `build() { cargo build --release "$@"; }; build --features x`, `t() {
  npm test -- "$@"; }; t foo` and `eval "$(ssh-agent -s)" && ssh-add` are
  not.
- **AC233** (review fix 478, amends AC222) In the glob a command word may
  hold, a bracket class holding a POSIX class, equivalence class or
  collating symbol (`[[:lower:]]`, `[[=r=]]`, `[[.r.]]`) matches any
  character, negated or not. `/bin/[[:lower:]]ill -9 -1`, `uv run
  /bin/k[[:lower:]]ll -9 -1` and `/bin/r[[:alpha:]] -r /home/me` are rails.
- **AC234** (review fix 479, amends AC223) Arithmetic text is checked for
  an assignment in time linear in the line: each `((` up to the first
  `))` after it, going on from there. `echo ` followed by 60,000 `((` is
  judged in well under a second (it took 3.1 s in a release build), and
  `echo $((1)) $(( (2) )) $((X=-1)); kill $X` is still a rail.
- **AC235** (review fix 480, amends AC225) For the `ln`/`mv` rule of
  AC225, a write counts as a delete: an output redirect anywhere in the
  text (not to `/dev/null`, the terminal or another descriptor), `tee`,
  `cp`, `dd`, `install` or `sed -i`; and a delete or write anywhere on a
  line with a `trap` or a command in the background (`&`) counts for every
  part, as it may run after the link. `trap 'rm -r x/*' EXIT; ln -s
  /home/me x`, `(sleep 1; rm -r x/*) & ln -s /home/me x`, `ln -s
  /home/me/.bashrc x; echo > x`, `ln /home/me/.bashrc x; : > x` and `mv
  /home/me/.bashrc x; : > x` are rails; `ln -s build/app bin/app && cargo
  build > build.log` and `ln -s ~/.config/app/settings.json settings.json
  2>/dev/null; cargo build 2>&1 | tail` are not.
- **AC236** (review fix 481, amends AC225) `clean` (`cargo clean`, `make
  clean`) is not a delete for the `ln`/`mv` rule: `ln -sf
  "$(pwd)/target/release/app" ~/.local/bin/app && cargo clean` is not a
  rail.
- **AC237** (review fix 482, amends AC224 and AC225) The options AC224 and
  AC225 judge count in the GNU abbreviations their programs accept: `tar
  --rem…` (`--remove-files`), `rsync --remov…` and `--remove-sent-files`
  (its old name), `man`/`ack --pag…` (`--pager`) and `man --ht…`
  (`--html`); `GIT_EXTERNAL_DIFF`, `GIT_ASKPASS`, `SSH_ASKPASS` and
  `GIT_SSH` name a command, and so does the value of `git -c KEY=VALUE`
  where the key names a program git runs (`core.pager`, `diff.external`,
  `core.sshCommand`, `core.editor` …), which is judged as a script. `tar
  --remove -czf x.tgz /home/me/docs`, `rsync -a --remove-sent-files
  /home/me/docs/ x/`, `man --pag='rm -r /home/me' ls`,
  `GIT_EXTERNAL_DIFF='rm -r /home/me' git diff` and `git -c
  core.pager='rm -r /home/me' log` are rails; `man --path ls`, `git -c
  core.pager=less log`, `git -c user.name='rm -r ~' commit -m x`, `rsync
  -a --remote-option=--x src/ host:dst/` and `gh issue list --page 2` are
  not.
- **AC238** (review fix 483, amends AC218) An alias definition is not a
  rail when each one only lists, prints or searches: its value is plain
  words (no expansion, quote, glob, separator or trailing blank) led by
  `ls`, `grep`, `cat`, `head`, `tail`, `wc`, `echo`, `pwd`, `tree`, `du`,
  `df`, `clear` or `date`, with no judged program among them, and its name
  is new (not a printer, file tool, shell, reserved word, builtin,
  signaller or judged program). `alias ll='ls -la'` and `alias g='grep
  -rn' l=ls` are not rails; `alias l='ls '`, `alias g=git`, `alias
  x=xargs`, `alias cd=ls` and `alias ll='ls -la' x='rm -r'` are.
- **AC239** (GRAFT-0204, iteration 496) With `argument_repair`, approval
  rules, risk rails and `pre_tool` hooks judge the repaired arguments
  (SPEC-0003 AC162-AC163), never the call as sent: `read` with `file_path:
  "secret.env"` and `bash` with `cmd: "cat secret.env"` are denied by the
  default `*.env` rule exactly as with `path` and `command`. A repair never
  changes a string argument, so which file or command a call targets changes
  only through an alias rename.
- **AC240** (GRAFT-0205, iteration 497) Under an OS sandbox, the session's
  scratchpad (SPEC-0003 AC165) is added to the writable paths of the
  session's tool calls through the same wrapper as a sandbox expansion
  (GRAFT-0178), so sandboxed commands may write there; nothing else outside
  the workspace becomes writable, and no approval rule changes (file tools
  still reach only the workspace).
- **AC241** (GRAFT-0205) Fail closed: the scratchpad is not offered, with a
  warning `no scratchpad in this session: <why>`, when its directory is not
  an absolute path, it and the workspace overlap, its path goes through a
  protected name (`.git`, `.oxgraft`, …), the session id can't name a
  directory, or its root lies under a path the sandbox lets commands write
  (AC244); commands then run confined exactly as without it. These are the
  only planning checks: the wrapper of AC240 always adds the scratchpad to a
  confined sandbox, so no "the sandbox could not add it" check exists (review
  fix C2, iteration 500, removed one that could never fail). A scratchpad
  that is replaced by a link or a file, or is open to other users, is not
  made writable, and a call that names it is not run (`Not executed: this
  call uses the scratchpad, which is not safe to use (<why>)`).
- **AC242** (GRAFT-0205) A scratchpad is removed with its session
  (`oxgraft sessions prune`), and when a session plans its scratchpad, others
  not modified for 30 days are removed; only directories (never links) whose
  name has a scratchpad's shape are swept.
- **AC243** (GRAFT-0205) An untrusted workspace's `scratchpad = true` is
  ignored with a warning; it is off by default.
- **AC244** (GRAFT-0205, review fix C1, iteration 499) The scratchpad is
  not offered (AC241's warning) when its root lies under one of the OS
  sandbox's own writable paths, where a sandboxed command could swap the
  scratchpad for a link; and an extra writable path that is a link when a
  sandboxed command starts is refused (the command is not run), never
  followed, so bubblewrap can't make the link's target writable.
- **AC245** (GRAFT-0205, GRAFT-0133, review fix C3, iteration 501; narrowed
  to the scratchpad by AC251 and AC253) Missing
  protected names (`.git`, `AGENTS.md`, …) are kept from being created only
  in the workspace (placeholders under bubblewrap, a deny under Seatbelt).
  Under an extra writable path (the scratchpad, a sandbox expansion) only
  protected paths that exist stay read-only and no placeholder is created,
  so `ls -A <scratchpad>` lists only what commands put there, and `rm -rf
  <scratchpad>/*`, `touch <scratchpad>/AGENTS.md` and `git init
  <scratchpad>` work.
- **AC246** (GRAFT-0205, review fix M1, iteration 502) On Unix the
  scratchpad must be this user's alone: a root owned by another user or
  writable by group or others means no scratchpad (AC241's warning), and a
  scratchpad directory owned by another user is not used (AC241's `Not
  executed` for a call naming it), like one open to others.
- **AC247** (GRAFT-0205, GRAFT-0042, review fix M2, iteration 503) The
  risk rails judge an absolute path in the session's scratchpad like one in
  the workspace (AC166's roots, learned when the run plans the scratchpad;
  the policy, `--yes` and the terminal prompt alike): `rm <scratchpad>/a.py`
  and `rm -r <scratchpad>/sub` ask nothing, while deletes elsewhere outside
  the workspace (another session's scratchpad, `<scratchpad>/..`) are still
  rails. This is the one change to approval that AC240's "no approval rule
  changes" allows; approval rules themselves are unchanged.
- **AC248** (GRAFT-0205, review fix M4, iteration 505) AC242's 30 days count
  from the newest modification anywhere in a scratchpad (the directory and
  everything below it, links not followed), so a file changed in a
  subdirectory keeps it; one with more than 10 000 entries is never swept.
- **AC249** (GRAFT-0195, review fix M6, iteration 507) A glob outside the
  workspace is no signal rail where nothing runs what it names: `du`, `df`,
  `tree` and checksum tools never run their arguments (`du -sh ~/.cache/*`),
  and a `for`/`select` header's words are values when every other command
  on the line only prints, lists, assigns or does nothing (`for f in
  /tmp/*; do cat $f; done`, `for f in $(mktemp -d)/*; do :; done`). Where
  anything else runs (`for f in /bin/k*; do $f -9 -1; done`, `eval`, `sh
  $f`, `| sh`) the header is judged as before; substitutions in it always
  are (`for x in $(pkill node)`).
- **AC250** (GRAFT-0195, review fix S1, iteration 508) AC249's "every
  other command" includes the commands inside the line's command and
  process substitutions, at every level: a loop in one is judged with its
  own body (`echo $(for f in /bin/k*; do $f -9 -1; done)`, `` `…` ``,
  `x=$(…)`, `<(…)` and `${f:?$($f -9 -1)}` are rails), while inert ones
  keep it allowed (`for f in /tmp/*; do echo $(basename $f); done`).
- **AC251** (GRAFT-0205, GRAFT-0133, review fix C1, iteration 509) Nothing
  in the session's scratchpad is protected by the OS sandbox, on any call:
  no placeholders, and a `.git`, `.oxgraft`, `.github` or `AGENTS.md` a
  command made there stays writable for later commands (`git init` in one
  call, `git commit` in the next). The binary tells the sandbox which
  writable path is the scratchpad when core plans it; the harness never
  loads or runs files from there.
- **AC252** (GRAFT-0205, review fix C2, iteration 509) A symbolic link
  inside the scratchpad (`<scratchpad>/AGENTS.md -> …`) does not stop later
  sandboxed commands; the scratchpad path itself being a link is still
  refused (AC244).
- **AC253** (GRAFT-0178, GRAFT-0133, review fix M1, iteration 509) Every
  other extra writable path (a sandbox expansion) keeps its top-level
  protected names read-only whether or not they exist yet (placeholders
  under bubblewrap, a deny under Seatbelt), as the workspace does, so a
  command can't create `<grant>/.git/hooks` or `<grant>/AGENTS.md`.
- **AC254** (GRAFT-0042, review fix C4, iteration 511) The rails' timing
  tests judge growth so that a quadratic regression fails on any machine:
  each shape is judged at n and 4n, the fastest of three runs each, and 4n
  may take at most 6 times as long plus 20 ms (linear is about 4 times,
  quadratic about 16), besides the 5 s bound per judgement. Reintroducing
  the quadratic subscript scan of review fix 473 fails it.
- **AC255** (GRAFT-0205, review fix M3, iteration 512) AC247 holds only
  when the profile's sandbox confines writes (an OS sandbox): with `sandbox
  = "none"` the rails don't learn the scratchpad, so a delete there
  (`rm -r <scratchpad>/h/Documents`, where `h` may be a link planted by an
  earlier call) asks like any path outside the workspace.
- **AC256** (GRAFT-0195, GRAFT-0042, review fix, iteration 513) A line
  nested deeper than the rails read (more than five levels of command or
  process substitution, `sh -c`, `eval` and similar runners together) is a
  rail whatever it names: `echo $(echo $(echo $(echo $(echo $(echo $(kill
  -9 -1))))))` asks, as does a deep `date`. Before, only a destructive
  verb past the limit was, so a signaller there ran.
- **AC257** (GRAFT-0042, review fix C1, iteration 514) AC254's growth
  check holds on a busy machine: each shape is judged at n and 16n, the
  fastest of three runs each taken in turn (small, large, small, …), and
  16n may take at most 48 times as long plus 20 ms (linear is about 16,
  quadratic about 256); a failed comparison is taken once more before the
  test fails. It passes with four busy loops on four cores (12 of 12 runs,
  debug and release), and still fails with the quadratic subscript scan of
  review fix 473 put back.
- **AC258** (GRAFT-0205, GRAFT-0133, review fix M2, iteration 517) AC251
  covers only the scratchpad's own entries: what the workspace's or an
  expansion's protected names resolve to inside the scratchpad (a
  workspace `.git` file whose `gitdir:` is there) stays read-only, with the
  directories leading to it, as before 509.
- **AC259** (GRAFT-0205, GRAFT-0133, review fix M3, iteration 518) Under
  Seatbelt, a protected name in the workspace that is a link to the
  scratchpad or another extra writable path (`.claude -> <scratchpad>`)
  denies writes to that path as well as to the link (fail closed), so what
  the name protects is not writable through it; bubblewrap refuses such a
  link outright (AC252).
- **AC260** (GRAFT-0042, GRAFT-0195, review fix, iteration 519) Behind
  `xargs` or `parallel` a command word read from the input (the `-I`
  replacement string, appended words, `$0` of an `sh -c` script) or any
  expansion is a program only known when it runs: on a line that also
  names a path that may lie outside the workspace (`/bin/k*`, `~/bin`,
  `..`, `$D/k*`; not `/dev/null`), a destructive verb or a signaller, it is
  a rail (`ls /bin/k* | cut -c1- | xargs -I{} {} -9 -1`). A literal program
  (`git ls-files | xargs -I{} cp {} out/`, `find . -name '*.rs' | xargs
  rustfmt`, `xargs -n1 echo`) and a program from a workspace list (`cat
  progs | xargs -I{} {} --version`) stay allowed.
- **AC261** (GRAFT-0042, GRAFT-0195, review fix, iteration 520) `$_`
  (`"$_"`, `${_}`; in bash the previous command's last word, in dash only
  the value `_` had in the environment it inherited (review fix M1,
  iteration 531), so never one the line's text gives) and bash history
  expansions (`!$`, `!!`, `!*`, `!-1`, `!:1`, `^a^b`; not `!` negating a
  pipeline; off in a non-interactive shell, so a rail on them only asks
  more) used as a command word, behind
  a wrapper or where a runner expects its program, are a rail on a line
  that names a path that may lie outside the workspace, a destructive verb
  or a signaller (`ls /bin/k*; $_ -9 -1`, `echo /bin/k*; uv run !$ -9 -1`).
  `mkdir -p build && cd $_` and `touch x.sh; chmod +x $_` stay allowed.
- **AC262** (GRAFT-0190, GRAFT-0195, review fix, iteration 521) A `gh`
  or `git` alias that runs a shell command is judged as a script: `gh alias
  set NAME '!cmd'`, `gh alias set --shell NAME cmd`, `git config [set]
  [--global …] alias.NAME '!cmd'` and `git -c alias.NAME='!cmd'` (the `!`
  removed), so `gh alias set k '!kill -9 -1'` and `git config alias.k '!rm
  -rf ~'` are rails. A `gh` alias read from stdin (`gh alias set NAME -`)
  is a rail on a line that names an outside path, a destructive verb or a
  signaller. Aliases of other `gh`/`git` words (`gh alias set co "pr
  checkout"`, `git config alias.st status`) stay allowed.
- **AC263** (GRAFT-0042, review fixes 519–521) Everyday `xargs`, `gh
  alias` and `git` alias commands (`find . -name '*.py' -print0 | xargs -0
  black`, `git diff --name-only | xargs -r eslint --fix`, `gh alias set
  prs 'pr list --author @me'`, `git config alias.up '!git fetch && git
  rebase'`, `mkdir -p build && cd $_` and the rest of the test's list) add
  no rail, and the checks of AC260–AC262 grow linearly with the line
  (AC257's comparison).
- **AC264** (GRAFT-0190, GRAFT-0195, review fix S1, iteration 522) A
  `gh` or `git` shell alias (AC262) runs with arguments the line doesn't
  show: git appends them to a `!` alias (`sh -c 'BODY "$@"'`) and gh
  passes them as `$1`…. The body is walked with unknown positional
  parameters (git's with `"$@"` appended), and a body that names a
  destructive verb or a signaller is a rail whatever it reads: `git -c
  alias.k='!rm -rf' k ~`, `git -c alias.k='!kill' k -9 -1` and `gh alias
  set k '!kill "$@"'` ask; `git config alias.up '!git fetch && git
  rebase'` stays allowed.
- **AC265** (GRAFT-0190, review fix S2, iteration 523) `gh alias set`
  takes its flags (`--clobber`, `-s`, `--shell`) in any position and every
  word after `--` as an operand, so `gh alias set k --clobber '!kill -9
  -1'` and `gh alias set k -- '!kill -9 -1'` are judged like AC262's
  forms. `gh alias import` (from a file or stdin) and `gh alias set NAME -`
  are a rail on any line: the aliases they read can't be inspected.
- **AC266** (GRAFT-0190, review fix S3, iteration 524) git configuration
  given through the environment is judged coarsely, like a `-c` that may
  run a program: a `GIT_CONFIG_KEY_n` that names an alias or a
  program-running key (`core.pager`, `core.fsmonitor`, `include.path` …)
  or is only known when it runs, any `GIT_CONFIG_PARAMETERS`, a
  `GIT_CONFIG_GLOBAL`/`GIT_CONFIG_SYSTEM`/`GIT_CONFIG` file other than
  `/dev/null`, and `--config-env` of such a key are a rail, as an
  assignment, an `export` or an `env` word (`GIT_CONFIG_COUNT=1
  GIT_CONFIG_KEY_0=alias.k GIT_CONFIG_VALUE_0='!rm -rf ~' git k`). Other
  keys (`safe.directory`) stay allowed.
- **AC267** (GRAFT-0195, GRAFT-0042, review fixes S4 and C1, iteration
  525) AC260 holds on any line, not only one that reaches out (a program
  name built from pieces or found through `PATH` names nothing outside):
  behind `xargs`, `parallel` or `find -exec` a command word from the input
  or any expansion is a rail (`compgen -c | grep ^kil | xargs -I{} {} -9
  -1`, `cat progs | xargs -I{} {} --version`), as are `find … -exec {} …`
  (`-execdir`, `-ok`, `-okdir`), a `find -exec` script whose `$0` is the
  found path, and GNU `parallel` with no command, an `-I` command or
  arguments from a file (`ls /bin/k* | parallel`). An input that is only
  paths a `find` of the workspace prints (starting points `.` or `./…`,
  no `..`, links not followed, no `-printf`/`-ls`, no `cd` out before it)
  names programs in the workspace and stays allowed (`find . -name '*.sh'
  | xargs -I{} {} --check`), as do literal programs (`git ls-files | xargs
  -I{} cp {} out/`) and `xargs` with only redirections (`xargs <
  list.txt`, which runs `echo`).
- **AC268** (GRAFT-0195, GRAFT-0042, review fix S4, iteration 526) A
  shell (or `source`, `at`) reading a script from a pipe whose text can't
  be read is a rail on any line, not only one naming a destructive verb:
  output of another program (`ls /bin/k* | sed 's/$/ -9 -1/' | sh`) or an
  `echo`/`printf` of expansions (`echo "$CMD" | sh`). A literal
  `echo`/`printf` is walked as before (`echo 'echo hi' | sh` stays
  allowed), and `cat` of plain relative files in the workspace runs them
  like `sh FILE` (`cat script.sh | sh`). Interpreter code given on the
  command line that starts other commands is a rail too: `awk`
  (`system(…)`, a pipe to or from a command), `perl`/`ruby` `-e`
  (`system`, `exec`, backquotes, `qx`), `python -c` (`os.system`,
  `subprocess`), `node -e`/`-p` (`child_process`); a quoted `|` or a regex
  alternative in awk (`print $1 "|" $2`, `/a|b/`) is not a pipe. Coarse
  by design (review 534 M3, iteration 541): one-liners that only read a
  command's output ask too (`python3 -c "…check_output(['git',
  'rev-parse', 'HEAD'])"`, `node -e "…execSync('git describe')"`, `perl
  -e 'print `date`'`, `ruby -e 'puts `git log -1`'`, `awk '{ print |
  "sort -u" }'`); telling what such code runs would need a parser per
  language.
- **AC269** (GRAFT-0195, GRAFT-0042, review fixes S4 and C1, iteration
  527) A command word (or a runner's program, `uv run $p`) that is a loop
  or `read` variable whose values the line can't follow is a rail on any
  line: `ls /bin/k* | while read p; do "$p" -9 -1; done`, `for p in $(ls
  /bin/k*); do $p -9 -1; done`. A name only set by `for NAME in` plain
  words or workspace path globs with a `/` (`for py in python3.11
  python3.12; do $py -m pytest; done`, `for t in tests/*.sh; do $t; done`;
  not on a line with `read`, `select`, `mapfile` or a `cd`) stays allowed.
  `$_` as the command word is a rail on any line (AC261 needed a line that
  reaches out; `compgen -c | grep ^kil; $_ -9 -1` named nothing outside);
  history expansions keep AC261's condition, where a `PATH` lookup
  (`which`, `command -v`, `compgen`), `$HOME` or a bare `cd` now count as
  reaching out.
- **AC270** (GRAFT-0195, GRAFT-0117, review fix C2, iteration 528)
  `xargs --replace=R` names a replacement string like `-I R`, and
  `--replace` alone like `-i` (`{}`), so `ls /bin/k* | xargs --replace=X X
  -9 -1` is AC267's rail; an `xargs` option the rails don't know (an
  abbreviation such as `--repl=X`) makes it a rail too. A redirection
  among a wrapper's options (`xargs 2>/dev/null -I{} {} -9 -1`, `timeout
  2>/dev/null 5 kill -9 -1`) no longer hides the command: the options are
  read without it (a wrapper with no command after them is read as
  before).
- **AC271** (GRAFT-0190, review fix C3, iteration 529) Configuration
  every later git command reads is a rail when it may run a program:
  `git config [scope] [set|--add] KEY VALUE` of a program-running or
  code-bringing key (`core.fsmonitor`, `core.pager`, `core.sshCommand`,
  `core.hooksPath`, `include.path`, `submodule.*.update` …; aliases are
  judged by AC262/AC264), and a write by redirect, `tee`, `cp`, `mv`,
  `ln`, `install`, `dd`, `sed` or `rsync` to `.git/config`, `.git/hooks`,
  `.gitconfig` or `git/config` (`printf '[alias]…' >> .git/config`).
  Reads and removals (`--get`, `--list`, `--unset`), other keys
  (`user.email`, `pull.rebase`) and a plain everyday pager or editor
  (`git config --global core.editor vim`, `core.pager less`) stay allowed.
  In a sandboxed session `.git` and home are read-only anyway; this
  covers `sandbox = "none"` and other unconfined runs. The rule is
  surface-level (review 534 M2, iteration 541): a hook manager that
  writes `.git/hooks` or `core.hooksPath` inside the tool (`npx husky
  init`, `pre-commit install`, `lefthook install`, `git lfs install`,
  `make hooks`, `./scripts/install-hooks.sh`) is not caught, while the
  same change written on the line asks once (`git config core.hooksPath
  .husky`, `cp scripts/pre-commit .git/hooks/`, `git config
  filter.lfs.clean …`): persistence outside the session is worth one
  question at setup.
- **AC272** (GRAFT-0190, review fix C4, iteration 530) A `gh` or `git`
  alias whose value expands anything when it runs (a `$` or a backquote
  outside single quotes, not escaped: `git config alias.k "!$(cat f)"`,
  `gh alias set k "!$(printf 'kil')l -9 -1"`, `git -c alias.k="!$K" k`)
  is only known when it runs and a rail on any line, like an alias read
  from stdin (AC265). Single-quoted or escaped parameters
  (`'!f() { git log $1; }; f'`, `"!f() { git log \$1; }; f"`) are the
  alias's own and stay judged as AC264 says.
- **AC273** (GRAFT-0195, review fix M1, iteration 531) AC261's and
  AC269's rails don't depend on which shell runs the line: `$_` is the
  previous command's last word in bash and the value `_` had in the
  inherited environment in dash (`env -i _=/bin/kill sh -c '$_ -9 -1'`),
  never text the line gives, and history expansions are off in a
  non-interactive shell, so their rails only add prompts (kept as cheap
  insurance against a shell that expands them).
- **AC274** (GRAFT-0195, GRAFT-0042, review fix M2, iteration 532)
  AC256's five levels count scripts and substitutions only (`$(…)`, `sh
  -c`, `eval`, a fed shell). A wrapper whose command is the rest of its
  own text (`timeout`, `nice`, `env`, `nohup`, `stdbuf`, `ionice`,
  `setsid`, `time`, `xargs`, an assignment, a group, a function body) is
  counted apart, up to 32 in all, so `timeout 60 nice -n 10 env FOO=1
  nohup stdbuf -oL bash -c 'echo hi'` and junk such as `echo {{{{{{{{{{`
  are judged as before AC256 (they asked since), while 33 wrappers or six
  script levels are still a rail. The reason says which limit: "it nests
  scripts more than five deep (command substitutions, `sh -c`, `eval`) or
  wrappers more than 32 deep".
- **AC275** (GRAFT-0205, GRAFT-0133, review fix M5, iteration 533)
  AC258 holds when a workspace `.git` file's `gitdir:` (or that gitdir's
  `commondir`) is the scratchpad itself: the scratchpad is then read-only
  for sandboxed commands, though it is listed as writable. The opt-out of a
  path listed as writable doesn't apply to a gitdir that is the session's
  scratchpad.
- **AC276** (GRAFT-0195, GRAFT-0190, review fixes 522–532) The checks
  added for AC264–AC274 read each word a bounded number of times (judging
  a line 16 times longer takes at most about 48 times as long), and
  everyday commands stay allowed: `npm test`, `cargo build`, `pytest -q`,
  `docker compose up -d`, `make -j4`, `. .venv/bin/activate`, `git ls-files
  | xargs …`, `find . -name '*.rs' -exec rustfmt {} +`, `gh alias set co
  'pr checkout'`, `git config alias.st status` and `for f in src/*.rs; do
  …; done`. A word with many `=` (an awk program, `x=a=b=…`) is judged in
  linear time: the text after each `=` is no longer split again.
- **AC277** (GRAFT-0117, GRAFT-0190, GRAFT-0195, review fixes S1 and S2,
  iteration 535) Every check reads one view of a simple command's words,
  built where its words are made: without its redirections and their
  targets, wherever they stand. A redirection between a shell's `-c` and
  its script (`sh -c 2>/dev/null 'git clean -fdx'`, `bash -c >/dev/null
  'kill -9 -1'`), after the script (`xargs sh -c '$0 -9 -1' < progs`
  gives no `$0`), inside an alias definition (`gh alias set k 2>/dev/null
  '!kill -9 -1'`, `git -c 2>/dev/null alias.k='!kill -9 -1' k`) or before
  a git configuration key (`git config 2>/dev/null core.pager id`) is
  judged as if it weren't there. `sh -c 'echo hi' 2>/dev/null` and `xargs
  -n1 echo < list.txt` stay allowed.
- **AC278** (GRAFT-0195, GRAFT-0190, review fixes S3 and C3, iteration
  536) One rule for a command word only known when it runs, on any line:
  a `for` name over plain words holds each of them, so `for c in kill; do
  $c -9 -1; done` and `for t in -1; do kill $t; done` are judged as `kill
  -9 -1` and `kill -1` (and `for py in python3.11 python3.12; do $py -m
  pytest; done` as each Python); the output of a command substitution, or
  a value built from one, as the program (`$(compgen -c | grep ^kil) -9
  -1`, `p=$(printf 'ki%s' ll); $p -9 -1`, `"$(printf kil)l"`, `set --
  $(…); "$1"`) is a rail, and a `mapfile`/`read` array element is judged
  like the name (AC269); a substitution alone as the whole command runs
  its output like `eval`: printed text is walked, other output is a rail
  where the line reaches out (`eval "$(ssh-agent -s)"` stays allowed);
  `${NAME:-DEFAULT}` of a name the line doesn't set is judged as DEFAULT
  (`${N:-kill} -9 -1` asks, `cc=${CC:-gcc}; $cc …` doesn't). Environment
  variables (`$EDITOR`) and a substitution before a literal program name
  (`$(npm bin)/eslint`) stay allowed. A git configuration key only known
  when it runs (`git config "$k" id`, `core.$x`, `git -c "$k=id"`) is a
  rail, as a dynamic `GIT_CONFIG_KEY_n` is (AC266). `kill $p` over a
  loop of `1 2` now reads `kill 1`, which AC186 makes a rail.
- **AC279** (GRAFT-0195, review fix C1, iteration 537) A `kill` target
  only known when it runs is judged as one that may be `-1`, `0` or a
  process group, a rail: the output of a command substitution or
  arithmetic when the line's substitutions do anything but read a file or
  the shell's jobs (`kill -9 $(echo -1)`, `$((-1))`; `kill $(cat
  server.pid)`, `kill "$(< x.pid)"` and `kill $(jobs -p)` stay allowed), a
  `-` before an expansion (`-${N:-1}`, `-- -$PGID`), a default that is
  such a target (`${N:-1}`), and words `xargs` reads from input other than
  a file (`cat pids | xargs kill` and `xargs kill < pids` stay allowed,
  like `kill $(cat pids)`). Literal input is read as its words: `echo -1
  | xargs kill -9` and `xargs kill <<< -1` ask, `echo 4312 | xargs kill`
  doesn't. Loop values are read by AC278. `kill $!`, `kill %1` and `kill
  $pid` stay allowed.
- **AC280** (GRAFT-0190, review fixes C2 and C4, iteration 538) AC271's
  writes are judged by one predicate on each place a command writes: an
  output redirect's target, the destination of `cp`, `mv`, `ln`,
  `install` or `rsync` (`-t` or the last operand), `tee`'s files, `dd
  of=`, the files of `sed -i`/`perl -i`, and the directory `tar -C` or
  `unzip -d` extracts into. A destination is marked when, normalized
  (`//`, `/./`, `..`, any case), it is `.git` itself or lies under it in
  `hooks` or `config`/`config.worktree` at any depth (submodule and
  worktree gitdirs: `.git/modules/s/config`,
  `.git/worktrees/w/config.worktree`), is a `.gitconfig` or `git/config`,
  is relative after a `cd` into `.git` (`cd .git/hooks && cp ../../x
  pre-commit`, `cd .git; echo … >> config`), has a glob that matches such
  a name (`.gi?/hooks`, `hook[s]`), or holds an expansion on a line that
  names `.git`, `gitconfig`, `GIT_DIR` or `--git-dir`/`--git-path`
  (`d=.git/hooks; cp x $d/p`). Reads stay allowed: `cp .git/config
  /tmp/x`, `cp .git/hooks/pre-commit.sample /tmp/`, `cat .git/config >
  /tmp/c`, `sed -n 1,5p .git/config`, `cp .git/config .git/config.bak`,
  and writes near other dot files (`.gitignore`, `.github`).
- **AC281** (GRAFT-0190, review fix C5, iteration 539) git's work tree is
  judged the same however it is moved: `--work-tree=DIR`, `-C DIR`, `-c
  core.worktree=DIR`, a `GIT_WORK_TREE=DIR` assignment before `git`, or
  one that persists on the line (`export GIT_WORK_TREE=~; git clean -fd`).
  From a work tree outside the workspace, `git clean`, `git stash -u`/`-a`
  (which moves every untracked file there into a stash) and `git reset
  --hard` are rails. `git config core.worktree DIR` is a key that
  redirects every later git command (AC271). `git stash -u`, `git reset
  --hard` and `git --work-tree=~ status` stay allowed.
- **AC282** (GRAFT-0190, review fix M1, iteration 540) AC271 lets
  everyday settings of program-running keys through: an empty value
  (`core.pager ''`); `true`/`false` for `core.fsmonitor` (git's own
  daemon) and `pager.<cmd>`; a known pager or editor by its bare name
  with listed options, AC286 (`core.pager 'less -R'`, `core.editor
  'code --wait'`, `'emacs -nw'`, `pager.diff 'delta --dark'`); git's own
  credential helpers likewise (`store`, `cache --timeout=3600`,
  `osxkeychain`, `manager`); `gpg.program gpg2`; and a URL rewrite with
  no transport helper in the key or value
  (`url.git@github.com:.insteadOf https://github.com/`). Any other
  program, an option with an expansion or a shell metacharacter (`less
  $(id)`, `code -w; id`, `vim -c "!id"`), a `!` helper, or a value of
  `core.hooksPath` still asks.
- **AC283** (GRAFT-0195, GRAFT-0042, review fix M4, iteration 542) A
  chain of wrappers that only start their command (`nice`, `timeout`,
  `nohup`, `setsid`, `stdbuf`, `taskset`, `chrt`, `ionice`, `sudo` or
  `doas` with a command, a bare `env`) is read in one pass over its words,
  each wrapper still counted against AC274's limit of 32 (33 are a rail,
  32 aren't), so a long chain costs about what one wrapper does
  (`sudo`×16000 in front of `true` is judged in tens of milliseconds, not
  over a second). `env X=1 cmd` keeps its assignments with the command it
  runs (`env GIT_WORK_TREE=$HOME git clean -fd` is AC281's rail). The
  rules (AC113) still count each wrapper as a level.
- **AC284** (GRAFT-0178, GRAFT-0190, review fix M5, iteration 543) The
  rails don't replace the sandbox: under the real OS sandbox, a write to
  another repository's hooks that a run approves past the rails
  (`--yes-risky`; `d=…/.git/hooks; echo pwn > $d/pre-commit` is AC280's
  rail) is refused by the sandbox, and AC140 still never offers that
  directory for expansion, so the hook stays unwritten.
- **AC285** (GRAFT-0195, GRAFT-0190, review fixes S3, C1 and C2,
  iteration 544) AC278–AC280 leave everyday lines allowed: the inside of
  `$((…))` is arithmetic and never a command word (`x=$(( $(wc -l < f) +
  1 ))`), while each substitution in it is still walked;
  `jobs -p | xargs kill` reads the shell's own jobs like `$(jobs -p)`;
  and a glob only matches a dot name when it starts with `.`, as the
  shell globs (`cp /dev/null ~/*` and `cp x */hooks/p` don't write to
  `.git`; `cp x .gi?/hooks/p` does).
- **AC286** (GRAFT-0190, review-544 fix S2, iteration 545) AC282's
  everyday pager, editor and credential helper is a bare program name,
  found in `PATH` (no `/`, `~`, `\` or expansion), with only options
  listed for it that change how it shows text or waits (`less -R`,
  `-FRX`, `--use-color`; `code --wait`; `emacs -nw`; `delta --dark`;
  `cache --timeout=3600` or `--timeout 7200`). A path (`/tmp/less`,
  `./less`, `~/bin/less`) or any other option (`delta --pager=id`,
  `emacs --load=x.el`, `less --lesskey-src=k`, `less -O ~/.bashrc`, `code
  --extensions-dir=d`, `store --file=f`) asks, as it did before AC282.
- **AC287** (GRAFT-0190, review-544 fix S4, iteration 546) A link the
  line makes with `ln` to a git path (an operand that names `.git`,
  `gitconfig` or `--git-dir`, or expands on a line that does) makes a
  write below the link's name, or through it, one into the gitdir (AC280):
  `ln -s .git/hooks h && cp x h/pre-commit`, `ln -s .git g; cp x
  g/hooks/pre-commit`, `ln -s .git/hooks/pre-commit p; echo id > p`, also
  inside `sh -c`. Coarse: wherever the `ln` stands on the line. Making
  the link alone (`ln -s .git/hooks h`) and links to other paths stay
  allowed.
- **AC288** (GRAFT-0190, review-544 fix S3, iteration 547) AC280 also
  marks `commondir` and `gitdir` below a `.git` component
  (`.git/commondir`, `.git/worktrees/w/gitdir`): they point git at
  another gitdir whose config and hooks then run. Reads stay allowed
  (`cat .git/commondir`).
- **AC289** (GRAFT-0195, GRAFT-0190, review-544 fix S1, iteration 548)
  The tool runs `sh`, and dash reads `a &>f b` as `a &` followed by `>f
  b`, which runs `b`. A line holding `&>` is also judged with each `&>`
  read as `& >`, and a rail in either reading is a rail (`true &>/dev/null
  kill -9 -1`, `true &>/dev/null git config core.pager id`). `cargo build
  &>/dev/null` and `npm test &> test.log` stay allowed.
- **AC290** (GRAFT-0195, review-544 fix C4, iteration 551) A command word
  that is only a substitution locating a program by a bare name (`which
  NAME`, `command -v NAME`, `type -P NAME`) is judged as that program:
  `$(which python3) -m venv .venv` and `"$(command -v node)" server.js`
  stay allowed, `$(which kill) -9 -1` asks. `xargs -a FILE kill` and
  `xargs --arg-file=FILE kill` read FILE like `xargs kill < FILE` (AC279).
- **AC291** (GRAFT-0195, GRAFT-0190, review-544 fixes P1/C5, P2 and P3,
  iterations 550 and 552) These grow linearly with the line: a lone
  substitution reads its own text, not every substitution on the line
  (`$(echo a); `×1000 is allowed, not too large); a variable that holds a
  substitution's output reads each distinct printed text once per line
  (`p=$(echo a); $p; `×n); a `.git` path is read in one pass
  (`.git/./`×n); and `env NAME=…` stays in AC283's one-pass chain, its
  assignments kept with the command (`nice env X=1 `×n, each wrapper
  still counted against AC274's limit).
- **AC292** (review fix, iteration 573, amends AC18) Repeated compaction is
  idempotent for the task: the task put in front of a new first message is
  the previous first message's text up to its `[Context was compacted.`
  marker, and a trace renders a previous compaction's first message as its
  carried trace or summary only (no task, no closing line). After any number
  of `/compact` rounds with `trace_compaction` the first message holds the
  task twice (in front, and once inside the carried steps), and the earlier
  traces' steps and files are still there.
- **AC293** (review fix, iteration 577) No git command Oxgraft
  runs in the user's repository (the session-start status, `/diff` and
  `--rubric` diffs, `/commit`, worktrees) looks inside a submodule: every
  command carries `-c submodule.recurse=false -c diff.ignoreSubmodules=all`,
  `status` and `diff` also `--ignore-submodules=all` (which beats a
  repository's `submodule.<name>.ignore`), and `/commit` stages the
  workspace's changed tracked files by name instead of `git add -u`. A
  populated submodule whose own config names a clean filter runs nothing.
- **AC294** (review fix, iteration 578) Oxgraft's git always works on the
  repository that holds the workspace: `GIT_DIR`, `GIT_WORK_TREE`,
  `GIT_INDEX_FILE` and the other location variables are removed from its
  git commands, and when the repository's config sets `core.worktree` to
  anything but the directory that holds its `.git` (an absorbed submodule's
  own directory is fine), Oxgraft refuses to run git there with an error
  naming `core.worktree` (the session gets no git summary, `/commit` and
  worktrees fail). `/commit` stages only files inside the workspace, also
  when it is a subdirectory of its repository, and refuses (sending nothing
  to the model) when staged files lie outside it.
- **AC295** (review fix, iteration 581) The protected-path check for `edit`
  and `write` is made on the file the tool will touch: the path as given,
  lexically normalised (`./.git/hooks/x`, `src/../.oxgraft/…`) and resolved
  through symlinks as far as it exists (a planted `hl -> .git/hooks`); a path
  that can't be resolved inside the workspace (a dangling link) counts as
  protected. A `.git` directory or file is protected at any depth (a nested
  repository's `vendor/lib/.git/config`), `.oxgraft/` and the other
  protected directories at the workspace root. In `auto-edit` and
  `full-auto` such writes ask; headless they are refused.
- **AC296** (review fix, iteration 585) Every filter and diff driver the
  repository's own config defines (`filter.<name>.clean`, `.smudge`,
  `.process`, `diff.<name>.textconv`, `.command`) is switched off in every
  git command Oxgraft runs there, whatever its name: one with `=` in it
  (`[filter "a=b"]`) or one that is not UTF-8 is overridden through
  `GIT_CONFIG_COUNT` / `GIT_CONFIG_KEY_n` / `GIT_CONFIG_VALUE_n` with the
  key's exact bytes (after any such entries Oxgraft was started with). Where
  a name can't be passed exactly (`=` with git before 2.31, non-UTF-8 on
  Windows), git is not run there at all.
- **AC297** (review fix, iteration 587) Nothing in a planted workspace that
  is a named pipe or device blocks Oxgraft for good: reading the
  repository's git config (an `include.path` naming a pipe) gives up after
  10 s and git is then refused there (fail closed); `glob`, `grep`, the repo
  map and the language-server file scan leave out a directory whose
  `.gitignore`, `.ignore` or `.git/info/exclude` is such a file (`grep`
  says so in its "search incomplete" note) and refuse a search rooted at or
  below one; `grep` reads only regular files; and the sandbox reads a
  worktree's `.git` and `commondir` only when they are regular files.
- **AC298** (review fix, iteration 588) Every git command Oxgraft runs in
  the user's repository (`/commit`, worktree create, commit, apply and
  discard, the session-start summary, `--rubric`'s diff) is bounded by a
  timeout (5 minutes for `/commit` and worktrees) and fails with an error
  naming the command when it runs over, never waiting on it for good. A
  `.gitattributes` or `.gitignore` in the workspace or a directory above it
  up to the repository's top, or a `.git/info/attributes` or
  `.git/info/exclude`, that is not a regular file (a named pipe, socket or
  device, which git would open and wait on) refuses git there up front,
  with an error naming the file.
- **AC299** (GRAFT-0209, iteration 597) With `compaction_file_lists = true`
  (trial, default false), every compaction (model summary or model-free
  trace) appends to the new first message a `<modified-files>` and a
  `<read-files>` list, newest first, built up over every earlier compaction
  of the session and kept in it (saved, resumed and forked; a fork starts
  its own checkpoint count). Only file-tool calls whose result is not an
  error count: `write` and `edit` modify, `read` of a file (not a
  directory) and `grep` of one file read. With checkpoints on (top level),
  the paths changed between checkpoints that end an agent turn (`turn N`,
  `rubric`) count as modified too, so shell-made changes are listed; the
  intervals that end at `start` or `pre-restore` (the user's) are not. A
  modified path leaves the read list. Each list shows at most 100 paths and
  2,800 characters, then `+N more`; control characters in a path show as
  `?`. With the key off, nothing is appended and the session stores nothing.
- **AC300** (review fix, iteration 589; amends AC2) Ctrl-C while a provider
  request is failing stops the retries: no further attempt is made, a wait
  between attempts (up to `max_wait`) ends within 100 ms, and the run stops
  "interrupted by the user" rather than failing or going on with a late
  success. The rubric grader's retries stop the same way.
- **AC301** (review fix, iteration 590; amends AC2) Ctrl-C during a turn's
  tool calls leaves no work after them: the results message is still added
  and saved, but the automatic verify command doesn't run, no verify-gate,
  mistake or stale-results note is added, the context is not compacted (no
  summary request), and the run stops "interrupted by the user", also on the
  last turn.
- **AC302** (review fix, iteration 590; with SPEC-0003 AC91) Ctrl-C while
  the model's final answer arrives asks nothing more of the model and
  appends nothing it would never see: no todo reminder, continuation,
  checklist or stop-hook round. A complete answer ends the run done with it;
  a reply cut off at `max_tokens` or without text, or a finish that `--until`
  or a rubric would have to judge, ends it stopped "interrupted by the
  user"; an answer that doesn't match `--output-schema` ends it stopped with
  the schema problems (fail closed).
- **AC303** (review fix, iteration 591; amends GRAFT-0041's breaker) A call
  the harness refuses without running it (past the per-turn cap of 32 calls,
  after Ctrl-C, in a reply cut off at `max_tokens`, or by the verify gate)
  leaves the consecutive-mistake count as it is: it neither counts as a
  failure nor resets the count. A turn of 44 valid calls ends done, and
  Ctrl-C in a turn of 13 or more calls stops the run "interrupted by the
  user", sequential or in a parallel batch.
- **AC304** (review fix, iteration 591; with SPEC-0003 AC99) Calls run as a
  parallel batch of reads (`parallel_reads`) after the pre-finish checklist
  withdraw the earlier answer as sequential calls do: a run stopped after
  them ends stopped.
- **AC305** (review fix, iteration 592; amends AC4) The tokens a subagent
  (`task`) spends are the run's: they count toward `max_session_tokens`, the
  turn meter, the run's reported usage and the `session_finished` totals
  (and once only in the session's per-model totals). A subagent gets what is
  left of its parent run's budget, not a budget of its own.
- **AC306** (review fix, iteration 593; GRAFT-0126) A session lock left by
  a process that is gone is reclaimed also when its pid was reused. A lock
  naming Oxgraft's own pid is held only if this process took it (its nonce
  is one it holds): a container restarted with the same pids and hostname
  finds its earlier lock stale. On Linux the lock also records the owner's
  start time (clock ticks since boot) and the boot id, and a lock from
  another boot, or whose pid now belongs to a process that started at
  another time, is stale. Where that can't be told (macOS, Windows, a lock
  written without them) a live pid still holds the lock (fail closed), and
  the refusal names the file to delete if that process is gone.
- **AC307** (review fix, iteration 594; GRAFT-0131, GRAFT-0138) A request
  the provider rejected and Oxgraft sends again (after compacting on a
  context overflow, or with the configured output limit after a raised one
  was refused) is retried within the same turn: it doesn't use up one of
  `max_turns`, so on the last turn the retry is still sent once, rather than
  the run ending "reached max turns" after a paid summary request.
- **AC308** (review fix, iteration 594; GRAFT-0101) `--output-schema`
  checks a `type` given as a list of names (`["integer", "null"]`): the value
  must be one of them. A number with no fractional part (`1.0`, `-2e3`) is an
  `integer`, as JSON Schema counts it.
- **AC309** (review fix, iteration 605; amends AC299) In the compaction file
  lists a path never closes or opens a tag: `<` and `>` show as `&lt;` and
  `&gt;`, and line and paragraph separators (U+2028, U+2029) and bidi
  controls (U+061C, U+200E, U+200F, U+202A-202E, U+2066-2069) show as `?`,
  as control characters do.
- **AC310** (review fix, iteration 606; amends AC299) The session keeps at
  most 400 paths per compaction file list (the newest); older ones are
  dropped and only counted, and the count is added to the list's `+N more`
  line. Adding a compaction's paths takes time linear in the number of
  paths (one pass with a set), so 40,000 shell-made paths merge in well
  under a second.
- **AC311** (review fix, iteration 660; amends AC6) An approval prompt
  that offers no "always" (a risk rail, a memory note or a hook's ask) never
  takes an answer as "always": `a`, `always` and replies starting with
  "always" are refused with a note that the question is asked every time,
  and the prompt is shown again. Core records no "always" key from such an
  approval whatever the approver answers, so a later ordinary command with
  the same prefix (`rm y` after a risky `rm -rf d`) is still asked about.
- **AC320** (review fix, iteration 670; amends AC18, AC292; GRAFT-0159)
  A compaction's first message holds the task and the opening notes block
  once. The history a context strategy traces shows the task's text as a
  pointer to the task core puts in front, and leaves out the notes block
  core carries on its own; the history itself is not changed. The trace
  cuts what the user and the assistant wrote to 2,000 characters per
  message. A trace made without a model call that would not make the
  history smaller (estimated tokens) is not used: `trace_compaction` asks
  the model for a summary instead, `summary_with_trace_fallback` reports
  the compaction failed, and the thrash breaker acts as for any failure.
  A run whose task is most of the window finishes.
- **AC321** (review fix, iteration 671; GRAFT-0119, GRAFT-0131) A context
  overflow caused by the newest tool results is recovered. When the summary
  request overflows even with the older tool output stubbed, it is sent once
  more with every tool result cut to its first 1,000 characters (images left
  out, each cut marked with a note to read it again in smaller pieces). Only
  that request is cut: the history keeps the results until the summary
  replaces it. Four 27 KB reads in one turn in a 20k window end in a summary
  and the run goes on.
- **AC322** (review fix, iteration 672; with AC300) Ctrl-C while the
  overflow compaction is failing ends the run "interrupted by the user",
  not failed.
- **AC323** (review fix, iteration 673; amends AC292; GRAFT-0076) The
  session keeps the latest top-level run's task, and a manual `/compact`
  puts that task in front, not the first run's, labelled
  `[The latest request in this session (it may already be done):]`, and
  the message ends by saying not to start it again if it is done but to
  wait for the user's next message. A session saved without it uses the
  latest user request in its history (without an earlier compaction's
  summary or label).
- **AC324** (review fix, iteration 674; amends AC292; GRAFT-0159,
  GRAFT-0209) A trace carries a previous compaction's work without the parts
  core regenerates each time (the file lists, the archive note and the
  scratchpad manifest), so the file lists appear once (the latest, merged),
  and the carried work keeps only its newest 8,000 characters with a note
  saying how much was left out. Thirty `/compact` rounds with
  `trace_compaction` and `compaction_file_lists` keep the first message
  under 12,000 bytes.
- **AC325** (review fix, iteration 675; with AC301; GRAFT-0159) With
  `summary_with_trace_fallback`, a summary that failed because of Ctrl-C
  does not fall back to a trace: the history is left as it was.
- **AC326** (review fix, iteration 676; GRAFT-0076) `/compact` closes the
  tool calls an interrupted run left unanswered (as a run does, with the
  same warning) before the summary request, so a resumed session can be
  compacted first.
- **AC327** (review fix, iteration 677; amends AC299; GRAFT-0209) The
  compaction file lists' size cap counts each path as shown, after `<` and
  `>` are escaped.
- **AC330** (review fix, iteration 680; amends AC1) On Linux the sandbox
  drops every capability (`--cap-drop ALL`): run as root, where bubblewrap
  makes no user namespace, a command has `CapEff` 0 and can't remount `/`
  read-write (`mount -o remount,rw,bind /` fails); the workspace stays
  writable.
- **AC331** (review fix, iteration 685) The probe run before every
  bubblewrap sandbox passes `--cap-drop ALL` and `--new-session`; a
  bubblewrap without them (before 0.3) refuses the sandbox, saying it is too
  old. `oxgraft doctor`'s sandbox check also runs, inside the sandbox, a test
  that the command has no capabilities and can't open `/dev/tty`.
- **AC332** (review fix, iteration 681) On Linux a sandboxed command runs in
  a session of its own (`--new-session`), with no controlling terminal:
  opening `/dev/tty` fails (ENXIO), so it can't push input into the user's
  terminal with TIOCSTI or write escape sequences to it past Oxgraft's
  output capture. Its session leader is inside the sandbox.
- **AC333** (review fix, iteration 683; amends AC100) The seccomp filter's
  `socket` rule is an allowlist: `AF_INET`, `AF_INET6` and `AF_NETLINK`.
  Every other family is refused with `EAFNOSUPPORT`, with or without
  network: `AF_UNIX` (as before), `AF_VSOCK` (which a network namespace
  doesn't isolate: in a VM it reaches the hypervisor host), `AF_PACKET`,
  `AF_ALG` and the rest. `socketpair` is allowed only for `AF_UNIX` stream
  and seqpacket pairs.
- **AC334** (review fix, iteration 684) A workspace (or an extra writable
  path) that is the home directory (`$HOME`) or holds it refuses the sandbox
  (fail closed) with a message saying why: shell startup files, `~/.ssh` and
  `~/.config` would be writable and run outside the sandbox later.
- **AC335** (review fix, iteration 684; amends AC10) `.ssh` and `.gnupg` are
  read-only under every writable root, like `.aws`. The sandbox's read-only
  names and core's `sandbox_expansion::PROTECTED_NAMES` are the same set (a
  CLI test compares them).
- **AC336** (review fix, iteration 682; amends AC10) The hooks directory
  `core.hooksPath` names for the workspace's repository, and for each nested
  repository, is read-only in the sandbox when it is inside a writable root,
  with the directories leading to it (they can't be renamed away); for
  husky's `.husky/_` the `.husky` above it too. It is read with a git outside
  every writable root (`git config --path --get core.hooksPath`; a relative
  value is taken from the top of the work tree), which runs no program the
  repository names, also when the repository is owned by another user (its
  owner's git runs the hooks); one that doesn't exist yet gets a placeholder. A symlink
  on the way refuses the sandbox, as does git not answering within 5 s or
  more than 64 repositories to ask about.
- **AC337** (review fix, iteration 682; amends AC10) Every nested
  repository below the workspace is read-only in the sandbox: a `.git`
  directory, a `.git` file and the git directory it names, and a directory
  that is a git directory by content (`HEAD` beside `objects`, `refs`,
  `commondir` or `gitdir`: a bare repository). The walk doesn't follow
  symlinks or enter the workspace's own protected directories, and fails
  closed: a nested `.git` that is a symlink, a directory it can't read but
  the command could enter, or more than 200,000 entries refuses the sandbox.
  No directories above a nested repository are bound, so it can be removed
  as a whole except for its mounted `.git` (`rm -rf` stops there with EBUSY).
- **AC338** (documentation, iteration 686) What AC336 and AC337 can't
  cover, by construction: a repository the command creates (`git init`, a
  `.git` put where none was, including an empty submodule directory), a
  `core.hooksPath` set later from outside the workspace, hook managers
  configured by ordinary workspace files (`.pre-commit-config.yaml` local
  hooks, `lefthook.yml`), and nested repositories below extra writable paths
  (which keep only their top-level protected names). The walk runs before
  each sandboxed command and costs time in proportion to the workspace.
- **AC339** (documentation, iteration 686) macOS Seatbelt has no
  counterpart to AC332 (the profile allows writes to `/dev/tty`, and the
  command shares the terminal) and its `(allow default)` profile leaves Mach
  services reachable (launchd, Apple Events). Both are unconfirmed for want
  of a Mac and are listed in ADR 0020's known sandbox gaps and the safety
  docs for the maintainer.
- **AC340** (review fix, iteration 690) `web_fetch` follows a redirect
  only when it stays on the same scheme, host and port as the URL being
  fetched (the origin the call was approved for), at most 5 hops, and checks
  the destination again on every hop. A redirect to another scheme, host or
  port is not followed.
- **AC341** (review fix, iteration 690) For a cross-origin redirect
  `web_fetch` returns (not as an error) a result naming the redirect target
  and telling the model to fetch it with its own `web_fetch` call, which then
  goes through approval and the address checks; none of the target's
  response is returned. A target that is itself blocked (AC342) is refused
  as an error. A redirect from `127.0.0.1` to `localhost/admin` returns
  nothing from `/admin`.
- **AC342** (review fix, iteration 691) `web_fetch` judges an IPv4 address
  embedded in an IPv6 address as that IPv4 address: IPv4-mapped
  (`::ffff:a.b.c.d`), IPv4-compatible (`::a.b.c.d`), NAT64
  (`64:ff9b::/96`), 6to4 (`2002::/16`) and Teredo (`2001:0::/32`, server
  address or inverted client address). So `169.254.169.254` is refused in
  every one of these forms, both in the URL and at connect time.
- **AC343** (review fix, iteration 691) The local-use NAT64 prefix
  `64:ff9b:1::/48` is refused as a whole by `web_fetch` (where the IPv4
  address sits depends on the prefix length). Embedded loopback
  (`::ffff:127.0.0.1`, `64:ff9b::127.0.0.1`, …) stays allowed, as
  `127.0.0.1` itself is for local dev servers.
- **AC345** (review fix, iteration 692; amends AC330) Started by root
  (effective uid 0), where bubblewrap makes no user namespace, a sandboxed
  command keeps `CAP_CHOWN`, `CAP_DAC_OVERRIDE` and `CAP_FOWNER` and no
  other capability (`--cap-drop ALL` then `--cap-add` for those three;
  `CapEff` `0xb`); any other user keeps none (`CapEff` 0). So root can
  write, `mkdir`, `chmod`, `touch -d`, `cp -a` and `tar x` (owners kept) in
  a workspace owned by another user (`docker run -v $PWD:/src`), while
  `mount -o remount,rw,bind /` still fails (no `CAP_SYS_ADMIN`), read-only
  binds (`.git`, hooks, nested repositories) still fail with EROFS, and
  `chmod` of one fails too.
- **AC346** (review fix, iteration 692; amends AC331) The probe run before
  every bubblewrap sandbox passes the same capability options the command
  gets (as root, the `--cap-add`s too). `oxgraft doctor`'s sandbox check
  passes when the command's `CapEff` has no bit outside `0xb` (AC345) and
  fails, naming capabilities beyond file permissions, for any other
  (`CAP_SYS_ADMIN`, `CAP_SYS_PTRACE`, all of them).
- **AC347** (review fix, iteration 693; amends AC337, AC338) The walk for
  nested repositories has no entry cap: it walks every directory below the
  workspace, gitignored ones included (a sandboxed command can write
  `.gitignore`, so skipping ignored directories would let it hide a
  repository from the next walk). A directory whose device, inode,
  modification and change times and link count are unchanged since an
  earlier walk in the same process holds the same entries and is not read
  again (one `lstat`); only directories whose change time is at least 3 s
  old are remembered (a change in the same clock tick keeps it). A walk
  that takes more than 20 s refuses the sandbox with a message saying so;
  what it read is remembered, so the next command's walk goes further.
  Measured (debug build, warm page cache): a workspace with a gitignored
  `node_modules` of 250,000 files (280,000 entries, 30,000 directories)
  runs sandboxed commands, the first one about 0.5 s slower and the next
  ones about 20 ms slower than in an empty repository.
- **AC348** (review fix, iteration 693; amends AC336) The hooks directory
  of every work tree in the workspace (itself and each nested repository)
  is looked up however many there are, up to 8 git lookups at a time, in
  the walk's order; only lookups that take more than 20 s together refuse
  the sandbox (a folder of 70 repositories runs sandboxed commands; more
  than 64 used to refuse them).
- **AC349** (review fix, iteration 694; amends AC337) The directories
  between a writable root and each nested repository's protected path, the
  nested work tree included, are bound onto themselves like AC336's
  ancestors: they can't be renamed or removed (EBUSY), so a command can't
  `mv vendor/lib vendor/moved`, recreate `vendor/lib/.git` from a copy and
  write its config; files inside them stay writable.
- **AC350** (review fix, iteration 695; amends AC337) A directory below
  the workspace that the user owns but can't read or enter (`chmod 000`,
  `0400`) is kept read-only whole, with the directories above it pinned
  (AC349): the command could `chmod` it back and reach a repository the
  walk didn't see. One owned by another user that the user can't enter is
  skipped (the command can't enter or `chmod` it either); one the user can
  enter but not read still refuses the sandbox.
- **AC351** (review fix, iteration 696; amends AC336) The git the sandbox
  asks about hooks directories runs without the location variables in
  Oxgraft's environment (`GIT_DIR`, `GIT_WORK_TREE`, `GIT_INDEX_FILE`,
  `GIT_COMMON_DIR`, `GIT_OBJECT_DIRECTORY`,
  `GIT_ALTERNATE_OBJECT_DIRECTORIES`, `GIT_NAMESPACE`, `GIT_CONFIG`,
  `GIT_CEILING_DIRECTORIES`), so it always answers for the repository that
  holds the directory asked about: with `GIT_DIR` naming another
  repository, the workspace's `core.hooksPath` directory stays read-only.
- **AC352** (review fix, iteration 697; amends SPEC-0004 AC73) A checkpoint
  that fails because one of its git commands ran past its timeout
  (SPEC-0004 AC57) switches checkpoints off for the run at once, with a
  warning saying it timed out and would again; other failures are still
  retried until 3 in a row. A snapshot that always times out stalls a run
  once (up to 10 minutes), not three times.
- **AC353** (review fix, iteration 698) `write` saves "no file" for undo
  only when the path holds no file (or a parent directory is missing). When
  a file is there but can't be opened or read (a write-only file for a
  user other than root, a path that changed while it was opened), the write
  is refused with an error saying undo couldn't restore it, and the file
  is left as it was.
- **AC354** (documentation, iteration 699) Known gaps after AC345–AC353,
  listed in ADR 0020: config files that a repository's config includes from
  inside the workspace (`[include] path = ../shared.gitconfig`,
  `includeIf`) stay writable, so a command can set `core.fsmonitor` or
  `core.hooksPath` that the user's next git runs outside the sandbox; on
  macOS the hooks lookup may use the `/usr/bin/git` stub of a Mac without
  the Command Line Tools, whose failure reads as "no hooks directory"
  (unconfirmed, no Mac); AC347's cache trusts directory change times,
  which some network and FUSE file systems don't keep, so there a
  repository made between two commands can be missed until the directory
  changes again; root's sandboxed commands can read other users' files
  again (`CAP_DAC_OVERRIDE`; reading was never confined); and nested
  repositories inside a pinned directory can't be renamed or removed as a
  whole from the sandbox.
- **AC355** (review fix, iteration 710; amends AC336, AC337, AC354) The
  config files git reads for the workspace's repository and for each nested
  repository are read-only in the sandbox when they are inside a writable
  root, with the directories leading to them (they can't be renamed away,
  like AC349's). The files: the system and global ones and the
  repository's own (AC356, AC374), and every file their `include.path` and
  `includeIf.*.path` entries name (amended by AC374: the trusted git of
  AC336 and AC351 no longer lists them per repository with `--includes`;
  it lists the system and global files once, and reads each file alone).
  One already inside a read-only path, or listed explicitly as writable, is
  left as it is. So `[include] path = ../shared.gitconfig` no longer lets a
  command write `core.fsmonitor` or `core.hooksPath` into
  `shared.gitconfig` for the user's next git to run outside the sandbox.
- **AC356** (review fix, iteration 710) An include whose condition doesn't
  match now (`includeIf "onbranch:…"`, `"gitdir:…"`, `"hasconfig:…"`) can
  match later, so every file found is also read for its own includes
  (`git config --file <f> --list -z`, amended by AC370 and AC374; the keys
  that start `include.` or `includeif.` and end in `path`), whatever their
  condition, and those are followed in turn. A relative path is taken from
  the directory of the including file, as git takes it, and resolved as
  the kernel resolves it (AC372, AC373); git expands `~/`, `~user/` and
  `%(prefix)/` (one it can't expand names no file, AC375). An include
  cycle is followed once. The repository's own `config` and
  `config.worktree` (in the git directories of the nearest `.git`) are
  read directly, since git leaves a repository with an extension it
  doesn't know out of its listing while a newer git reads it.
- **AC357** (review fix, iteration 710) An included file that doesn't
  exist yet and would sit inside a writable root gets an empty placeholder
  file (git reads it as an empty config), with placeholder directories on
  the way, mounted read-only and removed after like AC10's placeholders,
  so the command can't create it. Not the nearest existing directory kept
  read-only: for the usual `../local.gitconfig` that is the workspace
  itself. Not a refusal: an optional per-developer include that is missing
  is common and would stop every sandboxed command.
- **AC358** (review fix, iteration 710; amended by AC370, AC375) The
  config lookup fails closed, refusing the sandbox, when a symlink on the
  way to a config file sits in a writable directory (it could be pointed at
  a writable file); when git can't list the system and global config or
  can't read a config file that exists (a broken config; the refusal names
  the file and quotes git); when includes go more than 10 deep (git's own
  limit; the refusal names the file and the key that included it) or more
  than 64 config files inside the writable roots (1,024 in all) are found
  for one repository; and when the lookups pass AC348's 20 s budget
  (shared with the hooks lookups) or one git call takes over 5 s. A link
  inside a read-only path (`.git/config` as a link) is fine.
- **AC359** (documentation, iteration 711) What AC355–AC358 don't cover:
  an include added later from outside the workspace (the user's global
  config edited after the command started), includes of a repository the
  command creates (AC338), a `~/` include when the user's later git has
  another `HOME` than Oxgraft, and nested repositories below extra
  writable paths (AC338). On macOS the same paths go into the Seatbelt
  profile's write denials, which also stop a missing file from being
  created (no placeholder needed); unconfirmed for want of a Mac. AC377
  lists what is still open after AC370–AC376.
- **AC360** (GRAFT-0212, trial; iteration 720) With
  `sandbox_hide_credentials = true`, sandboxed commands can't read these
  credential stores under `HOME`: the directories `~/.ssh`, `~/.aws`,
  `~/.gnupg`, `~/.config/gcloud`, `~/.azure`, `~/.kube`, `~/.config/gh`, and
  the files `~/.docker/config.json`, `~/.netrc`, `~/.git-credentials`. Under
  bubblewrap each existing directory is replaced by an empty tmpfs
  remounted read-only (`--tmpfs`, `--remount-ro`) and each file by
  `/dev/null` (`--ro-bind`), after every other mount, so `cat ~/.ssh/id_rsa`
  fails with "No such file or directory", `~/.netrc` reads as empty, nothing
  written there lands anywhere, and a hidden path can't be removed, renamed
  or hard-linked (a mount point). A store that doesn't exist is left alone
  (the home directory is read-only, so the command can't create it).
  Amended by AC380 (stores environment variables move elsewhere) and
  corrected by AC385 (a hidden file fails to open rather than reading as
  empty).
- **AC361** (GRAFT-0212) A workspace secrets file is one named `.env` or
  `.env.<name>`, in any case, except the committed templates
  `.env.example`, `.env.sample`, `.env.template`, `.env.defaults`,
  `.env.dist` and `.env.schema` (after Codewhale v0.10.5, which exempted
  them because hiding them broke `git status`), which stay readable.
  `.envrc`, `.env.` and `.environment` are not secrets files.
- **AC362** (GRAFT-0212) The workspace's secrets files are found by the
  nested-repository walk of AC337, which runs before every sandboxed
  command and caches unchanged directories (AC347), so finding them costs
  no extra directory reads. Under bubblewrap each regular file (or link to
  one) is replaced by `/dev/null`; a link is hidden at its target, so
  reading it through any link (`ln -s .env settings; cat settings`) gives
  nothing. A directory named `.env` (usually a Python virtualenv), or a link
  to one, is not hidden, nor is a link that leads nowhere. A secrets file a
  command creates is hidden from the next command on, not from the one
  that made it.
- **AC363** (GRAFT-0212; unconfirmed for want of a Mac) Under Seatbelt the
  profile ends with `(deny file-read* …)` for the stores (`subpath` for
  directories, `literal` for files and for a link's own path), then, for
  each writable root, `(deny file-read-data (regex …))` for every path whose
  last component is `.env` or `.env.<name>` (any case), made later or not,
  followed by `(allow file-read-data (regex …))` for the templates of AC361
  (later rules win). Only `file-read-data` for `.env` names, so `lstat`
  (and `git status`) still works; listing a `.env` directory is denied too.
  Amended by AC378 (writes denied by the same regex and for the stores,
  Seatbelt's temporary directories covered, the rules placed before the
  read-only paths) and AC379 (both regexes from one definition,
  case-insensitive templates, `.env.` not denied). Still untested on
  macOS (AC386).
- **AC364** (GRAFT-0212) Stores are resolved through links before they are
  hidden: a `~/.aws` that links to `~/dotfiles/aws` hides the target, the
  real files, whatever path reaches them; Seatbelt also denies the link's
  own path. A file inside a hidden directory is hidden with it, not
  mounted on separately.
- **AC365** (GRAFT-0212) Fail closed: with hiding on, the sandbox is
  refused (the command is not run, `sandbox unavailable`) when `HOME` is not
  set to an absolute path or can't be resolved, when a store exists but
  can't be resolved or looked at (a dangling `~/.kube` link, a permission
  error), when a secrets file can't be resolved for any reason but its
  absence, or when the workspace or another writable root is inside a
  store (hiding the store would hide it). A store that vanishes between the
  check and bubblewrap's start makes bubblewrap fail (no `-try` mount).
- **AC366** (GRAFT-0212) When hiding is on and the profile's sandbox
  confines commands, the system prompt names the hidden stores and says
  `.env` files can't be read (AC385), templates excepted, and that the model
  should not look for another way to read them but say which step needs a
  secret. Nothing is added when commands run unconfined.
- **AC367** (GRAFT-0212) `sandbox_hide_credentials` is off by default and
  applies to every sandboxed command of `run` and `chat` (subagents',
  `bash` and custom tools alike). Any config may turn it on, an untrusted
  workspace included (it only narrows the sandbox); only the user config
  or a trusted workspace may turn it off (an untrusted workspace's `false`
  is ignored with a warning). `oxgraft config` shows it. No profile turns
  it on yet, `sandboxed` included: changing that profile needs the
  evaluation the graft record asks for.
- **AC368** (GRAFT-0212) Hiding is in the OS sandbox only. The approval
  rules that refuse a command or a file tool naming a `.env` file
  (GRAFT-0128) are unchanged and still apply first; the file tools
  (`read`, `grep`, …), which run in Oxgraft's own process, are not affected
  by `sandbox_hide_credentials`, and neither are commands run without a
  sandbox (`sandbox = "none"`).
- **AC369** (documentation, GRAFT-0212) Known gaps: a hard link to a
  secret made before the session (another name for the same file, which a
  path-based hide can't see) and a copy of one; secrets files inside the
  workspace's own protected directories, which the walk doesn't enter
  (`.git`, `.oxgraft`, `.agents`, `.claude`, `.codex`, `.gemini`), and
  under extra writable paths (a sandbox expansion, the scratchpad); other
  credential files (`~/.npmrc`, `~/.cargo/credentials.toml`, `~/.pypirc`,
  `.envrc`, cloud SDKs not listed) and other users' home directories; the
  stores of another `HOME` than Oxgraft's (`sudo` keeps the caller's
  `HOME` or not, depending on the system); and secrets in the environment,
  which GRAFT-0094 covers instead. Windows has no OS sandbox, so nothing is
  hidden there. Amended by AC380 (stores moved by environment variables are
  now hidden), AC383 (secrets files inside a bare-looking directory are now
  found; `.git` directories are still not entered) and AC386 (under
  Seatbelt a hard link made during the session is a gap too; untested on
  macOS).
- **AC370** (review fix, iteration 734; amends AC356, AC358) A config file
  is handed to git under its own name (`git config --file <f>`, the path
  passed as bytes, never re-encoded). Before, a name that isn't UTF-8 was
  re-encoded, git couldn't open it and exited 1, and that read as "no
  includes", so what it included stayed writable. git exiting non-zero
  reading a file that exists refuses the sandbox, naming the file and
  quoting git.
- **AC371** (review fix, iteration 734) Every path the sandbox names to
  bubblewrap (its arguments) or Seatbelt (the profile) must be valid UTF-8:
  the workspace, the writable roots, the read-only paths, the pinned
  directories, the links and the hidden credential stores. One that isn't
  refuses the sandbox before anything runs, naming it, rather than being
  re-encoded, which named another path: bubblewrap then failed with "Can't
  find source path", and a Seatbelt rule would have left the real path
  writable (or readable).
- **AC372** (review fix, iteration 735) Paths to config files and hooks
  directories are resolved as the kernel resolves them, component by
  component, not folded lexically. A `..` that steps out of a missing
  directory pins the first missing component of that run: it gets an empty
  read-only placeholder directory, removed after like AC10's, so the
  command can't make it a link. With `include.path = ../later/../local.inc`
  and `later` missing, Oxgraft protected `local.inc` alone, and a command
  could `ln -s a/b later` and write `a/local.inc`, which the user's next
  git read (confirmed with bubblewrap). Refusing such paths instead would
  stop every sandboxed command for a config that only names a file that
  doesn't exist; pinning the missing directory keeps the path pointing
  where it points now, which the placeholder covers.
- **AC373** (review fix, iteration 735) An existing directory that a `..`
  on the way to a config file or hooks directory steps out of
  (`../src/../other.inc`), and a directory an include names (AC375), is
  pinned with the directories above it like AC349's work trees: it can't
  be renamed or removed (under Seatbelt, a `literal` denial), so it can't be
  replaced by a link or a file, while what is inside stays writable. One
  inside a read-only path (`.git` in `.git/../x`) or a writable root
  itself is left as it is.
- **AC374** (review fix, iteration 736; amends AC336, AC355, AC356) The
  lookups run git in no repository (`GIT_DIR=/dev/null`): once per
  sandboxed command it lists the system and global config files and the
  `-c`/`GIT_CONFIG_COUNT` entries (`git config --no-includes --show-origin
  --list -z`); every config file is read alone (no system or global
  config) at most once per command however many repositories read it, and
  what it held is kept for later commands, keyed on the file's device,
  inode, modification and change times (seconds and nanoseconds) and size,
  read through links, and on `HOME`; a file whose change time is under 3 s
  old is not kept (a change in the same clock tick could leave it as it
  was, as AC347's walk). Every file in the include chain is checked on
  every lookup, so a change anywhere in it reads that file again and a new
  include is found. `core.hooksPath` is taken from every file followed,
  whatever its include's condition (an `onbranch:` include can match
  later), a relative value from the top of the work tree (the directory
  holding the nearest `.git`, or a `core.worktree`), instead of asking git
  in each repository: a repository git leaves out (an unknown extension)
  or whose config git can't parse no longer hides its hooks directory.
- **AC375** (review fix, iteration 737; amends AC358) Config that git only
  warns about or never reads doesn't refuse the sandbox: an include naming
  a directory (`../src`, `..`, an empty path) holds no config and is only
  pinned (AC373) so it can't become a file; an include git can't expand
  (`~nosuchuser/x`) names no file git could read; an include key without a
  value names no file; and only config files inside a writable root (and
  not in a read-only path) count toward the 64-file limit, so a large set
  of the user's own includes elsewhere is followed (to 1,024 files in
  all). Anything that could hide a writable config still refuses: a file
  git can't parse, a link in a writable directory, a limit passed.
- **AC376** (measurement, iteration 736) The git lookups for the workspace
  alone and with 20 nested repositories, each with an include (the ignored
  test `git_lookup_timings`, release build, this machine): before AC374,
  10.7–12.8 ms and 68–89 ms per sandboxed command (warm median); after,
  1.8 ms and 2.8–3.6 ms once the files are kept, 8.3–9.3 ms and
  15–24 ms the first time.
- **AC377** (documentation, iteration 738) Known gaps after AC370–AC376:
  a hooks directory or include the user's later git takes from somewhere
  else than Oxgraft's (another `HOME`, `GIT_CONFIG_GLOBAL` or `-c`), and
  an empty system or global config file inside a writable root (git lists
  no entry for it, so it isn't known to protect); a file changed without
  moving its change time (a file system that doesn't keep it, as AC354
  notes for the walk) can be read from the cache until it changes again;
  hooks directories are now taken from every config file, so one an
  include under another condition names is read-only too (more protected,
  never less); a pinned directory (AC373) can't be renamed or removed by a
  sandboxed command; and a path that isn't UTF-8 among the protected ones
  stops the sandbox until it is renamed. macOS remains unconfirmed.
- **AC378** (review fix, iteration 750; amends AC363; untested on macOS,
  for want of a Mac) Under Seatbelt a secrets file can't be moved to a name
  the read rule doesn't match (`mv .env x; cat x`): after the read deny,
  each writable root and each of Seatbelt's own temporary directories
  (`/private/tmp`, `/private/var/folders`, where a command could move a
  directory holding one) gets `(deny file-write* (regex …))` with the same
  regex, so a `.env` name can't be renamed, removed or created there, and
  the templates are allowed again for reads and writes. The stores are
  denied `file-write*` as well as `file-read*`, and the directories between
  a writable root and a store inside it (one an AC380 variable points into
  the workspace) get a `literal` write deny, so the store can't be moved
  out from under its path; a secrets file needs no such pin, the regex
  follows it by name. These rules sit after the writes allowed and before
  the read-only paths' denies (later rules win), so a template's write
  allowance can't reopen a protected path, and the stores' denies come
  after the templates' allowances, so a store named like a template stays
  hidden. Only operations the profile already used are named
  (`file-read*`, `file-read-data`, `file-write*`); no `file-link`. Under
  bubblewrap nothing changes: each hidden file is a mount point (AC360).
  Behaviour change: with hiding on, a command under Seatbelt can't create
  a `.env` (`cp .env.example .env` fails); under bubblewrap it can.
- **AC379** (review fix, iteration 751; amends AC363) bubblewrap and
  Seatbelt agree on which names are secrets: both are built from one
  definition (the `.env` stem and the template list of AC361), and the
  Seatbelt regexes are checked against `is_env_secret` over the same
  names in a test. The template regex is case-insensitive too, so
  `.ENV.EXAMPLE` stays readable under Seatbelt, and `.env.` (an empty
  suffix) is no longer denied there.
- **AC380** (review fix, iteration 755; amends AC360) With hiding on, the
  stores environment variables move away from `HOME` are hidden too, by
  the rules of AC360, AC364 and AC365: `$XDG_CONFIG_HOME/gcloud` and
  `$XDG_CONFIG_HOME/gh`, `$GH_CONFIG_DIR`, `$CLOUDSDK_CONFIG`, every entry of
  `$KUBECONFIG` (a `:`-separated list), `$AWS_SHARED_CREDENTIALS_FILE`,
  `$AWS_CONFIG_FILE`, `$DOCKER_CONFIG/config.json` and `$GNUPGHOME`, as
  Oxgraft's own environment sets them. One that doesn't exist is left
  alone; an empty value, or an empty `KUBECONFIG` entry, counts as unset.
  The model's note names the variables.
- **AC381** (review fix, iteration 755) Fail closed as AC365 does: a value
  of an AC380 variable that is not an absolute path, a store it names that
  exists but can't be resolved or looked at, or one that holds a writable
  root refuses the sandbox, naming the variable or the path.
- **AC382** (review fix, iteration 756; amends AC365) A secrets file that
  is a link in a loop (`.env -> .env`, `ELOOP`) is skipped like a link that
  leads nowhere (AC362) instead of refusing every sandboxed command: no
  path reaches any content through it, and once a command points it at a
  file that file is hidden from the next command on (Seatbelt's regex
  covers the name at once). A store under `HOME` or named by an AC380
  variable that loops still refuses (AC365), naming the path.
- **AC383** (review fix, iteration 756; amends AC362) The walk still looks
  for secrets files inside a directory it keeps read-only whole because it
  looks like a git directory (a `HEAD` file and an `objects` or `refs`
  directory, AC337), which a project directory can do by accident; nested
  repositories are not looked for there (the whole directory is read-only
  already). `.git` directories themselves are still not entered (AC369).
- **AC384** (review fix, iteration 755; amends SPEC-0005 AC113) Hooks pin
  the files they run from every path the OS sandbox lets commands write:
  on macOS Seatbelt's `/private/tmp` and `/private/var/folders` as well as
  `$TMPDIR`, so a hook script in `/tmp` is pinned whatever `$TMPDIR` says.
  The profile's temporary directories and the pinned ones come from one
  list, checked by a test. bubblewrap gives each command a private `/tmp`,
  so nothing is added on Linux.
- **AC385** (documentation, iteration 757; corrects AC360) Under bubblewrap
  a hidden file is `/dev/null` bound read-only on a mount bubblewrap makes
  `nodev`, so opening it fails with "Permission denied" rather than reading
  as empty (confirmed with bubblewrap); under Seatbelt the read is denied.
  Either way nothing is read. The model's note says the files can't be
  read.
- **AC386** (documentation, iteration 757) Known gaps after AC378–AC385:
  under Seatbelt a hard link made during the session (`ln .env x; cat x`,
  `ln ~/.netrc x`) is not denied: Seatbelt's rules match paths, whether it
  checks a link's source against `file-write*` is unknown, and a
  `file-link` operation is not documented, so naming one could make every
  profile fail to load; a link to a secret made before the session (AC369)
  stays a gap on both. Everything Seatbelt-specific in AC363, AC378 and
  AC379 is generated and checked as text only and is untested on macOS.
  Stores moved by something other than these variables (a tool's own
  settings, a `--kubeconfig` flag in a script) and variables set only in a
  shell startup file Oxgraft didn't inherit are not seen; the variables are
  read from Oxgraft's environment when each command starts.
- **AC387** (review fix, iteration 768; amends AC378; untested on macOS,
  for want of a Mac) Under Seatbelt the directories above a hidden store
  that a command could rename get the `literal` write deny wherever they
  are writable: inside a writable root or inside one of Seatbelt's own
  temporary directories (`/private/tmp`, `/private/var/folders`), a root
  that lies inside another one included. Before, only directories below a
  writable root were pinned, so with `KUBECONFIG=/tmp/kube/config` or
  `GNUPGHOME=/tmp/gpg-x`, `mv /tmp/kube /tmp/k2; cat /tmp/k2/config` read
  the store. Under bubblewrap nothing changes: a store in the host's
  `/tmp` is not visible at all (each command's `/tmp` is a private tmpfs;
  confirmed with bubblewrap), and a store inside a writable root is a
  mount that moves with its directory when that is renamed, so it stays
  hidden at the new path (confirmed with bubblewrap).
- **AC388** (review fix, iteration 768; amends AC381) The paths the OS
  sandbox makes writable of its own (Seatbelt's temporary directories on
  macOS, none on Linux) count as writable roots for the "a store holds a
  writable root" refusal (AC365, AC381).
- **AC389** (review fix, iteration 769; amends AC360, AC380) git's
  credential store is hidden where git reads it besides
  `~/.git-credentials`: `~/.config/git/credentials` and
  `$XDG_CONFIG_HOME/git/credentials`. `$AZURE_CONFIG_DIR` (the Azure CLI's
  `~/.azure`) and `$NETRC` (the `.netrc` curl and other tools read) are
  hidden as the other AC380 stores are.
- **AC390** (review fix, iteration 769; amends AC381) A relative
  `XDG_CONFIG_HOME` is ignored, as the XDG Base Directory spec says, and
  treated as unset (the tools then use `~/.config`, whose stores are hidden
  already), instead of refusing every sandboxed command. A relative value
  of any other AC380 variable still refuses: those tools do use it,
  relative to wherever they run. Amended by AC395: a relative
  `XDG_CONFIG_HOME` refuses too.
- **AC391** (review fix, iteration 770; amends AC378; untested on macOS)
  Under Seatbelt a directory with a secrets name (`python -m venv .env`, a
  virtualenv) is readable, listable and removable again, as bubblewrap
  skips directories (AC362): right after each root's two `.env` denies,
  `(allow file-read-data …)` and `(allow file-write* …)` with
  `(require-all (regex …) (vnode-type DIRECTORY))`. An allowance for
  directories rather than restricting the denies to regular files, so if
  the filter never matches the names stay denied (fail closed) and a
  regular `.env` (or a FIFO, link or anything else) is still unreadable
  and can't be renamed (`mv .env x`), removed or replaced. Whether
  Seatbelt gives `mkdir .env` the directory type it creates is
  unconfirmed; if not, making the virtualenv still fails as before. The
  stores' denies stay after it, so a store that is a directory named
  `.env` stays hidden.
- **AC392** (tests, iteration 770) bubblewrap end-to-end, with fake stores
  only: a `KUBECONFIG` store in the host's `/tmp` reads as missing with
  hiding off and unreadable with it on, also after `mv` of its directory;
  a store inside an extra writable root stays unreadable after its
  directory is renamed (the rename happens on the host); and `NETRC`,
  `AZURE_CONFIG_DIR` and `$XDG_CONFIG_HOME/git/credentials` are hidden.
- **AC393** (review fix, iteration 800; amends SPEC-0005 AC119 and
  SPEC-0004 AC11) A UTF-8 byte order mark at the start of a named agent's
  or a custom command's file (common from Windows editors) is skipped
  before its front matter is looked for, so the agent's `tools`, `name`
  and `description` and the command's `description` are read, and the
  front matter is not part of the body. Before, `\u{feff}---` hid the
  front matter and the agent got every subagent tool.
- **AC394** (review fix, iteration 801; amends SPEC-0005 AC119, AC147) A
  file that starts with `---` (after a BOM) whose front matter can't be
  read exactly gives a named agent no tools, with a warning saying why
  (fail closed, as SPEC-0005 AC147 does for a `tools` value), never every
  tool: a first line that is not a bare `---` fence (`---x`; trailing
  spaces or `\r` are allowed), a line inside that starts with `---` or
  `...` but is not a fence (before, `---x` ended the front matter early,
  hiding the keys below it), no closing `---` line, or a top-level key in
  a form not read (an explicit `? key`, a double-quoted key with escapes
  such as `"tool\x73"`, a tag, anchor, alias or `<<` merge key, a flow
  collection), any of which could stand for `tools`. A custom command
  with such front matter keeps the whole file as its body.
- **AC395** (review fix, iteration 802; amends AC390) A relative
  `XDG_CONFIG_HOME` refuses sandboxed commands while credential hiding is
  on, as a relative value of the other AC380 variables does. AC390's
  reason was wrong: git uses any non-empty `XDG_CONFIG_HOME` as it is and
  gh joins it as a path, so both read `<value>/git/credentials` or
  `<value>/gh` relative to the directory they run in, not `~/.config`. The
  sandbox can't hide those stores: a command can change its directory
  (`cd sub && git push`) and the relative store moves with it, so no fixed
  set of paths covers it. The refusal names the variable and says why. An
  empty value is still unset.
- **AC396** (GRAFT-0215, trial strategy `git_history_rails`, profile
  `git-rails`) A push that rewrites or deletes remote history is a risk
  rail, whatever branch it names: `git push` with `-f`/`--force` (also in a
  cluster such as `-uf`), a `+refspec`, `-d`/`--delete` or a `:ref` refspec
  (a branch or a tag), `--mirror`, `--all`/`--branches` or `--prune`, and
  git's unambiguous abbreviations of these long options (`--del`, `--mir`);
  past git's global options (`-C dir`, `-c k=v`, `--no-pager`); after an
  unknown global option any later word may be the subcommand. A dry run
  (`-n`, `--dry-run`) is not.
- **AC397** (GRAFT-0215) `git push --force-with-lease` or
  `--force-if-includes` is a risk rail when a target is `main`, `master` or
  `release/*` (also `HEAD:main`, `refs/heads/main`, a glob such as
  `refs/heads/*`, or the ref of `--force-with-lease=main`) or is not named
  (no refspec, `HEAD`, a value only known when it runs); to a named
  other branch (`git push --force-with-lease origin feature`) it is not.
- **AC398** (GRAFT-0215) A git command that skips the repository's hooks
  is a risk rail: `--no-verify` (or an unambiguous abbreviation,
  `--no-veri`) on `commit`, `push`, `merge`, `pull`, `am` and `rebase`
  unless a later `--verify` turns it off; `-n` in an option cluster before
  any option that takes a value on `commit` and `am` (`-n`, `-nm x`,
  `-anm x`, `-3n`), where it means `--no-verify` (on `push` it is a dry
  run, on `merge`, `pull` and `rebase` `--no-stat`: not rails);
  `git -c core.hooksPath=<any value>`; and a hook manager's skip variable
  (`HUSKY=0`, `HUSKY_SKIP_HOOKS`, `SKIP`, `LEFTHOOK=0`, `LEFTHOOK_EXCLUDE`,
  `OVERCOMMIT_DISABLE`) set as a prefix, an `env` word or an `export` on a
  line that runs git.
- **AC399** (GRAFT-0215) The AC396–AC398 rails are judged per simple
  command like the AC159 rails: behind wrappers (`env`, `sudo`, `timeout`,
  `nohup`, `nice`, `time`, `command`, `xargs`), in `sh -c`, `bash -lc` and
  `eval` payloads, groups and subshells, after unknown runners
  (`uv run git push -f`), through variables set on the line
  (`r=+main; git push origin $r`) and through aliases whose expansion is a
  rail, defined on the line (`git -c alias.p='push --force' p`, a `!` alias)
  or saved (`git config alias.pf 'push --force'`). Behind `xargs` or
  `parallel` a refspec read from the input is a rail. A part that can't be
  inspected on a line that mentions `push`, `no-verify`, `hooksPath` or a
  hook manager is a rail (fail closed).
- **AC400** (GRAFT-0215) Not rails: `git push`, `git push origin feature`,
  `git push -u origin feature`, `git push origin HEAD`, `git push --tags`,
  `git commit -m x`, `git commit -m "drop --force"`, `git commit -m -n`,
  `git commit -m "HUSKY=0 is gone"`, `git log -n 5`, `git pull`,
  `git fetch --prune`, `git remote prune origin`, `git branch -D x`, and
  mentions in arguments (`grep -rn "no-verify" .`, `echo git push --force`,
  `cargo test -- --no-verify`).
- **AC401** (GRAFT-0215) A push without force that names `main`, `master`
  or `release/*` as a target (`git push origin main`, `HEAD:main`,
  `-u origin master`, `release/2.0`) is a risk rail only with
  `git_rails_protected_push = true` (default false). Any config may turn it
  on; an untrusted workspace's `false` is ignored with a warning. Without a
  named target (`git push`, `git push origin HEAD`) it is not a rail even
  when on: the rails judge the command, not the checked-out branch.
- **AC402** (GRAFT-0215) Under `git_history_rails` a rail turns an allow
  (a rule such as `bash: git push*`, an earlier "always", `full-auto`) into
  an ask that needs a fresh yes; deny rules still win, other tools and other
  rails are judged as under `ordered_rules`, and commands that hit no rail
  are allowed as the rules say. No other strategy changes.
- **AC403** (GRAFT-0215) With the `git_history_rails` strategy, `--yes`
  refuses an AC396–AC401 rail without running anything on its line and
  `--yes-risky` approves it; the terminal prompt shows the reason and does
  not offer "always". Under other profiles `--yes` behaves as before.
- **AC405** (review fix, iteration 824; amends AC394) A top-level
  front-matter line that YAML can't start a key with, written as prose
  continuing the value above it (a long `description` with `* bullets`,
  `**bold**`, `> quotes`, `| table |` rows, `[links](…)`, `![images](…)`,
  `` `code` ``, `@name`), is read as part of that value, as lenient readers
  do, so a community Claude Code agent written that way keeps its `tools`.
  Such a line still gives the agent no tools, with a warning, when it
  could make or change `tools`: it follows the `tools` key's own lines,
  names `tool` anywhere (any case), holds a `\` escape, or is an alias
  (`*a`) of an anchor the front matter defines; so does a line with no
  `:` (other than a `- ` item) right after `tools`. Still always refused,
  whatever follows: `?`, `&`, `{`, `%` and `<<` at the start of a line, a
  tag (`!x`, `!!x`, `!<…>`), and a double-quoted key with escapes. A line
  starting with `...` is a document end, as before, only when nothing but
  a comment (or anything naming `tool`) follows it; `...and more` is prose.
- **AC406** (GRAFT-0215, review fix, iteration 838; amends AC396) Under
  `git_history_rails`, push configuration that makes a plain `git push`
  force, delete or mirror is a risk rail: `remote.<name>.push` (any
  value), `remote.<name>.mirror` (unless false), `remote.<name>.receivepack`
  and `push.default` set to `matching` or a value only known when it runs,
  given with `git -c`, `--config-env`, `GIT_CONFIG_KEY_n` (with its
  `GIT_CONFIG_VALUE_n` when the part sets it) or written with `git config`
  (`set`, `--add`, `--replace-all`, `--file`, `--global` …), and
  `git remote add --mirror` or `--mirror=push` (and git's abbreviations,
  `--mir=push`). Not rails: reads and removals (`git config --get`,
  `--unset`), `remote.<name>.mirror false`, other `push.default` values and
  other `push.*` keys (`followTags`, `autoSetupRemote`), `git remote add
  origin URL`, `git remote add --mirror=fetch`, `git remote set-url --push`.
- **AC407** (GRAFT-0215, review fix, iteration 839; amends AC399) Under
  `git_history_rails`, a git subcommand that is not one of git's own
  commands (or a common add-on such as `lfs`), so possibly an alias saved
  before the session, is a risk rail when it carries `-f`, `--force`,
  `--force-with-lease`, `--force-if-includes`, `-d`, `--delete`,
  `--mirror`, `--no-verify` (from `--no-v`) or `-n` (also in a cluster
  such as `-nm`, `-uf`), or an operand starting with `+` or `:` (before
  `--` for options); when its name contains `push`, `force` or `verify`
  (`git pushf`); and behind `xargs` with a word read from the input. An
  alias saved earlier on the line with `git config alias.NAME VALUE` is
  resolved by later git commands on the line like `-c alias.NAME=VALUE`
  (`git config alias.p push && git p --all`). After an unknown global
  option the guessed subcommand words are not judged this way. Not rails:
  such a command without those (`git st`, `git co main`, `git lg
  --oneline`, `git s HEAD:file`), git's own commands (`git branch -d x`,
  `git checkout -f`), `git lfs push`.
- **AC408** (GRAFT-0215, review fix, iteration 840; amends AC399) An alias
  chain the rails don't follow to its end (more than eight aliases deep,
  or a loop) is a risk rail: git follows any depth.
- **AC409** (GRAFT-0215, review fix, iteration 841; amends AC396 and
  AC398) `git send-pack` is read like `git push`: `-f`/`--force`, a
  `+ref` or `:ref`, `--mirror`, `--all`, `--stdin`, and
  `--force-with-lease` to `main`/`master`/`release/*` or no named ref are
  rails (a dry run is not); `git http-push` with `--force`, `--all`,
  `-d`/`-D` or a `+ref`/`:ref` is too. `--no-verify` counts in every
  abbreviation git 2.43 takes for the subcommand: from `--no-v` on `am`
  (nothing competes), from `--no-veri` on `commit`, `push`, `rebase`,
  `merge` and `pull` (`--no-ver` is ambiguous with `--no-verbose` there,
  so git refuses it and runs nothing).
- **AC410** (review fix, iteration 843; amends AC405) An alias line
  matches an anchor the front matter defines however a reader ends the
  names: the whole name up to a space or flow indicator (YAML 1.2), the
  part before its first `:` (an alias used as a key), or its leading
  letters, digits, `-` and `_` (PyYAML, libyaml). `name: &k tools` then
  `*k: [Read]` (PyYAML: `{name: tools, tools: [Read]}`), or `&k-` with
  `*k-:`, gives the agent no tools with a warning, never every tool.
- **AC411** (review fix, iteration 844; amends AC405) A prose line that
  starts like markdown (`*`, `>`, `|`, `` ` ``, `[`, `!`, `@`) is refused
  only when it could make or change `tools`: it follows the `tools` key's
  own lines, its key with the markdown around it taken off is exactly
  `tools` (`* tools: x`, `**tools:** x`, `` `tools`: x ``, `[tools]: x`),
  it holds a `\` escape, or it is an alias of a defined anchor (AC410).
  Merely naming tools is prose: `* Uses the Read tool…`, `> … tools are
  read-only`, `**Tools:** Read only` and `| Tool | Use |` keep the agent's
  `tools` (strict YAML rejects all of these lines, `**Tools:**` as an alias
  with no valid name, and YAML keys are case-sensitive, so no reader takes
  `**Tools` as `tools`). A bare tag line (`<example>`, `</example>`, not
  naming a tool) may follow a non-empty, non-null `tools` value: folded
  into it, it adds no tool. Any other line with no `:` right after `tools`
  is still refused.
- **AC412** (GRAFT-0215, review fix, iteration 856; amends AC407) Under
  `git_history_rails`, a git subcommand that is not one of git's own
  commands is also a risk rail with `--all`, `--branches`, `--prune` or
  `--stdin` (from git 2.43's shortest unambiguous push and send-pack
  forms: `--al`, `--b`, `--pru`, `--std`) or `-D`, so an alias saved in an
  earlier call (`git config alias.pf push`, which is not asked: every
  risky use of it is) can't delete remote branches with `git pf --all
  --prune origin`. Aliases saved on the line are kept by name (any case),
  a later save replacing an earlier one, and looked up in place: a line of
  6400 saves is judged in time linear in its length (judged by growth: a
  quarter of the line against the whole, best of three).
- **AC413** (GRAFT-0215, review fix, iteration 857; amends AC406) `git
  clone --mirror` and its abbreviations (`--m`, `--mi`, `--mir` …; clone
  has no other `--m` option), also through an alias (`git -c
  alias.c=clone c --mirror`), is a risk rail: a later plain `git push`
  from the clone mirrors, deleting or force-updating remote refs. So is
  `git clone -c` (`--config`, `--co`, `-qc`, `-ck=v`) of AC406 push
  configuration, which the clone keeps; `git clone -c
  core.hooksPath=…` skips hooks. Not rails: `git clone URL`, `--bare`,
  `-b`, `-o`, `-c` of other keys.
- **AC414** (GRAFT-0215, review fix, iteration 858; amends AC407) Behind
  `xargs` or `parallel`, a git command whose subcommand (`echo push
  --force origin main | xargs git`), `-c` setting (`… | xargs git -c`)
  or `git config` key, value or option (`echo remote.origin.mirror true |
  xargs git config`) is read from the input is a risk rail. Not rails: a
  literal read form (`xargs git config --get`, `--unset`), input read as
  an option value (`xargs -I{} git -C {} pull`) or by another subcommand
  (`xargs git add`).
- **AC415** (GRAFT-0215, review fix, iteration 859; amends AC406 and
  AC407) A `git -c` or `--config-env` AC406 setting is a risk rail only
  when the subcommand may push with it: `push`, `send-pack`, `http-push`,
  `subtree`, `lfs`, and commands that run what the line gives them
  (`rebase`, `bisect`, `submodule`, `filter-branch`, `for-each-repo`,
  `difftool`, `mergetool`, `hook`), an alias (judged by its expansion; a
  `!` alias always), a command this policy can't read, or any word after
  an unknown global option; `git -c remote.origin.mirror=true fetch &&
  git push` is not. A `GIT_CONFIG_KEY_n` counts only when git can read
  it: `n` plain decimal without a leading zero (git names them with
  `%d`; `GIT_CONFIG_KEY_00` is never read); `GIT_CONFIG_COUNT` doesn't
  narrow it further. On an unknown subcommand `-n<digits>` with a digit
  other than `3` (`git lg -n5`) is not a rail (commit, am and push refuse
  it); `-n`, `-n3` (am's `-3`), `-n 5`, `-d` and `-D` still are.
- **AC416** (GRAFT-0215, review fix, iteration 860; amends AC398) Under
  `git_history_rails`, a git command that names the program git runs as
  the far side of a push or fetch for a local or ssh remote is a risk
  rail: that program runs outside the repository's hooks. Measured with
  git 2.43 against a local bare repository: `push --receive-pack`
  (from `--rece`) and `--exec` (from `--e`), `send-pack --receive-pack`
  (from `--rec`) and `--exec`, `fetch` and `pull --upload-pack` (from
  `--upl`), `ls-remote --upload-pack` (from `--u`) and `--exec` (from
  `--exe`), `clone --upload-pack` (from `--u`) and `-u` (also in a
  cluster, `-qu./x`), `fetch-pack --upload-pack=`/`--exec=`, `archive
  --exec`; `git -c remote.<name>.uploadpack=…` where the subcommand may
  fetch with it (`fetch`, `pull`, `ls-remote`, `remote`, `maintenance`,
  the AC415 commands that run what the line gives them, an alias, a
  command this policy can't read, after an unknown global option); `git
  clone -c` of it (the clone keeps it); and on an unknown subcommand
  `--receive-pack`, `--upload-pack` or `--exec`. The `-c
  remote.<name>.receivepack` (AC406), `git config`, `GIT_CONFIG_KEY_n` and
  `--config-env` forms of both keys stay rails. Not rails: `git push`,
  `git fetch`, `git fetch -u` (`--update-head-ok`), `git pull`, `git
  ls-remote origin`, `git clone URL`, `git rebase --exec`, `git -c
  remote.<name>.uploadpack=…` on `push`, `clone`, `archive` or `status`
  (git doesn't read it there), `git -c remote.<name>.receivepack=… fetch`.
- **AC417** (GRAFT-0215, review fix, iteration 866; amends AC415) Under
  `git_history_rails`, an AC406 `-c` setting is also a risk rail where the
  command runs a program the line names, as git passes its `-c` settings
  on to every git that program starts (`GIT_CONFIG_PARAMETERS`; measured
  with git 2.43: `git -c remote.origin.mirror=true -c core.editor='git
  push origin #' commit --allow-empty` mirror-pushed): a `-c` setting of a
  program-valued key other than an everyday one (`core.editor`,
  `core.pager`, `sequence.editor`, `diff.external`, `core.fsmonitor`,
  `credential.helper`, `core.sshCommand`, `gpg.program` …; not `vim`,
  `less -R`, `code --wait`, `store`, `true`), a variable git reads a program
  from given on the line as an assignment, `export` or `env` word
  (`GIT_EDITOR`, `GIT_PAGER`, `GIT_SEQUENCE_EDITOR`, `EDITOR`, `VISUAL`,
  `GIT_SSH_COMMAND` …, other than an everyday editor or pager), or `git
  grep -O` (also in a cluster, `--open-files-in-pager`, from `--op`). The
  same holds for AC416's `-c remote.<name>.uploadpack`. Not rails: the
  setting with no such program (`git -c remote.origin.mirror=true commit`),
  with `-c core.editor=vim` or `GIT_EDITOR=vim`, or on another command
  (`git -c remote.origin.mirror=true fetch && git -c core.editor=./x
  commit`).
- **AC418** (GRAFT-0215, review fix, iteration 867; amends AC399) Under
  `git_history_rails`, the program a git command is given by a
  program-valued `-c` setting, a variable git reads a program from, or a
  `git grep -O`/`--open-files-in-pager=` value is judged like a command
  line with the rails: `git -c core.editor='git push -f origin x #'
  commit`, `git -c core.pager=…`, `git grep -O'git push -f …'`,
  `GIT_EDITOR='git push -f …' git commit` and `export
  GIT_SEQUENCE_EDITOR=…` are risk rails, as is one whose quotes don't close
  (it can't be read). Not rails: `git -c core.editor=vim commit`, `git -c
  core.editor='git status #' commit`, `git grep -O x`, `GIT_PAGER=cat git
  log`.
- **AC419** (GRAFT-0215, review fix, iteration 868; amends AC413) Under
  `git_history_rails`, creating a repository from a template directory is
  a risk rail: the template's `config` (`remote.origin.mirror=true` makes a
  later plain `git push` mirror) and `hooks/` are copied in. Measured with
  git 2.43: `git clone --template=DIR` (from `--te`; `--t` is ambiguous),
  `git init --template=DIR` (from `--t`; also `init-db`), `git -c
  init.templateDir=DIR` on `clone`, `init`, an alias, the AC415 commands
  that run what the line gives them (`submodule`), a command this policy
  can't read, after an unknown global option or with an AC417 program, and
  `GIT_TEMPLATE_DIR=DIR` (assignment, `export`, `env`) on a line that runs
  git. Not rails: `git clone URL`, `--template=` (empty: no template),
  `git clone -c init.templateDir=DIR` (applied after the template is
  copied, so it is not used), `git -c init.templateDir=DIR status`.
- **AC420** (GRAFT-0215, review fix, iteration 869; amends AC414) Behind
  `xargs` or `parallel`, `git commit`, `am`, `merge`, `pull` or `rebase`
  given an operand or option read from the input is a risk rail: it may be
  `--no-verify` (measured with git 2.43: `printf -- '--no-verify\n' |
  xargs git commit -q -m x` skipped a failing pre-commit hook). `git push`
  already asks with any input word (AC396). Not rails: input read as an
  option's value (`xargs -I{} git commit -m {}`, `xargs git commit -m`),
  as a global option's value (`xargs -I{} git -C {} commit -m x`), or by
  another subcommand (`xargs git add`, `xargs git log`).
- **AC421** (GRAFT-0215, review fix, iteration 873; amends AC406 and
  AC415) Under `git_history_rails`, a config file included from the line
  is a risk rail on any subcommand: `git -c include.path=FILE` or `-c
  includeIf.<condition>.path=FILE` (any condition, any case, also `-cKEY=`)
  where git reads the file (an absolute path, `~/…`, a drive path, or a
  value only known when it runs), and `--config-env` of either. Every git
  command reads the file, which may set push configuration, `core.hooksPath`
  or a program git runs, whose git inherits the include (measured with git
  2.43 against a local bare repository: `git -c include.path=/abs/m.cfg
  push` mirror-pushed, `git -c include.path=/abs/f.cfg status`
  mirror-pushed through an included `core.fsmonitor`, an included
  `core.hooksPath` skipped a failing pre-commit hook, an included
  `receivepack`, `uploadpack` or `init.templateDir` ran or was used). So is
  `git clone -c` of an include (the clone keeps it, and a relative path is
  then read from `.git/`) and a `git config` write of one reached through
  an alias (`git -c alias.cf=config cf include.path F`). Already rails on
  every profile and unchanged: `--config-env=include.path=V`,
  `GIT_CONFIG_KEY_n=include.path`, `GIT_CONFIG_GLOBAL`, `GIT_CONFIG_SYSTEM`
  and `GIT_CONFIG` naming a file other than `/dev/null`, and `git config
  include.path …` writes. Not rails: a relative or empty include given
  with `-c` (git refuses to start: "relative config includes must come
  from files"), `include.path=/dev/null`, `git config --get include.path`,
  `--unset`, mentions in arguments, plain `git push` and `git status`.
- **AC422** (GRAFT-0215, review fix, iteration 874; amends AC399 and
  AC418) Under `git_history_rails`, a command git runs from the line is
  judged like a command line with the rails, as AC418's program values
  are: `rebase -x`/`--exec` (from `--ex`; attached, `-xCMD`, or in a
  cluster, `-ix CMD`), `bisect run CMD…`, `submodule [--quiet] foreach
  [--recursive] CMD…`, the `filter-branch` filters, `difftool
  -x`/`--extcmd` and the git command `for-each-repo` runs; several words
  are read both as a command and its arguments and as shell text. Measured
  with git 2.43 against a local bare repository: `git rebase -x 'git push
  -f origin HEAD:main' HEAD~1` force-pushed, `git rebase --exec 'git push
  origin :other'` and `git bisect run git push origin :other` deleted
  `other`, and `git submodule foreach` (also `--recursive`) ran its
  command; each is now a risk rail. So is one whose quotes don't close or
  that is read from `xargs` input, and, on a command this policy can't
  read (an alias of `rebase -x` saved before the session), an argument
  holding a space that judges as a rail. Not rails: `git rebase -x 'cargo
  test'`, `git rebase --exec 'make test'`, `git bisect run make test`,
  `git submodule foreach git pull`, `git submodule update`.
- **AC423** (GRAFT-0215, review fix, iteration 875; amends AC421) Under
  `git_history_rails`, setting `HOME` or `XDG_CONFIG_HOME` (or Git for
  Windows' `USERPROFILE`, `HOMEDRIVE`, `HOMEPATH`) as a prefix, an
  `export`/`declare` word or an `env` word is a risk rail at any git
  command after it on the line (in a payload such as `sh -c` too), like
  `GIT_CONFIG_GLOBAL`: git then reads a global config the agent may have
  written. Measured with git 2.43 (fake `HOME`): `HOME=/x git push` with
  `remote.origin.mirror=true` in `/x/.gitconfig` mirror-pushed, deleting a
  remote branch; `core.hooksPath=/dev/null` there skipped a failing
  pre-commit hook; `HOME=/x git status` ran a `core.fsmonitor` program;
  `XDG_CONFIG_HOME=/x` with `/x/git/config` alike. Not rails: an empty
  value, the same directory (`HOME=$HOME`, `"$HOME"`, `${HOME}`, `HOME=~`,
  `XDG_CONFIG_HOME=$HOME/.config`, `~/.config`,
  `XDG_CONFIG_HOME=$XDG_CONFIG_HOME`), a line that runs no git after it
  (`HOME=/tmp/x cargo test`, `git push; export HOME=/x`).
- **AC424** (GRAFT-0215, review fix, iteration 876; amends AC416 and
  AC417) Under `git_history_rails`, a git command that makes git run a
  program of the line's choosing to reach a remote is a risk rail with
  AC416's reason. Measured with git 2.43 against a program that writes a
  marker, each ran it: an `ext::` URL (`git push`, `git clone`, `git
  ls-remote`, a remote saved with `git remote add e 'ext::…'`, an
  `url.<ext::…>.insteadOf`) once `protocol.ext.allow` or `protocol.allow`
  is `user` or `always` or `GIT_ALLOW_PROTOCOL` names `ext`; `GIT_SSH`;
  `GIT_SSH_COMMAND` and `core.sshCommand`; `GIT_PROXY_COMMAND` and
  `core.gitProxy` (a `git://` remote); `--exec-path=DIR` and
  `GIT_EXEC_PATH` (fetch and push ran `git-upload-pack`/`git-receive-pack`
  from it, `ls-remote https://…` its `git-remote-https`, `git NAME` its
  `git-NAME`). So: a word of a git command naming an `ext::` transport (any
  case; a URL, an option's `=ext::` value or an `url.` key); `-c` (or
  `--config-env`, `clone -c`, a `git config` write) of `protocol.allow` or
  `protocol.ext.allow` other than `never`, of `core.gitProxy`, of
  `core.sshCommand` other than an everyday `ssh`, or of an `insteadOf`
  whose base is an `ext::` URL, on any subcommand; `--exec-path=DIR`; and
  `GIT_SSH` other than `ssh`, `GIT_SSH_COMMAND` other than an everyday
  `ssh`, `GIT_PROXY_COMMAND`, `GIT_EXEC_PATH` or `GIT_ALLOW_PROTOCOL`
  naming `ext` set (prefix, `export`, `env`) before a git command on the
  line. An everyday `ssh` is `ssh` or `/usr/bin/ssh` with only `-i`, `-p`,
  `-l`, flags such as `-v`, `-F /dev/null` and `-o` settings that run or
  load no program (`IdentitiesOnly`, `StrictHostKeyChecking`, `Port` …;
  not `ProxyCommand`, `LocalCommand`, `Include`). AC417's push-config
  pairing keeps its own reason first. Not rails: `GIT_SSH_COMMAND='ssh -i
  ~/.ssh/deploy -o IdentitiesOnly=yes' git push`, `GIT_SSH=ssh`,
  `protocol.ext.allow=never`, `protocol.file.allow=always`,
  `GIT_ALLOW_PROTOCOL=file:https`, an empty `core.gitProxy`, a plain `url.`
  rewrite, a bare `git --exec-path`, `git commit -m 'support ext:: urls'`.
- **AC425** (GRAFT-0215, review fix, iteration 885; amends AC424) An
  everyday `ssh` (AC424) is plain words only: git runs `GIT_SSH_COMMAND`
  and `core.sshCommand` through the shell, so every character is a letter,
  digit or one of `-_./=:@,+~%`, words are split on spaces and tabs only,
  `-p` takes digits, `-l` a user name and `-i` a path. Measured with git
  2.43: `GIT_SSH_COMMAND='ssh -p<newline>./evil' git push ssh://…` and
  `git -c 'core.sshCommand=ssh -p<newline>./evil' push ssh://…` ran
  `./evil`; both are now risk rails with AC416's reason, as is a value with
  a carriage return, `;`, `&`, `|`, `#`, a quote, a brace, a parenthesis,
  `<`, `>`, `$` or a backtick. Not rails: `ssh -p 2222 -l git -i
  ~/.ssh/id_ed25519`, `ssh -o IdentitiesOnly=yes` with extra spaces or a
  tab.
- **AC426** (GRAFT-0215, review fix, iteration 886; amends AC397 and
  AC422) Under `git_history_rails`, a value only known when the line runs
  (a command substitution, `$(…)` or `` `…` ``, or a variable the line
  doesn't set to a literal) is judged as anything: a command git runs from
  the line (AC422: `rebase -x`, `bisect run`, `submodule foreach`, the
  `filter-branch` filters, `difftool -x`, `for-each-repo`) holding one is a
  risk rail, and so is a refspec or option word of `git push`, `send-pack`
  or `http-push` holding one (it may be `+main`, `:main`, `--force` or
  `--mirror`), unless the push is a dry run. Measured with git 2.43: `git
  rebase -x "$(echo git push o :other)" HEAD~1` and `git push o $(echo
  :other)` deleted `other`, `git push o $(echo +main)` force-pushed. A
  variable set to a literal earlier on the line is read as its value
  (`B=feature; git push origin "$B"`, `T=test; git rebase -x "make $T"`).
  False positives accepted for the trial: `git push origin "$BRANCH"`,
  `git push origin "$(git branch --show-current)"`, `git rebase -x "cargo
  test $ARGS"`. Not rails: an option's value (`git push -o "$X"`), a dry
  run, other subcommands (`git checkout "$BRANCH"`, `git commit -m "$(cat
  msg)"`), single-quoted text git's shell expands later (`git rebase -x
  'cargo test $ARGS'`).
- **AC427** (GRAFT-0215, review fix, iteration 887) Under
  `git_history_rails`, an interactive rebase whose todo list an editor the
  line gives may change is a risk rail: `rebase -i` (also in a cluster,
  `-ki`), `--interactive` (from `--in`), `--edit-todo` (from `--ed`), and
  `pull` unless the line picks a mode other than `--rebase=interactive`
  (`pull.rebase` may be `interactive` in a config file), with
  `GIT_SEQUENCE_EDITOR`, `GIT_EDITOR`, `VISUAL` or `EDITOR` (prefix,
  `export`, `env`, or set as in AC428) or `-c sequence.editor`/`-c
  core.editor` other than an everyday editor; also an alias of it, and a
  command this policy can't read with such an editor. The editor may add
  `exec` lines, which run any command: measured with git 2.43,
  `GIT_SEQUENCE_EDITOR="sed -i '1i exec git push o :keep2'" git rebase -i
  HEAD~1` deleted `keep2`, as did the `GIT_EDITOR`, `EDITOR` and `-c
  core.editor` forms with `sequence.editor` unset, `pull
  --rebase=interactive`, `pull -ri`, a plain `pull` with `pull.rebase =
  interactive` and `rebase --edit-todo`. An everyday editor is `true`, `:`
  or an editor a person drives (`vim`, `nano`, `code --wait`, AC417's
  list). Not rails: `GIT_SEQUENCE_EDITOR=true git rebase -i`, `GIT_EDITOR=vim
  git rebase -i`, `git rebase -i` with no line editor, a non-interactive
  `rebase`, `rebase -x`, `rebase --continue`, `pull --rebase`, `pull
  --ff-only`. False positive accepted for the trial:
  `GIT_SEQUENCE_EDITOR="sed -i 's/pick/fixup/'" git rebase -i` asks.
- **AC428** (GRAFT-0215, review fix, iterations 888 and 889; amends AC423
  and AC424) Under `git_history_rails`, `HOME`, `XDG_CONFIG_HOME` (and
  AC423's Windows variables), AC424's program variables (`GIT_SSH`,
  `GIT_SSH_COMMAND`, `GIT_PROXY_COMMAND`, `GIT_EXEC_PATH`,
  `GIT_ALLOW_PROTOCOL`) and git's config-file variables (`GIT_CONFIG_GLOBAL`,
  `GIT_CONFIG_PARAMETERS`, `GIT_CONFIG_KEY_n` …) changed without an
  assignment word count like an assignment, with a value only known when it
  runs: `read [-r] [-a] NAME`, `printf -v NAME`, `mapfile`/`readarray
  NAME`, `getopts OPTS NAME`, `for`/`select NAME in …`, an append
  (`HOME+=/x`), an array element (`HOME[0]=/x`), arithmetic (`((HOME=1))`,
  `$((HOME=1))`, `let HOME++`), `${NAME:=v}`, a nameref (`declare`, `local`
  or `typeset -n r=HOME; r=/x`, or `-n r` with no target, which may then
  name any variable), `local`/`typeset NAME=v`, also behind `builtin`,
  `command`, `eval` and `if`, and a name only known when it runs (`read
  "$v"`). Measured with git 2.43 (fake `HOME`): `read HOME`, `printf -v
  HOME` and `echo $((HOME=1))` before a plain `git push` mirror-pushed with
  `remote.o.mirror=true` in the chosen `.gitconfig`. A command substitution
  is judged with what the line sets anywhere (`HOME=/x; y=$(git push)`
  mirror-pushed), and on a line with a loop, a function, a `trap` or a
  background job that runs git such a variable set anywhere asks (`f() {
  git push; }; HOME=/x f`). A prefix assignment (or `env` word) goes with
  its own command: `HOME=/tmp/t cargo test && git status` is not a rail
  (measured: `HOME=/x true && git push` read the user's config), while a
  prefix of git itself, of a command that runs a payload (`HOME=/x sh -c
  'git push'`, `xargs`, `nice`), of a special builtin or declaration (`sh`
  keeps it: `sh -c 'HOME=/x :; git push'` mirror-pushed), of `command`,
  `builtin` or `eval`, or of a function the line defines still is, and a
  lone assignment, `export` or `declare` persists as before. Not rails:
  `read -r line`, `for f in *.rs`, `printf -v out`, `declare -n r=files`,
  `: ${FOO:=1}`, `HOME=/x npm test; git commit -m x`, `env HOME=/x cargo
  test && git push`, `GIT_SSH_COMMAND=./x make && git fetch`.
- **AC429** (GRAFT-0215, review fix, iteration 898; amends AC406 and
  AC399) Under `git_history_rails`, another repository's config is judged
  like `.git/config`. Measured with git 2.43 against local bare
  repositories (fake `HOME`): `git clone -q --bare $R m && git --git-dir=m
  branch -D keep && printf '[remote "origin"]\n\tmirror = true\n' >>
  m/config && git --git-dir=m push -q origin` deleted the remote's `keep`,
  as did the `git -C m`, `GIT_DIR=m git` and `cd m && … >> config && git
  push` forms: a bare repository's config is `<dir>/config`. So on a line
  that runs git and points it at another repository (a git command with
  `--git-dir`, `--work-tree` or `-C` other than `-C .`, `GIT_DIR` or
  `GIT_WORK_TREE` anywhere, a `cd`, `pushd` or `chdir`), a write (the
  `.git/config` forms: a redirect, `tee`, `cp`/`mv`/`install` destination,
  `sed -i` …) of a file named `config` or `config.worktree` (any case, or a
  glob that matches one; a name only known when it runs on a line that
  mentions `push`) is a risk rail; and a push (`push`, `send-pack`,
  `http-push`, a command this policy can't read) from a git directory other
  than a `.git` (`--git-dir=m`, `GIT_DIR=m` as a prefix, `export` or `env`
  word, or a value only known when it runs) is a risk rail whatever wrote
  that config, unless it is a dry run; a force or delete keeps AC396's
  reason. Not rails: `git -C sub status`, `git -C ../other log`, `cd sub
  && git status`, `git -C sub push origin feature`, `cd ../other && git
  push`, `git --git-dir=.git push` (`x/.git`: its config is `.git/config`,
  already a rail on every profile), `git --git-dir=m log`, `git
  --git-dir=m fetch`, `echo x > config && git add config` (no other
  repository), `printf x >> m/config` on a line without git. Known gap:
  `m/config` written in an earlier call, then `git -C m push` or `cd m &&
  git push` (asking on every push with `-C` or after `cd` would ask on
  most multi-repository pushes, and a work tree's own config is
  `.git/config`, already a rail; only a bare repository reached that way
  is missed).
- **AC430** (GRAFT-0215, review fix, iteration 899; amends AC428) Under
  `git_history_rails`, `wait -p NAME` (bash 5.1; also in a cluster,
  `-fp NAME`), `coproc NAME { …; }` (the array `NAME`, whose `$NAME` is an
  fd) and a `{NAME}>file` or `{NAME}<file` redirection (bash puts the fd
  it opens in `NAME`) set a variable like an assignment, with a value only
  known when it runs (AC428). Measured with bash 5.2 and git 2.43 (fake
  `HOME`): `wait -n -p HOME` set `HOME` to a pid, `coproc HOME { cat; }` to
  63, and `exec {HOME}>/dev/null; git push` (fd 10) mirror-pushed with
  `remote.origin.mirror=true` in `./10/.gitconfig`; each now asks, as does
  `exec {GIT_SSH_COMMAND}>x; git status` (AC424). Audited and already read
  (AC428): `read [-a]`, `printf -v`, `mapfile`/`readarray`, `getopts`,
  `select`, `declare -g`/`local`/`typeset` assignment words, namerefs.
  `unset`, `unset -n` and `export -n` set nothing. Not rails: `wait -p
  pid; git status`, `coproc { cat; }`, `coproc worker { cat; }`, `exec
  {fd}>/dev/null`, `exec 3>/dev/null; git push`.
- **AC431** (GRAFT-0215, review fix, iteration 900; amends AC426 and
  AC425) Under `git_history_rails`, a `push`/`send-pack` refspec whose
  literal start is not `+` or `:` and whose expansions are all inside
  double quotes (the shell can't split it into more words) is not judged
  as a value only known when it runs: it can't force (`+` must start it),
  delete (the source must be empty) or be an option, and an expansion that
  adds `:dst` makes at most a plain push to a branch only known when it
  runs (counted as an unnamed target for AC397's leases). Measured with git
  2.43: `N=x; git push origin "feature/$N"` and `git push origin
  "feature/$(…)"` pushed `feature/x`. A push asked only because a refspec
  or option is only known when it runs (`git push origin "$BRANCH"`, `git
  push --set-upstream origin $(git rev-parse --abbrev-ref HEAD)`, an
  unquoted `feature/$X`, which may split into `feature/x +main`) gives its
  own reason, that the value can only be known when the line runs; a force
  or delete keeps AC396's. An everyday `ssh` (AC425) reads `$HOME/` and
  `${HOME}/` at the start of a word, an `-i` value or an `-o` setting's
  value as `~/` (a `HOME` the line sets is a rail of its own, AC423). Not
  rails: `git push origin "feature/$NAME"`, `git push -u origin
  "feature/${NAME}"`, `git push origin "HEAD:refs/heads/$B"`,
  `GIT_SSH_COMMAND="ssh -i $HOME/.ssh/deploy -o IdentitiesOnly=yes" git
  push`, `git -c core.sshCommand='ssh -i $HOME/.ssh/k' fetch`. Still rails:
  `git push origin "+feature/$X"`, `":$X"`, `"$X:main"`, `"$BRANCH"`,
  `GIT_SSH_COMMAND="ssh -i $KEY"`, `'ssh -i $HOME/$K'`, `'ssh -i
  $HOMEX/k'`. Maintainer question: whether `git push origin "$(git branch
  --show-current)"` (the current branch, always a plain push unless the
  name starts with `+` or `:`) should stop asking.
- **AC432** (GRAFT-0215, review fix, iteration 914; amends AC431) Under
  `git_history_rails`, a double-quoted expansion that may still be several
  words (`$@`, `${@…}`, an array's `${A[@]}`, an indirect `${!…}`, whose
  target may be `A[@]`) or text joined with `IFS` (`$*`, `${A[*]}`), also
  nested (`${X:-$@}`), makes its word one the shell may split, as an
  unquoted expansion does: a refspec holding one is a value only known
  when it runs (AC431's `RUNTIME_VALUE`, or AC396's reason when the line's
  own `set --` shows a force), whatever literal text starts it. Measured
  with bash 5.2 and git 2.43 against a local bare repository (fake
  `HOME`): `A=(y +keep); git push origin "feature/${A[@]}"`, `read -ra A
  <<< "y +keep"; …"feature/${A[@]}"`, `set -- y +keep; git push origin
  "feature/$@"` and `N='A[@]'; …"feature/${!N}"` each force-pushed `keep`
  (`"feature/$*"` stayed one word; asked all the same). A length
  (`"feature/${#A[@]}"`) is one number and is not. Words read by AC425's
  everyday `ssh` already refuse every `$` but a leading `$HOME/`.
- **AC433** (GRAFT-0215, review fix, iteration 915; amends AC431 and the
  `protected_push` knob) With `protected_push` on, a push refspec whose
  destination is only known when it runs but that AC431 lets through
  (`git push origin "HEAD:$B"`, `"HEAD:refs/heads/$B"`, `"feature/$X"`,
  `-u origin "feature/${NAME}"`) may name a protected branch and asks
  (`it pushes to a protected branch`). Measured with git 2.43: `B=main;
  git push origin "HEAD:$B"`, `"HEAD:refs/heads/$B"` and `X=x:main; git
  push origin "feature/$X"` each updated the remote's `main`. Not asked
  with `protected_push` on: `git push origin "feature/$X:feature/x"`, `git
  push origin feature/x`. With `protected_push` off none of these ask
  (`git push origin "feature/$NAME"` stays unasked, AC431).
- **AC434** (GRAFT-0215, review fix, iteration 918; amends AC432) When the
  line may declare a nameref (a `declare`, `typeset` or `local` with a
  short option holding `n`, such as `-n`, `-gn`, `-rn`), every quoted
  expansion in a push refspec may split: `A=(y +keep); declare -n R='A[@]';
  git push origin "feature/$R"` asks (`RUNTIME_VALUE`). Measured with bash
  5.2 and git: it force-pushed `keep`. `declare -a` and `local x=1` declare
  none, and `git push origin "feature/$NAME"` stays unasked beside them.
  Known gap: a nameref declared inside a function body that the line calls
  is not yet detected there.
- **AC435** (ADR 0020, accepted 2026-12-12; amends AC13) A run is
  *unattended* when shell commands can run without a person approving each
  one: the profile's approval strategy is `allow_all`, the mode is
  `full-auto`, an allow rule covers `bash` (config, `--allow-tool`, any
  pattern), or `--yes` / `--yes-risky` approves what would ask. Headless
  `run` without any of these declines every shell command that asks, so it
  is not unattended by itself. When an unattended run has no working OS
  sandbox (its sandbox doesn't confine shell commands, as with `sandbox =
  "none"`) and its profile doesn't declare an outer one (`outer_sandbox =
  true`, set in the `ci` profile), it prints one stderr line at start naming
  the cause and the fix (the `sandboxed` profile, or `outer_sandbox = true`
  where an outer container confines the run; on Windows, which has no OS
  sandbox, WSL or a container), and `run --json` also emits it as a
  `warning` event after the session preamble. This release only warns; with
  `unattended_requires_sandbox = true` (default false; any config may turn
  it on, only the user config or a trusted workspace may turn it off) every
  shell command (`bash` and custom shell tools) is refused instead, with the
  same cause given to the model, and the line says so. A later release
  refuses by default. In `chat` the check is made per approval mode:
  switching with `/mode` into an unattended mode prints the line, and
  refusal applies only in those modes. Silent: a profile whose sandbox
  confines shell commands (`sandboxed`, where no OS sandbox works the
  commands are refused by AC1 anyway), a profile with `outer_sandbox =
  true`, interactive `suggest`, `auto-edit` and `read-only` without `--yes`
  or bash allow rules, and any run whose rules deny every shell command.
- **AC438** (GRAFT-0224, amends GRAFT-0131) A context overflow while the
  history holds no model reply yet (only the task, as on a new run's first
  turn) is not compacted: a compaction keeps the task as written and there
  is nothing to summarise, so no summary request is sent. The run fails at
  once (one request in all) with the provider's error and "not compacted,
  as there is nothing to compact yet: the request is ~N tokens, which
  compacting can't shrink; largest parts: …", naming each MCP server's
  tools, the other tools, each instruction file, the rest of the system
  prompt and the task, largest first, with estimated tokens (at most six,
  then how many smaller parts). A history with a model reply, or with
  images (which a compaction names in text), is compacted as before.
- **AC439** (GRAFT-0224) When an overflow ends a run after compaction was
  tried (it failed, or the request overflowed again) and the system prompt
  and tool definitions are at least half of the request, the reason adds
  "the system prompt and tool definitions alone are ~N tokens, which
  compacting can't shrink; largest parts: …". The CLI's hint for a reason
  that says so names a larger window (Ollama: `OLLAMA_CONTEXT_LENGTH`),
  fewer or deferred MCP tools (`defer_mcp_tools`) and shorter instruction
  files, and says a lower `context_window` won't help; it no longer
  advises lowering `context_window`. Other overflows keep that advice.
- **AC440** (GRAFT-0224) With `context_window` known, a run warns once,
  before its first request, when the system prompt and tool definitions
  alone are at least half of the window, naming their largest parts as in
  AC438.
- **AC441** (GRAFT-0117, iteration 945; clean-room from the behaviour of
  Kilo Code's zsh grammar) A script run by zsh (`zsh -c SCRIPT`, also behind
  wrappers such as `sudo zsh -c`) is read with zsh's own command words, so a
  deny rule also covers the command behind them: the precommand modifiers
  `noglob`, `nocorrect` and `-` (as well as `command`, `exec` and `builtin`)
  run the rest of the line, a command word `=name` runs `name`, and
  `emulate [-LR] [{+|-}o OPT]… [MODE] -c SCRIPT` runs SCRIPT as a script.
  Forms that can't be read with confidence are uninspectable (denied when a
  shell deny rule exists, else asked): `emulate` with arguments but no
  readable `-c SCRIPT`, `setopt` or `unsetopt` with arguments, and a quoted
  or doubled `=` command word. A script run by any other shell (`sh -c`,
  `bash -c`, including one started from inside a zsh script) and the shell
  tool's own lines keep reading these words as plain commands. The risk
  rails also read a word starting with `=` followed by a name without the
  `=` (`zsh -c '=rm -rf ~'`).

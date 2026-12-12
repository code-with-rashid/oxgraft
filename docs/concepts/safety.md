# Safety model

Oxgraft assumes the model will sometimes be wrong, and that a repository you
just cloned may be hostile. Safety comes in layers, and each layer **fails
closed**: if it can't be enforced, the action is refused rather than run
unprotected.

```mermaid
flowchart TB
    subgraph atstart["When Oxgraft starts"]
        trust["<b>Trust gate</b><br/>an untrusted repo can't run hooks or MCP servers,<br/>add rules, or pick your model, profile or mode"]
        selftest["<b>Rule self-tests</b><br/>a rule whose match / not_match examples fail<br/>stops Oxgraft from starting"]
    end
    subgraph percall["For every tool call"]
        guard["Loop guard · pre_tool hooks · read-before-edit"]
        rules["<b>Rules</b>: deny wins, else last match<br/>(built-ins → mode → your config → flags)"]
        rails["<b>Risk rails</b> (best-effort questions): pipe-to-shell, rm -rf, deletes outside<br/>the workspace, raw disk, sudo, kill, git config,<br/>curl/wget/nc → always ask"]
        protected["<b>Protected paths</b>: .git, CI, agent config → always ask"]
        human["<b>You</b>: y / n / always / edit the command / say what to do instead"]
    end
    subgraph atrun["While the tool runs"]
        confine["<b>Path confinement</b>: file tools stay in the workspace,<br/>symlinks included"]
        sandbox["<b>OS sandbox</b> (optional): bubblewrap / Seatbelt,<br/>no network, writes only to the workspace"]
        env["<b>Secret scrubbing</b>: KEY, TOKEN, SECRET… env vars hidden"]
        fence["<b>Untrusted fencing</b>: web and MCP output marked as data"]
    end
    atstart --> percall --> atrun
```

## How one tool call is decided

```mermaid
flowchart TD
    start(["Model asks to run a tool"]) --> hook{"pre_tool hook?"}
    hook -- "exit 2, deny or error" --> deny
    hook -- "ask (unless a deny rule matches)" --> hookask(["Prompt you with the hook's reason<br/>(any mode, no 'always';<br/>headless and --yes: denied)"])
    hookask -- "y" --> allow
    hookask -- "n / guidance" --> declined
    hook -- "ok / none" --> stale{"edit/write on a file<br/>not read, or changed<br/>since?"}
    stale -- "yes" --> err(["Error back to model:<br/>read it first"])
    stale -- "no" --> anydeny{"Any matching<br/>deny rule?"}
    anydeny -- "yes" --> deny(["Denied<br/>(justification sent<br/>to the model)"])
    anydeny -- "no" --> last["Decision of the<br/>last matching rule"]
    last --> shell{"bash?"}
    shell -- "yes" --> parts["Split on && || ; | newlines<br/>decide each part, worst wins<br/>$(...) or backticks: allow→ask"]
    parts --> rail{"Risk rail hit?"}
    rail -- "yes" --> fresh["ask, and 'always' is ignored"]
    rail -- "no" --> prot
    shell -- "no" --> prot{"Protected path?"}
    prot -- "yes" --> askp["at least ask"]
    prot -- "no" --> always{"Ask, but you said<br/>'always' earlier?"}
    always -- "yes" --> allow
    always -- "no" --> decide{"allow / ask"}
    askp --> askq
    fresh --> askq
    decide -- "ask" --> askq(["Prompt you"])
    decide -- "allow" --> allow(["Run it"])
    askq -- "y / always" --> allow
    askq -- "n / guidance" --> declined(["Declined: model told<br/>not to retry"])
    askq -- "e: edited command" --> hook
```

Three things to notice:

- **A deny always wins.** No mode, flag or "always" answer turns a deny into
  an allow. The built-in deny is reading or writing `*.env` and `.env.*`
  files (`.env.local`), except the `.env.example`, `.env.sample` and
  `.env.template` templates; on macOS and Windows it ignores case (`.ENV`).
- **Rules see through wrappers.** `timeout 60 git push`, `env X=1 git push`,
  `bash -c "git push"`, `xargs git push`, `eval`, `cmd /c` and
  `pwsh -Command` are checked as the wrapper and as the command they run, so
  a deny on `git push*` covers them all, and allowing `timeout *` doesn't
  allow what it runs. A payload that can't be read (`-EncodedCommand`,
  `bash -c "$CMD"`) is denied if you have any `bash` deny rule, else asks.
- **Some commands always ask.** The risk rails apply even in `full-auto` and
  after you answered "always": downloads piped into a shell, forced
  recursive deletes, raw disk writes, `mkfs`, `sudo`/`doas`/`su`, and
  network fetchers (`curl`, `wget`, `nc`/`ncat`/`netcat`, PowerShell's
  `Invoke-WebRequest`/`iwr`/`Invoke-RestMethod`/`irm`) when they run as a
  command (also behind wrappers and inside `sh -c` or `$(…)`; a mention such
  as `grep curl` doesn't count), and any command containing hidden
  characters (bidi controls, zero-width characters, terminal escapes), which
  could make it run differently from how it reads. Shell fetches skip
  `web_fetch`'s guards (no cloud-metadata or link-local hosts, "always" per
  host), so the model is pointed to `web_fetch` for reading URLs. Commands
  are also judged by what they target: deleting, truncating or overwriting
  files outside the workspace (`~`, `/`, `..`, a path only known when it
  runs), a recursive delete or `chmod -R` of the whole workspace or a broad
  glob, `git clean -x`, signalling processes other than the command's own
  (`kill -9 -1`, `pkill`, a process group), writing git config or hooks
  (`git config alias.x '!…'`, `> .git/hooks/pre-commit`), and commands whose
  program or script can't be read before they run (`$(echo kill) -9 -1`,
  `base64 -d | sh`, scripts nested too deep to inspect). Under `--yes` these are
  declined. The rails are best-effort questions for common mistakes, not a
  containment guarantee: they read shell text, and the same effect can be
  written in forms they don't recognise (a variable, a file the command
  wrote, an interpreter's `-e`). What actually contains a command is the OS
  sandbox below, with checkpoints for the workspace's own files (ADR 0020).
  For unattended or untrusted work, use the `sandboxed` profile.

## Approval modes

A mode is a set of rules added after the built-ins, so your own rules and
`--allow-tool` / `--deny-tool` still apply on top.

| Mode | Read & search | Edit & write | Shell | `web_fetch` | MCP tools |
|---|---|---|---|---|---|
| `read-only` (and `--plan`) | ✅ | ⛔ | ⛔ | ❓ ask | ⛔ |
| `suggest` (default) | ✅ | ❓ ask | ❓ ask | ❓ ask | ❓ ask |
| `auto-edit` | ✅ | ✅ | ❓ ask | ❓ ask | ❓ ask |
| `full-auto` | ✅ | ✅ | ✅ | ❓ ask | ❓ ask |

✅ runs without asking · ❓ asks you · ⛔ refused. Anything with no rule asks.

In every mode, edits to `.git/` (or a worktree's `.git` file) at any depth, so a
nested repository's too, to `.github/workflows/`, `.oxgraft/`, `.agents/`,
`.claude/` and `.gemini/` at the workspace root, and to any `.mcp.json`,
`AGENTS.md`, `CLAUDE.md` and `GEMINI.md` ask first, and risky shell commands
ask every time. The check is made on the file that would really be written:
`./.git/hooks/x`, `src/../.oxgraft/x` and a path through a symlink into
`.git` all count, and a path that can't be resolved asks too.

## What "always" covers

"Always" is remembered for the current run only, and is deliberately narrow:

| Tool | "always" means |
|---|---|
| `bash` | this command prefix (`cargo test`, `git status`); commands with wrappers or `$(...)` get no "always", only "yes" |
| `web_fetch` | this host |
| anything else | this tool |

## Trusted workspaces

A repository is untrusted until you add it to `trusted_workspaces` in your
**user** config. Until then Oxgraft reads its instruction files and skills,
but ignores everything that could run code or change what you agreed to:

| From the repository | Untrusted | Trusted |
|---|---|---|
| `AGENTS.md`, `CLAUDE.md`, skills, custom commands | read | read |
| `hooks`, `mcp_servers`, `.mcp.json` | ignored | used |
| `rules`, `approval_mode` | ignored | used |
| `model`, `profile`, `profiles/*.toml` | ignored | used |
| `verify_command`, `instructions`, `subagent_model` | ignored (and yours is off too, see below) | used |
| `finish_checklist` file (`true` needs no trust) | built-in list used | used |
| named subagents in `.agents/agents/` | ignored | used |
| `sandbox_network`, `sandbox_expansion`, `writing_subagents`, `scratchpad`, `memory`, `diagnostics_after_edit`, `[provider] fallback` | ignored | used |
| `checkpoints = false`, `context_window`, `compact_at`, `price` | ignored | used |
| `max_turns`, `max_tokens`, `max_session_tokens`, `defer_mcp_tools_eager_bytes` | may only lower yours | used |
| `verify_gate`, `stale_results_stop` | may only turn on or tighten yours | used |
| `effort`, `thinking`, `wrap_up_on_limit`, `read_images` | may only lower or turn off yours | used |
| saved sessions in `.oxgraft/sessions/` | resume keeps only what narrows | used |
| `trusted_workspaces` | always ignored | always ignored |

Oxgraft prints one line per ignored setting, so nothing is silently dropped.
`oxgraft doctor` shows the trust state.

Some of **your own** settings are off in an untrusted workspace too: the ones
that point a program at the repository's code and run it with no approval.
A check runs the project's tests and build scripts, and a language server
may run build scripts, proc macros, plugins or a compiler the project names,
so Oxgraft can't tell whether they run code the repository planted. They are
off until you trust the workspace (fail closed):

| Your setting | Untrusted | Trusted |
|---|---|---|
| `verify_command` | not run (one warning at start) | runs after edits |
| `oxgraft run --until "<command>"` | refused (exit 2, nothing runs) | runs before "done" |
| `[lsp_servers]`, `diagnostics_after_edit` | no server starts; no `diagnostics` tool | used |
| `hooks`, `mcp_servers` | start in a private empty directory, not the workspace | start in the workspace |

The message names what was turned off and how to trust the workspace: add it
to `trusted_workspaces` in your user config, then run `oxgraft trust` (or just
`oxgraft trust` when it is listed and only its config changed). Commands the
model runs through its tools are unaffected: they go through approval as
usual.

Trust covers the files you trusted, not just the path. The first time a
trusted workspace loads, Oxgraft records a SHA-256 fingerprint of its
executable config (`.oxgraft/config.toml`, `.mcp.json`, `profiles/*.toml`,
`.agents/agents/` and `.claude/agents/` files, and workspace files that hook,
MCP or verify commands name) in `trust.json` next to your user config. If a
`git pull` later changes any of them, the workspace is treated as untrusted
and Oxgraft lists the changed, added and removed files; review them, then run
`oxgraft trust` in the workspace to trust it again. Workspaces trusted before
fingerprints existed are fingerprinted on their next load.

### What an untrusted repository still can't do

Some things happen in every workspace, trusted or not, so Oxgraft hardens them
against a planted repository:

- **Oxgraft's own git commands** (the session-start `git status`, `/diff`,
  `/commit`, `--rubric`, worktrees) run with the repository's hooks,
  fsmonitor, pager, filter and diff drivers (whatever their names) and
  signing programs switched off, never look inside submodules (whose own config those switches don't
  reach), and ignore `GIT_DIR` / `GIT_WORK_TREE` from your environment. A
  repository whose config sets `core.worktree` somewhere other than its own
  directory is refused: Oxgraft prints `refusing to run git here: … core.worktree …`
  and skips its git features there, as it does when reading the repository's
  config takes over 10 s (an include of a pipe) or when it names a driver
  that git can't be told to switch off (an `=` in its name before git 2.31). `/commit` only stages files
  inside the workspace, even when the workspace is a subdirectory of its
  repository.
- **File tools** resolve every symlink on a path, including one whose target
  doesn't exist yet: reading or writing through a link that leads outside the
  workspace is refused and nothing is created there.
- **Your own hooks and MCP servers** start in a private, empty directory
  made for the run (never your home directory, never the repository), with no
  `PATH` entry inside it, and an MCP server's program is never taken from it.
  A server given a relative path (`.`) is refused rather than re-rooted, and
  a notice names what moved. `cwd = "workspace"` on an entry in your user
  config opts it back into the workspace, at your own risk (see
  [configuration](configuration.md)).
- **What your hooks run** is pinned at start: the scripts and programs a
  hook names in the workspace, the temporary directory or a sandbox's
  writable paths. If the workspace is untrusted or commands run in an OS
  sandbox, Oxgraft is strict. It runs a hook only if it models every
  construct in it, and refuses the rest.

  Refused constructs include aliases, functions, `eval`, arrays, `read` or
  `printf -v` targets, assignments inside `${…}`, arithmetic on text, and
  prompt expansion. Options that make a program run passed code are refused
  too (`rg --pre`, `git -c core.pager=…`, awk `system()`, sed `e`), as is a
  path that climbs out of a writable directory with `..`, quoting that `sh`
  and bash read differently (`$'…'`), and variables the shell sets itself
  (`$_`, `$OLDPWD`).

  To keep a hook runnable there, put the logic in a script file and call it
  as `sh ./script.sh`. See [usage](../usage.md) for the full list.
- **Oxgraft's own files** under `.oxgraft/` (sessions, locks, undo backups)
  are never written through a symlink; a planted `.oxgraft` or
  `.oxgraft/sessions` link makes the session unsaved, with a warning.
- **Files Oxgraft reads at start** (`AGENTS.md` and the other instruction
  files, `.mcp.json`, `.oxgraft/config.toml`) must be regular files: a named
  pipe or device is skipped with a warning (a pipe `config.toml` is an
  error) instead of hanging, and at most 1 MiB of an instruction file is read.
  The same goes for saved session files (skipped with a warning; at most
  256 MiB, the same limit Oxgraft saves to, so a saved session can always be
  resumed; `--resume last` refuses to fall back to an older session when the
  newest file was skipped) and for
  `.gitignore` / `.gitattributes` files: one that is a pipe switches
  checkpoints off for the run, with a warning, and `grep` and `glob` leave
  its directory out.
- **Saved session text** (titles, ids, labels) and other repository text
  Oxgraft prints (config values in warnings, custom command and subagent
  descriptions, file names) is printed with control characters escaped, so
  a planted file can't send escape sequences to your terminal.

## Unattended runs need a sandbox

When shell commands run without you approving each one, no question is
left to catch what the rails miss, so the OS sandbox has to hold. A run is
unattended when the mode is `full-auto`, an allow rule covers `bash`
(`--allow-tool bash`, `bash:cargo *`, or the same in your config), you pass
`--yes` or `--yes-risky`, or the profile approves everything (`allow_all`,
as `ci` does). A headless `run` without any of these declines every shell
command that would ask, so it isn't unattended by itself.

If an unattended run has no OS sandbox and its profile doesn't declare an
outer one, Oxgraft prints one line at start:

```text
oxgraft: warning: unattended shell commands without an OS sandbox: `full-auto` mode runs shell commands without asking, and profile `default` has sandbox `none` …
```

The line ends with the fix: use `--profile sandboxed`, or, when a container
or VM already confines the run, a profile that sets `outer_sandbox = true`
(the built-in `ci` profile does). On Windows, which has no OS sandbox, run
Oxgraft in WSL with the `sandboxed` profile, or in a container. `run
--json` also sends the line as a `warning` event.

This release only warns; a later one will refuse these commands. To refuse
them now, set `unattended_requires_sandbox = true` in your config: every
shell command in an unattended run is then refused (the model is told why),
and the rest of the run goes on. In `chat` the check follows the mode, so
`/mode full-auto` warns, or refuses shell commands in that mode only.
Interactive `suggest` and `auto-edit` stay as they are: you see each command.
(SPEC-0006 AC435.)

## The OS sandbox

Rules decide *whether* a command runs; the sandbox limits *what it can do*
once it runs. It, and not the risk rails, is the safety boundary for
commands nobody reviews (ADR 0020). The `sandboxed` profile runs shell commands under bubblewrap
(Linux) or Seatbelt (macOS) with no network and writes only inside the
workspace. Inside the workspace, `.git` and per-project agent config
(`.oxgraft`, `.agents`, `.claude`, `.mcp.json`, `AGENTS.md`, …) stay read-only,
so a sandboxed command can't plant a git hook or an agent hook that later runs
outside the sandbox; `git status` and `git diff` work, `git commit` does not
(commit outside the sandbox). If the sandbox tool is missing, the command is
refused, not run unconfined. On Linux Oxgraft only uses a `bwrap` that a
non-root user can't replace (`/usr/bin/bwrap` first; never one inside the
workspace or in a user-writable directory on PATH); `oxgraft doctor` shows
which one.

The same goes for the other places git takes hooks and config from inside the
workspace: the directory `core.hooksPath` names (husky's `.husky/_`, with
`.husky` itself, or a `.githooks`) and every nested repository (a vendored
checkout's or a submodule's `.git`, the git directory a `.git` file names, a
bare repository) and every config file those repositories include from the
workspace (`[include] path = ../shared.gitconfig`, `includeIf` whatever its
condition; a missing one gets an empty placeholder file) are read-only too,
and the directories leading to them
(a nested work tree included) can't be renamed, so a repository can't be
moved aside and replaced by a writable copy. Paths are resolved as the
kernel resolves them: in `../later/../local.inc` a missing `later` gets a
read-only placeholder directory and an existing one can't be renamed, so it
can't be swapped for a link that sends git elsewhere. A hooks directory is
taken from every config file followed, so one an `onbranch:` include names
is read-only before the branch changes. Each config file is read by git
once and remembered until it changes, which keeps the lookup to a few
milliseconds per command. A config git only warns about (an include naming
a directory, which is then only kept from being replaced) doesn't stop the
sandbox; a protected path whose name isn't valid UTF-8 does, since it can't
be named to bubblewrap or Seatbelt exactly. To find nested repositories
Oxgraft walks the whole workspace before each sandboxed command, gitignored
directories too (a command could write `.gitignore`); directories that haven't
changed since the last walk cost one `lstat` each, so a 250,000-file
`node_modules` adds about 20 ms per command after the first. A walk that takes
over 20 s, a directory it can't read that the command could enter, or a
nested `.git` that is a symlink refuses the sandbox; a directory you own but
can't read or enter (`chmod 000`) is kept read-only whole. What it can't
cover: a repository the command creates (`git init`, or a `.git` it puts
where none was), a `core.hooksPath` or an include set from outside the
workspace later, hook managers driven by ordinary workspace files
(`.pre-commit-config.yaml` local hooks, `lefthook.yml`), and nested
repositories below extra writable paths (only their top-level names are
protected).

On Linux the sandbox drops every capability (`--cap-drop ALL`), so even when
Oxgraft runs as root (containers, `sudo`) a command can't remount `/`
read-write. As root it keeps only `CAP_CHOWN`, `CAP_DAC_OVERRIDE` and
`CAP_FOWNER`, so it can still write a checkout another user owns (`docker run
-v $PWD:/src`) and `cp -a` or `tar x` keep owners; read-only paths stay
read-only whatever the capabilities, and `oxgraft doctor` checks that no other
capability is left. The command also runs in a session of its own (`--new-session`), so it has no
controlling terminal: it can't type into your terminal (TIOCSTI) or write
escape sequences to it. A bubblewrap too old for these options (before 0.3)
is refused. A workspace that is your home directory, or holds it, is refused:
your shell startup files and `~/.ssh` would be writable. `.ssh` and `.gnupg`
in the workspace are read-only like the agent config.

A sandboxed command can't reach the host's unix sockets either: no D-Bus
session bus (through which `systemd-run --user` would start a process outside
the sandbox), no `docker.sock`, no ssh or gpg agent. On Linux, where an empty
network namespace doesn't cover socket files, bubblewrap loads a small seccomp
filter that refuses to create unix sockets (socket pairs between processes
still work) or any socket other than IPv4, IPv6 and netlink (vsock, for
one, reaches a VM's host whatever the network namespace) and refuses io_uring; on CPUs other than x86_64, aarch64 and
riscv64 Oxgraft doesn't know the system-call numbers and refuses the sandbox.
On macOS a sandbox without network allows no unix sockets, which also stops
DNS lookups through mDNSResponder. Tools that need such a socket (`docker`,
`ssh` with an agent, some `gpg` uses) fail inside the sandbox.

This refuses **every** unix socket, including ones a command creates for
itself: a test server listening on a socket file (postgres or redis in a test
suite, `net.createServer(path)` in Node) and Python multiprocessing's
`forkserver` start method (the default on Linux from Python 3.14) fail with
"Address family not supported by protocol", and the bash result says the
sandbox caused it. Pipes and socket pairs work, so Python's `spawn` start
method (`multiprocessing.set_start_method("spawn")`) does. A filter can't see
which path a socket connects to, and host sockets also live in your home
directory (ssh `ControlMaster`, `~/.gnupg`) and elsewhere under the read-only
`/`, so hiding a few directories wouldn't be enough; run such commands
outside the sandbox.

On macOS (not checked on a Mac): Seatbelt has no `--new-session`, and the
profile allows writes to `/dev/tty`, so a sandboxed command started from a
terminal can still write to it and, where the kernel allows TIOCSTI, push
input into it. The profile is `(allow default)` and doesn't restrict Mach
services, so a command may be able to ask launchd or another unsandboxed
service to run something (`launchctl submit`, `open`, `osascript`); this is
unconfirmed (ADR 0020, known sandbox gaps).

On Windows there is no OS sandbox yet; use `read-only` or
`suggest` there, or run inside WSL with the `sandboxed` profile or inside a
container with the `ci` profile.

### Hiding credentials (trial)

By default the sandbox limits writes, not reads: a sandboxed `cat
~/.ssh/id_ed25519` works, and its output goes to the model. With
`sandbox_hide_credentials = true` (GRAFT-0212, after Codewhale; off by
default, SPEC-0006 AC360-AC369) sandboxed commands can't read:

- `~/.ssh`, `~/.aws`, `~/.gnupg`, `~/.config/gcloud`, `~/.azure`, `~/.kube`
  and `~/.config/gh` (each looks like an empty, read-only directory), and
  `~/.docker/config.json`, `~/.netrc`, `~/.git-credentials` and
  `~/.config/git/credentials` (they can't be opened);
- the same stores where environment variables move them: `$XDG_CONFIG_HOME/gh`,
  `/gcloud` and `/git/credentials`, `$GH_CONFIG_DIR`, `$CLOUDSDK_CONFIG`,
  every `$KUBECONFIG` entry, `$AWS_SHARED_CREDENTIALS_FILE`,
  `$AWS_CONFIG_FILE`, `$DOCKER_CONFIG/config.json`, `$GNUPGHOME`,
  `$AZURE_CONFIG_DIR` and `$NETRC` (a relative value of any of them,
  `XDG_CONFIG_HOME` included, refuses the command: git and gh read it
  against the directory they run in, which the command can change);
- the workspace's `.env` and `.env.<name>` files (any case), in any
  directory (they can't be opened, moved or removed); the committed
  templates `.env.example`, `.env.sample`, `.env.template`,
  `.env.defaults`, `.env.dist` and `.env.schema` stay readable, and a
  `.env` directory (a Python virtualenv) is left alone. On macOS a
  sandboxed command can't create a `.env` file either (SPEC-0006 AC391).

Links are followed first, so `~/.aws -> ~/dotfiles/aws` or `settings -> .env`
hide the real files. The `.env` files are found by the walk Oxgraft already
makes before each sandboxed command, so this costs no extra directory reads.
The model is told which paths are hidden. Any config may turn it on, an
untrusted workspace's included; only your user config or a trusted workspace
may turn it off. If a store can't be hidden (a dangling `~/.kube` link, no
`HOME`, a workspace inside `~/.aws`), the command is refused, not run
unconfined.

What breaks: `git push` over ssh and anything else that needs those keys or
tokens inside the sandbox (most already fail for want of network or of the ssh
agent's socket). What it doesn't cover: a hard link or copy of a secret made
before the session, `.env` files inside `.git`, `.oxgraft`, `.claude` and the
other protected directories or under extra writable paths, credential files
not listed (`~/.npmrc`, `~/.cargo/credentials.toml`, `.envrc`), the `read` and
`grep` tools (they don't run in the sandbox; the approval rules already refuse
`.env` there), and Windows, which has no sandbox. On macOS a hard link made
during the session (`ln .env x`) is not denied, and the whole Seatbelt side
is untested for want of a Mac (SPEC-0006 AC386).

### Network allowlist

By default a sandboxed command has no network at all. To let package managers
fetch from a few registries, list them in `sandbox_network` (user config, or a
trusted workspace's config, which adds to yours; an untrusted repository's
entries are ignored):

```toml
sandbox_network = ["crates.io", "static.crates.io", "index.crates.io", "*.npmjs.org", "pypi.org", "files.pythonhosted.org"]
```

An entry is a host name, or `*.` and a host name for its subdomains
(`*.npmjs.org` covers `registry.npmjs.org`, not `npmjs.org`). HTTPS
(`CONNECT`) goes to port 443 only, unless an entry names another port
(`registry.corp:8443`); plain `http://` URLs may use any port. URLs, IP
addresses, `localhost` and cloud metadata names are refused when the config is
read.

With a non-empty list, Oxgraft runs a small HTTP proxy and points sandboxed
commands at it (`HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY` and their lowercase
forms, npm's and Yarn's proxy settings; `NO_PROXY` empty). Proxy settings
inherited from your environment that some tools prefer (`npm_config_*proxy`,
`PIP_PROXY`, `CARGO_HTTP_PROXY`, `GIT_PROXY_COMMAND`, Java's
`-Dhttps.proxyHost` in `JAVA_TOOL_OPTIONS`, …) are removed or replaced, so
they can't bypass it. `GOPROXY` is a module mirror, not a proxy, and stays.
The proxy relays `CONNECT` (HTTPS) and plain-HTTP requests to listed hosts
only, one plain-HTTP request per connection, and refuses request heads that a
server could read differently (bare LF line ends, control characters, folded
headers), so no second request can be smuggled behind the first. A tunnel to
a port other than 443 needs that port in the entry, because a tunnel to a
plain-HTTP port could carry requests for any site behind it. It resolves names itself and
refuses IP literals and any name that resolves to loopback, link-local or
metadata addresses (also in their IPv6 forms such as NAT64), so a listed name
can't be pointed at your machine's own services. Private addresses (for
example a company registry on `10.x`) stay reachable through a listed name.
Everything else gets `403 Forbidden` with a body naming the host and
`sandbox_network`, and the bash result notes which hosts were refused for that
command (a background command gets the note in its own output). Programs that
ignore proxy variables, and non-HTTP protocols (git over ssh, raw sockets,
DNS), still have no network. A listed host on a shared CDN can be used, over
HTTPS, to reach other sites on that CDN: list hosts you trust, not just hosts
you need.

- Linux: the sandbox keeps its own empty network namespace (`--unshare-net`).
  The command runs under a small forwarder (the `oxgraft` binary itself, as
  opened at startup, so upgrading Oxgraft mid-session doesn't break it; with
  bubblewrap older than 0.5 proxied commands then ask you to restart Oxgraft)
  listening on `127.0.0.1` inside the sandbox; it hands each connection to the
  proxy over a socket pair, so no socket file is involved.
- macOS: the proxy listens on a `127.0.0.1` port for each command, and the
  Seatbelt profile allows outbound connections to that one port.

If the proxy or the forwarder can't be started, sandboxed commands are
refused; they never fall back to the host's network. `oxgraft doctor` lists
the allowed hosts.

The model is told these limits in its system prompt (where it can write,
that `.git` is read-only, whether there is network and which hosts the proxy
lets through), so it reports a command that needs to run outside the sandbox
instead of retrying it.

### Expanding the sandbox for one command (trial)

With `sandbox_expansion = true` (user config, or a trusted workspace; off by
default), a sandboxed `bash` command that fails because the sandbox refused a
write outside the writable roots, or a host the network refused, gets one more
question in an interactive session:

```text
  ! the sandbox refused /srv/data/out.csv for: python export.py
  re-run it with write access to /srv/data? [y]es, this command only / [a]lways for this session / [n]o:
```

- It names exactly what would be allowed: the refused path if it exists (a
  directory or one file), otherwise the directory it would be created in; or
  the refused `host` / `host:port`, reached through the network proxy above.
  Control, bidi and invisible characters are escaped as in every prompt.
- `y` re-runs that one command with the sandbox expanded; `a` also keeps the
  expansion for the rest of the session (not saved: `/clear`, a new run or a
  resumed session starts without it), but only if the re-run actually runs;
  `n` leaves the failure as it was.
- What you allowed is checked again when the prompt closes and, if kept for
  the session, before every later command: if a repository (or another
  protected path) has appeared in it, or it now resolves elsewhere, it is
  dropped with a warning and the command runs without it.
- The re-run goes through every check again (rules, hooks, risk rails, and
  the command's own approval prompt when its rule asks), except the loop
  guard, which already counted the call. If you edit the command at the
  re-run's prompt, the edited command is a new call: it runs without the
  expansion, is never offered one of its own, and nothing is kept.
- Only a person can say yes. `--yes`, `--yes-risky` and headless runs never
  expand the sandbox: the result says what was refused and that no one could
  approve it.
- Some paths are refused before anyone is asked, with the reason in the
  result (fail closed: when in doubt, nothing is offered):
  - a path with `.git`, `.github`, `.oxgraft`, `.agents`, `.claude`,
    `.codex`, `.gemini`, `.aws`, `.ssh`, `.gnupg`, `AGENTS.md`, `CLAUDE.md`,
    `GEMINI.md` or `.mcp.json` among its parts, and a directory holding any
    of them anywhere below it (another repository's hooks, workflows or agent
    config would become writable); a directory too big (over 10,000 entries)
    or unreadable to check is refused too;
  - a git directory whatever its name (a bare repository such as
    `proj.git`, recognised by a `HEAD` file beside `objects`, `refs` or
    `config`), anything holding one and anything inside one (its hooks and
    config);
  - `/`, top-level directories, and system directories: `/proc`, `/sys`,
    `/dev`, `/etc`, `/usr` (so `/usr/local`), `/bin`, `/sbin`, `/lib*`,
    `/boot`, `/opt/homebrew`, `/nix`, `/snap`, `/var/spool`, `/var/lib`,
    `/var/db`, `/Library`, `/System`, `/Applications`;
  - your home directory and anything holding it or the workspace, and under
    it every hidden path (startup files, `~/.config`, `~/.local`, `~/.npmrc`,
    caches) and `~/Library` / `~/AppData`: only plain directories such as
    `~/Downloads` or `~/data` can be offered;
  - other users' home directories (`/home/*`, `/Users/*`, `/var/home/*`,
    `/root`, and every other account's home in `/etc/passwd`), each also as
    it resolves (`/home` may be a link to `/var/home`), and anything holding
    one;
  - `/run`, `/var/run` and `$XDG_RUNTIME_DIR` (runtime systemd units);
  - under WSL, every Windows user profile (`/mnt/<drive>/Users/*`, yours
    included: its Startup folder, `AppData`, `.gitconfig` and PowerShell
    profiles run code), `/mnt/<drive>/Windows`, `ProgramData`,
    `Program Files` and the drive root;
  - every directory on `PATH` and anything holding one;
  - Oxgraft's data directory (memory notes, checkpoints) and config
    directory, wherever they are, the `finish_checklist` file you chose and
    its directory, and anything holding them;
  - paths inside the workspace (what is read-only there is protected on
    purpose) and paths that are already writable;
  - paths you can't write to yourself (root-owned, a read-only mount): the
    sandbox couldn't be set up with them. If the re-run's sandbox still
    can't be set up, the command did not run and nothing is kept.
  - a path that would make writable a file one of your hooks runs that
    Oxgraft did not pin at start (hooks run outside the sandbox, so the
    agent could rewrite what they run), or a link on the way to one.

  macOS's `/System/Volumes/Data/...` and `/private/...` forms are checked
  like the plain paths. Hosts must be names (no IP addresses, `localhost` or
  metadata names) and not already allowed.
- The refused path or host is read from the command's own error output, so a
  command can choose what it names: read the prompt. Only `bash` calls of the
  main agent are offered (not subagents), and only one expansion per call.

Approval events carry an `expansion` field (`write <path>` or
`network <host>`, refusals included) for these questions, under ids of their
own (`<call id>:expansion-<n>`, and `<call id>:rerun` for the re-run's
checks); see [headless](../headless.md).

## Limits worth knowing

- Checkpoints undo file changes, not side effects outside the workspace
  (a `git push`, an API call, a database write).
- Secret scrubbing hides variables from a command's environment; on Linux a
  command could still read Oxgraft's own environment through `/proc` unless
  it runs in the `sandboxed` profile.
- Rules and risk rails match text. They are best-effort questions for
  mistakes, not a sandbox against a determined attacker or a confused model;
  the guarantee is the OS sandbox plus checkpoints (ADR 0020).

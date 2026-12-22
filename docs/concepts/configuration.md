# Configuration

Settings come from five places. Later layers override earlier ones, so a
flag always beats a file.

```mermaid
flowchart BT
    d["<b>1 · Built-in defaults</b><br/>profile auto · mode suggest · 50 turns"]
    u["<b>2 · User config</b><br/>~/.config/oxgraft/config.toml<br/>(Windows: %APPDATA%\oxgraft\config.toml)"]
    w["<b>3 · Workspace config</b><br/>.oxgraft/config.toml, .mcp.json<br/>⚠ partly ignored until trusted"]
    e["<b>4 · Environment</b><br/>OXGRAFT_MODEL, OXGRAFT_APPROVAL_MODE, …"]
    f["<b>5 · Flags</b><br/>--model, --mode, --profile, …"]
    d --> u --> w --> e --> f
```

`oxgraft config` prints the settings in effect in the current directory,
after every layer, and whether the workspace is trusted. Start there when
something doesn't apply.

## How layers combine

| Kind of setting | Rule |
|---|---|
| Single values (`model`, `profile`, `max_turns`, …) | the highest layer that sets it wins |
| `instructions` | added up across layers |
| `[[rules]]`, `[[hooks]]`, `[[tools]]`, `[mcp_servers]` | user's first, then the workspace's (if trusted); flags `--allow-tool` / `--deny-tool` come last |
| `trusted_workspaces` | read from the user config only |
| `[provider] headers_command`, `headers_providers`, `headers_ttl_secs` | read from the user config only, even in a trusted workspace (the helper prints a secret; see [Gateway tokens from a helper command](../usage.md#gateway-tokens-from-a-helper-command)) |

Rules are not "last file wins": all of them apply, any matching deny wins,
otherwise the last matching rule decides. See [Safety](safety.md).

## Trust changes what a workspace may set

A cloned repository could otherwise pick a model that sends your code
somewhere, turn on `full-auto`, or register a hook that runs on every tool
call. So until you list it in `trusted_workspaces`, these workspace settings
are ignored (with a one-line notice each):

`model` · `profile` · `approval_mode` · `rules` · `hooks` · `tools` · `mcp_servers` ·
`.mcp.json` · `verify_command` · `instructions` · `subagent_model` ·
`sandbox_network` · `sandbox_expansion` · `writing_subagents` · `scratchpad` · `memory` ·
`diagnostics_after_edit` · `[provider] fallback` · a `finish_checklist` file · `profiles/*.toml` · named subagents ·
`checkpoints = false` (only your user config or a trusted workspace can turn checkpoints off) ·
`context_window` · `compact_at` · `price`.

An untrusted workspace may tighten your settings but not loosen them; a
loosening is ignored with a notice naming the key:

- `max_turns`, `max_tokens`, `max_session_tokens` and
  `defer_mcp_tools_eager_bytes` may lower your values (or the defaults),
  not raise them;
- `verify_gate` and `stale_results_stop` may be turned on, or set lower,
  but not turned off (`0`) or raised;
- `effort` may only go down (`low` < `medium` < `high` < `xhigh` < `max`),
  and `thinking`, `wrap_up_on_limit` and `read_images` may be turned off
  but not on.

The full list of keys and how each is treated is SPEC-0004 AC78.

A numeric `OXGRAFT_*` variable that isn't a whole number
(`OXGRAFT_MAX_SESSION_TOKENS=200k`) is an error, not silently ignored.

Saved sessions (`.oxgraft/sessions/`) are workspace content too: in an
untrusted workspace, `--resume` and `--fork` ignore a saved approval mode
wider than the one you would get now, a saved profile other than the
configured one, and saved `--allow-tool` rules (deny rules and plan mode
still apply). `oxgraft undo` checks the whole session first and refuses all
of it if the session was saved for another workspace or any record names a
path or backup outside it.

```toml
# ~/.config/oxgraft/config.toml (user config)
trusted_workspaces = ["/home/me/code/my-repo"]
```

Worktrees that Oxgraft creates under a trusted repository's
`.oxgraft/worktrees/` are trusted too.

Your **own** hooks and MCP servers (from the user config) still run in an
untrusted workspace, but not from inside it, so the repository can't supply
the code they run (a planted `mcp_server_x.py` that `python3 -m
mcp_server_x` would import, a `node_modules/.bin` that `npx` would use):

- they start in a private, empty directory made for the run (`0700`, under
  the system temporary directory or else Oxgraft's data directory, removed
  afterwards), never in your home directory (where a server's `.` would
  reach all of it) and never in the workspace; one notice at start names the
  hooks and servers this applies to. If no such directory can be made
  outside the workspace (you run from `/`), they are skipped with a warning
  and the session starts without them;
- `PATH` loses relative entries and entries inside the workspace;
- an MCP server's `command` must be an absolute path or a program on that
  `PATH`, as for language servers;
- an MCP server whose arguments hold a relative path (`.`, `./data`, `..`,
  `--root=.`, or `x/y` where `x` exists in the workspace) is not started, with
  a message, instead of being pointed somewhere else;
- hooks get the workspace in `OXGRAFT_WORKSPACE`. A hook that works on the
  repository (a formatter) can `cd "$OXGRAFT_WORKSPACE"` itself, which runs
  whatever that tool picks up from the repository, so do it knowingly. A
  script named that way (`sh "$OXGRAFT_WORKSPACE/hook.sh"`) is recorded at
  start and not run if it changes ([usage](../usage.md#hooks)); one whose
  path Oxgraft can't read (`sh "$(pwd)/hook.sh"`) is not run here at all.

To run one hook or MCP server in the workspace anyway, add `cwd =
"workspace"` to it in your **user** config. You accept the risk for that
entry: the repository can then supply what it runs (a `python3 -m` module,
`./node_modules`). Only the start directory changes; `PATH` is still filtered.
The key is ignored, with a notice, in a workspace's `.oxgraft/config.toml` or
`.mcp.json`.

```toml
[mcp_servers.fs]
command = "npx"
args = ["-y", "@modelcontextprotocol/server-filesystem", "."]
cwd = "workspace"          # user config only

[[hooks]]
event = "post_tool"
tools = ["edit", "write"]
command = "cargo fmt"
cwd = "workspace"
```

In a trusted workspace they start in the workspace, as before.

`verify_command` from your user config, `oxgraft run --until` and your
`[lsp_servers]` work on the project's own code, which can mean running it
(tests, build scripts, proc macros, plugins), with no approval. So in an
untrusted workspace they are off: `verify_command` is not run and no language
server starts (one warning each at start), and `--until` is refused with exit
2. Each message says how to trust the workspace: add it to
`trusted_workspaces`, then run `oxgraft trust`.

## "Why didn't my setting apply?"

| You see | Likely reason |
|---|---|
| ``ignoring `approval_mode = "full-auto"` in …/.oxgraft/config.toml: workspace not trusted`` | add the repo to `trusted_workspaces` in your user config |
| `approval_mode = "auto-edit"` is in your config but edits still ask | `OXGRAFT_APPROVAL_MODE` or `--mode` overrides it, or an `ask` rule of yours matches later; check `oxgraft config` |
| `--allow-tool bash` still asks for `rm -rf build` | risk rails ask every time, whatever the rules (best-effort questions; the OS sandbox is what contains commands) |
| ``warning: unattended shell commands without an OS sandbox`` at start | `--yes`, `full-auto`, a `bash` allow rule or `allow_all` runs commands nobody reviews; use `--profile sandboxed`, or set `outer_sandbox = true` in a profile when a container confines the run |
| An allow rule never fires | a deny rule matches too, and deny wins; or a later rule matches the same thing |
| ``rule `bash cargo *`: example `cargo test` is listed under `match` but the pattern does not match it`` | a rule's `match` / `not_match` self-test failed; fix the pattern |
| Hooks or MCP servers from the repo don't run | the workspace isn't trusted |
| Your own hook or MCP server can't find a file in the repo | in an untrusted workspace it starts in a private empty directory; use `$OXGRAFT_WORKSPACE` (hooks), set `cwd = "workspace"` on it in your user config, or trust the workspace |
| ``MCP server `fs` not started: its argument `.` is a relative path`` | the same, for a server given `.`: use an absolute path, `cwd = "workspace"`, or trust the workspace |
| `verify_command = "auto"` does nothing | `auto` works only in trusted workspaces |
| ``not running `verify_command = "cargo test"` here: this workspace is not trusted`` | your own `verify_command` runs only in trusted workspaces; add the repo to `trusted_workspaces`, then `oxgraft trust` |
| ``--until is refused here: this workspace is not trusted`` | the same for `--until` |
| ``not starting language server(s) `rust` here`` · the model has no `diagnostics` tool | language servers start only in trusted workspaces |
| ``ignoring `max_turns` in …: workspace not trusted, and it may only lower the user's value`` | an untrusted workspace can tighten budgets, not raise them |
| ``ignoring `verify_gate` in …: workspace not trusted, and it may only make the user's check stricter, never turn it off`` | an untrusted workspace can tighten checks and lower costs, not loosen or raise them |
| `checkpoints = false` in the repo, yet checkpoints are taken | only your user config or a trusted workspace can turn them off |

## A typical setup

```toml
# ~/.config/oxgraft/config.toml
model = "anthropic/claude-opus-5-5"   # or: ollama/qwen3, openai/<model>, ...
subagent_model = "haiku"              # cheaper model for read-only helpers
trusted_workspaces = ["/home/me/code/my-repo"]

[[rules]]
tool = "bash"
resource = "cargo *"
decision = "allow"
match = ["cargo test", "cargo clippy --all-targets"]
```

```toml
# my-repo/.oxgraft/config.toml (applies once the repo is trusted)
verify_command = "cargo test -q"
instructions = "Run cargo fmt before finishing."

[[hooks]]
event = "post_tool"
tools = ["edit", "write"]
command = "cargo fmt --all"
```

The full list of keys, hooks and MCP options is in the
[usage reference](../usage.md#configure).

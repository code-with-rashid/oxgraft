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

An untrusted workspace's `max_turns`, `max_tokens` and `max_session_tokens`
may lower your values (or the defaults) but not raise them; a higher value
is ignored with a notice.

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

- they start in your home directory (or, if the workspace contains it, an
  empty directory in Oxgraft's data directory), and `PATH` loses relative
  entries and entries inside the workspace;
- an MCP server's `command` must be an absolute path or a program on that
  `PATH`, as for language servers;
- hooks get the workspace in `OXGRAFT_WORKSPACE`. A hook that works on the
  repository (a formatter) can `cd "$OXGRAFT_WORKSPACE"` itself, which runs
  whatever that tool picks up from the repository, so do it knowingly.

In a trusted workspace they start in the workspace, as before.
`verify_command` from your user config always runs in the workspace: its job
is to run the project's own checks, which run the project's code.

## "Why didn't my setting apply?"

| You see | Likely reason |
|---|---|
| ``ignoring `approval_mode = "full-auto"` in …/.oxgraft/config.toml: workspace not trusted`` | add the repo to `trusted_workspaces` in your user config |
| `approval_mode = "auto-edit"` is in your config but edits still ask | `OXGRAFT_APPROVAL_MODE` or `--mode` overrides it, or an `ask` rule of yours matches later; check `oxgraft config` |
| `--allow-tool bash` still asks for `rm -rf build` | risk rails ask every time, whatever the rules |
| An allow rule never fires | a deny rule matches too, and deny wins; or a later rule matches the same thing |
| ``rule `bash cargo *`: example `cargo test` is listed under `match` but the pattern does not match it`` | a rule's `match` / `not_match` self-test failed; fix the pattern |
| Hooks or MCP servers from the repo don't run | the workspace isn't trusted |
| Your own hook or MCP server can't find a file in the repo | in an untrusted workspace it starts in your home directory; use `$OXGRAFT_WORKSPACE` (hooks), or trust the workspace |
| `verify_command = "auto"` does nothing | `auto` works only in trusted workspaces |
| ``ignoring `max_turns` in …: workspace not trusted, and it may only lower the user's value`` | an untrusted workspace can tighten budgets, not raise them |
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

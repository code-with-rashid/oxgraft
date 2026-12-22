# Sessions, checkpoints and undo

Every run is a **session**: its history is saved as it goes, so it can be
resumed, forked, exported or undone, and a crash loses at most the turn in
flight.

Sessions live in `.oxgraft/sessions/` in the workspace. Oxgraft never writes
its files through a symlink there: if a repository ships `.oxgraft` or
`.oxgraft/sessions` as a link, the run still works but is not saved, and
Oxgraft says so (`refusing to write Oxgraft's files through … (a symbolic
link)`).

## Checkpoints

After every turn that could have changed files (any tool other than read,
search and planning tools), Oxgraft snapshots the **whole workspace** into a
private git repository in your data directory. It never touches your own
`.git`, your index or your branches, and it captures changes made by shell
commands too, not just by the edit tools.

```mermaid
gitGraph
    commit id: "0 start"
    commit id: "1 turn 2 (edit)"
    commit id: "2 turn 4 (bash: npm i)"
    commit id: "3 turn 5 (edit)"
    commit id: "4 pre-restore" type: HIGHLIGHT
```

Above: after turn 5 you run `oxgraft restore 1`. Oxgraft first saves the
current state as checkpoint 4, *pre-restore*, then puts the workspace back to
checkpoint 1. Changed your mind? `oxgraft restore 4` brings it all back.

```text
$ oxgraft checkpoints
checkpoints of session 20261129-145822-6eab (restore with: oxgraft restore N --session 20261129-145822-6eab):
    0  start      fc1abf75b4
    1  turn 2     eb533eadb4  1 file changed, 3 insertions(+), 1 deletion(-)
```

Where they live: `OXGRAFT_DATA_DIR`, else `~/.local/share/oxgraft`
(Linux), `~/Library/Application Support/oxgraft` (macOS) or
`%LOCALAPPDATA%\oxgraft` (Windows), under `checkpoints/`. Ignored files
(per `.gitignore`) are not captured or touched. Files inside a nested git
repository (a vendored clone, a `git init` in a subfolder) are captured like
any others; its `.git` is left alone. Files are stored byte for byte: the
repository's `.gitattributes` (line endings, filters) don't change what
`restore` writes back. Turn checkpoints off with `checkpoints = false` in
your user config or a trusted workspace's (an untrusted repository can't);
`run --ephemeral` takes none.

## Restore or undo?

| | `oxgraft restore N` | `oxgraft undo` |
|---|---|---|
| Scope | the whole workspace, back to checkpoint N | only files the edit/write tools changed |
| Catches shell changes (`npm i`, `sed -i`, generated files) | yes | no |
| Granularity | any turn | the whole session |
| Can itself be undone | yes (pre-restore checkpoint) | no |
| Needs git installed | yes | no |
| In chat | `/checkpoints`, `/restore N` | `/undo` |

`restore N --only-agent` (trial, GRAFT-0208; `/restore N --only-agent` in
chat) puts back only the paths the agent's turns changed after checkpoint N,
shell changes included, and leaves the paths only you changed (between
messages, or since the last checkpoint) as they are. A path you both changed
is a conflict: the restore lists it and changes nothing, unless you add
`--force`. Who changed what comes from the checkpoints: a checkpoint is taken
just before a turn's tools run (`pre-turn N`) and just after (`turn N`), and
only what changed in between can be the agent's. There, a path counts as the
agent's when its `edit` or `write` calls changed it, or when a shell command,
hook or other tool that can change any file ran in that turn (so an edit you
save while the agent's shell command runs counts as the agent's). A path that
changed while only file tools ran, and that none of them named, is a
conflict, and so is every path of a turn checkpoint recorded before this
tracking existed. A rename counts as a change to both names.

Use `restore` by default. `undo` exists for machines without git and for
sessions recorded with checkpoints off. It checks every record first and
refuses the whole undo, changing nothing, if the session was saved for
another workspace or a record leads outside this one.

Neither can undo effects **outside** the workspace: a pushed commit, an API
call, a database migration. That is what approvals are for.

## Resume, fork, export

```mermaid
flowchart LR
    s1["Session A<br/>msg 1 · 2 · 3 · 4 · 5 · 6"]
    s1 -- "run --resume A" --> s1b["Session A continues<br/>msg 1…6 · 7 · 8"]
    s1 -- "run --fork A@4" --> s2["Session B (new)<br/>msg 1…4 · 5' · 6'"]
    s1 -- "export A" --> md["A.md<br/>Markdown transcript"]
```

| Command | What it does |
|---|---|
| `oxgraft sessions` | list this workspace's sessions (`--json` for scripts) |
| `oxgraft run --resume last "…"` | continue the latest session with a new message |
| `oxgraft run --fork ID@N "…"` | new session from the first N messages of another; the original is untouched |
| `oxgraft export -o run.md` | the latest session as a readable transcript |
| `oxgraft diff` | everything the latest session changed, as a patch |
| `oxgraft prune --keep 20` | delete older sessions and their backups |
| `oxgraft run --ephemeral "…"` | save nothing: no session file, no checkpoints |
| `oxgraft run --worktree "…"` | run on a new branch in `.oxgraft/worktrees/`; your checkout stays untouched |

Sessions are JSON files in `.oxgraft/sessions/`. If a run was killed
mid-turn, the next resume repairs the history (closing tool calls that never
got a result) and says so. "Latest" and `last` mean the session saved most
recently, so resuming an older session makes it the latest; `sessions` lists
them in that order and `prune` keeps the most recently saved ones.
A session can be driven by one process at a time: while a run or chat has it
open, `.oxgraft/sessions/<id>.lock` names its process, and a second
`--resume` of the same session is refused (use `--fork` to continue in a
copy). A lock left by a process that died is taken over automatically.

A resumed or forked session keeps the restrictions it was started with:
`--mode`, `--plan`, `--deny-tool`, `--allow-tool` and an explicit `--profile`
(chat `/resume` too). New flags add to them: deny rules are combined and the
stricter mode wins. To loosen them, say so on the resume command (for example
`--mode suggest` to carry out a plan); Oxgraft prints a warning naming what
was widened. In an [untrusted](safety.md#trusted-workspaces) workspace,
where a session file may have been planted, only saved restrictions that
narrow are kept (deny rules, plan mode, a mode no wider than you would get
now); the rest is ignored with a notice.

## Long sessions: compaction

When a request uses more than 80% of the model's context window, Oxgraft asks
the model for a handover summary and replaces the history with the task plus
that summary. Nothing is edited in place: the history is append-only until
it is replaced as a whole. In chat, `/compact` does this on demand, with the
latest request in front (marked as possibly done already). If the provider
says a request is too large because of the newest tool output, the summary
request cuts each tool result short, so the run can go on from the summary.

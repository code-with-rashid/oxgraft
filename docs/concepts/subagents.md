# Subagents

The `task` tool lets the main agent hand a research question to a helper
with a fresh, empty context. The helper reads, searches and reports back; it
can't change anything. This keeps the main conversation short when a
question needs a lot of reading ("where is the session file format
defined, and who writes it?").

```mermaid
sequenceDiagram
    participant Main as Main agent
    participant Task as task tool
    participant Sub as Subagent (read-only)
    participant WS as Workspace
    Main->>Task: task(prompt, agent = reviewer)
    Task->>Sub: new session: instructions + prompt
    loop its own turns
        Sub->>WS: read · ls · glob · grep · map · skill
        WS-->>Sub: results
    end
    Sub-->>Task: final report
    Task-->>Main: report as the tool result
    Note over Main,Sub: tokens count toward the main run<br/>and the subagent's history is discarded
```

| | Main agent | Subagent |
|---|---|---|
| Tools | all | read, ls, glob, grep, map, skill (or fewer) |
| Can edit or run commands | with approval | never |
| Can start subagents | yes | no (one level only) |
| Model | `model` | `subagent_model` if set, else the same |
| Hooks, checkpoints, `@mentions` | yes | no |
| Shows in `oxgraft sessions` | yes | no |

Because subagents are read-only, their work never needs approval or undo.
The exception is opt-in: [writing subagents](#writing-subagents-in-a-worktree-trial)
work in their own git worktree.

## Named subagents

Give recurring helpers a name, a description the model can choose by, and
their own instructions. Put `<name>.md` in `.agents/agents/` or
`.claude/agents/` (the Claude Code format works), in the repository or in
your home directory:

```markdown
---
description: Reviews a diff for correctness bugs and missing tests
tools: [read, grep, glob]
---
You are a careful reviewer. For each problem give file:line, what goes wrong,
and the smallest fix. Say "no problems found" if there are none.
```

- `tools` can only **narrow** the read-only set; write tools listed there are
  dropped (a writing subagent may use the ones listed). Claude Code's names
  (`Read`, `Grep`, `Edit`, `Bash`, …) work. An empty `tools:` (or `null`)
  means every tool, as in Claude Code; a list in which nothing is a subagent
  tool gives none. OpenCode's map form (`write: false` lines under `tools:`,
  or a flow map such as `tools: {write: false, bash: false}`) turns the
  tools set to `false` off and keeps the rest; a value other than `true` or
  `false` turns that tool off, with a warning. Only a top-level `tools:` key
  counts, quoted (`"tools":`) or not. A block list may sit at the key's own
  indent (`tools:` then `- Read` lines), and comment lines inside a block
  are ignored; a block that mixes `- name` and `name: value` lines, or holds
  no valid entry, and a value that can't be read as a list or map (an
  unclosed bracket, a nested list, a `|` block, a key given twice) give the
  agent no tools, with a warning.
- A repository's agents load only in [trusted](safety.md#trusted-workspaces)
  workspaces; your home directory's always load.
- In chat, `/agents` lists what loaded; `oxgraft doctor` says when a repo's
  agents were skipped because it isn't trusted.

## Writing subagents in a worktree (trial)

With `writing_subagents = true` (user config, or a
[trusted](safety.md#trusted-workspaces) workspace's `.oxgraft/config.toml`;
off by default) and a profile whose shell commands run in an OS sandbox
(`--profile sandboxed`, or any profile with `sandbox = "workspace_write"`),
`task` takes `isolation: "worktree"`. That subagent may also `edit`, `write`
and run `bash`, but in a separate git worktree, so nothing it does touches
your checkout until you say so. The idea comes from Claude Code's
`isolation: worktree` subagents.

The OS sandbox is required: file tools can be kept inside the worktree by
path, but a shell command can `cd ..`, use absolute paths or run
`git config`, and only an OS sandbox whose writable root is the worktree stops
that. Without one (the default profile has `sandbox = "none"`; Windows has no
OS sandbox), writing subagents are refused with a warning at start, and
`task` stays read-only. A sandbox that makes another path holding (or inside)
your workspace writable is refused too.

```mermaid
sequenceDiagram
    participant Main as Main agent
    participant Task as task tool
    participant WT as .oxgraft/worktrees/ID
    participant Sub as Writing subagent
    participant You as You (approval prompt)
    Main->>Task: task(prompt, isolation = worktree)
    Task->>WT: git worktree add (HEAD + your uncommitted changes, committed as its base)
    loop its own turns
        Sub->>You: edit · write · bash that need approval
        You-->>Sub: yes / no
        Sub->>WT: changes land here only
    end
    Task->>WT: commit its work on branch oxgraft/ID
    Task-->>Main: report + files changed (+/-), path, branch, id
    Note over Main,WT: nothing is applied to the workspace
```

- **Where it works:** a new worktree of your HEAD at `.oxgraft/worktrees/<id>`
  on branch `oxgraft/<id>`, with your uncommitted changes copied in (tracked
  changes as a patch, untracked files copied) and committed as its base, so
  its diff holds only its own work. It is refused, and nothing runs, outside a
  git repository, before the first commit, or when your changes can't be
  copied faithfully (an untracked symlink, over 2,000 untracked files or
  64 MiB). When your workspace is a subdirectory of the repository, the
  subagent works in that same subdirectory of its worktree.
- **What it may do:** `read`, `ls`, `glob`, `grep`, `map`, `skill`, `edit`,
  `write`, `bash` (foreground only), within its agent file's `tools` if it
  has one. It can't start subagents, use MCP or custom tools, or save memory
  notes. File tools are confined to the worktree; commands run there, in the
  OS sandbox with the worktree as its only writable root. A command still
  running at its timeout is killed (never moved to the background), and
  anything a command left running is stopped when it ends, so nothing writes
  to the worktree after the subagent has finished.
- **Approvals:** the same approval mode, rules, risk rails and hooks as the
  main agent, and every prompt comes to you. A warning names the worktree
  first, so you know the paths in the prompts are there. When no one answers
  prompts (`--yes`, CI), anything that would ask is declined; only what your
  mode allows outright (`--mode auto-edit` for edits) runs.
- **Afterwards:** the `task` result lists the files changed with added and
  removed lines, and the worktree's path, branch and id. A worktree with no
  changes is removed. Others stay until you decide:

```sh
oxgraft worktree list            # kept worktrees and what changed in each
oxgraft worktree apply ID        # apply its diff to your workspace (checked first: all or nothing), then remove it
oxgraft worktree discard ID      # remove it and its branch
```

`apply` also refuses, applying nothing and keeping the worktree and its
branch, when the subagent changed files outside your workspace (elsewhere in
the repository, from a subdirectory workspace); it names those paths, so you
can merge the branch with git from the repository root or discard it.

If `apply` reports that the changes don't apply cleanly (you changed the same
lines since), nothing is changed and the worktree stays: review its last
commits with `git log -p oxgraft/ID` (the first one, "uncommitted changes from
the workspace", is your own work it started from), resolve by hand, then
`discard` it. The main agent can read the worktree's files but can't apply
them for you.

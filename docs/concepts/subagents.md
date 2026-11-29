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
  dropped.
- A repository's agents load only in [trusted](safety.md#trusted-workspaces)
  workspaces; your home directory's always load.
- In chat, `/agents` lists what loaded; `oxgraft doctor` says when a repo's
  agents were skipped because it isn't trusted.

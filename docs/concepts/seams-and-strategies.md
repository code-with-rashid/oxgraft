# Seams, strategies and profiles

Coding harnesses disagree about a handful of design questions: how should
the model describe an edit? Who approves a command? Should shell commands
run in a sandbox? Oxgraft turns each of those questions into a **seam** (a
Rust trait) and each harness's answer into a **strategy**. A **profile**
picks one strategy per seam.

```mermaid
flowchart LR
    subgraph donors["Donor harnesses"]
        aider["Aider"]
        codex["Codex"]
        opencode["OpenCode"]
        crush["Crush"]
    end
    subgraph seams["Seams → strategies"]
        direction TB
        ef["<b>edit_format</b><br/>whole_file · search_replace<br/>search_replace_tolerant · apply_patch · hashline"]
        ap["<b>approval</b><br/>ordered_rules · inert_reads · git_history_rails · allow_all"]
        sb["<b>sandbox</b><br/>none · workspace_write"]
        cx["<b>context</b><br/>pinned_then_in_order"]
    end
    aider -. "SEARCH/REPLACE" .-> ef
    codex -. "apply_patch" .-> ef
    codex -. "workspace-write" .-> sb
    opencode -. "ordered rules" .-> ap
    crush -. "inert reads" .-> ap
    seams --> profile["<b>profile</b><br/>e.g. default.toml"] --> run(["a run"])
```

Ideas are learned from behaviour and public docs (clean room) unless the
donor's license allows adapting code; every strategy records its donor,
license and graft record, and `oxgraft strategies` prints them.

## Strategies

| Seam | Strategy | Learned from | Graft |
|---|---|---|---|
| edit_format | `whole_file` | Oxgraft (the baseline) | |
| edit_format | `search_replace` | Aider | GRAFT-0001 |
| edit_format | `search_replace_tolerant` | Aider | GRAFT-0015 |
| edit_format | `apply_patch` | Codex | GRAFT-0024 |
| edit_format | `hashline` | oh-my-pi | GRAFT-0172 |
| approval | `ordered_rules` | OpenCode | GRAFT-0002 |
| approval | `inert_reads` | Crush | GRAFT-0047 |
| approval | `git_history_rails` | Mistral Vibe | GRAFT-0215 |
| approval | `allow_all` | Oxgraft | |
| sandbox | `none` | Oxgraft | |
| sandbox | `workspace_write` | Codex | GRAFT-0025 |
| context | `pinned_then_in_order` | Oxgraft | |
| context | `prune_old_tool_output` | OpenCode | GRAFT-0111 |
| context | `trace_compaction` | Forge Code | GRAFT-0159 |
| context | `summary_with_trace_fallback` | Forge Code | GRAFT-0159 |

Before each request the agent loop asks the `context` strategy which older
tool results to keep once the request nears the context window (ADR 0008).
`pinned_then_in_order` keeps them all, so compaction is the only context
management in the default profile; `prune_old_tool_output` sends the oldest
large ones as short stubs first.

A context strategy may also compact without a model call (ADR 0012):
`trace_compaction` replaces the oldest ~20% of the history with a trace of
what was said, read, changed and run, and keeps the rest unchanged;
`summary_with_trace_fallback` asks the model for a summary as usual and uses
such a trace only when the summary fails.

A sandbox's confinement can also carry a host allowlist (ADR 0013): with
`sandbox_network` set, `workspace_write` commands keep their empty network but
may reach the listed hosts over HTTP(S) through Oxgraft's proxy (GRAFT-0174).

## Profiles

| Profile | edit_format | approval | sandbox | When to use it |
|---|---|---|---|---|
| `default` | search_replace | ordered_rules | none | everyday use |
| `tolerant` | search_replace_tolerant | ordered_rules | none | models that mangle whitespace |
| `codex-like` | apply_patch | ordered_rules | none | GPT-5 / Codex-family models |
| `hashline` | hashline | ordered_rules | none | edits by line number and snapshot tag; never shown lines are refused (trial) |
| `fewer-prompts` | search_replace | inert_reads | none | `ls`, `cat`, `grep`… run without asking |
| `git-rails` | search_replace | git_history_rails | none | force pushes, remote deletes and hook skips always ask (trial) |
| `lean-context` | search_replace | ordered_rules | none | long sessions: old tool output pruned before compaction |
| `trace-compaction` | search_replace | ordered_rules | none | long sessions: compaction without a model call (trial) |
| `summary-fallback` | search_replace | ordered_rules | none | a failed compaction summary falls back to a trace (trial) |
| `sandboxed` | search_replace | ordered_rules | workspace_write | unattended runs on Linux / macOS (recommended for autonomous work) |
| `ci` | search_replace | allow_all | none | inside a disposable container (declares it: `outer_sandbox = true`) |
| `minimal` | search_replace | ordered_rules | none | evaluation floor: short prompt, `bash` only, turn meter (GRAFT-0199) |
| `baseline` | whole_file | ordered_rules | none | the floor every graft is measured against |

`profile = "auto"` (the default) picks `codex-like` for GPT-5, Codex, o3 and
o4 models and `default` for everything else. Pass `--profile <name>` or a
path to your own `.toml`; `oxgraft profile profiles/default.toml` shows what
a file selects.

## How an idea gets in

```mermaid
flowchart LR
    watch["<b>Watch</b><br/>pnpm watch: new upstream<br/>releases since last review"] --> review["<b>Review</b><br/>learning/harnesses/&lt;id&gt;.md<br/>strengths, limits, ideas"]
    review --> graft["<b>Graft record</b><br/>observation, hypothesis,<br/>license policy"]
    graft --> spec["<b>Spec + tests</b><br/>acceptance criteria<br/>cited by tests"]
    spec --> strat["<b>Strategy or feature</b><br/>with provenance"]
    strat --> eval{"<b>Evaluate</b><br/>vs default and baseline"}
    eval -- "beats default" --> promote["promote in<br/>profiles/default.toml"]
    eval -- "mixed" --> trial["keep as trial<br/>(opt-in profile)"]
    eval -- "worse" --> reject["reject, keep the record<br/>so it isn't re-proposed"]
```

Every iteration is logged in
[learning/iterations.md](../../learning/iterations.md). The
[capability matrix](../../learning/capability-matrix.md) compares Oxgraft with
each watched harness, seam by seam. No graft has been through the evaluation
step yet: all are `trial` until the agentic-arena comparison runs.

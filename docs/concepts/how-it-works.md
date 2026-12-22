# How Oxgraft works

Oxgraft runs a loop: it sends your task to a model, the model asks for tools,
Oxgraft checks and runs them, sends the results back, and repeats until the
model gives a final answer that passes every check you asked for.

```mermaid
flowchart TD
    you(["You: a task"]) --> prompt["Build the request<br/>system prompt, instructions,<br/>tools, history"]
    prompt --> model{{"Model"}}
    model -- "tool calls" --> check["Check each call<br/>rules, risk rails,<br/>approval"]
    check -- "allowed" --> run["Run the tool<br/>inside the workspace"]
    check -- "ask" --> ask(["You: y / n / always"])
    ask --> run
    check -- "denied" --> results
    run --> results["Results go back<br/>to the model"]
    results --> snap[("Checkpoint<br/>after changing turns")]
    snap --> prompt
    model -- "final answer" --> finish{"Finish checks<br/>checklist, schema,<br/>--until, stop hooks"}
    finish -- "fail: feedback" --> prompt
    finish -- "pass" --> done(["Answer + change summary"])
```

Every arrow above is also an event in the [JSONL stream](../headless.md), so
scripts see exactly what a person sees in the terminal.

## One run, step by step

```mermaid
sequenceDiagram
    autonumber
    actor You
    participant CLI as oxgraft (CLI)
    participant Core as Agent loop (core)
    participant Model
    participant Tools
    You->>CLI: oxgraft run "fix the failing test"
    CLI->>CLI: resolve config, profile, trust
    CLI->>Core: task + toolkit + approver
    Core->>Core: start checkpoint, user_prompt hook
    loop each turn (up to max_turns)
        Core->>Model: system prompt + history + tool specs
        Model-->>Core: text (streamed) + tool calls
        Core->>Core: loop guard, pre_tool hook, approval
        Core->>Tools: run allowed calls
        Tools-->>Core: results
        Core->>Core: verify_command after edits, checkpoint
    end
    Model-->>Core: final answer
    Core->>Core: --until check, stop hooks
    Core-->>CLI: session_finished
    CLI-->>You: answer, files changed, how to undo
```

1. **Configuration.** The CLI merges defaults, your user config, the
   workspace config (only the parts allowed for its trust level), environment
   variables and flags. See [Configuration](configuration.md).
2. **System prompt.** Base instructions, the environment (workspace, OS,
   date), a short git summary, and the project's instruction files
   (`AGENTS.md`, `CLAUDE.md`, `GEMINI.md`, `.github/copilot-instructions.md`,
   then `AGENTS.local.md` / `CLAUDE.local.md`).
3. **`@mentions`** in your task attach workspace files, unless a rule denies
   reading them.
4. **Turns.** Each turn is one model request. Replies stream as they are
   written. Provider errors are retried with backoff (6 attempts, honouring
   `retry-after`), including a stream cut off mid-reply; a stream that
   stalls is retried once.
5. **Tool calls** pass through the [safety pipeline](safety.md) one by one.
   A call that names an unknown tool or has broken JSON is sent back to the
   model privately (up to twice) instead of polluting the history.
6. **After a turn that changed something**, `verify_command` runs (if set,
   and only in a trusted workspace) and a [checkpoint](sessions-and-undo.md)
   is taken.
7. **A final answer** must pass the finish checks: `--output-schema`,
   `--until "<command>"` (refused in an untrusted workspace) and `stop` hooks. A failure goes back to the model
   as feedback, up to 3 times each.

### Pre-finish checklist (trial)

With `finish_checklist = true`, the first time the model says it is done in a
run that changed files, Oxgraft sends it one short checklist before accepting
the answer, and lets it carry on:

- **Tests**: did you run the tests or build that cover the change? (When
  `verify_command` or `--until` is set, the list says that command runs
  automatically instead, so the model isn't asked twice.)
- **Leftovers**: debug output, temporary files, commented-out code, new TODOs.
- **Scope**: does the diff do what was asked, and only that?

It is sent at most once per message you send, so the model's next answer is
accepted as it is (after the `--output-schema`, `--until`, rubric and `stop`
hook checks, which come after it). It is never sent when nothing changed
(reads and read-only commands don't count), in plan mode, or when fewer than
two turns are left (one to check, one to answer), after Ctrl-C, or when the
`max_session_tokens` budget can't cover another request: then the answer is
accepted as it is. If you press Ctrl-C (or the budget or turn limit runs out)
after the checklist was sent but before the model made any tool call (a
check that only reads, or a failing test run, may show the answer wrong), the
run still ends done with its earlier answer, unless `--output-schema`, `--until`,
a rubric or a `stop` hook would have judged that answer. Each one is a
`finish_checklist` event in `--json`.

To use your own list, give a file instead: `finish_checklist =
"checklist.md"` (at most 4 KiB, sent as written; relative to the config file's
directory, or to the workspace root in `.oxgraft/config.toml`). A workspace
config's file is read only when the workspace is trusted; otherwise Oxgraft
warns and sends the built-in list. The idea comes from SWE-agent's review on
submit (GRAFT-0179); it is off by default until an evaluation shows it helps.

## Guards that keep long runs sane

| Guard | What it does | Limit |
|---|---|---|
| Max turns | stops the run | `max_turns`, default 50 |
| Token budget | stops the run | `max_session_tokens` |
| Calls per turn | extra calls fail | 32 |
| Loop guard | blocks a repeated identical call | 4th in a row |
| Mistake breaker | nudges, then stops | 6 / 12 consecutive errors |
| Stale results (trial) | warns, then stops, when tool results keep repeating ones already seen | `stale_results_stop`, off by default |
| Read before edit | refuses edits to files the model hasn't read, or that changed since | always |
| Compaction | replaces history with a handover summary | 80% of `context_window` |
| Ctrl-C | interrupts the turn and any running command; twice quits | always |

A stopped run exits with code `3`, so scripts can tell "gave up" from "failed".

With `stale_results_stop = N`, a model that varies its calls without learning
anything (re-reading the same lines with shifted ranges, near-identical
searches, the same tests with another filter) is caught by its results: once
two thirds of `N` results in a row repeat results the same tool already
returned this run, it is told to change approach; at `N`, a turn later at the
earliest, the run stops. A new result, a file change or a compaction starts
the count over; failed calls, `bash_output` and `todo` don't count. The idea
comes from DeepCode's evidence ledger (GRAFT-0192).

### Turn meter (trial)

With `turn_meter = true`, the model sees its own resource use: after the
tool results of each turn the harness appends one line,

```
[meter] turn 12 of 50 | context 48,210 / 200,000 tokens (24%) | total in 512,004 (cached 431,877) out 9,310 | budget 521,314 / 2,000,000 tokens (26%) | $1.42 | 6.3 min elapsed
```

The window share appears when `context_window` is set, the budget with
`max_session_tokens`, the cost with `price`. The line goes into the new
message only, never into the system prompt or an earlier message, so the
prompt cache is not disturbed; one fixed sentence in the system prompt says
the line exists. Subagents don't get it. The idea comes from Freehand's
status line (GRAFT-0197).

### Wrap-up when a limit stops the run (trial)

With `wrap_up_on_limit = true`, a run stopped by `max_turns` or
`max_session_tokens` gets one more request asking the model for a short
wrap-up: what it finished, what is left, the state of the work (files
half-edited, tests not run) and what it did not verify. That answer becomes
the run's final message (and what `--output-last-message` saves); the run
still exits `3` with the limit as its reason. No tool runs during the
wrap-up: a reply that calls one, fails or is blank is dropped with a warning.

To leave room for it, the token budget stops the run a turn earlier than it
otherwise would: a turn starts only if the budget covers it and the wrap-up
after it (each estimated from the last request's size plus the instruction).
The wrap-up is skipped, with a warning, when the budget can't cover it
anyway; it is never sent after Ctrl-C, to subagents (the parent model gets a
stopped subagent's partial report and can act on it), or when a pre-finish
checklist answer stands. It is a `wrap_up` event in `--json`, followed by the
answer's `message`. The idea comes from DeepCode's budget wrap-up
(GRAFT-0191); it is off by default until an evaluation shows it helps.

## How the code is organised

```mermaid
flowchart TB
    cli["<b>oxgraft-cli</b><br/>the binary: config, trust,<br/>approvals UI, chat, wiring"]
    core["<b>oxgraft-core</b><br/>agent loop, sessions,<br/>checkpoints, hooks, prompt"]
    seams["<b>oxgraft-seams</b><br/>traits: Provider, Tool,<br/>EditFormat, Approval, Sandbox"]
    strategies["<b>oxgraft-strategies</b><br/>interchangeable answers<br/>to each seam"]
    providers["<b>oxgraft-providers</b><br/>Anthropic, OpenAI-compatible,<br/>mock"]
    tools["<b>oxgraft-tools</b><br/>read, edit, bash, grep, map,<br/>MCP, skills, OS sandbox"]
    protocol["<b>oxgraft-protocol</b><br/>versioned JSONL events"]
    cli --> core & strategies & providers & tools & protocol
    core --> seams & protocol
    strategies --> seams
    providers --> seams
    tools --> seams
```

The rule that shapes everything: **core never depends on strategies,
providers or tools**. It only knows the seams; the CLI injects the
implementations. That is what lets a profile swap the edit format or the
approval policy without touching the loop. See
[Seams and strategies](seams-and-strategies.md).

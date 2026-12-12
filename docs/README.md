# Oxgraft documentation

Oxgraft is a coding agent for your terminal. You give it a task; it reads
your code, proposes edits and commands, asks before anything risky, and
checkpoints every change so you can roll back.

![One Oxgraft run: your task goes to the model, tool calls pass through the safety checks, results come back, and every changing turn is checkpointed](images/overview.svg)

## Where to start

**Start**

- [Getting started](getting-started.md): install, pick a model, first task, undo.
- [Try it without a key](try-without-a-key.md): a scripted model, so you can
  see the whole loop (approvals, checkpoints, events) offline.

**Concepts**, each with a diagram

- [How it works](concepts/how-it-works.md): the agent loop, one run step by
  step, the guards, and how the code is organised.
- [Safety model](concepts/safety.md): the layers, how one tool call is
  decided, approval modes, trusted workspaces, the OS sandbox.
- [Sessions, checkpoints and undo](concepts/sessions-and-undo.md): restore vs
  undo, resume, fork, compaction.
- [Configuration](concepts/configuration.md): the five layers, what trust
  changes, and "why didn't my setting apply?".
- [Subagents](concepts/subagents.md): read-only helpers, named agents.
- [Seams, strategies and profiles](concepts/seams-and-strategies.md): what
  each profile changes and which harness each idea came from.

**Reference**

- [Usage](usage.md): every command, flag and config key.
- [Headless runs](headless.md): `--json` events, exit codes, scripting recipes.
- [Evaluating profiles](evaluation.md): the eval tasks, `scripts/eval.mjs`,
  and how results reach a graft record.
- [Architecture decisions](adr/): why the code is shaped the way it is.

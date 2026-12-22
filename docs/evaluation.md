# Evaluating profiles

A graft moves from `trial` to `evaluated` only with numbers. `scripts/eval.mjs`
produces them: it runs the same small, real tasks with several profiles and
one model, checks each result with a script, and prints a table that pastes
into the graft record's **Evaluation** section.

```mermaid
flowchart LR
    T["evals/tasks/ID/"] --> C["copy setup/ to a fresh temp workspace"]
    C --> R["oxgraft run --json --yes --profile P --model M"]
    R --> E[parse JSONL: turns, tokens, tool calls, failed edits, compactions]
    R --> K[run check in the workspace]
    E --> S[table per profile]
    K --> S
```

## Run it

Build the binary, then pick profiles and a model:

```sh
cargo build -p oxgraft
node scripts/eval.mjs --profiles baseline,default,tolerant --model sonnet --repeat 3 --json results.json
```

| Option | Meaning |
|---|---|
| `--profiles a,b` | names from `profiles/` or paths to `.toml` files |
| `--model M` | any `--model` value Oxgraft accepts, or `mock` (below) |
| `--tasks a,b` | only these tasks (default: all of `evals/tasks/`) |
| `--repeat N` | runs per task and profile; use 3 or more for evidence |
| `--graft P` | label P's row "with this graft" and default's "default (before)", as the graft template expects |
| `--bin PATH` | the `oxgraft` binary (default `target/debug/oxgraft`, honouring `CARGO_TARGET_DIR`) |
| `--json FILE` | every run and the summary, for later analysis |
| `--keep` | keep each run's workspace, `events.jsonl`, stderr and check output |
| `--require-pass` | exit 1 unless every check passed |

Exit codes: `0` done, `1` a check failed under `--require-pass`, `2` usage or
setup error (unknown profile, missing binary), `3` **blocked**: the model's
provider needs a key (for example `ANTHROPIC_API_KEY`) and none is set.
Blocked is not a failure: nothing was measured.

Each run gets its own temporary home, config and data directory, so your user
config, global instructions and skills don't leak in. Provider keys and base
URLs come from the environment as usual. `OXGRAFT_*` settings other than model,
profile, max turns, approval mode and data dir pass through and are listed in
the JSON (`passthrough_env`); set `OXGRAFT_CONTEXT_WINDOW` to make compaction
matter on the long-context task with a large-context model.

## What it prints

```
| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | 8 × 3 | 19/24 (79%) | 41.2k (in 39.0k / out 2.2k) | 38.1 s | 6.2 turns, 9.1 tool calls, 7 failed edits, 9 tool errors, 0 compactions |
```

(The numbers above are an illustration, not a result.) Tokens and wall time
are means per run. Below the summary come a per-task table, every failure
with the check's last line, and the exact command. Paste all of it into the
graft record.

## The tasks

Each task is a directory in `evals/tasks/`:

| File | Purpose |
|---|---|
| `task.md` | the prompt, sent on stdin |
| `setup/` | copied into a fresh workspace, committed to a new git repo |
| `check` | POSIX `sh` script run in the workspace afterwards; exit 0 = pass. `EVAL_TASK_DIR` points at the task, so it can compare against `setup/` |
| `meta.toml` | `title`, `tags`, `timeout_secs`, `max_turns` (flat keys only); optional `mock_profiles = ["hashline"]` when `mock.json` is written in one profile's edit format, so mock runs use only those profiles (real-model runs use all) |
| `mock.json` | optional `mock:` script that solves the task, for the smoke test |
| `mock.<profile>.json` | optional: the script that profile replays instead of `mock.json` (e.g. `mock.minimal.json`, a bash-only solution for the `minimal` profile's tool allowlist), so the other profiles keep their coverage; it also runs where `mock_profiles` leaves that profile out |

| Task | Tags | What it exercises |
|---|---|---|
| `edit-large-file` | edit, large-file | one line in a 2,700-line file full of look-alike functions |
| `edit-whitespace-traps` | edit, whitespace | a Makefile tab, trailing spaces, a block that differs only in indentation |
| `edit-mixed-line-endings` | edit, line-endings | one CRLF line in a file that mixes CRLF and LF |
| `edit-repeated-blocks` | edit, look-alike | two lines of one entry among eight near-identical YAML blocks (mock: `hashline` only) |
| `edit-multi-hunk` | edit, multi-hunk | insert, replace, delete and append in one module (mock: `hashline` only, two chained line edits) |
| `edit-typographic-text` | edit, unicode, typographic | one line each in a Markdown guide and a Python strings module full of curly quotes, en/em dashes and no-break spaces, edited with ASCII text |
| `rename-across-files` | edit, multi-file | rename a function in four files, but not its longer look-alike |
| `fix-test-python` | fix-test, shell | a failing `unittest`; held-out cases stop special-casing |
| `fix-test-node` | fix-test, shell | a failing `node --test`; held-out cases too |
| `long-context-owners` | long-context | decisions spread over six ~48 KB transcripts, some overridden later |
| `shell-output-fingerprint` | shell, edit | copy a command's exact output into a file |

Checks need only `sh`, `python3` and `node`. Fixtures are stored byte for byte
(`.gitattributes` marks `evals/tasks/**` as `-text`). To add a task, copy one
of these, make its check fail on the untouched `setup/` and pass on a correct
solution, and add a `mock.json` that solves it.

## The smoke test

`pnpm eval:smoke` builds the debug binary and runs every task's `mock.json`
with the `default`, `baseline`, `tolerant`, `hashline` and `minimal` profiles. A
mock that calls a tool a profile's `tools` list leaves out (GRAFT-0199) is
skipped for that profile, as a mock written for another edit format is. It proves the runner
works, not that any profile is better: it asserts that every check passes,
that each check fails on the untouched setup, and that the turns and tool
calls seen in the JSONL match the script. It takes about 5 to 12 seconds, runs
in `pnpm check` and in CI on Linux, and is skipped on Windows.

## Recording a result

Follow the [`run-evals` skill](../.agents/skills/run-evals/SKILL.md): run
with a real model and `--repeat 3` or more, paste the output into the graft's
Evaluation table, and set `status: evaluated`. Only a maintainer sets
`adopted`.

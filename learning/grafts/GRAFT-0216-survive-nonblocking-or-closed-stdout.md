---
id: GRAFT-0216
title: Headless output survives a nonblocking or closed stdout instead of panicking
kind: avoid
status: proposed
seam: cli
donor: codex
donor_version: "rust-v0.176.0-alpha.36"
license: Apache-2.0
origin: clean-room
strategy: ""
opened: 2026-12-10
decided: ""
---

## Observation

Codex fixed `codex exec` failing "after writing only part of a line" when it
inherits a **nonblocking** stdout whose pipe is full: it now waits for stdout
or stderr to become writable and resumes at the unwritten byte, keeping the
inherited nonblocking flag, and a blocked write stays interruptible by Ctrl+C.
The regression test sends one message larger than the pipe capacity and checks
that it arrives intact exactly once on JSON stdout and on stderr
([#66219](https://github.com/openai/codex/commit/5771018022bea56d50ba58ca514c206c0a21bf25),
first in `rust-v0.176.0-alpha.36`). Only the commit message was needed; no code
is taken (origin `clean-room`, though the policy would allow adapting).

A parent process can hand a child a nonblocking pipe whenever the pipe's open
file description was made nonblocking on the parent's side: the flag lives on
the shared description, so the child inherits it. Event-loop runtimes commonly
set it on their pipe ends; which ones do in practice is not checked here.

**Verified in Oxgraft** (2026-12-10, the debug build in the main checkout, built 04:15 UTC that day; mock provider,
a 300 kB answer, Python harness in a temp workspace):

| stdout | exit | what the reader got | saved session |
|---|---|---|---|
| ordinary pipe, read after 2 s | 0 | all 9 JSONL lines (600 kB) | complete |
| same pipe with `O_NONBLOCK` set | **101** | 62 953 bytes, the last line cut mid-way; stderr: `failed printing to stdout: Resource temporarily unavailable (os error 11)` | **user message only; the answer is lost** |
| reader closed before the run | **101** | nothing; stderr: `failed printing to stdout: Broken pipe (os error 32)` | none |

The JSONL writers are `println!` (`crates/oxgraft-cli/src/main.rs`, e.g. the
`run --json` event sink), which panics on any write error.

## Why it matters

`oxgraft run --json` is the interface for CI, wrappers and other harnesses
(the planned npm package spawns the binary from Node). A panic there:

- cuts a JSONL line in half, so a consumer's parser fails on garbage rather
  than seeing a clean end of stream;
- exits 101, which no documented exit code means;
- unwinds before the session is saved, so the model's work (and its cost) is
  lost from `--resume`.

A reader that stops early (`oxgraft run --json … | head -1`) is ordinary
shell use and should end the run quietly, not with a panic message.

## Hypothesis

With output written through one writer that retries `WouldBlock` (wait until
writable, resume at the unwritten byte) and treats `BrokenPipe` as "the reader
is gone":

- the nonblocking case above exits 0 with all 9 lines intact, each exactly
  once (byte-for-byte equal to the blocking case apart from timestamps);
- the closed-reader case exits with a documented code (proposal: the same
  code as an interrupted run), prints at most one line on stderr, and saves the
  session with the answer;
- an interrupt (SIGINT/SIGTERM) still stops a run whose stdout is blocked
  (Oxgraft already handles termination on its own thread).

Reject if the writer adds measurable latency to ordinary runs (more than 5 %
wall time on the e2e suite) or if any line is duplicated or reordered.

## Implementation

Not started. A CLI-only change (no seam, no core change): an output sink in
`oxgraft-cli` used by every stdout/stderr write in headless paths, plus an e2e
test per row of the table above (`crates/oxgraft-cli/tests/e2e.rs`, Unix
only for the nonblocking case). Check the human-readable streaming path
(`render.rs`) too: it also uses `print!`.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

The harness used for the table: a Python script that opens a pipe, optionally
sets `O_NONBLOCK` on the write end, starts `oxgraft run --json --model
mock:<script> hi` with that end as stdout, sleeps 2 s, then reads.

## Decision

Open.

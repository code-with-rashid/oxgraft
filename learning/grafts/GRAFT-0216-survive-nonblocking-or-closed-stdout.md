---
id: GRAFT-0216
title: Headless output survives a nonblocking or closed stdout instead of panicking
kind: avoid
status: trial
seam: cli
donor: codex
donor_version: "rust-v0.176.0-alpha.36"
license: Apache-2.0
origin: clean-room
strategy: ""  # none: CLI output writer (crates/oxgraft-cli/src/stdout.rs), always on; no seam, no flag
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

Trial, iterations 892-893 (SPEC-0004 AC86-AC89). CLI only, no seam and no
strategy: `crates/oxgraft-cli/src/stdout.rs`, used by every stdout write of
`run` (the `--json` event sink, the `-q` answer) and by the human view's
streamed text in `render.rs` (so `chat` too). Clean-room: only the codex
commit message was read.

- **One writer.** Off a terminal it writes to a duplicate of the stdout
  descriptor (`as_fd().try_clone_to_owned()`, `as_handle()` on Windows;
  safe, no `unsafe`), unbuffered, so std's line buffer can't keep half a
  line after an error. On a terminal (Windows consoles need std's
  conversion) it goes through `std::io::stdout()` with the same loop. A
  mutex covers each write, so lines from different threads never mix.
- **`WouldBlock`**: wait 1 ms, doubling up to 20 ms, and resume at the first
  unwritten byte. No time limit: a nonblocking pipe behaves like a blocking
  one, which also waits for as long as the reader takes. The inherited
  `O_NONBLOCK` is not touched (clearing it would change the parent's pipe
  too, since the flag lives on the shared description). Polling for
  writability (`rustix::event::poll`) was possible but sleeping keeps the
  module std-only and portable; the pause only happens while the pipe is
  full, so ordinary runs make the same syscalls as before. SIGTERM/SIGHUP
  and a second Ctrl-C exit from their own threads and are not blocked by a
  waiting write (checked by hand: exit 143 at once).
- **Any other error** (`BrokenPipe`, `ENOSPC`, …) is kept and stops all
  later output; nothing panics. The run goes on to its end (the model may
  keep working: the session must hold the answer that was paid for) and is
  saved as usual; `--last-message` is still written. Then one stderr line
  ("oxgraft: stdout closed; output stopped and the run went on to its end
  (session <id>)"), written without panicking if stderr is gone too.
- **Exit code**: 141 (128 + SIGPIPE) for a closed reader of a run that ended
  done; 1 for another write error; a stopped (3) or failed (1) run keeps its
  code. The record proposed "the code of an interrupted run", but an
  interrupted run exits 3 (stopped) or 130 (second Ctrl-C), both of which
  say the run did not finish, while here it did; 141 is what a shell
  already reports for `yes | head -1`, so `set -o pipefail` scripts see the
  usual value. Open question for a maintainer (below).

**On by default, no flag, no profile (why).** AGENTS.md lets defaults
change only with evidence, and that rule is about strategies and
`profiles/default.toml`. This touches neither: it replaces a panic (exit
101, a cut line, a lost answer) with correct behaviour, and there is no
alternative behaviour to put behind a profile and compare.

Review fix (iteration 905, SPEC-0004 AC90): the failure is handed out once
(`stdout::take_failure`) and reported on stderr whichever way the command
ends. `chat` now says so when it ends ("… output stopped and the chat went on
(session <id>)") and exits 141/1 like `run` when it would have exited 0;
before, it dropped its output silently and exited 0. A `run` or `chat` that
fails after its output stopped prints "oxgraft: stdout closed; output
stopped" after its error and keeps the failure's code. Windows has no
SIGPIPE; 141 is used there too, for one value on every platform. Tests:
`chat_with_closed_stdout_reports_it_once_and_exits_141`,
`failed_run_with_closed_stdout_still_says_output_stopped` (e2e),
`a_failure_is_handed_out_once` (unit).

Not covered: other commands that print to stdout (`sessions`, `export`,
`diff`, `profile --json`, `doctor`, …) still use `println!` and still panic
on a closed pipe (exit 101), but they lose nothing; stderr writes
(`eprintln!`, `render::warn`) still panic if stderr is closed.

Tests: `closed_stdout_still_saves_the_answer` (e2e, all platforms),
`nonblocking_stdout_gets_every_line_whole` (e2e, Linux: `O_NONBLOCK` set on
the pipe with rustix, 300 kB answer, read after 1.5 s),
`partial_and_would_block_writes_resume_at_the_unwritten_byte`,
`other_errors_are_returned_not_retried` (unit). The record's Python harness
after the change:

| stdout | exit | what the reader got | saved session |
|---|---|---|---|
| ordinary pipe, read after 2 s | 0 | all 9 lines (600 660 bytes) | complete |
| same pipe with `O_NONBLOCK` set | 0 | all 9 lines (600 660 bytes) | complete |
| reader closed before the run | 141 | nothing; one stderr line naming the session | complete |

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

Open. Questions for a maintainer: is 141 the right exit code for a closed
reader (the alternative is 0, as the run itself succeeded, or the
interrupt-like 130)? Should the run instead stop at the next turn once
nobody reads its output, rather than going on to its end? Should the other
stdout commands (`sessions`, `export`, `diff`, …) move to the same writer?

---
id: GRAFT-0213
title: Input typed before an approval prompt appeared never answers it
kind: adopt
status: proposed
seam: approval
donor: codewhale
donor_version: "v0.10.5"
license: MIT
origin: clean-room
strategy: ""
opened: 2026-12-09
decided: ""
---

## Observation

Codewhale v0.10.5 makes Enter allow on its terminal approval bar, and
guards it: "An Enter that would allow is ignored, with a notice saying so,
for the first 750 ms after the bar comes to the front (again each time it
comes back after another prompt covered it) and right after another Enter
or typed characters, so a held, in-flight or pasted Enter does not approve;
the letter keys are not delayed. Set `[approval] default_selection = "deny"`
to make Enter refuse instead"
([CHANGELOG.md at v0.10.5](https://github.com/codewhale-hq/Codewhale/blob/v0.10.5/CHANGELOG.md), #5293).
The idea worth taking is not Enter-allows (Oxgraft's Enter already denies)
but the rule behind the guard: keystrokes that were already on their way
when the prompt appeared are not a decision about that prompt. Taken from
the changelog only, so `clean-room`.

Oxgraft at this commit (verified by reading, not reproduced):

- `TerminalApprover::ask` (`crates/oxgraft-cli/src/main.rs`) prints the
  prompt and calls `read_answer`, which is
  `std::io::stdin().lock().read_line(line)`. Nothing discards input that
  was typed while the model was working: neither the terminal's pending
  input queue (no `tcflush`) nor bytes already in std's shared `Stdin`
  buffer (left there by the chat loop's `read_line_lossy`, e.g. the 2nd+
  lines of a multi-line paste).
- `classify_answer` reads the first word: `y`, `yes`, `ok`, `okay`, `sure`,
  `go`, `proceed`, `fine`, `allow`, … mean **Yes**, and `always` means
  **Always** where offered.
- So a user who types their next message while the agent works ("ok now
  also update the README", "go through the tests next", "sure, and …"), or
  pastes a multi-line message whose later line starts with one of those
  words, approves the next prompt with it; the prompt is answered before
  it is read. SPEC-0004 AC51 already handles the piped-stdin form of this
  ("the next piped line is always the next message, never an answer to a
  prompt"); the terminal form is not covered.

## Why it matters

An approval prompt is the main safety control in the default profile. A
decision the user never saw (a risky command, a write outside the usual
files) can be taken by text meant as the next task. Type-ahead is normal in
a chat UI, and the words that most often start a follow-up ("ok", "sure",
"go") are exactly the yes-words.

## Hypothesis

With the change, on a terminal (Unix tty; Windows console):

- input typed or pasted before the prompt was printed (pending in the tty
  queue or already in the `Stdin` buffer) never answers it; it is either
  dropped with a one-line notice ("discarded N characters typed before this
  prompt") or kept as the next chat message, not interpreted;
- answers typed after the prompt appears work exactly as today
  (`approval_prompt` tests unchanged);
- optionally, a line that arrives within ~250 ms of the prompt is ignored
  with a notice and the prompt is asked again (covers keystrokes in flight).

Measured by a pty test (write `ok\n` to the pty while a scripted turn is
running, then trigger an approval: today the call runs; after, it is
asked). Reject if the flush also drops a legitimate answer typed after the
prompt in the pty test, or if no portable way exists to clear the pending
input without `unsafe` (`rustix::termios::tcflush` and the console API via
`windows-sys` wrappers are the candidates; `rustix` is already a dependency
of `oxgraft-tools` and `oxgraft-core`).

## Implementation

Proposed, not implemented. CLI only (`TerminalApprover`), no seam change:
before printing the prompt, drop what std's `Stdin` has already buffered
(needs care: `fill_buf` blocks when that buffer is empty, so the chat loop
may have to own its reader instead) and flush the tty input queue
(`TCIFLUSH`); fail safe: if either can't be done,
treat any line that arrives within the guard window as not an answer. A
SPEC-0004 criterion next to AC51.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

A pty-driven CLI test with the `mock:` provider; no model eval needed.

## Decision

Pending.

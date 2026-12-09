---
id: GRAFT-0213
title: Input typed before an approval prompt appeared never answers it
kind: adopt
status: trial
seam: approval
donor: codewhale
donor_version: "v0.10.5"
license: MIT
origin: clean-room
strategy: ""  # none: CLI approval UI (TerminalApprover type-ahead guard), on for a terminal; no seam, no flag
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

Trial, iteration 716 (SPEC-0004 AC82, AC83, AC84). CLI only, no seam and no
strategy: `TerminalApprover::prompt_and_read` in `crates/oxgraft-cli/src/main.rs`,
used by the tool-call prompt and the sandbox expansion prompt.

- **Window** (`TYPE_AHEAD_WINDOW`, 750 ms as in Codewhale): a line read less
  than 750 ms after the prompt was printed is not an answer. A notice names
  it ("ignored "…": it was typed before this prompt appeared. Answer
  again.") and the prompt is printed again, with a new window. This covers
  both stores of early input: what is still in the terminal's queue and
  what std's shared `Stdin` buffer already holds from the chat loop's
  reader (a multi-line paste), since both come back at once. So the chat
  loop did not have to own its reader, and nothing blocks on `fill_buf`.
- **Discard** (Unix): `rustix::termios::tcflush(stdin, IFlush)` before each
  prompt, safe, no `unsafe`; `rustix` was already in the tree through
  `oxgraft-core` and `oxgraft-tools`, the CLI only enables its `termios`
  feature (no new crate in `Cargo.lock`). It cannot reach std's buffer, so
  the window stays the guarantee. **Windows**: `FlushConsoleInputBuffer`
  is reachable only through `unsafe` (`windows-sys`), so nothing is
  discarded there and the window alone applies; a pasted block then costs
  one notice per line instead of being dropped silently. A failed
  `tcflush` is ignored for the same reason.
- **Piped answers** (`chat --approvals-from-stdin`) are not guarded
  (SPEC-0004 AC84, keeping AC51); `run` and `chat` use `TerminalApprover`
  on a terminal only, and there the guard is on.

The early lines are dropped, not kept as the next chat message: what
reaches a prompt was meant for the conversation, but re-queueing it would
need the chat loop to share a reader with the approver; the notice shows
the text so it can be sent again.

**On by default, no flag (why).** AGENTS.md lets defaults change only with
evidence, and that rule is about strategies and `profiles/default.toml`.
This touches neither: no seam is consulted, no profile differs, and the
change only refuses to take keystrokes the user typed before seeing the
prompt as a decision about it (fail closed on an approval). The cost is a
re-ask when someone answers within 750 ms of the prompt appearing. A
profile flag would leave the default terminal prompt open to the failure
it fixes while a trial ran, and there is no strategy to compare: the
evaluation below is about whether the guard ever drops a real answer.
Tests: `type_ahead_never_answers_an_approval_prompt`,
`piped_answers_are_not_guarded`. A pty-driven test is still to do (no pty
crate in the tree; not added for this).

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

A pty-driven CLI test with the `mock:` provider; no model eval needed. To
watch in the trial: how often the notice fires on a real answer (an answer
typed within 750 ms of the prompt).

## Decision

Pending.

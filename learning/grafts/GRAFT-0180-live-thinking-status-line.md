---
id: GRAFT-0180
title: Show a live thinking status line with elapsed time and how to interrupt
kind: adopt
status: trial
seam: session
donor: codex
donor_version: "rust-v0.174.0"
license: Apache-2.0
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

While a turn is in flight, Codex's terminal UI keeps one status line above the
composer that counts up and says how to stop it ("Working (12s • esc to
interrupt)"), redrawn in place and replaced as soon as output arrives
([openai/codex at rust-v0.174.0](https://github.com/openai/codex/tree/rust-v0.174.0), `codex-rs/tui`,
observed behaviour). Claude Code ("✻ Thinking… (12s · ↓ 1.2k tokens · esc to
interrupt)") and Gemini CLI show the same kind of line. Oxgraft had only a
static dim "… thinking" (GRAFT-0080) that never changed, so a long adaptive
thinking phase still looked stuck after a few seconds.

Clean-room: the donor allows adapting, but nothing here comes from its code;
only the visible behaviour was used, and the drawing is a few lines of our own.

## Why it matters

With adaptive thinking (or a slow local model) the first visible token can be
a minute away. A line that keeps counting shows the process is alive, and
saying "Ctrl-C to interrupt" tells a person how to stop it without killing the
terminal.

## Hypothesis

Fewer premature double Ctrl-C exits (which lose the in-flight turn) during long
thinking phases; no change to anything a script or the model sees.

## Implementation

A UI change in the CLI, not a strategy, and no seam or protocol change
(`turn_started` from GRAFT-0080 already marks the start of every model request).

- `crates/oxgraft-cli/src/indicator.rs`: `Status`, a pure state machine
  (`start`, `tick`, `clear`, `open_prompt`/`close_prompt`; times passed in) and
  one process-wide instance with a ticker thread. The line,
  `⠋ thinking… 12s · Ctrl-C to interrupt` (dim), is drawn on stderr from
  `turn_started` until the next event (text, tool call, approval, warning…),
  redrawn at most every 250 ms and only when its text changes, and erased
  (`\r` + erase line) under the same lock before anything else is printed. A
  retry notice restarts it, still counting from the turn's start.
- Approval prompts (`approve`, `approve_expansion`) hold `indicator::prompt()`:
  the line is erased and nothing is drawn until the answer is read. The Ctrl-C
  handler erases it before printing "interrupting…".
- Shown only when stdout and stderr are both terminals that take escape codes
  (Unix, or Windows Terminal), not with `--json`/`--quiet`, not with
  `TERM=dumb` (it can't erase a line), and not with `thinking_indicator = false`.
  `NO_COLOR` keeps the counter but drops the colour and the spinner (it then
  changes once a second).
- No token count: the provider seam's `stream` callback carries visible text
  only, so reasoning tokens aren't known until the reply ends. Adding a
  reasoning-progress callback would be a seam change (a new ADR); left as a
  follow-up, as are protocol events for headless consumers, who already get
  `turn_started` and `text_delta`.

### Why on by default

It replaces GRAFT-0080's line, which was already on by default on a terminal.
It changes nothing the model sees and writes nothing when either stream is not
a terminal or with `--json`, so scripts, CI and `--json` consumers see
byte-identical stdout and stderr (tested). `thinking_indicator = false` turns
it off. The trial status covers the open question of whether it measurably
reduces premature interrupts.

Tests: `indicator::tests` (SPEC-0004 AC42, AC43: terminal/config gating,
start/tick rate, clear before output, never during an approval prompt), e2e
`thinking_indicator_changes_no_output_off_a_terminal` (mock provider: stdout,
stderr text and `--json` events unchanged with the setting on or off; no erase
sequences when piped).

## Evaluation

Unit and end-to-end tests cover the behaviour. Checked by hand under a pseudo
terminal (`script`): the line is drawn on `turn_started` and erased before the
reply is printed. No comparative evaluation yet; the hypothesis (fewer
premature interrupts) needs interactive sessions, not agentic-arena tasks.

## Decision

Pending maintainer review.

## Review fix (iteration 333)

Every event erased the line and stopped it; only a retry notice restarted
it. With a context window set, the "elided N older tool outputs" warning
comes right after `turn_started` on every turn once outputs are elided, so
the line was gone for the whole request, when it matters most. The renderer
now keeps the request's start time until the model produces text or a tool
call (or the run ends) and redraws the line after any other output printed
meanwhile (SPEC-0004 AC44). In tests the shared line writes to a buffer
instead of stderr (`indicator::testing`). Test: render
`notices_before_the_reply_keep_the_thinking_line`.

## Review fix (iteration 334)

AC43 was tested only on the `Status` state machine, so dropping
`indicator::prompt()` from the terminal approver would have gone unnoticed.
The approver now reads answers through `read_answer`, which tests script;
main `approval_prompts_hold_the_thinking_line` runs `TerminalApprover::approve`
(with an edited command) and `approve_expansion` (with an invalid answer
first) on a drawn line and checks that it is erased before the prompt, held
off while every answer is read and released afterwards. Checked to fail with
either `prompt()` call removed.

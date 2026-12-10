---
id: GRAFT-0199
title: Add a minimal-scaffolding profile to measure what Oxgraft's defaults add
kind: adopt
status: trial
seam: session
donor: freehand
donor_version: "v0.1.4"
license: MIT
origin: clean-room
strategy: ""
opened: 2026-12-09
decided: ""
---

## Observation

Freehand runs a frontier model with a purely descriptive ~200-word system prompt
(no rules, no workflow), a single `bash` tool whose timeout the model sets per
call, and no automatic compaction
([README at v0.1.4](https://github.com/microsoft/FreeHand/blob/v0.1.4/README.md#the-idea),
[prompt.md](https://github.com/microsoft/FreeHand/blob/v0.1.4/src/freehand/prompt.md)).
The authors report that on five benchmarks this beats Codex, Claude Code, Gemini
CLI, OpenCode, Pi, DeepSeek Harness and mini-swe-agent in score and cost with
GPT-6-astra, Claude Opus 5.5 and Gemini 4 Carbon, and loses to first-party
harnesses with weaker models (GPT-6 Sol, Sonnet 5.5, DeepSeek V4.1 Flash)
([arXiv:2612.02442](https://arxiv.org/abs/2612.02442); authors' numbers, not
verified).

## Why it matters

Oxgraft adds scaffolding one graft at a time, each measured against `default`
and `baseline`. Both carry the full tool set and Oxgraft's system prompt, so
neither answers Freehand's question: does the scaffolding help the model at
all, and for which model tiers? `baseline` is a floor for edit format and
context strategy, not for prompt and tools. A minimal profile gives every graft
evaluation a second floor, and would show where Oxgraft's defaults should
differ by model tier (as GRAFT-0038 does for edit format).

## Hypothesis

Not a default candidate. Measured: on the recorded eval set, run `default`,
`baseline` and `minimal` with one frontier and one smaller model. Expected,
per Freehand's paper: `minimal` within 3 points of `default` on the frontier
model at lower tokens, and clearly below on the smaller one. If `minimal`
beats `default` on the frontier model by more than the run-to-run noise,
open grafts to trim the default prompt or tool set for that tier; if it
loses everywhere, record that Freehand's result does not reproduce on
Oxgraft's tasks and keep this record as evidence.

## Implementation

Iteration 415. A profile, `profiles/minimal.toml` (built in as `minimal`;
never the default, `profiles/default.toml` unchanged), plus three optional
profile fields. No seam changed, so no ADR: `Profile` lives in
`oxgraft-core` (not `oxgraft-seams`), core only parses the fields, and the
CLI copies them into `AgentConfig` as it does every other setting.

- `tools = [...]`: `AgentConfig::tool_allowlist`. The top-level model is
  offered only the tools named (built-in, custom, MCP, and core's own `task`,
  `tool_search`, `recall`, `remember`); a call to any other tool is
  re-queried as malformed and then fails as an unknown tool, so it never
  runs (fail closed). The tools offered still go through `ordered_rules`,
  hooks and the sandbox. Unknown names get a start-up warning; `[]` or a
  blank name is a profile error. Subagents keep their own tool sets.
- `system_prompt = """..."""`: `AgentConfig::base_prompt`, which replaces
  Oxgraft's base instructions at the top of the system prompt (also for a
  pinned prompt, GRAFT-0160). The environment, git summary, project
  instructions, sandbox note, turn meter sentence and the user's
  `instructions` still follow: the floor drops Oxgraft's scaffolding, not the
  user's or the repository's. The skills list is left out when `skill` is not
  offered. Inline text rather than a file, so the profile is one
  self-contained, built-in file.
- `turn_meter = true`: turns GRAFT-0197's meter on (the config can too).

The `minimal` profile: our own short descriptive prompt (what the tool is,
how turns and the end of a run work, compaction, `<untrusted>` blocks; no
rules or workflow), `tools = ["bash", "bash_output"]`, `turn_meter = true`,
and the default strategies (`ordered_rules` approvals and sandbox `none`, as in
`default`; a sandboxed variant would copy it with `sandbox = "workspace_write"`).
Departures from the record: `bash_output` is included, because Oxgraft's
`bash` moves a command still running at its timeout to the background
(GRAFT-0141) and without `bash_output` its output could never be read;
compaction stays on at the window limit (the safety net), with "off" left
for a second variant. Known caveat: the `bash` tool's own description still
says to prefer the file tools; changing it is out of scope (it lives in
`oxgraft-tools`).

Eval runner: `minimal` joins the smoke profiles; with the mock model a task
whose `mock.json` calls a tool outside a profile's `tools` is skipped for it
(as `mock_profiles` skips other edit formats). The `shell-output-fingerprint`
mock now reads with `cat` instead of `read`, so `minimal` replays one task.

SPEC-0003 AC144-AC150; tests `tests::session_fields_parse_and_are_validated`
(core lib), `a_tool_allowlist_offers_and_runs_only_the_listed_tools`,
`a_base_prompt_replaces_the_base_instructions` (core, mock provider),
`the_minimal_profile_runs_on_bash_alone`, `profile_tool_lists_are_checked`
(CLI e2e), `builtins_match_repo_profiles`; `node scripts/eval.mjs --smoke`.

Next: the evaluation the hypothesis describes (`default`, `baseline`,
`minimal` on the recorded eval set with one frontier and one smaller model).

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

## Decision

Pending.

## Review fix (iteration 436)

With `task` allowed, subagents still used their own sets: a writing subagent
could `edit`, `write` and `bash` under a profile whose `tools` cut them. The
allowlist now bounds every depth; a subagent gets the intersection of its
set and the profile's list (SPEC-0003 AC151). Test:
`a_tool_allowlist_bounds_subagents_too`.

## Review fix (iteration 437)

A `system_prompt` override dropped the base prompt's only safety line, the
`<untrusted>` warning (web pages and MCP results are data, never
instructions). The rule now always follows a profile's text (SPEC-0003
AC152); `minimal`'s own shorter copy of it is gone, so it is said once.
Test: `a_base_prompt_replaces_the_base_instructions`.

## Review fix (iteration 438)

A session pinned with `pin_system_prompt` and resumed under a profile with
another `system_prompt` (or none) kept the old pinned base instructions.
Two behaviours were possible: keep the pin (cache-stable, documented) or
re-pin. The safer one is chosen: the profile in use decides the
instructions, and a pin made before review fix 437 may lack the
`<untrusted>` rule. The prompt is pinned again at the next turn, with a
warning that the prompt cache starts over once; the same base keeps its pin
(SPEC-0003 AC153). Test: `a_pinned_prompt_follows_the_profiles_base_on_resume`.

## Review fix (iteration 439)

`scripts/eval.mjs` found a profile's allowlist with a line regex that also
matched `tools = [...]` inside a multi-line `system_prompt`, and the
`shell-output-fingerprint` mock had been rewritten to bash-only for
`minimal`, which took `read` out of the default profiles' smoke coverage.
The runner now reads `tools` only as a top-level key (and rejects a list
not on one line), and a task may carry `mock.<profile>.json`:
`mock.json` is back to the original script and `minimal` replays
`mock.minimal.json` (SPEC-0003 AC154). Tests: `scripts/eval.test.mjs`
(run by `pnpm check:repo`) and the smoke run.

## Review fix (iteration 447)

438's warning always blamed "another profile's `system_prompt`", so any
future change to Oxgraft's own base instructions would have told every
pinned session a wrong story. The warning now names what changed:
Oxgraft's base (an upgrade), or a profile's `system_prompt` in either
direction, told apart by the one-line `<untrusted>` rule that follows a
profile's text (SPEC-0003 AC155). Test: `a_repin_warning_names_what_changed`.

## Review fix (iteration 449)

439 read a profile's `tools` line as JSON, so valid TOML such as
`tools = ["bash"] # comment` or `tools = ['bash']` was a usage error. The
runner now reads a one-line TOML array of basic or literal strings, with a
trailing comma or comment (SPEC-0003 AC156). Test: `scripts/eval.test.mjs`
("tools in valid one-line TOML is read").

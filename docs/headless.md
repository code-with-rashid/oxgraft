# Headless runs

`oxgraft run` works without a person: in CI, from scripts, or driven by
another program. Three output styles:

| You want | Use |
|---|---|
| Everything that happens, machine-readable | `--json` (one event per line) |
| Only the final answer | `-q` / `--quiet` (plus `--output-last-message FILE`) |
| A structured answer | `-q --output-schema schema.json` (prints compact JSON matching it) |

Without a terminal there is nobody to answer prompts, so `ask` actions are
**declined** unless you pass `--yes` (deny rules still apply) or a mode such
as `--mode auto-edit`. Even with `--yes`, risky shell commands (pipe-to-shell,
`rm -rf`, `sudo`, raw disk writes …) are declined with a note to the model;
add `--yes-risky` only in a disposable sandbox.

Those risky-command checks are best-effort questions, not a containment
guarantee (ADR 0020): they read shell text and miss forms they don't
recognise. When shell commands run with nobody approving each one (`--yes`,
`--yes-risky`, `--mode full-auto`, an allow rule for `bash`, or the `ci`
profile's `allow_all`), only an OS sandbox contains them. Use `--profile
sandboxed` (bubblewrap on Linux, Seatbelt on macOS), or run in a container or
VM with a profile that declares it with `outer_sandbox = true`, as the
built-in `ci` profile does. Otherwise the run prints a warning at start
(also a `warning` event with `--json`); with `unattended_requires_sandbox =
true` in your config its shell commands are refused instead, and a later
release will refuse them by default. Windows has no OS sandbox: run
unattended work in WSL or a container. See
[Unattended runs need a sandbox](concepts/safety.md#unattended-runs-need-a-sandbox).

The same holds for `oxgraft chat` (or plain `oxgraft`) with messages piped
into it: each line is a message, never an answer to a prompt, so `ask`
actions are declined unless you pass `--yes`, and a notice at the start says
so.

## The event stream

```mermaid
sequenceDiagram
    participant S as your script
    participant O as oxgraft run --json
    O-->>S: session_started {protocol: 1, session_id, model}
    O-->>S: strategy_selected × 4 (one per seam)
    loop every turn
        O-->>S: turn_started {turn}
        O-->>S: text_delta … (while streaming)
        O-->>S: message {role, text}
        opt tool calls
            O-->>S: tool_call {id, tool, input}
            opt needs approval
                O-->>S: approval_requested {id, tool, resource, risk?}
            end
            O-->>S: approval_resolved {id, decision, decided_by}
            O-->>S: tool_result {id, ok, output}
        end
    end
    opt run --rubric, each time the model finishes
        O-->>S: rubric_graded {round, passed, criteria}
    end
    O-->>S: files_changed {files}
    O-->>S: session_finished {ok, reason?, turns, tokens}
    Note over S,O: retrying and warning can appear anywhere
```

| `type` | Fields | Meaning |
|---|---|---|
| `session_started` | `protocol`, `profile`, `session_id`, `model` | always first |
| `strategy_selected` | `seam`, `strategy` | which strategy the profile picked |
| `turn_started` | `turn` | a model request is going out |
| `text_delta` | `text` | streamed text; the full reply follows in `message` |
| `message` | `role`, `text` | a complete assistant reply |
| `tool_call` | `id`, `tool`, `input` | the model asked for a tool |
| `approval_requested` | `id`, `tool`, `resource`, `risk`, `expansion`, `asked_by` | an `ask` decision; `asked_by` is `hook` when a pre_tool hook asked (only a person can allow it, so headless runs follow it with `deny` by `policy`); `risk` is set when a risk rail fired; `expansion` (`write <path>` or `network <host>`) is set when the question is whether to re-run a command the sandbox refused with the sandbox expanded (`sandbox_expansion = true`) |
| `approval_resolved` | `id`, `decision`, `decided_by` | `allow`, `deny`, `ask_declined`, or `edited` (the user rewrote the command at the prompt; a second `approval_resolved` with the same `id` follows for the rewritten one); emitted for every gated call, including those allowed without asking. `decided_by` says who decided: `policy` (a rule or the approval strategy), `session` (an earlier "always" answer), `user` (the approver was asked; with `--yes` that is the automatic yes), `hook` (a pre_tool hook) or `guard` (a safety check after the answer). Filter `decision == "allow"` and `decided_by != "user"` to list what ran unasked. With `expansion` set, the decision is about expanding the sandbox for a re-run, not about the call: headless runs always get `deny` by `policy` (only a person can approve an expansion). Expansion decisions follow the call's own resolution and have ids of their own, `<call id>:expansion-<n>` (one per refused entry looked at, from 1), and a re-run's checks use `<call id>:rerun`, so each `id` gets exactly one `approval_resolved` (except `edited`, above). Policy refusals name the entry as `write <path>` or `network <host>` too |
| `tool_result` | `id`, `ok`, `output`, `error_kind` | what the model will see; `error_kind` names why a failed call failed, when known: `no_match`, `ambiguous_match`, `malformed_edit`, `stale_file`, `not_read`, `non_utf8`, `no_change`, `denied`, `unknown_tool`, `loop_guard`, `sandbox_unavailable` (omitted otherwise; more kinds may be added) |
| `retrying` | `attempt`, `wait_ms`, `message` | a provider error is being retried |
| `warning` | `message` | anything worth knowing (ignored settings, compaction, repairs) |
| `context_compacted` | `reason`, `messages`, `tokens_before`, `tokens_after` | the history was replaced by a handover summary; `reason` is `threshold` (context past 80% of the window), `overflow` (the provider said the request was too large) or `manual` (`/compact`); token counts are estimates of the history before and after. A `warning` is still emitted too |
| `instructions_updated` | `files`, `added`, `removed` | with `pin_system_prompt = true`: project instruction files (`AGENTS.md`, `CLAUDE.md`, …) changed since the model last saw them, so the user message about to be sent starts with a `<context_update>` diff instead of the system prompt being rebuilt; `added` / `removed` count changed lines |
| `rubric_graded` | `round`, `passed`, `criteria` (`criterion`, `pass`, `reason` each), `error` | with `--rubric`: the grader's verdict each time the model tried to finish; `passed` only when every criterion passed. `error` is set (and `criteria` empty) when no valid verdict came back, which stops the run |
| `finish_checklist` | `source` | with `finish_checklist` on: the model tried to finish after changing files and was sent the pre-finish checklist (once per user turn); `source` is `built_in` or `file` |
| `wrap_up` | `limit` | with `wrap_up_on_limit` on: the turn limit or token budget stopped the run and the model is asked once, with no tool run, for a short wrap-up; `limit` is `max_turns` or `token_budget`. The next assistant `message`, if any, is the wrap-up; `session_finished` still has `ok: false` and the limit as `reason` |
| `tool_input_repaired` | `id`, `tool`, `repairs` | with `argument_repair` on: the arguments of call `id` were repaired before it ran (e.g. ``"`cmd` renamed to `command`"``); comes right before that call's `tool_call`, whose `input` is the repaired one (what approvals, hooks and the tool saw). The result starts with the same notes. The history keeps the call as the model sent it |
| `files_changed` | `files` | files the run changed, from its checkpoints |
| `cache_miss` | `reason`, `harness_caused`, `expected_tokens`, `cached_tokens`, `detail` | a top-level request read clearly less from the provider's prompt cache than the previous request made cacheable (`expected_tokens`: its input); never sent for a provider that has not reported a cache read in the session. `reason`: `model_switch`, `expired` (over 5 minutes since the previous request), `compaction`, `system_changed`, `tools_changed`, `mcp_tools_changed`, `context_pruned`, `history_edited`, `unknown`; `harness_caused` is true for `system_changed`, `tools_changed` and `history_edited` (Oxgraft changed the cached prefix without meaning to). `detail` names specifics and other causes seen at once. Reporting only; on a terminal the run's misses are summed up in one line after it |
| `provider_fallback` | `from`, `to`, `reason`, `rest_secs` | with `[provider] fallback` set: a request failed on `from` and goes to `to`, the next model of the chain. `reason`: `rate_limit`, `overloaded`, `server_error`, `unavailable` (no HTTP status: network or a broken stream), `quota`, `auth`, `rejected` (a fallback model refused this request, e.g. with a client error); `from` is not asked again for `rest_secs` (with `auth`, nor is any model using the same key). `text_delta`s since the last `turn_started` belonged to the failed attempt and are superseded; every `text_delta` of the new answer comes after this event |
| `session_finished` | `ok`, `reason`, `turns`, `input_tokens`, `output_tokens`, `cached_input_tokens` (part of `input_tokens` read from the provider's prompt cache; omitted when 0) | always last |

Protocol version 1. New event types and optional fields may be added;
existing ones are never removed or renamed without bumping `protocol`.
Ignore what you don't recognise.

## Exit codes

| Code | Meaning | Typical cause |
|---|---|---|
| `0` | done | the model finished and every finish check passed |
| `1` | failed | provider error after retries, bad credentials, internal error |
| `2` | usage or config error | unknown flag, bad model string, a rule's self-test failed, `--until` in an untrusted workspace |
| `3` | stopped by a guard | max turns, token budget, refusal, mistake breaker, stale results (`stale_results_stop`), interrupt |
| `130` | interrupted twice | second Ctrl-C |

## Recipes

Fail a CI job unless the tests pass at the end:

```sh
oxgraft run --mode full-auto --until "cargo test" "fix the failing tests"
```

`full-auto` runs shell commands unasked, so this belongs in a container (with
`--profile ci`, which declares it) or under `--profile sandboxed`; otherwise
it warns at start, as above.

`--until` runs the project's own code with no approval, so it works only in a
trusted workspace; elsewhere the run is refused with exit 2 before anything
runs (the same goes for your `verify_command` and language servers, which are
then off). In CI, trust the checkout you run in before the run, in the user
config of the account that runs Oxgraft:

```sh
mkdir -p ~/.config/oxgraft
printf 'trusted_workspaces = ["%s"]\n' "$PWD" >> ~/.config/oxgraft/config.toml
```

Check the work against criteria that a command can't test (docs updated, no
new dependency, the answer explains the change):

```sh
cat > done.md <<'EOF'
- the new flag is documented in docs/usage.md
- no new crate dependency is added
- the final answer says how the flag was tested
EOF
oxgraft run --mode full-auto --until "cargo test" --rubric done.md "add a --verbose flag"
```

The rubric file has one criterion per line (`-`, `*`, `1.` or `[ ]` markers
are optional; an indented line continues the one above; blank lines and `#`
headings are ignored; at most 50). When the model says it is done, and after
any `--until` check passes, a separate request to the same model, with no
tools, gets the task, the diff of what the run changed (from its checkpoints;
`git diff HEAD` plus new untracked files when checkpoints are off) and the
final answer, and must reply with JSON: one `pass` and `reason` per criterion.
Failed criteria go back to the model, up to 3 times; then the run stops (exit
3). A verdict that is not valid JSON or skips a criterion is asked for once
more; if it is still invalid, or the grader request fails, the run stops
rather than reporting unconfirmed work as done. Grader tokens count toward the
run's usage and the `max_session_tokens` budget. The grader sees only the diff and the
answer, not command output, so pair it with `--until` for anything a test can
check.

Changed files, for a follow-up step:

```sh
oxgraft run --json --yes "…" | jq -r 'select(.type=="files_changed") | .files[]'
```

Total tokens of a run:

```sh
oxgraft run --json --yes "…" | jq 'select(.type=="session_finished") | .input_tokens + .output_tokens'
```

A summary into a file:

```sh
oxgraft run -q --mode read-only "summarise the changes since v1.2 for the changelog" > notes.md
```

Structured output:

```sh
cat > schema.json <<'EOF'
{"type": "object", "required": ["risk", "files"],
 "properties": {"risk": {"enum": ["low", "medium", "high"]},
                "files": {"type": "array", "items": {"type": "string"}}}}
EOF
oxgraft run -q --mode read-only --output-schema schema.json "assess the risk of the diff on this branch"
```

Try changes on a branch without touching your checkout:

```sh
oxgraft run --worktree --mode auto-edit "try the refactor"   # prints the branch to merge
```

Run without leaving anything behind:

```sh
oxgraft run --ephemeral -q --mode read-only "what does this repo do?"
```

To see a full stream without an API key, use the
[scripted model](try-without-a-key.md#5-the-same-run-for-scripts).

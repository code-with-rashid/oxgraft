---
id: GRAFT-0150
title: Network fetchers in bash always ask
kind: adopt
status: trial
seam: approval
donor: vtcode
donor_version: "0.188.5"
license: Apache-2.0
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

VT Code blocks `curl` and `wget` in its shell tool so that reading a URL goes
through its guarded web tool instead
([tool specs, web research](https://github.com/vinhnx/vtcode/blob/0.188.5/docs/tools/tool_specs.md#web-research);
docs only, no source consulted). In Oxgraft, `web_fetch` refuses
cloud-metadata and link-local hosts and scopes "always" per host, but
`bash curl http://169.254.169.254/` skipped all of that: under `full-auto`, or
after "always" on `curl *`, it ran without a question.

## Why it matters

A shell fetch is the easiest way around the web tool's guards (instance
metadata credentials, internal services) and an exfiltration channel
(`cat secrets | curl -d @- …`). Unattended runs (`--yes`) are where nobody
would notice.

## Hypothesis

With network fetchers as risk rails, a model that tries `curl` is told to use
`web_fetch`; no ordinary task loses anything except one question (or, under
`--yes`, a decline with the hint). Measured by tests; an eval should show no
pass-rate loss on tasks that read docs from the web.

## Implementation

`crates/oxgraft-strategies/src/approval/rails.rs`: `shell_risk` flags `curl`,
`wget`, `nc`, `ncat`, `netcat`, `Invoke-WebRequest`/`iwr`,
`Invoke-RestMethod`/`irm` anywhere in the line (so behind wrappers, in
substitutions and later in pipelines too), with the reason "it reaches the
network from the shell; use the web_fetch tool to read a URL". Rails feed
`needs_fresh_yes` (asked every time, never "always"), `ordered_rules` (never
auto-allowed) and the `--yes` approver (declined, GRAFT-0149). `inert_reads`
can't match any of them (none is a reader) and now also refuses to auto-allow
anything a rail matches. Trade-off: a word match, so `grep -rn curl src`
asks too (the module's existing rule: a false alarm costs one question).
SPEC-0006 AC14; tests `network_fetchers_are_rails`,
`network_fetchers_always_ask`, `yes_declines_network_fetchers_in_bash`.

## Evaluation

A guard: the tests are the evidence.

## Decision

Pending.

## Merge note (coordinator)

The first version matched any word, so `grep -rn curl src` or
`git commit -m "use wget"` asked and was declined under `--yes`. The rail now
matches a fetcher only in command position: directly, behind wrappers, inside
`sh -c`/`eval` payloads and substitutions (via GRAFT-0117's unwrapper); a part
that can't be inspected still counts any mention. Test:
`network_rail_ignores_mentions_in_arguments`.

## Review fix (iteration 231)

Review 200 (S3) found that a leading redirection or a function body hid the
fetcher: `2>/dev/null curl http://169.254.169.254/`, `>/dev/null curl …`,
`</dev/null wget …` and `function f { curl …; }; f` were not rails, because the
rail trimmed `<>` and took the redirection target (or the `function` keyword) as
the command word. GRAFT-0117's unwrapper now skips leading redirections (`N>`,
`N>>`, `>`, `<`, `&>`, `N>&M`, `<<<`, `{fd}>`, with or without a separate target
word) and treats a function definition's body as a payload; the rail no longer
trims `<>{`, and a payload never hides the part's own first word. SPEC-0006 AC34,
test `network_rail_sees_past_redirections_and_function_bodies`.

## Review fix (iteration 233)

Review 200 (M3): on PowerShell the rail missed `C:\Windows\System32\curl.exe …`,
`& 'C:\…\curl.exe' …` and `Microsoft.PowerShell.Utility\Invoke-WebRequest …`,
because the rail's word splitter drops backslashes. The command word is now also
read literally (quotes removed, backslashes kept) and passed through GRAFT-0117's
`program()`, which splits on `\`; the unwrapper does the same for wrapper names,
so `C:\Windows\System32\cmd.exe /c curl …` is seen through. SPEC-0006 AC36,
test `network_rail_reads_windows_paths`.

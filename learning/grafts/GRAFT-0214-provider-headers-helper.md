---
id: GRAFT-0214
title: Get short-lived provider credentials from a user-configured helper command
kind: adopt
status: trial
seam: provider
donor: claude-code
donor_version: "v2.1.341"
license: proprietary
origin: clean-room
strategy: ""
opened: 2026-12-09
decided: ""
---

## Observation

Claude Code 2.1.341 added `customHeadersHelper`, "a setting for a command
that adds HTTP headers to model requests, for gateways that need a
short-lived token"
([CHANGELOG 2.1.341](https://github.com/anthropics/claude-code/blob/v2.1.341/CHANGELOG.md)).
It already had `apiKeyHelper` for the key itself (public settings docs).
Closed source: this is the changelog's claim, nothing was verified against
code (`reference` policy).

Oxgraft at this commit (verified by reading): the Anthropic and
OpenAI-compatible keys come only from environment variables
(`ANTHROPIC_API_KEY`, the presets' `*_API_KEY`;
`crates/oxgraft-providers/src/anthropic.rs`, `openai.rs`), read when the
provider is built; only Bedrock and Vertex can read cloud credential files
(GRAFT-0186, GRAFT-0187). There is no setting that runs a command for a
credential or extra headers, and no refresh: a gateway token that expires
mid-session (often 5 to 60 minutes) fails every later request with 401
until the user restarts with a new variable.

## Why it matters

Company gateways (LiteLLM, Portkey, internal proxies in front of Bedrock or
Vertex) commonly issue short-lived tokens from an SSO CLI. Without a helper,
users export a token by hand and long sessions die when it expires, or they
store a long-lived key in their shell profile, which is the worse outcome.

## Hypothesis

A `[provider] headers_command` (user config only, never workspace config:
the command runs before any trust decision and its output is a secret)
whose stdout is `Name: value` lines, run at start, cached, and run again
once on a 401 (and after a configured TTL), lets a session outlive its
token with no restart. Measured with the local fake server
(`http_fake.rs`): a token that expires after N requests; pass if the run
completes with exactly one helper re-run per expiry, the helper's values
are masked in tool output (GRAFT-0145) and never logged, a helper that
fails, hangs (bounded, e.g. 30 s) or prints malformed lines stops the run
with a clear error instead of sending the request without credentials, and
a workspace `.oxgraft/config.toml` that sets the key is refused. Reject if
it needs a change to the provider seam beyond passing extra headers.

## Implementation

Not started. Likely the CLI config (`ProviderSection`) plus a header hook
on the HTTP providers; no core change. Name the setting after what it does
(`headers_command`), and consider `api_key_command` as a thin special case.

### As implemented (iterations 870–872, trial)

Clean room from Claude Code's public changelog entry only (`reference`
policy); no donor code was seen. SPEC-0001 AC144–AC151. Not a strategy: an
opt-in provider setting (like GRAFT-0200's fallback), off unless the user
config sets it, so there is no profile and `profiles/default.toml` is
unchanged.

```toml
# ~/.config/oxgraft/config.toml (user config only)
[provider]
headers_command = ["/usr/local/bin/gateway-token", "--audience", "llm"]
headers_providers = ["anthropic"]   # required: no other provider sees the headers
headers_ttl_secs = 300              # default; 0 = run for every request
```

- `crates/oxgraft-providers/src/headers.rs`: `HeadersCommand` runs the
  helper (no shell, stdin null, stderr discarded, home directory as cwd,
  30 s timeout then killed), parses `Name: value` lines strictly, caches
  them for the TTL, and `send` wraps each request: a 401/403 drops the
  cache, re-runs the helper and repeats the request once (streams only
  before any answer arrived). Helper headers replace same-named built-in
  ones, so a listed provider needs no environment key. Fails closed with an
  `Auth` error naming the program, never quoting output; values are kept
  for tool-output masking (`fetched_values`, GRAFT-0145) and never appear in
  `Debug`.
- Program resolution: absolute, `~/…`, or a bare name on an absolute
  `PATH` directory; never inside the workspace or the current directory.
  The user names the program, so unlike Vertex's auto-discovered gcloud
  there is no owner/mode check and the environment is inherited (an SSO
  CLI needs it).
- Wired into the Anthropic and OpenAI-compatible providers only; Bedrock
  (SigV4-signed headers) and Vertex (own token) are refused at config load.
  `oxgraft_providers::Options::headers` carries one shared helper to the
  main, fallback, subagent and `/model` providers; `build` attaches it only
  to providers in `headers_providers`.
- CLI: `[provider] headers_command`, `headers_providers`,
  `headers_ttl_secs` are read from the user config only; a workspace config
  (trusted or not) that sets them gets a warning and is ignored. A string
  `headers_command` is refused (use `["sh", "-c", "…"]` to opt into a
  shell). `oxgraft config` and `oxgraft doctor` name the program and
  providers, never arguments or values; doctor does not run it.
- No core or seam change. `api_key_command` was not added: a helper that
  prints `x-api-key: …` or `Authorization: Bearer …` covers it.

Tests: `headers::tests::*` (format, merge, settings, program location),
`tests/headers_helper.rs` (fake server: token expiring after N requests →
exactly one re-run per expiry; refused twice; streams and OpenAI-compatible;
TTL; failing/hanging/silent/malformed/missing helpers send nothing;
scoping), `config::tests::headers_command_settings_are_checked`,
`workspaces_cannot_set_a_headers_command`, e2e
`a_headers_command_supplies_the_gateway_credential` (credential from the
helper, value masked in a tool result sent to the model, absent from output).

### Review fixes (iterations 877–879, SPEC-0001 AC152–AC154)

- A helper that exits 0 is no longer waited on for processes it left
  running (an SSO CLI that forks a background agent holding stdout used to
  wait out the whole timeout and fail). Output is read as it arrives and
  taken at end of file or 250 ms after the helper exited; the 64 KiB limit
  and strict parsing are unchanged, so headers only the leftover process
  prints later fail closed.
- The helper runs in its own process group (Unix `process_group(0)`,
  Windows `CREATE_NEW_PROCESS_GROUP`); a timeout kills the whole group
  (`/bin/kill -s KILL -- -pgid`, Windows `taskkill /T /F`) before reaping
  the helper. Same pattern as `oxgraft-tools`' `kill_tree`, duplicated
  because providers may depend on seams only. A process left behind by a
  helper that exited 0 is not killed (its group leader is reaped, and an
  SSO agent may be meant to outlive it).
- `headers::send` masks every provider error from a request sent with
  helper headers with the fetched values (`<secret-hidden>`, the
  placeholder core uses for tool output), so a gateway that echoes the
  token in its 401 body does not carry it into errors, events or stderr. A
  token cut short by the 500-character error limit is masked from its
  first 8 characters.
- Unchanged, open for a maintainer: whether a fallback provider (AC109)
  should be tried after a helper failure or a refused helper credential.
  Today the helper's `Auth` error is handled like any other auth error by
  the fallback chain: the chain moves on and rests that provider for 6 h,
  even when the helper only timed out waiting for a login.

Tests: `a_helper_that_leaves_a_background_process_is_not_waited_for`,
`a_timed_out_helper_is_stopped_with_its_children`,
`a_token_echoed_in_an_error_body_is_masked` (`tests/headers_helper.rs`),
`headers::tests::fetched_values_are_masked_in_errors`.

### Review fixes (iterations 890–891, SPEC-0001 AC155–AC156)

- Error masking matched only a token's first 8 characters and masked the
  shared prefix, so encoded echoes leaked most of it (JSON `\/`, `%2F`,
  case changes, a suffix, base64, all but the last word of a spaced
  value). `mask` now searches the text as given, JSON-unescaped and
  percent-decoded (masking the original span), ignoring ASCII case. Every
  word of 8+ characters and the standard and URL-safe base64 of each value
  and word (at all three offsets, so `user:token` inside a `Basic`
  credential is found) are tokens; any 8 characters of one in a row are
  masked as far as the text keeps matching and then to the end of the run
  of token characters (`[A-Za-z0-9-._~+/=]`). One pass with a window index,
  linear in the text. Tool-output masking in core matches exactly and is
  unchanged; the CLI now gives it `headers::secret_forms()` (each value,
  its words, base64, JSON-escaped and percent-encoded forms) instead of
  the raw values, so case changes and partial echoes in tool output are
  still not caught there.
- A helper that exits non-zero, or prints more than 64 KiB, now has its
  process group killed (the latter at once, not at its timeout). The
  group id was the helper's pid, already reaped; a process left in the
  group keeps the id from being reused, and with none left the kill finds
  nothing.
- The reader thread leaked for as long as a process left behind by a
  successful helper held stdout (TTL 0: one thread per request; 40 runs
  grew 3 → 43 threads). On Unix stdout is now one end of a
  `UnixStream::pair` read with a timeout by the calling thread: no thread
  at all. Windows keeps the pipe reader thread (std has no timed pipe
  read); it still lives as long as the pipe is held.
- After exit 0 the output is taken at end of file, as soon as it ends in a
  newline with nothing more waiting (Unix: everything the helper wrote
  before exiting is already readable), or after the 250 ms grace. A
  loaded machine can no longer cut output the helper printed, and a
  helper that leaves a process behind returns in about 10 ms, not 250.

Tests: `headers::tests::encoded_and_partial_echoes_are_masked`,
`a_failed_helper_is_stopped_with_its_children`, the URL-encoded and
case-changed case in `a_token_echoed_in_an_error_body_is_masked`
(`tests/headers_helper.rs`), `tests/headers_helper_threads.rs` (Linux,
`/proc/self/task`), and the base64 line in e2e
`a_headers_command_supplies_the_gateway_credential`.

### Review fixes (iterations 901–902, SPEC-0001 AC157–AC158)

- Masking remembered every helper header, so ordinary values over-masked:
  `X-Org: platform-engineering` hid "platform", "engineering" and URL
  tails containing them in provider errors and tool output, and
  `anthropic-version: 2023-06-01` hid dates. Only credential headers are
  remembered now (`headers::credential`): `Authorization`,
  `Proxy-Authorization`, `Cookie`, and names containing `key`, `token`,
  `secret`, `auth`, `session`, `signature`, `credential` or `password`; for
  a scheme-prefixed value, the whole value and the credential after the
  scheme word, which is itself never a masked word. Fail closed: a header
  under any other name whose value looks like a secret
  (`headers::looks_secret`: a 20+ character base64/hex run with a part
  that mixes letters and digits over 8+ characters, or mixed case over
  16+) is remembered too. The CLI's `secret_forms()` source follows
  automatically (it reads the same list).
- `mask` was quadratic in the length of a run of token characters: each
  match was extended byte by byte to the run end, so 380 KB of a repeated
  token took 47 s. Run ends are now computed once per searched form, and a
  match that starts inside a part already masked through its run end is
  skipped; the growth test (quarter vs full size, best of three, 8x bound)
  failed with the old loop (91 s) and passes in well under a second.
- Open for a maintainer: the high-entropy heuristic is a guess at "looks
  like a secret". A letters-only token in a single case (rare) under an
  ordinary-looking name is not masked; a non-secret identifier that mixes
  letters and digits (a UUID request id) is. Should the rule rather be
  "mask everything except a short allowlist of known non-secret headers"?

Tests: `headers::tests::only_credential_headers_are_masked`,
`high_entropy_values_look_secret`, `a_repeated_token_is_masked_in_linear_time`.

Iteration 917 (review, SPEC-0001 AC159), answering the open question above:
- Narrowing masking to credential names plus the entropy heuristic stopped
  masking real credentials under neutral names: `X-Pwd: hunter2hunter2`,
  `X-Gateway-Pass: CorrectHorseBatteryStaple`, `X-Passphrase:
  zebra-violin-orbit-carpet`, `X-Access-Code: 7Hq2pLx9Wz`, and long values
  of a single case or only digits. Masking now fails closed
  (`headers::credential`): every value of 8 or more characters is
  remembered except under a small allowlist of known non-secret names
  (`headers::NON_SECRET_NAMES`: `anthropic-version`, `anthropic-beta`,
  `openai-beta`, `user-agent`, `accept`, `content-type`, `x-org`,
  `x-organization`, `openai-organization`, `openai-project`,
  `x-request-id`, `x-client-request-id`, and any `*-version`); even those
  are masked when `looks_secret` says so, and credential names always are.
  The AC157 cases (`X-Org: platform-engineering`, `anthropic-version`,
  `anthropic-beta` dates) stay readable. The cost: an ordinary value under
  a name not on the list (`X-Team-Name: PlatformEngineeringTeam`) is now
  masked, so its 8-character pieces are hidden in errors; the list can
  grow as such headers turn up.
- A `Basic` credential is also remembered decoded (`user:pass`, and each
  part of 8 or more characters), so a server echoing the decoded user or
  password has it masked (`headers::base64_decoded`).

Tests: `headers::tests::neutral_names_are_masked_unless_known_non_secret`
(and the AC157 tests, whose non-secret expectations still hold).

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

## Decision

Pending.

---
id: GRAFT-0174
title: Sandbox network egress through an allowlist proxy, empty by default
kind: adopt
status: trial
seam: sandbox
donor: claude-code
donor_version: "v2.1.339"
license: proprietary
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

Claude Code's sandbox gives bash commands no direct network: traffic goes
through a proxy running outside the sandbox that only lets through domains in
`allowedDomains`, which is empty by default; other requests are refused
([sandboxing docs](https://code.claude.com/docs/en/sandboxing), see
`learning/harnesses/claude-code.md`). Codex has a comparable optional egress
proxy (`learning/harnesses/codex.md`). Oxgraft's `workspace_write` sandbox
(GRAFT-0025) had only two settings: no network at all (bubblewrap
`--unshare-net`, Seatbelt `deny network*`) or none of the sandbox. So in the
`sandboxed` profile `cargo build` with a new dependency, `npm install` or
`pip install` always failed, and the only way out was to leave the sandbox.

Built from the documented behaviour only (policy `reference`); no code was
read or copied.

## Why it matters

Users who want the sandbox's write limits still need package registries. An
all-or-nothing switch pushes them to `sandbox = "none"`, which drops every
other protection. A short allowlist keeps exfiltration and SSRF out (no
arbitrary hosts, no IP literals, no loopback or metadata addresses) while
letting builds fetch dependencies.

## Hypothesis

With `sandbox_network` set to a project's registries, sandboxed runs on tasks
that need a dependency download succeed without leaving the sandbox, and no
run reaches a host outside the list (proxy refusals are reported in the bash
result). With the list empty, behaviour and prompt are byte-for-byte what they
were (verified by tests).

## Implementation

ADR 0013: `Confinement::Restricted` gains `allowed_hosts`. No new strategy:
`oxgraft_strategies::sandbox::NetworkAllowlist` wraps the profile's sandbox
(keeping its id) with the hosts from the `sandbox_network` config key (user
config, or a trusted workspace adding to it; untrusted workspaces are ignored
with a warning; invalid entries are a config error).

`oxgraft-tools/src/sandbox_net.rs`: allowlist matcher (exact or `*.` suffix);
a thread-per-connection HTTP proxy for `CONNECT` and absolute-URI `http://`
requests that refuses IP literals, metadata names and names resolving to
loopback/link-local/metadata addresses (reusing `web_fetch`'s `blocked_ip`),
resolves and connects itself, rewrites `Host` and drops `Proxy-*` headers,
and answers everything else with a 403 naming the host and the config key.
Linux keeps `--unshare-net`: the proxy listens on a unix socket bound into the
sandbox, and the command runs under `oxgraft __sandbox-net-forward`, which
listens on 127.0.0.1 inside the namespace (bubblewrap brings loopback up) and
sets the proxy variables. macOS: TCP proxy on 127.0.0.1 and a Seatbelt rule for
that port only. Fail closed: proxy start failure, a missing forwarder or
unexpected bubblewrap arguments refuse the command. The system-prompt sandbox
note (GRAFT-0147) names the proxied hosts; `doctor` lists them; refused hosts
are noted in the bash result.

SPEC-0006 AC80-AC87. Tests: `network_allowlist_only_widens_a_closed_sandbox`,
`allowlist_matches_exact_names_and_subdomains`, `invalid_entries_are_refused`,
`proxy_relays_listed_hosts_and_refuses_others`, `connect_tunnels_to_listed_hosts`,
`ip_literals_metadata_and_loopback_are_refused`,
`bwrap_route_runs_the_command_under_the_forwarder`,
`untrusted_workspaces_cannot_widen_sandbox_network`,
`the_sandbox_note_names_the_proxied_hosts`,
`proxied_sandbox_fails_closed_without_a_forwarder`, and the real-bubblewrap
test `sandboxed_curl_reaches_only_listed_hosts` (`crates/oxgraft-cli/tests/sandbox_network.rs`;
skips without bwrap or curl).

Not covered: SOCKS, programs that ignore proxy variables, git over ssh,
per-host port limits; the macOS path is untested here (no macOS runner in
this session).

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| sandboxed (no network) | | | | | |
| sandboxed + `sandbox_network` registries | | | | | |

Needs eval tasks that add a dependency (cargo, npm, pip) under the
`sandboxed` profile.

## Decision

Pending.

## Review fix (iteration 287)

Only the first plain-HTTP request head on a connection was checked; later ones
went upstream raw, so a listed host on a shared CDN reached any other `Host`
there. The proxy now relays one request per connection: the rewritten head
and exactly `Content-Length` body bytes (on their own thread, for `Expect:
100-continue`), then only the answer; `Transfer-Encoding` gets 501. ADR 0013
and the docs state the remaining CONNECT/SNI limit. SPEC-0006 AC101; tests
`plain_http_relays_one_request_per_connection`,
`plain_http_carries_one_request_per_connection` (real sandbox).

## Review fix (iteration 288)

Host proxy settings leaked into the sandbox and won over Oxgraft's
(`npm_config_https_proxy`, `npm_config_noproxy`, `YARN_HTTPS_PROXY`,
`JAVA_TOOL_OPTIONS -Dhttps.proxyHost`, …), so `npm install` failed behind any
corporate proxy. Variables ending in `_proxy`/`-proxy`/`noproxy`,
`CLOUDSDK_PROXY_*` and `GIT_PROXY_COMMAND` are removed (not `GOPROXY`,
`GONOPROXY`); npm's and Yarn's are set to the proxy; Java proxy properties are
replaced with the proxy's. SPEC-0006 AC102; tests
`host_proxy_variables_are_replaced`,
`host_proxy_settings_are_replaced_in_the_sandbox`.

## Review fix (iteration 289)

One unbounded thread per connection in the Oxgraft process, a per-read head
timeout (one byte every 29 s kept a connection), no relay timeout, and a
failed `thread::spawn` panicked the accept loop. Now: at most 64 connections
per proxy (503 beyond), a 30 s deadline for the whole head, relays closed after
5 minutes without bytes either way, and `thread::Builder` errors close only
that connection. SPEC-0006 AC103; test `proxy_connections_are_bounded`.

## Review fix (iteration 290)

Refused hosts were taken from the shared per-allowlist proxy after each
foreground command, so a background command's refusals showed on the next
command and hid its own sandbox hint. Each command now has its own way in (a
socket pair on Linux, a loopback port on macOS) with its own sink; a
background command's refusals are added to its own output. SPEC-0006 AC104;
tests `refusals_go_to_the_session_that_caused_them`,
`sandboxed_curl_reaches_only_listed_hosts`.

## Review fix (iteration 291)

`/tmp/oxgraft-net-<pid>-<n>/proxy.sock` directories were never removed. The
Linux forwarder now gets its channel to the proxy as stdin and passes each
connection with `SCM_RIGHTS`, so there is no socket file at all. SPEC-0006
AC107; checked in `sandboxed_curl_reaches_only_listed_hosts`. Since
iteration 906 that check compares the temp directory before and after the
test's runs, so a directory left by a pre-291 build whose pid the test
process gets again is not taken for a leak.

## Review fix (iteration 292)

After the `oxgraft` binary was replaced mid-session, binding `current_exe()`
failed and every proxied command failed unexplained. The CLI opens the binary
at startup (`/proc/self/exe`); while the file at its path is the one opened it
is bound read-only, otherwise bubblewrap gets a copy of the opened one
(`--perms 0555 --file`); one that can't be opened fails closed saying so.
SPEC-0006 AC106; tests `a_replaced_binary_still_forwards`,
`bwrap_route_runs_the_command_under_the_forwarder`.

## Review fix (iteration 293)

NAT64 (`64:ff9b::/96`; `64:ff9b:1::/48` whole), IPv4-compatible and 6to4 forms
of loopback, link-local and metadata addresses, and broadcast, are refused;
private ranges stay reachable on purpose (said in AC105 and ADR 0013).
Non-ASCII entries ask for punycode. URL credentials get 400 instead of being
dropped silently, and the request path and query are forwarded byte for byte.
SPEC-0006 AC105; test `embedded_addresses_idn_credentials_and_paths`.

## Review fix (iteration 302)

AC101 was bypassable two ways (review C3 of iterations 282-296): a header
line with a bare LF was forwarded verbatim, so a server that splits lines on
LF saw a second request (for another `Host`) ahead of the proxy's
`Connection: close`; and `CONNECT allowed:80` tunnelled pipelined plaintext
requests naming other hosts. The proxy now refuses with 400 a head with bare
LF or CR, other control characters, folded or malformed header lines, or a
non-digit `Content-Length`; `CONNECT` goes to port 443 unless an entry names
the port (`host:8443`, now accepted in `sandbox_network`), otherwise 403 and
`host:port` is reported as refused. AC101 now says what is guaranteed.
SPEC-0006 AC101, AC120, AC121; tests `malformed_heads_are_refused`,
`connect_goes_to_443_or_a_listed_port` (both failed first).

## Review fix (iteration 304)

Review M3 of iterations 282-296: the forwarder's copy after a mid-session
upgrade used `--perms 0555 --file`, and `--perms` arrived in bubblewrap 0.5
(Ubuntu 20.04 and Debian 11 ship 0.4, whose `--file` makes a file that can't
be run). Oxgraft now asks `bwrap --version` before it needs the copy and,
below 0.5 or when the version can't be read, refuses the proxied command
with a message naming the replaced binary and asking to restart Oxgraft (or
upgrade bubblewrap). Not reproduced against a real 0.4 (only 0.9 here); the
version parsing and the refusal are unit-tested. SPEC-0006 AC123; tests
`forwarder_copy_needs_bubblewrap_0_5`,
`bwrap_route_runs_the_command_under_the_forwarder`.

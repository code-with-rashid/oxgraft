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

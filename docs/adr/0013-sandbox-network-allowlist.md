---
status: accepted
date: 2026-12-08
---

# ADR 0013: The sandbox seam can carry a network allowlist

## Context

`Confinement::Restricted { writable, network: bool }` let a sandbox say "no
network" or "all network". GRAFT-0174 (after Claude Code's `allowedDomains`)
adds a third state: no direct network, but HTTP(S) to a short list of hosts
through a proxy Oxgraft runs. The list is user configuration
(`sandbox_network`), not part of a sandbox strategy, and two consumers need
it: the bash tool (to start the proxy and route the command through it) and
core's sandbox note in the system prompt (GRAFT-0147), which only sees the
sandbox seam. Neither a global in `oxgraft-tools` nor a CLI-written instruction
would keep both in step.

## Decision

- `Confinement::Restricted` gains `allowed_hosts: Vec<String>`. It only
  matters when `network` is false; empty means no network, as before.
- Strategies keep returning an empty list. The CLI wraps the profile's sandbox
  in `oxgraft_strategies::sandbox::NetworkAllowlist` when `sandbox_network` is
  set; the wrapper keeps the inner strategy's id and provenance, and changes
  only a `Restricted` confinement without network.
- Enforcement lives in `oxgraft-tools` (`sandbox_net`). Anything that can't
  route a command through the proxy (language servers today) treats a
  non-empty list as no network.

## Consequences

- Every pattern on `Restricted` names the new field or uses `..`; all such
  patterns are in this repository (bash, LSP, core's prompt note, tests).
- The `sandboxed` profile and its strategy id are unchanged, so profiles,
  sessions and the event protocol need nothing new; `doctor` shows the list.
- The CLI binary gains a hidden `__sandbox-net-forward` mode, used only inside
  the Linux sandbox.

## Limits and review fixes (iterations 286-293)

- A `CONNECT` tunnel to a listed host on a shared CDN or virtual-hosting front
  can reach other sites served there (TLS SNI and `Host` are the client's).
  That is inherent to a host allowlist; plain HTTP is relayed one request per
  connection so it doesn't add the same hole.
- Review fix C3 of iterations 282-296: a request head with a bare LF (or CR,
  another control character, a folded or malformed header line) is refused,
  since a server that splits lines on LF would otherwise see a second request
  behind the proxy's `Connection: close`. And `CONNECT` goes to port 443
  unless an entry names the port (`host:8443`): a tunnel carries whatever the
  client sends, so `CONNECT allowed:80` carried pipelined plaintext requests
  for other hosts at that address. Restricting tunnels to listed ports was
  chosen over documenting the hole: package registries use 443, and an entry
  can name another TLS port explicitly. A listed non-TLS port reopens the
  hole for that host, which the docs say.
- Private addresses (RFC 1918, ULA, CGNAT) are reachable through a listed
  name, on purpose (company registries). Loopback, link-local, metadata,
  multicast and broadcast addresses are not, also in IPv6 forms (NAT64, 6to4,
  IPv4-compatible).
- On Linux the forwarder reaches the proxy through a socket pair given to it
  as stdin, not a socket file, so the sandbox's seccomp filter can refuse all
  unix sockets (GRAFT-0133) and every command has its own channel for
  attributing refusals.

## Unix sockets (review C4 of iterations 282-296)

The seccomp filter that keeps host unix sockets out of reach (AC100) also
refuses the sandbox's own: a socket bound in its private `/tmp`, Python's
`forkserver` multiprocessing. Options considered:

- Allow `AF_UNIX` and hide the host's sockets by mounts (tmpfs over `/run`,
  `/var/run`, `$XDG_RUNTIME_DIR`), relying on `--unshare-net` for the abstract
  namespace. Rejected: it can't be complete. The sandbox sees the whole `/`
  read-only, a read-only mount doesn't stop `connect()`, and sockets also live
  in `$HOME` (ssh `ControlMaster` sockets, which run commands on remote hosts
  with the user's credentials; `~/.gnupg`), in the workspace and under
  `/var/lib`. A sandbox with network shares the host's abstract namespace too.
  A missed path is a silent escape, which isn't fail closed.
- Landlock: path-socket `connect()` isn't covered by the ABI available to us,
  and it needs system calls `rustix` doesn't wrap (no `unsafe` here).
- Keep the filter and say so. Chosen. The refusal is now `EAFNOSUPPORT`
  ("Address family not supported"), which reads as "not available here"
  rather than as a file permission problem; the bash result adds a note
  naming the sandbox's unix-socket refusal and pipes or `spawn` as the way
  out, and the prompt note says no unix socket can be used, the host's or a
  command's own (SPEC-0006 AC122).

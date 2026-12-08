---
id: GRAFT-0135
title: Start stdio MCP servers with an allowlisted environment
kind: adopt
status: trial
seam: extension
donor: codex
donor_version: "rust-v0.174.0"
license: Apache-2.0
origin: adapted
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

Codex starts stdio MCP servers with a cleared environment plus a short list of
default variables and the server's own `env` / `env_vars`
([rmcp-client/src/utils.rs](https://github.com/openai/codex/blob/rust-v0.174.0/codex-rs/rmcp-client/src/utils.rs#L16-L40),
[commit f0f1040](https://github.com/openai/codex/commit/f0f10409318a54d0195eabe31eb33473e9b7619b)).
Oxgraft spawned stdio servers with the whole parent environment, so every
third-party server received `ANTHROPIC_API_KEY`, `OPENAI_API_KEY` and any other
secret in the user's shell. This updates GRAFT-0094 (which scrubbed secrets
from the `bash` tool's environment but not from MCP servers).

## Why it matters

MCP servers are third-party programs, often fetched with `npx`/`uvx` at the
latest version. They should get the credentials the user configured for them,
not every key the user has.

## Hypothesis

No provider keys reach MCP servers; servers that need a variable get it via
`env_vars` or `env`, documented in one place.

## Implementation

`mcp::server_env` and `Client::spawn`: `env_clear()`, then from the parent
environment only `BASE_ENV` (HOME, LOGNAME, PATH, SHELL, USER, LANG, LC_ALL,
LC_CTYPE, TERM, TMPDIR, TZ) and, on Windows, `WINDOWS_ENV` (SYSTEMROOT, WINDIR,
COMSPEC, PATHEXT, APPDATA, LOCALAPPDATA, USERPROFILE, TEMP, TMP, PROGRAMDATA,
PROGRAMFILES), plus the names in the new optional `env_vars = [...]`; the
server's `env` is applied last. Variable names compare case-insensitively on
Windows. The variable list follows Codex's (adapted: the allowlist idea and
names; the Rust code is Oxgraft's own). Documented in `docs/usage.md` and
SPEC-0005 AC3. Breaking for servers that relied on inherited variables: list
them in `env_vars`.

## Evaluation

Unit tests `stdio_servers_get_only_allowlisted_env` and
`stdio_server_process_does_not_inherit_secrets` (a fake server that dumps its
environment), oxgraft-tools mcp.rs.

## Decision

Pending maintainer review.

---
id: GRAFT-0212
title: The OS sandbox denies reads of SSH keys, cloud credentials and .env files by default
kind: adopt
status: trial
seam: sandbox
donor: codewhale
donor_version: "v0.10.5"
license: MIT
origin: clean-room
strategy: ""
opened: 2026-12-09
decided: ""
---

## Observation

Codewhale v0.10.5 adds named sandbox profiles and repo-level
`.codewhale/sandbox.toml` read-only / read-write / deny globs "enforced in
macOS Seatbelt and Linux Bubblewrap alongside default-blocked `~/.ssh`,
`~/.aws`, `.env`, and `.env.*`"
([CHANGELOG.md at v0.10.5](https://github.com/codewhale-hq/Codewhale/blob/v0.10.5/CHANGELOG.md)).
Verified in source (policy `adapt` permits reading it):
`DEFAULT_DENY_GLOBS = ["~/.ssh", "~/.aws", ".env", ".env.*"]`
([policy.rs#L106](https://github.com/codewhale-hq/Codewhale/blob/v0.10.5/crates/sandbox/src/policy.rs#L106)),
and a file-tool read guard that resolves symlinks and hard links to their
target, compares path components (so `~/.awsome` is not `~/.aws`) and folds
case on case-insensitive filesystems (`~/.SSH/ID_RSA`)
([read_guard.rs](https://github.com/codewhale-hq/Codewhale/blob/v0.10.5/crates/sandbox/src/read_guard.rs)).
The release's last commit exempts committed placeholders (`.env.example`,
`.env.sample`, `.env.template`, `.env.defaults`, `.env.dist`, `.env.schema`)
because the deny broke `git status` in repositories that track them
([1a240bc](https://github.com/codewhale-hq/Codewhale/commit/1a240bccffe6721d22e74a93f4e5c1927379b8b1)).

Claude Code has the opposite default, already listed as a limitation in
`learning/harnesses/claude-code.md`: "sandboxed commands can read `~/.ssh`
and `~/.aws/credentials` by default".

Oxgraft at this commit (verified by reading, not reproduced):

- `workspace_write` (GRAFT-0025) under bubblewrap binds `/` read-only
  (`--ro-bind / /`, `crates/oxgraft-tools/src/sandbox.rs`); under Seatbelt
  it is `(allow default)(deny file-write*)…`. Reads are unrestricted, so a
  sandboxed `cat ~/.ssh/id_ed25519 ~/.aws/credentials .env` succeeds.
- The protected-name list (`.ssh`, `.aws`, `.gnupg`, …, `sandbox.rs` and
  SPEC-0006 AC132) protects those paths from **writes** and from sandbox
  expansion only.
- File tools are confined to the workspace, but a workspace `.env` is
  readable by `read` and by any command.
- With the egress proxy (GRAFT-0174) a sandboxed command can reach the
  allowed hosts, and whatever a command prints goes to the provider in the
  tool result. Secret masking (GRAFT-0145) only covers values Oxgraft
  already knows.

## Why it matters

The sandbox is the profile users pick when they don't trust the repository
or the model's instructions. A prompt-injected `cat ~/.ssh/id_rsa` is the
classic exfiltration step, and a read-only root does nothing about it.
Hiding a short list of well-known credential stores is cheap and rarely
needed by legitimate build and test commands.

## Hypothesis

In the `sandboxed` profile (Linux bwrap and macOS Seatbelt):

- `cat`, `cp`, `tar` or a symlink in the workspace pointing at
  `~/.ssh/*`, `~/.aws/credentials`, `~/.gnupg/*` or a workspace `.env` /
  `.env.<name>` fail with permission denied (bwrap: an empty tmpfs or an
  empty read-only file over each; Seatbelt: `deny file-read*`). A hard link
  made before the session is out of reach of a path-based deny in both
  (Codewhale's read guard handles it for file tools only); say so in the spec;
- `.env.example` and the other placeholder names stay readable;
- the existing eval tasks pass at the same rate with the deny on (they
  should not need credentials);
- the prompt's sandbox description (GRAFT-0147) names the hidden paths, so
  the model asks instead of retrying.

Reject if a common workflow breaks without a clear message (git over ssh
inside the sandbox, `aws` CLI under the allowlist proxy): then ship it with a
config list the user can trim, not on by default. Fail closed: if a deny
can't be applied (a path that can't be masked), refuse the sandbox as the
other placeholders do.

## Implementation

Iteration 720 (SPEC-0006 AC360-AC369). Trial behind the config flag
`sandbox_hide_credentials = true` (off by default), on top of the
`workspace_write` sandbox; not a strategy of its own, since the
`Confinement` seam has no field for denied reads, and no profile turns it on
(the `sandboxed` profile is unchanged until the evaluation below). Any config
may turn it on (it only narrows the sandbox); only the user config or a
trusted workspace may turn it off. No seam or core change: a process-wide
switch in `crates/oxgraft-tools/src/sandbox.rs`
(`set_hide_credentials`), set by the CLI, and a system-prompt note added
through `append_system`. Written from this record's description only; no
Codewhale code was opened or copied, so `origin` stays `clean-room`.

- Home stores (decided here): `~/.ssh`, `~/.aws`, `~/.gnupg` (the graft's
  list), plus `~/.config/gcloud`, `~/.azure`, `~/.kube`, `~/.config/gh`
  (cloud and cluster tokens, the GitHub CLI token) as directories and
  `~/.docker/config.json`, `~/.netrc`, `~/.git-credentials` as files
  (registry logins and plaintext HTTPS passwords). Left out:
  `~/.npmrc`, `~/.cargo/credentials.toml`, `~/.pypirc`, whose registry
  settings package installs under the egress proxy read; `.envrc`. Not
  configurable yet.
- Workspace: `.env` and `.env.<name>`, any case, except Codewhale's six
  templates (`.env.example`, `.sample`, `.template`, `.defaults`, `.dist`,
  `.schema`). Found by the nested-repository walk that already runs before
  every sandboxed command (its directory listings now keep `.env` names too,
  cached the same way), so no extra reads. Files only: a `.env` directory
  is usually a virtualenv.
- bubblewrap: an empty tmpfs remounted read-only over each store directory,
  `/dev/null` over each file (stores, `.env` files), after every other
  mount; links are resolved first, so the target is hidden whatever path
  reaches it. Seatbelt: `(deny file-read* …)` for the stores, and a
  `file-read-data` regex deny for `.env` names under each writable root with
  the templates allowed again (covers files made later; unconfirmed, no Mac).
- Fail closed: no `HOME`, a store that can't be resolved (dangling link), a
  secrets file that can't be resolved, or a workspace inside a store refuses
  the sandbox.
- The `read` tool is unchanged: the approval rules (GRAFT-0128) already
  refuse naming a `.env` file; a link named otherwise is a gap there
  (SPEC-0006 AC368).

Verified with a real bubblewrap 0.9.0 (as root, Linux): `cat ~/.ssh/x` fails
with "No such file or directory" with a fake `HOME`, `~/.netrc`, `.env` and a
link to it read as empty, `.env.example` reads, writes into the hidden store
and `rm .env` fail, the files outside are unchanged; with hiding off the same
reads succeed (`credential_stores_are_hidden_in_bubblewrap_when_available`,
and through the CLI `sandboxed_commands_cannot_read_credential_stores_when_hidden`).
Not run: the eval suite with the flag on.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| sandboxed (before) | | | | | |
| sandboxed with this graft | | | | | |

Planted-workspace tests (`crates/oxgraft-cli/tests/planted_workspace.rs`)
for each path and the symlink/hard-link spellings, plus the eval suite in
the `sandboxed` profile.

## Decision

Pending.

---
id: GRAFT-0236
title: Protected paths cover toolchain config that runs code and files that grant access to the machine
kind: adopt
status: proposed
seam: approval
donor: mistral-vibe
donor_version: "v3.2.7"
license: Apache-2.0
origin: adapted
strategy: ""
opened: 2026-12-22
decided: ""
---

## Observation

Mistral Vibe 3.2.5 extended the protected paths that its smart approve always
sends to the user, whatever its classifier says
([CHANGELOG 3.2.5](https://github.com/mistralai/mistral-vibe/blob/v3.2.7/CHANGELOG.md),
[_protected_paths.py](https://github.com/mistralai/mistral-vibe/blob/v3.2.7/vibe/app_server/smart_approve/_protected_paths.py),
source read at the tag). Two closed lists, each with a stated membership rule:

1. **Toolchain config that runs code**: "a file a package manager or build
   tool the agent runs reads without the command line naming it, to choose the
   interpreter, wrapper, plugin, hook or download it runs": `.cargo/config.toml`
   (runner, rustc wrapper), `.npmrc` (`script-shell`, `node-options`),
   `.yarnrc`/`.yarnrc.yml` (`yarnPath`) and `.yarn/releases|plugins`,
   `.pnpmfile.cjs`, `bunfig.toml` (preloads), `.bazelrc`, `.bazeliskrc`,
   `.bazelversion`, `tools/bazel`, `gradle.properties`, `gradle/wrapper/`,
   `.mvn/`, mise config, `.pre-commit-config.yaml`, lefthook config, `.envrc`
   (direnv), `.husky/`. Project build code (`package.json` scripts, `Makefile`,
   `build.rs`) is deliberately *not* listed: editing it is ordinary
   development, and the command that runs it is judged when it runs. Caches
   under those folders stay free.
2. **Files that grant access to the machine**: `~/.ssh/authorized_keys(2)`,
   `~/.ssh/rc`, `~/.ssh/environment`, `/etc/ssh/sshd_config(.d)`,
   `/etc/sudoers(.d)`, Windows `ProgramData/ssh/administrators_authorized_keys`.
   A shell line that names one, or runs `ssh-copy-id`/`visudo`, asks whether
   it reads or writes; a write path starting with `~` or climbing with `..`
   is held if it names one anywhere (fails closed).

The module calls itself "a heuristic, not a boundary ... only an OS sandbox
can make that a guarantee".

## Why it matters

One approved (or auto-approved, in `auto-edit`/`full-auto`) write to
`.cargo/config.toml` or `.npmrc` turns the next `cargo test` or `npm install`
into arbitrary code chosen by whoever wrote that file, which may be a prompt
injection. Oxgraft's protected paths (GRAFT-0040: `.oxgraft/`, `.git/`,
`.github/workflows/`, agent config, AGENTS.md) and hook-script check
(GRAFT-0225) do not cover these files, and its sandbox read-only list
(GRAFT-0133) doesn't either. Access files outside the workspace are refused by
path confinement (GRAFT-0003) for file tools, but a shell line such as
`echo key >> ~/.ssh/authorized_keys` is judged only by the risk rails.

## Hypothesis

- In `auto-edit` and `full-auto`, an `edit`/`write` to any listed toolchain
  file asks, ignoring allow rules and earlier `always` answers, however the
  path is spelled (`./`, `..`, symlink, case on macOS/Windows), reusing
  `is_protected`'s resolution (SPEC-0006 AC295).
- A shell command that names an access file or runs `ssh-copy-id`/`visudo` is
  a risk rail (asks even under `--yes`, like GRAFT-0149).
- No increase in prompts on the agentic-arena tasks (they edit source and
  `package.json`/`Cargo.toml`, which stay free): measure prompts per task
  before and after; reject if prompts rise by more than 5% on tasks that
  never touch these files.

## Implementation

Extend the protected-path list in `oxgraft-tools/src/util.rs` (file names at
any depth for the toolchain list; `.yarn/releases`, `.yarn/plugins`,
`.husky/`, `.mvn/`, `gradle/wrapper/` as directories) behind a profile flag,
and add an access-file class to the shell risk rails in
`oxgraft-strategies/src/approval/`. Consider adding the toolchain list to the
sandbox's read-only paths (GRAFT-0133) in the same change. Write the lists
from the donor's documented rule; if regexes are copied, add Mistral's
copyright and Apache-2.0 notice to `NOTICE`. Spec: SPEC-0006 (new ACs).

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

Unit tests per file and spelling; e2e with the `mock:` provider in
`auto-edit` writing `.cargo/config.toml` must produce an approval request.

## Decision

Pending maintainer review.

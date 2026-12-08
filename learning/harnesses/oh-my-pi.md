---
id: oh-my-pi
repo: can1357/oh-my-pi
license: MIT
policy: adapt
last_reviewed: "v19.4.9"
status: reviewed
---

# oh-my-pi (omp)

[can1357/oh-my-pi](https://github.com/can1357/oh-my-pi) · MIT · policy `adapt`

A heavily extended fork of [pi](pi.md) (copyright notices: Mario Zechner, Can Bölük, Stencil Labs) in TypeScript on Bun
with a large Rust native layer (`crates/`: edit engine, shell with 67 in-process builtins, ripgrep-style search,
workspace isolation, AST tools). Best known for **hashline**, the hash-anchored edit format, and for shipping LSP and
DAP (debugger) tools to the model. This profile covers **only what differs from pi** (see `pi.md` for the shared base:
session tree, provider layer, extensions).

First review at `v19.4.9` (2026-12-08, [67e3ac1](https://github.com/can1357/oh-my-pi/commit/67e3ac158b31c811b126d7e0e201ce62c60001b7))
from README, `docs/`, commit messages, and source where marked **Verified** (policy permits). The third-party
replication of hashline (dev.to "Hashline vs replace: does the edit format matter?") could not be fetched (host not
allowed), so no external replication numbers are recorded here.

Base: https://github.com/can1357/oh-my-pi/blob/v19.4.9

## By seam

| Seam | What it does | Strength or limitation? | Source |
|---|---|---|---|
| edit_format | **Hashline** (default `edit` mode). At this tag it is no longer a per-line hash: `read`/`grep` output carries line numbers and a **4-hex per-file snapshot tag**; an edit names `[PATH#TAG]` and line-addressed ops (`PUT N.=M:` replace, `PUT <N:`/`>N:` insert, `PUT N*:` replace a syntax block resolved by tree-sitter, `CUT`/paste registers for moves, `REM`, `MV`). Bodies are `+` rows verbatim, so the model never retypes the old text. **Stale tag** (file changed since the read): the store keeps the text of each issued snapshot, maps anchors across unchanged runs, applies only when the chain proves a unique safe result, otherwise rejects with moved/changed/removed anchors shown. **Seen-line guard** (default since [760d5df](https://github.com/can1357/oh-my-pi/commit/760d5dfdee)): edits touching lines not displayed in full (elided, collapsed, column-clipped) are rejected and those lines revealed in the reply. Third identical no-op edit is an error. Every failure gets a typed `errorKind` counted in `/session`. Other modes: `apply_patch`, `patch`, `replace`, `sloppy`, `magic` (an auxiliary model writes the patch from prose; the file must still parse), `none`. Constrained-decoding Lark grammar for providers that support it. **Verified** | Strength (claimed −61% output tokens on Grok 4 Fast; not reproduced by us) | [hashline.md prompt](https://github.com/can1357/oh-my-pi/blob/v19.4.9/crates/edit/prompts/hashline.md), [edit.md](https://github.com/can1357/oh-my-pi/blob/v19.4.9/docs/tools/edit.md), [recovery.rs](https://github.com/can1357/oh-my-pi/blob/v19.4.9/crates/edit/src/modes/hashline/recovery.rs), [mismatch.rs](https://github.com/can1357/oh-my-pi/blob/v19.4.9/crates/edit/src/modes/hashline/mismatch.rs), [README §11](https://github.com/can1357/oh-my-pi/blob/v19.4.9/README.md#11--hashline-edit-by-content-hash) |
| context | Compaction (see `docs/compaction.md`), `new-context` / `context-notes` tools, curated memory (`retain`, `learn`, `recall`, `reflect`; backends incl. local and Mnemosyne) with a per-session "mental model" loaded on the next first turn. | Strength (not evaluated by us) | [memory.md](https://github.com/can1357/oh-my-pi/blob/v19.4.9/docs/memory.md), [README §13](https://github.com/can1357/oh-my-pi/blob/v19.4.9/README.md) |
| approval | **New vs pi** (pi has none built in): tools declare a tier `read` / `write` / `exec`; undeclared tools count as `exec`; **MCP tools are `write` regardless of their annotations** (fixes pi's trust in server-declared hints). Modes `always-ask`, `always-ask-cached` (file/folder grants recorded with their tier, symlinks resolved), `write`, and **`yolo` (default)**. A caller with no settings fails closed to `always-ask`. | Strength: tiers, MCP not trusted. Limitation: yolo default | [approval-mode.md](https://github.com/can1357/oh-my-pi/blob/v19.4.9/docs/approval-mode.md) |
| sandbox | No OS sandbox for `bash`; `task` children can run in isolated workspaces (APFS clones, btrfs/zfs reflinks, overlayfs, projfs, recursive copy) and merge back. Project LSP sources can be ignored for untrusted repos, but only from user config. | Limitation (shell); strength (cheap CoW isolation for subagents) | [README](https://github.com/can1357/oh-my-pi/blob/v19.4.9/README.md), [lsp-config.md](https://github.com/can1357/oh-my-pi/blob/v19.4.9/docs/lsp-config.md#ignoring-project-sources) |
| provider | Inherits pi's layer, plus provider-quirk docs and a separate non-compaction retry policy doc. | Same as pi | [provider-quirks.md](https://github.com/can1357/oh-my-pi/blob/v19.4.9/docs/provider-quirks.md) |
| tools | **`lsp`**: diagnostics, definition, references, hover, symbols, rename, rename_file, code actions, raw requests; servers auto-enabled when the cwd has a root marker **and** the binary exists (project-local `node_modules/.bin`, venvs first); edits write through to live LSP documents; a clean diagnostics result is kept as verification evidence. **`debug`**: drives a DAP session (launch/attach, breakpoints incl. data/instruction, stepping, threads, stack, variables). Also `ast_grep`/`ast_edit`, persistent Python/JS `eval` cells that can call tools, `read` over archives/SQLite/PDF/URLs/`ssh://`, GitHub as a filesystem. | Strength | [lsp.md](https://github.com/can1357/oh-my-pi/blob/v19.4.9/docs/tools/lsp.md), [lsp-config.md](https://github.com/can1357/oh-my-pi/blob/v19.4.9/docs/lsp-config.md), [debug.md](https://github.com/can1357/oh-my-pi/blob/v19.4.9/docs/tools/debug.md) |
| session | pi's tree plus `rewind`, `checkpoint`, handoff generation, collab. Verification prompt rewritten to "**one check after the last edit**; static check for behaviour-preserving edits, narrowest test for behaviour changes": measured on their scope benchmark, deepseek-v4.1-flash verified 86% → 98% of changes, Opus 5.5 80% → 95%, pass rates unchanged ([9a73531](https://github.com/can1357/oh-my-pi/commit/9a73531ef8)). | Strength, measured by donor | [commit 9a73531](https://github.com/can1357/oh-my-pi/commit/9a73531ef8) |
| extension | pi extensions, plus marketplace/plugins and reading other tools' project config in their native shape (`.claude/`, `.codex/`, `opencode.json`, `.agents/`). | Strength (compat) | [README §15](https://github.com/can1357/oh-my-pi/blob/v19.4.9/README.md) |
| delegation | **New vs pi** (pi has none): `task` fans out subagents (batch with required shared `context`), optional per-item `outputSchema`, optional workspace isolation with patch capture and merge, background mode with `wait`, `agent://` outputs. | Strength | [task.md](https://github.com/can1357/oh-my-pi/blob/v19.4.9/docs/tools/task.md) |

## Strengths worth grafting

- **Line-addressed edits pinned to a snapshot tag, with snapshot-chain recovery**: the model sends line numbers plus new text only; a stale tag is recovered only when unchanged runs prove where the anchors moved, otherwise rejected with the moved/changed rows shown ([recovery.rs](https://github.com/can1357/oh-my-pi/blob/v19.4.9/crates/edit/src/modes/hashline/recovery.rs), [mismatch.rs](https://github.com/can1357/oh-my-pi/blob/v19.4.9/crates/edit/src/modes/hashline/mismatch.rs)). **Verified.** The donor claims −61% output tokens on Grok 4 Fast ([README](https://github.com/can1357/oh-my-pi/blob/v19.4.9/README.md#11--hashline-edit-by-content-hash)); a reproducible harness exists in [`packages/typescript-edit-benchmark`](https://github.com/can1357/oh-my-pi/tree/v19.4.9/packages/typescript-edit-benchmark).
- **Seen-line guard**: refuse edits to lines the model was never shown in full and reveal them in the rejection, all files at once ([d4ef7ac](https://github.com/can1357/oh-my-pi/commit/d4ef7acbb6), [3c49131](https://github.com/can1357/oh-my-pi/commit/3c49131232)). **Verified** in edit.md.
- **Typed edit-failure kinds** (`unseen_lines`, `stale_tag`, `no_change`, …) recorded per call and counted per session, so rejection rates can be measured without parsing prose ([3c2b968](https://github.com/can1357/oh-my-pi/commit/3c2b968909)).
- **Verify once, after the last edit**, choosing static check vs narrowest test by edit kind: 86% → 98% and 80% → 95% of changes verified on their benchmark ([9a73531](https://github.com/can1357/oh-my-pi/commit/9a73531ef8)).
- **LSP tool with safe auto-detection** (root marker + binary present; project-local bins first; untrusted repos can be told to ignore project LSP config) and diagnostics as verification evidence ([lsp-config.md](https://github.com/can1357/oh-my-pi/blob/v19.4.9/docs/lsp-config.md)).
- **DAP `debug` tool** so the model can set breakpoints and inspect state instead of print-debugging ([debug.md](https://github.com/can1357/oh-my-pi/blob/v19.4.9/docs/tools/debug.md)).
- **Approval tiers with unknown = exec and MCP = write** regardless of server annotations ([approval-mode.md](https://github.com/can1357/oh-my-pi/blob/v19.4.9/docs/approval-mode.md)).
- **Copy-on-write workspace isolation for subagents** (reflink/APFS/overlayfs) instead of full git worktrees ([README](https://github.com/can1357/oh-my-pi/blob/v19.4.9/README.md)).

## Limitations to avoid

- **Default approval mode is `yolo`**: every read, write and exec tool runs without a prompt unless configured ([approval-mode.md](https://github.com/can1357/oh-my-pi/blob/v19.4.9/docs/approval-mode.md#modes)).
- `bash` has no OS sandbox; LSP and DAP tools start language servers and debug adapters, i.e. run project code (project LSP sources ignorable only from user config).
- Hashline is a **custom grammar the model has never seen in training**; the prompt is dense and the parser carries "limited recovery for common model slips" ([edit.md](https://github.com/can1357/oh-my-pi/blob/v19.4.9/docs/tools/edit.md)). Its commit history since October 2026 is a long run of guard and recovery fixes (wrong-file tags, merged sections, boundary repeats, column-cut lines), so the format's complexity has a maintenance cost.
- Multi-file edits prepare all sections first but write in order; an OS write failure "can leave the already-landed prefix applied" ([edit.md](https://github.com/can1357/oh-my-pi/blob/v19.4.9/docs/tools/edit.md)).
- Very large surface (dozens of tools, voice, browser, computer use, desktop); evaluation claims are the donor's own.

## Change log of our reviews

| Date | Upstream range | Reviewer | Summary |
|---|---|---|---|
| 2026-12-08 | first review at v19.4.9 | autopilot review agent | Fork of pi; covered differences only. Verified: hashline now = per-file snapshot tag + line numbers, snapshot-chain stale recovery, seen-line guard, typed edit failures; LSP and DAP tools; approval tiers (MCP=write) but yolo default; task subagents with CoW isolation. Donor-measured verify-after-last-edit prompt (86→98%). dev.to replication not reachable |

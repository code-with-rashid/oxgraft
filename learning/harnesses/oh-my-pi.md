---
id: oh-my-pi
repo: can1357/oh-my-pi
license: MIT
policy: adapt
last_reviewed: "v19.8.9"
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

v19.4.10 (2026-12-09, 428 commits) reviewed from the package CHANGELOGs at
[v19.4.10](https://github.com/can1357/oh-my-pi/blob/v19.4.10/packages/coding-agent/CHANGELOG.md), commit messages, and
source where marked **Verified**; see "Release v19.4.10" below.

## By seam

| Seam | What it does | Strength or limitation? | Source |
|---|---|---|---|
| edit_format | **Since v19.5.0 the default is `sloppy`**, not hashline ([f45b353](https://github.com/can1357/oh-my-pi/commit/f45b353eba), no rationale given): `@@:open path`, then raw-text `@@:find` + `@@:rep` (one match) or `@@:repn` (all), or `@@:before`/`@@:after` inserts; fuzzy matching tolerates only whitespace and punctuation and partial applies are errors (v19.7.0); edit headers quoted from files/pages are defused and kept as text (v19.8.2–v19.8.3) ([edit.md at v19.8.9](https://github.com/can1357/oh-my-pi/blob/v19.8.9/docs/tools/edit.md)). Hashline stays selectable. **Hashline** (default `edit` mode at v19.4.9). At that tag it is no longer a per-line hash: `read`/`grep` output carries line numbers and a **4-hex per-file snapshot tag**; an edit names `[PATH#TAG]` and line-addressed ops (`PUT N.=M:` replace, `PUT <N:`/`>N:` insert, `PUT N*:` replace a syntax block resolved by tree-sitter, `CUT`/paste registers for moves, `REM`, `MV`). Bodies are `+` rows verbatim, so the model never retypes the old text. **Stale tag** (file changed since the read): the store keeps the text of each issued snapshot, maps anchors across unchanged runs, applies only when the chain proves a unique safe result, otherwise rejects with moved/changed/removed anchors shown. **Seen-line guard** (default since [760d5df](https://github.com/can1357/oh-my-pi/commit/760d5dfdee)): edits touching lines not displayed in full (elided, collapsed, column-clipped) are rejected and those lines revealed in the reply. Third identical no-op edit is an error. Every failure gets a typed `errorKind` counted in `/session`. Other modes: `apply_patch`, `patch`, `replace`, `sloppy`, `magic` (an auxiliary model writes the patch from prose; the file must still parse), `none`. Constrained-decoding Lark grammar for providers that support it. **Verified** | Strength (claimed −61% output tokens on Grok 4 Fast; not reproduced by us) | [hashline.md prompt](https://github.com/can1357/oh-my-pi/blob/v19.4.9/crates/edit/prompts/hashline.md), [edit.md](https://github.com/can1357/oh-my-pi/blob/v19.4.9/docs/tools/edit.md), [recovery.rs](https://github.com/can1357/oh-my-pi/blob/v19.4.9/crates/edit/src/modes/hashline/recovery.rs), [mismatch.rs](https://github.com/can1357/oh-my-pi/blob/v19.4.9/crates/edit/src/modes/hashline/mismatch.rs), [README §11](https://github.com/can1357/oh-my-pi/blob/v19.4.9/README.md#11--hashline-edit-by-content-hash) |
| context | Compaction (see `docs/compaction.md`), `new-context` / `context-notes` tools, curated memory (`retain`, `learn`, `recall`, `reflect`; backends incl. local and Mnemosyne) with a per-session "mental model" loaded on the next first turn. | Strength (not evaluated by us) | [memory.md](https://github.com/can1357/oh-my-pi/blob/v19.4.9/docs/memory.md), [README §13](https://github.com/can1357/oh-my-pi/blob/v19.4.9/README.md) |
| approval | **New vs pi** (pi has none built in): tools declare a tier `read` / `write` / `exec`; undeclared tools count as `exec`; **MCP tools are `write` regardless of their annotations** (fixes pi's trust in server-declared hints). Modes `always-ask`, `always-ask-cached` (file/folder grants recorded with their tier, symlinks resolved), `write`, and **`yolo` (default)**. A caller with no settings fails closed to `always-ask`. | Strength: tiers, MCP not trusted. Limitation: yolo default | [approval-mode.md](https://github.com/can1357/oh-my-pi/blob/v19.4.9/docs/approval-mode.md) |
| sandbox | No OS sandbox for `bash`; `task` children can run in isolated workspaces (APFS clones, btrfs/zfs reflinks, overlayfs, projfs, recursive copy) and merge back. Project LSP sources can be ignored for untrusted repos, but only from user config. | Limitation (shell); strength (cheap CoW isolation for subagents) | [README](https://github.com/can1357/oh-my-pi/blob/v19.4.9/README.md), [lsp-config.md](https://github.com/can1357/oh-my-pi/blob/v19.4.9/docs/lsp-config.md#ignoring-project-sources) |
| provider | Inherits pi's layer, plus provider-quirk docs and a separate non-compaction retry policy doc. | Same as pi | [provider-quirks.md](https://github.com/can1357/oh-my-pi/blob/v19.4.9/docs/provider-quirks.md) |
| tools | **`lsp`**: diagnostics, definition, references, hover, symbols, rename, rename_file, code actions, raw requests; servers auto-enabled when the cwd has a root marker **and** the binary exists (project-local `node_modules/.bin`, venvs first); edits write through to live LSP documents; a clean diagnostics result is kept as verification evidence. **`debug`**: drives a DAP session (launch/attach, breakpoints incl. data/instruction, stepping, threads, stack, variables). Also `ast_grep`/`ast_edit`, persistent Python/JS `eval` cells that can call tools, `read` over archives/SQLite/PDF/URLs/`ssh://`, GitHub as a filesystem. | Strength | [lsp.md](https://github.com/can1357/oh-my-pi/blob/v19.4.9/docs/tools/lsp.md), [lsp-config.md](https://github.com/can1357/oh-my-pi/blob/v19.4.9/docs/lsp-config.md), [debug.md](https://github.com/can1357/oh-my-pi/blob/v19.4.9/docs/tools/debug.md) |
| session | pi's tree plus `rewind`, `checkpoint`, handoff generation, collab. Verification prompt rewritten to "**one check after the last edit**; static check for behaviour-preserving edits, narrowest test for behaviour changes": measured on their scope benchmark, deepseek-v4.1-flash verified 86% → 98% of changes, Opus 5.5 80% → 95%, pass rates unchanged ([9a73531](https://github.com/can1357/oh-my-pi/commit/9a73531ef8)). | Strength, measured by donor | [commit 9a73531](https://github.com/can1357/oh-my-pi/commit/9a73531ef8) |
| extension | pi extensions, plus marketplace/plugins and reading other tools' project config in their native shape (`.claude/`, `.codex/`, `opencode.json`, `.agents/`). | Strength (compat) | [README §15](https://github.com/can1357/oh-my-pi/blob/v19.4.9/README.md) |
| delegation | **New vs pi** (pi has none): `task` fans out subagents (batch with required shared `context`), optional per-item `outputSchema`, optional workspace isolation with patch capture and merge, background mode with `wait`, `agent://` outputs. v19.6.1: subagents edit a **shared working tree** by default and the parent builds and validates once per wave; v19.8.5: a subagent's thinking effort is capped at its parent's (`task.capEffortAtParent`, on by default) ([CHANGELOG at v19.8.9](https://github.com/can1357/oh-my-pi/blob/v19.8.9/packages/coding-agent/CHANGELOG.md)). | Strength | [task.md](https://github.com/can1357/oh-my-pi/blob/v19.4.9/docs/tools/task.md) |

## Strengths worth grafting

- **Line-addressed edits pinned to a snapshot tag, with snapshot-chain recovery**: the model sends line numbers plus new text only; a stale tag is recovered only when unchanged runs prove where the anchors moved, otherwise rejected with the moved/changed rows shown ([recovery.rs](https://github.com/can1357/oh-my-pi/blob/v19.4.9/crates/edit/src/modes/hashline/recovery.rs), [mismatch.rs](https://github.com/can1357/oh-my-pi/blob/v19.4.9/crates/edit/src/modes/hashline/mismatch.rs)). **Verified.** The donor claims −61% output tokens on Grok 4 Fast ([README](https://github.com/can1357/oh-my-pi/blob/v19.4.9/README.md#11--hashline-edit-by-content-hash)); a reproducible harness exists in [`packages/typescript-edit-benchmark`](https://github.com/can1357/oh-my-pi/tree/v19.4.9/packages/typescript-edit-benchmark).
- **Seen-line guard**: refuse edits to lines the model was never shown in full and reveal them in the rejection, all files at once ([d4ef7ac](https://github.com/can1357/oh-my-pi/commit/d4ef7acbb6), [3c49131](https://github.com/can1357/oh-my-pi/commit/3c49131232)). **Verified** in edit.md.
- **Typed edit-failure kinds** (`unseen_lines`, `stale_tag`, `no_change`, …) recorded per call and counted per session, so rejection rates can be measured without parsing prose ([3c2b968](https://github.com/can1357/oh-my-pi/commit/3c2b968909)).
- **Verify once, after the last edit**, choosing static check vs narrowest test by edit kind: 86% → 98% and 80% → 95% of changes verified on their benchmark ([9a73531](https://github.com/can1357/oh-my-pi/commit/9a73531ef8)).
- **LSP tool with safe auto-detection** (root marker + binary present; project-local bins first; untrusted repos can be told to ignore project LSP config) and diagnostics as verification evidence ([lsp-config.md](https://github.com/can1357/oh-my-pi/blob/v19.4.9/docs/lsp-config.md)).
- **DAP `debug` tool** so the model can set breakpoints and inspect state instead of print-debugging ([debug.md](https://github.com/can1357/oh-my-pi/blob/v19.4.9/docs/tools/debug.md)).
- **Approval tiers with unknown = exec and MCP = write** regardless of server annotations ([approval-mode.md](https://github.com/can1357/oh-my-pi/blob/v19.4.9/docs/approval-mode.md)).
- **Copy-on-write workspace isolation for subagents** (reflink/APFS/overlayfs) instead of full git worktrees ([README](https://github.com/can1357/oh-my-pi/blob/v19.4.9/README.md)).
- **Interactive sessions stop the shell children the agent left running when the session ends**, `nohup` included, and
  the bash result names leftovers (v19.4.10, [c1bd705](https://github.com/can1357/oh-my-pi/commit/c1bd7059c0c1240d6e32a94810a3bb504208614e)). GRAFT-0211.
- (v19.8.2) **Tool-call and edit markup inside content is defused**: tool-call syntax, `@@:open` headers, reasoning
  tags and template tokens in files, pages and messages get a zero-width space in each opener before the model sees
  them, restored in the arguments of the calls it makes, so a verbatim copy never "heals" into a call or an applied
  edit; `tools.textToolCalls: false` makes every tool call written as text a failed call
  ([33862d0](https://github.com/can1357/oh-my-pi/commit/33862d0492), [3f218ff](https://github.com/can1357/oh-my-pi/commit/3f218ff424)).
  Oxgraft parses no tool calls from text (checked: no text-call dialects in `oxgraft-providers`), so nothing to take
  unless it ever adds such a fallback.
- (v19.8.9) `write` reports when automatic formatting changed the saved file, so the next edit uses what is on disk
  ([CHANGELOG at v19.8.9](https://github.com/can1357/oh-my-pi/blob/v19.8.9/packages/coding-agent/CHANGELOG.md), #23776).
  Oxgraft formats only through `post_tool` hooks, and GRAFT-0185 already names files a hook changed.
- (v19.6.0) A bash result saved to the session file no longer keeps the arguments of the programs the command
  started, so a token passed as `curl -H "Authorization: Bearer $(…)"` stays out of it (#22555). Oxgraft records only
  the command text and output, and masks known secrets (GRAFT-0145).

## Limitations to avoid

- **Default approval mode is `yolo`**: every read, write and exec tool runs without a prompt unless configured ([approval-mode.md](https://github.com/can1357/oh-my-pi/blob/v19.4.9/docs/approval-mode.md#modes)).
- `bash` has no OS sandbox; LSP and DAP tools start language servers and debug adapters, i.e. run project code (project LSP sources ignorable only from user config).
- Hashline is a **custom grammar the model has never seen in training**; the prompt is dense and the parser carries "limited recovery for common model slips" ([edit.md](https://github.com/can1357/oh-my-pi/blob/v19.4.9/docs/tools/edit.md)). Its commit history since October 2026 is a long run of guard and recovery fixes (wrong-file tags, merged sections, boundary repeats, column-cut lines), so the format's complexity has a maintenance cost.
- Multi-file edits prepare all sections first but write in order; an OS write failure "can leave the already-landed prefix applied" ([edit.md](https://github.com/can1357/oh-my-pi/blob/v19.4.9/docs/tools/edit.md)).
- Very large surface (dozens of tools, voice, browser, computer use, desktop); evaluation claims are the donor's own.
- Non-interactive runs (`omp -p`, RPC) never clean up external children the agent started (v19.4.10
  [bash.md](https://github.com/can1357/oh-my-pi/blob/v19.4.10/docs/tools/bash.md)): testable as "a `nohup` server
  started in `omp -p` outlives the run".
- **Recovering tool calls from model text is unsound, by the donor's own admission**: until v19.8.2, an edit payload
  the model quoted from a file, web page or message could run as a real edit (inline edit recovery), reported by a
  user; even after the fix "a call the model retypes without the marker, or reads from an image, still runs while
  the setting is on" ([33862d0](https://github.com/can1357/oh-my-pi/commit/33862d0492), on by default).
  Testable: "a tool result containing tool-call or edit markup never causes a tool call the model did not emit as a
  structured call".
- **Hashline is no longer the default** (v19.5.0, [f45b353](https://github.com/can1357/oh-my-pi/commit/f45b353eba)):
  the donor moved its default to a content-matching `@@:find`/`@@:rep` format without publishing why or an
  evaluation. Its hashline token savings (−61% output tokens claimed) therefore stay unreproduced and no longer
  reflect what omp ships; relevant to GRAFT-0172 (trial).

## Release v19.4.10

What matters to a coding harness, compared with Oxgraft:

- **Shell children are tracked and reaped at session end** (breaking): bash `async` and `bash.reapBackground` are
  gone; children left by `&`, `nohup` or `disown` get job ids, are listed in the bash result, can be waited on or
  killed, survive turns but **not the end of an interactive session**; non-interactive runs never reap
  ([CHANGELOG](https://github.com/can1357/oh-my-pi/blob/v19.4.10/packages/coding-agent/CHANGELOG.md),
  [c1bd705](https://github.com/can1357/oh-my-pi/commit/c1bd7059c0c1240d6e32a94810a3bb504208614e),
  [bash.md](https://github.com/can1357/oh-my-pi/blob/v19.4.10/docs/tools/bash.md)). **Gap in Oxgraft** (by reading):
  SPEC-0002 AC114 leaves what a foreground command started running, and exit stops only registered background jobs.
  Proposed as **GRAFT-0211**.
- **Gateway `400 … read body failed` counts as context overflow**, so compaction runs instead of an endless retry;
  429/402 overflow wording is vetoed (**Verified** in
  [error/flags.ts](https://github.com/can1357/oh-my-pi/blob/v19.4.10/packages/ai/src/error/flags.ts), #22349).
  Oxgraft's `is_context_overflow` (GRAFT-0131, trial) already ignores rate-limit kinds but does not know this wording:
  a one-line addition to GRAFT-0131's list, not a new graft. Added in iteration 715 (HTTP 400 only), with 429/402 vetoed
  as oh-my-pi does.
- **Approval prompts pause the Bash timeout** while the user decides (#22214). Not applicable: Oxgraft asks before a
  command starts.
- **Secret placeholders keep resolving after secrets are switched off or the session is branched**, instead of
  reaching the shell raw (`$$` expanded to a PID) (#22257). Oxgraft masks known secrets in output (GRAFT-0145) and
  never substitutes placeholders into commands, so the failure mode does not exist here.
- **Compaction and `/shake` move older thinking blocks to a spill file**, keeping recent ones and those the provider
  replays natively; `ShakeConfig.thinkingSavings` drops whole thinking blocks. Oxgraft's history is append-only and
  compaction replaces it with a summary, so not applicable.
- **Switching to Claude no longer replays another model's reasoning as assistant text** (prevents refusals). Oxgraft
  keeps provider-specific blocks as `Block::Opaque` matched by provider id, so they are not replayed to another
  provider.
- **Tools in the same message wait for preceding `local://` writes** (#22180). Oxgraft runs only read-only calls in
  parallel (GRAFT-0173, trial); covered.
- **Subagents**: `task.agentCacheRetentionOverrides` (per-agent prompt-cache retention), `task.maxIdleAgents`
  (finished subagents parked after 16), lifecycle fixes for cancelled/woken subagents (#22205, #22348, #22353).
  Oxgraft's subagents are short-lived; nothing to take.
- Also: `omp session import-claude` (import a Claude Code transcript), many provider fixes (GLM reasoning kept on
  Z.ai, Cloudflare 520–524 retried, Anthropic OAuth beta-header recovery), long sessions no longer accumulating memory
  per compaction, `edit.autoRepair` no longer overwriting concurrent saves (#22270).

## Change log of our reviews

| Date | Upstream range | Reviewer | Summary |
|---|---|---|---|
| 2026-12-08 | first review at v19.4.9 | autopilot review agent | Fork of pi; covered differences only. Verified: hashline now = per-file snapshot tag + line numbers, snapshot-chain stale recovery, seen-line guard, typed edit failures; LSP and DAP tools; approval tiers (MCP=write) but yolo default; task subagents with CoW isolation. Donor-measured verify-after-last-edit prompt (86→98%). dev.to replication not reachable |
| 2026-12-09 | v19.4.9..v19.4.10 | release triage agent | CHANGELOGs, commit log, two source files. Shell children tracked and reaped at interactive session end (bash `async` dropped); gateway `read body failed` as overflow; approval pauses bash timeout; secret placeholders across branches; thinking blocks spilled in compaction; subagent cache retention and idle limits. Proposed GRAFT-0211 (stop leftovers at session end); overflow wording noted for GRAFT-0131 |
| 2026-12-22 | v19.4.10 → v19.8.9 (2,820 commits; coding-agent CHANGELOG 19.4.11–19.8.9 filtered, ~8 commit messages read) | watch round agent | Default edit mode switched from hashline to content-matching `sloppy` in v19.5.0 with no published rationale (matters for GRAFT-0172); tool-call/edit markup inside content defused after a report that quoted edit payloads ran as edits, with the donor stating text tool-call recovery is unsound (Oxgraft parses none); subagents share the working tree by default and are capped at the parent's thinking effort; `write` reports formatter changes; bash results no longer save child argv. Breaking: unknown `@@:` headers rejected, `provider.appendOnlyContext` removed. Nothing proposed |

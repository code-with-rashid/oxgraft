---
id: SPEC-0002
title: Built-in tools
status: implemented
grafts: [GRAFT-0003, GRAFT-0004, GRAFT-0005, GRAFT-0047, GRAFT-0050, GRAFT-0053, GRAFT-0055, GRAFT-0060, GRAFT-0061, GRAFT-0073, GRAFT-0086, GRAFT-0092, GRAFT-0104, GRAFT-0105, GRAFT-0109, GRAFT-0110, GRAFT-0112, GRAFT-0113, GRAFT-0114, GRAFT-0141, GRAFT-0142, GRAFT-0143, GRAFT-0152, GRAFT-0153, GRAFT-0196]
---

# SPEC-0002: Built-in tools

## Goal

A small, sharp tool set (lesson from Pi and mini-SWE-agent: fewer, clearer
tools beat many overlapping ones) that is safe by default.

## Tools

| Tool | Input | Notes |
|---|---|---|
| `read` | `path`, `offset?`, `limit?` | Numbered lines (Claude Code / OpenCode style); default 2000 lines |
| `write` | `path`, `content` | Creates parent dirs |
| `edit` | `path`, `edit` | `edit` uses the profile's `EditFormat`; its instructions are in the tool description |
| `ls` | `path?` | One level, dirs marked `/` |
| `glob` | `pattern`, `path?` | Respects `.gitignore` |
| `grep` | `pattern`, `path?`, `glob?` | Regex, respects `.gitignore`, `file:line: text` |
| `bash` | `command`, `timeout_secs?` | `sh -c` / `cmd /C`, workspace cwd, timeout moves it to the background or kills it (AC23) |

## Acceptance criteria

- **AC1** Every tool validates its input and returns a tool error (not a
  crash) for missing or wrongly typed fields.
- **AC2** File tools refuse paths outside the workspace, including `..` and
  absolute paths elsewhere (GRAFT-0003, avoiding "permissions are not a
  sandbox" from OpenCode/Pi reviews).
- **AC3** Tool output is capped (default 30 000 chars) with a clear
  truncation note, keeping head and tail (SWE-agent's concise-observation lesson, GRAFT-0004).
- **AC4** `bash` enforces a timeout (default 120 s, max 600 s), returns exit
  code, stdout and stderr, and never hangs the loop.
- **AC5** `read` of a binary or missing file returns an explanatory error.
- **AC6** `edit` failures (not found / ambiguous) return the strategy's error
  text so the model can retry, and leave the file unchanged.
- **AC7** `edit` and `write` record the file's previous content so a session
  can be undone (`oxgraft undo`), inspired by Cline checkpoints and Aider's
  git-based recovery (GRAFT-0005).
- **AC8** Under the `inert_reads` approval strategy, a shell command runs
  without asking only if the whole line is one known read-only command (`ls`,
  `cat`, `grep`, `find` without -exec/-delete, …; never `git`, which runs repo-configured commands)
  with no redirection, substitution, pipeline, chaining, glob, assignment,
  mutating option, or path outside the workspace, and no argument the rules
  deny reading. Deny rules still win; everything else is decided by `ordered_rules`.
- **AC9** `edit` also accepts `edits: [{old_string, new_string}, ...]`: every
  `old_string` must occur exactly once in the original file and no two may
  overlap; all replacements apply together, or (on any error, naming the edit
  number) none do.
- **AC10** `map` returns source files (Rust, Python, JS/TS, Go, JVM/.NET/Swift,
  Ruby, PHP) with their top-level definitions, files whose defined names are
  used in the most other files first, within a character budget (default 6000,
  max 40000), honouring `.gitignore`, skipping Rust test modules, and saying
  how many files were left out. It is read-only and allowed by default.
- **AC11** Output from `web_fetch` and MCP tools is wrapped in
  `<untrusted source="...">…</untrusted>` (a closing tag inside the content is
  defused), and text with common prompt-injection phrases gets a warning line.
  The system prompt tells the model never to follow instructions inside these
  blocks.
- **AC12** `web_fetch` turns HTML into Markdown-like text: headings as `#`,
  list items as `- `, links as `[text](url)` (page anchors and `javascript:`
  dropped), `<pre>` fenced with whitespace kept, table cells separated by `|`,
  named and numeric entities decoded; script, style, head, nav, footer, forms
  and comments removed. Arbitrary input never panics.
- **AC13** When `bash` output is longer than the output limit, the full output
  is written to `.oxgraft/outputs/` (the 20 newest are kept) and the truncated
  result names that file.
- **AC14** `grep` with `context: N` (0-5) shows N lines around each match:
  matches as `path:N: text`, context as `path-N- text`, separate groups split
  by `--`, overlapping groups merged.
- **AC15** `web_fetch` refuses URLs whose host is a cloud metadata name or
  resolves to a link-local, unspecified or known metadata address, on the first
  request and on every redirect (at most 5). Loopback and private addresses are
  allowed.
- **AC16** If `old_string` is not found exactly, `edit` replaces a unique run of
  whole lines that matches after ignoring trailing whitespace and a uniform
  extra indentation, indenting `new_string` the same way; ambiguous matches
  fail.
- **AC17** `read`, `edit` and `write` refuse paths that are not regular files
  (named pipes, sockets, devices) with an error instead of blocking.
- **AC18** `bash` with `background: true` starts the command and returns an id
  at once; `bash_output` returns its new output and status or stops it
  (`kill: true`); all background commands stop when the run ends.
- **AC19** After `write` or `edit` changes a `.json` or `.toml` file that no
  longer parses, the result includes a warning with the parser's error.
- **AC20** Stopping a background command (or leaving the run or chat in any
  way, including a second Ctrl-C) also stops the processes it started.
- **AC21** `bash_output` with `filter` returns only the new lines matching the
  regex; an invalid regex is an error.
- **AC22** `read` on a directory returns the directory's listing.
- **AC23** A foreground `bash` command still running at its timeout moves to
  the background registry (result: "still running after N s; moved to
  background id K …"), keeping its output so far in the result and the rest
  for `bash_output`. When the registry is full, or the command is sandboxed,
  it is killed with everything it started, as before.
- **AC24** When a background command exits, the next tool-results message
  carries one line "[background K exited with code C; last lines: …]", once
  per command; none if `bash_output` already showed its exit.
- **AC25** On Windows with a POSIX shell (Git Bash, MSYS2, Cygwin), `bash`
  passes the command in `OXGRAFT_SHELL_COMMAND` to a fixed `-c` script that
  unsets it and evaluates it, so commands over 8 KB (a 20 KB heredoc) run
  whole; elsewhere the command is the `-c` argument.
- **AC26** When a `grep`, `glob`, `web_fetch`, `bash_output` or MCP tool result
  is longer than the output limit, the full text is written to
  `.oxgraft/outputs/<stamp>-<tool>.txt` (the 20 newest are kept; a symlinked
  `.oxgraft` or `outputs` is never followed) and the result is a head-and-tail
  preview, lines over 1000 characters clipped, that names the file. `--ephemeral`
  runs write nothing and just truncate. Web and MCP output is saved inside the
  same `<untrusted>` fence as the preview, and the note says the file holds
  untrusted content.
- **AC27** A failed tool call whose cause is known reports it in the
  `tool_result` event's optional `error_kind` (omitted otherwise): `edit`
  reports `no_match`, `ambiguous_match`, `malformed_edit`, `no_change` and
  `non_utf8` (also `write`); the loop reports `not_read` and `stale_file`
  (read-before-edit, changed since read or during the approval prompt),
  `denied` (deny rule, declined approval, pre_tool hook), `unknown_tool` and
  `loop_guard` (GRAFT-0153, ADR 0010); `bash` reports `sandbox_unavailable`
  when the OS sandbox can't be set up and the command did not run (ADR 0015).
- **AC40** `diagnostics` (GRAFT-0165) talks LSP over stdio with
  `Content-Length` framing (bodies over 16 MB, header lines over 1 KB and
  malformed frames are errors): `initialize` (answering the server's
  `workspace/configuration` and registration requests), `didOpen` of the file
  (`didChange` with the full text on later calls), then collects
  `publishDiagnostics` for that file until they settle or the deadline. It
  returns a summary line, then `path:line:col severity message [code]` per
  diagnostic, 1-based, sorted by position, one line each (200 characters), at
  most 100 lines; no diagnostics before the deadline is an error.
- **AC41** (amended by SPEC-0005 AC198: none start in an untrusted
  workspace) Language servers come only from `[lsp_servers.<name>]` in the user
  config; one in a workspace's `.oxgraft/config.toml` is ignored with a warning,
  even in a trusted workspace.
- **AC42** The server program must be an absolute path or a bare name found on
  `PATH`; relative paths, relative `PATH` entries, `PATH` entries inside the
  workspace, and programs (or links to programs) inside the workspace are
  refused (inside as SPEC-0005 AC135 says). Its environment follows the MCP
  server allowlist plus `env_vars` and `env`.
- **AC43** The tool is offered only when a configured server handles an
  extension present in the workspace; entries without a command or extensions,
  and extensions claimed twice, are skipped with a warning.
- **AC44** Each call has a deadline (`timeout_secs`, default 30, at most 120);
  a server that doesn't answer is stopped. The server gets the shell's
  confinement: when the sandbox restricts shell commands, it runs inside it, and
  if the sandbox can't be applied it is not started. Dropping the tool stops the
  server and everything it started (its process group on Unix, `taskkill /T` on
  Windows) and reaps it.
- **AC50** Saved outputs in `.oxgraft/outputs/` use at most 512 MiB together
  once written: beyond it the oldest are deleted, as are all but the 20 newest
  of each kind. Copies that `bash` streams while commands run share one 512
  MiB budget per process; past it, bytes are only counted. A file still open
  for writing (for example a background command's stream copy), in this or
  another Oxgraft process, is never deleted. `--ephemeral` runs make `bash`
  write no output files either.
- **AC51** With the `hashline` edit format (GRAFT-0172, profile `hashline`),
  `read` output starts with `tag: @xxxx`: four hex digits of a hash of the
  file's content (`\r\n` counted as `\n`). An `edit` is that tag on its first
  line, then operations on the line numbers of the tagged content:
  `replace N[-M]`, `delete N[-M]`, `insert before N`, `insert after N`, with new
  text on `+` lines (a lone `+` is a blank line). All operations apply
  together against the tagged numbering; overlapping ranges, an insert
  anchored inside a replaced or deleted range, a `replace` or insert without
  `+` lines, `+` lines under `delete`, and unknown lines are `malformed_edit`;
  a line past the end is `no_match`. The file is unchanged on any error.
- **AC52** An edit whose tag is an earlier tag of that file (before the
  model's own edit or write, or before the file changed on disk) is refused
  as `stale_file`, saying why and asking for a re-read; a tag never issued for
  that file is `malformed_edit`; a file whose content no longer matches its
  latest tag is `stale_file`. Stale tags are never remapped. The edit format
  on its own also refuses a tag that doesn't match the content it is applied to.
- **AC53** Seen-line guard: an edit replacing or deleting a line, or anchored
  on one, that the model was not shown in full (outside the ranges read,
  clipped or cut from the output) is refused as `not_read`, and the reply shows
  those lines (at most 200; lines over 2,000 characters are not shown and stay
  unseen). Lines shown this way count as seen, so the same edit can be sent
  again.
- **AC54** A line edit to a file with no tag in this session (not read, or
  read before a resume) is refused as `not_read`. Failed line edits don't
  carry the search/replace "closest match" hint.
- **AC55** A successful line edit replies with the new tag and the changed
  lines with their new numbers (at most 40); later edits may use them without a
  re-read. Lines kept from the old content keep their seen state; new lines
  count as seen. `write` replies with the new tag (every line seen);
  `old_string`/`edits` edits still work and reply with the new tag, the changed
  region counting as seen only if all of the replaced region had been.
- **AC56** The binary wraps `read`, `write` and `edit` this way only when the
  profile's edit format is `hashline`; with other profiles their output is
  unchanged.
- **AC60** An MCP tool result that the server marks `isError` is fenced as
  untrusted data like a successful one (and saved fenced when oversized); an
  error with no text says so.
- **AC65** A foreground command moved to the background at its timeout
  (AC23) reports its exit (exit notice, `bash_output`) only once the pipes
  still open when it moved reach end of file, or after the same grace period
  as a command started with `background: true` (AC24).
- **AC66** The lines a refused line edit reveals (AC53) stay within the tool
  output limit (`max_output_chars`) as well as the 200-line cap; only the lines
  shown count as seen, and the reply says how many unseen lines were left out.
- **AC70** `diagnostics_after_edit = true` (GRAFT-0175; default false; user
  config or a trusted workspace, ignored with a warning elsewhere; off in an
  untrusted workspace, SPEC-0005 AC198) makes the
  binary wrap `edit` and `write` (after the hashline wrappers, when those
  apply); off, their output is unchanged. It needs `[lsp_servers]`, uses the
  same servers as `diagnostics` (one per server entry, started on first use,
  shared, same confinement and environment rules as AC42/AC44); approval
  rules for `diagnostics` apply per edit (AC80).
- **AC71** After a successful `edit` or `write` of a file whose extension a
  configured server handles, the file's text is sent to that server and its
  diagnostics are collected as in AC40, waiting at most
  `diagnostics_after_edit_ms` (default 2000, clamped to 100-10000).
- **AC72** If the file has errors, the result gets a blank line and
  `[diagnostics after edit: N error(s)]`, then one `path:line:col error message
  [code]` line per error (AC40 format), at most 10 lines and about 2,000
  characters, then `… K more not shown` if any were cut. Warnings, information
  and hints are not appended. No errors: nothing is appended.
- **AC73** Nothing is appended, and the edit's result is otherwise unchanged,
  when the edit failed, no server handles the file, the server can't start
  (sandbox unavailable included) or fails, or nothing arrives within the wait;
  the wait never runs past the bound. A server still answering `initialize`
  when the wait ends is kept for later calls until its own `timeout_secs`
  passes, then stopped.
- **AC74** `oxgraft config` shows `diagnostics_after_edit` as `off` or
  `on (wait N ms)`.
- **AC80** Each wrapped edit first asks the approval policy in effect for
  that call (in chat, the current `/mode`'s, including deny rules a `/resume`
  adds) about `diagnostics` with the edited path. Turning the setting on counts
  as consent where no rule names `diagnostics`; only `Allow` runs the check.
  `Ask` (e.g. a rule `diagnostics = ask`) or `Deny` skips it silently: an edit
  never prompts and never starts a server then. When the starting policy doesn't
  allow it, a warning says the feature is paused.
- **AC81** Language servers (for `diagnostics` and after edits) are stopped,
  with everything they started, by the same kill-all path as shell commands: a
  second Ctrl-C, SIGTERM or SIGHUP doesn't leave them running (Unix).
- **AC82** A server that fails to start or to answer `initialize` (AC73) is not
  started again by later edits in the session; a successful `diagnostics` call
  for it clears that.
- **AC83** With `grep_symbols = true` (GRAFT-0189, trial; default false),
  `grep` puts a line `@@ in <definition>` before a hit in a Rust, Python, JS/TS, Go, C-family (C/C++, Java, Kotlin,
  C#, Swift, Scala, Dart, Objective-C), Ruby or PHP file whose enclosing
  definition differs from the previous hit's in that file, and `@@ (top
  level)` when a later hit has none. The definition is the nearest line above
  the hit, within 1,000 lines, that is indented less than every non-blank,
  non-comment line between them and looks like a definition (`fn`, `impl`,
  `class`, `def`, `func`, a typed method, …); labels are at most 80
  characters. Every other line of the result is unchanged, so deleting the
  `@@ ` lines gives the plain output; the header lines count toward the
  500-line cap. Other file types get none. The tool description mentions the
  headers only when the setting is on. `oxgraft config` shows `grep_symbols`.
- **AC84** (review fix 385, amends AC83) `grep` shows hits while their
  output lines (with `@@` headers, context lines and `--` separators) fit in
  500 lines, a hit only together with the lines before it, and the closing
  `… N more matches` line counts the hits not shown (not output lines), so
  hits shown plus N is the number of matching lines.
- **AC85** (GRAFT-0196) When `grep` left files unsearched (over 5 MB,
  unreadable, or a directory the walk couldn't read), its result ends with one
  line `(search incomplete: skipped <counts by reason>: <up to three paths>)`,
  with `; …` when more were skipped, and a search with no hits says `no
  matches for <pattern> in the files searched` instead of `no matches for
  <pattern>`. It is not an error. Binary files and errors in ignore files are
  not counted.
- **AC86** (GRAFT-0196) A `grep` that skipped nothing returns exactly what it
  did before; the note comes after any `… N more matches` line and is not
  cut by the output cap.
- **AC87** (GRAFT-0196) A `bash` command ended by a signal reports `exit code:
  signal N (SIGNAME): killed, output may be incomplete` (the name for signals
  numbered alike on Linux and macOS), instead of `exit code: signal`.
- **AC88** (GRAFT-0196) A `bash` exit status of 129-159 is reported as
  `exit code: <status> (128+N: probably killed by SIGNAME; output may be
  incomplete)`, since that is how a shell reports a child killed by signal N;
  other statuses are unchanged.
- **AC89** (review fix 410, amends AC88) Only on Unix is an exit status of
  129-159 read as 128+N; on Windows, which has no signals, it is reported
  as the bare number (`exit code: 137`).
- **AC90** (review fix 411, amends SPEC-0005 AC58) The tools open skill,
  command and agent files that must be regular files with `O_NOCTTY` as
  well as non-blocking on Unix, so a terminal swapped in between the type
  check and the open never becomes Oxgraft's controlling terminal.
- **AC91** (review fix, iteration 559, amends AC2) A symbolic link on the
  path whose target does not exist (a dangling link) is followed by hand:
  its target is resolved like any other path and checked against the
  workspace, so `write`, `edit` and `read` through a dangling link that
  points outside the workspace are refused ("outside the workspace") and
  nothing is created there; a dangling link to a path inside the workspace
  writes its target. A link loop is refused. `write` and `edit` also refuse
  to write when the resolved path has become a symbolic link (fail closed).
- **AC92** (review fix, iteration 560) A single `old_string` edit counts
  overlapping repeats as more than one match (`aa` in `aaa`) and fails as
  ambiguous, as the `edits` batch does; `replace_all` keeps replacing
  non-overlapping matches.
- **AC93** (review fix, iteration 561, amends AC1) `read` accepts any
  non-negative `offset` and `limit`: the line arithmetic saturates, so a huge
  `limit` reads to the end and a huge `offset` is reported as past the end,
  never a panic.
- **AC94** (review fix, iteration 574, extends AC92 to the edit formats)
  `search_replace` and `search_replace_tolerant` count overlapping
  occurrences of a SEARCH text (`x\nx` is in `x\nx\nx` twice), so a SEARCH
  text that matches in two overlapping places is `Ambiguous`, never applied
  at the first.
- **AC95** (review fix, iteration 575) When `search_replace_tolerant`
  re-indents a replacement, the file's indentation is taken from the line
  that matched the first non-blank SEARCH line, so a SEARCH block starting
  with a blank line keeps the replacement's indentation.
- **AC96** (review fix, iteration 576) `apply_patch` takes a unified-diff
  header (`@@ -1,3 +1,3 @@`, with or without a section name after it) as a
  plain `@@`. A hunk that ends in blank context lines and matches nowhere is
  matched once more without them (a stray blank line before `*** End Patch`
  or at the end of the patch); it must still match exactly one place.
- **AC97** (GRAFT-0206) When an edit fails because its old text is not
  found, and its new text (trimmed, at least 20 non-blank characters, not
  part of the old text) occurs exactly in the file in one to three places
  while the old text does not, the failure says `The new text is already in
  `<path>` (line N); this edit may already have been applied. Read those
  lines before retrying.` in place of the closest-match lines. This holds for
  `old_string` edits, for each not-found entry of batched `edits` (every
  such entry is listed) and for SEARCH/REPLACE blocks and apply_patch hunks
  (their REPLACE side and new lines). The `error_kind` stays `no_match`;
  hashline edits do not get the note.
- **AC98** (GRAFT-0206) The note is never given when the new text is not
  exactly in the file (no whitespace or punctuation tolerance), is shorter
  than 20 non-blank characters, is part of the old text, occurs in more than
  three places, or when the old text is in the file. It holds line numbers
  only, never file content.
- **AC99** (GRAFT-0206) A file the approval rules deny reading never gets
  the note: the edit is refused before the tool runs (the read-before-edit
  guard, GRAFT-0028), so neither the note nor any of the file's lines reach
  the model.
- **AC100** (GRAFT-0207) When an `old_string` (single or in batched
  `edits`), a SEARCH text (`search_replace`, after
  `search_replace_tolerant`'s other tiers) or an `apply_patch` hunk's
  context and `@@` anchor match nowhere, they are matched once more with
  typographic punctuation read as ASCII on both sides, one character for
  one: dashes U+2010-2015 and U+2212 as `-`, quotes U+2018-201B as `'` and
  U+201C-201F as `"`, and U+00A0, U+2002-200A, U+202F, U+205F, U+3000 as a
  space. The new text is inserted as given and nothing outside the matched
  span (or hunk lines) changes; the `edit` result says the match was made
  this way. Exact matches never take this path; hashline edits are not
  affected.
- **AC101** (GRAFT-0207) That match applies only if it is in exactly one
  place (overlapping matches count; `replace_all` does not widen it); two
  or more fail as the edit failed before (not found), and nothing is
  written.
- **AC102** (review fix, iteration 601; amends AC100) An `old_string` that
  is not in the file exactly and matches more than one place with
  whitespace tolerance (GRAFT-0086) fails `ambiguous_match`, file
  unchanged; the typographic tier is tried only when the whitespace tier
  matches nowhere.
- **AC103** (review fix, iteration 601; amends AC100) A typographic match
  does not apply when the new text, read as ASCII, holds the old text and
  more, and the file already reads as the new text around the match (an
  edit that added text next to its old text, replayed): `old_string`,
  batched `edits`, SEARCH/REPLACE blocks and `apply_patch` hunks (whose
  added lines already follow the matched lines) fail as not found, so the
  AC97 note can say the edit looks applied. An edit whose new text is no
  longer than its old text is not affected.
- **AC104** (review fix, iteration 602; amends AC100) When an `apply_patch`
  hunk applies (any tier), each of its context lines (` ` or a bare empty
  line) keeps the file's own text at the matched place: its typographic
  punctuation and trailing whitespace stay; only `+` lines go in as given.
- **AC105** (review fix, iteration 603; amends AC100) The typographic tier
  costs about one scan of the file: when neither the file nor the old text
  has a character the table changes it answers "not found" without copying
  anything; otherwise it builds the ASCII reading once per edit call (once
  for all entries of a batch) and maps a span back by walking the file,
  with no per-byte offset table. On a 10 MB ASCII file a failing edit
  spends less than half its time in this tier.
- **AC106** (review fix, iteration 604; amends AC97) The AC97 note is given
  only when the file line that most resembles a line of the old text
  (trimmed, 4 characters or more; at least half of their character pairs in
  common) lies within, or next to, a place where the new text was found, or
  when no line resembles it that much. Otherwise the new text is there for
  another reason, and the failure shows the closest-match lines around that
  line (numbered, as GRAFT-0035's hint does) in place of the note.
- **AC107** (review fix, iteration 640; amends AC2 and AC91) `read`, `write`
  and `edit` open the path `resolve` chose without looking it up by name a
  second time: relative to a handle on the workspace root, one directory
  handle at a time, following no symbolic link (`resolve` already followed
  every link, so a link met now was put there since). On Linux the
  directories are opened with `openat2(RESOLVE_BENEATH |
  RESOLVE_NO_SYMLINKS | RESOLVE_NO_MAGICLINKS)`, falling back to the walk
  below when that fails (kernels before 5.6, seccomp filters); elsewhere
  on Unix each directory is opened with `openat(O_DIRECTORY | O_NOFOLLOW)`
  in the previous one, and `write` creates missing parents the same way
  (`mkdirat`). The file is opened with `O_NOFOLLOW` in its parent's
  handle, and that handle's real path (`/proc/self/fd`, `F_GETPATH` on
  macOS), checked before and after, must be the resolved path's parent
  (where it can be read). Otherwise the tool fails ("changed while it was
  being opened ...; not written") and nothing is written, so a directory
  swapped for a link by a concurrently running (even sandboxed) command
  never sends a write outside the workspace or to another place in it.
  `edit` reads and writes through one handle; `write` reads the old text
  and writes through handles opened this way. On Windows (no `openat`)
  every directory on the way is checked not to be a link or junction
  before and after the open, the file is opened without following a
  reparse point, and its canonical path must be the resolved path; a swap
  and a swap back between those checks is not caught (residual risk).
- **AC108** (review fix, iteration 640) `write` and `edit` refuse a path
  that reaches a protected path (`.git` at any depth, `.oxgraft/`,
  `.github/workflows/`, `.agents/`, `.claude/`, `.gemini/`, `.mcp.json`,
  `AGENTS.md`, `CLAUDE.md`, `GEMINI.md`; the core's protected-path list)
  only through a symbolic link: the approval was asked for another path,
  and the link may have been swapped in after it. The error names the real
  path; naming it directly goes through the protected-path approval as
  usual. Links between unprotected paths are unaffected.
- **AC109** (review fix, iteration 641; extends GRAFT-0092) `read`, `edit`
  and `write` never block on a named pipe, socket or device swapped in
  after their type check: the file is opened non-blocking (`O_NONBLOCK |
  O_NOCTTY`; a pipe with no reader fails to open for writing), its type
  is checked on the opened handle, and anything but a regular file is
  refused ("not a regular file").
- **AC110** (review fix, iteration 640) Writes still replace the content
  in place (truncate and write through the opened handle), so a file's
  mode, owner and hard links are kept, as before.
- **AC111** (review fix, iteration 642) When `edit` cannot open the file it
  says why: a directory "is a directory", a file it may not read "cannot
  read", a file it may read but not write "cannot write"; only a missing
  file (or a missing parent) "does not exist; use `write` to create it".
- **AC113** (review fix, iteration 645; amends SPEC-0006 AC9) git's
  `GIT_CONFIG_COUNT`, `GIT_CONFIG_KEY_<n>` and `GIT_CONFIG_VALUE_<n>` are
  one unit for the secret filter of `bash`, custom tools and Oxgraft's
  checks (`verify_command`, `--until`): `GIT_CONFIG_KEY_<n>` holds a config
  key, not a secret, so its name alone never hides it. The whole set,
  `GIT_CONFIG_COUNT` included, is hidden when one entry may hold a
  credential: a key `http.extraHeader` (any URL), `credential.*` other than
  `interactive` and `useHttpPath`, a key whose last part contains `token`,
  `secret`, `pass` or `credential`, or a key or value holding a URL with a
  user name and password (any user name for http and https). Otherwise
  all of it is kept, so git sees a complete set and starts either way.
  Listing `GIT_CONFIG_COUNT` in `OXGRAFT_SHELL_ENV_KEEP` keeps all of it.
- **AC114** (review fix, iteration 646) Every `bash` command runs in its
  own process group on Unix, sandboxed or not, a custom tool's included.
  When one is killed at its timeout or on Ctrl-C, the whole group is
  killed; on Windows the process tree is ended with `taskkill /T /F`.
  A command that exits normally still leaves what it started in the
  background running (unless it is a writing subagent's, SPEC-0003 AC71).
  A process that leaves the group (`setsid`) is not covered, except under
  bubblewrap, whose PID namespace ends with the command. Not tested: macOS
  Seatbelt (`sandbox-exec` execs the shell, so the group is the same).
- **AC115** (review fix, iteration 647; Codex's apply_patch grammar)
  Consecutive `@@` lines in an `apply_patch` hunk narrow successively: each
  anchor is sought after the line the previous one matched. An anchor
  matches lines equal to it once both are trimmed and, only when there are
  none, lines that contain it. A hunk with no old lines (a pure insertion)
  goes right after the line its last anchor matched, and fails as ambiguous
  (`ambiguous_match`, file unchanged) when its first anchor matches more
  than one line; an anchor that matches nowhere after the previous one
  fails as not found.
- **AC116** (review fix, iteration 648) When `old_string` matches only with
  whitespace tolerance (AC16), the leading and trailing newlines that were
  trimmed off it are trimmed off `new_string` too (as many as both have),
  so a pair like `"\nfoo()\n"` to `"\nbar()\n"` adds no blank line.
- **AC117** (review fix, iteration 649) `bash` output kept in memory (head
  and tail of each stream) is decoded as one text when nothing between them
  was dropped, so the result and the saved full output never get U+FFFD for
  a character on the head/tail boundary; when bytes were dropped, the head
  and tail are cut back to whole characters at the gap.
- **AC118** (review fix, iteration 650; extends AC109) The `hashline` edit
  wrapper reads the current file the same way: opened without blocking and
  only if the opened handle is a regular file, so a FIFO swapped in never
  hangs the session.
- **AC119** (bug fix, iteration 714) `bash_output` never shows U+FFFD for
  a character that was split between reads: a UTF-8 sequence cut off at
  the end of the new output (at most 3 bytes) is held back until the next
  call, and shown as it is (decoded lossily) once the command has ended;
  the rest of a character whose start was dropped from the buffer counts
  as dropped. Each pipe holds back the start of a character cut off at the
  end of a read until its next read (or its end), so stdout and stderr
  sharing the buffer, or a command moved to the background (GRAFT-0141)
  mid-character, never split one either.
- **AC125** (GRAFT-0211, trial; iteration 721; amends AC114) With
  `stop_leftovers = true`, in `chat` only, an unconfined foreground `bash`
  command (a custom tool's included) is waited for on Unix without reaping
  its shell (`waitid` with `WNOWAIT`). When the shell has exited, its
  process group is checked once: if no live process is left in it, the
  shell is reaped as before; if some are (`server &`, `nohup … &`,
  `disown`, `( … ) &`), the shell is kept unreaped and the group is
  recorded, and those processes keep running between turns.
- **AC126** (GRAFT-0211) When the chat session ends (`/exit`, end of
  input, a second Ctrl-C, SIGTERM or SIGHUP, or an early return or panic,
  through `kill_all` and `StopOnDrop`), each recorded group gets SIGTERM,
  then, once every group is empty or at most 500 ms later, SIGKILL, and
  the kept shells are reaped. With nothing recorded this adds no delay.
  `/clear` and `/resume` don't end the session for this purpose.
- **AC127** (GRAFT-0211) A command that left processes running ends its
  result with `[left running in its process group: N process(es) (pid …);
  … kept between turns and stopped when the session ends; stop … sooner
  with `kill` if no longer needed]`, naming at most 10 pids.
- **AC128** (GRAFT-0211) No process outside the command's own group is
  ever signalled: the kept shell is a zombie whose pid is the group id, so
  the id can't be given to another process or group until the shell is
  reaped, which happens only after the group was signalled. Groups that
  have emptied are reaped when the next leftover is recorded, so zombies
  don't pile up. Membership is read from `/proc` on Linux and from `ps`
  elsewhere; where `ps` can't be run the group is recorded without a note
  (stopping it later is still safe).
- **AC129** (GRAFT-0211) Off by default. User config or a trusted
  workspace only (an untrusted workspace's setting is ignored with a
  warning). `run` (interactive or not) keeps AC114's behaviour, so a CI
  script's server can outlive the run. Unaffected: sandboxed commands
  (bubblewrap's PID namespace ends with the command; under Seatbelt they
  keep AC114's behaviour), a writing subagent's commands (killed when
  they end, SPEC-0003 AC71), and `background: true` commands, which are
  stopped as before.
- **AC130** (documentation, GRAFT-0211) What is not caught: a process that
  leaves the group (`setsid`, a daemon that double-forks and calls
  `setsid`, a shell with job control `set -m`, `systemd-run`, a container
  started with `docker run -d`, anything that calls `setpgid`), which no
  process-group mechanism can see without `unsafe` (a child subreaper or a
  cgroup is future work). On Windows nothing changes: a Job Object needs
  `unsafe` Win32 calls, so leftovers there keep running after the session
  as before.
- **AC131** (review fix, iteration 753; amends AC119) A command moved to
  the background (GRAFT-0141) after one of its pipes had already ended
  keeps that stream's last bytes, a character cut off at its end included
  (shown lossily), in its foreground result: before, up to 3 bytes were
  moved to the background buffer's hold-back for that pipe, which nothing
  flushed once the pipe had closed, so they were lost. Only streams still
  open hand their cut character to the background output.
- **AC132** (GRAFT-0218) A stdio MCP server is stopped in the MCP
  specification's order (lifecycle, Shutdown): its stdin is closed and it
  gets 1 s (`mcp::STOP_GRACE`) to exit; only if it, or anything else in its
  process group, is still running then does the group get `SIGTERM` and
  another 1 s; then `SIGKILL`. A server that exits on stdin EOF with
  nothing left in its group receives no signal. The server stays unreaped
  until the last signal, so the group id can't be reused meanwhile
  (SPEC-0005 AC174). On Windows: stdin closed, up to 1 s, then
  `taskkill /T /F` as before. Applies when a client is dropped, including
  after a failed `initialize` or `tools/list`; calls made once the stop has
  begun fail at once.
- **AC133** (GRAFT-0218) Shutdown stays bounded and fails closed: a server
  that ignores both stdin EOF and `SIGTERM` is killed with its process
  group (its children included) about 2 s after the stop began, never
  later than 2 s plus the time to send `SIGKILL` and reap. A server that
  leaves the group (`setsid`) escapes, as before (AC130).
- **AC134** (GRAFT-0218) Servers stop in parallel: each dropped client
  stops its server on its own thread, so ending a session with several
  slow servers takes about 2 s, not 2 s per server. When a `run` or `chat`
  ends, and before the `oxgraft` process exits, every server still running
  or stopping is stopped and waited for (`mcp::stop_servers`), so none
  outlives Oxgraft. A second Ctrl-C, `SIGTERM` or `SIGHUP` to Oxgraft
  still sends `SIGKILL` to every server group at once (`kill_all`).
  Language servers are unchanged (still `SIGKILL` at once): LSP has its own
  `shutdown`/`exit` handshake, left to a separate graft.
- **AC135** (review fix, iteration 903; GRAFT-0218; amends AC132) On
  Windows the server's process tree is always ended with `taskkill /T /F`
  after the up-to-1 s wait, also when the server exited on stdin EOF, so
  helpers it started (`npx` → `node`) do not outlive it (before GRAFT-0218
  the tree was always ended). Its pid can't have been reused meanwhile: the
  client keeps the process handle open (unreaped) until after `taskkill`.
  `taskkill` on a server already gone fails harmlessly.
- **AC136** (review fix, iteration 904; GRAFT-0218; amends AC133-AC134)
  Stopping never waits for a call writing to the server's stdin: a call
  stuck on a full pipe (the server stopped reading) holds stdin, so the stop
  closes stdin only once it is free and otherwise goes on to `SIGTERM` and
  `SIGKILL` the group, which makes the stuck write fail. Dropping a client
  and `mcp::stop_servers` return at once / within the AC133 bound (about
  2 s), never hang; calls fail at once once the stop has begun.
  `mcp::stop_servers` also waits for a client dropped while it runs (a stop
  being set up is counted before the server is taken out of its client),
  looping until no stop is left or being set up.
- **AC137** (review fix, iterations 912-913; related to GRAFT-0219; extends
  AC60) Error text an MCP server supplies when a tool call fails, over
  either transport (a JSON-RPC `error.message`, followed by `error.data`
  when present, or the body of an HTTP error status), reaches the model the
  way an `isError` result does: fenced as `<untrusted source="MCP tool …">`,
  bounded by `max_output_chars`, and, when longer, saved in full (fenced)
  under `.oxgraft/outputs/` with the usual note. Oxgraft's own framing
  (``MCP server `x`: tools/call: the server returned an error:``, or
  `… HTTP 500: …`) stays outside the fence; an error with no message or
  data says so without a fence; errors Oxgraft writes itself (timeouts,
  a stopped server, a malformed reply) are unchanged and unfenced; the
  result carries no `error_kind`, as before. Where the same error becomes
  a plain message (connection warnings, `Client::request`), the server's
  text is cut at 300 characters.
- **AC138** (review fix, iteration 916; extends AC137) The same holds when a
  tool call over HTTP finds its session expired and reconnecting fails:
  the server's text from the new `initialize` (an HTTP error body or a
  JSON-RPC error) or from the `notifications/initialized` post (an HTTP
  error body) reaches the model fenced, bounded and saved as in AC137,
  with Oxgraft's framing (``MCP server `x`: session expired and
  reconnecting failed: MCP server `x`: HTTP 500: the server returned an
  error:``) outside the fence. No tool result embeds server text in
  Oxgraft's own error string. Server text containing `</untrusted>` (any
  case) cannot close the fence: inside it `<untrusted`/`</untrusted` gain a
  `_`. Where a request error becomes a plain message (connection warnings
  at startup, `Client::request`), the server's text is still cut at 300
  characters and its `<untrusted`/`</untrusted` are defused the same way,
  so it cannot pose as a fence tag.
- **AC139** (review fix, iteration 943; amends AC8) Under `inert_reads` an
  option is read after quote removal (`sort '-o' f`), a GNU long option is
  read when abbreviated (`sort --out=f`, `--o f`, `--co=prog`), and a cluster
  of short options is read letter by letter (`sort -uo f`, `tree -no f`,
  `tree -RH .`): each of these writes a file or runs a program, so it asks.
  `sort -u`, `sort -rn` and `tree -L 2` stay inert. Learned from letta-code
  v0.34.111, which fixed the same gaps in its read-only list.
- **AC140** (review fix, iteration 946; after Kimi Code 2.10.2, clean-room)
  Each message a stdio MCP server writes (one line, newline not counted) is
  bounded by the same limit as an HTTP reply (64 MiB). The reader never
  holds more than the limit of one message: a message over it, or output
  that never ends its line, fails every pending request with Oxgraft's own
  error (``MCP server `x`: tools/call: a message is over the 64 MiB limit
  for MCP messages over stdio; the server was stopped``), later calls fail
  at once as for any stopped server, and the server is stopped as in
  AC132-AC136 (stdin EOF, then `SIGTERM`, then `SIGKILL` to its group), so
  it cannot keep streaming. Messages up to the limit are unchanged. A stdio
  server's stderr is not read (it goes to the null device).
- **AC141** (review fix, iteration 947; after crush v1.1.0 and vtcode
  0.193.0) Tool output shows a known secret as `<secret-hidden>`
  (`oxgraft_seams::SECRET_PLACEHOLDER`, ADR 0021), so a model that writes
  back text it read would replace the real value with the marker. `write`
  and `edit` (every input form, `edits` included) refuse a change that
  leaves more occurrences of the marker in the file than it has now (a new
  file has none). The file is left unchanged and no snapshot is taken; the
  error says the text holds a placeholder for a hidden secret, that the
  real value can't be written back through it, and to change the other
  lines instead (e.g. with `edit`) or ask the user. A change that keeps the
  count (an edit elsewhere in a file that already holds the marker) is
  allowed. Masking itself is unchanged.
- **AC142** (review fix, iteration 950; after mistral-vibe 3.2.5, behaviour
  only) On Windows the shell is the first `sh.exe` found in an absolute
  `PATH` directory outside the directory Oxgraft runs in (by the rule of
  `util::reaches`), then Git for Windows' install paths, then PowerShell. A
  relative `PATH` entry (`.`, `bin`) or one inside the workspace is skipped,
  as for MCP servers (SPEC-0005 AC75) and header helpers, so a repository
  cannot plant the shell every command, hook and check runs in.
  `OXGRAFT_SHELL` still wins.


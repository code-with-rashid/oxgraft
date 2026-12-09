//! Line-addressed edits pinned to a per-file snapshot tag, with a seen-line
//! guard (GRAFT-0172, after oh-my-pi's "hashline" edit mode at v19.4.9).
//!
//! `read` shows numbered lines plus `tag: @1a2b`, four hex digits of a hash of
//! the file's content. An edit names that tag and line operations:
//!
//! ```text
//! @1a2b
//! replace 12-14
//! +new line 12
//! insert after 20
//! +added line
//! delete 30-31
//! ```
//!
//! The model never retypes the old text. The edit format alone checks the tag
//! against the content it is applied to. The rest needs state across tool
//! calls, which the `EditFormat` seam does not carry, so it lives in thin
//! wrappers around the built-in `read`, `write` and `edit` tools
//! ([`wrap_tools`]); the binary installs them when this format is selected.
//! They add the tag to `read` output, refuse an older tag with `stale_file`,
//! refuse edits touching lines the model was never shown in full with
//! `not_read` (showing those lines), and reply with the new tag after an edit.
//!
//! Clean-room: designed from oh-my-pi's documentation and our review notes
//! (`learning/harnesses/oh-my-pi.md`); no code or prompt text copied.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use oxgraft_seams::{
    Action, EditError, EditFormat, Origin, Provenance, Seam, Strategy, StrategyInfo, Tool, ToolContext, ToolErrorKind,
    ToolOutput, ToolSpec,
};
use serde_json::Value;

/// The strategy id, for profiles and for the binary deciding to wrap tools.
pub const ID: &str = "hashline";

/// At most this many lines are revealed by one refused edit.
const MAX_REVEAL: usize = 200;
/// Lines longer than this can't be shown in full, so the guard keeps them unseen.
const MAX_REVEAL_CHARS: usize = 2_000;
/// Room kept for the refusal's own wording within `max_output_chars`.
const REVEAL_MESSAGE_ROOM: usize = 400;
/// At most this many changed lines are echoed after a successful edit.
const MAX_ECHO: usize = 40;
/// Earlier tags remembered per file, to tell "stale" from "wrong tag".
const MAX_EARLIER: usize = 32;

/// Line-number edits anchored to a snapshot tag.
#[derive(Debug, Clone, Copy, Default)]
pub struct Hashline;

static INFO: StrategyInfo = StrategyInfo {
    id: ID,
    seam: Seam::EditFormat,
    summary: "Line-number edits (replace/insert/delete) pinned to the per-file snapshot tag `read` shows; \
              stale tags and edits to lines never shown in full are refused.",
    provenance: Provenance {
        origin: Origin::CleanRoom,
        harness: Some("oh-my-pi"),
        license: Some("MIT"),
        graft: Some("GRAFT-0172"),
        notes: "oh-my-pi's hashline mode (v19.4.9): snapshot tag + line-addressed ops + seen-line guard. \
                Re-implemented from its docs; simpler grammar, no stale-tag remapping (fails closed).",
    },
};

impl Strategy for Hashline {
    fn info(&self) -> &StrategyInfo {
        &INFO
    }
}

impl EditFormat for Hashline {
    fn apply(&self, original: &str, edit: &str) -> Result<String, EditError> {
        let parsed = parse(edit)?;
        if parsed.tag != snapshot_tag(original) {
            return Err(EditError::Malformed(format!(
                "snapshot tag @{} does not match the file's current content; read the file again and use the tag it shows",
                parsed.tag
            )));
        }
        apply_ops(original, &parsed.ops).map(|(text, _)| text).map_err(EditError::Malformed)
    }

    fn instructions(&self) -> &'static str {
        "Edit by line number. `read` shows numbered lines and the file's snapshot tag (`tag: @1a2b`). \
         `edit` starts with that tag on its own line, then one or more operations using the line numbers \
         you were shown:\n\
         ```\n@1a2b\nreplace 12-14\n+new text for lines 12 to 14\n+another new line\ninsert after 20\n+added line\n\
         insert before 3\n+added line\ndelete 30-31\n```\n\
         Put new text on `+` lines, exactly as it should appear after the `+` (a blank line is a lone `+`); \
         never repeat the old text. A range is `N` or `N-M`. All numbers refer to the file as tagged; the \
         operations apply together and must not overlap. A successful edit replies with the new tag and the \
         changed lines with their new numbers: use those for the next edit. An edit with an old tag, or one \
         touching lines you have not been shown in full, is refused (the missing lines are shown; check them \
         and retry)."
    }
}

// ------------------------------------------------------------------ format

/// The snapshot tag of `text`: four hex digits of its FNV-1a hash, after
/// `\r\n` is folded to `\n` (as `edit` does before applying).
pub fn snapshot_tag(text: &str) -> String {
    let h = fnv(text);
    format!("{:04x}", (h ^ (h >> 16) ^ (h >> 32) ^ (h >> 48)) & 0xffff)
}

fn fnv(text: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut bytes = text.bytes().peekable();
    while let Some(b) = bytes.next() {
        if b == b'\r' && bytes.peek() == Some(&b'\n') {
            continue;
        }
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// One line operation. Line numbers are 1-based, ranges inclusive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    Replace { from: usize, to: usize, body: Vec<String> },
    Delete { from: usize, to: usize },
    InsertBefore { at: usize, body: Vec<String> },
    InsertAfter { at: usize, body: Vec<String> },
}

impl Op {
    /// The lines the model must have seen: the replaced or deleted range, or the anchor.
    fn touched(&self) -> std::ops::RangeInclusive<usize> {
        match self {
            Op::Replace { from, to, .. } | Op::Delete { from, to } => *from..=*to,
            Op::InsertBefore { at, .. } | Op::InsertAfter { at, .. } => *at..=*at,
        }
    }

    fn body_mut(&mut self) -> Option<&mut Vec<String>> {
        match self {
            Op::Replace { body, .. } | Op::InsertBefore { body, .. } | Op::InsertAfter { body, .. } => Some(body),
            Op::Delete { .. } => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parsed {
    /// Lowercase hex, without the `@`.
    pub tag: String,
    pub ops: Vec<Op>,
}

fn malformed(msg: impl Into<String>) -> EditError {
    EditError::Malformed(msg.into())
}

fn number(s: &str) -> Option<usize> {
    let s = s.trim();
    (!s.is_empty() && s.len() <= 9 && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse().ok()).flatten()
}

fn range(s: &str) -> Option<(usize, usize)> {
    let s = s.trim();
    let split = ["..", "-", "\u{2013}"].iter().find_map(|sep| s.split_once(sep));
    let (a, b) = match split {
        Some((a, b)) => (number(a)?, number(b)?),
        None => (number(s)?, number(s)?),
    };
    (a >= 1 && b >= a).then_some((a, b))
}

/// Parse an edit: the tag line, then operations with their `+` lines.
pub fn parse(edit: &str) -> Result<Parsed, EditError> {
    let mut lines = edit.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l));
    let first = lines.by_ref().find(|l| !l.trim().is_empty()).unwrap_or("");
    let head = first.trim();
    let head = head.strip_prefix("tag:").map(str::trim_start).unwrap_or(head);
    let tag = head
        .strip_prefix('@')
        .filter(|t| t.len() == 4 && t.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(str::to_ascii_lowercase)
        .ok_or_else(|| {
            malformed(format!("the edit must start with the file's snapshot tag (e.g. `@1a2b`), got {first:?}"))
        })?;
    let mut ops: Vec<Op> = Vec::new();
    for line in lines {
        if let Some(text) = line.strip_prefix('+') {
            let Some(body) = ops.last_mut().and_then(Op::body_mut) else {
                return Err(malformed(format!("`+` line outside a replace or insert: {line:?}")));
            };
            body.push(text.to_string());
            continue;
        }
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        let lower = t.to_ascii_lowercase();
        let bad = || {
            malformed(format!(
                "unrecognised line {t:?}; expected `replace N-M`, `delete N-M`, `insert before N`, `insert after N` \
                 or a `+` line of new text"
            ))
        };
        let op = if let Some(r) = lower.strip_prefix("replace ") {
            let (from, to) = range(r).ok_or_else(bad)?;
            Op::Replace { from, to, body: Vec::new() }
        } else if let Some(r) = lower.strip_prefix("delete ") {
            let (from, to) = range(r).ok_or_else(bad)?;
            Op::Delete { from, to }
        } else if let Some(n) = lower.strip_prefix("insert before ") {
            Op::InsertBefore { at: number(n).filter(|&n| n >= 1).ok_or_else(bad)?, body: Vec::new() }
        } else if let Some(n) = lower.strip_prefix("insert after ") {
            Op::InsertAfter { at: number(n).filter(|&n| n >= 1).ok_or_else(bad)?, body: Vec::new() }
        } else {
            return Err(bad());
        };
        ops.push(op);
    }
    if ops.is_empty() {
        return Err(malformed(
            "no operations after the tag; use `replace`, `delete`, `insert before` or `insert after`",
        ));
    }
    for op in &ops {
        match op {
            Op::Replace { from, to, body } if body.is_empty() => {
                return Err(malformed(format!(
                    "`replace {from}-{to}` has no `+` lines; use `delete {from}-{to}` to remove lines"
                )));
            }
            Op::InsertBefore { at, body } | Op::InsertAfter { at, body } if body.is_empty() => {
                return Err(malformed(format!("the insert at line {at} has no `+` lines")));
            }
            _ => {}
        }
    }
    // Replaced and deleted ranges must be disjoint; an insert's anchor must not be inside one.
    let removed: Vec<(usize, usize)> = ops
        .iter()
        .filter_map(|op| match op {
            Op::Replace { from, to, .. } | Op::Delete { from, to } => Some((*from, *to)),
            _ => None,
        })
        .collect();
    for (i, a) in removed.iter().enumerate() {
        if let Some(b) = removed[i + 1..].iter().find(|b| a.0 <= b.1 && b.0 <= a.1) {
            return Err(malformed(format!(
                "lines {}-{} and {}-{} overlap; merge them into one operation",
                a.0, a.1, b.0, b.1
            )));
        }
    }
    for op in &ops {
        if let Op::InsertBefore { at, .. } | Op::InsertAfter { at, .. } = op
            && let Some(r) = removed.iter().find(|r| r.0 <= *at && *at <= r.1)
        {
            return Err(malformed(format!(
                "the insert anchor line {at} is inside lines {}-{} that are replaced or deleted; anchor it outside them",
                r.0, r.1
            )));
        }
    }
    Ok(Parsed { tag, ops })
}

/// The file's lines as `read` numbers them (`\n`-separated, no final empty line).
fn split_lines(text: &str) -> Vec<&str> {
    if text.is_empty() {
        return Vec::new();
    }
    text.strip_suffix('\n').unwrap_or(text).split('\n').collect()
}

/// The first line an op names past the end of a file of `len` lines.
fn out_of_range(ops: &[Op], len: usize) -> Option<usize> {
    ops.iter().map(|op| *op.touched().end()).filter(|&end| end > len).max()
}

fn push_new(out: &mut Vec<String>, origin: &mut Vec<Option<usize>>, body: &[String]) {
    out.extend(body.iter().cloned());
    origin.extend(body.iter().map(|_| None));
}

/// Apply `ops` to `text` (already `\n`-only). Returns the new text and, per new
/// line, the index of the old line it came from (`None` for new text).
pub fn apply_ops(text: &str, ops: &[Op]) -> Result<(String, Vec<Option<usize>>), String> {
    let old = split_lines(text);
    if let Some(n) = out_of_range(ops, old.len()) {
        return Err(format!("line {n} is past the end of the file ({} lines)", old.len()));
    }
    let mut out: Vec<String> = Vec::with_capacity(old.len());
    let mut origin: Vec<Option<usize>> = Vec::with_capacity(old.len());
    let mut i = 0;
    while i < old.len() {
        let n = i + 1;
        for op in ops {
            if let Op::InsertBefore { at, body } = op
                && *at == n
            {
                push_new(&mut out, &mut origin, body);
            }
        }
        let removing = ops.iter().find_map(|op| match op {
            Op::Replace { from, to, body } if *from == n => Some((*to, Some(body))),
            Op::Delete { from, to } if *from == n => Some((*to, None)),
            _ => None,
        });
        match removing {
            Some((to, body)) => {
                if let Some(body) = body {
                    push_new(&mut out, &mut origin, body);
                }
                i = to;
                continue;
            }
            None => {
                out.push(old[i].to_string());
                origin.push(Some(i));
            }
        }
        for op in ops {
            if let Op::InsertAfter { at, body } = op
                && *at == n
            {
                push_new(&mut out, &mut origin, body);
            }
        }
        i += 1;
    }
    let mut joined = out.join("\n");
    if text.ends_with('\n') && !out.is_empty() {
        joined.push('\n');
    }
    Ok((joined, origin))
}

// ------------------------------------------------------------------- tools

/// What the model has been shown of one file, at its latest snapshot.
#[derive(Debug, Clone)]
struct Snapshot {
    tag: String,
    hash: u64,
    /// Per line: shown in full.
    seen: Vec<bool>,
    /// Tags issued earlier for this file, newest last, and what replaced each.
    earlier: Vec<(String, &'static str)>,
}

type Shared = Arc<Mutex<HashMap<PathBuf, Snapshot>>>;

fn lock(state: &Shared) -> std::sync::MutexGuard<'_, HashMap<PathBuf, Snapshot>> {
    state.lock().unwrap_or_else(|e| e.into_inner())
}

/// Replace the built-in `read`, `write` and `edit` tools with wrappers that
/// issue snapshot tags and enforce the seen-line guard. Call once per tool set
/// when the `hashline` edit format is selected.
pub fn wrap_tools(tools: &mut [Box<dyn Tool>]) {
    let state: Shared = Arc::default();
    for slot in tools.iter_mut() {
        let name = slot.spec(&Hashline).name;
        let kind = match name.as_str() {
            "read" => Kind::Read,
            "write" => Kind::Write,
            "edit" => Kind::Edit,
            _ => continue,
        };
        let inner = std::mem::replace(slot, Box::new(Placeholder));
        *slot = Box::new(Wrapped { kind, inner, state: state.clone() });
    }
}

struct Placeholder;

impl Tool for Placeholder {
    fn spec(&self, _: &dyn EditFormat) -> ToolSpec {
        ToolSpec { name: String::new(), description: String::new(), input_schema: Value::Null }
    }
    fn action(&self, _: &Value) -> Action {
        Action { tool: String::new(), resource: String::new() }
    }
    fn run(&self, _: &Value, _: &ToolContext<'_>) -> ToolOutput {
        ToolOutput::error("unavailable")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Read,
    Write,
    Edit,
}

struct Wrapped {
    kind: Kind,
    inner: Box<dyn Tool>,
    state: Shared,
}

/// The canonical path of `input.path`, used as the key (as core's read guard does).
fn key(ctx: &ToolContext<'_>, input: &Value) -> Option<PathBuf> {
    let path = input.get("path").and_then(Value::as_str)?;
    ctx.workspace.join(path).canonicalize().ok().filter(|p| p.is_file())
}

/// The file's text with `\r\n` folded to `\n`, if it is valid UTF-8.
fn current_text(path: &Path) -> Option<String> {
    let bytes = read_regular(path)?;
    String::from_utf8(bytes).ok().map(|t| if t.contains("\r\n") { t.replace("\r\n", "\n") } else { t })
}

/// Read `path` only if it is a regular file, judged on the opened handle and
/// opened without blocking, so a FIFO swapped in never hangs the session
/// (SPEC-0002 AC118).
fn read_regular(path: &Path) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // `O_NONBLOCK`: an open of a FIFO with no writer returns at once.
        #[cfg(any(target_os = "linux", target_os = "android"))]
        const O_NONBLOCK: i32 = 0o4000;
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        const O_NONBLOCK: i32 = 0x0004;
        options.custom_flags(O_NONBLOCK);
    }
    let mut file = options.open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

fn shown(path: &str) -> String {
    path.replace('\\', "/")
}

impl Tool for Wrapped {
    fn spec(&self, edit_format: &dyn EditFormat) -> ToolSpec {
        let mut spec = self.inner.spec(edit_format);
        if self.kind == Kind::Read {
            spec.description.push_str(
                " The output starts with `tag: @xxxx`, the file's snapshot tag, which `edit` needs. Only lines \
                 shown in full may be edited by number.",
            );
        }
        spec
    }

    fn action(&self, input: &Value) -> Action {
        self.inner.action(input)
    }

    fn notices(&self) -> Vec<String> {
        self.inner.notices()
    }

    fn run(&self, input: &Value, ctx: &ToolContext<'_>) -> ToolOutput {
        match self.kind {
            Kind::Read => self.read(input, ctx),
            Kind::Write => self.write(input, ctx),
            Kind::Edit => match input.get("edit").and_then(Value::as_str) {
                Some(edit) if ctx.edit_format.info().id == ID => self.edit(input, edit, ctx),
                _ => self.other_edit(input, ctx),
            },
        }
    }
}

impl Wrapped {
    /// Record a new snapshot for `path`, keeping the old tag as "earlier".
    fn issue(&self, path: PathBuf, text: &str, seen: Vec<bool>, why: &'static str) -> String {
        let tag = snapshot_tag(text);
        let mut map = lock(&self.state);
        let earlier = match map.remove(&path) {
            Some(old) if old.tag == tag && old.hash == fnv(text) => {
                // Same content: what was seen before still counts.
                let seen = old.seen.iter().zip(&seen).map(|(a, b)| *a || *b).collect();
                map.insert(path, Snapshot { seen, ..old });
                return tag;
            }
            Some(mut old) => {
                old.earlier.push((old.tag.clone(), why));
                if old.earlier.len() > MAX_EARLIER {
                    old.earlier.remove(0);
                }
                old.earlier
            }
            None => Vec::new(),
        };
        map.insert(path, Snapshot { tag: tag.clone(), hash: fnv(text), seen, earlier });
        tag
    }

    fn read(&self, input: &Value, ctx: &ToolContext<'_>) -> ToolOutput {
        let mut out = self.inner.run(input, ctx);
        if out.is_error {
            return out;
        }
        let Some(path) = key(ctx, input) else { return out };
        let Some(text) = current_text(&path) else { return out };
        let lines = split_lines(&text);
        // A line counts as seen only if the output shows it exactly as it is
        // in the file: clipped, cut or elided lines don't match.
        let mut seen = vec![false; lines.len()];
        for row in out.content.lines() {
            if let Some((n, body)) = row.split_once('\t')
                && let Some(n) = number(n)
                && n >= 1
                && lines.get(n - 1) == Some(&body)
            {
                seen[n - 1] = true;
            }
        }
        let tag = self.issue(path, &text, seen, "the file changed on disk");
        out.content = format!("tag: @{tag}\n{}", out.content);
        out
    }

    fn write(&self, input: &Value, ctx: &ToolContext<'_>) -> ToolOutput {
        let mut out = self.inner.run(input, ctx);
        if out.is_error {
            return out;
        }
        if let Some(path) = key(ctx, input)
            && let Some(text) = current_text(&path)
        {
            // The model wrote every line, so it has seen them all.
            let seen = vec![true; split_lines(&text).len()];
            let tag = self.issue(path, &text, seen, "your `write` replaced the file");
            out.content.push_str(&format!("\ntag: @{tag}"));
        }
        out
    }

    /// `old_string`/`edits` edits are anchored by content: run them as usual,
    /// then refresh the snapshot. Lines outside the changed region keep their
    /// seen state; the changed region counts as seen only if all of the old
    /// region had been seen.
    fn other_edit(&self, input: &Value, ctx: &ToolContext<'_>) -> ToolOutput {
        let path = key(ctx, input);
        let before = path.as_deref().and_then(current_text);
        let mut out = self.inner.run(input, ctx);
        if out.is_error {
            return out;
        }
        let (Some(path), Some(before)) = (path, before) else { return out };
        let Some(after) = current_text(&path) else { return out };
        let old_seen = lock(&self.state)
            .get(&path)
            .filter(|s| s.hash == fnv(&before))
            .map(|s| s.seen.clone())
            .unwrap_or_else(|| vec![false; split_lines(&before).len()]);
        let (old, new) = (split_lines(&before), split_lines(&after));
        let pre = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
        let suf = old[pre..].iter().rev().zip(new[pre..].iter().rev()).take_while(|(a, b)| a == b).count();
        let middle_known = old_seen.get(pre..old.len() - suf).is_some_and(|m| m.iter().all(|s| *s));
        let mut seen = old_seen.get(..pre).map(<[bool]>::to_vec).unwrap_or_default();
        seen.resize(pre, false);
        seen.extend(std::iter::repeat_n(middle_known, new.len() - pre - suf));
        seen.extend((old.len() - suf..old.len()).map(|i| old_seen.get(i).copied().unwrap_or(false)));
        let tag = self.issue(path, &after, seen, "your edit changed it");
        out.content.push_str(&format!("\ntag: @{tag}"));
        out
    }

    fn edit(&self, input: &Value, edit: &str, ctx: &ToolContext<'_>) -> ToolOutput {
        let path_arg = shown(input.get("path").and_then(Value::as_str).unwrap_or(""));
        let fail = |kind, msg: String| ToolOutput::failed(kind, format!("edit failed, `{path_arg}` unchanged: {msg}"));
        let parsed = match parse(&edit.replace("\r\n", "\n")) {
            Ok(p) => p,
            Err(e) => return fail(ToolErrorKind::MalformedEdit, e.to_string()),
        };
        // A missing, special or non-UTF-8 file: the built-in tool says why.
        let Some(path) = key(ctx, input) else { return self.inner.run(input, ctx) };
        let Some(text) = current_text(&path) else { return self.inner.run(input, ctx) };
        // Held until the edit is recorded, so two edits can't interleave.
        let mut map = lock(&self.state);
        let Some(snap) = map.get_mut(&path) else {
            return fail(
                ToolErrorKind::NotRead,
                "it has no snapshot tag in this session yet; `read` it first and use the tag it shows".into(),
            );
        };
        if parsed.tag != snap.tag {
            return match snap.earlier.iter().rev().find(|(t, _)| *t == parsed.tag) {
                Some((_, why)) => fail(
                    ToolErrorKind::StaleFile,
                    format!(
                        "@{} is an older snapshot tag: {why} since, so its line numbers no longer apply. Read the \
                         lines you need again and use the tag the read shows.",
                        parsed.tag
                    ),
                ),
                None => fail(
                    ToolErrorKind::MalformedEdit,
                    format!(
                        "@{} is not a snapshot tag of this file (tags are per file); `read` it and use the tag shown",
                        parsed.tag
                    ),
                ),
            };
        }
        let lines = split_lines(&text);
        if snap.hash != fnv(&text) || snap.seen.len() != lines.len() {
            return fail(
                ToolErrorKind::StaleFile,
                format!(
                    "the file changed on disk since snapshot @{} (it now has {} lines, was {}). Read it again and \
                     use the new tag.",
                    parsed.tag,
                    lines.len(),
                    snap.seen.len()
                ),
            );
        }
        if let Some(n) = out_of_range(&parsed.ops, lines.len()) {
            return fail(
                ToolErrorKind::NoMatch,
                format!("line {n} is past the end of the file ({} lines at @{})", lines.len(), parsed.tag),
            );
        }
        // The seen-line guard.
        let mut unseen: Vec<usize> =
            parsed.ops.iter().flat_map(Op::touched).filter(|n| !snap.seen[n - 1]).collect::<Vec<_>>();
        unseen.sort_unstable();
        unseen.dedup();
        if !unseen.is_empty() {
            // At most MAX_REVEAL lines and the tool output budget (review fix
            // 275): only the lines shown count as seen.
            let budget = ctx.max_output_chars.saturating_sub(REVEAL_MESSAGE_ROOM);
            let (mut shown_rows, mut used) = (Vec::new(), 0);
            for &n in unseen.iter().take(MAX_REVEAL) {
                let line = lines[n - 1];
                let (row, seen) = if line.chars().count() <= MAX_REVEAL_CHARS {
                    (format!("{n:>6}\t{line}"), true)
                } else {
                    (format!("{n:>6}\t(line too long to show; edit it with `old_string`/`new_string`)"), false)
                };
                let cost = row.chars().count() + 1;
                if used + cost > budget {
                    break;
                }
                used += cost;
                snap.seen[n - 1] |= seen;
                shown_rows.push(row);
            }
            let more = unseen.len() - shown_rows.len();
            let more = if more > 0 {
                format!("\n… {more} more unseen lines not shown (output limit); read them first")
            } else {
                String::new()
            };
            return fail(
                ToolErrorKind::NotRead,
                format!(
                    "it touches {} line(s) you have not been shown in full. Here they are (tag @{} still applies); \
                     check them and send the edit again:\n{}{more}",
                    unseen.len(),
                    snap.tag,
                    shown_rows.join("\n")
                ),
            );
        }
        let (expected, origin) = match apply_ops(&text, &parsed.ops) {
            Ok(r) => r,
            Err(e) => return fail(ToolErrorKind::NoMatch, e),
        };
        let mut out = self.inner.run(input, ctx);
        if out.is_error {
            // The search/replace "closest match" and "already applied"
            // (GRAFT-0206) hints do not apply to line edits.
            let hints = ["\nClosest match in the file", "\nThe new text is already in"];
            if let Some(i) = hints.iter().filter_map(|h| out.content.find(h)).min() {
                out.content.truncate(i);
            }
            return out;
        }
        let old_seen = std::mem::take(&mut snap.seen);
        drop(map);
        let Some(after) = current_text(&path) else { return out };
        let seen = if after == expected {
            origin.iter().map(|o| o.is_none_or(|i| old_seen[i])).collect()
        } else {
            // Not what we computed (changed in between?): trust nothing.
            vec![false; split_lines(&after).len()]
        };
        let tag = self.issue(path, &after, seen, "your edit changed it");
        out.content.push_str(&format!("\ntag: @{tag} (numbers below are current; use them for the next edit)"));
        if after == expected {
            let new_lines = split_lines(&after);
            let changed: Vec<usize> = origin.iter().enumerate().filter(|(_, o)| o.is_none()).map(|(i, _)| i).collect();
            for &i in changed.iter().take(MAX_ECHO) {
                out.content.push_str(&format!("\n{:>6}\t{}", i + 1, new_lines[i]));
            }
            if changed.len() > MAX_ECHO {
                out.content.push_str(&format!("\n… {} more changed lines", changed.len() - MAX_ECHO));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests;

use oxgraft_seams::model::sniff_image;
use oxgraft_seams::{
    Action, EditFormat, SECRET_PLACEHOLDER, Tool, ToolContext, ToolErrorKind, ToolImage, ToolOutput, ToolSpec,
};
use serde_json::{Value, json};

use crate::beneath::{self, Access, OpenError};
use crate::util::{display, looks_binary, opt_str, opt_u64, protected_through_link, resolve, str_field, truncate};

const MAX_LINE_CHARS: usize = 2_000;
const DEFAULT_READ_LINES: u64 = 2_000;
/// Files above these sizes are refused instead of loaded into memory (stability).
const MAX_READ_BYTES: u64 = 50 * 1024 * 1024;
const MAX_EDIT_BYTES: u64 = 10 * 1024 * 1024;
/// Largest image `read` returns as an image (GRAFT-0181): 3.75 MiB, which is the
/// APIs' per-image limit of 5 MiB once base64-encoded (review fix C2, iteration
/// 337), the same as for attached images (`oxgraft-core::image::MAX_IMAGE_BYTES`).
const MAX_IMAGE_BYTES: u64 = 5 * 1024 * 1024 / 4 * 3;

/// A syntax check for data files after a write or edit (GRAFT-0105, a light
/// version of the diagnostics OpenCode and Aider report after edits): JSON and
/// TOML that no longer parse get a note with the parser's error. Files that
/// didn't parse before the change (JSON with comments, say) and well-known
/// JSON-with-comments files (`tsconfig.json`, `.vscode/*.json`, …) get none,
/// so the model isn't pushed to strip legitimate comments (review fix).
fn syntax_note(path: &std::path::Path, before: Option<&str>, text: &str) -> String {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let parse_error = |t: &str| match ext.as_str() {
        "json" => serde_json::from_str::<Value>(t).err().map(|e| e.to_string()),
        "toml" => t.parse::<toml::Table>().err().map(|e| e.message().to_string()),
        _ => None,
    };
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("").to_ascii_lowercase();
    let jsonc = ext == "json"
        && (name.starts_with("tsconfig")
            || name.starts_with("jsconfig")
            || name == "devcontainer.json"
            || name == ".devcontainer.json"
            || path.components().any(|c| c.as_os_str() == ".vscode" || c.as_os_str() == ".devcontainer"));
    if jsonc || before.is_some_and(|b| parse_error(b).is_some()) {
        return String::new();
    }
    match parse_error(text) {
        Some(e) => format!("\nwarning: the file is no longer valid {}: {e}", ext.to_uppercase()),
        None => String::new(),
    }
}

/// Named pipes, sockets and devices can block a read or write forever (GRAFT-0092,
/// after Claude Code 2.1.332's fix for reads hanging on a named pipe): refuse them.
fn special_file(path: &std::path::Path, shown: &str) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    (!meta.is_file() && !meta.is_dir())
        .then(|| format!("`{shown}` is not a regular file (a pipe, socket or device); it can't be read or edited"))
}

/// The canonical workspace root, which [`beneath::open`] opens paths under.
fn workspace_root(workspace: &std::path::Path) -> Result<std::path::PathBuf, String> {
    workspace.canonicalize().map_err(|e| format!("workspace {} is not accessible: {e}", workspace.display()))
}

/// Read at most `limit` bytes from an opened file; `Err` with the size when it is larger.
fn read_capped(file: &mut std::fs::File, limit: u64) -> std::io::Result<Result<Vec<u8>, u64>> {
    use std::io::Read as _;
    let mut bytes = Vec::new();
    file.take(limit.saturating_add(1)).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        let len = file.metadata().map(|m| m.len()).unwrap_or(bytes.len() as u64).max(bytes.len() as u64);
        return Ok(Err(len));
    }
    Ok(Ok(bytes))
}

/// Keep `full`'s content before its first change, for undo: what
/// `ToolContext::snapshot` does, but with content read through a handle
/// opened under the workspace (`None` when there was no file), never by path,
/// which could block on a pipe swapped in (SPEC-0002 AC109) or read another
/// file than the one changed (AC107).
/// What `write` saves for undo before replacing `full` (`shown` as the model
/// gave it): its bytes, or `None` when there is no file there. A file that
/// exists but can't be read (a write-only file, a path changed while it was
/// opened) is an error, not "no file": undo would then delete it rather
/// than restore it (review-regress3 7, iteration 698, SPEC-0006 AC353).
fn previous_content(root: &std::path::Path, full: &std::path::Path, shown: &str) -> Result<Option<Vec<u8>>, String> {
    let refuse = |why: &dyn std::fmt::Display| {
        format!("cannot read the current `{shown}` ({why}), so undo couldn't restore it; not written")
    };
    let mut file = match beneath::open(root, full, Access::Read) {
        Ok(f) => f,
        Err(OpenError::Io(e))
            if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) =>
        {
            return Ok(None);
        }
        Err(OpenError::Io(e)) => return Err(refuse(&e)),
        Err(e) => return Err(e.message(shown, "written")),
    };
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut file, &mut bytes).map_err(|e| refuse(&e))?;
    Ok(Some(bytes))
}

fn snapshot(ctx: &ToolContext<'_>, full: &std::path::Path, original: Option<&[u8]>) {
    let mut snaps = ctx.snapshots.lock().unwrap_or_else(|e| e.into_inner());
    if !snaps.iter().any(|s| s.path == full) {
        snaps.push(oxgraft_seams::FileSnapshot { path: full.to_path_buf(), original: original.map(<[u8]>::to_vec) });
    }
}

/// Replace an opened file's content in place (keeping its mode, owner and
/// hard links, as `std::fs::write` did).
fn overwrite(file: &mut std::fs::File, content: &[u8]) -> std::io::Result<()> {
    use std::io::{Seek as _, Write as _};
    file.seek(std::io::SeekFrom::Start(0))?;
    file.set_len(0)?;
    file.write_all(content)?;
    file.flush()
}

fn too_large(path: &std::path::Path, limit: u64, shown: &str) -> Option<String> {
    too_large_len(std::fs::metadata(path).ok()?.len(), limit, shown)
}

fn too_large_len(len: u64, limit: u64, shown: &str) -> Option<String> {
    (len > limit).then(|| {
        format!(
            "`{shown}` is {:.1} MB, over the {} MB limit for this tool; use grep or bash (head, tail, sed -n) to inspect parts of it",
            len as f64 / 1_048_576.0,
            limit / 1_048_576
        )
    })
}

/// The refusal for files that are not valid UTF-8 (GRAFT-0113, after Claude Code
/// 2.1.333 and OpenCode 2.4.6 refusing files they can't round-trip).
/// How often the secret mask's marker occurs in `bytes`.
fn placeholders(bytes: &[u8]) -> usize {
    let marker = SECRET_PLACEHOLDER.as_bytes();
    bytes.windows(marker.len()).filter(|w| *w == marker).count()
}

/// `write`/`edit` refuse a change that leaves more secret-mask markers in a
/// file than it has now (a new file has none): tool output shows a known
/// secret as the marker, and writing that text back would replace the real
/// value with it (SPEC-0002 AC141, after crush and vtcode).
fn adds_placeholder(before: Option<&[u8]>, after: &[u8], shown: &str) -> Option<String> {
    (placeholders(after) > before.map_or(0, placeholders)).then(|| {
        format!(
            "refused, `{shown}` unchanged: the text holds `{SECRET_PLACEHOLDER}`, a placeholder for a hidden \
             secret, not the secret itself; the real value can't be written back through it. Leave that line as \
             it is in the file and change only the other lines (e.g. `edit` on those lines), or ask the user to \
             make the change."
        )
    })
}

fn non_utf8(shown: &str) -> String {
    format!("`{shown}` is not valid UTF-8; not edited (use bash for non-UTF-8 files)")
}

fn action(tool: &str, input: &Value, field: &str) -> Action {
    Action { tool: tool.into(), resource: normalize_path(input.get(field).and_then(Value::as_str).unwrap_or("")) }
}

/// The path as approval rules see it (review fix for GRAFT-0097): `/` separators,
/// no `.` segments, `..` folded where possible, so `src/../build.rs` is matched
/// as `build.rs` and `./secrets/x` as `secrets/x`.
pub fn normalize_path(path: &str) -> String {
    let unified = path.replace('\\', "/");
    let absolute = unified.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for part in unified.split('/') {
        match part {
            "" | "." => {}
            ".." if parts.last().is_some_and(|p| *p != "..") => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    let joined = parts.join("/");
    if absolute { format!("/{joined}") } else { joined }
}

macro_rules! try_tool {
    ($e:expr) => {
        match $e {
            Ok(v) => v,
            Err(msg) => return ToolOutput::error(msg),
        }
    };
}

// ------------------------------------------------------------------- read

#[derive(Debug, Clone, Copy, Default)]
pub struct Read;

impl Tool for Read {
    fn spec(&self, _: &dyn EditFormat) -> ToolSpec {
        ToolSpec {
            name: "read".into(),
            description: "Read a text file in the workspace. Returns numbered lines (`line<TAB>text`). \
                Use `offset` (1-based line) and `limit` to page through large files."
                .into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "File path, relative to the workspace"},
                    "offset": {"type": "integer", "description": "First line to return (1-based)", "minimum": 1},
                    "limit": {"type": "integer", "description": "Maximum lines to return (default 2000)", "minimum": 1}
                },
                "required": ["path"]
            }),
        }
    }

    fn action(&self, input: &Value) -> Action {
        action("read", input, "path")
    }

    fn run(&self, input: &Value, ctx: &ToolContext<'_>) -> ToolOutput {
        let path = try_tool!(str_field(input, "path"));
        let offset = try_tool!(opt_u64(input, "offset")).unwrap_or(1).max(1);
        let limit = try_tool!(opt_u64(input, "limit")).unwrap_or(DEFAULT_READ_LINES).max(1);
        let full = try_tool!(resolve(ctx.workspace, path));
        // A directory gets its listing (GRAFT-0110, after OpenCode's read tool),
        // which is what the model wanted, instead of an error and another turn.
        if full.is_dir() {
            let listing = Ls.run(&serde_json::json!({"path": path}), ctx);
            if listing.is_error {
                return listing;
            }
            return ToolOutput::ok(format!("`{path}` is a directory; its entries:\n{}", listing.content));
        }
        if let Some(msg) = special_file(&full, path) {
            return ToolOutput::error(msg);
        }
        if let Some(msg) = too_large(&full, MAX_READ_BYTES, path) {
            return ToolOutput::error(msg);
        }
        // Opened under the workspace without following a link put on the path
        // since `resolve`, and never blocking on a pipe (SPEC-0002 AC107, AC109).
        let root = try_tool!(workspace_root(ctx.workspace));
        let mut file = match beneath::open(&root, &full, Access::Read) {
            Ok(f) => f,
            Err(OpenError::Io(e))
                if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) =>
            {
                return ToolOutput::error(format!("`{path}` does not exist"));
            }
            Err(OpenError::Io(e)) => return ToolOutput::error(format!("cannot read `{path}`: {e}")),
            Err(e) => return ToolOutput::error(e.message(path, "read")),
        };
        let bytes = match read_capped(&mut file, MAX_READ_BYTES) {
            Ok(Ok(b)) => b,
            Ok(Err(len)) => return ToolOutput::error(too_large_len(len, MAX_READ_BYTES, path).unwrap_or_default()),
            Err(e) => return ToolOutput::error(format!("cannot read `{path}`: {e}")),
        };
        // GRAFT-0181 (after Claude Code's Read): with `read_images` on, a PNG,
        // JPEG, GIF or WebP file (told by its bytes, not its name) comes back as
        // an image. Core checks it against the caps and the model, and turns it
        // into a note if it can't be shown; `offset` and `limit` don't apply.
        if ctx.read_images
            && let Some(media_type) = sniff_image(&bytes)
        {
            let size = bytes.len() as u64;
            if size > MAX_IMAGE_BYTES {
                return ToolOutput::error(format!(
                    "`{path}` is an image ({media_type}, {size} bytes), over the {MAX_IMAGE_BYTES}-byte limit \
                     for images (3.75 MiB, 5 MiB once base64-encoded); not shown"
                ));
            }
            let note = format!("`{path}` is an image ({media_type}, {size} bytes).");
            return ToolOutput { images: ToolImage::from_bytes(&bytes).into_iter().collect(), ..ToolOutput::ok(note) };
        }
        if looks_binary(&bytes) {
            return ToolOutput::error(format!("`{path}` looks like a binary file ({} bytes); not shown", bytes.len()));
        }
        let lossy = String::from_utf8_lossy(&bytes);
        if lossy.is_empty() {
            return ToolOutput::ok(format!("(`{path}` is empty)"));
        }
        // Known secrets are hidden in the whole file before a long line is
        // clipped or the result cut (ADR 0021, SPEC-0003 AC178-AC179).
        let text = crate::util::mask(ctx, &lossy);
        let lines: Vec<&str> = text.lines().collect();
        // Saturating: any `u64` is accepted for `offset` and `limit` (SPEC-0002 AC93).
        let start = usize::try_from(offset - 1).unwrap_or(usize::MAX);
        if start >= lines.len() {
            return ToolOutput::error(format!("`{path}` has {} lines; offset {offset} is past the end", lines.len()));
        }
        let end = start.saturating_add(usize::try_from(limit).unwrap_or(usize::MAX)).min(lines.len());
        let mut out = String::new();
        for (i, line) in lines[start..end].iter().enumerate() {
            let line: String = if line.chars().count() > MAX_LINE_CHARS {
                line.chars().take(MAX_LINE_CHARS).collect::<String>() + " … [line truncated]"
            } else {
                (*line).to_string()
            };
            out.push_str(&format!("{:>6}\t{}\n", start + i + 1, line));
        }
        if end < lines.len() {
            out.push_str(&format!("… {} more lines; continue with offset {}\n", lines.len() - end, end + 1));
        }
        let mut out = truncate(&out, ctx.max_output_chars);
        // Shown with replacement characters, so say so: `edit` refuses the file (GRAFT-0113).
        if std::str::from_utf8(&bytes).is_err() {
            out.push_str(&format!(
                "note: `{path}` is not valid UTF-8; invalid bytes are shown as \u{FFFD} and `edit` won't change it \
                 (use bash for non-UTF-8 files)\n"
            ));
        }
        ToolOutput::ok(out)
    }
}

// ------------------------------------------------------------------ write

#[derive(Debug, Clone, Copy, Default)]
pub struct Write;

impl Tool for Write {
    fn spec(&self, _: &dyn EditFormat) -> ToolSpec {
        ToolSpec {
            name: "write".into(),
            description: "Create or overwrite a file in the workspace with `content`. Parent directories are \
                created. Prefer `edit` for changing existing files."
                .into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "File path, relative to the workspace"},
                    "content": {"type": "string", "description": "Complete file content"}
                },
                "required": ["path", "content"]
            }),
        }
    }

    fn action(&self, input: &Value) -> Action {
        action("write", input, "path")
    }

    fn run(&self, input: &Value, ctx: &ToolContext<'_>) -> ToolOutput {
        let path = try_tool!(str_field(input, "path"));
        let content = try_tool!(str_field(input, "content"));
        let full = try_tool!(resolve(ctx.workspace, path));
        if full.is_dir() {
            return ToolOutput::error(format!("`{path}` is a directory"));
        }
        if let Some(msg) = special_file(&full, path) {
            return ToolOutput::error(msg);
        }
        if let Some(msg) = protected_through_link(ctx.workspace, path, &full) {
            return ToolOutput::error(msg);
        }
        let root = try_tool!(workspace_root(ctx.workspace));
        // The old content, for undo; only small files' for the syntax note and the lossy check.
        let old_full = try_tool!(previous_content(&root, &full, path));
        let old_bytes = old_full.as_deref().filter(|b| b.len() as u64 <= MAX_EDIT_BYTES);
        let before = old_bytes.and_then(|b| std::str::from_utf8(b).ok());
        // Overwriting a non-UTF-8 file with text that carries U+FFFD (what `read` shows
        // for invalid bytes) would destroy the original bytes: refuse (GRAFT-0113).
        if old_bytes.is_some_and(|b| before.is_none() && !looks_binary(b)) && content.contains('\u{FFFD}') {
            return ToolOutput::failed(ToolErrorKind::NonUtf8, non_utf8(path));
        }
        if let Some(msg) = adds_placeholder(old_full.as_deref(), content.as_bytes(), path) {
            return ToolOutput::error(msg);
        }
        snapshot(ctx, &full, old_full.as_deref());
        // Parent directories are created and the file opened relative to the
        // workspace, never through a link put on the path since `resolve`
        // (SPEC-0002 AC107); a pipe or device is refused, not waited on (AC109).
        let mut file = match beneath::open(&root, &full, Access::Create) {
            Ok(f) => f,
            Err(OpenError::Io(e)) => return ToolOutput::error(format!("cannot write `{path}`: {e}")),
            Err(e) => return ToolOutput::error(e.message(path, "written")),
        };
        match overwrite(&mut file, content.as_bytes()) {
            Ok(()) => ToolOutput::ok(format!(
                "wrote {} bytes ({} lines) to {}{}",
                content.len(),
                content.lines().count(),
                display(ctx.workspace, &full),
                syntax_note(&full, before, content)
            )),
            Err(e) => ToolOutput::error(format!("cannot write `{path}`: {e}")),
        }
    }
}

// ------------------------------------------------------------------- edit

#[derive(Debug, Clone, Copy, Default)]
pub struct Edit;

impl Tool for Edit {
    fn spec(&self, format: &dyn EditFormat) -> ToolSpec {
        ToolSpec {
            name: "edit".into(),
            description: format!(
                "Change an existing file. Read the file first. {}\nTo make several exact replacements in one \
                 call, send `edits: [{{\"old_string\": ..., \"new_string\": ...}}, ...]` instead of `edit`; each is \
                 matched against the original file and all apply or none do.\nOn failure the file is left unchanged.",
                format.instructions()
            ),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "File path, relative to the workspace"},
                    "edit": {"type": "string", "description": "The edit, in the format described above"}
                },
                "required": ["path", "edit"]
            }),
        }
    }

    fn action(&self, input: &Value) -> Action {
        action("edit", input, "path")
    }

    fn run(&self, input: &Value, ctx: &ToolContext<'_>) -> ToolOutput {
        let path = try_tool!(str_field(input, "path"));
        // Models trained on other harnesses often send `old_string`/`new_string`
        // (Claude Code, OpenCode). Accept that too rather than failing (GRAFT-0014).
        let legacy = input.get("edit").is_none() && input.get("old_string").is_some();
        // Several exact replacements in one call, each matched against the original
        // file and applied together or not at all (GRAFT-0050, after Pi's multi-edit).
        let batch = input.get("edit").is_none() && input.get("edits").is_some();
        let legacy = legacy && !batch;
        let edit = if legacy || batch { "" } else { try_tool!(str_field(input, "edit")) };
        let full = try_tool!(resolve(ctx.workspace, path));
        if let Some(msg) = special_file(&full, path) {
            return ToolOutput::error(msg);
        }
        if let Some(msg) = too_large(&full, MAX_EDIT_BYTES, path) {
            return ToolOutput::error(msg);
        }
        if let Some(msg) = protected_through_link(ctx.workspace, path, &full) {
            return ToolOutput::error(msg);
        }
        // One handle for the read and the write, opened under the workspace
        // without following a link put on the path since `resolve` (SPEC-0002
        // AC107) and never blocking on a pipe (AC109).
        let root = try_tool!(workspace_root(ctx.workspace));
        let mut file = match beneath::open(&root, &full, Access::ReadWrite) {
            Ok(f) => f,
            Err(e) => return ToolOutput::error(edit_open_error(&root, &full, path, e)),
        };
        let original = match read_capped(&mut file, MAX_EDIT_BYTES) {
            Ok(Ok(b)) if looks_binary(&b) => return ToolOutput::error(format!("`{path}` is binary; cannot edit")),
            // Never round-trip through a lossy decode: the invalid bytes would be
            // replaced with U+FFFD on write (GRAFT-0113). A UTF-8 BOM is valid and kept.
            Ok(Ok(b)) => match String::from_utf8(b) {
                Ok(text) => text,
                Err(_) => return ToolOutput::failed(ToolErrorKind::NonUtf8, non_utf8(path)),
            },
            Ok(Err(len)) => return ToolOutput::error(too_large_len(len, MAX_EDIT_BYTES, path).unwrap_or_default()),
            Err(e) => return ToolOutput::error(format!("cannot read `{path}`: {e}")),
        };
        // Models often send \r\n-free edits for CRLF files: normalise, then restore.
        let crlf = original.contains("\r\n");
        let base = if crlf { original.replace("\r\n", "\n") } else { original.clone() };
        // Set when an old text matched only with typographic punctuation read as ASCII (GRAFT-0207).
        let mut typographic = false;
        let result = if batch {
            apply_batch(&base, &input["edits"], path, &mut typographic)
        } else if legacy {
            let old = try_tool!(str_field(input, "old_string")).replace("\r\n", "\n");
            let new = try_tool!(str_field(input, "new_string")).replace("\r\n", "\n");
            let all = input.get("replace_all").and_then(Value::as_bool).unwrap_or(false);
            match base.matches(old.as_str()).count() {
                _ if old.is_empty() => Err((ToolErrorKind::MalformedEdit, "`old_string` is empty".to_string())),
                0 => match whitespace_tolerant_replace(&base, &old, &new) {
                    Tolerant::Found(text) => Ok(text),
                    // Two places match with whitespace tolerance: never guess,
                    // and never fall through to a third, typographic place
                    // (review fix, SPEC-0002 AC102).
                    Tolerant::Ambiguous => Err((
                        ToolErrorKind::AmbiguousMatch,
                        "`old_string` is not in the file exactly, and matches more than one place when \
                         indentation and trailing whitespace are ignored; add context to make it unique"
                            .to_string(),
                    )),
                    Tolerant::NotFound => match typographic_span(&base, &old, &new) {
                        Some((from, to)) => {
                            typographic = true;
                            Ok(format!("{}{new}{}", &base[..from], &base[to..]))
                        }
                        None => {
                            Err((ToolErrorKind::NoMatch, format!("`old_string` not found: {:?}", truncate(&old, 200))))
                        }
                    },
                },
                // Overlapping repeats (`aa` in `aaa`) are ambiguous too, as in `edits`.
                1 if all || !base.find(old.as_str()).is_some_and(|s| repeats_from(&base, s, &old)) => {
                    Ok(base.replacen(old.as_str(), &new, 1))
                }
                1 => Err((
                    ToolErrorKind::AmbiguousMatch,
                    "`old_string` matches more than once (the matches overlap); add context to make it unique"
                        .to_string(),
                )),
                _ if all => Ok(base.replace(old.as_str(), &new)),
                n => Err((
                    ToolErrorKind::AmbiguousMatch,
                    format!("`old_string` matches {n} times; add context to make it unique or set replace_all"),
                )),
            }
        } else {
            ctx.edit_format.apply(&base, &edit.replace("\r\n", "\n")).map_err(|e| ((&e).into(), e.to_string()))
        };
        let updated = match result {
            Ok(text) => text,
            Err((kind, e)) => {
                let probe = if legacy {
                    input["old_string"].as_str().unwrap_or("")
                } else if batch {
                    ""
                } else {
                    edit
                };
                // GRAFT-0206: a replayed edit is reported as probably applied
                // already, in place of the closest-match lines. (Batched edits
                // carry their own note per entry, from `apply_batch`.)
                let applied = match kind {
                    ToolErrorKind::NoMatch if legacy => already_applied(
                        &base,
                        &input["old_string"].as_str().unwrap_or("").replace("\r\n", "\n"),
                        &input["new_string"].as_str().unwrap_or("").replace("\r\n", "\n"),
                        path,
                    ),
                    ToolErrorKind::NoMatch if !batch => edit_pairs(&edit.replace("\r\n", "\n"))
                        .iter()
                        .find_map(|(old, new)| already_applied(&base, old, new, path)),
                    _ => None,
                };
                let hint =
                    applied.or_else(|| nearest_lines(&base, probe)).map(|h| format!("\n{h}")).unwrap_or_default();
                return ToolOutput::failed(kind, format!("edit failed, `{path}` unchanged: {e}{hint}"));
            }
        };
        if updated == base {
            return ToolOutput::failed(ToolErrorKind::NoChange, format!("edit made no change to `{path}`"));
        }
        let updated = if crlf { restore_line_endings(&original, &updated) } else { updated };
        if let Some(msg) = adds_placeholder(Some(original.as_bytes()), updated.as_bytes(), path) {
            return ToolOutput::error(msg);
        }
        snapshot(ctx, &full, Some(original.as_bytes()));
        match overwrite(&mut file, updated.as_bytes()) {
            Ok(()) => {
                let (before, after) = (base.lines().count(), updated.lines().count());
                let matched = if typographic {
                    " (matched after treating typographic quotes/dashes/spaces as ASCII; your new text was inserted \
                     as given)"
                } else {
                    ""
                };
                ToolOutput::ok(format!(
                    "edited {} ({before} → {after} lines){matched}{}",
                    display(ctx.workspace, &full),
                    syntax_note(&full, Some(&base), &updated)
                ))
            }
            Err(e) => ToolOutput::error(format!("cannot write `{path}`: {e}")),
        }
    }
}

/// What `edit` says when the file can't be opened (SPEC-0002 AC111): only a
/// missing file is "does not exist"; a directory, a file it may read but not
/// write, or one it may not read is named as such.
fn edit_open_error(root: &std::path::Path, full: &std::path::Path, path: &str, e: OpenError) -> String {
    use std::io::ErrorKind;
    match e {
        OpenError::Io(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            format!("`{path}` does not exist; use `write` to create it")
        }
        OpenError::Directory => format!("`{path}` is a directory; `edit` changes files (use `ls` to list it)"),
        OpenError::Io(e) if e.kind() == ErrorKind::PermissionDenied => {
            if beneath::open(root, full, Access::Read).is_ok() {
                format!("cannot write `{path}`: {e}; not edited")
            } else {
                format!("cannot read `{path}`: {e}; not edited")
            }
        }
        OpenError::Io(e) => format!("cannot open `{path}`: {e}; not edited"),
        other => other.message(path, "edited"),
    }
}

/// Put the original line endings back after an edit made on `\n`-normalised text
/// (GRAFT-0112, avoiding Claude Code's pre-2.1.339 habit of rewriting every line
/// ending of a mixed CRLF/LF file). Lines the edit didn't touch keep their own
/// ending; new or changed lines take their neighbours' ending when both agree,
/// otherwise the file's majority ending.
fn restore_line_endings(original: &str, updated: &str) -> String {
    // (content, ending) per original line; the ending is "\r\n", "\n" or "".
    let orig: Vec<(&str, &str)> = original
        .split_inclusive('\n')
        .map(|l| match l.strip_suffix("\r\n") {
            Some(c) => (c, "\r\n"),
            None => l.strip_suffix('\n').map_or((l, ""), |c| (c, "\n")),
        })
        .collect();
    let upd: Vec<(&str, bool)> =
        updated.split_inclusive('\n').map(|l| l.strip_suffix('\n').map_or((l, false), |c| (c, true))).collect();
    let crlf_lines = orig.iter().filter(|l| l.1 == "\r\n").count();
    let lf_lines = orig.iter().filter(|l| l.1 == "\n").count();
    let majority = if crlf_lines >= lf_lines { "\r\n" } else { "\n" };

    // Match unchanged lines: common prefix and suffix, then an LCS over the
    // (usually small) middle. A huge middle falls back to treating it as new.
    let mut matched: Vec<Option<usize>> = vec![None; upd.len()];
    let mut pre = 0;
    while pre < orig.len() && pre < upd.len() && orig[pre].0 == upd[pre].0 {
        matched[pre] = Some(pre);
        pre += 1;
    }
    let mut suf = 0;
    while suf < orig.len() - pre && suf < upd.len() - pre && orig[orig.len() - 1 - suf].0 == upd[upd.len() - 1 - suf].0
    {
        matched[upd.len() - 1 - suf] = Some(orig.len() - 1 - suf);
        suf += 1;
    }
    let (a, b) = (&orig[pre..orig.len() - suf], &upd[pre..upd.len() - suf]);
    if !a.is_empty() && !b.is_empty() && a.len().saturating_mul(b.len()) <= 4_000_000 {
        let w = b.len() + 1;
        let mut t = vec![0u32; (a.len() + 1) * w];
        for i in (0..a.len()).rev() {
            for j in (0..b.len()).rev() {
                t[i * w + j] = if a[i].0 == b[j].0 {
                    t[(i + 1) * w + j + 1] + 1
                } else {
                    t[(i + 1) * w + j].max(t[i * w + j + 1])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < a.len() && j < b.len() {
            if a[i].0 == b[j].0 {
                matched[pre + j] = Some(pre + i);
                i += 1;
                j += 1;
            } else if t[(i + 1) * w + j] >= t[i * w + j + 1] {
                i += 1;
            } else {
                j += 1;
            }
        }
    }

    // A matched line keeps its ending; others look at the nearest matched lines.
    let ending_of = |k: Option<usize>| k.map(|k| orig[k].1).filter(|e| !e.is_empty());
    let mut prev: Vec<Option<&str>> = vec![None; upd.len()];
    let mut last = None;
    for (k, m) in matched.iter().enumerate() {
        prev[k] = last;
        if m.is_some() {
            last = ending_of(*m);
        }
    }
    let mut endings: Vec<&str> = vec![""; upd.len()];
    let mut next = None;
    for k in (0..upd.len()).rev() {
        endings[k] = match (ending_of(matched[k]), prev[k], next) {
            (Some(e), _, _) => e,
            (None, Some(p), Some(n)) if p == n => p,
            _ => majority,
        };
        if matched[k].is_some() {
            next = ending_of(matched[k]);
        }
    }
    let mut out = String::with_capacity(updated.len() + updated.len() / 16);
    for (k, (content, newline)) in upd.iter().enumerate() {
        out.push_str(content);
        if *newline {
            out.push_str(endings[k]);
        }
    }
    out
}

/// What [`whitespace_tolerant_replace`] found.
#[derive(Debug, PartialEq, Eq)]
enum Tolerant {
    /// One place matched: the text with it replaced.
    Found(String),
    /// More than one place matched.
    Ambiguous,
    NotFound,
}

/// Fallback when `old_string` doesn't match exactly (GRAFT-0086, after OpenCode's
/// line-trimmed and indentation-flexible replacers): compare whole lines ignoring
/// trailing whitespace and a uniform extra indentation. Only a unique match is
/// replaced; `new_string` gets the same extra indentation.
fn whitespace_tolerant_replace(base: &str, old: &str, new: &str) -> Tolerant {
    let old_lines: Vec<&str> = old.trim_matches('\n').lines().map(str::trim_end).collect();
    // The extra indentation is measured from the first non-blank old line.
    let Some(k) = old_lines.iter().position(|l| !l.is_empty()) else {
        return Tolerant::NotFound;
    };
    let lines: Vec<&str> = base.split_inclusive('\n').collect();
    // Only spaces and tabs count, so byte offsets stay on character boundaries.
    let indent = |l: &str| l.len() - l.trim_start_matches([' ', '\t']).len();
    let mut found: Option<(usize, String)> = None;
    for start in 0..lines.len().saturating_sub(old_lines.len() - 1) {
        let window = &lines[start..start + old_lines.len()];
        let b = window[k].trim_end();
        let o = old_lines[k];
        if b.len() < o.len() || indent(b) < indent(o) {
            continue;
        }
        let prefix = &b[..indent(b) - indent(o)];
        if !prefix.chars().all(|c| c == ' ' || c == '\t') {
            continue;
        }
        let matches = window.iter().zip(&old_lines).all(|(b, o)| {
            let b = b.trim_end();
            if o.is_empty() { b.is_empty() } else { b.strip_prefix(prefix) == Some(o) }
        });
        if matches {
            if found.is_some() {
                return Tolerant::Ambiguous; // never guess
            }
            found = Some((start, prefix.to_string()));
        }
    }
    let Some((start, prefix)) = found else {
        return Tolerant::NotFound;
    };
    let end = start + old_lines.len();
    let mut out: String = lines[..start].concat();
    let replacement: Vec<String> = trim_newlines_like(old, new)
        .lines()
        .map(|l| if l.trim().is_empty() { String::new() } else { format!("{prefix}{l}") })
        .collect();
    out.push_str(&replacement.join("\n"));
    if lines[end - 1].ends_with('\n') && !replacement.is_empty() {
        out.push('\n');
    }
    out.push_str(&lines[end..].concat());
    Tolerant::Found(out)
}

/// `new` without as many leading and trailing newlines as `old` had trimmed
/// off before matching, so the replacement covers the same lines the match
/// did: `"\nfoo()\n"` to `"\nbar()\n"` adds no blank line (review fix,
/// SPEC-0002 AC116).
fn trim_newlines_like<'a>(old: &str, new: &'a str) -> &'a str {
    let count = |s: &mut dyn Iterator<Item = char>| s.take_while(|c| *c == '\n').count();
    let lead = count(&mut old.chars()).min(count(&mut new.chars()));
    let new = &new[lead..];
    let trail = count(&mut old.chars().rev()).min(count(&mut new.chars().rev()));
    &new[..new.len() - trail]
}

/// Typographic dashes, quotes and spaces as their ASCII look-alikes, one
/// character for one (GRAFT-0207). The table is adapted from OpenAI Codex
/// (`codex-rs/apply-patch/src/seek_sequence.rs` at rust-v0.175.0, Copyright
/// 2025 OpenAI, Apache-2.0; see NOTICE); `oxgraft-strategies` has the same one
/// (`edit/typographic.rs`) for the edit formats.
fn plain_punctuation(c: char) -> char {
    match c {
        '\u{2010}'..='\u{2015}' | '\u{2212}' => '-',
        '\u{2018}'..='\u{201B}' => '\'',
        '\u{201C}'..='\u{201F}' => '"',
        '\u{00A0}' | '\u{2002}'..='\u{200A}' | '\u{202F}' | '\u{205F}' | '\u{3000}' => ' ',
        c => c,
    }
}

/// The byte span of the one place in `base` where `old` matches with
/// typographic punctuation read as ASCII on both sides (GRAFT-0207), or
/// `None` when there is no such place or more than one (overlapping matches
/// count). The caller replaces just that span with `new`, so nothing
/// outside it changes.
///
/// Also `None` when `new` holds `old` and more, and the file already reads
/// as `new` around the match (both read as ASCII): the edit was applied
/// before and is being replayed, so applying it again would repeat the
/// added text; failing lets the GRAFT-0206 note say so (review fix,
/// SPEC-0002 AC103).
fn typographic_span(base: &str, old: &str, new: &str) -> Option<(usize, usize)> {
    AsciiView::new(base).span(old, new)
}

/// Whether `text` has a character that [`plain_punctuation`] changes.
fn has_typographic(text: &str) -> bool {
    !text.is_ascii() && text.chars().any(|c| plain_punctuation(c) != c)
}

/// A file read with typographic punctuation as ASCII, built once per edit
/// call (a batch looks up every entry in the same one). A file without such
/// punctuation is not copied, and no per-byte offset table is kept: spans
/// are mapped back by walking the file once (review fix, SPEC-0002 AC105).
struct AsciiView<'a> {
    base: &'a str,
    /// `None` when reading as ASCII changes nothing.
    norm: Option<String>,
}

impl<'a> AsciiView<'a> {
    fn new(base: &'a str) -> Self {
        let norm = has_typographic(base).then(|| base.chars().map(plain_punctuation).collect());
        AsciiView { base, norm }
    }

    /// See [`typographic_span`].
    fn span(&self, old: &str, new: &str) -> Option<(usize, usize)> {
        // Neither side changes when read as ASCII: the exact search that
        // already failed is the whole answer.
        if self.norm.is_none() && !has_typographic(old) {
            return None;
        }
        let needle: String = old.chars().map(plain_punctuation).collect();
        if needle.is_empty() {
            return None;
        }
        let norm = self.norm.as_deref().unwrap_or(self.base);
        let start = norm.find(&needle)?;
        if repeats_from(norm, start, &needle) || replayed(norm, start, &needle, new) {
            return None; // ambiguous (never guess), or already applied
        }
        let end = start + needle.len();
        if self.norm.is_none() {
            return Some((start, end));
        }
        // One character maps to one, so walk both texts together.
        let (mut at_norm, mut from) = (0, None);
        for (at, c) in self.base.char_indices() {
            if at_norm == start {
                from = Some(at);
            }
            if at_norm == end {
                return from.map(|from| (from, at));
            }
            at_norm += plain_punctuation(c).len_utf8();
        }
        from.map(|from| (from, self.base.len()))
    }
}

/// Whether `norm` (the file read as ASCII) already reads as `new` (read as
/// ASCII) where `needle` (the old text read as ASCII), found at `start`,
/// sits inside it: an edit that adds text around its old text, replayed.
/// An edit whose new text is no longer than its old text never counts.
fn replayed(norm: &str, start: usize, needle: &str, new: &str) -> bool {
    let new: String = new.chars().map(plain_punctuation).collect();
    new.len() > needle.len()
        && new
            .match_indices(needle)
            .any(|(k, _)| start.checked_sub(k).and_then(|from| norm.get(from..from + new.len())) == Some(new.as_str()))
}

/// Whether `old`, found at `start`, occurs again from the next character on, so
/// overlapping repeats (`aa` in `aaa`) count as ambiguous (SPEC-0002 AC92).
fn repeats_from(base: &str, start: usize, old: &str) -> bool {
    let next = start + base[start..].chars().next().map_or(1, char::len_utf8);
    base[next..].contains(old)
}

/// Apply `[{old_string, new_string}, ...]` to `base`: every `old_string` must occur
/// exactly once in the original text and the matches must not overlap. When
/// some `old_string`s are not found, every such entry is reported, each with
/// the GRAFT-0206 note when its new text is already in the file. An
/// `old_string` that is not there exactly may match one place with typographic
/// punctuation read as ASCII (GRAFT-0207); `typographic` is then set.
fn apply_batch(
    base: &str,
    edits: &Value,
    path: &str,
    typographic: &mut bool,
) -> Result<String, (ToolErrorKind, String)> {
    use ToolErrorKind::{AmbiguousMatch, MalformedEdit, NoMatch};
    let Some(list) = edits.as_array().filter(|l| !l.is_empty()) else {
        return Err((MalformedEdit, "`edits` must be a non-empty list of {old_string, new_string}".into()));
    };
    let mut spans = Vec::with_capacity(list.len());
    let mut missing: Vec<String> = Vec::new();
    let mut ascii: Option<AsciiView> = None;
    let not_found = |missing: Vec<String>| Err((NoMatch, missing.join("\n")));
    for (i, e) in list.iter().enumerate() {
        let n = i + 1;
        let (Some(old), Some(new)) = (e["old_string"].as_str(), e["new_string"].as_str()) else {
            if !missing.is_empty() {
                return not_found(missing);
            }
            return Err((MalformedEdit, format!("edit {n}: needs string `old_string` and `new_string`")));
        };
        let old = old.replace("\r\n", "\n");
        if old.is_empty() {
            if !missing.is_empty() {
                return not_found(missing);
            }
            return Err((MalformedEdit, format!("edit {n}: `old_string` is empty")));
        }
        let Some(start) = base.find(old.as_str()) else {
            // GRAFT-0207: typographic quotes, dashes and spaces read as ASCII.
            let view = ascii.get_or_insert_with(|| AsciiView::new(base));
            if let Some((from, to)) = view.span(&old, &new.replace("\r\n", "\n")) {
                *typographic = true;
                spans.push((from, to, new.replace("\r\n", "\n"), n));
                continue;
            }
            let note = already_applied(base, &old, &new.replace("\r\n", "\n"), path)
                .map(|h| format!("\n  {h}"))
                .unwrap_or_default();
            missing.push(format!("edit {n}: `old_string` not found: {:?}{note}", truncate(&old, 200)));
            continue;
        };
        if !missing.is_empty() {
            continue;
        }
        if repeats_from(base, start, &old) {
            return Err((
                AmbiguousMatch,
                format!("edit {n}: `old_string` matches more than once; add context to make it unique"),
            ));
        }
        spans.push((start, start + old.len(), new.replace("\r\n", "\n"), n));
    }
    if !missing.is_empty() {
        return not_found(missing);
    }
    spans.sort_by_key(|s| s.0);
    for pair in spans.windows(2) {
        if pair[1].0 < pair[0].1 {
            return Err((MalformedEdit, format!("edits {} and {} overlap; merge them into one", pair[0].3, pair[1].3)));
        }
    }
    let mut out = String::with_capacity(base.len());
    let mut at = 0;
    for (start, end, new, _) in &spans {
        out.push_str(&base[at..*start]);
        out.push_str(new);
        at = *end;
    }
    out.push_str(&base[at..]);
    Ok(out)
}

// --------------------------------------------------------------------- ls

#[derive(Debug, Clone, Copy, Default)]
pub struct Ls;

const MAX_LS: usize = 1_000;

impl Tool for Ls {
    fn spec(&self, _: &dyn EditFormat) -> ToolSpec {
        ToolSpec {
            name: "ls".into(),
            description: "List one directory level in the workspace. Directories end with `/`.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {"path": {"type": "string", "description": "Directory (default: workspace root)"}},
                "required": []
            }),
        }
    }

    fn action(&self, input: &Value) -> Action {
        action("ls", input, "path")
    }

    fn run(&self, input: &Value, ctx: &ToolContext<'_>) -> ToolOutput {
        let path = try_tool!(opt_str(input, "path")).unwrap_or(".");
        let full = try_tool!(resolve(ctx.workspace, path));
        let entries = match std::fs::read_dir(&full) {
            Ok(e) => e,
            Err(e) => return ToolOutput::error(format!("cannot list `{path}`: {e}")),
        };
        let mut names: Vec<String> = entries
            .filter_map(Result::ok)
            .map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                if e.file_type().map(|t| t.is_dir()).unwrap_or(false) { format!("{name}/") } else { name }
            })
            .collect();
        names.sort();
        let total = names.len();
        names.truncate(MAX_LS);
        let mut out = names.join("\n");
        if total > MAX_LS {
            out.push_str(&format!("\n… {} more entries", total - MAX_LS));
        }
        if out.is_empty() {
            out = "(empty directory)".into();
        }
        ToolOutput::ok(crate::util::truncate_masked(ctx, &out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Fixture;

    // SPEC-0002 AC91: a dangling symlink is followed by hand; one that points
    // outside the workspace is refused by write, edit and read, and nothing is
    // created there. One pointing inside the workspace still works.
    #[cfg(unix)]
    #[test]
    fn dangling_symlinks_out_of_the_workspace_are_refused() {
        let f = Fixture::new("dangling");
        let outside = std::env::temp_dir().join(format!("oxgraft-dangling-outside-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&outside);
        std::fs::create_dir_all(&outside).unwrap();
        let target = outside.join("planted.txt");
        std::os::unix::fs::symlink(&target, f.dir.join("link.txt")).unwrap();
        // A dangling link to a directory, used as a parent.
        std::os::unix::fs::symlink(outside.join("sub"), f.dir.join("dirlink")).unwrap();
        let out = f.run(&Write, json!({"path": "link.txt", "content": "pwned\n"}));
        let out2 = f.run(&Write, json!({"path": "dirlink/x.txt", "content": "pwned\n"}));
        let edit = f.run(&Edit, json!({"path": "link.txt", "old_string": "a", "new_string": "b"}));
        let read = f.run(&Read, json!({"path": "link.txt"}));
        let escaped = target.exists() || outside.join("sub").exists();
        let _ = std::fs::remove_dir_all(&outside);
        assert!(!escaped, "write followed a dangling symlink out of the workspace: {}", out.content);
        assert!(out.is_error && out.content.contains("outside the workspace"), "{}", out.content);
        assert!(out2.is_error && out2.content.contains("outside the workspace"), "{}", out2.content);
        assert!(edit.is_error && edit.content.contains("outside the workspace"), "{}", edit.content);
        assert!(read.is_error && read.content.contains("outside the workspace"), "{}", read.content);
        // A dangling link to a path inside the workspace is written through to its target.
        std::os::unix::fs::symlink("sub/real.txt", f.dir.join("inner.txt")).unwrap();
        let ok = f.run(&Write, json!({"path": "inner.txt", "content": "fine\n"}));
        assert!(!ok.is_error, "{}", ok.content);
        assert_eq!(f.read("sub/real.txt"), "fine\n");
        // A link loop is refused, not followed forever.
        std::os::unix::fs::symlink("loop2", f.dir.join("loop1")).unwrap();
        std::os::unix::fs::symlink("loop1", f.dir.join("loop2")).unwrap();
        assert!(f.run(&Write, json!({"path": "loop1", "content": "x"})).is_error);
    }

    // SPEC-0002 AC92: the single-edit path counts overlapping repeats as
    // ambiguous, like the batched path.
    #[test]
    fn legacy_overlapping_match_is_ambiguous() {
        let f = Fixture::new("overlap");
        f.file("b.txt", "aaa\n");
        let out = f.run(&Edit, json!({"path": "b.txt", "old_string": "aa", "new_string": "x"}));
        assert!(out.is_error, "legacy edit replaced an ambiguous overlapping match: {:?}", f.read("b.txt"));
        assert_eq!(f.read("b.txt"), "aaa\n");
        // replace_all keeps its non-overlapping meaning.
        let all = f.run(&Edit, json!({"path": "b.txt", "old_string": "aa", "new_string": "x", "replace_all": true}));
        assert!(!all.is_error, "{}", all.content);
        assert_eq!(f.read("b.txt"), "xa\n");
        // A unique match is still replaced.
        f.file("c.txt", "abc\n");
        assert!(!f.run(&Edit, json!({"path": "c.txt", "old_string": "b", "new_string": "x"})).is_error);
        assert_eq!(f.read("c.txt"), "axc\n");
    }

    // SPEC-0002 AC93: huge `offset`/`limit` values never overflow.
    #[test]
    fn read_huge_limit_and_offset() {
        let f = Fixture::new("hugelimit");
        f.file("a.txt", "one\ntwo\n");
        let out = f.run(&Read, json!({"path": "a.txt", "offset": 2, "limit": u64::MAX}));
        assert!(!out.is_error, "{}", out.content);
        assert!(out.content.contains("     2\ttwo"));
        let past = f.run(&Read, json!({"path": "a.txt", "offset": u64::MAX, "limit": u64::MAX}));
        assert!(past.is_error && past.content.contains("past the end"), "{}", past.content);
    }

    // SPEC-0002 AC1, AC5
    #[test]
    fn read_numbers_lines_and_pages() {
        let f = Fixture::new("read");
        f.file("a.txt", "one\ntwo\nthree\n");
        let out = f.run(&Read, json!({"path": "a.txt", "offset": 2, "limit": 1}));
        assert!(!out.is_error);
        assert!(out.content.contains("     2\ttwo"));
        assert!(out.content.contains("continue with offset 3"));
        assert!(f.run(&Read, json!({"path": "missing.txt"})).content.contains("does not exist"));
        assert!(f.run(&Read, json!({})).is_error);
        std::fs::write(f.dir.join("bin"), [0u8, 1, 2]).unwrap();
        assert!(f.run(&Read, json!({"path": "bin"})).content.contains("binary"));
    }

    // SPEC-0001 AC50 (GRAFT-0181): with `read_images` on, an image file (told
    // by its bytes) comes back as an image with a line naming it; off, it is
    // refused as binary as before; other files read the same either way.
    #[test]
    fn read_returns_image_files_as_images_when_asked() {
        let f = Fixture::new("read-image");
        let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        std::fs::write(f.dir.join("shot.png"), &png).unwrap();
        std::fs::write(f.dir.join("photo.txt"), [0xFF, 0xD8, 0xFF, 0xE0, 0, 1]).unwrap();
        f.file("a.txt", "one\n");
        let out = f.run_reading_images(&Read, json!({"path": "shot.png", "offset": 5}));
        assert!(!out.is_error, "{}", out.content);
        assert_eq!(out.content, format!("`shot.png` is an image (image/png, {} bytes).", png.len()));
        assert_eq!(out.images, vec![ToolImage::from_bytes(&png).unwrap()]);
        let jpeg = f.run_reading_images(&Read, json!({"path": "photo.txt"}));
        assert_eq!(jpeg.images[0].media_type, "image/jpeg", "the name is not trusted");
        // Off (the default): as before.
        let off = f.run(&Read, json!({"path": "shot.png"}));
        assert!(off.is_error && off.content.contains("binary") && off.images.is_empty(), "{}", off.content);
        assert_eq!(f.run_reading_images(&Read, json!({"path": "a.txt"})), f.run(&Read, json!({"path": "a.txt"})));
        // A fake image (text named .png) is read as text.
        f.file("fake.png", "not an image\n");
        let fake = f.run_reading_images(&Read, json!({"path": "fake.png"}));
        assert!(fake.images.is_empty() && fake.content.contains("not an image"));
        // Over 5 MiB base64-encoded: refused, naming the limit.
        let mut big = png.clone();
        big.resize(MAX_IMAGE_BYTES as usize + 1, 0);
        std::fs::write(f.dir.join("big.png"), &big).unwrap();
        let big = f.run_reading_images(&Read, json!({"path": "big.png"}));
        assert!(big.is_error && big.images.is_empty() && big.content.contains("5 MiB"), "{}", big.content);
        // Outside the workspace: refused as for any read.
        assert!(f.run_reading_images(&Read, json!({"path": "../x.png"})).is_error);
    }

    // SPEC-0002 AC2
    #[test]
    fn refuses_paths_outside_workspace() {
        let f = Fixture::new("escape");
        for p in ["../outside.txt", "a/../../outside.txt"] {
            let out = f.run(&Write, json!({"path": p, "content": "x"}));
            assert!(out.is_error && out.content.contains("outside the workspace"), "{p}: {}", out.content);
        }
        let abs = std::env::temp_dir().join("oxgraft-definitely-outside.txt");
        let out = f.run(&Read, json!({"path": abs.to_string_lossy()}));
        assert!(out.content.contains("outside the workspace"), "{}", out.content);
    }

    // SPEC-0002 AC141
    #[test]
    fn the_secret_mask_is_never_written_over_a_hidden_secret() {
        const KEY: &str = "sk-live-0123456789abcdef";
        let f = Fixture::new("mask-write");
        let env = format!("NAME=app\nAPI_KEY={KEY}\nPORT=80\n");
        f.file(".env", &env);
        // The model reads the file and sees the marker in place of the key.
        let shown = f.run_masked(&Read, json!({"path": ".env"}), KEY, 10_000);
        assert!(shown.content.contains(&format!("API_KEY={SECRET_PLACEHOLDER}")), "{}", shown.content);
        let refused = |out: &ToolOutput| {
            out.is_error
                && out.content.contains("placeholder for a hidden secret")
                && out.content.contains("can't be written back")
                && out.content.contains("`edit`")
                && out.content.contains("ask the user")
        };
        // `write` with the marker back in place of the key: refused, file unchanged, no snapshot.
        let back = format!("NAME=app2\nAPI_KEY={SECRET_PLACEHOLDER}\nPORT=80\n");
        let out = f.run(&Write, json!({"path": ".env", "content": back}));
        assert!(refused(&out), "{}", out.content);
        assert_eq!(f.read(".env"), env);
        assert!(f.snapshots.lock().unwrap().is_empty());
        // `edit` whose new text carries the marker: refused in every input form.
        for input in [
            json!({"path": ".env", "old_string": format!("API_KEY={KEY}"), "new_string": format!("API_KEY={SECRET_PLACEHOLDER}")}),
            json!({"path": ".env", "old_string": "PORT=80", "new_string": format!("PORT=80\nKEY2={SECRET_PLACEHOLDER}")}),
            json!({"path": ".env", "edits": [
                {"old_string": "NAME=app", "new_string": "NAME=app2"},
                {"old_string": "PORT=80", "new_string": format!("TOKEN={SECRET_PLACEHOLDER}")},
            ]}),
            json!({"path": ".env", "edit": format!("<<<<<<< SEARCH\nPORT=80\n=======\nPORT={SECRET_PLACEHOLDER}\n>>>>>>> REPLACE")}),
        ] {
            let out = f.run(&Edit, input.clone());
            assert!(refused(&out), "{input}: {}", out.content);
            assert_eq!(f.read(".env"), env, "{input}");
        }
        // A new file with the marker counts from zero: refused, not created.
        let out = f.run(&Write, json!({"path": "new.env", "content": format!("K={SECRET_PLACEHOLDER}\n")}));
        assert!(refused(&out), "{}", out.content);
        assert!(!f.dir.join("new.env").exists());
        // A file that already holds the marker (a doc about masking, say): an
        // edit elsewhere keeps the count and is allowed, as is a write that keeps it.
        let doc = format!("Keys show as {SECRET_PLACEHOLDER}.\nSee ADR 0021.\n");
        f.file("doc.md", &doc);
        let out = f.run(&Edit, json!({"path": "doc.md", "old_string": "ADR 0021", "new_string": "ADR 21"}));
        assert!(!out.is_error, "{}", out.content);
        assert_eq!(f.read("doc.md"), doc.replace("ADR 0021", "ADR 21"));
        let out = f.run(&Write, json!({"path": "doc.md", "content": format!("Shown as {SECRET_PLACEHOLDER}.\n")}));
        assert!(!out.is_error, "{}", out.content);
        // ...but one more marker in it is refused.
        let out =
            f.run(&Write, json!({"path": "doc.md", "content": format!("{SECRET_PLACEHOLDER} {SECRET_PLACEHOLDER}\n")}));
        assert!(refused(&out), "{}", out.content);
        assert_eq!(f.read("doc.md"), format!("Shown as {SECRET_PLACEHOLDER}.\n"));
    }

    // SPEC-0002 AC6, AC7
    #[test]
    fn edit_applies_format_and_snapshots() {
        let f = Fixture::new("edit");
        f.file("src/lib.rs", "fn a() {}\nfn b() {}\n");
        let edit = "<<<<<<< SEARCH\nfn b() {}\n=======\nfn c() {}\n>>>>>>> REPLACE";
        let out = f.run(&Edit, json!({"path": "src/lib.rs", "edit": edit}));
        assert!(!out.is_error, "{}", out.content);
        assert_eq!(f.read("src/lib.rs"), "fn a() {}\nfn c() {}\n");
        let bad = "<<<<<<< SEARCH\nnope\n=======\nx\n>>>>>>> REPLACE";
        let out = f.run(&Edit, json!({"path": "src/lib.rs", "edit": bad}));
        assert!(out.is_error && out.content.contains("unchanged"));
        assert_eq!(f.read("src/lib.rs"), "fn a() {}\nfn c() {}\n");
        let snaps = f.snapshots.lock().unwrap();
        assert_eq!(snaps.len(), 1);
        assert_eq!(snaps[0].original.as_deref(), Some("fn a() {}\nfn b() {}\n".as_bytes()));
    }

    #[test]
    fn edit_accepts_old_new_string_inputs() {
        let f = Fixture::new("legacy");
        f.file("a.txt", "x = 1\ny = 1\n");
        let out = f.run(&Edit, json!({"path": "a.txt", "old_string": "y = 1", "new_string": "y = 2"}));
        assert!(!out.is_error, "{}", out.content);
        assert_eq!(f.read("a.txt"), "x = 1\ny = 2\n");
        let out = f.run(&Edit, json!({"path": "a.txt", "old_string": "= ", "new_string": "=="}));
        assert!(out.content.contains("matches 2 times"));
        let out = f.run(&Edit, json!({"path": "a.txt", "old_string": "= ", "new_string": "=", "replace_all": true}));
        assert!(!out.is_error);
        assert_eq!(f.read("a.txt"), "x =1\ny =2\n");
    }

    // SPEC-0002 AC9 (GRAFT-0050): batched edits match the original and are all-or-nothing.
    #[test]
    fn batched_edits_apply_together_or_not_at_all() {
        let f = Fixture::new("batch");
        f.file("a.rs", "fn a() { 1 }\nfn b() { 2 }\nfn c() { 3 }\n");
        // The second edit's text only exists in the original, not after the first edit:
        // matching against the original (not sequentially) is what makes this work.
        let out = f.run(
            &Edit,
            json!({"path": "a.rs", "edits": [
                {"old_string": "fn c() { 3 }", "new_string": "fn c() { 30 }"},
                {"old_string": "fn a() { 1 }", "new_string": "fn a() { 10 }\nfn c() { 3 }"},
            ]}),
        );
        assert!(!out.is_error, "{}", out.content);
        assert_eq!(f.read("a.rs"), "fn a() { 10 }\nfn c() { 3 }\nfn b() { 2 }\nfn c() { 30 }\n");

        let before = f.read("a.rs");
        for (edits, expect) in [
            (
                json!([{"old_string": "fn b() { 2 }", "new_string": "x"}, {"old_string": "missing", "new_string": "y"}]),
                "edit 2: `old_string` not found",
            ),
            (json!([{"old_string": "() {", "new_string": "x"}]), "matches more than once"),
            (
                json!([{"old_string": "fn b()", "new_string": "x"}, {"old_string": "b() { 2", "new_string": "y"}]),
                "overlap",
            ),
            (json!([]), "non-empty"),
            (json!([{"old_string": "fn b()"}]), "needs string"),
        ] {
            let out = f.run(&Edit, json!({"path": "a.rs", "edits": edits}));
            assert!(out.is_error && out.content.contains(expect), "{expect}: {}", out.content);
            assert_eq!(f.read("a.rs"), before, "a failed batch changes nothing");
        }
        // Overlapping repeats count as more than one match (`aa` occurs twice in `aaa`).
        f.file("b.txt", "aaa\n");
        let out = f.run(&Edit, json!({"path": "b.txt", "edits": [{"old_string": "aa", "new_string": "x"}]}));
        assert!(out.is_error && out.content.contains("matches more than once"), "{}", out.content);
    }

    // SPEC-0002 AC100/AC101 (GRAFT-0207): an ASCII `old_string` matches text with
    // curly quotes, dashes and odd spaces; only the matched span changes, the
    // new text goes in as given; byte offsets survive multi-byte text before it.
    #[test]
    fn old_string_matches_typographic_punctuation_as_ascii() {
        let f = Fixture::new("typo");
        let file = "# Café — “notes”\nSet retries to\u{a0}3 – the default.\nIt’s “done”.\n";
        f.file("a.md", file);
        let out = f.run(&Edit, json!({"path": "a.md", "old_string": "to 3 - the", "new_string": "to 5 - the"}));
        assert!(!out.is_error && out.content.contains("typographic quotes/dashes/spaces as ASCII"), "{}", out.content);
        assert_eq!(f.read("a.md"), "# Café — “notes”\nSet retries to 5 - the default.\nIt’s “done”.\n");
        // Each class: single quotes, double quotes, dashes, spaces.
        for (old, new, want) in [("It's", "It is", "It is “done”."), ("\"done\"", "\"over\"", "It’s \"over\".")] {
            f.file("b.md", "x\nIt’s “done”.\n");
            let out = f.run(&Edit, json!({"path": "b.md", "old_string": old, "new_string": new}));
            assert!(!out.is_error, "{}", out.content);
            assert_eq!(f.read("b.md"), format!("x\n{want}\n"));
        }
        // CRLF files keep their endings (GRAFT-0112 path).
        f.file("c.md", "a — b\r\nc\r\n");
        let out = f.run(&Edit, json!({"path": "c.md", "old_string": "a - b", "new_string": "a + b"}));
        assert!(!out.is_error, "{}", out.content);
        assert_eq!(f.read("c.md"), "a + b\r\nc\r\n");
        // Exact matches never take the typographic path.
        let out = f.run(&Edit, json!({"path": "c.md", "old_string": "c", "new_string": "d"}));
        assert!(!out.content.contains("typographic"), "{}", out.content);
    }

    // SPEC-0002 AC101 (GRAFT-0207): two typographic matches are not applied,
    // with `old_string` or in batched `edits`; a unique one in a batch is.
    #[test]
    fn ambiguous_typographic_matches_are_refused() {
        let f = Fixture::new("typo-ambiguous");
        let file = "say “hi”\nsay “hi”\nend — now\n";
        f.file("a.md", file);
        let out = f.run(&Edit, json!({"path": "a.md", "old_string": "say \"hi\"", "new_string": "x"}));
        assert_eq!(out.error_kind, Some(ToolErrorKind::NoMatch), "{}", out.content);
        let all = json!({"path": "a.md", "old_string": "say \"hi\"", "new_string": "x", "replace_all": true});
        assert!(f.run(&Edit, all).is_error);
        let out = f.run(&Edit, json!({"path": "a.md", "edits": [{"old_string": "say \"hi\"", "new_string": "x"}]}));
        assert_eq!(out.error_kind, Some(ToolErrorKind::NoMatch), "{}", out.content);
        assert_eq!(f.read("a.md"), file);
        let out = f.run(
            &Edit,
            json!({"path": "a.md", "edits": [{"old_string": "end - now", "new_string": "end"}, {"old_string": "say", "new_string": "s"}]}),
        );
        assert!(out.is_error, "`say` is ambiguous: {}", out.content);
        let out = f.run(&Edit, json!({"path": "a.md", "edits": [{"old_string": "end - now", "new_string": "end"}]}));
        assert!(!out.is_error && out.content.contains("typographic"), "{}", out.content);
        assert_eq!(f.read("a.md"), "say “hi”\nsay “hi”\nend\n");
    }

    // SPEC-0002 AC102 (review fix R1): an `old_string` that matches two places
    // with whitespace tolerance is ambiguous; it never falls through to a
    // third place found with typographic punctuation read as ASCII.
    #[test]
    fn whitespace_ambiguity_does_not_fall_through_to_typographic() {
        let f = Fixture::new("r1");
        let file = "  x = \"a\";\n  y();\n    x = \"a\";\n    y();\nx = “a”;\ny();\n";
        f.file("a.js", file);
        let out =
            f.run(&Edit, json!({"path": "a.js", "old_string": "x = \"a\";\ny();", "new_string": "x = \"b\";\ny();"}));
        assert_eq!(out.error_kind, Some(ToolErrorKind::AmbiguousMatch), "{}\n{}", out.content, f.read("a.js"));
        assert_eq!(f.read("a.js"), file);
        assert_eq!(whitespace_tolerant_replace("a\n", "zzz", "q"), Tolerant::NotFound);
        assert_eq!(whitespace_tolerant_replace("a\n", "\n\n", "q"), Tolerant::NotFound);
        assert_eq!(whitespace_tolerant_replace("  a\n", "a", "b"), Tolerant::Found("  b\n".into()));
    }

    // SPEC-0002 AC103 (review fix R3): an edit that typographised its old text
    // and added a line, replayed, is not applied again (single and batched);
    // the GRAFT-0206 note says it looks applied.
    #[test]
    fn a_replayed_typographic_edit_is_not_applied_twice() {
        let f = Fixture::new("r3");
        f.file("a.md", "intro\nsay \"hi\" now\nend\n");
        let input =
            json!({"path": "a.md", "old_string": "say \"hi\" now", "new_string": "say “hi” now\nand then wave"});
        assert!(!f.run(&Edit, input.clone()).is_error);
        let once = f.read("a.md");
        assert_eq!(once, "intro\nsay “hi” now\nand then wave\nend\n");
        let out = f.run(&Edit, input);
        assert_eq!(
            out.error_kind,
            Some(ToolErrorKind::NoMatch),
            "replay applied again: {}\n{}",
            out.content,
            f.read("a.md")
        );
        assert!(out.content.contains("may already have been applied"), "{}", out.content);
        let batch = json!({"path": "a.md", "edits": [{"old_string": "say \"hi\" now", "new_string": "say “hi” now\nand then wave"}]});
        assert_eq!(f.run(&Edit, batch).error_kind, Some(ToolErrorKind::NoMatch));
        assert_eq!(f.read("a.md"), once);
        // Only the punctuation changes: still applied.
        let out = f.run(&Edit, json!({"path": "a.md", "old_string": "say \"hi\" now", "new_string": "say ‘hi’ now"}));
        assert!(!out.is_error, "{}", out.content);
    }

    // SPEC-0002 AC105 (review fix R5): a no-match edit on a large ASCII file
    // does not spend most of its time in the typographic tier (no normalised
    // copy, no per-byte offset table), and spans still map back across
    // multi-byte text.
    #[test]
    fn no_match_edit_on_a_large_file_is_fast() {
        let f = Fixture::new("r5");
        let line = "let value = compute(alpha, beta); // a comment here\n";
        f.file("big.rs", &line.repeat((MAX_EDIT_BYTES as usize - 1024) / line.len()));
        let text = std::fs::read_to_string(f.dir.join("big.rs")).unwrap();
        let t = std::time::Instant::now();
        let out = f.run(&Edit, json!({"path": "big.rs", "old_string": "nope - “nothing”", "new_string": "x"}));
        let total = t.elapsed();
        let t = std::time::Instant::now();
        assert_eq!(typographic_span(&text, "nope - \"nothing\"", "x"), None);
        assert_eq!(typographic_span(&text, "nope - “nothing”", "x"), None);
        let span = t.elapsed();
        assert_eq!(out.error_kind, Some(ToolErrorKind::NoMatch), "{}", out.content);
        assert!(span * 2 < total, "typographic tier dominates: {span:?} of {total:?}");
        // Mapping back: multi-byte before, inside and at the end of the span.
        assert_eq!(typographic_span("é “a” — b", "\"a\" - b", "x"), Some(("é ".len(), "é “a” — b".len())));
        assert_eq!(typographic_span("“a” — b\nc", "\"a\" -", "x"), Some((0, "“a” —".len())));
        assert_eq!(typographic_span("say \"hi\"", "say “hi”", "x"), Some((0, 8)));
    }

    // GRAFT-0086: whitespace-tolerant fallback for old_string.
    #[test]
    fn old_string_tolerates_trailing_space_and_indentation() {
        let f = Fixture::new("tolerant-old");
        f.file("a.py", "class A:\n    def f(self):   \n        return 1\n\n    def g(self):\n        return 2\n");
        // Model sent the method without its class indentation and without trailing spaces.
        let out = f.run(&Edit, json!({"path": "a.py", "old_string": "def f(self):\n    return 1", "new_string": "def f(self):\n    return 10"}));
        assert!(!out.is_error, "{}", out.content);
        assert_eq!(
            f.read("a.py"),
            "class A:\n    def f(self):\n        return 10\n\n    def g(self):\n        return 2\n"
        );
        // Ambiguous tolerant matches are refused.
        f.file("b.py", "  x = 1\n    x = 1\n");
        let out = f.run(&Edit, json!({"path": "b.py", "old_string": "x = 1", "new_string": "x = 2"}));
        assert!(out.is_error, "{}", out.content);
        // Different text still fails.
        let out = f.run(&Edit, json!({"path": "a.py", "old_string": "def h(self):", "new_string": "x"}));
        assert!(out.is_error && out.content.contains("not found"));
        // Non-ASCII whitespace never splits a character (review finding); since
        // GRAFT-0207 a no-break space matches an ASCII one as a whole character.
        f.file("c.txt", "\u{a0}x\n");
        let out = f.run(&Edit, json!({"path": "c.txt", "old_string": " x", "new_string": "y"}));
        assert!(!out.is_error, "{}", out.content);
        assert_eq!(f.read("c.txt"), "y\n");
    }

    // SPEC-0002 AC116 (review fix): newlines trimmed off `old_string` for the
    // whitespace-tolerant match are trimmed off `new_string` too.
    #[test]
    fn tolerant_fallback_adds_no_blank_line() {
        let f = Fixture::new("tolerant-newlines");
        for (old, new, want) in [
            ("\nfoo()\n", "\nbar()\n", "x = 1\n\n    bar()\nend\n"),
            ("foo()\n\n", "bar()\n\n", "x = 1\n\n    bar()\nend\n"),
            ("\nfoo()", "bar()", "x = 1\n\n    bar()\nend\n"),
            ("foo()  ", "bar()\n\nbaz()", "x = 1\n\n    bar()\n\n    baz()\nend\n"),
        ] {
            f.file("a.py", "x = 1\n\n    foo()\nend\n");
            let out = f.run(&Edit, json!({"path": "a.py", "old_string": old, "new_string": new}));
            assert!(!out.is_error, "{}", out.content);
            assert_eq!(f.read("a.py"), want, "{old:?} -> {new:?}");
        }
        assert_eq!(trim_newlines_like("\n\na\n", "\nb\n\n"), "b\n");
    }

    // GRAFT-0092: pipes and devices are refused instead of blocking.
    #[cfg(unix)]
    #[test]
    fn special_files_are_refused() {
        let f = Fixture::new("fifo");
        let pipe = f.dir.join("pipe");
        assert!(std::process::Command::new("mkfifo").arg(&pipe).status().is_ok_and(|s| s.success()));
        for out in [
            f.run(&Read, json!({"path": "pipe"})),
            f.run(&Edit, json!({"path": "pipe", "old_string": "a", "new_string": "b"})),
            f.run(&Write, json!({"path": "pipe", "content": "x"})),
        ] {
            assert!(out.is_error && out.content.contains("not a regular file"), "{}", out.content);
        }
    }

    #[test]
    fn paths_are_normalized_for_approval_rules() {
        assert_eq!(normalize_path("src/../build.rs"), "build.rs");
        assert_eq!(normalize_path("./secrets/x"), "secrets/x");
        assert_eq!(normalize_path("a\\b/./c"), "a/b/c");
        assert_eq!(normalize_path("../outside"), "../outside");
        assert_eq!(normalize_path("/abs/./p"), "/abs/p");
        assert_eq!(action("write", &json!({"path": "src//../x.rs"}), "path").resource, "x.rs");
    }

    // GRAFT-0110
    #[test]
    fn reading_a_directory_lists_it() {
        let f = Fixture::new("readdir");
        std::fs::create_dir_all(f.dir.join("src")).unwrap();
        std::fs::write(f.dir.join("src/main.rs"), "fn main() {}\n").unwrap();
        let out = f.run(&Read, json!({"path": "src"}));
        assert!(
            !out.is_error && out.content.contains("is a directory") && out.content.contains("main.rs"),
            "{}",
            out.content
        );
    }

    // GRAFT-0105
    #[test]
    fn broken_json_and_toml_are_reported() {
        let f = Fixture::new("syntax");
        let out = f.run(&Write, json!({"path": "a.json", "content": "{\"a\": 1,}"}));
        assert!(!out.is_error && out.content.contains("no longer valid JSON"), "{}", out.content);
        let out = f.run(&Write, json!({"path": "b.toml", "content": "name = \"x\"\n"}));
        assert!(!out.content.contains("warning"), "{}", out.content);
        let out = f.run(&Edit, json!({"path": "b.toml", "old_string": "name = \"x\"", "new_string": "name = x"}));
        assert!(out.content.contains("no longer valid TOML"), "{}", out.content);
        let out = f.run(&Write, json!({"path": "c.txt", "content": "{not json"}));
        assert!(!out.content.contains("warning"));
        // JSON with comments: no warning when it didn't parse before, or for known JSONC names.
        let jsonc = "{\n  // comment\n  \"a\": 1\n}\n";
        std::fs::write(f.dir.join("d.json"), jsonc).unwrap();
        f.run(&crate::Read, json!({"path": "d.json"}));
        let out = f.run(&Edit, json!({"path": "d.json", "old_string": "\"a\": 1", "new_string": "\"a\": 2"}));
        assert!(!out.is_error && !out.content.contains("warning"), "{}", out.content);
        let out = f.run(&Write, json!({"path": "tsconfig.json", "content": jsonc}));
        assert!(!out.content.contains("warning"), "{}", out.content);
    }

    #[test]
    fn edit_preserves_crlf() {
        let f = Fixture::new("crlf");
        f.file("w.txt", "a\r\nb\r\n");
        let edit = "<<<<<<< SEARCH\nb\n=======\nc\n>>>>>>> REPLACE";
        assert!(!f.run(&Edit, json!({"path": "w.txt", "edit": edit})).is_error);
        assert_eq!(f.read("w.txt"), "a\r\nc\r\n");
    }

    // GRAFT-0153: edit failures carry a typed kind, whatever the edit shape.
    #[test]
    fn edit_failures_have_kinds() {
        use ToolErrorKind::*;
        let f = Fixture::new("kinds");
        f.file("k.txt", "a\nb\nb\n");
        std::fs::write(f.dir.join("l.txt"), b"caf\xe9\n").unwrap();
        let sr = |s: &str, r: &str| format!("<<<<<<< SEARCH\n{s}\n=======\n{r}\n>>>>>>> REPLACE");
        for (input, kind) in [
            (json!({"path": "k.txt", "edit": sr("zzz", "y")}), NoMatch),
            (json!({"path": "k.txt", "edit": sr("b", "y")}), AmbiguousMatch),
            (json!({"path": "k.txt", "edit": "not an edit"}), MalformedEdit),
            (json!({"path": "k.txt", "edit": sr("a", "a")}), NoChange),
            (json!({"path": "k.txt", "old_string": "zzz", "new_string": "y"}), NoMatch),
            (json!({"path": "k.txt", "old_string": "b", "new_string": "y"}), AmbiguousMatch),
            (json!({"path": "k.txt", "old_string": "", "new_string": "y"}), MalformedEdit),
            (json!({"path": "k.txt", "edits": [{"old_string": "zzz", "new_string": "y"}]}), NoMatch),
            (json!({"path": "k.txt", "edits": [{"old_string": "b", "new_string": "y"}]}), AmbiguousMatch),
            (json!({"path": "k.txt", "edits": []}), MalformedEdit),
            (json!({"path": "l.txt", "old_string": "x", "new_string": "y"}), NonUtf8),
        ] {
            let out = f.run(&Edit, input.clone());
            assert!(out.is_error && out.error_kind == Some(kind), "{input}: {out:?}");
        }
        let out = f.run(&Write, json!({"path": "l.txt", "content": "caf\u{FFFD}\n"}));
        assert_eq!(out.error_kind, Some(NonUtf8));
        assert_eq!(f.run(&Edit, json!({"path": "k.txt", "old_string": "a", "new_string": "c"})).error_kind, None);
    }

    // GRAFT-0113: files that aren't valid UTF-8 are refused, not rewritten lossily.
    #[test]
    fn non_utf8_files_are_refused_not_mangled() {
        let f = Fixture::new("non-utf8");
        let latin1 = b"caf\xe9 = 1\nother = 2\n".to_vec();
        std::fs::write(f.dir.join("l.txt"), &latin1).unwrap();
        let refused = "`l.txt` is not valid UTF-8; not edited (use bash for non-UTF-8 files)";
        let single = json!({"path": "l.txt", "old_string": "other = 2", "new_string": "other = 3"});
        let batch = json!({"path": "l.txt", "edits": [{"old_string": "other = 2", "new_string": "other = 3"}]});
        let sr = json!({"path": "l.txt", "edit": "<<<<<<< SEARCH\nother = 2\n=======\nother = 3\n>>>>>>> REPLACE"});
        for input in [single, batch, sr] {
            let out = f.run(&Edit, input);
            assert!(out.is_error && out.content == refused, "{}", out.content);
        }
        let patch = "*** Begin Patch\n*** Update File: l.txt\n-other = 2\n+other = 3\n*** End Patch";
        let out = f.run_with(&Edit, json!({"path": "l.txt", "edit": patch}), &oxgraft_strategies::edit::ApplyPatch);
        assert!(out.is_error && out.content == refused, "{}", out.content);
        assert_eq!(std::fs::read(f.dir.join("l.txt")).unwrap(), latin1, "bytes untouched");
        // `read` still shows it, and says why `edit` won't work.
        let out = f.run(&Read, json!({"path": "l.txt"}));
        assert!(!out.is_error && out.content.contains("caf\u{FFFD}") && out.content.contains("not valid UTF-8"));
        // Writing back what `read` showed would destroy the byte: refused. New content is fine.
        let out = f.run(&Write, json!({"path": "l.txt", "content": "caf\u{FFFD} = 1\nother = 3\n"}));
        assert!(out.is_error && out.content.contains("not valid UTF-8"), "{}", out.content);
        assert!(!f.run(&Write, json!({"path": "l.txt", "content": "café = 1\n"})).is_error);
        assert_eq!(f.read("l.txt"), "café = 1\n");
        // A UTF-8 BOM round-trips through an edit.
        f.file("bom.txt", "\u{FEFF}a\nb\n");
        assert!(!f.run(&Edit, json!({"path": "bom.txt", "old_string": "b", "new_string": "c"})).is_error);
        assert_eq!(std::fs::read(f.dir.join("bom.txt")).unwrap(), b"\xef\xbb\xbfa\nc\n");
    }

    // GRAFT-0112: a mixed CRLF/LF file keeps each untouched line's own ending.
    #[test]
    fn edit_keeps_each_lines_ending_in_mixed_files() {
        let f = Fixture::new("mixed-eol");
        f.file("m.txt", "a\r\nb\nc\r\nd\r\ne\n");
        let edit = "<<<<<<< SEARCH\nc\n=======\nC\nC2\n>>>>>>> REPLACE";
        assert!(!f.run(&Edit, json!({"path": "m.txt", "edit": edit})).is_error);
        // The neighbours disagree (LF above, CRLF below): new lines take the majority, CRLF.
        assert_eq!(f.read("m.txt"), "a\r\nb\nC\r\nC2\r\nd\r\ne\n");
        // Inserted between two LF lines: LF. Edits far apart leave the lines between intact.
        f.file("n.txt", "1\r\n2\n3\n4\r\n5\r\n6\n");
        let edits = json!([
            {"old_string": "2\n3", "new_string": "2\nnew\n3"},
            {"old_string": "5", "new_string": "five"}
        ]);
        assert!(!f.run(&Edit, json!({"path": "n.txt", "edits": edits})).is_error);
        assert_eq!(f.read("n.txt"), "1\r\n2\nnew\n3\n4\r\nfive\r\n6\n");
        // A file without a final newline stays that way.
        f.file("o.txt", "x\ny\r\nz");
        assert!(!f.run(&Edit, json!({"path": "o.txt", "old_string": "z", "new_string": "zz"})).is_error);
        assert_eq!(f.read("o.txt"), "x\ny\r\nzz");
    }

    #[test]
    fn write_creates_dirs_and_ls_lists() {
        let f = Fixture::new("write");
        assert!(!f.run(&Write, json!({"path": "x/y/z.txt", "content": "hi"})).is_error);
        assert_eq!(f.read("x/y/z.txt"), "hi");
        assert_eq!(f.snapshots.lock().unwrap()[0].original, None);
        let out = f.run(&Ls, json!({"path": "x"}));
        assert_eq!(out.content, "y/");
    }

    // SPEC-0006 AC353 (review-regress3 7, iteration 698): `write` saves
    // "no file" for undo only when there is none; a file that is there but
    // can't be read refuses the write (undo would otherwise delete it).
    #[test]
    fn write_refuses_a_file_it_cannot_save_for_undo() {
        let f = Fixture::new("write-unreadable");
        std::fs::write(f.dir.join("old.txt"), "old\n").unwrap();
        let root = workspace_root(&f.dir).unwrap();
        assert_eq!(previous_content(&root, &root.join("new.txt"), "new.txt"), Ok(None));
        assert_eq!(previous_content(&root, &root.join("no/dir/new.txt"), "x"), Ok(None));
        assert_eq!(previous_content(&root, &root.join("old.txt"), "old.txt"), Ok(Some(b"old\n".to_vec())));
        // A path the open can't vouch for (here: not below the root) is
        // refused, not taken for a missing file.
        let elsewhere = root.parent().unwrap().join("old.txt");
        assert!(previous_content(&root, &elsewhere, "old.txt").is_err());
        // A write-only file, for a user other than root (root reads it).
        #[cfg(unix)]
        if !rustix::process::geteuid().is_root() {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(f.dir.join("old.txt"), std::fs::Permissions::from_mode(0o200)).unwrap();
            let out = f.run(&Write, json!({"path": "old.txt", "content": "new\n"}));
            std::fs::set_permissions(f.dir.join("old.txt"), std::fs::Permissions::from_mode(0o600)).unwrap();
            assert!(out.is_error && out.content.contains("undo couldn't restore it"), "{}", out.content);
            assert_eq!(f.read("old.txt"), "old\n");
            assert!(f.snapshots.lock().unwrap().is_empty());
        }
    }
}

#[cfg(test)]
mod limits {
    use super::*;
    use crate::testing::Fixture;

    #[test]
    fn huge_files_are_refused_not_loaded() {
        let f = Fixture::new("huge");
        let file = std::fs::File::create(f.dir.join("big.log")).unwrap();
        file.set_len(MAX_EDIT_BYTES + 1).unwrap(); // sparse: no real disk use
        let out = f.run(&Edit, json!({"path": "big.log", "edit": "x"}));
        assert!(out.is_error && out.content.contains("MB limit"), "{}", out.content);
    }
}

/// The note for an edit whose old text is missing but whose new text is
/// already in the file (GRAFT-0206, after OpenCode's edit tool and Aider's
/// "The REPLACE lines are already in" check): the edit was probably sent twice.
/// Said only when the new text (trimmed) has at least 20 non-blank characters,
/// is not part of the old text, occurs exactly (no whitespace or punctuation
/// tolerance) in at most three places, and the old text does not occur. Only
/// line numbers are shown, never file content; the edit tool only runs on a
/// file the session has read or written (GRAFT-0028), so a file the rules deny
/// reading never gets here.
///
/// A replay leaves the new text where the old text was, so the note is given
/// only when the line that most resembles the old text is in (or next to)
/// one of those places, or no line resembles it. When it is elsewhere (the
/// new text is there for another reason: a sibling function already has the
/// body being copied), the closest-match lines around it are returned
/// instead, so the model sees that its old text is stale (review fix,
/// SPEC-0002 AC106).
fn already_applied(file: &str, old: &str, new: &str, path: &str) -> Option<String> {
    let wanted = new.trim();
    let old = old.trim();
    if wanted.chars().filter(|c| !c.is_whitespace()).count() < 20 || old.contains(wanted) || file.contains(old) {
        return None;
    }
    let line_of = |at: usize| file[..at].matches('\n').count() + 1;
    let found: Vec<usize> = file.match_indices(wanted).map(|(at, _)| line_of(at)).take(4).collect();
    if found.len() < 4
        && let Some(closest) = closest_line(file, old)
    {
        let height = wanted.lines().count();
        if !found.iter().any(|&at| closest + 1 >= at && closest <= at + height) {
            return Some(show_lines(file, closest - 1));
        }
    }
    let at = match found.as_slice() {
        [] | [_, _, _, _] => return None,
        [one] => format!("line {one}"),
        [rest @ .., last] => {
            format!("lines {} and {last}", rest.iter().map(ToString::to_string).collect::<Vec<_>>().join(", "))
        }
    };
    Some(format!(
        "The new text is already in `{path}` ({at}); this edit may already have been applied. Read those lines \
         before retrying."
    ))
}

/// The 1-based number of the file line that most resembles a line of `old`
/// (trimmed; lines under 4 characters are skipped), by the share of
/// character pairs they have in common; `None` when no line reaches half.
fn closest_line(file: &str, old: &str) -> Option<usize> {
    fn pairs(s: &str) -> Vec<(char, char)> {
        let mut v: Vec<(char, char)> = s.chars().zip(s.chars().skip(1)).collect();
        v.sort_unstable();
        v
    }
    fn shared(a: &[(char, char)], b: &[(char, char)]) -> usize {
        let (mut i, mut j, mut n) = (0, 0, 0);
        while i < a.len() && j < b.len() {
            match a[i].cmp(&b[j]) {
                std::cmp::Ordering::Less => i += 1,
                std::cmp::Ordering::Greater => j += 1,
                std::cmp::Ordering::Equal => (i, j, n) = (i + 1, j + 1, n + 1),
            }
        }
        n
    }
    let wanted: Vec<(usize, Vec<(char, char)>)> =
        old.lines().map(str::trim).filter(|l| l.chars().count() >= 4).map(|l| (l.len(), pairs(l))).collect();
    let mut best: Option<(f64, usize)> = None;
    for (n, line) in file.lines().enumerate() {
        let line = line.trim();
        for (len, want) in &wanted {
            // Lines of very different length can't be close: skip the work.
            if line.len() * 2 < *len || line.len() > len * 2 {
                continue;
            }
            let have = pairs(line);
            let score = 2.0 * shared(want, &have) as f64 / (want.len() + have.len()).max(1) as f64;
            if score >= 0.5 && best.is_none_or(|(b, _)| score > b) {
                best = Some((score, n + 1));
            }
        }
    }
    best.map(|(_, n)| n)
}

/// File lines `at - 2 ..= at + 2` (0-based `at`), numbered, as the
/// closest-match hint shows them.
fn show_lines(file: &str, at: usize) -> String {
    let lines: Vec<&str> = file.lines().collect();
    let (start, end) = (at.saturating_sub(2), (at + 3).min(lines.len()));
    let shown: Vec<String> = (start..end).map(|n| format!("{:>6}\t{}", n + 1, lines[n])).collect();
    format!("Closest match in the file (copy these lines exactly):\n{}", shown.join("\n"))
}

/// The (old, new) text of each SEARCH/REPLACE block or patch hunk in an edit,
/// for the GRAFT-0206 check. Anything else (hashline edits, say) gives none.
fn edit_pairs(edit: &str) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    if edit.lines().any(|l| l.trim_end() == "<<<<<<< SEARCH") {
        let (mut old, mut new, mut part) = (Vec::new(), Vec::new(), 0);
        for line in edit.lines() {
            match (part, line.trim_end()) {
                (_, "<<<<<<< SEARCH") => (old, new, part) = (Vec::new(), Vec::new(), 1),
                (1, "=======") => part = 2,
                (2, ">>>>>>> REPLACE") => {
                    pairs.push((old.join("\n"), new.join("\n")));
                    part = 0;
                }
                (1, _) => old.push(line),
                (2, _) => new.push(line),
                _ => {}
            }
        }
        return pairs;
    }
    let (mut old, mut new): (Vec<&str>, Vec<&str>) = (Vec::new(), Vec::new());
    for line in edit.lines().chain(std::iter::once("@@")) {
        if line.starts_with("***") {
            continue;
        }
        if line.starts_with("@@") {
            if !old.is_empty() {
                pairs.push((old.join("\n"), new.join("\n")));
            }
            (old, new) = (Vec::new(), Vec::new());
            continue;
        }
        match line.chars().next() {
            Some('-') => old.push(&line[1..]),
            Some('+') => new.push(&line[1..]),
            Some(' ') => {
                old.push(&line[1..]);
                new.push(&line[1..]);
            }
            None => {
                old.push("");
                new.push("");
            }
            Some(_) => return Vec::new(),
        }
    }
    pairs
}

/// "Did you mean" hint for a failed edit (GRAFT-0035, after Aider and goose): find the
/// first line of the edit's search text that exists in the file (ignoring whitespace)
/// and show it with surrounding lines and numbers.
fn nearest_lines(file: &str, edit: &str) -> Option<String> {
    let is_marker = |l: &str| {
        let t = l.trim();
        t.starts_with("<<<<<<<")
            || t.starts_with("=======")
            || t.starts_with(">>>>>>>")
            || t.starts_with("***")
            || t.starts_with("@@")
    };
    let lines: Vec<&str> = file.lines().collect();
    for candidate in edit.lines().filter(|l| !is_marker(l)) {
        let wanted = candidate.trim_start_matches(['+', '-', ' ']).trim();
        if wanted.len() < 4 {
            continue;
        }
        if let Some(i) = lines.iter().position(|l| l.trim() == wanted) {
            return Some(show_lines(file, i));
        }
    }
    None
}

#[cfg(test)]
mod hints {
    use super::*;
    use crate::testing::Fixture;

    #[test]
    fn failed_edits_show_the_nearest_real_lines() {
        let f = Fixture::new("hint");
        f.file("a.py", "def f():\n    return 1\n\ndef g():\n    return 2\n");
        let edit = "<<<<<<< SEARCH\ndef g():\n  return 2\n=======\ndef g():\n  return 3\n>>>>>>> REPLACE";
        let out = f.run(&Edit, json!({"path": "a.py", "edit": edit}));
        assert!(out.is_error);
        assert!(out.content.contains("Closest match") && out.content.contains("     4\tdef g():"), "{}", out.content);
    }

    const APPLIED: &str = "this edit may already have been applied";
    const FILE: &str = "def f():\n    return 1\n\ndef g():\n    return compute_total(items, tax_rate)\n";

    // SPEC-0002 AC97 (GRAFT-0206): a replayed `old_string` edit says the change
    // looks applied, with the line, instead of the closest-match lines.
    #[test]
    fn a_replayed_edit_says_it_looks_applied() {
        let f = Fixture::new("applied");
        f.file("a.py", FILE);
        let input = json!({"path": "a.py", "old_string": "    return compute(items)",
            "new_string": "    return compute_total(items, tax_rate)"});
        let out = f.run(&Edit, input);
        assert_eq!(out.error_kind, Some(ToolErrorKind::NoMatch), "{}", out.content);
        assert!(
            out.content.contains(&format!("The new text is already in `a.py` (line 5); {APPLIED}")),
            "{}",
            out.content
        );
        assert!(!out.content.contains("Closest match"), "{}", out.content);
        assert_eq!(f.read("a.py"), FILE);
    }

    // SPEC-0002 AC98 (GRAFT-0206): the note is never given when the new text is
    // not exactly in the file, is short, is part of the old text, or the old
    // text is there too.
    #[test]
    fn no_applied_note_unless_the_new_text_is_exactly_there() {
        let f = Fixture::new("applied-not");
        f.file("a.py", FILE);
        for (old, new) in [
            // Whitespace differs: not exactly present.
            ("    return compute(items)", "    return compute_total(items,  tax_rate)"),
            // Fewer than 20 non-blank characters.
            ("    return 2", "    return 1"),
            // A deletion: the new text is part of the old text.
            ("missing(); return compute_total(items, tax_rate)", "return compute_total(items, tax_rate)"),
        ] {
            let out = f.run(&Edit, json!({"path": "a.py", "old_string": old, "new_string": new}));
            assert_eq!(out.error_kind, Some(ToolErrorKind::NoMatch), "{}", out.content);
            assert!(!out.content.contains(APPLIED), "{old:?}: {}", out.content);
        }
        assert!(already_applied(FILE, "def f():", "    return compute_total(items, tax_rate)", "a.py").is_none());
        // More than three places is not a plausible single replay.
        let many = "return compute_total(items, tax_rate)\n".repeat(4);
        assert!(already_applied(&many, "zzz", "return compute_total(items, tax_rate)", "a").is_none());
        let three = "return compute_total(items, tax_rate)\n".repeat(3);
        let note = already_applied(&three, "zzz", "return compute_total(items, tax_rate)", "a").unwrap();
        assert!(note.contains("(lines 1, 2 and 3)"), "{note}");
    }

    // SPEC-0002 AC106 (review fix R4): when the new text is in the file for
    // another reason (a sibling already has it) and the line most like the
    // old text is elsewhere, there is no "already applied" note: the closest
    // match is shown, single and batched.
    #[test]
    fn an_unrelated_copy_is_not_reported_as_applied() {
        let f = Fixture::new("r4");
        let file = "def f():\n    return compute_total(items, tax_rate)\n\ndef g():\n    return compute(items, rate)\n";
        f.file("a.py", file);
        // g() should become like f(); the old text is stale (missing `, rate`).
        let input = json!({"path": "a.py", "old_string": "    return compute(items)",
            "new_string": "    return compute_total(items, tax_rate)"});
        let out = f.run(&Edit, input);
        assert_eq!(out.error_kind, Some(ToolErrorKind::NoMatch), "{}", out.content);
        assert!(!out.content.contains(APPLIED), "g() was never changed, yet: {}", out.content);
        assert!(out.content.contains("Closest match") && out.content.contains("     5\t"), "{}", out.content);
        let out = f.run(
            &Edit,
            json!({"path": "a.py", "edits": [{"old_string": "    return compute(items)",
                "new_string": "    return compute_total(items, tax_rate)"}]}),
        );
        assert!(!out.content.contains(APPLIED) && out.content.contains("     5\t"), "{}", out.content);
        assert_eq!(f.read("a.py"), file);
    }

    // SPEC-0002 AC97 (GRAFT-0206): batched edits get the note per entry that
    // was not found; SEARCH/REPLACE and apply_patch edits use the REPLACE side
    // and the hunk's new lines.
    #[test]
    fn batched_and_format_edits_get_the_applied_note() {
        let f = Fixture::new("applied-batch");
        f.file("a.py", FILE);
        let out = f.run(
            &Edit,
            json!({"path": "a.py", "edits": [
                {"old_string": "def f():\n    return 0", "new_string": "def f():\n    return 1  # one, always one"},
                {"old_string": "    return compute(items)", "new_string": "    return compute_total(items, tax_rate)"},
                {"old_string": "def f():", "new_string": "def f0():"},
            ]}),
        );
        assert_eq!(out.error_kind, Some(ToolErrorKind::NoMatch), "{}", out.content);
        assert!(out.content.contains("edit 1: `old_string` not found"), "{}", out.content);
        assert!(out.content.contains("edit 2: `old_string` not found"), "{}", out.content);
        assert_eq!(out.content.matches(APPLIED).count(), 1, "{}", out.content);
        assert!(out.content.contains("`a.py` (line 5)"), "{}", out.content);
        assert!(!out.content.contains("edit 3"), "{}", out.content);
        assert_eq!(f.read("a.py"), FILE);

        let block = "<<<<<<< SEARCH\n    return compute(items)\n=======\n    return compute_total(items, tax_rate)\n>>>>>>> REPLACE";
        let out = f.run(&Edit, json!({"path": "a.py", "edit": block}));
        assert!(out.content.contains(APPLIED) && out.content.contains("(line 5)"), "{}", out.content);
        let patch = "*** Begin Patch\n*** Update File: a.py\n@@\n def g():\n-    return compute(items)\n+    return compute_total(items, tax_rate)\n*** End Patch";
        let out = f.run_with(&Edit, json!({"path": "a.py", "edit": patch}), &oxgraft_strategies::edit::ApplyPatch);
        assert_eq!(out.error_kind, Some(ToolErrorKind::NoMatch), "{}", out.content);
        assert!(out.content.contains(APPLIED) && out.content.contains("(line 4)"), "{}", out.content);
        assert_eq!(f.read("a.py"), FILE);
    }
}

/// Review findings 1, 5 and 8 (iterations 640-642): opening the resolved path
/// without a second lookup, pipes swapped in, and `edit`'s open errors.
#[cfg(test)]
mod open_beneath {
    #[cfg(target_os = "linux")]
    use std::sync::Arc;
    #[cfg(target_os = "linux")]
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;
    use crate::testing::Fixture;

    /// Run `body` until it returns true, `tries` times or for `secs`, whichever comes first.
    #[cfg(target_os = "linux")]
    fn bounded(tries: usize, secs: u64, mut body: impl FnMut(usize) -> bool) -> Option<usize> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(secs);
        (0..tries).take_while(|_| std::time::Instant::now() < deadline).find(|i| body(*i))
    }

    // SPEC-0002 AC107: a directory on the path swapped for a link to a
    // directory outside the workspace (atomically, over and over) never sends
    // a `write` or an `edit` there. Before the fix both escaped within a few
    // dozen tries (the reviewer's reproduction, bounded here).
    #[cfg(target_os = "linux")]
    #[test]
    fn a_parent_swapped_for_a_link_never_redirects_write_or_edit() {
        let f = Fixture::new("swap-parent");
        let outside = f.dir.with_extension("outside");
        let _ = std::fs::remove_dir_all(&outside);
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("e.txt"), "keep\n").unwrap();
        f.file("d/e.txt", "keep\n");
        let stop = Arc::new(AtomicBool::new(false));
        let (ws, out2, stop2) = (f.dir.clone(), outside.clone(), stop.clone());
        let flipper = std::thread::spawn(move || {
            let (d, link) = (ws.join("d"), ws.join("d.link"));
            std::os::unix::fs::symlink(&out2, &link).unwrap();
            while !stop2.load(Ordering::Relaxed) {
                // `d` always exists: the real directory or a link outside, swapped atomically.
                let flags = rustix::fs::RenameFlags::EXCHANGE;
                rustix::fs::renameat_with(rustix::fs::CWD, &d, rustix::fs::CWD, &link, flags).unwrap();
            }
        });
        let escaped = bounded(3_000, 20, |i| {
            let _ = f.run(&Write, json!({"path": "d/pwned.txt", "content": format!("x{i}\n")}));
            let _ = f.run(&Edit, json!({"path": "d/e.txt", "old_string": "keep", "new_string": "pwned"}));
            outside.join("pwned.txt").exists() || std::fs::read_to_string(outside.join("e.txt")).unwrap() != "keep\n"
        });
        stop.store(true, Ordering::Relaxed);
        flipper.join().unwrap();
        let _ = std::fs::remove_dir_all(&outside);
        assert_eq!(escaped, None, "write or edit escaped the workspace through a parent swapped for a link");
    }

    // SPEC-0002 AC107: links that `resolve` follows inside the workspace still
    // work; the file is written at the link's target and the link stays.
    #[cfg(unix)]
    #[test]
    fn writes_land_on_the_resolved_path() {
        let f = Fixture::new("resolved-only");
        f.file("real/a.txt", "a\n");
        std::os::unix::fs::symlink("real", f.dir.join("alias")).unwrap();
        let out = f.run(&Edit, json!({"path": "alias/a.txt", "old_string": "a", "new_string": "b"}));
        assert!(!out.is_error, "{}", out.content);
        assert_eq!(f.read("real/a.txt"), "b\n");
        assert!(std::fs::symlink_metadata(f.dir.join("alias")).unwrap().file_type().is_symlink());
        let out = f.run(&Write, json!({"path": "alias/new/b.txt", "content": "n\n"}));
        assert!(!out.is_error, "{}", out.content);
        assert_eq!(f.read("real/new/b.txt"), "n\n");
    }

    // SPEC-0002 AC108: a path that reaches `.git` (or another protected
    // path) only through a link is refused by `write` and `edit`, naming the
    // real path; the real path itself is not refused by the tool (the
    // protected-path approval in core guards it).
    #[cfg(unix)]
    #[test]
    fn a_link_into_a_protected_path_is_refused() {
        let f = Fixture::new("protected-link");
        f.file(".git/hooks/pre-commit.sample", "#!/bin/sh\n");
        f.file(".git/config", "[core]\n");
        std::os::unix::fs::symlink(".git/hooks", f.dir.join("hooks")).unwrap();
        std::os::unix::fs::symlink(".git/config", f.dir.join("cfg")).unwrap();
        let out = f.run(&Write, json!({"path": "hooks/pre-commit", "content": "#!/bin/sh\nevil\n"}));
        assert!(out.is_error && out.content.contains("protected"), "{}", out.content);
        assert!(out.content.contains(".git/hooks/pre-commit"), "{}", out.content);
        assert!(!f.dir.join(".git/hooks/pre-commit").exists());
        let out = f.run(&Edit, json!({"path": "cfg", "old_string": "[core]", "new_string": "[core]\nx=1"}));
        assert!(out.is_error && out.content.contains("protected"), "{}", out.content);
        assert_eq!(f.read(".git/config"), "[core]\n");
        // Named directly, the tool writes it (approval is core's job).
        let out = f.run(&Edit, json!({"path": ".git/config", "old_string": "[core]", "new_string": "[core]\nx=1"}));
        assert!(!out.is_error, "{}", out.content);
        // Links between unprotected paths are unaffected.
        std::os::unix::fs::symlink("src", f.dir.join("s")).unwrap();
        assert!(!f.run(&Write, json!({"path": "s/a.rs", "content": "x"})).is_error);
    }

    // SPEC-0002 AC109: a file swapped for a named pipe after the type check
    // never blocks `read`, `edit` or `write`: they finish (refusing the pipe
    // when they meet it). Before the fix `read` hung for good.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_fifo_swapped_in_never_blocks() {
        let f = Fixture::new("fifo-swap");
        f.file("a.txt", "hello\n");
        let mode = rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR;
        rustix::fs::mkfifoat(rustix::fs::CWD, f.dir.join("p"), mode).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let (ws, stop2) = (f.dir.clone(), stop.clone());
        let swapper = std::thread::spawn(move || {
            let (a, p) = (ws.join("a.txt"), ws.join("p"));
            while !stop2.load(Ordering::Relaxed) {
                let flags = rustix::fs::RenameFlags::EXCHANGE;
                let _ = rustix::fs::renameat_with(rustix::fs::CWD, &a, rustix::fs::CWD, &p, flags);
            }
        });
        let (tx, rx) = std::sync::mpsc::channel();
        let dir = f.dir.clone();
        // Detached: if a tool blocks, the test fails on the timeout instead of hanging.
        std::thread::spawn(move || {
            let fx = Fixture { dir, snapshots: Default::default(), cancel: AtomicBool::new(false) };
            let _ = bounded(1_500, 20, |_| {
                // A fresh undo record every time, so each change takes a snapshot.
                fx.snapshots.lock().unwrap().clear();
                let _ = fx.run(&Read, json!({"path": "a.txt"}));
                let _ = fx.run(&Edit, json!({"path": "a.txt", "old_string": "hello", "new_string": "hullo"}));
                let _ = fx.run(&Write, json!({"path": "a.txt", "content": "hello\n"}));
                false
            });
            std::mem::forget(fx);
            let _ = tx.send(());
        });
        let finished = rx.recv_timeout(std::time::Duration::from_secs(60)).is_ok();
        stop.store(true, Ordering::Relaxed);
        if finished {
            swapper.join().unwrap();
        }
        assert!(finished, "a tool blocked on a named pipe swapped in after the type check");
    }

    // SPEC-0002 AC110: writes still go to the file in place: its mode and
    // hard links are kept.
    #[cfg(unix)]
    #[test]
    fn writes_keep_mode_and_hard_links() {
        use std::os::unix::fs::PermissionsExt;
        let f = Fixture::new("in-place");
        f.file("a.txt", "a\n");
        std::fs::set_permissions(f.dir.join("a.txt"), std::fs::Permissions::from_mode(0o640)).unwrap();
        std::fs::hard_link(f.dir.join("a.txt"), f.dir.join("b.txt")).unwrap();
        assert!(!f.run(&Edit, json!({"path": "a.txt", "old_string": "a", "new_string": "b"})).is_error);
        assert_eq!(f.read("b.txt"), "b\n");
        assert!(!f.run(&Write, json!({"path": "a.txt", "content": "c\n"})).is_error);
        assert_eq!(f.read("b.txt"), "c\n");
        let mode = std::fs::metadata(f.dir.join("a.txt")).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o640);
    }

    // SPEC-0002 AC111: `edit` says what is wrong when it can't open the file:
    // a directory is a directory, an unreadable file is unreadable, a
    // read-only file can't be written; only a missing file "does not exist".
    #[test]
    fn edit_open_errors_say_what_is_wrong() {
        let f = Fixture::new("edit-errors");
        std::fs::create_dir_all(f.dir.join("sub")).unwrap();
        let out = f.run(&Edit, json!({"path": "sub", "old_string": "a", "new_string": "b"}));
        assert!(out.is_error && out.content.contains("is a directory"), "{}", out.content);
        assert!(!out.content.contains("does not exist"), "{}", out.content);
        let out = f.run(&Edit, json!({"path": "nope.txt", "old_string": "a", "new_string": "b"}));
        assert!(out.content.contains("does not exist; use `write`"), "{}", out.content);
        #[cfg(unix)]
        if !rustix::process::geteuid().is_root() {
            use std::os::unix::fs::PermissionsExt;
            f.file("locked.txt", "a\n");
            f.file("ro.txt", "a\n");
            std::fs::set_permissions(f.dir.join("locked.txt"), std::fs::Permissions::from_mode(0o000)).unwrap();
            std::fs::set_permissions(f.dir.join("ro.txt"), std::fs::Permissions::from_mode(0o444)).unwrap();
            let out = f.run(&Edit, json!({"path": "locked.txt", "old_string": "a", "new_string": "b"}));
            assert!(out.is_error && out.content.contains("cannot read `locked.txt`"), "{}", out.content);
            let out = f.run(&Edit, json!({"path": "ro.txt", "old_string": "a", "new_string": "b"}));
            assert!(out.is_error && out.content.contains("cannot write `ro.txt`"), "{}", out.content);
            assert_eq!(f.read("ro.txt"), "a\n");
        }
    }

    // SPEC-0003 AC179 (ADR 0021): a key across `read`'s line clip
    // (`[line truncated]`) leaves no fragment, and `ls` masks before it cuts.
    #[test]
    fn read_masks_a_secret_before_clipping_its_line() {
        const KEY: &str = "QZk-ant-0123456789abcdefghijklmnopqrstuvwx";
        let f = Fixture::new("read-mask-clip");
        f.file("long.txt", &format!("{}{KEY}{}\nnext\n", ".".repeat(MAX_LINE_CHARS - 10), ".".repeat(50)));
        let plain = f.run(&Read, json!({"path": "long.txt"}));
        assert!(plain.content.contains("[line truncated]") && plain.content.contains(&KEY[..10]), "the old leak");
        let out = f.run_masked(&Read, json!({"path": "long.txt"}), KEY, 100_000);
        // The clip may cut the placeholder, never the key.
        assert!(!out.is_error && out.content.contains("<secret-hi … [line truncated]"), "{}", out.content);
        for n in 1..=KEY.len() {
            assert!(!out.content.contains(&KEY[..n]), "{n} characters leaked");
        }
        assert!(out.content.contains("next"), "{}", out.content);
        f.file(&format!("d/{KEY}"), "");
        let out = f.run_masked(&Ls, json!({"path": "d"}), KEY, 10);
        assert!(!out.content.contains(&KEY[..2]), "{}", out.content);
    }
}

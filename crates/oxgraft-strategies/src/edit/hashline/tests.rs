// GRAFT-0172 / SPEC-0002 AC51–AC56: hashline edits and the seen-line guard.

use super::*;
use crate::sandbox::NoSandbox;
use serde_json::json;
use std::sync::atomic::AtomicBool;

// ------------------------------------------------------------ the format

fn edit(original: &str, ops: &str) -> Result<String, EditError> {
    Hashline.apply(original, &format!("@{}\n{ops}", snapshot_tag(original)))
}

// SPEC-0002 AC51
#[test]
fn line_operations_apply_together_against_the_tagged_numbers() {
    let file = "a\nb\nc\nd\ne\n";
    assert_eq!(edit(file, "replace 2-3\n+B\n+C\n+C2").unwrap(), "a\nB\nC\nC2\nd\ne\n");
    assert_eq!(edit(file, "delete 1\ninsert after 5\n+f").unwrap(), "b\nc\nd\ne\nf\n");
    assert_eq!(edit(file, "insert before 1\n+top\nreplace 5\n+E").unwrap(), "top\na\nb\nc\nd\nE\n");
    // Numbers refer to the original file even after earlier ops in the same edit.
    assert_eq!(edit(file, "delete 1-2\nreplace 4\n+D").unwrap(), "c\nD\ne\n");
    // A blank new line is a lone `+`; leading spaces and `tag:` are accepted.
    assert_eq!(
        Hashline.apply("x\n", &format!("tag: @{}\n  replace 1\n+\n+  y", snapshot_tag("x\n"))).unwrap(),
        "\n  y\n"
    );
    // No trailing newline stays that way; `..` and en dash ranges work.
    assert_eq!(edit("a\nb", "replace 1..2\n+z").unwrap(), "z");
    assert_eq!(edit("a\nb\nc\n", "delete 1\u{2013}3").unwrap(), "");
    // CRLF in the edit is folded, and the tag ignores CRLF vs LF.
    assert_eq!(snapshot_tag("a\r\nb\r\n"), snapshot_tag("a\nb\n"));
    assert_eq!(Hashline.apply("a\n", &format!("@{}\r\nreplace 1\r\n+b", snapshot_tag("a\n"))).unwrap(), "b\n");
    assert!(Hashline.instructions().contains("@1a2b"));
}

// SPEC-0002 AC51: malformed edits name what is wrong.
#[test]
fn malformed_edits_are_refused() {
    let file = "a\nb\nc\n";
    let tag = snapshot_tag(file);
    let cases = [
        ("replace 1\n+x".to_string(), "snapshot tag"),
        (format!("@{tag}"), "no operations"),
        (format!("@{tag}\nreplace 2\n"), "has no `+` lines"),
        (format!("@{tag}\ninsert after 2"), "has no `+` lines"),
        (format!("@{tag}\n+x"), "outside a replace"),
        (format!("@{tag}\ndelete 1\n+x"), "outside a replace"),
        (format!("@{tag}\nchange 1\n+x"), "unrecognised"),
        (format!("@{tag}\nreplace 3-1\n+x"), "unrecognised"),
        (format!("@{tag}\nreplace 0\n+x"), "unrecognised"),
        (format!("@{tag}\nreplace 99999999999\n+x"), "unrecognised"),
        (format!("@{tag}\nreplace 1-2\n+x\ndelete 2-3"), "overlap"),
        (format!("@{tag}\ndelete 1-2\ninsert after 2\n+x"), "inside lines 1-2"),
        (format!("@{tag}\ndelete 4"), "past the end"),
        ("@zzzz\ndelete 1".into(), "snapshot tag"),
    ];
    for (e, want) in cases {
        match Hashline.apply(file, &e) {
            Err(EditError::Malformed(msg)) => assert!(msg.contains(want), "{e:?}: {msg}"),
            other => panic!("{e:?}: expected malformed ({want}), got {other:?}"),
        }
    }
}

// SPEC-0002 AC52: the format alone refuses a tag that doesn't match the content.
#[test]
fn a_tag_for_other_content_is_refused() {
    let stale = format!("@{}\nreplace 1\n+x", snapshot_tag("old\n"));
    let err = Hashline.apply("new\n", &stale).unwrap_err();
    assert!(err.to_string().contains("read the file again"), "{err}");
}

#[test]
fn origins_map_new_lines_to_old_ones() {
    let parsed = parse(&format!("@{}\nreplace 2\n+X\ninsert after 3\n+Y", snapshot_tag("a\nb\nc\n"))).unwrap();
    let (text, origin) = apply_ops("a\nb\nc\n", &parsed.ops).unwrap();
    assert_eq!(text, "a\nX\nc\nY\n");
    assert_eq!(origin, vec![Some(0), None, Some(2), None]);
}

#[test]
fn random_operations_never_panic_and_keep_untouched_lines() {
    let mut x: u64 = 0x2545_f491_4f6c_dd1d;
    let mut next = |m: u64| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x % m) as usize
    };
    for _ in 0..2_000 {
        let n = next(8);
        let file: String = (0..n).map(|i| format!("l{i}\n")).collect();
        let ops: String = (0..next(4))
            .map(|_| match next(4) {
                0 => format!("replace {}-{}\n+r\n", next(10), next(10)),
                1 => format!("delete {}\n", next(10)),
                2 => format!("insert before {}\n+b\n", next(10)),
                _ => format!("insert after {}\n+a\n", next(10)),
            })
            .collect();
        if let Ok(parsed) = parse(&format!("@0000\n{ops}"))
            && let Ok((text, origin)) = apply_ops(&file, &parsed.ops)
        {
            let lines = split_lines(&text);
            assert_eq!(lines.len(), origin.len());
            for (line, o) in lines.iter().zip(&origin) {
                if let Some(i) = o {
                    assert_eq!(*line, format!("l{i}"));
                }
            }
        }
    }
}

// ------------------------------------------------------------- the tools

/// Stand-ins for the built-in tools (which live in `oxgraft-tools`): `read`
/// numbers lines and clips long ones; `edit` applies the format; `write` writes.
struct Fake(&'static str);

impl Tool for Fake {
    fn spec(&self, _: &dyn EditFormat) -> ToolSpec {
        ToolSpec { name: self.0.into(), description: format!("{} a file.", self.0), input_schema: json!({}) }
    }
    fn action(&self, input: &Value) -> Action {
        Action { tool: self.0.into(), resource: input["path"].as_str().unwrap_or("").into() }
    }
    fn run(&self, input: &Value, ctx: &ToolContext<'_>) -> ToolOutput {
        let path = ctx.workspace.join(input["path"].as_str().unwrap());
        match self.0 {
            "read" => {
                let Ok(text) = std::fs::read_to_string(&path) else { return ToolOutput::error("no such file") };
                let offset = input["offset"].as_u64().unwrap_or(1) as usize;
                let limit = input["limit"].as_u64().unwrap_or(1_000) as usize;
                let rows: Vec<String> = text
                    .lines()
                    .enumerate()
                    .skip(offset - 1)
                    .take(limit)
                    .map(|(i, l)| {
                        let l = if l.len() > 20 { format!("{} … [line truncated]", &l[..20]) } else { l.to_string() };
                        format!("{:>6}\t{l}", i + 1)
                    })
                    .collect();
                ToolOutput::ok(rows.join("\n"))
            }
            "write" => {
                std::fs::write(&path, input["content"].as_str().unwrap()).unwrap();
                ToolOutput::ok("wrote")
            }
            _ => {
                let text = std::fs::read_to_string(&path).unwrap().replace("\r\n", "\n");
                let result = match input.get("edit").and_then(Value::as_str) {
                    Some(e) => ctx.edit_format.apply(&text, e),
                    None => Ok(text.replacen(
                        input["old_string"].as_str().unwrap(),
                        input["new_string"].as_str().unwrap(),
                        1,
                    )),
                };
                match result {
                    Ok(new) => {
                        std::fs::write(&path, new).unwrap();
                        ToolOutput::ok("edited")
                    }
                    Err(e) => {
                        ToolOutput::failed((&e).into(), format!("edit failed: {e}\nClosest match in the file: x"))
                    }
                }
            }
        }
    }
}

struct Ws {
    dir: PathBuf,
    tools: Vec<Box<dyn Tool>>,
    snapshots: Mutex<Vec<oxgraft_seams::FileSnapshot>>,
    cancel: AtomicBool,
    max_output_chars: usize,
}

impl Ws {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("oxgraft-hashline-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut tools: Vec<Box<dyn Tool>> =
            vec![Box::new(Fake("read")), Box::new(Fake("write")), Box::new(Fake("edit"))];
        wrap_tools(&mut tools);
        Ws { dir, tools, snapshots: Mutex::default(), cancel: AtomicBool::new(false), max_output_chars: 10_000 }
    }

    fn call(&self, tool: &str, input: Value) -> ToolOutput {
        let ctx = ToolContext {
            workspace: &self.dir,
            edit_format: &Hashline,
            sandbox: &NoSandbox,
            snapshots: &self.snapshots,
            max_output_chars: self.max_output_chars,
            save_outputs: false,
            read_images: false,
            mask: None,
            cancel: &self.cancel,
        };
        let t = self.tools.iter().find(|t| t.spec(&Hashline).name == tool).unwrap();
        t.run(&input, &ctx)
    }

    fn read(&self, input: Value) -> (String, ToolOutput) {
        let out = self.call("read", input);
        let tag = out.content.lines().next().unwrap().strip_prefix("tag: @").unwrap().to_string();
        (tag, out)
    }

    fn edit(&self, tag: &str, ops: &str) -> ToolOutput {
        self.call("edit", json!({"path": "f.txt", "edit": format!("@{tag}\n{ops}")}))
    }

    fn file(&self) -> String {
        std::fs::read_to_string(self.dir.join("f.txt")).unwrap()
    }
}

impl Drop for Ws {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn numbered(n: usize) -> String {
    (1..=n).map(|i| format!("line {i}\n")).collect()
}

// SPEC-0002 AC51: `read` carries the tag; an edit with it applies and replies
// with the new tag and the changed lines' new numbers.
#[test]
fn read_shows_the_tag_and_edit_replies_with_the_next_one() {
    let ws = Ws::new("chain");
    std::fs::write(ws.dir.join("f.txt"), numbered(5)).unwrap();
    let (tag, out) = ws.read(json!({"path": "f.txt"}));
    assert_eq!(tag, snapshot_tag(&numbered(5)));
    assert!(out.content.contains("     3\tline 3"));
    assert!(ws.tools[0].spec(&Hashline).description.contains("tag: @xxxx"));

    let out = ws.edit(&tag, "insert before 2\n+new A\n+new B");
    assert!(!out.is_error, "{}", out.content);
    assert_eq!(ws.file(), "line 1\nnew A\nnew B\nline 2\nline 3\nline 4\nline 5\n");
    let next = snapshot_tag(&ws.file());
    assert!(out.content.contains(&format!("tag: @{next}")), "{}", out.content);
    assert!(out.content.contains("     2\tnew A\n     3\tnew B"), "{}", out.content);

    // The next edit uses the new tag and the new numbers, without a re-read.
    let out = ws.edit(&next, "replace 4\n+LINE 2");
    assert!(!out.is_error, "{}", out.content);
    assert!(ws.file().contains("new B\nLINE 2\nline 3"));
}

// SPEC-0002 AC52: a tag from before the model's own edit is stale; one from
// another file is malformed; a change on disk is stale.
#[test]
fn stale_and_foreign_tags_are_refused() {
    let ws = Ws::new("stale");
    std::fs::write(ws.dir.join("f.txt"), numbered(5)).unwrap();
    let (tag, _) = ws.read(json!({"path": "f.txt"}));
    assert!(!ws.edit(&tag, "delete 1").is_error);
    let before = ws.file();
    let out = ws.edit(&tag, "delete 1");
    assert_eq!(out.error_kind, Some(ToolErrorKind::StaleFile), "{}", out.content);
    assert!(out.content.contains("older snapshot tag") && out.content.contains("your edit changed it"));
    assert!(out.content.contains("Read the lines you need again"));
    assert_eq!(ws.file(), before, "nothing written");

    let other = if tag == "0000" { "0001" } else { "0000" };
    let out = ws.edit(other, "delete 1");
    assert_eq!(out.error_kind, Some(ToolErrorKind::MalformedEdit), "{}", out.content);

    // Changed behind our back: the current tag no longer matches the disk.
    let current = snapshot_tag(&ws.file());
    std::fs::write(ws.dir.join("f.txt"), "rewritten\n").unwrap();
    let out = ws.edit(&current, "delete 1");
    assert_eq!(out.error_kind, Some(ToolErrorKind::StaleFile), "{}", out.content);
    assert!(out.content.contains("changed on disk"), "{}", out.content);
    assert_eq!(ws.file(), "rewritten\n");

    // A re-read issues a fresh tag that works; the read-before marks the old one stale.
    let (fresh, _) = ws.read(json!({"path": "f.txt"}));
    assert!(!ws.edit(&fresh, "replace 1\n+ok").is_error);
    assert_eq!(ws.file(), "ok\n");
}

// SPEC-0002 AC53: lines outside what was read, or clipped in the output, are
// refused with not_read and shown; the retry then succeeds.
#[test]
fn edits_to_unseen_lines_are_refused_and_revealed() {
    let ws = Ws::new("unseen");
    let mut text = numbered(10);
    text.push_str("a very long line that the read clips\n");
    std::fs::write(ws.dir.join("f.txt"), &text).unwrap();
    let (tag, _) = ws.read(json!({"path": "f.txt", "offset": 1, "limit": 4}));

    let out = ws.edit(&tag, "replace 3-6\n+x");
    assert_eq!(out.error_kind, Some(ToolErrorKind::NotRead), "{}", out.content);
    assert!(out.content.contains("2 line(s) you have not been shown"), "{}", out.content);
    assert!(out.content.contains("     5\tline 5\n     6\tline 6"), "{}", out.content);
    assert!(!out.content.contains("line 3"), "only unseen lines are shown: {}", out.content);
    assert_eq!(ws.file(), text, "nothing written");
    assert!(!ws.edit(&tag, "replace 3-6\n+x").is_error, "the shown lines now count as seen");

    // A clipped line was not shown in full.
    let (tag, out) = ws.read(json!({"path": "f.txt"}));
    assert!(out.content.contains("[line truncated]"));
    let out = ws.edit(&tag, "insert after 8\n+y");
    assert_eq!(out.error_kind, Some(ToolErrorKind::NotRead), "{}", out.content);
    assert!(out.content.contains("a very long line that the read clips"), "{}", out.content);
    assert!(!ws.edit(&tag, "insert after 8\n+y").is_error);
}

// SPEC-0002 AC66 (review fix 275): the lines a refused edit reveals stay within
// the tool output limit; only the lines shown count as seen, and the reply says
// how many were left out.
#[test]
fn revealed_lines_stay_within_the_output_limit() {
    let mut ws = Ws::new("reveal-cap");
    ws.max_output_chars = 3_000;
    let long = |i: usize| format!("{i:04} {}\n", "x".repeat(1_500));
    let text: String = (1..=150).map(long).collect();
    std::fs::write(ws.dir.join("f.txt"), &text).unwrap();
    let (tag, _) = ws.read(json!({"path": "f.txt", "offset": 1, "limit": 1}));
    let out = ws.edit(&tag, "replace 2-150\n+x");
    assert_eq!(out.error_kind, Some(ToolErrorKind::NotRead));
    assert!(out.content.chars().count() <= 3_000, "{} chars", out.content.chars().count());
    assert!(out.content.contains("0002 x") && !out.content.contains("0003 x"), "one line fits");
    assert!(out.content.contains("148 more unseen lines not shown (output limit)"), "{}", &out.content[..200]);
    // Only line 2 was shown: the edit is still refused, now revealing line 3.
    let out = ws.edit(&tag, "replace 2-150\n+x");
    assert!(out.content.contains("148 line(s)") && out.content.contains("0003 x"), "{}", &out.content[..200]);
    assert_eq!(ws.file(), text, "nothing written");
}

// SPEC-0002 AC54: an edit before any read in this session is refused; numbers
// past the end are no_match; errors don't carry the search/replace hint.
#[test]
fn unread_files_and_bad_numbers_are_refused() {
    let ws = Ws::new("unread");
    std::fs::write(ws.dir.join("f.txt"), numbered(3)).unwrap();
    let tag = snapshot_tag(&numbered(3));
    let out = ws.edit(&tag, "delete 1");
    assert_eq!(out.error_kind, Some(ToolErrorKind::NotRead), "{}", out.content);
    assert!(out.content.contains("`read` it first"));

    let (tag, _) = ws.read(json!({"path": "f.txt"}));
    let out = ws.edit(&tag, "delete 3-4");
    assert_eq!(out.error_kind, Some(ToolErrorKind::NoMatch), "{}", out.content);
    assert!(out.content.contains("line 4 is past the end"), "{}", out.content);
    let out = ws.edit(&tag, "frobnicate");
    assert_eq!(out.error_kind, Some(ToolErrorKind::MalformedEdit), "{}", out.content);
    assert!(!out.content.contains("Closest match"));
    assert_eq!(ws.file(), numbered(3));
}

// SPEC-0002 AC55: `write` and `old_string` edits keep the snapshot current.
#[test]
fn writes_and_content_edits_refresh_the_tag() {
    let ws = Ws::new("refresh");
    let out = ws.call("write", json!({"path": "f.txt", "content": "one\ntwo\nthree\n"}));
    let tag = out.content.rsplit("tag: @").next().unwrap().trim().to_string();
    assert_eq!(tag, snapshot_tag("one\ntwo\nthree\n"));
    assert!(!ws.edit(&tag, "replace 2\n+TWO").is_error, "written lines count as seen");

    let tag = snapshot_tag(&ws.file());
    let out = ws.call("edit", json!({"path": "f.txt", "old_string": "one", "new_string": "ONE"}));
    let next = out.content.rsplit("tag: @").next().unwrap().trim().to_string();
    assert_eq!(next, snapshot_tag("ONE\nTWO\nthree\n"));
    assert_eq!(ws.edit(&tag, "delete 1").error_kind, Some(ToolErrorKind::StaleFile));
    assert!(!ws.edit(&next, "delete 3").is_error, "seen state carried over the content edit");
    assert_eq!(ws.file(), "ONE\nTWO\n");
}

#[test]
fn other_tools_and_formats_pass_through() {
    let mut tools: Vec<Box<dyn Tool>> = vec![Box::new(Fake("ls"))];
    wrap_tools(&mut tools);
    assert_eq!(tools[0].spec(&Hashline).description, "ls a file.");
    assert_eq!(INFO.provenance.graft, Some("GRAFT-0172"));
}

// SPEC-0002 AC118 (review fix, iteration 650): the hashline wrapper never
// blocks reading a FIFO where a file was.
#[cfg(unix)]
#[test]
fn current_text_never_blocks_on_a_fifo() {
    let dir = std::env::temp_dir().join(format!("oxgraft-hashline-fifo-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("plain.txt");
    std::fs::write(&file, "a\r\nb\n").unwrap();
    assert_eq!(current_text(&file).as_deref(), Some("a\nb\n"));
    let fifo = dir.join("f.txt");
    let made = std::process::Command::new("mkfifo").arg(&fifo).status();
    if !made.is_ok_and(|s| s.success()) {
        let _ = std::fs::remove_dir_all(&dir);
        return;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let path = fifo.clone();
    std::thread::spawn(move || tx.send(current_text(&path)).unwrap());
    let got = rx.recv_timeout(std::time::Duration::from_secs(5));
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(got.expect("current_text blocked on a FIFO"), None);
}

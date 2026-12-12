use oxgraft_seams::{EditError, EditFormat, Origin, Provenance, Seam, Strategy, StrategyInfo};

/// Codex-style patch hunks for one file.
///
/// ```text
/// *** Begin Patch
/// *** Update File: src/lib.rs
/// @@ fn main
///  context line
/// -removed line
/// +added line
/// *** End Patch
/// ```
///
/// The envelope lines are optional (the `edit` tool already names the file).
/// Each hunk's old text (context + removed lines) must match exactly one place,
/// searching after the `@@` anchor line when one is given; trailing whitespace is ignored.
/// Consecutive `@@` lines narrow successively (`@@ class B:` then
/// `@@ def __init__(self):` finds the first `def __init__` after `class B:`),
/// as in Codex's format. An anchor matches a line equal to it once both are
/// trimmed, and only when no line is, a line that contains it. A hunk with no
/// old lines (a pure insertion) goes right after its last anchor; its first
/// anchor must then match exactly one line, or the hunk fails as ambiguous
/// rather than guess (SPEC-0002 AC115).
/// A unified-diff header (`@@ -1,3 +1,3 @@`, with or without a section name
/// after it) is taken as a plain `@@`: its line numbers and name are ignored.
/// When a hunk ending in blank context lines (often a stray blank line before
/// `*** End Patch`) matches nowhere, it is matched once more without them;
/// either way it must match exactly one place (SPEC-0002 AC96). A hunk that
/// still matches nowhere is matched once more with typographic quotes, dashes
/// and spaces read as ASCII (GRAFT-0207); the new lines go in as given.
#[derive(Debug, Clone, Copy, Default)]
pub struct ApplyPatch;

static INFO: StrategyInfo = StrategyInfo {
    id: "apply_patch",
    seam: Seam::EditFormat,
    summary: "Codex-style patch hunks (@@ anchor, ' ' context, '-' removed, '+' added lines).",
    provenance: Provenance {
        origin: Origin::CleanRoom,
        harness: Some("codex"),
        license: Some("Apache-2.0"),
        graft: Some("GRAFT-0024"),
        notes: "The apply_patch format Codex models are trained to emit; re-implemented from its documented grammar.",
    },
};

impl Strategy for ApplyPatch {
    fn info(&self) -> &StrategyInfo {
        &INFO
    }
}

#[derive(Clone)]
struct Hunk {
    /// The `@@` anchors, outermost first; each is sought after the previous one.
    anchors: Vec<String>,
    old: Vec<String>,
    new: Vec<String>,
    /// For each line of `new`: the index in `old` of the same context line,
    /// or `None` for an added line. A context line keeps the file's own text
    /// when the hunk is applied (review fix, SPEC-0002 AC104).
    context: Vec<Option<usize>>,
}

impl Hunk {
    fn empty(anchor: &str) -> Self {
        let anchors = if anchor.is_empty() { Vec::new() } else { vec![anchor.to_string()] };
        Hunk { anchors, old: Vec::new(), new: Vec::new(), context: Vec::new() }
    }
}

fn parse(edit: &str) -> Result<Vec<Hunk>, EditError> {
    let mut hunks = Vec::new();
    let mut current: Option<Hunk> = None;
    for line in edit.lines() {
        if line.starts_with("*** ") {
            if line.starts_with("*** Add File") || line.starts_with("*** Delete File") {
                return Err(EditError::Malformed(
                    "use the `write` tool to add files; only Update hunks apply here".into(),
                ));
            }
            // A rename can't be done by editing one file's content; skipping the line
            // would edit the file in place and report success (kilocode review).
            if line.starts_with("*** Move to") {
                return Err(EditError::Malformed(
                    "`*** Move to:` is not supported; apply the hunks without it, then rename the file with bash \
                     (e.g. `git mv` or `mv`)"
                        .into(),
                ));
            }
            continue; // Begin/End Patch, Update File, End of File
        }
        if let Some(rest) = line.strip_prefix("@@") {
            let anchor = if unified_header(rest) { "" } else { rest.trim() };
            match current.as_mut() {
                // An `@@` line right after another narrows it (SPEC-0002 AC115);
                // it used to replace it.
                Some(h) if h.old.is_empty() && h.new.is_empty() => {
                    if !anchor.is_empty() {
                        h.anchors.push(anchor.to_string());
                    }
                }
                _ => {
                    hunks.extend(current.take());
                    current = Some(Hunk::empty(anchor));
                }
            }
            continue;
        }
        let hunk = current.get_or_insert_with(|| Hunk::empty(""));
        match line.chars().next() {
            Some('+') => {
                hunk.new.push(line[1..].to_string());
                hunk.context.push(None);
            }
            Some('-') => hunk.old.push(line[1..].to_string()),
            Some(' ') => {
                hunk.context.push(Some(hunk.old.len()));
                hunk.old.push(line[1..].to_string());
                hunk.new.push(line[1..].to_string());
            }
            None => {
                // A bare empty line inside a hunk is an empty context line.
                hunk.context.push(Some(hunk.old.len()));
                hunk.old.push(String::new());
                hunk.new.push(String::new());
            }
            Some(_) => return Err(EditError::Malformed(format!("unexpected patch line: {line:?}"))),
        }
    }
    if let Some(h) = current
        && (!h.old.is_empty() || !h.new.is_empty())
    {
        hunks.push(h);
    }
    if hunks.is_empty() {
        return Err(EditError::Malformed("no hunks found".into()));
    }
    Ok(hunks)
}

/// Whether the text after `@@` is a unified-diff range header
/// (`-1,3 +1,4 @@`, optionally followed by a section name).
fn unified_header(rest: &str) -> bool {
    let range = |r: &str, sign: char| {
        r.strip_prefix(sign).is_some_and(|r| {
            let mut parts = r.splitn(2, ',');
            let digits = |p: &str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit());
            parts.next().is_some_and(digits) && parts.next().is_none_or(digits)
        })
    };
    let mut words = rest.split_whitespace();
    matches!((words.next(), words.next(), words.next()), (Some(old), Some(new), Some("@@"))
        if range(old, '-') && range(new, '+'))
}

fn apply_hunk(lines: &mut Vec<String>, hunk: &Hunk) -> Result<(), EditError> {
    match apply_tier(lines, hunk, false) {
        // GRAFT-0207 (as codex's seek_sequence does last): read typographic
        // quotes, dashes and spaces as ASCII. Only a unique match applies;
        // otherwise the first error stands.
        Err(EditError::NotFound(why)) => match apply_tier(lines, hunk, true) {
            Ok(()) => Ok(()),
            Err(_) => Err(EditError::NotFound(why)),
        },
        other => other,
    }
}

fn apply_tier(lines: &mut Vec<String>, hunk: &Hunk, typographic: bool) -> Result<(), EditError> {
    match apply_exact(lines, hunk, typographic) {
        Err(EditError::NotFound(why)) => {
            // Trailing blank context lines are often added or kept by mistake
            // (a blank line before `*** End Patch`): match without them too.
            let mut trimmed = hunk.clone();
            while trimmed.old.last().is_some_and(String::is_empty)
                && trimmed.new.last().is_some_and(String::is_empty)
                && trimmed.context.last().is_some_and(|c| *c == Some(trimmed.old.len() - 1))
            {
                trimmed.old.pop();
                trimmed.new.pop();
                trimmed.context.pop();
            }
            if trimmed.old.len() == hunk.old.len() || trimmed.old.is_empty() {
                return Err(EditError::NotFound(why));
            }
            apply_exact(lines, &trimmed, typographic)
        }
        other => other,
    }
}

fn apply_exact(lines: &mut Vec<String>, hunk: &Hunk, typographic: bool) -> Result<(), EditError> {
    use super::typographic::lines_eq;
    // Each anchor is sought after the previous one's line (SPEC-0002 AC115).
    let mut start = 0;
    for (k, a) in hunk.anchors.iter().enumerate() {
        let found = anchor_lines(lines, start, a, typographic);
        let Some(&first) = found.first() else {
            return Err(EditError::NotFound(format!("@@ {a}")));
        };
        // Where a pure insertion goes is decided by its anchors alone: the
        // outermost one must name one line (the inner ones narrow from it).
        if k == 0 && hunk.old.is_empty() && found.len() > 1 {
            return Err(EditError::Ambiguous(found.len()));
        }
        start = first + 1;
    }
    if hunk.old.is_empty() {
        // Pure insertion: after the last anchor, or at the end of the file.
        let at = if hunk.anchors.is_empty() { lines.len() } else { start };
        lines.splice(at..at, hunk.new.iter().cloned());
        return Ok(());
    }
    let eq = |a: &str, b: &str| if typographic { lines_eq(a, b) } else { a.trim_end() == b.trim_end() };
    let n = hunk.old.len();
    let found: Vec<usize> = (start..=lines.len().saturating_sub(n))
        .filter(|&i| i + n <= lines.len() && hunk.old.iter().enumerate().all(|(j, o)| eq(&lines[i + j], o)))
        .collect();
    match found.as_slice() {
        // A replayed hunk whose added lines follow its old ones (`say "hi"`
        // made `say “hi”` plus a new line, sent twice): the file already
        // reads as the new lines there, so it is not applied again (review
        // fix, SPEC-0002 AC103).
        [i] if typographic
            && hunk.new.len() > n
            && lines.get(*i..*i + hunk.new.len()).is_some_and(|w| w.iter().zip(&hunk.new).all(|(l, h)| eq(l, h))) =>
        {
            Err(EditError::NotFound(hunk.old.join("\n")))
        }
        [i] => {
            // Context lines keep the file's own text (its typographic
            // punctuation, its trailing whitespace); only added lines go in
            // as given (review fix, SPEC-0002 AC104).
            let new: Vec<String> = hunk
                .new
                .iter()
                .zip(&hunk.context)
                .map(|(line, ctx)| ctx.map_or_else(|| line.clone(), |j| lines[*i + j].clone()))
                .collect();
            lines.splice(*i..*i + n, new);
            Ok(())
        }
        [] => Err(EditError::NotFound(hunk.old.join("\n"))),
        many => Err(EditError::Ambiguous(many.len())),
    }
}

/// Lines at or after `from` that the `@@` anchor `a` names: those equal to it
/// once both are trimmed or, only when there are none, those containing it
/// (typographic punctuation read as ASCII in that tier).
fn anchor_lines(lines: &[String], from: usize, a: &str, typographic: bool) -> Vec<usize> {
    use super::typographic::{contains, lines_eq};
    let a = a.trim();
    let tail = || lines.iter().enumerate().skip(from);
    let exact: Vec<usize> =
        tail().filter(|(_, l)| l.trim() == a || (typographic && lines_eq(l.trim_start(), a))).map(|(i, _)| i).collect();
    if !exact.is_empty() {
        return exact;
    }
    tail().filter(|(_, l)| l.contains(a) || (typographic && contains(l, a))).map(|(i, _)| i).collect()
}

impl EditFormat for ApplyPatch {
    fn apply(&self, original: &str, edit: &str) -> Result<String, EditError> {
        let trailing_newline = original.ends_with('\n') || original.is_empty();
        let mut lines: Vec<String> = original.lines().map(str::to_string).collect();
        for hunk in parse(edit)? {
            apply_hunk(&mut lines, &hunk)?;
        }
        let mut out = lines.join("\n");
        if trailing_newline && !out.is_empty() {
            out.push('\n');
        }
        Ok(out)
    }

    fn instructions(&self) -> &'static str {
        "`edit` is a patch in apply_patch format (file header lines are optional):\n*** Begin Patch\n*** Update File: <path>\n@@ <a line just above the change, optional>\n unchanged context line (leading space)\n-removed line\n+added line\n*** End Patch\nInclude 1-3 lines of context so each hunk matches exactly one place. Use several @@ hunks for several changes."
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "fn a() {\n    1\n}\n\nfn b() {\n    1\n}\n";

    #[test]
    fn applies_hunks_with_envelope_and_anchor() {
        let patch = "*** Begin Patch\n*** Update File: x.rs\n@@ fn b() {\n-    1\n+    2\n*** End Patch";
        assert_eq!(ApplyPatch.apply(FILE, patch).unwrap(), "fn a() {\n    1\n}\n\nfn b() {\n    2\n}\n");
    }

    #[test]
    fn context_disambiguates_and_ambiguity_is_an_error() {
        let patch = " fn a() {\n-    1\n+    10\n";
        assert!(ApplyPatch.apply(FILE, patch).unwrap().starts_with("fn a() {\n    10\n"));
        assert_eq!(ApplyPatch.apply(FILE, "-    1\n+    2\n"), Err(EditError::Ambiguous(2)));
    }

    #[test]
    fn insertion_and_errors() {
        let out = ApplyPatch.apply("a\nb\n", "@@ a\n+inserted\n").unwrap();
        assert_eq!(out, "a\ninserted\nb\n");
        assert!(matches!(ApplyPatch.apply("a\n", "-zzz\n+y\n"), Err(EditError::NotFound(_))));
        assert!(matches!(ApplyPatch.apply("a\n", "*** Add File: n.rs\n+x\n"), Err(EditError::Malformed(_))));
        assert!(matches!(ApplyPatch.apply("a\n", "garbage line\n"), Err(EditError::Malformed(_))));
    }

    // SPEC-0002 AC96: a stray blank line before `*** End Patch` or at the
    // end of the patch doesn't make the hunk fail.
    #[test]
    fn trailing_blank_context_lines_are_tolerated() {
        let patch = "*** Begin Patch\n*** Update File: x\n@@\n a\n-b\n+B\n\n*** End Patch\n";
        assert_eq!(ApplyPatch.apply("a\nb\nc\n", patch), Ok("a\nB\nc\n".to_string()));
        assert_eq!(ApplyPatch.apply("a\nb\nc\n", "-b\n+B\n\n"), Ok("a\nB\nc\n".to_string()));
        // When the blank line is really there it is matched as given.
        assert_eq!(ApplyPatch.apply("a\nb\n\nc\n", "-b\n+B\n\n"), Ok("a\nB\n\nc\n".to_string()));
        // Still exactly one place.
        assert_eq!(ApplyPatch.apply("b\nx\nb\n", "-b\n+B\n\n"), Err(EditError::Ambiguous(2)));
        assert!(matches!(ApplyPatch.apply("a\n", "-zzz\n+y\n\n"), Err(EditError::NotFound(_))));
    }

    // SPEC-0002 AC96: a unified-diff range header is a plain `@@`.
    #[test]
    fn unified_headers_are_plain_hunk_starts() {
        assert_eq!(ApplyPatch.apply("a\nb\nc\n", "@@ -1,3 +1,3 @@\n a\n-b\n+B\n c\n"), Ok("a\nB\nc\n".into()));
        assert_eq!(ApplyPatch.apply("a\nb\nc\n", "@@ -2 +2 @@ fn x\n-b\n+B\n"), Ok("a\nB\nc\n".into()));
        assert!(unified_header(" -1,3 +1,4 @@") && unified_header(" -0,0 +1 @@ main"));
        assert!(!unified_header(" fn b() {") && !unified_header(" -1,x +1 @@") && !unified_header(" -1 +1"));
    }

    // SPEC-0002 AC100/AC101 (GRAFT-0207): context and removed lines written in
    // ASCII match typographic lines as a last pass; ambiguity still fails.
    #[test]
    fn typographic_context_matches_as_ascii() {
        let file = "# “Setup” — notes\nRun it\u{a0}– then stop.\nend\n";
        let patch = "@@ # \"Setup\" - notes\n-Run it - then stop.\n+Run it twice - then stop.\n end\n";
        assert_eq!(ApplyPatch.apply(file, patch), Ok("# “Setup” — notes\nRun it twice - then stop.\nend\n".into()));
        let twice = "‘a’\nx\n‘a’\n";
        assert!(matches!(ApplyPatch.apply(twice, "-'a'\n+b\n"), Err(EditError::NotFound(_))));
    }

    // SPEC-0002 AC104 (review fix R2): context lines keep the file's own
    // text, typographic punctuation and trailing whitespace included; only
    // the added lines go in as given.
    #[test]
    fn context_lines_keep_the_files_text() {
        let file = "// It’s the “main” loop — keep it\nlet x = 1;\n";
        let patch = " // It's the \"main\" loop - keep it\n-let x = 1;\n+let x = 2;\n";
        assert_eq!(ApplyPatch.apply(file, patch).unwrap(), "// It’s the “main” loop — keep it\nlet x = 2;\n");
        // The exact tier ignores trailing whitespace when matching, and keeps it.
        let file = "a  \nb\nc\t\n";
        assert_eq!(ApplyPatch.apply(file, " a\n-b\n+B\n c\n").unwrap(), "a  \nB\nc\t\n");
        // A stray trailing blank context line is still dropped.
        assert_eq!(ApplyPatch.apply("“a”\nb\n", " \"a\"\n-b\n+B\n\n"), Ok("“a”\nB\n".to_string()));
    }

    // SPEC-0002 AC103 (review fix R3): a hunk replayed after it typographised
    // a line and added lines below it is not applied twice.
    #[test]
    fn a_replayed_typographic_hunk_is_not_applied_twice() {
        let patch = " intro\n-say \"hi\" now\n+say “hi” now\n+and then wave\n";
        let once = ApplyPatch.apply("intro\nsay \"hi\" now\nend\n", patch).unwrap();
        assert_eq!(once, "intro\nsay “hi” now\nand then wave\nend\n");
        assert!(matches!(ApplyPatch.apply(&once, patch), Err(EditError::NotFound(_))));
    }

    const CLASSES: &str =
        "class A:\n    def __init__(self):\n        pass\n\nclass B:\n    def __init__(self):\n        pass\n";

    // SPEC-0002 AC115 (review fix): consecutive `@@` anchors narrow
    // successively; a pure insertion goes after the last one.
    #[test]
    fn nested_anchors_narrow_successively() {
        let patch = "*** Begin Patch\n*** Update File: a.py\n@@ class B:\n@@     def __init__(self):\n+        self.b = 1\n*** End Patch";
        assert_eq!(
            ApplyPatch.apply(CLASSES, patch).unwrap(),
            "class A:\n    def __init__(self):\n        pass\n\nclass B:\n    def __init__(self):\n        self.b = 1\n        pass\n"
        );
        // With old lines too: the change lands in class B, not class A.
        let patch = "@@ class B:\n@@ def __init__(self):\n-        pass\n+        return\n";
        assert!(
            ApplyPatch.apply(CLASSES, patch).unwrap().ends_with("class B:\n    def __init__(self):\n        return\n")
        );
        // An inner anchor that isn't after the outer one fails.
        assert!(matches!(ApplyPatch.apply(CLASSES, "@@ class B:\n@@ class A:\n+x\n"), Err(EditError::NotFound(_))));
    }

    // SPEC-0002 AC115: a pure insertion's anchor that names several lines is
    // refused, never applied at the first; a line equal to the anchor wins
    // over lines that merely contain it.
    #[test]
    fn insertion_anchors_must_be_unique_and_prefer_whole_lines() {
        assert_eq!(
            ApplyPatch.apply(CLASSES, "@@ def __init__(self):\n+        self.x = 1\n"),
            Err(EditError::Ambiguous(2))
        );
        let file = "# see main() below\nmain()\nend\n";
        assert_eq!(
            ApplyPatch.apply(file, "@@ main()\n+inserted\n").unwrap(),
            "# see main() below\nmain()\ninserted\nend\n"
        );
        // Only substring matches: still one line, or refused.
        assert_eq!(ApplyPatch.apply("fn a() {\nx\n", "@@ fn a\n+y\n").unwrap(), "fn a() {\ny\nx\n");
        assert_eq!(ApplyPatch.apply("fn a1() {\nfn a2() {\n", "@@ fn a\n+y\n"), Err(EditError::Ambiguous(2)));
    }

    // A move is refused, not silently turned into an in-place edit (kilocode review).
    #[test]
    fn move_to_is_refused() {
        let patch =
            "*** Begin Patch\n*** Update File: x.rs\n*** Move to: y.rs\n@@ fn b() {\n-    1\n+    2\n*** End Patch";
        match ApplyPatch.apply(FILE, patch) {
            Err(EditError::Malformed(m)) => assert!(m.contains("Move to") && m.contains("not supported"), "{m}"),
            other => panic!("expected Malformed, got {other:?}"),
        }
    }
}

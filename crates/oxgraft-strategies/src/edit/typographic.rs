//! Matching with typographic punctuation read as ASCII (GRAFT-0207), the last
//! tier of the SEARCH/REPLACE and apply_patch matchers. The same table is in
//! `oxgraft-tools` (`files.rs`) for the `edit` tool's `old_string`, which
//! may not depend on this crate.

/// Typographic dashes, quotes and spaces as their ASCII look-alikes, one
/// character for one. The table is adapted from OpenAI Codex
/// (`codex-rs/apply-patch/src/seek_sequence.rs` at rust-v0.175.0,
/// Copyright 2025 OpenAI, Apache-2.0; see NOTICE).
pub(crate) fn plain(c: char) -> char {
    match c {
        '\u{2010}'..='\u{2015}' | '\u{2212}' => '-',
        '\u{2018}'..='\u{201B}' => '\'',
        '\u{201C}'..='\u{201F}' => '"',
        '\u{00A0}' | '\u{2002}'..='\u{200A}' | '\u{202F}' | '\u{205F}' | '\u{3000}' => ' ',
        c => c,
    }
}

/// Whether two lines are equal once trailing whitespace is dropped and
/// typographic punctuation is read as ASCII.
pub(crate) fn lines_eq(a: &str, b: &str) -> bool {
    a.trim_end().chars().map(plain).eq(b.trim_end().chars().map(plain))
}

/// Whether `line` contains `needle` with typographic punctuation read as ASCII.
pub(crate) fn contains(line: &str, needle: &str) -> bool {
    let needle: String = needle.chars().map(plain).collect();
    line.chars().map(plain).collect::<String>().contains(&needle)
}

/// `text` with the one place where `search` matches (typographic punctuation
/// read as ASCII on both sides) replaced by `replace`, inserted as given.
/// Characters outside the matched span are untouched. `None` when there is
/// no such place or more than one (overlapping matches count).
pub(crate) fn replace_unique(text: &str, search: &str, replace: &str) -> Option<String> {
    // Neither side changes when read as ASCII: the exact search that already
    // failed is the whole answer, and nothing is copied (review fix,
    // SPEC-0002 AC105).
    let text_changes = has_typographic(text);
    if !text_changes && !has_typographic(search) {
        return None;
    }
    let needle: String = search.chars().map(plain).collect();
    if needle.is_empty() {
        return None;
    }
    let owned: String;
    let norm = if text_changes {
        owned = text.chars().map(plain).collect();
        owned.as_str()
    } else {
        text
    };
    let start = norm.find(&needle)?;
    let next = start + norm[start..].chars().next().map_or(1, char::len_utf8);
    if norm[next..].contains(&needle) || replayed(norm, start, &needle, replace) {
        return None; // ambiguous (never guess), or already applied
    }
    let end = start + needle.len();
    let (from, to) = if text_changes { original_span(text, start, end)? } else { (start, end) };
    Some(format!("{}{replace}{}", &text[..from], &text[to..]))
}

/// The byte span in `text` of the span `start..end` of `text` read as
/// ASCII. One character maps to one, so both are walked together: no
/// per-byte offset table.
fn original_span(text: &str, start: usize, end: usize) -> Option<(usize, usize)> {
    let (mut at_norm, mut from) = (0, None);
    for (at, c) in text.char_indices() {
        if at_norm == start {
            from = Some(at);
        }
        if at_norm == end {
            return from.map(|from| (from, at));
        }
        at_norm += plain(c).len_utf8();
    }
    from.map(|from| (from, text.len()))
}

/// Whether `text` has a character that [`plain`] changes.
fn has_typographic(text: &str) -> bool {
    !text.is_ascii() && text.chars().any(|c| plain(c) != c)
}

/// Whether `norm` (the file read as ASCII) already reads as `replace` (read
/// as ASCII) where `needle` (the SEARCH text read as ASCII), found at
/// `start`, sits inside it: an edit that adds text around its old text,
/// replayed. Applying it again would repeat the added text, so it does not
/// match (review fix, SPEC-0002 AC103). A replacement no longer than the
/// SEARCH text never counts.
fn replayed(norm: &str, start: usize, needle: &str, replace: &str) -> bool {
    let new: String = replace.chars().map(plain).collect();
    new.len() > needle.len()
        && new
            .match_indices(needle)
            .any(|(k, _)| start.checked_sub(k).and_then(|from| norm.get(from..from + new.len())) == Some(new.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    // SPEC-0002 AC105 (review fix R5): spans map back across multi-byte
    // characters (before, inside and at the end of the match), an ASCII-only
    // text and search are answered without copying, and a typographic search
    // in an ASCII text still matches.
    #[test]
    fn spans_map_back_without_an_offset_table() {
        assert_eq!(replace_unique("é “a” — b", "\"a\" - b", "x").as_deref(), Some("é x"));
        assert_eq!(replace_unique("“a” — b\nc", "\"a\" -", "x").as_deref(), Some("x b\nc"));
        assert_eq!(replace_unique("say \"hi\"", "say “hi”", "x").as_deref(), Some("x"));
        assert_eq!(replace_unique("plain ascii text", "missing", "x"), None);
        let big = "let value = compute(alpha, beta); // a comment here\n".repeat(200_000);
        let t = std::time::Instant::now();
        assert_eq!(replace_unique(&big, "nope - nothing", "x"), None);
        let ascii = t.elapsed();
        let t = std::time::Instant::now();
        assert!(!big.contains("nope - nothing"));
        let scan = t.elapsed();
        // No normalised copy and no offset table: about one scan of the text.
        assert!(ascii < scan * 20 + std::time::Duration::from_millis(20), "{ascii:?} vs a scan in {scan:?}");
    }

    // SPEC-0002 AC103 (review fix R3): a replayed edit that typographised its
    // old text and added text after (or before) it is not matched again.
    #[test]
    fn a_replayed_edit_does_not_match() {
        let (search, replace) = ("say \"hi\" now", "say “hi” now\nand then wave");
        // What the first application (an exact match) left.
        let once = "intro\nsay “hi” now\nand then wave\nend\n";
        assert_eq!(replace_unique(once, search, replace), None);
        let before = "first “a”\nsay “hi” now\n";
        assert_eq!(replace_unique(before, search, "first \"a\"\nsay “hi” now"), None);
        // Only the punctuation changes: applied as before (no added text).
        assert_eq!(replace_unique("say “hi” now", search, "say ‘hi’ now").as_deref(), Some("say ‘hi’ now"));
        // Text added after the old text that the file does not hold yet.
        assert_eq!(
            replace_unique("say “hi” now\nbye\n", search, replace).as_deref(),
            Some("say “hi” now\nand then wave\nbye\n")
        );
    }

    // SPEC-0002 AC100 (GRAFT-0207): each character class maps to ASCII.
    #[test]
    fn every_class_maps_to_ascii() {
        for (c, want) in [
            ('\u{2010}', '-'),
            ('\u{2013}', '-'),
            ('\u{2014}', '-'),
            ('\u{2212}', '-'),
            ('\u{2018}', '\''),
            ('\u{2019}', '\''),
            ('\u{201C}', '"'),
            ('\u{201D}', '"'),
            ('\u{00A0}', ' '),
            ('\u{2009}', ' '),
            ('\u{202F}', ' '),
            ('\u{3000}', ' '),
            ('é', 'é'),
            ('-', '-'),
        ] {
            assert_eq!(plain(c), want, "{c:?}");
        }
    }

    // SPEC-0002 AC100/AC101 (GRAFT-0207): offsets stay right after multi-byte
    // characters; only the span changes; ambiguity is refused.
    #[test]
    fn replaces_one_span_and_keeps_the_rest() {
        let text = "é “a” — b\nsay “hi” — now\n";
        let out = replace_unique(text, "say \"hi\" - now", "say \"bye\" - now").unwrap();
        assert_eq!(out, "é “a” — b\nsay \"bye\" - now\n");
        assert_eq!(replace_unique("‘x’ ‘x’", "'x'", "y"), None);
        assert_eq!(replace_unique("aaa", "aa", "b"), None, "overlapping matches are ambiguous");
        assert_eq!(replace_unique("abc", "z", "y"), None);
        assert!(lines_eq("it’s\u{00A0}fine  ", "it's fine") && contains("x — y", "x - y"));
    }
}

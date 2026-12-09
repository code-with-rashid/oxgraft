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
    let needle: String = search.chars().map(plain).collect();
    if needle.is_empty() {
        return None;
    }
    // The normalised text, and for each of its bytes the byte in `text` where
    // the character it belongs to starts (plus the end).
    let mut norm = String::with_capacity(text.len());
    let mut offset = Vec::with_capacity(text.len() + 1);
    for (at, c) in text.char_indices() {
        let p = plain(c);
        offset.extend(std::iter::repeat_n(at, p.len_utf8()));
        norm.push(p);
    }
    offset.push(text.len());
    let start = norm.find(&needle)?;
    let next = start + norm[start..].chars().next().map_or(1, char::len_utf8);
    if norm[next..].contains(&needle) {
        return None; // ambiguous: never guess
    }
    let (from, to) = (offset[start], offset[start + needle.len()]);
    Some(format!("{}{replace}{}", &text[..from], &text[to..]))
}

#[cfg(test)]
mod tests {
    use super::*;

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

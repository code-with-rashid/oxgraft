//! Masking known secret values in tool output (GRAFT-0145, after OpenHands'
//! secret registry; clean-room).
//!
//! The binary knows which secrets it holds (provider API keys, MCP tokens);
//! core only receives a [`Secrets`] source and asks it for the current values
//! each time it masks, so a key rotated mid-session is masked too.
//! This is defence in depth: masking never blocks a tool call.

use std::fmt;
use std::sync::Arc;

/// What a masked value is replaced with.
pub const PLACEHOLDER: &str = oxgraft_seams::SECRET_PLACEHOLDER;

/// Values shorter than this are never masked: short strings occur in ordinary
/// output and masking them would corrupt it.
pub const MIN_SECRET_LEN: usize = 8;

type Source = Arc<dyn Fn() -> Vec<String> + Send + Sync>;

/// A source of secret values, read at use time. The default holds none.
#[derive(Clone, Default)]
pub struct Secrets(Option<Source>);

impl fmt::Debug for Secrets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Never print the values.
        f.write_str(if self.0.is_some() { "Secrets(<source>)" } else { "Secrets(none)" })
    }
}

impl Secrets {
    /// `source` is called every time output is masked.
    pub fn new(source: impl Fn() -> Vec<String> + Send + Sync + 'static) -> Self {
        Self(Some(Arc::new(source)))
    }

    /// A fixed list (tests, embedding).
    pub fn fixed(values: Vec<String>) -> Self {
        Self::new(move || values.clone())
    }

    /// The values worth masking now: long enough, deduplicated, longest first.
    /// Every occurrence of every value is masked, overlapping ones included,
    /// so the order does not change the result.
    pub fn values(&self) -> Vec<String> {
        let Some(source) = &self.0 else { return Vec::new() };
        let mut values: Vec<String> = source()
            .into_iter()
            .map(|v| v.trim().to_string())
            .filter(|v| v.chars().count() >= MIN_SECRET_LEN && !PLACEHOLDER.contains(v.as_str()))
            .collect();
        values.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        values.dedup();
        values
    }

    /// `text` with every known secret value replaced by [`PLACEHOLDER`].
    pub fn mask(&self, text: &str) -> String {
        mask_with(text, &self.values())
    }

    /// A masker for text that arrives in chunks.
    pub fn stream(&self) -> StreamMasker {
        StreamMasker::new(self.values())
    }
}

/// Tools mask through the context with this before they cut or save output
/// (ADR 0021, SPEC-0003 AC178-AC181).
impl oxgraft_seams::SecretMask for Secrets {
    fn mask(&self, text: &str) -> String {
        Secrets::mask(self, text)
    }

    fn stream(&self) -> Box<dyn oxgraft_seams::SecretStream> {
        Box::new(Secrets::stream(self))
    }
}

impl oxgraft_seams::SecretStream for StreamMasker {
    fn push(&mut self, chunk: &str) -> String {
        StreamMasker::push(self, chunk)
    }

    fn finish(&mut self) -> String {
        StreamMasker::finish(self)
    }
}

/// Byte spans of every occurrence of every value in `text`, overlapping ones
/// included, merged where they overlap or touch, in order (GRAFT-0145,
/// iteration 340). Replacing values one after another, longest first, lets one
/// replacement consume characters another occurrence needs: with secrets
/// `aaaaXXXXbbbb` and `bbbbYYYYcccc` in `aaaaXXXXbbbbYYYYcccc` the second
/// value no longer matches and `YYYYcccc` stays in cleartext.
fn secret_runs(text: &str, values: &[String]) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    for v in values {
        let Some(first) = v.chars().next() else { continue };
        let mut from = 0;
        while let Some(i) = text[from..].find(v.as_str()) {
            let start = from + i;
            spans.push((start, start + v.len()));
            // Next search starts one character later, so overlaps are found.
            from = start + first.len_utf8();
        }
    }
    spans.sort_unstable();
    let mut runs: Vec<(usize, usize)> = Vec::with_capacity(spans.len());
    for (s, e) in spans {
        match runs.last_mut() {
            Some(last) if s <= last.1 => last.1 = last.1.max(e),
            _ => runs.push((s, e)),
        }
    }
    runs
}

fn replace_runs(text: &str, runs: &[(usize, usize)]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for &(s, e) in runs {
        out.push_str(&text[at..s]);
        out.push_str(PLACEHOLDER);
        at = e;
    }
    out.push_str(&text[at..]);
    out
}

fn mask_with(text: &str, values: &[String]) -> String {
    replace_runs(text, &secret_runs(text, values))
}

/// Masks a stream of chunks. A secret split across chunks is still masked:
/// of its last `longest - 1` bytes, the unmasked text keeps back the longest
/// end that is the start of a secret until more text or [`finish`] arrives,
/// because an occurrence starting before that point would already be
/// complete in the buffer. A run of secrets that reaches
/// into that tail is held back whole, since a later occurrence can still
/// overlap or touch it, so the output is always the same as masking the whole
/// text at once (iteration 340). The held text is kept unmasked: masking it
/// early would destroy the start of an overlapping occurrence.
///
/// [`finish`]: StreamMasker::finish
#[derive(Debug)]
pub struct StreamMasker {
    values: Vec<String>,
    hold: usize,
    pending: String,
}

impl StreamMasker {
    fn new(values: Vec<String>) -> Self {
        let hold = values.iter().map(|v| v.len()).max().unwrap_or(0).saturating_sub(1);
        Self { values, hold, pending: String::new() }
    }

    /// Feed a chunk; returns the text that is safe to show now (may be empty).
    pub fn push(&mut self, chunk: &str) -> String {
        if self.values.is_empty() {
            return chunk.to_string();
        }
        self.pending.push_str(chunk);
        let runs = secret_runs(&self.pending, &self.values);
        // Hold back only the longest end that could still begin a secret
        // (ADR 0021): an occurrence starting earlier is already complete, and
        // plain text, such as a background command's last line, isn't
        // delayed until more output arrives.
        let len = self.pending.len();
        let mut cut = (len.saturating_sub(self.hold)..len)
            .find(|&i| {
                self.pending.is_char_boundary(i) && self.values.iter().any(|v| v.starts_with(&self.pending[i..]))
            })
            .unwrap_or(len);
        // A run that crosses or touches the cut may still grow: keep it whole.
        if let Some(&(s, _)) = runs.iter().find(|&&(s, e)| s < cut && e >= cut) {
            cut = s;
        }
        let done: Vec<(usize, usize)> = runs.into_iter().filter(|&(_, e)| e < cut).collect();
        let out = replace_runs(&self.pending[..cut], &done);
        self.pending.drain(..cut);
        out
    }

    /// Drop the text held back so far: it belonged to an answer that was
    /// abandoned and will be sent again from the start (SPEC-0001 AC122).
    pub fn discard(&mut self) {
        self.pending.clear();
    }

    /// The rest of the text, masked.
    pub fn finish(&mut self) -> String {
        mask_with(&std::mem::take(&mut self.pending), &self.values)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "sk-test-0123456789abcdef";

    #[test]
    fn masks_known_values() {
        // GRAFT-0145: a key printed by a tool never reaches the model.
        let s = Secrets::fixed(vec![KEY.into()]);
        assert_eq!(s.mask(&format!("OPENAI_API_KEY={KEY}\nok")), "OPENAI_API_KEY=<secret-hidden>\nok");
    }

    #[test]
    fn short_values_are_ignored() {
        // GRAFT-0145: a 7-char "secret" would corrupt ordinary output.
        let s = Secrets::fixed(vec!["abc1234".into(), "".into(), "   ".into()]);
        assert_eq!(s.mask("abc1234 stays"), "abc1234 stays");
        assert!(s.values().is_empty());
    }

    #[test]
    fn values_not_in_the_source_are_not_masked() {
        let s = Secrets::fixed(vec![KEY.into()]);
        assert_eq!(s.mask("sk-other-9999999999"), "sk-other-9999999999");
        assert_eq!(Secrets::default().mask(KEY), KEY);
    }

    #[test]
    fn longer_secrets_win_over_contained_ones() {
        let s = Secrets::fixed(vec!["abcdefgh".into(), "abcdefgh-ijklmnop".into()]);
        assert_eq!(s.mask("x abcdefgh-ijklmnop y abcdefgh"), "x <secret-hidden> y <secret-hidden>");
    }

    #[test]
    fn values_are_read_at_use_time() {
        // GRAFT-0145 (OpenHands #7002): a rotated key is masked without a restart.
        let current = Arc::new(std::sync::Mutex::new("old-key-11111111".to_string()));
        let c = current.clone();
        let s = Secrets::new(move || vec![c.lock().unwrap().clone()]);
        assert_eq!(s.mask("new-key-22222222"), "new-key-22222222");
        *current.lock().unwrap() = "new-key-22222222".into();
        assert_eq!(s.mask("new-key-22222222"), PLACEHOLDER);
    }

    #[test]
    fn a_secret_split_across_chunks_is_masked() {
        // GRAFT-0145: streamed output is held back until a split secret is complete.
        let s = Secrets::fixed(vec![KEY.into()]);
        for split in 0..=KEY.len() {
            let mut m = s.stream();
            let mut out = m.push("key: ");
            out.push_str(&m.push(&KEY[..split]));
            out.push_str(&m.push(&KEY[split..]));
            out.push_str(&m.push(" done é"));
            out.push_str(&m.finish());
            assert_eq!(out, "key: <secret-hidden> done é", "split at {split}");
        }
    }

    #[test]
    fn streaming_passes_text_through_without_secrets() {
        let mut m = Secrets::default().stream();
        assert_eq!(m.push("hello"), "hello");
        assert_eq!(m.finish(), "");
        let mut m = Secrets::fixed(vec![KEY.into()]).stream();
        let mut out = String::new();
        for c in "a long line of plain text, ünïcode too".chars() {
            out.push_str(&m.push(&c.to_string()));
        }
        out.push_str(&m.finish());
        assert_eq!(out, "a long line of plain text, ünïcode too");
    }

    #[test]
    fn plain_text_is_not_held_back() {
        // ADR 0021: only an end that could begin a secret waits for more
        // text, so a background command's last line shows at once.
        let mut m = Secrets::fixed(vec![KEY.into()]).stream();
        assert_eq!(m.push("listening on :3000\n"), "listening on :3000\n");
        assert_eq!(m.push("key sk-te"), "key ");
        assert_eq!(m.push("st-0123456789abcdef ok"), "<secret-hidden> ok");
        assert_eq!(m.finish(), "");
    }

    #[test]
    fn overlapping_secrets_are_masked_in_full() {
        // GRAFT-0145, SPEC-0003 AC93 (iteration 340, after OpenHands ef7303f):
        // longest-first replacement left `YYYYcccc` in cleartext here.
        let s = Secrets::fixed(vec!["aaaaXXXXbbbb".into(), "bbbbYYYYcccc".into()]);
        assert_eq!(s.mask("> aaaaXXXXbbbbYYYYcccc <"), "> <secret-hidden> <");
        // A value overlapping itself, and two that only touch, give one placeholder.
        let s = Secrets::fixed(vec!["00000000".into()]);
        assert_eq!(s.mask("x 0000000000 y"), "x <secret-hidden> y");
        let s = Secrets::fixed(vec!["abcdefgh".into(), "ijklmnop".into()]);
        assert_eq!(s.mask("abcdefghijklmnop abcdefgh"), "<secret-hidden> <secret-hidden>");
        for split in 0.."aaaaXXXXbbbbYYYYcccc".len() {
            let s = Secrets::fixed(vec!["aaaaXXXXbbbb".into(), "bbbbYYYYcccc".into()]);
            let mut m = s.stream();
            let text = "aaaaXXXXbbbbYYYYcccc!";
            let mut out = m.push(&text[..split]);
            out.push_str(&m.push(&text[split..]));
            out.push_str(&m.finish());
            assert_eq!(out, "<secret-hidden>!", "split at {split}");
        }
    }

    /// A small deterministic PRNG (xorshift64*), so the property test needs no
    /// new dependency and every failure is reproducible from its seed.
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
        }
        fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }
    }

    /// The reference: a byte is hidden when any occurrence of any value covers
    /// it; each maximal run of hidden bytes (touching occurrences included)
    /// becomes one placeholder.
    fn naive_mask(text: &str, values: &[String]) -> String {
        let mut hidden = vec![false; text.len()];
        for v in values {
            for i in (0..text.len()).filter(|&i| text.is_char_boundary(i) && text[i..].starts_with(v.as_str())) {
                hidden[i..i + v.len()].iter_mut().for_each(|h| *h = true);
            }
        }
        let mut out = String::new();
        for (i, c) in text.char_indices() {
            if !hidden[i] {
                out.push(c);
            } else if i == 0 || !hidden[i - 1] {
                out.push_str(PLACEHOLDER);
            }
        }
        out
    }

    #[test]
    fn random_overlapping_secrets_never_leak() {
        // GRAFT-0145, SPEC-0003 AC93/AC94: random secrets over a small alphabet
        // (so they overlap often), texts built from pieces of them, masked at
        // once and streamed in random chunks. The alphabet shares no character
        // with the placeholder, so any secret left in the output is a leak.
        const ALPHABET: [char; 4] = ['x', 'y', 'z', 'é'];
        for seed in 1..=400u64 {
            let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
            // Two or three letters per seed: the fewer, the more overlaps.
            let letters = 2 + rng.below(2);
            let mut values = Vec::new();
            for _ in 0..1 + rng.below(4) {
                let len = 8 + rng.below(6);
                values.push((0..len).map(|_| ALPHABET[rng.below(letters)]).collect::<String>());
            }
            let mut text = String::new();
            for _ in 0..rng.below(12) {
                let v: Vec<char> = values[rng.below(values.len())].chars().collect();
                match rng.below(3) {
                    0 => text.extend(&v),
                    1 => text.extend(&v[rng.below(v.len())..]),
                    _ => text.push(ALPHABET[rng.below(4)]),
                }
            }
            let secrets = Secrets::fixed(values.clone());
            let once = secrets.mask(&text);
            for v in &values {
                assert!(!once.contains(v.as_str()), "seed {seed}: {v:?} leaked from {text:?}: {once:?}");
            }
            assert_eq!(once, naive_mask(&text, &secrets.values()), "seed {seed}: {text:?}");
            for _ in 0..4 {
                let mut m = secrets.stream();
                let mut streamed = String::new();
                let mut rest = text.as_str();
                while !rest.is_empty() {
                    let mut n = rng.below(rest.len() + 1);
                    while !rest.is_char_boundary(n) {
                        n -= 1;
                    }
                    streamed.push_str(&m.push(&rest[..n]));
                    rest = &rest[n..];
                }
                streamed.push_str(&m.finish());
                assert_eq!(streamed, once, "seed {seed}: streamed {text:?}");
            }
        }
    }
}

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
pub const PLACEHOLDER: &str = "<secret-hidden>";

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

    /// The values worth masking now: long enough, deduplicated, longest first so
    /// a secret that contains another is masked whole.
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

fn mask_with(text: &str, values: &[String]) -> String {
    let mut out = text.to_string();
    for v in values {
        if out.contains(v.as_str()) {
            out = out.replace(v.as_str(), PLACEHOLDER);
        }
    }
    out
}

/// Masks a stream of chunks. A secret split across chunks is still masked:
/// the last `longest - 1` bytes are held back until more text or [`finish`]
/// arrives, because a secret starting before that point would already be
/// complete in the buffer.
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
        let masked = mask_with(&self.pending, &self.values);
        let mut cut = masked.len().saturating_sub(self.hold);
        while !masked.is_char_boundary(cut) {
            cut -= 1;
        }
        self.pending = masked[cut..].to_string();
        masked[..cut].to_string()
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
}

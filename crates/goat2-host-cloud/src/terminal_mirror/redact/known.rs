//! The values the mirrored CLI was started with, found however the terminal laid them out.
//!
//! They are compared without spaces, line breaks and frames, so it makes no difference where a row was broken. A part counts
//! too: the start of a value that is cut off, and the end of one whose start has scrolled away.

use goat2_secret_redaction::{
    LiveSecretGroup, MIN_LIVE_SECRET_BYTES, register_live_secret_variants,
};

use super::rows::{HIDDEN, is_frame};

/// The shortest part of a value that is hidden inside other text.
const MIN_PART_CHARS: usize = 12;
/// The shortest part at an edge of the text, where the rest is known to be missing.
const MIN_EDGE_CHARS: usize = 8;
/// The start of a value this long keeps the end of a growing text back.
const MIN_HELD_CHARS: usize = 4;

#[derive(Default)]
pub(super) struct KnownValues {
    /// Each value without spaces and frames, as it is, JSON-escaped and URL-encoded.
    needles: Vec<Vec<char>>,
    /// Registered with the shared redaction too, so nothing else in this process prints them.
    _registered: Vec<LiveSecretGroup>,
}

impl Drop for KnownValues {
    fn drop(&mut self) {
        for needle in &mut self.needles {
            needle.fill('\0');
            std::hint::black_box(needle.as_mut_slice());
        }
    }
}

impl KnownValues {
    pub(super) fn new<'a>(values: impl IntoIterator<Item = &'a str>) -> Self {
        let mut known = Self::default();
        for value in values {
            if value.len() < MIN_LIVE_SECRET_BYTES {
                continue;
            }
            known
                ._registered
                .extend(register_live_secret_variants(value));
            let json = serde_json::Value::from(value).to_string();
            let form: String = url::form_urlencoded::byte_serialize(value.as_bytes()).collect();
            // What JavaScript's encodeURIComponent leaves alone.
            let component = [
                ("+", "%20"),
                ("%21", "!"),
                ("%27", "'"),
                ("%28", "("),
                ("%29", ")"),
                ("%7E", "~"),
            ]
            .iter()
            .fold(form.clone(), |text, (from, to)| text.replace(from, to));
            for form in [value, &json[1..json.len() - 1], &form, &component] {
                let needle: Vec<char> = form.chars().filter(|c| !is_frame(*c)).collect();
                if needle.len() >= MIN_EDGE_CHARS && !known.needles.contains(&needle) {
                    known.needles.push(needle);
                }
            }
        }
        known
    }

    /// `text` with every value and every long enough part of one replaced.
    pub(super) fn hide(&self, text: &str) -> String {
        if self.needles.is_empty() {
            return text.to_owned();
        }
        let compact = compact(text);
        let mut out = String::with_capacity(text.len());
        let mut copied = 0;
        let mut at = 0;
        while at < compact.len() {
            let Some(len) = self.part_at(&compact, at) else {
                at += 1;
                continue;
            };
            let (last, c) = compact[at + len - 1];
            out.push_str(&text[copied..compact[at].0]);
            out.push(HIDDEN);
            copied = last + c.len_utf8();
            at += len;
        }
        out.push_str(&text[copied..]);
        out
    }

    /// The longest part of a value that starts at `at`.
    fn part_at(&self, compact: &[(usize, char)], at: usize) -> Option<usize> {
        let rest = &compact[at..];
        let common = |needle: &[char]| {
            needle
                .iter()
                .zip(rest)
                .take_while(|(a, (_, b))| *a == b)
                .count()
        };
        self.needles
            .iter()
            .filter_map(|needle| {
                let start = common(needle);
                let enough = start == needle.len()
                    || start >= MIN_PART_CHARS
                    || (start == rest.len() && start >= MIN_EDGE_CHARS);
                let end_of_value = (at == 0)
                    .then(|| {
                        (1..needle.len())
                            .map(|from| &needle[from..])
                            .take_while(|end| end.len() >= MIN_EDGE_CHARS)
                            .find(|end| common(end) == end.len())
                            .map(<[char]>::len)
                    })
                    .flatten();
                enough.then_some(start).max(end_of_value)
            })
            .max()
    }

    /// Where the last characters of a growing text may be the start of a value.
    pub(super) fn open_start(&self, text: &str) -> Option<usize> {
        let compact = compact(text);
        let longest = self.needles.iter().map(Vec::len).max()?;
        let first = compact.len().saturating_sub(longest);
        (first..compact.len())
            .take_while(|at| compact.len() - at >= MIN_HELD_CHARS)
            .find(|at| {
                let end = &compact[*at..];
                self.needles.iter().any(|needle| {
                    needle.len() >= end.len() && needle.iter().zip(end).all(|(a, (_, b))| a == b)
                })
            })
            .map(|at| compact[at].0)
    }
}

fn compact(text: &str) -> Vec<(usize, char)> {
    text.char_indices().filter(|(_, c)| !is_frame(*c)).collect()
}

//! The values the mirrored CLI was started with, found however the terminal laid them out.
//!
//! They are compared without spaces, line breaks and frames, so it makes no difference where a row was broken. A part counts
//! too, wherever it is in the value and in the text: a value can be cut off, scroll away under a fixed row, or stand beside
//! another column.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};

use goat2_secret_redaction::{
    LiveSecretGroup, MIN_LIVE_SECRET_BYTES, register_live_secret_variants,
};

use super::rows::{HIDDEN, is_frame, text_start};

/// The shortest part of a value that is hidden anywhere.
const MIN_PART_CHARS: usize = 12;
/// The shortest part at the edge of a row: the end of a value where the row starts, or its start where the row ends.
const MIN_EDGE_CHARS: usize = 8;
/// The start of a value this long keeps the end of a growing text back.
const MIN_HELD_CHARS: usize = 4;

#[derive(Default)]
pub(super) struct KnownValues {
    /// Each value without spaces and frames, as it is, JSON-escaped and URL-encoded.
    needles: Vec<Vec<char>>,
    /// Where each run of [MIN_PART_CHARS] is in them, by its hash.
    parts: HashMap<u64, Vec<(usize, usize)>>,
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
                    for (at, part) in needle.windows(MIN_PART_CHARS).enumerate() {
                        let places = known.parts.entry(hash(part.iter().copied())).or_default();
                        places.push((known.needles.len(), at));
                    }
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
            let last = &compact[at + len - 1];
            out.push_str(&text[copied..compact[at].at]);
            out.push(HIDDEN);
            copied = last.at + last.c.len_utf8();
            at += len;
        }
        out.push_str(&text[copied..]);
        out
    }

    /// The longest part of a value that starts at `at` and is long enough to hide.
    fn part_at(&self, compact: &[Shown], at: usize) -> Option<usize> {
        let rest = &compact[at..];
        let common = |needle: &[char]| {
            needle
                .iter()
                .zip(rest)
                .take_while(|(a, b)| **a == b.c)
                .count()
        };
        let inside = rest.get(..MIN_PART_CHARS).and_then(|part| {
            let places = self.parts.get(&hash(part.iter().map(|shown| shown.c)))?;
            places
                .iter()
                .map(|(needle, from)| common(&self.needles[*needle][*from..]))
                .filter(|len| *len >= MIN_PART_CHARS)
                .max()
        });
        if inside.is_some() {
            return inside;
        }
        let starts_row = rest.first()?.starts_row;
        let ends_row = |len: usize| rest.get(len).is_none_or(|next| next.starts_row);
        self.needles
            .iter()
            .filter_map(|needle| {
                let start = common(needle);
                if start == needle.len() || (start >= MIN_EDGE_CHARS && ends_row(start)) {
                    return Some(start);
                }
                (MIN_EDGE_CHARS..MIN_PART_CHARS.min(needle.len()))
                    .rev()
                    .find(|len| starts_row && common(&needle[needle.len() - len..]) == *len)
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
                    needle.len() >= end.len() && needle.iter().zip(end).all(|(a, b)| *a == b.c)
                })
            })
            .map(|at| compact[at].at)
    }
}

/// A character of the text that is neither space nor frame.
struct Shown {
    at: usize,
    c: char,
    /// The first one in its row.
    starts_row: bool,
}

fn compact(text: &str) -> Vec<Shown> {
    let mut out = Vec::with_capacity(text.len());
    let mut row_at = 0;
    for row in text.split_inclusive('\n') {
        let start = text_start(row);
        let mut starts_row = true;
        for (at, c) in row[start..].char_indices() {
            if !is_frame(c) {
                let at = row_at + start + at;
                out.push(Shown { at, c, starts_row });
                starts_row = false;
            }
        }
        row_at += row.len();
    }
    out
}

fn hash(part: impl Iterator<Item = char>) -> u64 {
    let mut hasher = DefaultHasher::new();
    part.for_each(|c| c.hash(&mut hasher));
    hasher.finish()
}

//! Offsets: every span carries UTF-8 bytes (Rust) and UTF-16 code units (Swift `NSRange`, Kotlin
//! `Spannable`, JavaScript `string.length`).

/// A half-open range in two units. `NSRange(location: utf16_start, length: utf16_len())`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Span {
    pub byte_start: u64,
    pub byte_end: u64,
    pub utf16_start: u64,
    pub utf16_end: u64,
}

impl Span {
    /// Length in UTF-16 code units.
    pub fn utf16_len(&self) -> u64 {
        self.utf16_end - self.utf16_start
    }

    /// Length in UTF-8 bytes.
    pub fn byte_len(&self) -> u64 {
        self.byte_end - self.byte_start
    }
}

/// Maps byte offsets of an append-only UTF-8 text to UTF-16 offsets in O(log n).
///
/// Only non-ASCII characters are recorded: `(byte just past the character, bytes minus units so far)`.
/// ASCII text costs nothing, and appending text never rewrites earlier entries.
#[derive(Clone, Debug, Default)]
pub(crate) struct Utf16Index {
    marks: Vec<(u64, u64)>,
    indexed: usize,
}

impl Utf16Index {
    /// Indexes `text[self.indexed..]` (the bytes appended since the last call).
    pub(crate) fn extend(&mut self, text: &str) {
        let mut delta = self.marks.last().map_or(0, |m| m.1);
        for (at, c) in text[self.indexed..].char_indices() {
            let bytes = c.len_utf8();
            if bytes > 1 {
                delta += (bytes - c.len_utf16()) as u64;
                self.marks.push(((self.indexed + at + bytes) as u64, delta));
            }
        }
        self.indexed = text.len();
    }

    /// The UTF-16 offset of byte `byte` (a character boundary).
    pub(crate) fn utf16_at(&self, byte: usize) -> u64 {
        let byte = byte as u64;
        let before = self.marks.partition_point(|m| m.0 <= byte);
        byte - if before == 0 {
            0
        } else {
            self.marks[before - 1].1
        }
    }

    pub(crate) fn span(&self, start: usize, end: usize) -> Span {
        Span {
            byte_start: start as u64,
            byte_end: end as u64,
            utf16_start: self.utf16_at(start),
            utf16_end: self.utf16_at(end),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_offsets_match_encode_utf16() {
        let text = "a가😀\r\nß👩\u{200d}👧e\u{301}z";
        let mut index = Utf16Index::default();
        let split = "a가😀".len();
        index.extend(&text[..split]);
        let mut owned = text[..split].to_string();
        owned.push_str(&text[split..]);
        index.extend(&owned);
        for (byte, _) in text.char_indices().chain([(text.len(), ' ')]) {
            assert_eq!(
                index.utf16_at(byte),
                text[..byte].encode_utf16().count() as u64,
                "byte {byte}"
            );
        }
    }
}

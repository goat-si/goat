//! H-08: Surrogate-pair-safe `<= 32` UTF-16 code-unit chunking for phone text input.
//!
//! Splits text strictly on Rust `char` boundaries so supplementary-plane characters
//! (emoji, CJK Extension B, ZWJ sequences) are never split mid-surrogate while keeping
//! each chunk within `MAX_UTF16_CHUNK_UNITS` UTF-16 code units.

/// Maximum UTF-16 code units permitted per typing chunk (H-08 invariant).
pub const MAX_UTF16_CHUNK_UNITS: usize = 32;

/// Returns `true` when `text` exceeds `max_utf16_units` UTF-16 code units.
pub fn needs_chunked_typing(text: &str, max_utf16_units: usize) -> bool {
    text.encode_utf16().count() > max_utf16_units.max(2)
}

/// Splits `text` into contiguous slices where every slice has `1..=max_utf16_units`
/// UTF-16 code units (clamped to `>= 2` so a surrogate pair always fits in one chunk)
/// and never splits a UTF-16 surrogate pair.
pub fn split_utf16_chunks(text: &str, max_utf16_units: usize) -> Vec<&str> {
    if text.is_empty() {
        return Vec::new();
    }
    let limit = max_utf16_units.max(2);
    let mut chunks = Vec::new();
    let mut start = 0usize;
    let mut units = 0usize;

    for (byte_idx, ch) in text.char_indices() {
        let ch_units = ch.len_utf16();
        if units > 0 && units + ch_units > limit {
            chunks.push(&text[start..byte_idx]);
            start = byte_idx;
            units = ch_units;
        } else {
            units += ch_units;
        }
    }
    if start < text.len() {
        chunks.push(&text[start..]);
    }
    chunks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_splits_surrogate_pair_at_32_utf16_boundary() {
        let text = format!("{}🚀𠀀end", "a".repeat(31));
        let chunks = split_utf16_chunks(&text, MAX_UTF16_CHUNK_UNITS);
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0], "a".repeat(31));
        assert_eq!(chunks[0].encode_utf16().count(), 31);
        assert_eq!(chunks[1], "🚀𠀀end");
        assert_eq!(chunks[1].encode_utf16().count(), 7);
        assert_eq!(chunks.concat(), text);
    }

    #[test]
    fn emoji_only_chunks_stay_under_32_utf16_units() {
        let text = "😀".repeat(25); // 50 UTF-16 units
        let chunks = split_utf16_chunks(&text, MAX_UTF16_CHUNK_UNITS);
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0].encode_utf16().count(), 32);
        assert_eq!(chunks[1].encode_utf16().count(), 18);
        assert_eq!(chunks.concat(), text);
    }

    #[test]
    fn empty_and_short_strings_behave_cleanly() {
        assert!(split_utf16_chunks("", MAX_UTF16_CHUNK_UNITS).is_empty());
        assert!(!needs_chunked_typing("hello 🚀", MAX_UTF16_CHUNK_UNITS));
        assert!(needs_chunked_typing(&"x".repeat(33), MAX_UTF16_CHUNK_UNITS));
    }
}

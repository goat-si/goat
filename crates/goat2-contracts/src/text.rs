//! Helpers for bounded text fields and streaming offsets.

/// Cut `s` to at most `max_chars` Unicode scalar values.
pub fn clamp_chars(s: &str, max_chars: usize) -> String {
    match s.char_indices().nth(max_chars) {
        Some((byte_index, _)) => s[..byte_index].to_owned(),
        None => s.to_owned(),
    }
}

/// Cut `s` to at most `max_bytes` UTF-8 bytes without splitting a character.
pub fn clamp_bytes(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_owned();
    }
    let mut end = max_bytes;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_owned()
}

/// How a text ends that was cut. The apps look for it and tell the person that something is missing.
pub const CUT_MARK: &str = "… (truncated)";

/// `words` and then `tail`, in fewer than `limit` characters. Only `words` gives way, with an ellipsis: an approval
/// card's `tail` says what Approve covers, so an agent's long text must never push it out. It stays under the limit
/// because the web app takes a text that reaches it for one whose end is missing, and then offers no Approve
/// (apps/web/src/dock/approvalText.ts). Remove secrets from `words` first, since a cut through one leaves a part that
/// no rule knows.
pub fn words_before_tail(words: &str, tail: &str, limit: usize) -> String {
    let max = limit.saturating_sub(1);
    let room = max.saturating_sub(tail.chars().count());
    if words.chars().nth(room).is_none() {
        return clamp_chars(&format!("{words}{tail}"), max);
    }
    let ellipsis = if room == 0 { "" } else { "…" };
    let words = clamp_chars(words, room.saturating_sub(1));
    clamp_chars(&format!("{words}{ellipsis}{tail}"), max)
}

/// Length in UTF-16 code units, the unit of `TextAppend.offset` (JavaScript `string.length`).
pub fn utf16_len(s: &str) -> u64 {
    s.encode_utf16().count() as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamp_chars_counts_scalars() {
        assert_eq!(clamp_chars("가나다라", 2), "가나");
        assert_eq!(clamp_chars("ab", 5), "ab");
    }

    #[test]
    fn clamp_bytes_keeps_char_boundaries() {
        assert_eq!(clamp_bytes("가나", 4), "가");
        assert_eq!(clamp_bytes("abc", 3), "abc");
    }

    #[test]
    fn only_the_words_before_a_tail_give_way() {
        assert_eq!(words_before_tail("가나", " 끝", 5), "가나 끝");
        assert_eq!(words_before_tail("가나다", " 끝", 5), "가… 끝");
        assert_eq!(words_before_tail("가나다", " 끝", 4), "… 끝");
        assert_eq!(words_before_tail("가나다", " 끝", 3), " 끝");
        assert_eq!(words_before_tail("", " 끝", 3), " 끝");
        assert_eq!(words_before_tail("가", "끝끝끝", 3), "끝끝");
    }

    #[test]
    fn utf16_len_matches_javascript_length() {
        assert_eq!(utf16_len("a가😀"), 4);
    }
}

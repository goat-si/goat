//! Splitting long Slack replies into messages of at most [SLACK_CHUNK_UTF16_UNITS].
//!
//! The host splits before it writes the outbox, so every Slack message is its own outbox row with
//! its own idempotency key and delivery state: a failure after the first message never resends the
//! messages that already landed. The former engine-helper used the same limit (its
//! `DEFAULT_SLACK_CHUNK_CHARS`), so a host chunk always leaves the helper as one message.

/// Longest Slack message the host sends, in UTF-16 code units (JavaScript string length, the
/// unit the former engine-helper chunker counted in).
pub const SLACK_CHUNK_UTF16_UNITS: usize = 3_500;

/// Splits `text` into chunks of at most [SLACK_CHUNK_UTF16_UNITS] UTF-16 units. A cut prefers the
/// last line break inside the window, then the last whitespace, then any character boundary; no
/// character is dropped or reordered, so the chunks concatenate back to `text`. Empty text gives
/// no chunks.
pub fn chunk_slack_text(text: &str) -> Vec<String> {
    chunk_with_limit(text, SLACK_CHUNK_UTF16_UNITS)
}

fn chunk_with_limit(text: &str, limit: usize) -> Vec<String> {
    let limit = limit.max(2);
    let mut chunks = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        if rest.encode_utf16().count() <= limit {
            chunks.push(rest.to_owned());
            break;
        }
        // Byte index of the end of the longest prefix within the limit.
        let mut units = 0usize;
        let mut window_end = 0usize;
        let mut last_newline = None;
        let mut last_space = None;
        for (index, ch) in rest.char_indices() {
            let width = ch.len_utf16();
            if units + width > limit {
                break;
            }
            units += width;
            window_end = index + ch.len_utf8();
            if ch == '\n' {
                last_newline = Some(window_end);
            } else if ch.is_whitespace() {
                last_space = Some(window_end);
            }
        }
        // A cut near the start of the window would make tiny chunks: use it only past half.
        let half = window_end / 2;
        let cut = last_newline
            .filter(|&at| at > half)
            .or(last_space.filter(|&at| at > half))
            .unwrap_or(window_end);
        let (head, tail) = rest.split_at(cut);
        chunks.push(head.to_owned());
        rest = tail;
    }
    chunks
}

#[cfg(test)]
mod tests {
    use super::chunk_with_limit;

    #[test]
    fn short_text_is_one_chunk_and_empty_text_none() {
        assert_eq!(chunk_with_limit("hello", 10), vec!["hello".to_owned()]);
        assert!(chunk_with_limit("", 10).is_empty());
    }

    #[test]
    fn cuts_prefer_line_breaks_then_spaces_and_never_split_a_surrogate_pair() {
        assert_eq!(
            chunk_with_limit("aaaa\nbbbb cc", 8),
            vec!["aaaa\n".to_owned(), "bbbb cc".to_owned()]
        );
        assert_eq!(
            chunk_with_limit("aaaa bbbbbb", 8),
            vec!["aaaa ".to_owned(), "bbbbbb".to_owned()]
        );
        // Each emoji is two UTF-16 units: a limit of 3 fits one.
        let chunks = chunk_with_limit("😀😀😀", 3);
        assert_eq!(chunks, vec!["😀", "😀", "😀"]);
    }
}

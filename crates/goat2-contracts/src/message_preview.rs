//! One-line previews of message text.

/// Most characters (Unicode scalar values) of a message preview.
pub const MESSAGE_PREVIEW_MAX_CHARS: usize = 160;

/// `text` on one line (each run of whitespace or control characters becomes a space) in at most
/// `max_chars` characters, the last one an ellipsis when it was cut. None when nothing is left.
/// It removes no secrets: redact the whole text first, because a cut token can escape the rules.
pub fn single_line_text(text: &str, max_chars: usize) -> Option<String> {
    let line = text
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if line.is_empty() || max_chars == 0 {
        return None;
    }
    if line.chars().count() <= max_chars {
        return Some(line);
    }
    let head: String = line.chars().take(max_chars - 1).collect();
    // A joiner or space left at the cut would glue the ellipsis to half an emoji.
    let head = head.trim_end_matches([' ', '\u{200d}']);
    Some(format!("{head}…"))
}

/// [single_line_text] at [MESSAGE_PREVIEW_MAX_CHARS].
pub fn message_preview(text: &str) -> Option<String> {
    single_line_text(text, MESSAGE_PREVIEW_MAX_CHARS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_preview_is_one_line_of_at_most_160_characters() {
        assert_eq!(
            message_preview("  Ship it\r\n\tnow\u{2028}please\u{0}  ").as_deref(),
            Some("Ship it now please")
        );
        assert_eq!(message_preview(" \n\t"), None);
        let exact = "가".repeat(MESSAGE_PREVIEW_MAX_CHARS);
        assert_eq!(message_preview(&exact).as_deref(), Some(exact.as_str()));
    }

    #[test]
    fn a_cut_keeps_whole_characters_and_is_stable() {
        for unit in ["한글 메시지 ", "漢字かな", "🐐", "👩\u{200d}💻", "a"] {
            let cut = message_preview(&unit.repeat(200)).expect("preview");
            assert!(cut.chars().count() <= MESSAGE_PREVIEW_MAX_CHARS, "{unit}");
            assert!(cut.ends_with('…') && !cut.contains("\u{200d}…"), "{unit}");
            assert_eq!(message_preview(&cut).as_deref(), Some(cut.as_str()));
        }
    }
}

//! Whether an assistant message reads as a substantive reply or as thin narration.
//!
//! One rule for every place that decides what a folded turn keeps: the host's settled-turn
//! replay folding, the ACP projector's `FinalAnswer` stamps and the clients' fold retention
//! (`isSubstantiveAssistantReplyText` in `packages/shared/src/assistantReplyText.ts` mirrors it).

/// An assistant message shorter than this many characters (after trimming), with no heading,
/// fenced code, table row or list item, is thin narration ("Done.", "Checking files.").
pub const THIN_ASSISTANT_REPLY_CHARS: usize = 260;

/// The characters trimmed from both ends of the text and from the start of every line: Unicode
/// `White_Space` (Rust's [char::is_whitespace], U+0085 included) plus the byte order mark U+FEFF,
/// the same set as JavaScript's `\s` plus U+0085, so the host and the clients agree.
fn trimmed_char(c: char) -> bool {
    c.is_whitespace() || c == '\u{FEFF}'
}

/// True when `text` is a substantive reply: at least [THIN_ASSISTANT_REPLY_CHARS] characters once
/// trimmed, or any line (leading whitespace ignored) that starts a heading (`#`), fenced code
/// (three backticks), a table row (`|`), a list item (`- `, `* `, `+ `) or a numbered item
/// (`<digits>. `). Everything else is thin. Whitespace here is [trimmed_char]; lines break at
/// `\n`, `\r\n` and a lone `\r`.
pub fn is_substantive_assistant_reply_text(text: &str) -> bool {
    let text = text.trim_matches(trimmed_char);
    text.chars().count() >= THIN_ASSISTANT_REPLY_CHARS
        || text.split(['\n', '\r']).any(|line| {
            let line = line.trim_start_matches(trimmed_char);
            line.starts_with('#')
                || line.starts_with("```")
                || line.starts_with('|')
                || line.starts_with("- ")
                || line.starts_with("* ")
                || line.starts_with("+ ")
                || line
                    .split_once(". ")
                    .is_some_and(|(n, _)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_plain_narration_is_thin_and_structure_or_length_is_substantive() {
        for thin in [
            "",
            "Done.",
            "Checking files.",
            "Answer before the steer",
            "1.5 seconds",
        ] {
            assert!(!is_substantive_assistant_reply_text(thin), "{thin:?}");
        }
        for substantive in [
            "# Summary",
            "Done:\n- fixed a\n- fixed b",
            "  * nested",
            "+ plus",
            "1. first",
            "| a | b |",
            "```\ncode\n```",
        ] {
            assert!(
                is_substantive_assistant_reply_text(substantive),
                "{substantive:?}"
            );
        }
        let edge = "x".repeat(THIN_ASSISTANT_REPLY_CHARS);
        assert!(is_substantive_assistant_reply_text(&edge));
        assert!(!is_substantive_assistant_reply_text(&edge[1..]));
        assert!(!is_substantive_assistant_reply_text(&format!(
            "  {}  ",
            &edge[1..]
        )));
    }

    /// The TS mirror trims the same characters: Unicode `White_Space` (U+0085 included) and the
    /// byte order mark U+FEFF, at both ends of the text and at the start of every line.
    #[test]
    fn next_line_and_byte_order_mark_trim_like_the_client_rule() {
        let edge = "x".repeat(THIN_ASSISTANT_REPLY_CHARS);
        assert!(is_substantive_assistant_reply_text("\u{FEFF}# Summary"));
        assert!(is_substantive_assistant_reply_text("\u{0085}- item"));
        assert!(is_substantive_assistant_reply_text(
            "Note:\n\u{FEFF}\u{0085}1. first"
        ));
        assert!(!is_substantive_assistant_reply_text(&format!(
            "\u{FEFF}{}\u{0085}",
            &edge[1..]
        )));
        assert!(!is_substantive_assistant_reply_text("\u{FEFF}\u{0085}"));
    }

    /// Lines break at `\n`, `\r\n` and a lone `\r` on both sides.
    #[test]
    fn a_lone_carriage_return_starts_a_line_like_the_client_rule() {
        assert!(is_substantive_assistant_reply_text("a\r# heading"));
        assert!(is_substantive_assistant_reply_text("Steps:\r1. first"));
        assert!(is_substantive_assistant_reply_text("a\r\n- item"));
        assert!(!is_substantive_assistant_reply_text("a\rb"));
    }
}

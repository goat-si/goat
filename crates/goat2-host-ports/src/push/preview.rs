//! The one-line preview a phone alert carries on the paired phone's own socket ([super::phone_alerts]). Never sent
//! to the push relay: its doorbells stay content-free.

use goat2_host_kit::inline_marks::{strip_inline_marks, strip_inline_marks_streaming};

/// Longest preview, in characters.
pub const PREVIEW_MAX_CHARS: usize = 160;
/// Only the start of a reply is read, so a long answer costs the same as a short one.
const SCAN_BYTES: usize = 512;

/// Applies `HostNotificationSettings::hide_previews`: when `true`, replaces any sensitive
/// message/ask snippet (or absent preview) with the calm neutral placeholder
/// [`goat2_contracts::REDACTED_NOTIFICATION_PREVIEW`]; when `false`, preserves `preview` as-is.
pub fn redact_alert_preview(preview: Option<&str>, hide_previews: bool) -> Option<String> {
    if hide_previews {
        Some(goat2_contracts::REDACTED_NOTIFICATION_PREVIEW.to_owned())
    } else {
        preview.map(str::to_owned)
    }
}

/// The first meaningful line of `text` as plain text: fenced code, empty lines and rules skipped, list, heading and
/// quote markers, emphasis, inline code and link targets removed, whitespace and control characters collapsed, at
/// most [PREVIEW_MAX_CHARS] characters. `None` when the start of the text holds nothing to show.
pub fn alert_preview(text: &str) -> Option<String> {
    let mut end = text.len().min(SCAN_BYTES);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let cut = end < text.len();
    // The cut may fall inside a mark: what is unfinished there is held back.
    let head = if cut {
        strip_inline_marks_streaming(&text[..end])
    } else {
        strip_inline_marks(text)
    };
    let mut in_fence = false;
    let mut rest = head.as_ref();
    while !rest.is_empty() {
        let (line, after, last) = match rest.find('\n') {
            Some(i) => (&rest[..i], &rest[i + 1..], false),
            None => (rest, "", true),
        };
        rest = after;
        let trimmed = line.trim();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let plain = plain_line(trimmed);
        if plain.is_empty() {
            continue;
        }
        return Some(bound(plain, last && cut));
    }
    None
}

fn bound(line: String, more: bool) -> String {
    let count = line.chars().count();
    if count <= PREVIEW_MAX_CHARS && !more {
        return line;
    }
    let keep = count.min(PREVIEW_MAX_CHARS - 1);
    let mut out: String = line.chars().take(keep).collect();
    out.truncate(out.trim_end().len());
    out.push('…');
    out
}

fn strip_markers(mut line: &str) -> &str {
    loop {
        let before = line;
        line = line.trim_start();
        line = line.trim_start_matches('#').trim_start();
        line = line.trim_start_matches('>').trim_start();
        for bullet in ["- ", "* ", "+ ", "• "] {
            if let Some(rest) = line.strip_prefix(bullet) {
                line = rest;
            }
        }
        for task in ["[ ] ", "[x] ", "[X] "] {
            if let Some(rest) = line.strip_prefix(task) {
                line = rest;
            }
        }
        let digits = line.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0
            && let Some(rest) = line[digits..]
                .strip_prefix(". ")
                .or_else(|| line[digits..].strip_prefix(") "))
        {
            line = rest;
        }
        if line == before {
            return line;
        }
    }
}

fn is_rule(line: &str) -> bool {
    let line = line.trim();
    line.len() >= 3
        && (line.chars().all(|c| c == '-' || c == ' ')
            || line.chars().all(|c| c == '*' || c == ' ')
            || line.chars().all(|c| c == '_' || c == ' '))
}

/// One line without Markdown syntax, in a single pass.
fn plain_line(line: &str) -> String {
    if is_rule(line) {
        return String::new();
    }
    let line = strip_markers(line);
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    let mut space = false;
    while let Some(c) = chars.next() {
        match c {
            '*' | '_' | '~' | '`' => {}
            // An image or link keeps its text and drops its target: [text](url) becomes text.
            '!' if chars.peek() == Some(&'[') => {}
            '[' => {}
            ']' => {
                if chars.peek() == Some(&'(') {
                    for skipped in chars.by_ref() {
                        if skipped == ')' {
                            break;
                        }
                    }
                }
            }
            c if c.is_whitespace() || c.is_control() => space = !out.is_empty(),
            c => {
                if space {
                    out.push(' ');
                    space = false;
                }
                out.push(c);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_alert_never_shows_mark_syntax() {
        assert_eq!(
            alert_preview(
                "- :mark[**빌드** 실패]{rank=1 tone=danger}, see [log](https://example.test)"
            )
            .as_deref(),
            Some("빌드 실패, see log")
        );
        for filler in SCAN_BYTES - 60..SCAN_BYTES - 1 {
            let text = format!(
                "{}\nx :mark[done]{{rank=1 tone=good}} {}",
                "\n".repeat(filler),
                "y".repeat(SCAN_BYTES)
            );
            let preview = alert_preview(&text).unwrap_or_default();
            assert!(
                !preview.contains([':', '{', '[', '=']),
                "{filler}: {preview}"
            );
        }
    }

    #[test]
    fn takes_the_first_meaningful_line_without_markdown() {
        let text = "\n\n## **Done**: opened [PR #12](https://example.test/pr/12) with `cargo test` green\nMore detail";
        assert_eq!(
            alert_preview(text).as_deref(),
            Some("Done: opened PR #12 with cargo test green")
        );
    }

    #[test]
    fn skips_fenced_code_rules_and_list_markers() {
        let text = "```rust\nfn main() {}\n```\n---\n- [x] 1. Fixed the\tbuild\u{7}  twice";
        assert_eq!(
            alert_preview(text).as_deref(),
            Some("Fixed the build twice")
        );
    }

    #[test]
    fn nothing_to_show_is_none() {
        assert_eq!(alert_preview(""), None);
        assert_eq!(alert_preview("  \n```\nonly code\n```\n***"), None);
    }

    #[test]
    fn a_long_line_is_bounded_with_an_ellipsis() {
        let preview = alert_preview(&"가".repeat(400)).unwrap();
        assert_eq!(preview.chars().count(), PREVIEW_MAX_CHARS);
        assert!(preview.ends_with('…'));
        assert_eq!(alert_preview("short reply").as_deref(), Some("short reply"));
    }

    #[test]
    fn reads_only_the_start_of_a_long_reply() {
        // The first line starts past the scanned bytes: nothing to show, and the rest is never read.
        let text = format!("{}answer", "\n".repeat(SCAN_BYTES));
        assert_eq!(alert_preview(&text), None);
        // A line the scan cuts is marked as going on.
        let cut = format!("{} {}", "x".repeat(20), "y".repeat(SCAN_BYTES));
        let preview = alert_preview(&cut).unwrap();
        assert!(preview.ends_with('…'));
        assert!(preview.chars().count() <= PREVIEW_MAX_CHARS);
    }

    #[test]
    fn redact_alert_preview_hides_body_when_enabled_and_preserves_when_disabled() {
        assert_eq!(
            redact_alert_preview(Some("Deploy secret token ABC-123"), true).as_deref(),
            Some(goat2_contracts::REDACTED_NOTIFICATION_PREVIEW)
        );
        assert_eq!(
            redact_alert_preview(None, true).as_deref(),
            Some(goat2_contracts::REDACTED_NOTIFICATION_PREVIEW)
        );
        assert_eq!(
            redact_alert_preview(Some("Deploy secret token ABC-123"), false).as_deref(),
            Some("Deploy secret token ABC-123")
        );
        assert_eq!(redact_alert_preview(None, false), None);
    }
}

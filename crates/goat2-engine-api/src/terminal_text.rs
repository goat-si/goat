//! Text of a sign-in terminal: escape sequences out before a line is scanned for a link, and
//! what the person typed masked before the transcript is shown.
//!
//! A sign-in terminal's transcript goes into provider auth states, which the host keeps and
//! relays. The Unix pseudo-terminal does not echo typed input; the Windows pseudo console echoes
//! a line a program reads in cooked mode, and a CLI may print a pasted code itself, so drivers
//! mask the values the person typed.

/// Shortest typed value that is masked: shorter answers (menu choices such as `1` or `y`) are
/// not secrets and masking them would garble ordinary output.
pub const MIN_MASKED_CHARS: usize = 6;
/// Shortest unfinished echo at the end of a transcript that is masked as a possible secret start.
const MIN_MASKED_TAIL_CHARS: usize = 3;

/// Removes ANSI CSI and OSC sequences (an OSC 8 hyperlink keeps only its visible text) and other
/// two-character escapes.
pub fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            out.push(c);
            continue;
        }
        match chars.peek().copied() {
            Some('[') => {
                chars.next();
                for ch in chars.by_ref() {
                    if ('@'..='~').contains(&ch) {
                        break;
                    }
                }
            }
            Some(']') => {
                chars.next();
                while let Some(ch) = chars.next() {
                    if ch == '\x07' {
                        break;
                    }
                    if ch == '\x1b' && chars.peek() == Some(&'\\') {
                        chars.next();
                        break;
                    }
                }
            }
            Some(_) => {
                chars.next();
            }
            None => {}
        }
    }
    out
}

/// What the person typed into a sign-in terminal, whole lines or one key at a time: finished lines
/// of at least [MIN_MASKED_CHARS] characters, and the line being typed. Backspace removes the last
/// character; escape sequences (arrow keys) and other control characters are left out.
#[derive(Debug, Default, Clone)]
pub struct TypedInput {
    lines: Vec<String>,
    pending: String,
    escape: Escape,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Escape {
    #[default]
    None,
    Start,
    Csi,
}

impl TypedInput {
    pub fn push(&mut self, data: &str) {
        for c in data.chars() {
            match (self.escape, c) {
                (Escape::Start, '[') => self.escape = Escape::Csi,
                (Escape::Start, _) => self.escape = Escape::None,
                (Escape::Csi, c) => {
                    if ('@'..='~').contains(&c) {
                        self.escape = Escape::None;
                    }
                }
                (Escape::None, '\x1b') => self.escape = Escape::Start,
                (Escape::None, '\r' | '\n') => {
                    let line = std::mem::take(&mut self.pending);
                    if line.chars().count() >= MIN_MASKED_CHARS && !self.lines.contains(&line) {
                        self.lines.push(line);
                    }
                }
                (Escape::None, '\x7f' | '\x08') => {
                    self.pending.pop();
                }
                (Escape::None, c) if c.is_control() => {}
                (Escape::None, c) => self.pending.push(c),
            }
        }
    }

    /// [mask_typed] with the finished lines and, from three characters on, the line being typed.
    pub fn mask(&self, transcript: &str) -> String {
        let mut values = self.lines.clone();
        if self.pending.chars().count() >= MIN_MASKED_TAIL_CHARS {
            values.push(self.pending.clone());
        }
        mask_typed(transcript, &values)
    }
}

/// The transcript with every typed value replaced by `*` (one per UTF-16 unit, so lengths and
/// output offsets stay as they were), and an unfinished echo at its end (a prefix of a typed
/// value of at least three characters) masked the same way.
pub fn mask_typed(transcript: &str, typed: &[String]) -> String {
    let mut masked = transcript.to_owned();
    let mut longest_first: Vec<&String> = typed.iter().filter(|t| !t.is_empty()).collect();
    longest_first.sort_by_key(|t| std::cmp::Reverse(t.len()));
    for value in &longest_first {
        if masked.contains(value.as_str()) {
            masked = masked.replace(value.as_str(), &stars(value));
        }
    }
    let mut tail = 0;
    for value in &longest_first {
        for (end, _) in value.char_indices().skip(MIN_MASKED_TAIL_CHARS) {
            if end > tail && masked.ends_with(&value[..end]) {
                tail = end;
            }
        }
    }
    if tail > 0 {
        let start = masked.len() - tail;
        let stars = stars(&masked[start..]);
        masked.replace_range(start.., &stars);
    }
    masked
}

fn stars(value: &str) -> String {
    "*".repeat(value.encode_utf16().count())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hyperlinks_keep_their_visible_text() {
        let line =
            "visit: \x1b]8;;https://a.test/x\x07https://a.test/x\x1b]8;;\x07 \x1b[1mnow\x1b[0m";
        assert_eq!(strip_ansi(line), "visit: https://a.test/x now");
        assert_eq!(strip_ansi("a\x1b]0;title\x1b\\b"), "ab");
    }

    #[test]
    fn typed_values_are_masked_without_changing_lengths() {
        let mut typed = TypedInput::default();
        typed.push("s3cr3t-code\r");
        let out = typed.mask("Paste > s3cr3t-code\r\nok s3cr3t-code");
        assert_eq!(out, "Paste > ***********\r\nok ***********");
        let mut short = TypedInput::default();
        short.push("1\r");
        assert_eq!(
            short.mask("choice 1"),
            "choice 1",
            "short answers are not secrets"
        );
        let wide = vec!["\u{1F600}abcdef".to_owned()];
        let masked = mask_typed("x \u{1F600}abcdef", &wide);
        assert_eq!(
            masked.encode_utf16().count(),
            "x \u{1F600}abcdef".encode_utf16().count()
        );
    }

    #[test]
    fn an_echo_split_across_reads_is_masked_while_unfinished() {
        let typed = vec!["s3cr3t-code".to_owned()];
        assert_eq!(mask_typed("Paste > s3cr", &typed), "Paste > ****");
        assert_eq!(
            mask_typed("Paste > s3", &typed),
            "Paste > s3",
            "too short to tell"
        );
        assert_eq!(
            mask_typed("Paste > s3cr3t-code", &typed),
            "Paste > ***********"
        );
    }
}

#[cfg(test)]
mod typed_input_tests {
    use super::TypedInput;

    #[test]
    fn keys_typed_one_at_a_time_are_masked_as_they_echo() {
        let mut typed = TypedInput::default();
        for key in ["s", "3", "c", "x", "\x7f", "r", "\x1b[D", "3"] {
            typed.push(key);
        }
        assert_eq!(
            typed.mask("Paste > s3cr3"),
            "Paste > *****",
            "the line being typed"
        );
        typed.push("t-code\r");
        assert_eq!(typed.mask("> s3cr3t-code\r\n"), "> ***********\r\n");
    }
}

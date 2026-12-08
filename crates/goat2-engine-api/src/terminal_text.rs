//! Text of a sign-in terminal: escape sequences out before a line is scanned for a link, and
//! what the person typed masked before the transcript is shown.
//!
//! A sign-in terminal's transcript goes into provider auth states, which the host keeps and
//! relays. The Unix pseudo-terminal does not echo typed input; the Windows pseudo console echoes
//! a line a program reads in cooked mode, and a CLI may print a pasted code itself, so drivers
//! mask the values the person typed.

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

/// What the person typed into a sign-in terminal, whole lines or one key at a time, each value with
/// the terminal output's running offset (UTF-16 units) when typing it began. Escape sequences (arrow
/// keys) and other control characters are left out. Backspace edits the line being typed, but what
/// it held before is kept too: a terminal may echo characters before it applies the backspace.
///
/// [TypedInput::mask] replaces every typed value, whatever its length, and an unfinished echo of one
/// at the end (any prefix, so an echo split across reads is masked from its first character), but
/// only in output written after the value was typed: a short answer such as `1` never masks the text
/// (a sign-in link) that was on screen before it. Matching looks at printable characters only, so a
/// console line wrap or an escape sequence inside an echo does not hide it from the mask.
#[derive(Debug, Default, Clone)]
pub struct TypedInput {
    values: Vec<(String, u64)>,
    pending: String,
    pending_from: u64,
    escape: Escape,
    typed: bool,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Escape {
    #[default]
    None,
    Start,
    Csi,
}

impl TypedInput {
    /// Records `data` sent when the output's running offset was `at`.
    pub fn push(&mut self, data: &str, at: u64) {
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
                (Escape::None, '\r' | '\n') => self.finish_line(),
                (Escape::None, '\x7f' | '\x08') => {
                    if !self.pending.is_empty() {
                        self.keep(self.pending.clone(), self.pending_from);
                        self.pending.pop();
                    }
                }
                (Escape::None, c) if c.is_control() => {}
                (Escape::None, c) => {
                    if self.pending.is_empty() {
                        self.pending_from = at;
                    }
                    self.pending.push(c);
                    self.typed = true;
                }
            }
        }
    }

    fn finish_line(&mut self) {
        let line = std::mem::take(&mut self.pending);
        if !line.is_empty() {
            self.keep(line, self.pending_from);
        }
    }

    fn keep(&mut self, value: String, from: u64) {
        if !self.values.iter().any(|(v, f)| *v == value && *f == from) {
            self.values.push((value, from));
        }
    }

    /// True until the person typed a character (an Enter alone does not count); once false it stays
    /// false, whatever was erased since.
    pub fn is_empty(&self) -> bool {
        !self.typed
    }

    /// The transcript, whose last character ends at running offset `end`, with typed values
    /// replaced by `*` (one per UTF-16 unit, so lengths and offsets stay as they were).
    pub fn mask(&self, transcript: &str, end: u64) -> String {
        let units = transcript.encode_utf16().count() as u64;
        let first = end.saturating_sub(units);
        // Byte index of running offset `at` in the transcript (0 when it is before the transcript).
        let index = |at: u64| -> usize {
            let mut offset = first;
            for (i, c) in transcript.char_indices() {
                if offset >= at {
                    return i;
                }
                offset += c.len_utf16() as u64;
            }
            transcript.len()
        };
        let visible = printable(transcript);
        let mut hidden = vec![false; transcript.len()];
        let pending = (!self.pending.is_empty()).then(|| (self.pending.clone(), self.pending_from));
        for (value, from) in self.values.iter().cloned().chain(pending) {
            let region = index(from);
            let value: Vec<char> = value.chars().collect();
            let start = visible.partition_point(|(i, _)| *i < region);
            let seen = &visible[start..];
            // Whole copies.
            let mut at = 0;
            while at + value.len() <= seen.len() {
                if seen[at..at + value.len()]
                    .iter()
                    .map(|(_, c)| *c)
                    .eq(value.iter().copied())
                {
                    for (i, _) in &seen[at..at + value.len()] {
                        hidden[*i] = true;
                    }
                    at += value.len();
                } else {
                    at += 1;
                }
            }
            // An unfinished echo at the end.
            for cut in (1..value.len()).rev() {
                if cut <= seen.len()
                    && seen[seen.len() - cut..]
                        .iter()
                        .map(|(_, c)| *c)
                        .eq(value[..cut].iter().copied())
                {
                    for (i, _) in &seen[seen.len() - cut..] {
                        hidden[*i] = true;
                    }
                    break;
                }
            }
        }
        let mut out = String::with_capacity(transcript.len());
        for (i, c) in transcript.char_indices() {
            if hidden[i] {
                out.extend(std::iter::repeat_n('*', c.len_utf16()));
            } else {
                out.push(c);
            }
        }
        out
    }
}

/// The printable characters of terminal output with their byte indexes: escape sequences (CSI, OSC
/// and two-character escapes) and control characters (line breaks included) left out.
fn printable(text: &str) -> Vec<(usize, char)> {
    let mut out = Vec::new();
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if c == '\x1b' {
            match chars.peek().map(|(_, n)| *n) {
                Some('[') => {
                    chars.next();
                    for (_, ch) in chars.by_ref() {
                        if ('@'..='~').contains(&ch) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    chars.next();
                    while let Some((_, ch)) = chars.next() {
                        if ch == '\x07' {
                            break;
                        }
                        if ch == '\x1b' && chars.peek().map(|(_, n)| *n) == Some('\\') {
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
            continue;
        }
        if !c.is_control() {
            out.push((i, c));
        }
    }
    out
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

    fn units(text: &str) -> u64 {
        text.encode_utf16().count() as u64
    }

    #[test]
    fn typed_values_of_any_length_are_masked_in_later_output_only() {
        let before = "Pick 1 or 2 > ";
        let mut typed = TypedInput::default();
        typed.push("1\r", units(before));
        let out = format!("{before}1\r\nStep 1 done");
        assert_eq!(
            typed.mask(&out, units(&out)),
            "Pick 1 or 2 > *\r\nStep * done"
        );
        let mut code = TypedInput::default();
        code.push("s3cr3t-code\r", 8);
        let out = "Paste > s3cr3t-code\r\nok s3cr3t-code";
        let masked = code.mask(out, units(out));
        assert_eq!(masked, "Paste > ***********\r\nok ***********");
        assert_eq!(units(&masked), units(out), "lengths stay");
    }

    #[test]
    fn an_echo_split_across_reads_is_masked_from_its_first_character() {
        let mut typed = TypedInput::default();
        typed.push("s3cr3t-code\r", 8);
        for (chunk, masked) in [
            ("Paste > s", "Paste > *"),
            ("Paste > s3cr", "Paste > ****"),
            ("Paste > s3cr3t-code", "Paste > ***********"),
        ] {
            assert_eq!(typed.mask(chunk, units(chunk)), masked);
        }
    }

    #[test]
    fn keys_typed_one_at_a_time_are_masked_as_they_echo() {
        let mut typed = TypedInput::default();
        assert!(typed.is_empty());
        typed.push("\r", 0);
        assert!(typed.is_empty(), "Enter alone types nothing");
        for key in ["s", "3", "c", "x", "\x7f", "r", "\x1b[D", "3"] {
            typed.push(key, 8);
        }
        assert!(!typed.is_empty());
        assert_eq!(
            typed.mask("Paste > s3cr3", 13),
            "Paste > *****",
            "the line being typed"
        );
        typed.push("t-code\r", 13);
        let out = "Paste > s3cr3t-code\r\n";
        assert_eq!(typed.mask(out, units(out)), "Paste > ***********\r\n");
    }

    #[test]
    fn output_trimmed_from_the_front_keeps_offsets() {
        let mut typed = TypedInput::default();
        typed.push("abc\r", 1_000);
        // The transcript was trimmed: "abcabc" ends at 1,009 and starts after the typing at 1,000.
        assert_eq!(typed.mask("abcabc", 1_009), "******");
        let mut later = TypedInput::default();
        later.push("abc\r", 1_003);
        // "abcabc" ends at 1,006, so its first copy (from 1,000) was on screen before the typing.
        assert_eq!(later.mask("abcabc", 1_006), "abc***");
    }

    /// Review round 2: a console line wrap or an escape sequence inside an echo.
    #[test]
    fn an_echo_broken_by_a_wrap_or_an_escape_is_still_masked() {
        let mut typed = TypedInput::default();
        typed.push("secret\r", 0);
        assert_eq!(typed.mask("sec\r\nret", 8), "***\r\n***");
        assert_eq!(typed.mask("se\x1b[1Ccret", 10), "**\x1b[1C****");
        assert_eq!(
            typed.mask("x sec\r\nr", 8),
            "x ***\r\n*",
            "an unfinished wrapped echo"
        );
    }

    /// Review round 2: erased characters are kept (a terminal may echo them before the erase), and
    /// once something was typed the input never reads as empty again.
    #[test]
    fn erased_characters_stay_masked_and_typing_is_never_forgotten() {
        let mut typed = TypedInput::default();
        typed.push("abc\x7f\x7f\x7f", 0);
        assert!(!typed.is_empty());
        assert_eq!(typed.mask("abc", 3), "***");
        typed.push("\r", 3);
        assert!(!typed.is_empty());
    }
}

//! Takes a leaked prompt-template turn out of an agent's assistant text (bug report 2026-12-18,
//! bot-host-noreply-harden).
//!
//! Antigravity's model sees each prompt wrapped in its own template (a `user` role line, then
//! `<USER_REQUEST>...</USER_REQUEST>` and `<ADDITIONAL_METADATA>...</ADDITIONAL_METADATA>`). Now and
//! then it ends its reply (`NO_REPLY`) and goes on writing that template for the next prompt in
//! the same generation; `agy acp` streams all of it as `agent_message_chunk`, so the projector put
//! the echoed prompt into the assistant item. GOAT never writes those tags: they are the agent's.
//!
//! [EchoGuard] watches one assistant segment's text line by line. An echo starts at a role line
//! alone ([ROLES]) whose next non-empty line is a template envelope: one of [TAGS] alone on its
//! line, or a whole `<tag>...</tag>` on one line (a tag with prose after it, `<USER_REQUEST> is the
//! tag`, is no envelope). The echo runs through the envelope's closing tag and the blank lines, role
//! lines and envelopes right after it; text after it is kept. Inside a code fence nothing is taken
//! out. A line is decided only once it is whole: while a line may still become part of an echo
//! (`us`, `user\n`, `user\n<USER_RE`) it is held back, never lost: the next text or the segment's
//! close ([EchoGuard::flush]) releases it.

/// Role lines of a prompt template, alone on a line (an optional colon after).
const ROLES: [&str; 4] = ["user", "human", "model", "assistant"];
/// Tags that open a user turn in a provider's prompt template (case-insensitive): Antigravity's
/// envelope and the user-turn wrappers of other agents. Kept narrow: every ACP thread goes
/// through this guard.
const TAGS: [&str; 5] = [
    "user_request",
    "additional_metadata",
    "user_query",
    "user_input",
    "user_message",
];
/// The longest line start held back while it may still become a role line or a tag's name.
const MAX_HELD_LINE: usize = 64;
/// The longest line held back after a role line while it may still be a whole envelope
/// (`<USER_REQUEST>[GOAT watchdog: ...]</USER_REQUEST>`).
const MAX_HELD_TAG_LINE: usize = 2048;
/// What of an echo's unfinished line is kept to find a closing tag split across chunks.
const CLOSE_PROBE: usize = 64;
/// How much of the current output line is kept to recognize a code fence.
const FENCE_PROBE: usize = 32;

/// Where the guard is in the segment's text.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// Reply text.
    #[default]
    Normal,
    /// Inside an echoed envelope, until its closing tag.
    Block(&'static str),
    /// Right after an echoed envelope: blank lines, role lines and further envelopes are the echo's.
    After,
}

#[derive(Debug, Default)]
pub(crate) struct EchoGuard {
    /// Text held back from a line start (a possible role line and what follows it, or the tail of
    /// an echo's unfinished line).
    held: String,
    mode: Mode,
    /// The open code fence of the kept text: its character and length (CommonMark: it closes
    /// with the same character, at least as many, and nothing after).
    fence: Option<(char, usize)>,
    /// The start of the current output line (at most [FENCE_PROBE] bytes), across chunks.
    line_start: String,
    /// The current output line is longer than [FENCE_PROBE] (so it cannot close a fence).
    line_long: bool,
}

fn role_line(line: &str) -> bool {
    let line = line.trim();
    let line = line.strip_suffix(':').unwrap_or(line).trim_end();
    ROLES.iter().any(|r| line.eq_ignore_ascii_case(r))
}

/// The tag of [TAGS] named at the start of `rest` (after `<` or `</`), delimited by `>` or a space.
fn tag_named(rest: &str) -> Option<&'static str> {
    let end = rest.find(|c: char| c == '>' || c.is_whitespace())?;
    TAGS.iter()
        .find(|t| rest[..end].eq_ignore_ascii_case(t))
        .copied()
}

/// The byte offset just past the first `</name>` (ASCII case ignored) in `text`.
fn find_close(text: &str, name: &str) -> Option<usize> {
    let mut from = 0;
    while let Some(i) = text[from..].find("</") {
        let start = from + i + 2;
        if text
            .get(start..start + name.len())
            .is_some_and(|n| n.eq_ignore_ascii_case(name))
        {
            let after = text[start + name.len()..].trim_start();
            if after.starts_with('>') {
                return Some(text.len() - after.len() + 1);
            }
        }
        from = start;
    }
    None
}

/// What an envelope line starts: `Some(Mode::Block(tag))` for a tag alone on its line,
/// `Some(Mode::After)` for a whole `<tag>...</tag>` with nothing after it, None for any other line.
fn envelope(line: &str) -> Option<Mode> {
    let rest = line.trim().strip_prefix('<')?;
    let name = tag_named(rest)?;
    let after = &rest[rest.find('>')? + 1..];
    if after.trim().is_empty() {
        return Some(Mode::Block(name));
    }
    find_close(after, name)
        .filter(|end| after[*end..].trim().is_empty())
        .map(|_| Mode::After)
}

/// A closing tag of [TAGS] alone on its line.
fn closing_line(line: &str) -> bool {
    line.trim()
        .strip_prefix("</")
        .and_then(|rest| tag_named(rest).map(|name| &rest[name.len()..]))
        .is_some_and(|after| after.trim() == ">")
}

fn prefix_of_any(partial: &str, words: &[&str]) -> bool {
    words.iter().any(|w| {
        w.len() >= partial.len()
            && w.get(..partial.len())
                .is_some_and(|p| p.eq_ignore_ascii_case(partial))
    })
}

/// Whether an unfinished line may still become a role line.
fn may_become_role(partial: &str) -> bool {
    if partial.len() > MAX_HELD_LINE {
        return false;
    }
    let p = partial.trim();
    if p.is_empty() {
        // Indentation before a role line.
        return true;
    }
    let p = p.strip_suffix(':').unwrap_or(p).trim_end();
    prefix_of_any(p, &ROLES)
}

/// Whether an unfinished line may still become an envelope line (its tag's name still arriving,
/// or a whole `<tag>...</tag>` still arriving, bounded by [MAX_HELD_TAG_LINE]).
fn may_become_envelope(partial: &str) -> bool {
    let p = partial.trim_start();
    if p.is_empty() {
        return partial.len() <= MAX_HELD_LINE;
    }
    let Some(rest) = p.strip_prefix('<') else {
        return false;
    };
    if tag_named(rest).is_some() {
        return partial.len() <= MAX_HELD_TAG_LINE;
    }
    partial.len() <= MAX_HELD_LINE
        && !rest.contains(|c: char| c == '>' || c.is_whitespace())
        && prefix_of_any(rest, &TAGS)
}

/// A code fence line: its character and how many open it (three or more backticks or tildes).
fn fence_of(line: &str) -> Option<(char, usize)> {
    let c = line
        .chars()
        .next()
        .filter(|c| matches!(c, '\u{60}' | '~'))?;
    let n = line.chars().take_while(|x| *x == c).count();
    (n >= 3).then_some((c, n))
}

/// The last at most `max` bytes of `text`, on a character boundary.
fn tail(text: &str, max: usize) -> &str {
    let mut at = text.len().saturating_sub(max);
    while !text.is_char_boundary(at) {
        at += 1;
    }
    &text[at..]
}

impl EchoGuard {
    /// Puts `piece` (one line or the start of one) in `out`, following code fences.
    fn emit(&mut self, out: &mut String, piece: &str, complete: bool) {
        out.push_str(piece);
        for c in piece.chars() {
            if self.line_start.len() + c.len_utf8() > FENCE_PROBE {
                self.line_long = true;
                break;
            }
            self.line_start.push(c);
        }
        if complete {
            let line = self.line_start.trim();
            match (self.fence, fence_of(line)) {
                (Some((c, n)), Some((lc, ln)))
                    if lc == c && ln >= n && !self.line_long && line[ln..].trim().is_empty() =>
                {
                    self.fence = None;
                }
                (None, Some(open)) => self.fence = Some(open),
                _ => {}
            }
            self.line_start.clear();
            self.line_long = false;
        }
    }

    /// Takes the next chunk of the segment (`kept`: the segment's text so far) and returns what
    /// of it is the reply now.
    pub(crate) fn push(&mut self, kept: &str, chunk: &str) -> String {
        let mut input = std::mem::take(&mut self.held);
        input.push_str(chunk);
        let mut out = String::new();
        // Held text always starts a line, and only when the kept text ends one.
        let mut at_line_start =
            kept.is_empty() || kept.ends_with('\n') || self.mode != Mode::Normal;
        let mut rest = input.as_str();
        let mut carried: Option<&str> = None;
        // A role line seen at a line start, with the blank lines after it, not yet released.
        let mut pending_role: Option<String> = None;
        loop {
            let (raw, complete) = match carried.take() {
                Some(piece) => (piece, piece.ends_with('\n')),
                None => {
                    if rest.is_empty() {
                        break;
                    }
                    let (line, complete) = match rest.find('\n') {
                        Some(i) => (&rest[..=i], true),
                        None => (rest, false),
                    };
                    rest = &rest[line.len()..];
                    (line, complete)
                }
            };
            match self.mode {
                Mode::Block(name) => {
                    if let Some(end) = find_close(raw, name) {
                        self.mode = Mode::After;
                        let after = &raw[end..];
                        if !after.trim().is_empty() {
                            carried = Some(after);
                        }
                    } else if !complete {
                        self.held = tail(raw, CLOSE_PROBE).to_owned();
                        return out;
                    }
                    continue;
                }
                Mode::After => {
                    let line = raw.trim();
                    if !complete {
                        if may_become_role(raw) || may_become_envelope(raw) {
                            self.held = raw.to_owned();
                            return out;
                        }
                    } else if line.is_empty() || role_line(line) || closing_line(line) {
                        continue;
                    } else if let Some(mode) = envelope(line) {
                        self.mode = mode;
                        continue;
                    }
                    // Reply text again.
                    self.mode = Mode::Normal;
                    at_line_start = true;
                }
                Mode::Normal => {}
            }
            if !at_line_start || self.fence.is_some() {
                self.emit(&mut out, raw, complete);
                at_line_start = complete;
                continue;
            }
            if let Some(role) = pending_role.as_mut() {
                if raw.trim().is_empty() && complete {
                    role.push_str(raw);
                    continue;
                }
                if complete && let Some(mode) = envelope(raw) {
                    // The template's own shape: the echo starts at the role line.
                    pending_role = None;
                    self.mode = mode;
                    continue;
                }
                if !complete && may_become_envelope(raw) {
                    role.push_str(raw);
                    self.held = pending_role.take().unwrap_or_default();
                    return out;
                }
                let role = pending_role.take().unwrap_or_default();
                self.emit(&mut out, &role, true);
            }
            if complete {
                if role_line(raw) {
                    pending_role = Some(raw.to_owned());
                    continue;
                }
                self.emit(&mut out, raw, true);
                continue;
            }
            // An unfinished line at a line start.
            if may_become_role(raw) {
                self.held = raw.to_owned();
                return out;
            }
            self.emit(&mut out, raw, false);
            at_line_start = false;
        }
        if let Some(role) = pending_role {
            self.held = role;
        }
        out
    }

    /// The segment closes: text still held back is part of the reply unless it is an echo
    /// (inside an envelope, or a role line followed by a whole envelope line).
    pub(crate) fn flush(&mut self) -> String {
        let held = std::mem::take(&mut self.held);
        if matches!(self.mode, Mode::Block(_)) {
            return String::new();
        }
        let mut lines = held.lines().filter(|l| !l.trim().is_empty());
        let echo = match (lines.next(), lines.next(), lines.next()) {
            (Some(first), Some(second), None) => role_line(first) && envelope(second).is_some(),
            (Some(only), None, None) => self.mode == Mode::After && envelope(only).is_some(),
            _ => false,
        };
        if echo { String::new() } else { held }
    }
}

#[cfg(test)]
mod tests {
    use super::EchoGuard;

    /// Feeds `chunks` through one guard as one segment and returns the kept text.
    fn kept(chunks: &[&str]) -> String {
        let mut guard = EchoGuard::default();
        let mut text = String::new();
        for chunk in chunks {
            let out = guard.push(&text, chunk);
            text.push_str(&out);
        }
        text.push_str(&guard.flush());
        text
    }

    const ECHO: &str = "user\n<USER_REQUEST>\n[GOAT watchdog: SILENT_DEATH] Your worker for \"x\" stopped.\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nThe current local time is: 2026-12-18T10:02:03+09:00.\n</ADDITIONAL_METADATA>";

    #[test]
    fn cuts_the_bug_report_echo_after_no_reply_in_any_chunking() {
        let whole = format!("NO_REPLY\n{ECHO}");
        assert_eq!(kept(&[&whole]), "NO_REPLY\n");
        // Every split point of the payload into two chunks.
        for i in 1..whole.len() {
            if !whole.is_char_boundary(i) {
                continue;
            }
            assert_eq!(
                kept(&[&whole[..i], &whole[i..]]),
                "NO_REPLY\n",
                "split at {i}"
            );
        }
        // Character by character.
        let chars: Vec<String> = whole.chars().map(String::from).collect();
        let refs: Vec<&str> = chars.iter().map(String::as_str).collect();
        assert_eq!(kept(&refs), "NO_REPLY\n");
        // Whitespace split off before the tag, or indenting the role line (C-gate review P2).
        assert_eq!(
            kept(&["NO_REPLY\nuser\n ", "<USER_REQUEST>\nhi"]),
            "NO_REPLY\n"
        );
        assert_eq!(
            kept(&["NO_REPLY\n ", " user\n", "<USER_REQUEST>"]),
            "NO_REPLY\n"
        );
    }

    #[test]
    fn takes_out_an_echo_and_keeps_the_text_around_it() {
        let text = format!("The PR is open.\n\n{ECHO}\nmodel\nSure, retrying the worker.");
        assert_eq!(
            kept(&[&text]),
            "The PR is open.\n\nSure, retrying the worker."
        );
        assert_eq!(kept(&["Done.\nuser:\n\n<user_query>\nhi"]), "Done.\n");
        // Text after a closed envelope is an answer (verifier finding on #6384), in any chunking.
        let after = "NO_REPLY\nuser\n<USER_REQUEST>hi</USER_REQUEST>\n정상 답변입니다.";
        assert_eq!(kept(&[after]), "NO_REPLY\n정상 답변입니다.");
        let chars: Vec<String> = after.chars().map(String::from).collect();
        let refs: Vec<&str> = chars.iter().map(String::as_str).collect();
        assert_eq!(kept(&refs), "NO_REPLY\n정상 답변입니다.");
    }

    #[test]
    fn keeps_answers_that_only_look_like_part_of_an_echo() {
        for answer in [
            "The user asked for a summary.",
            "user\nnames are case-sensitive",
            "Antigravity wraps a prompt in\n<USER_REQUEST> tags.",
            "\u{60}\u{60}\u{60}\nuser\n<USER_REQUEST>\nhi\n</USER_REQUEST>\n\u{60}\u{60}\u{60}\nThat is the template.",
            "user",
            "NO_REPLY\nuser\n",
            "usernames:\n- jun",
            "a\nus",
            "model\n<div>",
            "<USER_REQUEST> alone, no role line",
            // A longer outer fence keeps a shorter inner one as code (C-gate review P2).
            "\u{60}\u{60}\u{60}\u{60}\n\u{60}\u{60}\u{60}\nuser\n<USER_REQUEST>\n\u{60}\u{60}\u{60}\n\u{60}\u{60}\u{60}\u{60}\nDone.",
            "~~~\n\u{60}\u{60}\u{60}\nuser\n<USER_REQUEST>\n~~~\nDone.",
            "user\n<system-reminder>\nnot a user turn",
            "  indented\n    user list",
            // A tag with prose after it is no envelope (verifier finding on #6384).
            "user\n<USER_REQUEST> is the tag used for input.\nHere is the explanation.",
        ] {
            assert_eq!(kept(&[answer]), answer, "{answer:?}");
            let chars: Vec<String> = answer.chars().map(String::from).collect();
            let refs: Vec<&str> = chars.iter().map(String::as_str).collect();
            assert_eq!(kept(&refs), answer, "chunked {answer:?}");
        }
    }

    #[test]
    fn holds_only_what_may_still_become_an_echo() {
        let mut guard = EchoGuard::default();
        assert_eq!(guard.push("", "Hello "), "Hello ");
        assert_eq!(guard.push("Hello ", "world\nus"), "world\n");
        assert_eq!(guard.push("Hello world\n", "er"), "");
        assert_eq!(guard.push("Hello world\n", "\n"), "");
        assert_eq!(guard.push("Hello world\n", "Thanks"), "user\nThanks");
        assert_eq!(guard.flush(), "");
    }
}

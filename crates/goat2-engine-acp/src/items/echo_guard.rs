//! Cuts a leaked prompt-template turn out of an agent's assistant text (bug report 2026-12-18,
//! bot-host-noreply-harden).
//!
//! Antigravity's model sees each prompt wrapped in its own template (a `user` role line, then
//! `<USER_REQUEST>...</USER_REQUEST>` and `<ADDITIONAL_METADATA>...</ADDITIONAL_METADATA>`). Now and
//! then it ends its reply (`NO_REPLY`) and goes on writing that template for the next prompt in
//! the same generation; `agy acp` streams all of it as `agent_message_chunk`, so the projector put
//! the echoed prompt into the assistant item. GOAT never writes those tags: they are the agent's.
//!
//! [EchoGuard] watches one assistant segment's text line by line. A role line alone
//! ([ROLES]) whose next non-empty line opens one of [TAGS] starts an echo: from that role line on,
//! nothing more of the segment is kept (what follows an echoed prompt is the model answering its
//! own echo). Inside a code fence nothing is cut. While a line start may still become such an echo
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
/// The longest line start held back while it may still become a role or tag line.
const MAX_HELD_LINE: usize = 64;
/// How much of the current output line is kept to recognize a code fence.
const FENCE_PROBE: usize = 32;

#[derive(Debug, Default)]
pub(crate) struct EchoGuard {
    /// Text held back from a line start (a possible role line and what follows it).
    held: String,
    /// An echo started: the rest of the segment is dropped.
    dropping: bool,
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

/// Whether `line` opens one of [TAGS] (`<USER_REQUEST>`, `<user_query id="1">`).
fn tag_line(line: &str) -> bool {
    let Some(rest) = line.trim_start().strip_prefix('<') else {
        return false;
    };
    let Some(end) = rest.find(|c: char| c == '>' || c.is_whitespace()) else {
        return false;
    };
    TAGS.iter().any(|t| rest[..end].eq_ignore_ascii_case(t))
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

/// Whether an unfinished line may still become a tag line.
fn may_become_tag(partial: &str) -> bool {
    let p = partial.trim_start();
    p.len() <= MAX_HELD_LINE
        && (p.is_empty()
            || p.strip_prefix('<')
                .is_some_and(|name| name.is_empty() || prefix_of_any(name, &TAGS)))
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
        if self.dropping {
            return String::new();
        }
        let mut input = std::mem::take(&mut self.held);
        input.push_str(chunk);
        let mut out = String::new();
        // Held text always starts a line, and only when the kept text ends one.
        let mut at_line_start = kept.is_empty() || kept.ends_with('\n');
        let mut rest = input.as_str();
        // A role line seen at a line start, with the blank lines after it, not yet released.
        let mut pending_role: Option<String> = None;
        while !rest.is_empty() {
            let (line, complete) = match rest.find('\n') {
                Some(i) => (&rest[..=i], true),
                None => (rest, false),
            };
            rest = &rest[line.len()..];
            if !at_line_start || self.fence.is_some() {
                self.emit(&mut out, line, complete);
                at_line_start = complete;
                continue;
            }
            if let Some(role) = pending_role.as_mut() {
                if line.trim().is_empty() && complete {
                    role.push_str(line);
                    continue;
                }
                if tag_line(line) {
                    // The template's own shape: the echo starts at the role line.
                    self.dropping = true;
                    return out;
                }
                if !complete && may_become_tag(line) {
                    role.push_str(line);
                    self.held = pending_role.take().unwrap_or_default();
                    return out;
                }
                let role = pending_role.take().unwrap_or_default();
                self.emit(&mut out, &role, true);
            }
            if complete {
                if role_line(line) {
                    pending_role = Some(line.to_owned());
                    continue;
                }
                self.emit(&mut out, line, true);
                continue;
            }
            // An unfinished line at a line start.
            if may_become_role(line) {
                self.held = line.to_owned();
                return out;
            }
            self.emit(&mut out, line, false);
            at_line_start = false;
        }
        if let Some(role) = pending_role {
            self.held = role;
        }
        out
    }

    /// The segment closes: text still held back is part of the reply (it never became an echo).
    pub(crate) fn flush(&mut self) -> String {
        if self.dropping {
            return String::new();
        }
        std::mem::take(&mut self.held)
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
    fn cuts_an_echo_after_a_real_answer_and_drops_the_model_answering_it() {
        let text = format!("The PR is open.\n\n{ECHO}\nmodel\nSure, retrying the worker.");
        assert_eq!(kept(&[&text]), "The PR is open.\n\n");
        assert_eq!(kept(&["Done.\nuser:\n\n<user_query>\nhi"]), "Done.\n");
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

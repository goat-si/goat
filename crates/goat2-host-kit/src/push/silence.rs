//! Silent reply markers, triage decision parsing, and stream-hold helper for scheduled/bot runs.
//!
//! Whole-reply grammar:
//! - `is_silent_reply(text)` matches ONLY raw trimmed whole replies:
//!   - exact (ASCII case-insensitive): `nothing_to_do`, `[NOTHING_TO_DO]`, `NO_REPORT`, `NO_REPLY`
//!   - prefix `[SILENT]` followed by EOF or whitespace (marker plus optional reason is silent)
//!   - markers quoted inside code blocks or embedded in ordinary prose are never matched.
//! - `parse_triage_decision(text)` (for `ImportantUpdates` policy) detects standalone
//!   `<decision>NOTIFY</decision>` or `<decision>DONT_NOTIFY</decision>` outside fenced/inline
//!   code blocks, only when it is the entire reply or a standalone final non-empty line.

const SILENT_PREFIX: &str = "[SILENT]";
const EXACT_SILENT_MARKERS: [&str; 4] =
    ["nothing_to_do", "[NOTHING_TO_DO]", "NO_REPORT", "NO_REPLY"];
/// Upper bound on bytes held while checking whether a streamed reply starts with a silent marker.
pub const STREAM_HOLD_MAX_BYTES: usize = 32;
/// Upper bound on UTF-8 bytes held while an incomplete prefix could still become a bot no-reply
/// placeholder (`NO_REPLY`, `No response.`, `(응답 없음)`, etc.). Complete placeholders (including
/// `[SILENT] <reason>`) remain held past this limit.
pub const BOT_NO_REPLY_HOLD_MAX_BYTES: usize = 64;

/// Parsed explicit triage decision for `ImportantUpdates` runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TriageDecision {
    Notify,
    DontNotify,
}

/// Whether `text` is a silent marker reply (whole-reply match on trimmed raw text).
pub fn is_silent_reply(text: &str) -> bool {
    let trimmed = text.trim();
    if EXACT_SILENT_MARKERS
        .iter()
        .any(|marker| trimmed.eq_ignore_ascii_case(marker))
    {
        return true;
    }
    trimmed
        .strip_prefix(SILENT_PREFIX)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
}

/// Whole replies a model writes when it means to say nothing at all (Codex models told to "end
/// your turn silently with NO final message" write one instead of nothing), matched after the
/// wrapping in [NO_REPLY_WRAPPING] is dropped, `_`/`-` read as spaces, case ignored.
const NO_REPLY_PHRASES: [&str; 8] = [
    "no response",
    "no reply",
    "no final message",
    "no further response",
    "no response needed",
    "no reply needed",
    "응답 없음",
    "답변 없음",
];

/// Characters that may wrap a placeholder: brackets, emphasis, quotes and closing punctuation (never
/// backticks: a marker quoted as code is ordinary text, as in [is_silent_reply]).
const NO_REPLY_WRAPPING: &[char] = &[
    '(', ')', '[', ']', '<', '>', '*', '_', '"', '\'', '.', '!', '…', '-', '—', '–', '。',
];

/// Whether a bot's whole final message says nothing for the person: a silent marker
/// ([is_silent_reply]) or a placeholder such as "No response." or "(no reply)". Such a message is
/// never sent as the bot's reply. Only the whole reply matches: "No response from the server yet."
/// is an answer. The bot chat applies the same rule (`@goat2/client` `isBotNoReplyPlaceholder`).
pub fn is_no_reply_placeholder(text: &str) -> bool {
    if is_silent_reply(text) {
        return true;
    }
    let core = text
        .trim_matches(|c: char| c.is_whitespace() || NO_REPLY_WRAPPING.contains(&c))
        .replace(['_', '-'], " ")
        .to_lowercase();
    let core = core.split_whitespace().collect::<Vec<_>>().join(" ");
    NO_REPLY_PHRASES.contains(&core.as_str())
}

/// Parses a standalone `<decision>NOTIFY</decision>` or `<decision>DONT_NOTIFY</decision>` element
/// outside fenced markdown code blocks (` ``` ` / `~~~`) and inline backticks, matching only when
/// it is the final non-empty line outside code blocks.
pub fn parse_triage_decision(text: &str) -> Option<TriageDecision> {
    let mut in_fence: Option<char> = None;
    let mut last_non_empty: Option<&str> = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(fence) = in_fence {
            if trimmed.starts_with(if fence == '`' { "```" } else { "~~~" }) {
                in_fence = None;
            }
            continue;
        }
        if trimmed.starts_with("```") {
            in_fence = Some('`');
            continue;
        }
        if trimmed.starts_with("~~~") {
            in_fence = Some('~');
            continue;
        }
        if !trimmed.is_empty() {
            last_non_empty = Some(trimmed);
        }
    }
    let last = last_non_empty?;
    if last.eq_ignore_ascii_case("<decision>DONT_NOTIFY</decision>") {
        Some(TriageDecision::DontNotify)
    } else if last.eq_ignore_ascii_case("<decision>NOTIFY</decision>") {
        Some(TriageDecision::Notify)
    } else {
        None
    }
}

/// Whether a prefix could still become a valid silent reply once more characters arrive.
fn could_be_silent_prefix(buf: &str) -> bool {
    let trimmed = buf.trim_start();
    if trimmed.is_empty() {
        return true;
    }
    if trimmed.len() <= SILENT_PREFIX.len() {
        if SILENT_PREFIX
            .get(..trimmed.len())
            .is_some_and(|prefix| trimmed == prefix)
        {
            return true;
        }
    } else if trimmed
        .strip_prefix(SILENT_PREFIX)
        .is_some_and(|rest| rest.starts_with(char::is_whitespace))
    {
        return true;
    }
    EXACT_SILENT_MARKERS.iter().any(|marker| {
        if trimmed.len() <= marker.len() {
            marker
                .get(..trimmed.len())
                .is_some_and(|prefix| trimmed.eq_ignore_ascii_case(prefix))
        } else {
            let trimmed_all = trimmed.trim_end();
            trimmed_all.eq_ignore_ascii_case(marker)
        }
    })
}

/// Whether `buf` starts with `[SILENT]` followed by whitespace (confirmed silent for any suffix).
fn starts_with_confirmed_silent(buf: &str) -> bool {
    buf.trim_start()
        .strip_prefix(SILENT_PREFIX)
        .is_some_and(|rest| rest.starts_with(char::is_whitespace))
}

fn is_no_reply_non_sep_wrapping(c: char) -> bool {
    NO_REPLY_WRAPPING.contains(&c) && c != '_' && c != '-'
}

fn normalize_no_reply_core(text: &str) -> String {
    text.replace(['_', '-'], " ")
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn could_be_no_reply_phrase_prefix(buf: &str) -> bool {
    let rest =
        buf.trim_start_matches(|c: char| c.is_whitespace() || NO_REPLY_WRAPPING.contains(&c));
    if rest.is_empty() {
        return true;
    }
    if let Some(split_idx) = rest.find(is_no_reply_non_sep_wrapping) {
        let (body, tail) = rest.split_at(split_idx);
        if !tail
            .chars()
            .all(|c| c.is_whitespace() || NO_REPLY_WRAPPING.contains(&c))
        {
            return false;
        }
        let core = normalize_no_reply_core(body);
        return NO_REPLY_PHRASES.contains(&core.as_str());
    }
    let core_trimmed = normalize_no_reply_core(rest);
    if NO_REPLY_PHRASES.contains(&core_trimmed.as_str()) {
        return true;
    }
    let trailing_sep = rest
        .chars()
        .next_back()
        .is_some_and(|c| c.is_whitespace() || c == '_' || c == '-');
    let normalized = if trailing_sep {
        format!("{core_trimmed} ")
    } else {
        core_trimmed
    };
    NO_REPLY_PHRASES
        .iter()
        .any(|phrase| phrase.starts_with(&normalized))
}

/// Whether a streaming bot reply prefix could still become a whole-reply no-reply placeholder
/// ([is_no_reply_placeholder]). Complete placeholders remain held regardless of length; strict
/// incomplete prefixes are bounded by [BOT_NO_REPLY_HOLD_MAX_BYTES].
/// Client twin: `@goat2/client` `couldBeBotNoReplyPlaceholderPrefix`.
pub fn could_be_no_reply_placeholder_prefix(buf: &str) -> bool {
    if is_no_reply_placeholder(buf) {
        return true;
    }
    if buf.len() > BOT_NO_REPLY_HOLD_MAX_BYTES {
        return false;
    }
    could_be_silent_prefix(buf) || could_be_no_reply_phrase_prefix(buf)
}

/// Holds the opening prefix of a streamed bot reply while it still matches any no-reply
/// placeholder prefix ([could_be_no_reply_placeholder_prefix]), releasing immediately on
/// divergence with zero data loss and suppressing confirmed placeholders on completion.
#[derive(Debug, Default)]
pub struct BotNoReplyStreamHold {
    buffer: String,
    passed_through: bool,
    confirmed_silent: bool,
}

impl BotNoReplyStreamHold {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_holding(&self) -> bool {
        !self.passed_through
    }

    pub fn push(&mut self, chunk: &str) -> StreamHoldAction {
        if self.passed_through {
            return StreamHoldAction::Emit(chunk.to_owned());
        }
        if self.confirmed_silent {
            return StreamHoldAction::Holding;
        }
        self.buffer.push_str(chunk);
        if starts_with_confirmed_silent(&self.buffer) {
            self.confirmed_silent = true;
            self.buffer.clear();
            return StreamHoldAction::Holding;
        }
        if could_be_no_reply_placeholder_prefix(&self.buffer) {
            return StreamHoldAction::Holding;
        }
        self.passed_through = true;
        StreamHoldAction::Emit(std::mem::take(&mut self.buffer))
    }

    /// Finalizes the stream: returns `None` when the complete reply is a no-reply placeholder
    /// (suppressed), `Some("")` when already passed through, or `Some(remaining)` when a genuine
    /// short reply (e.g. `"No"`) must still be flushed.
    pub fn finish(mut self) -> Option<String> {
        if self.confirmed_silent {
            return None;
        }
        if self.passed_through {
            return Some(String::new());
        }
        if is_no_reply_placeholder(&self.buffer) {
            None
        } else {
            Some(std::mem::take(&mut self.buffer))
        }
    }
}

/// State of a [`SilenceMarkerStreamHold`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamHoldAction {
    /// Still holding buffered prefix; do not emit to chat yet.
    Holding,
    /// Prefix diverged from every silent marker; emit the buffered + new text immediately.
    Emit(String),
}

/// Holds the opening prefix of a streamed scheduled-run reply while it still matches a silent
/// marker, releasing immediately on any non-matching character and deciding on completion.
#[derive(Debug, Default)]
pub struct SilenceMarkerStreamHold {
    buffer: String,
    passed_through: bool,
}

impl SilenceMarkerStreamHold {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, chunk: &str) -> StreamHoldAction {
        if self.passed_through {
            return StreamHoldAction::Emit(chunk.to_owned());
        }
        self.buffer.push_str(chunk);
        if could_be_silent_prefix(&self.buffer)
            && (self.buffer.len() <= STREAM_HOLD_MAX_BYTES
                || self.buffer.trim_start().starts_with(SILENT_PREFIX))
        {
            return StreamHoldAction::Holding;
        }
        self.passed_through = true;
        StreamHoldAction::Emit(std::mem::take(&mut self.buffer))
    }

    /// Finalizes the stream: returns `None` when the complete reply is silent (suppressed),
    /// or `Some(remaining)` when buffered text must still be emitted.
    pub fn finish(mut self) -> Option<String> {
        if self.passed_through {
            return Some(String::new());
        }
        if is_silent_reply(&self.buffer) {
            None
        } else {
            Some(std::mem::take(&mut self.buffer))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silent_reply_matches_exact_markers_and_silent_prefix_only() {
        assert!(is_silent_reply("[SILENT]"));
        assert!(is_silent_reply("  [SILENT] no changes today  "));
        assert!(is_silent_reply("[SILENT]\nno changes"));
        assert!(is_silent_reply("nothing_to_do"));
        assert!(is_silent_reply("[NOTHING_TO_DO]"));
        assert!(is_silent_reply("NO_REPORT"));
        assert!(is_silent_reply("no_reply"));

        // Prose and code blocks quoting markers are NEVER suppressed.
        assert!(!is_silent_reply("```\nNO_REPLY\n```"));
        assert!(!is_silent_reply("`NO_REPORT`"));
        assert!(!is_silent_reply(
            "I checked and will not send NO_REPLY here."
        ));
        assert!(!is_silent_reply("Status: [SILENT]"));
        assert!(!is_silent_reply("[SILENT]ly done"));
    }

    #[test]
    fn triage_decision_ignores_code_blocks_and_matches_standalone_final_line() {
        assert_eq!(
            parse_triage_decision("<decision>DONT_NOTIFY</decision>"),
            Some(TriageDecision::DontNotify)
        );
        assert_eq!(
            parse_triage_decision("Summary line.\n<decision>NOTIFY</decision>\n"),
            Some(TriageDecision::Notify)
        );
        assert_eq!(
            parse_triage_decision("```xml\n<decision>DONT_NOTIFY</decision>\n```"),
            None
        );
        assert_eq!(
            parse_triage_decision("Mentioned `<decision>DONT_NOTIFY</decision>` in prose"),
            None
        );
    }

    #[test]
    fn stream_hold_suppresses_complete_silent_and_releases_on_divergence() {
        let mut hold = SilenceMarkerStreamHold::new();
        assert_eq!(hold.push("NO_"), StreamHoldAction::Holding);
        assert_eq!(hold.push("REPLY"), StreamHoldAction::Holding);
        assert_eq!(hold.finish(), None);

        let mut prose = SilenceMarkerStreamHold::new();
        assert_eq!(prose.push("NO_"), StreamHoldAction::Holding);
        assert_eq!(
            prose.push("actually real reply"),
            StreamHoldAction::Emit("NO_actually real reply".into())
        );
        assert_eq!(prose.push("!"), StreamHoldAction::Emit("!".into()));
        assert_eq!(prose.finish(), Some(String::new()));
    }

    #[test]
    fn no_reply_placeholders_match_whole_replies_only() {
        for placeholder in [
            "NO_REPLY",
            "No response.",
            "(no response)",
            "*No reply.*",
            "[no_response]",
            "No final message.",
            "  no-reply  ",
            "[SILENT]",
            "nothing_to_do",
            "(응답 없음)",
        ] {
            assert!(is_no_reply_placeholder(placeholder), "{placeholder:?}");
        }
        for answer in [
            "",
            "No response from the staging server yet.",
            "No.",
            "None.",
            "I sent no reply because the thread was closed.",
            "```\nNO_REPLY\n```",
        ] {
            assert!(!is_no_reply_placeholder(answer), "{answer:?}");
        }
    }

    #[test]
    fn bot_no_reply_prefix_matches_shared_rust_ts_parity_vectors() {
        let long_silent = format!("[SILENT] {}", "x".repeat(120));
        let utf8_63 = format!("{}응", " ".repeat(60));
        let utf8_66 = format!("{}응", " ".repeat(63));
        let spaces_64 = " ".repeat(BOT_NO_REPLY_HOLD_MAX_BYTES);
        let spaces_65 = " ".repeat(BOT_NO_REPLY_HOLD_MAX_BYTES + 1);
        let cases: [(&str, bool); 66] = [
            ("", true),
            (" ", true),
            ("\n  \t", true),
            ("N", true),
            ("NO", true),
            ("NO_", true),
            ("NO_REP", true),
            ("NO_REPLY", true),
            ("  \nNO_REPLY  ", true),
            ("no_reply", true),
            ("no-reply", true),
            ("**NO_REPLY**", true),
            ("(NO_REPLY)", true),
            ("NO_REPLY.", true),
            ("No", true),
            ("No ", true),
            ("No_", true),
            ("No-", true),
            ("No response", true),
            ("No response.", true),
            ("(no response)", true),
            ("[no_response]", true),
            ("*No reply.*", true),
            ("No final message.", true),
            ("no further response", true),
            ("no reply needed", true),
            ("no response needed", true),
            ("No reply  ", true),
            ("응", true),
            ("응답", true),
            ("응답 ", true),
            ("(응답 없음)", true),
            ("답변 없음.", true),
            ("[", true),
            ("[SIL", true),
            ("[SILENT]", true),
            ("[SILENT] no changes today", true),
            (long_silent.as_str(), true),
            ("nothing_to", true),
            ("nothing_to_do", true),
            ("[NOTHING_TO_DO]", true),
            ("NO_REPORT", true),
            ("(", true),
            ("**", true),
            (utf8_63.as_str(), true),
            (utf8_66.as_str(), false),
            (spaces_64.as_str(), true),
            (spaces_65.as_str(), false),
            ("No.", false),
            ("No!", false),
            ("No. ", false),
            ("Noted", false),
            ("Now", false),
            ("NO_PROBLEM", false),
            ("NO_REPLY: actually here is the answer", false),
            ("NO_REPLY actually", false),
            ("No response. More", false),
            ("No response from the staging server yet.", false),
            ("```\nNO_REPLY\n```", false),
            ("`NO_REPLY`", false),
            ("Status: [SILENT]", false),
            ("[SILENT]ly done", false),
            ("[silent]", false),
            ("(NO_REPORT)", false),
            ("응답이 왔어요", false),
            ("답변 드릴게요", false),
        ];
        for (input, expected) in cases {
            assert_eq!(
                could_be_no_reply_placeholder_prefix(input),
                expected,
                "parity mismatch for {input:?}"
            );
        }
    }

    #[test]
    fn bot_no_reply_stream_hold_handles_chunks_divergence_short_replies_and_long_silent() {
        let mut hold = BotNoReplyStreamHold::new();
        assert_eq!(hold.push("  \nNO"), StreamHoldAction::Holding);
        assert_eq!(hold.push("_REP"), StreamHoldAction::Holding);
        assert_eq!(hold.push("LY  "), StreamHoldAction::Holding);
        assert!(hold.is_holding());
        assert_eq!(hold.finish(), None);

        let mut diverged = BotNoReplyStreamHold::new();
        assert_eq!(diverged.push("NO_REPLY"), StreamHoldAction::Holding);
        assert_eq!(
            diverged.push(": actually"),
            StreamHoldAction::Emit("NO_REPLY: actually".into())
        );
        assert!(!diverged.is_holding());
        assert_eq!(diverged.push("!"), StreamHoldAction::Emit("!".into()));
        assert_eq!(diverged.finish(), Some(String::new()));

        let mut short_real = BotNoReplyStreamHold::new();
        assert_eq!(short_real.push("No"), StreamHoldAction::Holding);
        assert_eq!(short_real.finish(), Some("No".into()));

        let mut long_silent = BotNoReplyStreamHold::new();
        assert_eq!(long_silent.push("[SIL"), StreamHoldAction::Holding);
        assert_eq!(long_silent.push("ENT] "), StreamHoldAction::Holding);
        assert!(long_silent.confirmed_silent);
        assert!(long_silent.buffer.is_empty());
        assert_eq!(
            long_silent.push(&"reason ".repeat(100)),
            StreamHoldAction::Holding
        );
        assert!(long_silent.buffer.is_empty());
        assert_eq!(long_silent.finish(), None);
    }
}

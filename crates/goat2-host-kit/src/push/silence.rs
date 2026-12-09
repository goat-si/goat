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
}

// Parity-Pair: packages/goat2-client/src/botNotifyDedup.ts
//! Canonical feed projection helpers shared across mobile surfaces.
//!
//! Includes `is_no_reply_suppressed`, `could_be_no_reply_suppressed_prefix`,
//! `resolve_latest_read_user_row_id`, and `join_assistant_turn_segments`.

use crate::internal_delivery::turn_echo::{TurnEcho, classify_turn_echo, first_unit_and_rest};
use serde::{Deserialize, Serialize};

/// Upper bound on UTF-8 bytes held while an incomplete streaming prefix could still become a
/// no-reply placeholder (`packages/goat2-client/src/botNotifyDedup.ts`).
pub const BOT_NO_REPLY_HOLD_MAX_BYTES: usize = 64;

const HEARTBEAT: &str = "HEARTBEAT_OK";
const SILENT_PREFIX: &str = "[SILENT]";
const EXACT_SILENT_MARKERS: [&str; 4] =
    ["nothing_to_do", "[NOTHING_TO_DO]", "NO_REPORT", "NO_REPLY"];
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
const NO_REPLY_WRAPPING: &[char] = &[
    '(', ')', '[', ']', '<', '>', '*', '_', '`', '~', '"', '\'', '.', '!', '…', '-', '—', '–', '。',
];
const MARKER_QUOTES: &[char] = &['"', '\'', '*', '~', '_', '>', '`', '“', '”', '‘', '’'];
const MARKER_CLOSING: &[char] = &['.', '!', '。', '…'];
const QUOTED_MARKER_MAX_CHARS: usize = 128;
fn is_silent_marker_text(text: &str) -> bool {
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

fn is_exact_silent_marker(text: &str) -> bool {
    text == SILENT_PREFIX
        || text.eq_ignore_ascii_case(HEARTBEAT)
        || EXACT_SILENT_MARKERS
            .iter()
            .any(|marker| text.eq_ignore_ascii_case(marker))
}

fn unwrap_whole_code_marker(trimmed: &str) -> &str {
    if trimmed.len() >= 6 && (trimmed.starts_with("```") || trimmed.starts_with("~~~")) {
        let Some(&ch) = trimmed.as_bytes().first() else {
            return trimmed;
        };
        let open = trimmed.bytes().take_while(|c| *c == ch).count();
        let Some(nl) = trimmed
            .get(open..)
            .and_then(|s| s.find('\n'))
            .map(|i| i + open)
        else {
            return trimmed;
        };
        let info = trimmed.get(open..nl).unwrap_or("").trim();
        if !info.is_empty() && info.contains(|c: char| c.is_whitespace() || c == '`') {
            return trimmed;
        }
        let mut pos = nl + 1;
        while pos < trimmed.len() {
            let line_end = trimmed
                .get(pos..)
                .and_then(|s| s.find('\n'))
                .map_or(trimmed.len(), |i| i + pos);
            let line = trimmed.get(pos..line_end).unwrap_or("").trim();
            let close = line.bytes().take_while(|c| *c == ch).count();
            if close >= open && close == line.len() {
                let trailing = trimmed.get(line_end + 1..).unwrap_or("").trim();
                if !trailing.is_empty() {
                    return trimmed;
                }
                return trimmed.get(nl + 1..pos).unwrap_or("").trim();
            }
            pos = line_end + 1;
        }
        return trimmed;
    }
    if trimmed.len() >= 2
        && trimmed.starts_with('`')
        && trimmed.ends_with('`')
        && !trimmed.starts_with("``")
    {
        let inner = trimmed.get(1..trimmed.len() - 1).unwrap_or("");
        if !inner.contains(['`', '\n']) {
            return inner.trim();
        }
    }
    trimmed
}

fn unquote_marker(text: &str) -> &str {
    if text.chars().nth(QUOTED_MARKER_MAX_CHARS).is_some() {
        return text;
    }
    let quoted = |c: char| c.is_whitespace() || MARKER_QUOTES.contains(&c);
    text.trim_matches(quoted)
        .trim_end_matches(|c: char| c.is_whitespace() || MARKER_CLOSING.contains(&c))
        .trim_matches(quoted)
}

fn normalize_no_reply_core(text: &str) -> String {
    text.replace(['_', '-'], " ")
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Keep the bot-only additions out of generic coding-thread messages.
pub(crate) fn is_bot_only_control(text: &str) -> bool {
    let plain = goat2_contracts::inline_marks::strip_inline_marks(text);
    if matches!(plain, std::borrow::Cow::Owned(_)) && is_whole_placeholder(&plain) {
        return true;
    }
    let inner = unwrap_whole_code_marker(text.trim());
    let bare = inner.trim_matches(|c: char| {
        c.is_whitespace() || NO_REPLY_WRAPPING.contains(&c) || MARKER_QUOTES.contains(&c)
    });
    bare.eq_ignore_ascii_case(HEARTBEAT)
        || (inner.contains(['`', '~', '*'])
            && is_exact_silent_marker(bare)
            && !is_exact_silent_marker(unquote_marker(inner)))
}

fn is_whole_placeholder(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return false;
    }
    let inner = unwrap_whole_code_marker(trimmed);
    if inner.is_empty() {
        return false;
    }
    if is_silent_marker_text(inner) {
        return true;
    }
    let unquoted = unquote_marker(inner);
    if unquoted.len() != inner.len() && is_exact_silent_marker(unquoted) {
        return true;
    }
    let bare = inner.trim_matches(|c: char| c.is_whitespace() || NO_REPLY_WRAPPING.contains(&c));
    // Markdown can be nested under a list or parentheses. Keep plain "(NO_REPORT)" literal.
    bare.eq_ignore_ascii_case(HEARTBEAT)
        || (inner.contains(['`', '~', '*']) && is_exact_silent_marker(bare))
        || NO_REPLY_PHRASES.contains(&normalize_no_reply_core(bare).as_str())
}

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
            trimmed.trim_end().eq_ignore_ascii_case(marker)
        }
    })
}

fn is_no_reply_non_sep_wrapping(c: char) -> bool {
    NO_REPLY_WRAPPING.contains(&c) && c != '_' && c != '-'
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
    if could_be_silent_prefix(rest)
        || HEARTBEAT
            .get(..rest.len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(rest))
    {
        return true;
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

fn could_be_code_wrapped_prefix(text: &str) -> bool {
    let trimmed = text.trim_start();
    if !trimmed.starts_with('`') && !trimmed.starts_with('~') {
        return false;
    }
    if trimmed.starts_with('`') && !trimmed.starts_with("``") {
        let rest = trimmed.get(1..).unwrap_or("");
        if let Some(close) = rest.find('`') {
            if !rest.get(close + 1..).unwrap_or("").trim().is_empty() {
                return false;
            }
            return is_whole_placeholder(rest.get(..close).unwrap_or(""));
        }
        if rest.contains('\n') {
            return false;
        }
        return could_be_silent_prefix(rest) || could_be_no_reply_phrase_prefix(rest);
    }
    let Some(&ch) = trimmed.as_bytes().first() else {
        return false;
    };
    let open = trimmed.bytes().take_while(|c| *c == ch).count();
    if open < 3 {
        return open == trimmed.len();
    }
    let odd_info = |info: &str| info.contains(|c: char| c.is_whitespace() || c == '`');
    let Some(nl) = trimmed
        .get(open..)
        .and_then(|s| s.find('\n'))
        .map(|i| i + open)
    else {
        let info = trimmed.get(open..).unwrap_or("").trim();
        return info.is_empty() || (!odd_info(info) && info.len() <= 16);
    };
    let info = trimmed.get(open..nl).unwrap_or("").trim();
    if !info.is_empty() && odd_info(info) {
        return false;
    }
    let body = trimmed.get(nl + 1..).unwrap_or("").trim_start();
    if body.is_empty() {
        return true;
    }
    let Some(inner_nl) = body.find('\n') else {
        return could_be_silent_prefix(body) || could_be_no_reply_phrase_prefix(body);
    };
    // Inside code a directive is text a person asked to see.
    if !is_whole_placeholder(body.get(..inner_nl).unwrap_or("")) {
        return false;
    }
    let after = body.get(inner_nl + 1..).unwrap_or("").trim();
    after.is_empty() || after.bytes().all(|c| c == ch)
}

fn could_be_quoted_marker_prefix(text: &str) -> bool {
    let trimmed = text.trim_start();
    if !trimmed.starts_with(MARKER_QUOTES) {
        return false;
    }
    let inner = trimmed
        .trim_start_matches(|c: char| c.is_whitespace() || MARKER_QUOTES.contains(&c))
        .trim_end_matches(|c: char| {
            c.is_whitespace() || MARKER_QUOTES.contains(&c) || MARKER_CLOSING.contains(&c)
        });
    inner.is_empty()
        || ((could_be_silent_prefix(inner)
            || HEARTBEAT
                .get(..inner.len())
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case(inner)))
            && inner.strip_prefix(SILENT_PREFIX).is_none_or(str::is_empty))
}

fn could_be_marker_then_echo_prefix(buf: &str) -> bool {
    first_unit_and_rest(buf)
        .filter(|(first, _)| is_whole_placeholder(first))
        .is_some_and(|(_, rest)| {
            matches!(
                classify_turn_echo(rest, true),
                TurnEcho::Pending | TurnEcho::Internal
            )
        })
}

/// Returns true when a completed bot/assistant message is a silent/no-reply placeholder
/// (`NO_REPLY`, `[SILENT]`, `nothing_to_do`, `No response.`, `(응답 없음)`, code-wrapped/quoted
/// variants, or a marker line followed only by a leaked turn echo).
///
/// Matches `packages/goat2-client/src/botNotifyDedup.ts` (`isBotNoReplyPlaceholder`) and
/// `crates/goat2-thread-store/src/fold/silence.rs` (`is_no_reply_placeholder`).
pub fn is_no_reply_suppressed(text: &str) -> bool {
    let cleaned = goat2_contracts::leaf_directives::strip_leaf_directives(text, false);
    // A separate, directive-only item cannot stand in for the preceding answer.
    if cleaned.trim().is_empty() && !text.trim().is_empty() {
        return true;
    }
    let displayed = goat2_contracts::inline_marks::strip_inline_marks(&cleaned);
    let text = displayed.as_ref();
    is_whole_placeholder(text)
        || first_unit_and_rest(text).is_some_and(|(first, rest)| {
            is_whole_placeholder(first) && classify_turn_echo(rest, false) == TurnEcho::Internal
        })
}

/// Returns true when a streaming reply prefix could still complete as a suppressed no-reply marker.
///
/// Matches `packages/goat2-client/src/botNotifyDedup.ts` (`couldBeBotNoReplyPlaceholderPrefix`).
pub fn could_be_no_reply_suppressed_prefix(text: &str) -> bool {
    let cleaned = goat2_contracts::leaf_directives::strip_leaf_directives(text, true);
    let displayed = goat2_contracts::inline_marks::strip_inline_marks_streaming(&cleaned);
    let text = displayed.as_ref();
    if is_no_reply_suppressed(text) || could_be_marker_then_echo_prefix(text) {
        return true;
    }
    if text.len() > BOT_NO_REPLY_HOLD_MAX_BYTES {
        return false;
    }
    could_be_silent_prefix(text)
        || could_be_no_reply_phrase_prefix(text)
        || could_be_code_wrapped_prefix(text)
        || could_be_quoted_marker_prefix(text)
}

/// Delivery state of a user message row in a bot or thread feed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FeedRowDeliveryState {
    Queued,
    Sending,
    Sent,
    Delivered,
    Read,
    Failed,
}

/// Minimal row input for [resolve_latest_read_user_row_id].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedReadReceiptRow {
    pub id: String,
    pub is_user: bool,
    pub delivery: FeedRowDeliveryState,
}

/// Returns the row ID of the latest user message in `rows` whose delivery state is `Read`.
///
/// Ignores non-user rows, unread/pending/failed user rows, and blank row IDs so that at most one
/// user bubble displays the quiet "Read" receipt and newer queued sends do not erase the receipt
/// on the previous read message.
pub fn resolve_latest_read_user_row_id(rows: &[FeedReadReceiptRow]) -> Option<String> {
    rows.iter()
        .rev()
        .find(|row| {
            row.is_user && row.delivery == FeedRowDeliveryState::Read && !row.id.trim().is_empty()
        })
        .map(|row| row.id.clone())
}

/// Joins visible assistant turn segments with `\n\n`, trimming outer whitespace and omitting blank
/// or suppressed no-reply segments (`NO_REPLY`, `[SILENT]`, etc.).
///
/// Matches RN `IsolatedFeedEntry.tsx` (`deriveMobileTurnCopyTextByTerminalId`).
pub fn join_assistant_turn_segments(segments: &[String]) -> String {
    let mut out = String::new();
    for segment in segments {
        let trimmed = segment.trim();
        if trimmed.is_empty() || (is_no_reply_suppressed(trimmed) && !is_bot_only_control(trimmed))
        {
            continue;
        }
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(trimmed);
    }
    out
}

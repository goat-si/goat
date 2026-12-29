// Parity-Pair: packages/goat2-client/src/botNotifyDedup.ts
//! Canonical feed projection helpers shared across mobile surfaces.
//!
//! Includes `is_no_reply_suppressed`, `could_be_no_reply_suppressed_prefix`,
//! `resolve_latest_read_user_row_id`, and `join_assistant_turn_segments`.

use crate::internal_delivery::turn_echo::{TurnEcho, classify_turn_echo, first_unit_and_rest};
pub use goat2_contracts::silence::BOT_NO_REPLY_HOLD_MAX_BYTES;
use goat2_contracts::silence::{
    HEARTBEAT, MARKER_QUOTES, NO_REPLY_WRAPPING, could_be_placeholder_short_prefix,
    is_exact_silent_marker, is_whole_placeholder, unquote_marker, unwrap_whole_code_marker,
};
use serde::{Deserialize, Serialize};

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
    is_no_reply_suppressed(text)
        || could_be_marker_then_echo_prefix(text)
        || could_be_placeholder_short_prefix(text)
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

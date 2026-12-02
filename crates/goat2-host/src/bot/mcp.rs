//! The bot's own MCP paths: its notes (PRD part2/bot.md 6, injection.md).
//!
//! Lifted from GOAT v1 (goat origin/dev 916b5ccc1b2) `agentSurface/entries/channel.ts`
//! `channel.notes_change` (save a note a person's message asked for; a correction replaces an
//! earlier note) and `channels/channelBotNotesRecall.ts` (what a read shows). Adapted: GOAT 2
//! names the paths `bot.notes_read` / `bot.notes_change` (no channels in Part 2); a retry with
//! the same clientRequestId saves nothing twice (v1 keys a note by its input id).

use serde_json::json;
use std::sync::Mutex;

use super::notes::{self, Saved};
use super::registry::bot_of_thread;
use crate::api::{
    BotNotesChangeArgs, BotNotesReadArgs, Caller, ErrorCode, SurfaceError, SurfaceResult,
};
use crate::core::Host;
use crate::memory::BotNotesError;

/// One writer at a time per process for notes files. Writes run synchronously while it is held
/// (no await in between), so a cancelled request can never leave a write going on after it
/// released this lock or its run fence.
pub(crate) static NOTES_LOCK: Mutex<()> = Mutex::new(());

fn not_a_bot() -> SurfaceResult {
    SurfaceResult::err(
        ErrorCode::PermissionDenied,
        "not_a_bot",
        "only a bot's own session reads and changes its notes",
        false,
    )
}

pub(crate) async fn notes_read(
    host: &Host,
    caller: &Caller,
    args: BotNotesReadArgs,
) -> SurfaceResult {
    let Some(bot) = bot_of_thread(host, &caller.thread_id) else {
        return not_a_bot();
    };
    let query = args.query.unwrap_or_default();
    match host
        .inner
        .memory
        .snapshot_bot_notes_unified(bot.bot_id.as_str().to_owned(), query)
        .await
    {
        Ok(snap) => SurfaceResult::ok(json!({
            "notes": snap.section(),
            "standing": snap.standing,
            "matched": snap.matched,
            "revision": snap.revision,
            "rule": notes::NOTES_REPLACED_RULE,
        })),
        Err(BotNotesError::InvalidBotId { .. } | BotNotesError::SymlinkRefused { .. }) => {
            SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "invalid_request",
                "bot notes path is invalid",
                false,
            )
        }
        Err(e) => SurfaceResult::err(
            ErrorCode::Unavailable,
            "notes_unreadable",
            e.to_string(),
            true,
        ),
    }
}

pub(crate) async fn notes_change(
    host: &Host,
    caller: &Caller,
    args: BotNotesChangeArgs,
) -> SurfaceResult {
    let Some(bot) = bot_of_thread(host, &caller.thread_id) else {
        return not_a_bot();
    };
    if bot.archived_at.is_some() {
        return SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "not_allowed",
            "this bot is archived; restore it before changing its notes",
            false,
        );
    }
    let day = crate::util::now_rfc3339();
    // Every saved note names the call that asked (v1 "(asked in <input id>)"): a retry with the
    // same clientRequestId saves nothing twice, and a correction marker only counts after a
    // source, so a call without a key gets a fresh one.
    let source = Some(match args.client_request_id.as_deref() {
        Some(k) => crate::util::stable_id(&[caller.thread_id.as_str(), "bot.notes_change", k]),
        None => crate::util::new_id("note"),
    });
    match host
        .inner
        .memory
        .append_bot_note_unified(
            bot.bot_id.as_str().to_owned(),
            args.note,
            day,
            source,
            args.replaces,
        )
        .await
    {
        Ok(Saved::Wrote { line, correction }) => SurfaceResult::ok(json!({
            "saved": true,
            "line": line,
            "correction": correction,
            "next": "Saved. It is in your notes from your next session on.",
        })),
        Ok(Saved::Unchanged { reason, alike }) => SurfaceResult::ok(json!({
            "saved": false,
            "reason": reason,
            "alike": alike,
        })),
        Err(BotNotesError::SecretRefused { rules }) => SurfaceResult::Error {
            error: SurfaceError {
                code: ErrorCode::InvalidRequest,
                reason: "memory_secret_refused".to_owned(),
                message: "Bot note write refused because content appears to contain a secret."
                    .to_owned(),
                retryable: false,
                details: Some(json!({ "rules": rules })),
            },
        },
        Err(BotNotesError::InvalidBotId { .. } | BotNotesError::SymlinkRefused { .. }) => {
            SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "invalid_request",
                "bot notes path is invalid",
                false,
            )
        }
        Err(e) => SurfaceResult::err(
            ErrorCode::Unavailable,
            "notes_unwritable",
            e.to_string(),
            true,
        ),
    }
}

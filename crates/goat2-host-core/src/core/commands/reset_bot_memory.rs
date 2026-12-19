//! Host command handlers for `clear_session` and `reset_bot_memory`.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

use goat2_contracts::{BotId, CommandValue, SessionClearReason, ThreadId};

use super::{CommandReply, Host, Msg, Refused, ask, command_error};
use crate::api::Reason;

type BotResetLockMap = HashMap<(std::path::PathBuf, String), Arc<tokio::sync::Mutex<()>>>;

/// Per-`(data_dir, bot_id)` async serialization lock so overlapping `reset_bot_memory` calls for
/// the same bot never interleave their fence, withdrawal, wipe, and epoch-bound completion phases.
fn bot_reset_lock(host: &Host, bot_id: &BotId) -> Arc<tokio::sync::Mutex<()>> {
    static LOCKS: LazyLock<Mutex<BotResetLockMap>> = LazyLock::new(|| Mutex::new(HashMap::new()));
    let key = (host.options().data_dir.clone(), bot_id.as_str().to_owned());
    let mut map = LOCKS.lock().expect("bot_reset_locks");
    map.entry(key)
        .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
        .clone()
}

/// Execute `clear_session` on a thread or bot conversation.
pub(super) async fn clear_session(
    host: &Host,
    thread_id: &ThreadId,
    reason: Option<SessionClearReason>,
) -> Result<CommandValue, Refused> {
    let default_reason = match host.store().card(thread_id) {
        Some(card) if card.kind == goat2_contracts::ThreadKind::Bot => {
            SessionClearReason::BotSessionReset
        }
        Some(_) => SessionClearReason::UserClear,
        None => {
            return Err(Refused::from(command_error(
                Reason::ThreadNotFound,
                "thread not found",
            )));
        }
    };
    let effective_reason = reason.unwrap_or(default_reason);
    let result = ask(host, thread_id, |reply| Msg::ClearSession {
        reason: effective_reason,
        reply,
    })
    .await?;
    Ok(CommandValue {
        thread_id: Some(result.thread_id.clone()),
        session_cleared: Some(result),
        ..CommandValue::default()
    })
}

/// Execute the durable wipe phases (memory store wipe, legacy notes cleanup, cached brief cleanup,
/// and clearing the durable `in_progress` fence bound to `expected_epoch`) for `bot_id`. Shared by
/// live `reset_bot_memory` and host startup crash recovery (`recover_in_progress_bot_resets`).
///
/// `lift_on_refusal` (the live command only): a memory store that refused with no pending reset
/// journal changed nothing, so this reset's fence is lifted. Startup recovery never lifts it:
/// `MemoryStore::open` may already have replayed a partial wipe and removed its journal, so a
/// missing journal there does not prove memory is unchanged.
async fn complete_bot_memory_wipe(
    host: &Host,
    bot_id: &BotId,
    bot: Option<&goat2_contracts::BotProfile>,
    expected_epoch: u64,
    lift_on_refusal: bool,
) -> Result<goat2_contracts::BotMemoryResetResult, String> {
    // Crash-atomic durable memory wipe (protected by `.goat/pending-bot-resets/` journal).
    let memory = host.inner.secrets.memory();
    let result = match memory.reset_bot_memory(bot_id.as_str().to_owned()).await {
        Ok(result) => result,
        Err(err) => {
            // No journal: the memory store refused before changing anything (an ambiguous
            // conflict, a symlink, an I/O error in its preflight). Lift this reset's fence, or the
            // bot stays fenced for good: every start is refused and startup recovery repeats the
            // same refused wipe. With a journal the wipe may be half done: the fence stays up and
            // recovery completes it.
            if !lift_on_refusal
                || goat2_memory::bot_reset::bot_reset_journal_pending(
                    memory.memory_root(),
                    bot_id.as_str(),
                )
            {
                return Err(err.to_string());
            }
            goat2_host_ports::core::bot_reset_fence::abort_reset(
                &host.options().data_dir,
                bot_id.as_str(),
                expected_epoch,
            )
            .map_err(|abort_err| format!("{err}; lifting the reset fence failed: {abort_err}"))?;
            return Err(format!("{err} (bot memory was not changed)"));
        }
    };

    // Clean any legacy pre-v2 bot notes file `<dataDir>/bots/<botId>/MEMORY.md` if present.
    let legacy_notes = host
        .options()
        .data_dir
        .join("bots")
        .join(bot_id.as_str())
        .join("MEMORY.md");
    if legacy_notes.exists() {
        std::fs::remove_file(&legacy_notes)
            .map_err(|err| format!("remove legacy bot notes: {err}"))?;
    }

    // Forget the cached session brief records for the bot's main session thread and every chat tab
    // so the next turn builds a fresh brief without any previously delivered bot memory.
    if let Some(bot) = bot {
        let _ = crate::bot::brief::forget_record(host, bot);
        for tab in &bot.chat_tabs {
            let mut tab_profile = bot.clone();
            tab_profile.session_thread_id = tab.thread_id.clone();
            let _ = crate::bot::brief::forget_record(host, &tab_profile);
        }
    }

    // Mark reset complete ONLY for `expected_epoch`, keeping durable invalidated_refs & reset_epoch intact.
    goat2_host_ports::core::bot_reset_fence::finish_reset(
        &host.options().data_dir,
        bot_id.as_str(),
        expected_epoch,
    )
    .map_err(|err| err.to_string())?;

    Ok(result)
}

/// Host startup recovery: finishes any `reset_bot_memory` that crashed after `begin_reset`
/// (`in_progress == true`) across memory store, legacy notes, cached brief records, and epoch-bound
/// fence completion before queued runs resume.
pub(crate) async fn recover_in_progress_bot_resets(host: &Host) {
    let pending =
        goat2_host_ports::core::bot_reset_fence::list_in_progress_resets(&host.options().data_dir);
    for (raw_id, epoch) in pending {
        let bot_id = BotId::from(raw_id);
        let lock = bot_reset_lock(host, &bot_id);
        let _guard = lock.lock().await;
        let bot = host.bot(&bot_id);
        match complete_bot_memory_wipe(host, &bot_id, bot.as_ref(), epoch, false).await {
            Ok(_) => {
                tracing::info!(bot_id = %bot_id, epoch, "recovered interrupted bot memory reset on startup");
            }
            Err(err) => {
                tracing::warn!(
                    bot_id = %bot_id,
                    epoch,
                    %err,
                    "failed to recover interrupted bot memory reset on startup; fence stays in progress"
                );
            }
        }
    }
}

/// Crash-atomically wipe a single bot's durable memory (`bots/<botId>/*`):
/// 1. Serialize per bot so overlapping resets never interleave fences or completions.
/// 2. Durably fence all pre-wipe engine refs under `send_fence_pause` and synchronously withdraw
///    or stop every active/starting bot session BEFORE mutating memory.
/// 3. Wipe bot memory files, sync tombstones, FTS/vector indexes, unambiguous conflicts, and
///    `.history/` via durable journal recovery, plus legacy `<dataDir>/bots/<botId>/MEMORY.md`
///    and cached `session.json` / tab brief records.
/// 4. Clear `in_progress` bound to this reset's epoch while preserving `reset_epoch` and `invalidated_refs`.
pub(super) async fn reset_bot_memory(host: &Host, bot_id: &BotId) -> CommandReply {
    let lock = bot_reset_lock(host, bot_id);
    let _guard = lock.lock().await;

    let Some(bot) = host.roster_bot(bot_id) else {
        return Err(command_error(Reason::BotNotFound, "bot not found"));
    };

    // An earlier reset of this bot that never finished (startup recovery failed after the memory
    // store may have replayed part of its wipe) keeps its fence even if this attempt is refused:
    // only a reset that starts from a lifted fence may lift it again on a refusal. Read under the
    // per-bot lock, which startup recovery also takes.
    let lift_on_refusal = !goat2_host_ports::core::bot_reset_fence::is_in_progress(
        &host.options().data_dir,
        bot_id.as_str(),
    );

    // Step 1: Persist durable fence & synchronously withdraw/stop live sessions BEFORE deleting memory.
    let (reset_epoch, sessions_invalidated) = host
        .begin_bot_memory_reset_fence(bot_id, lift_on_refusal)
        .await
        .map_err(|err| command_error(Reason::Internal, err.to_string()))?;

    // Steps 2 & 3: Complete wipe + cleanup + epoch-bound clear of `in_progress` (also replayed on
    // host startup if the process crashes anywhere between Step 1 and Step 3).
    let mut result =
        complete_bot_memory_wipe(host, bot_id, Some(&bot), reset_epoch, lift_on_refusal)
            .await
            .map_err(|err| command_error(Reason::Internal, err))?;
    result.sessions_invalidated = sessions_invalidated;

    Ok(CommandValue {
        bot_id: Some(bot_id.clone()),
        bot_memory_reset: Some(Box::new(result)),
        ..CommandValue::default()
    })
}

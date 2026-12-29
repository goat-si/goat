//! Bot lifecycle commands (`archive_bot`, `restore_bot`, `delete_bot`), per-bot lifecycle lock,
//! and persisted archive routine/queue-hold recovery state.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

use goat2_contracts::{BotId, BotRole, LogEvent, ThreadChanged, ThreadId};
use serde::{Deserialize, Serialize};

use super::{bot_not_found, bot_reply, internal_err, roster};
use crate::api::{CommandError, CommandReply, CommandValue, Reason, command_error};
use crate::bot::{notes, proposals, registry};
use crate::core::Host;
use crate::core::actor::{Msg, QueueEdit};

const ARCHIVED_ROUTINES_FILE: &str = "archived-routines.json";

/// Per-bot async lifecycle lock serializing `archive_bot`, `restore_bot`, and `delete_bot`
/// across await points so concurrent lifecycle transitions can never interleave.
pub(super) static BOT_LIFECYCLE_LOCKS: LazyLock<
    std::sync::Mutex<HashMap<BotId, Arc<tokio::sync::Mutex<()>>>>,
> = LazyLock::new(Default::default);

pub async fn lock_bot_lifecycle(bot_id: &BotId) -> tokio::sync::OwnedMutexGuard<()> {
    let lock = {
        let mut map = BOT_LIFECYCLE_LOCKS
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        map.entry(bot_id.clone())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    };
    lock.lock_owned().await
}

fn cleanup_bot_lifecycle_lock(bot_id: &BotId, guard: tokio::sync::OwnedMutexGuard<()>) {
    let mut map = BOT_LIFECYCLE_LOCKS
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    drop(guard);
    if let Some(entry) = map.get(bot_id)
        && Arc::strong_count(entry) == 1
    {
        map.remove(bot_id);
    }
}

fn is_false(v: &bool) -> bool {
    !*v
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ArchivedRoutines {
    #[serde(default)]
    pub(super) paused_task_ids: Vec<String>,
    /// True when `archive_bot` itself placed a stop-hold on the bot's session thread queue.
    #[serde(default, skip_serializing_if = "is_false")]
    pub(super) held_queue_by_archive: bool,
    /// The bot's chat tabs (#4246) whose queues `archive_bot` itself held; restore releases them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) held_tab_queues: Vec<ThreadId>,
}

impl ArchivedRoutines {
    fn extend_paused_tasks(&mut self, ids: impl IntoIterator<Item = String>) -> bool {
        let mut changed = false;
        for task_id in ids {
            if !self.paused_task_ids.contains(&task_id) {
                self.paused_task_ids.push(task_id);
                changed = true;
            }
        }
        changed
    }
}

pub(super) fn archived_routines_path(host: &Host, bot_id: &BotId) -> Option<std::path::PathBuf> {
    if !registry::is_safe_bot_id(bot_id) {
        return None;
    }
    Some(registry::bot_dir(&host.options().data_dir, bot_id).join(ARCHIVED_ROUTINES_FILE))
}

pub(super) fn load_archived_routines(host: &Host, bot_id: &BotId) -> ArchivedRoutines {
    let Some(path) = archived_routines_path(host, bot_id) else {
        return ArchivedRoutines::default();
    };
    match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_default(),
        Err(_) => ArchivedRoutines::default(),
    }
}

#[allow(clippy::result_large_err)] // reason: shared contracts CommandError reply type
fn save_archived_routines(
    host: &Host,
    bot_id: &BotId,
    routines: &ArchivedRoutines,
) -> Result<(), CommandError> {
    let Some(path) = archived_routines_path(host, bot_id) else {
        return Err(command_error(
            Reason::InvalidRequest,
            "invalid bot identifier",
        ));
    };
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(internal_err)?;
    }
    let tmp = path.with_extension(format!("{}.tmp", crate::util::new_id("w")));
    let bytes = serde_json::to_vec_pretty(routines).map_err(internal_err)?;
    std::fs::write(&tmp, bytes).map_err(internal_err)?;
    std::fs::rename(&tmp, &path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        internal_err(e)
    })?;
    Ok(())
}

fn remove_archived_routines(host: &Host, bot_id: &BotId) {
    if let Some(path) = archived_routines_path(host, bot_id) {
        let _ = std::fs::remove_file(path);
    }
}

/// Unarchive a bot's session thread (and any cascade-archived side chats) directly without going
/// through the external `ArchiveThread` guard so `restore_bot` can safely unarchive before
/// clearing `archived_at` on the bot profile.
#[allow(clippy::result_large_err)] // reason: shared contracts CommandError reply type
fn unarchive_bot_session_thread(host: &Host, thread_id: &ThreadId) -> Result<(), CommandError> {
    let store = &host.inner.store;
    let Some(card) = store.card(thread_id) else {
        return Ok(());
    };
    let Some(archived_at) = card.archived_at else {
        return Ok(());
    };
    let clear = || {
        vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
            archived_at: Some(None),
            ..Default::default()
        }))]
    };
    for side in store.cards().into_iter().filter(|side| {
        side.side_chat_of.as_ref() == Some(thread_id)
            && side.archived_at.as_deref() == Some(archived_at.as_str())
    }) {
        host.append(&side.id, clear()).map_err(internal_err)?;
    }
    host.append(thread_id, clear()).map_err(internal_err)?;
    Ok(())
}

/// Stops any active run on `thread_id`, cancels its queued inputs, and returns whether
/// `archive_bot` itself newly placed the queue hold (so `restore_bot` never clobbers a
/// pre-existing manual hold).
async fn stop_and_drain_bot_thread(host: &Host, thread_id: &ThreadId) -> bool {
    if host.inner.store.card(thread_id).is_none() {
        return false;
    }
    let was_held = host.is_queue_held(thread_id);
    let _ = crate::core::commands::ask(host, thread_id, |tx| Msg::Stop {
        hold: true,
        fence: None,
        reply: Some(tx),
    })
    .await;
    let placed_hold = !was_held && host.is_queue_held(thread_id);
    if let Some(fold) = host.inner.store.fold(thread_id) {
        for queued in fold.queued_inputs {
            let input_id = queued.input_id;
            let _ = crate::core::commands::ask(host, thread_id, |tx| {
                Msg::Queue(
                    QueueEdit::Cancel {
                        input_id,
                        expected_queue_revision: None,
                    },
                    tx,
                )
            })
            .await;
        }
    }
    placed_hold
}

/// Archive a member bot: marks `archived_at` FIRST so concurrent inputs/firings fail closed,
/// then stops active runs, cancels queued inputs, pauses bound scheduled tasks (persisting their
/// IDs recoverably before pausing), and archives its session thread (kept read-only).
/// Fails closed for the main bot.
pub async fn archive_bot(host: &Host, bot_id: &BotId) -> CommandReply {
    let _lifecycle = lock_bot_lifecycle(bot_id).await;
    let stamp = crate::util::now_rfc3339();
    roster::edit(
        host,
        roster::Edit::Archive(bot_id, &stamp),
        archive_local(host, bot_id, &stamp),
    )
    .await
}

pub(super) async fn archive_local(host: &Host, bot_id: &BotId, stamp: &str) -> CommandReply {
    let bot = host.bot(bot_id).ok_or_else(bot_not_found)?;
    if bot.role == BotRole::Main {
        return Err(command_error(
            Reason::NotAllowed,
            "the main bot cannot be archived",
        ));
    }
    if !registry::is_safe_bot_id(bot_id) {
        return Err(command_error(
            Reason::InvalidRequest,
            "invalid bot identifier",
        ));
    }

    let thread_id = bot.session_thread_id.clone();

    // 1. Mark archived_at FIRST (atomic save + BotChanged broadcast) so no concurrent send,
    //    MCP thread_send, or scheduled firing can sneak in while we drain active work.
    let updated = registry::update_bot_if(host, bot_id, |b| {
        if b.archived_at.is_none() {
            b.archived_at = Some(stamp.to_owned());
            true
        } else {
            false
        }
    })
    .map_err(internal_err)?
    .ok_or_else(bot_not_found)?;

    // 2. Stop any active run and cancel queued inputs on the bot's session thread and chat tabs
    //    (#4246). Track whether archive_bot itself placed each queue hold so restore_bot does not
    //    clobber a hold the user had set manually prior to archiving. Sends to chat tabs are
    //    refused while the bot is archived (bot_of_thread finds the bot through every tab).
    let mut stored = load_archived_routines(host, bot_id);
    let mut stored_dirty = false;
    if stop_and_drain_bot_thread(host, &thread_id).await && !stored.held_queue_by_archive {
        stored.held_queue_by_archive = true;
        stored_dirty = true;
    }
    for tab in &bot.chat_tabs {
        let tab_id = &tab.thread_id;
        if stop_and_drain_bot_thread(host, tab_id).await && !stored.held_tab_queues.contains(tab_id)
        {
            stored.held_tab_queues.push(tab_id.clone());
            stored_dirty = true;
        }
    }

    // 3. Record enabled bound scheduled tasks BEFORE pausing them so a write failure or crash
    //    can never lose the list of routines paused by archiving; merge any late arrivals too.
    let enabled_before = host
        .scheduled_tasks()
        .list_tasks(None)
        .map_err(internal_err)?
        .into_iter()
        .filter(|t| t.enabled && t.bound_thread_id.as_deref() == Some(thread_id.as_str()))
        .map(|t| t.scheduled_task_id);
    stored_dirty |= stored.extend_paused_tasks(enabled_before);
    if stored_dirty {
        save_archived_routines(host, bot_id, &stored)?;
    }

    let paused = host
        .scheduled_tasks()
        .pause_tasks_for_thread(thread_id.as_str())
        .map_err(internal_err)?;
    if stored.extend_paused_tasks(paused) {
        save_archived_routines(host, bot_id, &stored)?;
    }

    // 4. Archive the bot's session thread (kept read-only until restore).
    if host
        .inner
        .store
        .card(&thread_id)
        .is_some_and(|c| c.archived_at.is_none())
    {
        crate::core::commands::archive_thread(host, &thread_id, true)?;
    }

    Ok(bot_reply(updated))
}

/// Restore an archived bot: unarchives its session thread and resumes archive-paused scheduled
/// tasks FIRST, keeping `archived_at` intact on failure so retries heal cleanly, and clears
/// `archived_at` LAST. Even when `archived_at` is already `None`, drains any leftover
/// `archived-routines.json` and ensures the session thread is unarchived.
pub async fn restore_bot(host: &Host, bot_id: &BotId) -> CommandReply {
    let _lifecycle = lock_bot_lifecycle(bot_id).await;
    roster::edit(
        host,
        roster::Edit::Restore(bot_id),
        restore_local(host, bot_id),
    )
    .await
}

pub(super) async fn restore_local(host: &Host, bot_id: &BotId) -> CommandReply {
    let bot = host.bot(bot_id).ok_or_else(bot_not_found)?;
    let thread_id = bot.session_thread_id.clone();

    // 1. Ensure the session thread is unarchived BEFORE clearing archived_at so any failure
    //    leaves the bot marked archived for a clean retry.
    unarchive_bot_session_thread(host, &thread_id)?;

    // 2. Resume archive-paused routines BEFORE clearing archived_at; if resuming any task fails,
    //    keep only the remaining unresumed IDs in archived-routines.json and return the error
    //    without clearing archived_at.
    let stored = load_archived_routines(host, bot_id);
    if !stored.paused_task_ids.is_empty() {
        let mut remaining = Vec::new();
        let mut first_err = None;
        for task_id in &stored.paused_task_ids {
            match host
                .scheduled_tasks()
                .resume_tasks_by_ids(std::slice::from_ref(task_id), thread_id.as_str())
            {
                Ok(_) => {}
                Err(err) => {
                    remaining.push(task_id.clone());
                    if first_err.is_none() {
                        first_err = Some(err);
                    }
                }
            }
        }
        if let Some(err) = first_err {
            let partial = ArchivedRoutines {
                paused_task_ids: remaining,
                held_queue_by_archive: stored.held_queue_by_archive,
                held_tab_queues: stored.held_tab_queues.clone(),
            };
            let _ = save_archived_routines(host, bot_id, &partial);
            return Err(internal_err(err));
        }
    }

    // 3. Release queue hold only if archive_bot itself placed it.
    if stored.held_queue_by_archive && host.inner.store.card(&thread_id).is_some() {
        let _ = crate::core::commands::ask(host, &thread_id, Msg::ResumeQueue).await;
    }
    for tab_id in &stored.held_tab_queues {
        if host.inner.store.card(tab_id).is_some() {
            let _ = crate::core::commands::ask(host, tab_id, Msg::ResumeQueue).await;
        }
    }
    remove_archived_routines(host, bot_id);

    // 4. Clear archived_at LAST (atomic save + BotChanged broadcast when transitioning).
    let updated = registry::update_bot_if(host, bot_id, |b| {
        if b.archived_at.is_some() {
            b.archived_at = None;
            true
        } else {
            false
        }
    })
    .map_err(internal_err)?
    .ok_or_else(bot_not_found)?;

    Ok(bot_reply(updated))
}

/// Permanently delete an archived member bot, its notes and session metadata, any scheduled tasks
/// bound to its session thread, and its session thread.
/// Fails closed for the main bot and for active (non-archived) member bots.
pub async fn delete_bot(host: &Host, bot_id: &BotId) -> CommandReply {
    let lifecycle = lock_bot_lifecycle(bot_id).await;
    let result = roster::edit(
        host,
        roster::Edit::Delete(bot_id),
        delete_local(host, bot_id),
    )
    .await;
    cleanup_bot_lifecycle_lock(bot_id, lifecycle);
    result
}

async fn delete_local(host: &Host, bot_id: &BotId) -> CommandReply {
    let bot = host.bot(bot_id).ok_or_else(bot_not_found)?;
    if bot.role == BotRole::Main {
        return Err(command_error(
            Reason::NotAllowed,
            "the main bot cannot be deleted",
        ));
    }
    if bot.archived_at.is_none() {
        return Err(command_error(
            Reason::NotAllowed,
            "archive the bot before deleting it",
        ));
    }
    if !registry::is_safe_bot_id(bot_id) {
        return Err(command_error(
            Reason::InvalidRequest,
            "invalid bot identifier",
        ));
    }

    // An accepted proposal still marked as making this bot would make it again after the delete.
    proposals::forget_creation(host, bot_id)
        .await
        .map_err(|e| command_error(Reason::Internal, e))?;

    let thread_id = bot.session_thread_id.clone();

    // Defensive check: never delete while a run is still active on the bot's session thread
    // or one of its chat tabs (#4246).
    let chats: Vec<ThreadId> = std::iter::once(thread_id.clone())
        .chain(bot.chat_tabs.iter().map(|t| t.thread_id.clone()))
        .collect();
    let running = chats.iter().any(|chat| {
        host.inner
            .store
            .fold(chat)
            .is_some_and(|f| f.active_run_id.is_some())
            || host
                .runtime_of(chat)
                .is_some_and(|rt| rt.active_run.is_some())
    });
    if running {
        return Err(command_error(
            Reason::ThreadRunning,
            "stop the bot's active run before deleting it",
        ));
    }

    // Delete any scheduled tasks bound to the bot's session thread.
    host.scheduled_tasks()
        .delete_tasks_for_thread(thread_id.as_str())
        .map_err(internal_err)?;

    // Delete the bot's chat tabs (#4246), then its session thread, cleanly if they still exist.
    for chat in chats.iter().rev() {
        if host.inner.store.card(chat).is_some()
            && let Err(refusal) = host.delete_thread(chat).await
            && refusal.code != Reason::ThreadNotFound
        {
            return Err(command_error(refusal.code, refusal.message));
        }
    }

    // Permanently purge the bot's canonical Memory v2 files (`bots/<botId>/*`) via MemoryService
    // so whole-path tombstones replicate to Pen 2 peers, indexes/receipts are scrubbed, and the
    // derived bot-notes SQLite partition is removed cleanly.
    let bot_mem_prefix = format!("bots/{}/", bot_id.as_str());
    let mut bot_mem_paths: std::collections::BTreeSet<String> = host
        .inner
        .secrets
        .memory()
        .list_files(Some(bot_mem_prefix.clone()), true)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|entry| entry.path)
        .collect();
    let canonical_rel = format!("bots/{}/MEMORY.md", bot_id.as_str());
    if notes::canonical_notes_path(&host.options().data_dir, bot_id.as_str()).exists() {
        bot_mem_paths.insert(canonical_rel);
    }
    for rel_path in bot_mem_paths {
        if let Err(err) = host
            .inner
            .secrets
            .memory()
            .forget(goat2_memory::ForgetRequest {
                memory_id: None,
                sentence: None,
                source_id: None,
                path: Some(rel_path.clone()),
                actor: "bot-delete".to_owned(),
                caller_thread_id: None,
            })
            .await
        {
            tracing::warn!(bot = %bot_id, path = %rel_path, %err, "failed to purge deleted bot memory file");
        }
    }
    let _ = host
        .inner
        .secrets
        .memory()
        .remove_bot_notes_index(bot_id.as_str().to_owned())
        .await;
    if let Ok(bot_mem_dir) = goat2_memory::paths::resolve_no_symlinks(
        host.inner.secrets.memory().memory_root(),
        std::path::Path::new("bots").join(bot_id.as_str()).as_path(),
    ) && bot_mem_dir.exists()
    {
        let _ = std::fs::remove_dir_all(&bot_mem_dir);
    }

    // Remove profile file, legacy bot directory (session record, archived routines), memory
    // entry, and broadcast BotRemoved.
    registry::delete_bot(host, bot_id)
        .map_err(internal_err)?
        .ok_or_else(bot_not_found)?;

    Ok(CommandValue {
        bot_id: Some(bot.bot_id),
        thread_id: Some(thread_id),
        ..Default::default()
    })
}

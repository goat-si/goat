//! Bot commands from the UI (contracts step 2): `update_bot`, `list_bot_notes`, `write_bot_notes`,
//! `mark_read`. The core command handler (dedupe by clientRequestId) calls in here.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

use goat2_contracts::{BotFace, BotId, BotRole, LogEvent, ModelSelection, ThreadChanged, ThreadId};
use serde::{Deserialize, Serialize};

use super::{attention, registry};
use crate::api::{CommandReply, CommandValue, Reason, command_error};
use crate::core::Host;
use crate::core::actor::{Msg, QueueEdit};
use crate::memory::BotNotesError;

const ARCHIVED_ROUTINES_FILE: &str = "archived-routines.json";

/// Per-bot async lifecycle lock serializing `archive_bot`, `restore_bot`, and `delete_bot`
/// across await points so concurrent lifecycle transitions can never interleave.
static BOT_LIFECYCLE_LOCKS: LazyLock<
    std::sync::Mutex<HashMap<BotId, Arc<tokio::sync::Mutex<()>>>>,
> = LazyLock::new(Default::default);

async fn lock_bot_lifecycle(bot_id: &BotId) -> tokio::sync::OwnedMutexGuard<()> {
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
struct ArchivedRoutines {
    #[serde(default)]
    paused_task_ids: Vec<String>,
    /// True when `archive_bot` itself placed a stop-hold on the bot's session thread queue.
    #[serde(default, skip_serializing_if = "is_false")]
    held_queue_by_archive: bool,
}

fn archived_routines_path(host: &Host, bot_id: &BotId) -> Option<std::path::PathBuf> {
    if !registry::is_safe_bot_id(bot_id) {
        return None;
    }
    Some(registry::bot_dir(&host.options().data_dir, bot_id).join(ARCHIVED_ROUTINES_FILE))
}

fn load_archived_routines(host: &Host, bot_id: &BotId) -> ArchivedRoutines {
    let Some(path) = archived_routines_path(host, bot_id) else {
        return ArchivedRoutines::default();
    };
    match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_default(),
        Err(_) => ArchivedRoutines::default(),
    }
}

#[allow(clippy::result_large_err)]
fn save_archived_routines(
    host: &Host,
    bot_id: &BotId,
    routines: &ArchivedRoutines,
) -> Result<(), crate::api::CommandError> {
    let Some(path) = archived_routines_path(host, bot_id) else {
        return Err(command_error(
            Reason::InvalidRequest,
            "invalid bot identifier",
        ));
    };
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| command_error(Reason::Internal, e.to_string()))?;
    }
    let tmp = path.with_extension(format!("{}.tmp", crate::util::new_id("w")));
    let bytes = serde_json::to_vec_pretty(routines)
        .map_err(|e| command_error(Reason::Internal, e.to_string()))?;
    std::fs::write(&tmp, bytes).map_err(|e| command_error(Reason::Internal, e.to_string()))?;
    std::fs::rename(&tmp, &path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        command_error(Reason::Internal, e.to_string())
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
#[allow(clippy::result_large_err)]
fn unarchive_bot_session_thread(
    host: &Host,
    thread_id: &ThreadId,
) -> Result<(), crate::api::CommandError> {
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
        host.append(&side.id, clear())
            .map_err(|e| command_error(Reason::Internal, e.to_string()))?;
    }
    host.append(thread_id, clear())
        .map_err(|e| command_error(Reason::Internal, e.to_string()))?;
    Ok(())
}

/// `update_bot` fields (None = unchanged; `instructions: Some("")` clears them).
pub(crate) struct BotChange {
    pub name: Option<String>,
    pub purpose: Option<String>,
    pub face: Option<BotFace>,
    pub default_model_selection: Option<ModelSelection>,
    pub instructions: Option<String>,
}
/// Validate and apply a bot's model/provider selection on its session thread:
/// - Validates the target provider exists & is enabled (when changing provider) and that the
///   chosen model does not belong exclusively to another provider.
/// - Same provider: updates `model_selection` via `ThreadChanged` (or via the actor on a started
///   thread so any pending deferred cross-provider switch is cancelled cleanly).
/// - Different provider on an unstarted bot thread: updates both `provider_instance_id` and
///   `model_selection` via `ThreadChanged` (falling through to `Msg::SwitchProvider` if an input
///   raced in and started the thread).
/// - Different provider on a started bot thread: switches across any enabled provider via
///   `Msg::SwitchProvider { defer_if_busy: true }` — immediate `LogEvent::ProviderSwitched`
///   (detaching `engine_ref` and arming context handoff) when idle, or deferred until the active
///   run finishes when running.
#[allow(clippy::result_large_err)]
pub(crate) async fn apply_bot_model_selection(
    host: &Host,
    thread_id: &ThreadId,
    selection: &ModelSelection,
) -> Result<ModelSelection, crate::api::CommandError> {
    let Some(card) = host.inner.store.card(thread_id) else {
        return Err(command_error(Reason::ThreadNotFound, "thread not found"));
    };
    let current = card.engine.provider_instance_id.to_string();
    let wanted = selection.instance_id.to_string();
    let cross_provider = wanted != current;
    if cross_provider {
        match host.inner.providers.instance(&wanted) {
            None => {
                return Err(command_error(
                    Reason::InvalidRequest,
                    format!("No provider instance {wanted}."),
                ));
            }
            Some(instance) if !instance.enabled => {
                return Err(command_error(
                    Reason::InvalidRequest,
                    format!("provider {wanted} is turned off in settings"),
                ));
            }
            Some(_) => {}
        }
        if let Some(other) = host
            .inner
            .providers
            .model_elsewhere(&wanted, &selection.model)
        {
            let (to, theirs) = crate::core::commands::provider_names(host, &wanted, &other);
            return Err(command_error(
                Reason::InvalidRequest,
                format!(
                    "{} is a {theirs} model; pick a {to} model.",
                    selection.model
                ),
            ));
        }
    } else if let Some(other) = host
        .inner
        .providers
        .model_elsewhere(&current, &selection.model)
    {
        let (own, theirs) = crate::core::commands::provider_names(host, &current, &other);
        return Err(command_error(
            Reason::InvalidRequest,
            format!(
                "{} is a {theirs} model; pick a {own} model.",
                selection.model
            ),
        ));
    }

    // Sanitize/remap provider-specific options against the target model's optionDescriptors
    // before writing to either the thread log or the bot profile.
    let selection = super::models::sanitize_selection_options(host, selection, cross_provider);

    let started = crate::core::commands::thread_started(host, &card);
    if !started {
        let provider_instance_id = cross_provider.then(|| selection.instance_id.clone());
        let appended = host.append(
            thread_id,
            vec![goat2_contracts::LogEvent::ThreadChanged(Box::new(
                goat2_contracts::ThreadChanged {
                    model_selection: Some(selection.clone()),
                    provider_instance_id,
                    ..Default::default()
                },
            ))],
        );
        match appended {
            Ok(_) => return Ok(selection),
            Err(_)
                if cross_provider
                    && host
                        .inner
                        .store
                        .card(thread_id)
                        .is_some_and(|c| crate::core::commands::thread_started(host, &c)) =>
            {
                // An input landed between the unstarted check and append; fall through to the
                // started-thread actor path below.
            }
            Err(err) => return Err(command_error(Reason::Internal, err.to_string())),
        }
    }

    let send_selection = selection.clone();
    crate::core::commands::ask(host, thread_id, |reply| {
        crate::core::actor::Msg::SwitchProvider {
            selection: send_selection,
            defer_if_busy: true,
            runtime_mode: None,
            follow_up_mode: None,
            reply,
        }
    })
    .await
    .map_err(|r| command_error(r.code, r.message))?;
    Ok(selection)
}

#[allow(clippy::result_large_err)] // the contracts CommandError, as core/commands.rs change()
pub(crate) async fn update_bot(host: &Host, bot_id: &BotId, change: BotChange) -> CommandReply {
    if !registry::instructions_fit(change.instructions.as_deref()) {
        return Err(command_error(
            Reason::InvalidRequest,
            "bot instructions must fit in 16384 UTF-8 bytes",
        ));
    }
    // The main bot's face comes from its role and is not editable (owner, PRD Part 6); the same
    // face sent back unchanged is fine.
    if let (Some(face), Some(bot)) = (&change.face, host.bot(bot_id))
        && bot.role == goat2_contracts::BotRole::Main
        && registry::face_for(&bot.role, face.clone()) != bot.face
    {
        return Err(command_error(
            Reason::NotAllowed,
            "the main bot's face is GOAT's own and cannot be changed",
        ));
    }
    if change.name.as_deref().is_some_and(|n| n.trim().is_empty()) {
        return Err(command_error(Reason::InvalidRequest, "a bot needs a name"));
    }
    let bot = host
        .bot(bot_id)
        .ok_or_else(|| command_error(Reason::BotNotFound, "bot not found"))?;
    if bot.archived_at.is_some() {
        return Err(command_error(
            Reason::NotAllowed,
            "this bot is archived; restore it before editing",
        ));
    }
    // A new default model moves the bot's own thread first (supporting seamless cross-provider
    // switches on both unstarted and started bot threads); the profile follows only once the
    // thread accepted (or cleanly deferred) it, so a refusal or failed write changes neither.
    let applied_selection = match &change.default_model_selection {
        Some(selection) => {
            Some(apply_bot_model_selection(host, &bot.session_thread_id, selection).await?)
        }
        None => None,
    };
    let updated = registry::update_bot(host, bot_id, |b| {
        if let Some(name) = change.name {
            b.name = name;
        }
        if let Some(purpose) = change.purpose {
            b.purpose = purpose;
        }
        if let Some(face) = change.face {
            b.face = face;
        }
        if let Some(selection) = applied_selection {
            b.default_model_selection = selection;
        }
        if let Some(text) = change.instructions {
            b.instructions = (!text.trim().is_empty()).then_some(text);
        }
    })
    .map_err(|e| command_error(Reason::Internal, e.to_string()))?
    .ok_or_else(|| command_error(Reason::BotNotFound, "bot not found"))?;
    Ok(CommandValue {
        bot_id: Some(updated.bot_id.clone()),
        thread_id: Some(updated.session_thread_id.clone()),
        bot: Some(updated),
        ..Default::default()
    })
}

#[allow(clippy::result_large_err)] // the contracts CommandError, as core/commands.rs change()
fn require_bot(host: &Host, bot_id: &BotId) -> Result<(), crate::api::CommandError> {
    host.bot(bot_id)
        .ok_or_else(|| command_error(Reason::BotNotFound, "bot not found"))?;
    Ok(())
}

fn map_bot_notes_error(err: BotNotesError) -> crate::api::CommandError {
    match err {
        BotNotesError::Changed => command_error(
            Reason::NotesChanged,
            "the notes changed since you opened them; reload and edit again",
        ),
        BotNotesError::TooLarge { .. } => {
            command_error(Reason::PayloadTooLarge, "notes are larger than 256 KiB")
        }
        BotNotesError::SecretRefused { .. } => command_error(
            Reason::InvalidRequest,
            "bot notes write refused because content appears to contain a secret",
        ),
        BotNotesError::InvalidBotId { .. } | BotNotesError::SymlinkRefused { .. } => {
            command_error(Reason::InvalidRequest, err.to_string())
        }
        BotNotesError::Io(e) => command_error(Reason::Internal, e.to_string()),
        BotNotesError::Sqlite(e) => command_error(Reason::Internal, e.to_string()),
        BotNotesError::Memory(e) => command_error(Reason::Internal, e.to_string()),
    }
}

pub(crate) async fn list_bot_notes(host: &Host, bot_id: &BotId) -> CommandReply {
    require_bot(host, bot_id)?;
    let listed = host
        .inner
        .memory
        .list_bot_notes_unified(bot_id.as_str().to_owned())
        .await
        .map_err(map_bot_notes_error)?;
    Ok(CommandValue {
        bot_id: Some(bot_id.clone()),
        notes: Some(listed),
        ..Default::default()
    })
}

pub(crate) async fn write_bot_notes(
    host: &Host,
    bot_id: &BotId,
    text: String,
    expected_revision: Option<String>,
) -> CommandReply {
    let bot = host
        .bot(bot_id)
        .ok_or_else(|| command_error(Reason::BotNotFound, "bot not found"))?;
    if bot.archived_at.is_some() {
        return Err(command_error(
            Reason::NotAllowed,
            "this bot is archived; restore it before editing its notes",
        ));
    }
    let listed = host
        .inner
        .memory
        .write_bot_notes_unified(bot_id.as_str().to_owned(), text, expected_revision)
        .await
        .map_err(map_bot_notes_error)?;
    Ok(CommandValue {
        bot_id: Some(bot_id.clone()),
        notes: Some(listed),
        ..Default::default()
    })
}

#[allow(clippy::result_large_err)] // the contracts CommandError, as core/commands.rs change()
pub(crate) fn mark_read(host: &Host, thread: &ThreadId, seq: u64) -> CommandReply {
    attention::mark_read(host, thread, seq)
        .ok_or_else(|| command_error(Reason::ThreadNotFound, "thread not found"))?;
    // Published under the thread's publish lock, so never after a delete's CardRemoved.
    host.publish_refreshed(thread);
    Ok(CommandValue {
        thread_id: Some(thread.clone()),
        ..Default::default()
    })
}

/// Archive a member bot: marks `archived_at` FIRST so concurrent inputs/firings fail closed,
/// then stops active runs, cancels queued inputs, pauses bound scheduled tasks (persisting their
/// IDs recoverably before pausing), and archives its session thread (kept read-only).
/// Fails closed for the main bot.
pub(crate) async fn archive_bot(host: &Host, bot_id: &BotId) -> CommandReply {
    let _lifecycle = lock_bot_lifecycle(bot_id).await;
    let bot = host
        .bot(bot_id)
        .ok_or_else(|| command_error(Reason::BotNotFound, "bot not found"))?;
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
    let now = crate::util::now_rfc3339();
    let updated = registry::update_bot_if(host, bot_id, |b| {
        if b.archived_at.is_none() {
            b.archived_at = Some(now);
            true
        } else {
            false
        }
    })
    .map_err(|e| command_error(Reason::Internal, e.to_string()))?
    .ok_or_else(|| command_error(Reason::BotNotFound, "bot not found"))?;

    // 2. Stop any active run and cancel queued inputs on the bot's session thread.
    //    Track whether archive_bot itself placed the queue hold so restore_bot does not clobber
    //    a hold the user had set manually prior to archiving.
    let mut stored = load_archived_routines(host, bot_id);
    let mut stored_dirty = false;
    if host.inner.store.card(&thread_id).is_some() {
        let was_held = host.is_queue_held(&thread_id);
        let _ = crate::core::commands::ask(host, &thread_id, |tx| Msg::Stop {
            hold: true,
            reply: Some(tx),
        })
        .await;
        if !was_held && host.is_queue_held(&thread_id) && !stored.held_queue_by_archive {
            stored.held_queue_by_archive = true;
            stored_dirty = true;
        }
        if let Some(fold) = host.inner.store.fold(&thread_id) {
            for queued in fold.queued_inputs {
                let input_id = queued.input_id;
                let _ = crate::core::commands::ask(host, &thread_id, |tx| {
                    Msg::Queue(QueueEdit::Cancel { input_id }, tx)
                })
                .await;
            }
        }
    }

    // 3. Record enabled bound scheduled tasks BEFORE pausing them so a write failure or crash
    //    can never lose the list of routines paused by archiving; merge any late arrivals too.
    let enabled_before = host
        .scheduled_tasks()
        .list_tasks(None)
        .map_err(|e| command_error(Reason::Internal, e.to_string()))?
        .into_iter()
        .filter(|t| t.enabled && t.bound_thread_id.as_deref() == Some(thread_id.as_str()))
        .map(|t| t.scheduled_task_id);
    for task_id in enabled_before {
        if !stored.paused_task_ids.contains(&task_id) {
            stored.paused_task_ids.push(task_id);
            stored_dirty = true;
        }
    }
    if stored_dirty {
        save_archived_routines(host, bot_id, &stored)?;
    }

    let paused = host
        .scheduled_tasks()
        .pause_tasks_for_thread(thread_id.as_str())
        .map_err(|e| command_error(Reason::Internal, e.to_string()))?;
    let mut merged_after = false;
    for task_id in paused {
        if !stored.paused_task_ids.contains(&task_id) {
            stored.paused_task_ids.push(task_id);
            merged_after = true;
        }
    }
    if merged_after {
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

    Ok(CommandValue {
        bot_id: Some(updated.bot_id.clone()),
        thread_id: Some(updated.session_thread_id.clone()),
        bot: Some(updated),
        ..Default::default()
    })
}

/// Restore an archived bot: unarchives its session thread and resumes archive-paused scheduled
/// tasks FIRST, keeping `archived_at` intact on failure so retries heal cleanly, and clears
/// `archived_at` LAST. Even when `archived_at` is already `None`, drains any leftover
/// `archived-routines.json` and ensures the session thread is unarchived.
pub(crate) async fn restore_bot(host: &Host, bot_id: &BotId) -> CommandReply {
    let _lifecycle = lock_bot_lifecycle(bot_id).await;
    let bot = host
        .bot(bot_id)
        .ok_or_else(|| command_error(Reason::BotNotFound, "bot not found"))?;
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
            };
            let _ = save_archived_routines(host, bot_id, &partial);
            return Err(command_error(Reason::Internal, err.to_string()));
        }
    }

    // 3. Release queue hold only if archive_bot itself placed it.
    if stored.held_queue_by_archive && host.inner.store.card(&thread_id).is_some() {
        let _ = crate::core::commands::ask(host, &thread_id, Msg::ResumeQueue).await;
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
    .map_err(|e| command_error(Reason::Internal, e.to_string()))?
    .ok_or_else(|| command_error(Reason::BotNotFound, "bot not found"))?;

    Ok(CommandValue {
        bot_id: Some(updated.bot_id.clone()),
        thread_id: Some(updated.session_thread_id.clone()),
        bot: Some(updated),
        ..Default::default()
    })
}

/// Permanently delete an archived member bot, its notes and session metadata, any scheduled tasks
/// bound to its session thread, and its session thread.
/// Fails closed for the main bot and for active (non-archived) member bots.
pub(crate) async fn delete_bot(host: &Host, bot_id: &BotId) -> CommandReply {
    let lifecycle = lock_bot_lifecycle(bot_id).await;
    let bot = host
        .bot(bot_id)
        .ok_or_else(|| command_error(Reason::BotNotFound, "bot not found"))?;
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

    let thread_id = bot.session_thread_id.clone();

    // Defensive check: never delete while a run is still active on the bot's session thread.
    let active_in_fold = host
        .inner
        .store
        .fold(&thread_id)
        .is_some_and(|f| f.active_run_id.is_some());
    let active_in_runtime = host
        .runtime_of(&thread_id)
        .is_some_and(|rt| rt.active_run.is_some());
    if active_in_fold || active_in_runtime {
        return Err(command_error(
            Reason::ThreadRunning,
            "stop the bot's active run before deleting it",
        ));
    }

    // Delete any scheduled tasks bound to the bot's session thread.
    host.scheduled_tasks()
        .delete_tasks_for_thread(thread_id.as_str())
        .map_err(|e| command_error(Reason::Internal, e.to_string()))?;

    // Delete the bot's session thread cleanly if it still exists.
    if host.inner.store.card(&thread_id).is_some()
        && let Err(refusal) = host.delete_thread(&thread_id).await
        && refusal.code != Reason::ThreadNotFound
    {
        return Err(command_error(refusal.code, refusal.message));
    }

    // Remove profile file, bot directory (notes, session record, archived routines), memory
    // entry, and broadcast BotRemoved.
    registry::delete_bot(host, bot_id)
        .map_err(|e| command_error(Reason::Internal, e.to_string()))?
        .ok_or_else(|| command_error(Reason::BotNotFound, "bot not found"))?;

    cleanup_bot_lifecycle_lock(bot_id, lifecycle);

    Ok(CommandValue {
        bot_id: Some(bot.bot_id),
        thread_id: Some(thread_id),
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crate::api::CardUpdate;
    use crate::core::{Host, HostOptions};
    use crate::stall::StallRecorder;

    /// Lane E (fence_card): a mark_read whose card was read before a delete must not publish a
    /// Refreshed after the delete's CardRemoved, or the deleted thread comes back in the UI.
    #[tokio::test]
    async fn a_refresh_racing_a_delete_publishes_nothing_after_the_removal() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
        let host = Host::open(
            HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
            Arc::new(store),
            Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        let thread = host.bots_snapshot()[0].session_thread_id.clone();
        let mut rx = host.inner.cards_tx.subscribe();
        // mark_read has seen the card...
        assert!(super::attention::mark_read(&host, &thread, 1).is_some());
        // ...then the thread is deleted before the refresh goes out.
        let (seq, deleted) = host.delete_published(&thread);
        assert!(deleted.is_ok() && seq.is_some());
        assert!(!host.publish_refreshed(&thread), "nothing to refresh");
        // The removal reaches cards_tx through the store's card relay task, so wait for it
        // (bounded) instead of reading the channel once; then drain what followed it.
        let mut after_removal = Vec::new();
        let mut removed = false;
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
        while !removed {
            let update = tokio::time::timeout_at(deadline, rx.recv())
                .await
                .expect("the removal reaches cards_tx")
                .expect("cards channel open");
            if let CardUpdate::Removed { ref thread_id, .. } = update {
                removed = thread_id == &thread;
            }
        }
        tokio::task::yield_now().await;
        while let Ok(update) = rx.try_recv() {
            match update {
                CardUpdate::Refreshed(card) if card.id == thread => after_removal.push(card),
                _ => {}
            }
        }
        assert!(after_removal.is_empty(), "a refresh followed the removal");
    }

    async fn open_test_host(dir: &std::path::Path) -> Host {
        let (store, _) = crate::store::LaneAStore::open(dir).unwrap();
        let host = Host::open(
            HostOptions::new(dir.to_path_buf(), 1, "t".into(), "/tmp".into()),
            Arc::new(store),
            Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
            StallRecorder::open(dir).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        host
    }

    async fn run_cmd(host: &Host, frame: goat2_contracts::ClientFrame) -> crate::api::CommandReply {
        use crate::api::WsHost;
        Box::pin(host.command(frame)).await
    }

    async fn create_member_bot(host: &Host, key: &str, name: &str) -> goat2_contracts::BotProfile {
        let reply = run_cmd(
            host,
            goat2_contracts::ClientFrame::CreateBot {
                req_id: format!("req-{key}"),
                client_request_id: format!("cid-{key}"),
                name: name.into(),
                purpose: "Test helper".into(),
                face: goat2_contracts::BotFace {
                    shape: "circle".into(),
                    color: "#225588".into(),
                    goat: false,
                },
                model_selection: goat2_contracts::ModelSelection {
                    instance_id: goat2_contracts::ProviderInstanceId::new("codex"),
                    model: "gpt-5".into(),
                    options: None,
                },
            },
        )
        .await
        .expect("create member bot");
        let bot_id = reply.bot_id.expect("bot_id");
        host.bot(&bot_id).expect("member bot exists")
    }

    #[tokio::test]
    async fn main_bot_cannot_be_archived_or_deleted_and_unknown_bot_fails_not_found() {
        use crate::api::WsHost;
        let dir = tempfile::tempdir().unwrap();
        let host = open_test_host(dir.path()).await;
        let main_bot = host
            .bots_snapshot()
            .into_iter()
            .find(|b| b.role == goat2_contracts::BotRole::Main)
            .expect("main bot");

        let archive_err = host
            .command(goat2_contracts::ClientFrame::ArchiveBot {
                req_id: "r-main-arch".into(),
                client_request_id: "c-main-arch".into(),
                bot_id: main_bot.bot_id.clone(),
            })
            .await
            .unwrap_err();
        assert_eq!(archive_err.reason, "not_allowed");
        assert!(host.bot(&main_bot.bot_id).unwrap().archived_at.is_none());

        let delete_err = host
            .command(goat2_contracts::ClientFrame::DeleteBot {
                req_id: "r-main-del".into(),
                client_request_id: "c-main-del".into(),
                bot_id: main_bot.bot_id.clone(),
            })
            .await
            .unwrap_err();
        assert_eq!(delete_err.reason, "not_allowed");
        assert!(host.bot(&main_bot.bot_id).is_some());
        assert!(
            dir.path()
                .join("bots")
                .join(format!("{}.json", main_bot.bot_id))
                .exists()
        );

        // Restoring an already active main bot is an idempotent no-op.
        let restore_ok = host
            .command(goat2_contracts::ClientFrame::RestoreBot {
                req_id: "r-main-rest".into(),
                client_request_id: "c-main-rest".into(),
                bot_id: main_bot.bot_id.clone(),
            })
            .await
            .expect("restore active main bot");
        assert_eq!(restore_ok.bot_id, Some(main_bot.bot_id.clone()));
        assert!(restore_ok.bot.unwrap().archived_at.is_none());

        // Unknown bot IDs fail with bot_not_found across all three commands.
        let missing = goat2_contracts::BotId::new("bot-does-not-exist");
        for (req_id, frame) in [
            (
                "archive",
                goat2_contracts::ClientFrame::ArchiveBot {
                    req_id: "r-miss-1".into(),
                    client_request_id: "c-miss-1".into(),
                    bot_id: missing.clone(),
                },
            ),
            (
                "restore",
                goat2_contracts::ClientFrame::RestoreBot {
                    req_id: "r-miss-2".into(),
                    client_request_id: "c-miss-2".into(),
                    bot_id: missing.clone(),
                },
            ),
            (
                "delete",
                goat2_contracts::ClientFrame::DeleteBot {
                    req_id: "r-miss-3".into(),
                    client_request_id: "c-miss-3".into(),
                    bot_id: missing.clone(),
                },
            ),
        ] {
            let err = host.command(frame).await.unwrap_err();
            assert_eq!(err.reason, "bot_not_found", "{req_id}");
        }

        // Unsafe path-traversal bot IDs are rejected safely.
        assert!(!super::registry::is_safe_bot_id(
            &goat2_contracts::BotId::new("../escape")
        ));
        assert!(!super::registry::is_safe_bot_id(
            &goat2_contracts::BotId::new("a/b")
        ));
        assert!(!super::registry::is_safe_bot_id(
            &goat2_contracts::BotId::new("")
        ));
    }

    #[tokio::test]
    async fn member_bot_archive_blocks_mutations_preserves_history_and_skips_routing() {
        let dir = tempfile::tempdir().unwrap();
        let host = open_test_host(dir.path()).await;
        let member = create_member_bot(&host, "member-arch", "Ops Bot").await;
        let bot_id = member.bot_id.clone();
        let thread_id = member.session_thread_id.clone();

        run_cmd(
            &host,
            goat2_contracts::ClientFrame::WriteBotNotes {
                req_id: "r-note-1".into(),
                client_request_id: "c-note-1".into(),
                bot_id: bot_id.clone(),
                text: "- 2026-12-01: Keep deployments green\n".into(),
                expected_revision: None,
            },
        )
        .await
        .expect("write note before archive");

        let mut rx = host.inner.cards_tx.subscribe();
        let archived_reply = run_cmd(
            &host,
            goat2_contracts::ClientFrame::ArchiveBot {
                req_id: "r-arch-1".into(),
                client_request_id: "c-arch-1".into(),
                bot_id: bot_id.clone(),
            },
        )
        .await
        .expect("archive member bot");
        let archived_profile = archived_reply.bot.expect("archived bot profile");
        assert!(archived_profile.archived_at.is_some());
        assert_eq!(archived_reply.bot_id, Some(bot_id.clone()));
        assert_eq!(archived_reply.thread_id, Some(thread_id.clone()));
        assert!(
            host.inner
                .store
                .card(&thread_id)
                .expect("session thread kept")
                .archived_at
                .is_some()
        );

        let mut saw_archived_broadcast = false;
        while let Ok(update) = rx.try_recv() {
            if let CardUpdate::BotChanged(b) = update
                && b.bot_id == bot_id
                && b.archived_at.is_some()
            {
                saw_archived_broadcast = true;
            }
        }
        assert!(
            saw_archived_broadcast,
            "expected BotChanged broadcast on archive"
        );

        // Read-only history still works while archived.
        let notes = run_cmd(
            &host,
            goat2_contracts::ClientFrame::ListBotNotes {
                req_id: "r-notes-read".into(),
                client_request_id: "c-notes-read".into(),
                bot_id: bot_id.clone(),
            },
        )
        .await
        .expect("list_bot_notes still succeeds while archived");
        assert!(
            notes
                .notes
                .expect("notes")
                .notes
                .iter()
                .any(|n| n.text.contains("Keep deployments green"))
        );

        // Mutations on an archived bot are refused.
        for (label, frame) in [
            (
                "update_bot",
                goat2_contracts::ClientFrame::UpdateBot {
                    req_id: "r-upd-arch".into(),
                    client_request_id: "c-upd-arch".into(),
                    bot_id: bot_id.clone(),
                    name: Some("Renamed".into()),
                    purpose: None,
                    face: None,
                    default_model_selection: None,
                    instructions: None,
                },
            ),
            (
                "write_bot_notes",
                goat2_contracts::ClientFrame::WriteBotNotes {
                    req_id: "r-wnote-arch".into(),
                    client_request_id: "c-wnote-arch".into(),
                    bot_id: bot_id.clone(),
                    text: "- 2026-12-01: Should fail\n".into(),
                    expected_revision: None,
                },
            ),
            (
                "send_input",
                goat2_contracts::ClientFrame::SendInput {
                    req_id: "r-send-arch".into(),
                    client_request_id: "c-send-arch".into(),
                    thread_id: thread_id.clone(),
                    text: "hello archived bot".into(),
                    mode: goat2_contracts::InputMode::Followup,
                    attachments: None,
                    workspace_strategy: None,
                },
            ),
            (
                "resume_queue",
                goat2_contracts::ClientFrame::ResumeQueue {
                    req_id: "r-resq-arch".into(),
                    client_request_id: "c-resq-arch".into(),
                    thread_id: thread_id.clone(),
                },
            ),
            (
                "unarchive_thread",
                goat2_contracts::ClientFrame::ArchiveThread {
                    req_id: "r-unarch-thr".into(),
                    client_request_id: "c-unarch-thr".into(),
                    thread_id: thread_id.clone(),
                    archived: false,
                },
            ),
        ] {
            let err = run_cmd(&host, frame).await.unwrap_err();
            assert_eq!(err.reason, "not_allowed", "{label}");
        }

        // Routing skips archived bot parents.
        let worker_card = crate::core::commands::create_thread(
            &host,
            None,
            crate::core::commands::NewThread {
                project_id: None,
                kind: goat2_contracts::ThreadKind::Worker,
                title: "Worker".into(),
                bot_id: None,
                parent: Some(goat2_contracts::ParentRef {
                    thread_id: thread_id.clone(),
                    by_item_id: goat2_contracts::ItemId::new("item-worker-1"),
                }),
                launched_by: None,
                side_chat_of: None,
                engine: crate::core::commands::engine_config(
                    &member.default_model_selection,
                    goat2_contracts::RuntimeMode::FullAccess,
                    "/tmp".into(),
                ),
            },
        )
        .expect("create worker");
        let req: goat2_contracts::RequestOpened = serde_json::from_value(serde_json::json!({
            "requestId": "req-worker-1",
            "runId": null,
            "itemId": null,
            "kind": "question",
            "summary": "Need decision"
        }))
        .expect("construct RequestOpened");
        super::super::routing::opened(host.clone(), worker_card.id.clone(), req.clone()).await;
        let item_id = super::super::decisions::item_id(&worker_card.id, &req);
        assert!(
            super::super::routing::route(&host, &item_id).is_none(),
            "archived bot parent must not receive routed worker decisions"
        );

        // Reloading Host from disk preserves archived_at.
        host.shutdown().await;
        drop(host);
        let host = open_test_host(dir.path()).await;
        let reloaded = host.bot(&bot_id).expect("bot survives restart");
        assert!(reloaded.archived_at.is_some());
        host.shutdown().await;
    }

    #[tokio::test]
    async fn member_bot_restore_resumes_only_archive_paused_routines_and_reenables_edits() {
        use crate::scheduled_tasks::{CreateTaskRequest, StoredNotificationPolicy, StoredSchedule};

        let dir = tempfile::tempdir().unwrap();
        let host = open_test_host(dir.path()).await;
        let member = create_member_bot(&host, "member-rest", "Routine Bot").await;
        let bot_id = member.bot_id.clone();
        let thread_id = member.session_thread_id.clone();

        // Attach two scheduled tasks to the bot's session thread: one enabled, one manually disabled.
        let enabled_task = host
            .scheduled_tasks()
            .create_task(CreateTaskRequest {
                project_id: "proj-1".into(),
                title: "Enabled routine".into(),
                prompt: "Check status".into(),
                enabled: true,
                bound_thread_id: Some(thread_id.as_str().to_owned()),
                fresh_session: false,
                schedule: StoredSchedule::Interval { every_ms: 60_000 },
                notification_policy: StoredNotificationPolicy::AllRuns,
                webhook_secret: None,
                webhook_signature_secret_ref: None,
                creator_model_selection: None,
                creator_runtime_mode: None,
                creator_cwd: None,
            })
            .expect("create enabled task");
        let disabled_task = host
            .scheduled_tasks()
            .create_task(CreateTaskRequest {
                project_id: "proj-1".into(),
                title: "Disabled routine".into(),
                prompt: "Manual check".into(),
                enabled: false,
                bound_thread_id: Some(thread_id.as_str().to_owned()),
                fresh_session: false,
                schedule: StoredSchedule::Interval { every_ms: 60_000 },
                notification_policy: StoredNotificationPolicy::AllRuns,
                webhook_secret: None,
                webhook_signature_secret_ref: None,
                creator_model_selection: None,
                creator_runtime_mode: None,
                creator_cwd: None,
            })
            .expect("create disabled task");

        run_cmd(
            &host,
            goat2_contracts::ClientFrame::ArchiveBot {
                req_id: "r-arch-r".into(),
                client_request_id: "c-arch-r".into(),
                bot_id: bot_id.clone(),
            },
        )
        .await
        .expect("archive member bot");

        assert!(
            !host
                .scheduled_tasks()
                .get_task(&enabled_task.scheduled_task_id)
                .unwrap()
                .unwrap()
                .enabled
        );
        assert!(
            !host
                .scheduled_tasks()
                .get_task(&disabled_task.scheduled_task_id)
                .unwrap()
                .unwrap()
                .enabled
        );

        // Reload across restart, then restore.
        host.shutdown().await;
        drop(host);
        let host = open_test_host(dir.path()).await;

        let mut rx = host.inner.cards_tx.subscribe();
        let restored_reply = run_cmd(
            &host,
            goat2_contracts::ClientFrame::RestoreBot {
                req_id: "r-rest-1".into(),
                client_request_id: "c-rest-1".into(),
                bot_id: bot_id.clone(),
            },
        )
        .await
        .expect("restore member bot");
        assert!(
            restored_reply
                .bot
                .expect("restored profile")
                .archived_at
                .is_none()
        );
        assert!(
            host.inner
                .store
                .card(&thread_id)
                .expect("session thread exists")
                .archived_at
                .is_none()
        );
        let mut saw_restored_broadcast = false;
        while let Ok(update) = rx.try_recv() {
            if let CardUpdate::BotChanged(b) = update
                && b.bot_id == bot_id
                && b.archived_at.is_none()
            {
                saw_restored_broadcast = true;
            }
        }
        assert!(
            saw_restored_broadcast,
            "expected BotChanged broadcast on restore"
        );

        assert!(
            host.scheduled_tasks()
                .get_task(&enabled_task.scheduled_task_id)
                .unwrap()
                .unwrap()
                .enabled,
            "routine paused by archive must be re-enabled on restore"
        );
        assert!(
            !host
                .scheduled_tasks()
                .get_task(&disabled_task.scheduled_task_id)
                .unwrap()
                .unwrap()
                .enabled,
            "manually disabled routine must remain disabled on restore"
        );

        // Editing, notes writing, and sending input work again after restore.
        for (label, frame) in [
            (
                "update_bot",
                goat2_contracts::ClientFrame::UpdateBot {
                    req_id: "r-upd-restored".into(),
                    client_request_id: "c-upd-restored".into(),
                    bot_id: bot_id.clone(),
                    name: Some("Routine Bot Restored".into()),
                    purpose: None,
                    face: None,
                    default_model_selection: None,
                    instructions: None,
                },
            ),
            (
                "write_bot_notes",
                goat2_contracts::ClientFrame::WriteBotNotes {
                    req_id: "r-wnote-restored".into(),
                    client_request_id: "c-wnote-restored".into(),
                    bot_id: bot_id.clone(),
                    text: "- 2026-12-01: Restored and active\n".into(),
                    expected_revision: None,
                },
            ),
            (
                "send_input",
                goat2_contracts::ClientFrame::SendInput {
                    req_id: "r-send-restored".into(),
                    client_request_id: "c-send-restored".into(),
                    thread_id: thread_id.clone(),
                    text: "hello restored bot".into(),
                    mode: goat2_contracts::InputMode::Followup,
                    attachments: None,
                    workspace_strategy: None,
                },
            ),
        ] {
            run_cmd(&host, frame)
                .await
                .unwrap_or_else(|e| panic!("{label} failed after restore: {e:?}"));
        }
        host.shutdown().await;
    }

    #[tokio::test]
    async fn member_bot_delete_requires_archive_and_removes_all_state_across_restart() {
        use crate::scheduled_tasks::{CreateTaskRequest, StoredNotificationPolicy, StoredSchedule};

        let dir = tempfile::tempdir().unwrap();
        let host = open_test_host(dir.path()).await;
        let member = create_member_bot(&host, "member-del", "Cleanup Bot").await;
        let bot_id = member.bot_id.clone();
        let thread_id = member.session_thread_id.clone();

        run_cmd(
            &host,
            goat2_contracts::ClientFrame::WriteBotNotes {
                req_id: "r-note-del".into(),
                client_request_id: "c-note-del".into(),
                bot_id: bot_id.clone(),
                text: "- 2026-12-01: Temporary note\n".into(),
                expected_revision: None,
            },
        )
        .await
        .expect("write note");

        let task = host
            .scheduled_tasks()
            .create_task(CreateTaskRequest {
                project_id: "proj-1".into(),
                title: "Bot routine".into(),
                prompt: "Check status".into(),
                enabled: true,
                bound_thread_id: Some(thread_id.as_str().to_owned()),
                fresh_session: false,
                schedule: StoredSchedule::Interval { every_ms: 60_000 },
                notification_policy: StoredNotificationPolicy::AllRuns,
                webhook_secret: None,
                webhook_signature_secret_ref: None,
                creator_model_selection: None,
                creator_runtime_mode: None,
                creator_cwd: None,
            })
            .expect("create task");

        // Active member bot CANNOT be deleted directly (archive-first guard).
        let direct_delete_err = run_cmd(
            &host,
            goat2_contracts::ClientFrame::DeleteBot {
                req_id: "r-del-active".into(),
                client_request_id: "c-del-active".into(),
                bot_id: bot_id.clone(),
            },
        )
        .await
        .unwrap_err();
        assert_eq!(direct_delete_err.reason, "not_allowed");
        assert!(host.bot(&bot_id).is_some());
        assert!(
            dir.path()
                .join("bots")
                .join(format!("{bot_id}.json"))
                .exists()
        );

        // Archive first, then permanently delete.
        run_cmd(
            &host,
            goat2_contracts::ClientFrame::ArchiveBot {
                req_id: "r-arch-del".into(),
                client_request_id: "c-arch-del".into(),
                bot_id: bot_id.clone(),
            },
        )
        .await
        .expect("archive before delete");

        let mut rx = host.inner.cards_tx.subscribe();
        let deleted_reply = run_cmd(
            &host,
            goat2_contracts::ClientFrame::DeleteBot {
                req_id: "r-del-1".into(),
                client_request_id: "c-del-1".into(),
                bot_id: bot_id.clone(),
            },
        )
        .await
        .expect("delete archived member bot");
        assert_eq!(deleted_reply.bot_id, Some(bot_id.clone()));
        assert_eq!(deleted_reply.thread_id, Some(thread_id.clone()));

        // Verify profile file, bot directory, scheduled tasks, session thread, and memory are gone.
        assert!(host.bot(&bot_id).is_none());
        assert!(!host.bots_snapshot().iter().any(|b| b.bot_id == bot_id));
        assert!(
            !dir.path()
                .join("bots")
                .join(format!("{bot_id}.json"))
                .exists()
        );
        assert!(!dir.path().join("bots").join(bot_id.as_str()).exists());
        assert!(host.inner.store.card(&thread_id).is_none());
        assert!(
            host.scheduled_tasks()
                .get_task(&task.scheduled_task_id)
                .unwrap()
                .is_none()
        );

        let mut saw_bot_removed = false;
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
        while !saw_bot_removed {
            let update = tokio::time::timeout_at(deadline, rx.recv())
                .await
                .expect("BotRemoved broadcast")
                .expect("cards channel open");
            if let CardUpdate::BotRemoved {
                bot_id: ref removed_id,
            } = update
            {
                saw_bot_removed = removed_id == &bot_id;
            }
        }
        assert!(saw_bot_removed);

        // Reloading Host from disk does NOT resurrect the deleted bot.
        host.shutdown().await;
        drop(host);
        let host = open_test_host(dir.path()).await;
        assert!(host.bot(&bot_id).is_none());
        assert!(host.inner.store.card(&thread_id).is_none());
        host.shutdown().await;
    }

    #[tokio::test]
    async fn mcp_thread_send_is_refused_for_archived_bot_and_succeeds_after_restore() {
        use crate::api::{Caller, ErrorCode, McpHost, SurfaceResult, ThreadSendArgs};

        let dir = tempfile::tempdir().unwrap();
        let host = open_test_host(dir.path()).await;
        let main_thread = host
            .bots_snapshot()
            .into_iter()
            .find(|b| b.role == goat2_contracts::BotRole::Main)
            .expect("main bot")
            .session_thread_id;

        // Mark main bot thread as having an active run so it is an authorized MCP caller.
        let run_id = goat2_contracts::RunId::new("run-caller-1");
        host.runtime_update(&main_thread, |rt| {
            rt.kind = Some(goat2_contracts::ThreadKind::Bot);
            rt.active_run = Some(run_id.clone());
            rt.session_alive = true;
            rt.process_generation = 1;
        });
        let caller = Caller {
            thread_id: main_thread.clone(),
            run_id,
            process_generation: 1,
            kind: goat2_contracts::ThreadKind::Bot,
        };

        // Create a member bot whose session thread is a launched child of the caller thread.
        let member = create_member_bot(&host, "member-mcp", "MCP Target Bot").await;
        let bot_id = member.bot_id.clone();
        let launched_bot_thread = crate::core::commands::create_thread(
            &host,
            None,
            crate::core::commands::NewThread {
                project_id: None,
                kind: goat2_contracts::ThreadKind::Bot,
                title: "MCP Target Bot".into(),
                bot_id: Some(bot_id.clone()),
                parent: Some(goat2_contracts::ParentRef {
                    thread_id: main_thread.clone(),
                    by_item_id: goat2_contracts::ItemId::new("item-launch-1"),
                }),
                launched_by: None,
                side_chat_of: None,
                engine: crate::core::commands::engine_config(
                    &member.default_model_selection,
                    goat2_contracts::RuntimeMode::FullAccess,
                    "/tmp".into(),
                ),
            },
        )
        .expect("create target bot thread")
        .id;
        super::registry::update_bot(&host, &bot_id, |b| {
            b.session_thread_id = launched_bot_thread.clone();
        })
        .expect("rebind session_thread_id");

        // Archive the member bot: MCP thread.send onto its session thread must be refused.
        super::archive_bot(&host, &bot_id)
            .await
            .expect("archive member bot");
        let denied = McpHost::thread_send(
            &host,
            &caller,
            ThreadSendArgs {
                thread_id: launched_bot_thread.clone(),
                host: None,
                text: "ping while archived".into(),
                mode: None,
                client_request_id: Some("mcp-send-archived".into()),
            },
        )
        .await;
        match denied {
            SurfaceResult::Error { error } => {
                assert_eq!(error.code, ErrorCode::PermissionDenied);
                assert_eq!(error.reason, "not_allowed");
            }
            other => panic!("expected PermissionDenied for archived bot, got {other:?}"),
        }

        // Restore the member bot: MCP thread.send onto its session thread now succeeds.
        super::restore_bot(&host, &bot_id)
            .await
            .expect("restore member bot");
        let allowed = McpHost::thread_send(
            &host,
            &caller,
            ThreadSendArgs {
                thread_id: launched_bot_thread.clone(),
                host: None,
                text: "ping after restore".into(),
                mode: None,
                client_request_id: Some("mcp-send-restored".into()),
            },
        )
        .await;
        assert!(
            matches!(allowed, SurfaceResult::Ok { .. }),
            "expected Ok after restore, got {allowed:?}"
        );
        host.shutdown().await;
    }

    #[tokio::test]
    async fn restore_bot_self_heals_leftover_archived_routines_and_keeps_manual_hold() {
        use crate::scheduled_tasks::{CreateTaskRequest, StoredNotificationPolicy, StoredSchedule};

        let dir = tempfile::tempdir().unwrap();
        let host = open_test_host(dir.path()).await;
        let member = create_member_bot(&host, "member-heal", "Heal Bot").await;
        let bot_id = member.bot_id.clone();
        let thread_id = member.session_thread_id.clone();

        let task = host
            .scheduled_tasks()
            .create_task(CreateTaskRequest {
                project_id: "proj-1".into(),
                title: "Heal routine".into(),
                prompt: "Check".into(),
                enabled: true,
                bound_thread_id: Some(thread_id.as_str().to_owned()),
                fresh_session: false,
                schedule: StoredSchedule::Interval { every_ms: 60_000 },
                notification_policy: StoredNotificationPolicy::AllRuns,
                webhook_secret: None,
                webhook_signature_secret_ref: None,
                creator_model_selection: None,
                creator_runtime_mode: None,
                creator_cwd: None,
            })
            .expect("create routine");

        // Place a manual queue hold BEFORE archiving to verify restore_bot respects it.
        host.set_queue_held(&thread_id, true);

        super::archive_bot(&host, &bot_id)
            .await
            .expect("archive member bot");
        assert!(
            !host
                .scheduled_tasks()
                .get_task(&task.scheduled_task_id)
                .unwrap()
                .unwrap()
                .enabled
        );
        let routines_file = super::archived_routines_path(&host, &bot_id).unwrap();
        assert!(routines_file.exists());
        assert!(
            !super::load_archived_routines(&host, &bot_id).held_queue_by_archive,
            "archive_bot must not claim ownership of a pre-existing manual queue hold"
        );

        // Simulate a partial prior restore where archived_at was cleared on the profile while
        // archived-routines.json and the archived session thread were left behind.
        super::registry::update_bot(&host, &bot_id, |b| b.archived_at = None)
            .expect("clear archived_at to simulate partial state");
        assert!(host.bot(&bot_id).unwrap().archived_at.is_none());
        assert!(
            host.inner
                .store
                .card(&thread_id)
                .unwrap()
                .archived_at
                .is_some()
        );

        // Calling restore_bot even on an already-active profile self-heals everything!
        let reply = super::restore_bot(&host, &bot_id)
            .await
            .expect("self-healing restore_bot");
        assert!(reply.bot.unwrap().archived_at.is_none());
        assert!(
            host.inner
                .store
                .card(&thread_id)
                .unwrap()
                .archived_at
                .is_none(),
            "session thread must be unarchived by self-healing restore"
        );
        assert!(
            host.scheduled_tasks()
                .get_task(&task.scheduled_task_id)
                .unwrap()
                .unwrap()
                .enabled,
            "leftover archived routine must be resumed by self-healing restore"
        );
        assert!(
            !routines_file.exists(),
            "archived-routines.json must be removed after draining"
        );
        assert!(
            host.is_queue_held(&thread_id),
            "pre-existing manual queue hold must not be cleared by restore_bot"
        );
        host.shutdown().await;
    }

    #[tokio::test]
    async fn concurrent_restore_and_delete_serialize_under_lifecycle_lock() {
        let dir = tempfile::tempdir().unwrap();
        let host = open_test_host(dir.path()).await;
        let member = create_member_bot(&host, "member-race", "Race Bot").await;
        let bot_id = member.bot_id.clone();
        let thread_id = member.session_thread_id.clone();

        super::archive_bot(&host, &bot_id)
            .await
            .expect("archive before race");

        let (restore_res, delete_res) = tokio::join!(
            super::restore_bot(&host, &bot_id),
            super::delete_bot(&host, &bot_id),
        );

        match (restore_res, delete_res) {
            (Ok(_), Err(del_err)) => {
                // Restore won first -> bot is active, thread is intact, delete was rejected.
                assert_eq!(del_err.reason, "not_allowed");
                let bot = host.bot(&bot_id).expect("restored bot exists");
                assert!(bot.archived_at.is_none());
                assert!(
                    host.inner.store.card(&thread_id).is_some(),
                    "restored bot must still have its session thread"
                );
                // Clean up by archiving and deleting so we also test lifecycle lock cleanup.
                super::archive_bot(&host, &bot_id).await.unwrap();
                super::delete_bot(&host, &bot_id).await.unwrap();
            }
            (Err(rest_err), Ok(_)) => {
                // Delete won first -> bot and thread are gone, restore saw bot_not_found.
                assert_eq!(rest_err.reason, "bot_not_found");
                assert!(host.bot(&bot_id).is_none());
                assert!(host.inner.store.card(&thread_id).is_none());
            }
            (r, d) => panic!(
                "concurrent restore_bot and delete_bot violated serialization: restore={r:?}, delete={d:?}"
            ),
        }

        // Lifecycle lock map entry must be cleaned up after delete_bot completes.
        assert!(
            !super::BOT_LIFECYCLE_LOCKS
                .lock()
                .unwrap()
                .contains_key(&bot_id),
            "deleted bot's lifecycle lock entry should be removed"
        );
        host.shutdown().await;
    }

    #[tokio::test]
    async fn unified_bot_notes_integrate_commands_mcp_brief_and_legacy_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let host = open_test_host(dir.path()).await;

        let bot = host.bots_snapshot()[0].clone();
        let caller = crate::api::Caller {
            thread_id: bot.session_thread_id.clone(),
            run_id: goat2_contracts::RunId::new("run-bot-notes-1"),
            process_generation: 1,
            kind: goat2_contracts::ThreadKind::Bot,
        };

        // 1. Seed notes ONLY in legacy `bots/<id>/MEMORY.md` (with enough filler lines so the
        //    oldest CJK note falls outside the 6,000-unit standing tail and must be recalled!).
        let legacy_path = crate::bot::notes::legacy_notes_path(dir.path(), bot.bot_id.as_str());
        std::fs::create_dir_all(legacy_path.parent().unwrap()).unwrap();
        let mut legacy_body = String::from(crate::bot::notes::NOTES_HEADER);
        legacy_body
            .push_str("- 2026-01-05: 東京サーバーのリリース前に必ずスモークテストを実行する。\n");
        for i in 0..160 {
            legacy_body.push_str(&format!(
                "- 2026-02-01: filler standing note entry number {i:03} keeping the recent window full\n"
            ));
        }
        std::fs::write(&legacy_path, &legacy_body).unwrap();
        let canonical_path = crate::bot::notes::notes_path(dir.path(), bot.bot_id.as_str());
        assert!(!canonical_path.exists());

        // 2. `bot::commands::list_bot_notes` reads legacy fallback cleanly.
        let listed = super::list_bot_notes(&host, &bot.bot_id)
            .await
            .expect("list legacy via command")
            .notes
            .expect("notes payload");
        assert_eq!(listed.notes.len(), 161);
        let legacy_rev = listed.revision.clone().expect("legacy revision");

        // 3. `bot::brief::build_with_handoff` & `bot::brief::worker_prefix` & `bot::mcp::notes_read`
        //    all read legacy fallback AND recall the older Japanese note via the unified CJK index!
        let (brief_text, record) = crate::bot::brief::build_with_handoff(
            &host,
            &bot,
            "スモークテストの手順を教えて",
            "スモークテスト",
            &[],
            None,
        );
        assert!(
            brief_text.contains("スモークテストを実行する"),
            "bot brief must recall older CJK note from legacy path via unified index"
        );
        assert!(
            !record.standing_notes.contains("スモークテスト"),
            "older note belongs to matched recall, not standing tail"
        );
        let worker_brief = crate::bot::brief::worker_prefix(
            &host,
            &bot,
            "東京サーバーのスモークテスト確認",
            &goat2_contracts::ThreadId::new("worker-cjk-1"),
        );
        assert!(worker_brief.contains("スモークテストを実行する"));

        let mcp_read = crate::bot::mcp::notes_read(
            &host,
            &caller,
            crate::api::BotNotesReadArgs {
                query: Some("スモークテスト".into()),
            },
        )
        .await;
        let crate::api::SurfaceResult::Ok { value, .. } = mcp_read else {
            panic!("expected Ok from notes_read: {mcp_read:?}");
        };
        assert!(
            value["matched"]
                .as_str()
                .unwrap_or_default()
                .contains("スモークテストを実行する")
        );
        assert_eq!(value["revision"].as_str(), Some(legacy_rev.as_str()));

        // 4. `bot::mcp::notes_change` refuses secrets and migrates clean writes to canonical path.
        let secret_save = crate::bot::mcp::notes_change(
            &host,
            &caller,
            crate::api::BotNotesChangeArgs {
                note: "Save ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".into(),
                replaces: None,
                client_request_id: Some("sec-1".into()),
            },
        )
        .await;
        assert!(matches!(
            secret_save,
            crate::api::SurfaceResult::Error { ref error }
                if error.reason == "memory_secret_refused"
        ));
        assert!(!canonical_path.exists());

        let saved = crate::bot::mcp::notes_change(
            &host,
            &caller,
            crate::api::BotNotesChangeArgs {
                note: "Deploy releases on Tuesdays".into(),
                replaces: None,
                client_request_id: Some("save-1".into()),
            },
        )
        .await;
        let crate::api::SurfaceResult::Ok {
            value: saved_val, ..
        } = saved
        else {
            panic!("expected Ok from notes_change: {saved:?}");
        };
        assert_eq!(saved_val["saved"], serde_json::json!(true));
        assert!(
            canonical_path.is_file(),
            "notes_change must write to canonical memory/bots/<id>/MEMORY.md"
        );

        // 5. `bot::commands::write_bot_notes` enforces optimistic revision, refuses secrets,
        //    and replaces/deletes notes cleanly on the canonical file.
        let stale =
            super::write_bot_notes(&host, &bot.bot_id, "stale edit".into(), Some(legacy_rev))
                .await
                .expect_err("stale legacy revision must be rejected after migration");
        assert_eq!(stale.reason, "notes_changed");

        let current_rev = super::list_bot_notes(&host, &bot.bot_id)
            .await
            .unwrap()
            .notes
            .unwrap()
            .revision
            .unwrap();

        let secret_cmd = super::write_bot_notes(
            &host,
            &bot.bot_id,
            "- 2026-12-02: ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789\n".into(),
            Some(current_rev.clone()),
        )
        .await
        .expect_err("secret write via command must be refused");
        assert_eq!(secret_cmd.reason, "invalid_request");

        let replaced_text = format!(
            "{}- 2026-12-02: Deploy releases on Wednesdays\n",
            crate::bot::notes::NOTES_HEADER
        );
        let written = super::write_bot_notes(&host, &bot.bot_id, replaced_text, Some(current_rev))
            .await
            .expect("write canonical notes via command")
            .notes
            .unwrap();
        assert_eq!(written.notes.len(), 1);
        assert_eq!(written.notes[0].text, "Deploy releases on Wednesdays");
        assert!(
            crate::bot::brief::current_standing_notes(&host, &bot)
                .unwrap_or_default()
                .contains("Deploy releases on Wednesdays")
        );

        // Delete all notes: canonical file stays empty and legacy notes do not return.
        let deleted = super::write_bot_notes(&host, &bot.bot_id, String::new(), written.revision)
            .await
            .expect("delete notes")
            .notes
            .unwrap();
        assert!(deleted.notes.is_empty());
        assert!(
            crate::bot::brief::current_standing_notes(&host, &bot)
                .unwrap_or_default()
                .is_empty()
        );

        // 6. Deleting an archived member bot removes canonical `memory/bots/<id>/MEMORY.md`
        //    and clears its search index partition.
        let member = create_member_bot(&host, "member-notes-del", "Temp Notes Bot").await;
        let member_notes_path = crate::bot::notes::notes_path(dir.path(), member.bot_id.as_str());
        super::write_bot_notes(
            &host,
            &member.bot_id,
            format!(
                "{}- 2026-12-02: Remember quarterly cleanup tokenless note\n",
                crate::bot::notes::NOTES_HEADER
            ),
            None,
        )
        .await
        .expect("write member bot notes");
        assert!(member_notes_path.is_file());
        assert!(
            !host
                .inner
                .memory
                .bot_notes()
                .search_bot_notes(member.bot_id.as_str(), "quarterly", 5)
                .unwrap()
                .hits
                .is_empty()
        );
        super::archive_bot(&host, &member.bot_id).await.unwrap();
        super::delete_bot(&host, &member.bot_id).await.unwrap();
        assert!(
            !member_notes_path.exists(),
            "deleted bot's canonical memory/bots/<id>/MEMORY.md must be removed"
        );
        assert!(
            host.inner
                .memory
                .bot_notes()
                .search_bot_notes(member.bot_id.as_str(), "quarterly", 5)
                .unwrap()
                .hits
                .is_empty(),
            "deleted bot's notes index partition must be cleared"
        );

        host.shutdown().await;
    }
}

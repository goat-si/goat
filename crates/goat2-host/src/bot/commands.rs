//! Bot commands from the UI (contracts step 2): `update_bot`, `list_bot_notes`, `write_bot_notes`,
//! `mark_read`. The core command handler (dedupe by clientRequestId) calls in here.

use goat2_contracts::{BotFace, BotId, ModelSelection, ThreadId};

use super::{attention, mcp::NOTES_LOCK, notes, registry};
use crate::api::{CommandReply, CommandValue, Reason, command_error};
use crate::core::Host;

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
fn notes_path(host: &Host, bot_id: &BotId) -> Result<std::path::PathBuf, crate::api::CommandError> {
    host.bot(bot_id)
        .ok_or_else(|| command_error(Reason::BotNotFound, "bot not found"))?;
    Ok(notes::notes_path(&host.options().data_dir, bot_id.as_str()))
}

pub(crate) async fn list_bot_notes(host: &Host, bot_id: &BotId) -> CommandReply {
    let path = notes_path(host, bot_id)?;
    let listed = tokio::task::spawn_blocking(move || notes::list(&path))
        .await
        .map_err(|e| command_error(Reason::Internal, e.to_string()))?
        .map_err(|e| command_error(Reason::Internal, e.to_string()))?;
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
    let path = notes_path(host, bot_id)?;
    // Synchronous under the lock: a dropped request cannot leave the write running unlocked.
    let written = {
        let _writer = NOTES_LOCK.lock().expect("notes lock");
        notes::write(&path, &text, expected_revision.as_deref())
    };
    match written {
        Ok(()) => {}
        Err(notes::WriteError::Changed) => {
            return Err(command_error(
                Reason::NotesChanged,
                "the notes changed since you opened them; reload and edit again",
            ));
        }
        Err(notes::WriteError::TooLarge) => {
            return Err(command_error(
                Reason::PayloadTooLarge,
                "notes are larger than 256 KiB",
            ));
        }
        Err(notes::WriteError::Io(e)) => {
            return Err(command_error(Reason::Internal, e.to_string()));
        }
    }
    let listed = tokio::task::spawn_blocking(move || notes::list(&path))
        .await
        .map_err(|e| command_error(Reason::Internal, e.to_string()))?
        .map_err(|e| command_error(Reason::Internal, e.to_string()))?;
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
}

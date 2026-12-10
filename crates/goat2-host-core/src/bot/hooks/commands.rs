//! Host-core's side of `crate::bot::commands` (goat2-host-bot): the `update_bot` change, the pure checks
//! and the read mark (host-wide, over [crate::bot::attention]), and the bot commands from the UI.

use goat2_contracts::{BotFace, BotId, CommandError, CommandValue, ModelSelection, ThreadId};

use crate::api::{CommandReply, Reason, command_error};
use crate::bot::attention;
use crate::core::Host;

/// `update_bot` fields (None = unchanged; `instructions: Some("")` clears them).
pub struct BotChange {
    pub name: Option<String>,
    pub purpose: Option<String>,
    pub face: Option<BotFace>,
    pub default_model_selection: Option<ModelSelection>,
    pub instructions: Option<String>,
    pub capabilities: Option<goat2_contracts::bot::BotSessionCapabilities>,
    /// `update_bot.tools` ([super::tools]); None = unchanged.
    pub tools: Option<goat2_contracts::BotTools>,
    /// Replaces `BotProfile.approved_fallbacks` when present.
    pub approved_fallbacks: Option<Vec<goat2_contracts::ApprovedFallback>>,
    /// `update_bot.runtimeMode`: the bot thread's runtime mode, applied to its own thread and
    /// saved as `BotProfile.runtime_mode`; None = unchanged.
    pub runtime_mode: Option<goat2_contracts::RuntimeMode>,
}

/// Why a bot's backup models refuse a change, for a person.
pub fn backups_refused(why: &str) -> String {
    format!("the bot's backup models do not fit this model: {why}; change or remove them first")
}

/// A bot's runtime mode must be one this host knows: an unknown one has no approval policy, so it
/// is refused before anything changes (a thread created by this host never runs one).
#[allow(clippy::result_large_err)] // reason: the contracts CommandError, as core/commands.rs change()
pub fn check_bot_runtime_mode(
    mode: Option<&goat2_contracts::RuntimeMode>,
) -> Result<(), crate::api::CommandError> {
    match mode {
        Some(goat2_contracts::RuntimeMode::Unknown(other)) => Err(command_error(
            Reason::InvalidRequest,
            format!("unknown runtime mode {other}"),
        )),
        _ => Ok(()),
    }
}

/// Moves the bot's own thread to `mode` through its actor (as `change_thread` does), unless it
/// The runtime mode a bot's thread runs with now. A profile saves this (never the mode a request
/// asked for), so concurrent changes settle on what the thread actually took.
pub fn thread_runtime_mode(
    host: &Host,
    thread_id: &goat2_contracts::ThreadId,
) -> Option<goat2_contracts::RuntimeMode> {
    host.store()
        .card(thread_id)
        .map(|card| card.engine.runtime_mode)
}

#[allow(clippy::result_large_err)] // the contracts CommandError, as core/commands.rs change()
pub fn mark_read(host: &Host, thread: &ThreadId, seq: u64) -> CommandReply {
    attention::mark_read(host, thread, seq)
        .ok_or_else(|| command_error(Reason::ThreadNotFound, "thread not found"))?;
    // A subscriber whose link was down now (a phone, another machine's card link) resumes from a
    // cursor this cardSeq-less change is at or past: it is sent again then (ws cards_answer).
    // Recorded before the publish, so a subscriber starting between the two cannot miss both.
    host.note_read_refreshed(thread);
    // Published under the thread's publish lock, so never after a delete's CardRemoved.
    host.publish_refreshed(thread);
    Ok(CommandValue {
        thread_id: Some(thread.clone()),
        ..Default::default()
    })
}

pub(crate) async fn apply_bot_model_selection(
    host: &Host,
    thread_id: &ThreadId,
    selection: &ModelSelection,
) -> Result<ModelSelection, CommandError> {
    host.bot_runtime()
        .apply_bot_model_selection(host, thread_id, selection)
        .await
}

pub(crate) async fn update_bot_with_memory_isolation(
    host: &Host,
    bot_id: &BotId,
    change: BotChange,
    exclude_shared_memory: Option<bool>,
) -> CommandReply {
    host.bot_runtime()
        .update_bot_with_memory_isolation(host, bot_id, change, exclude_shared_memory)
        .await
}

pub(crate) async fn archive_bot(host: &Host, bot_id: &BotId) -> CommandReply {
    host.bot_runtime().archive_bot(host, bot_id).await
}

pub(crate) async fn restore_bot(host: &Host, bot_id: &BotId) -> CommandReply {
    host.bot_runtime().restore_bot(host, bot_id).await
}

pub(crate) async fn delete_bot(host: &Host, bot_id: &BotId) -> CommandReply {
    host.bot_runtime().delete_bot(host, bot_id).await
}

pub(crate) async fn list_bot_notes(host: &Host, bot_id: &BotId) -> CommandReply {
    host.bot_runtime().list_bot_notes(host, bot_id).await
}

pub(crate) async fn write_bot_notes(
    host: &Host,
    bot_id: &BotId,
    text: String,
    expected_revision: Option<String>,
) -> CommandReply {
    host.bot_runtime()
        .write_bot_notes(host, bot_id, text, expected_revision)
        .await
}

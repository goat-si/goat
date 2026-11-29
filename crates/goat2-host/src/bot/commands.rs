//! Bot commands from the UI (contracts step 2): `update_bot`. The core's command handler (dedupe
//! by clientRequestId) calls in here.

use goat2_contracts::{BotFace, BotId, ModelSelection};

use super::registry;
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
#[allow(clippy::result_large_err)] // the contracts CommandError, as core/commands.rs change()
pub(crate) fn update_bot(host: &Host, bot_id: &BotId, change: BotChange) -> CommandReply {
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
    // A new default model moves the bot's own thread first, with change_thread's provider
    // checks (a started thread cannot change provider); the profile follows only once the
    // thread took it, so a refusal or a failed write changes neither.
    if let Some(selection) = &change.default_model_selection {
        let provider_instance_id =
            crate::core::commands::provider_change(host, &bot.session_thread_id, selection)?;
        host.append(
            &bot.session_thread_id,
            vec![goat2_contracts::LogEvent::ThreadChanged(Box::new(
                goat2_contracts::ThreadChanged {
                    model_selection: Some(selection.clone()),
                    provider_instance_id,
                    ..Default::default()
                },
            ))],
        )
        .map_err(|e| command_error(Reason::Internal, e.to_string()))?;
    }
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
        if let Some(selection) = change.default_model_selection {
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

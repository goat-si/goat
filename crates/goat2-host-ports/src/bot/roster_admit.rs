//! Pure roster command classification for Hub admission (moved from `goat2-host-core`, host free).

use goat2_contracts::{BotId, ThreadId};

use crate::api::Command;

/// Whether a command publishes a roster change when the host is Hub-managed.
pub fn command_publishes(frame: &Command) -> bool {
    matches!(
        frame,
        Command::CreateBot { .. }
            | Command::ArchiveBot { .. }
            | Command::RestoreBot { .. }
            | Command::DeleteBot { .. }
            | Command::ResolveBotProposal { accept: true, .. }
    )
}

/// How Hub roster admission evaluates a command frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdmitTarget<'a> {
    /// Command is not subject to roster admission.
    Skip,
    /// Command requires an installed Hub roster view.
    RequireView,
    /// Remote restore/delete must check the archived roster entry for `bot_id`.
    RemoteArchive {
        bot_id: &'a BotId,
        allow_published: bool,
    },
    /// Command targets a bot directly by ID.
    Bot(BotId),
    /// Command targets a thread that may belong to a bot.
    Thread(&'a ThreadId),
}

/// Classify a command frame for Hub roster admission.
pub fn admit_target(frame: &Command, local: bool) -> AdmitTarget<'_> {
    match frame {
        Command::UpdateBot { bot_id, .. }
        | Command::ResetBotMemory { bot_id, .. }
        | Command::BotChatTab { bot_id, .. }
        | Command::ListBotWork { bot_id, .. }
        | Command::ListBotNotes { bot_id, .. }
        | Command::WriteBotNotes { bot_id, .. } => AdmitTarget::Bot(bot_id.clone()),
        Command::MemoryEffectivePrompt {
            bot_id: Some(id), ..
        } => AdmitTarget::Bot(BotId::new(id)),
        Command::RestoreBot { bot_id, .. } | Command::DeleteBot { bot_id, .. } if !local => {
            AdmitTarget::RemoteArchive {
                bot_id,
                allow_published: matches!(frame, Command::RestoreBot { .. }),
            }
        }
        Command::CreateBot { .. }
        | Command::ListBotProposals { .. }
        | Command::ResolveBotProposal { .. }
        | Command::ArchiveBot { .. }
        | Command::RestoreBot { .. }
        | Command::DeleteBot { .. } => AdmitTarget::RequireView,
        // Stop always reaches the bots, as for one thread.
        Command::BotExchangeAction {
            action: goat2_contracts::BotExchangeActionKnown::Stop,
            ..
        } => AdmitTarget::Skip,
        Command::BotExchangeAction { thread_id, .. }
        | Command::ChangeThread { thread_id, .. }
        | Command::ClearSession { thread_id, .. }
        | Command::RewindBranch { thread_id, .. }
        | Command::SwitchBranch { thread_id, .. }
        | Command::DeleteThread { thread_id, .. }
        | Command::ArchiveThread { thread_id, .. }
        | Command::ResumeQueue { thread_id, .. }
        | Command::HoldQueue { thread_id, .. }
        | Command::EditQueued { thread_id, .. }
        | Command::ListQueued { thread_id, .. }
        | Command::CancelQueued { thread_id, .. }
        | Command::ReorderQueued { thread_id, .. }
        | Command::PromoteToSteer { thread_id, .. }
        | Command::RetryThread { thread_id, .. }
        | Command::GoalControl { thread_id, .. }
        | Command::BotExchangeList { thread_id, .. }
        | Command::BotExchangeRead { thread_id, .. }
        | Command::ResolveRequest { thread_id, .. }
        | Command::SendChatApproval { thread_id, .. } => AdmitTarget::Thread(thread_id),
        _ => AdmitTarget::Skip,
    }
}

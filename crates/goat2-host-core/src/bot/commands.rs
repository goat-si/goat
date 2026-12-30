//! Bot commands from the UI (contracts step 2): `update_bot`, `list_bot_notes`, `write_bot_notes`,
//! `mark_read`, plus bot lifecycle (`archive_bot`, `restore_bot`, `delete_bot`). The core command
//! handler (dedupe by clientRequestId) calls in here.

use goat2_contracts::BotProfile;

#[cfg(test)]
use super::attention;
use super::registry;
use crate::api::{CommandError, CommandValue, Reason, command_error};

mod lifecycle;
mod notes_ops;
pub(crate) mod roster;
mod update;

#[cfg(test)]
mod tests;

#[cfg(test)]
use lifecycle::{BOT_LIFECYCLE_LOCKS, archived_routines_path, load_archived_routines};
pub use lifecycle::{archive_bot, delete_bot, lock_bot_lifecycle, restore_bot};
use lifecycle::{archive_local, restore_local};
pub(crate) use notes_ops::{list_bot_notes, mark_read, write_bot_notes};
pub use update::set_bot_exclude_shared_memory;
pub(crate) use update::{
    BotChange, apply_bot_model_selection, backups_refused, check_bot_runtime_mode,
    thread_runtime_mode, update_bot_with_memory_isolation,
};

fn bot_not_found() -> CommandError {
    command_error(Reason::BotNotFound, "bot not found")
}

fn internal_err(err: impl std::fmt::Display) -> CommandError {
    command_error(Reason::Internal, err.to_string())
}

fn bot_reply(bot: BotProfile) -> CommandValue {
    CommandValue {
        bot_id: Some(bot.bot_id.clone()),
        thread_id: Some(bot.session_thread_id.clone()),
        bot: Some(Box::new(bot)),
        ..Default::default()
    }
}

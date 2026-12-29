//! Bot notes read/write commands and read-mark attention refresh.

use goat2_contracts::{BotId, ThreadId};

use super::{bot_not_found, internal_err};
use crate::api::{CommandReply, CommandValue, Reason, command_error};
use crate::bot::{attention, mcp::NOTES_LOCK, notes};
use crate::core::Host;

async fn list_notes_reply(bot_id: &BotId, path: std::path::PathBuf) -> CommandReply {
    let listed = tokio::task::spawn_blocking(move || notes::list(&path))
        .await
        .map_err(internal_err)?
        .map_err(internal_err)?;
    Ok(CommandValue {
        bot_id: Some(bot_id.clone()),
        notes: Some(Box::new(listed)),
        ..Default::default()
    })
}

pub(crate) async fn list_bot_notes(host: &Host, bot_id: &BotId) -> CommandReply {
    host.roster_bot(bot_id).ok_or_else(bot_not_found)?;
    let path = notes::resolved_notes_path(&host.options().data_dir, bot_id.as_str());
    list_notes_reply(bot_id, path).await
}

pub(crate) async fn write_bot_notes(
    host: &Host,
    bot_id: &BotId,
    text: String,
    expected_revision: Option<String>,
) -> CommandReply {
    let bot = host.roster_bot(bot_id).ok_or_else(bot_not_found)?;
    if bot.archived_at.is_some() {
        return Err(command_error(
            Reason::NotAllowed,
            "this bot is archived; restore it before editing its notes",
        ));
    }
    let path = notes::resolved_notes_path(&host.options().data_dir, bot_id.as_str());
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
            return Err(internal_err(e));
        }
    }
    list_notes_reply(bot_id, path).await
}

/// Marks the threads read and sends their cards again. Returns the threads this host does not have.
pub(crate) fn mark_read(host: &Host, reading: attention::Reading) -> Vec<ThreadId> {
    let (marked, missing) = attention::mark_read(host, reading);
    // A subscriber whose link was down now (a phone, another machine's card link) resumes from a
    // cursor this cardSeq-less change is at or past: it is sent again then (ws cards_answer).
    // Recorded before the publish, so a subscriber starting between the two cannot miss both.
    host.note_read_refreshed(&marked);
    // Published under each thread's publish lock, so never after a delete's CardRemoved.
    host.publish_refreshed_many(&marked);
    missing
}

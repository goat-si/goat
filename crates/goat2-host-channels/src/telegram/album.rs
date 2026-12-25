//! Telegram sends an album as one message per file. [AlbumCoalescer] puts the parts back together, so the bot answers
//! once. Pure: the polling loop feeds it and asks what may go on.

use std::collections::BTreeSet;
use std::time::Duration;

use tokio::time::Instant;

use super::bot_api_types::TelegramUpdate;

/// An album is whole this long after its last part.
const QUIET: Duration = Duration::from_millis(750);
/// And this long after its first at the latest.
const LONGEST: Duration = Duration::from_millis(2_500);
/// Telegram's own limit.
const MAX_PARTS: usize = 10;
/// How often the loop looks for more parts while an album is open.
pub(crate) const POLL_AGAIN: Duration = Duration::from_millis(250);

/// The conversation a message belongs to: the order inside it is kept.
type Place = (i64, Option<i64>);

struct Held {
    update: TelegramUpdate,
    /// Set while more parts may come: when the first and the last one came.
    open: Option<(Instant, Instant)>,
}

/// Updates received and not handed on yet, in Telegram's order.
#[derive(Default)]
pub(crate) struct AlbumCoalescer {
    held: Vec<Held>,
    /// Every update taken in and not confirmed to Telegram yet: a poll brings them again.
    known: BTreeSet<i64>,
}

fn place(update: &TelegramUpdate) -> Option<Place> {
    let message = update.message.as_ref()?;
    Some((message.chat.id, message.message_thread_id))
}

/// Who sent which album where.
fn album_of(update: &TelegramUpdate) -> Option<(Place, Option<i64>, &str)> {
    let message = update.message.as_ref()?;
    let sender = message.from.as_ref().map(|user| user.id);
    let group = message.media_group_id.as_deref()?;
    Some((place(update)?, sender, group))
}

impl AlbumCoalescer {
    pub(crate) fn push(&mut self, update: TelegramUpdate, now: Instant) {
        if !self.known.insert(update.update_id) {
            return;
        }
        let album = album_of(&update);
        if album.is_some()
            && let Some(held) = (self.held.iter_mut())
                .find(|held| held.open.is_some() && album_of(&held.update) == album)
        {
            held.update.album.push(update);
            let parts = held.update.album.len() + 1;
            held.open = (held.open.filter(|_| parts < MAX_PARTS)).map(|(first, _)| (first, now));
            return;
        }
        let open = album.is_some().then_some((now, now));
        self.held.push(Held { update, open });
    }

    /// The next update to hand on. One behind an open album of its own conversation waits for it.
    pub(crate) fn next(&mut self, now: Instant) -> Option<TelegramUpdate> {
        let mut waiting = Vec::new();
        let at = self.held.iter().position(|held| {
            let blocked = place(&held.update).is_some_and(|place| waiting.contains(&place));
            let whole = (held.open)
                .is_none_or(|(first, last)| now >= last + QUIET || now >= first + LONGEST);
            if !whole {
                waiting.extend(place(&held.update));
            }
            whole && !blocked
        })?;
        Some(self.held.remove(at).update)
    }

    /// Nothing is held: the loop may wait for new updates.
    pub(crate) fn is_empty(&self) -> bool {
        self.held.is_empty()
    }

    /// The offset that confirms `done` and every update before the first held one.
    pub(crate) fn offset_after(&mut self, done: i64) -> i64 {
        let first_held = self.held.iter().map(|held| held.update.update_id).min();
        let last_known = self.known.last().copied().unwrap_or(done);
        let offset = match first_held {
            // The updates between were handed on already.
            Some(held) if held <= done => held,
            Some(_) => done.saturating_add(1),
            None => last_known.max(done).saturating_add(1),
        };
        self.known.retain(|id| *id >= offset);
        offset
    }
}

#[cfg(test)]
#[path = "album_tests.rs"]
mod tests;

//! The followed Slack turns: which one a pressed Stop button belongs to, and which one speaks for a Slack thread.
//! Unknown, foreign and old buttons act on nothing.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};

use goat2_contracts::ThreadId;
use serde_json::Value;

use crate::slack_agent::Target;

/// The Stop button's action id.
pub const ACTION_STOP: &str = "goat_stop_run";
/// An older click acts on nothing: the way here may hold events back for hours.
const CLICK_MAX_AGE_MS: u64 = 2 * 60 * 1000;
/// Clocks of Slack and this host may differ by this much.
const CLOCK_SKEW_MS: u64 = 5_000;

/// A click on a Stop button. What the way here does not tell is None.
#[derive(Debug, Clone, Default)]
pub struct SlackClick {
    pub connection_id: String,
    pub team_id: String,
    pub channel_id: String,
    pub user_id: String,
    pub message_ts: Option<String>,
    /// The button's value.
    pub value: Option<String>,
    pub at_ms: u64,
}

impl SlackClick {
    pub(crate) fn fresh(&self, now_ms: u64) -> bool {
        now_ms.saturating_sub(self.at_ms) <= CLICK_MAX_AGE_MS
    }

    /// Neither the button nor its message is known.
    pub(crate) fn blind(&self) -> bool {
        self.value.is_none() && self.message_ts.is_none()
    }
}

/// Epoch milliseconds of a Slack `seconds.micros` timestamp.
pub fn slack_ts_ms(ts: &str) -> Option<u64> {
    let (secs, micros) = ts.trim().split_once('.')?;
    let millis = micros.get(..3)?.parse::<u64>().ok()?;
    secs.parse::<u64>()
        .ok()?
        .checked_mul(1000)?
        .checked_add(millis)
}

struct Turn {
    thread: ThreadId,
    target: Target,
    token: String,
    since_ms: u64,
    /// The message carrying the button, once Slack answered its post.
    message: Option<String>,
    /// A run is active: Stop acts on it.
    active: bool,
    /// A press is being resolved: a second one does nothing.
    stopping: bool,
    /// One status write at a time per Slack thread.
    place: Arc<tokio::sync::Mutex<()>>,
}

impl Turn {
    fn same_place(&self, other: &Target) -> bool {
        self.target.connection_id == other.connection_id
            && self.target.channel_id == other.channel_id
            && self.target.thread_ts() == other.thread_ts()
    }
}

/// By the id of the task that owns each turn's message. A higher id is a newer turn.
#[derive(Default)]
pub(crate) struct SlackTurns {
    turns: Mutex<BTreeMap<u64, Turn>>,
    /// When a button last left a channel (connection, channel), as long as a click may still arrive for it.
    left: Mutex<BTreeMap<(String, String), u64>>,
}

impl SlackTurns {
    fn lock(&self) -> MutexGuard<'_, BTreeMap<u64, Turn>> {
        self.turns.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Returns the turn's Stop token. An older button of the same thread stops working.
    pub(crate) fn register(
        &self,
        id: u64,
        thread: &ThreadId,
        target: &Target,
        since_ms: u64,
    ) -> String {
        let token = uuid::Uuid::new_v4().simple().to_string();
        let mut turns = self.lock();
        for turn in turns.values_mut().filter(|t| t.thread == *thread) {
            turn.active = false;
        }
        let place = turns
            .values()
            .find(|t| t.same_place(target))
            .map(|t| t.place.clone())
            .unwrap_or_default();
        turns.insert(
            id,
            Turn {
                thread: thread.clone(),
                target: target.clone(),
                token: token.clone(),
                since_ms,
                message: None,
                active: true,
                stopping: false,
                place,
            },
        );
        token
    }

    pub(crate) fn set_message(&self, id: u64, ts: &str) {
        if let Some(turn) = self.lock().get_mut(&id) {
            turn.message = Some(ts.to_owned());
        }
    }

    #[cfg(test)]
    pub(crate) fn has_button(&self, thread: &ThreadId) -> bool {
        let turns = self.lock();
        turns
            .values()
            .any(|t| t.active && t.thread == *thread && t.message.is_some())
    }

    pub(crate) fn set_active(&self, id: u64, active: bool) {
        if let Some(turn) = self.lock().get_mut(&id) {
            turn.active = active;
        }
    }

    /// The turn's message is gone, or no longer this host's to change.
    pub(crate) fn remove(&self, id: u64, now_ms: u64) {
        let Some(turn) = self.lock().remove(&id) else {
            return;
        };
        if turn.message.is_some() {
            let mut left = self.left();
            left.retain(|_, at| now_ms.saturating_sub(*at) <= CLICK_MAX_AGE_MS);
            left.insert((turn.target.connection_id, turn.target.channel_id), now_ms);
        }
    }

    fn left(&self) -> MutexGuard<'_, BTreeMap<(String, String), u64>> {
        self.left.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// A button was still in the channel when this click was made, and is gone now.
    fn missed(&self, click: &SlackClick) -> bool {
        let channel = (click.connection_id.clone(), click.channel_id.clone());
        self.left()
            .get(&channel)
            .is_some_and(|at| click.at_ms <= *at)
    }

    pub(crate) fn place(&self, id: u64) -> Option<Arc<tokio::sync::Mutex<()>>> {
        self.lock().get(&id).map(|turn| turn.place.clone())
    }

    /// No newer turn speaks for this one's Slack thread.
    pub(crate) fn owns_place(&self, id: u64) -> bool {
        self.newest(id, |turn, target| turn.same_place(target))
    }

    /// No newer turn belongs to the same message of the person.
    pub(crate) fn owns_message(&self, id: u64) -> bool {
        self.newest(id, |turn, target| {
            turn.target.channel_id == target.channel_id
                && turn.target.message_ts == target.message_ts
        })
    }

    fn newest(&self, id: u64, same: impl Fn(&Turn, &Target) -> bool) -> bool {
        let turns = self.lock();
        turns.get(&id).is_some_and(|own| {
            !turns
                .range(id + 1..)
                .any(|(_, turn)| same(turn, &own.target))
        })
    }

    /// Takes the one turn a click is about. A click that names neither button nor message counts only when a single
    /// button is or was in the channel, one of an ended run included, and never for a run that started after it.
    pub(crate) fn press(&self, click: &SlackClick) -> Option<(u64, ThreadId)> {
        let token = match &click.value {
            Some(value) => Some(token_of(value)?),
            None => None,
        };
        if click.blind() && self.missed(click) {
            return None;
        }
        let mut turns = self.lock();
        let mut shown = turns.iter_mut().filter(|(_, turn)| {
            turn.target.connection_id == click.connection_id
                && turn.target.channel_id == click.channel_id
                && turn.message.is_some()
                && (click.message_ts.is_none() || turn.message == click.message_ts)
                && token.as_ref().is_none_or(|token| turn.token == *token)
        });
        let (id, turn) = shown.next()?;
        let dated = token.is_some() || turn.since_ms <= click.at_ms.saturating_add(CLOCK_SKEW_MS);
        if shown.next().is_some() || !turn.active || !dated || turn.stopping {
            return None;
        }
        turn.stopping = true;
        Some((*id, turn.thread.clone()))
    }

    /// Takes the turn of a thread stopped by other means than its button.
    pub(crate) fn press_thread(&self, thread: &ThreadId) -> Option<u64> {
        let mut turns = self.lock();
        let (id, turn) = turns
            .iter_mut()
            .find(|(_, turn)| turn.active && turn.thread == *thread)?;
        (!std::mem::replace(&mut turn.stopping, true)).then_some(*id)
    }

    /// The threads working in a Slack session, for Slack's own Stop at `at_ms`.
    pub(crate) fn in_session(
        &self,
        connection: &str,
        channel: &str,
        thread_ts: Option<&str>,
        at_ms: u64,
    ) -> Vec<ThreadId> {
        self.lock()
            .values()
            .filter(|turn| {
                turn.active
                    && turn.target.connection_id == connection
                    && turn.target.channel_id == channel
                    // A direct message is one conversation, whatever thread it shows in.
                    && (turn.target.is_dm || turn.target.thread_ts() == thread_ts)
                    && turn.since_ms <= at_ms.saturating_add(CLOCK_SKEW_MS)
            })
            .map(|turn| turn.thread.clone())
            .collect()
    }

    /// The host refused the Stop: the button works again.
    pub(crate) fn release(&self, id: u64) {
        if let Some(turn) = self.lock().get_mut(&id) {
            turn.stopping = false;
        }
    }
}

fn token_of(value: &str) -> Option<String> {
    let value: Value = serde_json::from_str(value).ok()?;
    Some(value.get("t")?.as_str()?.to_owned())
}

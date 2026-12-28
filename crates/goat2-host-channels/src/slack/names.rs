//! The workspace, room and sender names this host remembers for provenance notes, and the
//! background lookup that learns the ones a Slack event leaves out.
//!
//! A message only reads the in-memory cache. Its lock covers map work alone, never I/O and never
//! another lock. After a message was accepted, [learn_names] asks Slack once per room (and per
//! sender where the member lookup is on), so a later message can show the name.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::oneshot;

use super::config_store::SlackConfigStore;
use super::tools::SlackToolIo;
use super::{SlackChannelManager, SlackInboundEvent};
use crate::slack_transport::SlackTransportError;
use crate::util::now_ms;

const NAME_LIMIT: usize = 1024;
/// A name older than this is asked again, so a renamed room is right within about an hour.
pub(super) const REFRESH_AFTER_MS: u64 = 60 * 60 * 1000;
/// A name Slack has not confirmed for this long is not shown any more.
pub(super) const FORGET_AFTER_MS: u64 = 7 * 24 * 60 * 60 * 1000;
pub(super) const FIRST_BACKOFF_MS: u64 = 60 * 1000;
pub(super) const LONGEST_BACKOFF_MS: u64 = 60 * 60 * 1000;
/// Each running lookup holds a blocking thread. A room left out is asked about at its next message.
const RUNNING_PER_CONNECTION: usize = 4;
const LOOKUP_TIMEOUT: Duration = Duration::from_secs(10);

/// Connection id, then the workspace, room or user id: two connections never share a name.
type Key = (String, String);

fn key(connection_id: &str, id: &str) -> Key {
    (connection_id.to_owned(), id.to_owned())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum NameKind {
    Room,
    Sender,
}

#[derive(Debug, Clone)]
struct Known {
    name: String,
    at_ms: u64,
}

#[derive(Debug)]
enum Lookup {
    Running {
        ticket: u64,
        failures: u32,
        /// Dropped with this entry, which stops the lookup's request.
        _wanted: oneshot::Sender<()>,
    },
    Waiting {
        until_ms: u64,
        failures: u32,
    },
}

#[derive(Default)]
pub(super) struct SlackNames {
    teams: BTreeMap<Key, String>,
    known: BTreeMap<(NameKind, Key), Known>,
    lookups: BTreeMap<(NameKind, Key), Lookup>,
    /// Slack limits a method for the whole connection.
    limited: BTreeMap<(NameKind, String), u64>,
    last_ticket: u64,
    /// Connections whose member lookup is on, so a lookup never needs the connections' lock (it is
    /// held across store writes).
    member_lookup: BTreeSet<String>,
}

impl SlackNames {
    /// The names a restarted host starts with. Refreshed like any other when they are old.
    pub(super) fn restored(rooms: Vec<(String, String, String, u64)>) -> Self {
        let mut names = Self::default();
        for (connection_id, channel_id, name, at_ms) in rooms {
            names.record(
                NameKind::Room,
                key(&connection_id, &channel_id),
                &name,
                at_ms,
            );
        }
        names
    }

    pub(super) fn record_team(&mut self, connection_id: &str, team_id: &str, name: &str) {
        let name = name.trim();
        let key = key(connection_id, team_id);
        if !name.is_empty() && (self.teams.len() < NAME_LIMIT || self.teams.contains_key(&key)) {
            self.teams.insert(key, name.to_owned());
        }
    }

    pub(super) fn record(&mut self, kind: NameKind, key: Key, name: &str, at_ms: u64) {
        let name = name.trim();
        if name.is_empty() {
            return;
        }
        let key = (kind, key);
        if self.known.len() >= NAME_LIMIT
            && !self.known.contains_key(&key)
            && let Some(oldest) = self
                .known
                .iter()
                .min_by_key(|(_, known)| known.at_ms)
                .map(|(key, _)| key.clone())
        {
            self.known.remove(&oldest);
        }
        let name = name.to_owned();
        self.known.insert(key, Known { name, at_ms });
    }

    pub(super) fn get(&self, kind: NameKind, key: Key, now_ms: u64) -> Option<String> {
        let known = self.known.get(&(kind, key))?;
        (now_ms.saturating_sub(known.at_ms) < FORGET_AFTER_MS).then(|| known.name.clone())
    }

    /// Reserves a lookup, unless the name is fresh, one is running, or Slack asked to wait.
    fn begin(
        &mut self,
        kind: NameKind,
        key: &Key,
        now_ms: u64,
    ) -> Option<(u64, oneshot::Receiver<()>)> {
        if kind == NameKind::Sender && !self.member_lookup.contains(&key.0) {
            return None;
        }
        let entry = (kind, key.clone());
        // A name from the future (the clock went back) counts as old.
        let fresh = self.known.get(&entry).is_some_and(|known| {
            now_ms
                .checked_sub(known.at_ms)
                .is_some_and(|age| age < REFRESH_AFTER_MS)
        });
        let limited = self
            .limited
            .get(&(kind, key.0.clone()))
            .is_some_and(|until| now_ms < *until);
        if fresh || limited {
            return None;
        }
        let failures = match self.lookups.get(&entry) {
            Some(Lookup::Running { .. }) => return None,
            Some(Lookup::Waiting { until_ms, .. }) if now_ms < *until_ms => return None,
            Some(Lookup::Waiting { failures, .. }) => *failures,
            None => 0,
        };
        let running = self.lookups.iter().filter(|((_, running), lookup)| {
            running.0 == key.0 && matches!(lookup, Lookup::Running { .. })
        });
        if running.count() >= RUNNING_PER_CONNECTION {
            return None;
        }
        if self.lookups.len() >= NAME_LIMIT {
            self.lookups.retain(|_, lookup| match lookup {
                Lookup::Running { .. } => true,
                Lookup::Waiting { until_ms, .. } => now_ms < *until_ms,
            });
            if self.lookups.len() >= NAME_LIMIT {
                return None;
            }
        }
        self.last_ticket += 1;
        let ticket = self.last_ticket;
        let (_wanted, wanted) = oneshot::channel();
        self.lookups.insert(
            entry,
            Lookup::Running {
                ticket,
                failures,
                _wanted,
            },
        );
        Some((ticket, wanted))
    }

    /// Records what a lookup found. False when it no longer counts: the connection was removed, or
    /// the member lookup was turned off, while it ran.
    fn finish(
        &mut self,
        kind: NameKind,
        key: &Key,
        ticket: u64,
        found: Found,
        now_ms: u64,
    ) -> bool {
        let entry = (kind, key.clone());
        let failures = match self.lookups.get(&entry) {
            Some(Lookup::Running {
                ticket: running,
                failures,
                ..
            }) if *running == ticket => *failures,
            _ => return false,
        };
        let mut wait = |wait_ms: u64, failures: u32| {
            let until_ms = now_ms.saturating_add(wait_ms);
            self.lookups
                .insert(entry.clone(), Lookup::Waiting { until_ms, failures });
        };
        match found {
            Found::Name(name) => {
                self.lookups.remove(&entry);
                self.record(kind, key.clone(), &name, now_ms);
            }
            Found::Unnamed => {
                wait(REFRESH_AFTER_MS, 0);
                self.known.remove(&entry);
            }
            Found::Refused => wait(LONGEST_BACKOFF_MS, failures),
            Found::Limited(retry_after_ms) => {
                self.lookups.remove(&entry);
                let wait_ms = retry_after_ms.unwrap_or_default().max(FIRST_BACKOFF_MS);
                self.limited
                    .insert((kind, key.0.clone()), now_ms.saturating_add(wait_ms));
            }
            Found::Failed => {
                let factor = 1u64 << failures.min(10);
                let wait_ms = FIRST_BACKOFF_MS.saturating_mul(factor);
                wait(wait_ms.min(LONGEST_BACKOFF_MS), failures.saturating_add(1));
            }
        }
        true
    }

    /// Lets time pass for a test.
    #[cfg(test)]
    fn age(&mut self, ms: u64) {
        for known in self.known.values_mut() {
            known.at_ms -= ms;
        }
        for lookup in self.lookups.values_mut() {
            if let Lookup::Waiting { until_ms, .. } = lookup {
                *until_ms -= ms;
            }
        }
        for until_ms in self.limited.values_mut() {
            *until_ms -= ms;
        }
    }

    pub(super) fn forget_connection(&mut self, connection_id: &str) {
        self.member_lookup.remove(connection_id);
        self.teams.retain(|key, _| key.0 != connection_id);
        self.known.retain(|(_, key), _| key.0 != connection_id);
        self.lookups.retain(|(_, key), _| key.0 != connection_id);
        self.limited.retain(|(_, id), _| id != connection_id);
    }

    /// Follows the "Member lookup" setting, which covers reading member profiles for people who
    /// write in Slack. Off: the names it learned go, and a running lookup is stopped.
    pub(super) fn set_member_lookup(&mut self, connection_id: &str, on: bool) {
        if on {
            self.member_lookup.insert(connection_id.to_owned());
            return;
        }
        self.member_lookup.remove(connection_id);
        let keep = |kind: &NameKind, key: &Key| *kind != NameKind::Sender || key.0 != connection_id;
        self.known.retain(|(kind, key), _| keep(kind, key));
        self.lookups.retain(|(kind, key), _| keep(kind, key));
    }
}

/// What one lookup told.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Found {
    Name(String),
    /// Slack answered, but the room has no name to show (a direct or group message).
    Unnamed,
    /// The app may not read it (a missing scope, an unknown room): asking again soon is pointless.
    Refused,
    Limited(Option<u64>),
    Failed,
}

impl Found {
    fn from_error(error: &SlackTransportError) -> Self {
        match error {
            SlackTransportError::RateLimited { retry_after_ms, .. } => {
                Self::Limited(*retry_after_ms)
            }
            SlackTransportError::Slack { .. } => Self::Refused,
            SlackTransportError::NotSent(_)
            | SlackTransportError::Lost(_)
            | SlackTransportError::Unavailable(_)
            | SlackTransportError::Refused(_)
            | SlackTransportError::Failed { .. }
            | SlackTransportError::Timeout(_) => Self::Failed,
        }
    }

    /// A group message's name lists its members' handles, so it counts as unnamed.
    fn room(answer: &Value, channel_id: &str) -> Self {
        if answer["id"] != channel_id {
            return Self::Failed;
        }
        if answer["isIm"] == true || answer["isMpim"] == true {
            return Self::Unnamed;
        }
        match answer["name"].as_str().map(str::trim) {
            Some(name) if !name.is_empty() => Self::Name(name.to_owned()),
            _ => Self::Unnamed,
        }
    }

    fn sender(answer: &Value, user_id: &str) -> Self {
        answer["users"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|user| user["id"] == user_id)
            .and_then(user_label)
            .map_or(Self::Unnamed, |name| Self::Name(name.to_owned()))
    }
}

/// The name people see for a user in a tool answer.
fn user_label(user: &Value) -> Option<&str> {
    ["displayName", "realName", "name"]
        .iter()
        .filter_map(|field| user[*field].as_str().map(str::trim))
        .find(|name| !name.is_empty())
}

/// A reserved lookup. Dropped unfinished (its task was stopped), it counts as a failure, so the
/// room is asked again later instead of never.
struct Ticket<'a> {
    names: &'a Mutex<SlackNames>,
    kind: NameKind,
    key: Key,
    ticket: u64,
    /// Ends when the lookup is not wanted any more.
    wanted: Option<oneshot::Receiver<()>>,
}

impl Ticket<'_> {
    /// Asks Slack, unless the lookup is or becomes unwanted: then the request is dropped, also when
    /// this ticket goes away with its task. The lease fence reads stores on every attempt, so the
    /// request runs on a blocking thread and never holds up a worker that messages need.
    async fn ask(
        &mut self,
        io: Arc<dyn SlackToolIo>,
        method: &'static str,
        params: Value,
    ) -> Option<Result<Value, SlackTransportError>> {
        let wanted = self.wanted.take()?;
        let runtime = tokio::runtime::Handle::current();
        let asked = tokio::task::spawn_blocking(move || {
            runtime.block_on(async {
                tokio::select! {
                    biased;
                    _ = wanted => None,
                    // The transport's own deadline may start only once it runs the request.
                    answer = tokio::time::timeout(
                        LOOKUP_TIMEOUT,
                        io.request(method, params, LOOKUP_TIMEOUT),
                    ) => Some(answer.unwrap_or(Err(SlackTransportError::Timeout(LOOKUP_TIMEOUT)))),
                }
            })
        });
        let answer = asked.await.ok().flatten();
        if let Some(Err(error)) = &answer {
            let connection_id = &self.key.0;
            tracing::info!(%connection_id, method, %error, "a Slack name was not learned; the note keeps the id");
        }
        answer
    }

    fn finish(&self, found: Found) -> bool {
        self.names.lock().unwrap_or_else(|p| p.into_inner()).finish(
            self.kind,
            &self.key,
            self.ticket,
            found,
            now_ms(),
        )
    }
}

impl Drop for Ticket<'_> {
    fn drop(&mut self) {
        // After a real finish this ticket is no longer running, so it changes nothing.
        self.finish(Found::Failed);
    }
}

/// Learns the room name of an accepted message, and the sender's name where the connection's member
/// lookup is on. Runs beside the message, which never waits for it. `open` gives the connection's own
/// transport and lease, so its rate limiter and lease fence apply; it may read stores.
///
/// Only the provenance note uses what this learns. No `slack.*` tool answers from it.
pub async fn learn_names(
    manager: Arc<SlackChannelManager>,
    event: SlackInboundEvent,
    open: impl FnOnce() -> Option<(Arc<dyn SlackToolIo>, u64)> + Send + 'static,
) {
    let id = event.connection_id.as_str();
    // A direct message has no room name to learn.
    let direct = event.is_direct_message || event.channel_id.starts_with('D');
    let room = (!direct)
        .then(|| manager.begin_lookup(NameKind::Room, id, &event.channel_id))
        .flatten();
    let sender = manager.begin_lookup(NameKind::Sender, id, &event.user_id);
    if room.is_none() && sender.is_none() {
        return;
    }
    let Ok(Some((io, lease_seq))) = tokio::task::spawn_blocking(open).await else {
        return;
    };
    let params = |field: &str, value: &str| json!({ "connectionId": id, "leaseSeq": lease_seq, field: value });
    let room = async {
        let Some(mut ticket) = room else { return };
        let params = params("channelId", &event.channel_id);
        let found = match ticket.ask(io.clone(), "slack/channel_info", params).await {
            Some(Ok(answer)) => Found::room(&answer, &event.channel_id),
            Some(Err(error)) => Found::from_error(&error),
            None => return,
        };
        let name = match &found {
            Found::Name(name) => Some(name.clone()),
            Found::Unnamed | Found::Refused | Found::Limited(_) | Found::Failed => None,
        };
        if ticket.finish(found)
            && let Some(name) = name
        {
            manager.keep_room_name(id, &event.channel_id, name).await;
        }
    };
    let sender = async {
        let Some(mut ticket) = sender else { return };
        let params = params("userId", &event.user_id);
        match ticket.ask(io.clone(), "slack/user_lookup", params).await {
            Some(Ok(answer)) => ticket.finish(Found::sender(&answer, &event.user_id)),
            Some(Err(error)) => ticket.finish(Found::from_error(&error)),
            None => false,
        };
    };
    tokio::join!(room, sender);
}

impl SlackChannelManager {
    fn names(&self) -> std::sync::MutexGuard<'_, SlackNames> {
        self.names.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn begin_lookup(&self, kind: NameKind, connection_id: &str, id: &str) -> Option<Ticket<'_>> {
        let key = key(connection_id, id);
        let (ticket, wanted) = self.names().begin(kind, &key, now_ms())?;
        Some(Ticket {
            names: &self.names,
            kind,
            key,
            ticket,
            wanted: Some(wanted),
        })
    }

    /// Keeps a learned room name for the next start of this host.
    async fn keep_room_name(&self, connection_id: &str, channel_id: &str, name: String) {
        let Some(store) = self.config_store.clone() else {
            return;
        };
        let (connection_id, channel_id) = key(connection_id, channel_id);
        let kept = tokio::task::spawn_blocking(move || {
            store.keep_room_name(&connection_id, &channel_id, &name, now_ms(), NAME_LIMIT)
        })
        .await;
        if let Ok(Err(error)) = kept {
            tracing::warn!(%error, "a Slack room name was not saved");
        }
    }

    /// Remembers a workspace name that another read already loaded.
    pub fn record_team_name(&self, connection_id: &str, team_id: &str, name: &str) {
        self.names().record_team(connection_id, team_id, name);
    }

    pub fn cached_team_name(&self, connection_id: &str, team_id: &str) -> Option<String> {
        self.names()
            .teams
            .get(&key(connection_id, team_id))
            .cloned()
    }

    /// Remembers a room name that came with an event or a tool answer.
    pub fn record_channel_name(&self, connection_id: &str, channel_id: &str, name: &str) {
        let key = key(connection_id, channel_id);
        self.names().record(NameKind::Room, key, name, now_ms());
    }

    pub fn cached_channel_name(&self, connection_id: &str, channel_id: &str) -> Option<String> {
        let key = key(connection_id, channel_id);
        self.names().get(NameKind::Room, key, now_ms())
    }

    /// Remembers a sender name that came with an event or a tool answer.
    pub fn record_user_name(&self, connection_id: &str, user_id: &str, name: &str) {
        let key = key(connection_id, user_id);
        self.names().record(NameKind::Sender, key, name, now_ms());
    }

    pub fn cached_user_name(&self, connection_id: &str, user_id: &str) -> Option<String> {
        let key = key(connection_id, user_id);
        self.names().get(NameKind::Sender, key, now_ms())
    }

    /// Holds the connections' lock, as a slow store write does.
    #[cfg(test)]
    pub(crate) fn hold_connections(&self) -> impl Drop + '_ {
        self.connections.lock().unwrap()
    }

    #[cfg(test)]
    pub(crate) fn age_names(&self, ms: u64) {
        self.names().age(ms);
    }

    /// Remembers the names in the answer of a Slack tool.
    pub fn record_names_from_tool_output(&self, connection_id: &str, output: &Value) {
        let parsed = output["untrustedData"].as_str().and_then(|framed| {
            let (first, last) = (framed.find('\n')?, framed.rfind('\n')?);
            serde_json::from_str::<Value>(framed.get(first + 1..last)?).ok()
        });
        let root = parsed.as_ref().unwrap_or(output);
        for channel in root["channels"].as_array().into_iter().flatten() {
            if let (Some(id), Found::Name(name)) = (
                channel["id"].as_str(),
                Found::room(channel, channel["id"].as_str().unwrap_or_default()),
            ) {
                self.record_channel_name(connection_id, id, &name);
            }
        }
        for list in ["members", "users"] {
            for user in root[list].as_array().into_iter().flatten() {
                if let (Some(id), Some(name)) = (user["id"].as_str(), user_label(user)) {
                    self.record_user_name(connection_id, id, name);
                }
            }
        }
    }
}

/// The names a manager starts with after a restart.
pub(super) fn restore(store: &SlackConfigStore) -> SlackNames {
    let now = now_ms();
    match store.room_names(now.saturating_sub(FORGET_AFTER_MS), NAME_LIMIT) {
        Ok(rooms) => SlackNames::restored(rooms),
        Err(error) => {
            // Without them the notes show ids until the rooms are looked up again.
            tracing::warn!(%error, "saved Slack room names could not be read");
            SlackNames::default()
        }
    }
}

#[cfg(test)]
#[path = "names_tests.rs"]
mod tests;

//! Messages a bot has not accepted yet, for one computer (`packages/client-runtime/src/goatBot/sendQueue.ts`).
//!
//! The rule that matters: an attempt is stored as `failed` before it is sent. An app killed while the message was on
//! its way therefore offers Retry after a restart and never sends it a second time by itself.
//!
//! `BotOutbox::apply` changes nothing in place. It returns the next state and the rows to store, so the caller can
//! store first and commit after.

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::types::BotSessionDomainError;

/// Most unsent messages kept for one computer.
pub const BOT_OUTBOX_MAX_MESSAGES: usize = 256;
/// Largest stored message. The key-value store takes 4 MiB per value.
pub const BOT_OUTBOX_MAX_MESSAGE_BYTES: usize = 4 * 1024 * 1024 - 1024;
/// Most stored bytes for one computer, so one 8 MiB scan reads them all.
pub const BOT_OUTBOX_MAX_TOTAL_BYTES: usize = 7 * 1024 * 1024;
/// Reason shown when a computer refused a message without saying why (`GOAT_BOT_NOT_ACCEPTED`).
pub const BOT_OUTBOX_NOT_ACCEPTED: &str = "not_accepted";
const MAX_REMEMBERED_KEYS: usize = 512;

/// Stored status. `waiting` may be sent without asking, `failed` waits for Retry, `rejected` can only be discarded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotOutboxStoredStatus {
    Waiting,
    Failed,
    Rejected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotOutboxStatus {
    Waiting,
    Sending,
    /// Taken by the computer, and shown until its own row for the message arrives. Not stored.
    Accepted,
    Failed,
    Rejected,
}

/// Why an attempt failed, from a closed list because it becomes visible text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotOutboxFailure {
    Connection,
    Preparing,
    Provider,
    Rejected,
    UnknownDelivery,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotOutboxTarget {
    pub environment_id: String,
    pub thread_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotOutboxRoute {
    pub bot_id: String,
    pub thread_id: String,
}

/// One message in the record shape the React Native app stores. Fields this version does not know are kept.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotOutboxRecord {
    /// The idempotency key of every attempt.
    pub client_key: String,
    pub text: String,
    #[serde(default)]
    pub attachments: Vec<Value>,
    pub created_at: String,
    pub bot: BotOutboxTarget,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route_to: Option<BotOutboxRoute>,
    #[serde(default = "waiting")]
    pub status: BotOutboxStoredStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rejection_reason: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

fn waiting() -> BotOutboxStoredStatus {
    BotOutboxStoredStatus::Waiting
}

/// One stored row: the record and its place in the queue.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BotOutboxStoredRow {
    pub order: i64,
    pub record: BotOutboxRecord,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BotOutboxEntry {
    #[serde(skip)]
    order: i64,
    #[serde(skip)]
    bytes: usize,
    pub state: BotOutboxStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure: Option<BotOutboxFailure>,
    pub record: BotOutboxRecord,
}

impl BotOutboxEntry {
    fn new(order: i64, mut record: BotOutboxRecord) -> Result<Self, BotSessionDomainError> {
        // As in the app: a question belongs to a task, and a task's answer is never routed to another bot.
        if record.task_id.is_none() {
            record.question_id = None;
        } else {
            record.route_to = None;
        }
        let state = match record.status {
            BotOutboxStoredStatus::Waiting => BotOutboxStatus::Waiting,
            BotOutboxStoredStatus::Failed => BotOutboxStatus::Failed,
            BotOutboxStoredStatus::Rejected => {
                record
                    .rejection_reason
                    .get_or_insert_with(|| BOT_OUTBOX_NOT_ACCEPTED.to_owned());
                BotOutboxStatus::Rejected
            }
        };
        let bytes = serde_json::to_string(&record)
            .map_err(|error| BotSessionDomainError::InvalidJson {
                reason: error.to_string(),
            })?
            .len();
        Ok(Self {
            order,
            bytes,
            state,
            request_key: None,
            failure: None,
            record,
        })
    }

    fn key(&self) -> &str {
        &self.record.client_key
    }

    fn set(&mut self, state: BotOutboxStatus) {
        self.state = state;
        self.failure = None;
        self.record.status = match state {
            BotOutboxStatus::Waiting => BotOutboxStoredStatus::Waiting,
            BotOutboxStatus::Rejected => BotOutboxStoredStatus::Rejected,
            // An attempt in flight has an unknown outcome if the app stops now.
            _ => BotOutboxStoredStatus::Failed,
        };
        if state != BotOutboxStatus::Rejected {
            self.record.rejection_reason = None;
        }
    }

    /// What makes two versions of a message differ on disk. Its content never changes.
    fn stored_as(&self) -> Option<(i64, BotOutboxStoredStatus, Option<&str>)> {
        let stored = (
            self.order,
            self.record.status,
            self.record.rejection_reason.as_deref(),
        );
        (self.state != BotOutboxStatus::Accepted).then_some(stored)
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum BotOutboxEvent {
    /// The person sent a message. It waits, whatever status it names.
    Submit {
        record: Box<BotOutboxRecord>,
    },
    /// The bot at `thread_id` can take a message now. Picks the oldest waiting one, unless one is on its way.
    BeginNext {
        thread_id: String,
    },
    Accepted {
        client_key: String,
        request_key: String,
    },
    Rejected {
        client_key: String,
        #[serde(default)]
        reason: Option<String>,
    },
    /// The attempt ended and nobody knows whether the message arrived.
    Failed {
        client_key: String,
        #[serde(default)]
        failure: Option<BotOutboxFailure>,
    },
    /// The person asked to send a failed message again. It goes to the end of the queue under the same key.
    Retry {
        client_key: String,
    },
    Discard {
        client_key: String,
    },
    /// The computer's own rows exist for these client or request keys.
    Acknowledge {
        keys: Vec<String>,
    },
    /// Messages another store kept. They go before anything typed since.
    Restore {
        records: Vec<BotOutboxRecord>,
    },
}

impl BotOutboxEvent {
    /// True when the event must not happen unless it was stored. The others report what already happened.
    pub fn needs_store(&self) -> bool {
        matches!(
            self,
            Self::Submit { .. }
                | Self::BeginNext { .. }
                | Self::Retry { .. }
                | Self::Discard { .. }
                | Self::Restore { .. }
        )
    }
}

/// Result of one event.
#[derive(Debug, Clone, PartialEq)]
pub struct BotOutboxChange {
    pub next: BotOutbox,
    /// Client key and the row to store, or `None` to delete it.
    pub writes: Vec<(String, Option<BotOutboxStoredRow>)>,
    /// The message to send now, after `writes` are stored.
    pub send: Option<BotOutboxRecord>,
    pub changed: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct BotOutbox {
    environment_id: String,
    /// In queue order.
    entries: Vec<BotOutboxEntry>,
    /// Keys the computer accepted or already shows, newest last.
    settled: VecDeque<String>,
}

fn invalid(field: &str, reason: impl Into<String>) -> BotSessionDomainError {
    BotSessionDomainError::InvalidInput {
        field: field.to_owned(),
        reason: reason.into(),
    }
}

impl BotOutbox {
    pub fn new(environment_id: impl Into<String>) -> Self {
        Self {
            environment_id: environment_id.into(),
            ..Self::default()
        }
    }

    /// Rebuilds the queue from stored rows.
    pub fn from_rows(
        environment_id: impl Into<String>,
        rows: Vec<BotOutboxStoredRow>,
    ) -> Result<Self, BotSessionDomainError> {
        let mut outbox = Self::new(environment_id);
        for row in rows {
            outbox.add_stored(row)?;
        }
        Ok(outbox)
    }

    /// Adds one stored row at its place in the queue.
    pub fn add_stored(&mut self, row: BotOutboxStoredRow) -> Result<(), BotSessionDomainError> {
        self.check_target(&row.record)?;
        self.entries
            .push(BotOutboxEntry::new(row.order, row.record)?);
        self.entries.sort_by_key(|entry| entry.order);
        Ok(())
    }

    pub fn entries(&self) -> &[BotOutboxEntry] {
        &self.entries
    }

    fn check_target(&self, record: &BotOutboxRecord) -> Result<(), BotSessionDomainError> {
        if record.client_key.trim().is_empty() {
            return Err(invalid("clientKey", "must not be empty"));
        }
        if record.bot.thread_id.trim().is_empty() {
            return Err(invalid("bot.threadId", "must not be empty"));
        }
        if record.bot.environment_id != self.environment_id {
            return Err(invalid("bot.environmentId", "belongs to another computer"));
        }
        Ok(())
    }

    fn check_room(&self) -> Result<(), BotSessionDomainError> {
        let largest = self.entries.iter().map(|entry| entry.bytes).max();
        if largest.is_some_and(|bytes| bytes > BOT_OUTBOX_MAX_MESSAGE_BYTES) {
            return Err(invalid("record", "the message is too large to keep"));
        }
        let total: usize = self.entries.iter().map(|entry| entry.bytes).sum();
        if self.entries.len() > BOT_OUTBOX_MAX_MESSAGES || total > BOT_OUTBOX_MAX_TOTAL_BYTES {
            return Err(invalid("record", "too many unsent messages"));
        }
        Ok(())
    }

    fn knows(&self, client_key: &str) -> bool {
        self.settled.iter().any(|key| key == client_key)
            || self.entries.iter().any(|entry| entry.key() == client_key)
    }

    fn settle(&mut self, key: &str) {
        self.settled.retain(|known| known != key);
        self.settled.push_back(key.to_owned());
        while self.settled.len() > MAX_REMEMBERED_KEYS {
            self.settled.pop_front();
        }
    }

    fn next_order(&self) -> i64 {
        self.entries.last().map_or(0, |entry| entry.order + 1)
    }

    fn entry_in(
        &mut self,
        client_key: &str,
        states: &[BotOutboxStatus],
    ) -> Option<&mut BotOutboxEntry> {
        self.entries
            .iter_mut()
            .find(|entry| entry.key() == client_key && states.contains(&entry.state))
    }

    /// Applies one event. Events that no longer fit, such as a late failure, change nothing.
    pub fn apply(&self, event: BotOutboxEvent) -> Result<BotOutboxChange, BotSessionDomainError> {
        use BotOutboxStatus::{Accepted, Failed, Rejected, Sending, Waiting};
        let mut next = self.clone();
        let mut send = None;
        match event {
            BotOutboxEvent::Submit { mut record } => {
                self.check_target(&record)?;
                if record.route_to.is_some() && record.task_id.is_some() {
                    return Err(invalid(
                        "routeTo",
                        "a message to another bot cannot answer a task",
                    ));
                }
                if !self.knows(&record.client_key) {
                    record.status = BotOutboxStoredStatus::Waiting;
                    record.rejection_reason = None;
                    next.entries
                        .push(BotOutboxEntry::new(self.next_order(), *record)?);
                    next.check_room()?;
                }
            }
            BotOutboxEvent::BeginNext { thread_id } => {
                let of_bot = |entry: &&mut BotOutboxEntry| entry.record.bot.thread_id == thread_id;
                let busy = next
                    .entries
                    .iter_mut()
                    .filter(of_bot)
                    .any(|entry| entry.state == Sending);
                let oldest = next
                    .entries
                    .iter_mut()
                    .filter(of_bot)
                    .find(|entry| entry.state == Waiting);
                if let Some(entry) = oldest.filter(|_| !busy) {
                    entry.set(Sending);
                    send = Some(entry.record.clone());
                }
            }
            BotOutboxEvent::Accepted {
                client_key,
                request_key,
            } => {
                // The computer's row can arrive before the reply to the send.
                let shown = [&client_key, &request_key]
                    .iter()
                    .any(|key| self.settled.contains(key));
                if shown {
                    next.entries.retain(|entry| entry.key() != client_key);
                } else if let Some(entry) =
                    next.entry_in(&client_key, &[Sending, Failed, Waiting, Rejected])
                {
                    entry.set(Accepted);
                    entry.request_key = Some(request_key);
                }
                next.settle(&client_key);
            }
            BotOutboxEvent::Rejected { client_key, reason } => {
                if let Some(entry) = next.entry_in(&client_key, &[Sending, Failed]) {
                    entry.set(Rejected);
                    entry.record.rejection_reason = Some(
                        reason
                            .map(|reason| reason.trim().to_owned())
                            .filter(|reason| !reason.is_empty())
                            .unwrap_or_else(|| BOT_OUTBOX_NOT_ACCEPTED.to_owned()),
                    );
                }
            }
            BotOutboxEvent::Failed {
                client_key,
                failure,
            } => {
                if let Some(entry) = next.entry_in(&client_key, &[Sending]) {
                    entry.set(Failed);
                    entry.failure = failure;
                }
            }
            BotOutboxEvent::Retry { client_key } => {
                let order = self.next_order();
                if let Some(entry) = next.entry_in(&client_key, &[Failed]) {
                    entry.set(Waiting);
                    entry.order = order;
                }
            }
            BotOutboxEvent::Discard { client_key } => {
                next.entries.retain(|entry| {
                    entry.key() != client_key || matches!(entry.state, Sending | Accepted)
                });
            }
            BotOutboxEvent::Acknowledge { keys } => {
                next.entries.retain(|entry| {
                    !keys.iter().any(|key| {
                        entry.key() == key || entry.request_key.as_deref() == Some(key.as_str())
                    })
                });
                for key in &keys {
                    next.settle(key);
                }
            }
            BotOutboxEvent::Restore { records } => {
                let first = self.entries.first().map_or(0, |entry| entry.order);
                let count = i64::try_from(records.len()).unwrap_or(i64::MAX);
                let start = first.saturating_sub(count);
                for (order, record) in (start..).zip(records) {
                    self.check_target(&record)?;
                    if !next.knows(&record.client_key) {
                        next.entries.push(BotOutboxEntry::new(order, record)?);
                    }
                }
                next.check_room()?;
            }
        }
        next.entries.sort_by_key(|entry| entry.order);
        Ok(BotOutboxChange {
            writes: self.writes_to(&next),
            changed: self.entries != next.entries,
            next,
            send,
        })
    }

    fn writes_to(&self, next: &Self) -> Vec<(String, Option<BotOutboxStoredRow>)> {
        let stored = |outbox: &'_ Self, key: &str| {
            outbox
                .entries
                .iter()
                .find(|entry| entry.key() == key)
                .and_then(|entry| {
                    entry
                        .stored_as()
                        .map(|(order, status, reason)| (order, status, reason.map(str::to_owned)))
                })
        };
        let mut writes = Vec::new();
        for entry in &next.entries {
            let after = stored(next, entry.key());
            if after.is_some() && after != stored(self, entry.key()) {
                writes.push((
                    entry.key().to_owned(),
                    Some(BotOutboxStoredRow {
                        order: entry.order,
                        record: entry.record.clone(),
                    }),
                ));
            }
        }
        for entry in &self.entries {
            if entry.stored_as().is_some() && stored(next, entry.key()).is_none() {
                writes.push((entry.key().to_owned(), None));
            }
        }
        writes
    }
}

//! The bot outboxes of every computer, stored one row per message.
//!
//! A computer's rows are read before anything about it changes, so a store that cannot be read is never written over.

use std::collections::BTreeMap;

use serde::Serialize;
use thiserror::Error;

use super::outbox::{
    BotOutbox, BotOutboxEntry, BotOutboxEvent, BotOutboxRecord, BotOutboxStoredRow,
};
use super::types::{BOT_SESSION_SCHEMA_VERSION, BotSessionDomainError};

/// Key-value namespace of unsent bot messages.
pub const BOT_OUTBOX_KV_NAMESPACE: &str = "bot_outbox";

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum BotOutboxError {
    #[error(transparent)]
    Refused(#[from] BotSessionDomainError),
    #[error("computer `{environment_id}` was removed")]
    Removed { environment_id: String },
    #[error("bot outbox storage failed: {reason}")]
    Storage { reason: String },
}

/// The key-value store behind the outboxes.
pub trait BotOutboxKv {
    /// Every row whose key starts with `prefix`, as key and value.
    fn scan(&self, prefix: &str) -> Result<Vec<(String, String)>, BotOutboxError>;
    /// Stores each value, or deletes the key when there is none. All of them or nothing.
    fn commit(&self, writes: &BTreeMap<String, Option<String>>) -> Result<(), BotOutboxError>;
}

/// A computer's outbox after an event.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BotOutboxView {
    pub schema_version: i32,
    pub environment_id: String,
    pub changed: bool,
    /// Everything shown is stored. False without a store, or while an outcome still has to be stored.
    pub saved: bool,
    /// Send this now, once.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub send: Option<BotOutboxRecord>,
    pub entries: Vec<BotOutboxEntry>,
    /// Stored rows this version cannot read. They are left alone.
    pub unreadable: usize,
}

#[derive(Debug, Default)]
struct Loaded {
    outbox: BotOutbox,
    /// Outcomes that memory has and the store does not.
    owed: BTreeMap<String, Option<String>>,
    unreadable: usize,
}

#[derive(Debug)]
pub struct BotOutboxStore<K> {
    kv: Option<K>,
    environments: BTreeMap<String, Loaded>,
    /// Computers removed in this process, and whether their rows are gone.
    removed: BTreeMap<String, bool>,
}

fn storage(error: impl std::fmt::Display) -> BotOutboxError {
    BotOutboxError::Storage {
        reason: error.to_string(),
    }
}

fn row_key(environment_id: &str, client_key: &str) -> Result<String, BotOutboxError> {
    serde_json::to_string(&[environment_id, client_key]).map_err(storage)
}

fn row_prefix(environment_id: &str) -> Result<String, BotOutboxError> {
    let key = row_key(environment_id, "")?;
    Ok(key.strip_suffix("\"]").unwrap_or(&key).to_owned())
}

impl<K: BotOutboxKv> BotOutboxStore<K> {
    pub fn new(kv: Option<K>) -> Self {
        Self {
            kv,
            environments: BTreeMap::new(),
            removed: BTreeMap::new(),
        }
    }

    fn load(&mut self, environment_id: &str) -> Result<&mut Loaded, BotOutboxError> {
        if environment_id.trim().is_empty() {
            return Err(BotSessionDomainError::InvalidInput {
                field: "environmentId".to_owned(),
                reason: "must not be empty".to_owned(),
            }
            .into());
        }
        if !self.environments.contains_key(environment_id) {
            let mut loaded = Loaded {
                outbox: BotOutbox::new(environment_id),
                ..Loaded::default()
            };
            if let Some(kv) = &self.kv {
                for (_, value) in kv.scan(&row_prefix(environment_id)?)? {
                    let readable = serde_json::from_str::<BotOutboxStoredRow>(&value)
                        .is_ok_and(|row| loaded.outbox.add_stored(row).is_ok());
                    if !readable {
                        loaded.unreadable += 1;
                    }
                }
            }
            self.environments.insert(environment_id.to_owned(), loaded);
        }
        self.environments
            .get_mut(environment_id)
            .ok_or_else(|| storage("outbox was not loaded"))
    }

    fn view(&self, environment_id: &str) -> BotOutboxView {
        let loaded = self.environments.get(environment_id);
        BotOutboxView {
            schema_version: BOT_SESSION_SCHEMA_VERSION,
            environment_id: environment_id.to_owned(),
            changed: false,
            saved: self.kv.is_some() && loaded.is_none_or(|loaded| loaded.owed.is_empty()),
            send: None,
            entries: loaded.map_or_else(Vec::new, |loaded| loaded.outbox.entries().to_vec()),
            unreadable: loaded.map_or(0, |loaded| loaded.unreadable),
        }
    }

    /// The messages of one computer. A removed one has none.
    pub fn project(&mut self, environment_id: &str) -> Result<BotOutboxView, BotOutboxError> {
        if !self.removed.contains_key(environment_id) {
            self.load(environment_id)?;
        }
        Ok(self.view(environment_id))
    }

    /// Applies one event and stores the result. What the person or the queue wants to do fails when it cannot be stored.
    /// What already happened is kept in memory and stored with the next event.
    pub fn apply(
        &mut self,
        environment_id: &str,
        event: BotOutboxEvent,
    ) -> Result<BotOutboxView, BotOutboxError> {
        if self.removed.contains_key(environment_id) {
            return Err(BotOutboxError::Removed {
                environment_id: environment_id.to_owned(),
            });
        }
        self.load(environment_id)?;
        let (Some(loaded), kv) = (self.environments.get_mut(environment_id), &self.kv) else {
            return Err(storage("outbox was not loaded"));
        };
        let needs_store = event.needs_store();
        let change = loaded.outbox.apply(event)?;
        if let Some(kv) = kv {
            let mut writes = loaded.owed.clone();
            for (client_key, row) in &change.writes {
                let value = row.as_ref().map(serde_json::to_string).transpose();
                writes.insert(
                    row_key(environment_id, client_key)?,
                    value.map_err(storage)?,
                );
            }
            let stored = if writes.is_empty() {
                Ok(())
            } else {
                kv.commit(&writes)
            };
            match stored {
                Ok(()) => loaded.owed.clear(),
                Err(error) if needs_store && !change.writes.is_empty() => return Err(error),
                Err(_) => loaded.owed = writes,
            }
        }
        loaded.outbox = change.next;
        Ok(BotOutboxView {
            changed: change.changed,
            send: change.send,
            ..self.view(environment_id)
        })
    }

    fn wipe(&mut self, environment_id: &str) -> Result<usize, BotOutboxError> {
        let mut deleted = 0;
        if let Some(kv) = &self.kv {
            let rows = kv.scan(&row_prefix(environment_id)?)?;
            deleted = rows.len();
            if deleted > 0 {
                kv.commit(&rows.into_iter().map(|(key, _)| (key, None)).collect())?;
            }
        }
        self.removed.insert(environment_id.to_owned(), true);
        Ok(deleted)
    }

    /// Deletes the messages of a removed computer and refuses events for it until `reopen`. After an error nothing is
    /// sent any more, and calling this again deletes the rows. Returns how many stored rows went.
    pub fn clear(&mut self, environment_id: &str) -> Result<usize, BotOutboxError> {
        self.environments.remove(environment_id);
        self.removed.insert(environment_id.to_owned(), false);
        self.wipe(environment_id)
    }

    /// Lets a computer that was added again queue messages. Fails while its old rows cannot be deleted.
    pub fn reopen(&mut self, environment_id: &str) -> Result<(), BotOutboxError> {
        if self.removed.get(environment_id) == Some(&false) {
            self.wipe(environment_id)?;
        }
        self.removed.remove(environment_id);
        Ok(())
    }
}

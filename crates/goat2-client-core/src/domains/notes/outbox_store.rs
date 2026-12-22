//! The durable note outbox: which rows are held, what is stored for each, and which hosts may add to it.
//!
//! Every change is stored before memory changes, so a refused write leaves both as they were.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use super::outbox::{NoteOutboxEdit, NoteOutboxRow, NoteOutboxState};
use super::path::{NotesWireError, note_outbox_path};

/// Durable KV namespace for queued offline note edits.
pub const NOTE_OUTBOX_KV_NAMESPACE: &str = "note_outbox";
/// Durable KV namespace for environment revocation tombstones.
pub const REVOKED_ENVS_KV_NAMESPACE: &str = "revoked_envs";
pub const MAX_CONFLICT_REMOTE_JSON_BYTES: usize = 512 * 1024;
const MAX_NOTE_OUTBOX_ENTRIES: usize = 512;
const MAX_NOTE_OUTBOX_TOTAL_BYTES: usize = 6 * 1024 * 1024;
const MAX_REVOKED_ENVS: usize = 512;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum NoteOutboxError {
    #[error(transparent)]
    Rule(#[from] NotesWireError),
    #[error("{reason}")]
    Invalid { reason: String },
    #[error("note_outbox `{environment_id}:{path}` not found")]
    NotFound {
        environment_id: String,
        path: String,
    },
    #[error("{reason}")]
    Capacity { reason: String },
    #[error("environment `{environment_id}` revoked")]
    Revoked { environment_id: String },
    #[error("{reason}")]
    Storage { reason: String },
}

type Res<T> = Result<T, NoteOutboxError>;

/// The key-value store behind the outbox.
pub trait NoteOutboxKv {
    /// Every row of `namespace` whose key starts with `prefix`, as key and value.
    fn scan(&self, namespace: &str, prefix: &str) -> Res<Vec<(String, String)>>;
    fn put(&self, namespace: &str, key: String, value: String, updated_at_ms: u64) -> Res<()>;
    fn delete(&self, namespace: &str, key: String) -> Res<()>;
}

/// Reason an environment's offline data was revoked or wiped (Part 9 P9-2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RevokedEnvReason {
    #[serde(rename = "ws-4401")]
    Ws4401,
    #[serde(rename = "room-revoked")]
    RoomRevoked,
    #[serde(rename = "sealed-key-lost")]
    SealedKeyLost,
    #[serde(rename = "environment-removed")]
    EnvironmentRemoved,
}

/// Durable revocation tombstone persisted in `revoked_envs`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RevokedEnvTombstone {
    pub environment_id: String,
    pub reason: RevokedEnvReason,
    #[serde(alias = "atMs")]
    pub revoked_at_ms: u64,
    pub active: bool,
    pub generation: u64,
}

/// Environment id and path.
type Key = (String, String);

#[derive(Debug, Clone)]
struct Held {
    row: NoteOutboxRow,
    bytes: usize,
    /// Version of the edit that is on its way.
    sent: Option<u64>,
    /// Storage key of an older version of the app that still holds this row.
    old_key: Option<String>,
}

#[derive(Debug)]
pub struct NoteOutbox<K> {
    kv: Option<K>,
    entries: BTreeMap<Key, Held>,
    total_bytes: usize,
    revoked: BTreeMap<String, RevokedEnvTombstone>,
    /// Hosts removed in this process. Late edits for them are refused until `reinstate`.
    retired: BTreeSet<String>,
}

fn storage(error: impl std::fmt::Display) -> NoteOutboxError {
    NoteOutboxError::Storage {
        reason: error.to_string(),
    }
}

fn capacity(reason: &str) -> NoteOutboxError {
    NoteOutboxError::Capacity {
        reason: reason.to_owned(),
    }
}

/// Refuses a blank id or one with NUL.
pub fn check_outbox_id(field: &str, value: &str) -> Res<()> {
    if value.trim().is_empty() || value.contains('\0') {
        return Err(NoteOutboxError::Invalid {
            reason: format!("{field} must be non-empty without NUL"),
        });
    }
    Ok(())
}

fn check_pair(env: &str, path: &str) -> Res<()> {
    check_outbox_id("environment_id", env)?;
    check_outbox_id("path", path)
}

/// Storage key of a row: the JSON array of environment id and path.
pub fn note_outbox_kv_key(env: &str, path: &str) -> Res<String> {
    serde_json::to_string(&[env, path]).map_err(storage)
}

/// True when two rows of one note say the same.
fn same_edit(a: &NoteOutboxRow, b: &NoteOutboxRow) -> bool {
    let plain = |row: &NoteOutboxRow| NoteOutboxRow {
        path: String::new(),
        local_updated_at_ms: 0,
        ..row.clone()
    };
    plain(a) == plain(b)
}

impl<K> Default for NoteOutbox<K> {
    fn default() -> Self {
        Self {
            kv: None,
            entries: BTreeMap::new(),
            total_bytes: 0,
            revoked: BTreeMap::new(),
            retired: BTreeSet::new(),
        }
    }
}

impl<K: NoteOutboxKv> NoteOutbox<K> {
    /// Loads the stored rows and tombstones.
    pub fn open(kv: K) -> Res<Self> {
        let unreadable = |error: serde_json::Error| NoteOutboxError::Invalid {
            reason: error.to_string(),
        };
        let mut outbox = Self {
            kv: Some(kv),
            ..Self::default()
        };
        for (_, value) in outbox.scan(REVOKED_ENVS_KV_NAMESPACE, "")? {
            let tombstone: RevokedEnvTombstone =
                serde_json::from_str(&value).map_err(unreadable)?;
            check_outbox_id("environment_id", &tombstone.environment_id)?;
            outbox
                .revoked
                .insert(tombstone.environment_id.clone(), tombstone);
        }
        let (mut rows, mut stale, mut rewrite) = (Vec::new(), Vec::new(), Vec::new());
        for (kv_key, value) in outbox.scan(NOTE_OUTBOX_KV_NAMESPACE, "")? {
            let (row, was_sent) = NoteOutboxRow::restore(&value)?;
            check_pair(&row.environment_id, &row.path)?;
            if outbox.is_blocked(&row.environment_id, row.local_updated_at_ms) {
                stale.push(kv_key);
                continue;
            }
            let bytes = kv_key.len().saturating_add(value.len());
            let path = note_outbox_path(&row.path);
            rows.push((path != row.path, row, path, was_sent, kv_key, bytes));
        }
        // Rows already under the canonical path first, then the newest of the others.
        rows.sort_by_key(|(moved, row, ..)| (*moved, u64::MAX - row.local_updated_at_ms));
        for (_, mut row, path, was_sent, kv_key, bytes) in rows {
            let mut key = (row.environment_id.clone(), path);
            if let Some(held) = outbox.entries.get(&key) {
                if same_edit(&held.row, &row) {
                    stale.push(kv_key);
                    continue;
                }
                // Another draft of the same note. It keeps its own spelling, so neither text is lost.
                key.1.clone_from(&row.path);
                if outbox.entries.contains_key(&key) {
                    continue;
                }
            }
            row.path.clone_from(&key.1);
            let old_key = (kv_key != note_outbox_kv_key(&key.0, &key.1)?).then_some(kv_key);
            if was_sent || old_key.is_some() {
                rewrite.push(key.clone());
            }
            let held = Held {
                row,
                bytes,
                sent: None,
                old_key,
            };
            outbox.put_memory(key, held);
        }
        for kv_key in stale {
            // Blocked and repeated rows are found again on the next open.
            let _ = outbox.kv_delete(kv_key);
        }
        for key in rewrite {
            if let Some(held) = outbox.entries.get(&key).cloned() {
                // A failure leaves the old row, which the next write or open handles again.
                let _ = outbox.save(key, held.row, None, false);
            }
        }
        Ok(outbox)
    }

    pub fn kv(&self) -> Option<&K> {
        self.kv.as_ref()
    }

    fn scan(&self, namespace: &str, prefix: &str) -> Res<Vec<(String, String)>> {
        self.kv
            .as_ref()
            .map_or_else(|| Ok(Vec::new()), |kv| kv.scan(namespace, prefix))
    }

    fn kv_put(&self, namespace: &str, key: String, value: String, updated_at_ms: u64) -> Res<()> {
        self.kv
            .as_ref()
            .map_or(Ok(()), |kv| kv.put(namespace, key, value, updated_at_ms))
    }

    fn kv_delete(&self, key: String) -> Res<()> {
        self.kv
            .as_ref()
            .map_or(Ok(()), |kv| kv.delete(NOTE_OUTBOX_KV_NAMESPACE, key))
    }

    pub fn is_revoked(&self, env: &str) -> bool {
        self.revoked
            .get(env)
            .is_some_and(|tombstone| tombstone.active)
    }

    fn is_blocked(&self, env: &str, updated_at_ms: u64) -> bool {
        self.revoked
            .get(env)
            .is_some_and(|tombstone| tombstone.active || updated_at_ms <= tombstone.revoked_at_ms)
    }

    pub fn tombstone(&self, env: &str) -> Option<&RevokedEnvTombstone> {
        self.revoked.get(env)
    }

    pub fn tombstones(&self) -> impl Iterator<Item = &RevokedEnvTombstone> {
        self.revoked.values()
    }

    /// Rows of one host, or of all, oldest edit first.
    pub fn rows(&self, env: Option<&str>) -> Vec<NoteOutboxRow> {
        let mut rows: Vec<_> = self
            .entries
            .iter()
            .filter(|(key, _)| env.is_none_or(|env| key.0 == env))
            .map(|(_, held)| held.row.clone())
            .collect();
        // Stable, so equal times stay ordered by host and path.
        rows.sort_by_key(|row| row.local_updated_at_ms);
        rows
    }

    /// The row a caller means: the exact spelling when it is held, else the canonical path.
    fn key_of(&self, env: &str, path: &str) -> Key {
        let exact = (env.to_owned(), path.to_owned());
        if self.entries.contains_key(&exact) {
            return exact;
        }
        (exact.0, note_outbox_path(path))
    }

    fn keys_of(&self, env: &str) -> Vec<Key> {
        self.entries
            .keys()
            .filter(|key| key.0 == env)
            .cloned()
            .collect()
    }

    fn put_memory(&mut self, key: Key, held: Held) {
        let bytes = held.bytes;
        let old = self.entries.insert(key, held).map_or(0, |held| held.bytes);
        self.total_bytes = self.total_bytes.saturating_sub(old).saturating_add(bytes);
    }

    fn drop_memory(&mut self, key: &Key) -> Option<Held> {
        let held = self.entries.remove(key)?;
        self.total_bytes = self.total_bytes.saturating_sub(held.bytes);
        Some(held)
    }

    /// Stores a row, then keeps it in memory.
    fn save(&mut self, key: Key, row: NoteOutboxRow, sent: Option<u64>, limited: bool) -> Res<()> {
        let kv_key = note_outbox_kv_key(&key.0, &key.1)?;
        let value = serde_json::to_string(&row).map_err(storage)?;
        let bytes = kv_key.len().saturating_add(value.len());
        let previous = self.entries.get(&key);
        let others = self
            .total_bytes
            .saturating_sub(previous.map_or(0, |held| held.bytes));
        if limited && others.saturating_add(bytes) > MAX_NOTE_OUTBOX_TOTAL_BYTES {
            return Err(capacity("note_outbox byte budget exceeded"));
        }
        let old_key = previous.and_then(|held| held.old_key.clone());
        self.kv_put(
            NOTE_OUTBOX_KV_NAMESPACE,
            kv_key,
            value,
            row.local_updated_at_ms,
        )?;
        // The new row is stored, so the old one can go.
        let old_key = old_key.filter(|old| self.kv_delete(old.clone()).is_err());
        self.put_memory(
            key,
            Held {
                row,
                bytes,
                sent,
                old_key,
            },
        );
        Ok(())
    }

    fn delete_stored(&self, key: &Key, held: &Held) -> Res<()> {
        if let Some(old) = &held.old_key {
            self.kv_delete(old.clone())?;
        }
        self.kv_delete(note_outbox_kv_key(&key.0, &key.1)?)
    }

    fn delete(&mut self, key: &Key) -> Res<()> {
        if let Some(held) = self.entries.get(key) {
            self.delete_stored(key, held)?;
        }
        self.drop_memory(key);
        Ok(())
    }

    /// Runs a rule on a held row, stores what it returns, and returns that.
    fn change(
        &mut self,
        env: &str,
        path: &str,
        rule: impl FnOnce(NoteOutboxRow) -> Res<Option<(NoteOutboxRow, Option<u64>)>>,
    ) -> Res<Option<NoteOutboxRow>> {
        check_pair(env, path)?;
        let key = self.key_of(env, path);
        let Some(held) = self.entries.get(&key) else {
            return Err(NoteOutboxError::NotFound {
                environment_id: key.0,
                path: key.1,
            });
        };
        let Some((next, sent)) = rule(held.row.clone())? else {
            self.delete(&key)?;
            return Ok(None);
        };
        self.save(key, next.clone(), sent, true)?;
        Ok(Some(next))
    }

    /// Queues an edit, over the one already queued for the same note.
    pub fn enqueue(&mut self, edit: NoteOutboxEdit) -> Res<NoteOutboxRow> {
        check_pair(&edit.environment_id, &edit.path)?;
        // The exact spelling first, so an edit of one of two kept drafts does not replace the other.
        let key = self.key_of(&edit.environment_id, &edit.path);
        let mut edit = edit.validated()?;
        edit.path.clone_from(&key.1);
        let env = &edit.environment_id;
        if self.is_blocked(env, edit.now_ms) || self.retired.contains(env) {
            return Err(NoteOutboxError::Revoked {
                environment_id: env.clone(),
            });
        }
        let previous = self.entries.get(&key);
        if previous.is_none() && self.entries.len() >= MAX_NOTE_OUTBOX_ENTRIES {
            return Err(capacity("note_outbox full"));
        }
        let sent = previous.and_then(|held| held.sent);
        let next = NoteOutboxRow::with_edit(previous.map(|held| &held.row), edit);
        self.save(key, next.clone(), sent, true)?;
        Ok(next)
    }

    /// Marks a row as on its way. The caller sends what this returns.
    pub fn mark_in_flight(&mut self, env: &str, path: &str) -> Res<Option<NoteOutboxRow>> {
        if self.is_revoked(env) || self.retired.contains(env) {
            return Err(NoteOutboxError::Revoked {
                environment_id: env.to_owned(),
            });
        }
        self.change(env, path, |row| {
            let version = row.local_updated_at_ms;
            Ok(Some((row.sent()?, Some(version))))
        })
    }

    /// The hub saved version `sent_version` as `revision`. Returns the row that is left, if any.
    pub fn acknowledge(
        &mut self,
        env: &str,
        path: &str,
        sent_version: u64,
        revision: String,
    ) -> Res<Option<NoteOutboxRow>> {
        check_pair(env, path)?;
        check_outbox_id("new_revision", &revision)?;
        let Some(Held { row, sent, .. }) = self.entries.get(&self.key_of(env, path)) else {
            return Ok(None);
        };
        if row.state != NoteOutboxState::Pending
            || !row.in_flight
            || *sent != Some(sent_version)
            || row.local_updated_at_ms < sent_version
        {
            return Ok(Some(row.clone()));
        }
        self.change(env, path, |row| {
            let newer_edit = row.local_updated_at_ms != sent_version;
            Ok(newer_edit.then_some((
                NoteOutboxRow {
                    base_revision: Some(revision),
                    in_flight: false,
                    ..row
                },
                None,
            )))
        })
    }

    pub fn mark_conflict(
        &mut self,
        env: &str,
        path: &str,
        remote_note_json: String,
    ) -> Res<Option<NoteOutboxRow>> {
        if remote_note_json.len() > MAX_CONFLICT_REMOTE_JSON_BYTES {
            return Err(capacity("conflict remote json too large"));
        }
        self.change(env, path, |row| {
            Ok(Some((row.conflicted(remote_note_json), None)))
        })
    }

    pub fn resolve_conflict(
        &mut self,
        env: &str,
        path: &str,
        keep_mine: bool,
        new_base_revision: Option<String>,
    ) -> Res<Option<NoteOutboxRow>> {
        self.change(env, path, |row| {
            let next = row.resolved(keep_mine, new_base_revision)?;
            Ok(next.map(|row| (row, None)))
        })
    }

    /// Makes a sent edit pending again after its request failed, and returns the row now held. See
    /// [`NoteOutboxRow::clear_in_flight`].
    pub fn clear_in_flight(
        &mut self,
        env: &str,
        path: &str,
        sent_version: Option<u64>,
    ) -> Res<Option<NoteOutboxRow>> {
        check_pair(env, path)?;
        let key = self.key_of(env, path);
        let Some(Held { row, sent, .. }) = self.entries.get(&key).cloned() else {
            return Ok(None);
        };
        let Some(next) = row.clone().clear_in_flight(sent, sent_version) else {
            return Ok(Some(row));
        };
        self.save(key, next.clone(), None, true)?;
        Ok(Some(next))
    }

    /// Makes every sent edit of one host pending again. Returns how many there were.
    pub fn clear_host_in_flight(&mut self, env: &str) -> Res<u64> {
        check_outbox_id("environment_id", env)?;
        let mut cleared = 0;
        for key in self.keys_of(env) {
            let row = self.entries.get(&key).map(|held| held.row.clone());
            if let Some(next) = row.and_then(|row| row.clear_in_flight(None, None)) {
                self.save(key, next, None, true)?;
                cleared += 1;
            }
        }
        Ok(cleared)
    }

    pub fn remove(&mut self, env: &str, path: &str) -> Res<bool> {
        check_pair(env, path)?;
        let key = self.key_of(env, path);
        let held = self.entries.contains_key(&key);
        if held {
            self.delete(&key)?;
        }
        Ok(held)
    }

    /// Deletes every row of a removed host and refuses later edits for it until `reinstate`. Rows that could not be
    /// deleted stay held, so calling this again finishes the work.
    pub fn clear_host(&mut self, env: &str) -> Res<u64> {
        check_outbox_id("environment_id", env)?;
        self.retired.insert(env.to_owned());
        self.wipe(env)
    }

    fn wipe(&mut self, env: &str) -> Res<u64> {
        let keys = self.keys_of(env);
        for key in &keys {
            self.delete(key)?;
        }
        // Rows of this host that were never loaded.
        let prefix = note_outbox_kv_key(env, "")?;
        let prefix = prefix.strip_suffix("\"]").unwrap_or(&prefix);
        for (kv_key, _) in self.scan(NOTE_OUTBOX_KV_NAMESPACE, prefix)? {
            self.kv_delete(kv_key)?;
        }
        Ok(keys.len() as u64)
    }

    /// Persists a revocation tombstone, then deletes the host's rows. The tombstone blocks a row whose delete fails.
    pub fn revoke(
        &mut self,
        env: String,
        reason: RevokedEnvReason,
        now_ms: u64,
    ) -> Res<RevokedEnvTombstone> {
        check_outbox_id("environment_id", &env)?;
        let previous = self.revoked.get(&env);
        if previous.is_none() && self.revoked.len() >= MAX_REVOKED_ENVS {
            return Err(capacity("revoked_envs full"));
        }
        let blocks = matches!(
            reason,
            RevokedEnvReason::Ws4401 | RevokedEnvReason::RoomRevoked
        );
        let tombstone = RevokedEnvTombstone {
            environment_id: env.clone(),
            reason,
            revoked_at_ms: previous.map_or(now_ms, |old| old.revoked_at_ms.max(now_ms)),
            active: blocks || previous.is_some_and(|old| old.active),
            generation: previous.map_or(1, |old| old.generation.saturating_add(1)),
        };
        self.put_tombstone(&tombstone)?;
        self.revoked.insert(env.clone(), tombstone.clone());
        let dropped: Vec<_> = self
            .keys_of(&env)
            .into_iter()
            .filter_map(|key| self.drop_memory(&key).map(|held| (key, held)))
            .collect();
        for (key, held) in dropped {
            self.delete_stored(&key, &held)?;
        }
        Ok(tombstone)
    }

    fn put_tombstone(&self, tombstone: &RevokedEnvTombstone) -> Res<()> {
        self.kv_put(
            REVOKED_ENVS_KV_NAMESPACE,
            tombstone.environment_id.clone(),
            serde_json::to_string(tombstone).map_err(storage)?,
            tombstone.revoked_at_ms,
        )
    }

    /// Lets a host that was paired again queue edits. The time of its revocation stays as a floor.
    pub fn reinstate(&mut self, env: &str) -> Res<Option<RevokedEnvTombstone>> {
        check_outbox_id("environment_id", env)?;
        if self.retired.contains(env) {
            self.wipe(env)?;
            self.retired.remove(env);
        }
        let Some(mut tombstone) = self.revoked.get(env).cloned() else {
            return Ok(None);
        };
        if tombstone.active {
            tombstone.active = false;
            self.put_tombstone(&tombstone)?;
            self.revoked.insert(env.to_owned(), tombstone.clone());
        }
        Ok(Some(tombstone))
    }
}

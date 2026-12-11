//! Mesh-wide account room key rotation for removed phones (Pen `account.room.rotate`).
//!
//! A phone removed here must stop receiving the account room key on every machine of the mesh, also
//! on one whose own phone list still names it. Its Noise key and the time it was removed are written
//! to `mesh/phones.room-revocations.json` before the removal changes memory, the node's list or
//! `phones.json`. The entry leaves the journal only after this machine's Pen recorded the revocation in
//! its account room (Pen replicates it to the other members); a Pen that holds no account room yet
//! (signed out, unbound) answers `rotated: false` and the entry stays until it does. A crash, a Pen
//! restart or a Pen that is not running never loses a revocation, and the removal time travels with
//! it, so a replay long after the removal never refuses a pairing made since.

use std::collections::BTreeMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use super::{Phones, Store, now_ms, write_atomic};

pub(super) const ROOM_REVOCATIONS_FILE: &str = "phones.room-revocations.json";
/// Pen's account.room.rotate takes at most this many keys per call.
const ROTATE_CHUNK: usize = 64;
/// Covers Pen's rotation plus its push to the other members (one or two parallel rounds).
const ROTATE_TIMEOUT: Duration = Duration::from_secs(20);
const RETRY_MAX: Duration = Duration::from_secs(300);

/// Removed phone Noise key -> removal time (ms).
pub(super) type RoomRevocations = BTreeMap<String, u64>;

impl Phones {
    fn room_revocations_path(&self) -> Option<PathBuf> {
        match &self.store {
            Store::File { phones, .. } => phones.parent().map(|d| d.join(ROOM_REVOCATIONS_FILE)),
            Store::Memory | Store::Broken => None,
        }
    }

    fn room_data_dir(&self) -> Option<PathBuf> {
        self.room_revocations_path()
            .and_then(|p| p.parent().and_then(Path::parent).map(Path::to_path_buf))
    }

    /// Tombstones `removed` plus any earlier removal the offline store has not taken (those skip
    /// devices already committed from the marker). Whatever fails stays in memory and in the marker
    /// for the next removal or load; without the marker, save() refuses. True when nothing is left.
    pub(super) fn tombstone_offline_trust_with_retry(
        &self,
        removed: Vec<String>,
        at_ms: u64,
    ) -> bool {
        let mut held = self
            .offline_unrevoked
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let earlier = std::mem::take(&mut *held);
        let removed: Vec<String> = removed
            .into_iter()
            .filter(|id| !earlier.contains(id))
            .collect();
        if removed.is_empty() && earlier.is_empty() {
            return true;
        }
        let Some(db) = self
            .room_data_dir()
            .map(|dir| crate::offline_trust::db_path(&dir))
        else {
            return true;
        };
        match crate::offline_trust::revoke_for_phone_list(&db, &removed, &earlier, at_ms) {
            Ok(_) => {
                if let Err(e) = crate::offline_trust::clear_phone_list_pending(&db) {
                    tracing::warn!(%e, "the offline revocation marker could not be cleared; the store skips what it committed");
                }
                true
            }
            Err(e) => {
                tracing::warn!(%e, "removed phones could not be tombstoned in the offline trust store; retried with the next removal");
                let mut ids = earlier;
                ids.extend(removed);
                // an independent record the store reads at open; save() refuses without it
                if let Err(e) = crate::offline_trust::mark_phone_list_pending(&db, &ids, at_ms) {
                    tracing::warn!(%e, "the offline revocation marker could not be written either; the removal is not saved");
                }
                *held = ids;
                false
            }
        }
    }

    /// Before phones.json is written: the pending offline revocations it would drop phones for must be
    /// in the marker first, or the phone list is not saved (a restart then still lists those phones
    /// instead of forgetting them unrevoked).
    pub(super) fn secure_offline_marker(&self) -> std::io::Result<()> {
        let held = self
            .offline_unrevoked
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        if held.is_empty() {
            return Ok(());
        }
        let Some(dir) = self.room_data_dir() else {
            return Ok(());
        };
        crate::offline_trust::mark_phone_list_pending(
            &crate::offline_trust::db_path(&dir),
            &held,
            now_ms(),
        )
    }

    /// At load: the ids the offline revocation marker still holds (retried, then the marker cleared).
    pub(super) fn offline_marker_ids(&self) -> Vec<String> {
        let Some(dir) = self.room_data_dir() else {
            return Vec::new();
        };
        crate::offline_trust::phone_list_pending_ids(&crate::offline_trust::db_path(&dir))
            .unwrap_or_else(|e| {
                tracing::warn!(%e, "the offline revocation marker does not read; the offline store stays closed until it does");
                Vec::new()
            })
    }

    /// The journaled revocations; a journal that does not parse is moved aside (its phones are
    /// already gone from this machine's list) so it never blocks the ones journaled after it.
    fn read_room_revocations(path: &Path) -> std::io::Result<RoomRevocations> {
        let raw = match std::fs::read(path) {
            Ok(raw) => raw,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(RoomRevocations::new()),
            Err(e) => return Err(e),
        };
        match serde_json::from_slice::<RoomRevocations>(&raw) {
            Ok(map) => Ok(map),
            Err(e) => {
                let aside = path.with_extension(format!("json.unreadable-{}", super::now_ms()));
                tracing::warn!(%e, "the pending phone revocations did not parse; moved aside");
                std::fs::rename(path, aside)?;
                Ok(RoomRevocations::new())
            }
        }
    }

    fn write_room_revocations(path: &Path, map: &RoomRevocations) -> std::io::Result<()> {
        if map.is_empty() {
            return match std::fs::remove_file(path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            };
        }
        let bytes = serde_json::to_vec(map).map_err(std::io::Error::other)?;
        write_atomic(path, &bytes)
    }

    /// Journals removed phones; called under `change` before the removal touches anything. When the
    /// file cannot be written the revocations are kept in memory and retried the same way (they are
    /// then lost only if this host stops before Pen takes them), and the error is returned so the
    /// removal reports that it was not fully saved.
    pub(super) fn journal_room_revocations(
        &self,
        removed: &RoomRevocations,
    ) -> std::io::Result<()> {
        let Some(path) = self.room_revocations_path() else {
            return Ok(());
        };
        let _journal = self
            .room_revocations
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let written = Self::read_room_revocations(&path).and_then(|mut map| {
            for (k, at) in removed {
                let e = map.entry(k.clone()).or_insert(*at);
                *e = (*e).max(*at);
            }
            Self::write_room_revocations(&path, &map)
        });
        if written.is_err() {
            let mut held = self
                .room_unjournaled
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            for (k, at) in removed {
                let e = held.entry(k.clone()).or_insert(*at);
                *e = (*e).max(*at);
            }
        }
        written
    }

    /// The revocations Pen has not taken yet (journal plus any held in memory); an unreadable journal
    /// counts as pending (empty only after a successful read).
    pub fn pending_room_revocations(&self) -> RoomRevocations {
        self.try_pending_room_revocations().unwrap_or_default()
    }

    fn try_pending_room_revocations(&self) -> std::io::Result<RoomRevocations> {
        let Some(path) = self.room_revocations_path() else {
            return Ok(RoomRevocations::new());
        };
        let _journal = self
            .room_revocations
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let mut map = Self::read_room_revocations(&path)?;
        for (k, at) in self
            .room_unjournaled
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
        {
            let e = map.entry(k.clone()).or_insert(*at);
            *e = (*e).max(*at);
        }
        Ok(map)
    }

    /// Hands the pending revocations to rotate in chunks, dropping each chunk (from the journal and
    /// from memory) only after rotate confirmed Pen recorded it. True when nothing is left.
    pub async fn flush_room_revocations_with<F, Fut>(&self, rotate: F) -> bool
    where
        F: Fn(RoomRevocations) -> Fut,
        Fut: Future<Output = bool>,
    {
        let Some(path) = self.room_revocations_path() else {
            return true;
        };
        let _flush = self.room_flush.lock().await;
        loop {
            // An unreadable journal still lets the revocations held in memory through; the flush then
            // reports incomplete so the retry loop keeps going.
            let (chunk, journal_ok): (RoomRevocations, bool) = match self
                .try_pending_room_revocations()
            {
                Ok(pending) => (pending.into_iter().take(ROTATE_CHUNK).collect(), true),
                Err(e) => {
                    tracing::warn!(%e, "the pending phone revocations could not be read; retrying");
                    let held = self
                        .room_unjournaled
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .clone();
                    (held.into_iter().take(ROTATE_CHUNK).collect(), false)
                }
            };
            if chunk.is_empty() {
                return journal_ok;
            }
            if !rotate(chunk.clone()).await {
                return false;
            }
            let _journal = self
                .room_revocations
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            {
                let mut held = self
                    .room_unjournaled
                    .lock()
                    .unwrap_or_else(|p| p.into_inner());
                held.retain(|k, at| chunk.get(k).is_none_or(|taken| *at > *taken));
            }
            if !journal_ok {
                continue;
            }
            let written = Self::read_room_revocations(&path).and_then(|mut map| {
                // a removal journaled again meanwhile with a later time stays for the next round
                map.retain(|k, at| chunk.get(k).is_none_or(|taken| *at > *taken));
                Self::write_room_revocations(&path, &map)
            });
            if let Err(e) = written {
                tracing::warn!(%e, "rotated phone revocations could not be dropped from the journal");
                return false;
            }
        }
    }

    /// Pen's account.room.rotate on this machine: true only when Pen recorded the revocations in its
    /// account room (`rotated: true`).
    async fn rotate_room_key_at_pen(data_dir: PathBuf, removed: RoomRevocations) -> bool {
        match crate::identity::pen_request_within(
            &data_dir,
            serde_json::json!({ "op": "account.room.rotate", "revokePhones": removed }),
            ROTATE_TIMEOUT,
        )
        .await
        {
            Ok(answer) => answer
                .get("rotated")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false),
            Err(e) => {
                tracing::warn!(
                    ?e,
                    "Pen did not take the account room key rotation for removed phones; retrying"
                );
                false
            }
        }
    }

    /// Replays the pending revocations to Pen in the background until none is left (one task at a
    /// time, 1 s doubling to 5 min between attempts).
    pub fn flush_room_revocations_later(self: &Arc<Self>) {
        let Some(data_dir) = self.room_data_dir() else {
            return;
        };
        if self.room_rotating.swap(true, Ordering::SeqCst) {
            return;
        }
        let phones = self.clone();
        tokio::spawn(async move {
            let mut wait = Duration::from_secs(1);
            loop {
                let dir = data_dir.clone();
                let done = phones
                    .flush_room_revocations_with(|removed| {
                        Self::rotate_room_key_at_pen(dir.clone(), removed)
                    })
                    .await;
                if done {
                    phones.room_rotating.store(false, Ordering::SeqCst);
                    // A removal journaled after the last read found the flag still set: take it now.
                    if phones
                        .try_pending_room_revocations()
                        .is_ok_and(|p| p.is_empty())
                        || phones.room_rotating.swap(true, Ordering::SeqCst)
                    {
                        return;
                    }
                    continue;
                }
                tokio::time::sleep(wait).await;
                wait = (wait * 2).min(RETRY_MAX);
            }
        });
    }
}

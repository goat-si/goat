//! Mesh-wide account room key rotation for removed phones (Pen `account.room.rotate`).
//!
//! A phone removed here must stop receiving the account room key on every machine of the mesh, also
//! on one whose own phone list still names it. Its Noise key is written to
//! `mesh/phones.room-revocations.json` before the removal changes memory, the node's list or
//! `phones.json`, and leaves that journal only after this machine's Pen took the rotation (Pen
//! replicates it to the other members). A crash, a Pen restart or a Pen that is not running yet
//! never loses a revocation: the journal is replayed on every Pen registration until Pen takes it.

use std::collections::BTreeSet;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use super::{Phones, Store, write_atomic};

pub(super) const ROOM_REVOCATIONS_FILE: &str = "phones.room-revocations.json";
/// Pen's account.room.rotate takes at most this many keys per call.
const ROTATE_CHUNK: usize = 64;
/// Covers Pen's rotation plus its push to the other members (one or two parallel rounds).
const ROTATE_TIMEOUT: Duration = Duration::from_secs(20);
const RETRY_MAX: Duration = Duration::from_secs(60);

impl Phones {
    fn room_revocations_path(&self) -> Option<PathBuf> {
        match &self.store {
            Store::File { phones, .. } => phones.parent().map(|d| d.join(ROOM_REVOCATIONS_FILE)),
            Store::Memory | Store::Broken => None,
        }
    }

    /// The pending revocations; a journal that does not parse is moved aside (its phones are already
    /// gone from this machine's list) so it never blocks the ones journaled after it.
    fn read_room_revocations(path: &Path) -> std::io::Result<BTreeSet<String>> {
        let raw = match std::fs::read(path) {
            Ok(raw) => raw,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeSet::new()),
            Err(e) => return Err(e),
        };
        match serde_json::from_slice::<BTreeSet<String>>(&raw) {
            Ok(set) => Ok(set),
            Err(e) => {
                let aside = path.with_extension(format!("json.unreadable-{}", super::now_ms()));
                tracing::warn!(%e, "the pending phone revocations did not parse; moved aside");
                std::fs::rename(path, aside)?;
                Ok(BTreeSet::new())
            }
        }
    }

    fn write_room_revocations(path: &Path, set: &BTreeSet<String>) -> std::io::Result<()> {
        if set.is_empty() {
            return match std::fs::remove_file(path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            };
        }
        let bytes = serde_json::to_vec(set).map_err(std::io::Error::other)?;
        write_atomic(path, &bytes)
    }

    /// Journals removed phones' Noise keys; called under `change` before the removal touches anything.
    pub(super) fn journal_room_revocations(&self, noise_pubs: &[String]) -> std::io::Result<()> {
        let Some(path) = self.room_revocations_path() else {
            return Ok(());
        };
        let _journal = self
            .room_revocations
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let mut set = Self::read_room_revocations(&path)?;
        let before = set.len();
        set.extend(noise_pubs.iter().filter(|p| !p.is_empty()).cloned());
        if set.len() == before {
            return Ok(());
        }
        Self::write_room_revocations(&path, &set)
    }

    /// The journaled keys not yet taken by Pen (tests and the retry loop).
    pub fn pending_room_revocations(&self) -> Vec<String> {
        let Some(path) = self.room_revocations_path() else {
            return Vec::new();
        };
        let _journal = self
            .room_revocations
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        Self::read_room_revocations(&path)
            .map(|s| s.into_iter().collect())
            .unwrap_or_default()
    }

    /// Hands the journal to rotate in chunks, dropping each chunk only after rotate confirmed it. True
    /// when the journal is empty afterwards.
    pub async fn flush_room_revocations_with<F, Fut>(&self, rotate: F) -> bool
    where
        F: Fn(Vec<String>) -> Fut,
        Fut: Future<Output = bool>,
    {
        let Some(path) = self.room_revocations_path() else {
            return true;
        };
        let _flush = self.room_flush.lock().await;
        loop {
            let chunk: Vec<String> = {
                let _journal = self
                    .room_revocations
                    .lock()
                    .unwrap_or_else(|p| p.into_inner());
                match Self::read_room_revocations(&path) {
                    Ok(set) => set.into_iter().take(ROTATE_CHUNK).collect(),
                    Err(e) => {
                        tracing::warn!(%e, "the pending phone revocations could not be read");
                        return false;
                    }
                }
            };
            if chunk.is_empty() {
                return true;
            }
            if !rotate(chunk.clone()).await {
                return false;
            }
            let _journal = self
                .room_revocations
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let written = Self::read_room_revocations(&path).and_then(|mut set| {
                for k in &chunk {
                    set.remove(k);
                }
                Self::write_room_revocations(&path, &set)
            });
            if let Err(e) = written {
                tracing::warn!(%e, "rotated phone revocations could not be dropped from the journal");
                return false;
            }
        }
    }

    /// Pen's account.room.rotate on this machine. A node with no account room answers rotated=false,
    /// which also settles the revocation (there is no key to replace here).
    async fn rotate_room_key_at_pen(data_dir: PathBuf, noise_pubs: Vec<String>) -> bool {
        match crate::identity::pen_request_within(
            &data_dir,
            serde_json::json!({ "op": "account.room.rotate", "revokeNoisePubs": noise_pubs }),
            ROTATE_TIMEOUT,
        )
        .await
        {
            Ok(_) => true,
            Err(e) => {
                tracing::warn!(
                    ?e,
                    "Pen did not take the account room key rotation for removed phones; retrying"
                );
                false
            }
        }
    }

    /// One direct rotation for removals the journal could not hold (best effort, logged on failure).
    pub(super) fn rotate_room_key_once(self: &Arc<Self>, noise_pubs: Vec<String>) {
        let Some(data_dir) = self.room_data_dir() else {
            return;
        };
        tokio::spawn(async move {
            for chunk in noise_pubs.chunks(ROTATE_CHUNK) {
                Self::rotate_room_key_at_pen(data_dir.clone(), chunk.to_vec()).await;
            }
        });
    }

    fn room_data_dir(&self) -> Option<PathBuf> {
        self.room_revocations_path()
            .and_then(|p| p.parent().and_then(Path::parent).map(Path::to_path_buf))
    }

    /// Replays the journal to Pen in the background until it is empty (one task at a time, 1 s
    /// doubling to 60 s between attempts).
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
                    .flush_room_revocations_with(|pubs| {
                        Self::rotate_room_key_at_pen(dir.clone(), pubs)
                    })
                    .await;
                if done {
                    phones.room_rotating.store(false, Ordering::SeqCst);
                    // A removal journaled after the last read found the flag still set: take it now.
                    if phones.pending_room_revocations().is_empty()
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

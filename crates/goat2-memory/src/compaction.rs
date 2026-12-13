//! Idle-aware periodic compaction: the host's maintenance loop calls
//! [MemoryStore::compact_if_needed] on a timer, and it does no file reads, vacuum or WAL
//! checkpoint when nothing changed since the last compaction.

use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::time::UNIX_EPOCH;

use goat2_contracts::MemoryCompactResult;

use crate::io::{atomic_remove, atomic_write};
use crate::paths::{HISTORY_DIR, resolve_no_symlinks};
use crate::{MemoryError, MemoryStore};

/// While idle, compaction still runs once per this period so the time-based sync GC (the
/// 14-day peer live window) makes progress without any new write.
pub const COMPACTION_IDLE_SWEEP_MS: u64 = 60 * 60 * 1000;

/// Cheap snapshot of every input [MemoryStore::gc_and_compact] works on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CompactionFingerprint {
    /// Rows changed through the sync database's only connection (journal, inbox, peers, acks).
    sync_changes: u64,
    /// Writes to the full-text index.
    index_writes: u64,
    /// Name, length and modification time of every history file (stat only, no reads).
    history: u64,
}

/// Fingerprint and time of the last completed compaction.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CompactionMark {
    fingerprint: CompactionFingerprint,
    at_ms: u64,
}

impl MemoryStore {
    /// Runs [Self::gc_and_compact] only when it can have work: the journal, inbox, peers, index
    /// or history changed since the last compaction, an inbox entry passed its TTL, or
    /// [COMPACTION_IDLE_SWEEP_MS] passed. Returns None (and touches nothing) otherwise.
    pub fn compact_if_needed(
        &mut self,
        ts_ms: u64,
    ) -> Result<Option<MemoryCompactResult>, MemoryError> {
        let fingerprint = self.compaction_fingerprint()?;
        let due = match self.last_compaction {
            _ if self.wal_purge_pending.is_some() => true,
            None => true,
            Some(mark) => {
                mark.fingerprint != fingerprint
                    || ts_ms.saturating_sub(mark.at_ms) >= COMPACTION_IDLE_SWEEP_MS
                    || self.sync_db.has_expired_inbox(ts_ms)?
            }
        };
        if !due {
            return Ok(None);
        }
        let result = self.gc_and_compact(ts_ms)?;
        Ok(Some(result))
    }

    /// Truncates both write-ahead logs after a forget. The durable marker is written first, so
    /// the obligation survives a crash or restart; both logs are tried, and only when both
    /// succeed is the marker removed. On failure the purge stays pending (see
    /// [Self::pending_wal_purge]) and the first error is returned.
    pub(crate) fn purge_wals(&mut self) -> Result<(), MemoryError> {
        let result = write_wal_purge_marker(&self.root).and_then(|()| {
            let index = self.index.purge_wal();
            let sync = self.sync_db.purge_wal();
            index.and(sync)
        });
        let result = result
            .and_then(|()| atomic_remove(&self.root, Path::new(WAL_PURGE_MARKER)).map(|_| ()));
        self.wal_purge_pending = match &result {
            Ok(()) => None,
            Err(MemoryError::WalPurgeIncomplete { db, reason }) => {
                Some((db.clone(), reason.clone()))
            }
            Err(other) => Some(("memory".to_owned(), other.to_string())),
        };
        result
    }

    /// At open: a marker left by an unfinished purge (crash, restart, busy reader, or the
    /// secure-delete migration) is retried now and stays pending if it still cannot finish.
    pub(crate) fn resume_wal_purge(&mut self) -> Result<(), MemoryError> {
        if resolve_no_symlinks(&self.root, Path::new(WAL_PURGE_MARKER))?.exists() {
            let _still_pending = self.purge_wals();
        }
        Ok(())
    }

    /// Upper bound on how long the background GC loop may sleep without delaying a pending
    /// forget WAL purge, an inbox TTL expiration, or the hourly idle sync GC sweep.
    pub fn next_compaction_cap_ms(&self, ts_ms: u64, base_ms: u64) -> u64 {
        let floor = base_ms.max(1_000);
        if self.wal_purge_pending.is_some() {
            return floor;
        }
        let mut cap = COMPACTION_IDLE_SWEEP_MS;
        if let Ok(Some(expiry_ms)) = self.sync_db.next_inbox_expiry_ms() {
            let until_expiry = expiry_ms.saturating_sub(ts_ms);
            cap = cap.min(until_expiry.max(floor));
        }
        cap.max(floor)
    }

    /// A forget that could not yet remove old page images from a write-ahead log (a reader held
    /// it, or I/O failed). The forget itself is applied; maintenance retries the purge.
    pub fn pending_wal_purge(&self) -> Option<MemoryError> {
        self.wal_purge_pending
            .as_ref()
            .map(|(db, reason)| MemoryError::WalPurgeIncomplete {
                db: db.clone(),
                reason: reason.clone(),
            })
    }

    /// Records the state left by a finished compaction so its own trims and deletes do not make
    /// the next timer tick run again.
    pub(crate) fn mark_compacted(&mut self, ts_ms: u64) -> Result<(), MemoryError> {
        let fingerprint = self.compaction_fingerprint()?;
        self.last_compaction = Some(CompactionMark {
            fingerprint,
            at_ms: ts_ms,
        });
        Ok(())
    }

    fn compaction_fingerprint(&self) -> Result<CompactionFingerprint, MemoryError> {
        Ok(CompactionFingerprint {
            sync_changes: self.sync_db.total_changes(),
            index_writes: self.index.total_writes(),
            history: history_stat_signature(&self.root)?,
        })
    }
}

/// Durable record that old page images may still sit in a write-ahead log and must be purged.
pub const WAL_PURGE_MARKER: &str = ".index/wal-purge-pending";

pub(crate) fn write_wal_purge_marker(root: &Path) -> Result<(), MemoryError> {
    atomic_write(
        root,
        Path::new(WAL_PURGE_MARKER),
        b"1
",
    )
}

fn history_stat_signature(root: &Path) -> Result<u64, MemoryError> {
    let dir = resolve_no_symlinks(root, Path::new(HISTORY_DIR))?;
    let mut entries = Vec::new();
    match fs::read_dir(&dir) {
        Ok(read) => {
            for entry in read {
                let entry = entry?;
                let meta = entry.metadata()?;
                let modified = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_nanos());
                entries.push((entry.file_name(), meta.len(), modified));
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => return Err(err.into()),
    }
    entries.sort();
    let mut hasher = DefaultHasher::new();
    entries.hash(&mut hasher);
    Ok(hasher.finish())
}

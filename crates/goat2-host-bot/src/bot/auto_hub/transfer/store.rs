//! A bounded spool. A slot holds one contiguous prefix. Starting a later revision
//! invalidates its predecessor atomically but keeps old blocks for verified reuse.
//!
//! The file is incremental auto-vacuum: blocks a later revision drops (a smaller archive, a
//! shorter restart) go back to the file system instead of keeping the spool at its largest size.
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use goat2_thread_store::sqlite_space;
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use sha2::{Digest, Sha256};

pub(super) const CHUNK: usize = 64 * 1024;
const LIMIT: usize = 128 * 1024 * 1024;
const DB_NAME: &str = "hub-transfer.sqlite";
/// The spool's largest possible file (`max_page_count` 262144 at the default 4 KiB page): an older
/// `auto_vacuum = NONE` spool converts with one VACUUM whatever its size.
const CONVERT_MAX_BYTES: u64 = 1 << 30;
type Result<T> = std::result::Result<T, String>;

pub(super) fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub(in crate::bot::auto_hub) struct Store(Connection);

/// Outcome of a conditional slot clear in [`Store`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ClearOutcome {
    /// Slot existed and was deleted (and space reclaimed).
    Cleared,
    /// Slot did not exist; no write occurred.
    Absent,
    /// Slot existed but its `op` did not match the clear predicate; kept intact.
    Kept,
}

fn db_error(error: rusqlite::Error) -> String {
    format!("hub transfer storage: {error}")
}

#[cfg(test)]
static OPEN_COUNTS: Mutex<Option<std::collections::BTreeMap<PathBuf, usize>>> = Mutex::new(None);

#[cfg(test)]
fn record_open(root: &Path) {
    let mut guard = OPEN_COUNTS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let map = guard.get_or_insert_with(std::collections::BTreeMap::new);
    *map.entry(root.to_path_buf()).or_insert(0) += 1;
}

#[cfg(test)]
pub(in crate::bot::auto_hub) fn open_count(root: &Path) -> usize {
    let key = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    OPEN_COUNTS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .as_ref()
        .and_then(|map| map.get(&key).copied())
        .unwrap_or(0)
}

#[cfg(test)]
pub(in crate::bot::auto_hub) fn reset_open_count(root: &Path) {
    let key = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    if let Some(map) = OPEN_COUNTS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .as_mut()
    {
        map.remove(&key);
    }
}

/// Restores fullfsync/FULL durability unconditionally after a non-final streaming chunk commit.
struct RelaxedSyncGuard<'a>(&'a mut Connection);

impl<'a> RelaxedSyncGuard<'a> {
    fn enter(db: &'a mut Connection) -> Result<Self> {
        db.execute_batch("PRAGMA synchronous=NORMAL; PRAGMA fullfsync=OFF;")
            .map_err(db_error)?;
        Ok(Self(db))
    }
}

impl Drop for RelaxedSyncGuard<'_> {
    fn drop(&mut self) {
        let _ = self
            .0
            .execute_batch("PRAGMA synchronous=FULL; PRAGMA fullfsync=ON;");
    }
}

/// Checkpoints the WAL back into the main database file with full durability and verifies that
/// every WAL frame was flushed (`busy == 0` and `checkpointed == log`).
fn sync_durable(db: &Connection) -> Result<()> {
    let (busy, log, checkpointed): (i64, i64, i64) = db
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .map_err(db_error)?;
    if busy != 0 || (log >= 0 && checkpointed < log) {
        return Err(format!(
            "hub transfer storage: incomplete durable checkpoint (busy={busy}, log={log}, checkpointed={checkpointed})"
        ));
    }
    Ok(())
}

/// The conversion VACUUM runs at most once per spool file and process: the spool is opened for
/// every operation, and a conversion that failed (a busy lock, a full disk) waits for a restart.
fn first_conversion_attempt(path: &Path) -> bool {
    static TRIED: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());
    TRIED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(path.to_path_buf())
}

/// Most passes [reclaim] makes: each shrinks the file, which lowers the budget for the next.
const RECLAIM_PASSES: usize = 8;

/// Returns freelist pages above the shared budget to the file system: a replaced slot frees up to a
/// whole archive at once, far more than the commit-path batch. The budget is a share of the file,
/// so it is computed again after every shrink.
fn reclaim(db: &Connection) {
    for _ in 0..RECLAIM_PASSES {
        let step = sqlite_space::read_free_space(db).and_then(|space| {
            let excess = u32::try_from(sqlite_space::excess_pages(&space)).unwrap_or(u32::MAX);
            sqlite_space::incremental_vacuum(db, excess)
        });
        match step {
            Ok(0) => break,
            Ok(_) => {}
            Err(error) => {
                tracing::debug!(%error, "hub transfer spool reclaim deferred");
                break;
            }
        }
    }
    if let Err(error) = sync_durable(db) {
        tracing::debug!(%error, "hub transfer spool checkpoint deferred");
    }
}

impl Store {
    /// Returns true if the spool file already exists on disk (avoiding creating it on idle checks).
    pub(super) fn exists(root: &Path) -> bool {
        root.join(DB_NAME).exists()
    }

    pub(in crate::bot::auto_hub) fn open(root: &Path) -> Result<Self> {
        let root = root.canonicalize().map_err(|e| e.to_string())?;
        #[cfg(test)]
        record_open(&root);
        #[cfg(windows)]
        let mut pins = Vec::new();
        for suffix in ["", "-journal", "-wal", "-shm"] {
            let path = root.join(format!("{DB_NAME}{suffix}"));
            match path.symlink_metadata() {
                Ok(meta) if meta.is_file() => {
                    #[cfg(unix)]
                    if std::os::unix::fs::MetadataExt::nlink(&meta) != 1 {
                        return Err("linked hub spool".into());
                    }
                    #[cfg(windows)]
                    pins.push(
                        goat2_host_kit::durable_fs::windows_links::pin_unique(&path)
                            .map_err(|_| "linked hub spool")?,
                    );
                }
                Ok(_) => return Err("invalid hub spool".into()),
                #[cfg(windows)]
                Err(e) if suffix.is_empty() && e.kind() == std::io::ErrorKind::NotFound => {
                    use std::os::windows::fs::OpenOptionsExt;
                    // Create exclusively and deny deletion until SQLite owns the database.
                    pins.push(
                        std::fs::OpenOptions::new()
                            .create_new(true)
                            .write(true)
                            .share_mode(3) // FILE_SHARE_READ | FILE_SHARE_WRITE
                            .open(&path)
                            .map_err(|e| e.to_string())?,
                    );
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                Err(e) => return Err(e.to_string()),
            }
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(root.join(DB_NAME))
            {
                Ok(file) => file.sync_all().map_err(|e| e.to_string())?,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
                Err(e) => return Err(e.to_string()),
            }
        }
        let db = Connection::open_with_flags(
            root.join(DB_NAME),
            OpenFlags::default() | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )
        .map_err(db_error)?;
        #[cfg(windows)]
        drop(pins); // SQLite must be able to remove its rollback journal.
        // Before the first table: a new spool starts incremental.
        let mode = sqlite_space::prefer_incremental(&db).map_err(db_error)?;
        db.execute_batch(
            "PRAGMA trusted_schema=OFF;
             PRAGMA synchronous=FULL;
             PRAGMA fullfsync=ON;
             PRAGMA max_page_count=262144;
             CREATE TABLE IF NOT EXISTS streams (
               slot TEXT PRIMARY KEY, op TEXT NOT NULL, meta BLOB NOT NULL,
               digest TEXT NOT NULL, bytes INTEGER NOT NULL, next INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS blocks (
               slot TEXT NOT NULL, idx INTEGER NOT NULL, data BLOB NOT NULL,
               PRIMARY KEY(slot,idx)
             );",
        )
        .map_err(db_error)?;
        if mode == sqlite_space::AutoVacuum::Legacy && first_conversion_attempt(&root) {
            match sqlite_space::convert_to_incremental(&db, CONVERT_MAX_BYTES) {
                Ok(true) => {
                    tracing::info!("hub transfer spool converted to incremental auto_vacuum")
                }
                Ok(false) => {}
                Err(error) => {
                    tracing::warn!(%error, "hub transfer spool auto_vacuum conversion skipped")
                }
            }
        }
        // Enable WAL after any legacy auto_vacuum conversion VACUUM so intermediate streaming
        // chunks can commit without per-chunk fullfsync while keeping FULL/fullfsync=ON as the
        // default for single-shot durable writes (`save`/`replace`/`start`).
        db.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA synchronous=FULL;
             PRAGMA fullfsync=ON;
             PRAGMA journal_size_limit=67108864;",
        )
        .map_err(db_error)?;
        reclaim(&db);
        Ok(Self(db))
    }

    pub(super) fn meta(&self, slot: &str, op: &str) -> Result<Option<Vec<u8>>> {
        self.0
            .query_row(
                "SELECT meta FROM streams WHERE slot=? AND op=?",
                [slot, op],
                |row| row.get(0),
            )
            .optional()
            .map_err(db_error)
    }

    pub(super) fn start(
        &mut self,
        slot: &str,
        op: &str,
        meta: &[u8],
        digest: &str,
        bytes: usize,
    ) -> Result<usize> {
        if !(1..=LIMIT).contains(&bytes) || digest.len() != 64 || meta.len() > CHUNK {
            return Err("invalid hub manifest".into());
        }
        let tx = self.0.transaction().map_err(db_error)?;
        let existing = tx
            .query_row(
                "SELECT meta=?, digest=?, bytes=?, next FROM streams WHERE slot=? AND op=?",
                params![meta, digest, bytes as i64, slot, op],
                |row| {
                    Ok((
                        row.get::<_, bool>(0)?
                            && row.get::<_, bool>(1)?
                            && row.get::<_, bool>(2)?,
                        row.get::<_, u32>(3)? as usize,
                    ))
                },
            )
            .optional()
            .map_err(db_error)?;
        if let Some((same, next)) = existing {
            return if same {
                Ok(next)
            } else {
                Err("conflicting hub manifest".into())
            };
        }
        tx.execute(
            "INSERT OR REPLACE INTO streams VALUES(?,?,?,?,?,0)",
            params![slot, op, meta, digest, bytes as i64],
        )
        .map_err(db_error)?;
        tx.execute(
            "DELETE FROM blocks WHERE slot=? AND idx>=?",
            params![slot, bytes.div_ceil(CHUNK) as i64],
        )
        .map_err(db_error)?;
        tx.commit().map_err(db_error)?;
        reclaim(&self.0);
        Ok(0)
    }

    pub(super) fn append(
        &mut self,
        slot: &str,
        op: &str,
        index: usize,
        data: &[u8],
        digest: &str,
    ) -> Result<usize> {
        if data.len() > CHUNK || hash(data) != digest {
            return Err("invalid hub block digest".into());
        }
        // Read stream bounds before entering the transaction so non-final chunks can relax
        // synchronous/fullfsync (SQLite forbids changing PRAGMA synchronous inside a transaction).
        let (total, next): (usize, usize) = self
            .0
            .query_row(
                "SELECT bytes,next FROM streams WHERE slot=? AND op=?",
                [slot, op],
                |row| {
                    Ok((
                        row.get::<_, u32>(0)? as usize,
                        row.get::<_, u32>(1)? as usize,
                    ))
                },
            )
            .map_err(db_error)?;
        let total_chunks = total.div_ceil(CHUNK);
        if index > next || index >= total_chunks || data.len() != (total - index * CHUNK).min(CHUNK)
        {
            return Err("out of order hub block".into());
        }
        if index < next {
            let same: bool = self
                .0
                .query_row(
                    "SELECT data=? FROM blocks WHERE slot=? AND idx=?",
                    params![data, slot, index as i64],
                    |row| row.get(0),
                )
                .map_err(db_error)?;
            if !same {
                return Err("conflicting hub block".into());
            }
            if next == total_chunks {
                sync_durable(&self.0)?;
            }
            return Ok(next);
        }
        let is_final = index + 1 == total_chunks;
        let commit_chunk = |db: &mut Connection| -> Result<()> {
            let tx = db.transaction().map_err(db_error)?;
            tx.execute(
                "INSERT OR REPLACE INTO blocks VALUES(?,?,?)",
                params![slot, index as i64, data],
            )
            .map_err(db_error)?;
            tx.execute("UPDATE streams SET next=next+1 WHERE slot=?", [slot])
                .map_err(db_error)?;
            tx.commit().map_err(db_error)?;
            Ok(())
        };
        if !is_final {
            let relaxed = RelaxedSyncGuard::enter(&mut self.0)?;
            commit_chunk(relaxed.0)?;
        } else {
            commit_chunk(&mut self.0)?;
            sync_durable(&self.0)?;
        }
        Ok(index + 1)
    }

    pub(super) fn reuse(
        &mut self,
        slot: &str,
        op: &str,
        index: usize,
        digest: &str,
    ) -> Result<bool> {
        let cached: Option<Vec<u8>> = self
            .0
            .query_row(
                "SELECT data FROM blocks WHERE slot=? AND idx=?",
                params![slot, index as i64],
                |row| row.get(0),
            )
            .optional()
            .map_err(db_error)?;
        let Some(data) = cached.filter(|v| hash(v) == digest) else {
            return Ok(false);
        };
        self.append(slot, op, index, &data, digest)?;
        Ok(true)
    }

    pub(super) fn load(&self, slot: &str, op: &str) -> Result<(Vec<u8>, Vec<u8>)> {
        sync_durable(&self.0)?;
        let tx = self.0.unchecked_transaction().map_err(db_error)?;
        let (meta, digest, total, next): (Vec<u8>, String, usize, usize) = tx
            .query_row(
                "SELECT meta,digest,bytes,next FROM streams WHERE slot=? AND op=?",
                [slot, op],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get::<_, u32>(2)? as usize,
                        row.get::<_, u32>(3)? as usize,
                    ))
                },
            )
            .map_err(db_error)?;
        if !(1..=LIMIT).contains(&total) || next != total.div_ceil(CHUNK) {
            return Err("incomplete hub archive".into());
        }
        let mut out = Vec::with_capacity(total);
        let mut stmt = tx
            .prepare("SELECT idx,data FROM blocks WHERE slot=? ORDER BY idx")
            .map_err(db_error)?;
        let mut rows = stmt.query([slot]).map_err(db_error)?;
        while let Some(row) = rows.next().map_err(db_error)? {
            let idx = row.get::<_, u32>(0).map_err(db_error)? as usize;
            let data: Vec<u8> = row.get(1).map_err(db_error)?;
            if idx >= next
                || idx * CHUNK != out.len()
                || data.len() != (total - out.len()).min(CHUNK)
            {
                return Err("invalid hub archive block".into());
            }
            out.extend_from_slice(&data);
        }
        if out.len() != total || hash(&out) != digest {
            return Err("hub archive digest mismatch".into());
        }
        Ok((meta, out))
    }
}

impl Store {
    /// Atomic local snapshot. A crash cannot leave a partly sealed revision
    /// that a recovering writer might mistake for a completed export.
    pub(super) fn save(&mut self, slot: &str, op: &str, meta: &[u8], bytes: &[u8]) -> Result<()> {
        if bytes.is_empty() || bytes.len() > LIMIT || meta.len() > 2 * 1024 * 1024 {
            return Err("Hub snapshot exceeds budget".into());
        }
        if let Some(previous) = self.meta(slot, op)? {
            if previous != meta || self.load(slot, op)?.1 != bytes {
                return Err("conflicting Hub snapshot".into());
            }
            return Ok(());
        }
        self.replace(slot, op, meta, bytes)
    }

    /// Like [Self::save] for a slot that keeps only the latest value: the old one goes in the
    /// same transaction.
    pub(super) fn replace(
        &mut self,
        slot: &str,
        op: &str,
        meta: &[u8],
        bytes: &[u8],
    ) -> Result<()> {
        if bytes.is_empty() || bytes.len() > LIMIT || meta.len() > 2 * 1024 * 1024 {
            return Err("Hub snapshot exceeds budget".into());
        }
        let tx = self.0.transaction().map_err(db_error)?;
        tx.execute("DELETE FROM blocks WHERE slot=?", [slot])
            .map_err(db_error)?;
        tx.execute(
            "INSERT OR REPLACE INTO streams VALUES(?,?,?,?,?,?)",
            params![
                slot,
                op,
                meta,
                hash(bytes),
                bytes.len() as i64,
                bytes.len().div_ceil(CHUNK) as i64
            ],
        )
        .map_err(db_error)?;
        for (i, data) in bytes.chunks(CHUNK).enumerate() {
            tx.execute(
                "INSERT INTO blocks VALUES(?,?,?)",
                params![slot, i as i64, data],
            )
            .map_err(db_error)?;
        }
        tx.commit().map_err(db_error)?;
        reclaim(&self.0);
        Ok(())
    }

    /// Removes `slot` and its blocks unconditionally, then incrementally reclaims freed pages.
    /// Returns `true` when a row was removed.
    #[allow(dead_code)]
    pub(super) fn clear(&mut self, slot: &str) -> Result<bool> {
        Ok(self.clear_if_not_op(slot, None)? == ClearOutcome::Cleared)
    }

    /// Removes `slot` and its blocks unless its recorded `op` equals `keep_op`, then
    /// incrementally reclaims freed pages. Performs zero writes when absent or kept.
    pub(super) fn clear_if_not_op(
        &mut self,
        slot: &str,
        keep_op: Option<&str>,
    ) -> Result<ClearOutcome> {
        let existing: Option<String> = self
            .0
            .query_row("SELECT op FROM streams WHERE slot=?", [slot], |row| {
                row.get(0)
            })
            .optional()
            .map_err(db_error)?;
        let Some(op) = existing else {
            return Ok(ClearOutcome::Absent);
        };
        if keep_op.is_some_and(|keep| keep == op) {
            return Ok(ClearOutcome::Kept);
        }
        self.delete_slot(slot, &op)
    }

    /// Removes `slot` and its blocks only when its recorded `op` equals `expected_op`, then
    /// incrementally reclaims freed pages. Performs zero writes when absent or mismatched.
    pub(super) fn clear_if_op(&mut self, slot: &str, expected_op: &str) -> Result<ClearOutcome> {
        let existing: Option<String> = self
            .0
            .query_row("SELECT op FROM streams WHERE slot=?", [slot], |row| {
                row.get(0)
            })
            .optional()
            .map_err(db_error)?;
        let Some(op) = existing else {
            return Ok(ClearOutcome::Absent);
        };
        if op != expected_op {
            return Ok(ClearOutcome::Kept);
        }
        self.delete_slot(slot, &op)
    }

    fn delete_slot(&mut self, slot: &str, expected_op: &str) -> Result<ClearOutcome> {
        let tx = self.0.transaction().map_err(db_error)?;
        let removed = tx
            .execute(
                "DELETE FROM streams WHERE slot=? AND op=?",
                params![slot, expected_op],
            )
            .map_err(db_error)?;
        if removed == 0 {
            tx.commit().map_err(db_error)?;
            return Ok(ClearOutcome::Kept);
        }
        tx.execute("DELETE FROM blocks WHERE slot=?", [slot])
            .map_err(db_error)?;
        tx.commit().map_err(db_error)?;
        reclaim(&self.0);
        Ok(ClearOutcome::Cleared)
    }
}

#[cfg(test)]
#[path = "store_tests.rs"]
mod checks;

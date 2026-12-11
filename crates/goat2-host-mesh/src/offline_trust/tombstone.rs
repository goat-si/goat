//! Fail-closed revocation and key loss.
//!
//! A revoked phone (removed from this host, which also journals the mesh-wide revocation in
//! `phones.room-revocations.json`) gets an active tombstone: its queued entries and uplink key are
//! deleted in the same transaction and every later accept, lease, enqueue or approval for it is
//! refused. A lost data key gives every device a `key_lost` tombstone that is not active (the phone
//! may be issued a new key) but whose epoch floor refuses every envelope sealed under the old keys,
//! so a stale approval re-queued from before the loss cannot come back. Tombstones are never deleted:
//! re-pairing lifts the active refusal and keeps the floor.
//!
//! A revocation is journaled to `offline-trust.pending-revocations.json` next to the database before
//! the database is written, and leaves the journal only once the tombstone is committed. Opening the
//! store replays the journal first and refuses to open while it cannot, so a revocation that could not
//! reach the database (a locked or unwritable file, a crash) is never lost.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, params};

use super::store::{OfflineTrustStore, open_connection};
use super::{KeyLossReport, OfflineTrustError, Result, sql_i64, sql_u64};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TombstoneReason {
    Revoked,
    KeyLost,
}

impl TombstoneReason {
    fn as_str(self) -> &'static str {
        match self {
            Self::Revoked => "revoked",
            Self::KeyLost => "key_lost",
        }
    }

    fn parse(s: &str) -> Self {
        // anything unknown reads as the stricter reason
        if s == "key_lost" {
            Self::KeyLost
        } else {
            Self::Revoked
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tombstone {
    pub device_id: String,
    pub reason: TombstoneReason,
    pub at_ms: u64,
    /// Uplink envelopes at or below this key epoch are refused.
    pub epoch_floor: u32,
    /// The device is refused outright (revoked and not paired again).
    pub active: bool,
}

/// The device's epoch floor, or [`OfflineTrustError::Revoked`] while its tombstone is active.
pub(super) fn guard(conn: &Connection, device_id: &str) -> Result<u32> {
    let row: Option<(i64, i64)> = conn
        .query_row(
            "SELECT epoch_floor, active FROM tombstones WHERE device_id=?1",
            [device_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    match row {
        Some((_, active)) if active != 0 => Err(OfflineTrustError::Revoked(device_id.to_owned())),
        Some((floor, _)) => Ok(u32::try_from(floor).unwrap_or(u32::MAX)),
        None => Ok(0),
    }
}

fn key_epoch(conn: &Connection, device_id: &str) -> Result<i64> {
    Ok(conn
        .query_row(
            "SELECT key_epoch FROM devices WHERE device_id=?1",
            [device_id],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(0))
}

fn write_tombstone(
    conn: &Connection,
    device_id: &str,
    reason: TombstoneReason,
    active: bool,
    now_ms: u64,
) -> Result<()> {
    let floor = key_epoch(conn, device_id)?;
    conn.execute(
        "INSERT INTO tombstones(device_id, reason, at_ms, epoch_floor, active) VALUES(?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(device_id) DO UPDATE SET
           epoch_floor=MAX(epoch_floor, excluded.epoch_floor),
           at_ms=MAX(at_ms, excluded.at_ms),
           reason=CASE WHEN active=1 AND excluded.active=0 THEN reason ELSE excluded.reason END,
           active=MAX(active, excluded.active)",
        params![device_id, reason.as_str(), sql_i64(now_ms)?, floor, i64::from(active)],
    )?;
    Ok(())
}

/// Device id -> revocation time (ms), not yet committed to the database.
type PendingRevocations = BTreeMap<String, u64>;

/// The pending-revocation journal next to the database.
pub const PENDING_REVOCATIONS_FILE: &str = "offline-trust.pending-revocations.json";

fn pending_path(db: &Path) -> PathBuf {
    db.with_file_name(PENDING_REVOCATIONS_FILE)
}

fn read_pending(path: &Path) -> Result<PendingRevocations> {
    match std::fs::read(path) {
        Ok(raw) => serde_json::from_slice(&raw)
            .map_err(|e| OfflineTrustError::Io(std::io::Error::other(e))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(PendingRevocations::new()),
        Err(e) => Err(e.into()),
    }
}

/// Owner-only temp file, synced, renamed over the journal (an empty journal is removed).
fn write_pending(path: &Path, map: &PendingRevocations) -> std::io::Result<()> {
    if map.is_empty() {
        return match std::fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    }
    let bytes = serde_json::to_vec(map).map_err(std::io::Error::other)?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    match std::fs::remove_file(&tmp) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(&tmp)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&tmp, path)?;
    if let Some(dir) = path.parent()
        && let Ok(d) = std::fs::File::open(dir)
    {
        let _ = d.sync_all();
    }
    Ok(())
}

fn revoke_in(conn: &Connection, revocations: &PendingRevocations) -> Result<usize> {
    let mut wiped = 0;
    for (device_id, at_ms) in revocations.iter().filter(|(d, _)| !d.is_empty()) {
        write_tombstone(conn, device_id, TombstoneReason::Revoked, true, *at_ms)?;
        wiped += conn.execute("DELETE FROM queue WHERE device_id=?1", [device_id])?;
        conn.execute("DELETE FROM uplink_keys WHERE device_id=?1", [device_id])?;
    }
    Ok(wiped)
}

/// One journal reader or writer at a time: threads of this process (the mutex) and other processes
/// (an exclusive lock on \`offline-trust.pending-revocations.lock\`), held while the guard lives.
struct JournalGuard {
    _thread: std::sync::MutexGuard<'static, ()>,
    _file: std::fs::File,
}

static JOURNAL_THREADS: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn lock_journal(db: &Path) -> std::io::Result<JournalGuard> {
    let thread = JOURNAL_THREADS.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(dir) = db.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.create(true).truncate(false).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let file = opts.open(db.with_file_name("offline-trust.pending-revocations.lock"))?;
    file.lock()?;
    Ok(JournalGuard {
        _thread: thread,
        _file: file,
    })
}

/// Commits the journal plus `extra` to the database, then forgets from the journal only what it
/// committed: a revocation journaled meanwhile (by another caller) stays for that caller or the next
/// open.
fn apply_pending(conn: &Connection, db: &Path, extra: &PendingRevocations) -> Result<usize> {
    apply_pending_with(conn, db, extra, || {})
}

fn apply_pending_with(
    conn: &Connection,
    db: &Path,
    extra: &PendingRevocations,
    after_read: impl FnOnce(),
) -> Result<usize> {
    let journal = pending_path(db);
    let mut all = {
        let _guard = lock_journal(db)?;
        read_pending(&journal)?
    };
    after_read();
    for (id, at) in extra {
        let e = all.entry(id.clone()).or_insert(*at);
        *e = (*e).max(*at);
    }
    if all.is_empty() {
        return Ok(0);
    }
    let tx = conn.unchecked_transaction()?;
    let wiped = revoke_in(&tx, &all)?;
    tx.commit()?;
    let _guard = lock_journal(db)?;
    let mut left = read_pending(&journal)?;
    left.retain(|id, at| all.get(id).is_none_or(|committed| *at > *committed));
    write_pending(&journal, &left)?;
    Ok(wiped)
}

/// Tests: the journal replay with a step between its read and its commit (a concurrent caller).
#[cfg(test)]
pub(super) fn replay_pending_with_for_test(db: &Path, after_read: impl FnOnce()) -> Result<usize> {
    let conn = open_connection(db)?;
    apply_pending_with(&conn, db, &PendingRevocations::new(), after_read)
}

/// The removed phones the phone list has not seen tombstoned, written by phones.rs whenever it holds
/// any (the whole set, atomically) and removed once they land. It is independent of `phones.json`,
/// so a phone list that is later truncated, corrupted or moved aside cannot hide a pending revocation.
pub const PHONE_LIST_PENDING_FILE: &str = "offline-trust.phone-list-pending.json";

fn marker_path(db: &Path) -> PathBuf {
    db.with_file_name(PHONE_LIST_PENDING_FILE)
}

/// phones.rs: records the phone list's pending revocations next to the database at `db`.
pub fn mark_phone_list_pending(db: &Path, ids: &[String], at_ms: u64) -> std::io::Result<()> {
    let map: PendingRevocations = ids.iter().map(|id| (id.clone(), at_ms)).collect();
    write_pending(&marker_path(db), &map)
}

/// phones.rs: the phone list's pending revocations landed.
pub fn clear_phone_list_pending(db: &Path) -> std::io::Result<()> {
    write_pending(&marker_path(db), &PendingRevocations::new())
}

/// phones.rs at load: the ids the marker holds (to retry and then clear it).
pub fn phone_list_pending_ids(db: &Path) -> Result<Vec<String>> {
    Ok(read_pending(&marker_path(db))?.into_keys().collect())
}

/// What store open must commit for the phone list: the marker's ids (an unreadable marker is an
/// error, so the store stays closed). phones.rs never saves a phone list with pending revocations
/// unless the marker holds them, so `phones.json` itself is not consulted. Ids already committed
/// this way are skipped, so a later re-pairing of a device is never undone by a replay.
fn phone_list_pending(conn: &Connection, db: &Path) -> Result<PendingRevocations> {
    let pending = read_pending(&marker_path(db))?;
    let mut seen = conn.prepare("SELECT 1 FROM phone_list_commits WHERE device_id=?1")?;
    let mut fresh = PendingRevocations::new();
    for (id, at) in pending {
        if !seen.exists([&id])? {
            fresh.insert(id, at);
        }
    }
    Ok(fresh)
}

/// phones.rs: revokes `removed` (just removed) and retries `held` (earlier removals the phone list
/// still holds). Held ids already committed from the marker are skipped (never undoing a re-pairing),
/// and every held id is recorded as committed once the revocation lands.
pub fn revoke_for_phone_list(
    db: &Path,
    removed: &[String],
    held: &[String],
    now_ms: u64,
) -> Result<usize> {
    let held_fresh: Vec<String> = match open_connection(db) {
        Ok(conn) => {
            let mut seen = conn.prepare("SELECT 1 FROM phone_list_commits WHERE device_id=?1")?;
            let mut fresh = Vec::new();
            for id in held {
                if !seen.exists([id])? {
                    fresh.push(id.clone());
                }
            }
            fresh
        }
        // the database is unavailable: journal everything (revoke_devices below reports the error)
        Err(_) => held.to_vec(),
    };
    let mut ids: Vec<String> = removed.to_vec();
    for id in held_fresh {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    let wiped = revoke_devices(db, &ids, now_ms)?;
    if !held.is_empty() {
        let conn = open_connection(db)?;
        for id in held {
            conn.execute(
                "INSERT OR IGNORE INTO phone_list_commits(device_id) VALUES(?1)",
                [id],
            )?;
        }
    }
    Ok(wiped)
}

/// Opening the store: commits journaled revocations, and those the phone list still holds, before
/// anything else; an error keeps the store closed.
pub(super) fn replay_pending(conn: &Connection, db: &Path) -> Result<usize> {
    let from_phone_list = phone_list_pending(conn, db)?;
    let wiped = apply_pending(conn, db, &from_phone_list)?;
    for id in from_phone_list.keys() {
        conn.execute(
            "INSERT OR IGNORE INTO phone_list_commits(device_id) VALUES(?1)",
            [id],
        )?;
    }
    Ok(wiped)
}

/// Revokes devices in the database at `path` (created if missing) without its data key: tombstones
/// them and wipes their queues and uplink keys. Returns the queue entries removed. Phone removal calls
/// this, so revocation works even while the data key is unavailable. The revocation is journaled
/// first: if the database cannot take it now, the journal keeps it and the next open of the store
/// commits it (or refuses to open). The error is still returned so the caller reports and retries.
pub fn revoke_devices(path: &Path, device_ids: &[String], now_ms: u64) -> Result<usize> {
    let extra: PendingRevocations = device_ids
        .iter()
        .filter(|d| !d.is_empty())
        .map(|d| (d.clone(), now_ms))
        .collect();
    if extra.is_empty() {
        return Ok(0);
    }
    let journal = pending_path(path);
    let journaled = lock_journal(path)
        .map_err(OfflineTrustError::from)
        .and_then(|_guard| {
            let mut map = read_pending(&journal)?;
            for (id, at) in &extra {
                let v = map.entry(id.clone()).or_insert(*at);
                *v = (*v).max(*at);
            }
            write_pending(&journal, &map).map_err(Into::into)
        });
    if let Err(e) = journaled {
        tracing::warn!(%e, "offline revocations could not be journaled; committing them directly");
    }
    let conn = open_connection(path)?;
    apply_pending(&conn, path, &extra)
}

/// Wipes everything sealed under the lost data key and tombstones every device it touched.
pub(super) fn wipe_for_key_loss(conn: &Connection, now_ms: u64) -> Result<KeyLossReport> {
    let tx = conn.unchecked_transaction()?;
    let devices: Vec<String> = {
        let mut stmt = tx.prepare(
            "SELECT device_id FROM devices UNION SELECT device_id FROM queue
             UNION SELECT device_id FROM uplink_keys ORDER BY 1",
        )?;
        stmt.query_map([], |r| r.get(0))?
            .collect::<std::result::Result<_, _>>()?
    };
    for device_id in &devices {
        write_tombstone(&tx, device_id, TombstoneReason::KeyLost, false, now_ms)?;
    }
    let wiped_entries = tx.execute("DELETE FROM queue", [])?;
    tx.execute("DELETE FROM uplink_keys", [])?;
    tx.execute("DELETE FROM meta WHERE k='dek_check'", [])?;
    tx.commit()?;
    Ok(KeyLossReport {
        wiped_entries,
        tombstoned_devices: devices,
    })
}

impl OfflineTrustStore {
    /// Revokes one device (see [`revoke_devices`]).
    pub fn revoke_device(&self, device_id: &str, now_ms: u64) -> Result<usize> {
        let conn = self.lock();
        let tx = conn.unchecked_transaction()?;
        let wiped = revoke_in(
            &tx,
            &PendingRevocations::from([(device_id.to_owned(), now_ms)]),
        )?;
        tx.commit()?;
        Ok(wiped)
    }

    /// A revoked device was paired again: lifts the active refusal and keeps the epoch floor, so only
    /// keys issued from now on open. Returns whether a tombstone was lifted.
    pub fn reinstate_device(&self, device_id: &str) -> Result<bool> {
        Ok(self.lock().execute(
            "UPDATE tombstones SET active=0 WHERE device_id=?1 AND active=1",
            [device_id],
        )? == 1)
    }

    pub fn tombstone(&self, device_id: &str) -> Result<Option<Tombstone>> {
        Ok(self
            .lock()
            .query_row(
                "SELECT reason, at_ms, epoch_floor, active FROM tombstones WHERE device_id=?1",
                [device_id],
                |r| {
                    Ok(Tombstone {
                        device_id: device_id.to_owned(),
                        reason: TombstoneReason::parse(&r.get::<_, String>(0)?),
                        at_ms: sql_u64(r.get(1)?),
                        epoch_floor: u32::try_from(r.get::<_, i64>(2)?).unwrap_or(u32::MAX),
                        active: r.get::<_, i64>(3)? != 0,
                    })
                },
            )
            .optional()?)
    }
}

//! Fail-closed revocation and key loss.
//!
//! A revoked phone (removed from this host, which also journals the mesh-wide revocation in
//! `phones.room-revocations.json`) gets an active tombstone: its queued entries and uplink key are
//! deleted in the same transaction and every later accept, lease, enqueue or approval for it is
//! refused. A lost data key gives every device a `key_lost` tombstone that is not active (the phone
//! may be issued a new key) but whose epoch floor refuses every envelope sealed under the old keys,
//! so a stale approval re-queued from before the loss cannot come back. Tombstones are never deleted:
//! re-pairing lifts the active refusal and keeps the floor.

use std::path::Path;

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

fn revoke_in(conn: &Connection, device_ids: &[String], now_ms: u64) -> Result<usize> {
    let mut wiped = 0;
    for device_id in device_ids.iter().filter(|d| !d.is_empty()) {
        write_tombstone(conn, device_id, TombstoneReason::Revoked, true, now_ms)?;
        wiped += conn.execute("DELETE FROM queue WHERE device_id=?1", [device_id])?;
        conn.execute("DELETE FROM uplink_keys WHERE device_id=?1", [device_id])?;
    }
    Ok(wiped)
}

/// Revokes devices in the database at `path` (created if missing) without its data key: tombstones
/// them and wipes their queues and uplink keys. Returns the queue entries removed. Phone removal calls
/// this, so revocation works even while the data key is unavailable.
pub fn revoke_devices(path: &Path, device_ids: &[String], now_ms: u64) -> Result<usize> {
    let conn = open_connection(path)?;
    let tx = conn.unchecked_transaction()?;
    let wiped = revoke_in(&tx, device_ids, now_ms)?;
    tx.commit()?;
    Ok(wiped)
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
        let wiped = revoke_in(&tx, &[device_id.to_owned()], now_ms)?;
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

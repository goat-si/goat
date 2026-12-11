//! `lease -> apply -> ack` over the offline queue, with expiry.
//!
//! A lease hands out entries under a random token until `lease_until_ms`; an entry whose lease ran
//! out is handed out again (at-least-once delivery), so whatever applies it must be idempotent:
//! approvals go through the first-reply-wins arbiter (`arbiter.rs`). Ack deletes leased entries and
//! only works while the lease holds.

use rusqlite::{Connection, params};
use zeroize::Zeroizing;

use super::envelope;
use super::store::{OfflineTrustStore, uplink_payload_aad};
use super::{OfflineTrustError, Result, sql_i64, sql_u64};

/// Approvals older than this leave the first-reply-wins ledger (every envelope naming them expired).
const APPROVAL_LEDGER_KEEP_MS: u64 = 2 * envelope::MAX_ENVELOPE_TTL_MS;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    /// Host to phone: sealed envelopes waiting for the phone.
    Downlink,
    /// Phone to host: accepted approvals waiting to be applied.
    Uplink,
}

impl Direction {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Downlink => "down",
            Self::Uplink => "up",
        }
    }
}

#[derive(Debug)]
pub struct LeasedEntry {
    pub entry_id: i64,
    pub device_id: String,
    pub request_id: String,
    pub sequence: u64,
    /// Downlink: the sealed envelope to deliver.
    pub envelope: Option<Vec<u8>>,
    /// Uplink: the verified, decrypted approval payload.
    pub plaintext: Option<Zeroizing<Vec<u8>>>,
}

#[derive(Debug)]
pub struct Lease {
    pub token: String,
    pub until_ms: u64,
    pub entries: Vec<LeasedEntry>,
}

/// Deletes expired entries, expired replay records and old approval records; returns the number of
/// queue entries removed.
pub(super) fn purge_expired_in(conn: &Connection, now_ms: u64) -> Result<usize> {
    let now = sql_i64(now_ms)?;
    let n = conn.execute("DELETE FROM queue WHERE expires_ms <= ?1", [now])?;
    conn.execute("DELETE FROM seen WHERE expires_ms <= ?1", [now])?;
    conn.execute(
        "DELETE FROM approvals WHERE decided_ms <= ?1",
        [sql_i64(now_ms.saturating_sub(APPROVAL_LEDGER_KEEP_MS))?],
    )?;
    Ok(n)
}

pub(super) fn count_in(conn: &Connection, device_id: &str, direction: Direction) -> Result<usize> {
    let n: i64 = conn.query_row(
        "SELECT COUNT(*) FROM queue WHERE device_id=?1 AND direction=?2",
        params![device_id, direction.as_str()],
        |r| r.get(0),
    )?;
    Ok(usize::try_from(n).unwrap_or(usize::MAX))
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut s, b| {
            let _ = write!(s, "{b:02x}");
            s
        })
}

impl OfflineTrustStore {
    /// Leases up to `max` unexpired entries of one direction (optionally for one device) that are
    /// not leased or whose lease ran out, oldest first. Entries of an actively revoked device are
    /// never handed out.
    pub fn lease(
        &self,
        direction: Direction,
        device_id: Option<&str>,
        max: usize,
        lease_ms: u64,
        now_ms: u64,
    ) -> Result<Lease> {
        let token = hex(&envelope::random::<16>()?);
        let until_ms = now_ms.saturating_add(lease_ms.max(1));
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        purge_expired_in(&tx, now_ms)?;
        let rows: Vec<(i64, String, String, i64, i64, Vec<u8>)> = {
            let mut stmt = tx.prepare(
                "SELECT q.id, q.device_id, q.request_id, q.key_epoch, q.sequence, q.blob FROM queue q
                 WHERE q.direction=?1 AND (?2 IS NULL OR q.device_id=?2)
                   AND (q.lease_token IS NULL OR q.lease_until_ms <= ?3)
                   AND NOT EXISTS (SELECT 1 FROM tombstones t WHERE t.device_id=q.device_id AND t.active=1)
                 ORDER BY q.id LIMIT ?4",
            )?;
            stmt.query_map(
                params![
                    direction.as_str(),
                    device_id,
                    sql_i64(now_ms)?,
                    i64::try_from(max).unwrap_or(i64::MAX)
                ],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                },
            )?
            .collect::<std::result::Result<_, _>>()?
        };
        let mut entries = Vec::with_capacity(rows.len());
        for (id, device, request_id, epoch, seq, blob) in rows {
            tx.execute(
                "UPDATE queue SET lease_token=?1, lease_until_ms=?2 WHERE id=?3",
                params![token, sql_i64(until_ms)?, id],
            )?;
            let sequence = sql_u64(seq);
            let (envelope, plaintext) = match direction {
                Direction::Downlink => (Some(blob), None),
                Direction::Uplink => {
                    let epoch = u32::try_from(epoch).map_err(|_| OfflineTrustError::Crypto)?;
                    let aad = uplink_payload_aad(&device, &request_id, epoch, sequence);
                    (None, Some(envelope::open_with(&self.dek, &aad, &blob)?))
                }
            };
            entries.push(LeasedEntry {
                entry_id: id,
                device_id: device,
                request_id,
                sequence,
                envelope,
                plaintext,
            });
        }
        tx.commit()?;
        Ok(Lease {
            token,
            until_ms,
            entries,
        })
    }

    /// Acks (deletes) leased entries while their lease holds. Acking ids none of which the lease still
    /// holds is [`OfflineTrustError::UnknownLease`].
    pub fn ack(&self, token: &str, entry_ids: &[i64], now_ms: u64) -> Result<usize> {
        let conn = self.lock();
        let tx = conn.unchecked_transaction()?;
        let now = sql_i64(now_ms)?;
        let mut n = 0;
        for id in entry_ids {
            n += tx.execute(
                "DELETE FROM queue WHERE id=?1 AND lease_token=?2 AND lease_until_ms > ?3",
                params![id, token, now],
            )?;
        }
        tx.commit()?;
        if n == 0 && !entry_ids.is_empty() {
            return Err(OfflineTrustError::UnknownLease);
        }
        Ok(n)
    }

    /// Returns a lease's entries to the queue at once.
    pub fn release(&self, token: &str) -> Result<usize> {
        Ok(self.lock().execute(
            "UPDATE queue SET lease_token=NULL, lease_until_ms=NULL WHERE lease_token=?1",
            [token],
        )?)
    }

    /// Deletes expired entries; returns how many.
    pub fn purge_expired(&self, now_ms: u64) -> Result<usize> {
        purge_expired_in(&self.lock(), now_ms)
    }

    /// Entries queued for one device and direction (leased ones included).
    pub fn pending(&self, device_id: &str, direction: Direction) -> Result<usize> {
        count_in(&self.lock(), device_id, direction)
    }
}

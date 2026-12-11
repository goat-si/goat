//! First reply wins: the durable ledger that makes applying an approval idempotent.
//!
//! An approval leased from the uplink queue runs only when [`OfflineTrustStore::decide_approval`]
//! answers [`ApprovalOutcome::Applied`]. The same request answered again (a re-queued copy, a lease
//! that ran out before its ack, a second phone) gets [`ApprovalOutcome::AlreadyDecided`] with the
//! winning answer and must not run. The ledger row is written before the caller acts, so a crash
//! between the two loses at most that one action and never runs it twice.

use rusqlite::{OptionalExtension, params};

use super::store::{OfflineTrustStore, valid_id};
use super::{Result, sql_i64, sql_u64, tombstone};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApprovalOutcome {
    /// This reply is the first: the caller applies it.
    Applied,
    /// An earlier reply already decided the request: the caller does nothing.
    AlreadyDecided {
        device_id: String,
        decision: String,
        decided_ms: u64,
    },
}

impl OfflineTrustStore {
    /// Records `decision` for `request_id` unless the request was already decided. Refuses a revoked
    /// device.
    pub fn decide_approval(
        &self,
        device_id: &str,
        request_id: &str,
        decision: &str,
        now_ms: u64,
    ) -> Result<ApprovalOutcome> {
        valid_id(device_id)?;
        valid_id(request_id)?;
        let conn = self.lock();
        let tx = conn.unchecked_transaction()?;
        tombstone::guard(&tx, device_id)?;
        let inserted = tx.execute(
            "INSERT INTO approvals(request_id, device_id, decision, decided_ms) VALUES(?1, ?2, ?3, ?4)
             ON CONFLICT(request_id) DO NOTHING",
            params![request_id, device_id, decision, sql_i64(now_ms)?],
        )?;
        let outcome = if inserted == 1 {
            ApprovalOutcome::Applied
        } else {
            let (device_id, decision, decided_ms): (String, String, i64) = tx.query_row(
                "SELECT device_id, decision, decided_ms FROM approvals WHERE request_id=?1",
                [request_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?;
            ApprovalOutcome::AlreadyDecided {
                device_id,
                decision,
                decided_ms: sql_u64(decided_ms),
            }
        };
        tx.commit()?;
        Ok(outcome)
    }

    /// The recorded decision for a request: `(device_id, decision)`.
    pub fn approval(&self, request_id: &str) -> Result<Option<(String, String)>> {
        Ok(self
            .lock()
            .query_row(
                "SELECT device_id, decision FROM approvals WHERE request_id=?1",
                [request_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }
}

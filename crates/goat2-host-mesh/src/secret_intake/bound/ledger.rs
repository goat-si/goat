//! The version 2 part of the record in [BurnLedger]: used offers, and the machines that took version 2.

use goat2_pen_proto::secret_seal::MAX_TTL_MS;
use goat2_pen_proto::secret_seal::v2::Meta;
use rusqlite::{OptionalExtension as _, params};

use crate::secret_intake::{BurnLedger, DeviceSlot, IntakeError};

/// How long after a lost record a machine without version 2 is refused, because it may be one that had it. Machines of
/// one person connect to each other within this time, and that writes them down again.
const RELEARN_PEERS_MS: i64 = 7 * 24 * 60 * 60 * 1000;

impl BurnLedger {
    /// True for the one caller that wrote the row. An approval offer has one row ever, whichever device, nonce or start
    /// of this host it was.
    pub(super) fn use_offer(
        &self,
        meta: &Meta,
        scope: &str,
        from: &DeviceSlot,
        now_ms: i64,
    ) -> Result<bool, IntakeError> {
        self.write_answer(|tx| {
            tx.execute(
                "INSERT INTO consumed(offer_id, nonce, boot_id, scope, durability, source_device,
                   source_node, consumed_at)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) ON CONFLICT DO NOTHING",
                params![
                    meta.binding.offer_id,
                    meta.nonce,
                    meta.boot_id,
                    scope,
                    meta.binding.durability.as_str(),
                    from.device,
                    from.node,
                    now_ms,
                ],
            )
        })
        .map(|inserted| inserted == 1)
    }

    /// Records how a use ended. stored is None when nobody knows. It stays NULL then, as for a commit that is running or
    /// was cut off. A value that may be stored now was not removed before, so an earlier [Self::discard_bound] is undone.
    pub(super) fn finish_use(&self, meta: &Meta, stored: Option<bool>) -> Result<(), IntakeError> {
        self.write(|tx| {
            tx.execute(
                "UPDATE consumed SET stored = ?1,
                   discarded_at = CASE WHEN ?1 IS 0 THEN discarded_at END
                 WHERE offer_id = ?2 AND nonce = ?3 AND boot_id = ?4 AND stored IS NULL",
                params![stored, meta.binding.offer_id, meta.nonce, meta.boot_id],
            )
        })
        .map(|_| ())
    }

    pub(super) fn discard_bound(&self, offer_id: &str, now_ms: i64) -> Result<(), IntakeError> {
        self.write(|tx| {
            tx.execute(
                "UPDATE consumed SET discarded_at = ?1 WHERE offer_id = ?2 AND discarded_at IS NULL",
                params![now_ms, offer_id],
            )
        })
        .map(|_| ())
    }

    pub(super) fn is_offer_used(&self, offer_id: &str) -> Result<bool, IntakeError> {
        self.read(|conn| {
            conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM consumed WHERE offer_id = ?1)",
                params![offer_id],
                |row| row.get(0),
            )
        })
    }

    /// Whether another record was here at or after that time. What was used in it is not known.
    pub(super) fn was_replaced_since(&self, at_ms: i64) -> Result<bool, IntakeError> {
        self.read(|conn| {
            conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM replaced WHERE at >= ?1)",
                params![at_ms],
                |row| row.get(0),
            )
        })
    }

    /// The refusal for a verified envelope without an open offer. Only the sender whose envelope was used hears that its
    /// outcome is unknown. An envelope for an earlier start may have been used in a record that is gone.
    pub(super) fn why_not_open(
        &self,
        meta: &Meta,
        from: &DeviceSlot,
        boot_id: &[u8; 16],
    ) -> Result<IntakeError, IntakeError> {
        let used: Option<(Option<bool>, bool)> = self.read(|conn| {
            conn.query_row(
                "SELECT stored, nonce = ?2 AND boot_id = ?3 AND source_device = ?4 AND source_node IS ?5
                 FROM consumed WHERE offer_id = ?1",
                params![
                    meta.binding.offer_id,
                    meta.nonce,
                    meta.boot_id,
                    from.device,
                    from.node
                ],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
        })?;
        // Not later than the offer was made, because none is open for longer.
        let offered_at = meta.expires_at_ms.saturating_sub(MAX_TTL_MS);
        Ok(match used {
            None if meta.boot_id != *boot_id && self.was_replaced_since(offered_at)? => {
                IntakeError::OutcomeUnknown
            }
            None => IntakeError::NotOpen,
            Some((None, true)) => IntakeError::OutcomeUnknown,
            Some(_) => IntakeError::AlreadyUsed,
        })
    }

    /// Writes only the first time, because every connection asks.
    pub(super) fn remember_v2_peer(&self, node_id: &str, now_ms: i64) -> Result<(), IntakeError> {
        if self.is_v2_peer(node_id)? {
            return Ok(());
        }
        self.write(|tx| {
            tx.execute(
                "INSERT INTO envelope_peers(node_id, seen_at) VALUES(?1, ?2) ON CONFLICT DO NOTHING",
                params![node_id, now_ms],
            )
        })
        .map(|_| ())
    }

    /// Whether this machine took version 2 before, or may have in a record that was lost.
    pub(super) fn may_be_v2_peer(&self, node_id: &str, now_ms: i64) -> Result<bool, IntakeError> {
        // A loss in the future also counts: the clock was set back.
        let recent = now_ms.saturating_sub(RELEARN_PEERS_MS);
        Ok(self.was_replaced_since(recent)? || self.is_v2_peer(node_id)?)
    }

    fn is_v2_peer(&self, node_id: &str) -> Result<bool, IntakeError> {
        self.read(|conn| {
            conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM envelope_peers WHERE node_id = ?1)",
                params![node_id],
                |row| row.get(0),
            )
        })
    }
}

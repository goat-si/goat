use super::*;

impl SyncDb {
    /// Returns journal operations strictly newer than `peer_vector`, bounded by `max_ops` and `max_bytes`.
    /// Also returns `has_more`. Filters out any unsynced private paths as defense-in-depth.
    pub fn ops_since(
        &self,
        peer_vector: &MemoryVersionVector,
        max_ops: usize,
        max_bytes: usize,
    ) -> Result<(Vec<MemorySyncOp>, bool), MemoryError> {
        let mut stmt = self.conn.prepare(
            "SELECT origin, seq, op_id, hlc_ms, hlc_c, path, kind, content_sha256, body, forget_target_json, base_hlc_ms, base_hlc_c, base_origin, byte_size
             FROM sync_ops
             ORDER BY hlc_ms ASC, hlc_c ASC, origin ASC, seq ASC",
        )?;
        let mut rows = stmt.query([])?;
        let mut out = Vec::new();
        let mut used_bytes: usize = 0;
        let mut has_more = false;

        while let Some(r) = rows.next()? {
            let origin: String = r.get(0)?;
            let seq = r.get::<_, i64>(1)? as u64;
            if seq <= peer_vector.get(&origin) {
                continue;
            }
            let path: String = r.get(5)?;
            let kind = str_to_op_kind(&r.get::<_, String>(6)?);
            let forget_json: Option<String> = r.get(9)?;
            let forget_target: Option<MemoryForgetTarget> = forget_json
                .as_deref()
                .map(serde_json::from_str)
                .transpose()?;

            // Defense-in-depth: never leak unsynced private paths (`threads/*`, `projects/local-*`)
            // over the mesh even if an older op row exists in the journal.
            if !is_sync_safe_op(&path, kind, forget_target.as_ref()) {
                continue;
            }

            let byte_size = r.get::<_, i64>(13)?.max(0) as usize;
            if !out.is_empty()
                && (out.len() >= max_ops || used_bytes.saturating_add(byte_size) > max_bytes)
            {
                has_more = true;
                break;
            }
            let base_hlc_ms: Option<i64> = r.get(10)?;
            let base_hlc_c: Option<i64> = r.get(11)?;
            let base_hlc = match (base_hlc_ms, base_hlc_c) {
                (Some(ms), Some(c)) => Some(MemoryHlc {
                    ms: ms as u64,
                    c: c as u32,
                }),
                _ => None,
            };
            let base_origin: Option<String> = r.get(12)?;
            let op = MemorySyncOp {
                op_id: r.get(2)?,
                origin,
                seq,
                hlc: MemoryHlc {
                    ms: r.get::<_, i64>(3)? as u64,
                    c: r.get::<_, i64>(4)? as u32,
                },
                path,
                kind,
                content_sha256: r.get(7)?,
                body: r.get(8)?,
                forget_target,
                base_hlc,
                base_origin,
            };
            used_bytes = used_bytes.saturating_add(byte_size);
            out.push(op);
        }

        Ok((out, has_more))
    }

    /// Inserts an out-of-order op into `sync_inbox` enforcing TTL, per-origin cap, total op cap, and byte cap.
    pub fn buffer_inbox_op(
        &self,
        op: &MemorySyncOp,
        now_ms: u64,
    ) -> Result<InboxInsertResult, MemoryError> {
        let _ = self.prune_expired_inbox(now_ms)?;

        let exists: bool = self
            .conn
            .query_row(
                "SELECT 1 FROM sync_inbox WHERE origin = ?1 AND seq = ?2",
                params![op.origin, op.seq as i64],
                |_| Ok(true),
            )
            .optional()?
            .unwrap_or(false);
        if exists {
            return Ok(InboxInsertResult::Duplicate);
        }

        let op_json = serde_json::to_string(op)?;
        let op_bytes = op_json.len() as u64;

        let origin_count: usize = self.conn.query_row(
            "SELECT COUNT(*) FROM sync_inbox WHERE origin = ?1",
            params![op.origin],
            |r| r.get::<_, i64>(0),
        )? as usize;

        let (total_ops, total_bytes) = self.inbox_stats()?;

        if origin_count >= self.limits.inbox_max_per_origin
            || total_ops as usize >= self.limits.inbox_max_ops
            || total_bytes.saturating_add(op_bytes) > self.limits.inbox_max_bytes
        {
            self.set_snapshot_needed(true)?;
            return Ok(InboxInsertResult::DroppedCapExceeded);
        }

        self.conn.execute(
            "INSERT OR IGNORE INTO sync_inbox (origin, seq, op_id, op_json, byte_size, received_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                op.origin,
                op.seq as i64,
                op.op_id,
                op_json,
                op_bytes as i64,
                now_ms as i64,
            ],
        )?;
        Ok(InboxInsertResult::Buffered)
    }

    /// Pops the next contiguous inbox op (`seq == expected_seq`) for `origin` if buffered.
    pub fn pop_ready_inbox_op(
        &self,
        origin: &str,
        expected_seq: u64,
    ) -> Result<Option<MemorySyncOp>, MemoryError> {
        let json: Option<String> = self
            .conn
            .query_row(
                "SELECT op_json FROM sync_inbox WHERE origin = ?1 AND seq = ?2",
                params![origin, expected_seq as i64],
                |r| r.get(0),
            )
            .optional()?;
        let Some(op_json) = json else {
            return Ok(None);
        };
        self.conn.execute(
            "DELETE FROM sync_inbox WHERE origin = ?1 AND seq = ?2",
            params![origin, expected_seq as i64],
        )?;
        let op: MemorySyncOp = serde_json::from_str(&op_json)?;
        Ok(Some(op))
    }

    /// Prunes inbox ops older than `inbox_ttl_secs`. Returns `(pruned_ops, reclaimed_bytes)`.
    pub fn prune_expired_inbox(&self, now_ms: u64) -> Result<(u32, u64), MemoryError> {
        let ttl_ms = self.limits.inbox_ttl_secs.saturating_mul(1000);
        let cutoff = now_ms.saturating_sub(ttl_ms);
        let (count, bytes): (i64, i64) = self.conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(byte_size), 0) FROM sync_inbox WHERE received_at_ms < ?1",
            params![cutoff as i64],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if count > 0 {
            self.conn.execute(
                "DELETE FROM sync_inbox WHERE received_at_ms < ?1",
                params![cutoff as i64],
            )?;
        }
        Ok((count as u32, bytes.max(0) as u64))
    }

    /// Truncates the write-ahead log after a forget, or says why it could not.
    pub fn purge_wal(&self) -> Result<(), MemoryError> {
        crate::index::truncate_wal_checked(&self.conn, SYNC_DB_FILE)
    }

    /// Whether any buffered inbox op is older than the inbox TTL at now_ms.
    pub fn has_expired_inbox(&self, now_ms: u64) -> Result<bool, MemoryError> {
        let cutoff = now_ms.saturating_sub(self.limits.inbox_ttl_secs.saturating_mul(1000));
        let expired: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM sync_inbox WHERE received_at_ms < ?1)",
            params![cutoff as i64],
            |r| r.get(0),
        )?;
        Ok(expired)
    }

    /// Timestamp (`unix_ms`) at which the oldest queued `sync_inbox` row expires, if any.
    pub fn next_inbox_expiry_ms(&self) -> Result<Option<u64>, MemoryError> {
        let min_received: Option<i64> =
            self.conn
                .query_row("SELECT MIN(received_at_ms) FROM sync_inbox", [], |r| {
                    r.get(0)
                })?;
        let ttl_ms = self.limits.inbox_ttl_secs.saturating_mul(1000);
        Ok(min_received.map(|ms| u64::try_from(ms).unwrap_or(0).saturating_add(ttl_ms)))
    }

    /// Rows inserted, updated or deleted through this (the database's only) connection since it
    /// opened; unchanged means the journal, inbox, peers and vectors are unchanged.
    pub fn total_changes(&self) -> u64 {
        self.conn.total_changes()
    }

    /// Records a peer's ACK version vector and IMMEDIATELY runs `gc_acked_ops` + incremental vacuum.
    pub fn record_peer_ack(
        &mut self,
        peer_device_id: &str,
        node_id: Option<&str>,
        name: Option<&str>,
        vector: &MemoryVersionVector,
        now_ms: u64,
    ) -> Result<GcOutcome, MemoryError> {
        if vector.get(&self.device_id) > i64::MAX as u64 {
            return Err(MemoryError::InvalidRequest("invalid peer sequence".into()));
        }
        let floor = self.floor_vector()?;
        let peer_behind_floor = vector.is_behind(&floor);
        let local_vec = self.version_vector()?;
        let caught_up = !peer_behind_floor
            && local_vec
                .entries
                .iter()
                .all(|(orig, &seq)| vector.get(orig) >= seq);
        let state_str = if peer_behind_floor {
            "snapshot_required"
        } else if caught_up {
            "caught_up"
        } else {
            "syncing"
        };

        let ack_json = serde_json::to_string(vector)?;
        self.conn.execute(
            "INSERT INTO sync_peers
             (device_id, node_id, name, state, ack_vector_json, last_seen_at_ms, last_synced_at_ms, snapshot_needed, last_error)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, NULL)
             ON CONFLICT(device_id) DO UPDATE SET
               node_id = COALESCE(excluded.node_id, sync_peers.node_id),
               name = COALESCE(excluded.name, sync_peers.name),
               state = excluded.state,
               ack_vector_json = excluded.ack_vector_json,
               last_seen_at_ms = excluded.last_seen_at_ms,
               last_synced_at_ms = excluded.last_synced_at_ms,
               snapshot_needed = excluded.snapshot_needed,
               last_error = NULL",
            params![
                peer_device_id,
                node_id,
                name,
                state_str,
                ack_json,
                now_ms as i64,
                now_ms as i64,
                if peer_behind_floor { 1i64 } else { 0i64 },
            ],
        )?;

        let mut outcome = self.gc_acked_ops(now_ms)?;
        let cap = self.enforce_journal_cap(now_ms)?;
        outcome.cap_evicted_ops = outcome.cap_evicted_ops.saturating_add(cap.cap_evicted_ops);
        outcome.reclaimed_bytes = outcome.reclaimed_bytes.saturating_add(cap.reclaimed_bytes);
        outcome.snapshot_needed = self.snapshot_needed()? || peer_behind_floor;
        Ok(outcome)
    }

    /// Registers or refreshes a peer's presence/state without advancing its ACK vector.
    /// Failed or connecting outbound attempts do not refresh `last_seen_at_ms` on an existing row
    /// so unreachable peers cannot look perpetually active.
    pub fn upsert_peer_status(
        &self,
        peer_device_id: &str,
        node_id: Option<&str>,
        name: Option<&str>,
        state: MemorySyncPeerState,
        now_ms: u64,
        last_error: Option<&str>,
    ) -> Result<(), MemoryError> {
        let empty_vec = serde_json::to_string(&MemoryVersionVector::default())?;
        let refresh_seen = !matches!(
            state,
            MemorySyncPeerState::Connecting | MemorySyncPeerState::Error
        );
        self.conn.execute(
            "INSERT INTO sync_peers
             (device_id, node_id, name, state, ack_vector_json, last_seen_at_ms, last_synced_at_ms, snapshot_needed, last_error)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL, 0, ?7)
             ON CONFLICT(device_id) DO UPDATE SET
               node_id = COALESCE(excluded.node_id, sync_peers.node_id),
               name = COALESCE(excluded.name, sync_peers.name),
               state = excluded.state,
               last_seen_at_ms = CASE WHEN ?8 THEN excluded.last_seen_at_ms ELSE sync_peers.last_seen_at_ms END,
               last_error = excluded.last_error",
            params![
                peer_device_id,
                node_id,
                name,
                peer_state_to_str(state),
                empty_vec,
                now_ms as i64,
                last_error,
                if refresh_seen { 1i64 } else { 0i64 },
            ],
        )?;
        Ok(())
    }

    /// Immediately deletes every `sync_ops` row ACKed by ALL live peers (synced within
    /// `peer_live_window_secs`) and runs `PRAGMA incremental_vacuum(vacuum_pages)`.
    pub fn gc_acked_ops(&self, now_ms: u64) -> Result<GcOutcome, MemoryError> {
        let mut outcome = GcOutcome::default();
        let live_window_ms = self.limits.peer_live_window_secs.saturating_mul(1000);
        let live_cutoff = now_ms.saturating_sub(live_window_ms);

        // Only peers that actually synced within the live window participate in GC so an
        // unreachable peer retrying dials can never permanently pin the journal.
        let mut stmt = self.conn.prepare(
            "SELECT device_id, ack_vector_json FROM sync_peers
             WHERE last_synced_at_ms IS NOT NULL AND last_synced_at_ms >= ?1",
        )?;
        let live_peers: Vec<(String, MemoryVersionVector)> = stmt
            .query_map(params![live_cutoff as i64], |r| {
                let id: String = r.get(0)?;
                let json: String = r.get(1)?;
                let vec = serde_json::from_str::<MemoryVersionVector>(&json).unwrap_or_default();
                Ok((id, vec))
            })?
            .collect::<Result<Vec<_>, _>>()?;

        if live_peers.is_empty() {
            return Ok(outcome);
        }

        // Collect every origin currently present in `sync_ops`.
        let mut orig_stmt = self.conn.prepare("SELECT DISTINCT origin FROM sync_ops")?;
        let origins: Vec<String> = orig_stmt
            .query_map([], |r| r.get(0))?
            .collect::<Result<Vec<_>, _>>()?;

        let mut min_acked: BTreeMap<String, u64> = BTreeMap::new();
        for origin in origins {
            let mut min_seq = u64::MAX;
            for (_, pvec) in &live_peers {
                min_seq = min_seq.min(pvec.get(&origin));
            }
            if min_seq > 0 && min_seq != u64::MAX {
                min_acked.insert(origin, min_seq);
            }
        }

        for (origin, ack_seq) in min_acked {
            let (cnt, bytes, max_deleted_seq): (i64, i64, Option<i64>) = self.conn.query_row(
                "SELECT COUNT(*), COALESCE(SUM(byte_size), 0), MAX(seq)
                 FROM sync_ops WHERE origin = ?1 AND seq <= ?2",
                params![origin, ack_seq as i64],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?;
            if cnt > 0 {
                self.conn.execute(
                    "DELETE FROM sync_ops WHERE origin = ?1 AND seq <= ?2",
                    params![origin, ack_seq as i64],
                )?;
                if let Some(max_seq) = max_deleted_seq
                    && max_seq > 0
                {
                    self.advance_floor_vector(&origin, max_seq as u64)?;
                }
                outcome.ack_deleted_ops = outcome.ack_deleted_ops.saturating_add(cnt as u32);
                outcome.reclaimed_bytes =
                    outcome.reclaimed_bytes.saturating_add(bytes.max(0) as u64);
            }
        }

        if outcome.ack_deleted_ops > 0 {
            self.run_incremental_vacuum()?;
        }
        outcome.snapshot_needed = self.snapshot_needed()?;
        Ok(outcome)
    }
}

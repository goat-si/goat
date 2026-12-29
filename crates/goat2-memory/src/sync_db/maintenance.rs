use super::*;

impl SyncDb {
    /// Anti-deadlock journal cap enforcement.
    /// When `sync_ops` exceeds `journal_hard_bytes`, deletes oldest non-`Forget` ops in
    /// `gc_batch_rows` (512) batches down to `<= journal_target_bytes`, advances `floor_vector`,
    /// sets `snapshot_needed = true`, marks lagging peers as `SnapshotRequired`, and runs
    /// `PRAGMA incremental_vacuum(512)`. NEVER blocks local writes.
    pub fn enforce_journal_cap(&self, now_ms: u64) -> Result<GcOutcome, MemoryError> {
        let mut outcome = GcOutcome::default();
        let (_, mut journal_bytes) = self.journal_stats()?;
        if journal_bytes <= self.limits.journal_hard_bytes {
            outcome.snapshot_needed = self.snapshot_needed()?;
            return Ok(outcome);
        }

        // First reclaim anything already ACKed by all live peers.
        let ack_gc = self.gc_acked_ops(now_ms)?;
        outcome.ack_deleted_ops = ack_gc.ack_deleted_ops;
        outcome.reclaimed_bytes = ack_gc.reclaimed_bytes;

        (_, journal_bytes) = self.journal_stats()?;
        if journal_bytes <= self.limits.journal_hard_bytes {
            outcome.snapshot_needed = self.snapshot_needed()?;
            return Ok(outcome);
        }

        let mut evicted_any = false;
        let batch_limit = self.limits.gc_batch_rows.max(1) as i64;

        // Evict oldest non-forget ops first down to target_bytes.
        while journal_bytes > self.limits.journal_target_bytes {
            let batch: Vec<(String, u64, u64)> = {
                let mut stmt = self.conn.prepare(
                    "SELECT origin, seq, byte_size FROM sync_ops
                     WHERE kind != 'forget'
                     ORDER BY hlc_ms ASC, hlc_c ASC, origin ASC, seq ASC
                     LIMIT ?1",
                )?;

                stmt.query_map(params![batch_limit], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)? as u64,
                        r.get::<_, i64>(2)?.max(0) as u64,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?
            };

            let batch = if !batch.is_empty() {
                batch
            } else if journal_bytes > self.limits.journal_hard_bytes {
                // Only forget ops remain and we are STILL over hard cap: evict oldest so writes never block.
                let mut stmt = self.conn.prepare(
                    "SELECT origin, seq, byte_size FROM sync_ops
                     ORDER BY hlc_ms ASC, hlc_c ASC, origin ASC, seq ASC
                     LIMIT ?1",
                )?;

                stmt.query_map(params![batch_limit], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)? as u64,
                        r.get::<_, i64>(2)?.max(0) as u64,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?
            } else {
                break;
            };

            if batch.is_empty() {
                break;
            }

            let tx = self.conn.unchecked_transaction()?;
            for (origin, seq, bsize) in &batch {
                tx.execute(
                    "DELETE FROM sync_ops WHERE origin = ?1 AND seq = ?2",
                    params![origin, *seq as i64],
                )?;
                tx.execute(
                    "INSERT INTO sync_floor_vector (origin, floor_seq) VALUES (?1, ?2)
                     ON CONFLICT(origin) DO UPDATE SET floor_seq = MAX(floor_seq, excluded.floor_seq)",
                    params![origin, *seq as i64],
                )?;
                outcome.cap_evicted_ops = outcome.cap_evicted_ops.saturating_add(1);
                outcome.reclaimed_bytes = outcome.reclaimed_bytes.saturating_add(*bsize);
            }
            tx.commit()?;
            evicted_any = true;
            (_, journal_bytes) = self.journal_stats()?;
        }

        if evicted_any {
            self.set_snapshot_needed(true)?;
            self.mark_lagging_peers_snapshot_required()?;
            self.run_incremental_vacuum()?;
        }

        outcome.snapshot_needed = self.snapshot_needed()?;
        Ok(outcome)
    }

    pub(super) fn mark_lagging_peers_snapshot_required(&self) -> Result<(), MemoryError> {
        let floor = self.floor_vector()?;
        let mut stmt = self
            .conn
            .prepare("SELECT device_id, ack_vector_json FROM sync_peers")?;
        let peers: Vec<(String, MemoryVersionVector)> = stmt
            .query_map([], |r| {
                let id: String = r.get(0)?;
                let json: String = r.get(1)?;
                let vec = serde_json::from_str(&json).unwrap_or_default();
                Ok((id, vec))
            })?
            .collect::<Result<Vec<_>, _>>()?;

        for (device_id, ack_vec) in peers {
            if ack_vec.is_behind(&floor) {
                self.conn.execute(
                    "UPDATE sync_peers SET snapshot_needed = 1, state = 'snapshot_required'
                     WHERE device_id = ?1",
                    params![device_id],
                )?;
            }
        }
        Ok(())
    }

    /// Purges matching unACKed ops in `sync_ops` and `sync_inbox` when `forget` runs.
    /// Never deletes `Forget` ops themselves. Returns total purged count.
    pub fn purge_for_tombstone(&self, tombstone: &ForgetTombstone) -> Result<u32, MemoryError> {
        let mut purged: u32 = 0;

        // 1. Purge matching `sync_ops` (except `forget` ops).
        let to_delete_ops: Vec<(String, i64)> = {
            let mut stmt = self
                .conn
                .prepare("SELECT origin, seq, path, body FROM sync_ops WHERE kind != 'forget'")?;
            let rows = stmt
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, Option<String>>(3)?,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            rows.into_iter()
                .filter(|(_, _, path, body)| op_matches_tombstone(path, body.as_deref(), tombstone))
                .map(|(origin, seq, _, _)| (origin, seq))
                .collect()
        };

        let mut purged_sync_ops = false;
        for (origin, seq) in to_delete_ops {
            let n = self.conn.execute(
                "DELETE FROM sync_ops WHERE origin = ?1 AND seq = ?2",
                params![origin, seq],
            )?;
            if n > 0 {
                // Advance the compaction floor past the purged op so a lagging peer that never
                // saw `seq` recovers via a clean post-forget snapshot instead of wedging forever
                // waiting for the permanently purged sequence gap.
                self.advance_floor_vector(&origin, seq.max(0) as u64)?;
                purged_sync_ops = true;
                purged = purged.saturating_add(n as u32);
            }
        }
        if purged_sync_ops {
            self.mark_lagging_peers_snapshot_required()?;
        }

        // 2. Purge matching `sync_inbox` rows.
        let to_delete_inbox: Vec<(String, i64)> = {
            let mut stmt = self
                .conn
                .prepare("SELECT origin, seq, op_json FROM sync_inbox")?;
            let rows = stmt
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            rows.into_iter()
                .filter(|(_, _, op_json)| {
                    serde_json::from_str::<MemorySyncOp>(op_json)
                        .ok()
                        .is_some_and(|op| {
                            op.kind != MemoryOpKind::Forget
                                && op_matches_tombstone(&op.path, op.body.as_deref(), tombstone)
                        })
                })
                .map(|(origin, seq, _)| (origin, seq))
                .collect()
        };

        for (origin, seq) in to_delete_inbox {
            let n = self.conn.execute(
                "DELETE FROM sync_inbox WHERE origin = ?1 AND seq = ?2",
                params![origin, seq],
            )?;
            purged = purged.saturating_add(n as u32);
        }

        if purged > 0 {
            self.run_incremental_vacuum()?;
        }
        Ok(purged)
    }

    pub fn run_incremental_vacuum(&self) -> Result<(), MemoryError> {
        self.run_incremental_vacuum_with_checkpoint(false)
    }

    /// Runs `PRAGMA incremental_vacuum(vacuum_pages)` stepping through all freed-page rows,
    /// followed by a single best-effort non-blocking WAL checkpoint.
    pub fn run_incremental_vacuum_with_checkpoint(
        &self,
        truncate_wal: bool,
    ) -> Result<(), MemoryError> {
        let sql = format!("PRAGMA incremental_vacuum({});", self.limits.vacuum_pages);
        {
            let mut stmt = self.conn.prepare(&sql)?;
            let mut rows = stmt.query([])?;
            while rows.next()?.is_some() {}
        }
        self.checkpoint_wal(truncate_wal);
        Ok(())
    }

    /// Best-effort non-blocking WAL checkpoint (`PASSIVE`, plus non-blocking `TRUNCATE` when
    /// requested or idle). Never fails normal reads or writes on `SQLITE_BUSY`.
    pub fn checkpoint_wal(&self, truncate: bool) {
        let passive: rusqlite::Result<(i64, i64, i64)> =
            self.conn
                .query_row("PRAGMA wal_checkpoint(PASSIVE);", [], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                });
        let can_truncate = match passive {
            Ok((busy, log, checkpointed)) => {
                truncate || (busy == 0 && log > 0 && checkpointed == log)
            }
            Err(_) => false,
        };
        if can_truncate {
            let _ = self.conn.busy_timeout(Duration::ZERO);
            let _ = self
                .conn
                .query_row("PRAGMA wal_checkpoint(TRUNCATE);", [], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, i64>(2)?,
                    ))
                });
            let _ = self
                .conn
                .busy_timeout(Duration::from_millis(SQLITE_BUSY_TIMEOUT_MS));
        }
    }

    pub fn journal_stats(&self) -> Result<(u32, u64), MemoryError> {
        let (cnt, bytes): (i64, i64) = self
            .conn
            .prepare_cached("SELECT COUNT(*), COALESCE(SUM(byte_size), 0) FROM sync_ops")?
            .query_row([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok((cnt.max(0) as u32, bytes.max(0) as u64))
    }

    pub fn inbox_stats(&self) -> Result<(u32, u64), MemoryError> {
        let (cnt, bytes): (i64, i64) = self
            .conn
            .prepare_cached("SELECT COUNT(*), COALESCE(SUM(byte_size), 0) FROM sync_inbox")?
            .query_row([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok((cnt.max(0) as u32, bytes.max(0) as u64))
    }

    pub fn status_snapshot(
        &self,
        sync_enabled: bool,
    ) -> Result<MemorySyncStatusSnapshot, MemoryError> {
        let local_seq = self.local_seq()?;
        let (journal_ops, journal_bytes) = self.journal_stats()?;
        let (inbox_ops, _) = self.inbox_stats()?;
        let snapshot_needed = self.snapshot_needed()?;
        let floor = self.floor_vector()?;

        let mut stmt = self.conn.prepare_cached(
            "SELECT device_id, node_id, name, state, ack_vector_json, last_seen_at_ms, last_synced_at_ms, snapshot_needed, last_error
             FROM sync_peers ORDER BY device_id ASC",
        )?;
        struct PeerRow {
            device_id: String,
            node_id: Option<String>,
            name: Option<String>,
            state_str: String,
            ack_json: String,
            seen_ms: i64,
            synced_ms: Option<i64>,
            snap_flag: i64,
            last_error: Option<String>,
        }
        let peer_rows: Vec<PeerRow> = stmt
            .query_map([], |r| {
                Ok(PeerRow {
                    device_id: r.get(0)?,
                    node_id: r.get(1)?,
                    name: r.get(2)?,
                    state_str: r.get(3)?,
                    ack_json: r.get(4)?,
                    seen_ms: r.get(5)?,
                    synced_ms: r.get(6)?,
                    snap_flag: r.get(7)?,
                    last_error: r.get(8)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);

        let ack_vecs: Vec<MemoryVersionVector> = peer_rows
            .iter()
            .map(|p| serde_json::from_str::<MemoryVersionVector>(&p.ack_json).unwrap_or_default())
            .collect();
        let pending_counts = self.count_pending_ops_batch(&ack_vecs)?;

        let mut peers = Vec::with_capacity(peer_rows.len());
        for (
            (
                PeerRow {
                    device_id,
                    node_id,
                    name,
                    state_str,
                    seen_ms,
                    synced_ms,
                    snap_flag,
                    last_error,
                    ..
                },
                ack_vec,
            ),
            pending_ops,
        ) in peer_rows
            .into_iter()
            .zip(ack_vecs.iter())
            .zip(pending_counts)
        {
            let peer_snap = snap_flag != 0 || ack_vec.is_behind(&floor);
            let parsed_state = str_to_peer_state(&state_str);
            let state = if !sync_enabled || parsed_state == MemorySyncPeerState::Disabled {
                MemorySyncPeerState::Disabled
            } else if peer_snap {
                MemorySyncPeerState::SnapshotRequired
            } else {
                parsed_state
            };
            peers.push(MemorySyncPeerStatus {
                device_id,
                node_id,
                name,
                state,
                last_seen_at: (seen_ms > 0).then(|| ms_to_rfc3339(seen_ms as u64)),
                last_synced_at: synced_ms.map(|ms| ms_to_rfc3339(ms.max(0) as u64)),
                pending_ops,
                snapshot_needed: peer_snap,
                last_error,
            });
        }

        Ok(MemorySyncStatusSnapshot {
            enabled: sync_enabled,
            protocol_version: SYNC_PROTOCOL_VERSION,
            local_seq,
            journal_ops,
            journal_bytes,
            inbox_ops,
            snapshot_needed,
            peers,
        })
    }

    /// Counts pending ops for all peers in a single `sync_ops` scan instead of N full table scans.
    fn count_pending_ops_batch(
        &self,
        ack_vecs: &[MemoryVersionVector],
    ) -> Result<Vec<u32>, MemoryError> {
        let mut counts = vec![0u32; ack_vecs.len()];
        if ack_vecs.is_empty() {
            return Ok(counts);
        }
        let mut stmt = self
            .conn
            .prepare_cached("SELECT origin, seq FROM sync_ops")?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let origin: String = r.get(0)?;
            let seq = r.get::<_, i64>(1)? as u64;
            for (ack_vec, count) in ack_vecs.iter().zip(counts.iter_mut()) {
                if seq > ack_vec.get(&origin) {
                    *count = count.saturating_add(1);
                }
            }
        }
        Ok(counts)
    }
}

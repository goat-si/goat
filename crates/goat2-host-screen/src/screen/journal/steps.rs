//! Journal steps: KV replies, lineages, request pins, replay decisions and recorded outcomes.
use super::*;
use goat2_host_kit::locked::Locked as _;

impl CellJournalStore {
    /// Atomically replay or execute a KV operation and record its exact reply.
    /// `args` is the guest's object, and `path` is goat.store/load/delete.
    pub fn kv_execute_step(
        &self,
        thread_id: &str,
        lineage_id: &str,
        step_index: u32,
        path: &str,
        args: &Value,
    ) -> Result<ReplayDecision, KvError> {
        use serde_json::json;
        let key = args
            .get("key")
            .and_then(Value::as_str)
            .filter(|k| is_valid_kv_key(k))
            .ok_or_else(|| KvError::new("invalid_argument", "invalid_kv_key", "Invalid KV key."))?;
        if !matches!(path, "goat.store" | "goat.load" | "goat.delete") {
            return Err(KvError::new(
                "invalid_argument",
                "invalid_kv_args",
                "Invalid KV operation.",
            ));
        }
        let stored_json = if path == "goat.store" {
            let value = args.get("value").ok_or_else(|| {
                KvError::new(
                    "invalid_argument",
                    "invalid_kv_args",
                    "KV value is required.",
                )
            })?;
            let serialized = canonical_json(value);
            if serialized.len() > KV_MAX_VALUE_BYTES {
                return Err(KvError::new(
                    "kv_limit",
                    "kv_value_too_large",
                    "KV value exceeds the size limit.",
                ));
            }
            Some(serialized)
        } else {
            None
        };
        let now = now_epoch_ms();
        let fingerprint = step_fingerprint(path, args);
        let step_key = step_key(lineage_id, step_index);
        let mut conn = self.conn.locked();
        let tx = conn.transaction().map_err(KvError::storage)?;
        let fenced: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM code_cell_deleted_threads WHERE thread_id = ?1)",
                params![thread_id],
                |r| r.get(0),
            )
            .map_err(KvError::storage)?;
        if fenced {
            return Err(KvError::new(
                "unavailable",
                "thread_deleted",
                "Thread cell state is fenced for deletion.",
            ));
        }
        self.ensure_lineage_locked(&tx, thread_id, lineage_id, now);
        let previous: Option<(String, String, String, String, Option<String>)> = tx.query_row(
            "SELECT status, path, fingerprint, step_key, result_json FROM code_cell_steps WHERE thread_id=?1 AND lineage_id=?2 AND step_index=?3",
            params![thread_id, lineage_id, i64::from(step_index)], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?)),
        ).optional().map_err(KvError::storage)?;
        if let Some((status, old_path, old_fp, old_key, result)) = previous {
            if status == "unknown_outcome" {
                return Ok(ReplayDecision::UnknownOutcome {
                    step_index,
                    path: old_path,
                });
            }
            if old_path != path || old_fp != fingerprint {
                return Ok(ReplayDecision::IdempotencyConflict {
                    step_index,
                    expected_path: old_path,
                    actual_path: path.into(),
                });
            }
            let raw = result.ok_or_else(|| KvError::storage("missing recorded KV result"))?;
            return Ok(ReplayDecision::ReplayHit {
                result: serde_json::from_str(&raw).map_err(KvError::storage)?,
                key: old_key,
            });
        }
        tx.execute(
            "DELETE FROM code_cell_kv WHERE expires_at_ms <= ?1",
            params![now],
        )
        .map_err(KvError::storage)?;
        let result = match path {
            "goat.store" => {
                let value = stored_json.as_ref().expect("validated store value");
                let old: Option<i64> = tx
                    .query_row(
                        "SELECT value_bytes FROM code_cell_kv WHERE thread_id=?1 AND key=?2",
                        params![thread_id, key],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(KvError::storage)?;
                let (count, bytes): (i64,i64) = tx.query_row("SELECT COUNT(*), COALESCE(SUM(octet_length(key)+value_bytes),0) FROM code_cell_kv WHERE thread_id=?1", params![thread_id], |r| Ok((r.get(0)?,r.get(1)?))).map_err(KvError::storage)?;
                if old.is_none() && count >= KV_MAX_ENTRIES_PER_THREAD as i64 {
                    return Err(KvError::new(
                        "kv_limit",
                        "kv_entry_limit",
                        "KV entry limit reached.",
                    ));
                }
                let next_bytes = bytes - old.unwrap_or(0)
                    + value.len() as i64
                    + if old.is_none() { key.len() as i64 } else { 0 };
                if next_bytes > KV_MAX_TOTAL_BYTES_PER_THREAD as i64 {
                    return Err(KvError::new(
                        "kv_limit",
                        "kv_bytes_limit",
                        "KV byte limit reached.",
                    ));
                }
                if count == 0 {
                    let n: i64 = tx
                        .query_row(
                            "SELECT COUNT(DISTINCT thread_id) FROM code_cell_kv",
                            [],
                            |r| r.get(0),
                        )
                        .map_err(KvError::storage)?;
                    if n >= KV_MAX_THREADS {
                        tx.execute("DELETE FROM code_cell_kv WHERE thread_id=(SELECT thread_id FROM code_cell_kv GROUP BY thread_id ORDER BY MAX(updated_at_ms), thread_id LIMIT 1)", []).map_err(KvError::storage)?;
                    }
                }
                tx.execute("INSERT INTO code_cell_kv(thread_id,key,value_json,value_bytes,updated_at_ms,expires_at_ms) VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(thread_id,key) DO UPDATE SET value_json=excluded.value_json,value_bytes=excluded.value_bytes,updated_at_ms=excluded.updated_at_ms,expires_at_ms=excluded.expires_at_ms", params![thread_id,key,value,value.len() as i64,now,now.saturating_add(self.ttl_ms)]).map_err(KvError::storage)?;
                json!({"stored":true})
            }
            "goat.load" => {
                let raw: Option<String> = tx
                    .query_row(
                        "SELECT value_json FROM code_cell_kv WHERE thread_id=?1 AND key=?2",
                        params![thread_id, key],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(KvError::storage)?;
                match raw {
                    Some(v) => {
                        json!({"found":true,"value":serde_json::from_str::<Value>(&v).map_err(KvError::storage)?})
                    }
                    None => json!({"found":false}),
                }
            }
            "goat.delete" => {
                json!({"deleted":tx.execute("DELETE FROM code_cell_kv WHERE thread_id=?1 AND key=?2",params![thread_id,key]).map_err(KvError::storage)? != 0})
            }
            _ => unreachable!(),
        };
        let result_json = serde_json::to_string(&result).map_err(KvError::storage)?;
        tx.execute("INSERT INTO code_cell_steps(thread_id,lineage_id,step_index,status,path,fingerprint,step_key,result_json) VALUES(?1,?2,?3,'completed',?4,?5,?6,?7)",params![thread_id,lineage_id,i64::from(step_index),path,fingerprint,step_key,result_json]).map_err(KvError::storage)?;
        tx.commit().map_err(|error| KvError {
            code: "unavailable",
            reason: "unknown_outcome",
            message: format!("KV commit outcome is unknown: {error}"),
            effect_started: true,
        })?;
        Ok(ReplayDecision::ReplayHit {
            result,
            key: step_key,
        })
    }

    pub(super) fn is_expired_row(
        conn: &Connection,
        thread_id: &str,
        lineage_id: &str,
        expires_at_ms: i64,
        open_approval_until_ms: Option<i64>,
        now_ms: i64,
    ) -> bool {
        let pin_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM code_cell_pins WHERE thread_id = ?1 AND lineage_id = ?2",
                params![thread_id, lineage_id],
                |row| row.get(0),
            )
            .unwrap_or(0);
        if pin_count > 0 {
            return false;
        }
        let grace_ms = duration_to_ms(APPROVAL_GRACE_TTL);
        let effective_expiry = match open_approval_until_ms {
            Some(until) => expires_at_ms.max(until.saturating_add(grace_ms)),
            None => expires_at_ms,
        };
        now_ms >= effective_expiry
    }

    /// Deletes at most `limit` unpinned lineages past their expiry (and approval grace), never the
    /// protected one; a negative limit removes them all. Returns how many journal rows went (their
    /// steps and pins follow by cascade). A failed delete is logged and counts as none.
    pub(super) fn delete_expired_locked(
        conn: &Connection,
        now_ms: i64,
        protect: Option<(&str, &str)>,
        limit: i64,
    ) -> usize {
        let grace_ms = duration_to_ms(APPROVAL_GRACE_TTL);
        let (protect_tid, protect_lid) = protect.unwrap_or(("", ""));
        // Remove unpinned expired lineages (never evicting the active lineage being ensured).
        let deleted = conn.execute(
            "DELETE FROM code_cell_journals WHERE rowid IN (
             SELECT rowid FROM code_cell_journals
             WHERE NOT (thread_id = ?3 AND lineage_id = ?4)
             AND NOT EXISTS (
                 SELECT 1 FROM code_cell_pins p
                 WHERE p.thread_id = code_cell_journals.thread_id
                   AND p.lineage_id = code_cell_journals.lineage_id
             )
             AND ?1 >= CASE
                 WHEN open_approval_until_ms IS NOT NULL
                      AND (open_approval_until_ms + ?2) > expires_at_ms
                 THEN open_approval_until_ms + ?2
                 ELSE expires_at_ms
             END
             LIMIT ?5)",
            params![now_ms, grace_ms, protect_tid, protect_lid, limit],
        );
        deleted.unwrap_or_else(|error| {
            tracing::warn!(%error, "code cell journal expiry delete failed");
            0
        })
    }

    pub(super) fn gc_locked(&self, conn: &Connection, now_ms: i64, protect: Option<(&str, &str)>) {
        let (protect_tid, protect_lid) = protect.unwrap_or(("", ""));
        let mut deleted = Self::delete_expired_locked(conn, now_ms, protect, -1);

        // Enforce max_lineages by evicting oldest-touched unpinned lineages (never evicting the
        // lineage currently being ensured/written).
        loop {
            let count: i64 = conn
                .query_row("SELECT COUNT(*) FROM code_cell_journals", [], |r| r.get(0))
                .unwrap_or(0);
            if (count as usize) <= self.max_lineages {
                break;
            }
            let victim: Option<(String, String)> = conn
                .query_row(
                    "SELECT j.thread_id, j.lineage_id
                     FROM code_cell_journals j
                     WHERE NOT (j.thread_id = ?1 AND j.lineage_id = ?2)
                       AND NOT EXISTS (
                           SELECT 1 FROM code_cell_pins p
                           WHERE p.thread_id = j.thread_id AND p.lineage_id = j.lineage_id
                       )
                     ORDER BY j.last_touched_ms ASC
                     LIMIT 1",
                    params![protect_tid, protect_lid],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .unwrap_or(None);
            let Some((tid, lid)) = victim else {
                break;
            };
            // A delete that fails or removes nothing would pick the same victim forever.
            match conn.execute(
                "DELETE FROM code_cell_journals WHERE thread_id = ?1 AND lineage_id = ?2",
                params![tid, lid],
            ) {
                Ok(n) if n > 0 => deleted += n,
                Ok(_) => break,
                Err(error) => {
                    tracing::warn!(%error, "code cell journal eviction stopped");
                    break;
                }
            }
        }
        if deleted > 0 {
            Self::maintain_locked(conn);
        }
    }

    pub(super) fn ensure_lineage_locked(
        &self,
        conn: &Connection,
        thread_id: &str,
        lineage_id: &str,
        now_ms: i64,
    ) -> String {
        let existing: Option<(String, i64, Option<i64>)> = conn
            .query_row(
                "SELECT journal_id, expires_at_ms, open_approval_until_ms
                 FROM code_cell_journals
                 WHERE thread_id = ?1 AND lineage_id = ?2",
                params![thread_id, lineage_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .unwrap_or(None);

        let new_expiry = now_ms.saturating_add(self.ttl_ms);

        if let Some((journal_id, expires_at_ms, open_until)) = existing {
            if Self::is_expired_row(
                conn,
                thread_id,
                lineage_id,
                expires_at_ms,
                open_until,
                now_ms,
            ) {
                let _ = conn.execute(
                    "DELETE FROM code_cell_journals WHERE thread_id = ?1 AND lineage_id = ?2",
                    params![thread_id, lineage_id],
                );
            } else {
                let updated_expiry = expires_at_ms.max(new_expiry);
                let _ = conn.execute(
                    "UPDATE code_cell_journals
                     SET last_touched_ms = ?3, expires_at_ms = ?4
                     WHERE thread_id = ?1 AND lineage_id = ?2",
                    params![thread_id, lineage_id, now_ms, updated_expiry],
                );
                return journal_id;
            }
        }

        self.gc_locked(conn, now_ms, Some((thread_id, lineage_id)));
        let journal_id = crate::util::new_id("cj");
        let _ = conn.execute(
            "INSERT INTO code_cell_journals
             (thread_id, lineage_id, journal_id, last_touched_ms, expires_at_ms, open_approval_until_ms, blocked_json)
             VALUES (?1, ?2, ?3, ?4, ?5, NULL, NULL)",
            params![thread_id, lineage_id, journal_id, now_ms, new_expiry],
        );
        self.gc_locked(conn, now_ms, Some((thread_id, lineage_id)));
        journal_id
    }

    /// Returns `true` iff `(thread_id, lineage_id)` exists and has not expired.
    /// Used by `execute_code_run` to fail closed when resuming an unknown or expired `lineageId`.
    pub fn has_lineage(&self, thread_id: &str, lineage_id: &str) -> bool {
        let now_ms = now_epoch_ms();
        let conn = self.conn.locked();
        let row: Option<(i64, Option<i64>)> = conn
            .query_row(
                "SELECT expires_at_ms, open_approval_until_ms
                 FROM code_cell_journals
                 WHERE thread_id = ?1 AND lineage_id = ?2",
                params![thread_id, lineage_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .unwrap_or(None);
        let Some((expires_at_ms, open_until)) = row else {
            return false;
        };
        if Self::is_expired_row(
            &conn,
            thread_id,
            lineage_id,
            expires_at_ms,
            open_until,
            now_ms,
        ) {
            let _ = conn.execute(
                "DELETE FROM code_cell_journals WHERE thread_id = ?1 AND lineage_id = ?2",
                params![thread_id, lineage_id],
            );
            return false;
        }
        true
    }

    /// Durably register a fresh `(thread_id, lineage_id)` before running a new cell.
    pub fn create_lineage(&self, thread_id: &str, lineage_id: &str) {
        let now_ms = now_epoch_ms();
        let conn = self.conn.locked();
        let _ = self.ensure_lineage_locked(&conn, thread_id, lineage_id, now_ms);
    }

    /// Pin a journal entry while an approval request is open, extending its TTL past the
    /// approval deadline so long-lived approvals never lose replay state.
    pub fn pin_for_request(
        &self,
        thread_id: &str,
        lineage_id: &str,
        request_id: &str,
        open_approval_until: Option<Instant>,
    ) {
        let now_ms = now_epoch_ms();
        let until_ms = open_approval_until.map(|until| {
            let delta = until.saturating_duration_since(Instant::now());
            now_ms.saturating_add(duration_to_ms(delta))
        });
        let conn = self.conn.locked();
        let _ = self.ensure_lineage_locked(&conn, thread_id, lineage_id, now_ms);
        let _ = conn.execute(
            "INSERT OR REPLACE INTO code_cell_pins (request_id, thread_id, lineage_id)
             VALUES (?1, ?2, ?3)",
            params![request_id, thread_id, lineage_id],
        );
        if let Some(u) = until_ms {
            let _ = conn.execute(
                "UPDATE code_cell_journals
                 SET open_approval_until_ms = CASE
                     WHEN open_approval_until_ms IS NULL OR ?3 > open_approval_until_ms THEN ?3
                     ELSE open_approval_until_ms
                 END
                 WHERE thread_id = ?1 AND lineage_id = ?2",
                params![thread_id, lineage_id, u],
            );
        }
    }

    /// Release the approval pin for `request_id` while retaining the journal for its grace TTL
    /// so the agent can still resume after approval settles.
    pub fn unpin_for_request(&self, request_id: &str) {
        let now_ms = now_epoch_ms();
        let conn = self.conn.locked();
        let target: Option<(String, String)> = conn
            .query_row(
                "SELECT thread_id, lineage_id FROM code_cell_pins WHERE request_id = ?1",
                params![request_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .unwrap_or(None);
        let _ = conn.execute(
            "DELETE FROM code_cell_pins WHERE request_id = ?1",
            params![request_id],
        );
        if let Some((thread_id, lineage_id)) = target {
            let new_expiry = now_ms.saturating_add(self.ttl_ms);
            let _ = conn.execute(
                "UPDATE code_cell_journals
                 SET last_touched_ms = ?3,
                     expires_at_ms = CASE WHEN ?4 > expires_at_ms THEN ?4 ELSE expires_at_ms END
                 WHERE thread_id = ?1 AND lineage_id = ?2",
                params![thread_id, lineage_id, now_ms, new_expiry],
            );
        }
    }

    /// Decide whether step `step_index` in `(thread_id, lineage_id)` should be replayed from the
    /// journal, rejected as `UnknownOutcome` or `IdempotencyConflict`, or executed now.
    pub fn replay_or_admit(
        &self,
        thread_id: &str,
        lineage_id: &str,
        step_index: u32,
        path: &str,
        args: &Value,
    ) -> ReplayDecision {
        let now_ms = now_epoch_ms();
        let fingerprint = step_fingerprint(path, args);
        let key = step_key(lineage_id, step_index);
        let conn = self.conn.locked();

        let row: Option<(i64, Option<i64>)> = conn
            .query_row(
                "SELECT expires_at_ms, open_approval_until_ms
                 FROM code_cell_journals
                 WHERE thread_id = ?1 AND lineage_id = ?2",
                params![thread_id, lineage_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .unwrap_or(None);

        let Some((expires_at_ms, open_until)) = row else {
            return ReplayDecision::Execute { key, fingerprint };
        };
        if Self::is_expired_row(
            &conn,
            thread_id,
            lineage_id,
            expires_at_ms,
            open_until,
            now_ms,
        ) {
            let _ = conn.execute(
                "DELETE FROM code_cell_journals WHERE thread_id = ?1 AND lineage_id = ?2",
                params![thread_id, lineage_id],
            );
            return ReplayDecision::Execute { key, fingerprint };
        }
        let _ = conn.execute(
            "UPDATE code_cell_journals SET last_touched_ms = ?3 WHERE thread_id = ?1 AND lineage_id = ?2",
            params![thread_id, lineage_id, now_ms],
        );

        let step: Option<(String, String, String, String, Option<String>)> = conn
            .query_row(
                "SELECT status, path, fingerprint, step_key, result_json
                 FROM code_cell_steps
                 WHERE thread_id = ?1 AND lineage_id = ?2 AND step_index = ?3",
                params![thread_id, lineage_id, i64::from(step_index)],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()
            .unwrap_or(None);

        if let Some((status, existing_path, existing_fp, existing_key, result_json)) = step {
            if status == "unknown_outcome" {
                return ReplayDecision::UnknownOutcome {
                    step_index,
                    path: existing_path,
                };
            }
            if existing_path == path && existing_fp == fingerprint {
                let result = result_json
                    .as_deref()
                    .and_then(|s| serde_json::from_str::<Value>(s).ok())
                    .unwrap_or(Value::Null);
                return ReplayDecision::ReplayHit {
                    result,
                    key: existing_key,
                };
            }
            return ReplayDecision::IdempotencyConflict {
                step_index,
                expected_path: existing_path,
                actual_path: path.to_owned(),
            };
        }

        ReplayDecision::Execute { key, fingerprint }
    }

    /// Record a completed step durably so later resumptions of `lineage_id` replay it
    /// deterministically even across host restarts. Fails closed on SQLite write error so callers
    /// never silently lose step durability.
    #[allow(clippy::too_many_arguments)] // reason: a step row is keyed by thread, lineage, step, path, fingerprint and key
    pub fn record_completed(
        &self,
        thread_id: &str,
        lineage_id: &str,
        step_index: u32,
        path: &str,
        fingerprint: String,
        key: String,
        mut result: Value,
    ) -> Result<(), String> {
        let now_ms = now_epoch_ms();
        goat2_host_api::drop_one_time_invite(&mut result);
        let result_json = serde_json::to_string(&result).unwrap_or_else(|_| "null".to_owned());
        let conn = self.conn.locked();
        let _ = self.ensure_lineage_locked(&conn, thread_id, lineage_id, now_ms);
        conn.execute(
            "INSERT OR REPLACE INTO code_cell_steps
             (thread_id, lineage_id, step_index, status, path, fingerprint, step_key, result_json)
             VALUES (?1, ?2, ?3, 'completed', ?4, ?5, ?6, ?7)",
            params![
                thread_id,
                lineage_id,
                i64::from(step_index),
                path,
                fingerprint,
                key,
                result_json,
            ],
        )
        .map_err(|e| format!("journal record_completed failed: {e}"))?;
        // Clear blocked_json if it matches this step_index.
        let blocked_json: Option<String> = conn
            .query_row(
                "SELECT blocked_json FROM code_cell_journals WHERE thread_id = ?1 AND lineage_id = ?2",
                params![thread_id, lineage_id],
                |r| r.get(0),
            )
            .optional()
            .unwrap_or(None)
            .flatten();
        if let Some(raw) = blocked_json
            && serde_json::from_str::<BlockedStepRecord>(&raw)
                .ok()
                .is_some_and(|b| b.step_index == step_index)
        {
            let _ = conn.execute(
                "UPDATE code_cell_journals SET blocked_json = NULL WHERE thread_id = ?1 AND lineage_id = ?2",
                params![thread_id, lineage_id],
            );
        }
        Ok(())
    }

    /// Record a step whose side-effect outcome is unknown (e.g. an in-flight write interrupted by
    /// deadline, stop, script end, protocol error, or a write error with `effect_started: true`).
    /// Any future resume on `lineage_id` hitting this step fails closed with `UnknownOutcome`.
    #[allow(clippy::too_many_arguments)] // reason: a step row is keyed by thread, lineage, step, path, fingerprint and key
    pub fn record_unknown_outcome(
        &self,
        thread_id: &str,
        lineage_id: &str,
        step_index: u32,
        path: &str,
        fingerprint: String,
        key: String,
    ) -> Result<(), String> {
        let now_ms = now_epoch_ms();
        let conn = self.conn.locked();
        let _ = self.ensure_lineage_locked(&conn, thread_id, lineage_id, now_ms);
        conn.execute(
            "INSERT OR REPLACE INTO code_cell_steps
             (thread_id, lineage_id, step_index, status, path, fingerprint, step_key, result_json)
             VALUES (?1, ?2, ?3, 'unknown_outcome', ?4, ?5, ?6, NULL)",
            params![
                thread_id,
                lineage_id,
                i64::from(step_index),
                path,
                fingerprint,
                key,
            ],
        )
        .map_err(|e| format!("journal record_unknown_outcome failed: {e}"))?;
        Ok(())
    }

    /// Record the step that blocked on `needs_human` approval.
    #[allow(clippy::too_many_arguments)] // reason: a step row is keyed by thread, lineage, step, path, fingerprint and key
    pub fn record_blocked(
        &self,
        thread_id: &str,
        lineage_id: &str,
        step_index: u32,
        path: &str,
        fingerprint: String,
        key: String,
        handoff_id: String,
        line: Option<u32>,
        args_summary: Option<String>,
    ) {
        let now_ms = now_epoch_ms();
        let record = BlockedStepRecord {
            step_index,
            path: path.to_owned(),
            fingerprint,
            key,
            handoff_id,
            line,
            args_summary,
        };
        let blocked_json = serde_json::to_string(&record).ok();
        let conn = self.conn.locked();
        let _ = self.ensure_lineage_locked(&conn, thread_id, lineage_id, now_ms);
        let _ = conn.execute(
            "UPDATE code_cell_journals SET blocked_json = ?3 WHERE thread_id = ?1 AND lineage_id = ?2",
            params![thread_id, lineage_id, blocked_json],
        );
    }

    /// Build a compact, ACP-8-KiB-safe `CellAbortSummary` for `SurfaceResult::NeedsHuman`.
    /// Redacts secrets FIRST, then truncates on UTF-8 character boundaries (`args_summary` <= 512
    /// bytes with explicit `… (truncated)` marker, `recent_keys` capped to the last 3 completed keys).
    #[allow(clippy::too_many_arguments)] // reason: the blocked step fields, landed call ids and the redactor
    pub fn abort_summary(
        &self,
        thread_id: &str,
        lineage_id: &str,
        blocked_step: u32,
        blocked_path: &str,
        blocked_line: Option<u32>,
        blocked_args_summary: Option<&str>,
        possibly_landed_call_ids: Vec<u64>,
        redact_fn: impl Fn(&str) -> String,
    ) -> CellAbortSummary {
        let now_ms = now_epoch_ms();
        let (journal_id, all_keys) = {
            let conn = self.conn.locked();
            let journal_id = self.ensure_lineage_locked(&conn, thread_id, lineage_id, now_ms);
            let mut stmt = conn
                .prepare(
                    "SELECT step_key FROM code_cell_steps
                     WHERE thread_id = ?1 AND lineage_id = ?2 AND status = 'completed'
                     ORDER BY step_index ASC",
                )
                .expect("prepare abort_summary keys");
            let keys: Vec<String> = stmt
                .query_map(params![thread_id, lineage_id], |r| r.get(0))
                .expect("query abort_summary keys")
                .filter_map(Result::ok)
                .collect();
            (journal_id, keys)
        };
        let completed_count = all_keys.len() as u32;
        let recent_keys = if all_keys.len() > MAX_RECENT_KEYS {
            all_keys[all_keys.len() - MAX_RECENT_KEYS..].to_vec()
        } else {
            all_keys
        };

        let args_summary = blocked_args_summary.map(|raw| {
            let redacted = redact_fn(raw);
            truncate_args_summary(&redacted, MAX_ARGS_SUMMARY_BYTES)
        });
        let redacted_path = truncate_utf8_bytes(&redact_fn(blocked_path), 256);

        CellAbortSummary {
            journal_id,
            lineage_id: lineage_id.to_owned(),
            completed_count,
            recent_keys,
            blocked_call: CellAbortBlockedCall {
                step_index: blocked_step,
                path: redacted_path,
                line: blocked_line,
                args_summary,
            },
            possibly_landed_call_ids,
            truncated: Vec::new(),
        }
    }

    /// Return metadata for completed (and unknown-outcome) steps in `(thread_id, lineage_id)` for
    /// `CodeCellApprovalMeta`.
    pub fn completed_steps_meta(
        &self,
        thread_id: &str,
        lineage_id: &str,
    ) -> Vec<CodeCellCompletedStep> {
        let now_ms = now_epoch_ms();
        let conn = self.conn.locked();
        let row: Option<(i64, Option<i64>)> = conn
            .query_row(
                "SELECT expires_at_ms, open_approval_until_ms
                 FROM code_cell_journals
                 WHERE thread_id = ?1 AND lineage_id = ?2",
                params![thread_id, lineage_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .unwrap_or(None);
        let Some((expires_at_ms, open_until)) = row else {
            return Vec::new();
        };
        if Self::is_expired_row(
            &conn,
            thread_id,
            lineage_id,
            expires_at_ms,
            open_until,
            now_ms,
        ) {
            return Vec::new();
        }
        let Ok(mut stmt) = conn.prepare(
            "SELECT step_index, path, status, step_key
             FROM code_cell_steps
             WHERE thread_id = ?1 AND lineage_id = ?2
             ORDER BY step_index ASC",
        ) else {
            return Vec::new();
        };
        let Ok(rows) = stmt.query_map(params![thread_id, lineage_id], |r| {
            let step_index: i64 = r.get(0)?;
            let path: String = r.get(1)?;
            let status_raw: String = r.get(2)?;
            let key: String = r.get(3)?;
            Ok(CodeCellCompletedStep {
                step_index: step_index as u32,
                path,
                status: if status_raw == "completed" {
                    "ok".to_owned()
                } else {
                    status_raw
                },
                key: Some(key),
            })
        }) else {
            return Vec::new();
        };
        rows.filter_map(Result::ok).collect()
    }
}

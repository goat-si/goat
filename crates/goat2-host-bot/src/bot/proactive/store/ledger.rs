//! Incremental harvest, deduplication and durable private briefing transactions.

use super::*;

impl ProactiveStore {
    pub fn get_watermark(
        &self,
        source_kind: &str,
        source_id: &str,
    ) -> Result<Option<SourceWatermark>, String> {
        let conn = self.connect()?;
        conn.query_row(
            "SELECT source_kind, source_id, epoch, cursor, cursor_tie_ids_json, etag,
                    state_fingerprint, open_pr_fps_json, consecutive_failures, backoff_until_ms, updated_at_ms
             FROM proactive_watermarks
             WHERE source_kind = ?1 AND source_id = ?2",
            params![source_kind, source_id],
            |row| {
                let ties_raw: String = row.get(4)?;
                let ties = serde_json::from_str(&ties_raw).unwrap_or_default();
                Ok(SourceWatermark {
                    source_kind: row.get(0)?,
                    source_id: row.get(1)?,
                    epoch: row.get(2)?,
                    cursor: row.get(3)?,
                    cursor_tie_ids: ties,
                    etag: row.get(5)?,
                    state_fingerprint: row.get(6)?,
                    open_pr_fps_json: row.get(7)?,
                    consecutive_failures: row.get::<_, i64>(8)?.max(0) as u32,
                    backoff_until_ms: row.get(9)?,
                    updated_at_ms: row.get(10)?,
                })
            },
        )
        .optional()
        .map_err(|e| format!("get_watermark failed: {e}"))
    }

    /// Forgets the reading position of every Slack and Discord channel outside `read` and dismisses
    /// what was collected there and not sent yet. Left in place, old items would fill the list of
    /// pending ones and come back when the channel is added again.
    pub(crate) fn retire_channels(&self, read: &[String]) -> Result<(), String> {
        let read = serde_json::to_string(read).map_err(|e| e.to_string())?;
        let mut conn = self.connect()?;
        let failed = |e: rusqlite::Error| format!("retire_channels failed: {e}");
        let tx = conn.transaction().map_err(failed)?;
        tx.execute(
            "UPDATE proactive_dedup_ledger SET status = 'dismissed', snoozed_until_ms = NULL
             WHERE source_kind IN ('slack', 'discord') AND status IN ('active', 'deferred', 'snoozed')
               AND json_extract(payload_json, '$.muteSourceId') NOT IN (SELECT value FROM json_each(?1))",
            params![read],
        )
        .map_err(failed)?;
        tx.execute(
            "DELETE FROM proactive_watermarks
             WHERE source_kind IN ('slack_channel', 'discord_channel')
               AND replace(source_kind, '_channel', ':') || source_id
                   NOT IN (SELECT value FROM json_each(?1))",
            params![read],
        )
        .map_err(failed)?;
        tx.commit().map_err(failed)
    }

    #[cfg(test)]
    pub(crate) fn count_active_for_test(&self) -> i64 {
        let conn = self.connect().unwrap();
        conn.query_row(
            "SELECT COUNT(*) FROM proactive_dedup_ledger WHERE status = 'active'",
            [],
            |r| r.get(0),
        )
        .unwrap()
    }

    /// Drops what a muted, removed or ended rule had found and was not sent yet, and forgets the reading
    /// position of a rule that is gone.
    pub(crate) fn retire_watches(
        &self,
        settings: &goat2_contracts::ProactiveBotSettings,
        now_ms: i64,
    ) -> Result<(), String> {
        let ids = |active: bool| {
            let rules = settings.sources.watches.iter();
            let ids: Vec<&str> = rules
                .filter(|rule| !active || rule.active_at(now_ms))
                .map(|rule| rule.id.as_str())
                .collect();
            serde_json::to_string(&ids).map_err(|e| e.to_string())
        };
        let (active, listed) = (ids(true)?, ids(false)?);
        let mut conn = self.connect()?;
        let failed = |e: rusqlite::Error| format!("retire_watches failed: {e}");
        let tx = conn.transaction().map_err(failed)?;
        tx.execute(
            "UPDATE proactive_dedup_ledger SET status = 'dismissed', snoozed_until_ms = NULL
             WHERE status IN ('active', 'deferred', 'snoozed')
               AND json_extract(payload_json, '$.watch.ruleId') IS NOT NULL
               AND json_extract(payload_json, '$.watch.ruleId') NOT IN (SELECT value FROM json_each(?1))",
            params![active],
        )
        .map_err(failed)?;
        tx.execute(
            "DELETE FROM proactive_watermarks
             WHERE source_kind = 'web_watch' AND source_id NOT IN (SELECT value FROM json_each(?1))",
            params![listed],
        )
        .map_err(failed)?;
        tx.commit().map_err(failed)
    }

    pub(crate) fn delete_watermark(
        &self,
        source_kind: &str,
        source_id: &str,
    ) -> Result<(), String> {
        self.connect()?
            .execute(
                "DELETE FROM proactive_watermarks WHERE source_kind = ?1 AND source_id = ?2",
                params![source_kind, source_id],
            )
            .map(|_| ())
            .map_err(|e| format!("delete_watermark failed: {e}"))
    }

    pub fn upsert_watermark(&self, wm: &SourceWatermark) -> Result<(), String> {
        let conn = self.connect()?;
        let ties_json = serde_json::to_string(&wm.cursor_tie_ids)
            .map_err(|e| format!("serialize cursor_tie_ids failed: {e}"))?;
        conn.execute(
            "INSERT INTO proactive_watermarks (
                source_kind, source_id, epoch, cursor, cursor_tie_ids_json, etag,
                state_fingerprint, open_pr_fps_json, consecutive_failures, backoff_until_ms, updated_at_ms
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
            ON CONFLICT(source_kind, source_id) DO UPDATE SET
                epoch = excluded.epoch,
                cursor = excluded.cursor,
                cursor_tie_ids_json = excluded.cursor_tie_ids_json,
                etag = excluded.etag,
                state_fingerprint = excluded.state_fingerprint,
                open_pr_fps_json = excluded.open_pr_fps_json,
                consecutive_failures = excluded.consecutive_failures,
                backoff_until_ms = excluded.backoff_until_ms,
                updated_at_ms = excluded.updated_at_ms",
            params![
                wm.source_kind,
                wm.source_id,
                wm.epoch,
                wm.cursor,
                ties_json,
                wm.etag,
                wm.state_fingerprint,
                wm.open_pr_fps_json,
                wm.consecutive_failures as i64,
                wm.backoff_until_ms,
                wm.updated_at_ms,
            ],
        )
        .map_err(|e| format!("upsert_watermark failed: {e}"))?;
        Ok(())
    }

    /// Inserts a newly observed cause into the dedup ledger if not already recorded.
    /// Returns `true` when the cause is newly inserted (not previously surfaced/dismissed/snoozed).
    pub fn record_candidate(
        &self,
        item: &ProactiveBriefingItem,
        entity_id: &str,
        state_hash: &str,
        initial_status: DedupStatus,
        now_ms: i64,
    ) -> Result<bool, String> {
        let conn = self.connect()?;
        let payload_json =
            serde_json::to_string(item).map_err(|e| format!("serialize item failed: {e}"))?;
        let urgency = serde_json::to_string(&item.urgency)
            .unwrap_or_else(|_| "\"digest\"".to_owned())
            .trim_matches('"')
            .to_owned();
        let source_kind = serde_json::to_string(&item.source_kind)
            .unwrap_or_else(|_| "\"threads\"".to_owned())
            .trim_matches('"')
            .to_owned();
        let inserted = conn
            .execute(
                "INSERT OR IGNORE INTO proactive_dedup_ledger (
                    cause_key, source_kind, entity_id, state_hash, urgency_tier,
                    first_seen_at_ms, last_surfaced_at_ms, status, snoozed_until_ms, payload_json
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL, ?7, NULL, ?8)",
                params![
                    item.cause_key,
                    source_kind,
                    entity_id,
                    state_hash,
                    urgency,
                    now_ms,
                    initial_status.as_str(),
                    payload_json,
                ],
            )
            .map_err(|e| format!("record_candidate failed: {e}"))?;
        Ok(inserted > 0)
    }

    // Unanswered reminders wake through the fold check only. A generic harvest could
    // otherwise resurface a resolved or expired request from a cached payload.
    /// Promotes expired `snoozed` items (`snoozed_until_ms <= now_ms`) back to `active` once so
    /// they resurface in the next eligible briefing or nudge.
    pub fn wake_expired_snoozes(&self, now_ms: i64) -> Result<usize, String> {
        let conn = self.connect()?;
        let changed = conn
            .execute(
                "UPDATE proactive_dedup_ledger
                 SET status = 'active', snoozed_until_ms = NULL
                 WHERE status = 'snoozed' AND cause_key NOT GLOB 'unanswered:*'
                   AND snoozed_until_ms IS NOT NULL AND snoozed_until_ms <= ?1",
                params![now_ms],
            )
            .map_err(|e| format!("wake_expired_snoozes failed: {e}"))?;
        Ok(changed)
    }

    /// Lists unsurfaced items eligible for either a Morning Briefing (`include_deferred = true`)
    /// or a Contextual Nudge (`include_deferred = false`).
    pub fn list_pending_candidates(
        &self,
        include_deferred: bool,
        limit: usize,
    ) -> Result<Vec<DedupRow>, String> {
        let conn = self.connect()?;
        let sql = if include_deferred {
            "SELECT cause_key, source_kind, entity_id, state_hash, urgency_tier,
                    first_seen_at_ms, last_surfaced_at_ms, status, snoozed_until_ms, payload_json
             FROM proactive_dedup_ledger
             WHERE status IN ('active', 'deferred')
             ORDER BY first_seen_at_ms ASC
             LIMIT ?1"
        } else {
            "SELECT cause_key, source_kind, entity_id, state_hash, urgency_tier,
                    first_seen_at_ms, last_surfaced_at_ms, status, snoozed_until_ms, payload_json
             FROM proactive_dedup_ledger
             WHERE status = 'active'
             ORDER BY first_seen_at_ms ASC
             LIMIT ?1"
        };
        let mut stmt = conn
            .prepare(sql)
            .map_err(|e| format!("prepare list_pending_candidates failed: {e}"))?;
        let rows = stmt
            .query_map(params![limit as i64], |row| {
                let payload_json: String = row.get(9)?;
                let item = serde_json::from_str::<ProactiveBriefingItem>(&payload_json).ok();
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, i64>(5)?,
                    row.get::<_, Option<i64>>(6)?,
                    row.get::<_, String>(7)?,
                    row.get::<_, Option<i64>>(8)?,
                    item,
                ))
            })
            .map_err(|e| format!("query list_pending_candidates failed: {e}"))?;
        let mut out = Vec::new();
        for row in rows {
            let (
                cause_key,
                source_kind,
                entity_id,
                state_hash,
                urgency_str,
                first_seen_at_ms,
                last_surfaced_at_ms,
                status_str,
                snoozed_until_ms,
                item_opt,
            ) = row.map_err(|e| format!("decode dedup row failed: {e}"))?;
            let Some(item) = item_opt else { continue };
            let urgency = match urgency_str.as_str() {
                "interrupt" => ProactiveUrgencyTier::Interrupt,
                "nudge" => ProactiveUrgencyTier::Nudge,
                "silent" => ProactiveUrgencyTier::Silent,
                _ => ProactiveUrgencyTier::Digest,
            };
            out.push(DedupRow {
                cause_key,
                source_kind,
                entity_id,
                state_hash,
                urgency,
                first_seen_at_ms,
                last_surfaced_at_ms,
                status: DedupStatus::parse(&status_str),
                snoozed_until_ms,
                item,
            });
        }
        Ok(out)
    }

    pub fn mark_causes_status(
        &self,
        cause_keys: &[String],
        status: DedupStatus,
        now_ms: i64,
    ) -> Result<(), String> {
        if cause_keys.is_empty() {
            return Ok(());
        }
        let mut conn = self.connect()?;
        let tx = conn
            .transaction()
            .map_err(|e| format!("begin mark_causes_status tx failed: {e}"))?;
        for key in cause_keys {
            let surfaced_at = matches!(status, DedupStatus::Surfaced).then_some(now_ms);
            tx.execute(
                "UPDATE proactive_dedup_ledger
                 SET status = ?1, last_surfaced_at_ms = COALESCE(?2, last_surfaced_at_ms)
                 WHERE cause_key = ?3",
                params![status.as_str(), surfaced_at, key],
            )
            .map_err(|e| format!("update cause status failed: {e}"))?;
        }
        tx.commit()
            .map_err(|e| format!("commit mark_causes_status tx failed: {e}"))?;
        Ok(())
    }

    pub fn snooze_cause(&self, cause_key: &str, until_ms: i64) -> Result<bool, String> {
        let conn = self.connect()?;
        let updated = conn
            .execute(
                "UPDATE proactive_dedup_ledger
                 SET status = 'snoozed', snoozed_until_ms = ?1
                 WHERE cause_key = ?2",
                params![until_ms, cause_key],
            )
            .map_err(|e| format!("snooze_cause failed: {e}"))?;
        Ok(updated > 0)
    }

    /// Atomically commits harvested candidates, their associated private channel drafts, and
    /// advanced source watermarks in a single SQLite transaction. If any write fails, the entire
    /// batch rolls back so watermarks never advance past unpersisted candidates or drafts.
    pub fn commit_harvest_batch_atomic(
        &self,
        items: &[ProactiveBriefingItem],
        drafts: &[ProactiveDraft],
        watermarks: &[SourceWatermark],
        initial_status: DedupStatus,
        now_ms: i64,
    ) -> Result<(), String> {
        let mut conn = self.connect()?;
        let tx = conn
            .transaction()
            .map_err(|e| format!("begin commit_harvest_batch tx failed: {e}"))?;

        for item in items {
            let entity_id = item
                .thread_id
                .as_deref()
                .or(item.repo.as_deref())
                .unwrap_or(&item.mute_source_id);
            let payload_json = serde_json::to_string(item)
                .map_err(|e| format!("serialize candidate item failed: {e}"))?;
            let urgency = serde_json::to_string(&item.urgency)
                .unwrap_or_else(|_| "\"digest\"".to_owned())
                .trim_matches('"')
                .to_owned();
            let source_kind = serde_json::to_string(&item.source_kind)
                .unwrap_or_else(|_| "\"threads\"".to_owned())
                .trim_matches('"')
                .to_owned();
            tx.execute(
                "INSERT OR IGNORE INTO proactive_dedup_ledger (
                    cause_key, source_kind, entity_id, state_hash, urgency_tier,
                    first_seen_at_ms, last_surfaced_at_ms, status, snoozed_until_ms, payload_json
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL, ?7, NULL, ?8)",
                params![
                    item.cause_key,
                    source_kind,
                    entity_id,
                    item.cause_key,
                    urgency,
                    now_ms,
                    initial_status.as_str(),
                    payload_json,
                ],
            )
            .map_err(|e| format!("commit candidate failed: {e}"))?;
        }

        for draft in drafts {
            tx.execute(
                "INSERT OR IGNORE INTO proactive_drafts (
                    id, briefing_id, platform, connection_id, channel_id, channel_name,
                    thread_ts, reply_to_message_id, author_label, source_excerpt, draft_text,
                    status, created_at_ms
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 'pending', ?12)",
                params![
                    draft.id,
                    draft.briefing_id,
                    platform_str(draft.platform),
                    draft.connection_id,
                    draft.channel_id,
                    draft.channel_name,
                    draft.thread_ts,
                    draft.reply_to_message_id,
                    draft.author_label,
                    draft.source_excerpt,
                    draft.draft_text,
                    draft.created_at_ms,
                ],
            )
            .map_err(|e| format!("commit draft failed: {e}"))?;
        }

        for wm in watermarks {
            let tie_json = serde_json::to_string(&wm.cursor_tie_ids)
                .map_err(|e| format!("serialize cursor_tie_ids failed: {e}"))?;
            tx.execute(
                "INSERT INTO proactive_watermarks (
                    source_kind, source_id, epoch, cursor, cursor_tie_ids_json,
                    etag, state_fingerprint, open_pr_fps_json,
                    consecutive_failures, backoff_until_ms, updated_at_ms
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                ON CONFLICT(source_kind, source_id) DO UPDATE SET
                    epoch = excluded.epoch,
                    cursor = excluded.cursor,
                    cursor_tie_ids_json = excluded.cursor_tie_ids_json,
                    etag = excluded.etag,
                    state_fingerprint = excluded.state_fingerprint,
                    open_pr_fps_json = excluded.open_pr_fps_json,
                    consecutive_failures = excluded.consecutive_failures,
                    backoff_until_ms = excluded.backoff_until_ms,
                    updated_at_ms = excluded.updated_at_ms",
                params![
                    wm.source_kind,
                    wm.source_id,
                    wm.epoch,
                    wm.cursor,
                    tie_json,
                    wm.etag,
                    wm.state_fingerprint,
                    wm.open_pr_fps_json,
                    wm.consecutive_failures as i64,
                    wm.backoff_until_ms,
                    wm.updated_at_ms,
                ],
            )
            .map_err(|e| format!("commit watermark failed: {e}"))?;
        }

        tx.commit()
            .map_err(|e| format!("commit_harvest_batch tx commit failed: {e}"))?;
        Ok(())
    }

    pub fn record_completed_firing(
        &self,
        firing_id: &str,
        outcome: ProactiveAuditOutcome,
        now_ms: i64,
    ) -> Result<(), String> {
        let conn = self.connect()?;
        conn.execute(
            "INSERT OR IGNORE INTO proactive_completed_firings (
                firing_id, outcome, completed_at_ms
            ) VALUES (?1, ?2, ?3)",
            params![firing_id, audit_outcome_str(outcome), now_ms],
        )
        .map_err(|e| format!("record_completed_firing failed: {e}"))?;
        self.shared.note_firing(firing_id, true);
        Ok(())
    }

    pub fn has_firing_id(&self, firing_id: &str) -> Result<bool, String> {
        if let Some(fired) = self.shared.cached_firing(firing_id) {
            return Ok(fired);
        }
        let conn = self.connect()?;
        let found: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM proactive_briefings WHERE firing_id = ?1
                 UNION ALL
                 SELECT 1 FROM proactive_completed_firings WHERE firing_id = ?1
                 LIMIT 1",
                params![firing_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| format!("has_firing_id failed: {e}"))?;
        self.shared.note_firing(firing_id, found.is_some());
        Ok(found.is_some())
    }

    /// Atomically inserts a briefing (enforcing `firing_id UNIQUE`), marks its `cause_key`s as
    /// `surfaced`, and inserts any attached owner-private channel reply drafts.
    pub fn insert_briefing_atomic(
        &self,
        briefing: &ProactiveBriefing,
        drafts: &[ProactiveDraft],
        now_ms: i64,
    ) -> Result<bool, String> {
        self.insert_briefing_with(briefing, drafts, None, now_ms)
    }

    /// [Self::insert_briefing_atomic] plus the chat message, saved as pending until its append is
    /// confirmed ([Self::settle_delivery]).
    pub(crate) fn insert_briefing_with(
        &self,
        briefing: &ProactiveBriefing,
        drafts: &[ProactiveDraft],
        delivery: Option<&Delivery>,
        now_ms: i64,
    ) -> Result<bool, String> {
        let recommendations = delivery
            .map(|d| delivery::recommendations_json(&d.recommendations))
            .transpose()?;
        let mut conn = self.connect()?;
        let tx = conn
            .transaction()
            .map_err(|e| format!("begin insert_briefing tx failed: {e}"))?;
        let items_json = serde_json::to_string(&briefing.items)
            .map_err(|e| format!("serialize briefing items failed: {e}"))?;
        let prov_json = serde_json::to_string(&briefing.provenance)
            .map_err(|e| format!("serialize provenance failed: {e}"))?;
        let inserted = tx
            .execute(
                "INSERT OR IGNORE INTO proactive_briefings (
                    id, bot_id, kind, trigger_kind, firing_id, created_at_ms,
                    title, summary, items_json, provenance_json, status, token_cost_est,
                    delivered_message_text, recommendations_json, delivery_state
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
                params![
                    briefing.id,
                    briefing.bot_id,
                    briefing_kind_str(briefing.kind),
                    trigger_kind_str(briefing.trigger_kind),
                    briefing.firing_id,
                    briefing.created_at_ms,
                    briefing.title,
                    briefing.summary,
                    items_json,
                    prov_json,
                    briefing_status_str(briefing.status),
                    briefing.token_cost_est as i64,
                    delivery.map(|d| d.text.as_str()),
                    recommendations,
                    delivery.map(|_| "pending"),
                ],
            )
            .map_err(|e| format!("insert briefing failed: {e}"))?;
        if inserted == 0 {
            tx.rollback().ok();
            return Ok(false);
        }
        for item in &briefing.items {
            if item.cause_key.starts_with("unanswered:") {
                let payload = serde_json::to_string(item).map_err(|e| e.to_string())?;
                let changed = tx
                    .execute(
                        "INSERT INTO proactive_dedup_ledger (
                        cause_key, source_kind, entity_id, state_hash, urgency_tier,
                        first_seen_at_ms, last_surfaced_at_ms, status, payload_json
                    ) VALUES (?1, 'threads', ?2, ?1, 'nudge', ?3, ?3, 'surfaced', ?4)
                    ON CONFLICT(cause_key) DO UPDATE SET
                        status = 'surfaced', last_surfaced_at_ms = ?3, snoozed_until_ms = NULL,
                        payload_json = excluded.payload_json
                    WHERE status = 'snoozed' AND snoozed_until_ms <= ?3",
                        params![item.cause_key, item.thread_id, now_ms, payload],
                    )
                    .map_err(|e| format!("save unanswered cause failed: {e}"))?;
                if changed == 0 {
                    return Ok(false);
                }
                tx.execute(
                    "INSERT INTO proactive_source_cooldowns (source_key, last_nudged_at_ms)
                     VALUES (?1, ?2) ON CONFLICT(source_key) DO UPDATE SET last_nudged_at_ms = ?2",
                    params![item.mute_source_id, now_ms],
                )
                .map_err(|e| format!("save unanswered cooldown failed: {e}"))?;
                continue;
            }
            tx.execute(
                "UPDATE proactive_dedup_ledger
                 SET status = 'surfaced', last_surfaced_at_ms = ?1, snoozed_until_ms = NULL
                 WHERE cause_key = ?2",
                params![now_ms, item.cause_key],
            )
            .map_err(|e| format!("mark surfaced failed: {e}"))?;
            if let Some(ref draft_id) = item.draft_id {
                tx.execute(
                    "UPDATE proactive_drafts
                     SET briefing_id = ?1
                     WHERE id = ?2 AND status = 'pending'",
                    params![briefing.id, draft_id],
                )
                .map_err(|e| format!("attach pre-persisted draft failed: {e}"))?;
            }
        }
        tx.execute(
            "INSERT OR IGNORE INTO proactive_completed_firings (
                firing_id, outcome, completed_at_ms
            ) VALUES (?1, 'surfaced', ?2)",
            params![briefing.firing_id, now_ms],
        )
        .map_err(|e| format!("record completed firing in briefing tx failed: {e}"))?;
        for draft in drafts {
            tx.execute(
                "INSERT OR IGNORE INTO proactive_drafts (
                    id, briefing_id, platform, connection_id, channel_id, channel_name,
                    thread_ts, reply_to_message_id, author_label, source_excerpt, draft_text,
                    status, created_at_ms
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 'pending', ?12)",
                params![
                    draft.id,
                    draft.briefing_id,
                    platform_str(draft.platform),
                    draft.connection_id,
                    draft.channel_id,
                    draft.channel_name,
                    draft.thread_ts,
                    draft.reply_to_message_id,
                    draft.author_label,
                    draft.source_excerpt,
                    draft.draft_text,
                    draft.created_at_ms,
                ],
            )
            .map_err(|e| format!("insert draft failed: {e}"))?;
        }
        tx.commit()
            .map_err(|e| format!("commit insert_briefing tx failed: {e}"))?;
        self.shared.note_firing(&briefing.firing_id, true);
        Ok(true)
    }

    /// Check one bounded page on a single connection. Explicit snooze permits one
    /// more delivery. Earlier needs-you items can have a different card revision,
    /// so match those snoozes by thread.
    pub(crate) fn filter_unanswered(
        &self,
        items: &mut Vec<ProactiveBriefingItem>,
        thread: &str,
        source: &str,
        cooldown_ms: i64,
        now: i64,
    ) -> Result<Option<i64>, String> {
        let conn = self.connect()?;
        let earliest = conn.query_row(
            "SELECT (SELECT last_nudged_at_ms FROM proactive_source_cooldowns WHERE source_key = ?1),
                    (SELECT MAX(snoozed_until_ms) FROM proactive_dedup_ledger
                     WHERE status = 'snoozed' AND entity_id = ?2 AND cause_key GLOB 'thread_needs_you:*')",
            params![source, thread], |r| {
                let nudged: Option<i64> = r.get(0)?;
                let snoozed: Option<i64> = r.get(1)?;
                Ok(nudged.map_or(now, |t| t.saturating_add(cooldown_ms))
                        .max(snoozed.unwrap_or(now)))
            }
        ).map_err(|e| format!("read unanswered snooze and cooldown failed: {e}"))?;
        let mut query = conn
            .prepare(
                "SELECT status, snoozed_until_ms FROM proactive_dedup_ledger WHERE cause_key = ?1",
            )
            .map_err(|e| format!("prepare unanswered query failed: {e}"))?;
        let mut next: Option<i64> = None;
        for item in std::mem::take(items) {
            let row = query
                .query_row([&item.cause_key], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, Option<i64>>(1)?))
                })
                .optional()
                .map_err(|e| format!("read unanswered cause failed: {e}"))?;
            let at = match row {
                None => earliest,
                Some((status, Some(until))) if status == "snoozed" => earliest.max(until),
                Some(_) => continue,
            };
            if at > now {
                next = Some(next.map_or(at, |old| old.min(at)));
            } else {
                items.push(item);
            }
        }
        Ok(next)
    }

    pub fn source_in_cooldown(
        &self,
        source_key: &str,
        cooldown_ms: i64,
        now_ms: i64,
    ) -> Result<bool, String> {
        let conn = self.connect()?;
        let last: Option<i64> = conn
            .query_row(
                "SELECT last_nudged_at_ms FROM proactive_source_cooldowns WHERE source_key = ?1",
                params![source_key],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| format!("source_in_cooldown failed: {e}"))?;
        Ok(last.is_some_and(|t| now_ms.saturating_sub(t) < cooldown_ms))
    }

    pub fn note_source_nudged(&self, source_key: &str, now_ms: i64) -> Result<(), String> {
        let conn = self.connect()?;
        conn.execute(
            "INSERT INTO proactive_source_cooldowns (source_key, last_nudged_at_ms) VALUES (?1, ?2)
             ON CONFLICT(source_key) DO UPDATE SET last_nudged_at_ms = excluded.last_nudged_at_ms",
            params![source_key, now_ms],
        )
        .map_err(|e| format!("note_source_nudged failed: {e}"))?;
        Ok(())
    }
}

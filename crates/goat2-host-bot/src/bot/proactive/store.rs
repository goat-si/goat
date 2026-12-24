//! Durable SQLite state for Proactive Bot Activity Memory, watermarks, deduplication ledger,
//! surfaced briefings, quiet audit log, daily token budgets, and one-shot spent-send drafts.

use std::path::Path;
use std::sync::Arc;

use goat2_contracts::{
    ProactiveAuditEntry, ProactiveAuditOutcome, ProactiveBriefing, ProactiveBriefingItem,
    ProactiveBriefingKind, ProactiveBriefingStatus, ProactiveDraft,
    ProactiveDraftApprovalChallenge, ProactiveDraftPlatform, ProactiveDraftStatus,
    ProactiveProvenance, ProactiveSourceKind, ProactiveTriggerKind, ProactiveUrgencyTier,
};
use goat2_host_kit::sqlite_journal::Journal;
use goat2_thread_store::sqlite_space;
use rand::RngCore;
use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};

mod delivery;
mod ledger;
mod pool;

pub(crate) use delivery::{Delivered, Delivery, MAX_RECOMMENDATIONS, Recommendation};

const SCHEMA_VERSION: i32 = 2;
const MAX_AUDIT_ROWS: i64 = 200;
/// The `sources` of an activity log row that tells of a changed channel, not of a run.
const CHANNEL_CHANGE: &str = "[\"channel_change\"]";
/// An older `auto_vacuum = NONE` file up to this size converts with one VACUUM when the store
/// is maintained ([ProactiveStore::maintain_storage]; the file normally holds a few hundred KiB).
const AUTO_VACUUM_CONVERSION_MAX_BYTES: u64 = 16 * 1024 * 1024;
const APPROVAL_NONCE_TTL_MS: i64 = 15 * 60 * 1000;

/// Persisted incremental watermark for one harvest source.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceWatermark {
    pub source_kind: String,
    pub source_id: String,
    pub epoch: Option<String>,
    pub cursor: Option<String>,
    pub cursor_tie_ids: Vec<String>,
    pub etag: Option<String>,
    pub state_fingerprint: Option<String>,
    pub open_pr_fps_json: Option<String>,
    pub consecutive_failures: u32,
    pub backoff_until_ms: Option<i64>,
    pub updated_at_ms: i64,
}

/// Lifecycle state of a deduplication ledger entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DedupStatus {
    Active,
    Deferred,
    Surfaced,
    Snoozed,
    Dismissed,
}

impl DedupStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Deferred => "deferred",
            Self::Surfaced => "surfaced",
            Self::Snoozed => "snoozed",
            Self::Dismissed => "dismissed",
        }
    }

    pub fn parse(raw: &str) -> Self {
        match raw {
            "deferred" => Self::Deferred,
            "surfaced" => Self::Surfaced,
            "snoozed" => Self::Snoozed,
            "dismissed" => Self::Dismissed,
            _ => Self::Active,
        }
    }
}

/// Stored row for a deduplicated activity delta.
#[derive(Debug, Clone)]
pub struct DedupRow {
    pub cause_key: String,
    pub source_kind: String,
    pub entity_id: String,
    pub state_hash: String,
    pub urgency: ProactiveUrgencyTier,
    pub first_seen_at_ms: i64,
    pub last_surfaced_at_ms: Option<i64>,
    pub status: DedupStatus,
    pub snoozed_until_ms: Option<i64>,
    pub item: ProactiveBriefingItem,
}

/// Stored draft metadata needed for server-side approval and one-shot dispatch.
#[derive(Debug, Clone)]
pub struct DraftRecord {
    pub draft: ProactiveDraft,
    pub approval_nonce: Option<String>,
    pub approval_nonce_expires_at_ms: Option<i64>,
    pub outbox_batch_key: Option<String>,
    pub chunk_count: u32,
    pub chunks_sent: u32,
}

/// The store's file name in the data dir.
pub(crate) const FILE: &str = "proactive-activity.sqlite";

/// Host-local SQLite store at `<dataDir>/proactive-activity.sqlite`. Clones share connections.
#[derive(Debug, Clone)]
pub struct ProactiveStore {
    shared: Arc<pool::Shared>,
}

impl ProactiveStore {
    pub fn open(data_dir: &Path) -> Result<Self, String> {
        let store = Self {
            shared: pool::Shared::at(data_dir.join(FILE)),
        };
        let conn = store.connect()?;
        Self::init_schema(&conn)?;
        drop(conn);
        Ok(store)
    }

    #[cfg(test)]
    pub(crate) fn connections_opened(&self) -> u64 {
        self.shared.opened()
    }

    /// One-time storage upkeep, run on a blocking worker when the background loop starts (never on
    /// the per-action open): an older `auto_vacuum = NONE` file converts with one VACUUM, then
    /// freed pages above the budget go back to the file system and the WAL is truncated when idle.
    pub fn maintain_storage(&self) -> Result<(), String> {
        let conn = self.connect()?;
        match sqlite_space::convert_to_incremental(&conn, AUTO_VACUUM_CONVERSION_MAX_BYTES) {
            Ok(true) => tracing::info!("proactive store converted to incremental auto_vacuum"),
            Ok(false) => {}
            Err(e) => tracing::warn!(error = %e, "proactive store auto_vacuum conversion skipped"),
        }
        sqlite_space::maintain(&conn)
            .map(|_| ())
            .map_err(|e| format!("proactive store space reclaim failed: {e}"))
    }

    fn connect(&self) -> Result<pool::Pooled, String> {
        self.shared
            .checkout(|| Self::open_connection(&self.shared.path))
    }

    fn open_connection(path: &Path) -> Result<Connection, String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("create proactive store dir failed: {e}"))?;
        }
        let conn = Connection::open(path)
            .map_err(|e| format!("open proactive-activity.sqlite failed: {e}"))?;
        conn.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(|e| format!("set busy_timeout failed: {e}"))?;
        let journal = Journal::prepare(&conn, "proactive")
            .map_err(|e| format!("choose journal failed: {e}"))?;
        // Before WAL writes the first page, or SQLite keeps auto_vacuum = NONE.
        sqlite_space::prefer_incremental(&conn)
            .map_err(|e| format!("set auto_vacuum failed: {e}"))?;
        journal
            .apply(&conn, "FULL")
            .map_err(|e| format!("set journal failed: {e}"))?;
        conn.pragma_update(
            None,
            "journal_size_limit",
            sqlite_space::JOURNAL_SIZE_LIMIT_BYTES,
        )
        .map_err(|e| format!("set journal_size_limit failed: {e}"))?;
        conn.pragma_update(None, "foreign_keys", "ON")
            .map_err(|e| format!("set foreign_keys failed: {e}"))?;
        Ok(conn)
    }

    fn init_schema(conn: &Connection) -> Result<(), String> {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS proactive_watermarks (
                source_kind TEXT NOT NULL,
                source_id TEXT NOT NULL,
                epoch TEXT,
                cursor TEXT,
                cursor_tie_ids_json TEXT NOT NULL DEFAULT '[]',
                etag TEXT,
                state_fingerprint TEXT,
                open_pr_fps_json TEXT,
                consecutive_failures INTEGER NOT NULL DEFAULT 0,
                backoff_until_ms INTEGER,
                updated_at_ms INTEGER NOT NULL,
                PRIMARY KEY (source_kind, source_id)
            );
            CREATE TABLE IF NOT EXISTS proactive_dedup_ledger (
                cause_key TEXT PRIMARY KEY,
                source_kind TEXT NOT NULL,
                entity_id TEXT NOT NULL,
                state_hash TEXT NOT NULL,
                urgency_tier TEXT NOT NULL,
                first_seen_at_ms INTEGER NOT NULL,
                last_surfaced_at_ms INTEGER,
                status TEXT NOT NULL,
                snoozed_until_ms INTEGER,
                payload_json TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_dedup_status ON proactive_dedup_ledger(status, snoozed_until_ms);
            CREATE TABLE IF NOT EXISTS proactive_briefings (
                id TEXT PRIMARY KEY,
                bot_id TEXT NOT NULL,
                kind TEXT NOT NULL,
                trigger_kind TEXT NOT NULL,
                firing_id TEXT NOT NULL UNIQUE,
                created_at_ms INTEGER NOT NULL,
                title TEXT NOT NULL,
                summary TEXT NOT NULL,
                items_json TEXT NOT NULL,
                provenance_json TEXT NOT NULL,
                status TEXT NOT NULL,
                token_cost_est INTEGER NOT NULL DEFAULT 0
            );
            CREATE INDEX IF NOT EXISTS idx_briefings_created ON proactive_briefings(created_at_ms DESC);
            CREATE TABLE IF NOT EXISTS proactive_drafts (
                id TEXT PRIMARY KEY,
                briefing_id TEXT NOT NULL,
                platform TEXT NOT NULL,
                connection_id TEXT NOT NULL,
                channel_id TEXT NOT NULL,
                channel_name TEXT NOT NULL,
                thread_ts TEXT,
                reply_to_message_id TEXT,
                author_label TEXT NOT NULL,
                source_excerpt TEXT NOT NULL,
                draft_text TEXT NOT NULL,
                approved_text TEXT,
                approved_text_sha256 TEXT,
                approval_nonce TEXT,
                approval_nonce_expires_at_ms INTEGER,
                outbox_batch_key TEXT,
                chunk_count INTEGER NOT NULL DEFAULT 0,
                chunks_sent INTEGER NOT NULL DEFAULT 0,
                status TEXT NOT NULL,
                spent_at_ms INTEGER,
                external_message_id TEXT,
                error_message TEXT,
                created_at_ms INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_drafts_status ON proactive_drafts(status, created_at_ms DESC);
            CREATE TABLE IF NOT EXISTS proactive_audit_log (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                bot_id TEXT NOT NULL,
                run_kind TEXT NOT NULL,
                trigger_kind TEXT NOT NULL,
                outcome TEXT NOT NULL,
                token_cost_est INTEGER NOT NULL DEFAULT 0,
                sources_json TEXT NOT NULL DEFAULT '[]',
                detail TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS proactive_daily_budget (
                day_key TEXT PRIMARY KEY,
                tokens_used INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS proactive_source_cooldowns (
                source_key TEXT PRIMARY KEY,
                last_nudged_at_ms INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS proactive_completed_firings (
                firing_id TEXT PRIMARY KEY,
                outcome TEXT NOT NULL,
                completed_at_ms INTEGER NOT NULL
            );",
        )
        .map_err(|e| format!("init proactive schema failed: {e}"))?;
        // Schema 2: the message sent to the chat, its recommendations and whether it was appended.
        for column in [
            "delivered_message_text",
            "recommendations_json",
            "delivery_state",
        ] {
            let present = conn
                .prepare("SELECT 1 FROM pragma_table_info('proactive_briefings') WHERE name = ?1")
                .and_then(|mut q| q.exists([column]))
                .map_err(|e| format!("read proactive_briefings columns failed: {e}"))?;
            if !present {
                conn.execute_batch(&format!(
                    "ALTER TABLE proactive_briefings ADD COLUMN {column} TEXT"
                ))
                .map_err(|e| format!("add {column} failed: {e}"))?;
            }
        }
        conn.pragma_update(None, "user_version", SCHEMA_VERSION)
            .map_err(|e| format!("set user_version failed: {e}"))?;
        Ok(())
    }

    pub fn list_briefings(&self, limit: u32) -> Result<Vec<ProactiveBriefing>, String> {
        let conn = self.connect()?;
        let cap = limit.clamp(1, 100) as i64;
        let mut stmt = conn
            .prepare(
                "SELECT id, bot_id, kind, trigger_kind, firing_id, created_at_ms,
                        title, summary, items_json, provenance_json, status, token_cost_est
                 FROM proactive_briefings
                 WHERE status != 'dismissed'
                 ORDER BY created_at_ms DESC
                 LIMIT ?1",
            )
            .map_err(|e| format!("prepare list_briefings failed: {e}"))?;
        let rows = stmt
            .query_map(params![cap], |row| {
                let items_raw: String = row.get(8)?;
                let prov_raw: String = row.get(9)?;
                let items: Vec<ProactiveBriefingItem> =
                    serde_json::from_str(&items_raw).unwrap_or_default();
                let provenance: ProactiveProvenance = serde_json::from_str(&prov_raw)
                    .unwrap_or_else(|_| ProactiveProvenance {
                        trigger_kind: ProactiveTriggerKind::Manual,
                        firing_id: String::new(),
                        evaluated_at_ms: 0,
                        timezone: "local".into(),
                        sources_scanned: Vec::new(),
                        incomplete_sources: Vec::new(),
                        token_cost_est: 0,
                        late_catch_up: false,
                    });
                Ok(ProactiveBriefing {
                    id: row.get(0)?,
                    bot_id: row.get(1)?,
                    kind: parse_briefing_kind(&row.get::<_, String>(2)?),
                    trigger_kind: parse_trigger_kind(&row.get::<_, String>(3)?),
                    firing_id: row.get(4)?,
                    created_at_ms: row.get(5)?,
                    title: row.get(6)?,
                    summary: row.get(7)?,
                    items,
                    provenance,
                    status: parse_briefing_status(&row.get::<_, String>(10)?),
                    token_cost_est: row.get::<_, i64>(11)?.max(0) as u32,
                })
            })
            .map_err(|e| format!("query list_briefings failed: {e}"))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| format!("decode briefing failed: {e}"))?);
        }
        Ok(out)
    }

    pub fn update_briefing_status(
        &self,
        briefing_id: &str,
        status: ProactiveBriefingStatus,
    ) -> Result<bool, String> {
        let conn = self.connect()?;
        let updated = conn
            .execute(
                "UPDATE proactive_briefings SET status = ?1 WHERE id = ?2",
                params![briefing_status_str(status), briefing_id],
            )
            .map_err(|e| format!("update_briefing_status failed: {e}"))?;
        Ok(updated > 0)
    }

    pub fn list_drafts(&self, limit: u32) -> Result<Vec<ProactiveDraft>, String> {
        let conn = self.connect()?;
        let cap = limit.clamp(1, 100) as i64;
        let mut stmt = conn
            .prepare(
                "SELECT id, briefing_id, platform, connection_id, channel_id, channel_name,
                        thread_ts, reply_to_message_id, author_label, source_excerpt, draft_text,
                        status, external_message_id, error_message, created_at_ms, spent_at_ms
                 FROM proactive_drafts
                 WHERE status != 'discarded' AND briefing_id != ''
                 ORDER BY created_at_ms DESC
                 LIMIT ?1",
            )
            .map_err(|e| format!("prepare list_drafts failed: {e}"))?;
        let rows = stmt
            .query_map(params![cap], decode_draft_row)
            .map_err(|e| format!("query list_drafts failed: {e}"))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| format!("decode draft failed: {e}"))?);
        }
        Ok(out)
    }

    pub fn get_draft_record(&self, draft_id: &str) -> Result<Option<DraftRecord>, String> {
        let conn = self.connect()?;
        conn.query_row(
            "SELECT id, briefing_id, platform, connection_id, channel_id, channel_name,
                    thread_ts, reply_to_message_id, author_label, source_excerpt, draft_text,
                    status, external_message_id, error_message, created_at_ms, spent_at_ms,
                    approval_nonce, approval_nonce_expires_at_ms, outbox_batch_key, chunk_count, chunks_sent
             FROM proactive_drafts
             WHERE id = ?1",
            params![draft_id],
            |row| {
                let draft = decode_draft_row(row)?;
                Ok(DraftRecord {
                    draft,
                    approval_nonce: row.get(16)?,
                    approval_nonce_expires_at_ms: row.get(17)?,
                    outbox_batch_key: row.get(18)?,
                    chunk_count: row.get::<_, i64>(19)?.max(0) as u32,
                    chunks_sent: row.get::<_, i64>(20)?.max(0) as u32,
                })
            },
        )
        .optional()
        .map_err(|e| format!("get_draft_record failed: {e}"))
    }

    /// Mints a short-lived server-random `approval_nonce` bound to one pending draft.
    pub fn prepare_draft_send(
        &self,
        draft_id: &str,
        now_ms: i64,
    ) -> Result<ProactiveDraftApprovalChallenge, String> {
        let conn = self.connect()?;
        let mut nonce_bytes = [0u8; 32];
        rand::rng().fill_bytes(&mut nonce_bytes);
        let nonce = hex_encode(&nonce_bytes);
        let expires_at_ms = now_ms + APPROVAL_NONCE_TTL_MS;

        let updated = conn
            .execute(
                "UPDATE proactive_drafts
                 SET approval_nonce = ?1, approval_nonce_expires_at_ms = ?2
                 WHERE id = ?3 AND status = 'pending'",
                params![nonce, expires_at_ms, draft_id],
            )
            .map_err(|e| format!("prepare_draft_send failed: {e}"))?;
        if updated == 0 {
            return Err("draft is not pending or does not exist".into());
        }
        let rec = self
            .get_draft_record(draft_id)?
            .ok_or_else(|| "draft vanished after prepare".to_owned())?;
        Ok(ProactiveDraftApprovalChallenge {
            draft_id: rec.draft.id,
            approval_nonce: nonce,
            expires_at_ms,
            channel_id: rec.draft.channel_id,
            thread_ts: rec.draft.thread_ts,
        })
    }

    /// Atomically verifies `approval_nonce` (unexpired), target binding, and payload SHA-256,
    /// clears `approval_nonce`, and transitions `pending -> sending`.
    // discipline-allow: suppression-reason explicit payload-binding arguments enforce nonce, target, and SHA-256 verification atomically
    #[allow(clippy::too_many_arguments)]
    pub fn claim_draft_for_send(
        &self,
        draft_id: &str,
        approval_nonce: &str,
        expected_channel_id: &str,
        expected_thread_ts: Option<&str>,
        text: &str,
        approved_text_sha256: &str,
        outbox_batch_key: &str,
        now_ms: i64,
    ) -> Result<DraftRecord, String> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Err("draft_payload_mismatch: reply text cannot be empty".into());
        }
        let computed = sha256_hex(text.as_bytes());
        if computed != approved_text_sha256.trim().to_ascii_lowercase() {
            return Err("draft_payload_mismatch: approved text digest does not match text".into());
        }

        let mut conn = self.connect()?;
        let tx = conn
            .transaction()
            .map_err(|e| format!("begin claim_draft_for_send tx failed: {e}"))?;

        struct DraftSendRow {
            status: String,
            channel_id: String,
            thread_ts: Option<String>,
            approval_nonce: Option<String>,
            approval_nonce_expires_at_ms: Option<i64>,
        }
        let existing: Option<DraftSendRow> = tx
            .query_row(
                "SELECT status, channel_id, thread_ts, approval_nonce, approval_nonce_expires_at_ms
                 FROM proactive_drafts
                 WHERE id = ?1",
                params![draft_id],
                |row| {
                    Ok(DraftSendRow {
                        status: row.get(0)?,
                        channel_id: row.get(1)?,
                        thread_ts: row.get(2)?,
                        approval_nonce: row.get(3)?,
                        approval_nonce_expires_at_ms: row.get(4)?,
                    })
                },
            )
            .optional()
            .map_err(|e| format!("query draft for claim failed: {e}"))?;

        let Some(DraftSendRow {
            status,
            channel_id,
            thread_ts,
            approval_nonce: stored_nonce,
            approval_nonce_expires_at_ms: expires_at,
        }) = existing
        else {
            return Err("draft_not_found".into());
        };
        if status != "pending" {
            return Err(format!("draft_already_spent: draft is {status}"));
        }
        if channel_id != expected_channel_id || thread_ts.as_deref() != expected_thread_ts {
            return Err("draft_target_mismatch: channel or thread target does not match".into());
        }
        let nonce_ok = stored_nonce.as_deref() == Some(approval_nonce)
            && !approval_nonce.is_empty()
            && expires_at.is_some_and(|exp| now_ms <= exp);
        if !nonce_ok {
            return Err("draft_approval_expired: invalid or expired approval nonce".into());
        }

        let changed = tx
            .execute(
                "UPDATE proactive_drafts
                 SET status = 'sending',
                     approved_text = ?1,
                     approved_text_sha256 = ?2,
                     approval_nonce = NULL,
                     approval_nonce_expires_at_ms = NULL,
                     outbox_batch_key = ?3,
                     spent_at_ms = ?4
                 WHERE id = ?5 AND status = 'pending'",
                params![text, computed, outbox_batch_key, now_ms, draft_id],
            )
            .map_err(|e| format!("transition draft to sending failed: {e}"))?;
        if changed == 0 {
            return Err("draft_already_spent".into());
        }
        tx.commit()
            .map_err(|e| format!("commit claim_draft_for_send failed: {e}"))?;

        self.get_draft_record(draft_id)?
            .ok_or_else(|| "draft disappeared after claim".to_owned())
    }

    pub fn update_draft_delivery(
        &self,
        draft_id: &str,
        status: ProactiveDraftStatus,
        chunk_count: Option<u32>,
        chunks_sent: Option<u32>,
        external_message_id: Option<&str>,
        error_message: Option<&str>,
    ) -> Result<(), String> {
        let conn = self.connect()?;
        conn.execute(
            "UPDATE proactive_drafts
             SET status = ?1,
                 chunk_count = COALESCE(?2, chunk_count),
                 chunks_sent = COALESCE(?3, chunks_sent),
                 external_message_id = COALESCE(?4, external_message_id),
                 error_message = ?5
             WHERE id = ?6",
            params![
                draft_status_str(status),
                chunk_count.map(|v| v as i64),
                chunks_sent.map(|v| v as i64),
                external_message_id,
                error_message,
                draft_id,
            ],
        )
        .map_err(|e| format!("update_draft_delivery failed: {e}"))?;
        Ok(())
    }

    pub fn discard_draft(&self, draft_id: &str) -> Result<bool, String> {
        let conn = self.connect()?;
        let updated = conn
            .execute(
                "UPDATE proactive_drafts
                 SET status = 'discarded', approval_nonce = NULL, approval_nonce_expires_at_ms = NULL
                 WHERE id = ?1 AND status = 'pending'",
                params![draft_id],
            )
            .map_err(|e| format!("discard_draft failed: {e}"))?;
        Ok(updated > 0)
    }

    /// Startup crash recovery: any Discord draft stuck in `sending` becomes `ambiguous` (never
    /// auto-retried!). Slack drafts in `sending`/`enqueued` are returned for `SlackOutboxLedger`
    /// reconciliation.
    pub fn recover_inflight_drafts_on_startup(&self) -> Result<Vec<DraftRecord>, String> {
        let conn = self.connect()?;
        conn.execute(
            "UPDATE proactive_drafts
             SET status = 'ambiguous',
                 error_message = 'Host restarted while delivery was in flight; verify channel before retrying.'
             WHERE platform = 'discord' AND status = 'sending'",
            [],
        )
        .map_err(|e| format!("recover discord drafts failed: {e}"))?;

        let mut stmt = conn
            .prepare(
                "SELECT id FROM proactive_drafts
                 WHERE platform = 'slack' AND status IN ('sending', 'enqueued')",
            )
            .map_err(|e| format!("query slack inflight drafts failed: {e}"))?;
        let ids: Vec<String> = stmt
            .query_map([], |row| row.get(0))
            .map_err(|e| format!("read slack inflight draft ids failed: {e}"))?
            .filter_map(Result::ok)
            .collect();
        let mut records = Vec::new();
        for id in ids {
            if let Some(rec) = self.get_draft_record(&id)? {
                records.push(rec);
            }
        }
        Ok(records)
    }

    // discipline-allow: suppression-reason flat SQL audit row insert columns avoid transient wrapper allocation
    #[allow(clippy::too_many_arguments)]
    pub fn record_audit(
        &self,
        bot_id: &str,
        run_kind: ProactiveBriefingKind,
        trigger_kind: ProactiveTriggerKind,
        outcome: ProactiveAuditOutcome,
        token_cost_est: u32,
        sources: &[String],
        detail: &str,
        now_ms: i64,
    ) -> Result<(), String> {
        let conn = self.connect()?;
        let sources_json = serde_json::to_string(sources).unwrap_or_else(|_| "[]".into());
        conn.execute(
            "INSERT INTO proactive_audit_log (
                bot_id, run_kind, trigger_kind, outcome, token_cost_est, sources_json, detail, created_at_ms
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                bot_id,
                briefing_kind_str(run_kind),
                trigger_kind_str(trigger_kind),
                audit_outcome_str(outcome),
                token_cost_est as i64,
                sources_json,
                detail,
                now_ms,
            ],
        )
        .map_err(|e| format!("record_audit failed: {e}"))?;
        conn.execute(
            "DELETE FROM proactive_audit_log
             WHERE (sources_json = ?2) = (?3 = ?2)
               AND id NOT IN (
                   SELECT id FROM proactive_audit_log
                   WHERE (sources_json = ?2) = (?3 = ?2) ORDER BY id DESC LIMIT ?1
               )",
            params![MAX_AUDIT_ROWS, CHANNEL_CHANGE, sources_json],
        )
        .ok();
        // The pruned rows' pages go back to the file system once above the free budget.
        let _ = sqlite_space::reclaim_after_commit(&conn);
        Ok(())
    }

    /// Writes who changed which channel. These rows keep their own limit, so the frequent checks
    /// never push them out, and do not count as a run ([Self::counts_summary]).
    pub(crate) fn record_channel_changes(
        &self,
        bot_id: &str,
        lines: &[String],
        now_ms: i64,
    ) -> Result<(), String> {
        let source: Vec<String> = serde_json::from_str(CHANNEL_CHANGE).unwrap_or_default();
        for line in lines {
            self.record_audit(
                bot_id,
                ProactiveBriefingKind::ContextualNudge,
                ProactiveTriggerKind::Event,
                ProactiveAuditOutcome::Surfaced,
                0,
                &source,
                line,
                now_ms,
            )?;
        }
        Ok(())
    }

    pub fn list_audit(&self, limit: u32) -> Result<Vec<ProactiveAuditEntry>, String> {
        let conn = self.connect()?;
        let cap = limit.clamp(1, 200) as i64;
        let mut stmt = conn
            .prepare(
                "SELECT id, bot_id, run_kind, trigger_kind, outcome, token_cost_est, sources_json, detail, created_at_ms
                 FROM proactive_audit_log
                 ORDER BY id DESC
                 LIMIT ?1",
            )
            .map_err(|e| format!("prepare list_audit failed: {e}"))?;
        let rows = stmt
            .query_map(params![cap], |row| {
                let sources_raw: String = row.get(6)?;
                let sources = serde_json::from_str(&sources_raw).unwrap_or_default();
                Ok(ProactiveAuditEntry {
                    id: row.get(0)?,
                    bot_id: row.get(1)?,
                    run_kind: parse_briefing_kind(&row.get::<_, String>(2)?),
                    trigger_kind: parse_trigger_kind(&row.get::<_, String>(3)?),
                    outcome: parse_audit_outcome(&row.get::<_, String>(4)?),
                    token_cost_est: row.get::<_, i64>(5)?.max(0) as u32,
                    sources,
                    detail: row.get(7)?,
                    created_at_ms: row.get(8)?,
                })
            })
            .map_err(|e| format!("query list_audit failed: {e}"))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| format!("decode audit row failed: {e}"))?);
        }
        Ok(out)
    }

    pub fn daily_tokens_used(&self, day_key: &str) -> Result<u32, String> {
        let conn = self.connect()?;
        let used: Option<i64> = conn
            .query_row(
                "SELECT tokens_used FROM proactive_daily_budget WHERE day_key = ?1",
                params![day_key],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| format!("daily_tokens_used failed: {e}"))?;
        Ok(used.unwrap_or(0).max(0) as u32)
    }

    pub fn add_daily_tokens(&self, day_key: &str, delta: u32) -> Result<u32, String> {
        if delta == 0 {
            return self.daily_tokens_used(day_key);
        }
        let conn = self.connect()?;
        conn.execute(
            "INSERT INTO proactive_daily_budget (day_key, tokens_used) VALUES (?1, ?2)
             ON CONFLICT(day_key) DO UPDATE SET tokens_used = tokens_used + excluded.tokens_used",
            params![day_key, delta as i64],
        )
        .map_err(|e| format!("add_daily_tokens failed: {e}"))?;
        self.daily_tokens_used(day_key)
    }

    pub fn counts_summary(
        &self,
    ) -> Result<(u32, u32, Option<i64>, Option<ProactiveAuditOutcome>), String> {
        let conn = self.connect()?;
        let unread: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM proactive_briefings WHERE status = 'unread'",
                [],
                |r| r.get(0),
            )
            .map_err(|e| format!("count unread briefings failed: {e}"))?;
        let pending_drafts: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM proactive_drafts WHERE status = 'pending' AND briefing_id != ''",
                [],
                |r| r.get(0),
            )
            .map_err(|e| format!("count pending drafts failed: {e}"))?;
        let last_audit: Option<(i64, String)> = conn
            .query_row(
                "SELECT created_at_ms, outcome FROM proactive_audit_log
                 WHERE sources_json != ?1 ORDER BY id DESC LIMIT 1",
                params![CHANNEL_CHANGE],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| format!("read last audit failed: {e}"))?;
        Ok((
            unread.max(0) as u32,
            pending_drafts.max(0) as u32,
            last_audit.as_ref().map(|(ts, _)| *ts),
            last_audit.as_ref().map(|(_, o)| parse_audit_outcome(o)),
        ))
    }
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    hex_encode(&digest)
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn decode_draft_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ProactiveDraft> {
    Ok(ProactiveDraft {
        id: row.get(0)?,
        briefing_id: row.get(1)?,
        platform: parse_platform(&row.get::<_, String>(2)?),
        connection_id: row.get(3)?,
        channel_id: row.get(4)?,
        channel_name: row.get(5)?,
        thread_ts: row.get(6)?,
        reply_to_message_id: row.get(7)?,
        author_label: row.get(8)?,
        source_excerpt: row.get(9)?,
        draft_text: row.get(10)?,
        status: parse_draft_status(&row.get::<_, String>(11)?),
        external_message_id: row.get(12)?,
        error_message: row.get(13)?,
        created_at_ms: row.get(14)?,
        spent_at_ms: row.get(15)?,
    })
}

fn briefing_kind_str(kind: ProactiveBriefingKind) -> &'static str {
    match kind {
        ProactiveBriefingKind::MorningBriefing => "morning_briefing",
        ProactiveBriefingKind::ContextualNudge => "contextual_nudge",
    }
}

fn parse_briefing_kind(s: &str) -> ProactiveBriefingKind {
    match s {
        "contextual_nudge" => ProactiveBriefingKind::ContextualNudge,
        _ => ProactiveBriefingKind::MorningBriefing,
    }
}

fn trigger_kind_str(kind: ProactiveTriggerKind) -> &'static str {
    match kind {
        ProactiveTriggerKind::Schedule => "schedule",
        ProactiveTriggerKind::Event => "event",
        ProactiveTriggerKind::Manual => "manual",
    }
}

fn parse_trigger_kind(s: &str) -> ProactiveTriggerKind {
    match s {
        "event" => ProactiveTriggerKind::Event,
        "manual" => ProactiveTriggerKind::Manual,
        _ => ProactiveTriggerKind::Schedule,
    }
}

fn briefing_status_str(status: ProactiveBriefingStatus) -> &'static str {
    match status {
        ProactiveBriefingStatus::Unread => "unread",
        ProactiveBriefingStatus::Read => "read",
        ProactiveBriefingStatus::Dismissed => "dismissed",
    }
}

fn parse_briefing_status(s: &str) -> ProactiveBriefingStatus {
    match s {
        "read" => ProactiveBriefingStatus::Read,
        "dismissed" => ProactiveBriefingStatus::Dismissed,
        _ => ProactiveBriefingStatus::Unread,
    }
}

fn platform_str(platform: ProactiveDraftPlatform) -> &'static str {
    match platform {
        ProactiveDraftPlatform::Slack => "slack",
        ProactiveDraftPlatform::Discord => "discord",
    }
}

fn parse_platform(s: &str) -> ProactiveDraftPlatform {
    match s {
        "discord" => ProactiveDraftPlatform::Discord,
        _ => ProactiveDraftPlatform::Slack,
    }
}

fn draft_status_str(status: ProactiveDraftStatus) -> &'static str {
    match status {
        ProactiveDraftStatus::Pending => "pending",
        ProactiveDraftStatus::Sending => "sending",
        ProactiveDraftStatus::Enqueued => "enqueued",
        ProactiveDraftStatus::Sent => "sent",
        ProactiveDraftStatus::Ambiguous => "ambiguous",
        ProactiveDraftStatus::Failed => "failed",
        ProactiveDraftStatus::Discarded => "discarded",
    }
}

fn parse_draft_status(s: &str) -> ProactiveDraftStatus {
    match s {
        "sending" => ProactiveDraftStatus::Sending,
        "enqueued" => ProactiveDraftStatus::Enqueued,
        "sent" => ProactiveDraftStatus::Sent,
        "ambiguous" => ProactiveDraftStatus::Ambiguous,
        "failed" => ProactiveDraftStatus::Failed,
        "discarded" => ProactiveDraftStatus::Discarded,
        _ => ProactiveDraftStatus::Pending,
    }
}

fn audit_outcome_str(o: ProactiveAuditOutcome) -> &'static str {
    match o {
        ProactiveAuditOutcome::Surfaced => "surfaced",
        ProactiveAuditOutcome::NothingToDo => "nothing_to_do",
        ProactiveAuditOutcome::DeferredQuietHours => "deferred_quiet_hours",
        ProactiveAuditOutcome::Paused => "paused",
        ProactiveAuditOutcome::BudgetPaused => "budget_paused",
        ProactiveAuditOutcome::MissedBeyondGrace => "missed_beyond_grace",
        ProactiveAuditOutcome::PoolNotPrimary => "pool_not_primary",
        ProactiveAuditOutcome::ConflictSkipped => "conflict_skipped",
        ProactiveAuditOutcome::Error => "error",
    }
}

fn parse_audit_outcome(s: &str) -> ProactiveAuditOutcome {
    match s {
        "surfaced" => ProactiveAuditOutcome::Surfaced,
        "deferred_quiet_hours" => ProactiveAuditOutcome::DeferredQuietHours,
        "paused" => ProactiveAuditOutcome::Paused,
        "budget_paused" => ProactiveAuditOutcome::BudgetPaused,
        "missed_beyond_grace" => ProactiveAuditOutcome::MissedBeyondGrace,
        "pool_not_primary" => ProactiveAuditOutcome::PoolNotPrimary,
        "conflict_skipped" => ProactiveAuditOutcome::ConflictSkipped,
        "error" => ProactiveAuditOutcome::Error,
        _ => ProactiveAuditOutcome::NothingToDo,
    }
}

pub fn source_kind_str(kind: ProactiveSourceKind) -> &'static str {
    match kind {
        ProactiveSourceKind::Threads => "threads",
        ProactiveSourceKind::Github => "github",
        ProactiveSourceKind::Slack => "slack",
        ProactiveSourceKind::Discord => "discord",
    }
}

#[cfg(test)]
mod tests;

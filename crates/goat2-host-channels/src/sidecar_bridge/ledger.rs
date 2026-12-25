//! Restart-durable sidecar state in `sidecar_state.sqlite`: the inbound ledger (dedup and the
//! `Pending` -> `Delivered` crash recovery), the committed SSE cursor per slot, slot
//! conversations with their reply cursor, and the persist-before-send outbound receipt ledger.

use std::path::Path;
use std::sync::Mutex;

use goat2_contracts::SidecarEventEnvelope;
use goat2_contracts::{
    SidecarDeliveryFailureReason, SidecarDeliveryReceipt, SidecarDeliveryReceiptState,
};
use goat2_host_kit::sqlite_journal::Journal;
use rusqlite::{Connection, OptionalExtension, params};

/// Terminal inbound rows older than this are pruned on open. Dedup holds for this window.
pub const INBOUND_RETENTION_MS: i64 = 30 * 24 * 60 * 60 * 1000;

/// Bound of the `-wal` file kept after a checkpoint (bytes), as the client cache uses.
pub const JOURNAL_SIZE_LIMIT_BYTES: i64 = 4 * 1024 * 1024;

/// `PRAGMA auto_vacuum` value of INCREMENTAL.
const AUTO_VACUUM_INCREMENTAL: i64 = 2;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS sidecar_inbound_ledger (
    slot_id TEXT NOT NULL,
    dedup_key TEXT NOT NULL,
    event_id TEXT,
    event_type TEXT NOT NULL,
    payload TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('Pending', 'Delivered', 'Rejected', 'Failed')),
    attempts INTEGER NOT NULL DEFAULT 0,
    thread_id TEXT,
    route_bot TEXT,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    PRIMARY KEY (slot_id, dedup_key)
);
CREATE INDEX IF NOT EXISTS sidecar_inbound_pending ON sidecar_inbound_ledger (slot_id, state, created_at_ms);
CREATE TABLE IF NOT EXISTS sidecar_cursor (
    slot_id TEXT PRIMARY KEY,
    committed_last_event_id TEXT NOT NULL,
    updated_at_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS sidecar_conversations (
    thread_id TEXT PRIMARY KEY,
    slot_id TEXT NOT NULL,
    conversation_key TEXT NOT NULL,
    sender_id TEXT NOT NULL,
    conversation_id TEXT,
    notified_seq INTEGER NOT NULL DEFAULT 0,
    UNIQUE (slot_id, conversation_key)
);
CREATE TABLE IF NOT EXISTS sidecar_outbound_ledger (
    request_id TEXT PRIMARY KEY,
    slot_id TEXT NOT NULL,
    thread_id TEXT NOT NULL,
    reply_seq INTEGER NOT NULL,
    recipient_id TEXT NOT NULL,
    conversation_id TEXT,
    text TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('PendingSend', 'SidecarAccepted', 'UpstreamConfirmed', 'Failed')),
    failure_reason TEXT,
    status_code INTEGER,
    external_message_id TEXT,
    attempts INTEGER NOT NULL DEFAULT 0,
    next_attempt_at_ms INTEGER NOT NULL DEFAULT 0,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS sidecar_outbound_slot ON sidecar_outbound_ledger (slot_id, state, created_at_ms);
CREATE TABLE IF NOT EXISTS sidecar_endpoint (
    slot_id TEXT PRIMARY KEY,
    base_url TEXT NOT NULL
);
";

/// Final state of one inbound row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InboundOutcome {
    /// Admitted downstream (a bot turn, a receipt upgrade, or the app event sink).
    Delivered,
    /// Refused by the gate (disabled slot, sender policy, malformed event). Never retried.
    Rejected,
    /// Downstream admission kept failing; given up after the attempt limit.
    Failed,
}

impl InboundOutcome {
    fn as_str(self) -> &'static str {
        match self {
            Self::Delivered => "Delivered",
            Self::Rejected => "Rejected",
            Self::Failed => "Failed",
        }
    }
}

/// What `begin_inbound` found for a dedup key.
#[derive(Debug, Clone, PartialEq)]
pub enum InboundBegin {
    /// First sight: a `Pending` row was written.
    New,
    /// A `Pending` row from an earlier attempt (crash or failed admission): process the stored
    /// event again (never the newly received copy, which may differ under the same id).
    Pending(PendingInbound),
    /// Already final: a duplicate.
    Done,
    /// The generation's endpoint is no longer the slot's endpoint: nothing was written.
    StaleEndpoint,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PendingInbound {
    pub dedup_key: String,
    pub event_id: Option<String>,
    pub event_type: String,
    pub payload: serde_json::Value,
    pub attempts: u32,
    /// The route resolved at the first dispatch (bot thread and bot key, written together);
    /// replays use it whatever the slot's bot is now (the host dedups a request id only within
    /// one thread).
    pub route: Option<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SidecarConversation {
    pub thread_id: String,
    pub slot_id: String,
    pub conversation_key: String,
    pub sender_id: String,
    pub conversation_id: Option<String>,
    pub notified_seq: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewOutbound {
    pub request_id: String,
    pub reply_seq: u64,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutboundRow {
    pub request_id: String,
    pub slot_id: String,
    pub thread_id: String,
    pub reply_seq: u64,
    pub recipient_id: String,
    pub conversation_id: Option<String>,
    pub text: String,
    pub state: SidecarDeliveryReceiptState,
    pub failure_reason: Option<SidecarDeliveryFailureReason>,
    pub status_code: Option<u16>,
    pub external_message_id: Option<String>,
    pub attempts: u32,
    pub next_attempt_at_ms: i64,
}

/// The outcome of one send attempt of a `PendingSend` row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SendAttempt {
    pub state: SidecarDeliveryReceiptState,
    pub failure: Option<SidecarDeliveryFailureReason>,
    pub status_code: Option<u16>,
    pub external_message_id: Option<String>,
    /// For a row left `PendingSend`: not sent again before this time.
    pub next_attempt_at_ms: i64,
}

pub struct SidecarStateDb {
    conn: Mutex<Connection>,
}

fn err(e: impl std::fmt::Display) -> String {
    format!("sidecar state: {e}")
}

/// Connection settings, before any table is created: a new file gets incremental auto-vacuum,
/// and a file created without it is rebuilt once with `VACUUM` (the setting applies only then).
/// The `-wal` file is bounded by [JOURNAL_SIZE_LIMIT_BYTES] after each checkpoint.
fn configure(conn: &Connection) -> rusqlite::Result<()> {
    let journal = Journal::prepare(conn, "sidecar-state")?;
    conn.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
    let auto_vacuum: i64 = conn.pragma_query_value(None, "auto_vacuum", |row| row.get(0))?;
    if auto_vacuum != AUTO_VACUUM_INCREMENTAL {
        conn.execute_batch("VACUUM;")?;
    }
    conn.pragma_update(None, "journal_size_limit", JOURNAL_SIZE_LIMIT_BYTES)?;
    journal.apply(conn, "FULL").map(|_| ())
}

fn receipt_state_str(s: SidecarDeliveryReceiptState) -> &'static str {
    match s {
        SidecarDeliveryReceiptState::PendingSend => "PendingSend",
        SidecarDeliveryReceiptState::SidecarAccepted => "SidecarAccepted",
        SidecarDeliveryReceiptState::UpstreamConfirmed => "UpstreamConfirmed",
        SidecarDeliveryReceiptState::Failed => "Failed",
    }
}

fn parse_receipt_state(s: &str) -> SidecarDeliveryReceiptState {
    match s {
        "PendingSend" => SidecarDeliveryReceiptState::PendingSend,
        "SidecarAccepted" => SidecarDeliveryReceiptState::SidecarAccepted,
        "UpstreamConfirmed" => SidecarDeliveryReceiptState::UpstreamConfirmed,
        _ => SidecarDeliveryReceiptState::Failed,
    }
}

fn failure_str(f: SidecarDeliveryFailureReason) -> &'static str {
    match f {
        SidecarDeliveryFailureReason::Unauthorized => "Unauthorized",
        SidecarDeliveryFailureReason::Rejected => "Rejected",
    }
}

fn parse_failure(s: Option<String>) -> Option<SidecarDeliveryFailureReason> {
    match s.as_deref() {
        Some("Unauthorized") => Some(SidecarDeliveryFailureReason::Unauthorized),
        Some("Rejected") => Some(SidecarDeliveryFailureReason::Rejected),
        _ => None,
    }
}

const OUTBOUND_COLUMNS: &str = "request_id, slot_id, thread_id, reply_seq, recipient_id, conversation_id, text, state, failure_reason, status_code, external_message_id, attempts, next_attempt_at_ms";

fn outbound_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<OutboundRow> {
    Ok(OutboundRow {
        request_id: r.get(0)?,
        slot_id: r.get(1)?,
        thread_id: r.get(2)?,
        reply_seq: u64::try_from(r.get::<_, i64>(3)?).unwrap_or_default(),
        recipient_id: r.get(4)?,
        conversation_id: r.get(5)?,
        text: r.get(6)?,
        state: parse_receipt_state(&r.get::<_, String>(7)?),
        failure_reason: parse_failure(r.get(8)?),
        status_code: r
            .get::<_, Option<i64>>(9)?
            .and_then(|c| u16::try_from(c).ok()),
        external_message_id: r.get(10)?,
        attempts: u32::try_from(r.get::<_, i64>(11)?).unwrap_or(u32::MAX),
        next_attempt_at_ms: r.get(12)?,
    })
}

fn pending_row(r: &rusqlite::Row<'_>, at: usize) -> rusqlite::Result<PendingInbound> {
    let payload: String = r.get(at + 3)?;
    Ok(PendingInbound {
        dedup_key: r.get(at)?,
        event_id: r.get(at + 1)?,
        event_type: r.get(at + 2)?,
        payload: serde_json::from_str(&payload).unwrap_or(serde_json::Value::Null),
        attempts: u32::try_from(r.get::<_, i64>(at + 4)?).unwrap_or(u32::MAX),
        route: match (
            r.get::<_, Option<String>>(at + 5)?,
            r.get::<_, Option<String>>(at + 6)?,
        ) {
            (Some(thread), Some(bot)) => Some((thread, bot)),
            _ => None,
        },
    })
}

fn to_i64(v: u64) -> i64 {
    i64::try_from(v).unwrap_or(i64::MAX)
}

impl SidecarStateDb {
    /// Opens (or creates) the database and prunes terminal inbound rows past the retention window.
    pub fn open(path: &Path, now_ms: i64) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            super::manifest::create_owner_only_dir(parent).map_err(err)?;
        }
        let conn = Connection::open(path).map_err(err)?;
        configure(&conn).map_err(err)?;
        conn.execute_batch(SCHEMA).map_err(err)?;
        conn.execute(
            "DELETE FROM sidecar_inbound_ledger WHERE state != 'Pending' AND updated_at_ms < ?1",
            params![now_ms.saturating_sub(INBOUND_RETENTION_MS)],
        )
        .map_err(err)?;
        // Gives the pages the prune freed back to the file system: each step of the pragma
        // frees one page, so it runs to the end.
        {
            let mut vacuum = conn.prepare("PRAGMA incremental_vacuum").map_err(err)?;
            let mut steps = vacuum.query([]).map_err(err)?;
            while steps.next().map_err(err)?.is_some() {}
        }
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    fn conn(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// A pragma's value on this store's connection.
    #[cfg(test)]
    pub(super) fn pragma(&self, name: &str) -> String {
        self.conn()
            .pragma_query_value(None, name, |row| row.get::<_, rusqlite::types::Value>(0))
            .map(|v| match v {
                rusqlite::types::Value::Integer(i) => i.to_string(),
                rusqlite::types::Value::Text(t) => t,
                other => format!("{other:?}"),
            })
            .unwrap()
    }

    /// Writes a `Pending` row for a new dedup key (`INSERT OR IGNORE`), or reports what an
    /// existing row says, only while `endpoint` is the slot's recorded endpoint (checked in the
    /// same transaction): a generation of an older endpoint never writes into the new one's
    /// ledger.
    pub fn begin_inbound(
        &self,
        envelope: &SidecarEventEnvelope,
        dedup_key: &str,
        endpoint: &str,
        now_ms: i64,
    ) -> Result<InboundBegin, String> {
        let mut conn = self.conn();
        let tx = conn.transaction().map_err(err)?;
        if !endpoint_is(&tx, &envelope.slot_id, endpoint)? {
            return Ok(InboundBegin::StaleEndpoint);
        }
        let inserted = tx
            .execute(
                "INSERT OR IGNORE INTO sidecar_inbound_ledger
                 (slot_id, dedup_key, event_id, event_type, payload, state, attempts, created_at_ms, updated_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, 'Pending', 0, ?6, ?6)",
                params![
                    envelope.slot_id,
                    dedup_key,
                    envelope.event_id,
                    envelope.event_type,
                    envelope.payload.to_string(),
                    now_ms
                ],
            )
            .map_err(err)?;
        let begin = if inserted == 1 {
            InboundBegin::New
        } else {
            let (state, row) = tx
                .query_row(
                    "SELECT state, dedup_key, event_id, event_type, payload, attempts, thread_id, route_bot
                     FROM sidecar_inbound_ledger WHERE slot_id = ?1 AND dedup_key = ?2",
                    params![envelope.slot_id, dedup_key],
                    |r| Ok((r.get::<_, String>(0)?, pending_row(r, 1)?)),
                )
                .map_err(err)?;
            if state == "Pending" {
                InboundBegin::Pending(row)
            } else {
                InboundBegin::Done
            }
        };
        tx.commit().map_err(err)?;
        Ok(begin)
    }

    /// Counts one more failed admission attempt of a `Pending` row and returns the new count.
    pub fn note_inbound_attempt(
        &self,
        slot_id: &str,
        dedup_key: &str,
        now_ms: i64,
    ) -> Result<u32, String> {
        let conn = self.conn();
        conn.execute(
            "UPDATE sidecar_inbound_ledger SET attempts = attempts + 1, updated_at_ms = ?3
             WHERE slot_id = ?1 AND dedup_key = ?2 AND state = 'Pending'",
            params![slot_id, dedup_key, now_ms],
        )
        .map_err(err)?;
        let n: i64 = conn
            .query_row(
                "SELECT attempts FROM sidecar_inbound_ledger WHERE slot_id = ?1 AND dedup_key = ?2",
                params![slot_id, dedup_key],
                |r| r.get(0),
            )
            .map_err(err)?;
        Ok(u32::try_from(n).unwrap_or(u32::MAX))
    }

    /// Pins the route of a `Pending` row (bot thread and bot key, in one write) before its first
    /// dispatch; kept for replays.
    pub fn set_inbound_route(
        &self,
        slot_id: &str,
        dedup_key: &str,
        thread_id: &str,
        bot_key: &str,
    ) -> Result<(), String> {
        self.conn()
            .execute(
                "UPDATE sidecar_inbound_ledger SET thread_id = ?3, route_bot = ?4
                 WHERE slot_id = ?1 AND dedup_key = ?2 AND thread_id IS NULL",
                params![slot_id, dedup_key, thread_id, bot_key],
            )
            .map(|_| ())
            .map_err(err)
    }

    /// Moves a `Pending` row to its final state, drops its stored payload, and (in the same
    /// transaction) commits `cursor` as the slot's resume point when one is given.
    pub fn finish_inbound(
        &self,
        slot_id: &str,
        dedup_key: &str,
        outcome: InboundOutcome,
        thread_id: Option<&str>,
        cursor: Option<(&str, &str)>,
        now_ms: i64,
    ) -> Result<(), String> {
        let mut conn = self.conn();
        let tx = conn.transaction().map_err(err)?;
        tx.execute(
            "UPDATE sidecar_inbound_ledger SET state = ?3, payload = '', thread_id = COALESCE(?4, thread_id), updated_at_ms = ?5
             WHERE slot_id = ?1 AND dedup_key = ?2 AND state = 'Pending'",
            params![slot_id, dedup_key, outcome.as_str(), thread_id, now_ms],
        )
        .map_err(err)?;
        if let Some((id, endpoint)) = cursor {
            commit_cursor_in(&tx, slot_id, id, endpoint, now_ms)?;
        }
        tx.commit().map_err(err)
    }

    /// Commits `event_id` as the slot's resume point (a duplicate already final).
    pub fn commit_cursor(
        &self,
        slot_id: &str,
        event_id: &str,
        endpoint: &str,
        now_ms: i64,
    ) -> Result<(), String> {
        let conn = self.conn();
        commit_cursor_in(&conn, slot_id, event_id, endpoint, now_ms)
    }

    pub fn committed_cursor(&self, slot_id: &str) -> Result<Option<String>, String> {
        self.conn()
            .query_row(
                "SELECT committed_last_event_id FROM sidecar_cursor WHERE slot_id = ?1",
                params![slot_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(err)
    }

    /// `Pending` rows of a slot in arrival order, for replay before new stream traffic.
    pub fn pending_inbound(&self, slot_id: &str) -> Result<Vec<PendingInbound>, String> {
        let conn = self.conn();
        let mut stmt = conn
            .prepare(
                "SELECT dedup_key, event_id, event_type, payload, attempts, thread_id, route_bot FROM sidecar_inbound_ledger
                 WHERE slot_id = ?1 AND state = 'Pending' ORDER BY created_at_ms, rowid",
            )
            .map_err(err)?;
        let rows = stmt
            .query_map(params![slot_id], |r| pending_row(r, 0))
            .map_err(err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(err)
    }

    pub fn pending_inbound_count(&self, slot_id: &str) -> u64 {
        self.conn()
            .query_row(
                "SELECT COUNT(*) FROM sidecar_inbound_ledger WHERE slot_id = ?1 AND state = 'Pending'",
                params![slot_id],
                |r| r.get::<_, i64>(0),
            )
            .map_or(0, |n| u64::try_from(n).unwrap_or_default())
    }

    pub fn inbound_state(&self, slot_id: &str, dedup_key: &str) -> Result<Option<String>, String> {
        self.conn()
            .query_row(
                "SELECT state FROM sidecar_inbound_ledger WHERE slot_id = ?1 AND dedup_key = ?2",
                params![slot_id, dedup_key],
                |r| r.get(0),
            )
            .optional()
            .map_err(err)
    }

    /// Records the conversation behind a sidecar thread (first message), keeping its reply cursor.
    pub fn upsert_conversation(&self, c: &SidecarConversation) -> Result<(), String> {
        self.conn()
            .execute(
                "INSERT INTO sidecar_conversations (thread_id, slot_id, conversation_key, sender_id, conversation_id, notified_seq)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(thread_id) DO UPDATE SET sender_id = excluded.sender_id,
                 conversation_id = excluded.conversation_id",
                params![
                    c.thread_id,
                    c.slot_id,
                    c.conversation_key,
                    c.sender_id,
                    c.conversation_id,
                    to_i64(c.notified_seq)
                ],
            )
            .map(|_| ())
            .map_err(err)
    }

    pub fn conversation(&self, thread_id: &str) -> Result<Option<SidecarConversation>, String> {
        self.conn()
            .query_row(
                "SELECT thread_id, slot_id, conversation_key, sender_id, conversation_id, notified_seq
                 FROM sidecar_conversations WHERE thread_id = ?1",
                params![thread_id],
                |r| {
                    Ok(SidecarConversation {
                        thread_id: r.get(0)?,
                        slot_id: r.get(1)?,
                        conversation_key: r.get(2)?,
                        sender_id: r.get(3)?,
                        conversation_id: r.get(4)?,
                        notified_seq: u64::try_from(r.get::<_, i64>(5)?).unwrap_or_default(),
                    })
                },
            )
            .optional()
            .map_err(err)
    }

    /// Persist-before-send: writes every reply as `PendingSend` (`INSERT OR IGNORE` on the
    /// deterministic request id) and advances the conversation's reply cursor in one
    /// transaction, only while the conversation route still exists (`Ok(false)` otherwise).
    pub fn persist_pending_replies(
        &self,
        conv: &SidecarConversation,
        replies: &[NewOutbound],
        last_seq: u64,
        now_ms: i64,
    ) -> Result<bool, String> {
        let mut conn = self.conn();
        let tx = conn.transaction().map_err(err)?;
        // A read that started before an endpoint change finds its route gone: nothing of the
        // old endpoint is queued for the new one.
        let route_alive: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sidecar_conversations WHERE thread_id = ?1 AND slot_id = ?2)",
                params![conv.thread_id, conv.slot_id],
                |r| r.get(0),
            )
            .map_err(err)?;
        if !route_alive {
            return Ok(false);
        }
        for reply in replies {
            tx.execute(
                "INSERT OR IGNORE INTO sidecar_outbound_ledger
                 (request_id, slot_id, thread_id, reply_seq, recipient_id, conversation_id, text, state, attempts, created_at_ms, updated_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'PendingSend', 0, ?8, ?8)",
                params![
                    reply.request_id,
                    conv.slot_id,
                    conv.thread_id,
                    to_i64(reply.reply_seq),
                    conv.sender_id,
                    conv.conversation_id,
                    reply.text,
                    now_ms
                ],
            )
            .map_err(err)?;
        }
        tx.execute(
            "UPDATE sidecar_conversations SET notified_seq = MAX(notified_seq, ?2) WHERE thread_id = ?1",
            params![conv.thread_id, to_i64(last_seq)],
        )
        .map_err(err)?;
        tx.commit().map_err(err)?;
        Ok(true)
    }

    /// `PendingSend` rows of a slot, oldest first.
    pub fn pending_outbound(&self, slot_id: &str) -> Result<Vec<OutboundRow>, String> {
        let conn = self.conn();
        let mut stmt = conn
            .prepare(&format!(
                "SELECT {OUTBOUND_COLUMNS} FROM sidecar_outbound_ledger
                 WHERE slot_id = ?1 AND state = 'PendingSend' ORDER BY created_at_ms, reply_seq"
            ))
            .map_err(err)?;
        let rows = stmt
            .query_map(params![slot_id], outbound_row)
            .map_err(err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(err)
    }

    pub fn outbound(&self, request_id: &str) -> Result<Option<OutboundRow>, String> {
        self.conn()
            .query_row(
                &format!(
                    "SELECT {OUTBOUND_COLUMNS} FROM sidecar_outbound_ledger WHERE request_id = ?1"
                ),
                params![request_id],
                outbound_row,
            )
            .optional()
            .map_err(err)
    }

    /// Records the outcome of one send attempt of a `PendingSend` row.
    pub fn record_send_attempt(
        &self,
        request_id: &str,
        a: &SendAttempt,
        now_ms: i64,
    ) -> Result<(), String> {
        self.conn()
            .execute(
                "UPDATE sidecar_outbound_ledger SET state = ?2, failure_reason = ?3,
                 status_code = COALESCE(?4, status_code), external_message_id = COALESCE(?5, external_message_id),
                 attempts = attempts + 1, next_attempt_at_ms = ?6, updated_at_ms = ?7
                 WHERE request_id = ?1 AND state = 'PendingSend'",
                params![
                    request_id,
                    receipt_state_str(a.state),
                    a.failure.map(failure_str),
                    a.status_code.map(i64::from),
                    a.external_message_id,
                    a.next_attempt_at_ms,
                    now_ms
                ],
            )
            .map(|_| ())
            .map_err(err)
    }

    /// `delivery.confirmed`: upgrades this slot's receipt to `UpstreamConfirmed`. Only a
    /// `PendingSend` or `SidecarAccepted` row of the same slot moves; returns the row it found.
    pub fn confirm_outbound(
        &self,
        slot_id: &str,
        request_id: &str,
        external_message_id: Option<&str>,
        now_ms: i64,
    ) -> Result<Option<OutboundRow>, String> {
        let Some(row) = self.outbound(request_id)? else {
            return Ok(None);
        };
        if row.slot_id != slot_id {
            return Ok(None);
        }
        self.conn()
            .execute(
                "UPDATE sidecar_outbound_ledger SET state = 'UpstreamConfirmed',
                 external_message_id = COALESCE(?3, external_message_id), updated_at_ms = ?4
                 WHERE request_id = ?1 AND slot_id = ?2 AND state IN ('PendingSend', 'SidecarAccepted')",
                params![request_id, slot_id, external_message_id, now_ms],
            )
            .map_err(err)?;
        Ok(Some(row))
    }

    pub fn last_receipt(&self, slot_id: &str) -> Option<SidecarDeliveryReceipt> {
        self.conn()
            .query_row(
                "SELECT request_id, state, failure_reason, status_code, external_message_id, updated_at_ms
                 FROM sidecar_outbound_ledger WHERE slot_id = ?1 ORDER BY updated_at_ms DESC, rowid DESC LIMIT 1",
                params![slot_id],
                |r| {
                    Ok(SidecarDeliveryReceipt {
                        request_id: r.get(0)?,
                        state: parse_receipt_state(&r.get::<_, String>(1)?),
                        failure_reason: parse_failure(r.get(2)?),
                        status_code: r
                            .get::<_, Option<i64>>(3)?
                            .and_then(|c| u16::try_from(c).ok()),
                        external_message_id: r.get(4)?,
                        updated_at_ms: r.get(5)?,
                    })
                },
            )
            .optional()
            .ok()
            .flatten()
    }

    /// Binds the slot's state to its endpoint. The first start records it; a start on another
    /// endpoint drops everything of the old one in one transaction: its inbound ledger (dedup
    /// and unadmitted events), resume cursor and conversation routes, and fails its held replies
    /// as `Rejected`, so nothing of the old sidecar reaches the new one. Idempotent: a crash
    /// anywhere converges at the next start; a failure keeps the slot from starting.
    pub fn ensure_endpoint(
        &self,
        slot_id: &str,
        base_url: &str,
        now_ms: i64,
    ) -> Result<(), String> {
        let mut conn = self.conn();
        let tx = conn.transaction().map_err(err)?;
        let current: Option<String> = tx
            .query_row(
                "SELECT base_url FROM sidecar_endpoint WHERE slot_id = ?1",
                params![slot_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(err)?;
        if current.as_deref() == Some(base_url) {
            return Ok(());
        }
        if current.is_some() {
            for sql in [
                "DELETE FROM sidecar_inbound_ledger WHERE slot_id = ?1",
                "DELETE FROM sidecar_cursor WHERE slot_id = ?1",
                "DELETE FROM sidecar_conversations WHERE slot_id = ?1",
            ] {
                tx.execute(sql, params![slot_id]).map_err(err)?;
            }
            tx.execute(
                "UPDATE sidecar_outbound_ledger SET state = 'Failed', failure_reason = 'Rejected', updated_at_ms = ?2
                 WHERE slot_id = ?1 AND state = 'PendingSend'",
                params![slot_id, now_ms],
            )
            .map_err(err)?;
        }
        tx.execute(
            "INSERT INTO sidecar_endpoint (slot_id, base_url) VALUES (?1, ?2)
             ON CONFLICT(slot_id) DO UPDATE SET base_url = excluded.base_url",
            params![slot_id, base_url],
        )
        .map_err(err)?;
        tx.commit().map_err(err)
    }

    /// A removed slot: its inbound ledger, cursor, endpoint and conversations go, and replies
    /// still waiting to be sent fail as `Rejected` (a slot added again later starts clean).
    pub fn forget_slot(&self, slot_id: &str, now_ms: i64) -> Result<(), String> {
        let mut conn = self.conn();
        let tx = conn.transaction().map_err(err)?;
        tx.execute(
            "DELETE FROM sidecar_inbound_ledger WHERE slot_id = ?1",
            params![slot_id],
        )
        .map_err(err)?;
        tx.execute(
            "DELETE FROM sidecar_cursor WHERE slot_id = ?1",
            params![slot_id],
        )
        .map_err(err)?;
        tx.execute(
            "DELETE FROM sidecar_conversations WHERE slot_id = ?1",
            params![slot_id],
        )
        .map_err(err)?;
        tx.execute(
            "DELETE FROM sidecar_endpoint WHERE slot_id = ?1",
            params![slot_id],
        )
        .map_err(err)?;
        tx.execute(
            "UPDATE sidecar_outbound_ledger SET state = 'Failed', failure_reason = 'Rejected', updated_at_ms = ?2
             WHERE slot_id = ?1 AND state = 'PendingSend'",
            params![slot_id, now_ms],
        )
        .map_err(err)?;
        tx.commit().map_err(err)
    }
}

fn endpoint_is(conn: &Connection, slot_id: &str, endpoint: &str) -> Result<bool, String> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sidecar_endpoint WHERE slot_id = ?1 AND base_url = ?2)",
        params![slot_id, endpoint],
        |r| r.get(0),
    )
    .map_err(err)
}

/// Commits the resume point only while `endpoint` is the slot's recorded endpoint.
fn commit_cursor_in(
    conn: &Connection,
    slot_id: &str,
    event_id: &str,
    endpoint: &str,
    now_ms: i64,
) -> Result<(), String> {
    conn.execute(
        "INSERT INTO sidecar_cursor (slot_id, committed_last_event_id, updated_at_ms)
         SELECT ?1, ?2, ?3 WHERE EXISTS(SELECT 1 FROM sidecar_endpoint WHERE slot_id = ?1 AND base_url = ?4)
         ON CONFLICT(slot_id) DO UPDATE SET committed_last_event_id = excluded.committed_last_event_id,
         updated_at_ms = excluded.updated_at_ms",
        params![slot_id, event_id, now_ms, endpoint],
    )
    .map(|_| ())
    .map_err(err)
}

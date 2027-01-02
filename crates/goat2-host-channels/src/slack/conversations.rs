//! Slack conversations the host runs as bot threads: one per `teamId:channelId:rootTs` (a DM is one
//! conversation per DM channel), with the address replies go to and how far the host has read the
//! thread's log for replies to post.

use std::path::Path;
use std::sync::Mutex;

use goat2_contracts::{ReplyAddress, UserInputQuestion};
use rusqlite::{Connection, OptionalExtension, Row, params};

/// How long a request card's record is kept: a request open longer than this may get a second
/// card after a restart, a bound on the table rather than a promise.
pub const CARD_KEEP_MS: u64 = 30 * 24 * 60 * 60 * 1000;

/// One Slack conversation and the bot thread that answers it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlackConversation {
    pub connection_id: String,
    /// `teamId:channelId:rootTs`, or `teamId:channelId:dm` for a direct-message channel.
    pub conversation_key: String,
    pub thread_id: String,
    pub reply_address: ReplyAddress,
    /// Log sequence up to which the thread's notifications were turned into outbox rows.
    pub notified_seq: u64,
    pub created_at_ms: u64,
}

/// A Slack stream's progress, waiting for the `user.notified` line of the same run that repeats
/// its text: `text` is all the host has sent or is about to send, and its first `shown_len`
/// bytes are what Slack confirmed. Written before each send and after each confirmation, so after
/// any crash only the part past `shown_len` is uncertain: the outbox posts that part (it may
/// repeat one chunk) and never the part Slack confirmed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlackStreamedText {
    pub id: i64,
    pub thread_id: String,
    pub run_id: String,
    pub text: String,
    pub shown_len: usize,
    pub created_at_ms: u64,
}

impl SlackStreamedText {
    /// The text Slack confirmed (a char-boundary prefix of [Self::text]).
    pub fn shown(&self) -> &str {
        let mut end = self.shown_len.min(self.text.len());
        while !self.text.is_char_boundary(end) {
            end -= 1;
        }
        &self.text[..end]
    }
}

/// A request card Slack confirmed: where it is and what it shows (so settling it can clear its
/// buttons after a restart).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SlackPostedCard {
    pub channel_id: String,
    pub ts: String,
    pub text: String,
    pub question: Option<UserInputQuestion>,
    /// Authorized Slack approver user ID when an execution approval card was routed to DM.
    pub approver_user_id: Option<String>,
    /// Originating shared channel holding the minimal "Waiting for approver confirmation in DM" notice.
    pub notice_channel_id: Option<String>,
    /// Message timestamp of the minimal shared-channel notice (settled when the DM card resolves).
    pub notice_ts: Option<String>,
}

/// The answer of [SlackConversationStore::claim_card].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SlackCardClaim {
    /// No card was claimed for the request before: the caller posts it.
    Claimed,
    /// A card was claimed before (by this host before a restart, or a post whose outcome is
    /// unknown): never posted again. `posted` holds it once Slack confirmed it.
    Held {
        posted: Option<Box<SlackPostedCard>>,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum SlackConversationError {
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),
}

/// SQLite tables `slack_conversations`, `slack_streamed` and `slack_cards` beside the outbox and
/// dedup tables.
pub struct SlackConversationStore {
    conn: Mutex<Connection>,
}

impl SlackConversationStore {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, SlackConversationError> {
        let path = path.as_ref();
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        super::configure_sqlite_connection(&conn, true)?;
        init_schema(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    pub fn open_in_memory() -> Result<Self, SlackConversationError> {
        let conn = Connection::open_in_memory()?;
        init_schema(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// Records a new conversation, or returns the one already recorded under the same key (the
    /// first writer wins, so two deliveries of one message never make two threads).
    pub fn insert_or_get(
        &self,
        conversation: &SlackConversation,
    ) -> Result<SlackConversation, SlackConversationError> {
        let conn = self.lock();
        conn.execute(
            "INSERT OR IGNORE INTO slack_conversations (
                connection_id, conversation_key, thread_id, reply_address_json, notified_seq,
                created_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                conversation.connection_id,
                conversation.conversation_key,
                conversation.thread_id,
                serde_json::to_string(&conversation.reply_address)?,
                to_i64(conversation.notified_seq),
                to_i64(conversation.created_at_ms),
            ],
        )?;
        let stored = conn
            .query_row(
                &format!("{SELECT} WHERE connection_id = ?1 AND conversation_key = ?2"),
                params![conversation.connection_id, conversation.conversation_key],
                row_to_conversation,
            )
            .optional()?;
        match stored {
            Some(row) => Ok(row?),
            None => Err(SlackConversationError::Sqlite(
                rusqlite::Error::QueryReturnedNoRows,
            )),
        }
    }

    pub fn by_key(
        &self,
        connection_id: &str,
        conversation_key: &str,
    ) -> Result<Option<SlackConversation>, SlackConversationError> {
        let conn = self.lock();
        conn.query_row(
            &format!("{SELECT} WHERE connection_id = ?1 AND conversation_key = ?2"),
            params![connection_id, conversation_key],
            row_to_conversation,
        )
        .optional()?
        .transpose()
    }

    pub fn by_thread(
        &self,
        thread_id: &str,
    ) -> Result<Option<SlackConversation>, SlackConversationError> {
        let conn = self.lock();
        conn.query_row(
            &format!("{SELECT} WHERE thread_id = ?1"),
            params![thread_id],
            row_to_conversation,
        )
        .optional()?
        .transpose()
    }

    pub fn list(
        &self,
        connection_id: &str,
    ) -> Result<Vec<SlackConversation>, SlackConversationError> {
        let conn = self.lock();
        let mut stmt = conn.prepare(&format!(
            "{SELECT} WHERE connection_id = ?1 ORDER BY created_at_ms ASC"
        ))?;
        let rows = stmt.query_map(params![connection_id], row_to_conversation)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row??);
        }
        Ok(out)
    }

    /// Moves the read cursor forward; a lower value never moves it back.
    pub fn advance_notified_seq(
        &self,
        thread_id: &str,
        seq: u64,
    ) -> Result<(), SlackConversationError> {
        self.advance_notified_seq_consuming(thread_id, seq, &[])
    }

    /// [Self::advance_notified_seq] and, in the same transaction, drops the streamed texts the
    /// lines it passes repeated: a crash leaves both or neither.
    pub fn advance_notified_seq_consuming(
        &self,
        thread_id: &str,
        seq: u64,
        consumed: &[i64],
    ) -> Result<(), SlackConversationError> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        tx.execute(
            "UPDATE slack_conversations SET notified_seq = ?2
             WHERE thread_id = ?1 AND notified_seq < ?2",
            params![thread_id, to_i64(seq)],
        )?;
        for id in consumed {
            tx.execute(
                "DELETE FROM slack_streamed WHERE id = ?1 AND thread_id = ?2",
                params![id, thread_id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Starts a stream's record before its first send. Records older than `keep_ms` go first
    /// (a run's lines follow its stream within moments; an unmatched record only waits).
    /// Returns the record's id.
    pub fn begin_streamed(
        &self,
        thread_id: &str,
        run_id: &str,
        text: &str,
        shown_len: usize,
        now_ms: u64,
        keep_ms: u64,
    ) -> Result<i64, SlackConversationError> {
        let conn = self.lock();
        conn.execute(
            "DELETE FROM slack_streamed WHERE created_at_ms < ?1",
            params![to_i64(now_ms.saturating_sub(keep_ms))],
        )?;
        conn.execute(
            "INSERT INTO slack_streamed (thread_id, run_id, text, shown_len, created_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                thread_id,
                run_id,
                text,
                to_i64(shown_len as u64),
                to_i64(now_ms)
            ],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// A stream's progress: the text sent or about to be sent, and how much of it Slack confirmed.
    pub fn progress_streamed(
        &self,
        id: i64,
        text: &str,
        shown_len: usize,
    ) -> Result<(), SlackConversationError> {
        self.lock().execute(
            "UPDATE slack_streamed SET text = ?2, shown_len = ?3 WHERE id = ?1",
            params![id, text, to_i64(shown_len as u64)],
        )?;
        Ok(())
    }

    /// The thread's streamed texts not yet matched, oldest first.
    pub fn streamed(
        &self,
        thread_id: &str,
    ) -> Result<Vec<SlackStreamedText>, SlackConversationError> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id, thread_id, run_id, text, shown_len, created_at_ms FROM slack_streamed
             WHERE thread_id = ?1 ORDER BY id ASC",
        )?;
        let rows = stmt.query_map(params![thread_id], |row| {
            let shown: i64 = row.get(4)?;
            let created: i64 = row.get(5)?;
            Ok(SlackStreamedText {
                id: row.get(0)?,
                thread_id: row.get(1)?,
                run_id: row.get(2)?,
                text: row.get(3)?,
                shown_len: usize::try_from(shown.max(0)).unwrap_or(usize::MAX),
                created_at_ms: created.max(0) as u64,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Claims the card of an open request before it is posted, like the outbox claims a row
    /// before its send: a request that already has a record is never posted again. Records older
    /// than [CARD_KEEP_MS] go first.
    pub fn claim_card(
        &self,
        thread_id: &str,
        request_id: &str,
        now_ms: u64,
    ) -> Result<SlackCardClaim, SlackConversationError> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        tx.execute(
            "DELETE FROM slack_cards WHERE created_at_ms < ?1",
            params![to_i64(now_ms.saturating_sub(CARD_KEEP_MS))],
        )?;
        let held = tx
            .query_row(
                "SELECT channel_id, ts, text, question_json, approver_user_id, notice_channel_id, notice_ts
                 FROM slack_cards
                 WHERE thread_id = ?1 AND request_id = ?2",
                params![thread_id, request_id],
                |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, Option<String>>(2)?,
                        row.get::<_, Option<String>>(3)?,
                        row.get::<_, Option<String>>(4)?,
                        row.get::<_, Option<String>>(5)?,
                        row.get::<_, Option<String>>(6)?,
                    ))
                },
            )
            .optional()?;
        let claim = match held {
            Some((
                Some(channel_id),
                Some(ts),
                text,
                question,
                approver_user_id,
                notice_channel_id,
                notice_ts,
            )) => SlackCardClaim::Held {
                posted: Some(Box::new(SlackPostedCard {
                    channel_id,
                    ts,
                    text: text.unwrap_or_default(),
                    question: question.map(|q| serde_json::from_str(&q)).transpose()?,
                    approver_user_id,
                    notice_channel_id,
                    notice_ts,
                })),
            },
            Some(_) => SlackCardClaim::Held { posted: None },
            None => {
                tx.execute(
                    "INSERT INTO slack_cards (thread_id, request_id, created_at_ms)
                     VALUES (?1, ?2, ?3)",
                    params![thread_id, request_id, to_i64(now_ms)],
                )?;
                SlackCardClaim::Claimed
            }
        };
        tx.commit()?;
        Ok(claim)
    }

    /// Drops the thread's card records of requests no longer `open` (a scan's read of the fold)
    /// and returns the posted cards among them, so their buttons can be cleared.
    pub fn retain_cards(
        &self,
        thread_id: &str,
        open: &[String],
    ) -> Result<Vec<(String, SlackPostedCard)>, SlackConversationError> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let rows = {
            let mut stmt = tx.prepare(
                "SELECT request_id, channel_id, ts, text, question_json, approver_user_id, notice_channel_id, notice_ts
                 FROM slack_cards
                 WHERE thread_id = ?1",
            )?;
            let rows = stmt.query_map(params![thread_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, Option<String>>(6)?,
                    row.get::<_, Option<String>>(7)?,
                ))
            })?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        let mut posted = Vec::new();
        for (id, channel_id, ts, text, question, approver_user_id, notice_channel_id, notice_ts) in
            rows
        {
            if open.contains(&id) {
                continue;
            }
            tx.execute(
                "DELETE FROM slack_cards WHERE thread_id = ?1 AND request_id = ?2",
                params![thread_id, id],
            )?;
            if let (Some(channel_id), Some(ts)) = (channel_id, ts) {
                let question = question.and_then(|q| serde_json::from_str(&q).ok());
                let text = text.unwrap_or_default();
                let card = SlackPostedCard {
                    channel_id,
                    ts,
                    text,
                    question,
                    approver_user_id,
                    notice_channel_id,
                    notice_ts,
                };
                posted.push((id, card));
            }
        }
        tx.commit()?;
        Ok(posted)
    }

    /// Looks up a confirmed posted card and its owning `thread_id` by `request_id` (used to map
    /// DM approval clicks back to their originating shared-channel conversation across restarts).
    pub fn card_by_request_id(
        &self,
        request_id: &str,
    ) -> Result<Option<(String, SlackPostedCard)>, SlackConversationError> {
        let conn = self.lock();
        let row = conn
            .query_row(
                "SELECT thread_id, channel_id, ts, text, question_json, approver_user_id, notice_channel_id, notice_ts
                 FROM slack_cards
                 WHERE request_id = ?1 AND channel_id IS NOT NULL AND ts IS NOT NULL
                 LIMIT 1",
                params![request_id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, Option<String>>(3)?,
                        row.get::<_, Option<String>>(4)?,
                        row.get::<_, Option<String>>(5)?,
                        row.get::<_, Option<String>>(6)?,
                        row.get::<_, Option<String>>(7)?,
                    ))
                },
            )
            .optional()?;
        let Some((
            thread_id,
            channel_id,
            ts,
            text,
            question,
            approver_user_id,
            notice_channel_id,
            notice_ts,
        )) = row
        else {
            return Ok(None);
        };
        Ok(Some((
            thread_id,
            SlackPostedCard {
                channel_id,
                ts,
                text: text.unwrap_or_default(),
                question: question.map(|q| serde_json::from_str(&q)).transpose()?,
                approver_user_id,
                notice_channel_id,
                notice_ts,
            },
        )))
    }

    /// Records the card Slack confirmed for a claimed request.
    pub fn card_posted(
        &self,
        thread_id: &str,
        request_id: &str,
        card: &SlackPostedCard,
    ) -> Result<(), SlackConversationError> {
        let question = card
            .question
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        self.lock().execute(
            "UPDATE slack_cards
             SET channel_id = ?3, ts = ?4, text = ?5, question_json = ?6,
                 approver_user_id = ?7, notice_channel_id = ?8, notice_ts = ?9
             WHERE thread_id = ?1 AND request_id = ?2",
            params![
                thread_id,
                request_id,
                card.channel_id,
                card.ts,
                card.text,
                question,
                card.approver_user_id,
                card.notice_channel_id,
                card.notice_ts,
            ],
        )?;
        Ok(())
    }

    /// Drops the claim of a card whose post surely never reached Slack, so it is posted again.
    pub fn release_card(
        &self,
        thread_id: &str,
        request_id: &str,
    ) -> Result<(), SlackConversationError> {
        self.lock().execute(
            "DELETE FROM slack_cards WHERE thread_id = ?1 AND request_id = ?2",
            params![thread_id, request_id],
        )?;
        Ok(())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

const SELECT: &str = "SELECT connection_id, conversation_key, thread_id, reply_address_json,
        notified_seq, created_at_ms FROM slack_conversations";

fn init_schema(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS slack_conversations (
            connection_id TEXT NOT NULL,
            conversation_key TEXT NOT NULL,
            thread_id TEXT NOT NULL UNIQUE,
            reply_address_json TEXT NOT NULL,
            notified_seq INTEGER NOT NULL,
            created_at_ms INTEGER NOT NULL,
            PRIMARY KEY (connection_id, conversation_key)
        );
        CREATE TABLE IF NOT EXISTS slack_streamed (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            thread_id TEXT NOT NULL,
            run_id TEXT NOT NULL,
            text TEXT NOT NULL,
            shown_len INTEGER NOT NULL,
            created_at_ms INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS slack_streamed_by_thread ON slack_streamed (thread_id);
        CREATE TABLE IF NOT EXISTS slack_cards (
            thread_id TEXT NOT NULL,
            request_id TEXT NOT NULL,
            channel_id TEXT,
            ts TEXT,
            text TEXT,
            question_json TEXT,
            approver_user_id TEXT,
            notice_channel_id TEXT,
            notice_ts TEXT,
            created_at_ms INTEGER NOT NULL,
            PRIMARY KEY (thread_id, request_id)
        );",
    )?;
    for col in ["approver_user_id", "notice_channel_id", "notice_ts"] {
        let has_col: bool = conn
            .prepare("PRAGMA table_info(slack_cards)")?
            .query_map([], |row| row.get::<_, String>(1))?
            .filter_map(Result::ok)
            .any(|name| name == col);
        if !has_col {
            conn.execute(
                &format!("ALTER TABLE slack_cards ADD COLUMN {col} TEXT"),
                [],
            )?;
        }
    }
    Ok(())
}

type RowResult = Result<SlackConversation, SlackConversationError>;

fn row_to_conversation(row: &Row<'_>) -> rusqlite::Result<RowResult> {
    let reply_json: String = row.get(3)?;
    let notified: i64 = row.get(4)?;
    let created: i64 = row.get(5)?;
    let connection_id: String = row.get(0)?;
    let conversation_key: String = row.get(1)?;
    let thread_id: String = row.get(2)?;
    Ok(serde_json::from_str::<ReplyAddress>(&reply_json)
        .map_err(SlackConversationError::from)
        .map(|reply_address| SlackConversation {
            connection_id,
            conversation_key,
            thread_id,
            reply_address,
            notified_seq: notified.max(0) as u64,
            created_at_ms: created.max(0) as u64,
        }))
}

fn to_i64(value: u64) -> i64 {
    value.min(i64::MAX as u64) as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conversation(key: &str, thread: &str) -> SlackConversation {
        SlackConversation {
            connection_id: "slack-1".into(),
            conversation_key: key.into(),
            thread_id: thread.into(),
            reply_address: ReplyAddress {
                channel_id: "C0123456789".into(),
                thread_ts: Some("1700000000.000100".into()),
                team_id: Some("T0123".into()),
                reply_broadcast: false,
            },
            notified_seq: 0,
            created_at_ms: 1,
        }
    }

    #[test]
    fn first_writer_wins_and_the_cursor_only_moves_forward() {
        let store = SlackConversationStore::open_in_memory().unwrap();
        let first = store
            .insert_or_get(&conversation(
                "T0123:C0123456789:1700000000.000100",
                "thr_a",
            ))
            .unwrap();
        let second = store
            .insert_or_get(&conversation(
                "T0123:C0123456789:1700000000.000100",
                "thr_b",
            ))
            .unwrap();
        assert_eq!(first.thread_id, "thr_a");
        assert_eq!(
            second.thread_id, "thr_a",
            "a redelivery reuses the first thread"
        );

        store.advance_notified_seq("thr_a", 9).unwrap();
        store.advance_notified_seq("thr_a", 4).unwrap();
        assert_eq!(store.by_thread("thr_a").unwrap().unwrap().notified_seq, 9);
        assert_eq!(store.list("slack-1").unwrap().len(), 1);
        assert!(store.by_key("slack-1", "other").unwrap().is_none());
    }

    #[test]
    fn streamed_texts_survive_until_the_cursor_passes_their_line_and_age_out() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.sqlite");
        let store = SlackConversationStore::open(&path).unwrap();
        store
            .insert_or_get(&conversation("T0123:C0123456789:1.1", "thr_a"))
            .unwrap();
        store
            .begin_streamed("thr_a", "run_1", "All", 0, 1_000, 60_000)
            .unwrap();
        store
            .begin_streamed("thr_a", "run_2", "Other.", 6, 2_000, 60_000)
            .unwrap();
        drop(store);
        // A restart keeps them.
        let store = SlackConversationStore::open(&path).unwrap();
        let kept = store.streamed("thr_a").unwrap();
        assert_eq!(kept.len(), 2);
        assert_eq!(kept[0].run_id, "run_1");
        assert_eq!(kept[0].shown(), "");
        store.progress_streamed(kept[0].id, "All pass.", 3).unwrap();
        let kept = store.streamed("thr_a").unwrap();
        assert_eq!(
            (kept[0].text.as_str(), kept[0].shown()),
            ("All pass.", "All")
        );
        store
            .advance_notified_seq_consuming("thr_a", 7, &[kept[0].id])
            .unwrap();
        assert_eq!(store.by_thread("thr_a").unwrap().unwrap().notified_seq, 7);
        let left = store.streamed("thr_a").unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].text, "Other.");
        // Old records go when a new one comes.
        store
            .begin_streamed("thr_a", "run_3", "New.", 0, 100_000, 60_000)
            .unwrap();
        let left = store.streamed("thr_a").unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].run_id, "run_3");
    }

    #[test]
    fn a_claimed_card_is_held_across_a_restart_until_its_request_closes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.sqlite");
        let store = SlackConversationStore::open(&path).unwrap();
        let held = |store: &SlackConversationStore, request: &str, now: u64| {
            store.claim_card("thr_a", request, now).unwrap()
        };
        assert_eq!(held(&store, "req_posted", 1_000), SlackCardClaim::Claimed);
        let card = SlackPostedCard {
            channel_id: "C0123456789".into(),
            ts: "1700000000.000200".into(),
            text: "Restart the worker?".into(),
            ..Default::default()
        };
        store.card_posted("thr_a", "req_posted", &card).unwrap();
        // Outcome unknown: claimed, never confirmed.
        assert_eq!(held(&store, "req_unknown", 1_000), SlackCardClaim::Claimed);
        // Surely never sent: released, so it is claimed again.
        assert_eq!(held(&store, "req_unsent", 1_000), SlackCardClaim::Claimed);
        store.release_card("thr_a", "req_unsent").unwrap();
        drop(store);

        let store = SlackConversationStore::open(&path).unwrap();
        assert_eq!(
            held(&store, "req_posted", 2_000),
            SlackCardClaim::Held {
                posted: Some(Box::new(card))
            }
        );
        assert_eq!(
            held(&store, "req_unknown", 2_000),
            SlackCardClaim::Held { posted: None }
        );
        assert_eq!(held(&store, "req_unsent", 2_000), SlackCardClaim::Claimed);

        // A closed request's record goes with the scan that read it closed.
        store
            .retain_cards("thr_a", &["req_unknown".into(), "req_unsent".into()])
            .unwrap();
        assert_eq!(held(&store, "req_posted", 3_000), SlackCardClaim::Claimed);
        // Records past CARD_KEEP_MS go too.
        assert_eq!(
            held(&store, "req_unknown", 3_000 + CARD_KEEP_MS),
            SlackCardClaim::Claimed
        );
    }
}

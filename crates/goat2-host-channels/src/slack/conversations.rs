//! Slack conversations the host runs as bot threads: one per `teamId:channelId:rootTs` (a DM is one
//! conversation per DM channel), with the address replies go to and how far the host has read the
//! thread's log for replies to post.

use std::path::Path;
use std::sync::Mutex;

use goat2_contracts::ReplyAddress;
use rusqlite::{Connection, OptionalExtension, Row, params};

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

#[derive(Debug, thiserror::Error)]
pub enum SlackConversationError {
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),
}

/// SQLite table `slack_conversations` beside the outbox and dedup tables.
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
        self.lock().execute(
            "UPDATE slack_conversations SET notified_seq = ?2
             WHERE thread_id = ?1 AND notified_seq < ?2",
            params![thread_id, to_i64(seq)],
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
        );",
    )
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
}

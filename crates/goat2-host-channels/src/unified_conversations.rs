//! Which threads belong to a unified channel conversation, what of their log is a reply, and the
//! managed Slack conversations (thread, reply address, read cursor) kept in the Slack SQLite
//! database so a restart neither loses a conversation's replies nor reads it again from the start.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Mutex;

use goat2_contracts::{
    DISCORD_CONVERSATION_THREAD_PREFIX, DISCORD_UNLINKED_THREAD_PREFIX, LogLine, ReplyAddress,
    SIDECAR_CONVERSATION_THREAD_PREFIX, SLACK_CONVERSATION_THREAD_PREFIX,
    TELEGRAM_CONVERSATION_THREAD_PREFIX, TELEGRAM_UNLINKED_THREAD_PREFIX, ThreadCard, ThreadId,
    ThreadKind,
};
use rusqlite::{Connection, params};

pub fn is_unified_channel_thread(tid: &str) -> bool {
    tid.starts_with(DISCORD_CONVERSATION_THREAD_PREFIX)
        || tid.starts_with(DISCORD_UNLINKED_THREAD_PREFIX)
        || tid.starts_with(TELEGRAM_CONVERSATION_THREAD_PREFIX)
        || tid.starts_with(TELEGRAM_UNLINKED_THREAD_PREFIX)
        || tid.starts_with(SLACK_CONVERSATION_THREAD_PREFIX)
        || tid.starts_with("thr_slack_unlinked_")
        || tid.starts_with(SIDECAR_CONVERSATION_THREAD_PREFIX)
}

/// The channel conversation bot threads among `cards`: the threads whose replies an outbound
/// posts. The host wakes the outbound with them on a card change, and with every card after its
/// card feed lagged or reset.
pub fn unified_wake_ids<'a>(cards: impl IntoIterator<Item = &'a ThreadCard>) -> Vec<ThreadId> {
    cards
        .into_iter()
        .filter(|c| c.kind == ThreadKind::Bot && is_unified_channel_thread(c.id.as_str()))
        .map(|c| c.id.clone())
        .collect()
}

pub fn extract_reply_texts(lines: &[LogLine], after: u64) -> (Vec<(u64, String)>, u64) {
    let last = lines.last().map_or(after, |l| l.seq);
    let replies = crate::slack_attachments_extract::collect_slack_scan_items(lines)
        .replies
        .into_iter()
        .map(|(s, r)| (s, r.text))
        .collect();
    (replies, last)
}

/// One reply line of a channel thread with the run that wrote it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelReplyItem {
    pub seq: u64,
    pub run_id: Option<String>,
    pub text: String,
    /// The run's result, which may leave out what the run said before ([crate::slack_agent::already_shown]).
    pub is_result: bool,
}

/// Replies with their run ids, and the last seq read.
pub type ReplyItems = (Vec<ChannelReplyItem>, u64);

/// Like [read_replies], keeping each reply's run id.
pub async fn read_reply_items<E: std::fmt::Display + Send + 'static>(
    read: impl FnOnce() -> Result<Vec<LogLine>, E> + Send + 'static,
    after: u64,
) -> Result<ReplyItems, String> {
    let lines = tokio::task::spawn_blocking(read)
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
    Ok(extract_reply_items(&lines, after))
}

/// Like [extract_reply_texts], keeping each reply's run id.
pub fn extract_reply_items(lines: &[LogLine], after: u64) -> ReplyItems {
    let last = lines.last().map_or(after, |l| l.seq);
    let replies = crate::slack_attachments_extract::collect_slack_scan_items(lines)
        .replies
        .into_iter()
        .map(|(seq, r)| ChannelReplyItem {
            seq,
            run_id: r.run_id,
            text: r.text,
            is_result: r.is_result,
        })
        .collect();
    (replies, last)
}

/// Reads a thread's log after `after` off the async runtime (`read` is the host's blocking store
/// read) and returns its replies with the last seq read.
pub async fn read_replies<E: std::fmt::Display + Send + 'static>(
    read: impl FnOnce() -> Result<Vec<LogLine>, E> + Send + 'static,
    after: u64,
) -> Result<(Vec<(u64, String)>, u64), String> {
    let lines = tokio::task::spawn_blocking(read)
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
    Ok(extract_reply_texts(&lines, after))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ManagedSlackConv {
    pub(super) connection_id: String,
    pub(super) reply_address: ReplyAddress,
    pub(super) notified_seq: u64,
}

/// Managed Slack conversations by thread id: an in-memory map read on every card change, written
/// through to `slack_managed_conversations` in the Slack state database and loaded from it at
/// start. The table is apart from `slack_conversations`, which the self-hosted Slack runtime
/// scans and posts from: a managed thread found there would be posted twice.
pub(super) struct ManagedSlackConvs {
    map: Mutex<BTreeMap<String, ManagedSlackConv>>,
    db: Option<Mutex<Connection>>,
}

impl ManagedSlackConvs {
    /// Opens (or creates) the table in `<data_dir>/channels/slack/state.sqlite` and loads it. A
    /// database that cannot open is logged and the conversations live in memory only.
    pub(super) fn open(data_dir: &Path) -> Self {
        let path = data_dir.join("channels/slack/state.sqlite");
        let (db, map) = match open_db(&path) {
            Ok(pair) => pair,
            Err(err) => {
                tracing::error!(%err, "managed Slack conversations not persisted: state database did not open");
                (None, BTreeMap::new())
            }
        };
        Self {
            map: Mutex::new(map),
            db,
        }
    }

    pub(super) fn get(&self, tid: &str) -> Option<ManagedSlackConv> {
        self.lock().get(tid).cloned()
    }

    /// Whether a managed conversation of `connection_id` replies in this Slack channel thread.
    pub(super) fn tracks(&self, connection_id: &str, channel_id: &str, thread_ts: &str) -> bool {
        self.lock().values().any(|c| {
            c.connection_id == connection_id
                && c.reply_address.channel_id == channel_id
                && c.reply_address.thread_ts.as_deref() == Some(thread_ts)
        })
    }

    /// Records the conversation unless the thread already has one; true when it was new.
    pub(super) fn insert_new(&self, tid: &str, conv: ManagedSlackConv) -> bool {
        let mut map = self.lock();
        if map.contains_key(tid) {
            return false;
        }
        self.write(|c| upsert(c, tid, &conv));
        map.insert(tid.to_owned(), conv);
        true
    }

    pub(super) fn remove(&self, tid: &str) {
        let mut map = self.lock();
        self.write(|c| {
            c.execute(
                "DELETE FROM slack_managed_conversations WHERE thread_id = ?1",
                params![tid],
            )
        });
        map.remove(tid);
    }

    /// Whether cursors survive a restart. Streamed answers have no outbox row to stop a second post, so nothing is
    /// streamed without it.
    pub(super) fn durable(&self) -> bool {
        self.db.is_some()
    }

    /// Moves the thread's read cursor forward after its replies are in the outbox; a lower value
    /// never moves it back. Writes the whole row, so a conversation whose first write failed is
    /// stored by its first reply. The `consumed` stream records (what Slack already shows) go in
    /// the same transaction: without them the cursor alone keeps an answer from being posted
    /// again, so a failed write moves nothing. False then.
    pub(super) fn advance(&self, tid: &str, seq: u64, consumed: &[i64]) -> bool {
        let mut map = self.lock();
        let Some(conv) = map.get_mut(tid) else {
            return false;
        };
        if conv.notified_seq >= seq && consumed.is_empty() {
            return true;
        }
        let next = ManagedSlackConv {
            notified_seq: conv.notified_seq.max(seq),
            ..conv.clone()
        };
        let stored = self.write(|c| {
            let tx = c.unchecked_transaction()?;
            upsert(&tx, tid, &next)?;
            for id in consumed {
                tx.execute(
                    "DELETE FROM slack_streamed WHERE id = ?1 AND thread_id = ?2",
                    params![id, tid],
                )?;
            }
            tx.commit()?;
            Ok(1)
        });
        if stored || consumed.is_empty() {
            *conv = next;
        }
        stored
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, ManagedSlackConv>> {
        self.map.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Runs one write; a failure is logged (the outbox's idempotency keys keep a reply read
    /// again after a restart from being posted twice). True when it is stored, or nothing is.
    fn write(&self, f: impl FnOnce(&Connection) -> rusqlite::Result<usize>) -> bool {
        let Some(db) = &self.db else { return true };
        if let Err(err) = f(&db.lock().unwrap_or_else(|p| p.into_inner())) {
            tracing::warn!(%err, "managed Slack conversation not written");
            return false;
        }
        true
    }
}

fn upsert(c: &Connection, tid: &str, conv: &ManagedSlackConv) -> rusqlite::Result<usize> {
    c.execute(
        "INSERT INTO slack_managed_conversations
            (thread_id, connection_id, reply_address_json, notified_seq)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(thread_id) DO UPDATE SET
            notified_seq = MAX(notified_seq, excluded.notified_seq)",
        params![
            tid,
            conv.connection_id,
            serde_json::to_string(&conv.reply_address).unwrap_or_default(),
            to_i64(conv.notified_seq)
        ],
    )
}

type Loaded = (
    Option<Mutex<Connection>>,
    BTreeMap<String, ManagedSlackConv>,
);

fn open_db(path: &Path) -> Result<Loaded, Box<dyn std::error::Error>> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let conn = Connection::open(path)?;
    crate::slack::configure_sqlite_connection(&conn, true)?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS slack_managed_conversations (
            thread_id TEXT PRIMARY KEY,
            connection_id TEXT NOT NULL,
            reply_address_json TEXT NOT NULL,
            notified_seq INTEGER NOT NULL
        );",
    )?;
    let mut map = BTreeMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT thread_id, connection_id, reply_address_json, notified_seq
             FROM slack_managed_conversations",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
            ))
        })?;
        for row in rows {
            let (tid, connection_id, addr, seq) = row?;
            let Ok(reply_address) = serde_json::from_str(&addr) else {
                tracing::warn!(thread = %tid, "managed Slack conversation skipped: unreadable reply address");
                continue;
            };
            let notified_seq = u64::try_from(seq).unwrap_or(0);
            map.insert(
                tid,
                ManagedSlackConv {
                    connection_id,
                    reply_address,
                    notified_seq,
                },
            );
        }
    }
    Ok((Some(Mutex::new(conn)), map))
}

fn to_i64(v: u64) -> i64 {
    i64::try_from(v).unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conv(cid: &str, ts: &str) -> ManagedSlackConv {
        ManagedSlackConv {
            connection_id: cid.into(),
            reply_address: ReplyAddress {
                channel_id: "D0CSV10HYTA".into(),
                thread_ts: Some(ts.into()),
                team_id: None,
                reply_broadcast: false,
            },
            notified_seq: 0,
        }
    }

    #[test]
    fn managed_slack_conversations_and_cursors_survive_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b, gone) = ("thr_slack_a", "thr_slack_b", "thr_slack_gone");
        {
            let convs = ManagedSlackConvs::open(dir.path());
            assert!(convs.insert_new(a, conv("slack-T1", "1.1")));
            assert!(
                !convs.insert_new(a, conv("slack-T2", "9.9")),
                "first writer wins"
            );
            assert!(convs.insert_new(b, conv("slack-T1", "2.2")));
            assert!(convs.insert_new(gone, conv("slack-T1", "3.3")));
            convs.advance(a, 9, &[]);
            convs.advance(a, 4, &[]);
            convs.remove(gone);
        }
        let convs = ManagedSlackConvs::open(dir.path());
        let got = convs.get(a).expect("conversation a reloaded");
        assert_eq!(
            (got.connection_id.as_str(), got.notified_seq),
            ("slack-T1", 9)
        );
        assert_eq!(convs.get(b).unwrap().notified_seq, 0);
        assert!(
            convs.get(gone).is_none(),
            "a removed conversation stays removed"
        );
        assert!(convs.tracks("slack-T1", "D0CSV10HYTA", "2.2"));
        assert!(!convs.tracks("slack-T1", "D0CSV10HYTA", "3.3"));
    }

    /// A streamed answer has no outbox row: only the cursor keeps it from being posted, so it moves with the stream's
    /// record or not at all.
    #[test]
    fn a_cursor_that_cannot_be_stored_does_not_drop_the_stream_record() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("channels/slack/state.sqlite");
        let streams = crate::slack::conversations::SlackConversationStore::open(&path).unwrap();
        let tid = "thr_slack_s";
        let convs = ManagedSlackConvs::open(dir.path());
        assert!(convs.durable() && convs.insert_new(tid, conv("slack-T1", "1.1")));
        let record = streams
            .begin_streamed(tid, "run_1", "Done.", 5, 1_000, 60_000)
            .unwrap();
        let block = Connection::open(&path).unwrap();
        block
            .execute_batch(
                "CREATE TRIGGER full BEFORE UPDATE ON slack_managed_conversations
                 BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
            )
            .unwrap();
        assert!(!convs.advance(tid, 6, &[record]));
        assert_eq!(convs.get(tid).unwrap().notified_seq, 0);
        assert_eq!(streams.streamed(tid).unwrap().len(), 1);

        block.execute_batch("DROP TRIGGER full;").unwrap();
        assert!(convs.advance(tid, 6, &[record]));
        assert!(streams.streamed(tid).unwrap().is_empty());
        let restarted = ManagedSlackConvs::open(dir.path());
        assert_eq!(restarted.get(tid).unwrap().notified_seq, 6);
    }

    #[test]
    fn managed_rows_stay_out_of_the_self_hosted_slack_conversations() {
        let dir = tempfile::tempdir().unwrap();
        let byob = crate::slack::conversations::SlackConversationStore::open(
            dir.path().join("channels/slack/state.sqlite"),
        )
        .unwrap();
        let convs = ManagedSlackConvs::open(dir.path());
        assert!(convs.insert_new("thr_slack_m", conv("slack-T1", "1.1")));
        assert!(byob.by_thread("thr_slack_m").unwrap().is_none());
        assert!(byob.list("slack-T1").unwrap().is_empty());
    }
}

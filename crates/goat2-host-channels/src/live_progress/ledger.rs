//! Which progress messages are in a chat now, so one left by a crash or a disconnect is deleted later. Best effort: a
//! database that cannot open or write only costs that clean-up.

use std::path::Path;
use std::sync::Mutex;

use rusqlite::{Connection, params};

const KEEP_MS: u64 = 24 * 60 * 60 * 1000;

/// One message in one chat.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Posted {
    pub(crate) platform: &'static str,
    pub(crate) connection: String,
    /// The platform's address of the chat.
    pub(crate) channel: String,
    pub(crate) message: String,
}

#[derive(Default)]
pub(crate) struct Ledger {
    db: Option<Mutex<Connection>>,
}

impl Ledger {
    pub(crate) fn open(data_dir: &Path) -> Self {
        let open = || -> Result<Connection, Box<dyn std::error::Error>> {
            let dir = data_dir.join("channels");
            std::fs::create_dir_all(&dir)?;
            let db = Connection::open(dir.join("live_progress.sqlite"))?;
            db.busy_timeout(std::time::Duration::from_secs(5))?;
            db.execute_batch(
                "CREATE TABLE IF NOT EXISTS channel_live_messages (
                    platform TEXT NOT NULL,
                    connection_id TEXT NOT NULL,
                    channel TEXT NOT NULL,
                    message TEXT NOT NULL,
                    posted_at_ms INTEGER NOT NULL,
                    PRIMARY KEY (platform, connection_id, channel, message)
                );",
            )?;
            Ok(db)
        };
        match open() {
            Ok(db) => Self {
                db: Some(Mutex::new(db)),
            },
            Err(err) => {
                tracing::warn!(%err, "progress messages are not remembered across restarts");
                Self::default()
            }
        }
    }

    pub(crate) fn add(&self, row: &Posted, now_ms: u64) {
        self.write(|db| {
            db.execute(
                "INSERT OR REPLACE INTO channel_live_messages VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    row.platform,
                    row.connection,
                    row.channel,
                    row.message,
                    to_i64(now_ms)
                ],
            )
        });
    }

    /// False when the record may still be there.
    pub(crate) fn remove(&self, row: &Posted) -> bool {
        self.write(|db| {
            db.execute(
                "DELETE FROM channel_live_messages
                 WHERE platform = ?1 AND connection_id = ?2 AND channel = ?3 AND message = ?4",
                params![row.platform, row.connection, row.channel, row.message],
            )
        })
    }

    pub(crate) fn has(&self, row: &Posted) -> bool {
        self.db.as_ref().is_some_and(|db| {
            db.lock()
                .unwrap_or_else(|p| p.into_inner())
                .query_row(
                    "SELECT 1 FROM channel_live_messages
                     WHERE platform = ?1 AND connection_id = ?2 AND channel = ?3 AND message = ?4",
                    params![row.platform, row.connection, row.channel, row.message],
                    |_| Ok(()),
                )
                .is_ok()
        })
    }

    /// The messages of one connection, after dropping rows too old to be worth deleting.
    pub(crate) fn of(&self, platform: &'static str, connection: &str, now_ms: u64) -> Vec<Posted> {
        self.write(|db| {
            db.execute(
                "DELETE FROM channel_live_messages WHERE posted_at_ms < ?1",
                params![to_i64(now_ms.saturating_sub(KEEP_MS))],
            )
        });
        let Some(db) = &self.db else {
            return Vec::new();
        };
        let db = db.lock().unwrap_or_else(|p| p.into_inner());
        let read = || -> rusqlite::Result<Vec<Posted>> {
            db.prepare(
                "SELECT channel, message FROM channel_live_messages
                 WHERE platform = ?1 AND connection_id = ?2 ORDER BY posted_at_ms",
            )?
            .query_map(params![platform, connection], |row| {
                Ok(Posted {
                    platform,
                    connection: connection.to_owned(),
                    channel: row.get(0)?,
                    message: row.get(1)?,
                })
            })?
            .collect()
        };
        read().unwrap_or_default()
    }

    fn write(&self, work: impl FnOnce(&Connection) -> rusqlite::Result<usize>) -> bool {
        if let Some(db) = &self.db
            && let Err(err) = work(&db.lock().unwrap_or_else(|p| p.into_inner()))
        {
            tracing::debug!(%err, "progress message record not written");
            return false;
        }
        true
    }
}

fn to_i64(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

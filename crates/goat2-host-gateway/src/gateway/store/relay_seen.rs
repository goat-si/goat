//! What relays delivered, remembered for as long as one of them may still bring it again.
//!
//! A relay may hand a delivery over days after it received it ([RelayPassage::Kept]). Its signature is checked against
//! the time of arrival then, so the replay keys of a live delivery, which end with the signature's own time window, do
//! not stop a repeat. These rows do. They are written in the transaction that stores the delivery, and only a kept
//! delivery is checked against them. They do not count against the replay keys an endpoint may hold.

use rusqlite::{Connection, OptionalExtension, params};

use super::GatewayStoreError;

const HOUR_MS: u64 = 3_600_000;
/// How long after its arrival a relay may hand a delivery over.
pub(in crate::gateway) const MAX_KEPT_MS: u64 = 72 * HOUR_MS;
/// How far the clocks of a relay and this machine may be apart.
pub(in crate::gateway) const CLOCK_SKEW_MS: u64 = HOUR_MS / 12;
/// The longest replay window (one hour) and the skews come on top of the 72 hours.
const REMEMBER_MS: u64 = MAX_KEPT_MS + 2 * HOUR_MS;
/// Rows of one webhook. Past it the oldest go, the relays' ids last, and [Forgotten] refuses what they would have
/// stopped.
const MAX_ROWS: i64 = 50_000;

/// How a relay brought a delivery.
#[derive(Debug, Clone, Copy)]
pub(in crate::gateway) enum RelayPassage<'a> {
    /// While its sender waits.
    Live,
    /// Later. The id stays the same however often the relay sends it.
    Kept { id: &'a str, arrived_at_ms: u64 },
}

/// What to remember of one delivery a relay brought.
pub(in crate::gateway) struct RelaySeen<'a> {
    pub(in crate::gateway) passage: RelayPassage<'a>,
    /// Each key, and until which arrival another delivery with it is the same one.
    pub(in crate::gateway) keys: Vec<(String, u64)>,
    /// How long after its first arrival the signature's own time lets the same request arrive. None without such a time.
    pub(in crate::gateway) signed_window_ms: Option<u64>,
}

fn sql<T>(r: Result<T, rusqlite::Error>) -> Result<T, GatewayStoreError> {
    r.map_err(|_| GatewayStoreError::Sqlite)
}

fn ms(ms: u64) -> Result<i64, GatewayStoreError> {
    i64::try_from(ms).map_err(|_| GatewayStoreError::CorruptData("timestamp overflow"))
}

impl RelaySeen<'_> {
    /// Whether this Hub stored the delivery before.
    pub(super) fn is_repeat(
        &self,
        tx: &Connection,
        webhook: &str,
    ) -> Result<bool, GatewayStoreError> {
        let RelayPassage::Kept { id, arrived_at_ms } = self.passage else {
            return Ok(false);
        };
        let arrived = ms(arrived_at_ms)?;
        let mut same = sql(tx.prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM webhook_relay_seen \
             WHERE webhook_id = ?1 AND seen_key = ?2 AND same_until_ms > ?3)",
        ))?;
        let id = format!("relay:{id}");
        for key in std::iter::once(&id).chain(self.keys.iter().map(|(key, _)| key)) {
            if sql(same.query_row(params![webhook, key, arrived], |r| r.get(0)))? {
                return Ok(true);
            }
        }
        let forgotten = Forgotten::load(tx, webhook)?;
        let signed = match (forgotten.at, self.signed_window_ms) {
            (Some(at), Some(window)) => arrived <= at.saturating_add(ms(window)?),
            _ => false,
        };
        Ok(signed || forgotten.ids_at.is_some_and(|at| arrived <= at))
    }

    pub(super) fn record(
        &self,
        tx: &Connection,
        webhook: &str,
        now_ms: u64,
    ) -> Result<(), GatewayStoreError> {
        let (id, at_ms) = match self.passage {
            RelayPassage::Live => (None, now_ms),
            RelayPassage::Kept { id, arrived_at_ms } => (Some(id), arrived_at_ms),
        };
        let until = ms(now_ms.saturating_add(REMEMBER_MS))?;
        sql(tx.execute(
            "DELETE FROM webhook_relay_seen WHERE webhook_id = ?1 AND expires_at_ms <= ?2",
            params![webhook, ms(now_ms)?],
        ))?;
        for (key, same_until_ms) in &self.keys {
            put(tx, webhook, key, ms(at_ms)?, ms(*same_until_ms)?, until)?;
        }
        if let Some(id) = id {
            let key = format!("relay:{id}");
            put(tx, webhook, &key, ms(at_ms)?, i64::MAX, until)?;
        }
        trim(tx, webhook, MAX_ROWS)
    }
}

fn put(
    tx: &Connection,
    webhook: &str,
    key: &str,
    at: i64,
    same_until: i64,
    expires: i64,
) -> Result<(), GatewayStoreError> {
    sql(tx.execute(
        "INSERT OR REPLACE INTO webhook_relay_seen \
         (webhook_id, seen_key, at_ms, same_until_ms, expires_at_ms) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![webhook, key, at, same_until, expires],
    ))?;
    Ok(())
}

/// The latest arrivals among the rows that were dropped for space: a delivery from before them may have run.
#[derive(Clone, Copy, Default)]
struct Forgotten {
    /// Of signed content and senders' ids. Counts for signatures with a time.
    at: Option<i64>,
    /// Of relays' ids. Counts for every delivery.
    ids_at: Option<i64>,
}

impl Forgotten {
    fn load(tx: &Connection, webhook: &str) -> Result<Self, GatewayStoreError> {
        let row = sql(tx
            .query_row(
                "SELECT at_ms, ids_at_ms FROM webhook_relay_forgotten WHERE webhook_id = ?1",
                params![webhook],
                |r| {
                    Ok(Forgotten {
                        at: r.get(0)?,
                        ids_at: r.get(1)?,
                    })
                },
            )
            .optional())?;
        Ok(row.unwrap_or_default())
    }

    fn add(&mut self, key: &str, at: i64) {
        let which = if key.starts_with("relay:") {
            &mut self.ids_at
        } else {
            &mut self.at
        };
        *which = (*which).max(Some(at));
    }

    /// Adds to what the webhook has.
    fn save(self, tx: &Connection, webhook: &str) -> Result<(), GatewayStoreError> {
        let held = Self::load(tx, webhook)?;
        sql(tx.execute(
            "INSERT OR REPLACE INTO webhook_relay_forgotten (webhook_id, at_ms, ids_at_ms) VALUES (?1, ?2, ?3)",
            params![webhook, self.at.max(held.at), self.ids_at.max(held.ids_at)],
        ))?;
        Ok(())
    }
}

/// Drop the rows recorded first until keep are left.
fn trim(tx: &Connection, webhook: &str, keep: i64) -> Result<(), GatewayStoreError> {
    let rows: i64 = sql(tx.query_row(
        "SELECT count(*) FROM webhook_relay_seen WHERE webhook_id = ?1",
        params![webhook],
        |r| r.get(0),
    ))?;
    if rows <= keep {
        return Ok(());
    }
    let mut oldest = sql(tx.prepare(
        "DELETE FROM webhook_relay_seen WHERE webhook_id = ?1 AND seen_key IN ( \
            SELECT seen_key FROM webhook_relay_seen WHERE webhook_id = ?1 \
            ORDER BY seen_key GLOB 'relay:*', expires_at_ms, seen_key LIMIT ?2) RETURNING seen_key, at_ms",
    ))?;
    let dropped = sql(oldest.query_map(params![webhook, rows - keep], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
    }))?;
    let mut forgotten = Forgotten::default();
    for row in dropped {
        let (key, at) = sql(row)?;
        forgotten.add(&key, at);
    }
    forgotten.save(tx, webhook)
}

/// How the rows travel with a webhook that moves to another Hub: as replay keys with this start, which no other key has.
const MOVED: &str = "relay-seen:";
const MOVED_HORIZON: &str = "relay-forgotten:";

/// The unexpired rows as replay keys, at most room of them: the relays' ids, then the latest ones. Dropped ones count as
/// forgotten.
pub(in crate::gateway) fn to_replay_keys(
    tx: &Connection,
    webhook: &str,
    now_ms: u64,
    room: usize,
) -> Result<Vec<(String, u64)>, GatewayStoreError> {
    let mut stmt = sql(tx.prepare(
        "SELECT seen_key, at_ms, same_until_ms, expires_at_ms FROM webhook_relay_seen \
         WHERE webhook_id = ?1 AND expires_at_ms > ?2 \
         ORDER BY seen_key GLOB 'relay:*' DESC, expires_at_ms DESC, seen_key",
    ))?;
    let rows = sql(stmt.query_map(params![webhook, ms(now_ms)?], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, i64>(2)?,
            r.get::<_, i64>(3)?,
        ))
    }))?;
    let mut forgotten = Forgotten::load(tx, webhook)?;
    let mut out = Vec::new();
    for row in rows {
        let (key, at, same_until, expires) = sql(row)?;
        // One place stays free for the horizon.
        if out.len() + 1 >= room {
            forgotten.add(&key, at);
            continue;
        }
        let expires = u64::try_from(expires)
            .map_err(|_| GatewayStoreError::CorruptData("invalid timestamp"))?;
        out.push((format!("{MOVED}{at}:{same_until}:{key}"), expires));
    }
    if forgotten.at.or(forgotten.ids_at).is_some() {
        if room == 0 {
            return Err(GatewayStoreError::CorruptData(
                "too many replay keys to move this webhook now",
            ));
        }
        let expires = now_ms.saturating_add(REMEMBER_MS);
        let [at, ids_at] = [forgotten.at, forgotten.ids_at]
            .map(|at| at.map_or(String::new(), |at| at.to_string()));
        out.push((format!("{MOVED_HORIZON}{at}:{ids_at}"), expires));
    }
    Ok(out)
}

/// Take the rows [to_replay_keys] wrote back out of the replay keys of a webhook that moved here.
pub(in crate::gateway) fn from_replay_keys(
    tx: &Connection,
    webhook: &str,
) -> Result<(), GatewayStoreError> {
    let moved: Vec<(String, i64)> = {
        let mut stmt = sql(tx.prepare(
            "SELECT replay_key, expires_at_ms FROM webhook_replay_nonces WHERE webhook_id = ?1 \
             AND (replay_key GLOB 'relay-seen:*' OR replay_key GLOB 'relay-forgotten:*')",
        ))?;
        let rows = sql(stmt.query_map(params![webhook], |r| Ok((r.get(0)?, r.get(1)?))))?;
        sql(rows.collect())?
    };
    const INVALID: GatewayStoreError = GatewayStoreError::CorruptData("invalid moved replay key");
    for (moved, expires) in moved {
        if let Some(times) = moved.strip_prefix(MOVED_HORIZON) {
            let (at, ids_at) = times.split_once(':').ok_or(INVALID)?;
            let time = |at: &str| match at {
                "" => Ok(None),
                at => at.parse().map(Some).map_err(|_| INVALID),
            };
            let forgotten = Forgotten {
                at: time(at)?,
                ids_at: time(ids_at)?,
            };
            forgotten.save(tx, webhook)?;
        } else if let Some(row) = moved.strip_prefix(MOVED) {
            let mut parts = row.splitn(3, ':');
            let mut time = || parts.next().and_then(|p| p.parse().ok()).ok_or(INVALID);
            let (at, same_until) = (time()?, time()?);
            let key = parts.next().ok_or(INVALID)?;
            put(tx, webhook, key, at, same_until, expires)?;
        }
        sql(tx.execute(
            "DELETE FROM webhook_replay_nonces WHERE webhook_id = ?1 AND replay_key = ?2",
            params![webhook, moved],
        ))?;
    }
    Ok(())
}

//! What this Hub took, remembered for as long as a relay may still bring it again.
//!
//! A relay may hand a delivery over days after it received it ([Passage::Kept]). Its signature is checked against the
//! time of arrival then, so the replay keys, which end with the signature's own time window, do not stop a repeat. These
//! rows do. They are written for every proven delivery, whatever way it came, in the transaction that stores it. They do
//! not count against the replay keys an endpoint may hold.
//!
//! There is room for a limited number. What had to go leaves the time up to which something is missing ([Forgotten]),
//! and a kept delivery from before it is neither run nor called a duplicate: either could be wrong, and its sender has
//! a success ([GatewayStoreError::MayHaveRun]).

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

use super::GatewayStoreError;

const HOUR_MS: u64 = 3_600_000;
/// How long after its arrival a relay may hand a delivery over.
pub(in crate::gateway) const MAX_KEPT_MS: u64 = 72 * HOUR_MS;
/// How far the clocks of a relay and this machine may be apart.
pub(in crate::gateway) const CLOCK_SKEW_MS: u64 = HOUR_MS / 12;
/// How long a relay may still bring a repeat that arrived by now. The longest replay window (one hour) and the skews
/// come on top of the 72 hours.
const REMEMBER_MS: u64 = MAX_KEPT_MS + 2 * HOUR_MS;
/// Rows of one webhook. Past it the oldest go, the relays' ids last.
const MAX_ROWS: i64 = 50_000;

/// How a delivery came to this Hub.
#[derive(Debug, Clone, Copy)]
pub(in crate::gateway) enum Passage<'a> {
    /// While its sender waits, through a relay or straight to this Hub.
    Live,
    /// Later, from a relay. The id stays the same however often the relay sends it.
    Kept { id: &'a str, arrived_at_ms: u64 },
}

/// One name of a delivery: what was signed, or the id its sender gave it.
pub(in crate::gateway) struct SeenKey {
    pub(in crate::gateway) key: String,
    /// How long after the first arrival another one under this name is the same delivery.
    pub(in crate::gateway) window_ms: u64,
    /// The name includes a signed time, so it never stands for another delivery.
    pub(in crate::gateway) unique: bool,
}

/// What to remember of one delivery.
pub(in crate::gateway) struct Seen<'a> {
    pub(in crate::gateway) passage: Passage<'a>,
    pub(in crate::gateway) keys: Vec<SeenKey>,
}

fn sql<T>(r: Result<T, rusqlite::Error>) -> Result<T, GatewayStoreError> {
    r.map_err(|_| GatewayStoreError::Sqlite)
}

fn ms(ms: u64) -> Result<i64, GatewayStoreError> {
    i64::try_from(ms).map_err(|_| GatewayStoreError::CorruptData("timestamp overflow"))
}

impl Seen<'_> {
    fn arrived_at_ms(&self, now_ms: u64) -> u64 {
        match self.passage {
            Passage::Live => now_ms,
            Passage::Kept { arrived_at_ms, .. } => arrived_at_ms,
        }
    }

    pub(super) fn is_kept(&self) -> bool {
        matches!(self.passage, Passage::Kept { .. })
    }

    fn relay_key(&self) -> Option<String> {
        match self.passage {
            Passage::Live => None,
            Passage::Kept { id, .. } => Some(format!("{RELAY_ID}{id}")),
        }
    }

    /// Whether this Hub stored the delivery before. An error when it is a kept one and that is not certain. A live one
    /// never fails for that: its replay keys are complete for as long as its sender may repeat it. Those are given too.
    pub(super) fn is_repeat(
        &self,
        tx: &Connection,
        webhook: &str,
        replay_keys: &[(String, u64)],
        now_ms: u64,
    ) -> Result<bool, GatewayStoreError> {
        let arrived = ms(self.arrived_at_ms(now_ms))?;
        let relay_key = self.relay_key();
        let mut same = sql(tx.prepare_cached(
            "SELECT at_ms FROM webhook_relay_seen \
             WHERE webhook_id = ?1 AND seen_key = ?2 AND same_until_ms > ?3",
        ))?;
        let mut seen_at = |key: &str| {
            let at = same.query_row(params![webhook, key, arrived], |r| r.get::<_, i64>(0));
            sql(at.optional())
        };
        if let Some(key) = &relay_key
            && seen_at(key)?.is_some()
        {
            return Ok(true);
        }
        // A kept one is also looked up under the keys that depend on the secret. Those have rows only from before the
        // update (adopt_replay_keys), and stand for the same content.
        let content = self.keys.iter().find(|k| !k.key.starts_with(SENDER_ID));
        let by_secret = (replay_keys.iter())
            .filter(|(key, _)| relay_key.is_some() && self.keys.iter().all(|k| k.key != *key))
            .filter_map(|(key, _)| content.map(|content| (key, content)));
        let mut unknown = false;
        for (key, of) in self.keys.iter().map(|k| (&k.key, k)).chain(by_secret) {
            match seen_at(key)? {
                // The name came again for another delivery while this one waited. Whether this one ran before that is
                // not known: a name has one row.
                Some(at)
                    if relay_key.is_some()
                        && !of.unique
                        && at > arrived.saturating_add(ms(of.window_ms)?) =>
                {
                    unknown = true;
                }
                Some(_) => return Ok(true),
                None => {}
            }
        }
        if relay_key.is_none() {
            return Ok(false);
        }
        let forgotten = Forgotten::load(tx, webhook)?;
        unknown |= forgotten.relay_ids.is_some_and(|at| arrived <= at);
        for SeenKey { key, window_ms, .. } in &self.keys {
            let at = forgotten.of(key);
            let window = ms(*window_ms)?;
            unknown |= at.is_some_and(|at| arrived <= at.saturating_add(window));
        }
        if unknown {
            return Err(GatewayStoreError::MayHaveRun);
        }
        Ok(false)
    }

    pub(super) fn record(
        &self,
        tx: &Connection,
        webhook: &str,
        now_ms: u64,
    ) -> Result<(), GatewayStoreError> {
        let arrived_at_ms = self.arrived_at_ms(now_ms);
        let at = ms(arrived_at_ms)?;
        sql(tx.execute(
            "DELETE FROM webhook_relay_seen WHERE webhook_id = ?1 AND expires_at_ms <= ?2",
            params![webhook, ms(now_ms)?],
        ))?;
        for key in &self.keys {
            // A repeat may arrive at a relay as late as this, and wait there from then on.
            let until_ms = arrived_at_ms.saturating_add(key.window_ms);
            let same_until = if key.unique { i64::MAX } else { ms(until_ms)? };
            let expires = ms(until_ms.max(now_ms).saturating_add(REMEMBER_MS))?;
            put(tx, webhook, &key.key, at, same_until, expires)?;
        }
        if let Some(key) = self.relay_key() {
            let expires = ms(now_ms.saturating_add(REMEMBER_MS))?;
            put(tx, webhook, &key, at, i64::MAX, expires)?;
        }
        trim(tx, webhook, MAX_ROWS)
    }
}

/// What the keys start with that hold a relay's id and a sender's. The others hold signed content.
const RELAY_ID: &str = "relay:";
const SENDER_ID: &str = "id:";

/// The key of the id a sender gave its delivery, here and among the replay keys.
pub(in crate::gateway) fn sender_id_key(id: &str) -> String {
    format!("{SENDER_ID}{id}")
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

/// The latest arrivals among the rows that were dropped for space, for each kind of key. What such a row would have
/// stopped may have run.
#[derive(Clone, Copy, Default)]
struct Forgotten {
    content: Option<i64>,
    sender_ids: Option<i64>,
    relay_ids: Option<i64>,
}

impl Forgotten {
    fn load(tx: &Connection, webhook: &str) -> Result<Self, GatewayStoreError> {
        let row = sql(tx
            .query_row(
                "SELECT content_at_ms, sender_ids_at_ms, relay_ids_at_ms FROM webhook_relay_forgotten \
                 WHERE webhook_id = ?1",
                params![webhook],
                |r| {
                    Ok(Forgotten {
                        content: r.get(0)?,
                        sender_ids: r.get(1)?,
                        relay_ids: r.get(2)?,
                    })
                },
            )
            .optional())?;
        Ok(row.unwrap_or_default())
    }

    fn slot(&mut self, key: &str) -> &mut Option<i64> {
        if key.starts_with(RELAY_ID) {
            &mut self.relay_ids
        } else if key.starts_with(SENDER_ID) {
            &mut self.sender_ids
        } else {
            &mut self.content
        }
    }

    fn of(mut self, key: &str) -> Option<i64> {
        *self.slot(key)
    }

    fn add(&mut self, key: &str, at: i64) {
        let slot = self.slot(key);
        *slot = (*slot).max(Some(at));
    }

    fn is_empty(self) -> bool {
        self.content
            .or(self.sender_ids)
            .or(self.relay_ids)
            .is_none()
    }

    /// Adds to what the webhook has.
    fn save(self, tx: &Connection, webhook: &str) -> Result<(), GatewayStoreError> {
        let held = Self::load(tx, webhook)?;
        sql(tx.execute(
            "INSERT OR REPLACE INTO webhook_relay_forgotten \
             (webhook_id, content_at_ms, sender_ids_at_ms, relay_ids_at_ms) VALUES (?1, ?2, ?3, ?4)",
            params![
                webhook,
                self.content.max(held.content),
                self.sender_ids.max(held.sender_ids),
                self.relay_ids.max(held.relay_ids),
            ],
        ))?;
        Ok(())
    }
}

/// Drop rows until keep are left, first those that are over soonest.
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

/// Once, when this memory is new to a database: what ran until then is known only by its replay keys. A repeat of it may
/// arrive at a relay until such a key ends, and wait there from then on. When it arrived itself is not known. Its end
/// stands for that, so only a repeat from after it ran counts as certain.
pub(super) fn adopt_replay_keys(conn: &mut Connection) -> Result<(), GatewayStoreError> {
    let tx = sql(conn.transaction_with_behavior(TransactionBehavior::Immediate))?;
    let first = sql(tx.execute(
        "INSERT OR IGNORE INTO gateway_migration_state VALUES ('relay_seen_adopts_replay_keys')",
        [],
    ))?;
    if first == 0 {
        return Ok(());
    }
    sql(tx.execute(
        "INSERT OR IGNORE INTO webhook_relay_seen (webhook_id, seen_key, at_ms, same_until_ms, expires_at_ms) \
         SELECT webhook_id, replay_key, expires_at_ms, expires_at_ms, expires_at_ms + ?1 \
         FROM webhook_replay_nonces WHERE webhook_id IN (SELECT webhook_id FROM webhook_endpoints)",
        params![ms(REMEMBER_MS)?],
    ))?;
    sql(tx.commit())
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
    if !forgotten.is_empty() {
        if room == 0 {
            return Err(GatewayStoreError::CorruptData(
                "too many replay keys to move this webhook now",
            ));
        }
        let expires = now_ms.saturating_add(REMEMBER_MS);
        let times = [forgotten.content, forgotten.sender_ids, forgotten.relay_ids];
        let times = times.map(|at| at.map_or(String::new(), |at| at.to_string()));
        out.push((format!("{MOVED_HORIZON}{}", times.join(":")), expires));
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
            let times: Vec<Option<i64>> = times
                .split(':')
                .map(|at| match at {
                    "" => Ok(None),
                    at => at.parse().map(Some).map_err(|_| INVALID),
                })
                .collect::<Result<_, _>>()?;
            let [content, sender_ids, relay_ids] = times[..] else {
                return Err(INVALID);
            };
            let forgotten = Forgotten {
                content,
                sender_ids,
                relay_ids,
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

//! Shared live/frozen 30-minute rollup bucket storage, encoding, and `BucketTable` SQL.

use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension, Row, params};

use super::bucket_for_ts;
use crate::providers::usage_ledger::aggregate::{RollupBucketRow, event_cost, usd_to_pico};
use crate::providers::usage_ledger::ledger_db_query::{to_i64, to_u64};
use crate::providers::usage_ledger::pricing_catalog::PricingCatalog;
use crate::providers::usage_ledger::types::{UsageEvent, UsageProvider};

/// Identifies which 30-minute rollup bucket table to read or write.
///
/// Both tables share the exact same schema and 16-byte little-endian `i128` pico-dollar blobs,
/// but differ on empty-bucket writes: an empty [`Self::Live`] bucket deletes its row, whereas
/// an empty [`Self::Frozen`] bucket is a no-op (frozen history is never deleted by bucket upserts).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BucketTable {
    Live,
    Frozen,
}

macro_rules! bucket_sql {
    (cols) => {
        "first_seen_secs, first_seen_nanos, last_seen_secs, last_seen_nanos, \
         event_count, input_tokens, cache_read_tokens, cache_write_tokens, \
         output_tokens, reasoning_tokens, \
         estimated_cost_pico, reported_cost_pico, reported_event_count, \
         effective_cost_pico, priced_event_count, unpriced_event_count"
    };
    (load $table:literal) => {
        concat!(
            "SELECT ", bucket_sql!(cols), " FROM ", $table,
            " WHERE bucket_30m = ?1 AND provider = ?2 AND session_id = ?3 AND model = ?4"
        )
    };
    (upsert $table:literal) => {
        concat!(
            "INSERT INTO ", $table, " (bucket_30m, provider, session_id, model, ", bucket_sql!(cols),
            ") VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20) \
             ON CONFLICT(bucket_30m, provider, session_id, model) DO UPDATE SET \
                 first_seen_secs = excluded.first_seen_secs, first_seen_nanos = excluded.first_seen_nanos, \
                 last_seen_secs = excluded.last_seen_secs, last_seen_nanos = excluded.last_seen_nanos, \
                 event_count = excluded.event_count, input_tokens = excluded.input_tokens, \
                 cache_read_tokens = excluded.cache_read_tokens, cache_write_tokens = excluded.cache_write_tokens, \
                 output_tokens = excluded.output_tokens, reasoning_tokens = excluded.reasoning_tokens, \
                 estimated_cost_pico = excluded.estimated_cost_pico, reported_cost_pico = excluded.reported_cost_pico, \
                 reported_event_count = excluded.reported_event_count, effective_cost_pico = excluded.effective_cost_pico, \
                 priced_event_count = excluded.priced_event_count, unpriced_event_count = excluded.unpriced_event_count"
        )
    };
    (select_all $table:literal) => {
        concat!("SELECT bucket_30m, provider, session_id, model, ", bucket_sql!(cols), " FROM ", $table, " ORDER BY bucket_30m")
    };
    (select_from $table:literal) => {
        concat!("SELECT bucket_30m, provider, session_id, model, ", bucket_sql!(cols), " FROM ", $table, " WHERE bucket_30m >= ?1 ORDER BY bucket_30m")
    };
}

impl BucketTable {
    pub(super) const fn table_name(self) -> &'static str {
        match self {
            Self::Live => "rollup_session_buckets",
            Self::Frozen => "rollup_frozen_buckets",
        }
    }

    pub(super) const fn load_sql(self) -> &'static str {
        match self {
            Self::Live => bucket_sql!(load "rollup_session_buckets"),
            Self::Frozen => bucket_sql!(load "rollup_frozen_buckets"),
        }
    }

    pub(super) const fn upsert_sql(self) -> &'static str {
        match self {
            Self::Live => bucket_sql!(upsert "rollup_session_buckets"),
            Self::Frozen => bucket_sql!(upsert "rollup_frozen_buckets"),
        }
    }

    pub(super) const fn select_all_sql(self) -> &'static str {
        match self {
            Self::Live => bucket_sql!(select_all "rollup_session_buckets"),
            Self::Frozen => bucket_sql!(select_all "rollup_frozen_buckets"),
        }
    }

    pub(super) const fn select_from_bucket_sql(self) -> &'static str {
        match self {
            Self::Live => bucket_sql!(select_from "rollup_session_buckets"),
            Self::Frozen => bucket_sql!(select_from "rollup_frozen_buckets"),
        }
    }
}

/// Compile-time SQL queries against `rollup_resolved_keys` matching
/// [`crate::providers::usage_ledger::ledger_db_query::read_event`] (with `NULL` for
/// `credential_header_id`), avoiding per-call `format!` allocations.
macro_rules! resolved_key_select_sql {
    ($where_clause:literal) => {
        concat!(
            "SELECT provider, model, session_id, dedup_key, ts_secs, ts_nanos, \
             input_tokens, cache_read_tokens, cache_write_tokens, cache_write_5m_tokens, \
             cache_write_1h_tokens, output_tokens, reasoning_tokens, reported_cost_usd, NULL \
             FROM rollup_resolved_keys ",
            $where_clause
        )
    };
}

pub(super) const SELECT_RESOLVED_KEY_BY_PROVIDER_AND_KEY: &str =
    resolved_key_select_sql!("WHERE provider = ?1 AND dedup_key = ?2");

pub(super) const SELECT_RESOLVED_KEYS_BY_BUCKET: &str =
    resolved_key_select_sql!("WHERE bucket_30m = ?1");

pub(super) const SELECT_RESOLVED_KEYS_BY_BUCKET_KEY: &str = resolved_key_select_sql!(
    "WHERE bucket_30m = ?1 AND provider = ?2 AND session_id = ?3 AND model = ?4"
);

fn encode_i128(v: i128) -> [u8; 16] {
    v.to_le_bytes()
}

fn decode_i128(row: &Row<'_>, col: usize) -> rusqlite::Result<i128> {
    let bytes = row.get_ref(col)?.as_blob()?;
    let arr: [u8; 16] = bytes.try_into().map_err(|_| {
        rusqlite::Error::FromSqlConversionFailure(
            col,
            rusqlite::types::Type::Blob,
            "invalid 16-byte i128 pico-dollar blob".into(),
        )
    })?;
    Ok(i128::from_le_bytes(arr))
}

fn decode_ts(
    secs: Option<i64>,
    nanos: Option<i64>,
    col: usize,
) -> rusqlite::Result<Option<DateTime<Utc>>> {
    match secs {
        None => Ok(None),
        Some(secs) => {
            let nanos = u32::try_from(nanos.unwrap_or(0)).map_err(|_| {
                rusqlite::Error::FromSqlConversionFailure(
                    col,
                    rusqlite::types::Type::Integer,
                    "invalid rollup timestamp nanos".into(),
                )
            })?;
            DateTime::from_timestamp(secs, nanos)
                .map(Some)
                .ok_or_else(|| {
                    rusqlite::Error::FromSqlConversionFailure(
                        col,
                        rusqlite::types::Type::Integer,
                        "invalid rollup timestamp secs".into(),
                    )
                })
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct StoredBucket {
    pub(super) first_seen: Option<DateTime<Utc>>,
    pub(super) last_seen: Option<DateTime<Utc>>,
    pub(super) event_count: u64,
    pub(super) input_tokens: u64,
    pub(super) cache_read_tokens: u64,
    pub(super) cache_write_tokens: u64,
    pub(super) output_tokens: u64,
    pub(super) reasoning_tokens: u64,
    pub(super) estimated_cost_pico: i128,
    pub(super) reported_cost_pico: i128,
    pub(super) reported_event_count: u64,
    pub(super) effective_cost_pico: i128,
    pub(super) priced_event_count: u64,
    pub(super) unpriced_event_count: u64,
}

impl StoredBucket {
    pub(super) fn add_event(&mut self, ev: &UsageEvent, catalog: &PricingCatalog) {
        let cost = event_cost(ev, Some(catalog));
        if let Some(ts) = ev.timestamp {
            self.first_seen = Some(match self.first_seen {
                Some(prev) => prev.min(ts),
                None => ts,
            });
            self.last_seen = Some(match self.last_seen {
                Some(prev) => prev.max(ts),
                None => ts,
            });
        }
        self.event_count = self.event_count.saturating_add(1);
        self.input_tokens = self.input_tokens.saturating_add(ev.tokens.input_tokens);
        self.cache_read_tokens = self
            .cache_read_tokens
            .saturating_add(ev.tokens.cache_read_tokens);
        self.cache_write_tokens = self
            .cache_write_tokens
            .saturating_add(ev.tokens.cache_write_tokens);
        self.output_tokens = self.output_tokens.saturating_add(ev.tokens.output_tokens);
        self.reasoning_tokens = self
            .reasoning_tokens
            .saturating_add(ev.tokens.reasoning_tokens);
        if let Some(est) = cost.estimated_usd {
            self.estimated_cost_pico = self.estimated_cost_pico.saturating_add(usd_to_pico(est));
        }
        if let Some(rep) = cost.reported_usd {
            self.reported_cost_pico = self.reported_cost_pico.saturating_add(usd_to_pico(rep));
            self.reported_event_count = self.reported_event_count.saturating_add(1);
        }
        if let Some(eff) = cost.effective_usd {
            self.effective_cost_pico = self.effective_cost_pico.saturating_add(usd_to_pico(eff));
            self.priced_event_count = self.priced_event_count.saturating_add(1);
        } else {
            self.unpriced_event_count = self.unpriced_event_count.saturating_add(1);
        }
    }

    /// Subtracts `ev` from this bucket. Returns `true` if the bucket must be recomputed from
    /// source rows (because a token counter was saturated at `u64::MAX` or `ev.timestamp` sat on
    /// `first_seen`/`last_seen`).
    pub(super) fn sub_event(&mut self, ev: &UsageEvent, catalog: &PricingCatalog) -> bool {
        let saturated = self.input_tokens == u64::MAX
            || self.cache_read_tokens == u64::MAX
            || self.cache_write_tokens == u64::MAX
            || self.output_tokens == u64::MAX
            || self.reasoning_tokens == u64::MAX;
        let bound_hit = ev
            .timestamp
            .is_some_and(|ts| self.first_seen == Some(ts) || self.last_seen == Some(ts));

        let cost = event_cost(ev, Some(catalog));
        self.event_count = self.event_count.saturating_sub(1);
        self.input_tokens = self.input_tokens.saturating_sub(ev.tokens.input_tokens);
        self.cache_read_tokens = self
            .cache_read_tokens
            .saturating_sub(ev.tokens.cache_read_tokens);
        self.cache_write_tokens = self
            .cache_write_tokens
            .saturating_sub(ev.tokens.cache_write_tokens);
        self.output_tokens = self.output_tokens.saturating_sub(ev.tokens.output_tokens);
        self.reasoning_tokens = self
            .reasoning_tokens
            .saturating_sub(ev.tokens.reasoning_tokens);
        if let Some(est) = cost.estimated_usd {
            self.estimated_cost_pico = self.estimated_cost_pico.saturating_sub(usd_to_pico(est));
        }
        if let Some(rep) = cost.reported_usd {
            self.reported_cost_pico = self.reported_cost_pico.saturating_sub(usd_to_pico(rep));
            self.reported_event_count = self.reported_event_count.saturating_sub(1);
        }
        if let Some(eff) = cost.effective_usd {
            self.effective_cost_pico = self.effective_cost_pico.saturating_sub(usd_to_pico(eff));
            self.priced_event_count = self.priced_event_count.saturating_sub(1);
        } else {
            self.unpriced_event_count = self.unpriced_event_count.saturating_sub(1);
        }
        if self.event_count == 0 {
            *self = Self::default();
            return false;
        }
        saturated || bound_hit
    }

    pub(super) fn merge_from(&mut self, other: &Self) {
        if other.event_count == 0 {
            return;
        }
        if let Some(ts) = other.first_seen {
            self.first_seen = Some(match self.first_seen {
                Some(prev) => prev.min(ts),
                None => ts,
            });
        }
        if let Some(ts) = other.last_seen {
            self.last_seen = Some(match self.last_seen {
                Some(prev) => prev.max(ts),
                None => ts,
            });
        }
        self.event_count = self.event_count.saturating_add(other.event_count);
        self.input_tokens = self.input_tokens.saturating_add(other.input_tokens);
        self.cache_read_tokens = self
            .cache_read_tokens
            .saturating_add(other.cache_read_tokens);
        self.cache_write_tokens = self
            .cache_write_tokens
            .saturating_add(other.cache_write_tokens);
        self.output_tokens = self.output_tokens.saturating_add(other.output_tokens);
        self.reasoning_tokens = self.reasoning_tokens.saturating_add(other.reasoning_tokens);
        self.estimated_cost_pico = self
            .estimated_cost_pico
            .saturating_add(other.estimated_cost_pico);
        self.reported_cost_pico = self
            .reported_cost_pico
            .saturating_add(other.reported_cost_pico);
        self.reported_event_count = self
            .reported_event_count
            .saturating_add(other.reported_event_count);
        self.effective_cost_pico = self
            .effective_cost_pico
            .saturating_add(other.effective_cost_pico);
        self.priced_event_count = self
            .priced_event_count
            .saturating_add(other.priced_event_count);
        self.unpriced_event_count = self
            .unpriced_event_count
            .saturating_add(other.unpriced_event_count);
    }
}

pub(super) type BucketKey = (i64, UsageProvider, String, String);

pub(super) fn upsert_resolved_key(conn: &Connection, ev: &UsageEvent) -> rusqlite::Result<()> {
    let Some(dedup_key) = ev.dedup_key.as_deref() else {
        return Ok(());
    };
    let t = &ev.tokens;
    conn.prepare_cached(
        "INSERT INTO rollup_resolved_keys (
             provider, dedup_key, bucket_30m, model, session_id, ts_secs, ts_nanos,
             input_tokens, cache_read_tokens, cache_write_tokens, cache_write_5m_tokens,
             cache_write_1h_tokens, output_tokens, reasoning_tokens, reported_cost_usd
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
         ON CONFLICT(provider, dedup_key) DO UPDATE SET
             bucket_30m = excluded.bucket_30m,
             model = excluded.model,
             session_id = excluded.session_id,
             ts_secs = excluded.ts_secs,
             ts_nanos = excluded.ts_nanos,
             input_tokens = excluded.input_tokens,
             cache_read_tokens = excluded.cache_read_tokens,
             cache_write_tokens = excluded.cache_write_tokens,
             cache_write_5m_tokens = excluded.cache_write_5m_tokens,
             cache_write_1h_tokens = excluded.cache_write_1h_tokens,
             output_tokens = excluded.output_tokens,
             reasoning_tokens = excluded.reasoning_tokens,
             reported_cost_usd = excluded.reported_cost_usd",
    )?
    .execute(params![
        ev.provider.as_str(),
        dedup_key,
        bucket_for_ts(ev.timestamp),
        ev.model,
        ev.session_id,
        ev.timestamp.map(|ts| ts.timestamp()),
        ev.timestamp
            .map(|ts| i64::from(ts.timestamp_subsec_nanos())),
        to_i64(t.input_tokens),
        to_i64(t.cache_read_tokens),
        to_i64(t.cache_write_tokens),
        t.cache_write_5m_tokens.map(to_i64),
        t.cache_write_1h_tokens.map(to_i64),
        to_i64(t.output_tokens),
        to_i64(t.reasoning_tokens),
        ev.reported_cost_usd,
    ])?;
    Ok(())
}

/// Writes `acc` into `table` at `key`.
///
/// When `acc.event_count == 0`, [`BucketTable::Live`] deletes any existing row while
/// [`BucketTable::Frozen`] intentionally does nothing.
pub(super) fn upsert_bucket_row(
    conn: &Connection,
    table: BucketTable,
    key: &BucketKey,
    acc: &StoredBucket,
) -> rusqlite::Result<()> {
    let (bucket_30m, provider, session_id, model) = key;
    if acc.event_count == 0 {
        match table {
            BucketTable::Live => {
                conn.prepare_cached(
                    "DELETE FROM rollup_session_buckets \
                     WHERE bucket_30m = ?1 AND provider = ?2 AND session_id = ?3 AND model = ?4",
                )?
                .execute(params![
                    bucket_30m,
                    provider.as_str(),
                    session_id,
                    model
                ])?;
            }
            BucketTable::Frozen => {}
        }
        return Ok(());
    }
    conn.prepare_cached(table.upsert_sql())?.execute(params![
        bucket_30m,
        provider.as_str(),
        session_id,
        model,
        acc.first_seen.map(|ts| ts.timestamp()),
        acc.first_seen
            .map(|ts| i64::from(ts.timestamp_subsec_nanos())),
        acc.last_seen.map(|ts| ts.timestamp()),
        acc.last_seen
            .map(|ts| i64::from(ts.timestamp_subsec_nanos())),
        to_i64(acc.event_count),
        to_i64(acc.input_tokens),
        to_i64(acc.cache_read_tokens),
        to_i64(acc.cache_write_tokens),
        to_i64(acc.output_tokens),
        to_i64(acc.reasoning_tokens),
        encode_i128(acc.estimated_cost_pico).as_slice(),
        encode_i128(acc.reported_cost_pico).as_slice(),
        to_i64(acc.reported_event_count),
        encode_i128(acc.effective_cost_pico).as_slice(),
        to_i64(acc.priced_event_count),
        to_i64(acc.unpriced_event_count),
    ])?;
    Ok(())
}

/// Loads one stored rollup bucket from `table`.
pub(super) fn load_bucket(
    conn: &Connection,
    table: BucketTable,
    key: &BucketKey,
) -> rusqlite::Result<Option<StoredBucket>> {
    let (bucket_30m, provider, session_id, model) = key;
    let mut stmt = conn.prepare_cached(table.load_sql())?;
    stmt.query_row(
        params![bucket_30m, provider.as_str(), session_id, model],
        |row| {
            Ok(StoredBucket {
                first_seen: decode_ts(row.get(0)?, row.get(1)?, 0)?,
                last_seen: decode_ts(row.get(2)?, row.get(3)?, 2)?,
                event_count: to_u64(row.get(4)?),
                input_tokens: to_u64(row.get(5)?),
                cache_read_tokens: to_u64(row.get(6)?),
                cache_write_tokens: to_u64(row.get(7)?),
                output_tokens: to_u64(row.get(8)?),
                reasoning_tokens: to_u64(row.get(9)?),
                estimated_cost_pico: decode_i128(row, 10)?,
                reported_cost_pico: decode_i128(row, 11)?,
                reported_event_count: to_u64(row.get(12)?),
                effective_cost_pico: decode_i128(row, 13)?,
                priced_event_count: to_u64(row.get(14)?),
                unpriced_event_count: to_u64(row.get(15)?),
            })
        },
    )
    .optional()
}

pub(super) fn read_rollup_row(
    row: &Row<'_>,
    table: BucketTable,
) -> rusqlite::Result<RollupBucketRow> {
    let provider_str: String = row.get(1)?;
    let provider = UsageProvider::from_stored(&provider_str).ok_or_else(|| {
        rusqlite::Error::FromSqlConversionFailure(
            1,
            rusqlite::types::Type::Text,
            format!("invalid provider in {}", table.table_name()).into(),
        )
    })?;
    let reported_count = to_u64(row.get(16)?);
    let reported_pico = decode_i128(row, 15)?;
    Ok(RollupBucketRow {
        bucket_30m: row.get(0)?,
        provider,
        session_id: row.get(2)?,
        model: row.get(3)?,
        first_seen: decode_ts(row.get(4)?, row.get(5)?, 4)?,
        last_seen: decode_ts(row.get(6)?, row.get(7)?, 6)?,
        event_count: to_u64(row.get(8)?),
        input_tokens: to_u64(row.get(9)?),
        cache_read_tokens: to_u64(row.get(10)?),
        cache_write_tokens: to_u64(row.get(11)?),
        output_tokens: to_u64(row.get(12)?),
        reasoning_tokens: to_u64(row.get(13)?),
        estimated_cost_pico: decode_i128(row, 14)?,
        reported_cost_pico: (reported_count > 0).then_some(reported_pico),
        effective_cost_pico: decode_i128(row, 17)?,
        priced_event_count: to_u64(row.get(18)?),
        unpriced_event_count: to_u64(row.get(19)?),
    })
}

#[cfg(test)]
mod tests {
    use chrono::DateTime;
    use rusqlite::Connection;

    use super::{BucketKey, BucketTable, StoredBucket, load_bucket, upsert_bucket_row};
    use crate::providers::usage_ledger::ledger_db_rollup::SCHEMA_V2;
    use crate::providers::usage_ledger::types::UsageProvider;

    fn test_conn() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE events (
                cursor_id INTEGER NOT NULL,
                seq INTEGER NOT NULL,
                provider TEXT NOT NULL,
                ts_secs INTEGER,
                PRIMARY KEY (cursor_id, seq)
            ); ",
        )
        .unwrap();
        conn.execute_batch(SCHEMA_V2).unwrap();
        conn
    }

    fn sample_bucket() -> StoredBucket {
        StoredBucket {
            first_seen: DateTime::from_timestamp(1_700_000_000, 123_456_789),
            last_seen: DateTime::from_timestamp(1_700_000_500, 987_654_321),
            event_count: 3,
            input_tokens: 1_000,
            cache_read_tokens: 2_000,
            cache_write_tokens: 300,
            output_tokens: 400,
            reasoning_tokens: 50,
            estimated_cost_pico: 12_345_678_901_234,
            reported_cost_pico: -987_654_321_012,
            reported_event_count: 2,
            effective_cost_pico: 99_999_999_999_999,
            priced_event_count: 3,
            unpriced_event_count: 0,
        }
    }

    #[test]
    fn empty_live_bucket_deletes_row_while_empty_frozen_bucket_does_nothing() {
        let conn = test_conn();
        let key: BucketKey = (
            944_444,
            UsageProvider::Claude,
            "sess-1".to_owned(),
            "claude-opus-4-6".to_owned(),
        );
        let filled = sample_bucket();
        let empty = StoredBucket::default();

        // Both tables round-trip non-empty rows including 16-byte little-endian i128 pico-dollar values.
        upsert_bucket_row(&conn, BucketTable::Live, &key, &filled).unwrap();
        upsert_bucket_row(&conn, BucketTable::Frozen, &key, &filled).unwrap();
        assert_eq!(
            load_bucket(&conn, BucketTable::Live, &key).unwrap(),
            Some(filled.clone())
        );
        assert_eq!(
            load_bucket(&conn, BucketTable::Frozen, &key).unwrap(),
            Some(filled.clone())
        );

        // Pin exact on-disk 16-byte little-endian i128 BLOB representation (positive & negative).
        for table in [BucketTable::Live, BucketTable::Frozen] {
            let (est, rep, eff): (Vec<u8>, Vec<u8>, Vec<u8>) = conn
                .query_row(
                    &format!(
                        "SELECT estimated_cost_pico, reported_cost_pico, effective_cost_pico \
                         FROM {} WHERE bucket_30m = ?1",
                        table.table_name()
                    ),
                    [key.0],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .unwrap();
            assert_eq!(est, filled.estimated_cost_pico.to_le_bytes());
            assert_eq!(rep, filled.reported_cost_pico.to_le_bytes());
            assert_eq!(eff, filled.effective_cost_pico.to_le_bytes());
        }

        // Critical invariant: empty Live deletes its row; empty Frozen leaves its row untouched.
        upsert_bucket_row(&conn, BucketTable::Live, &key, &empty).unwrap();
        upsert_bucket_row(&conn, BucketTable::Frozen, &key, &empty).unwrap();
        assert_eq!(load_bucket(&conn, BucketTable::Live, &key).unwrap(), None);
        assert_eq!(
            load_bucket(&conn, BucketTable::Frozen, &key).unwrap(),
            Some(filled)
        );

        // Empty write to an absent Frozen key does not insert a zero-count row.
        let absent_key: BucketKey = (
            944_445,
            UsageProvider::Codex,
            "sess-2".to_owned(),
            "gpt-5.4".to_owned(),
        );
        upsert_bucket_row(&conn, BucketTable::Frozen, &absent_key, &empty).unwrap();
        assert_eq!(
            load_bucket(&conn, BucketTable::Frozen, &absent_key).unwrap(),
            None
        );
    }
}

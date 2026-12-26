//! The stored usage ledger, read for a receipt while no host is needed.
//!
//! Opens the database read-only in one read transaction. It scans no provider logs, asks no network
//! and changes nothing stored. SQLite may leave empty -wal and -shm files beside the database.

use std::path::Path;
use std::time::Duration;

use chrono::{DateTime, Local, TimeZone, Utc};
use rusqlite::{Connection, OpenFlags};
use sha2::{Digest, Sha256};

use super::aggregate::{
    RollupBucketRow, WindowAccumulator, start_of_day_in_tz, window_contains_with_day_start,
};
use super::ledger_db::db_path_for;
use super::ledger_db_query::{Grouping, visit_deduped};
use super::ledger_db_rollup::visit_frozen_buckets_for_window;
use super::pricing_catalog::PricingCatalog;
use super::types::{UsageBucketReport, UsageEvent, UsageLedgerConfig, UsageWindow};

/// The ledger schema this reader knows ([super::ledger_db]'s version). A test opens a ledger the
/// host's own code wrote, so a new version cannot be missed here.
const SCHEMA_VERSION: i64 = 2;
const BUSY: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoredUsageError {
    /// The host has not written a ledger yet.
    Missing,
    /// Another version of GOAT wrote it.
    OtherVersion,
    /// It could not be opened. SQLite needs a writable folder even to read it.
    Unreadable,
    Damaged,
}

/// What the ledger holds for one window.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredUsage {
    pub bucket: UsageBucketReport,
    /// Start of the window; none for all recorded usage.
    pub from: Option<DateTime<Utc>>,
    /// SHA-256 over the counted events, whatever order the ledger keeps them in.
    pub events_sha256: String,
}

/// Reads the ledger in data_dir for window, with days of this machine's time zone.
pub fn read_stored_usage(
    data_dir: &Path,
    window: UsageWindow,
    now: DateTime<Utc>,
) -> Result<StoredUsage, StoredUsageError> {
    read_in(data_dir, window, now, &Local)
}

fn read_in<Tz: TimeZone>(
    data_dir: &Path,
    window: UsageWindow,
    now: DateTime<Utc>,
    tz: &Tz,
) -> Result<StoredUsage, StoredUsageError> {
    // The home folder is where a scan looks for provider logs. Nothing is scanned here.
    let config = UsageLedgerConfig::new(data_dir, Some(data_dir.to_owned()));
    let conn = open(&config)?;
    let catalog = PricingCatalog::load(&config);
    let today_start = start_of_day_in_tz(now, tz);
    let mut bucket = WindowAccumulator::new(window, now, today_start, tz, Some(&catalog));
    let mut events: Vec<[u8; 32]> = Vec::new();
    conn.execute_batch("BEGIN")
        .map_err(|_| StoredUsageError::Unreadable)?;
    let cutoff = match window {
        UsageWindow::Today => Some(today_start),
        UsageWindow::Week7d => Some(now - chrono::Duration::days(7)),
        UsageWindow::Month30d => Some(now - chrono::Duration::days(30)),
        UsageWindow::Quarter90d => Some(now - chrono::Duration::days(90)),
        UsageWindow::All => None,
    };
    visit_deduped(
        &conn,
        None,
        &[],
        Grouping::ProviderAndKey,
        false,
        &mut |event| {
            if window_contains_with_day_start(window, event.timestamp, now, today_start) {
                events.push(event_digest(event));
            }
            bucket.add(event);
        },
    )
    .map_err(|_| StoredUsageError::Damaged)?;
    let has_frozen: bool = conn
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'rollup_frozen_buckets')",
            [],
            |row| row.get(0),
        )
        .map_err(|_| StoredUsageError::Damaged)?;
    if has_frozen {
        visit_frozen_buckets_for_window(&conn, cutoff, &mut |row| {
            bucket.add_rollup(row);
            events.push(frozen_bucket_digest(row));
        })
        .map_err(|_| StoredUsageError::Damaged)?;
    }
    events.sort_unstable();
    let mut all = Sha256::new();
    for event in &events {
        all.update(event);
    }
    Ok(StoredUsage {
        bucket: bucket.finish(),
        from: cutoff,
        events_sha256: format!("{:x}", all.finalize()),
    })
}

fn open(config: &UsageLedgerConfig) -> Result<Connection, StoredUsageError> {
    let legacy = config
        .cursor_path
        .as_deref()
        .ok_or(StoredUsageError::Missing)?;
    let path = db_path_for(legacy);
    // NOFOLLOW refuses a link anywhere in the path, and data folders often lie below one.
    let folder = path
        .parent()
        .and_then(|folder| std::fs::canonicalize(folder).ok())
        .ok_or(StoredUsageError::Missing)?;
    let path = folder.join(path.file_name().ok_or(StoredUsageError::Missing)?);
    match std::fs::symlink_metadata(&path) {
        Ok(meta) if meta.is_file() => {}
        Ok(_) => return Err(StoredUsageError::Unreadable),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(StoredUsageError::Missing);
        }
        Err(_) => return Err(StoredUsageError::Unreadable),
    }
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY
        | OpenFlags::SQLITE_OPEN_NO_MUTEX
        | OpenFlags::SQLITE_OPEN_NOFOLLOW;
    let unreadable = |_| StoredUsageError::Unreadable;
    let conn = Connection::open_with_flags(&path, flags).map_err(unreadable)?;
    conn.busy_timeout(BUSY).map_err(unreadable)?;
    // Temporary tables of the query stay off the disk.
    conn.execute_batch("PRAGMA temp_store = MEMORY")
        .map_err(unreadable)?;
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(unreadable)?;
    if version != SCHEMA_VERSION {
        return Err(StoredUsageError::OtherVersion);
    }
    without_newer_columns(&conn).map_err(unreadable)?;
    Ok(conn)
}

/// A host adds this column when it opens the ledger, without a new schema version. One that no newer
/// host has opened yet is read through a temporary view, which changes nothing stored.
fn without_newer_columns(conn: &Connection) -> rusqlite::Result<()> {
    let present: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM pragma_table_info('events') WHERE name = 'credential_header_id')",
        [],
        |row| row.get(0),
    )?;
    if present {
        return Ok(());
    }
    conn.execute_batch(
        "CREATE TEMP VIEW events AS SELECT *, NULL AS credential_header_id FROM main.events",
    )
}

/// What was used and billed. The account pin is left out: a later scan can still fill it in.
fn event_digest(event: &UsageEvent) -> [u8; 32] {
    let tokens = &event.tokens;
    let fields = serde_json::json!([
        event.provider.as_str(),
        event.model,
        event.session_id,
        event.timestamp.map(|at| at.timestamp_micros()),
        tokens.input_tokens,
        tokens.cache_read_tokens,
        tokens.cache_write_tokens,
        tokens.cache_write_5m_tokens,
        tokens.cache_write_1h_tokens,
        tokens.output_tokens,
        tokens.reasoning_tokens,
        event.reported_cost_usd.map(f64::to_bits),
    ]);
    Sha256::digest(fields.to_string()).into()
}

/// Deterministic digest for a durable frozen rollup row (`>90d` pruned events).
fn frozen_bucket_digest(row: &RollupBucketRow) -> [u8; 32] {
    let fields = serde_json::json!([
        "frozen-rollup-v1",
        row.bucket_30m,
        row.provider.as_str(),
        row.session_id,
        row.model,
        row.first_seen.map(|at| at.timestamp_micros()),
        row.last_seen.map(|at| at.timestamp_micros()),
        row.event_count,
        row.input_tokens,
        row.cache_read_tokens,
        row.cache_write_tokens,
        row.output_tokens,
        row.reasoning_tokens,
        row.estimated_cost_pico.to_string(),
        row.reported_cost_pico.map(|v| v.to_string()),
        row.effective_cost_pico.to_string(),
        row.priced_event_count,
        row.unpriced_event_count,
    ]);
    Sha256::digest(fields.to_string()).into()
}

#[cfg(test)]
#[path = "stored_receipt_tests.rs"]
mod tests;

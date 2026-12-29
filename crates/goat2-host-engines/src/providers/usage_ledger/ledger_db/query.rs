//! Rollup-backed snapshot/window queries and persisted wire snapshot cache access.

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use chrono::{DateTime, TimeZone, Utc};
use goat2_contracts::UsageLedgerSnapshot as WireSnapshot;
use rusqlite::{Connection, OpenFlags};

use super::{DB_SCHEMA_VERSION, LedgerDb, db_path_for, finish_txn, is_symlink, sidecar};
use crate::providers::usage_ledger::aggregate::{SnapshotAccumulator, WindowAccumulator};
use crate::providers::usage_ledger::ledger_db_query::{Grouping, visit_deduped};
use crate::providers::usage_ledger::ledger_db_rollup::{
    clear_cached_wire_snapshot, fold_frozen_into_bucket, fold_frozen_into_snapshot,
    is_rollup_valid, query_bucket_from_rollups, query_snapshot_from_rollups,
    read_cached_wire_snapshot, rebuild_rollups, write_cached_wire_snapshot,
};
use crate::providers::usage_ledger::pricing_catalog::PricingCatalog;
use crate::providers::usage_ledger::scanner::{NEVER_CANCELLED, is_cancelled};
use crate::providers::usage_ledger::types::{
    UsageBucketReport, UsageEvent, UsageLedgerSnapshot, UsageWindow,
};

impl LedgerDb {
    /// Fast read-only probe for the persisted wire snapshot on cold startup (0ms first paint).
    /// Reads only the `meta` table without loading cursor rows or scanning the filesystem.
    pub(crate) fn read_cached_wire_snapshot_fast(
        legacy_path: &Path,
        catalog: &PricingCatalog,
    ) -> Option<WireSnapshot> {
        let db_path = db_path_for(legacy_path);
        let db_path = match (db_path.parent(), db_path.file_name()) {
            (Some(parent), Some(name)) if !parent.as_os_str().is_empty() => {
                std::fs::canonicalize(parent).ok()?.join(name)
            }
            _ => db_path,
        };
        if !db_path.is_file() {
            return None;
        }
        for path in [
            db_path.clone(),
            sidecar(&db_path, "-wal"),
            sidecar(&db_path, "-shm"),
            sidecar(&db_path, ".lock"),
        ] {
            if is_symlink(&path) {
                return None;
            }
        }
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW;
        let conn = Connection::open_with_flags(&db_path, flags).ok()?;
        let _ = conn.busy_timeout(Duration::from_millis(250));
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .ok()?;
        if version != DB_SCHEMA_VERSION {
            return None;
        }
        read_cached_wire_snapshot(&conn, catalog).ok().flatten()
    }

    /// Runs `query` inside a read transaction if materialized rollups match `catalog`, otherwise
    /// upgrades once to `BEGIN IMMEDIATE`, rebuilds rollups atomically, and serves `query`.
    fn run_with_valid_rollups<T>(
        &self,
        catalog: &PricingCatalog,
        cancel: &AtomicBool,
        query: impl Fn(&Connection) -> rusqlite::Result<T>,
    ) -> Result<T, String> {
        self.conn
            .execute_batch("BEGIN")
            .map_err(|e| e.to_string())?;
        let valid = match is_rollup_valid(&self.conn, catalog) {
            Ok(v) => v,
            Err(err) => {
                let _ = self.conn.execute_batch("ROLLBACK");
                return Err(err.to_string());
            }
        };
        if valid {
            let result = query(&self.conn).map_err(|e| e.to_string());
            return finish_txn(&self.conn, result);
        }
        let _ = self.conn.execute_batch("COMMIT");
        if is_cancelled(cancel) {
            return Err("usage ledger scan cancelled".to_owned());
        }

        // Rollups are missing or pricing changed: rebuild atomically once, then serve.
        self.conn
            .execute_batch("BEGIN IMMEDIATE")
            .map_err(|e| e.to_string())?;
        let result = (|| -> Result<T, String> {
            if !is_rollup_valid(&self.conn, catalog).map_err(|e| e.to_string())? {
                rebuild_rollups(&self.conn, catalog, cancel).map_err(|e| e.to_string())?;
            }
            if is_cancelled(cancel) {
                return Err("usage ledger scan cancelled".to_owned());
            }
            query(&self.conn).map_err(|e| e.to_string())
        })();
        finish_txn(&self.conn, result)
    }

    /// Builds a multi-window snapshot using pre-aggregated SQLite rollups (rebuilding them once
    /// if missing or if the pricing catalog changed). Falls back to streaming `visit_deduped` +
    /// `rollup_frozen_buckets` inside one read transaction only when keyed in-memory `direct`
    /// events are present.
    pub(crate) fn snapshot_from_rollups<Tz: TimeZone>(
        &self,
        now: DateTime<Utc>,
        today_start: DateTime<Utc>,
        tz: &Tz,
        catalog: &PricingCatalog,
        direct: &[UsageEvent],
        cancel: &AtomicBool,
    ) -> Result<UsageLedgerSnapshot, String> {
        if is_cancelled(cancel) {
            return Err("usage ledger scan cancelled".to_owned());
        }
        if direct.iter().any(|ev| ev.dedup_key.is_some()) {
            let mut acc = SnapshotAccumulator::new(now, today_start, tz, Some(catalog));
            self.conn
                .execute_batch("BEGIN")
                .map_err(|e| e.to_string())?;
            let result = (|| -> Result<UsageLedgerSnapshot, String> {
                visit_deduped(
                    &self.conn,
                    None,
                    direct,
                    Grouping::ProviderAndKey,
                    false,
                    &mut |ev| acc.add(ev),
                )
                .map_err(|e| e.to_string())?;
                fold_frozen_into_snapshot(&self.conn, &mut acc).map_err(|e| e.to_string())?;
                Ok(acc.finish())
            })();
            return finish_txn(&self.conn, result);
        }
        self.run_with_valid_rollups(catalog, cancel, |conn| {
            query_snapshot_from_rollups(conn, now, today_start, tz, catalog, direct)
        })
    }

    /// Builds a single-window report using pre-aggregated SQLite rollups.
    pub(crate) fn bucket_from_rollups<Tz: TimeZone>(
        &self,
        window: UsageWindow,
        now: DateTime<Utc>,
        today_start: DateTime<Utc>,
        tz: &Tz,
        catalog: &PricingCatalog,
        direct: &[UsageEvent],
    ) -> Result<UsageBucketReport, String> {
        if direct.iter().any(|ev| ev.dedup_key.is_some()) {
            let mut acc = WindowAccumulator::new(window, now, today_start, tz, Some(catalog));
            let cutoff: Option<DateTime<Utc>> = match window {
                UsageWindow::All => None,
                UsageWindow::Today => Some(today_start),
                UsageWindow::Week7d => Some(now - chrono::Duration::days(7)),
                UsageWindow::Month30d => Some(now - chrono::Duration::days(30)),
                UsageWindow::Quarter90d => Some(now - chrono::Duration::days(90)),
            };
            self.conn
                .execute_batch("BEGIN")
                .map_err(|e| e.to_string())?;
            let result = (|| -> Result<UsageBucketReport, String> {
                visit_deduped(
                    &self.conn,
                    None,
                    direct,
                    Grouping::ProviderAndKey,
                    false,
                    &mut |ev| acc.add(ev),
                )
                .map_err(|e| e.to_string())?;
                fold_frozen_into_bucket(&self.conn, cutoff, &mut acc).map_err(|e| e.to_string())?;
                Ok(acc.finish())
            })();
            return finish_txn(&self.conn, result);
        }
        self.run_with_valid_rollups(catalog, &NEVER_CANCELLED, |conn| {
            query_bucket_from_rollups(conn, window, now, today_start, tz, catalog, direct)
        })
    }

    /// Persists the wire snapshot into `meta` for 0ms first paint on restart.
    pub(crate) fn save_cached_wire_snapshot(
        &self,
        wire: &WireSnapshot,
        catalog: &PricingCatalog,
    ) -> Result<(), String> {
        self.conn
            .execute_batch("BEGIN IMMEDIATE")
            .map_err(|e| e.to_string())?;
        let result =
            write_cached_wire_snapshot(&self.conn, wire, catalog).map_err(|e| e.to_string());
        finish_txn(&self.conn, result)
    }

    /// Clears the persisted wire snapshot cache (e.g. after pricing catalog overrides change).
    pub(crate) fn invalidate_cached_wire_snapshot(&self) {
        if self.conn.execute_batch("BEGIN IMMEDIATE").is_ok() {
            let res = clear_cached_wire_snapshot(&self.conn).map_err(|e| e.to_string());
            let _ = finish_txn(&self.conn, res);
        }
    }
}

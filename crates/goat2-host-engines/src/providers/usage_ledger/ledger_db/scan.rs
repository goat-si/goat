//! Transactional scanning, `ScanHooks` integration, and post-scan SQLite space hygiene.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use chrono::Utc;
use goat2_thread_store::sqlite_space;
use rusqlite::{Connection, ErrorCode};

use super::cursors::{
    Placement, delete_cursor, fill_id_table, load_events_with_seq, write_cursor_with_rollup,
};
use super::{
    DbScanError, LedgerDb, META_CHECKPOINT, META_GENERATION, meta_get, meta_set, now_secs,
    read_generation,
};
use crate::providers::usage_ledger::archive::ScanHooks;
use crate::providers::usage_ledger::cursor::{CursorStore, FileCursor};
use crate::providers::usage_ledger::ledger_db_import::export_checkpoint;
use crate::providers::usage_ledger::ledger_db_query::{Grouping, visit_deduped};
#[cfg(not(test))]
use crate::providers::usage_ledger::ledger_db_rollup::{PRUNE_BATCH_EVENTS, PRUNE_COOLDOWN_SECS};
use crate::providers::usage_ledger::ledger_db_rollup::{
    is_rollup_valid, load_dir_mtimes, prune_old_raw_events, rebuild_rollups, save_dir_mtimes,
};
use crate::providers::usage_ledger::pricing_catalog::PricingCatalog;
use crate::providers::usage_ledger::scanner::{
    DirScanCache, ScanCancelled, is_cancelled, scan_all_with_hooks_dir_cache_and_cancel,
};
use crate::providers::usage_ledger::types::{ScanStats, UsageEvent, UsageLedgerConfig};

/// Set when the one VACUUM that turns an older `auto_vacuum = NONE` file into an incremental one
/// failed for a reason other than a busy lock (a full disk, say), so later scans do not repeat it.
const META_AUTO_VACUUM_CONVERSION: &str = "auto_vacuum_conversion";

/// Bounded incremental vacuum steps after a bulk retention prune (64 * 256 = up to 16384 pages = 64 MiB).
const POST_PRUNE_RECLAIM_STEPS: usize = 64;

/// Files above this size keep `auto_vacuum = NONE`: the conversion rewrites the whole file through
/// the WAL while it holds the write lock.
const AUTO_VACUUM_CONVERSION_MAX_BYTES: u64 = 512 * 1024 * 1024;

impl LedgerDb {
    /// Scan with explicit `full_sweep` control and cooperative cancellation: when `false`,
    /// unchanged historical `YYYY/MM/DD` directories whose mtimes match `dir_mtimes` are skipped
    /// without reading their entries. On cancellation, any active transaction is rolled back
    /// cleanly so persisted SQLite state stays intact and `Drop` still records a clean close.
    pub(crate) fn scan_with_mode(
        &mut self,
        store: &mut CursorStore,
        config: &UsageLedgerConfig,
        pricing: Option<&PricingCatalog>,
        full_sweep: bool,
        cancel: &AtomicBool,
    ) -> Result<(ScanStats, bool), DbScanError> {
        if is_cancelled(cancel) {
            return Err(DbScanError::Cancelled);
        }
        if self.poisoned {
            self.recover(store).map_err(|e| {
                DbScanError::Failed(format!("usage ledger state not reloaded yet: {e}"))
            })?;
        } else if self.store_needs_reload {
            match self.load_store() {
                Ok(fresh) => {
                    *store = fresh;
                    self.store_needs_reload = false;
                }
                Err(_) => {
                    self.recover(store).map_err(|e| {
                        DbScanError::Failed(format!("usage ledger state not reloaded yet: {e}"))
                    })?;
                }
            }
        }
        if is_cancelled(cancel) {
            return Err(DbScanError::Cancelled);
        }
        let result = self.scan_in_txn(store, config, pricing, full_sweep, cancel);
        match result {
            Ok((stats, dirty, pruned_any, db_mutated)) => {
                if (db_mutated || self.needs_legacy_auto_vacuum_check) && !is_cancelled(cancel) {
                    self.after_scan_hygiene(pruned_any, cancel);
                }
                Ok((stats, dirty))
            }
            Err(DbScanError::Cancelled) => {
                if !self.conn.is_autocommit() {
                    let rolled_back =
                        self.conn.execute_batch("ROLLBACK").is_ok() && self.conn.is_autocommit();
                    if rolled_back {
                        self.store_needs_reload = true;
                    } else {
                        self.poisoned = true;
                    }
                }
                Err(DbScanError::Cancelled)
            }
            Err(DbScanError::Failed(err)) => {
                if let Err(reload) = self.recover(store) {
                    return Err(DbScanError::Failed(format!(
                        "{err}; reload failed: {reload}"
                    )));
                }
                Err(DbScanError::Failed(err))
            }
        }
    }

    /// Space and WAL hygiene after a committed scan, on the scan's blocking worker: an older
    /// `auto_vacuum = NONE` file gets its one VACUUM to INCREMENTAL, then freelist pages above the
    /// shared budget go back to the file system (a bounded batch) and the WAL is truncated when no
    /// other connection holds it. Scans delete and rewrite event rows and rebuild rollups, so without
    /// this the file and its WAL stay at their high-water mark. Failures only skip the work.
    fn after_scan_hygiene(&mut self, reclaimed_bulk: bool, cancel: &AtomicBool) {
        if !self.conn.is_autocommit() {
            return;
        }
        match self.convert_legacy_auto_vacuum() {
            Ok(()) => self.needs_legacy_auto_vacuum_check = false,
            Err(err) => {
                tracing::debug!(%err, "usage ledger auto_vacuum conversion skipped");
            }
        }
        if reclaimed_bulk {
            for _ in 0..POST_PRUNE_RECLAIM_STEPS {
                if is_cancelled(cancel) {
                    return;
                }
                match sqlite_space::reclaim_after_commit(&self.conn) {
                    Ok(0) => break,
                    Ok(_) => {}
                    Err(err) => {
                        tracing::debug!(%err, "usage ledger bulk space reclaim deferred");
                        break;
                    }
                }
            }
            if !is_cancelled(cancel)
                && let Err(err) = sqlite_space::truncate_wal_if_idle(&self.conn)
            {
                tracing::debug!(%err, "usage ledger WAL truncation deferred");
            }
        } else if let Err(err) = sqlite_space::maintain(&self.conn) {
            tracing::debug!(%err, "usage ledger space reclaim deferred");
        }
    }

    fn convert_legacy_auto_vacuum(&self) -> rusqlite::Result<()> {
        if sqlite_space::read_free_space(&self.conn)?.incremental
            || meta_get(&self.conn, META_AUTO_VACUUM_CONVERSION)?.is_some()
        {
            return Ok(());
        }
        match sqlite_space::convert_to_incremental(&self.conn, AUTO_VACUUM_CONVERSION_MAX_BYTES) {
            Ok(converted) => {
                if converted {
                    tracing::info!("usage ledger database converted to incremental auto_vacuum");
                }
                Ok(())
            }
            // Another connection's transaction: a later scan tries again.
            Err(err)
                if matches!(
                    err.sqlite_error_code(),
                    Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked)
                ) =>
            {
                Err(err)
            }
            Err(err) => {
                meta_set(
                    &self.conn,
                    META_AUTO_VACUUM_CONVERSION,
                    &format!("failed at {}", now_secs()),
                )?;
                Err(err)
            }
        }
    }

    fn scan_in_txn(
        &mut self,
        store: &mut CursorStore,
        config: &UsageLedgerConfig,
        pricing: Option<&PricingCatalog>,
        full_sweep: bool,
        cancel: &AtomicBool,
    ) -> Result<(ScanStats, bool, bool, bool), DbScanError> {
        if is_cancelled(cancel) {
            return Err(DbScanError::Cancelled);
        }
        self.conn
            .execute_batch("BEGIN IMMEDIATE")
            .map_err(|e| DbScanError::Failed(format!("begin: {e}")))?;
        if is_cancelled(cancel) {
            return Err(DbScanError::Cancelled);
        }
        if read_generation(&self.conn).map_err(|e| DbScanError::Failed(e.to_string()))?
            != self.generation
        {
            *store = self
                .load_store()
                .map_err(|e| DbScanError::Failed(format!("reload: {e}")))?;
        }
        if is_cancelled(cancel) {
            return Err(DbScanError::Cancelled);
        }
        let incremental_rollup = match pricing {
            Some(cat) => {
                is_rollup_valid(&self.conn, cat).map_err(|e| DbScanError::Failed(e.to_string()))?
            }
            None => false,
        };
        let rollup_pricing = if incremental_rollup { pricing } else { None };
        let known_dir_mtimes =
            load_dir_mtimes(&self.conn).map_err(|e| DbScanError::Failed(e.to_string()))?;
        let mut next_dir_mtimes: HashMap<String, (i64, u32)> = HashMap::new();
        let mut skipped_prefixes: Vec<PathBuf> = Vec::new();
        let mut dir_cache = DirScanCache {
            known: &known_dir_mtimes,
            next: &mut next_dir_mtimes,
            skipped_prefixes: &mut skipped_prefixes,
            full_sweep: full_sweep || known_dir_mtimes.is_empty(),
            today_utc: Utc::now().date_naive(),
        };
        let mut hooks = DbHooks {
            conn: &self.conn,
            rollup_pricing,
            wrote: false,
            error: None,
        };
        let (stats, dirty) = match scan_all_with_hooks_dir_cache_and_cancel(
            config,
            store,
            pricing,
            &mut hooks,
            Some(&mut dir_cache),
            cancel,
        ) {
            Ok(done) => done,
            Err(ScanCancelled) => return Err(DbScanError::Cancelled),
        };
        if is_cancelled(cancel) {
            return Err(DbScanError::Cancelled);
        }
        let hooks_wrote = hooks.wrote;
        if let Some(err) = hooks.error {
            return Err(DbScanError::Failed(err));
        }
        let (archive_changed, finalize_wrote) = self.finalize(store, rollup_pricing, cancel)?;
        if is_cancelled(cancel) {
            return Err(DbScanError::Cancelled);
        }
        let mut rebuilt_rollups = false;
        if let Some(cat) = pricing
            && !incremental_rollup
        {
            rebuild_rollups(&self.conn, cat, cancel).map_err(|e| {
                if e.sqlite_error_code() == Some(ErrorCode::OperationInterrupted)
                    || is_cancelled(cancel)
                {
                    DbScanError::Cancelled
                } else {
                    DbScanError::Failed(format!("rollup rebuild: {e}"))
                }
            })?;
            rebuilt_rollups = true;
        }
        if is_cancelled(cancel) {
            return Err(DbScanError::Cancelled);
        }
        let dir_mtimes_changed = next_dir_mtimes != known_dir_mtimes;
        if dir_mtimes_changed {
            save_dir_mtimes(&self.conn, &next_dir_mtimes)
                .map_err(|e| DbScanError::Failed(format!("save dir mtimes: {e}")))?;
        }
        let mut pruned_any = false;
        if !self.legacy_checkpoint_export
            && let (Some(cat), Some(retention_days)) = (pricing, config.raw_event_retention_days)
            && is_rollup_valid(&self.conn, cat).map_err(|e| DbScanError::Failed(e.to_string()))?
        {
            #[cfg(test)]
            let (prune_now, cooldown, batch_limit) = (
                self.prune_now_override.unwrap_or_else(Utc::now),
                self.prune_cooldown_secs,
                self.prune_batch_limit,
            );
            #[cfg(not(test))]
            let (prune_now, cooldown, batch_limit) =
                (Utc::now(), PRUNE_COOLDOWN_SECS, PRUNE_BATCH_EVENTS);
            let outcome = prune_old_raw_events(
                &self.conn,
                prune_now,
                retention_days,
                cooldown,
                batch_limit,
                cat,
                cancel,
            )
            .map_err(|e| {
                if e.sqlite_error_code() == Some(ErrorCode::OperationInterrupted)
                    || is_cancelled(cancel)
                {
                    DbScanError::Cancelled
                } else {
                    DbScanError::Failed(format!("retention prune: {e}"))
                }
            })?;
            if outcome.deleted_raw_events > 0 {
                pruned_any = true;
                self.sync_pruned_cursors(store, &outcome.touched_cursors)
                    .map_err(|e| DbScanError::Failed(format!("sync pruned cursors: {e}")))?;
                tracing::info!(
                    deleted_raw_events = outcome.deleted_raw_events,
                    deleted_resolved_keys = outcome.deleted_resolved_keys,
                    touched_cursors = outcome.touched_cursors.len(),
                    "collapsed >{retention_days}d usage ledger events into frozen rollups"
                );
            }
        }
        let exported_checkpoint = archive_changed && self.legacy_checkpoint_export;
        if exported_checkpoint {
            // Opt-in legacy rollback checkpoint (GOAT2_USAGE_LEDGER_LEGACY_EXPORT=1): written
            // before COMMIT and recorded in the same transaction.
            let fingerprint =
                export_checkpoint(&self.conn, &self.legacy_path, cancel).map_err(|e| {
                    if e.kind() == std::io::ErrorKind::Interrupted || is_cancelled(cancel) {
                        DbScanError::Cancelled
                    } else {
                        DbScanError::Failed(format!("checkpoint export: {e}"))
                    }
                })?;
            meta_set(&self.conn, META_CHECKPOINT, &fingerprint)
                .map_err(|e| DbScanError::Failed(e.to_string()))?;
        }
        if !exported_checkpoint && is_cancelled(cancel) {
            return Err(DbScanError::Cancelled);
        }
        let db_mutated = hooks_wrote
            || finalize_wrote
            || rebuilt_rollups
            || dir_mtimes_changed
            || pruned_any
            || exported_checkpoint;
        if db_mutated {
            let generation = self.generation + 1;
            meta_set(&self.conn, META_GENERATION, &generation.to_string())
                .map_err(|e| DbScanError::Failed(e.to_string()))?;
            self.conn
                .execute_batch("COMMIT")
                .map_err(|e| DbScanError::Failed(format!("commit: {e}")))?;
            self.generation = generation;
        } else {
            // Nothing changed: end the transaction without dirtying pages or appending WAL frames.
            self.conn
                .execute_batch("COMMIT")
                .map_err(|e| DbScanError::Failed(format!("commit: {e}")))?;
        }
        Ok((stats, dirty, pruned_any, db_mutated))
    }

    /// Writes every cursor's final placement and state, deletes cursors that left the store, and
    /// reports `(archive_changed, any_wrote)`.
    fn finalize(
        &mut self,
        store: &mut CursorStore,
        rollup_pricing: Option<&PricingCatalog>,
        cancel: &AtomicBool,
    ) -> Result<(bool, bool), DbScanError> {
        let mut present = HashSet::with_capacity(store.files.len() + store.archived_files.len());
        let mut archive_changed = false;
        let mut any_wrote = false;
        let conn = &self.conn;
        let mut write =
            |placement: Placement<'_>, cursor: &mut FileCursor| -> rusqlite::Result<()> {
                if cursor.slot.id.is_some() && !cursor.slot.loaded && !cursor.events.is_empty() {
                    return Err(rusqlite::Error::ToSqlConversionFailure(
                        "usage ledger cursor changed without its events loaded".into(),
                    ));
                }
                let was_archived = cursor.slot.id.is_some() && cursor.slot.stored_archived;
                let with_events = cursor.slot.loaded;
                if write_cursor_with_rollup(conn, placement, cursor, with_events, rollup_pricing)? {
                    any_wrote = true;
                    if was_archived || placement.is_archived() {
                        archive_changed = true;
                    }
                }
                if let Some(id) = cursor.slot.id {
                    present.insert(id);
                }
                Ok(())
            };
        for (key, cursor) in store.files.iter_mut() {
            if is_cancelled(cancel) {
                return Err(DbScanError::Cancelled);
            }
            write(Placement::Active(key), cursor)
                .map_err(|e| DbScanError::Failed(format!("write: {e}")))?;
        }
        for (ord, cursor) in store.archived_files.iter_mut().enumerate() {
            if is_cancelled(cancel) {
                return Err(DbScanError::Cancelled);
            }
            write(Placement::Archived(ord), cursor)
                .map_err(|e| DbScanError::Failed(format!("write: {e}")))?;
        }
        let gone: Vec<i64> = self.known_ids.difference(&present).copied().collect();
        for id in gone {
            if is_cancelled(cancel) {
                return Err(DbScanError::Cancelled);
            }
            delete_cursor(conn, id, rollup_pricing)
                .map_err(|e| DbScanError::Failed(format!("write: {e}")))?;
            archive_changed = true;
            any_wrote = true;
        }
        self.known_ids = present;
        Ok((archive_changed, any_wrote))
    }
}

/// Scan callbacks that keep events in SQLite: load on demand, write each file when the scanner is done
/// with it, and fold evicted archives straight from the database.
struct DbHooks<'c, 'p> {
    conn: &'c Connection,
    rollup_pricing: Option<&'p PricingCatalog>,
    wrote: bool,
    error: Option<String>,
}

impl DbHooks<'_, '_> {
    fn fail(&mut self, err: impl std::fmt::Display) {
        if self.error.is_none() {
            self.error = Some(err.to_string());
        }
    }
}

impl ScanHooks for DbHooks<'_, '_> {
    fn load(&mut self, cursor: &mut FileCursor) {
        if cursor.slot.loaded || self.error.is_some() {
            return;
        }
        if let Some(id) = cursor.slot.id {
            match load_events_with_seq(self.conn, id) {
                Ok(pairs) => {
                    cursor.slot.loaded_len = pairs.len();
                    cursor.slot.loaded_last_seq = pairs.last().map(|(seq, _)| *seq);
                    cursor.slot.prefix_dirty = false;
                    cursor.events = pairs.into_iter().map(|(_, ev)| ev).collect();
                }
                Err(err) => return self.fail(format!("load events: {err}")),
            }
        } else {
            cursor.slot.loaded_len = 0;
            cursor.slot.loaded_last_seq = None;
            cursor.slot.prefix_dirty = false;
        }
        cursor.slot.loaded = true;
    }

    fn flush(&mut self, key: &str, cursor: &mut FileCursor) {
        if self.error.is_some() || !(cursor.slot.loaded || cursor.slot.id.is_none()) {
            return;
        }
        match write_cursor_with_rollup(
            self.conn,
            Placement::Active(key),
            cursor,
            true,
            self.rollup_pricing,
        ) {
            Ok(true) => self.wrote = true,
            Ok(false) => {}
            Err(err) => self.fail(format!("write {key}: {err}")),
        }
    }

    fn evicted_events(
        &mut self,
        evicted: Vec<FileCursor>,
        active: &std::collections::BTreeMap<String, FileCursor>,
        kept: &[FileCursor],
        sink: &mut dyn FnMut(UsageEvent),
    ) {
        if self.error.is_some() {
            return;
        }
        let mut scope = Vec::with_capacity(evicted.len());
        for cursor in &evicted {
            match cursor.slot.id {
                Some(id) if !cursor.slot.loaded => scope.push(id),
                _ => return self.fail("evicted usage archive is not stored"),
            }
        }
        let survivors: Vec<i64> = active
            .values()
            .chain(kept.iter())
            .filter_map(|c| c.slot.id)
            .collect();
        let result = (|| -> rusqlite::Result<()> {
            fill_id_table(self.conn, "usage_kept", &survivors)?;
            visit_deduped(
                self.conn,
                Some(&scope),
                &[],
                Grouping::KeyOnly,
                true,
                &mut |ev| sink(ev.clone()),
            )
        })();
        if let Err(err) = result {
            self.fail(format!("fold evicted archives: {err}"));
        }
    }
}

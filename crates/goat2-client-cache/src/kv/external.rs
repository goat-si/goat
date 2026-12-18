//! Suspension-tracked external read-only SQLite connections (used by `legacy_import` staging).
//!
//! Ensures legacy database readers are admitted under the sibling engine lifecycle, counted in
//! `open_connection_count()`, interrupted on `quiesce_and_close` expiration, and fully closed
//! before `quiesce_and_close` reports `Closed` (`open_connections_after == 0`).

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags};

use crate::ReadClass;
use crate::error::CacheError;
use crate::kv::engine::{ReadSlot, Shared, lock};
use crate::kv::quiesce::admit;
use crate::kv::writer::SiblingCounters;

/// RAII admission guard for an external read operation (e.g., legacy DB/file staging).
///
/// While held, `quiesce_and_close` will wait for this guard to drop and will flip `cancelled`
/// (and interrupt any tracked SQLite connections) once the drain deadline expires.
pub(crate) struct ExternalOpGuard {
    shared: Arc<Shared>,
    op_id: u64,
    cancelled: Arc<AtomicBool>,
}

impl ExternalOpGuard {
    pub(crate) fn begin(shared: &Arc<Shared>, generation: u64) -> Result<Self, CacheError> {
        let mut st = lock(&shared.state);
        admit(&st, generation, true)?;
        let op_id = st.next_external_op_id;
        st.next_external_op_id += 1;
        let cancelled = Arc::new(AtomicBool::new(false));
        st.external_ops.push((op_id, Arc::clone(&cancelled)));
        Ok(Self {
            shared: Arc::clone(shared),
            op_id,
            cancelled,
        })
    }

    pub(crate) fn check_cancelled(&self) -> Result<(), CacheError> {
        if self.cancelled.load(Ordering::SeqCst) {
            return Err(CacheError::Interrupted);
        }
        Ok(())
    }

    /// Opens an external SQLite database strictly read-only, counted in `open_connection_count()`
    /// and interruptible by `quiesce_and_close`.
    ///
    /// When no non-empty `-wal` sidecar exists beside `path`, opens with SQLite URI
    /// `mode=ro&immutable=1` so clean WAL-mode legacy databases never acquire new `-wal`/`-shm`
    /// sidecar files on disk. When a non-empty `-wal` exists, opens normal `SQLITE_OPEN_READ_ONLY`
    /// so committed WAL frames are read accurately.
    pub(crate) fn open_readonly_sqlite(
        &self,
        path: &Path,
    ) -> Result<TrackedExternalConn, CacheError> {
        self.check_cancelled()?;
        let conn = open_readonly_preserving_sidecars(path)?;
        self.shared.counters.open.fetch_add(1, Ordering::SeqCst);

        // Register interrupt handle BEFORE configuring pragmas so even early stalls are interruptible.
        let slot_id = {
            let mut st = lock(&self.shared.state);
            let id = st.next_read_id;
            st.next_read_id += 1;
            st.reads.push(ReadSlot {
                id,
                class: ReadClass::Required,
                interrupt: conn.get_interrupt_handle(),
                interrupted: false,
            });
            if self.cancelled.load(Ordering::SeqCst)
                && let Some(last) = st.reads.last_mut()
            {
                last.interrupt();
            }
            id
        };

        let tracked = TrackedExternalConn {
            conn: Some(conn),
            shared: Arc::clone(&self.shared),
            counters: Arc::clone(&self.shared.counters),
            slot_id,
        };
        if let Err(err) = configure_external_readonly(tracked.conn()) {
            drop(tracked);
            return Err(err);
        }
        self.check_cancelled()?;
        Ok(tracked)
    }
}

impl Drop for ExternalOpGuard {
    fn drop(&mut self) {
        let mut st = lock(&self.shared.state);
        st.external_ops.retain(|(id, _)| *id != self.op_id);
        self.shared.cv.notify_all();
    }
}

/// A counted, interruptible read-only connection to an external legacy SQLite database.
pub(crate) struct TrackedExternalConn {
    conn: Option<Connection>,
    shared: Arc<Shared>,
    counters: Arc<SiblingCounters>,
    slot_id: u64,
}

impl TrackedExternalConn {
    pub(crate) fn conn(&self) -> &Connection {
        match &self.conn {
            Some(conn) => conn,
            None => unreachable!("tracked external connection used after close"),
        }
    }
}

impl Drop for TrackedExternalConn {
    fn drop(&mut self) {
        if let Some(conn) = self.conn.take() {
            conn.flush_prepared_statement_cache();
            match conn.close() {
                Ok(()) => {
                    self.counters.open.fetch_sub(1, Ordering::SeqCst);
                }
                Err((conn, _err)) => {
                    self.counters.close_failures.fetch_add(1, Ordering::SeqCst);
                    std::mem::forget(conn);
                }
            }
        }
        let mut st = lock(&self.shared.state);
        st.reads.retain(|slot| slot.id != self.slot_id);
        self.shared.cv.notify_all();
    }
}

fn configure_external_readonly(conn: &Connection) -> Result<(), CacheError> {
    conn.busy_timeout(Duration::from_millis(50))?;
    conn.pragma_update(None, "query_only", true)?;
    conn.pragma_update(None, "mmap_size", 0)?;
    Ok(())
}

fn has_non_empty_wal(path: &Path) -> bool {
    let mut wal = path.as_os_str().to_os_string();
    wal.push(OsStr::new("-wal"));
    let wal_path = PathBuf::from(wal);
    fs::metadata(wal_path).map(|m| m.len() > 0).unwrap_or(false)
}

fn encode_sqlite_file_uri(path: &Path) -> Option<String> {
    let utf8 = path.to_str()?;
    let mut out = String::with_capacity(utf8.len() + 32);
    out.push_str("file:");
    for ch in utf8.chars() {
        match ch {
            '?' => out.push_str("%3F"),
            '#' => out.push_str("%23"),
            '%' => out.push_str("%25"),
            '\\' => out.push('/'),
            other => out.push(other),
        }
    }
    out.push_str("?mode=ro&immutable=1");
    Some(out)
}

fn open_readonly_preserving_sidecars(path: &Path) -> Result<Connection, CacheError> {
    if !has_non_empty_wal(path)
        && let Some(uri) = encode_sqlite_file_uri(path)
    {
        return Ok(Connection::open_with_flags(
            uri,
            OpenFlags::SQLITE_OPEN_READ_ONLY
                | OpenFlags::SQLITE_OPEN_NO_MUTEX
                | OpenFlags::SQLITE_OPEN_URI,
        )?);
    }
    Ok(Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?)
}

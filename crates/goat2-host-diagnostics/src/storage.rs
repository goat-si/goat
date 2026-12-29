//! Host storage usage scanner and person-approved compaction consent guard.
//!
//! Scans `<data_dir>` without traversing symlinks and classifies known host storage areas. `Removable`
//! are rotated log files, and, only when a person names them, removed worktrees in the trash and
//! what the storage cleanup ([crate::reclaim]) finds unused. GOAT's own temp folders are reported as needing a
//! person's attention: GOAT 1 offered one only after proving nothing used it (thread bindings, other
//! servers, process working directories; `storageScan.ts` @916b5ccc1b2), which GOAT 2 cannot prove.
//! Deletions require a single-use, time-bounded, digest-bound person approval ticket. A rotated
//! log's token binds its file identity (device, inode, length, modification and change times), and
//! deletion re-checks that identity through a no-follow handle on `logs/` right before unlinking.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use chrono::{DateTime, Utc};
use sha2::{Digest, Sha256};

use crate::reclaim::Reclaimer;

mod compact;
mod removal;
mod scan;
mod tickets;
mod types;

pub use tickets::MAX_PENDING_TICKETS;
use tickets::{StoredTicket, load_persisted_tickets};
pub use types::{
    StorageCleanItemResult, StorageCleanSelection, StorageCompactionOutcome, StorageConsentTicket,
    StorageItemKind, StorageItemState, StorageUsageItem, StorageUsageReport,
};

/// Default validity period for a storage cleanup approval ticket (60 minutes).
pub const DEFAULT_TICKET_TTL_SECS: u64 = 60 * 60;

/// Filename inside `<data_dir>` used to atomically persist diagnostic consent tickets.
pub const CONSENT_TICKETS_FILENAME: &str = "diagnostics-consent-tickets.json";

type ClockFn = Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>;

struct Inner {
    data_dir: PathBuf,
    environment_id: String,
    ticket_ttl: Duration,
    clock: ClockFn,
    scan_lock: Mutex<()>,
    latest_report: Mutex<Option<StorageUsageReport>>,
    tickets: Mutex<HashMap<String, StoredTicket>>,
    next_ticket_seq: AtomicU64,
    reclaimer: Arc<Reclaimer>,
}

/// Scans `<data_dir>` usage and enforces person-approved, digest-bound compaction consent.
#[derive(Clone)]
pub struct StorageConsentGuard {
    inner: Arc<Inner>,
}

impl StorageConsentGuard {
    /// Create a storage consent guard for `data_dir` and `environment_id` with default 60m TTL.
    pub fn new(data_dir: PathBuf, environment_id: String) -> Self {
        Self::with_ttl_and_clock(
            data_dir,
            environment_id,
            Duration::from_secs(DEFAULT_TICKET_TTL_SECS),
            Arc::new(Utc::now),
        )
    }

    /// Create a storage consent guard with custom ticket TTL and clock (for tests).
    pub fn with_ttl_and_clock(
        data_dir: PathBuf,
        environment_id: String,
        ticket_ttl: Duration,
        clock: ClockFn,
    ) -> Self {
        let now = (clock)();
        let (loaded, next_seq) =
            load_persisted_tickets(&data_dir.join(CONSENT_TICKETS_FILENAME), now);
        Self {
            inner: Arc::new(Inner {
                reclaimer: Arc::new(Reclaimer::open(data_dir.clone())),
                data_dir,
                environment_id,
                ticket_ttl,
                clock,
                scan_lock: Mutex::new(()),
                latest_report: Mutex::new(None),
                tickets: Mutex::new(loaded),
                next_ticket_seq: AtomicU64::new(next_seq),
            }),
        }
    }

    /// The storage cleanup of this data folder.
    pub fn reclaimer(&self) -> &Arc<Reclaimer> {
        &self.inner.reclaimer
    }

    /// Path where consent tickets are atomically persisted on disk.
    pub fn tickets_path(&self) -> PathBuf {
        self.inner.data_dir.join(CONSENT_TICKETS_FILENAME)
    }

    /// Return the most recent cached scan report, if any.
    pub fn latest_report(&self) -> Option<StorageUsageReport> {
        self.inner
            .latest_report
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn tickets(&self) -> MutexGuard<'_, HashMap<String, StoredTicket>> {
        self.inner.tickets.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Return a stored ticket by `approval_id`, if present.
    pub fn get_ticket(&self, approval_id: &str) -> Option<StorageConsentTicket> {
        self.tickets()
            .get(approval_id)
            .map(|stored| stored.ticket.clone())
    }

    /// Compute the deterministic SHA-256 binding digest for a set of selections in `environment_id`.
    pub fn binding_digest(environment_id: &str, selections: &[StorageCleanSelection]) -> String {
        let mut pairs: Vec<String> = selections
            .iter()
            .map(|sel| format!("{}\0{}", sel.id, sel.token))
            .collect();
        pairs.sort();

        let mut hasher = Sha256::new();
        hasher.update(b"storage-compact:v1:");
        hasher.update(environment_id.as_bytes());
        hasher.update(b":");
        for pair in pairs {
            hasher.update(pair.as_bytes());
            hasher.update(b"\n");
        }
        hex_encode(&hasher.finalize())
    }
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

#[cfg(test)]
mod unit_tests;

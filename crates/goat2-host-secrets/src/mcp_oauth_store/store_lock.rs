//! Locks of the OAuth token store that hold between host processes sharing a data folder.
//!
//! The index and the sealed bundle are read, changed and written as a whole. Without a lock across processes one
//! writer drops the other's entry, and the next sweep then deletes a record the index no longer names.

use std::path::PathBuf;
use std::sync::MutexGuard;
use std::time::Duration;

use super::{McpOAuthTokenStore, StoreError, record_name};
use crate::file_lock::FileLock;

const STORE_LOCK_FILE: &str = "mcp-oauth-store.lock";
/// Longest wait for another process. It holds the lock for a few small file writes only.
const STORE_LOCK_WAIT: Duration = Duration::from_secs(5);

/// The store's lock in this process and, for a store on disk, between processes.
pub(super) struct StoreGuard<'a> {
    // Dropped first, so the next thread here finds the file free.
    _file: Option<FileLock>,
    _process: MutexGuard<'a, ()>,
}

impl McpOAuthTokenStore {
    /// Taken around every read, change and write of the index and the bundle, never across a network call.
    pub(super) fn lock_index(&self) -> Result<StoreGuard<'_>, StoreError> {
        // The key can wait for a slow keyring, or for a person: never while another process waits for this lock. A key
        // that cannot be had is the caller's to report, as before.
        if self.has_records() {
            let _ = self.key();
        }
        let process = self.index_lock.lock().unwrap_or_else(|e| e.into_inner());
        let file = match self.secrets.directory() {
            Some(dir) => Some(
                FileLock::acquire_within(&dir.join(STORE_LOCK_FILE), STORE_LOCK_WAIT)
                    .map_err(StoreError::Read)?,
            ),
            None => None,
        };
        Ok(StoreGuard {
            _file: file,
            _process: process,
        })
    }

    /// [Self::lock_index] for sealing or removing one item. Refuses a locked store. The key is there before the lock is
    /// taken, so a slow keyring never holds up another process.
    pub(super) fn lock_to_write(&self) -> Result<StoreGuard<'_>, StoreError> {
        self.ensure_unlocked()?;
        self.key()?;
        self.lock_index()
    }

    /// Whether anything sealed is stored: an empty store needs no key and must not make one.
    fn has_records(&self) -> bool {
        self.secrets
            .get(super::MCP_OAUTH_INDEX_NAME)
            .is_ok_and(|index| index.is_some())
    }

    /// The file that locks the record stored under `storage_key` between processes; None for a store without files.
    pub fn record_lock_path(&self, storage_key: &str) -> Option<PathBuf> {
        let name = record_name(storage_key);
        self.secrets
            .directory()
            .map(|dir| dir.join(format!("{name}.lock")))
    }
}

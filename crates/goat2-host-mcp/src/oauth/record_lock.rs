//! One holder at a time for each stored sign-in, in this process and between processes that share the data folder.
//!
//! A refresh token is often good for one use. Two hosts that refresh at once would both send it: the second is refused
//! and would end a sign-in that is still good. Whoever holds the lock reads the record again before acting on it.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_contracts::McpOAuthErrorCode;
use goat2_host_secrets::file_lock::FileLock;
use tokio::sync::OwnedMutexGuard;

use super::McpOAuthBroker;

/// Longest wait for another process: three times the longest token request ([super::net_guard]).
const RECORD_LOCK_WAIT: Duration = Duration::from_secs(60);
const RECORD_LOCK_POLL: Duration = Duration::from_millis(25);

/// The in-process half: one mutex per storage key.
#[derive(Default)]
pub(super) struct RecordLocks(Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>);

impl RecordLocks {
    fn of(&self, storage_key: &str) -> Arc<tokio::sync::Mutex<()>> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(storage_key.to_owned())
            .or_default()
            .clone()
    }
}

/// Holds one stored sign-in until dropped.
pub(super) struct RecordGuard {
    // Dropped first, so the next task here finds the file free.
    _file: Option<FileLock>,
    _flight: OwnedMutexGuard<()>,
}

impl McpOAuthBroker {
    /// Locks the record stored under `storage_key`. A server's own key is always taken before one of its accounts'.
    /// An error means nothing was locked, and the caller must not change the record.
    pub(super) async fn lock_record(
        &self,
        storage_key: &str,
    ) -> Result<RecordGuard, McpOAuthErrorCode> {
        let flight = self.record_locks.of(storage_key).lock_owned().await;
        let file = match self.store.record_lock_path(storage_key) {
            None => None,
            Some(path) => {
                let until = tokio::time::Instant::now() + RECORD_LOCK_WAIT;
                loop {
                    match FileLock::try_acquire(&path) {
                        Ok(Some(lock)) => break Some(lock),
                        Ok(None) if tokio::time::Instant::now() < until => {
                            tokio::time::sleep(RECORD_LOCK_POLL).await;
                        }
                        Ok(None) => {
                            tracing::warn!("another process kept an MCP OAuth record locked");
                            return Err(McpOAuthErrorCode::Store);
                        }
                        Err(error) => {
                            tracing::warn!(kind = ?error.kind(), "an MCP OAuth record could not be locked");
                            return Err(McpOAuthErrorCode::Store);
                        }
                    }
                }
            }
        };
        Ok(RecordGuard {
            _file: file,
            _flight: flight,
        })
    }
}

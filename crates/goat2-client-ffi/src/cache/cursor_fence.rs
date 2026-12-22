//! Keeps a saved card cursor from outliving the cards it describes.
//!
//! `card_sync_cursor` tells a host which cards the phone already has, so the host answers a new subscription with
//! changes only. The cursor of a hub also covers the machines behind it (`remotes`). After a cache clear those cards
//! are gone while open subscriptions still move their cursors on. Saving one would leave the thread list missing
//! cards after a restart. So a clear removes every saved cursor and refuses new ones, until the app says it asked
//! that host for all cards again (`NativeClientHandle::card_sync_restarted`). Without that call the next launch
//! simply loads the full lists.

use std::collections::HashSet;
use std::sync::{Mutex, MutexGuard, PoisonError};

use goat2_client_cache::CacheWrite;

use super::{ConversationCache, ConversationCacheError};

/// Every row `native_client_ffi::ingest::cursor_kv` writes starts with this. An optional `_chunk` or `_nonce` and
/// `:{length of environment id}:{environment id}` follow.
pub(crate) const CARD_CURSOR_PREFIX: &str = "goat2:card_sync_cursor";

/// The connection a cursor row belongs to, or `None` for any other key.
fn cursor_environment(key: &str) -> Option<&str> {
    let (_, rest) = key.strip_prefix(CARD_CURSOR_PREFIX)?.split_once(':')?;
    let (length, rest) = rest.split_once(':')?;
    rest.get(..length.parse().ok()?)
}

/// After a clear, the environments that asked for all cards again. `None` before any clear. The lock is only held
/// inside these methods.
#[derive(Default)]
pub(super) struct CursorFence(Mutex<Option<HashSet<String>>>);

impl CursorFence {
    fn lock(&self) -> MutexGuard<'_, Option<HashSet<String>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Refuses a write that saves a cursor over cards that were cleared.
    pub(super) fn admit(&self, op: &CacheWrite) -> Result<(), ConversationCacheError> {
        let fence = self.lock();
        let Some(restarted) = fence.as_ref() else {
            return Ok(());
        };
        let ops = match op {
            CacheWrite::Batch(ops) => ops.as_slice(),
            single => std::slice::from_ref(single),
        };
        for op in ops {
            if let CacheWrite::PutKv { key, .. } = op
                && let Some(environment_id) = cursor_environment(key)
                && !restarted.contains(environment_id)
            {
                return Err(ConversationCacheError::InvalidInput {
                    reason: format!(
                        "cached cards were cleared; subscribe to {environment_id:?} without a cursor first"
                    ),
                });
            }
        }
        Ok(())
    }
}

impl ConversationCache {
    /// Refuses saved card cursors until each environment restarts.
    pub(crate) fn fence_card_cursors(&self) {
        *self.cursor_fence.lock() = Some(HashSet::new());
    }

    pub(crate) fn card_sync_restarted(&self, environment_id: String) {
        if let Some(restarted) = self.cursor_fence.lock().as_mut() {
            restarted.insert(environment_id);
        }
    }
}

//! Keeps a saved card cursor from outliving the cards it describes.
//!
//! `card_sync_cursor` tells the host which cards the phone already has, so the host answers a new
//! subscription with changes only. After a cache clear the cards are gone while an open subscription still
//! moves its cursor on. Saving that cursor would leave the thread list missing cards after a restart. So a
//! cleared machine's cursor is refused until the app starts over by clearing the cursor itself
//! (`NativeClientHandle::clear_card_sync_cursor`). Without that call the next launch simply loads the full list.

use std::collections::HashSet;
use std::sync::{Mutex, MutexGuard, PoisonError};

use goat2_client_cache::CacheWrite;

use super::{ConversationCache, ConversationCacheError};

/// Rows written by `native_client_ffi::ingest::cursor_kv`. Each key goes on with
/// `:{length of machine id}:{machine id}`, the last two with `:` and more.
const MANIFEST: &str = "goat2:card_sync_cursor";
const CHUNK: &str = "goat2:card_sync_cursor_chunk";
const NONCE: &str = "goat2:card_sync_cursor_nonce";

/// Every cursor row starts with this.
pub(crate) const CARD_CURSOR_PREFIX: &str = MANIFEST;

fn cursor_key(kind: &str, machine_id: &str) -> String {
    format!("{kind}:{}:{machine_id}", machine_id.len())
}

/// The writes that remove a machine's saved cursor.
pub(crate) fn remove_card_cursor(machine_id: &str) -> [CacheWrite; 3] {
    let prefix = |kind| CacheWrite::ClearKvPrefix {
        prefix: format!("{}:", cursor_key(kind, machine_id)),
    };
    [
        CacheWrite::DeleteKv {
            key: cursor_key(MANIFEST, machine_id),
        },
        prefix(CHUNK),
        prefix(NONCE),
    ]
}

/// The machine a cursor row belongs to, or `None` for any other key.
pub(crate) fn card_cursor_machine(key: &str) -> Option<&str> {
    let rest = [CHUNK, NONCE, MANIFEST]
        .iter()
        .find_map(|kind| key.strip_prefix(kind)?.strip_prefix(':'))?;
    let (length, rest) = rest.split_once(':')?;
    let machine_id = rest.get(..length.parse().ok()?)?;
    (!machine_id.is_empty()).then_some(machine_id)
}

/// Machines whose cursor may not be saved. Its lock is only held inside these methods.
#[derive(Default)]
pub(super) struct CursorFence(Mutex<Fenced>);

#[derive(Default)]
struct Fenced {
    all: bool,
    /// Fenced machines, or with `all` the machines that started over since.
    listed: HashSet<String>,
}

impl Fenced {
    fn set(&mut self, machine_id: &str, fenced: bool) {
        if self.all == fenced {
            self.listed.remove(machine_id);
        } else {
            self.listed.insert(machine_id.to_owned());
        }
    }

    fn contains(&self, machine_id: &str) -> bool {
        self.all != self.listed.contains(machine_id)
    }
}

impl CursorFence {
    fn lock(&self) -> MutexGuard<'_, Fenced> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Refuses a write that saves a fenced machine's cursor. Returns the machines whose cursor the write
    /// removes: committing it is how a machine starts over, so pass them to [Self::release] afterwards.
    pub(super) fn admit(&self, op: &CacheWrite) -> Result<Vec<String>, ConversationCacheError> {
        let fenced = self.lock();
        if !fenced.all && fenced.listed.is_empty() {
            return Ok(Vec::new());
        }
        let ops = match op {
            CacheWrite::Batch(ops) => ops.as_slice(),
            single => std::slice::from_ref(single),
        };
        let mut restarted = Vec::new();
        for op in ops {
            match op {
                CacheWrite::PutKv { key, .. } => {
                    if let Some(machine_id) = card_cursor_machine(key)
                        && fenced.contains(machine_id)
                    {
                        return Err(ConversationCacheError::InvalidInput {
                            reason: format!(
                                "the cached cards of {machine_id:?} were cleared; clear its card cursor and subscribe again"
                            ),
                        });
                    }
                }
                CacheWrite::DeleteKv { key } => restarted.extend(
                    card_cursor_machine(key)
                        .filter(|machine_id| *key == cursor_key(MANIFEST, machine_id))
                        .map(ToOwned::to_owned),
                ),
                _ => {}
            }
        }
        Ok(restarted)
    }

    pub(super) fn release(&self, machine_ids: &[String]) {
        if machine_ids.is_empty() {
            return;
        }
        let mut fenced = self.lock();
        for machine_id in machine_ids {
            fenced.set(machine_id, false);
        }
    }
}

impl ConversationCache {
    /// Refuses saved card cursors of one machine, or of all, until each starts over.
    pub(crate) fn fence_card_cursors(&self, machine_id: Option<&str>) {
        let mut fenced = self.cursor_fence.lock();
        match machine_id {
            Some(machine_id) => fenced.set(machine_id, true),
            None => {
                *fenced = Fenced {
                    all: true,
                    listed: HashSet::new(),
                }
            }
        }
    }
}

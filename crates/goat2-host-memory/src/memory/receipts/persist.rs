//! Disk persistence of turn memory receipts: lazy per-thread load, atomic save and load
//! normalization.

use std::collections::{HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use goat2_contracts::{ThreadId, TurnMemoryReceipt};
use goat2_memory::MemoryError;
use goat2_memory::io::atomic_write;
use goat2_memory::paths::{resolve_no_symlinks, sanitize_slug};

use super::entries::{normalize_turn_id, push_entry_to_receipt};
use super::{MAX_RECEIPT_TURNS_PER_THREAD, RECEIPTS_DIR, TurnMemoryReceiptStore};
use crate::memory::sidecar_gc::{SidecarRetention, SidecarSweep, sweep_folder};

impl TurnMemoryReceiptStore {
    /// Spawns non-blocking atomic disk persistence of `thread_id`'s receipts under `memory_root`.
    pub fn persist_thread_receipts_async(
        self: &Arc<Self>,
        memory_root: PathBuf,
        thread_id: ThreadId,
    ) {
        self.configure_persistence_root(memory_root.clone());
        let store = Arc::clone(self);
        tokio::task::spawn_blocking(move || {
            if let Err(err) = store.save_thread_receipts(&memory_root, &thread_id) {
                tracing::debug!(
                    target: "goat2_host_memory::memory::receipts",
                    thread = %thread_id,
                    %err,
                    "failed to persist turn memory receipts"
                );
            }
        });
    }

    /// Lazy-loads persisted receipts for `thread_id` once when a persistence root is configured
    /// and the thread has not yet been loaded into RAM (e.g. after a host restart).
    /// Serialized with `disk_io_lock` so lazy reads never race concurrent cross-thread scrubs.
    pub(super) fn ensure_thread_loaded(&self, thread_id: &ThreadId) {
        let Some(root) = self.persistence_root.get() else {
            return;
        };
        // Fast path without acquiring disk_io_lock if already loaded/resident in RAM.
        {
            let mut state = self.lock_state();
            if state.loaded_threads.contains(thread_id) {
                return;
            }
            if state.threads.contains_key(thread_id) {
                state.loaded_threads.insert(thread_id.clone());
                return;
            }
        }
        let _io = self
            .disk_io_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        self.ensure_thread_loaded_under_io_lock(root, thread_id);
    }

    fn ensure_thread_loaded_under_io_lock(&self, root: &Path, thread_id: &ThreadId) {
        {
            let mut state = self.lock_state();
            if state.loaded_threads.contains(thread_id) {
                return;
            }
            if state.threads.contains_key(thread_id) {
                state.loaded_threads.insert(thread_id.clone());
                return;
            }
        }

        let loaded = match read_persisted_receipts(root, thread_id) {
            Ok(list) => list,
            Err(err) => {
                tracing::debug!(
                    target: "goat2_host_memory::memory::receipts",
                    thread = %thread_id,
                    %err,
                    "failed to lazy-load persisted turn receipts"
                );
                return;
            }
        };

        let mut state = self.lock_state();
        state.loaded_threads.insert(thread_id.clone());
        if loaded.is_empty() {
            return;
        }
        let thread = state.touch_thread(thread_id);
        // Merge any persisted turns that are not already present in RAM while keeping chronological
        // order (older persisted turns first, newer in-RAM turns after).
        let mut merged_order = VecDeque::new();
        for receipt in loaded {
            if !thread.turns.contains_key(&receipt.turn_id) {
                merged_order.push_back(receipt.turn_id.clone());
                thread.turns.insert(receipt.turn_id.clone(), receipt);
            }
        }
        for existing_turn in thread.turn_order.drain(..) {
            merged_order.push_back(existing_turn);
        }
        while merged_order.len() > MAX_RECEIPT_TURNS_PER_THREAD {
            if let Some(evicted) = merged_order.pop_front() {
                thread.turns.remove(&evicted);
            }
        }
        thread.turn_order = merged_order;
    }

    /// Persists all retained receipts for `thread_id` under
    /// `<memory_root>/.receipts/<sanitized_thread_id>.json` using symlink-safe atomic rename.
    /// Serialized by `disk_io_lock` so concurrent async flushes never overwrite a newer snapshot
    /// with an older one.
    pub fn save_thread_receipts(
        &self,
        memory_root: &Path,
        thread_id: &ThreadId,
    ) -> Result<(), MemoryError> {
        let _io = self
            .disk_io_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(root) = self.persistence_root.get() {
            self.ensure_thread_loaded_under_io_lock(root, thread_id);
        }
        let receipts: Vec<TurnMemoryReceipt> = {
            let state = self.lock_state();
            match state.threads.get(thread_id) {
                Some(thread) => thread
                    .turn_order
                    .iter()
                    .filter_map(|turn_id| thread.turns.get(turn_id).cloned())
                    .collect(),
                None => Vec::new(),
            }
        };
        let rel = receipt_rel_path(thread_id);
        let bytes = serde_json::to_vec(&receipts)?;
        atomic_write(memory_root, &rel, &bytes)
    }

    /// Removes the receipt files of idle threads (see [crate::memory::sidecar_gc]). Holds
    /// `disk_io_lock`, so no save, lazy load or forget scrub runs meanwhile, and keeps the file of
    /// every thread that is in memory now.
    pub fn sweep_persisted(
        &self,
        keep: SidecarRetention,
        now: SystemTime,
    ) -> std::io::Result<SidecarSweep> {
        let Some(root) = self.persistence_root.get() else {
            return Ok(SidecarSweep::default());
        };
        let _io = self
            .disk_io_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let in_memory: HashSet<String> = self
            .lock_state()
            .threads
            .keys()
            .map(|id| sanitize_slug(id.as_str()))
            .collect();
        sweep_folder(root, RECEIPTS_DIR, keep, now, |name, _| {
            !in_memory.contains(name)
        })
    }

    /// Loads persisted receipts for `thread_id` from
    /// `<memory_root>/.receipts/<sanitized_thread_id>.json`, enforces caps and strict thread
    /// isolation, populates the in-memory store for `thread_id`, and returns the loaded receipts.
    pub fn load_thread_receipts(
        &self,
        memory_root: &Path,
        thread_id: &ThreadId,
    ) -> Result<Vec<TurnMemoryReceipt>, MemoryError> {
        let normalized = read_persisted_receipts(memory_root, thread_id)?;

        let mut state = self.lock_state();
        state.loaded_threads.insert(thread_id.clone());
        let thread = state.touch_thread(thread_id);
        thread.turn_order.clear();
        thread.turns.clear();
        for receipt in &normalized {
            if !thread.turns.contains_key(&receipt.turn_id) {
                thread.turn_order.push_back(receipt.turn_id.clone());
            }
            thread
                .turns
                .insert(receipt.turn_id.clone(), receipt.clone());
        }

        Ok(normalized)
    }
}

fn read_persisted_receipts(
    memory_root: &Path,
    thread_id: &ThreadId,
) -> Result<Vec<TurnMemoryReceipt>, MemoryError> {
    let rel = receipt_rel_path(thread_id);
    let abs = resolve_no_symlinks(memory_root, &rel)?;
    let raw = match fs::read_to_string(&abs) {
        Ok(content) => content,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(MemoryError::Io(err)),
    };

    let parsed: Vec<TurnMemoryReceipt> = serde_json::from_str(&raw)?;
    let mut normalized: Vec<TurnMemoryReceipt> = parsed
        .into_iter()
        .filter(|r| r.thread_id == thread_id.as_str())
        .map(|r| normalize_loaded_receipt(r, thread_id))
        .collect();

    if normalized.len() > MAX_RECEIPT_TURNS_PER_THREAD {
        let drain_count = normalized.len() - MAX_RECEIPT_TURNS_PER_THREAD;
        normalized.drain(..drain_count);
    }
    Ok(normalized)
}

pub(super) fn receipt_rel_path(thread_id: &ThreadId) -> PathBuf {
    let slug = sanitize_slug(thread_id.as_str());
    Path::new(RECEIPTS_DIR).join(format!("{slug}.json"))
}

fn normalize_loaded_receipt(receipt: TurnMemoryReceipt, thread_id: &ThreadId) -> TurnMemoryReceipt {
    let now = if receipt.updated_at.trim().is_empty() {
        crate::util::now_rfc3339()
    } else {
        receipt.updated_at.clone()
    };
    let mut out = TurnMemoryReceipt {
        thread_id: thread_id.as_str().to_owned(),
        turn_id: normalize_turn_id(&receipt.turn_id),
        entries: Vec::new(),
        recalled_ids: Vec::new(),
        written_ids: Vec::new(),
        truncated: receipt.truncated,
        incomplete: receipt.incomplete,
        updated_at: now.clone(),
    };
    for entry in receipt.entries {
        push_entry_to_receipt(&mut out, entry, &now);
    }
    // Merged entries keep their other chunk ids only in the id lists; carry them over so
    // forget scrubbing by id keeps finding them after a restart.
    for id in receipt.recalled_ids {
        if !out.recalled_ids.contains(&id) {
            out.recalled_ids.push(id);
        }
    }
    for id in receipt.written_ids {
        if !out.written_ids.contains(&id) {
            out.written_ids.push(id);
        }
    }
    out.updated_at = now;
    out
}

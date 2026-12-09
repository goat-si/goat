//! Forget scrubbing of retained receipts: drops forgotten excerpts and identifiers in memory and on disk.

use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::path::PathBuf;

use goat2_contracts::ThreadId;
use goat2_contracts::TurnMemoryEntryKind;
use goat2_contracts::TurnMemoryReceipt;
use goat2_memory::io::atomic_write;
use goat2_memory::paths::resolve_no_symlinks;

use super::persist::receipt_rel_path;
use super::{RECEIPTS_DIR, TurnMemoryReceiptStore};

impl TurnMemoryReceiptStore {
    /// Scrubs excerpts and matching IDs from retained receipts for `thread_id` after a forget
    /// operation so forgotten content does not linger in in-memory or persisted turn receipts.
    pub fn scrub_forgotten(
        &self,
        thread_id: &ThreadId,
        forgotten_memory_id: Option<&str>,
        removed_files: &[String],
        updated_files: &[String],
    ) {
        self.scrub_forgotten_with_sentence(
            thread_id,
            forgotten_memory_id,
            None,
            removed_files,
            updated_files,
        );
    }

    /// Scrubs excerpts and matching IDs for one thread (including optional sentence match).
    pub fn scrub_forgotten_with_sentence(
        &self,
        thread_id: &ThreadId,
        forgotten_memory_id: Option<&str>,
        sentence: Option<&str>,
        removed_files: &[String],
        updated_files: &[String],
    ) {
        let target_mem_id = forgotten_memory_id.map(str::trim).filter(|s| !s.is_empty());
        let target_sentence = sentence
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_lowercase);
        if target_mem_id.is_none()
            && target_sentence.is_none()
            && removed_files.is_empty()
            && updated_files.is_empty()
        {
            return;
        }
        self.ensure_thread_loaded(thread_id);
        let mut scrubbed_any = false;
        {
            let mut state = self.lock_state();
            let Some(thread) = state.threads.get_mut(thread_id) else {
                return;
            };
            for receipt in thread.turns.values_mut() {
                if scrub_receipt_in_place(
                    receipt,
                    target_mem_id,
                    target_sentence.as_deref(),
                    removed_files,
                    updated_files,
                ) {
                    scrubbed_any = true;
                }
            }
        }
        if scrubbed_any && let Some(root) = self.persistence_root.get() {
            let _ = self.save_thread_receipts(root, thread_id);
        }
    }

    /// Scrubs forgotten excerpts and IDs across EVERY thread in RAM AND every persisted
    /// `<memory_root>/.receipts/*.json` file on disk (even for threads not currently loaded in
    /// RAM). Used by UI forget, MCP forget, remote Pen 2 `Forget` ops, snapshot tombstones, and
    /// episodic retention pruning so forgotten text never lingers on disk.
    pub fn scrub_forgotten_all_threads(
        &self,
        forgotten_memory_id: Option<&str>,
        sentence: Option<&str>,
        removed_files: &[String],
        updated_files: &[String],
    ) {
        let target_mem_id = forgotten_memory_id.map(str::trim).filter(|s| !s.is_empty());
        let target_sentence = sentence
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_lowercase);
        if target_mem_id.is_none()
            && target_sentence.is_none()
            && removed_files.is_empty()
            && updated_files.is_empty()
        {
            return;
        }

        let _io = self
            .disk_io_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        // 1. Scrub all threads currently resident in RAM and track which ones changed.
        let mut dirty_ram_threads: Vec<(ThreadId, Vec<TurnMemoryReceipt>)> = Vec::new();
        {
            let mut state = self.lock_state();
            for (tid, thread) in &mut state.threads {
                let mut changed = false;
                for receipt in thread.turns.values_mut() {
                    if scrub_receipt_in_place(
                        receipt,
                        target_mem_id,
                        target_sentence.as_deref(),
                        removed_files,
                        updated_files,
                    ) {
                        changed = true;
                    }
                }
                if changed {
                    let ordered: Vec<TurnMemoryReceipt> = thread
                        .turn_order
                        .iter()
                        .filter_map(|turn_id| thread.turns.get(turn_id).cloned())
                        .collect();
                    dirty_ram_threads.push((tid.clone(), ordered));
                }
            }
        }

        let Some(root) = self.persistence_root.get() else {
            return;
        };

        // Persist scrubbed RAM threads first.
        let mut persisted_rel_paths: HashSet<PathBuf> = HashSet::new();
        for (tid, receipts) in dirty_ram_threads {
            let rel = receipt_rel_path(&tid);
            if let Ok(bytes) = serde_json::to_vec_pretty(&receipts)
                && atomic_write(root, &rel, &bytes).is_ok()
            {
                persisted_rel_paths.insert(rel);
            }
        }

        // 2. Scan `<memory_root>/.receipts/*.json` for persisted threads not currently in RAM.
        let Ok(receipts_dir) = resolve_no_symlinks(root, Path::new(RECEIPTS_DIR)) else {
            return;
        };
        let Ok(entries) = fs::read_dir(&receipts_dir) else {
            return;
        };
        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_symlink() || !ft.is_file() {
                continue;
            }
            let Some(fname) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if !fname.ends_with(".json") || fname.starts_with('.') {
                continue;
            }
            let rel = PathBuf::from(RECEIPTS_DIR).join(&fname);
            if persisted_rel_paths.contains(&rel) {
                continue;
            }
            let Ok(abs) = resolve_no_symlinks(root, &rel) else {
                continue;
            };
            let Ok(raw) = fs::read_to_string(&abs) else {
                continue;
            };
            let Ok(mut list) = serde_json::from_str::<Vec<TurnMemoryReceipt>>(&raw) else {
                continue;
            };
            let mut changed = false;
            for receipt in &mut list {
                if scrub_receipt_in_place(
                    receipt,
                    target_mem_id,
                    target_sentence.as_deref(),
                    removed_files,
                    updated_files,
                ) {
                    changed = true;
                }
            }
            if changed && let Ok(bytes) = serde_json::to_vec_pretty(&list) {
                let _ = atomic_write(root, &rel, &bytes);
            }
        }
    }
}

fn scrub_receipt_in_place(
    receipt: &mut TurnMemoryReceipt,
    target_mem_id: Option<&str>,
    target_sentence_lower: Option<&str>,
    removed_files: &[String],
    updated_files: &[String],
) -> bool {
    let mut scrubbed_any = false;
    for entry in &mut receipt.entries {
        if entry.kind == TurnMemoryEntryKind::Forgotten {
            continue;
        }
        let matches_mem = target_mem_id.is_some() && entry.memory_id.as_deref() == target_mem_id;
        let matches_path = entry.path.as_deref().is_some_and(|p| {
            let base = p.split('#').next().unwrap_or(p);
            removed_files.iter().any(|r| r == p || r == base)
                || updated_files.iter().any(|u| u == p || u == base)
        });
        let matches_sentence = target_sentence_lower.is_some_and(|needle| {
            entry
                .excerpt
                .as_deref()
                .is_some_and(|ex| ex.to_lowercase().contains(needle))
                || entry
                    .query
                    .as_deref()
                    .is_some_and(|q| q.to_lowercase().contains(needle))
        });
        if matches_mem || matches_path || matches_sentence {
            if entry.excerpt.take().is_some() {
                scrubbed_any = true;
            }
            if matches_sentence && entry.query.take().is_some() {
                scrubbed_any = true;
            }
        }
    }
    if let Some(mid) = target_mem_id {
        let before = receipt.recalled_ids.len();
        receipt.recalled_ids.retain(|id| id != mid);
        if receipt.recalled_ids.len() != before {
            scrubbed_any = true;
        }
    }
    if !removed_files.is_empty() {
        let before = receipt.recalled_ids.len();
        receipt.recalled_ids.retain(|id| {
            let base = id.split(':').next().unwrap_or(id);
            !removed_files.iter().any(|r| r == id || r == base)
        });
        if receipt.recalled_ids.len() != before {
            scrubbed_any = true;
        }
    }
    scrubbed_any
}

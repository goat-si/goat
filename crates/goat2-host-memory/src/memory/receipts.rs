//! Structured per-turn memory provenance receipts.
//!
//! Tracks every memory interaction during a turn (automatic context injection,
//! search recalls, explicit file reads, durable writes, and forget tombstones)
//! in a bounded, thread-safe, per-thread isolated store with optional atomic
//! disk persistence and UI envelope serialization.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};

use goat2_contracts::{
    MemoryFileDocument, MemoryForgetResult, MemorySearchHit, ThreadId, TurnMemoryEntryKind,
    TurnMemoryReceipt, TurnMemoryReceiptEntry,
};
use goat2_memory::paths::resolve_no_symlinks;
use serde_json::Value;

use self::entries::{
    clean_opt_str, file_kind_label, first_excerpt_line, normalize_turn_id, push_entry_to_receipt,
    resolve_turn_id_from_thread,
};
pub use self::entries::{to_turn_memory_envelope, truncate_excerpt};
use self::persist::receipt_rel_path;

/// Maximum number of provenance entries kept on a single turn receipt.
pub const MAX_RECEIPT_ENTRIES_PER_TURN: usize = 64;

/// Maximum number of Unicode scalar values kept in any receipt entry excerpt.
pub const MAX_RECEIPT_EXCERPT_CHARS: usize = 240;

/// Maximum number of Unicode scalar values kept in a receipt entry's query field.
pub const MAX_RECEIPT_QUERY_CHARS: usize = 256;

/// Maximum number of Unicode scalar values kept in a receipt entry's path, source, or ID fields.
pub const MAX_RECEIPT_PATH_CHARS: usize = 512;

/// Maximum number of turn receipts retained per thread.
pub const MAX_RECEIPT_TURNS_PER_THREAD: usize = 64;

/// Maximum number of distinct threads retained in memory simultaneously.
pub const MAX_RECEIPT_THREADS: usize = 256;

/// Fallback turn identifier used when no active turn is bound to a thread.
pub const DEFAULT_TURN_ID: &str = "default";

const RECEIPTS_DIR: &str = ".receipts";

#[derive(Debug, Default)]
struct ThreadReceiptState {
    active_turn: Option<String>,
    turn_order: VecDeque<String>,
    turns: HashMap<String, TurnMemoryReceipt>,
    last_seq: u64,
}

impl ThreadReceiptState {
    fn get_or_create_turn(
        &mut self,
        thread_id: &ThreadId,
        turn_id: &str,
        now: &str,
    ) -> &mut TurnMemoryReceipt {
        if !self.turns.contains_key(turn_id) {
            while self.turn_order.len() >= MAX_RECEIPT_TURNS_PER_THREAD {
                if let Some(evicted) = self.turn_order.pop_front() {
                    self.turns.remove(&evicted);
                }
            }
            self.turn_order.push_back(turn_id.to_owned());
            self.turns.insert(
                turn_id.to_owned(),
                TurnMemoryReceipt {
                    thread_id: thread_id.as_str().to_owned(),
                    turn_id: turn_id.to_owned(),
                    entries: Vec::new(),
                    recalled_ids: Vec::new(),
                    written_ids: Vec::new(),
                    truncated: false,
                    incomplete: false,
                    updated_at: now.to_owned(),
                },
            );
        }
        self.turns
            .get_mut(turn_id)
            .expect("turn receipt must exist after insertion")
    }
}

#[derive(Debug, Default)]
struct ReceiptState {
    threads: HashMap<ThreadId, ThreadReceiptState>,
    loaded_threads: HashSet<ThreadId>,
    next_seq: u64,
}

impl ReceiptState {
    fn touch_thread(&mut self, thread_id: &ThreadId) -> &mut ThreadReceiptState {
        self.next_seq = self.next_seq.saturating_add(1);
        let seq = self.next_seq;

        if !self.threads.contains_key(thread_id) {
            while self.threads.len() >= MAX_RECEIPT_THREADS {
                let oldest = self
                    .threads
                    .iter()
                    .min_by_key(|(_, st)| st.last_seq)
                    .map(|(tid, _)| tid.clone());
                if let Some(evict_tid) = oldest {
                    self.threads.remove(&evict_tid);
                    self.loaded_threads.remove(&evict_tid);
                } else {
                    break;
                }
            }
            self.threads.insert(
                thread_id.clone(),
                ThreadReceiptState {
                    last_seq: seq,
                    ..ThreadReceiptState::default()
                },
            );
        }

        let st = self
            .threads
            .get_mut(thread_id)
            .expect("thread state must exist after insertion");
        st.last_seq = seq;
        st
    }
}

/// Structured item passed to [`TurnMemoryReceiptStore::record_recalled_items`] for automatic
/// per-turn `<recalled_memories>` injection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecalledReceiptItem {
    pub memory_id: Option<String>,
    pub path: String,
    pub scope: String,
    pub excerpt: String,
    pub revision_id: Option<String>,
}

/// Bounded, thread-safe in-memory store of structured per-turn memory receipts with optional
/// atomic disk persistence and lazy reload under `<memory_root>/.receipts/`.
#[derive(Debug, Default)]
pub struct TurnMemoryReceiptStore {
    state: Mutex<ReceiptState>,
    disk_io_lock: Mutex<()>,
    persistence_root: OnceLock<PathBuf>,
}

impl TurnMemoryReceiptStore {
    /// Creates an empty receipt store.
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a receipt store bound to `memory_root` for lazy-loading and atomic persistence.
    pub fn with_memory_root(memory_root: PathBuf) -> Self {
        let store = Self::default();
        let _ = store.persistence_root.set(memory_root);
        store
    }

    /// Idempotently configures the backing `memory_root` used for lazy-loading and persistence.
    pub fn configure_persistence_root(&self, memory_root: impl Into<PathBuf>) {
        let _ = self.persistence_root.set(memory_root.into());
    }

    /// Returns the configured persistence root, if any.
    pub fn persistence_root(&self) -> Option<&Path> {
        self.persistence_root.get().map(PathBuf::as_path)
    }

    /// Returns `true` when `thread_id` currently has at least one recorded turn receipt in RAM.
    pub fn has_receipts(&self, thread_id: &ThreadId) -> bool {
        let state = self.lock_state();
        state
            .threads
            .get(thread_id)
            .is_some_and(|t| !t.turns.is_empty())
    }

    fn lock_state(&self) -> MutexGuard<'_, ReceiptState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Binds `turn_id` as the active turn for `thread_id`.
    pub fn begin_turn(&self, thread_id: &ThreadId, turn_id: impl Into<String>) {
        self.ensure_thread_loaded(thread_id);
        let normalized = normalize_turn_id(&turn_id.into());
        let mut state = self.lock_state();
        let thread = state.touch_thread(thread_id);
        thread.active_turn = Some(normalized);
    }

    /// Clears the active turn binding for `thread_id` without removing recorded receipts.
    pub fn end_turn(&self, thread_id: &ThreadId) {
        let mut state = self.lock_state();
        if let Some(thread) = state.threads.get_mut(thread_id) {
            thread.active_turn = None;
        }
    }

    /// Returns the currently bound active turn for `thread_id`, if any.
    pub fn active_turn(&self, thread_id: &ThreadId) -> Option<String> {
        let state = self.lock_state();
        state
            .threads
            .get(thread_id)
            .and_then(|thread| thread.active_turn.clone())
    }

    /// Records a single entry against an explicit `turn_id` for `thread_id`.
    pub fn record_entry(&self, thread_id: &ThreadId, turn_id: &str, entry: TurnMemoryReceiptEntry) {
        self.ensure_thread_loaded(thread_id);
        let normalized_turn = normalize_turn_id(turn_id);
        let now = crate::util::now_rfc3339();
        let mut state = self.lock_state();
        let thread = state.touch_thread(thread_id);
        let receipt = thread.get_or_create_turn(thread_id, &normalized_turn, &now);
        push_entry_to_receipt(receipt, entry, &now);
    }

    /// Records a single entry against `thread_id`'s active turn, falling back to `"default"`.
    pub fn record_for_active_or_default(
        &self,
        thread_id: &ThreadId,
        entry: TurnMemoryReceiptEntry,
    ) {
        self.ensure_thread_loaded(thread_id);
        let now = crate::util::now_rfc3339();
        let mut state = self.lock_state();
        let thread = state.touch_thread(thread_id);
        let turn_id = resolve_turn_id_from_thread(thread, None);
        let receipt = thread.get_or_create_turn(thread_id, &turn_id, &now);
        push_entry_to_receipt(receipt, entry, &now);
    }

    /// Marks the specified (or active/default) turn receipt as incomplete.
    pub fn mark_incomplete(&self, thread_id: &ThreadId, turn_id: Option<&str>) {
        self.ensure_thread_loaded(thread_id);
        let now = crate::util::now_rfc3339();
        let mut state = self.lock_state();
        let thread = state.touch_thread(thread_id);
        let resolved_turn = resolve_turn_id_from_thread(thread, turn_id);
        let receipt = thread.get_or_create_turn(thread_id, &resolved_turn, &now);
        receipt.incomplete = true;
        receipt.updated_at = now;
    }

    /// Records automatically provided context memory sources for a turn.
    pub fn record_provided(
        &self,
        thread_id: &ThreadId,
        turn_id: Option<&str>,
        sources: &[String],
        excerpt: Option<&str>,
    ) {
        let clean_sources: Vec<String> = sources
            .iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .collect();
        let clean_excerpt = excerpt
            .map(|e| truncate_excerpt(e, MAX_RECEIPT_EXCERPT_CHARS))
            .filter(|e| !e.is_empty());

        if clean_sources.is_empty() && clean_excerpt.is_none() {
            return;
        }

        self.ensure_thread_loaded(thread_id);
        let now = crate::util::now_rfc3339();
        let mut state = self.lock_state();
        let thread = state.touch_thread(thread_id);
        let resolved_turn = resolve_turn_id_from_thread(thread, turn_id);
        let receipt = thread.get_or_create_turn(thread_id, &resolved_turn, &now);

        if clean_sources.is_empty() {
            push_entry_to_receipt(
                receipt,
                TurnMemoryReceiptEntry {
                    id: crate::util::new_id("tmr"),
                    kind: TurnMemoryEntryKind::Provided,
                    memory_id: None,
                    path: None,
                    scope: Some("context".to_owned()),
                    source: Some("context".to_owned()),
                    query: None,
                    excerpt: clean_excerpt,
                    revision_id: None,
                    recorded_at: now.clone(),
                },
                &now,
            );
            return;
        }

        for src in clean_sources {
            push_entry_to_receipt(
                receipt,
                TurnMemoryReceiptEntry {
                    id: crate::util::new_id("tmr"),
                    kind: TurnMemoryEntryKind::Provided,
                    memory_id: None,
                    path: Some(src.clone()),
                    scope: Some("context".to_owned()),
                    source: Some(src),
                    query: None,
                    excerpt: clean_excerpt.clone(),
                    revision_id: None,
                    recorded_at: now.clone(),
                },
                &now,
            );
        }
    }

    /// Records memory search hits (and optional incompleteness) for a turn.
    pub fn record_search(
        &self,
        thread_id: &ThreadId,
        turn_id: Option<&str>,
        query: &str,
        scope: Option<&str>,
        hits: &[MemorySearchHit],
        incomplete: bool,
    ) {
        if hits.is_empty() && !incomplete {
            return;
        }

        self.ensure_thread_loaded(thread_id);
        let now = crate::util::now_rfc3339();
        let clean_query = clean_opt_str(Some(query));
        let clean_scope = clean_opt_str(scope);
        let mut state = self.lock_state();
        let thread = state.touch_thread(thread_id);
        let resolved_turn = resolve_turn_id_from_thread(thread, turn_id);
        let receipt = thread.get_or_create_turn(thread_id, &resolved_turn, &now);

        if incomplete {
            receipt.incomplete = true;
            receipt.updated_at = now.clone();
        }

        for hit in hits {
            let entry_scope = clean_scope
                .clone()
                .or_else(|| Some(file_kind_label(hit.kind).to_owned()));
            push_entry_to_receipt(
                receipt,
                TurnMemoryReceiptEntry {
                    id: crate::util::new_id("tmr"),
                    kind: TurnMemoryEntryKind::Recalled,
                    memory_id: None,
                    path: Some(hit.path.clone()),
                    scope: entry_scope,
                    source: Some(hit.path.clone()),
                    query: clean_query.clone(),
                    excerpt: clean_opt_str(Some(&hit.excerpt)),
                    revision_id: clean_opt_str(Some(&hit.revision)),
                    recorded_at: now.clone(),
                },
                &now,
            );
        }
    }

    /// Records automatically injected `<recalled_memories>` items for a turn with explicit
    /// per-item chunk IDs, scope (`shared` or `bot:<id>`), path, excerpt, and revision.
    pub fn record_recalled_items(
        &self,
        thread_id: &ThreadId,
        turn_id: Option<&str>,
        query: &str,
        items: &[RecalledReceiptItem],
        incomplete: bool,
    ) {
        if items.is_empty() && !incomplete {
            return;
        }

        self.ensure_thread_loaded(thread_id);
        let now = crate::util::now_rfc3339();
        let clean_query = clean_opt_str(Some(query));
        let mut state = self.lock_state();
        let thread = state.touch_thread(thread_id);
        let resolved_turn = resolve_turn_id_from_thread(thread, turn_id);
        let receipt = thread.get_or_create_turn(thread_id, &resolved_turn, &now);

        if incomplete {
            receipt.incomplete = true;
            receipt.updated_at = now.clone();
        }

        for item in items {
            push_entry_to_receipt(
                receipt,
                TurnMemoryReceiptEntry {
                    id: crate::util::new_id("tmr"),
                    kind: TurnMemoryEntryKind::Recalled,
                    memory_id: clean_opt_str(item.memory_id.as_deref()),
                    path: clean_opt_str(Some(&item.path)),
                    scope: clean_opt_str(Some(&item.scope)),
                    source: clean_opt_str(Some(&item.path)),
                    query: clean_query.clone(),
                    excerpt: clean_opt_str(Some(&item.excerpt)),
                    revision_id: clean_opt_str(item.revision_id.as_deref()),
                    recorded_at: now.clone(),
                },
                &now,
            );
        }
    }

    /// Records an explicit memory file read for a turn.
    pub fn record_read(
        &self,
        thread_id: &ThreadId,
        turn_id: Option<&str>,
        doc: &MemoryFileDocument,
    ) {
        self.ensure_thread_loaded(thread_id);
        let now = crate::util::now_rfc3339();
        let snippet = first_excerpt_line(&doc.content);
        let mut state = self.lock_state();
        let thread = state.touch_thread(thread_id);
        let resolved_turn = resolve_turn_id_from_thread(thread, turn_id);
        let receipt = thread.get_or_create_turn(thread_id, &resolved_turn, &now);

        push_entry_to_receipt(
            receipt,
            TurnMemoryReceiptEntry {
                id: crate::util::new_id("tmr"),
                kind: TurnMemoryEntryKind::Read,
                memory_id: None,
                path: Some(doc.path.clone()),
                scope: Some(file_kind_label(doc.kind).to_owned()),
                source: Some(doc.path.clone()),
                query: None,
                excerpt: snippet,
                revision_id: clean_opt_str(Some(&doc.revision)),
                recorded_at: now.clone(),
            },
            &now,
        );
    }

    /// Records a durable memory write or edit for a turn.
    #[allow(clippy::too_many_arguments)]
    pub fn record_write(
        &self,
        thread_id: &ThreadId,
        turn_id: Option<&str>,
        memory_id: Option<&str>,
        path: &str,
        scope: Option<&str>,
        revision: &str,
        excerpt: Option<&str>,
    ) {
        self.ensure_thread_loaded(thread_id);
        let now = crate::util::now_rfc3339();
        let clean_path = clean_opt_str(Some(path));
        let mut state = self.lock_state();
        let thread = state.touch_thread(thread_id);
        let resolved_turn = resolve_turn_id_from_thread(thread, turn_id);
        let receipt = thread.get_or_create_turn(thread_id, &resolved_turn, &now);

        push_entry_to_receipt(
            receipt,
            TurnMemoryReceiptEntry {
                id: crate::util::new_id("tmr"),
                kind: TurnMemoryEntryKind::Write,
                memory_id: clean_opt_str(memory_id),
                path: clean_path.clone(),
                scope: clean_opt_str(scope),
                source: clean_path,
                query: None,
                excerpt: clean_opt_str(excerpt),
                revision_id: clean_opt_str(Some(revision)),
                recorded_at: now.clone(),
            },
            &now,
        );
    }

    /// Records a memory forget / tombstone operation for a turn.
    pub fn record_forget(
        &self,
        thread_id: &ThreadId,
        turn_id: Option<&str>,
        res: &MemoryForgetResult,
    ) {
        if res.noop
            && res.tombstone_id.trim().is_empty()
            && res.removed_files.is_empty()
            && res.updated_files.is_empty()
        {
            return;
        }

        let now = crate::util::now_rfc3339();
        let primary_path = res
            .removed_files
            .first()
            .or_else(|| res.updated_files.first())
            .cloned();
        let memory_id = clean_opt_str(Some(&res.tombstone_id));
        let source = primary_path.clone().or_else(|| memory_id.clone());
        let summary = if res.noop {
            "No matching memory entries removed".to_owned()
        } else {
            format!(
                "Removed {} file(s), updated {} file(s)",
                res.removed_files.len(),
                res.updated_files.len()
            )
        };

        self.ensure_thread_loaded(thread_id);
        let mut state = self.lock_state();
        let thread = state.touch_thread(thread_id);
        let resolved_turn = resolve_turn_id_from_thread(thread, turn_id);
        let receipt = thread.get_or_create_turn(thread_id, &resolved_turn, &now);

        push_entry_to_receipt(
            receipt,
            TurnMemoryReceiptEntry {
                id: crate::util::new_id("tmr"),
                kind: TurnMemoryEntryKind::Forgotten,
                memory_id,
                path: primary_path,
                scope: None,
                source,
                query: None,
                excerpt: Some(summary),
                revision_id: None,
                recorded_at: now.clone(),
            },
            &now,
        );
    }

    /// Returns the receipt for a specific `(thread_id, turn_id)` pair (lazy-loading from disk
    /// when a persistence root is configured).
    pub fn receipt_for_turn(
        &self,
        thread_id: &ThreadId,
        turn_id: &str,
    ) -> Option<TurnMemoryReceipt> {
        self.ensure_thread_loaded(thread_id);
        let normalized = normalize_turn_id(turn_id);
        let state = self.lock_state();
        state
            .threads
            .get(thread_id)
            .and_then(|thread| thread.turns.get(&normalized))
            .cloned()
    }

    /// Returns the most recently recorded turn receipt for `thread_id` (lazy-loading from disk
    /// when a persistence root is configured).
    pub fn latest_receipt(&self, thread_id: &ThreadId) -> Option<TurnMemoryReceipt> {
        self.ensure_thread_loaded(thread_id);
        let state = self.lock_state();
        let thread = state.threads.get(thread_id)?;
        let latest_turn = thread.turn_order.back()?;
        thread.turns.get(latest_turn).cloned()
    }

    /// Returns all retained turn receipts for `thread_id` in chronological order (lazy-loading
    /// from disk when a persistence root is configured).
    pub fn receipts_for_thread(&self, thread_id: &ThreadId) -> Vec<TurnMemoryReceipt> {
        self.ensure_thread_loaded(thread_id);
        let state = self.lock_state();
        let Some(thread) = state.threads.get(thread_id) else {
            return Vec::new();
        };
        thread
            .turn_order
            .iter()
            .filter_map(|turn_id| thread.turns.get(turn_id).cloned())
            .collect()
    }

    /// Returns the most recent turn receipt for `thread_id` wrapped in the timeline
    /// `{ "turnMemory": ... }` UI envelope.
    pub fn latest_turn_memory_envelope(&self, thread_id: &ThreadId) -> Option<Value> {
        self.latest_receipt(thread_id)
            .as_ref()
            .map(to_turn_memory_envelope)
    }

    /// Returns all retained turn receipts for `thread_id` wrapped in timeline
    /// `{ "turnMemory": ... }` UI envelopes in chronological order.
    pub fn turn_memory_envelopes_for_thread(&self, thread_id: &ThreadId) -> Vec<Value> {
        self.receipts_for_thread(thread_id)
            .iter()
            .map(to_turn_memory_envelope)
            .collect()
    }

    /// Removes all receipts and active-turn state for `thread_id` (and deletes any persisted
    /// receipt file under the configured persistence root).
    pub fn clear_thread(&self, thread_id: &ThreadId) {
        let _io = self
            .disk_io_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        {
            let mut state = self.lock_state();
            state.threads.remove(thread_id);
            state.loaded_threads.insert(thread_id.clone());
        }
        if let Some(root) = self.persistence_root.get() {
            let rel = receipt_rel_path(thread_id);
            if let Ok(abs) = resolve_no_symlinks(root, &rel) {
                let _ = fs::remove_file(abs);
            }
        }
    }
}

mod entries;
mod persist;
mod scrub;

#[cfg(test)]
mod tests;

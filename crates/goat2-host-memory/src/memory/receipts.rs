//! Structured per-turn memory provenance receipts.
//!
//! Tracks every memory interaction during a turn (automatic context injection,
//! search recalls, explicit file reads, durable writes, and forget tombstones)
//! in a bounded, thread-safe, per-thread isolated store with optional atomic
//! disk persistence and UI envelope serialization.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use goat2_contracts::{
    MemoryFileDocument, MemoryFileKind, MemoryForgetResult, MemorySearchHit, ThreadId,
    TurnMemoryEntryKind, TurnMemoryReceipt, TurnMemoryReceiptEntry,
};
use goat2_memory::MemoryError;
use goat2_memory::io::atomic_write;
use goat2_memory::paths::{resolve_no_symlinks, sanitize_slug};
use serde_json::{Value, json};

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
                tracing::debug!(thread = %thread_id, %err, "failed to persist turn memory receipts");
            }
        });
    }

    /// Lazy-loads persisted receipts for `thread_id` once when a persistence root is configured
    /// and the thread has not yet been loaded into RAM (e.g. after a host restart).
    /// Serialized with `disk_io_lock` so lazy reads never race concurrent cross-thread scrubs.
    fn ensure_thread_loaded(&self, thread_id: &ThreadId) {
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
                tracing::debug!(thread = %thread_id, %err, "failed to lazy-load persisted turn receipts");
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
        let bytes = serde_json::to_vec_pretty(&receipts)?;
        atomic_write(memory_root, &rel, &bytes)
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

/// Wraps a [`TurnMemoryReceipt`] in the `{ "turnMemory": ... }` envelope consumed by the UI.
pub fn to_turn_memory_envelope(receipt: &TurnMemoryReceipt) -> Value {
    json!({ "turnMemory": receipt })
}

/// Truncates `input` safely on a UTF-8 character boundary to at most `max_chars` Unicode scalar
/// values, appending an ellipsis when content was shortened.
pub fn truncate_excerpt(input: &str, max_chars: usize) -> String {
    let trimmed = input.trim();
    if max_chars == 0 || trimmed.is_empty() {
        return String::new();
    }
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_owned();
    }
    if max_chars == 1 {
        return "…".to_owned();
    }
    let keep = max_chars - 1;
    let byte_end = trimmed
        .char_indices()
        .nth(keep)
        .map_or(trimmed.len(), |(idx, _)| idx);
    let mut out = trimmed[..byte_end].trim_end().to_owned();
    out.push('…');
    out
}

fn receipt_rel_path(thread_id: &ThreadId) -> PathBuf {
    let slug = sanitize_slug(thread_id.as_str());
    Path::new(RECEIPTS_DIR).join(format!("{slug}.json"))
}

fn normalize_turn_id(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        DEFAULT_TURN_ID.to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn resolve_turn_id_from_thread(thread: &ThreadReceiptState, explicit: Option<&str>) -> String {
    if let Some(raw) = explicit {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return trimmed.to_owned();
        }
    }
    thread
        .active_turn
        .clone()
        .unwrap_or_else(|| DEFAULT_TURN_ID.to_owned())
}

fn clean_opt_str(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

fn first_excerpt_line(content: &str) -> Option<String> {
    let line = content
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && *line != "---")?;
    let truncated = truncate_excerpt(line, MAX_RECEIPT_EXCERPT_CHARS);
    (!truncated.is_empty()).then_some(truncated)
}

fn file_kind_label(kind: MemoryFileKind) -> &'static str {
    match kind {
        MemoryFileKind::L1 => "l1",
        MemoryFileKind::Project => "project",
        MemoryFileKind::Machine => "machine",
        MemoryFileKind::Company => "company",
        MemoryFileKind::Concept => "concept",
        MemoryFileKind::Agent => "agent",
        MemoryFileKind::People => "people",
        MemoryFileKind::Site => "site",
        MemoryFileKind::Bot => "bot",
        MemoryFileKind::Routine => "routine",
        MemoryFileKind::Thread => "thread",
        MemoryFileKind::Episodic => "episodic",
        MemoryFileKind::Conflict => "conflict",
        MemoryFileKind::Tombstone => "tombstone",
    }
}

fn entry_reference_id(entry: &TurnMemoryReceiptEntry) -> String {
    entry
        .memory_id
        .as_deref()
        .or(entry.path.as_deref())
        .or(entry.source.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_else(|| entry.id.clone(), ToOwned::to_owned)
}

fn normalize_entry(mut entry: TurnMemoryReceiptEntry, now: &str) -> TurnMemoryReceiptEntry {
    if entry.id.trim().is_empty() {
        entry.id = crate::util::new_id("tmr");
    } else {
        entry.id = entry.id.trim().to_owned();
    }
    if entry.recorded_at.trim().is_empty() {
        entry.recorded_at = now.to_owned();
    }
    entry.memory_id = clean_bounded_opt_str(entry.memory_id.as_deref(), MAX_RECEIPT_PATH_CHARS);
    entry.path = clean_bounded_opt_str(entry.path.as_deref(), MAX_RECEIPT_PATH_CHARS);
    entry.scope = clean_bounded_opt_str(entry.scope.as_deref(), MAX_RECEIPT_QUERY_CHARS);
    entry.source = clean_bounded_opt_str(entry.source.as_deref(), MAX_RECEIPT_PATH_CHARS);
    entry.query = clean_bounded_opt_str(entry.query.as_deref(), MAX_RECEIPT_QUERY_CHARS);
    entry.revision_id =
        clean_bounded_opt_str(entry.revision_id.as_deref(), MAX_RECEIPT_QUERY_CHARS);
    entry.excerpt = entry
        .excerpt
        .as_deref()
        .map(|text| truncate_excerpt(text, MAX_RECEIPT_EXCERPT_CHARS))
        .filter(|text| !text.is_empty());
    entry
}

fn clean_bounded_opt_str(value: Option<&str>, max_chars: usize) -> Option<String> {
    let raw = clean_opt_str(value)?;
    let bounded = truncate_excerpt(&raw, max_chars);
    (!bounded.is_empty()).then_some(bounded)
}

fn push_entry_to_receipt(
    receipt: &mut TurnMemoryReceipt,
    entry: TurnMemoryReceiptEntry,
    now: &str,
) {
    let entry = normalize_entry(entry, now);
    receipt.updated_at = now.to_owned();

    if let Some(existing) = find_same_memory(receipt, &entry) {
        let ref_id = entry_reference_id(&entry);
        merge_same_memory(&mut receipt.entries[existing], entry);
        if !receipt.recalled_ids.contains(&ref_id) {
            receipt.recalled_ids.push(ref_id);
        }
        return;
    }

    if receipt.entries.len() >= MAX_RECEIPT_ENTRIES_PER_TURN {
        receipt.truncated = true;
        return;
    }

    let ref_id = entry_reference_id(&entry);
    match entry.kind {
        TurnMemoryEntryKind::Recalled
        | TurnMemoryEntryKind::Provided
        | TurnMemoryEntryKind::Read => {
            if !receipt.recalled_ids.contains(&ref_id) {
                receipt.recalled_ids.push(ref_id);
            }
        }
        TurnMemoryEntryKind::Write | TurnMemoryEntryKind::Forgotten => {
            if !receipt.written_ids.contains(&ref_id) {
                receipt.written_ids.push(ref_id);
            }
        }
    }

    receipt.entries.push(entry);
}

/// The memory file a `Recalled` or `Provided` entry points at: its path (else source) without
/// the `#L<line>` chunk anchor. Paths are memory-root relative (`bots/<id>/...` for bot memory),
/// so scope labels, which differ by producer, are not part of the identity.
fn shown_memory_identity(entry: &TurnMemoryReceiptEntry) -> Option<&str> {
    if !matches!(
        entry.kind,
        TurnMemoryEntryKind::Recalled | TurnMemoryEntryKind::Provided
    ) {
        return None;
    }
    let raw = entry.path.as_deref().or(entry.source.as_deref())?;
    let base = match raw.rsplit_once("#L") {
        Some((base, line)) if !line.is_empty() && line.bytes().all(|b| b.is_ascii_digit()) => base,
        _ => raw,
    };
    (!base.is_empty()).then_some(base)
}

/// Index of the entry already showing the same memory file this turn, if any. Repeated
/// `memory.search` hits, several hits or recall chunks in one file, and a recall of a file that
/// was already provided as context all count as one memory.
fn find_same_memory(receipt: &TurnMemoryReceipt, entry: &TurnMemoryReceiptEntry) -> Option<usize> {
    let identity = shown_memory_identity(entry)?;
    receipt
        .entries
        .iter()
        .position(|existing| shown_memory_identity(existing) == Some(identity))
}

/// Fills gaps in the first entry for a memory from a repeat. The excerpt moves only between
/// entries with the same `memory_id` (both absent counts as the same) and the id itself never
/// moves, so an entry never holds text under an id that text does not belong to and forget
/// scrubbing by `memory_id` stays exact (the repeat's id still lands in `recalled_ids`).
fn merge_same_memory(existing: &mut TurnMemoryReceiptEntry, repeat: TurnMemoryReceiptEntry) {
    if existing.excerpt.is_none() && existing.memory_id == repeat.memory_id {
        existing.excerpt = repeat.excerpt;
    }
    if existing.revision_id.is_none() {
        existing.revision_id = repeat.revision_id;
    }
    if existing.query.is_none() {
        existing.query = repeat.query;
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::MemoryMatchKind;

    fn sample_hit(path: &str, excerpt: &str, revision: &str) -> MemorySearchHit {
        MemorySearchHit {
            path: path.to_owned(),
            kind: MemoryFileKind::Project,
            line: 10,
            end_line: 12,
            excerpt: excerpt.to_owned(),
            match_kind: MemoryMatchKind::Fts,
            score: 1200,
            revision: revision.to_owned(),
            updated_at: "2026-12-01T00:00:00.000Z".to_owned(),
        }
    }

    fn sample_doc(path: &str, content: &str, revision: &str) -> MemoryFileDocument {
        MemoryFileDocument {
            path: path.to_owned(),
            kind: MemoryFileKind::L1,
            content: content.to_owned(),
            revision: revision.to_owned(),
            bytes: content.len() as u64,
            updated_at: "2026-12-01T00:00:00.000Z".to_owned(),
            synced: true,
            virtual_merged: false,
            history: None,
            conflicts: Vec::new(),
        }
    }

    #[test]
    fn records_all_five_entry_kinds_and_deduplicates_id_lists() {
        let store = TurnMemoryReceiptStore::new();
        let tid = ThreadId::new("thread-all-kinds");
        store.begin_turn(&tid, "turn-1");

        store.record_provided(
            &tid,
            None,
            &["MEMORY.md".to_owned(), "USER.md".to_owned()],
            Some("Injected baseline memory"),
        );

        store.record_search(
            &tid,
            None,
            "deploy pipeline",
            Some("project"),
            &[
                sample_hit(
                    "projects/alpha.md",
                    "Deploy via blue-green rollout",
                    "rev-1",
                ),
                sample_hit("projects/alpha.md", "Second hit in same file", "rev-1"),
            ],
            false,
        );

        let doc = sample_doc(
            "MEMORY.md",
            "# Memory\nKeep releases deterministic.",
            "rev-2",
        );
        store.record_read(&tid, None, &doc);

        store.record_write(
            &tid,
            None,
            Some("mem_42"),
            "projects/alpha.md",
            Some("project"),
            "rev-3",
            Some("Saved rollout preference"),
        );

        let forget_res = MemoryForgetResult {
            tombstone_id: "tomb_99".to_owned(),
            removed_files: vec!["concepts/old.md".to_owned()],
            updated_files: Vec::new(),
            scrubbed_history_entries: 1,
            purged_ops: 0,
            removed_conflicts: 0,
            noop: false,
        };
        store.record_forget(&tid, None, &forget_res);

        let receipt = store
            .receipt_for_turn(&tid, "turn-1")
            .expect("receipt recorded");
        // Two hits in projects/alpha.md are one recalled memory.
        assert_eq!(receipt.entries.len(), 6);
        assert_eq!(
            receipt.entries.iter().map(|e| e.kind).collect::<Vec<_>>(),
            vec![
                TurnMemoryEntryKind::Provided,
                TurnMemoryEntryKind::Provided,
                TurnMemoryEntryKind::Recalled,
                TurnMemoryEntryKind::Read,
                TurnMemoryEntryKind::Write,
                TurnMemoryEntryKind::Forgotten,
            ]
        );
        assert_eq!(
            receipt.recalled_ids,
            vec![
                "MEMORY.md".to_owned(),
                "USER.md".to_owned(),
                "projects/alpha.md".to_owned()
            ]
        );
        assert_eq!(
            receipt.written_ids,
            vec!["mem_42".to_owned(), "tomb_99".to_owned()]
        );
        assert!(!receipt.truncated);
        assert!(!receipt.incomplete);
    }

    #[test]
    fn enforces_entry_cap_and_utf8_cjk_excerpt_truncation() {
        let store = TurnMemoryReceiptStore::new();
        let tid = ThreadId::new("thread-cap");
        let long_cjk = "가나다라마바사아자차카타파하東京サーバー数据库配置".repeat(20);
        assert!(long_cjk.chars().count() > MAX_RECEIPT_EXCERPT_CHARS);

        for i in 0..(MAX_RECEIPT_ENTRIES_PER_TURN + 10) {
            store.record_write(
                &tid,
                Some("turn-cap"),
                Some(&format!("mem_{i}")),
                "projects/cap.md",
                Some("project"),
                "rev-cap",
                Some(&long_cjk),
            );
        }

        let receipt = store
            .receipt_for_turn(&tid, "turn-cap")
            .expect("capped receipt");
        assert_eq!(receipt.entries.len(), MAX_RECEIPT_ENTRIES_PER_TURN);
        assert!(receipt.truncated);

        let excerpt = receipt.entries[0]
            .excerpt
            .as_deref()
            .expect("excerpt present");
        assert!(excerpt.chars().count() <= MAX_RECEIPT_EXCERPT_CHARS);
        assert!(excerpt.ends_with('…'));
        assert!(excerpt.starts_with("가나다"));
    }

    #[test]
    fn enforces_strict_per_thread_isolation() {
        let store = TurnMemoryReceiptStore::new();
        let thread_a = ThreadId::new("thread-a");
        let thread_b = ThreadId::new("thread-b");

        store.record_write(
            &thread_a,
            Some("turn-shared-id"),
            Some("secret_a"),
            "threads/a.md",
            Some("thread"),
            "rev-a",
            Some("Only visible to thread A"),
        );
        store.record_write(
            &thread_b,
            Some("turn-shared-id"),
            Some("secret_b"),
            "threads/b.md",
            Some("thread"),
            "rev-b",
            Some("Only visible to thread B"),
        );

        let receipt_a = store
            .receipt_for_turn(&thread_a, "turn-shared-id")
            .expect("thread A receipt");
        let receipt_b = store
            .receipt_for_turn(&thread_b, "turn-shared-id")
            .expect("thread B receipt");

        assert_eq!(receipt_a.thread_id, "thread-a");
        assert_eq!(receipt_a.written_ids, vec!["secret_a".to_owned()]);
        assert_eq!(receipt_b.thread_id, "thread-b");
        assert_eq!(receipt_b.written_ids, vec!["secret_b".to_owned()]);

        store.clear_thread(&thread_a);
        assert!(store.receipts_for_thread(&thread_a).is_empty());
        assert_eq!(store.receipts_for_thread(&thread_b).len(), 1);
    }

    #[test]
    fn tracks_active_turn_lifecycle_and_default_fallback() {
        let store = TurnMemoryReceiptStore::new();
        let tid = ThreadId::new("thread-lifecycle");

        assert_eq!(store.active_turn(&tid), None);
        store.begin_turn(&tid, "turn-active");
        assert_eq!(store.active_turn(&tid).as_deref(), Some("turn-active"));

        store.record_for_active_or_default(
            &tid,
            TurnMemoryReceiptEntry {
                id: String::new(),
                kind: TurnMemoryEntryKind::Read,
                memory_id: None,
                path: Some("USER.md".to_owned()),
                scope: Some("l1".to_owned()),
                source: Some("USER.md".to_owned()),
                query: None,
                excerpt: Some("Read user profile".to_owned()),
                revision_id: Some("rev-u1".to_owned()),
                recorded_at: String::new(),
            },
        );
        store.mark_incomplete(&tid, None);
        store.end_turn(&tid);
        assert_eq!(store.active_turn(&tid), None);

        let active_receipt = store
            .receipt_for_turn(&tid, "turn-active")
            .expect("active turn receipt");
        assert!(active_receipt.incomplete);
        assert_eq!(active_receipt.recalled_ids, vec!["USER.md".to_owned()]);

        store.record_for_active_or_default(
            &tid,
            TurnMemoryReceiptEntry {
                id: String::new(),
                kind: TurnMemoryEntryKind::Write,
                memory_id: Some("mem_default".to_owned()),
                path: Some("MEMORY.md".to_owned()),
                scope: Some("user".to_owned()),
                source: Some("MEMORY.md".to_owned()),
                query: None,
                excerpt: Some("Fallback default turn".to_owned()),
                revision_id: Some("rev-d1".to_owned()),
                recorded_at: String::new(),
            },
        );

        let default_receipt = store
            .receipt_for_turn(&tid, DEFAULT_TURN_ID)
            .expect("default turn receipt");
        assert_eq!(default_receipt.written_ids, vec!["mem_default".to_owned()]);
        assert_eq!(
            store.latest_receipt(&tid).map(|r| r.turn_id),
            Some(DEFAULT_TURN_ID.to_owned())
        );
    }

    #[test]
    fn serializes_ui_envelope_with_expected_camel_case_fields() {
        let store = TurnMemoryReceiptStore::new();
        let tid = ThreadId::new("thread-ui");
        store.record_search(
            &tid,
            Some("turn-ui"),
            "release checklist",
            Some("project"),
            &[sample_hit(
                "projects/release.md",
                "Run integration checks before shipping",
                "sha256:abc",
            )],
            true,
        );

        let receipt = store.receipt_for_turn(&tid, "turn-ui").expect("ui receipt");
        let envelope = to_turn_memory_envelope(&receipt);
        let tm = envelope
            .get("turnMemory")
            .and_then(Value::as_object)
            .expect("turnMemory object");

        assert_eq!(
            tm.get("threadId").and_then(Value::as_str),
            Some("thread-ui")
        );
        assert_eq!(tm.get("turnId").and_then(Value::as_str), Some("turn-ui"));
        assert_eq!(tm.get("truncated").and_then(Value::as_bool), Some(false));
        assert_eq!(tm.get("incomplete").and_then(Value::as_bool), Some(true));
        assert!(tm.get("recalledIds").and_then(Value::as_array).is_some());
        assert!(tm.get("writtenIds").and_then(Value::as_array).is_some());
        assert!(tm.get("updatedAt").and_then(Value::as_str).is_some());

        let first = tm
            .get("entries")
            .and_then(Value::as_array)
            .and_then(|arr| arr.first())
            .and_then(Value::as_object)
            .expect("first entry");
        assert_eq!(first.get("kind").and_then(Value::as_str), Some("recalled"));
        assert_eq!(
            first.get("query").and_then(Value::as_str),
            Some("release checklist")
        );
        assert_eq!(first.get("scope").and_then(Value::as_str), Some("project"));
        assert_eq!(
            first.get("source").and_then(Value::as_str),
            Some("projects/release.md")
        );
        assert_eq!(
            first.get("revisionId").and_then(Value::as_str),
            Some("sha256:abc")
        );
        assert_eq!(
            first.get("excerpt").and_then(Value::as_str),
            Some("Run integration checks before shipping")
        );
        assert!(first.get("recordedAt").and_then(Value::as_str).is_some());
    }

    #[test]
    fn persists_and_reloads_thread_receipts_atomically() {
        let dir = tempfile::tempdir().expect("tempdir");
        let tid = ThreadId::new("thread/persist:1");
        let store = TurnMemoryReceiptStore::new();

        store.record_provided(
            &tid,
            Some("turn-1"),
            &["MEMORY.md".to_owned()],
            Some("Baseline context"),
        );
        store.record_write(
            &tid,
            Some("turn-2"),
            Some("mem_persist"),
            "projects/demo.md",
            Some("project"),
            "rev-p1",
            Some("Persisted fact"),
        );

        store
            .save_thread_receipts(dir.path(), &tid)
            .expect("save receipts");

        let expected_file = dir
            .path()
            .join(RECEIPTS_DIR)
            .join(format!("{}.json", sanitize_slug(tid.as_str())));
        assert!(expected_file.is_file());

        let fresh = TurnMemoryReceiptStore::new();
        let loaded = fresh
            .load_thread_receipts(dir.path(), &tid)
            .expect("load receipts");
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[0].turn_id, "turn-1");
        assert_eq!(loaded[1].turn_id, "turn-2");
        assert_eq!(
            fresh
                .receipt_for_turn(&tid, "turn-2")
                .map(|r| r.written_ids),
            Some(vec!["mem_persist".to_owned()])
        );

        let missing = fresh
            .load_thread_receipts(dir.path(), &ThreadId::new("thread-never-saved"))
            .expect("missing file returns empty");
        assert!(missing.is_empty());
    }

    #[test]
    fn record_recalled_items_captures_chunk_ids_scope_and_paths() {
        let tid = ThreadId::new("thread-recalled-items");
        let store = TurnMemoryReceiptStore::new();
        let items = vec![
            RecalledReceiptItem {
                memory_id: Some("01JE9PAGE:abcdef0123456789".to_owned()),
                path: "projects/goat2.md#L12".to_owned(),
                scope: "shared".to_owned(),
                excerpt: "Pen 2 memory sync mounts on /mesh/memory.".to_owned(),
                revision_id: Some("sha256:rev1".to_owned()),
            },
            RecalledReceiptItem {
                memory_id: Some("bots/ops/MEMORY.md:1122334455667788".to_owned()),
                path: "bots/ops/MEMORY.md#L4".to_owned(),
                scope: "bot:ops".to_owned(),
                excerpt: "Run canary check before Seoul deploy.".to_owned(),
                revision_id: None,
            },
        ];

        store.record_recalled_items(&tid, Some("run-r1"), "Seoul deploy", &items, false);
        let receipt = store
            .receipt_for_turn(&tid, "run-r1")
            .expect("recalled receipt exists");
        assert_eq!(receipt.entries.len(), 2);
        assert_eq!(receipt.entries[0].kind, TurnMemoryEntryKind::Recalled);
        assert_eq!(receipt.entries[0].scope.as_deref(), Some("shared"));
        assert_eq!(
            receipt.entries[0].path.as_deref(),
            Some("projects/goat2.md#L12")
        );
        assert_eq!(receipt.entries[1].scope.as_deref(), Some("bot:ops"));
        assert_eq!(
            receipt.recalled_ids,
            vec![
                "01JE9PAGE:abcdef0123456789".to_owned(),
                "bots/ops/MEMORY.md:1122334455667788".to_owned()
            ]
        );
    }

    #[test]
    fn lazy_loads_persisted_receipts_preserves_history_across_restarts_and_exposes_envelopes() {
        let dir = tempfile::tempdir().expect("tempdir");
        let tid = ThreadId::new("thread-restart-lazy");

        let first = TurnMemoryReceiptStore::with_memory_root(dir.path().to_path_buf());
        first.begin_turn(&tid, "turn-1");
        first.record_write(
            &tid,
            None,
            Some("mem-r1"),
            "projects/demo.md",
            Some("project"),
            "rev-1",
            Some("First persisted turn fact"),
        );
        first.end_turn(&tid);
        first
            .save_thread_receipts(dir.path(), &tid)
            .expect("persist turn-1");

        // Simulate a cold host restart with a brand-new receipt store pointed at the same root.
        let restarted = TurnMemoryReceiptStore::with_memory_root(dir.path().to_path_buf());
        let env = restarted
            .latest_turn_memory_envelope(&tid)
            .expect("lazy-loaded latest envelope");
        assert_eq!(env["turnMemory"]["turnId"], "turn-1");
        assert_eq!(env["turnMemory"]["writtenIds"], json!(["mem-r1"]));

        // Recording a second turn after restart preserves turn-1 rather than clobbering it.
        restarted.begin_turn(&tid, "turn-2");
        restarted.record_provided(&tid, None, &["USER.md".to_owned()], Some("L1 context"));
        restarted.end_turn(&tid);
        restarted
            .save_thread_receipts(dir.path(), &tid)
            .expect("persist turn-2");

        let envelopes = restarted.turn_memory_envelopes_for_thread(&tid);
        assert_eq!(envelopes.len(), 2);
        assert_eq!(envelopes[0]["turnMemory"]["turnId"], "turn-1");
        assert_eq!(envelopes[1]["turnMemory"]["turnId"], "turn-2");

        // Scrubbing forgotten memory persists the scrubbed state across restarts too.
        let third = TurnMemoryReceiptStore::with_memory_root(dir.path().to_path_buf());
        third.scrub_forgotten(&tid, Some("mem-r1"), &[], &[]);
        let fourth = TurnMemoryReceiptStore::with_memory_root(dir.path().to_path_buf());
        let t1 = fourth
            .receipt_for_turn(&tid, "turn-1")
            .expect("turn-1 still present after scrub");
        assert!(t1.entries.iter().all(|e| e.excerpt.is_none()));

        // Clearing removes both RAM and persisted receipt file.
        fourth.clear_thread(&tid);
        let fifth = TurnMemoryReceiptStore::with_memory_root(dir.path().to_path_buf());
        assert!(fifth.receipts_for_thread(&tid).is_empty());
    }

    fn recalled_or_provided(receipt: &TurnMemoryReceipt) -> Vec<&TurnMemoryReceiptEntry> {
        receipt
            .entries
            .iter()
            .filter(|e| {
                matches!(
                    e.kind,
                    TurnMemoryEntryKind::Recalled | TurnMemoryEntryKind::Provided
                )
            })
            .collect()
    }

    /// A turn that ran `memory.search` 5 times (10 hits each, overlapping files) on top of the
    /// provided L1 context and automatic recall must show one entry per memory file, not one per hit.
    #[test]
    fn repeated_searches_and_recall_collapse_to_unique_memories() {
        let store = TurnMemoryReceiptStore::new();
        let tid = ThreadId::new("thread-recall-dedup");
        store.begin_turn(&tid, "turn-dedup");

        store.record_provided(
            &tid,
            None,
            &["MEMORY.md".to_owned(), "USER.md".to_owned()],
            Some("Injected baseline memory"),
        );
        store.record_recalled_items(
            &tid,
            None,
            "deploy",
            &[
                RecalledReceiptItem {
                    memory_id: Some("projects/p0.md:aaaa".to_owned()),
                    path: "projects/p0.md#L3".to_owned(),
                    scope: "shared".to_owned(),
                    excerpt: "p0 chunk".to_owned(),
                    revision_id: None,
                },
                RecalledReceiptItem {
                    memory_id: Some("MEMORY.md:bbbb".to_owned()),
                    path: "MEMORY.md#L5".to_owned(),
                    scope: "shared".to_owned(),
                    excerpt: "memory chunk".to_owned(),
                    revision_id: None,
                },
            ],
            false,
        );
        for search in 0..5 {
            let mut hits: Vec<MemorySearchHit> = (0..9)
                .map(|j| {
                    let file = (search * 3 + j) % 12;
                    sample_hit(&format!("projects/p{file}.md"), "hit", "rev-1")
                })
                .collect();
            hits.push(sample_hit("MEMORY.md", "baseline hit", "rev-1"));
            store.record_search(&tid, None, &format!("query {search}"), None, &hits, false);
        }

        let receipt = store
            .receipt_for_turn(&tid, "turn-dedup")
            .expect("receipt recorded");
        let shown = recalled_or_provided(&receipt);
        // MEMORY.md, USER.md and projects/p0.md..p11.md.
        assert_eq!(shown.len(), 14, "one entry per memory file: {shown:#?}");
        assert!(!receipt.truncated);
        let mut sources: Vec<&str> = shown.iter().filter_map(|e| e.path.as_deref()).collect();
        sources.sort_unstable();
        sources.dedup();
        assert_eq!(sources.len(), 14);
        // The provided L1 entries keep their kind; recall/search repeats merge into them.
        assert_eq!(shown[0].kind, TurnMemoryEntryKind::Provided);
        assert_eq!(shown[0].path.as_deref(), Some("MEMORY.md"));
        // Chunk ids stay addressable for forget scrubbing.
        assert!(receipt.recalled_ids.contains(&"MEMORY.md:bbbb".to_owned()));
        assert!(
            receipt
                .recalled_ids
                .contains(&"projects/p0.md:aaaa".to_owned())
        );

        // Reads and writes are separate calls and stay one entry each.
        let doc = sample_doc("MEMORY.md", "# Memory\nfact", "rev-2");
        store.record_read(&tid, None, &doc);
        store.record_read(&tid, None, &doc);
        let receipt = store.receipt_for_turn(&tid, "turn-dedup").unwrap();
        let reads = receipt
            .entries
            .iter()
            .filter(|e| e.kind == TurnMemoryEntryKind::Read)
            .count();
        assert_eq!(reads, 2);
    }

    /// Receipts persisted before the dedup fix collapse when they are loaded again.
    #[test]
    fn reload_collapses_inflated_persisted_receipts() {
        let dir = tempfile::tempdir().expect("tempdir");
        let tid = ThreadId::new("thread-legacy-inflated");
        let entry = |id: &str, path: &str| TurnMemoryReceiptEntry {
            id: id.to_owned(),
            kind: TurnMemoryEntryKind::Recalled,
            memory_id: None,
            path: Some(path.to_owned()),
            scope: Some("project".to_owned()),
            source: Some(path.to_owned()),
            query: Some("q".to_owned()),
            excerpt: Some("hit".to_owned()),
            revision_id: None,
            recorded_at: "2026-12-01T00:00:00.000Z".to_owned(),
        };
        let legacy = TurnMemoryReceipt {
            thread_id: tid.as_str().to_owned(),
            turn_id: "turn-legacy".to_owned(),
            entries: (0..40)
                .map(|i| entry(&format!("tmr_{i}"), &format!("projects/p{}.md", i % 8)))
                .collect(),
            recalled_ids: Vec::new(),
            written_ids: Vec::new(),
            truncated: false,
            incomplete: false,
            updated_at: "2026-12-01T00:00:00.000Z".to_owned(),
        };
        let abs = dir.path().join(receipt_rel_path(&tid));
        fs::create_dir_all(abs.parent().unwrap()).unwrap();
        fs::write(&abs, serde_json::to_vec(&vec![legacy]).unwrap()).unwrap();

        let store = TurnMemoryReceiptStore::with_memory_root(dir.path().to_path_buf());
        let receipt = store
            .receipt_for_turn(&tid, "turn-legacy")
            .expect("legacy receipt loads");
        assert_eq!(receipt.entries.len(), 8);
        assert_eq!(receipt.entries[0].id, "tmr_0");
        assert_eq!(receipt.recalled_ids.len(), 8);
    }

    /// Two recall chunks of one file share an entry; the second chunk's id survives a restart in
    /// `recalled_ids`, and forgetting either chunk leaves none of its text behind.
    #[test]
    fn merged_chunk_ids_survive_reload_and_scrub_exactly() {
        let dir = tempfile::tempdir().expect("tempdir");
        let tid = ThreadId::new("thread-merged-chunks");
        let store = TurnMemoryReceiptStore::with_memory_root(dir.path().to_path_buf());
        let chunk = |id: &str, line: u32, excerpt: &str| RecalledReceiptItem {
            memory_id: Some(id.to_owned()),
            path: format!("projects/x.md#L{line}"),
            scope: "shared".to_owned(),
            excerpt: excerpt.to_owned(),
            revision_id: None,
        };
        store.record_recalled_items(
            &tid,
            Some("turn-x"),
            "x",
            &[chunk("x:a", 1, "alpha fact"), chunk("x:b", 9, "beta fact")],
            false,
        );
        store
            .save_thread_receipts(dir.path(), &tid)
            .expect("persist");

        let reloaded = TurnMemoryReceiptStore::with_memory_root(dir.path().to_path_buf());
        let receipt = reloaded.receipt_for_turn(&tid, "turn-x").expect("reloaded");
        assert_eq!(receipt.entries.len(), 1);
        assert_eq!(receipt.entries[0].memory_id.as_deref(), Some("x:a"));
        assert_eq!(receipt.entries[0].excerpt.as_deref(), Some("alpha fact"));
        assert_eq!(
            receipt.recalled_ids,
            vec!["x:a".to_owned(), "x:b".to_owned()]
        );

        reloaded.scrub_forgotten(&tid, Some("x:b"), &[], &[]);
        let receipt = reloaded.receipt_for_turn(&tid, "turn-x").unwrap();
        assert_eq!(receipt.recalled_ids, vec!["x:a".to_owned()]);
        assert!(
            !serde_json::to_string(&receipt).unwrap().contains("beta"),
            "forgotten chunk text must not be stored"
        );

        reloaded.scrub_forgotten(&tid, Some("x:a"), &[], &[]);
        let receipt = reloaded.receipt_for_turn(&tid, "turn-x").unwrap();
        assert!(receipt.entries[0].excerpt.is_none());
        assert!(receipt.recalled_ids.is_empty());

        // A later id-less search hit in the same file must not refill text under the scrubbed id.
        reloaded.record_search(
            &tid,
            Some("turn-x"),
            "x",
            None,
            &[sample_hit("projects/x.md", "gamma fact", "rev-1")],
            false,
        );
        let receipt = reloaded.receipt_for_turn(&tid, "turn-x").unwrap();
        assert_eq!(receipt.entries.len(), 1);
        assert_eq!(receipt.entries[0].memory_id.as_deref(), Some("x:a"));
        assert!(receipt.entries[0].excerpt.is_none());
    }

    /// An id-less search excerpt that comes first never takes a recall chunk's id.
    #[test]
    fn search_text_never_takes_a_later_chunk_id() {
        let store = TurnMemoryReceiptStore::new();
        let tid = ThreadId::new("thread-search-then-recall");
        store.record_search(
            &tid,
            Some("turn-y"),
            "y",
            None,
            &[sample_hit("projects/y.md", "beta fact", "rev-1")],
            false,
        );
        store.record_recalled_items(
            &tid,
            Some("turn-y"),
            "y",
            &[RecalledReceiptItem {
                memory_id: Some("y:a".to_owned()),
                path: "projects/y.md#L2".to_owned(),
                scope: "shared".to_owned(),
                excerpt: "alpha fact".to_owned(),
                revision_id: None,
            }],
            false,
        );
        let receipt = store.receipt_for_turn(&tid, "turn-y").unwrap();
        assert_eq!(receipt.entries.len(), 1);
        assert!(receipt.entries[0].memory_id.is_none());
        assert_eq!(receipt.entries[0].excerpt.as_deref(), Some("beta fact"));
        assert!(receipt.recalled_ids.contains(&"y:a".to_owned()));
        assert!(!serde_json::to_string(&receipt).unwrap().contains("alpha"));
    }
}

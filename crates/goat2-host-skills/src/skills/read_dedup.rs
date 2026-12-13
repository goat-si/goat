//! Deterministic content-hash `already_read_file` deduplication helper for unchanged
//! repeated `@file` mentions within the same thread (PRD Part 2-03 §3.3, `H3-#7`).
//!
//! Safety properties:
//! - Two-phase delivery semantics: `check` is strictly read-only and NEVER marks a file as
//!   delivered until the caller explicitly invokes `commit_delivered` after model delivery.
//! - Context-generation aware: compaction, rollback, or engine switch bumps `context_generation`
//!   so earlier deliveries automatically miss and force a fresh read; stale out-of-order commits
//!   (`gen < current_generation`) are ignored.
//! - Bounded LRU eviction on both tracked files per thread and tracked threads in the registry.
//! - XML attribute escaping on `<already_read_file path="..." sha256="..." />` markers.

use std::collections::{HashMap, VecDeque};
use std::path::Path;

use sha2::{Digest, Sha256};

use super::escape_xml_attr;
use super::instructions::resolve_confined_workspace_path;

/// XML marker tag name emitted for unchanged repeated `@file` mentions.
pub const ALREADY_READ_FILE_TAG: &str = "already_read_file";
/// Default maximum tracked file entries per thread (LRU evicted).
pub const DEFAULT_MAX_TRACKED_FILES: usize = 1_024;
/// Default maximum tracked threads in [`ThreadFileReadRegistry`] (LRU evicted).
pub const DEFAULT_MAX_TRACKED_THREADS: usize = 256;

/// Deterministic SHA-256 hex digest (64 lowercase hex characters) of `bytes`.
pub fn content_sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// Formats an XML-attribute-escaped `<already_read_file path="..." sha256="..." />` marker.
pub fn format_already_read_file_marker(path: &str, sha256: &str) -> String {
    let escaped_path = escape_xml_attr(path);
    let escaped_sha = escape_xml_attr(sha256);
    format!("<{ALREADY_READ_FILE_TAG} path=\"{escaped_path}\" sha256=\"{escaped_sha}\" />")
}

/// Outcome of checking a `@file` mention against a thread's delivered read state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileMentionDedupDecision {
    /// Content must be read and delivered; call `commit_delivered` only AFTER model delivery succeeds.
    Read {
        path: String,
        content_hash: String,
        context_generation: u64,
    },
    /// Exact content hash was already delivered in the current context generation of this thread.
    AlreadyRead {
        path: String,
        content_hash: String,
        marker: String,
    },
}

/// Per-thread bounded LRU tracker of delivered `@file` content hashes keyed by context generation.
#[derive(Debug, Clone)]
pub struct ThreadFileReadTracker {
    max_files: usize,
    current_generation: u64,
    entries: HashMap<String, String>,
    lru_order: VecDeque<String>,
}

impl Default for ThreadFileReadTracker {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_TRACKED_FILES)
    }
}

impl ThreadFileReadTracker {
    pub fn new(max_files: usize) -> Self {
        Self {
            max_files: max_files.max(1),
            current_generation: 0,
            entries: HashMap::new(),
            lru_order: VecDeque::new(),
        }
    }

    pub fn current_generation(&self) -> u64 {
        self.current_generation
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn touch_lru(&mut self, key: &str) {
        if let Some(pos) = self.lru_order.iter().position(|k| k == key) {
            self.lru_order.remove(pos);
        }
        self.lru_order.push_back(key.to_owned());
    }

    /// Read-only check: never mutates delivered state before the content reaches the model.
    pub fn check(
        &self,
        context_generation: u64,
        file_key: &str,
        content: &[u8],
    ) -> FileMentionDedupDecision {
        let content_hash = content_sha256_hex(content);
        if context_generation == self.current_generation
            && self
                .entries
                .get(file_key)
                .is_some_and(|existing| existing == &content_hash)
        {
            let marker = format_already_read_file_marker(file_key, &content_hash);
            FileMentionDedupDecision::AlreadyRead {
                path: file_key.to_owned(),
                content_hash,
                marker,
            }
        } else {
            FileMentionDedupDecision::Read {
                path: file_key.to_owned(),
                content_hash,
                context_generation,
            }
        }
    }

    /// Commits a file hash ONLY after delivery to the model.
    /// Ignores stale generations (`context_generation < current_generation`) and clears prior
    /// entries when advancing to a newer generation (`context_generation > current_generation`).
    pub fn commit_delivered(
        &mut self,
        context_generation: u64,
        file_key: &str,
        content_hash: &str,
    ) {
        if context_generation < self.current_generation {
            return;
        }
        if context_generation > self.current_generation {
            self.current_generation = context_generation;
            self.entries.clear();
            self.lru_order.clear();
        }
        if !self.entries.contains_key(file_key) {
            while self.entries.len() >= self.max_files {
                if let Some(oldest) = self.lru_order.pop_front() {
                    self.entries.remove(&oldest);
                } else {
                    break;
                }
            }
        }
        self.entries
            .insert(file_key.to_owned(), content_hash.to_owned());
        self.touch_lru(file_key);
    }

    /// Read-only path-canonicalizing check confined to `workspace_root` (returns `None` on escape).
    pub fn check_in_workspace(
        &self,
        context_generation: u64,
        workspace_root: &Path,
        path: &Path,
        content: &[u8],
    ) -> Option<FileMentionDedupDecision> {
        let (_, canon_target) = resolve_confined_workspace_path(workspace_root, path).ok()?;
        let key = canon_target.to_string_lossy();
        Some(self.check(context_generation, &key, content))
    }

    /// Commits a delivered workspace file using its canonical in-root key (no-op on escape).
    pub fn commit_delivered_in_workspace(
        &mut self,
        context_generation: u64,
        workspace_root: &Path,
        path: &Path,
        content_hash: &str,
    ) -> bool {
        let Ok((_, canon_target)) = resolve_confined_workspace_path(workspace_root, path) else {
            return false;
        };
        let key = canon_target.to_string_lossy();
        self.commit_delivered(context_generation, &key, content_hash);
        true
    }

    /// Bumps the thread's context generation (e.g. on compaction, rollback, or engine switch)
    /// and clears prior delivered entries.
    pub fn advance_generation(&mut self) -> u64 {
        self.current_generation = self.current_generation.saturating_add(1);
        self.entries.clear();
        self.lru_order.clear();
        self.current_generation
    }

    pub fn invalidate(&mut self, file_key: &str) {
        self.entries.remove(file_key);
        if let Some(pos) = self.lru_order.iter().position(|k| k == file_key) {
            self.lru_order.remove(pos);
        }
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.lru_order.clear();
    }
}

/// Bounded LRU registry isolating [`ThreadFileReadTracker`] instances by `thread_id`.
#[derive(Debug, Clone)]
pub struct ThreadFileReadRegistry {
    max_threads: usize,
    max_files_per_thread: usize,
    threads: HashMap<String, ThreadFileReadTracker>,
    lru_threads: VecDeque<String>,
}

impl Default for ThreadFileReadRegistry {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_TRACKED_THREADS, DEFAULT_MAX_TRACKED_FILES)
    }
}

impl ThreadFileReadRegistry {
    pub fn new(max_threads: usize, max_files_per_thread: usize) -> Self {
        Self {
            max_threads: max_threads.max(1),
            max_files_per_thread: max_files_per_thread.max(1),
            threads: HashMap::new(),
            lru_threads: VecDeque::new(),
        }
    }

    pub fn thread_count(&self) -> usize {
        self.threads.len()
    }

    fn touch_thread(&mut self, thread_id: &str) {
        if let Some(pos) = self.lru_threads.iter().position(|id| id == thread_id) {
            self.lru_threads.remove(pos);
        }
        self.lru_threads.push_back(thread_id.to_owned());
    }

    fn ensure_thread_mut(&mut self, thread_id: &str) -> &mut ThreadFileReadTracker {
        if !self.threads.contains_key(thread_id) {
            while self.threads.len() >= self.max_threads {
                if let Some(oldest) = self.lru_threads.pop_front() {
                    self.threads.remove(&oldest);
                } else {
                    break;
                }
            }
            self.threads.insert(
                thread_id.to_owned(),
                ThreadFileReadTracker::new(self.max_files_per_thread),
            );
        }
        self.touch_thread(thread_id);
        self.threads
            .entry(thread_id.to_owned())
            .or_insert_with(|| ThreadFileReadTracker::new(self.max_files_per_thread))
    }

    /// Read-only check against `thread_id`'s tracker.
    pub fn check(
        &self,
        thread_id: &str,
        context_generation: u64,
        file_key: &str,
        content: &[u8],
    ) -> FileMentionDedupDecision {
        match self.threads.get(thread_id) {
            Some(tracker) => tracker.check(context_generation, file_key, content),
            None => FileMentionDedupDecision::Read {
                path: file_key.to_owned(),
                content_hash: content_sha256_hex(content),
                context_generation,
            },
        }
    }

    /// Commits a delivered file hash for `thread_id` (bounded LRU eviction).
    pub fn commit_delivered(
        &mut self,
        thread_id: &str,
        context_generation: u64,
        file_key: &str,
        content_hash: &str,
    ) {
        let tracker = self.ensure_thread_mut(thread_id);
        tracker.commit_delivered(context_generation, file_key, content_hash);
    }

    /// Bumps `thread_id`'s context generation (creating tracker if absent) and clears its cache.
    pub fn advance_generation(&mut self, thread_id: &str) -> u64 {
        let tracker = self.ensure_thread_mut(thread_id);
        tracker.advance_generation()
    }

    /// Removes a deleted thread from the registry.
    pub fn remove_thread(&mut self, thread_id: &str) -> bool {
        let removed = self.threads.remove(thread_id).is_some();
        if let Some(pos) = self.lru_threads.iter().position(|id| id == thread_id) {
            self.lru_threads.remove(pos);
        }
        removed
    }
}

#[cfg(test)]
#[path = "read_dedup_tests.rs"]
mod tests;

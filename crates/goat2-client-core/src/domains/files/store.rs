//! Deterministic `FilesStore` with lazy directory expansion cache, line-slice preview, and search index.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use super::path::{file_name, normalize_directory_path, normalize_workspace_path, parent_dir};
use super::{
    DEFAULT_MAX_CACHED_PREVIEWS, DEFAULT_MAX_FILE_PREVIEW_BYTES, DEFAULT_MAX_SLICE_LINES,
    FileEntryKind, FileLine, FileLineSlice, FilePreviewMeta, FileSearchMatch, FileTreeEntry,
    FileTreeEntryInput, FilesChange, FilesChangeBatch, FilesDomainError, FilesSnapshot,
};

#[derive(Debug, Clone)]
struct StoredEntry {
    path: String,
    name: String,
    kind: FileEntryKind,
    size_bytes: Option<u64>,
    ignored: bool,
}

#[derive(Debug, Clone)]
struct CachedPreview {
    meta: FilePreviewMeta,
    content: String,
    /// `(start_byte, end_byte)` for each line (without trailing `\r`/`\n`), indexed 0..total_lines.
    line_ranges: Vec<(usize, usize)>,
}

#[derive(Debug)]
struct QueuedFilesChange {
    revision: u64,
    change: FilesChange,
}

/// Pure, deterministic workspace file tree and file preview store.
#[derive(Debug)]
pub struct FilesStore {
    max_preview_bytes: u64,
    max_slice_lines: u32,
    max_cached_previews: usize,
    directories: BTreeMap<String, Vec<StoredEntry>>,
    expanded_dirs: BTreeSet<String>,
    previews: BTreeMap<String, CachedPreview>,
    preview_order: VecDeque<String>,
    /// Flat search index built from all loaded directory listings (`path -> StoredEntry`).
    search_index: BTreeMap<String, StoredEntry>,
    revision: u64,
    delivered_revision: u64,
    pending: VecDeque<QueuedFilesChange>,
}

impl Default for FilesStore {
    fn default() -> Self {
        Self::new(
            DEFAULT_MAX_FILE_PREVIEW_BYTES,
            DEFAULT_MAX_SLICE_LINES,
            DEFAULT_MAX_CACHED_PREVIEWS,
        )
    }
}

impl FilesStore {
    /// Create a files store with bounded preview size, slice span, and preview cache count.
    pub fn new(max_preview_bytes: u64, max_slice_lines: u32, max_cached_previews: usize) -> Self {
        Self {
            max_preview_bytes: max_preview_bytes.max(1),
            max_slice_lines: max_slice_lines.max(1),
            max_cached_previews: max_cached_previews.max(1),
            directories: BTreeMap::new(),
            expanded_dirs: BTreeSet::new(),
            previews: BTreeMap::new(),
            preview_order: VecDeque::new(),
            search_index: BTreeMap::new(),
            revision: 0,
            delivered_revision: 0,
            pending: VecDeque::new(),
        }
    }

    /// Configured maximum UTF-8 bytes allowed for a cached file preview.
    pub fn max_preview_bytes(&self) -> u64 {
        self.max_preview_bytes
    }

    /// Cache a directory listing after validating that every entry is strictly a direct child of `dir_path`.
    pub fn set_directory_entries(
        &mut self,
        dir_path: &str,
        entries: Vec<FileTreeEntryInput>,
    ) -> Result<Vec<FileTreeEntry>, FilesDomainError> {
        let norm_dir = normalize_directory_path(dir_path)?;
        let mut stored = Vec::with_capacity(entries.len());
        let mut seen = BTreeSet::new();

        for input in entries {
            let norm_entry = normalize_workspace_path(&input.path)?;
            if parent_dir(&norm_entry) != norm_dir {
                return Err(FilesDomainError::PathOutsideWorkspace { path: input.path });
            }
            if !seen.insert(norm_entry.clone()) {
                continue;
            }
            let name = file_name(&norm_entry).to_owned();
            stored.push(StoredEntry {
                path: norm_entry,
                name,
                kind: input.kind,
                size_bytes: input.size_bytes,
                ignored: input.ignored,
            });
        }

        // Directories first, then files/symlinks, tie-break lexicographically by name.
        stored.sort_by(|a, b| {
            entry_sort_rank(a.kind)
                .cmp(&entry_sort_rank(b.kind))
                .then_with(|| a.name.cmp(&b.name))
        });

        // Remove stale direct children of this directory from search_index before inserting fresh ones.
        if let Some(old_entries) = self.directories.get(&norm_dir) {
            for old in old_entries {
                self.search_index.remove(&old.path);
            }
        }
        for item in &stored {
            self.search_index.insert(item.path.clone(), item.clone());
        }

        let entry_count = stored.len() as u32;
        self.directories.insert(norm_dir.clone(), stored);
        if norm_dir.is_empty() {
            self.expanded_dirs.insert(String::new());
        }

        self.push_change(FilesChange::DirectoryLoaded {
            dir_path: norm_dir.clone(),
            entry_count,
        });

        let depth = path_depth(&norm_dir);
        let projected = self
            .directories
            .get(&norm_dir)
            .map(|list| {
                list.iter()
                    .map(|e| self.project_entry(e, depth))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        Ok(projected)
    }

    /// Toggle or set lazy expansion for `dir_path`.
    ///
    /// Returns `true` when `expanded == true` and the directory has not yet been loaded into cache
    /// (signaling the caller to issue a host listing RPC).
    pub fn set_dir_expanded(
        &mut self,
        dir_path: &str,
        expanded: bool,
    ) -> Result<bool, FilesDomainError> {
        let norm_dir = normalize_directory_path(dir_path)?;
        let changed = if expanded {
            self.expanded_dirs.insert(norm_dir.clone())
        } else {
            self.expanded_dirs.remove(&norm_dir)
        };
        let needs_load = expanded && !self.directories.contains_key(&norm_dir);

        if changed {
            self.push_change(FilesChange::DirectoryExpansionChanged {
                dir_path: norm_dir,
                expanded,
                needs_load,
            });
        }
        Ok(needs_load)
    }

    /// Whether a normalized directory path is currently expanded.
    pub fn is_dir_expanded(&self, dir_path: &str) -> Result<bool, FilesDomainError> {
        let norm_dir = normalize_directory_path(dir_path)?;
        Ok(self.expanded_dirs.contains(&norm_dir))
    }

    /// Whether a directory's children have been loaded into the cache.
    pub fn is_dir_loaded(&self, dir_path: &str) -> Result<bool, FilesDomainError> {
        let norm_dir = normalize_directory_path(dir_path)?;
        Ok(self.directories.contains_key(&norm_dir))
    }

    /// Project the flattened visible tree walking lazily through expanded, loaded directories.
    pub fn visible_tree(&self) -> Vec<FileTreeEntry> {
        let mut out = Vec::new();
        self.collect_visible("", 0, &mut out);
        out
    }

    /// Cache a file's text preview (or binary marker) and pre-index line boundaries for O(1) slicing.
    pub fn cache_file_preview(
        &mut self,
        path: &str,
        content: &str,
        is_binary: bool,
        total_bytes: u64,
    ) -> Result<FilePreviewMeta, FilesDomainError> {
        let norm_path = normalize_workspace_path(path)?;
        let content_bytes = content.len() as u64;
        if content_bytes > self.max_preview_bytes {
            return Err(FilesDomainError::FileTooLarge {
                path: norm_path,
                bytes: content_bytes,
            });
        }

        let line_ranges = if is_binary {
            Vec::new()
        } else {
            index_lines(content)
        };
        let total_lines = line_ranges.len() as u32;
        let truncated = total_bytes > content_bytes;

        let meta = FilePreviewMeta {
            path: norm_path.clone(),
            total_bytes: total_bytes.max(content_bytes),
            total_lines,
            is_binary,
            truncated,
        };

        let cached = CachedPreview {
            meta: meta.clone(),
            content: if is_binary {
                String::new()
            } else {
                content.to_owned()
            },
            line_ranges,
        };

        self.insert_preview(norm_path.clone(), cached);
        self.push_change(FilesChange::FilePreviewLoaded {
            path: norm_path,
            total_lines,
            is_binary,
        });
        Ok(meta)
    }

    /// Read a 1-based inclusive line slice `[start_line..=end_line]` from a cached file preview.
    pub fn slice_file_lines(
        &self,
        path: &str,
        start_line: u32,
        end_line: u32,
    ) -> Result<FileLineSlice, FilesDomainError> {
        let norm_path = normalize_workspace_path(path)?;
        if start_line == 0 || end_line < start_line {
            return Err(FilesDomainError::InvalidRange {
                start_line,
                end_line,
            });
        }

        let preview =
            self.previews
                .get(&norm_path)
                .ok_or_else(|| FilesDomainError::FileNotFound {
                    path: norm_path.clone(),
                })?;

        let total_lines = preview.meta.total_lines;
        if preview.meta.is_binary || total_lines == 0 || start_line > total_lines {
            return Ok(FileLineSlice {
                path: norm_path,
                start_line,
                end_line: start_line.min(total_lines),
                total_lines,
                is_binary: preview.meta.is_binary,
                has_more: false,
                lines: Vec::new(),
            });
        }

        let max_end = start_line
            .saturating_add(self.max_slice_lines.saturating_sub(1))
            .min(end_line)
            .min(total_lines);

        let mut lines = Vec::with_capacity((max_end - start_line + 1) as usize);
        for line_no in start_line..=max_end {
            if let Some(&(start, end)) = preview.line_ranges.get((line_no - 1) as usize) {
                lines.push(FileLine {
                    line_number: line_no,
                    text: preview.content[start..end].to_owned(),
                });
            }
        }

        Ok(FileLineSlice {
            path: norm_path,
            start_line,
            end_line: max_end,
            total_lines,
            is_binary: false,
            has_more: max_end < total_lines,
            lines,
        })
    }

    /// Search all indexed workspace entries by case-insensitive filename/path match.
    pub fn search_files(&self, query: &str, limit: usize) -> Vec<FileSearchMatch> {
        let needle = query.trim().to_ascii_lowercase();
        if needle.is_empty() || limit == 0 {
            return Vec::new();
        }

        let mut matches: Vec<FileSearchMatch> = self
            .search_index
            .values()
            .filter_map(|entry| {
                let score = score_search_match(&entry.name, &entry.path, &needle)?;
                Some(FileSearchMatch {
                    path: entry.path.clone(),
                    name: entry.name.clone(),
                    kind: entry.kind,
                    score,
                })
            })
            .collect();

        matches.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.path.cmp(&b.path)));
        matches.truncate(limit);
        matches
    }

    /// Invalidate cached directory listing and/or file preview at `path`.
    pub fn invalidate_path(&mut self, path: &str) -> Result<bool, FilesDomainError> {
        let norm = normalize_directory_path(path)?;
        let mut removed = false;
        if let Some(entries) = self.directories.remove(&norm) {
            for e in entries {
                self.search_index.remove(&e.path);
            }
            removed = true;
        }
        if !norm.is_empty() && self.previews.remove(&norm).is_some() {
            self.preview_order.retain(|p| p != &norm);
            removed = true;
        }
        if removed {
            self.push_change(FilesChange::PathInvalidated { path: norm });
        }
        Ok(removed)
    }

    /// Clear all cached directories, expansion state, previews, and search index.
    pub fn clear(&mut self) {
        if self.directories.is_empty()
            && self.expanded_dirs.is_empty()
            && self.previews.is_empty()
            && self.search_index.is_empty()
        {
            return;
        }
        self.directories.clear();
        self.expanded_dirs.clear();
        self.previews.clear();
        self.preview_order.clear();
        self.search_index.clear();
        self.push_change(FilesChange::StoreCleared);
    }

    /// Complete snapshot for initial UI hydration.
    pub fn snapshot(&self) -> FilesSnapshot {
        FilesSnapshot {
            revision: self.revision,
            cached_directory_count: self.directories.len() as u32,
            cached_preview_count: self.previews.len() as u32,
            visible_entries: self.visible_tree(),
        }
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn pending_changes(&self) -> u64 {
        self.pending.len() as u64
    }

    /// Drain queued changes within `byte_budget`.
    pub fn drain_changes(&mut self, byte_budget: u64) -> FilesChangeBatch {
        let from_revision = self.delivered_revision;
        let mut changes = Vec::new();
        let mut used: u64 = 0;
        let mut last_rev = from_revision;

        while let Some(front) = self.pending.front() {
            let cost = front.change.byte_cost();
            if !changes.is_empty() && used.saturating_add(cost) > byte_budget {
                break;
            }
            if let Some(popped) = self.pending.pop_front() {
                used = used.saturating_add(cost);
                last_rev = popped.revision;
                changes.push(popped.change);
            }
        }

        let revision = if self.pending.is_empty() {
            self.revision
        } else {
            last_rev
        };
        self.delivered_revision = revision;

        FilesChangeBatch {
            from_revision,
            revision,
            changes,
            has_more: !self.pending.is_empty(),
        }
    }

    fn collect_visible(&self, dir_path: &str, depth: u32, out: &mut Vec<FileTreeEntry>) {
        let Some(entries) = self.directories.get(dir_path) else {
            return;
        };
        for entry in entries {
            let projected = self.project_entry(entry, depth);
            let should_descend =
                entry.kind == FileEntryKind::Directory && projected.expanded && projected.loaded;
            out.push(projected);
            if should_descend {
                self.collect_visible(&entry.path, depth.saturating_add(1), out);
            }
        }
    }

    fn project_entry(&self, entry: &StoredEntry, depth: u32) -> FileTreeEntry {
        let is_dir = entry.kind == FileEntryKind::Directory;
        FileTreeEntry {
            path: entry.path.clone(),
            name: entry.name.clone(),
            kind: entry.kind,
            depth,
            size_bytes: entry.size_bytes,
            ignored: entry.ignored,
            expanded: is_dir && self.expanded_dirs.contains(&entry.path),
            loaded: is_dir && self.directories.contains_key(&entry.path),
        }
    }

    fn insert_preview(&mut self, path: String, preview: CachedPreview) {
        if self.previews.contains_key(&path) {
            self.preview_order.retain(|p| p != &path);
        } else if self.previews.len() >= self.max_cached_previews
            && let Some(evicted) = self.preview_order.pop_front()
        {
            self.previews.remove(&evicted);
        }
        self.preview_order.push_back(path.clone());
        self.previews.insert(path, preview);
    }

    fn push_change(&mut self, change: FilesChange) {
        self.revision = self.revision.saturating_add(1);
        self.pending.push_back(QueuedFilesChange {
            revision: self.revision,
            change,
        });
    }
}

fn entry_sort_rank(kind: FileEntryKind) -> u8 {
    match kind {
        FileEntryKind::Directory => 0,
        FileEntryKind::File => 1,
        FileEntryKind::Symlink => 2,
    }
}

fn path_depth(norm_dir: &str) -> u32 {
    if norm_dir.is_empty() {
        0
    } else {
        norm_dir.bytes().filter(|&b| b == b'/').count() as u32 + 1
    }
}

fn index_lines(content: &str) -> Vec<(usize, usize)> {
    if content.is_empty() {
        return Vec::new();
    }
    let mut ranges = Vec::new();
    let bytes = content.as_bytes();
    let mut start = 0usize;
    for (idx, &b) in bytes.iter().enumerate() {
        if b == b'\n' {
            let end = if idx > start && bytes[idx - 1] == b'\r' {
                idx - 1
            } else {
                idx
            };
            ranges.push((start, end));
            start = idx + 1;
        }
    }
    if start < bytes.len() {
        let end = if bytes[bytes.len() - 1] == b'\r' {
            bytes.len() - 1
        } else {
            bytes.len()
        };
        ranges.push((start, end));
    }
    ranges
}

fn score_search_match(name: &str, path: &str, needle_lower: &str) -> Option<u32> {
    let name_lower = name.to_ascii_lowercase();
    if name_lower == needle_lower {
        return Some(100);
    }
    if name_lower.starts_with(needle_lower) {
        return Some(80);
    }
    if name_lower.contains(needle_lower) {
        return Some(60);
    }
    let path_lower = path.to_ascii_lowercase();
    if path_lower.contains(needle_lower) {
        return Some(40);
    }
    None
}

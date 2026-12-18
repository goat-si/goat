//! Deterministic `FilesStore` with lazy directory expansion cache, line-slice preview, and search index.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use super::path::{file_name, normalize_directory_path, normalize_workspace_path, parent_dir};
use super::preview::{
    PreviewCache, entry_sort_rank, is_same_or_descendant, is_strict_descendant, path_depth,
    score_search_match,
};
use super::{
    DEFAULT_MAX_CACHED_PREVIEWS, DEFAULT_MAX_FILE_PREVIEW_BYTES, DEFAULT_MAX_SLICE_LINES,
    FileEntryKind, FileLineSlice, FilePreviewMeta, FileSearchMatch, FileTreeEntry,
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

#[derive(Debug)]
struct QueuedFilesChange {
    revision: u64,
    change: FilesChange,
}

/// Pure, deterministic workspace file tree and file preview store.
#[derive(Debug)]
pub struct FilesStore {
    directories: BTreeMap<String, Vec<StoredEntry>>,
    expanded_dirs: BTreeSet<String>,
    previews: PreviewCache,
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
            directories: BTreeMap::new(),
            expanded_dirs: BTreeSet::new(),
            previews: PreviewCache::new(max_preview_bytes, max_slice_lines, max_cached_previews),
            search_index: BTreeMap::new(),
            revision: 0,
            delivered_revision: 0,
            pending: VecDeque::new(),
        }
    }

    /// Configured maximum UTF-8 bytes allowed for a cached file preview.
    pub fn max_preview_bytes(&self) -> u64 {
        self.previews.max_preview_bytes()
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

        // Remove stale direct children and recursively prune removed or retyped directory subtrees.
        let mut stale_subtrees: Vec<String> = Vec::new();
        if let Some(old_entries) = self.directories.get(&norm_dir) {
            let next_kinds: BTreeMap<&str, FileEntryKind> =
                stored.iter().map(|e| (e.path.as_str(), e.kind)).collect();
            for old in old_entries {
                self.search_index.remove(&old.path);
                let still_same_dir = old.kind == FileEntryKind::Directory
                    && next_kinds.get(old.path.as_str()) == Some(&FileEntryKind::Directory);
                if old.kind == FileEntryKind::Directory && !still_same_dir {
                    stale_subtrees.push(old.path.clone());
                } else if !next_kinds.contains_key(old.path.as_str()) {
                    self.previews.remove(&old.path);
                }
            }
        }
        for stale_dir in stale_subtrees {
            self.purge_subtree(&stale_dir);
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
    /// Returns `true` when `expanded == true` and the directory has not yet been loaded into cache.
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

    pub fn is_dir_expanded(&self, dir_path: &str) -> Result<bool, FilesDomainError> {
        let norm_dir = normalize_directory_path(dir_path)?;
        Ok(self.expanded_dirs.contains(&norm_dir))
    }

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
        let meta = self
            .previews
            .insert(norm_path.clone(), content, is_binary, total_bytes)?;
        self.push_change(FilesChange::FilePreviewLoaded {
            path: norm_path,
            total_lines: meta.total_lines,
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
        self.previews.slice_lines(&norm_path, start_line, end_line)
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

    /// Invalidate cached directory listing (and its descendants) and/or file preview at `path`.
    pub fn invalidate_path(&mut self, path: &str) -> Result<bool, FilesDomainError> {
        let norm = normalize_directory_path(path)?;
        let mut removed = false;
        if norm.is_empty() {
            if !self.directories.is_empty()
                || !self.expanded_dirs.is_empty()
                || !self.previews.is_empty()
                || !self.search_index.is_empty()
            {
                self.directories.clear();
                self.expanded_dirs.clear();
                self.previews.clear();
                self.search_index.clear();
                removed = true;
            }
        } else {
            if self.purge_subtree(&norm) {
                removed = true;
            }
            if self.previews.remove(&norm) {
                removed = true;
            }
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

    /// Drain queued changes within `byte_budget`. Always delivers at least one event if non-empty.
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

    fn collect_visible(&self, root_dir: &str, root_depth: u32, out: &mut Vec<FileTreeEntry>) {
        let Some(root_entries) = self.directories.get(root_dir) else {
            return;
        };
        let mut stack: Vec<(&StoredEntry, u32)> = root_entries
            .iter()
            .rev()
            .map(|entry| (entry, root_depth))
            .collect();

        while let Some((entry, depth)) = stack.pop() {
            let projected = self.project_entry(entry, depth);
            let should_descend =
                entry.kind == FileEntryKind::Directory && projected.expanded && projected.loaded;
            out.push(projected);
            if should_descend && let Some(children) = self.directories.get(&entry.path) {
                let child_depth = depth.saturating_add(1);
                for child in children.iter().rev() {
                    stack.push((child, child_depth));
                }
            }
        }
    }

    fn purge_subtree(&mut self, norm_dir: &str) -> bool {
        let mut removed = false;
        let dir_keys: Vec<String> = self
            .directories
            .keys()
            .filter(|k| is_same_or_descendant(k, norm_dir))
            .cloned()
            .collect();
        for key in dir_keys {
            if let Some(entries) = self.directories.remove(&key) {
                for entry in entries {
                    self.search_index.remove(&entry.path);
                }
                removed = true;
            }
        }

        let before_expanded = self.expanded_dirs.len();
        self.expanded_dirs
            .retain(|k| !is_same_or_descendant(k, norm_dir));
        if self.expanded_dirs.len() != before_expanded {
            removed = true;
        }

        let before_search = self.search_index.len();
        self.search_index
            .retain(|k, _| !is_strict_descendant(k, norm_dir));
        if self.search_index.len() != before_search {
            removed = true;
        }

        if self.previews.purge_descendants(norm_dir) {
            removed = true;
        }
        removed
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

    fn push_change(&mut self, change: FilesChange) {
        self.revision = self.revision.saturating_add(1);
        self.pending.push_back(QueuedFilesChange {
            revision: self.revision,
            change,
        });
    }
}

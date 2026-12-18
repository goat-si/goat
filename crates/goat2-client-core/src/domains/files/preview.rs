//! Bounded text preview cache with pre-indexed line boundaries and search scoring helpers.

use std::collections::{BTreeMap, VecDeque};

use super::{FileEntryKind, FileLine, FileLineSlice, FilePreviewMeta, FilesDomainError};

#[derive(Debug, Clone)]
struct CachedPreview {
    meta: FilePreviewMeta,
    content: String,
    line_ranges: Vec<(usize, usize)>,
}

/// Bounded FIFO preview cache with O(1) 1-based line-range slicing.
#[derive(Debug)]
pub(crate) struct PreviewCache {
    max_preview_bytes: u64,
    max_slice_lines: u32,
    max_cached_previews: usize,
    entries: BTreeMap<String, CachedPreview>,
    order: VecDeque<String>,
}

impl PreviewCache {
    pub(crate) fn new(
        max_preview_bytes: u64,
        max_slice_lines: u32,
        max_cached_previews: usize,
    ) -> Self {
        Self {
            max_preview_bytes: max_preview_bytes.max(1),
            max_slice_lines: max_slice_lines.max(1),
            max_cached_previews: max_cached_previews.max(1),
            entries: BTreeMap::new(),
            order: VecDeque::new(),
        }
    }

    pub(crate) fn max_preview_bytes(&self) -> u64 {
        self.max_preview_bytes
    }

    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
    }

    pub(crate) fn remove(&mut self, norm_path: &str) -> bool {
        if self.entries.remove(norm_path).is_some() {
            self.order.retain(|p| p != norm_path);
            true
        } else {
            false
        }
    }

    pub(crate) fn purge_descendants(&mut self, norm_dir: &str) -> bool {
        let keys: Vec<String> = self
            .entries
            .keys()
            .filter(|k| is_strict_descendant(k, norm_dir))
            .cloned()
            .collect();
        let mut removed = false;
        for key in keys {
            if self.remove(&key) {
                removed = true;
            }
        }
        removed
    }

    pub(crate) fn insert(
        &mut self,
        norm_path: String,
        content: &str,
        is_binary: bool,
        total_bytes: u64,
    ) -> Result<FilePreviewMeta, FilesDomainError> {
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

        if self.entries.contains_key(&norm_path) {
            self.order.retain(|p| p != &norm_path);
        } else if self.entries.len() >= self.max_cached_previews
            && let Some(evicted) = self.order.pop_front()
        {
            self.entries.remove(&evicted);
        }
        self.order.push_back(norm_path.clone());
        self.entries.insert(norm_path, cached);
        Ok(meta)
    }

    pub(crate) fn slice_lines(
        &self,
        norm_path: &str,
        start_line: u32,
        end_line: u32,
    ) -> Result<FileLineSlice, FilesDomainError> {
        if start_line == 0 || end_line < start_line {
            return Err(FilesDomainError::InvalidRange {
                start_line,
                end_line,
            });
        }

        let preview =
            self.entries
                .get(norm_path)
                .ok_or_else(|| FilesDomainError::FileNotFound {
                    path: norm_path.to_owned(),
                })?;

        let total_lines = preview.meta.total_lines;
        if preview.meta.is_binary || total_lines == 0 || start_line > total_lines {
            return Ok(FileLineSlice {
                path: norm_path.to_owned(),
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
            path: norm_path.to_owned(),
            start_line,
            end_line: max_end,
            total_lines,
            is_binary: false,
            has_more: max_end < total_lines,
            lines,
        })
    }
}

pub(crate) fn is_same_or_descendant(candidate: &str, prefix: &str) -> bool {
    candidate == prefix || is_strict_descendant(candidate, prefix)
}

pub(crate) fn is_strict_descendant(candidate: &str, prefix: &str) -> bool {
    candidate
        .strip_prefix(prefix)
        .is_some_and(|rest| rest.starts_with('/'))
}

pub(crate) fn entry_sort_rank(kind: FileEntryKind) -> u8 {
    match kind {
        FileEntryKind::Directory => 0,
        FileEntryKind::File => 1,
        FileEntryKind::Symlink => 2,
    }
}

pub(crate) fn path_depth(norm_dir: &str) -> u32 {
    if norm_dir.is_empty() {
        0
    } else {
        norm_dir.bytes().filter(|&b| b == b'/').count() as u32 + 1
    }
}

pub(crate) fn score_search_match(name: &str, path: &str, needle_lower: &str) -> Option<u32> {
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

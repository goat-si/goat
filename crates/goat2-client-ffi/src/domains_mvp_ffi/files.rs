//! UniFFI facade for `goat2_client_core::domains::files`.

use std::sync::Arc;

use goat2_client_core::domains::files::{
    DEFAULT_MAX_CACHED_PREVIEWS, FileEntryKind, FileLine, FileLineSlice, FilePreviewMeta,
    FileSearchMatch, FileTreeEntry, FileTreeEntryInput, FilesChange, FilesChangeBatch,
    FilesSnapshot, FilesStore,
};

use super::wake::{GuardedStore, MvpChangeListener, MvpDomainError, MvpDomainKind, WakeableStore};

impl WakeableStore for FilesStore {
    fn revision(&self) -> u64 {
        self.revision()
    }

    fn pending_changes(&self) -> u64 {
        self.pending_changes()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiFileEntryKind {
    File,
    Directory,
    Symlink,
}

impl From<FfiFileEntryKind> for FileEntryKind {
    fn from(k: FfiFileEntryKind) -> Self {
        match k {
            FfiFileEntryKind::File => Self::File,
            FfiFileEntryKind::Directory => Self::Directory,
            FfiFileEntryKind::Symlink => Self::Symlink,
        }
    }
}

impl From<FileEntryKind> for FfiFileEntryKind {
    fn from(k: FileEntryKind) -> Self {
        match k {
            FileEntryKind::File => Self::File,
            FileEntryKind::Directory => Self::Directory,
            FileEntryKind::Symlink => Self::Symlink,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiFileTreeEntryInput {
    pub path: String,
    pub kind: FfiFileEntryKind,
    pub size_bytes: Option<u64>,
    pub ignored: bool,
}

impl From<FfiFileTreeEntryInput> for FileTreeEntryInput {
    fn from(i: FfiFileTreeEntryInput) -> Self {
        Self {
            path: i.path,
            kind: i.kind.into(),
            size_bytes: i.size_bytes,
            ignored: i.ignored,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiFileTreeEntry {
    pub path: String,
    pub name: String,
    pub kind: FfiFileEntryKind,
    pub depth: u32,
    pub size_bytes: Option<u64>,
    pub ignored: bool,
    pub expanded: bool,
    pub loaded: bool,
}

impl From<FileTreeEntry> for FfiFileTreeEntry {
    fn from(e: FileTreeEntry) -> Self {
        Self {
            path: e.path,
            name: e.name,
            kind: e.kind.into(),
            depth: e.depth,
            size_bytes: e.size_bytes,
            ignored: e.ignored,
            expanded: e.expanded,
            loaded: e.loaded,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiFilePreviewMeta {
    pub path: String,
    pub total_bytes: u64,
    pub total_lines: u32,
    pub is_binary: bool,
    pub truncated: bool,
}

impl From<FilePreviewMeta> for FfiFilePreviewMeta {
    fn from(m: FilePreviewMeta) -> Self {
        Self {
            path: m.path,
            total_bytes: m.total_bytes,
            total_lines: m.total_lines,
            is_binary: m.is_binary,
            truncated: m.truncated,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiFileLine {
    pub line_number: u32,
    pub text: String,
}

impl From<FileLine> for FfiFileLine {
    fn from(l: FileLine) -> Self {
        Self {
            line_number: l.line_number,
            text: l.text,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiFileLineSlice {
    pub path: String,
    pub start_line: u32,
    pub end_line: u32,
    pub total_lines: u32,
    pub is_binary: bool,
    pub has_more: bool,
    pub lines: Vec<FfiFileLine>,
}

impl From<FileLineSlice> for FfiFileLineSlice {
    fn from(s: FileLineSlice) -> Self {
        Self {
            path: s.path,
            start_line: s.start_line,
            end_line: s.end_line,
            total_lines: s.total_lines,
            is_binary: s.is_binary,
            has_more: s.has_more,
            lines: s.lines.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiFileSearchMatch {
    pub path: String,
    pub name: String,
    pub kind: FfiFileEntryKind,
    pub score: u32,
}

impl From<FileSearchMatch> for FfiFileSearchMatch {
    fn from(m: FileSearchMatch) -> Self {
        Self {
            path: m.path,
            name: m.name,
            kind: m.kind.into(),
            score: m.score,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiFilesSnapshot {
    pub revision: u64,
    pub cached_directory_count: u32,
    pub cached_preview_count: u32,
    pub visible_entries: Vec<FfiFileTreeEntry>,
}

impl From<FilesSnapshot> for FfiFilesSnapshot {
    fn from(s: FilesSnapshot) -> Self {
        Self {
            revision: s.revision,
            cached_directory_count: s.cached_directory_count,
            cached_preview_count: s.cached_preview_count,
            visible_entries: s.visible_entries.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiFilesChange {
    DirectoryLoaded {
        dir_path: String,
        entry_count: u32,
    },
    DirectoryExpansionChanged {
        dir_path: String,
        expanded: bool,
        needs_load: bool,
    },
    FilePreviewLoaded {
        path: String,
        total_lines: u32,
        is_binary: bool,
    },
    PathInvalidated {
        path: String,
    },
    StoreCleared,
}

impl From<FilesChange> for FfiFilesChange {
    fn from(c: FilesChange) -> Self {
        match c {
            FilesChange::DirectoryLoaded {
                dir_path,
                entry_count,
            } => Self::DirectoryLoaded {
                dir_path,
                entry_count,
            },
            FilesChange::DirectoryExpansionChanged {
                dir_path,
                expanded,
                needs_load,
            } => Self::DirectoryExpansionChanged {
                dir_path,
                expanded,
                needs_load,
            },
            FilesChange::FilePreviewLoaded {
                path,
                total_lines,
                is_binary,
            } => Self::FilePreviewLoaded {
                path,
                total_lines,
                is_binary,
            },
            FilesChange::PathInvalidated { path } => Self::PathInvalidated { path },
            FilesChange::StoreCleared => Self::StoreCleared,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiFilesChangeBatch {
    pub from_revision: u64,
    pub revision: u64,
    pub changes: Vec<FfiFilesChange>,
    pub has_more: bool,
}

impl From<FilesChangeBatch> for FfiFilesChangeBatch {
    fn from(b: FilesChangeBatch) -> Self {
        Self {
            from_revision: b.from_revision,
            revision: b.revision,
            changes: b.changes.into_iter().map(Into::into).collect(),
            has_more: b.has_more,
        }
    }
}

/// Panic-contained, lock-safe UniFFI handle wrapping [`FilesStore`].
#[derive(uniffi::Object)]
pub struct FilesStoreHandle {
    inner: GuardedStore<FilesStore>,
}

#[uniffi::export]
impl FilesStoreHandle {
    #[uniffi::constructor]
    pub fn new(max_preview_bytes: u64, max_slice_lines: u32) -> Arc<Self> {
        Arc::new(Self {
            inner: GuardedStore::new(
                MvpDomainKind::Files,
                FilesStore::new(
                    max_preview_bytes,
                    max_slice_lines,
                    DEFAULT_MAX_CACHED_PREVIEWS,
                ),
            ),
        })
    }

    pub fn set_directory_entries(
        &self,
        dir_path: String,
        entries: Vec<FfiFileTreeEntryInput>,
    ) -> Result<Vec<FfiFileTreeEntry>, MvpDomainError> {
        self.inner.mutate(|store| {
            store
                .set_directory_entries(&dir_path, entries.into_iter().map(Into::into).collect())
                .map(|list| list.into_iter().map(Into::into).collect())
                .map_err(Into::into)
        })
    }

    pub fn set_dir_expanded(
        &self,
        dir_path: String,
        expanded: bool,
    ) -> Result<bool, MvpDomainError> {
        self.inner.mutate(|store| {
            store
                .set_dir_expanded(&dir_path, expanded)
                .map_err(Into::into)
        })
    }

    pub fn visible_tree(&self) -> Result<Vec<FfiFileTreeEntry>, MvpDomainError> {
        self.inner
            .read(|store| Ok(store.visible_tree().into_iter().map(Into::into).collect()))
    }

    pub fn cache_file_preview(
        &self,
        path: String,
        content: String,
        is_binary: bool,
        total_bytes: u64,
    ) -> Result<FfiFilePreviewMeta, MvpDomainError> {
        self.inner.mutate(|store| {
            let max_bytes = store.max_preview_bytes();
            store
                .cache_file_preview(&path, &content, is_binary, total_bytes)
                .map(Into::into)
                .map_err(|err| match err {
                    goat2_client_core::domains::files::FilesDomainError::FileTooLarge {
                        bytes,
                        ..
                    } => MvpDomainError::PayloadTooLarge { bytes, max_bytes },
                    other => other.into(),
                })
        })
    }

    pub fn slice_file_lines(
        &self,
        path: String,
        start_line: u32,
        end_line: u32,
    ) -> Result<FfiFileLineSlice, MvpDomainError> {
        self.inner.read(|store| {
            store
                .slice_file_lines(&path, start_line, end_line)
                .map(Into::into)
                .map_err(Into::into)
        })
    }

    pub fn search_files(
        &self,
        query: String,
        limit: u32,
    ) -> Result<Vec<FfiFileSearchMatch>, MvpDomainError> {
        self.inner.read(|store| {
            Ok(store
                .search_files(&query, limit as usize)
                .into_iter()
                .map(Into::into)
                .collect())
        })
    }

    pub fn invalidate_path(&self, path: String) -> Result<bool, MvpDomainError> {
        self.inner
            .mutate(|store| store.invalidate_path(&path).map_err(Into::into))
    }

    pub fn clear(&self) -> Result<(), MvpDomainError> {
        self.inner.mutate(|store| {
            store.clear();
            Ok(())
        })
    }

    pub fn snapshot(&self) -> Result<FfiFilesSnapshot, MvpDomainError> {
        self.inner.read(|store| Ok(store.snapshot().into()))
    }

    pub fn revision(&self) -> Result<u64, MvpDomainError> {
        self.inner.read(|store| Ok(store.revision()))
    }

    pub fn pending_changes(&self) -> Result<u64, MvpDomainError> {
        self.inner.read(|store| Ok(store.pending_changes()))
    }

    pub fn drain_changes(&self, byte_budget: u64) -> Result<FfiFilesChangeBatch, MvpDomainError> {
        self.inner.drain(byte_budget, |store, budget| {
            store.drain_changes(budget).into()
        })
    }

    pub fn subscribe(&self, listener: Arc<dyn MvpChangeListener>) -> Result<u64, MvpDomainError> {
        self.inner.subscribe(listener)
    }

    pub fn unsubscribe(&self, listener_id: u64) -> bool {
        self.inner.unsubscribe(listener_id)
    }

    pub fn listener_failures(&self) -> u64 {
        self.inner.listener_failures()
    }
}

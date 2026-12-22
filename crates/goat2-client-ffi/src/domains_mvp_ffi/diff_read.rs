//! UniFFI facade for `goat2_client_core::domains::diff_read`.

use std::sync::Arc;

use goat2_client_core::domains::diff_read::{
    DiffChange, DiffChangeBatch, DiffFile, DiffFileStatus, DiffFileSummary, DiffHunk, DiffLine,
    DiffLineKind, DiffParseConfig, DiffReadStore, DiffScope, DiffSnapshot,
};

use super::wake::{GuardedStore, MvpChangeListener, MvpDomainError, MvpDomainKind, WakeableStore};

impl WakeableStore for DiffReadStore {
    fn revision(&self) -> u64 {
        self.revision()
    }

    fn pending_changes(&self) -> u64 {
        self.pending_changes()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiDiffScope {
    WorkingTree,
    Staged,
    BranchBase,
}

impl From<FfiDiffScope> for DiffScope {
    fn from(scope: FfiDiffScope) -> Self {
        match scope {
            FfiDiffScope::WorkingTree => Self::WorkingTree,
            FfiDiffScope::Staged => Self::Staged,
            FfiDiffScope::BranchBase => Self::BranchBase,
        }
    }
}

impl From<DiffScope> for FfiDiffScope {
    fn from(scope: DiffScope) -> Self {
        match scope {
            DiffScope::WorkingTree => Self::WorkingTree,
            DiffScope::Staged => Self::Staged,
            DiffScope::BranchBase => Self::BranchBase,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiDiffFileStatus {
    Added,
    Modified,
    Deleted,
    Renamed,
    Binary,
}

impl From<DiffFileStatus> for FfiDiffFileStatus {
    fn from(status: DiffFileStatus) -> Self {
        match status {
            DiffFileStatus::Added => Self::Added,
            DiffFileStatus::Modified => Self::Modified,
            DiffFileStatus::Deleted => Self::Deleted,
            DiffFileStatus::Renamed => Self::Renamed,
            DiffFileStatus::Binary => Self::Binary,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiDiffLineKind {
    Context,
    Addition,
    Deletion,
    NoNewline,
}

impl From<DiffLineKind> for FfiDiffLineKind {
    fn from(kind: DiffLineKind) -> Self {
        match kind {
            DiffLineKind::Context => Self::Context,
            DiffLineKind::Addition => Self::Addition,
            DiffLineKind::Deletion => Self::Deletion,
            DiffLineKind::NoNewline => Self::NoNewline,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiDiffParseConfig {
    pub max_total_bytes: u64,
    pub max_file_bytes: u64,
    pub max_lines_per_file: u32,
}

impl From<FfiDiffParseConfig> for DiffParseConfig {
    fn from(cfg: FfiDiffParseConfig) -> Self {
        Self {
            max_total_bytes: cfg.max_total_bytes,
            max_file_bytes: cfg.max_file_bytes,
            max_lines_per_file: cfg.max_lines_per_file,
        }
    }
}

impl From<DiffParseConfig> for FfiDiffParseConfig {
    fn from(cfg: DiffParseConfig) -> Self {
        Self {
            max_total_bytes: cfg.max_total_bytes,
            max_file_bytes: cfg.max_file_bytes,
            max_lines_per_file: cfg.max_lines_per_file,
        }
    }
}

/// Default unified diff parsing and per-file truncation limits.
#[uniffi::export]
pub fn default_diff_parse_config() -> FfiDiffParseConfig {
    DiffParseConfig::default().into()
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiDiffLine {
    pub kind: FfiDiffLineKind,
    pub old_line: Option<u32>,
    pub new_line: Option<u32>,
    pub content: String,
}

impl From<DiffLine> for FfiDiffLine {
    fn from(line: DiffLine) -> Self {
        Self {
            kind: line.kind.into(),
            old_line: line.old_line,
            new_line: line.new_line,
            content: line.content,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiDiffHunk {
    pub header: String,
    pub heading: Option<String>,
    pub old_start: u32,
    pub old_count: u32,
    pub new_start: u32,
    pub new_count: u32,
    pub lines: Vec<FfiDiffLine>,
}

impl From<DiffHunk> for FfiDiffHunk {
    fn from(hunk: DiffHunk) -> Self {
        Self {
            header: hunk.header,
            heading: hunk.heading,
            old_start: hunk.old_start,
            old_count: hunk.old_count,
            new_start: hunk.new_start,
            new_count: hunk.new_count,
            lines: hunk.lines.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiDiffFileSummary {
    pub path: String,
    pub old_path: Option<String>,
    pub status: FfiDiffFileStatus,
    pub additions: u32,
    pub deletions: u32,
    pub is_binary: bool,
    pub is_truncated: bool,
    pub reviewed: bool,
    pub syntax_hint: String,
}

impl From<DiffFileSummary> for FfiDiffFileSummary {
    fn from(summary: DiffFileSummary) -> Self {
        Self {
            path: summary.path,
            old_path: summary.old_path,
            status: summary.status.into(),
            additions: summary.additions,
            deletions: summary.deletions,
            is_binary: summary.is_binary,
            is_truncated: summary.is_truncated,
            reviewed: summary.reviewed,
            syntax_hint: summary.syntax_hint,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiDiffFile {
    pub summary: FfiDiffFileSummary,
    pub truncation_reason: Option<String>,
    pub hunks: Vec<FfiDiffHunk>,
}

impl From<DiffFile> for FfiDiffFile {
    fn from(file: DiffFile) -> Self {
        Self {
            summary: file.summary.into(),
            truncation_reason: file.truncation_reason,
            hunks: file.hunks.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiDiffSnapshot {
    pub scope: FfiDiffScope,
    pub revision: u64,
    pub total_files: u32,
    pub reviewed_files: u32,
    pub total_additions: u32,
    pub total_deletions: u32,
    pub files: Vec<FfiDiffFileSummary>,
}

impl From<DiffSnapshot> for FfiDiffSnapshot {
    fn from(snap: DiffSnapshot) -> Self {
        Self {
            scope: snap.scope.into(),
            revision: snap.revision,
            total_files: snap.total_files,
            reviewed_files: snap.reviewed_files,
            total_additions: snap.total_additions,
            total_deletions: snap.total_deletions,
            files: snap.files.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiDiffChange {
    ScopeLoaded {
        scope: FfiDiffScope,
        file_count: u32,
        total_additions: u32,
        total_deletions: u32,
    },
    FileReviewedChanged {
        scope: FfiDiffScope,
        path: String,
        reviewed: bool,
    },
    ScopeCleared {
        scope: FfiDiffScope,
    },
}

impl From<DiffChange> for FfiDiffChange {
    fn from(change: DiffChange) -> Self {
        match change {
            DiffChange::ScopeLoaded {
                scope,
                file_count,
                total_additions,
                total_deletions,
            } => Self::ScopeLoaded {
                scope: scope.into(),
                file_count,
                total_additions,
                total_deletions,
            },
            DiffChange::FileReviewedChanged {
                scope,
                path,
                reviewed,
            } => Self::FileReviewedChanged {
                scope: scope.into(),
                path,
                reviewed,
            },
            DiffChange::ScopeCleared { scope } => Self::ScopeCleared {
                scope: scope.into(),
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiDiffChangeBatch {
    pub from_revision: u64,
    pub revision: u64,
    pub changes: Vec<FfiDiffChange>,
    pub has_more: bool,
}

impl From<DiffChangeBatch> for FfiDiffChangeBatch {
    fn from(batch: DiffChangeBatch) -> Self {
        Self {
            from_revision: batch.from_revision,
            revision: batch.revision,
            changes: batch.changes.into_iter().map(Into::into).collect(),
            has_more: batch.has_more,
        }
    }
}

/// Panic-contained, lock-safe UniFFI handle wrapping [`DiffReadStore`].
#[derive(uniffi::Object)]
pub struct DiffReadStoreHandle {
    inner: GuardedStore<DiffReadStore>,
}

#[uniffi::export]
impl DiffReadStoreHandle {
    #[uniffi::constructor]
    pub fn new(config: FfiDiffParseConfig) -> Arc<Self> {
        Arc::new(Self {
            inner: GuardedStore::new(MvpDomainKind::DiffRead, DiffReadStore::new(config.into())),
        })
    }

    /// Loads a diff and returns its files in patch order, one per path. Sections that repeat a path
    /// (a git type change) are merged. A diff over `max_total_bytes` is refused.
    pub fn load_unified_diff(
        &self,
        scope: FfiDiffScope,
        raw_diff: String,
    ) -> Result<Vec<FfiDiffFileSummary>, MvpDomainError> {
        self.inner.mutate(|store| {
            store
                .load_unified_diff(scope.into(), &raw_diff)
                .map(|list| list.into_iter().map(Into::into).collect())
                .map_err(Into::into)
        })
    }

    /// Same as `load_unified_diff`, but a diff over `max_total_bytes` is truncated with exact counts.
    /// The caller must show `is_truncated`, because files past the budget have no hunks.
    pub fn load_unified_diff_truncated(
        &self,
        scope: FfiDiffScope,
        raw_diff: String,
    ) -> Result<Vec<FfiDiffFileSummary>, MvpDomainError> {
        self.inner.mutate(|store| {
            store
                .load_unified_diff_truncated(scope.into(), &raw_diff)
                .map(|list| list.into_iter().map(Into::into).collect())
                .map_err(Into::into)
        })
    }

    pub fn set_reviewed(
        &self,
        scope: FfiDiffScope,
        path: String,
        reviewed: bool,
    ) -> Result<bool, MvpDomainError> {
        self.inner.mutate(|store| {
            store
                .set_reviewed(scope.into(), &path, reviewed)
                .map_err(Into::into)
        })
    }

    pub fn toggle_reviewed(
        &self,
        scope: FfiDiffScope,
        path: String,
    ) -> Result<bool, MvpDomainError> {
        self.inner.mutate(|store| {
            store
                .toggle_reviewed(scope.into(), &path)
                .map_err(Into::into)
        })
    }

    pub fn clear_scope(&self, scope: FfiDiffScope) -> Result<bool, MvpDomainError> {
        self.inner
            .mutate(|store| Ok(store.clear_scope(scope.into())))
    }

    pub fn file_tree_summary(
        &self,
        scope: FfiDiffScope,
    ) -> Result<Vec<FfiDiffFileSummary>, MvpDomainError> {
        self.inner.read(|store| {
            Ok(store
                .file_tree_summary(scope.into())
                .into_iter()
                .map(Into::into)
                .collect())
        })
    }

    pub fn file_diff(
        &self,
        scope: FfiDiffScope,
        path: String,
    ) -> Result<FfiDiffFile, MvpDomainError> {
        self.inner.read(|store| {
            store
                .file_diff(scope.into(), &path)
                .map(Into::into)
                .map_err(Into::into)
        })
    }

    pub fn snapshot(&self, scope: FfiDiffScope) -> Result<FfiDiffSnapshot, MvpDomainError> {
        self.inner
            .read(|store| Ok(store.snapshot(scope.into()).into()))
    }

    pub fn revision(&self) -> Result<u64, MvpDomainError> {
        self.inner.read(|store| Ok(store.revision()))
    }

    pub fn pending_changes(&self) -> Result<u64, MvpDomainError> {
        self.inner.read(|store| Ok(store.pending_changes()))
    }

    pub fn drain_changes(&self, byte_budget: u64) -> Result<FfiDiffChangeBatch, MvpDomainError> {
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

#[cfg(test)]
mod tests {
    use super::*;

    const TYPE_CHANGE: &str = "diff --git a/z b/z\n--- a/z\n+++ b/z\n@@ -1 +1 @@\n-1\n+2\ndiff --git a/link b/link\ndeleted file mode 100644\n--- a/link\n+++ /dev/null\n@@ -1 +0,0 @@\n-regular\ndiff --git a/link b/link\nnew file mode 120000\n--- /dev/null\n+++ b/link\n@@ -0,0 +1 @@\n+target\n";

    #[test]
    fn handle_merges_a_type_change_and_lists_files_in_patch_order() {
        let handle = DiffReadStoreHandle::new(default_diff_parse_config());
        let summaries = handle
            .load_unified_diff(FfiDiffScope::WorkingTree, TYPE_CHANGE.to_owned())
            .expect("type change");
        let paths: Vec<&str> = summaries.iter().map(|s| s.path.as_str()).collect();
        assert_eq!(paths, vec!["z", "link"]);
        let link = handle
            .file_diff(FfiDiffScope::WorkingTree, "link".to_owned())
            .expect("link");
        assert_eq!(link.hunks.len(), 2);
        assert_eq!((link.summary.additions, link.summary.deletions), (1, 1));
    }

    #[test]
    fn handle_truncates_an_oversized_diff_only_on_request() {
        let handle = DiffReadStoreHandle::new(FfiDiffParseConfig {
            max_total_bytes: 20,
            ..default_diff_parse_config()
        });
        assert!(matches!(
            handle.load_unified_diff(FfiDiffScope::Staged, TYPE_CHANGE.to_owned()),
            Err(MvpDomainError::PayloadTooLarge { .. })
        ));
        let summaries = handle
            .load_unified_diff_truncated(FfiDiffScope::Staged, TYPE_CHANGE.to_owned())
            .expect("truncated");
        assert_eq!(summaries.len(), 2);
        assert!(summaries[1].is_truncated);
        assert_eq!((summaries[1].additions, summaries[1].deletions), (1, 1));
    }
}

//! Deterministic `DiffReadStore` managing parsed diffs, reviewed toggles, and pull-drain changes.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

use super::parser::{parse_unified_diff, parse_unified_diff_truncated};
use super::{
    DiffChange, DiffChangeBatch, DiffFile, DiffFileStatus, DiffFileSummary, DiffParseConfig,
    DiffReadError, DiffScope, DiffSnapshot,
};

#[derive(Debug, Default)]
struct ScopeState {
    /// One entry per path, in order of first appearance in the patch.
    files: Vec<DiffFile>,
    index_by_path: HashMap<String, usize>,
    reviewed_paths: BTreeSet<String>,
}

impl ScopeState {
    fn file(&self, path: &str) -> Option<&DiffFile> {
        self.index_by_path
            .get(path)
            .and_then(|&idx| self.files.get(idx))
    }

    fn file_mut(&mut self, path: &str) -> Option<&mut DiffFile> {
        self.index_by_path
            .get(path)
            .and_then(|&idx| self.files.get_mut(idx))
    }
}

/// Adds a later section of the same path to `file` (a git type change is a delete plus an add).
fn merge_section(file: &mut DiffFile, section: DiffFile) {
    let merged = &mut file.summary;
    let added = section.summary;
    merged.old_path = merged.old_path.take().or(added.old_path);
    if merged.status != added.status {
        merged.status = if merged.old_path.is_some() {
            DiffFileStatus::Renamed
        } else {
            DiffFileStatus::Modified
        };
    }
    merged.additions = merged.additions.saturating_add(added.additions);
    merged.deletions = merged.deletions.saturating_add(added.deletions);
    merged.is_binary &= added.is_binary;
    merged.is_truncated |= added.is_truncated;
    file.truncation_reason = file.truncation_reason.take().or(section.truncation_reason);
    file.hunks.extend(section.hunks);
}

#[derive(Debug)]
struct QueuedDiffChange {
    revision: u64,
    change: DiffChange,
}

/// Pure, deterministic diff-read domain store.
#[derive(Debug)]
pub struct DiffReadStore {
    config: DiffParseConfig,
    scopes: BTreeMap<DiffScope, ScopeState>,
    revision: u64,
    delivered_revision: u64,
    pending: VecDeque<QueuedDiffChange>,
}

impl Default for DiffReadStore {
    fn default() -> Self {
        Self::new(DiffParseConfig::default())
    }
}

impl DiffReadStore {
    /// Create a new store with the supplied parse/truncation budgets.
    pub fn new(config: DiffParseConfig) -> Self {
        Self {
            config,
            scopes: BTreeMap::new(),
            revision: 0,
            delivered_revision: 0,
            pending: VecDeque::new(),
        }
    }

    /// Return active parse/truncation configuration.
    pub fn config(&self) -> DiffParseConfig {
        self.config
    }

    /// Parse and replace the diff projection for `scope`, refusing a payload over
    /// [`DiffParseConfig::max_total_bytes`].
    ///
    /// Files keep the patch order. Sections that repeat a path (a git type change) become one file
    /// at the first section's position, with every hunk in patch order and summed counts.
    /// Previously reviewed paths that remain present in the new diff retain their reviewed flag;
    /// paths that disappeared are pruned automatically.
    pub fn load_unified_diff(
        &mut self,
        scope: DiffScope,
        raw_diff: &str,
    ) -> Result<Vec<DiffFileSummary>, DiffReadError> {
        let parsed = parse_unified_diff(raw_diff, &self.config)?;
        self.replace_scope(scope, parsed)
    }

    /// Same as [`Self::load_unified_diff`], but a payload over the total budget is truncated.
    /// Callers must show `is_truncated`, because files past the budget have counts but no hunks.
    pub fn load_unified_diff_truncated(
        &mut self,
        scope: DiffScope,
        raw_diff: &str,
    ) -> Result<Vec<DiffFileSummary>, DiffReadError> {
        let parsed = parse_unified_diff_truncated(raw_diff, &self.config)?;
        self.replace_scope(scope, parsed)
    }

    fn replace_scope(
        &mut self,
        scope: DiffScope,
        sections: Vec<DiffFile>,
    ) -> Result<Vec<DiffFileSummary>, DiffReadError> {
        // Build the next state first, so a malformed diff leaves the scope unchanged.
        let mut files: Vec<DiffFile> = Vec::with_capacity(sections.len());
        let mut index_by_path: HashMap<String, usize> = HashMap::with_capacity(sections.len());
        for section in sections {
            if section.summary.path.is_empty() {
                return Err(DiffReadError::MalformedDiff {
                    reason: "diff entry resolved to an empty file path".into(),
                });
            }
            let known = index_by_path.get(&section.summary.path).copied();
            if let Some(file) = known.and_then(|idx| files.get_mut(idx)) {
                merge_section(file, section);
            } else {
                index_by_path.insert(section.summary.path.clone(), files.len());
                files.push(section);
            }
        }

        let entry = self.scopes.entry(scope).or_default();
        let mut total_additions: u32 = 0;
        let mut total_deletions: u32 = 0;
        for file in &mut files {
            file.summary.reviewed = entry.reviewed_paths.contains(&file.summary.path);
            total_additions = total_additions.saturating_add(file.summary.additions);
            total_deletions = total_deletions.saturating_add(file.summary.deletions);
        }
        entry
            .reviewed_paths
            .retain(|path| index_by_path.contains_key(path));
        entry.files = files;
        entry.index_by_path = index_by_path;

        let summaries: Vec<DiffFileSummary> =
            entry.files.iter().map(|f| f.summary.clone()).collect();
        let file_count = summaries.len() as u32;

        self.push_change(DiffChange::ScopeLoaded {
            scope,
            file_count,
            total_additions,
            total_deletions,
        });
        Ok(summaries)
    }

    /// Set the reviewed flag for `path` in `scope`. Returns the resulting reviewed flag.
    pub fn set_reviewed(
        &mut self,
        scope: DiffScope,
        path: &str,
        reviewed: bool,
    ) -> Result<bool, DiffReadError> {
        let Some(state) = self.scopes.get_mut(&scope) else {
            return Err(DiffReadError::FileNotFound {
                path: path.to_owned(),
            });
        };
        let Some(file) = state.file_mut(path) else {
            return Err(DiffReadError::FileNotFound {
                path: path.to_owned(),
            });
        };

        if file.summary.reviewed == reviewed {
            return Ok(reviewed);
        }

        file.summary.reviewed = reviewed;
        if reviewed {
            state.reviewed_paths.insert(path.to_owned());
        } else {
            state.reviewed_paths.remove(path);
        }

        self.push_change(DiffChange::FileReviewedChanged {
            scope,
            path: path.to_owned(),
            reviewed,
        });
        Ok(reviewed)
    }

    /// Toggle the reviewed flag for `path` in `scope`. Returns the new reviewed flag.
    pub fn toggle_reviewed(&mut self, scope: DiffScope, path: &str) -> Result<bool, DiffReadError> {
        let current = self
            .scopes
            .get(&scope)
            .and_then(|s| s.file(path))
            .map(|f| f.summary.reviewed)
            .ok_or_else(|| DiffReadError::FileNotFound {
                path: path.to_owned(),
            })?;
        self.set_reviewed(scope, path, !current)
    }

    /// Clear all cached diff files and reviewed flags for `scope`.
    pub fn clear_scope(&mut self, scope: DiffScope) -> bool {
        if self.scopes.remove(&scope).is_none() {
            return false;
        }
        self.push_change(DiffChange::ScopeCleared { scope });
        true
    }

    /// File summaries in patch order for `scope`.
    pub fn file_tree_summary(&self, scope: DiffScope) -> Vec<DiffFileSummary> {
        self.scopes
            .get(&scope)
            .map(|s| s.files.iter().map(|f| f.summary.clone()).collect())
            .unwrap_or_default()
    }

    /// Full parsed diff with hunks and lines for a single `path` in `scope`.
    pub fn file_diff(&self, scope: DiffScope, path: &str) -> Result<DiffFile, DiffReadError> {
        self.scopes
            .get(&scope)
            .and_then(|s| s.file(path))
            .cloned()
            .ok_or_else(|| DiffReadError::FileNotFound {
                path: path.to_owned(),
            })
    }

    /// Full scope summary snapshot suitable for UI hydration.
    pub fn snapshot(&self, scope: DiffScope) -> DiffSnapshot {
        let files = self.file_tree_summary(scope);
        let mut reviewed_files: u32 = 0;
        let mut total_additions: u32 = 0;
        let mut total_deletions: u32 = 0;
        for f in &files {
            if f.reviewed {
                reviewed_files = reviewed_files.saturating_add(1);
            }
            total_additions = total_additions.saturating_add(f.additions);
            total_deletions = total_deletions.saturating_add(f.deletions);
        }
        DiffSnapshot {
            scope,
            revision: self.revision,
            total_files: files.len() as u32,
            reviewed_files,
            total_additions,
            total_deletions,
            files,
        }
    }

    /// Monotonic revision of the latest mutation.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Number of queued change events awaiting drain.
    pub fn pending_changes(&self) -> u64 {
        self.pending.len() as u64
    }

    /// Drain queued changes within `byte_budget`. Always delivers at least one change if non-empty.
    pub fn drain_changes(&mut self, byte_budget: u64) -> DiffChangeBatch {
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

        DiffChangeBatch {
            from_revision,
            revision,
            changes,
            has_more: !self.pending.is_empty(),
        }
    }

    fn push_change(&mut self, change: DiffChange) {
        self.revision = self.revision.saturating_add(1);
        while self.pending.len() >= MAX_PENDING_DIFF_CHANGES {
            let _ = self.pending.pop_front();
        }
        self.pending.push_back(QueuedDiffChange {
            revision: self.revision,
            change,
        });
    }
}

/// Hard upper bound on queued diff changes held in memory before oldest changes are evicted.
pub const MAX_PENDING_DIFF_CHANGES: usize = 2_048;

//! Deterministic `DiffReadStore` managing parsed diffs, reviewed toggles, and pull-drain changes.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use super::parser::parse_unified_diff;
use super::{
    DiffChange, DiffChangeBatch, DiffFile, DiffFileSummary, DiffParseConfig, DiffReadError,
    DiffScope, DiffSnapshot,
};

#[derive(Debug, Default)]
struct ScopeState {
    files: BTreeMap<String, DiffFile>,
    reviewed_paths: BTreeSet<String>,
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

    /// Parse and replace the diff projection for `scope`.
    ///
    /// Previously reviewed paths that remain present in the new diff retain their reviewed flag;
    /// paths that disappeared are pruned automatically.
    pub fn load_unified_diff(
        &mut self,
        scope: DiffScope,
        raw_diff: &str,
    ) -> Result<Vec<DiffFileSummary>, DiffReadError> {
        let parsed = parse_unified_diff(raw_diff, &self.config)?;

        // Validate unique non-empty normalized file keys before mutating scope state.
        let mut seen_paths = BTreeSet::new();
        for file in &parsed {
            if file.summary.path.is_empty() {
                return Err(DiffReadError::MalformedDiff {
                    reason: "diff entry resolved to an empty file path".into(),
                });
            }
            if !seen_paths.insert(file.summary.path.clone()) {
                return Err(DiffReadError::MalformedDiff {
                    reason: format!("duplicate diff entry for path `{}`", file.summary.path),
                });
            }
        }

        let entry = self.scopes.entry(scope).or_default();

        let mut next_files = BTreeMap::new();
        let mut total_additions: u32 = 0;
        let mut total_deletions: u32 = 0;
        for mut file in parsed {
            let reviewed = entry.reviewed_paths.contains(&file.summary.path);
            file.summary.reviewed = reviewed;
            total_additions = total_additions.saturating_add(file.summary.additions);
            total_deletions = total_deletions.saturating_add(file.summary.deletions);
            next_files.insert(file.summary.path.clone(), file);
        }

        entry
            .reviewed_paths
            .retain(|path| next_files.contains_key(path));
        entry.files = next_files;

        let summaries: Vec<DiffFileSummary> =
            entry.files.values().map(|f| f.summary.clone()).collect();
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
        let Some(file) = state.files.get_mut(path) else {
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
            .and_then(|s| s.files.get(path))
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

    /// Sorted file-tree summary for `scope`.
    pub fn file_tree_summary(&self, scope: DiffScope) -> Vec<DiffFileSummary> {
        self.scopes
            .get(&scope)
            .map(|s| s.files.values().map(|f| f.summary.clone()).collect())
            .unwrap_or_default()
    }

    /// Full parsed diff with hunks and lines for a single `path` in `scope`.
    pub fn file_diff(&self, scope: DiffScope, path: &str) -> Result<DiffFile, DiffReadError> {
        self.scopes
            .get(&scope)
            .and_then(|s| s.files.get(path))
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

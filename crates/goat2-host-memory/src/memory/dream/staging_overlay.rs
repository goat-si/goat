//! Layer 1 of the Dreaming 3-layer safety architecture: [`DreamStagingOverlay`] and
//! [`DiskStagingSession`].
//!
//! Ensures Dreaming sessions never mutate live memory files directly before full Stage 3/4
//! validation and commit:
//! - In-memory [`DreamStagingOverlay`] tracks original disk base snapshots (`base_content`,
//!   `base_revision`, `base_sha256`), enforces `max_files_modified` atomically under its lock,
//!   serves overlaid reads/listings to sandboxed tools, and removes no-op edits automatically.
//! - On-disk [`DiskStagingSession`] creates `.dream/<runId>/` with symlink-free atomic writes,
//!   transitions `Staged -> Committing -> Committed`, and cleans up automatically on `Drop` if
//!   aborted while still in `Staged` (never deleting a `Committing` directory so crash recovery
//!   can safely roll forward).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use goat2_memory::MemoryError;
use goat2_memory::forget::read_tombstones;
use goat2_memory::paths::{resolve_no_symlinks, sanitize_slug};

use super::{
    CandidateFilePlan, DreamStagingManifest, PendingL1Approval, StagedAgentEdit, StagedFileEntry,
    StagingState, WATERMARK_DIR, atomic_write_bytes_no_symlinks, sha256_str_hex,
};

/// Result of attempting to look up or reserve a slot in [`DreamStagingOverlay`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OverlayBaseLookup {
    /// File already staged in this overlay; reuse its original disk base snapshot.
    Existing {
        base_content: String,
        base_revision: Option<String>,
        base_sha256: String,
    },
    /// File not yet staged and within `max_files_modified` cap; caller should load disk base.
    NeedsDiskBase,
}

/// In-memory atomic staging overlay for multi-turn Dreaming edits.
///
/// Guarantees that:
/// 1. Original on-disk base snapshots (`base_content`, `base_revision`, `base_sha256`) are
///    preserved across repeated edits to the same path within one Dreaming run.
/// 2. `max_files_modified` is enforced atomically under the overlay lock.
/// 3. Unchanged edits (`new_content == base_content`) roll back cleanly to the un-staged state.
pub struct DreamStagingOverlay {
    staged: Mutex<BTreeMap<String, StagedAgentEdit>>,
    max_files_modified: usize,
}

impl DreamStagingOverlay {
    pub fn new(max_files_modified: usize) -> Self {
        Self {
            staged: Mutex::new(BTreeMap::new()),
            max_files_modified,
        }
    }

    pub fn max_files_modified(&self) -> usize {
        self.max_files_modified
    }

    /// Reads staged content for `path`, if this overlay holds an edit for it.
    pub fn read_staged(&self, path: &str) -> Option<String> {
        let guard = self.staged.lock().unwrap_or_else(|p| p.into_inner());
        guard.get(path).map(|s| s.new_content.clone())
    }

    /// Returns a snapshot of `(path -> staged byte length)` for overlay-aware file listings.
    pub fn staged_byte_sizes(&self) -> BTreeMap<String, usize> {
        let guard = self.staged.lock().unwrap_or_else(|p| p.into_inner());
        guard
            .iter()
            .map(|(k, v)| (k.clone(), v.new_content.len()))
            .collect()
    }

    /// Returns a cloned snapshot of the staged map (for cross-file claim preservation & batch checks).
    pub fn snapshot_map(&self) -> BTreeMap<String, StagedAgentEdit> {
        self.staged
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// Extracts all staged edits in deterministic path order.
    pub fn snapshot_edits(&self) -> Vec<StagedAgentEdit> {
        self.staged
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .values()
            .cloned()
            .collect()
    }

    /// Looks up an existing base snapshot for `path`, or checks whether a new file slot is
    /// available within `max_files_modified`.
    pub fn lookup_base(&self, path: &str) -> Result<OverlayBaseLookup, String> {
        let guard = self.staged.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(existing) = guard.get(path) {
            return Ok(OverlayBaseLookup::Existing {
                base_content: existing.base_content.clone(),
                base_revision: existing.base_revision.clone(),
                base_sha256: existing.base_sha256.clone(),
            });
        }
        if guard.len() >= self.max_files_modified {
            return Err(format!(
                "file modification cap reached (max {} files per dreaming run)",
                self.max_files_modified
            ));
        }
        Ok(OverlayBaseLookup::NeedsDiskBase)
    }

    /// Atomically commits a validated edit into the overlay, re-checking `max_files_modified` and
    /// preserving any already-recorded original base snapshot under the same lock.
    ///
    /// Returns `(unchanged, staged_count)`. If `new_content` equals the preserved `base_content`,
    /// the entry is removed (rolled back) and `unchanged` is `true`.
    pub fn stage_edit(&self, edit: StagedAgentEdit) -> Result<(bool, usize), String> {
        let mut guard = self.staged.lock().unwrap_or_else(|p| p.into_inner());
        let (effective_base, effective_rev, effective_sha) = match guard.get(&edit.path) {
            Some(existing) => (
                existing.base_content.clone(),
                existing.base_revision.clone(),
                existing.base_sha256.clone(),
            ),
            None => {
                if guard.len() >= self.max_files_modified {
                    return Err(format!(
                        "file modification cap reached (max {} files per dreaming run)",
                        self.max_files_modified
                    ));
                }
                (edit.base_content, edit.base_revision, edit.base_sha256)
            }
        };

        if edit.new_content == effective_base {
            guard.remove(&edit.path);
            return Ok((true, guard.len()));
        }

        guard.insert(
            edit.path.clone(),
            StagedAgentEdit {
                path: edit.path,
                is_l1: edit.is_l1,
                base_content: effective_base,
                base_revision: effective_rev,
                base_sha256: effective_sha,
                new_content: edit.new_content,
                summary: edit.summary,
            },
        );
        Ok((false, guard.len()))
    }

    /// Removes all staged entries from the in-memory overlay (rollback).
    pub fn clear(&self) {
        self.staged
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clear();
    }

    pub fn len(&self) -> usize {
        self.staged.lock().unwrap_or_else(|p| p.into_inner()).len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// On-disk transactional staging session under `.dream/<runId>/` with RAII rollback on drop.
///
/// Constructed *before* writing staged files so any partial failure or early cancellation before
/// [`Self::mark_committing`] automatically removes `.dream/<runId>/`. Once [`Self::mark_committing`]
/// persists `StagingState::Committing`, `Drop` leaves the directory intact so crash recovery can
/// roll forward deterministically; [`Self::mark_committed`] marks completion and cleans up.
pub struct DiskStagingSession {
    staging_dir: PathBuf,
    manifest_path: PathBuf,
    manifest: DreamStagingManifest,
    cleanup_on_drop: bool,
}

impl DiskStagingSession {
    /// Creates `.dream/<runId>/`, writes all gated plans atomically without following symlinks,
    /// and persists `manifest.json` in [`StagingState::Staged`].
    pub(super) fn materialize_to_disk(
        memory_root: &Path,
        run_id: &str,
        epoch: u64,
        created_at: &str,
        plans: &[CandidateFilePlan],
    ) -> Result<Self, MemoryError> {
        let staging_dir = resolve_no_symlinks(memory_root, &Path::new(WATERMARK_DIR).join(run_id))?;
        let manifest_path = staging_dir.join("manifest.json");
        let files_dir = staging_dir.join("files");

        // Construct session BEFORE writing staged files so any mid-write I/O error triggers
        // RAII cleanup of the partial `.dream/<runId>/` folder.
        let mut session = Self {
            staging_dir,
            manifest_path,
            manifest: DreamStagingManifest {
                run_id: run_id.to_owned(),
                epoch,
                state: StagingState::Staged,
                created_at: created_at.to_owned(),
                entries: Vec::with_capacity(plans.len()),
            },
            cleanup_on_drop: true,
        };

        fs::create_dir_all(&files_dir)?;

        for (idx, plan) in plans.iter().enumerate() {
            let staged_rel = format!("files/{idx:04}-{}.md", sanitize_slug(&plan.path));
            let staged_abs = resolve_no_symlinks(&session.staging_dir, Path::new(&staged_rel))?;
            atomic_write_bytes_no_symlinks(&staged_abs, plan.new_content.as_bytes())?;
            let before_rel = if !plan.base_content.is_empty() {
                let rel = format!("files/{idx:04}-base-{}.md", sanitize_slug(&plan.path));
                let abs = resolve_no_symlinks(&session.staging_dir, Path::new(&rel))?;
                atomic_write_bytes_no_symlinks(&abs, plan.base_content.as_bytes())?;
                Some(rel)
            } else {
                None
            };
            let base_revision = plan.base_revision.clone().or_else(|| {
                (!plan.base_content.is_empty())
                    .then(|| goat2_memory::io::revision_for(plan.base_content.as_bytes()))
            });
            let new_sha256 = if plan.retire {
                sha256_str_hex("")
            } else {
                sha256_str_hex(&plan.new_content)
            };
            session.manifest.entries.push(StagedFileEntry {
                path: plan.path.clone(),
                staged_rel,
                before_rel,
                base_revision,
                base_sha256: plan.base_sha256.clone(),
                new_sha256,
                is_l1: plan.is_l1,
                family: plan.family.clone(),
                allow_shrink: plan.allow_shrink,
                archive_deps: plan.archive_deps.clone(),
                archived_demoted_keys: plan.archived_demoted_keys.clone(),
                archive_entries: plan.archive_entries.clone(),
                retire: plan.retire,
            });
        }

        session.persist_manifest()?;
        Ok(session)
    }

    pub fn staging_dir(&self) -> &Path {
        &self.staging_dir
    }

    /// Transitions `manifest.json` from `Staged` to `Committing` before any live file mutates.
    /// Disables automatic deletion on drop so an interrupted commit can roll forward on recovery.
    /// Keeps in-memory `state == Staged` if persisting the manifest fails so `Drop` still cleans up.
    pub fn mark_committing(&mut self) -> Result<(), MemoryError> {
        let mut next = self.manifest.clone();
        next.state = StagingState::Committing;
        Self::write_manifest(&self.manifest_path, &next)?;
        self.manifest = next;
        self.cleanup_on_drop = false;
        Ok(())
    }

    /// Transitions `manifest.json` to `Committed` after live writes finish.
    pub fn mark_committed(&mut self) -> Result<(), MemoryError> {
        let mut next = self.manifest.clone();
        next.state = StagingState::Committed;
        Self::write_manifest(&self.manifest_path, &next)?;
        self.manifest = next;
        self.cleanup_on_drop = false;
        Ok(())
    }

    /// Explicitly aborts a `Staged` session and removes its staging directory immediately.
    pub fn abort(mut self) {
        self.cleanup_on_drop = false;
        let _ = fs::remove_dir_all(&self.staging_dir);
    }

    /// Removes the `.dream/<runId>/` staging directory after successful commit and cursor advance.
    pub fn cleanup_committed(mut self) {
        self.cleanup_on_drop = false;
        let _ = fs::remove_dir_all(&self.staging_dir);
    }

    fn write_manifest(path: &Path, manifest: &DreamStagingManifest) -> Result<(), MemoryError> {
        let bytes = serde_json::to_vec_pretty(manifest)?;
        atomic_write_bytes_no_symlinks(path, &bytes)
    }

    fn persist_manifest(&self) -> Result<(), MemoryError> {
        Self::write_manifest(&self.manifest_path, &self.manifest)
    }
}

/// Filters candidate plans against the latest on-disk `forgotten.jsonl` tombstones (called while
/// holding the store mutex right before `DiskStagingSession::materialize_to_disk`) so a racing
/// local or remote `forget` never allows forgotten text to be staged on disk. Returns
/// `(surviving_plans, dropped_paths)`.
pub(super) fn filter_plans_against_live_tombstones(
    memory_root: &Path,
    plans: Vec<CandidateFilePlan>,
) -> Result<(Vec<CandidateFilePlan>, Vec<String>), MemoryError> {
    let tombstones = read_tombstones(memory_root)?;
    if tombstones.is_empty() {
        return Ok((plans, Vec::new()));
    }
    let matches_any = |path: &str, text: &str| -> bool {
        if text.is_empty() {
            return false;
        }
        tombstones.iter().any(|ts| {
            if let Some(ref tp) = ts.path
                && !goat2_memory::parts::same_page_family(path, tp)
            {
                return false;
            }
            if ts.is_whole_path_tombstone() {
                return ts.path.as_deref() == Some(path);
            }
            text.lines().any(|l| ts.matches_item(None, None, None, l))
                || ts.matches_item(None, None, None, text)
        })
    };
    let mut dropped_families = BTreeSet::new();
    let mut dropped_paths = Vec::new();
    let mut first_pass = Vec::with_capacity(plans.len());
    for plan in plans {
        let hit = matches_any(&plan.path, &plan.new_content)
            || matches_any(&plan.path, &plan.base_content)
            || plan
                .archive_entries
                .iter()
                .any(|g| matches_any(&plan.path, &g.join("\n")));
        if hit {
            if let Some(ref fam) = plan.family {
                dropped_families.insert(fam.clone());
            }
            dropped_paths.push(plan.path);
        } else {
            first_pass.push(plan);
        }
    }
    if dropped_families.is_empty() {
        return Ok((first_pass, dropped_paths));
    }
    let mut surviving = Vec::with_capacity(first_pass.len());
    for plan in first_pass {
        if plan.retire
            && plan
                .family
                .as_ref()
                .is_some_and(|f| dropped_families.contains(f))
        {
            dropped_paths.push(plan.path);
        } else {
            surviving.push(plan);
        }
    }
    Ok((surviving, dropped_paths))
}

/// Filters pending L1 approval items against the latest `forgotten.jsonl` tombstones (called while
/// holding the store mutex right before persisting `.dream/pending_l1_approval.json`).
pub(super) fn filter_pending_l1_against_live_tombstones(
    memory_root: &Path,
    items: Vec<PendingL1Approval>,
) -> Result<Vec<PendingL1Approval>, MemoryError> {
    let tombstones = read_tombstones(memory_root)?;
    if tombstones.is_empty() {
        return Ok(items);
    }
    Ok(items
        .into_iter()
        .filter(|item| {
            let path = item.path.as_deref().unwrap_or("MEMORY.md");
            !tombstones.iter().any(|ts| {
                if let Some(ref tp) = ts.path
                    && !goat2_memory::parts::same_page_family(path, tp)
                {
                    return false;
                }
                if ts.is_whole_path_tombstone() {
                    return ts.path.as_deref() == Some(path);
                }
                item.proposed_content
                    .lines()
                    .any(|l| ts.matches_item(None, None, None, l))
                    || item
                        .unified_diff
                        .lines()
                        .any(|l| ts.matches_item(None, None, None, l))
            })
        })
        .collect())
}

impl Drop for DiskStagingSession {
    fn drop(&mut self) {
        if self.cleanup_on_drop && self.manifest.state == StagingState::Staged {
            let _ = fs::remove_dir_all(&self.staging_dir);
        }
    }
}

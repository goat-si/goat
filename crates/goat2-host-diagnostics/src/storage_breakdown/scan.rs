//! Shared bounded disk usage breakdown traversal over platform backends.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use super::{
    BreakdownStatus, CleanupScope, DiskUsageBreakdown, DiskUsageCategory, StorageBreakdownService,
    ThreadDiskUsage, TraversalLimits, is_root_db_or_wal_name, is_valid_thread_id,
};

pub(super) enum ChildStat<Id> {
    Symlink,
    File(u64),
    Dir(Id),
    Other,
}

pub(super) enum StatError {
    Missing,
    Symlink,
    #[cfg(unix)]
    CrossDevice,
    Other,
}

pub(super) trait ScanBackend {
    type Boundary;
    type Dir;
    type EntryName;
    type DirId;

    fn open_root(path: &Path) -> Result<(Self::Dir, Self::Boundary, PathBuf), StatError>;
    fn read_dir(dir: &Self::Dir) -> Result<Vec<Self::EntryName>, StatError>;
    fn entry_name_lossy(name: &Self::EntryName) -> Cow<'_, str>;
    fn make_entry_name(name: &str) -> Option<Self::EntryName>;
    fn stat_child(
        parent: &Self::Dir,
        name: &Self::EntryName,
        boundary: &Self::Boundary,
    ) -> Result<ChildStat<Self::DirId>, StatError>;
    fn open_child_dir(
        parent: &Self::Dir,
        name: &Self::EntryName,
        expected_id: Self::DirId,
        boundary: &Self::Boundary,
    ) -> Result<Self::Dir, StatError>;
}

pub(super) fn scan_breakdown<B: ScanBackend>(
    service: &StorageBreakdownService,
    limits: TraversalLimits,
    normalized_active: &BTreeSet<String>,
) -> DiskUsageBreakdown {
    let mut report = DiskUsageBreakdown::empty(
        &service.data_dir,
        service.cache_root.as_deref(),
        BreakdownStatus::Complete,
    );
    let deadline = Instant::now() + limits.max_duration;
    let mut scanned_scratch_roots: Vec<PathBuf> = Vec::new();

    match B::open_root(&service.data_dir) {
        Ok((root_dir, boundary, canon_data)) => match B::read_dir(&root_dir) {
            Ok(entries) => {
                let mut s = Scanner::<B> {
                    boundary: &boundary,
                    limits,
                    deadline,
                    normalized_active,
                    report: &mut report,
                };
                for entry_name in entries {
                    if s.budget_exhausted() {
                        s.report.status = BreakdownStatus::Partial;
                        break;
                    }
                    s.report.visited_entries += 1;
                    let name_str = B::entry_name_lossy(&entry_name);
                    let Some(cat) = classify_top_level(&name_str) else {
                        continue;
                    };
                    match B::stat_child(&root_dir, &entry_name, &boundary) {
                        Ok(ChildStat::Symlink) => s.bump_symlink(cat),
                        Ok(ChildStat::File(size)) => s.bump_file(cat, size),
                        Ok(ChildStat::Dir(dir_id)) => {
                            if cat == DiskUsageCategory::ScratchCaches {
                                scanned_scratch_roots.push(canon_data.join(name_str.as_ref()));
                            }
                            if limits.max_depth == 0 {
                                s.mark_truncated(cat);
                            } else if let Some(child_dir) =
                                s.open_dir(&root_dir, &entry_name, dir_id, cat)
                            {
                                s.walk_dir(child_dir, 1, cat, name_str == "threads", None);
                            }
                        }
                        Ok(ChildStat::Other) => {}
                        Err(err) => s.record_error(cat, err),
                    }
                }
            }
            Err(_) => report.status = BreakdownStatus::Partial,
        },
        Err(StatError::Missing) => {}
        Err(_) => report.status = BreakdownStatus::Partial,
    }

    if let Some(cache_root) = &service.cache_root {
        let scratch = DiskUsageCategory::ScratchCaches;
        match B::open_root(cache_root) {
            Ok((cache_dir, cache_boundary, canon_cache)) => {
                let mut s = Scanner::<B> {
                    boundary: &cache_boundary,
                    limits,
                    deadline,
                    normalized_active,
                    report: &mut report,
                };
                for sub in CleanupScope::ManagedCacheRoot.allowed_subroots() {
                    if s.budget_exhausted() {
                        s.mark_truncated(scratch);
                        break;
                    }
                    let sub_path = canon_cache.join(sub);
                    let canon_sub = fs::canonicalize(&sub_path).unwrap_or(sub_path);
                    if scanned_scratch_roots
                        .iter()
                        .any(|seen| canon_sub.starts_with(seen) || seen.starts_with(&canon_sub))
                    {
                        continue;
                    }
                    let Some(sub_name) = B::make_entry_name(sub) else {
                        continue;
                    };
                    match B::stat_child(&cache_dir, &sub_name, &cache_boundary) {
                        Ok(ChildStat::Symlink) => s.bump_symlink(scratch),
                        Ok(ChildStat::Dir(dir_id)) => {
                            if limits.max_depth == 0 {
                                s.mark_truncated(scratch);
                            } else if let Some(sub_dir) =
                                s.open_dir(&cache_dir, &sub_name, dir_id, scratch)
                            {
                                scanned_scratch_roots.push(canon_sub);
                                s.walk_dir(sub_dir, 1, scratch, false, None);
                            }
                        }
                        Ok(ChildStat::File(_) | ChildStat::Other) | Err(StatError::Missing) => {}
                        Err(err) => s.record_error(scratch, err),
                    }
                }
            }
            Err(StatError::Missing) => {}
            Err(StatError::Symlink) => {
                if let Some(entry) = report.categories.get_mut(&scratch) {
                    entry.skipped_symlinks += 1;
                    entry.truncated = true;
                }
                report.status = BreakdownStatus::Partial;
            }
            Err(_) => {
                if let Some(entry) = report.categories.get_mut(&scratch) {
                    entry.truncated = true;
                }
                report.status = BreakdownStatus::Partial;
            }
        }
    }

    report.finalize_totals();
    report
}

fn classify_top_level(name: &str) -> Option<DiskUsageCategory> {
    match name {
        "threads" => Some(DiskUsageCategory::ThreadDbsWal),
        "blobs" | "assets" => Some(DiskUsageCategory::AttachmentsBlobs),
        "worktrees" | "trash" => Some(DiskUsageCategory::ManagedWorktrees),
        "tmp" | "temp" | "cache" | "caches" | "scratch" | "antigravity-tmp" => {
            Some(DiskUsageCategory::ScratchCaches)
        }
        other if is_root_db_or_wal_name(other) => Some(DiskUsageCategory::ThreadDbsWal),
        _ => None,
    }
}

struct Scanner<'a, B: ScanBackend> {
    boundary: &'a B::Boundary,
    limits: TraversalLimits,
    deadline: Instant,
    normalized_active: &'a BTreeSet<String>,
    report: &'a mut DiskUsageBreakdown,
}

impl<B: ScanBackend> Scanner<'_, B> {
    fn budget_exhausted(&self) -> bool {
        self.report.visited_entries >= self.limits.max_entries || Instant::now() >= self.deadline
    }

    fn bump_symlink(&mut self, cat: DiskUsageCategory) {
        if let Some(entry) = self.report.categories.get_mut(&cat) {
            entry.skipped_symlinks += 1;
        }
    }

    fn bump_file(&mut self, cat: DiskUsageCategory, size: u64) {
        if let Some(entry) = self.report.categories.get_mut(&cat) {
            entry.bytes = entry.bytes.saturating_add(size);
            entry.file_count += 1;
        }
    }

    fn mark_truncated(&mut self, cat: DiskUsageCategory) {
        self.report.status = BreakdownStatus::Partial;
        if let Some(entry) = self.report.categories.get_mut(&cat) {
            entry.truncated = true;
        }
    }

    fn record_error(&mut self, cat: DiskUsageCategory, err: StatError) {
        match err {
            StatError::Symlink => self.bump_symlink(cat),
            #[cfg(unix)]
            StatError::CrossDevice => {
                self.report.status = BreakdownStatus::Partial;
                if let Some(entry) = self.report.categories.get_mut(&cat) {
                    entry.skipped_cross_device += 1;
                    entry.truncated = true;
                }
            }
            StatError::Missing | StatError::Other => self.mark_truncated(cat),
        }
    }

    fn thread_entry(&mut self, tid: &str) -> &mut ThreadDiskUsage {
        let is_active = self.normalized_active.contains(&tid.to_ascii_lowercase());
        self.report
            .threads
            .entry(tid.to_owned())
            .or_insert_with(|| ThreadDiskUsage {
                thread_id: tid.to_owned(),
                db_wal_bytes: 0,
                blob_bytes: 0,
                total_bytes: 0,
                file_count: 0,
                is_active,
            })
    }

    fn open_dir(
        &mut self,
        parent: &B::Dir,
        name: &B::EntryName,
        dir_id: B::DirId,
        cat: DiskUsageCategory,
    ) -> Option<B::Dir> {
        match B::open_child_dir(parent, name, dir_id, self.boundary) {
            Ok(child_dir) => {
                if let Some(entry) = self.report.categories.get_mut(&cat) {
                    entry.dir_count += 1;
                }
                Some(child_dir)
            }
            Err(err) => {
                self.record_error(cat, err);
                None
            }
        }
    }

    fn walk_dir(
        &mut self,
        dir: B::Dir,
        depth: usize,
        category: DiskUsageCategory,
        in_threads_root: bool,
        thread_id: Option<&str>,
    ) {
        let Ok(entries) = B::read_dir(&dir) else {
            self.mark_truncated(category);
            return;
        };

        for entry_name in entries {
            if self.budget_exhausted() {
                self.mark_truncated(category);
                return;
            }
            self.report.visited_entries += 1;

            let stat = match B::stat_child(&dir, &entry_name, self.boundary) {
                Ok(stat) => stat,
                Err(err) => {
                    self.record_error(category, err);
                    continue;
                }
            };
            if matches!(stat, ChildStat::Symlink) {
                self.bump_symlink(category);
                continue;
            }

            let name_str = B::entry_name_lossy(&entry_name);
            let child_thread: Option<String> = if in_threads_root && depth == 1 {
                if matches!(stat, ChildStat::Dir(_))
                    && !name_str.starts_with(".trash-")
                    && !name_str.starts_with(".restore-staging-")
                    && !name_str.starts_with(".restore-intent-")
                    && is_valid_thread_id(&name_str)
                {
                    Some(name_str.as_ref().to_owned())
                } else {
                    None
                }
            } else {
                thread_id.map(ToOwned::to_owned)
            };

            let child_cat = if depth == 2
                && category == DiskUsageCategory::ThreadDbsWal
                && child_thread.is_some()
                && name_str == "blobs"
            {
                DiskUsageCategory::AttachmentsBlobs
            } else {
                category
            };

            match stat {
                ChildStat::File(size) => {
                    self.bump_file(child_cat, size);
                    if let Some(tid) = child_thread.as_deref() {
                        let t = self.thread_entry(tid);
                        if child_cat == DiskUsageCategory::AttachmentsBlobs {
                            t.blob_bytes = t.blob_bytes.saturating_add(size);
                        } else {
                            t.db_wal_bytes = t.db_wal_bytes.saturating_add(size);
                        }
                        t.total_bytes = t.total_bytes.saturating_add(size);
                        t.file_count += 1;
                    }
                }
                ChildStat::Dir(dir_id) => {
                    if depth >= self.limits.max_depth.min(32) {
                        self.mark_truncated(child_cat);
                    } else if let Some(child_dir) =
                        self.open_dir(&dir, &entry_name, dir_id, child_cat)
                    {
                        if in_threads_root
                            && depth == 1
                            && let Some(tid) = child_thread.as_deref()
                        {
                            self.thread_entry(tid);
                        }
                        self.walk_dir(
                            child_dir,
                            depth + 1,
                            child_cat,
                            false,
                            child_thread.as_deref(),
                        );
                    }
                }
                ChildStat::Symlink | ChildStat::Other => {}
            }
        }
    }
}
